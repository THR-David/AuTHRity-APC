// src/sysid.rs
//
// System Identification & Data Acquisition Engine:
//   • QuestDB Tag Discovery + HTTP SQL Loader (primary historian workflow)
//   • CSV File Loader (offline / pre-APC exports)
//   • Coupled MIMO Synthetic Plant Generator (with realistic spikes & multi-input moves)
//   • Multi-TTSS Identification Case Bank Runner:
//       - Subspace Identification (Ho-Kalman / PBSID Block-Hankel SVD with automatic order selection
//         + BIBO stabilization + optimal data-space input-matrix refit)
//       - MISO Regularized Differenced FIR
//       - Both Unconstrained [Unc] and Sign/Monotonicity-Constrained [Con] (solved via Clarabel QP)
//         across every configured TTSS horizon (e.g. 45 / 90 / 120 min)

use crate::model::{fopdt_curve, StudioModel};
use crate::project::{
    CandidateModelResult, CaseCvBankResult, DataSlice, DataVector, FirTrial, GainConstraint,
    IdCase, IdentifiedInputCurve, ModelFamily, SliceKind, StudioDataset, SubspaceTrial, VectorRole,
};
use anyhow::{anyhow, Context, Result};
use chrono::DateTime;
use clarabel::algebra::CscMatrix;
use clarabel::solver::{DefaultSettings, DefaultSolver, IPSolver, SolverStatus, SupportedConeT};
use nalgebra::{DMatrix, DVector};
use std::collections::HashMap;
use std::path::Path;

/// Discover distinct tag names available in a QuestDB historian table.
pub fn list_questdb_tags(base_url: &str, table: &str) -> Result<Vec<String>> {
    let clean_url = base_url.trim_end_matches('/');
    let sql = format!("SELECT DISTINCT tag FROM {} ORDER BY tag ASC", table);

    let client = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()?;

    let resp = client
        .get(format!("{}/exec", clean_url))
        .query(&[("query", sql.as_str())])
        .send()
        .context("Failed to connect to QuestDB HTTP API")?;

    if !resp.status().is_success() {
        let code = resp.status();
        let body = resp.text().unwrap_or_default();
        return Err(anyhow!("QuestDB error {}: {}", code, body));
    }

    let val: serde_json::Value = resp.json().context("Invalid JSON from QuestDB")?;
    let rows = val
        .get("dataset")
        .and_then(|v| v.as_array())
        .ok_or_else(|| anyhow!("QuestDB response missing 'dataset'"))?;

    let tags: Vec<String> = rows
        .iter()
        .filter_map(|r| r.as_array()?.first()?.as_str().map(|s| s.to_string()))
        .collect();

    Ok(tags)
}

/// Pull selected tags from QuestDB into a `StudioDataset`.
pub fn load_dataset_from_questdb(
    dataset_name: &str,
    base_url: &str,
    table: &str,
    tags: &[String],
    minutes_back: i64,
    sample_sec: u32,
) -> Result<StudioDataset> {
    if tags.is_empty() {
        return Err(anyhow!("Select at least one tag to fetch from QuestDB"));
    }
    let clean_url = base_url.trim_end_matches('/');
    let tag_list = tags
        .iter()
        .map(|t| format!("'{}'", t.replace('\'', "''")))
        .collect::<Vec<_>>()
        .join(", ");

    let sql = format!(
        "SELECT timestamp, tag, avg(value) AS val FROM {} WHERE tag IN ({}) AND timestamp > dateadd('m', -{}, now()) SAMPLE BY {}s FILL(PREV) ORDER BY timestamp ASC",
        table,
        tag_list,
        minutes_back.max(1),
        sample_sec.max(1)
    );

    let client = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .build()?;

    let resp = client
        .get(format!("{}/exec", clean_url))
        .query(&[("query", sql.as_str())])
        .send()
        .context("Failed to connect to QuestDB HTTP API")?;

    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().unwrap_or_default();
        return Err(anyhow!("QuestDB error {}: {}", status, body));
    }

    let json_val: serde_json::Value = resp.json().context("Invalid JSON response from QuestDB")?;
    let rows = json_val
        .get("dataset")
        .and_then(|v| v.as_array())
        .ok_or_else(|| anyhow!("QuestDB response missing 'dataset' array"))?;

    if rows.is_empty() {
        return Err(anyhow!("QuestDB returned 0 rows for selected tags/range"));
    }

    let mut ts_list: Vec<f64> = Vec::new();
    let mut t0_opt: Option<f64> = None;
    let mut col_data: Vec<Vec<f64>> = vec![Vec::new(); tags.len()];
    let mut last_vals = vec![0.0; tags.len()];
    let mut last_ts_str = String::new();

    for row in rows {
        let arr = match row.as_array() {
            Some(a) if a.len() >= 3 => a,
            _ => continue,
        };
        let ts_str = arr[0].as_str().unwrap_or_default();
        let tag_str = arr[1].as_str().unwrap_or_default();
        let val = arr[2].as_f64().unwrap_or(f64::NAN);
        if !val.is_finite() {
            continue;
        }

        if ts_str != last_ts_str {
            let t_sec = DateTime::parse_from_rfc3339(ts_str)
                .map(|dt| dt.timestamp() as f64 + (dt.timestamp_subsec_nanos() as f64) * 1e-9)
                .unwrap_or(ts_list.len() as f64 * sample_sec as f64);
            let t0 = *t0_opt.get_or_insert(t_sec);
            ts_list.push((t_sec - t0).max(0.0));
            for i in 0..tags.len() {
                col_data[i].push(last_vals[i]);
            }
            last_ts_str = ts_str.to_string();
        }

        if let Some(pos) = tags.iter().position(|t| t == tag_str) {
            last_vals[pos] = val;
            if let Some(slot) = col_data[pos].last_mut() {
                *slot = val;
            }
        }
    }

    let vectors = tags
        .iter()
        .zip(col_data.into_iter())
        .map(|(tag, values)| DataVector {
            name: tag.clone(),
            description: String::new(),
            units: String::new(),
            role: infer_role_from_tag(tag),
            formula: None,
            raw_values: values.clone(),
            values,
        })
        .collect();

    Ok(StudioDataset {
        name: dataset_name.to_string(),
        source: format!("QuestDB ({} @ {}s, last {}m)", table, sample_sec, minutes_back),
        start_epoch_sec: t0_opt,
        timestamps_sec: ts_list,
        vectors,
        slices: Vec::new(),
        interpolations: Vec::new(),
        vector_lists: Vec::new(),
        next_edit_id: 0,
    })
}

/// Load a CSV file (column 0 = ISO-8601 timestamp or seconds, remaining numeric columns = vectors).
pub fn load_dataset_from_csv(path: &Path) -> Result<StudioDataset> {
    let mut reader = csv::ReaderBuilder::new()
        .flexible(true)
        .from_path(path)
        .with_context(|| format!("Failed to open CSV: {}", path.display()))?;

    let headers: Vec<String> = reader
        .headers()
        .context("Missing CSV headers")?
        .iter()
        .map(|s| s.trim().to_string())
        .collect();

    if headers.len() < 2 {
        return Err(anyhow!("CSV must have at least 2 columns (timestamp + 1 vector)"));
    }

    let mut raw_rows: Vec<Vec<String>> = Vec::new();
    for rec in reader.records() {
        let r = rec?;
        if r.len() >= 2 {
            raw_rows.push(r.iter().map(|s| s.trim().to_string()).collect());
        }
    }
    if raw_rows.len() < 5 {
        return Err(anyhow!("CSV has fewer than 5 data rows"));
    }

    let mut timestamps_sec = Vec::with_capacity(raw_rows.len());
    let mut t0_opt: Option<f64> = None;
    let mut has_calendar_ts = false;

    for (idx, row) in raw_rows.iter().enumerate() {
        let s = &row[0];
        let parsed = if let Ok(v) = s.parse::<f64>() {
            v
        } else if let Some(epoch) = parse_clc_timestamp(s) {
            has_calendar_ts = true;
            epoch
        } else {
            idx as f64
        };
        let t0 = *t0_opt.get_or_insert(parsed);
        timestamps_sec.push((parsed - t0).max(0.0));
    }

    let mut vectors = Vec::new();
    for col_i in 1..headers.len() {
        let mut vals = Vec::with_capacity(raw_rows.len());
        let mut valid_count = 0usize;
        let mut last_valid = 0.0f64;

        for row in &raw_rows {
            if let Some(cell) = row.get(col_i) {
                if let Ok(v) = cell.parse::<f64>() {
                    if v.is_finite() {
                        last_valid = v;
                        valid_count += 1;
                    }
                }
            }
            vals.push(last_valid);
        }

        if valid_count >= raw_rows.len() / 2 {
            let name = headers[col_i].clone();
            vectors.push(DataVector {
                role: infer_role_from_tag(&name),
                name,
                description: String::new(),
                units: String::new(),
                formula: None,
                raw_values: vals.clone(),
                values: vals,
            });
        }
    }

    if vectors.is_empty() {
        return Err(anyhow!("No numeric vector columns found in CSV"));
    }

    let name = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("CSV_Dataset")
        .to_string();

    Ok(StudioDataset {
        name,
        source: format!("CSV: {}", path.display()),
        start_epoch_sec: if has_calendar_ts { t0_opt } else { None },
        timestamps_sec,
        vectors,
        slices: Vec::new(),
        interpolations: Vec::new(),
        vector_lists: Vec::new(),
        next_edit_id: 0,
    })
}

/// Auto-detect and load either an ASCII step-test collect (`.clc`) file or a standard `.csv`/`.txt` file.
pub fn load_dataset_from_file(path: &Path) -> Result<StudioDataset> {
    let is_clc_ext = path
        .extension()
        .and_then(|s| s.to_str())
        .map(|ext| ext.eq_ignore_ascii_case("clc"))
        .unwrap_or(false);
    if is_clc_ext {
        return load_dataset_from_clc(path);
    }

    // Content sniff in case a .txt file is actually an ASCII .CLC export
    if let Ok(head) = std::fs::read_to_string(path) {
        if head.lines().take(15).any(|l| l.trim().starts_with("==========")) {
            return load_dataset_from_clc(path);
        }
    }
    load_dataset_from_csv(path)
}

