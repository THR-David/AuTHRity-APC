// src/project.rs
//
// DMCplus-style Project Workspace:
//   • Datasets & Vectors (with derived formulas, roles, and Include/Exclude bad-data Slices)
//   • Master Model (with per-cell provenance tracking)
//   • Identification Cases (Multi-TTSS Subspace + FIR, Unconstrained & Constrained, over
//     selected datasets, slices, and per-cell ± / + / - / 0 relationship constraints)
//   • Full JSON workspace Save / Load

use crate::model::{ModelKind, StudioCv, StudioDv, StudioModel, StudioMv};
use crate::vector_ops::{evaluate_formula, VectorStats};
use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum VectorRole {
    Unused,
    Mv,
    Dv,
    Cv,
}

impl VectorRole {
    #[allow(dead_code)]
    pub fn label(&self) -> &'static str {
        match self {
            VectorRole::Unused => "Unused",
            VectorRole::Mv => "MV",
            VectorRole::Dv => "DV",
            VectorRole::Cv => "CV",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DataVector {
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub units: String,
    pub role: VectorRole,
    pub formula: Option<String>, // Set if created via Vector Formula Engine
    /// Immutable sacred raw data from the source (.clc / CSV / QuestDB) — NEVER overwritten!
    #[serde(default)]
    pub raw_values: Vec<f64>,
    /// Effective working values = `raw_values` with all enabled `InterpolationEdit`s applied.
    /// Skipped during serialization (reconstructed deterministically on load to halve file size).
    #[serde(default, skip_serializing)]
    pub values: Vec<f64>,
}

/// Non-destructive, documented linear interpolation applied over a marked timeframe.
/// Removing or disabling an `InterpolationEdit` immediately restores the sacred raw data.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InterpolationEdit {
    pub id: u64,
    pub name: String,
    pub vector_names: Vec<String>,
    pub start_sec: f64,
    pub end_sec: f64,
    pub sample_count: usize,
    pub enabled: bool,
    #[serde(default)]
    pub note: String,
}

/// User-created or auto-managed folder (Vector List) under a Dataset in the Project Browser
/// (e.g., "Independent", "Dependent", "Calculated").
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VectorList {
    pub name: String,
    #[serde(default)]
    pub is_calculated_folder: bool,
    pub vector_names: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SliceKind {
    ExcludeBad,  // Cut out trips, frozen sensors, outages
    IncludeOnly, // Restrict identification strictly to these excitation windows
}

impl SliceKind {
    pub fn label(&self) -> &'static str {
        match self {
            SliceKind::ExcludeBad => "Exclude (Bad)",
            SliceKind::IncludeOnly => "Include (Good)",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DataSlice {
    pub name: String,
    pub start_sec: f64,
    pub end_sec: f64,
    pub kind: SliceKind,
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StudioDataset {
    pub name: String,
    pub source: String,
    /// Optional Unix epoch seconds of `timestamps_sec[0]` (for real Date/Time X-axis formatting).
    #[serde(default)]
    pub start_epoch_sec: Option<f64>,
    pub timestamps_sec: Vec<f64>,
    pub vectors: Vec<DataVector>,
    pub slices: Vec<DataSlice>,
    /// Full audit ledger of non-destructive interpolations applied on top of sacred raw data.
    #[serde(default)]
    pub interpolations: Vec<InterpolationEdit>,
    /// User-defined vector folders (Independent, Dependent, Calculated, etc.) under this dataset.
    #[serde(default)]
    pub vector_lists: Vec<VectorList>,
    #[serde(default)]
    pub next_edit_id: u64,
}

impl StudioDataset {
    /// Ensure every raw vector preserves its sacred original `raw_values` snapshot.
    pub fn ensure_raw_values(&mut self) {
        for v in &mut self.vectors {
            if v.raw_values.is_empty() && !v.values.is_empty() {
                v.raw_values = v.values.clone();
            }
        }
    }

    /// Format a relative timestamp `t_sec` as an actual calendar date/time when `start_epoch_sec`
    /// is available, or as `HH:MM:SS` elapsed time otherwise.
    pub fn format_time(&self, t_sec: f64, include_seconds: bool) -> String {
        if let Some(epoch0) = self.start_epoch_sec {
            let abs_sec = (epoch0 + t_sec).round() as i64;
            if let Some(dt) = chrono::DateTime::from_timestamp(abs_sec, 0) {
                return if include_seconds {
                    dt.format("%m-%d %H:%M:%S").to_string()
                } else {
                    dt.format("%m-%d %H:%M").to_string()
                };
            }
        }
        let total = t_sec.max(0.0).round() as i64;
        let h = total / 3600;
        let m = (total % 3600) / 60;
        let s = total % 60;
        if include_seconds {
            format!("{:02}:{:02}:{:02}", h, m, s)
        } else {
            format!("{:02}:{:02}", h, m)
        }
    }

    /// Record a non-destructive linear interpolation across `[t_start, t_end]` for `vector_names`,
    /// keeping `raw_values` completely untouched and recomputing effective `values`.
    pub fn add_interpolation(
        &mut self,
        vector_names: Vec<String>,
        t_start: f64,
        t_end: f64,
        note: String,
    ) -> usize {
        self.ensure_raw_values();
        if self.timestamps_sec.len() < 3 || t_end <= t_start || vector_names.is_empty() {
            return 0;
        }
        let first_in = self.timestamps_sec.iter().position(|&t| t >= t_start);
        let last_in = self.timestamps_sec.iter().rposition(|&t| t <= t_end);
        let (Some(i0), Some(i1)) = (first_in, last_in) else {
            return 0;
        };
        if i0 > i1 {
            return 0;
        }
        let sample_count = i1 - i0 + 1;

        self.next_edit_id += 1;
        let id = self.next_edit_id;
        let summary_tag = if vector_names.len() == 1 {
            vector_names[0].clone()
        } else {
            format!("{} vectors", vector_names.len())
        };
        self.interpolations.push(InterpolationEdit {
            id,
            name: format!("Interp_{} ({})", id, summary_tag),
            vector_names,
            start_sec: t_start,
            end_sec: t_end,
            sample_count,
            enabled: true,
            note,
        });
        self.recompute_effective_vectors();
        sample_count
    }

    /// Remove all recorded interpolations whose `[start_sec, end_sec]` overlaps `[t_start, t_end]`
    /// and immediately restore the sacred raw values. Returns the number of edits removed.
    pub fn remove_interpolations_overlapping(&mut self, t_start: f64, t_end: f64) -> usize {
        let before = self.interpolations.len();
        self.interpolations
            .retain(|ed| ed.end_sec < t_start || ed.start_sec > t_end);
        let removed = before - self.interpolations.len();
        if removed > 0 {
            self.recompute_effective_vectors();
        }
        removed
    }

    /// Replay all enabled `InterpolationEdit`s cleanly on top of immutable `raw_values`,
    /// then re-evaluate any derived Calculated formula vectors so everything stays consistent.
    pub fn recompute_effective_vectors(&mut self) {
        self.ensure_raw_values();

        // 1. Restore every raw vector to its sacred unmodified original values
        for v in &mut self.vectors {
            if v.formula.is_none() {
                v.values = v.raw_values.clone();
            }
        }

        // 2. Apply every enabled InterpolationEdit in order
        let edits: Vec<InterpolationEdit> = self
            .interpolations
            .iter()
            .filter(|e| e.enabled && e.end_sec > e.start_sec)
            .cloned()
            .collect();

        for ed in &edits {
            let first_in = self.timestamps_sec.iter().position(|&t| t >= ed.start_sec);
            let last_in = self.timestamps_sec.iter().rposition(|&t| t <= ed.end_sec);
            let (Some(i0), Some(i1)) = (first_in, last_in) else {
                continue;
            };
            if i0 > i1 || self.timestamps_sec.len() < 3 {
                continue;
            }
            let left_anchor = i0.saturating_sub(1);
            let right_anchor = (i1 + 1).min(self.timestamps_sec.len() - 1);
            let t_left = self.timestamps_sec[left_anchor];
            let t_right = self.timestamps_sec[right_anchor];
            let span = (t_right - t_left).max(1e-9);

            for v in &mut self.vectors {
                if !ed.vector_names.iter().any(|n| n == &v.name) {
                    continue;
                }
                if right_anchor >= v.values.len() {
                    continue;
                }
                let y_left = v.values[left_anchor];
                let y_right = v.values[right_anchor];
                for k in i0..=i1 {
                    let frac = ((self.timestamps_sec[k] - t_left) / span).clamp(0.0, 1.0);
                    v.values[k] = y_left + frac * (y_right - y_left);
                }
            }
        }

        // 3. Re-evaluate derived Calculated formula vectors on top of updated effective vectors
        let row_cnt = self.row_count();
        for idx in 0..self.vectors.len() {
            let Some(formula) = self.vectors[idx].formula.clone() else {
                continue;
            };
            let mut map = HashMap::with_capacity(self.vectors.len());
            for (j, v) in self.vectors.iter().enumerate() {
                if j != idx {
                    map.insert(v.name.clone(), v.values.clone());
                }
            }
            if let Ok(vals) = evaluate_formula(&formula, &map, row_cnt) {
                self.vectors[idx].values = vals;
            }
        }
    }

    /// Ensure the auto-managed "Calculated" folder exists and return its index.
    pub fn ensure_calculated_folder(&mut self) -> usize {
        if let Some(pos) = self.vector_lists.iter().position(|l| l.is_calculated_folder) {
            return pos;
        }
        self.vector_lists.push(VectorList {
            name: "Calculated".to_string(),
            is_calculated_folder: true,
            vector_names: Vec::new(),
        });
        self.vector_lists.len() - 1
    }

    /// Add a new user Vector List (folder) under this dataset.
    pub fn add_vector_list(&mut self, name: String, vector_names: Vec<String>) -> usize {
        self.vector_lists.push(VectorList {
            name,
            is_calculated_folder: false,
            vector_names,
        });
        self.vector_lists.len() - 1
    }

    pub fn duration_sec(&self) -> f64 {
        self.timestamps_sec.last().copied().unwrap_or(0.0)
    }

    pub fn row_count(&self) -> usize {
        self.timestamps_sec.len()
    }

    pub fn median_dt(&self) -> f64 {
        if self.timestamps_sec.len() < 2 {
            return 1.0;
        }
        let mut diffs: Vec<f64> = self
            .timestamps_sec
            .windows(2)
            .map(|w| w[1] - w[0])
            .filter(|&d| d > 1e-6)
            .collect();
        if diffs.is_empty() {
            return 1.0;
        }
        diffs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        diffs[diffs.len() / 2]
    }

    pub fn find_vector(&self, name: &str) -> Option<&DataVector> {
        self.vectors.iter().find(|v| v.name == name)
    }

    /// Add or overwrite a derived Calculated vector via `vector_ops::evaluate_formula`,
    /// automatically organizing it into the dataset's `"Calculated"` folder!
    pub fn add_formula_vector(&mut self, new_name: &str, units: &str, formula: &str) -> Result<VectorStats> {
        let clean_name = new_name.trim();
        if clean_name.is_empty() {
            return Err(anyhow!("Derived vector name cannot be empty"));
        }
        let mut map = HashMap::with_capacity(self.vectors.len());
        for v in &self.vectors {
            map.insert(v.name.clone(), v.values.clone());
        }
        let values = evaluate_formula(formula, &map, self.row_count())?;
        let stats = crate::vector_ops::compute_stats(&values);

        if let Some(existing) = self.vectors.iter_mut().find(|v| v.name == clean_name) {
            existing.raw_values = values.clone();
            existing.values = values;
            existing.formula = Some(formula.to_string());
            existing.description = format!("Calculated: {}", formula);
            if !units.trim().is_empty() {
                existing.units = units.trim().to_string();
            }
        } else {
            self.vectors.push(DataVector {
                name: clean_name.to_string(),
                description: format!("Calculated: {}", formula),
                units: units.trim().to_string(),
                role: VectorRole::Unused,
                formula: Some(formula.to_string()),
                raw_values: values.clone(),
                values,
            });
        }

        // Auto-create & populate the "Calculated" folder!
        let calc_idx = self.ensure_calculated_folder();
        if !self.vector_lists[calc_idx]
            .vector_names
            .iter()
            .any(|n| n == clean_name)
        {
            self.vector_lists[calc_idx]
                .vector_names
                .push(clean_name.to_string());
        }
        Ok(stats)
    }

    /// Edit an existing derived Calculated vector's name, units, and/or formula in-place,
    /// keeping folder memberships and downstream calculated vectors in sync.
    pub fn update_formula_vector(
        &mut self,
        original_name: &str,
        new_name: &str,
        units: &str,
        formula: &str,
    ) -> Result<VectorStats> {
        let clean_name = new_name.trim();
        if clean_name.is_empty() {
            return Err(anyhow!("Derived vector name cannot be empty"));
        }
        let Some(idx) = self.vectors.iter().position(|v| v.name == original_name) else {
            return Err(anyhow!("Calculated vector '{}' not found", original_name));
        };
        if self.vectors[idx].formula.is_none() {
            return Err(anyhow!("Vector '{}' is a raw vector and cannot be edited", original_name));
        }
        if clean_name != original_name && self.vectors.iter().any(|v| v.name == clean_name) {
            return Err(anyhow!("A vector named '{}' already exists in this dataset", clean_name));
        }

        let mut map = HashMap::with_capacity(self.vectors.len());
        for (j, v) in self.vectors.iter().enumerate() {
            if j != idx {
                map.insert(v.name.clone(), v.values.clone());
            }
        }
        let values = evaluate_formula(formula, &map, self.row_count())?;
        let stats = crate::vector_ops::compute_stats(&values);

        {
            let target = &mut self.vectors[idx];
            target.name = clean_name.to_string();
            target.units = units.trim().to_string();
            target.formula = Some(formula.to_string());
            target.description = format!("Calculated: {}", formula);
            target.raw_values = values.clone();
            target.values = values;
        }

        if clean_name != original_name {
            for list in &mut self.vector_lists {
                for n in &mut list.vector_names {
                    if n == original_name {
                        *n = clean_name.to_string();
                    }
                }
            }
            for ed in &mut self.interpolations {
                for n in &mut ed.vector_names {
                    if n == original_name {
                        *n = clean_name.to_string();
                    }
                }
            }
        }

        let calc_idx = self.ensure_calculated_folder();
        if !self.vector_lists[calc_idx]
            .vector_names
            .iter()
            .any(|n| n == clean_name)
        {
            self.vector_lists[calc_idx]
                .vector_names
                .push(clean_name.to_string());
        }

        self.recompute_effective_vectors();
        Ok(stats)
    }

    /// Compute clean contiguous `[start_sec, end_sec]` intervals after applying enabled
    /// `IncludeOnly` (union) minus enabled `ExcludeBad` slices!
    pub fn valid_time_intervals(&self) -> Vec<(f64, f64)> {
        let dur = self.duration_sec();
        if dur <= 0.0 {
            return Vec::new();
        }

        let includes: Vec<(f64, f64)> = self
            .slices
            .iter()
            .filter(|s| s.enabled && s.kind == SliceKind::IncludeOnly && s.end_sec > s.start_sec)
            .map(|s| (s.start_sec.clamp(0.0, dur), s.end_sec.clamp(0.0, dur)))
            .collect();

        let mut intervals = if includes.is_empty() {
            vec![(0.0, dur)]
        } else {
            merge_intervals(includes)
        };

        let excludes: Vec<(f64, f64)> = self
            .slices
            .iter()
            .filter(|s| s.enabled && s.kind == SliceKind::ExcludeBad && s.end_sec > s.start_sec)
            .map(|s| (s.start_sec.clamp(0.0, dur), s.end_sec.clamp(0.0, dur)))
            .collect();

        for (ex_s, ex_e) in merge_intervals(excludes) {
            let mut next = Vec::new();
            for (a, b) in intervals {
                if ex_e <= a || ex_s >= b {
                    next.push((a, b));
                } else {
                    if ex_s > a {
                        next.push((a, ex_s));
                    }
                    if ex_e < b {
                        next.push((ex_e, b));
                    }
                }
            }
            intervals = next;
        }

        intervals
    }

    /// Linearly resample a named vector onto `[t_start, t_end]` at uniform step `dt`.
    #[allow(dead_code)]
    pub fn resample_vector(&self, vec_name: &str, t_start: f64, t_end: f64, dt: f64) -> Option<(Vec<f64>, Vec<f64>)> {
        let v = self.find_vector(vec_name)?;
        if self.timestamps_sec.is_empty() || dt <= 0.0 || t_end <= t_start {
            return None;
        }
        let ts = &self.timestamps_sec;
        let ys = &v.values;
        let mut grid_t = Vec::new();
        let mut grid_y = Vec::new();
        let mut cursor = 0usize;
        let mut t = t_start;
        while t <= t_end + 1e-9 {
            while cursor + 1 < ts.len() && ts[cursor + 1] < t {
                cursor += 1;
            }
            let val = if t <= ts[0] {
                ys[0]
            } else if cursor + 1 >= ts.len() {
                ys[ys.len() - 1]
            } else {
                let t0 = ts[cursor];
                let t1 = ts[cursor + 1];
                let y0 = ys[cursor];
                let y1 = ys[cursor + 1];
                if (t1 - t0).abs() < 1e-12 {
                    y0
                } else {
                    let frac = ((t - t0) / (t1 - t0)).clamp(0.0, 1.0);
                    y0 + frac * (y1 - y0)
                }
            };
            grid_t.push(t);
            grid_y.push(val);
            t += dt;
        }
        Some((grid_t, grid_y))
    }

    /// Anti-aliased resampling onto `[t_start, t_end]` at uniform step `dt`:
    ///   • When downsampling (`dt > 1.4 * median_dt`): averages all raw samples inside `[t - dt/2, t + dt/2]`
    ///     so high-frequency plant noise never aliases into long-TTSS identification!
    ///   • When upsampling / matching native cadence: falls back to exact linear interpolation.
    pub fn resample_vector_anti_aliased(
        &self,
        vec_name: &str,
        t_start: f64,
        t_end: f64,
        dt: f64,
    ) -> Option<(Vec<f64>, Vec<f64>)> {
        let raw_dt = self.median_dt();
        if dt <= raw_dt * 1.4 {
            return self.resample_vector(vec_name, t_start, t_end, dt);
        }
        let v = self.find_vector(vec_name)?;
        if self.timestamps_sec.is_empty() || dt <= 0.0 || t_end <= t_start {
            return None;
        }
        let ts = &self.timestamps_sec;
        let ys = &v.values;
        let half = 0.5 * dt;
        let mut grid_t = Vec::new();
        let mut grid_y = Vec::new();
        let mut lo_cur = ts.partition_point(|&x| x < t_start - half);
        let mut t = t_start;
        while t <= t_end + 1e-9 {
            let win_lo = t - half;
            let win_hi = t + half;
            while lo_cur < ts.len() && ts[lo_cur] < win_lo {
                lo_cur += 1;
            }
            let mut hi_cur = lo_cur;
            let mut sum = 0.0;
            let mut cnt = 0usize;
            while hi_cur < ts.len() && ts[hi_cur] <= win_hi {
                let y = ys[hi_cur];
                if y.is_finite() {
                    sum += y;
                    cnt += 1;
                }
                hi_cur += 1;
            }
            let val = if cnt > 0 {
                sum / (cnt as f64)
            } else {
                let idx = lo_cur.min(ys.len() - 1);
                ys[idx]
            };
            grid_t.push(t);
            grid_y.push(val);
            t += dt;
        }
        Some((grid_t, grid_y))
    }
}

fn merge_intervals(mut raw: Vec<(f64, f64)>) -> Vec<(f64, f64)> {
    raw.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    let mut out: Vec<(f64, f64)> = Vec::new();
    for (s, e) in raw {
        if let Some(last) = out.last_mut() {
            if s <= last.1 {
                last.1 = last.1.max(e);
                continue;
            }
        }
        out.push((s, e));
    }
    out
}

/// Per-cell steady-state gain constraint in a Case (`[dependent][independent]`):
///   • Blank  → `Free` (unconstrained)
///   • `0`    → `Zero` (exclude relationship)
///   • Number → `FixedGain(k)` (exact steady-state gain equality constraint `K_ss = k`)
///   • `+`/`-`→ optional sign shorthand
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum GainConstraint {
    Free,
    Zero,
    FixedGain(f64),
    Positive,
    Negative,
}

impl GainConstraint {
    /// Parse a user-entered gain constraint box string.
    /// Returns `None` if the text is not a valid blank / `0` / float / `+` / `-`.
    pub fn parse(raw: &str) -> Option<Self> {
        let s = raw.trim();
        if s.is_empty() {
            return Some(GainConstraint::Free);
        }
        if s == "+" {
            return Some(GainConstraint::Positive);
        }
        if s == "-" {
            return Some(GainConstraint::Negative);
        }
        if let Ok(v) = s.parse::<f64>() {
            if !v.is_finite() {
                return None;
            }
            if v.abs() < 1e-12 {
                return Some(GainConstraint::Zero);
            }
            return Some(GainConstraint::FixedGain(v));
        }
        None
    }

    pub fn is_active(self) -> bool {
        !matches!(self, GainConstraint::Zero)
    }

    pub fn is_constrained(self) -> bool {
        matches!(
            self,
            GainConstraint::FixedGain(_) | GainConstraint::Positive | GainConstraint::Negative
        )
    }

    pub fn badge(self) -> String {
        match self {
            GainConstraint::Free => String::new(),
            GainConstraint::Zero => "0".to_string(),
            GainConstraint::FixedGain(k) => format!("K={:+.3}", k),
            GainConstraint::Positive => "+".to_string(),
            GainConstraint::Negative => "-".to_string(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ModelFamily {
    Subspace,
    Fir,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IdentifiedInputCurve {
    pub input_idx: usize,
    pub input_name: String,
    pub constraint: GainConstraint,
    /// Steady-state gain (EU/EU) for self-regulating CVs, or steady-state ramp rate (EU/min per unit MV) for integrating CVs.
    pub steady_state_gain: f64,
    #[serde(default)]
    pub is_integrating: bool,
    pub step_curve: Vec<f64>,
    pub fopdt_params: Option<(f64, f64, f64)>, // Optional FOPDT approximation (K, tau, dead_time)
}

/// One candidate model inside a DMCplus Identification Bank (e.g., Subspace 360m [Unc], FIR 180m [Con]).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CandidateModelResult {
    pub label: String,
    pub family: ModelFamily,
    pub ttss_min: f64,
    /// Actual identification time step in seconds (`ttss_min * 60 / horizon_steps`)
    #[serde(default)]
    pub dt_sec: f64,
    #[serde(default)]
    pub is_integrating: bool,
    pub horizon_steps: usize,
    pub constrained: bool,
    pub state_order: Option<usize>,
    pub r2: f64,
    pub rmse: f64,
    pub n_samples: usize,
    /// Optional start epoch of the primary dataset (for real Date/Time X-axis on Predict)
    #[serde(default)]
    pub start_epoch_sec: Option<f64>,
    /// Sample lengths of each contiguous clean segment (breaks Predict lines cleanly across excluded slices)
    #[serde(default)]
    pub segment_lengths: Vec<usize>,
    pub times: Vec<f64>,
    pub measured: Vec<f64>,
    pub predicted: Vec<f64>,
    pub curves: Vec<IdentifiedInputCurve>,
}

/// One DMC3-style Subspace Parameter Trial row (defines exact TTSS & resolution independently of Master `Ts`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubspaceTrial {
    pub ttss_min: f64,
    pub coeffs: usize,     // Horizon steps covering full TTSS (dt_trial = ttss_min * 60 / coeffs)
    pub oversample: usize, // Oversample ratio metadata (e.g. 2..4)
    pub max_order: usize,  // Maximum Hankel SVD order (Auto selects <= max_order)
    pub enabled: bool,
}

impl SubspaceTrial {
    pub fn dt_sec(&self) -> f64 {
        (self.ttss_min.max(0.5) * 60.0) / (self.coeffs.clamp(8, 240) as f64)
    }
}

/// One DMC3-style FIR Parameter Trial row (defines exact TTSS, number of coefficients, and smoothing λ).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FirTrial {
    pub ttss_min: f64,
    pub coeffs: usize,  // Number of FIR coefficients (dt_trial = ttss_min * 60 / coeffs)
    pub smoothing: f64, // Regularization λ
    pub enabled: bool,
}

impl FirTrial {
    pub fn dt_sec(&self) -> f64 {
        (self.ttss_min.max(0.5) * 60.0) / (self.coeffs.clamp(8, 240) as f64)
    }
}

pub const TRIAL_TEMPLATES: &[&str] = &[
    "15 to 60",
    "30 to 90",
    "45 to 180",
    "90 to 360",
    "75 to 600",
];

pub fn build_trial_template(name: &str) -> (Vec<SubspaceTrial>, Vec<FirTrial>) {
    match name {
        "15 to 60" => (
            vec![
                SubspaceTrial { ttss_min: 30.0, coeffs: 60, oversample: 2, max_order: 8, enabled: true },
                SubspaceTrial { ttss_min: 45.0, coeffs: 90, oversample: 2, max_order: 8, enabled: true },
                SubspaceTrial { ttss_min: 60.0, coeffs: 60, oversample: 3, max_order: 10, enabled: true },
            ],
            vec![
                FirTrial { ttss_min: 15.0, coeffs: 30, smoothing: 3.0, enabled: true },
                FirTrial { ttss_min: 30.0, coeffs: 60, smoothing: 4.0, enabled: true },
                FirTrial { ttss_min: 45.0, coeffs: 90, smoothing: 5.0, enabled: true },
                FirTrial { ttss_min: 60.0, coeffs: 60, smoothing: 5.0, enabled: true },
            ],
        ),
        "30 to 90" => (
            vec![
                SubspaceTrial { ttss_min: 60.0, coeffs: 60, oversample: 3, max_order: 10, enabled: true },
                SubspaceTrial { ttss_min: 90.0, coeffs: 90, oversample: 3, max_order: 10, enabled: true },
            ],
            vec![
                FirTrial { ttss_min: 30.0, coeffs: 60, smoothing: 4.0, enabled: true },
                FirTrial { ttss_min: 45.0, coeffs: 90, smoothing: 5.0, enabled: true },
                FirTrial { ttss_min: 60.0, coeffs: 60, smoothing: 5.0, enabled: true },
                FirTrial { ttss_min: 90.0, coeffs: 90, smoothing: 5.0, enabled: true },
            ],
        ),
        "90 to 360" => (
            vec![
                SubspaceTrial { ttss_min: 240.0, coeffs: 80, oversample: 3, max_order: 12, enabled: true },
                SubspaceTrial { ttss_min: 300.0, coeffs: 100, oversample: 4, max_order: 12, enabled: true },
                SubspaceTrial { ttss_min: 360.0, coeffs: 120, oversample: 4, max_order: 12, enabled: true },
            ],
            vec![
                FirTrial { ttss_min: 90.0, coeffs: 90, smoothing: 5.0, enabled: true },
                FirTrial { ttss_min: 120.0, coeffs: 120, smoothing: 5.0, enabled: true },
                FirTrial { ttss_min: 180.0, coeffs: 90, smoothing: 5.0, enabled: true },
                FirTrial { ttss_min: 240.0, coeffs: 120, smoothing: 5.0, enabled: true },
                FirTrial { ttss_min: 300.0, coeffs: 60, smoothing: 5.0, enabled: true },
                FirTrial { ttss_min: 360.0, coeffs: 120, smoothing: 5.0, enabled: true },
            ],
        ),
        "75 to 600" => (
            vec![
                SubspaceTrial { ttss_min: 300.0, coeffs: 100, oversample: 4, max_order: 12, enabled: true },
                SubspaceTrial { ttss_min: 450.0, coeffs: 90, oversample: 4, max_order: 12, enabled: true },
                SubspaceTrial { ttss_min: 600.0, coeffs: 120, oversample: 4, max_order: 12, enabled: true },
            ],
            vec![
                FirTrial { ttss_min: 75.0, coeffs: 75, smoothing: 5.0, enabled: true },
                FirTrial { ttss_min: 150.0, coeffs: 75, smoothing: 5.0, enabled: true },
                FirTrial { ttss_min: 300.0, coeffs: 100, smoothing: 5.0, enabled: true },
                FirTrial { ttss_min: 450.0, coeffs: 90, smoothing: 5.0, enabled: true },
                FirTrial { ttss_min: 600.0, coeffs: 120, smoothing: 5.0, enabled: true },
            ],
        ),
        // Default: "45 to 180"
        _ => (
            vec![
                SubspaceTrial { ttss_min: 90.0, coeffs: 90, oversample: 3, max_order: 10, enabled: true },
                SubspaceTrial { ttss_min: 120.0, coeffs: 120, oversample: 3, max_order: 10, enabled: true },
                SubspaceTrial { ttss_min: 180.0, coeffs: 90, oversample: 4, max_order: 10, enabled: true },
            ],
            vec![
                FirTrial { ttss_min: 45.0, coeffs: 90, smoothing: 5.0, enabled: true },
                FirTrial { ttss_min: 60.0, coeffs: 60, smoothing: 5.0, enabled: true },
                FirTrial { ttss_min: 90.0, coeffs: 90, smoothing: 5.0, enabled: true },
                FirTrial { ttss_min: 120.0, coeffs: 120, smoothing: 5.0, enabled: true },
                FirTrial { ttss_min: 180.0, coeffs: 90, smoothing: 5.0, enabled: true },
            ],
        ),
    }
}

/// All candidate models identified for a single CV in an Identification Case.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CaseCvBankResult {
    pub cv_idx: usize,
    pub cv_name: String,
    pub candidates: Vec<CandidateModelResult>,
    pub selected_candidate: usize,
}

/// Parse a comma/space-separated list of TTSS values in minutes (e.g. "45, 90, 120").
pub fn parse_ttss_list(text: &str) -> Vec<f64> {
    let mut vals: Vec<f64> = text
        .split(|c: char| c == ',' || c == ';' || c.is_whitespace())
        .filter(|s| !s.is_empty())
        .filter_map(|s| s.parse::<f64>().ok())
        .filter(|&v| v.is_finite() && v > 0.05)
        .collect();
    vals.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    vals.dedup_by(|a, b| (*a - *b).abs() < 1e-4);
    vals
}

/// A DMCplus-style Identification Case under the Controller section.
/// During identification, variables are simply **Dependents (Y)** and **Independents (U)**
/// picked freely from the Case's Dataset(s) — MV / DV / CV controller roles are only assigned
/// later when promoting curves into the Master Model.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IdCase {
    pub name: String,
    /// Optional Case Folder name (e.g. "Product Qualities", "Mass Balance") for organizing large controllers.
    #[serde(default)]
    pub folder: String,
    pub dataset_indices: Vec<usize>, // Which project datasets feed this Case
    /// Optional Case-local sample time in seconds (`None` = inherit Master Model `sample_time`).
    #[serde(default)]
    pub sample_time_sec: Option<f64>,
    /// Case-local Dependent (output / Y) vector names chosen from the dataset(s)
    #[serde(default, alias = "case_cvs")]
    pub dependents: Vec<String>,
    /// Case-local Independent (input / U) vector names chosen from the dataset(s)
    #[serde(default, alias = "case_mvs")]
    pub independents: Vec<String>,
    #[serde(default, alias = "active_cvs")]
    pub active_dependents: Vec<bool>,
    #[serde(default, alias = "active_mvs")]
    pub active_independents: Vec<bool>,
    /// Per-dependent stability flag: `false` = Stable (self-regulating), `true` = Ramp (integrating).
    #[serde(default)]
    pub dependent_is_ramp: Vec<bool>,
    /// Optional nonlinear transform per Dependent name (applied before linear Subspace/FIR identification).
    #[serde(default)]
    pub dependent_transforms: HashMap<String, crate::model::VariableTransform>,
    /// Optional steady-state gain constraints `[dep_idx][ind_idx]`:
    /// blank `""` = Free, `"0"` = Zero/Exclude, `"1.25"` / `"-0.4"` = Fixed Steady-State Gain, `+`/`-` = Sign.
    #[serde(default)]
    pub gain_constraints: Vec<Vec<String>>,
    /// Optional explicit mapping from Case variable name -> Dataset vector name (defaults to exact name)
    #[serde(default)]
    pub tag_to_vector: HashMap<String, String>,

    // DMC3 / DMCplus Multi-TTSS Parameter Trials
    pub run_subspace: bool,
    #[serde(default)]
    pub trial_template: String,
    #[serde(default)]
    pub subspace_trials: Vec<SubspaceTrial>,
    #[serde(default)]
    pub fir_trials: Vec<FirTrial>,
    #[serde(default)]
    pub subspace_ttss_text: String, // Legacy text fallback for pre-v2.1 projects
    pub subspace_order: Option<usize>, // None = Auto via Hankel SVD knee; Some(n) = fixed state order override
    pub run_fir: bool,
    #[serde(default)]
    pub fir_ttss_text: String, // Legacy text fallback for pre-v2.1 projects
    pub fir_smoothness: f64,   // Default λ when adding a new FIR trial
    pub run_unconstrained: bool,
    pub run_constrained: bool,

    #[serde(skip)]
    pub results: Vec<CaseCvBankResult>,
    #[serde(skip)]
    pub last_status: String,
}

impl IdCase {
    /// Create a brand-new **empty** Identification Case (no pre-populated variables or constraints).
    pub fn new(name: String, _master: &StudioModel, dataset_count: usize) -> Self {
        let tmpl = "45 to 180";
        let (sub_trials, fir_trials) = build_trial_template(tmpl);
        Self {
            name,
            folder: String::new(),
            dataset_indices: if dataset_count > 0 { vec![0] } else { Vec::new() },
            sample_time_sec: None,
            dependents: Vec::new(),
            independents: Vec::new(),
            active_dependents: Vec::new(),
            active_independents: Vec::new(),
            dependent_is_ramp: Vec::new(),
            dependent_transforms: HashMap::new(),
            gain_constraints: Vec::new(),
            tag_to_vector: HashMap::new(),
            run_subspace: true,
            trial_template: tmpl.to_string(),
            subspace_trials: sub_trials,
            fir_trials,
            subspace_ttss_text: String::new(),
            subspace_order: None,
            run_fir: true,
            fir_ttss_text: String::new(),
            fir_smoothness: 5.0,
            run_unconstrained: true,
            run_constrained: true,
            results: Vec::new(),
            last_status: "Select dataset(s), pick Independents & Dependents, then click Identify Case.".to_string(),
        }
    }

    pub fn apply_trial_template(&mut self, name: &str) {
        let (sub, fir) = build_trial_template(name);
        self.trial_template = name.to_string();
        self.subspace_trials = sub;
        self.fir_trials = fir;
    }

    #[allow(dead_code)]
    pub fn effective_sample_time(&self, master: &StudioModel) -> f64 {
        self.sample_time_sec.unwrap_or(master.sample_time).max(0.1)
    }

    pub fn sync_dimensions(&mut self, dataset_count: usize) {
        let n_dep = self.dependents.len();
        let n_ind = self.independents.len();
        self.active_dependents.resize(n_dep, true);
        self.active_independents.resize(n_ind, true);
        self.dependent_is_ramp.resize(n_dep, false);

        self.gain_constraints.resize(n_dep, vec![String::new(); n_ind]);
        for row in &mut self.gain_constraints {
            row.resize(n_ind, String::new());
        }

        // Seamless migration for older saved projects that stored only `subspace_ttss_text` / `fir_ttss_text`
        if self.subspace_trials.is_empty() && self.fir_trials.is_empty() {
            let sub_vals = parse_ttss_list(&self.subspace_ttss_text);
            let fir_vals = parse_ttss_list(&self.fir_ttss_text);
            if !sub_vals.is_empty() || !fir_vals.is_empty() {
                for t in sub_vals {
                    self.subspace_trials.push(SubspaceTrial {
                        ttss_min: t,
                        coeffs: 90,
                        oversample: 3,
                        max_order: 10,
                        enabled: true,
                    });
                }
                for t in fir_vals {
                    self.fir_trials.push(FirTrial {
                        ttss_min: t,
                        coeffs: 90,
                        smoothing: self.fir_smoothness.max(1.0),
                        enabled: true,
                    });
                }
                self.trial_template = "Custom".to_string();
            } else {
                self.apply_trial_template("45 to 180");
            }
        }

        self.dataset_indices.retain(|&idx| idx < dataset_count);
        if self.dataset_indices.is_empty() && dataset_count > 0 {
            self.dataset_indices.push(0);
        }
    }

    pub fn add_dependent(&mut self, name: String) {
        if !self.dependents.contains(&name) {
            self.dependents.push(name);
            let n_ind = self.independents.len();
            self.active_dependents.push(true);
            self.dependent_is_ramp.push(false);
            self.gain_constraints.push(vec![String::new(); n_ind]);
        }
    }

    pub fn add_independent(&mut self, name: String) {
        if !self.independents.contains(&name) {
            self.independents.push(name);
            self.active_independents.push(true);
            for row in &mut self.gain_constraints {
                row.push(String::new());
            }
        }
    }

    pub fn remove_dependent(&mut self, idx: usize) {
        if idx < self.dependents.len() {
            self.dependents.remove(idx);
            if idx < self.active_dependents.len() {
                self.active_dependents.remove(idx);
            }
            if idx < self.dependent_is_ramp.len() {
                self.dependent_is_ramp.remove(idx);
            }
            if idx < self.gain_constraints.len() {
                self.gain_constraints.remove(idx);
            }
        }
    }

    pub fn remove_independent(&mut self, idx: usize) {
        if idx < self.independents.len() {
            self.independents.remove(idx);
            if idx < self.active_independents.len() {
                self.active_independents.remove(idx);
            }
            for row in &mut self.gain_constraints {
                if idx < row.len() {
                    row.remove(idx);
                }
            }
        }
    }

    pub fn clear_dependents(&mut self) {
        self.dependents.clear();
        self.active_dependents.clear();
        self.dependent_is_ramp.clear();
        self.gain_constraints.clear();
        self.results.clear();
    }

    pub fn clear_independents(&mut self) {
        self.independents.clear();
        self.active_independents.clear();
        for row in &mut self.gain_constraints {
            row.clear();
        }
        self.results.clear();
    }

    #[allow(dead_code)]
    pub fn clear_variables(&mut self) {
        self.dependents.clear();
        self.independents.clear();
        self.active_dependents.clear();
        self.active_independents.clear();
        self.gain_constraints.clear();
        self.results.clear();
    }

    #[allow(dead_code)]
    pub fn set_gain_constraint(&mut self, dep_idx: usize, ind_idx: usize, text: impl Into<String>) {
        if let Some(row) = self.gain_constraints.get_mut(dep_idx) {
            if let Some(cell) = row.get_mut(ind_idx) {
                *cell = text.into();
            }
        }
    }

    pub fn clear_gain_constraints(&mut self) {
        for row in &mut self.gain_constraints {
            for cell in row.iter_mut() {
                cell.clear();
            }
        }
    }

    #[allow(dead_code)]
    pub fn parsed_constraint(&self, dep_idx: usize, ind_idx: usize) -> GainConstraint {
        self.gain_constraints
            .get(dep_idx)
            .and_then(|r| r.get(ind_idx))
            .and_then(|s| GainConstraint::parse(s))
            .unwrap_or(GainConstraint::Free)
    }

    pub fn active_constraint_count(&self) -> usize {
        self.gain_constraints
            .iter()
            .flat_map(|r| r.iter())
            .filter(|s| !s.trim().is_empty())
            .count()
    }

    pub fn resolve_vector_name<'a>(&'a self, var_name: &'a str) -> &'a str {
        self.tag_to_vector
            .get(var_name)
            .map(|s| s.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(var_name)
    }
}

fn default_schema_version() -> u32 {
    2
}

/// Top-level AuTHRity Model Studio Workspace (DMCplus Project).
/// Persists datasets (with sacred raw data, folders, slices, non-destructive interpolations,
/// and calculated formulas), all Identification Cases, and the Master Model + provenance.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StudioProject {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    pub project_name: String,
    #[serde(default)]
    pub last_saved_utc: String,
    pub datasets: Vec<StudioDataset>,
    pub master: StudioModel,
    pub cases: Vec<IdCase>,
    /// Named folders for organizing Identification Cases (e.g. "Product Qualities", "Mass Balance")
    #[serde(default)]
    pub case_folders: Vec<String>,
    /// Provenance strings for Master Model cells: `[cv][mv]` and `[cv][dv]`
    pub mv_provenance: Vec<Vec<String>>,
    pub dv_provenance: Vec<Vec<String>>,
}

impl Default for StudioProject {
    fn default() -> Self {
        let master = StudioModel::default();
        let mut proj = Self {
            schema_version: default_schema_version(),
            project_name: "AuTHRity_DMC_Project".to_string(),
            last_saved_utc: String::new(),
            datasets: Vec::new(),
            master,
            cases: Vec::new(),
            case_folders: Vec::new(),
            mv_provenance: Vec::new(),
            dv_provenance: Vec::new(),
        };
        proj.cases.push(IdCase::new("Case_1_Main".to_string(), &proj.master, 0));
        proj.sync_all();
        proj
    }
}

impl StudioProject {
    /// Create a completely fresh project (used on startup & File -> New Project).
    /// Uses standard industrial column timing (Ts = 60s, P = 180 -> 180 min TTSS) and an empty Master Model.
    pub fn new_blank() -> Self {
        let mut proj = Self::default();
        proj.project_name = "Untitled_DMC_Project".to_string();
        proj.master.kind = ModelKind::StepResponse;
        proj.master.sample_time = 60.0;
        proj.master.prediction_horizon = 180;
        proj.master.control_horizon = 30;
        proj.master.cvs.clear();
        proj.master.mvs.clear();
        proj.master.dvs.clear();
        proj.master.name = "New_Controller".to_string();
        proj.cases.clear();
        proj.cases.push(IdCase::new("Case_1".to_string(), &proj.master, 0));
        proj.sync_all();
        proj
    }
    pub fn sync_all(&mut self) {
        self.master.sync_dimensions();
        let n_cv = self.master.cvs.len();
        let n_mv = self.master.mvs.len();
        let n_dv = self.master.dvs.len();

        self.mv_provenance.resize(n_cv, vec!["Manual".to_string(); n_mv]);
        for row in &mut self.mv_provenance {
            row.resize(n_mv, "Manual".to_string());
        }
        self.dv_provenance.resize(n_cv, vec!["Manual".to_string(); n_dv]);
        for row in &mut self.dv_provenance {
            row.resize(n_dv, "Manual".to_string());
        }

        for ds in &mut self.datasets {
            ds.ensure_raw_values();
        }
        let ds_count = self.datasets.len();
        for case in &mut self.cases {
            case.sync_dimensions(ds_count);
            if !case.folder.is_empty() && !self.case_folders.contains(&case.folder) {
                self.case_folders.push(case.folder.clone());
            }
        }
    }

    /// Find or auto-create a Master Model CV by name, seeding units/description/limits from datasets if available.
    fn ensure_master_cv(&mut self, name: &str) -> usize {
        if let Some(pos) = self.master.cvs.iter().position(|c| c.name == name) {
            return pos;
        }
        let mut cv = StudioCv::new(self.master.cvs.len() + 1);
        cv.name = name.to_string();
        if let Some(vec) = self.datasets.iter().find_map(|ds| ds.find_vector(name)) {
            cv.description = vec.description.clone();
            cv.units = vec.units.clone();
            let st = crate::vector_ops::compute_stats(&vec.values);
            cv.low = st.min;
            cv.high = st.max;
            cv.low_low = st.min - st.std;
            cv.high_high = st.max + st.std;
            cv.target = st.mean;
            cv.ece_high = (st.std * 0.5).max(0.1);
            cv.ece_low = (st.std * 0.5).max(0.1);
            cv.dyn_ece_high = cv.ece_high;
            cv.dyn_ece_low = cv.ece_low;
        }
        self.master.cvs.push(cv);
        self.sync_all();
        self.master.cvs.len() - 1
    }

    /// Find or auto-create a Master Model MV by name, seeding units/description/limits from datasets if available.
    fn ensure_master_mv(&mut self, name: &str) -> usize {
        if let Some(pos) = self.master.mvs.iter().position(|m| m.name == name) {
            return pos;
        }
        let mut mv = StudioMv::new(self.master.mvs.len() + 1);
        mv.name = name.to_string();
        if let Some(vec) = self.datasets.iter().find_map(|ds| ds.find_vector(name)) {
            mv.description = vec.description.clone();
            mv.units = vec.units.clone();
            let st = crate::vector_ops::compute_stats(&vec.values);
            mv.low = st.min;
            mv.high = st.max;
            mv.low_low = st.min - st.std;
            mv.high_high = st.max + st.std;
            mv.max_move = (st.std * 0.25).max(0.5);
            mv.typical_move = (st.std * 0.5).max(1.0);
        }
        self.master.mvs.push(mv);
        self.sync_all();
        self.master.mvs.len() - 1
    }

    /// Find or auto-create a Master Model DV by name, seeding units/description/limits from datasets if available.
    fn ensure_master_dv(&mut self, name: &str) -> usize {
        if let Some(pos) = self.master.dvs.iter().position(|d| d.name == name) {
            return pos;
        }
        let mut dv = StudioDv::new(self.master.dvs.len() + 1);
        dv.name = name.to_string();
        if let Some(vec) = self.datasets.iter().find_map(|ds| ds.find_vector(name)) {
            dv.description = vec.description.clone();
            dv.units = vec.units.clone();
            let st = crate::vector_ops::compute_stats(&vec.values);
            dv.low = st.min;
            dv.high = st.max;
            dv.typical_move = (st.std * 0.5).max(1.0);
        }
        self.master.dvs.push(dv);
        self.sync_all();
        self.master.dvs.len() - 1
    }

    /// Promote an identified curve from a Case candidate into the Master Model by variable name.
    /// Automatically time-resamples from `(curve_dt_sec, curve.step_curve.len())` onto Master Model's `(Ts, P)`,
    /// and creates any new CV / MV / DV in `master` if it does not exist yet!
    /// Respects cell lock: returns `false` without overwriting if the target Master cell is locked.
    /// `as_dv`: `Some(true)` forces DV, `Some(false)` forces MV, `None` preserves existing Master role (or defaults to MV).
    pub fn promote_curve_to_master_by_name(
        &mut self,
        case_name: &str,
        candidate_label: &str,
        r2: f64,
        cv_name: &str,
        curve: &IdentifiedInputCurve,
        curve_dt_sec: f64,
        as_dv: Option<bool>,
    ) -> bool {
        let master_cv_idx = self.ensure_master_cv(cv_name);
        let is_dv = match as_dv {
            Some(v) => v,
            None => self.master.dvs.iter().any(|d| d.name == curve.input_name),
        };
        let master_in_idx = if is_dv {
            self.ensure_master_dv(&curve.input_name)
        } else {
            self.ensure_master_mv(&curve.input_name)
        };

        // Respect Master cell lock so accidental "Promote All" never overwrites a locked/tuned curve!
        let is_locked = if is_dv {
            self.master.dv_cell_meta[master_cv_idx][master_in_idx].locked
        } else {
            self.master.mv_cell_meta[master_cv_idx][master_in_idx].locked
        };
        if is_locked {
            return false;
        }

        let p = self.master.prediction_horizon;
        let master_ts = self.master.sample_time.max(0.1);
        let src_dt = if curve_dt_sec > 0.05 { curve_dt_sec } else { master_ts };
        if curve.is_integrating {
            self.master.cvs[master_cv_idx].is_integrating = true;
        }
        if let Some(xf) = self
            .cases
            .iter()
            .find(|c| c.name == case_name)
            .and_then(|c| c.dependent_transforms.get(cv_name))
            .filter(|xf| xf.is_active())
            .cloned()
        {
            self.master.cvs[master_cv_idx].transform = xf;
        }
        let is_int = self.master.cvs[master_cv_idx].is_integrating;
        let adapted = crate::model::resample_step_curve(&curve.step_curve, src_dt, master_ts, p, is_int);

        let prov = format!("{} | {} | R²={:.3}", case_name, candidate_label, r2);

        if self.master.kind == ModelKind::Parametric {
            self.master.materialize_fopdt_to_step_coefficients();
            self.master.kind = ModelKind::StepResponse;
        }

        if is_dv {
            self.master.dv_coefficients[master_cv_idx][master_in_idx] = adapted.clone();
            self.master.dv_cell_meta[master_cv_idx][master_in_idx].base_curve = adapted;
            self.master.dv_cell_meta[master_cv_idx][master_in_idx].ops.clear();
            self.dv_provenance[master_cv_idx][master_in_idx] = prov;
            if let Some((k, tau, theta)) = curve.fopdt_params {
                self.master.gain_dv[master_cv_idx][master_in_idx] = k;
                self.master.tau_dv[master_cv_idx][master_in_idx] = tau;
                self.master.dead_time_dv[master_cv_idx][master_in_idx] = theta;
            }
        } else {
            self.master.step_coefficients[master_cv_idx][master_in_idx] = adapted.clone();
            self.master.mv_cell_meta[master_cv_idx][master_in_idx].base_curve = adapted;
            self.master.mv_cell_meta[master_cv_idx][master_in_idx].ops.clear();
            self.mv_provenance[master_cv_idx][master_in_idx] = prov;
            if let Some((k, tau, theta)) = curve.fopdt_params {
                self.master.gain[master_cv_idx][master_in_idx] = k;
                self.master.tau[master_cv_idx][master_in_idx] = tau;
                self.master.dead_time[master_cv_idx][master_in_idx] = theta;
            }
        }
        true
    }

    /// Crash-safe atomic save (`write temp file -> rename`) using compact JSON so
    /// multi-week projects with 20k+ row datasets save rapidly and never corrupt on power loss.
    pub fn save_to_file(&mut self, path: &Path) -> Result<()> {
        for ds in &mut self.datasets {
            ds.ensure_raw_values();
        }
        self.schema_version = default_schema_version();
        self.last_saved_utc = chrono::Utc::now().to_rfc3339();

        let bytes = serde_json::to_vec(self).context("Failed to serialize project")?;
        let tmp_path = path.with_extension("amsp.tmp");
        std::fs::write(&tmp_path, &bytes)
            .with_context(|| format!("Failed to write temp file {}", tmp_path.display()))?;
        std::fs::rename(&tmp_path, path)
            .with_context(|| format!("Failed to atomically save {}", path.display()))
    }

    pub fn load_from_file(path: &Path) -> Result<Self> {
        let bytes = std::fs::read(path)
            .with_context(|| format!("Failed to read {}", path.display()))?;
        let mut proj: Self = serde_json::from_slice(&bytes)
            .context("Failed to parse AuTHRity Model Studio project file")?;
        for ds in &mut proj.datasets {
            ds.recompute_effective_vectors();
        }
        proj.sync_all();
        Ok(proj)
    }
}

/// Persistent workstation preferences (Recent Projects list & Theme choice),
/// stored under `~/.config/authrity_model_studio/settings.json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AppPreferences {
    #[serde(default)]
    pub recent_projects: Vec<String>,
    #[serde(default)]
    pub theme_name: String,
}

impl AppPreferences {
    fn config_path() -> Option<std::path::PathBuf> {
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .map(std::path::PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME")
                    .or_else(|| std::env::var_os("USERPROFILE"))
                    .map(|h| std::path::PathBuf::from(h).join(".config"))
            })?;
        Some(base.join("authrity_model_studio").join("settings.json"))
    }

    pub fn load() -> Self {
        let Some(path) = Self::config_path() else {
            return Self::default();
        };
        std::fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let Some(path) = Self::config_path() else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(path, json);
        }
    }

    pub fn record_recent(&mut self, path: &Path) {
        let s = path.to_string_lossy().to_string();
        self.recent_projects.retain(|p| p != &s);
        self.recent_projects.insert(0, s);
        self.recent_projects.truncate(8);
        self.save();
    }
}