/// Parse an ASCII step-test collect (`.clc`) data file into a `StudioDataset`:
///   • Header: title, description, n_tags, tags_per_block, start_time, dt_tenths_sec, n_rows
///   • Tag table (`====` delimited): `TagName~~~Alias~~~Description~~~Units`
///   • Multi-block data (`====` delimited, typically 10 tags/block): `MM-DD-YYYY HH:MM:SS, val, G/B, ...`
///   • Drops trailing all-bad (`B` / `-9999`) sentinel rows and forward/back-fills isolated bad samples.
pub fn load_dataset_from_clc(path: &Path) -> Result<StudioDataset> {
    let raw = std::fs::read_to_string(path)
        .with_context(|| format!("Failed to read CLC file: {}", path.display()))?;

    let is_sep = |line: &str| {
        let t = line.trim();
        t.len() >= 10 && t.chars().all(|c| c == '=')
    };

    // Split file into sections delimited by `========...` separator lines.
    // Preserve blank lines inside Section 0 (header) so an empty Description line
    // never shifts `n_tags` / `tags_per_block` / `start_time` / `sample_time` indices!
    let mut sections: Vec<Vec<&str>> = Vec::new();
    let mut current: Vec<&str> = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if is_sep(trimmed) {
            sections.push(std::mem::take(&mut current));
        } else if trimmed.is_empty() {
            if sections.is_empty() {
                current.push("");
            }
        } else {
            current.push(trimmed);
        }
    }
    if !current.is_empty() {
        sections.push(current);
    }

    if sections.len() < 3 {
        return Err(anyhow!(
            "Invalid .CLC format: expected header, tag table, and at least one data block"
        ));
    }

    // --- Section 0: Header ---
    let header = &sections[0];
    let title = header
        .iter()
        .map(|s| s.trim())
        .find(|s| !s.is_empty())
        .map(|s| s.to_string())
        .unwrap_or_else(|| {
            path.file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("CLC_Dataset")
                .to_string()
        });
    // Locate the date/time start-timestamp line robustly (must contain ':' so plain integers like n_tags aren't matched);
    // the line immediately following it holds the plant sample interval in seconds (e.g. 20).
    let ts_line_idx = header
        .iter()
        .position(|s| {
            let t = s.trim();
            t.contains(':') && parse_clc_timestamp(t).is_some()
        });
    let header_start_epoch = ts_line_idx.and_then(|i| parse_clc_timestamp(header[i].trim()));
    let header_dt_sec: Option<f64> = ts_line_idx
        .and_then(|i| header.get(i + 1))
        .and_then(|s| s.trim().parse::<f64>().ok())
        .filter(|&v| v.is_finite() && v > 0.0)
        .or_else(|| {
            header
                .get(5)
                .and_then(|s| s.trim().parse::<f64>().ok())
                .filter(|&v| v.is_finite() && v > 0.0)
        });
    let header_tags_per_block: usize = ts_line_idx
        .and_then(|i| i.checked_sub(1))
        .and_then(|i| header.get(i))
        .and_then(|s| s.trim().parse::<usize>().ok())
        .or_else(|| header.get(3).and_then(|s| s.trim().parse::<usize>().ok()))
        .unwrap_or(10)
        .max(1);

    // --- Section 1: Tag Metadata (`Tag~~~Alias~~~Description~~~Units`) ---
    // Always trust the actual tag metadata list in Section 1 (never truncate via a shifted header count).
    let tag_lines = &sections[1];
    let n_tags = tag_lines.len();
    if n_tags == 0 {
        return Err(anyhow!("No tags found in .CLC tag metadata section"));
    }

    struct ClcTagMeta {
        name: String,
        description: String,
        units: String,
    }
    let mut metas = Vec::with_capacity(n_tags);
    for line in tag_lines {
        let parts: Vec<&str> = line.split("~~~").collect();
        let name = parts.first().map(|s| s.trim()).unwrap_or("").to_string();
        let desc = parts.get(2).map(|s| s.trim()).unwrap_or("").to_string();
        let units = parts.get(3).map(|s| s.trim()).unwrap_or("").to_string();
        metas.push(ClcTagMeta {
            name: if name.is_empty() {
                format!("Tag_{}", metas.len() + 1)
            } else {
                name
            },
            description: desc,
            units,
        });
    }

    // --- Sections 2..: Data Blocks (ignore trailing non-CSV footer sections) ---
    let data_blocks: Vec<&Vec<&str>> = sections[2..]
        .iter()
        .filter(|blk| blk.first().is_some_and(|l| l.contains(',')))
        .collect();
    if data_blocks.is_empty() {
        return Err(anyhow!("CLC file contains no valid data blocks"));
    }
    let n_rows = data_blocks.iter().map(|b| b.len()).min().unwrap_or(0);
    if n_rows < 2 {
        return Err(anyhow!("CLC data blocks contain fewer than 2 rows"));
    }

    // Build timeline anchored at Header Start Time with Header Sample Time (seconds).
    // (In accelerated simulator .clc exports, wall-clock row timestamps may be 10x accelerated
    //  while header holds the true plant sample period, e.g. 20s.)
    let row0_epoch = data_blocks[0]
        .first()
        .and_then(|l| l.split(',').next())
        .and_then(|s| parse_clc_timestamp(s.trim()));
    let start_epoch_sec = header_start_epoch.or(row0_epoch);

    let mut timestamps_sec = Vec::with_capacity(n_rows);
    if let Some(dt_sec) = header_dt_sec {
        for row_i in 0..n_rows {
            timestamps_sec.push(row_i as f64 * dt_sec);
        }
    } else {
        let mut t0_opt: Option<f64> = None;
        for (row_i, line) in data_blocks[0].iter().take(n_rows).enumerate() {
            let ts_field = line.split(',').next().unwrap_or("").trim();
            let parsed = parse_clc_timestamp(ts_field).unwrap_or(row_i as f64);
            let t0 = *t0_opt.get_or_insert(parsed);
            timestamps_sec.push((parsed - t0).max(0.0));
        }
    }

    // Parse values & quality flags across all blocks.
    // Auto-detect each block's tag count from its CSV column count `(fields - 1) / 2`
    // (falling back to `header_tags_per_block`) so non-10 block widths never drop tags.
    let mut raw_values: Vec<Vec<Option<f64>>> = vec![vec![None; n_rows]; n_tags];
    let mut row_has_any_good = vec![false; n_rows];
    let mut bad_sample_count = 0usize;
    let mut tag_offset = 0usize;

    for block_lines in &data_blocks {
        if tag_offset >= n_tags {
            break;
        }
        let detected_cols = block_lines
            .first()
            .map(|l| l.split(',').count().saturating_sub(1) / 2)
            .filter(|&c| c > 0)
            .unwrap_or(header_tags_per_block);
        let blk_tags = (n_tags - tag_offset).min(detected_cols);

        for (row_i, line) in block_lines.iter().take(n_rows).enumerate() {
            let mut fields = line.split(',');
            let _ts = fields.next(); // timestamp already parsed from block 0
            for local_j in 0..blk_tags {
                let val_str = fields.next().map(|s| s.trim()).unwrap_or("");
                let qual_str = fields.next().map(|s| s.trim()).unwrap_or("G");
                let is_good = qual_str.is_empty()
                    || qual_str.eq_ignore_ascii_case("G")
                    || qual_str.eq_ignore_ascii_case("GOOD");
                if is_good {
                    if let Ok(v) = val_str.parse::<f64>() {
                        if v.is_finite() {
                            raw_values[tag_offset + local_j][row_i] = Some(v);
                            row_has_any_good[row_i] = true;
                            continue;
                        }
                    }
                }
                bad_sample_count += 1;
            }
        }
        tag_offset += blk_tags;
    }

    // Drop trailing all-bad sentinel rows (e.g., `-9999.00,B` at end of step-test .clc files)
    let mut clean_rows = n_rows;
    while clean_rows > 0 && !row_has_any_good[clean_rows - 1] {
        clean_rows -= 1;
    }
    if clean_rows < 2 {
        return Err(anyhow!("CLC file contains no valid (Good quality) data rows"));
    }
    timestamps_sec.truncate(clean_rows);

    // Fill any isolated interior bad-quality values by forward-fill (and backfill for leading bad)
    let mut vectors = Vec::with_capacity(n_tags);
    for (tag_i, meta) in metas.into_iter().enumerate() {
        let slice = &raw_values[tag_i][..clean_rows];
        let first_good = slice.iter().flatten().copied().next().unwrap_or(0.0);
        let mut last_good = first_good;
        let mut vals = Vec::with_capacity(clean_rows);
        for opt in slice {
            if let Some(v) = opt {
                last_good = *v;
            }
            vals.push(last_good);
        }
        vectors.push(DataVector {
            role: infer_role_from_tag(&meta.name),
            name: meta.name,
            description: meta.description,
            units: meta.units,
            formula: None,
            raw_values: vals.clone(),
            values: vals,
        });
    }

    let trimmed_tail = n_rows - clean_rows;
    let source = if trimmed_tail > 0 || bad_sample_count > 0 {
        format!(
            "Step-Test Collect (.clc): {} ({} trailing bad row(s) dropped)",
            path.file_name().and_then(|s| s.to_str()).unwrap_or("file.clc"),
            trimmed_tail
        )
    } else {
        format!(
            "Step-Test Collect (.clc): {}",
            path.file_name().and_then(|s| s.to_str()).unwrap_or("file.clc")
        )
    };

    Ok(StudioDataset {
        name: title,
        source,
        start_epoch_sec,
        timestamps_sec,
        vectors,
        slices: Vec::new(),
        interpolations: Vec::new(),
        vector_lists: Vec::new(),
        next_edit_id: 0,
    })
}

fn parse_clc_timestamp(s: &str) -> Option<f64> {
    if let Ok(v) = s.parse::<f64>() {
        return Some(v);
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        return Some(dt.timestamp() as f64 + (dt.timestamp_subsec_nanos() as f64) * 1e-9);
    }
    for fmt in [
        "%m-%d-%Y %H:%M:%S%.f",
        "%m-%d-%Y %H:%M:%S",
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%d %H:%M:%S",
        "%d-%m-%Y %H:%M:%S",
        "%m/%d/%Y %H:%M:%S",
    ] {
        if let Ok(ndt) = chrono::NaiveDateTime::parse_from_str(s, fmt) {
            return Some(
                ndt.and_utc().timestamp() as f64
                    + (ndt.and_utc().timestamp_subsec_nanos() as f64) * 1e-9,
            );
        }
    }
    None
}

/// Generate a realistic coupled 2-MV + 1-DV → 2-CV step-test dataset matching the default Master Model
/// (`Reflux`, `Steam`, `Feed_Flow` → `Top_Comp`, `Btm_Temp`), including a simulated bad-data period
/// so you can immediately exercise vector math, bad-data slicing, and Multi-TTSS Subspace + FIR.
#[allow(dead_code)]
pub fn generate_coupled_mimo_dataset(sample_time: f64) -> StudioDataset {
    let dt = sample_time.max(1.0);
    let n = 400; // ~66 min at Ts=10s
    let mut ts = Vec::with_capacity(n);

    // Independent multi-step excitations (uncorrelated so MISO separates all 3 inputs cleanly!)
    let mut reflux = vec![80.0; n];
    let mut steam = vec![50.0; n];
    let mut feed = vec![140.0; n];

    for k in 0..n {
        ts.push(k as f64 * dt);
        reflux[k] = if k < 25 { 80.0 }
            else if k < 90 { 92.0 }
            else if k < 170 { 72.0 }
            else if k < 260 { 86.0 }
            else if k < 330 { 76.0 }
            else { 84.0 };

        steam[k] = if k < 55 { 50.0 }
            else if k < 130 { 58.0 }
            else if k < 210 { 44.0 }
            else if k < 290 { 54.0 }
            else if k < 360 { 46.0 }
            else { 50.0 };

        feed[k] = if k < 105 { 140.0 }
            else if k < 195 { 155.0 }
            else if k < 280 { 130.0 }
            else { 145.0 };
    }

    // True coupled FOPDT plant (matches StudioModel::default() physics):
    //   Top_Comp <- Reflux (+0.18, τ=70, θ=20), Steam (-0.25, τ=50, θ=10), Feed (-0.08, τ=60, θ=20)
    //   Btm_Temp <- Reflux (-0.35, τ=60, θ=10), Steam (+0.90, τ=40, θ=10), Feed (-0.12, τ=50, θ=10)
    let sim_channel = |u: &[f64], u0: f64, gain: f64, tau: f64, theta: f64| -> Vec<f64> {
        let d = (theta / dt).round() as usize;
        let a = 1.0 - (-dt / tau).exp();
        let mut x = 0.0;
        let mut out = Vec::with_capacity(n);
        for k in 0..n {
            let u_del = u[k.saturating_sub(d)] - u0;
            x += a * (gain * u_del - x);
            out.push(x);
        }
        out
    };

    let c0_r = sim_channel(&reflux, 80.0, 0.18, 70.0, 20.0);
    let c0_s = sim_channel(&steam, 50.0, -0.25, 50.0, 10.0);
    let c0_f = sim_channel(&feed, 140.0, -0.08, 60.0, 20.0);

    let c1_r = sim_channel(&reflux, 80.0, -0.35, 60.0, 10.0);
    let c1_s = sim_channel(&steam, 50.0, 0.90, 40.0, 10.0);
    let c1_f = sim_channel(&feed, 140.0, -0.12, 50.0, 10.0);

    let mut top_comp = Vec::with_capacity(n);
    let mut btm_temp = Vec::with_capacity(n);
    let mut rng: u64 = 0xD1B54A32D192ED03;

    for k in 0..n {
        rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1);
        let n0 = (((rng >> 33) as f64) / (u32::MAX as f64) - 0.5) * 0.08;
        rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1);
        let n1 = (((rng >> 33) as f64) / (u32::MAX as f64) - 0.5) * 0.12;

        // Inject a brief simulated analyzer upset around k=225..238 to demonstrate Exclude Slices!
        let bad_upset = if (225..238).contains(&k) { 4.5 } else { 0.0 };

        top_comp.push(96.0 + c0_r[k] + c0_s[k] + c0_f[k] + n0 + bad_upset);
        btm_temp.push(125.0 + c1_r[k] + c1_s[k] + c1_f[k] + n1);
    }

    StudioDataset {
        name: "StepTest_Demo".to_string(),
        source: "Synthetic 2×2+DV Coupled Plant (with analyzer upset at 2250–2380s)".to_string(),
        start_epoch_sec: None,
        timestamps_sec: ts,
        vectors: vec![
            DataVector { name: "Reflux".into(), description: "Overhead Reflux Flow SP".into(), units: "m3/h".into(), role: VectorRole::Mv, formula: None, raw_values: reflux.clone(), values: reflux },
            DataVector { name: "Steam".into(), description: "Reboiler Steam Flow SP".into(), units: "t/h".into(), role: VectorRole::Mv, formula: None, raw_values: steam.clone(), values: steam },
            DataVector { name: "Feed_Flow".into(), description: "Column Feed Rate".into(), units: "m3/h".into(), role: VectorRole::Dv, formula: None, raw_values: feed.clone(), values: feed },
            DataVector { name: "Top_Comp".into(), description: "Top Product Composition".into(), units: "mol%".into(), role: VectorRole::Cv, formula: None, raw_values: top_comp.clone(), values: top_comp },
            DataVector { name: "Btm_Temp".into(), description: "Bottom Tray Temperature".into(), units: "degC".into(), role: VectorRole::Cv, formula: None, raw_values: btm_temp.clone(), values: btm_temp },
        ],
        slices: vec![DataSlice {
            name: "Analyzer Upset".to_string(),
            start_sec: 2230.0,
            end_sec: 2420.0,
            kind: SliceKind::ExcludeBad,
            enabled: true,
            vector_names: Vec::new(),
        }],
        interpolations: Vec::new(),
        vector_lists: Vec::new(),
        next_edit_id: 0,
    }
}

fn infer_role_from_tag(tag: &str) -> VectorRole {
    let lower = tag.to_ascii_lowercase();
    if lower.ends_with(":sp") || lower.ends_with("_sp") || lower.contains("bias") {
        VectorRole::Mv
    } else if lower.contains("feed") || lower.contains("_dv") || lower.ends_with(":dv") {
        VectorRole::Dv
    } else if lower.ends_with(":pv")
        || lower.ends_with("_pv")
        || lower.ends_with(":op")
        || lower.ends_with("_op")
        || lower.ends_with("_pf")
    {
        VectorRole::Cv
    } else {
        VectorRole::Unused
    }
}

struct ActiveInputSpec {
    input_idx: usize,
    name: String,
    constraint: GainConstraint,
}

struct MisoSegment {
    t: Vec<f64>,
    y: Vec<f64>,
    u: Vec<Vec<f64>>, // [input_idx][sample_idx]
}

struct NormalEquations {
    xtx: DMatrix<f64>,
    xty: DVector<f64>,
    n_obs: usize,
    scale: f64,
}

/// Run a Multi-TTSS Identification Case across all selected datasets & clean slices.
/// Produces a full candidate bank per active CV:
///   • Subspace [Unc] & [Con] for each Subspace TTSS horizon (e.g. 45, 90, 120 min)
///   • FIR [Unc] & [Con] for each FIR TTSS horizon
#[allow(dead_code)]
pub fn run_identification_case(
    case: &IdCase,
    master: &StudioModel,
    datasets: &[StudioDataset],
) -> Result<Vec<CaseCvBankResult>> {
    run_identification_case_with_progress(case, master, datasets, |_, _, _| {})
}

/// Same as `run_identification_case`, reporting `(completed_steps, total_steps, label)` as each trial finishes
/// so the UI can show a smooth non-blocking progress bar & spinner.
pub fn run_identification_case_with_progress<F>(
    case: &IdCase,
    master: &StudioModel,
    datasets: &[StudioDataset],
    mut on_progress: F,
) -> Result<Vec<CaseCvBankResult>>
where
    F: FnMut(usize, usize, String),
{
    if case.dataset_indices.is_empty() {
        return Err(anyhow!("Select at least one Dataset for this Case"));
    }
    if !case.run_subspace && !case.run_fir {
        return Err(anyhow!("Enable at least one model family (Subspace or FIR)"));
    }
    if !case.run_unconstrained && !case.run_constrained {
        return Err(anyhow!("Enable at least Unconstrained or Constrained identification"));
    }

    // Gather enabled Subspace & FIR Parameter Trials
    let sub_trials: Vec<SubspaceTrial> = if case.run_subspace {
        case.subspace_trials
            .iter()
            .filter(|t| t.enabled && t.ttss_min > 0.05)
            .cloned()
            .collect()
    } else {
        Vec::new()
    };
    let fir_trials: Vec<FirTrial> = if case.run_fir {
        case.fir_trials
            .iter()
            .filter(|t| t.enabled && t.ttss_min > 0.05)
            .cloned()
            .collect()
    } else {
        Vec::new()
    };
    if sub_trials.is_empty() && fir_trials.is_empty() {
        return Err(anyhow!(
            "Enable at least one Subspace or FIR trial in the Parameter Trials tab."
        ));
    }

    let primary_epoch = case
        .dataset_indices
        .first()
        .and_then(|&di| datasets.get(di))
        .and_then(|ds| ds.start_epoch_sec);
    let mut bank_results = Vec::new();

    let active_dep_count = case
        .dependents
        .iter()
        .enumerate()
        .filter(|(i, _)| case.active_dependents.get(*i).copied().unwrap_or(false))
        .count()
        .max(1);
    let unc_mult = usize::from(case.run_unconstrained);
    let con_mult = usize::from(case.run_constrained);
    let est_per_dep = (sub_trials.len() + fir_trials.len()) * (unc_mult + con_mult).max(1);
    let total_steps = (active_dep_count * est_per_dep).max(1);
    let mut done_steps = 0usize;
    on_progress(0, total_steps, "Resampling anti-aliased segments...".to_string());

    for (dep_i, dep_name) in case.dependents.iter().enumerate() {
        if !case.active_dependents.get(dep_i).copied().unwrap_or(false) {
            continue;
        }

        // Gather active Independents and their optional Gain Constraints (blank = Free, 0 = Exclude, number = Fixed K_ss)
        let mut active_inputs: Vec<ActiveInputSpec> = Vec::new();
        for (ind_j, ind_name) in case.independents.iter().enumerate() {
            let ind_on = case.active_independents.get(ind_j).copied().unwrap_or(false);
            if !ind_on {
                continue;
            }
            let raw_con = case
                .gain_constraints
                .get(dep_i)
                .and_then(|r| r.get(ind_j))
                .map(|s| s.as_str())
                .unwrap_or("");
            let con = GainConstraint::parse(raw_con).ok_or_else(|| {
                anyhow!(
                    "Invalid gain constraint '{}' for ({} <- {}). Use blank, 0, a number (e.g. 1.25), +, or -.",
                    raw_con,
                    dep_name,
                    ind_name
                )
            })?;
            if con.is_active() {
                active_inputs.push(ActiveInputSpec {
                    input_idx: ind_j,
                    name: ind_name.clone(),
                    constraint: con,
                });
            }
        }

        if active_inputs.is_empty() {
            continue;
        }

        let is_integrating = case.dependent_is_ramp.get(dep_i).copied().unwrap_or(false);
        let dep_transform = case
            .dependent_transforms
            .get(dep_name)
            .cloned()
            .or_else(|| {
                master
                    .cvs
                    .iter()
                    .find(|c| c.name == *dep_name)
                    .map(|c| c.transform.clone())
            })
            .unwrap_or_default();
        let has_any_constraint = active_inputs.iter().any(|inp| inp.constraint.is_constrained());
        let dep_vec_name = dep_name.as_str();
        let input_vec_names: Vec<&str> = active_inputs
            .iter()
            .map(|inp| inp.name.as_str())
            .collect();

        // Cache anti-aliased segments per unique trial dt_ms (transformed + rate-differenced for Integrating/Ramp CVs)
        // and differenced normal equations per (dt_ms, n_steps)!
        let mut fit_seg_cache: HashMap<u64, Vec<MisoSegment>> = HashMap::new();
        let mut eq_cache: HashMap<(u64, usize), NormalEquations> = HashMap::new();

        let all_grids: Vec<(f64, usize)> = sub_trials
            .iter()
            .map(|t| (t.dt_sec(), t.coeffs.clamp(8, 240)))
            .chain(fir_trials.iter().map(|t| (t.dt_sec(), t.coeffs.clamp(8, 240))))
            .collect();

        for (dt_trial, n_steps) in all_grids {
            let dt_key = (dt_trial * 1000.0).round() as u64;
            if !fit_seg_cache.contains_key(&dt_key) {
                if let Ok(mut segs) = extract_miso_segments(
                    datasets,
                    &case.dataset_indices,
                    dep_vec_name,
                    &input_vec_names,
                    dt_trial,
                ) {
                    if dep_transform.is_active() {
                        for seg in &mut segs {
                            for y in &mut seg.y {
                                *y = dep_transform.forward(*y);
                            }
                        }
                    }
                    if is_integrating {
                        let rate_segs = build_rate_segments(&segs, dt_trial);
                        if !rate_segs.is_empty() {
                            fit_seg_cache.insert(dt_key, rate_segs);
                        }
                    } else {
                        fit_seg_cache.insert(dt_key, segs);
                    }
                }
            }
            if !eq_cache.contains_key(&(dt_key, n_steps)) {
                if let Some(segs) = fit_seg_cache.get(&dt_key) {
                    if let Ok(eq) = build_differenced_normal_equations(segs, active_inputs.len(), n_steps) {
                        eq_cache.insert((dt_key, n_steps), eq);
                    }
                }
            }
        }

        let mut candidates: Vec<CandidateModelResult> = Vec::new();

        // Helper: if Dependent is Integrating, integrate rate step curves (EU/min) -> ramp step curves (EU).
        // Keep `measured` / `predicted` / `r2` on the drift-free Rate dY/dt (EU/min) signal.
        let finalize_candidate = |mut cand: CandidateModelResult, dt_trial: f64| -> CandidateModelResult {
            if !is_integrating {
                return cand;
            }
            let dt_min = (dt_trial / 60.0).max(1e-6);
            for curve in &mut cand.curves {
                let rate_ss = curve.step_curve.last().copied().unwrap_or(0.0);
                let mut acc = 0.0;
                for v in &mut curve.step_curve {
                    acc += *v * dt_min;
                    *v = acc;
                }
                curve.steady_state_gain = rate_ss; // Steady-state ramp rate in EU/min per unit input
                curve.is_integrating = true;
            }
            cand.is_integrating = true;
            cand.label = format!("{} [RAMP]", cand.label);
            cand
        };

        // --- 1. SUBSPACE TRIALS (Unconstrained + Constrained) ---
        for trial in &sub_trials {
            let n_steps = trial.coeffs.clamp(8, 240);
            let dt_trial = trial.dt_sec();
            let dt_key = (dt_trial * 1000.0).round() as u64;
            let (Some(segments), Some(eq)) = (fit_seg_cache.get(&dt_key), eq_cache.get(&(dt_key, n_steps))) else {
                continue;
            };

            if case.run_unconstrained {
                on_progress(
                    done_steps,
                    total_steps,
                    format!("{} — Subspace {:.0}m [Unc]", dep_name, trial.ttss_min),
                );
                if let Ok(cand) = identify_subspace_candidate(
                    &active_inputs,
                    segments,
                    eq,
                    trial.ttss_min,
                    dt_trial,
                    n_steps,
                    primary_epoch,
                    trial.max_order,
                    case.subspace_order,
                    false,
                ) {
                    candidates.push(finalize_candidate(cand, dt_trial));
                }
                done_steps += 1;
            }
            if case.run_constrained && has_any_constraint {
                on_progress(
                    done_steps,
                    total_steps,
                    format!("{} — Subspace {:.0}m [Con]", dep_name, trial.ttss_min),
                );
                if let Ok(cand) = identify_subspace_candidate(
                    &active_inputs,
                    segments,
                    eq,
                    trial.ttss_min,
                    dt_trial,
                    n_steps,
                    primary_epoch,
                    trial.max_order,
                    case.subspace_order,
                    true,
                ) {
                    candidates.push(finalize_candidate(cand, dt_trial));
                }
                done_steps += 1;
            }
        }

        // --- 2. FIR TRIALS (Unconstrained + Constrained) ---
        for trial in &fir_trials {
            let n_steps = trial.coeffs.clamp(8, 240);
            let dt_trial = trial.dt_sec();
            let dt_key = (dt_trial * 1000.0).round() as u64;
            let (Some(segments), Some(eq)) = (fit_seg_cache.get(&dt_key), eq_cache.get(&(dt_key, n_steps))) else {
                continue;
            };
            let fir_lam = trial.smoothing.max(1e-4);

            if case.run_unconstrained {
                on_progress(
                    done_steps,
                    total_steps,
                    format!("{} — FIR {:.0}m [Unc]", dep_name, trial.ttss_min),
                );
                if let Ok(cand) = identify_fir_candidate(
                    &active_inputs,
                    segments,
                    eq,
                    trial.ttss_min,
                    dt_trial,
                    n_steps,
                    primary_epoch,
                    fir_lam,
                    false,
                ) {
                    candidates.push(finalize_candidate(cand, dt_trial));
                }
                done_steps += 1;
            }
            if case.run_constrained && has_any_constraint {
                on_progress(
                    done_steps,
                    total_steps,
                    format!("{} — FIR {:.0}m [Con]", dep_name, trial.ttss_min),
                );
                if let Ok(cand) = identify_fir_candidate(
                    &active_inputs,
                    segments,
                    eq,
                    trial.ttss_min,
                    dt_trial,
                    n_steps,
                    primary_epoch,
                    fir_lam,
                    true,
                ) {
                    candidates.push(finalize_candidate(cand, dt_trial));
                }
                done_steps += 1;
            }
        }

        if candidates.is_empty() {
            return Err(anyhow!(
                "No candidate models converged for Dependent '{}' — check TTSS horizons vs. dataset duration",
                dep_name
            ));
        }

        // Auto-select the candidate with the highest R² as the default highlight
        let best_idx = candidates
            .iter()
            .enumerate()
            .max_by(|(_, a), (_, b)| a.r2.partial_cmp(&b.r2).unwrap_or(std::cmp::Ordering::Equal))
            .map(|(i, _)| i)
            .unwrap_or(0);

        bank_results.push(CaseCvBankResult {
            cv_idx: dep_i,
            cv_name: dep_name.clone(),
            candidates,
            selected_candidate: best_idx,
        });
    }

    if bank_results.is_empty() {
        return Err(anyhow!(
            "No active Dependent × Independent pairs were identified. Add at least one Dependent and one Independent."
        ));
    }

    Ok(bank_results)
}

fn extract_miso_segments(
    datasets: &[StudioDataset],
    ds_indices: &[usize],
    cv_vec_name: &str,
    input_vec_names: &[&str],
    dt: f64,
) -> Result<Vec<MisoSegment>> {
    let mut segments = Vec::new();
    let mut time_offset = 0.0;

    for &ds_idx in ds_indices {
        let Some(ds) = datasets.get(ds_idx) else {
            continue;
        };
        if ds.find_vector(cv_vec_name).is_none() {
            return Err(anyhow!(
                "Dataset '{}' does not contain CV vector '{}'",
                ds.name,
                cv_vec_name
            ));
        }
        for &in_name in input_vec_names {
            if ds.find_vector(in_name).is_none() {
                return Err(anyhow!(
                    "Dataset '{}' does not contain input vector '{}'",
                    ds.name,
                    in_name
                ));
            }
        }

        // Apply ALL Global slices + any Vector-Scoped slice matching this Dependent or any active Independent!
        let mut active_vec_names: Vec<&str> = Vec::with_capacity(1 + input_vec_names.len());
        active_vec_names.push(cv_vec_name);
        active_vec_names.extend_from_slice(input_vec_names);

        for (t_start, t_end) in ds.valid_time_intervals_for_vectors(&active_vec_names) {
            if t_end - t_start < 4.0 * dt {
                continue;
            }
            let Some((t_grid, y_grid)) = ds.resample_vector_anti_aliased(cv_vec_name, t_start, t_end, dt) else {
                continue;
            };
            let mut u_grids = Vec::with_capacity(input_vec_names.len());
            let mut ok = true;
            for &in_name in input_vec_names {
                if let Some((_, ug)) = ds.resample_vector_anti_aliased(in_name, t_start, t_end, dt) {
                    if ug.len() == y_grid.len() {
                        u_grids.push(ug);
                    } else {
                        ok = false;
                        break;
                    }
                } else {
                    ok = false;
                    break;
                }
            }
            if ok && y_grid.len() >= 6 {
                let shifted_t: Vec<f64> = t_grid.iter().map(|&t| t + time_offset).collect();
                segments.push(MisoSegment {
                    t: shifted_t,
                    y: y_grid,
                    u: u_grids,
                });
            }
        }
        time_offset += ds.duration_sec() + 60.0;
    }

    if segments.is_empty() {
        return Err(anyhow!(
            "No valid samples remain after applying dataset Include/Exclude slices"
        ));
    }
    Ok(segments)
}

/// Build unregularized differenced normal equations `(X^T X, X^T y)` for `m` inputs & horizon `n_steps`.
fn build_differenced_normal_equations(
    segments: &[MisoSegment],
    m: usize,
    n_steps: usize,
) -> Result<NormalEquations> {
    let n_params = m * n_steps;
    let mut xtx = DMatrix::<f64>::zeros(n_params, n_params);
    let mut xty = DVector::<f64>::zeros(n_params);
    let mut n_obs = 0usize;

    for seg in segments {
        let len = seg.y.len();
        if len <= 2 {
            continue;
        }
        let dy: Vec<f64> = (1..len).map(|k| seg.y[k] - seg.y[k - 1]).collect();
        let du: Vec<Vec<f64>> = (0..m)
            .map(|j| (1..len).map(|k| seg.u[j][k] - seg.u[j][k - 1]).collect())
            .collect();

        let start_k = if dy.len() > n_steps + 10 { n_steps } else { 1 };
        let mut phi = vec![0.0; n_params];

        for k in start_k..dy.len() {
            for j in 0..m {
                let base = j * n_steps;
                for lag in 0..n_steps {
                    phi[base + lag] = if k >= lag { du[j][k - lag] } else { 0.0 };
                }
            }
            let target = dy[k];
            for a in 0..n_params {
                let pa = phi[a];
                if pa.abs() < 1e-15 {
                    continue;
                }
                xty[a] += pa * target;
                for b in a..n_params {
                    let pb = phi[b];
                    if pb.abs() > 1e-15 {
                        xtx[(a, b)] += pa * pb;
                    }
                }
            }
            n_obs += 1;
        }
    }

    if n_obs < 4 {
        return Err(anyhow!("Too few valid samples ({}) for horizon N={}", n_obs, n_steps));
    }

    for a in 0..n_params {
        for b in (a + 1)..n_params {
            xtx[(b, a)] = xtx[(a, b)];
        }
    }

    let scale = (xtx.trace() / (n_params as f64)).max(1e-6);
    Ok(NormalEquations {
        xtx,
        xty,
        n_obs,
        scale,
    })
}

/// Add unit-invariant per-channel 2nd-difference step smoothness (1st-difference on impulse `h`) + tail settling + ridge.
fn regularized_fir_hessian(
    eq: &NormalEquations,
    m: usize,
    n_steps: usize,
    smoothness_lambda: f64,
) -> DMatrix<f64> {
    let mut p = eq.xtx.clone();

    for j in 0..m {
        let base = j * n_steps;
        // Per-channel diagonal energy makes smoothness & tail penalties 100% invariant to input engineering units!
        let chan_trace: f64 = (0..n_steps).map(|l| eq.xtx[(base + l, base + l)]).sum();
        let chan_scale = (chan_trace / (n_steps.max(1) as f64)).max(1e-6 * eq.scale);
        let lam = smoothness_lambda * chan_scale * 0.05;
        let ridge = 1e-5 * chan_scale;

        for l in 0..n_steps {
            p[(base + l, base + l)] += ridge;
        }
        for l in 1..n_steps {
            let i0 = base + l - 1;
            let i1 = base + l;
            p[(i0, i0)] += lam;
            p[(i1, i1)] += lam;
            p[(i0, i1)] -= lam;
            p[(i1, i0)] -= lam;
        }
        // Tail settling: gently damp the final 10% of impulse weights toward zero so the step curve finishes flat
        let tail_start = ((n_steps as f64) * 0.90).floor() as usize;
        for l in tail_start..n_steps {
            let frac = (l - tail_start + 1) as f64 / (n_steps - tail_start).max(1) as f64;
            p[(base + l, base + l)] += 2.0 * frac * lam;
        }
    }
    p
}

/// Format TTSS minutes cleanly for model bank badges (e.g. "45m", "90m", "3.5m").
fn fmt_ttss(ttss_min: f64) -> String {
    if (ttss_min - ttss_min.round()).abs() < 1e-2 {
        format!("{:.0}m", ttss_min.round())
    } else {
        format!("{:.1}m", ttss_min)
    }
}

/// MISO Regularized Differenced FIR — Unconstrained (SVD) or Gain/Sign-Constrained (Clarabel QP).
#[allow(clippy::too_many_arguments)]
fn identify_fir_candidate(
    inputs: &[ActiveInputSpec],
    segments: &[MisoSegment],
    eq: &NormalEquations,
    ttss_min: f64,
    dt_sec: f64,
    n_steps: usize,
    start_epoch_sec: Option<f64>,
    smoothness_lambda: f64,
    constrained: bool,
) -> Result<CandidateModelResult> {
    let m = inputs.len();
    let n_params = m * n_steps;
    let p_mat = regularized_fir_hessian(eq, m, n_steps, smoothness_lambda);

    let h_vec = if !constrained {
        p_mat
            .svd(true, true)
            .solve(&eq.xty, 1e-10)
            .map_err(|e| anyhow!("MISO FIR solve failed: {}", e))?
    } else {
        // Build Clarabel equality (FixedGain: Σ h_{j,l} = K_fixed) and optional inequality (+ / -) constraints
        let mut eq_triplets: Vec<(usize, usize, f64)> = Vec::new();
        let mut eq_rhs: Vec<f64> = Vec::new();
        let mut ineq_triplets: Vec<(usize, usize, f64)> = Vec::new();
        let mut ineq_row = 0usize;
        for (j, inp) in inputs.iter().enumerate() {
            let base = j * n_steps;
            match inp.constraint {
                GainConstraint::FixedGain(k_fixed) => {
                    let r = eq_rhs.len();
                    for l in 0..n_steps {
                        eq_triplets.push((r, base + l, 1.0));
                    }
                    eq_rhs.push(k_fixed);
                }
                GainConstraint::Positive => {
                    for l in 0..n_steps {
                        ineq_triplets.push((ineq_row, base + l, -1.0));
                        ineq_row += 1;
                    }
                }
                GainConstraint::Negative => {
                    for l in 0..n_steps {
                        ineq_triplets.push((ineq_row, base + l, 1.0));
                        ineq_row += 1;
                    }
                }
                _ => {}
            }
        }
        let x = solve_dense_qp_triplets(
            &p_mat,
            &eq.xty,
            n_params,
            &eq_triplets,
            &eq_rhs,
            ineq_row,
            &ineq_triplets,
        )?;
        DVector::from_vec(x)
    };

    let mut step_curves: Vec<Vec<f64>> = Vec::with_capacity(m);
    for j in 0..m {
        let base = j * n_steps;
        let mut s = Vec::with_capacity(n_steps);
        let mut acc = 0.0;
        for l in 0..n_steps {
            acc += h_vec[base + l];
            s.push(acc);
        }
        step_curves.push(s);
    }

    let (times, measured, predicted, segment_lengths, r2, rmse) =
        simulate_step_curves_on_segments(segments, &step_curves);
    let curves = inputs
        .iter()
        .enumerate()
        .map(|(j, inp)| IdentifiedInputCurve {
            input_idx: inp.input_idx,
            input_name: inp.name.clone(),
            constraint: inp.constraint,
            steady_state_gain: step_curves[j].last().copied().unwrap_or(0.0),
            is_integrating: false,
            step_curve: step_curves[j].clone(),
            fopdt_params: None,
        })
        .collect();

    let tag = if constrained { "Con" } else { "Unc" };
    Ok(CandidateModelResult {
        label: format!("FIR {} ({}c) [{}]", fmt_ttss(ttss_min), n_steps, tag),
        family: ModelFamily::Fir,
        ttss_min,
        dt_sec,
        is_integrating: false,
        horizon_steps: n_steps,
        constrained,
        state_order: None,
        r2,
        rmse,
        n_samples: eq.n_obs,
        start_epoch_sec,
        segment_lengths,
        times,
        measured,
        predicted,
        curves,
    })
}

/// Predictor-Based / Ho-Kalman Subspace Identification (Multi-Input Block-Hankel SVD):
///   1. Estimate smoothed multi-segment Markov parameters H_1..H_N on the anti-aliased trial cadence
///   2. Channel-normalize & construct Block-Hankel matrix -> SVD -> automatic state order selection `n`
///   3. Extract Observability O_n -> state-space poles (A, C) with surgical per-pole Real Schur BIBO stabilization
///   4. Refit input matrix B directly against plant normal equations with gentle tail-settling regularization
#[allow(clippy::too_many_arguments)]
fn identify_subspace_candidate(
    inputs: &[ActiveInputSpec],
    segments: &[MisoSegment],
    eq: &NormalEquations,
    ttss_min: f64,
    dt_sec: f64,
    n_steps: usize,
    start_epoch_sec: Option<f64>,
    trial_max_order: usize,
    manual_order: Option<usize>,
    constrained: bool,
) -> Result<CandidateModelResult> {
    let m = inputs.len();

    // Stage 1: Cleanly smoothed Markov parameters across all clean slices (avoids injecting high-freq noise into SVD!)
    let p_markov = regularized_fir_hessian(eq, m, n_steps, 3.0);
    let h0 = p_markov
        .svd(true, true)
        .solve(&eq.xty, 1e-10)
        .map_err(|e| anyhow!("Subspace Stage-1 Markov solve failed: {}", e))?;

    // Per-channel L2 normalization so mixed engineering units contribute equally to Hankel SVD
    let mut chan_norm = vec![1.0; m];
    for j in 0..m {
        let base = j * n_steps;
        let nrm: f64 = (0..n_steps).map(|l| h0[base + l].powi(2)).sum::<f64>().sqrt();
        chan_norm[j] = if nrm > 1e-9 { nrm } else { 1.0 };
    }

    // Stage 2: Block-Hankel matrix H ∈ R^{r × (c * m)} where r + c - 1 = n_steps
    let r = ((n_steps + 1) / 2).max(2);
    let c = (n_steps + 1 - r).max(2);
    let mut hankel = DMatrix::<f64>::zeros(r, c * m);
    for i in 0..r {
        for j in 0..c {
            let k = i + j; // 0-based Markov index (0..n_steps)
            if k < n_steps {
                for u in 0..m {
                    hankel[(i, j * m + u)] = h0[u * n_steps + k] / chan_norm[u];
                }
            }
        }
    }

    let svd = hankel.svd(true, false);
    let u_mat = svd.u.as_ref().ok_or_else(|| anyhow!("Subspace Hankel SVD failed"))?;
    let sv = &svd.singular_values;
    let max_order = (r - 1).min(sv.len()).min(trial_max_order.clamp(2, 20)).max(1);

    // Automatic state order selection from Hankel singular value drop-off
    let order = if let Some(ord) = manual_order {
        ord.clamp(1, max_order)
    } else {
        let total_e: f64 = sv.iter().map(|s| s * s).sum::<f64>().max(1e-18);
        let s0 = sv[0].max(1e-12);
        let min_auto = if m > 1 { 2.min(max_order) } else { 1 };
        let cap_auto = max_order.min(8);
        let mut chosen = cap_auto;
        let mut acc_e = 0.0;
        for idx in 0..cap_auto {
            acc_e += sv[idx] * sv[idx];
            let n_cand = idx + 1;
            let next_ratio = if idx + 1 < sv.len() { sv[idx + 1] / s0 } else { 0.0 };
            if n_cand >= min_auto && (acc_e / total_e >= 0.975 || next_ratio < 0.06) {
                chosen = n_cand;
                break;
            }
        }
        chosen
    };

    // Build Observability matrix O_n = U[:, 0..order] * diag(sqrt(sv[0..order]))
    let mut obs = DMatrix::<f64>::zeros(r, order);
    for col in 0..order {
        let s_sqrt = sv[col].max(1e-12).sqrt();
        for row in 0..r {
            obs[(row, col)] = u_mat[(row, col)] * s_sqrt;
        }
    }

    // C = first row of O_n (1 × order); A = O_up^+ * O_down (order × order)
    let c_row = obs.row(0).into_owned();
    let o_up = obs.rows(0, r - 1).into_owned();
    let o_down = obs.rows(1, r - 1).into_owned();

    let mut a_mat = DMatrix::<f64>::zeros(order, order);
    let o_up_svd = o_up.svd(true, true);
    for col in 0..order {
        let rhs = o_down.column(col).into_owned();
        let sol = o_up_svd
            .solve(&rhs, 1e-10)
            .map_err(|e| anyhow!("Subspace A-matrix shift-invariance solve failed: {}", e))?;
        for row in 0..order {
            a_mat[(row, col)] = sol[row];
        }
    }

    // Surgical per-pole Real Schur BIBO stabilization:
    // Pulls ONLY unstable / near-unit eigenvalues inside |λ| <= 0.985 without distorting fast/medium poles!
    stabilize_real_schur(&mut a_mat, 0.990, 0.985);

    // Stage 3: Build impulse basis Phi ∈ R^{N × order} where row k = C * A^k
    // and cumulative step basis Psi ∈ R^{N × order} where row k = Σ_{l=0..=k} Phi_l
    let mut phi = DMatrix::<f64>::zeros(n_steps, order);
    let mut psi = DMatrix::<f64>::zeros(n_steps, order);
    let mut cur = c_row; // 1 × order
    for k in 0..n_steps {
        for col in 0..order {
            phi[(k, col)] = cur[(0, col)];
            psi[(k, col)] = if k == 0 {
                cur[(0, col)]
            } else {
                psi[(k - 1, col)] + cur[(0, col)]
            };
        }
        cur = &cur * &a_mat;
    }

    // Project BOTH:
    //   (a) Differenced normal equations onto impulse basis `Phi` (locks in crisp initial dynamics & deadtime)
    //   (b) Exact Output-Error (level-domain) free-run simulation onto step basis `Psi` (locks in exact DC gains & R²!)
    let dim_b = m * order;
    let mut p_diff = DMatrix::<f64>::zeros(dim_b, dim_b);
    let mut q_diff = DVector::<f64>::zeros(dim_b);
    let phi_t = phi.transpose();

    for j1 in 0..m {
        let r1 = j1 * n_steps;
        let xty_block = eq.xty.rows(r1, n_steps);
        let q_block = &phi_t * xty_block;
        for a in 0..order {
            q_diff[j1 * order + a] = q_block[a];
        }

        for j2 in j1..m {
            let r2 = j2 * n_steps;
            let xtx_block = eq.xtx.view((r1, r2), (n_steps, n_steps));
            let p_block = &phi_t * xtx_block * &phi;
            for a in 0..order {
                for b in 0..order {
                    let val = p_block[(a, b)];
                    p_diff[(j1 * order + a, j2 * order + b)] = val;
                    if j1 != j2 {
                        p_diff[(j2 * order + b, j1 * order + a)] = val;
                    }
                }
            }
        }
    }

    // Build exact Output-Error normal equations (Z_c^T Z_c, Z_c^T y_c) matching free-run simulation bit-for-bit!
    let mut p_oe = DMatrix::<f64>::zeros(dim_b, dim_b);
    let mut q_oe = DVector::<f64>::zeros(dim_b);
    let mut oe_samples = 0usize;
    for seg in segments {
        let len = seg.y.len();
        if len < 4 {
            continue;
        }
        let du: Vec<Vec<f64>> = (0..m)
            .map(|j| (1..len).map(|k| seg.u[j][k] - seg.u[j][k - 1]).collect())
            .collect();
        let mut z_mat = vec![0.0; len * dim_b];
        let mut z_mean = vec![0.0; dim_b];
        let y_mean: f64 = seg.y.iter().sum::<f64>() / (len as f64);

        for k in 1..len {
            let row_off = k * dim_b;
            for j in 0..m {
                let col_off = j * order;
                let recent_start = if k >= n_steps {
                    let steady_u = seg.u[j][k - n_steps + 1] - seg.u[j][0];
                    if steady_u.abs() > 1e-15 {
                        for o in 0..order {
                            z_mat[row_off + col_off + o] += psi[(n_steps - 1, o)] * steady_u;
                        }
                    }
                    k - n_steps + 1
                } else {
                    0
                };
                for past in recent_start..k {
                    let d = du[j][past];
                    if d.abs() > 1e-15 {
                        let s_idx = k - past - 1;
                        for o in 0..order {
                            z_mat[row_off + col_off + o] += psi[(s_idx, o)] * d;
                        }
                    }
                }
            }
            for c in 0..dim_b {
                z_mean[c] += z_mat[row_off + c];
            }
        }
        for c in 0..dim_b {
            z_mean[c] /= len as f64;
        }
        for k in 0..len {
            let row_off = k * dim_b;
            let yc = seg.y[k] - y_mean;
            for a in 0..dim_b {
                let za = z_mat[row_off + a] - z_mean[a];
                if za.abs() < 1e-15 {
                    continue;
                }
                q_oe[a] += za * yc;
                for b in a..dim_b {
                    let zb = z_mat[row_off + b] - z_mean[b];
                    if zb.abs() > 1e-15 {
                        p_oe[(a, b)] += za * zb;
                    }
                }
            }
            oe_samples += 1;
        }
    }
    for a in 0..dim_b {
        for b in (a + 1)..dim_b {
            p_oe[(b, a)] = p_oe[(a, b)];
        }
    }

    // Blend Output-Error (primary: exact steady-state gains & free-run R²) + Differenced (secondary: crisp transients)
    let diff_scale = (p_diff.trace() / (dim_b as f64)).max(1e-12);
    let oe_scale = (p_oe.trace() / (dim_b as f64)).max(1e-12);
    let (mut p_sub, q_sub) = if oe_samples >= 4 && oe_scale > 1e-10 {
        let w_diff = 0.15 * (oe_scale / diff_scale);
        (&p_oe + &p_diff * w_diff, &q_oe + &q_diff * w_diff)
    } else {
        (p_diff, q_diff)
    };

    // Unit-invariant per-channel ridge + gentle tail-settling penalty over the final 15% of TTSS
    let tail_start = ((n_steps as f64) * 0.85).floor() as usize;
    let tail_len = n_steps.saturating_sub(tail_start).max(1);
    let tail_phi = phi.rows(tail_start, tail_len);
    let tail_gram = tail_phi.transpose() * tail_phi;
    let tail_gram_scale = (tail_gram.trace() / (order as f64)).max(1e-12);
    let global_sub_scale = (p_sub.trace() / (dim_b as f64)).max(1e-6);

    for j in 0..m {
        let base = j * order;
        let chan_sub_trace: f64 = (0..order).map(|o| p_sub[(base + o, base + o)]).sum();
        let chan_sub_scale = (chan_sub_trace / (order.max(1) as f64)).max(1e-6 * global_sub_scale);
        let ridge_j = 1e-5 * chan_sub_scale;
        let tail_wt_j = 0.04 * chan_sub_scale / tail_gram_scale;
        for a in 0..order {
            p_sub[(base + a, base + a)] += ridge_j;
            for b in 0..order {
                p_sub[(base + a, base + b)] += tail_wt_j * tail_gram[(a, b)];
            }
        }
    }

    let b_vec = if !constrained {
        p_sub
            .svd(true, true)
            .solve(&q_sub, 1e-10)
            .map_err(|e| anyhow!("Subspace Stage-3 B-matrix refit failed: {}", e))?
    } else {
        // Constrained Subspace QP:
        //   FixedGain(K) => Psi[N-1, :] * b_j = K  (exact steady-state gain at TTSS!)
        //   Positive (+) => -Psi * b_j <= 0
        //   Negative (-) => +Psi * b_j <= 0
        let mut eq_triplets: Vec<(usize, usize, f64)> = Vec::new();
        let mut eq_rhs: Vec<f64> = Vec::new();
        let mut ineq_triplets: Vec<(usize, usize, f64)> = Vec::new();
        let mut ineq_row = 0usize;
        for (j, inp) in inputs.iter().enumerate() {
            let col_base = j * order;
            match inp.constraint {
                GainConstraint::FixedGain(k_fixed) => {
                    let r = eq_rhs.len();
                    let last_k = n_steps - 1;
                    for o in 0..order {
                        let v = psi[(last_k, o)];
                        if v.abs() > 1e-14 {
                            eq_triplets.push((r, col_base + o, v));
                        }
                    }
                    eq_rhs.push(k_fixed);
                }
                GainConstraint::Positive => {
                    for k in 0..n_steps {
                        for o in 0..order {
                            let v = -psi[(k, o)];
                            if v.abs() > 1e-14 {
                                ineq_triplets.push((ineq_row, col_base + o, v));
                            }
                        }
                        ineq_row += 1;
                    }
                }
                GainConstraint::Negative => {
                    for k in 0..n_steps {
                        for o in 0..order {
                            let v = psi[(k, o)];
                            if v.abs() > 1e-14 {
                                ineq_triplets.push((ineq_row, col_base + o, v));
                            }
                        }
                        ineq_row += 1;
                    }
                }
                _ => {}
            }
        }
        let x = solve_dense_qp_triplets(
            &p_sub,
            &q_sub,
            dim_b,
            &eq_triplets,
            &eq_rhs,
            ineq_row,
            &ineq_triplets,
        )?;
        DVector::from_vec(x)
    };

    // Materialize step curves S_j = Psi * b_j
    let mut step_curves: Vec<Vec<f64>> = Vec::with_capacity(m);
    for j in 0..m {
        let bj = b_vec.rows(j * order, order);
        let sj = &psi * bj;
        step_curves.push(sj.iter().copied().collect());
    }

    let (times, measured, predicted, segment_lengths, r2, rmse) =
        simulate_step_curves_on_segments(segments, &step_curves);
    let curves = inputs
        .iter()
        .enumerate()
        .map(|(j, inp)| IdentifiedInputCurve {
            input_idx: inp.input_idx,
            input_name: inp.name.clone(),
            constraint: inp.constraint,
            steady_state_gain: step_curves[j].last().copied().unwrap_or(0.0),
            is_integrating: false,
            step_curve: step_curves[j].clone(),
            fopdt_params: None,
        })
        .collect();

    let tag = if constrained { "Con" } else { "Unc" };
    Ok(CandidateModelResult {
        label: format!("Subspace {} (n={}) [{}]", fmt_ttss(ttss_min), order, tag),
        family: ModelFamily::Subspace,
        ttss_min,
        dt_sec,
        is_integrating: false,
        horizon_steps: n_steps,
        constrained,
        state_order: Some(order),
        r2,
        rmse,
        n_samples: eq.n_obs,
        start_epoch_sec,
        segment_lengths,
        times,
        measured,
        predicted,
        curves,
    })
}

/// Surgical per-pole Real Schur BIBO stabilization:
/// Contracts ONLY individual 1×1 real or 2×2 complex-conjugate eigenvalues exceeding `max_rho`
/// down to `target_rho`, leaving all fast/medium stable poles completely untouched!
fn stabilize_real_schur(a_mat: &mut DMatrix<f64>, max_rho: f64, target_rho: f64) {
    let n = a_mat.nrows();
    if n == 0 {
        return;
    }
    let eigs = a_mat.complex_eigenvalues();
    let rho = eigs.iter().map(|z| z.re.hypot(z.im)).fold(0.0_f64, f64::max);
    if !rho.is_finite() || rho <= max_rho {
        return;
    }
    let schur = a_mat.clone().schur();
    let (q, mut t) = schur.unpack();
    let mut i = 0usize;
    while i < n {
        if i + 1 < n && t[(i + 1, i)].abs() > 1e-10 {
            // 2×2 complex-conjugate block: |λ|² = det(block)
            let det = t[(i, i)] * t[(i + 1, i + 1)] - t[(i, i + 1)] * t[(i + 1, i)];
            let mag = det.max(0.0).sqrt();
            if mag > max_rho && mag.is_finite() {
                let s = target_rho / mag;
                t[(i, i)] *= s;
                t[(i, i + 1)] *= s;
                t[(i + 1, i)] *= s;
                t[(i + 1, i + 1)] *= s;
            }
            i += 2;
        } else {
            let lam = t[(i, i)];
            if lam.abs() > max_rho && lam.is_finite() {
                t[(i, i)] = lam.signum() * target_rho;
            }
            i += 1;
        }
    }
    *a_mat = &q * &t * q.transpose();
}

/// Solve convex QP: `min 0.5 x^T P x - rhs^T x`
/// subject to equality constraints `A_eq x = b_eq` (ZeroCone) and inequality `A_ineq x <= 0` (NonnegativeCone)
/// using Clarabel.
fn solve_dense_qp_triplets(
    p_dense: &DMatrix<f64>,
    rhs: &DVector<f64>,
    n_var: usize,
    eq_triplets: &[(usize, usize, f64)],
    eq_rhs: &[f64],
    n_ineq: usize,
    ineq_triplets: &[(usize, usize, f64)],
) -> Result<Vec<f64>> {
    let scale = (p_dense.trace() / (n_var.max(1) as f64)).max(1e-8);

    // Upper-triangular CSC for P / scale
    let mut p_col_ptr = Vec::with_capacity(n_var + 1);
    let mut p_row_val = Vec::new();
    let mut p_nz = Vec::new();
    p_col_ptr.push(0);
    for col in 0..n_var {
        for row in 0..=col {
            let v = p_dense[(row, col)] / scale;
            if v.abs() > 1e-14 || row == col {
                p_row_val.push(row);
                p_nz.push(v);
            }
        }
        p_col_ptr.push(p_row_val.len());
    }
    let p_csc = CscMatrix::new(n_var, n_var, p_col_ptr, p_row_val, p_nz);

    let q_vec: Vec<f64> = rhs.iter().map(|&v| -v / scale).collect();

    let n_eq = eq_rhs.len();
    let n_con = n_eq + n_ineq;

    // CSC for stacked A = [A_eq; A_ineq] (n_con × n_var)
    let mut by_col: Vec<Vec<(usize, f64)>> = vec![Vec::new(); n_var];
    for &(r, c, v) in eq_triplets {
        if r < n_eq && c < n_var {
            by_col[c].push((r, v));
        }
    }
    for &(r, c, v) in ineq_triplets {
        if r < n_ineq && c < n_var {
            by_col[c].push((n_eq + r, v));
        }
    }
    let mut a_col_ptr = Vec::with_capacity(n_var + 1);
    let mut a_row_val = Vec::new();
    let mut a_nz = Vec::new();
    a_col_ptr.push(0);
    for col_entries in &mut by_col {
        col_entries.sort_by_key(|&(r, _)| r);
        for &(r, v) in col_entries.iter() {
            a_row_val.push(r);
            a_nz.push(v);
        }
        a_col_ptr.push(a_row_val.len());
    }
    let a_csc = CscMatrix::new(n_con, n_var, a_col_ptr, a_row_val, a_nz);
    let mut b_vec = Vec::with_capacity(n_con);
    b_vec.extend_from_slice(eq_rhs);
    b_vec.resize(n_con, 0.0);

    let mut cones = Vec::new();
    if n_eq > 0 {
        cones.push(SupportedConeT::ZeroConeT(n_eq));
    }
    if n_ineq > 0 {
        cones.push(SupportedConeT::NonnegativeConeT(n_ineq));
    }

    let mut settings = DefaultSettings::default();
    settings.verbose = false;
    settings.tol_gap_abs = 1e-7;
    settings.tol_gap_rel = 1e-7;
    settings.tol_feas = 1e-7;
    settings.max_iter = 200;

    let mut solver = DefaultSolver::new(&p_csc, &q_vec, &a_csc, &b_vec, &cones, settings)
        .map_err(|e| anyhow!("Clarabel QP init failed: {:?}", e))?;
    solver.solve();
    match solver.solution.status {
        SolverStatus::Solved | SolverStatus::AlmostSolved => Ok(solver.solution.x),
        status => Err(anyhow!("Constrained identification QP did not converge: {:?}", status)),
    }
}

/// Fit FOPDT `(K, tau, dead_time)` to a unit step-response curve via global grid + golden-section search.
pub fn fit_fopdt_to_step_curve(step_curve: &[f64], dt: f64) -> (f64, f64, f64) {
    let p = step_curve.len();
    if p == 0 {
        return (0.0, 60.0, 0.0);
    }

    let max_dead_steps = (p / 2).min(20);
    let tau_grid = [0.5 * dt, dt, 2.0 * dt, 4.0 * dt, 7.0 * dt, 12.0 * dt, 20.0 * dt, 35.0 * dt, 60.0 * dt];

    let eval_cand = |tau: f64, d: usize| -> (f64, f64) {
        let theta = (d as f64) * dt;
        let unit = fopdt_curve(1.0, tau, theta, dt, p);
        let num: f64 = unit.iter().zip(step_curve.iter()).map(|(u, y)| u * y).sum();
        let den: f64 = unit.iter().map(|u| u * u).sum();
        if den < 1e-12 {
            return (0.0, f64::INFINITY);
        }
        let k = num / den;
        let sse: f64 = unit
            .iter()
            .zip(step_curve.iter())
            .map(|(u, y)| (y - k * u).powi(2))
            .sum();
        (k, sse)
    };

    let mut best_sse = f64::INFINITY;
    let mut best_k = 0.0;
    let mut best_tau = 4.0 * dt;
    let mut best_d = 0usize;

    for d in 0..=max_dead_steps {
        for &tau in &tau_grid {
            let (k, sse) = eval_cand(tau, d);
            if sse < best_sse {
                best_sse = sse;
                best_k = k;
                best_tau = tau;
                best_d = d;
            }
        }
    }

    // Refine tau around best candidate
    for d in best_d.saturating_sub(1)..=(best_d + 1).min(max_dead_steps) {
        let mut lo = (best_tau * 0.4).max(0.1 * dt);
        let mut hi = best_tau * 2.4;
        for _ in 0..22 {
            let m1 = lo + (hi - lo) / 3.0;
            let m2 = hi - (hi - lo) / 3.0;
            if eval_cand(m1, d).1 < eval_cand(m2, d).1 {
                hi = m2;
            } else {
                lo = m1;
            }
        }
        let tau = 0.5 * (lo + hi);
        let (k, sse) = eval_cand(tau, d);
        if sse < best_sse {
            best_sse = sse;
            best_k = k;
            best_tau = tau;
            best_d = d;
        }
    }

    (best_k, best_tau, (best_d as f64) * dt)
}

/// Convert level segments `y[k]` into rate-of-change segments `v[k] = (y[k+1] - y[k]) / dt_min` (EU/min)
/// for Integrating / Ramp CV identification.
fn build_rate_segments(level_segs: &[MisoSegment], dt_sec: f64) -> Vec<MisoSegment> {
    let dt_min = (dt_sec / 60.0).max(1e-6);
    let mut out = Vec::new();
    for seg in level_segs {
        let len = seg.y.len();
        if len < 8 {
            continue;
        }
        let t: Vec<f64> = seg.t[1..].to_vec();
        let y: Vec<f64> = (1..len).map(|k| (seg.y[k] - seg.y[k - 1]) / dt_min).collect();
        let u: Vec<Vec<f64>> = seg.u.iter().map(|ch| ch[1..].to_vec()).collect();
        out.push(MisoSegment { t, y, u });
    }
    out
}

/// Simulate identified multi-input step-response curves across all segments (free-run, zero feedback).
/// Returns `(times, measured, predicted, segment_lengths, r2, rmse)` so Predict plots break cleanly across excluded slices.
fn simulate_step_curves_on_segments(
    segments: &[MisoSegment],
    step_curves: &[Vec<f64>],
) -> (Vec<f64>, Vec<f64>, Vec<f64>, Vec<usize>, f64, f64) {
    let m = step_curves.len();
    let p = step_curves.first().map(|c| c.len()).unwrap_or(1);

    let mut times = Vec::new();
    let mut measured = Vec::new();
    let mut predicted = Vec::new();
    let mut segment_lengths = Vec::new();

    for seg in segments {
        let len = seg.y.len();
        if len < 2 {
            continue;
        }
        let mut y_dyn = vec![0.0; len];
        let du: Vec<Vec<f64>> = (0..m)
            .map(|j| (1..len).map(|k| seg.u[j][k] - seg.u[j][k - 1]).collect())
            .collect();

        for k in 1..len {
            let mut acc = 0.0;
            for j in 0..m {
                let s = &step_curves[j];
                // Exact O(p) telescoping split:
                //   For past <= k - p, s_idx == p - 1 is constant => sum of du = u[k - p + 1] - u[0]
                let recent_start = if k >= p {
                    let steady_u = seg.u[j][k - p + 1] - seg.u[j][0];
                    acc += s[p - 1] * steady_u;
                    k - p + 1
                } else {
                    0
                };
                for past in recent_start..k {
                    let s_idx = k - past - 1;
                    acc += s[s_idx] * du[j][past];
                }
            }
            y_dyn[k] = acc;
        }

        let y0 = (0..len).map(|k| seg.y[k] - y_dyn[k]).sum::<f64>() / (len as f64);

        for k in 0..len {
            times.push(seg.t[k]);
            measured.push(seg.y[k]);
            predicted.push(y0 + y_dyn[k]);
        }
        segment_lengths.push(len);
    }

    let (r2, rmse) = compute_fit_metrics(&measured, &predicted);
    (times, measured, predicted, segment_lengths, r2, rmse)
}

fn compute_fit_metrics(measured: &[f64], simulated: &[f64]) -> (f64, f64) {
    if measured.is_empty() || measured.len() != simulated.len() {
        return (0.0, 0.0);
    }
    let n = measured.len() as f64;
    let mean = measured.iter().sum::<f64>() / n;
    let mut sse = 0.0;
    let mut sst = 0.0;
    for (&m, &s) in measured.iter().zip(simulated.iter()) {
        sse += (m - s).powi(2);
        sst += (m - mean).powi(2);
    }
    let rmse = (sse / n).sqrt();
    let r2 = if sst > 1e-12 { 1.0 - sse / sst } else { 0.0 };
    (r2, rmse)
}

// =========================================================================
// CONVOLUTED MODELS (DISCRETE STEP-RESPONSE CONVOLUTION & LINEAR SYNTHESIS)
// =========================================================================

/// Exact discrete step-response cascade convolution on a common uniform time grid:
///
///   `S_AC[k] = scale * sum_{j=0..=k} ΔS_AB[j] * S_BC[k - j]`
///
/// where `ΔS_AB[0] = S_AB[0]` and `ΔS_AB[j] = S_AB[j] - S_AB[j - 1]` for `j >= 1`.
///
/// Properties:
///   • Steady-state gain: `K_AC = scale * K_AB * K_BC`
///   • Deadtime additivity: `θ_AC = θ_AB + θ_BC`
///   • Commutative for LTI curves (`ΔS_AB * S_BC == ΔS_BC * S_AB`)
///   • Handles integrating downstream curves cleanly (`K_ramp,AC = scale * K_AB * K_ramp,BC`).
pub fn convolve_step_curves(s_ab: &[f64], s_bc: &[f64], scale: f64) -> Vec<f64> {
    let n = s_ab.len().min(s_bc.len());
    if n == 0 {
        return Vec::new();
    }
    let mut ds_ab = Vec::with_capacity(n);
    for j in 0..n {
        let prev = if j == 0 { 0.0 } else { s_ab[j - 1] };
        ds_ab.push(s_ab[j] - prev);
    }
    let mut out = vec![0.0; n];
    for k in 0..n {
        let mut acc = 0.0;
        for j in 0..=k {
            acc += ds_ab[j] * s_bc[k - j];
        }
        out[k] = scale * acc;
    }
    out
}

/// Pointwise linear combination of two step-response curves on a common grid:
///
///   `S_out[k] = coeff_a * S_a[k] + coeff_b * S_b[k]`
///
/// If `s_b` is empty, computes pure scaled `coeff_a * S_a[k]`.
pub fn linear_combine_step_curves(
    s_a: &[f64],
    coeff_a: f64,
    s_b: &[f64],
    coeff_b: f64,
) -> Vec<f64> {
    let n = if s_b.is_empty() {
        s_a.len()
    } else {
        s_a.len().min(s_b.len())
    };
    let mut out = Vec::with_capacity(n);
    for k in 0..n {
        let vb = if s_b.is_empty() { 0.0 } else { s_b[k] };
        out.push(coeff_a * s_a[k] + coeff_b * vb);
    }
    out
}

/// Execute all enabled synthesis recipes in a **Convoluted Case**, returning standard
/// `CaseCvBankResult` banks grouped by `target_output` (ready for step-curve inspection,
/// optional real-plant Dataset `Predict` validation, and `Promote -> Master`).
pub fn run_convoluted_case(
    project: &crate::project::StudioProject,
    case_idx: usize,
) -> Result<Vec<CaseCvBankResult>> {
    use crate::project::{GainConstraint, SynthesisOp};
    use std::collections::BTreeMap;

    let ctrl = project.ctrl();
    let case = ctrl
        .cases
        .get(case_idx)
        .ok_or_else(|| anyhow!("Convoluted case index {} out of range", case_idx))?;

    let dt_sec = case.effective_sample_time(&ctrl.master);
    let master_ttss_min = ctrl.master.tss_minutes().max(1.0);
    let horizon_steps = ((master_ttss_min * 60.0) / dt_sec)
        .round()
        .clamp(8.0, 2000.0) as usize;
    let ttss_min = (horizon_steps as f64) * dt_sec / 60.0;

    // Group resolved synthesized curves by target_output (preserving first-seen order)
    let mut output_order: Vec<String> = Vec::new();
    let mut by_output: BTreeMap<String, Vec<(IdentifiedInputCurve, String)>> = BTreeMap::new();
    let mut errors: Vec<String> = Vec::new();

    for (r_idx, rec) in case.synthesis_recipes.iter().enumerate() {
        if !rec.enabled {
            continue;
        }
        let tgt_in = rec.target_input.trim();
        let tgt_out = rec.target_output.trim();
        if tgt_in.is_empty() || tgt_out.is_empty() {
            errors.push(format!("Row {}: Target Input and Output names are required.", r_idx + 1));
            continue;
        }

        let Some(src_a) = ctrl.resolve_curve_source(&rec.source_a, Some(case_idx)) else {
            errors.push(format!(
                "Row {} ({} -> {}): Source A '{}' not found or has no curve.",
                r_idx + 1,
                tgt_in,
                tgt_out,
                rec.source_a.short_desc()
            ));
            continue;
        };
        let curve_a = crate::model::resample_step_curve(
            &src_a.step_curve,
            src_a.dt_sec,
            dt_sec,
            horizon_steps,
            src_a.is_integrating,
        );

        let (step_curve, is_int) = match rec.op {
            SynthesisOp::Convolve => {
                let Some(src_b) = ctrl.resolve_curve_source(&rec.source_b, Some(case_idx)) else {
                    errors.push(format!(
                        "Row {} ({} -> {}): Source B '{}' not found or has no curve.",
                        r_idx + 1,
                        tgt_in,
                        tgt_out,
                        rec.source_b.short_desc()
                    ));
                    continue;
                };
                let curve_b = crate::model::resample_step_curve(
                    &src_b.step_curve,
                    src_b.dt_sec,
                    dt_sec,
                    horizon_steps,
                    src_b.is_integrating,
                );
                let conv = convolve_step_curves(&curve_a, &curve_b, rec.coeff_a);
                (conv, src_a.is_integrating || src_b.is_integrating)
            }
            SynthesisOp::LinearCombine => {
                if rec.source_b.is_valid() && rec.coeff_b.abs() > 1e-12 {
                    let Some(src_b) = ctrl.resolve_curve_source(&rec.source_b, Some(case_idx)) else {
                        errors.push(format!(
                            "Row {} ({} -> {}): Source B '{}' not found or has no curve.",
                            r_idx + 1,
                            tgt_in,
                            tgt_out,
                            rec.source_b.short_desc()
                        ));
                        continue;
                    };
                    let curve_b = crate::model::resample_step_curve(
                        &src_b.step_curve,
                        src_b.dt_sec,
                        dt_sec,
                        horizon_steps,
                        src_b.is_integrating,
                    );
                    let comb = linear_combine_step_curves(&curve_a, rec.coeff_a, &curve_b, rec.coeff_b);
                    (comb, src_a.is_integrating || src_b.is_integrating)
                } else {
                    let comb = linear_combine_step_curves(&curve_a, rec.coeff_a, &[], 0.0);
                    (comb, src_a.is_integrating)
                }
            }
        };

        let gain = if is_int {
            crate::model::curve_tail_ramp_rate(&step_curve, dt_sec)
        } else {
            step_curve.last().copied().unwrap_or(0.0)
        };
        let fopdt_params = if is_int {
            None
        } else {
            Some(fit_fopdt_to_step_curve(&step_curve, dt_sec))
        };

        if !by_output.contains_key(tgt_out) {
            output_order.push(tgt_out.to_string());
        }
        let entry = by_output.entry(tgt_out.to_string()).or_default();
        // If the same (target_input, target_output) appears twice, replace earlier row cleanly
        if let Some(existing) = entry.iter_mut().find(|(c, _)| c.input_name == tgt_in) {
            existing.0.step_curve = step_curve;
            existing.0.steady_state_gain = gain;
            existing.0.is_integrating = is_int;
            existing.0.fopdt_params = fopdt_params;
            existing.1 = rec.formula_summary();
        } else {
            let input_idx = entry.len();
            entry.push((
                IdentifiedInputCurve {
                    input_idx,
                    input_name: tgt_in.to_string(),
                    constraint: GainConstraint::Free,
                    steady_state_gain: gain,
                    is_integrating: is_int,
                    step_curve,
                    fopdt_params,
                },
                rec.formula_summary(),
            ));
        }
    }

    if output_order.is_empty() {
        if !errors.is_empty() {
            return Err(anyhow!("{}", errors.join(" | ")));
        }
        return Err(anyhow!(
            "No enabled synthesis recipes. Add at least one Convolve or Linear Combine recipe."
        ));
    }

    let primary_epoch = case
        .dataset_indices
        .first()
        .and_then(|&idx| project.datasets.get(idx))
        .and_then(|ds| ds.start_epoch_sec);

    let mut banks = Vec::with_capacity(output_order.len());
    for (out_i, out_name) in output_order.into_iter().enumerate() {
        let Some(items) = by_output.remove(&out_name) else {
            continue;
        };
        let is_int = items.iter().any(|(c, _)| c.is_integrating);
        let label = if items.len() == 1 {
            format!("Syn: {}", items[0].1)
        } else {
            format!("Synthesized ({} curves, {})", items.len(), fmt_ttss(ttss_min))
        };
        let curves: Vec<IdentifiedInputCurve> = items.into_iter().map(|(c, _)| c).collect();
        let in_names: Vec<&str> = curves.iter().map(|c| c.input_name.as_str()).collect();
        let raw_step_curves: Vec<Vec<f64>> = curves.iter().map(|c| c.step_curve.clone()).collect();

        // Optional real-plant Predict validation when a dataset containing these tags is linked
        let (times, measured, predicted, segment_lengths, r2, rmse, n_samples) =
            if !case.dataset_indices.is_empty() {
                if let Ok(segs) = extract_miso_segments(
                    &project.datasets,
                    &case.dataset_indices,
                    &out_name,
                    &in_names,
                    dt_sec,
                ) {
                    let (t, m, p, lens, r2, rmse) = if is_int {
                        let dt_min = (dt_sec / 60.0).max(1e-6);
                        let rate_segs = build_rate_segments(&segs, dt_sec);
                        let rate_curves: Vec<Vec<f64>> = raw_step_curves
                            .iter()
                            .map(|sc| {
                                sc.iter()
                                    .enumerate()
                                    .map(|(k, &v)| {
                                        let prev = if k == 0 { 0.0 } else { sc[k - 1] };
                                        (v - prev) / dt_min
                                    })
                                    .collect()
                            })
                            .collect();
                        simulate_step_curves_on_segments(&rate_segs, &rate_curves)
                    } else {
                        simulate_step_curves_on_segments(&segs, &raw_step_curves)
                    };
                    let n = m.len();
                    (t, m, p, lens, r2, rmse, n)
                } else {
                    (Vec::new(), Vec::new(), Vec::new(), Vec::new(), 0.0, 0.0, 0)
                }
            } else {
                (Vec::new(), Vec::new(), Vec::new(), Vec::new(), 0.0, 0.0, 0)
            };

        let cand = CandidateModelResult {
            label,
            family: ModelFamily::Synthesized,
            ttss_min,
            dt_sec,
            is_integrating: is_int,
            horizon_steps,
            constrained: false,
            state_order: None,
            r2,
            rmse,
            n_samples,
            start_epoch_sec: primary_epoch,
            segment_lengths,
            times,
            measured,
            predicted,
            curves,
        };

        banks.push(CaseCvBankResult {
            cv_idx: out_i,
            cv_name: out_name,
            candidates: vec![cand],
            selected_candidate: 0,
        });
    }

    Ok(banks)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::StudioModel;
    use crate::project::IdCase;

    #[test]
    fn vp_splitter_steptest_csv_loads_and_identifies_cleanly() {
        let csv_path = Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../virtual_plant/datasets/VP_Splitter_steptest.csv"
        ));
        let ds = load_dataset_from_csv(csv_path).expect("VP_Splitter_steptest.csv must load");
        assert_eq!(ds.timestamps_sec.len(), 28_800);
        let dt = ds.timestamps_sec[1] - ds.timestamps_sec[0];
        assert!((dt - 15.0).abs() < 1e-6, "Expected 15s cadence, got {}", dt);
        assert_eq!(ds.vectors.len(), 15);

        let mut master = StudioModel::default();
        master.sample_time = 60.0;
        master.prediction_horizon = 120;

        let mut case = IdCase::new("VP_Splitter_Verify".to_string(), &master, 1);
        case.dataset_indices = vec![0];
        case.sample_time_sec = Some(60.0);
        case.independents = vec![
            "FC_REFLUX_SP".into(),
            "FC_REBOIL_SP".into(),
            "PC_TOP_SP".into(),
            "FC_DIST_SP".into(),
            "FC_FEED_SP".into(),
            "TI_FEED_PV".into(),
        ];
        case.active_independents = vec![true; 6];
        case.dependents = vec![
            "DP_COL_PV".into(),
            "PC_TOP_OP".into(),
            "TI_TOP_PV".into(),
            "AI_TOP_C4".into(),
            "AI_BTM_C3".into(),
            "LI_DRUM_PV".into(),
        ];
        case.active_dependents = vec![true; 6];
        case.dependent_is_ramp = vec![false, false, false, false, false, true];
        case.gain_constraints = vec![vec![String::new(); 6]; 6];
        case.run_subspace = true;
        case.run_fir = true;
        case.run_unconstrained = true;
        case.run_constrained = false;
        case.subspace_trials = vec![SubspaceTrial {
            enabled: true,
            ttss_min: 120.0,
            coeffs: 120,
            oversample: 1,
            max_order: 6,
        }];
        case.fir_trials = vec![FirTrial {
            enabled: true,
            ttss_min: 120.0,
            coeffs: 120,
            smoothing: 0.05,
        }];

        let banks = run_identification_case(&case, &master, &[ds])
            .expect("MIMO identification on VP_Splitter_steptest.csv must succeed");
        assert_eq!(banks.len(), 6);
        for b in &banks {
            let best = b
                .candidates
                .iter()
                .max_by(|a, c| a.r2.partial_cmp(&c.r2).unwrap_or(std::cmp::Ordering::Equal))
                .expect("At least one candidate");
            println!(
                "  VP_Splitter sysid {:12}: best={} R²={:.4} RMSE={:.4}",
                b.cv_name, best.label, best.r2, best.rmse
            );
            assert!(
                best.r2 > 0.70,
                "Expected strong identification fit for {} (got R²={:.4})",
                b.cv_name,
                best.r2
            );
        }
    }

    #[test]
    fn vp_heavy_oil_fractionator_steptest_csv_loads_and_identifies_cleanly() {
        let csv_path = Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../virtual_plant/datasets/VP_HeavyOilFractionator_steptest.csv"
        ));
        let ds = load_dataset_from_csv(csv_path)
            .expect("VP_HeavyOilFractionator_steptest.csv must load");
        assert_eq!(ds.timestamps_sec.len(), 19_200);
        let dt = ds.timestamps_sec[1] - ds.timestamps_sec[0];
        assert!((dt - 30.0).abs() < 1e-6, "Expected 30s cadence, got {}", dt);
        assert_eq!(ds.vectors.len(), 12);

        let mut master = StudioModel::default();
        master.sample_time = 60.0;
        master.prediction_horizon = 210;

        let mut case = IdCase::new("VP_HOF_Verify".to_string(), &master, 1);
        case.dataset_indices = vec![0];
        case.sample_time_sec = Some(60.0);
        case.independents = vec![
            "TOP_DRAW_SP".into(),
            "SIDE_DRAW_SP".into(),
            "BTM_REFLUX_SP".into(),
            "INT_REFLUX_DV".into(),
            "UPP_REFLUX_DV".into(),
        ];
        case.active_independents = vec![true; 5];
        case.dependents = vec![
            "TOP_EP_CV".into(),
            "SIDE_EP_CV".into(),
            "BTM_REFLUX_TEMP_CV".into(),
        ];
        case.active_dependents = vec![true; 3];
        case.dependent_is_ramp = vec![false; 3];
        case.gain_constraints = vec![vec![String::new(); 5]; 3];
        case.run_subspace = true;
        case.run_fir = true;
        case.run_unconstrained = true;
        case.run_constrained = false;
        case.subspace_trials = vec![SubspaceTrial {
            enabled: true,
            ttss_min: 210.0,
            coeffs: 210,
            oversample: 1,
            max_order: 6,
        }];
        case.fir_trials = vec![FirTrial {
            enabled: true,
            ttss_min: 210.0,
            coeffs: 210,
            smoothing: 0.05,
        }];

        let banks = run_identification_case(&case, &master, &[ds])
            .expect("MIMO identification on VP_HeavyOilFractionator_steptest.csv must succeed");
        assert_eq!(banks.len(), 3);
        for b in &banks {
            let best = b
                .candidates
                .iter()
                .max_by(|a, c| a.r2.partial_cmp(&c.r2).unwrap_or(std::cmp::Ordering::Equal))
                .expect("At least one candidate");
            println!(
                "  VP_HOF sysid {:18}: best={} R²={:.4} RMSE={:.4}",
                b.cv_name, best.label, best.r2, best.rmse
            );
            assert!(
                best.r2 > 0.90,
                "Expected high R² (>0.90) on benchmark {} (got {:.4})",
                b.cv_name,
                best.r2
            );
        }
    }

    #[test]
    fn clc_parser_handles_blank_description_variable_blocks_and_footer() {
        // 15 tags split into 6 + 6 + 3 columns per block, blank description line in header,
        // plus a trailing footer section after the last separator.
        let mut content = String::new();
        content.push_str("Unit_StepTest\n");
        content.push_str("\n"); // Blank description line!
        content.push_str("15\n");
        content.push_str("6\n");
        content.push_str("03-15-2026 12:00:00\n");
        content.push_str("30\n");
        content.push_str("3\n");
        content.push_str("==================================================\n");
        for i in 1..=15 {
            content.push_str(&format!("TAG_{:02}~~~TAG_{:02}~~~Desc {}~~~%\n", i, i, i));
        }
        // Block 1: tags 1..=6 (row 0 tag 1 has Missing flag 'M' with sentinel -1000.)
        content.push_str("==================================================\n");
        for r in 0..3 {
            content.push_str(&format!("03-15-2026 12:00:{:02}", r * 30 % 60));
            for i in 1..=6 {
                if r == 0 && i == 1 {
                    content.push_str(",-1000.,M");
                } else {
                    content.push_str(&format!(",{:.1},G", (i * 10 + r) as f64));
                }
            }
            content.push('\n');
        }
        // Block 2: tags 7..=12
        content.push_str("==================================================\n");
        for r in 0..3 {
            content.push_str(&format!("03-15-2026 12:00:{:02}", r * 30 % 60));
            for i in 7..=12 {
                content.push_str(&format!(",{:.1},G", (i * 10 + r) as f64));
            }
            content.push('\n');
        }
        // Block 3: tags 13..=15
        content.push_str("==================================================\n");
        for r in 0..3 {
            content.push_str(&format!("03-15-2026 12:00:{:02}", r * 30 % 60));
            for i in 13..=15 {
                content.push_str(&format!(",{:.1},G", (i * 10 + r) as f64));
            }
            content.push('\n');
        }
        // Trailing non-CSV footer
        content.push_str("==================================================\n");
        content.push_str("END OF FILE\n");

        let tmp = std::env::temp_dir().join("authrity_test_blank_desc_15tags.clc");
        std::fs::write(&tmp, content).expect("write temp clc");
        let ds = load_dataset_from_clc(&tmp).expect("CLC with blank desc & 6-col blocks must load");
        let _ = std::fs::remove_file(&tmp);

        assert_eq!(ds.vectors.len(), 15, "All 15 tags must be imported without truncation");
        assert_eq!(ds.timestamps_sec.len(), 3);
        assert!((ds.timestamps_sec[1] - 30.0).abs() < 1e-6);
        assert_eq!(ds.vectors[0].name, "TAG_01");
        assert!(
            (ds.vectors[0].raw_values[0] - 11.0).abs() < 1e-6,
            "Leading Missing ('M') sentinel -1000. must be backfilled from first good sample (11.0), got {}",
            ds.vectors[0].raw_values[0]
        );
        assert_eq!(ds.vectors[14].name, "TAG_15");
        assert!((ds.vectors[14].raw_values[2] - 152.0).abs() < 1e-6);
    }
}

