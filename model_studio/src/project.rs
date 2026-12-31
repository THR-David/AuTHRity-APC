// src/project.rs
//
// APC Modeling Project Workspace:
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
    /// Empty = Global slice (applies to ALL vectors in the dataset).
    /// Non-empty = Vector-scoped slice (applies ONLY to these vector names).
    #[serde(default)]
    pub vector_names: Vec<String>,
}

impl DataSlice {
    pub fn is_global(&self) -> bool {
        self.vector_names.is_empty()
    }

    pub fn applies_to_vector(&self, vec_name: &str) -> bool {
        self.vector_names.is_empty() || self.vector_names.iter().any(|n| n == vec_name)
    }

    pub fn applies_to_any(&self, vec_names: &[&str]) -> bool {
        self.vector_names.is_empty()
            || vec_names
                .iter()
                .any(|&vn| self.vector_names.iter().any(|n| n == vn))
    }

    pub fn scope_label(&self) -> String {
        if self.vector_names.is_empty() {
            "Global".to_string()
        } else if self.vector_names.len() <= 2 {
            self.vector_names.join(", ")
        } else {
            format!("{} +{} more", self.vector_names[0], self.vector_names.len() - 1)
        }
    }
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
            if v.formula.is_none() && v.raw_values.is_empty() && !v.values.is_empty() {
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

        // 3. Re-evaluate derived Calculated formula vectors in dependency-safe multi-pass order
        //    so chained formulas (e.g., A -> B -> C) always converge cleanly regardless of ordering.
        let row_cnt = self.row_count();
        let calc_indices: Vec<usize> = self
            .vectors
            .iter()
            .enumerate()
            .filter_map(|(i, v)| v.formula.as_ref().map(|_| i))
            .collect();
        let mut ready: Vec<bool> = self.vectors.iter().map(|v| v.formula.is_none()).collect();
        let mut remaining = calc_indices;
        let max_passes = remaining.len().max(1);
        for _ in 0..max_passes {
            if remaining.is_empty() {
                break;
            }
            let mut next_remaining = Vec::new();
            let mut progressed = false;
            for idx in remaining {
                let Some(formula) = self.vectors[idx].formula.clone() else {
                    continue;
                };
                // Only supply vectors that are already evaluated (raw or resolved calculated)
                let mut map = HashMap::with_capacity(self.vectors.len());
                for (j, v) in self.vectors.iter().enumerate() {
                    if j != idx && ready[j] && !v.values.is_empty() {
                        map.insert(v.name.clone(), v.values.clone());
                    }
                }
                if let Ok(vals) = evaluate_formula(&formula, &map, row_cnt) {
                    self.vectors[idx].values = vals;
                    ready[idx] = true;
                    progressed = true;
                } else {
                    next_remaining.push(idx);
                }
            }
            remaining = next_remaining;
            if !progressed {
                break;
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
    /// GLOBAL `IncludeOnly` (union) minus enabled GLOBAL `ExcludeBad` slices!
    pub fn valid_time_intervals(&self) -> Vec<(f64, f64)> {
        self.valid_time_intervals_for_vectors(&[])
    }

    /// Compute clean contiguous `[start_sec, end_sec]` intervals for a specific set of vectors:
    /// applies ALL Global slices (`vector_names.is_empty()`) PLUS any vector-scoped slice
    /// matching at least one vector in `vec_names`!
    pub fn valid_time_intervals_for_vectors(&self, vec_names: &[&str]) -> Vec<(f64, f64)> {
        let dur = self.duration_sec();
        if dur <= 0.0 {
            return Vec::new();
        }

        let includes: Vec<(f64, f64)> = self
            .slices
            .iter()
            .filter(|s| {
                s.enabled
                    && s.kind == SliceKind::IncludeOnly
                    && s.end_sec > s.start_sec
                    && s.applies_to_any(vec_names)
            })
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
            .filter(|s| {
                s.enabled
                    && s.kind == SliceKind::ExcludeBad
                    && s.end_sec > s.start_sec
                    && s.applies_to_any(vec_names)
            })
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

    /// Carve `[a, b]` out of overlapping enabled `ExcludeBad` slices (splitting, trimming, or removing them).
    /// Returns how many bad slices were modified/removed.
    pub fn clear_bad_slices_in_range(&mut self, a: f64, b: f64) -> usize {
        let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
        if hi <= lo {
            return 0;
        }
        let mut modified = 0usize;
        let mut next: Vec<DataSlice> = Vec::with_capacity(self.slices.len());
        for sl in self.slices.drain(..) {
            if sl.enabled && sl.kind == SliceKind::ExcludeBad && sl.end_sec > lo && sl.start_sec < hi {
                modified += 1;
                if sl.start_sec < lo {
                    let mut left = sl.clone();
                    left.end_sec = lo;
                    next.push(left);
                }
                if sl.end_sec > hi {
                    let mut right = sl.clone();
                    right.start_sec = hi;
                    if sl.start_sec < lo {
                        right.name = format!("{}_b", sl.name);
                    }
                    next.push(right);
                }
            } else {
                next.push(sl);
            }
        }
        self.slices = next;
        modified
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
    Synthesized,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum CaseKind {
    #[default]
    Identification,
    Convoluted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum SynthesisOp {
    /// Discrete cascade convolution: `scale * (ΔS_a * S_b)` where `S_a: A -> B` and `S_b: B -> C`.
    #[default]
    Convolve,
    /// Linear combination: `coeff_a * S_a + coeff_b * S_b` (e.g. sum, difference, or weighted blend).
    LinearCombine,
}

impl SynthesisOp {
    pub fn label(self) -> &'static str {
        match self {
            SynthesisOp::Convolve => "Convolve (A->B * B->C)",
            SynthesisOp::LinearCombine => "Linear (a*S1 + b*S2)",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            SynthesisOp::Convolve => "Convolve",
            SynthesisOp::LinearCombine => "Combine",
        }
    }
}

/// Points to a step-response curve either in the Master Model (`case_name == ""`)
/// or in another Case (`case_name == "<Case Name>"`) of the active controller.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CurveSourceRef {
    #[serde(default)]
    pub case_name: String,
    #[serde(default)]
    pub output_name: String,
    #[serde(default)]
    pub input_name: String,
}

impl CurveSourceRef {
    pub fn source_label(&self) -> &str {
        if self.case_name.is_empty() {
            "Master"
        } else {
            self.case_name.as_str()
        }
    }

    pub fn is_valid(&self) -> bool {
        !self.output_name.trim().is_empty() && !self.input_name.trim().is_empty()
    }

    pub fn short_desc(&self) -> String {
        if !self.is_valid() {
            return "(select curve)".to_string();
        }
        format!("[{}] {} -> {}", self.source_label(), self.input_name, self.output_name)
    }
}

/// One curve synthesis recipe row inside a Convoluted Case.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConvolutionRecipe {
    #[serde(default = "default_true_bool")]
    pub enabled: bool,
    pub target_input: String,
    pub target_output: String,
    #[serde(default)]
    pub op: SynthesisOp,
    #[serde(default)]
    pub source_a: CurveSourceRef,
    #[serde(default)]
    pub source_b: CurveSourceRef,
    /// Unit-conversion scale factor for `Convolve`, or multiplier `a` for `LinearCombine`.
    #[serde(default = "default_one_f64")]
    pub coeff_a: f64,
    /// Multiplier `b` for `LinearCombine` (unused in `Convolve`).
    #[serde(default = "default_one_f64")]
    pub coeff_b: f64,
}

fn default_true_bool() -> bool {
    true
}

impl Default for ConvolutionRecipe {
    fn default() -> Self {
        Self {
            enabled: true,
            target_input: String::new(),
            target_output: String::new(),
            op: SynthesisOp::Convolve,
            source_a: CurveSourceRef::default(),
            source_b: CurveSourceRef::default(),
            coeff_a: 1.0,
            coeff_b: 1.0,
        }
    }
}

impl ConvolutionRecipe {
    pub fn formula_summary(&self) -> String {
        match self.op {
            SynthesisOp::Convolve => {
                let scale_prefix = if (self.coeff_a - 1.0).abs() > 1e-6 {
                    format!("{:.3} * ", self.coeff_a)
                } else {
                    String::new()
                };
                format!(
                    "{}Δ({}->{}) * ({}->{})",
                    scale_prefix,
                    self.source_a.input_name,
                    self.source_a.output_name,
                    self.source_b.input_name,
                    self.source_b.output_name,
                )
            }
            SynthesisOp::LinearCombine => {
                let a = format!("{:+.3}*({}->{})", self.coeff_a, self.source_a.input_name, self.source_a.output_name);
                if self.source_b.is_valid() && self.coeff_b.abs() > 1e-12 {
                    format!(
                        "{} {:+.3}*({}->{})",
                        a, self.coeff_b, self.source_b.input_name, self.source_b.output_name
                    )
                } else {
                    a
                }
            }
        }
    }
}

/// Snapshot of an existing curve available as an input to a Convoluted Case.
#[derive(Debug, Clone)]
pub struct AvailableCurveInfo {
    pub source: CurveSourceRef,
    pub steady_state_gain: f64,
    pub dt_sec: f64,
    pub is_integrating: bool,
    pub step_curve: Vec<f64>,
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

/// One candidate model inside an Identification Bank (e.g., Subspace 360m [Unc], FIR 180m [Con]).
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

/// One Subspace Parameter Trial row (defines exact TTSS & resolution independently of Master `Ts`).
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

/// One FIR Parameter Trial row (defines exact TTSS, number of coefficients, and smoothing λ).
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

/// An Identification Case under the Controller section.
/// During identification, variables are simply **Dependents (Y)** and **Independents (U)**
/// picked freely from the Case's Dataset(s) — MV / DV / CV controller roles are only assigned
/// later when promoting curves into the Master Model.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IdCase {
    pub name: String,
    /// Standard data-driven `Identification` Case vs. curve-synthesis `Convoluted` Case.
    #[serde(default)]
    pub kind: CaseKind,
    /// Optional Case Folder name (e.g. "Product Qualities", "Mass Balance") for organizing large controllers.
    #[serde(default)]
    pub folder: String,
    pub dataset_indices: Vec<usize>, // Which project datasets feed this Case (optional validation dataset for Convoluted Cases)
    /// Curve synthesis recipes when `kind == CaseKind::Convoluted`.
    #[serde(default)]
    pub synthesis_recipes: Vec<ConvolutionRecipe>,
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

    // Multi-TTSS Parameter Trials
    pub run_subspace: bool,
    #[serde(default)]
    pub trial_template: String,
    #[serde(default)]
    pub subspace_trials: Vec<SubspaceTrial>,
    #[serde(default)]
    pub fir_trials: Vec<FirTrial>,
    pub subspace_order: Option<usize>, // None = Auto via Hankel SVD knee; Some(n) = fixed state order override
    pub run_fir: bool,
    pub fir_smoothness: f64,   // Default λ when adding a new FIR trial
    pub run_unconstrained: bool,
    pub run_constrained: bool,

    #[serde(default)]
    pub results: Vec<CaseCvBankResult>,
    #[serde(default)]
    pub last_status: String,
}

impl IdCase {
    /// Create a brand-new **empty** Identification Case (no pre-populated variables or constraints).
    pub fn new(name: String, _master: &StudioModel, dataset_count: usize) -> Self {
        let tmpl = "45 to 180";
        let (sub_trials, fir_trials) = build_trial_template(tmpl);
        Self {
            name,
            kind: CaseKind::Identification,
            folder: String::new(),
            dataset_indices: if dataset_count > 0 { vec![0] } else { Vec::new() },
            synthesis_recipes: Vec::new(),
            sample_time_sec: None,
            dependents: Vec::new(),
            independents: Vec::new(),
            active_dependents: Vec::new(),
            active_independents: Vec::new(),
            dependent_is_ramp: Vec::new(),
            dependent_transforms: HashMap::new(),
            gain_constraints: Vec::new(),
            run_subspace: true,
            trial_template: tmpl.to_string(),
            subspace_trials: sub_trials,
            fir_trials,
            subspace_order: None,
            run_fir: true,
            fir_smoothness: 5.0,
            run_unconstrained: true,
            run_constrained: true,
            results: Vec::new(),
            last_status: "Select dataset(s), pick Independents & Dependents, then click Identify Case.".to_string(),
        }
    }

    /// Create a brand-new empty **Convoluted Case** (curve synthesis via cascade convolution or linear combination).
    pub fn new_convoluted(name: String, dataset_count: usize) -> Self {
        let mut c = Self::new(name, &StudioModel::default(), dataset_count);
        c.kind = CaseKind::Convoluted;
        c.last_status = "Add cascade convolution or linear-combination recipes, then click Synthesize.".to_string();
        c
    }

    pub fn is_convoluted(&self) -> bool {
        self.kind == CaseKind::Convoluted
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

        if self.subspace_trials.is_empty() && self.fir_trials.is_empty() {
            self.apply_trial_template("45 to 180");
        }

        self.dataset_indices.retain(|&idx| idx < dataset_count);
        if self.dataset_indices.is_empty() && dataset_count > 0 && self.kind == CaseKind::Identification {
            self.dataset_indices.push(0);
        }
        for bank in &mut self.results {
            if bank.candidates.is_empty() {
                bank.selected_candidate = 0;
            } else if bank.selected_candidate >= bank.candidates.len() {
                bank.selected_candidate = bank.candidates.len() - 1;
            }
        }
    }

    /// Replace any non-finite floats in persisted identification results so JSON serialization
    /// never emits `null` into an `f64` field.
    pub fn sanitize_results_for_save(&mut self) {
        let fix = |x: &mut f64| {
            if !x.is_finite() {
                *x = 0.0;
            }
        };
        for bank in &mut self.results {
            for cand in &mut bank.candidates {
                fix(&mut cand.ttss_min);
                fix(&mut cand.dt_sec);
                fix(&mut cand.r2);
                fix(&mut cand.rmse);
                for x in &mut cand.times { fix(x); }
                for x in &mut cand.measured { fix(x); }
                for x in &mut cand.predicted { fix(x); }
                for c in &mut cand.curves {
                    fix(&mut c.steady_state_gain);
                    for x in &mut c.step_curve { fix(x); }
                    if let Some((k, tau, dt)) = &mut c.fopdt_params {
                        fix(k); fix(tau); fix(dt);
                    }
                }
            }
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

    /// Reorder a Case Dependent (`from -> to`) keeping active flags, ramp flags, gain constraints, and result banks aligned.
    pub fn move_dependent(&mut self, from: usize, to: usize) {
        let n = self.dependents.len();
        if from >= n || to >= n || from == to {
            return;
        }
        fn mv_item<T>(v: &mut Vec<T>, from: usize, to: usize) {
            if from < v.len() && to < v.len() {
                let item = v.remove(from);
                v.insert(to, item);
            }
        }
        mv_item(&mut self.dependents, from, to);
        mv_item(&mut self.active_dependents, from, to);
        mv_item(&mut self.dependent_is_ramp, from, to);
        mv_item(&mut self.gain_constraints, from, to);
        // Reorder saved results to follow the new `dependents` order cleanly
        if !self.results.is_empty() {
            let order = &self.dependents;
            self.results.sort_by_key(|r| {
                order
                    .iter()
                    .position(|d| d == &r.cv_name)
                    .unwrap_or(usize::MAX)
            });
            for (idx, r) in self.results.iter_mut().enumerate() {
                r.cv_idx = idx;
            }
        }
    }

    /// Reorder a Case Independent (`from -> to`) keeping active flags and gain constraint columns aligned.
    pub fn move_independent(&mut self, from: usize, to: usize) {
        let n = self.independents.len();
        if from >= n || to >= n || from == to {
            return;
        }
        fn mv_item<T>(v: &mut Vec<T>, from: usize, to: usize) {
            if from < v.len() && to < v.len() {
                let item = v.remove(from);
                v.insert(to, item);
            }
        }
        mv_item(&mut self.independents, from, to);
        mv_item(&mut self.active_independents, from, to);
        for row in &mut self.gain_constraints {
            mv_item(row, from, to);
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
}

fn default_schema_version() -> u32 {
    3
}

/// Persisted Steady-State Simulator operating point (saved per controller inside `.amsp`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SteadyStateOperatingPoint {
    #[serde(default)]
    pub mv_meas: Vec<f64>,
    #[serde(default)]
    pub mv_on: Vec<bool>,
    #[serde(default)]
    pub dv_meas: Vec<f64>,
    #[serde(default)]
    pub dv_step: Vec<f64>,
    #[serde(default)]
    pub cv_meas: Vec<f64>,
    #[serde(default)]
    pub cv_on: Vec<bool>,
}

impl SteadyStateOperatingPoint {
    /// Ensure vector lengths match `model` without overwriting any saved engineer measurements.
    pub fn ensure_synced(&mut self, model: &StudioModel) {
        let n_mv = model.mvs.len();
        let n_dv = model.dvs.len();
        let n_cv = model.cvs.len();

        for j in self.mv_meas.len()..n_mv {
            let m = &model.mvs[j];
            self.mv_meas.push(0.5 * (m.low + m.high));
        }
        self.mv_meas.truncate(n_mv);
        self.mv_on.resize(n_mv, true);

        for d in self.dv_meas.len()..n_dv {
            let dv = &model.dvs[d];
            self.dv_meas.push(0.5 * (dv.low + dv.high));
        }
        self.dv_meas.truncate(n_dv);
        self.dv_step.resize(n_dv, 0.0);

        for i in self.cv_meas.len()..n_cv {
            let c = &model.cvs[i];
            self.cv_meas.push(0.5 * (c.low + c.high));
        }
        self.cv_meas.truncate(n_cv);
        self.cv_on.resize(n_cv, true);
    }

    pub fn move_cv(&mut self, from: usize, to: usize) {
        if from < self.cv_meas.len() && to < self.cv_meas.len() && from != to {
            let m = self.cv_meas.remove(from);
            self.cv_meas.insert(to, m);
        }
        if from < self.cv_on.len() && to < self.cv_on.len() && from != to {
            let o = self.cv_on.remove(from);
            self.cv_on.insert(to, o);
        }
    }

    pub fn move_mv(&mut self, from: usize, to: usize) {
        if from < self.mv_meas.len() && to < self.mv_meas.len() && from != to {
            let m = self.mv_meas.remove(from);
            self.mv_meas.insert(to, m);
        }
        if from < self.mv_on.len() && to < self.mv_on.len() && from != to {
            let o = self.mv_on.remove(from);
            self.mv_on.insert(to, o);
        }
    }

    pub fn move_dv(&mut self, from: usize, to: usize) {
        if from < self.dv_meas.len() && to < self.dv_meas.len() && from != to {
            let m = self.dv_meas.remove(from);
            self.dv_meas.insert(to, m);
        }
        if from < self.dv_step.len() && to < self.dv_step.len() && from != to {
            let s = self.dv_step.remove(from);
            self.dv_step.insert(to, s);
        }
    }
}

/// One monetarily priced CV / stream row in the LP Cost Calculator.
/// Its steady-state gain from each MV is multiplied by `gain_scale` (e.g. `0.5` to convert `%OP -> Flow`)
/// and then by `cost_per_unit` (`+` = Cost, `-` = Value) to project indirect cost onto each MV.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PricedCvItem {
    pub cv_name: String,
    pub cost_per_unit: f64,
    #[serde(default = "default_one_f64")]
    pub gain_scale: f64,
}

fn default_one_f64() -> f64 {
    1.0
}

/// Persisted steady-state LP Cost Calculator inputs (Direct MV Cost + Indirect Priced CV Economics).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LpCostCalculatorConfig {
    #[serde(default)]
    pub priced_cvs: Vec<PricedCvItem>,
    /// Direct monetary cost (+) / value (-) per unit MV, keyed by MV name.
    #[serde(default)]
    pub direct_mv_costs: HashMap<String, f64>,
}

impl LpCostCalculatorConfig {
    /// Compute `(direct_cost, per_cv_indirect_costs, total_lp_cost)` for every MV in `model`.
    pub fn evaluate(&self, model: &StudioModel) -> Vec<(f64, Vec<(f64, f64)>, f64)> {
        let gains = model.current_mv_gain_matrix();
        let cv_index: HashMap<&str, usize> = model
            .cvs
            .iter()
            .enumerate()
            .map(|(i, c)| (c.name.as_str(), i))
            .collect();

        model
            .mvs
            .iter()
            .enumerate()
            .map(|(j, mv)| {
                let direct = self.direct_mv_costs.get(&mv.name).copied().unwrap_or(0.0);
                let mut total = direct;
                let mut breakdown = Vec::with_capacity(self.priced_cvs.len());
                for item in &self.priced_cvs {
                    let eff_gain = cv_index
                        .get(item.cv_name.as_str())
                        .and_then(|&ci| gains.get(ci).and_then(|r| r.get(j)).copied())
                        .unwrap_or(0.0)
                        * item.gain_scale;
                    let indirect = eff_gain * item.cost_per_unit;
                    total += indirect;
                    breakdown.push((eff_gain, indirect));
                }
                (direct, breakdown, total)
            })
            .collect()
    }

    pub fn rename_cv(&mut self, old_name: &str, new_name: &str) {
        for item in &mut self.priced_cvs {
            if item.cv_name == old_name {
                item.cv_name = new_name.to_string();
            }
        }
    }

    pub fn rename_mv(&mut self, old_name: &str, new_name: &str) {
        if let Some(v) = self.direct_mv_costs.remove(old_name) {
            self.direct_mv_costs.insert(new_name.to_string(), v);
        }
    }
}

/// Helper to collect available source curves across the active Controller (Master Model + other Cases).
impl StudioController {
    /// List all non-zero curves available as sources for a Convoluted Case
    /// (excludes `exclude_case_idx` to prevent self-recursion).
    pub fn list_available_curves(&self, exclude_case_idx: Option<usize>) -> Vec<AvailableCurveInfo> {
        let mut out = Vec::new();
        let master_dt = self.master.sample_time.max(0.1);
        let mv_curves = self.master.active_mv_curves();
        let dv_curves = self.master.active_dv_curves();

        // 1. Master Model MV & DV curves
        for (ci, cv) in self.master.cvs.iter().enumerate() {
            for (mj, mv) in self.master.mvs.iter().enumerate() {
                if let Some(curve) = mv_curves.get(ci).and_then(|r| r.get(mj)) {
                    let peak = curve.iter().map(|v| v.abs()).fold(0.0_f64, f64::max);
                    if peak > 1e-12 {
                        let gain = if cv.is_integrating {
                            crate::model::curve_tail_ramp_rate(curve, master_dt)
                        } else {
                            curve.last().copied().unwrap_or(0.0)
                        };
                        out.push(AvailableCurveInfo {
                            source: CurveSourceRef {
                                case_name: String::new(),
                                output_name: cv.name.clone(),
                                input_name: mv.name.clone(),
                            },
                            steady_state_gain: gain,
                            dt_sec: master_dt,
                            is_integrating: cv.is_integrating,
                            step_curve: curve.clone(),
                        });
                    }
                }
            }
            for (dj, dv) in self.master.dvs.iter().enumerate() {
                if let Some(curve) = dv_curves.get(ci).and_then(|r| r.get(dj)) {
                    let peak = curve.iter().map(|v| v.abs()).fold(0.0_f64, f64::max);
                    if peak > 1e-12 {
                        let gain = if cv.is_integrating {
                            crate::model::curve_tail_ramp_rate(curve, master_dt)
                        } else {
                            curve.last().copied().unwrap_or(0.0)
                        };
                        out.push(AvailableCurveInfo {
                            source: CurveSourceRef {
                                case_name: String::new(),
                                output_name: cv.name.clone(),
                                input_name: dv.name.clone(),
                            },
                            steady_state_gain: gain,
                            dt_sec: master_dt,
                            is_integrating: cv.is_integrating,
                            step_curve: curve.clone(),
                        });
                    }
                }
            }
        }

        // 2. Selected candidate curves from every other Case in this Controller
        for (c_idx, case) in self.cases.iter().enumerate() {
            if Some(c_idx) == exclude_case_idx {
                continue;
            }
            for bank in &case.results {
                let Some(cand) = bank.candidates.get(bank.selected_candidate) else {
                    continue;
                };
                let c_dt = if cand.dt_sec > 0.05 { cand.dt_sec } else { master_dt };
                for ic in &cand.curves {
                    let peak = ic.step_curve.iter().map(|v| v.abs()).fold(0.0_f64, f64::max);
                    if peak > 1e-12 {
                        out.push(AvailableCurveInfo {
                            source: CurveSourceRef {
                                case_name: case.name.clone(),
                                output_name: bank.cv_name.clone(),
                                input_name: ic.input_name.clone(),
                            },
                            steady_state_gain: ic.steady_state_gain,
                            dt_sec: c_dt,
                            is_integrating: ic.is_integrating || cand.is_integrating,
                            step_curve: ic.step_curve.clone(),
                        });
                    }
                }
            }
        }

        out
    }

    /// Resolve a specific `CurveSourceRef` from the Master Model or another Case.
    pub fn resolve_curve_source(
        &self,
        src: &CurveSourceRef,
        exclude_case_idx: Option<usize>,
    ) -> Option<AvailableCurveInfo> {
        if !src.is_valid() {
            return None;
        }
        let master_dt = self.master.sample_time.max(0.1);
        if src.case_name.is_empty() {
            let mv_curves = self.master.active_mv_curves();
            let dv_curves = self.master.active_dv_curves();
            let ci = self.master.cvs.iter().position(|c| c.name == src.output_name)?;
            let is_int = self.master.cvs[ci].is_integrating;
            let curve = if let Some(mj) = self.master.mvs.iter().position(|m| m.name == src.input_name) {
                mv_curves.get(ci).and_then(|r| r.get(mj))?.clone()
            } else if let Some(dj) = self.master.dvs.iter().position(|d| d.name == src.input_name) {
                dv_curves.get(ci).and_then(|r| r.get(dj))?.clone()
            } else {
                return None;
            };
            let gain = if is_int {
                crate::model::curve_tail_ramp_rate(&curve, master_dt)
            } else {
                curve.last().copied().unwrap_or(0.0)
            };
            return Some(AvailableCurveInfo {
                source: src.clone(),
                steady_state_gain: gain,
                dt_sec: master_dt,
                is_integrating: is_int,
                step_curve: curve,
            });
        }

        for (c_idx, case) in self.cases.iter().enumerate() {
            if Some(c_idx) == exclude_case_idx || case.name != src.case_name {
                continue;
            }
            for bank in &case.results {
                if bank.cv_name != src.output_name {
                    continue;
                }
                let cand = bank.candidates.get(bank.selected_candidate)?;
                let c_dt = if cand.dt_sec > 0.05 { cand.dt_sec } else { master_dt };
                if let Some(ic) = cand.curves.iter().find(|c| c.input_name == src.input_name) {
                    return Some(AvailableCurveInfo {
                        source: src.clone(),
                        steady_state_gain: ic.steady_state_gain,
                        dt_sec: c_dt,
                        is_integrating: ic.is_integrating || cand.is_integrating,
                        step_curve: ic.step_curve.clone(),
                    });
                }
            }
        }
        None
    }
}

/// One self-contained APC Controller inside a `StudioProject`.
/// Multiple controllers share the same project `datasets` (raw step-test data, calculated
/// vectors, slices, and interpolations), making it effortless to branch/compare alternatives
/// or preserve controller evolution history inside a single `.amsp` file.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StudioController {
    pub master: StudioModel,
    pub cases: Vec<IdCase>,
    /// Named folders for organizing Identification Cases (e.g. "Product Qualities", "Mass Balance")
    #[serde(default)]
    pub case_folders: Vec<String>,
    /// Provenance strings for Master Model cells: `[cv][mv]` and `[cv][dv]`
    #[serde(default)]
    pub mv_provenance: Vec<Vec<String>>,
    #[serde(default)]
    pub dv_provenance: Vec<Vec<String>>,
    /// Persisted Steady-State Simulator starting measurements, service flags & DV steps.
    #[serde(default)]
    pub ss_op: SteadyStateOperatingPoint,
    /// Persisted LP Cost Calculator inputs (direct MV costs + priced CV streams).
    #[serde(default)]
    pub lp_cost_calc: LpCostCalculatorConfig,
}

impl Default for StudioController {
    fn default() -> Self {
        let master = StudioModel::default();
        let mut ctrl = Self {
            master,
            cases: Vec::new(),
            case_folders: Vec::new(),
            mv_provenance: Vec::new(),
            dv_provenance: Vec::new(),
            ss_op: SteadyStateOperatingPoint::default(),
            lp_cost_calc: LpCostCalculatorConfig::default(),
        };
        ctrl.cases.push(IdCase::new("Case_1_Main".to_string(), &ctrl.master, 0));
        ctrl.sync_dimensions(0);
        ctrl
    }
}

impl StudioController {
    /// Create a brand-new empty Controller with industrial column timing (Ts=60s, P=180 -> 180m TTSS).
    pub fn new_blank(name: impl Into<String>, dataset_count: usize) -> Self {
        let mut master = StudioModel::default();
        master.name = name.into();
        master.kind = ModelKind::StepResponse;
        master.sample_time = 60.0;
        master.prediction_horizon = 180;
        master.control_horizon = 30;
        master.cvs.clear();
        master.mvs.clear();
        master.dvs.clear();
        let mut ctrl = Self {
            master,
            cases: Vec::new(),
            case_folders: Vec::new(),
            mv_provenance: Vec::new(),
            dv_provenance: Vec::new(),
            ss_op: SteadyStateOperatingPoint::default(),
            lp_cost_calc: LpCostCalculatorConfig::default(),
        };
        ctrl.cases.push(IdCase::new("Case_1".to_string(), &ctrl.master, dataset_count));
        ctrl.sync_dimensions(dataset_count);
        ctrl
    }

    pub fn sync_dimensions(&mut self, dataset_count: usize) {
        self.master.sync_dimensions();
        self.ss_op.ensure_synced(&self.master);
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
        for case in &mut self.cases {
            case.sync_dimensions(dataset_count);
            if !case.folder.is_empty() && !self.case_folders.contains(&case.folder) {
                self.case_folders.push(case.folder.clone());
            }
        }
    }

    /// Reorder a Master Model CV (`from -> to`), keeping curves, metadata, provenance, and SS operating point in lockstep.
    pub fn move_cv(&mut self, from: usize, to: usize) {
        let n = self.master.cvs.len();
        if from >= n || to >= n || from == to {
            return;
        }
        self.master.move_cv_row(from, to);
        if from < self.mv_provenance.len() && to < self.mv_provenance.len() {
            let r = self.mv_provenance.remove(from);
            self.mv_provenance.insert(to, r);
        }
        if from < self.dv_provenance.len() && to < self.dv_provenance.len() {
            let r = self.dv_provenance.remove(from);
            self.dv_provenance.insert(to, r);
        }
        self.ss_op.move_cv(from, to);
    }

    /// Reorder a Master Model MV (`from -> to`), keeping curves, metadata, provenance, and SS operating point in lockstep.
    pub fn move_mv(&mut self, from: usize, to: usize) {
        let n = self.master.mvs.len();
        if from >= n || to >= n || from == to {
            return;
        }
        self.master.move_mv_col(from, to);
        for row in &mut self.mv_provenance {
            if from < row.len() && to < row.len() {
                let item = row.remove(from);
                row.insert(to, item);
            }
        }
        self.ss_op.move_mv(from, to);
    }

    /// Reorder a Master Model DV (`from -> to`), keeping curves, metadata, provenance, and SS operating point in lockstep.
    pub fn move_dv(&mut self, from: usize, to: usize) {
        let n = self.master.dvs.len();
        if from >= n || to >= n || from == to {
            return;
        }
        self.master.move_dv_col(from, to);
        for row in &mut self.dv_provenance {
            if from < row.len() && to < row.len() {
                let item = row.remove(from);
                row.insert(to, item);
            }
        }
        self.ss_op.move_dv(from, to);
    }
}

/// Top-level AuTHRity Model Studio Workspace (`.amsp` Project).
/// Persists shared datasets (with sacred raw data, folders, slices, non-destructive interpolations,
/// and calculated formulas) alongside one or more `StudioController`s (each with its own Master Model,
/// Identification Cases, and provenance).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StudioProject {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    pub project_name: String,
    #[serde(default)]
    pub last_saved_utc: String,
    pub datasets: Vec<StudioDataset>,
    /// One or more APC Controllers sharing `datasets` (always non-empty).
    pub controllers: Vec<StudioController>,
    #[serde(default)]
    pub active_controller: usize,
}

impl Default for StudioProject {
    fn default() -> Self {
        let mut proj = Self {
            schema_version: default_schema_version(),
            project_name: "AuTHRity_DMC_Project".to_string(),
            last_saved_utc: String::new(),
            datasets: Vec::new(),
            controllers: vec![StudioController::default()],
            active_controller: 0,
        };
        proj.sync_all();
        proj
    }
}

impl StudioProject {
    /// Create a completely fresh project (used on startup & File -> New Project).
    /// Uses standard industrial column timing (Ts = 60s, P = 180 -> 180 min TTSS) and an empty Master Model.
    pub fn new_blank() -> Self {
        let mut proj = Self {
            schema_version: default_schema_version(),
            project_name: "Untitled_DMC_Project".to_string(),
            last_saved_utc: String::new(),
            datasets: Vec::new(),
            controllers: vec![StudioController::new_blank("New_Controller", 0)],
            active_controller: 0,
        };
        proj.sync_all();
        proj
    }

    pub fn active_controller_idx(&self) -> usize {
        if self.controllers.is_empty() {
            0
        } else {
            self.active_controller.min(self.controllers.len() - 1)
        }
    }

    pub fn ctrl(&self) -> &StudioController {
        let idx = self.active_controller_idx();
        &self.controllers[idx]
    }

    pub fn ctrl_mut(&mut self) -> &mut StudioController {
        if self.controllers.is_empty() {
            self.controllers.push(StudioController::new_blank("New_Controller", self.datasets.len()));
        }
        let idx = self.active_controller_idx();
        self.active_controller = idx;
        &mut self.controllers[idx]
    }

    /// Add a new blank Controller sharing the project's datasets, and make it active.
    pub fn add_controller(&mut self, base_name: &str) -> usize {
        let name = self.unique_controller_name(base_name);
        let ctrl = StudioController::new_blank(name, self.datasets.len());
        self.controllers.push(ctrl);
        let idx = self.controllers.len() - 1;
        self.active_controller = idx;
        idx
    }

    /// Import an external `StudioModel` (e.g. a live controller or HMI-saved timestamped snapshot)
    /// as a brand-new sibling `StudioController` in this workspace without overwriting the
    /// active Master Model, Cases, Datasets, or CurveOp history.
    /// Returns the index of the newly appended sibling controller.
    pub fn import_controller_model(&mut self, mut model: StudioModel, label_hint: &str) -> usize {
        let base = if !label_hint.trim().is_empty() {
            label_hint.trim().to_string()
        } else if !model.name.trim().is_empty() {
            model.name.trim().to_string()
        } else {
            "Imported_Snapshot".to_string()
        };
        let unique_name = self.unique_controller_name(&base);
        model.name = unique_name.clone();
        let ds_count = self.datasets.len();
        let mut ctrl = StudioController::new_blank(unique_name, ds_count);
        ctrl.master = model;
        ctrl.sync_dimensions(ds_count);
        self.controllers.push(ctrl);
        self.controllers.len() - 1
    }

    /// Deep-clone an existing Controller (Master Model, Cases, Folders, Results & Provenance)
    /// into a new Controller in the same project, and make it active.
    pub fn duplicate_controller(&mut self, src_idx: usize) -> Option<usize> {
        let src = self.controllers.get(src_idx)?.clone();
        let mut cloned = src;
        let base = format!("{}_Copy", cloned.master.name.trim());
        cloned.master.name = self.unique_controller_name(&base);
        self.controllers.push(cloned);
        let idx = self.controllers.len() - 1;
        self.active_controller = idx;
        Some(idx)
    }

    /// Delete a Controller by index. Refuses to delete the last remaining Controller.
    pub fn delete_controller(&mut self, idx: usize) -> bool {
        if self.controllers.len() <= 1 || idx >= self.controllers.len() {
            return false;
        }
        self.controllers.remove(idx);
        if self.active_controller >= self.controllers.len() {
            self.active_controller = self.controllers.len() - 1;
        }
        true
    }

    fn unique_controller_name(&self, base: &str) -> String {
        let clean = if base.trim().is_empty() { "Controller" } else { base.trim() };
        if !self.controllers.iter().any(|c| c.master.name == clean) {
            return clean.to_string();
        }
        for n in 2..1000 {
            let cand = format!("{}_{}", clean, n);
            if !self.controllers.iter().any(|c| c.master.name == cand) {
                return cand;
            }
        }
        format!("{}_New", clean)
    }

    pub fn sync_all(&mut self) {
        for ds in &mut self.datasets {
            ds.ensure_raw_values();
        }
        let ds_count = self.datasets.len();
        if self.controllers.is_empty() {
            self.controllers.push(StudioController::new_blank("New_Controller", ds_count));
        }
        self.active_controller = self.active_controller.min(self.controllers.len() - 1);
        for ctrl in &mut self.controllers {
            ctrl.sync_dimensions(ds_count);
        }
    }

    /// Find or auto-create a Master Model CV in the active Controller by name,
    /// seeding units/description/limits from datasets if available.
    fn ensure_master_cv(&mut self, name: &str) -> usize {
        let ci = self.active_controller_idx();
        if let Some(pos) = self.controllers[ci].master.cvs.iter().position(|c| c.name == name) {
            return pos;
        }
        let mut cv = StudioCv::new(self.controllers[ci].master.cvs.len() + 1);
        cv.name = name.to_string();
        if let Some(vec) = self.datasets.iter().find_map(|ds| ds.find_vector(name)) {
            cv.description = vec.description.clone();
            cv.units = vec.units.clone();
            let st = crate::vector_ops::compute_stats(&vec.values);
            cv.low = st.min;
            cv.high = st.max;
            cv.low_low = st.min - st.std;
            cv.high_high = st.max + st.std;
            cv.ece_high = (st.std * 0.5).max(0.1);
            cv.ece_low = (st.std * 0.5).max(0.1);
            cv.dyn_ece_high = cv.ece_high;
            cv.dyn_ece_low = cv.ece_low;
        }
        self.controllers[ci].master.cvs.push(cv);
        self.sync_all();
        self.controllers[ci].master.cvs.len() - 1
    }

    /// Find or auto-create a Master Model MV in the active Controller by name,
    /// seeding units/description/limits from datasets if available.
    fn ensure_master_mv(&mut self, name: &str) -> usize {
        let ci = self.active_controller_idx();
        if let Some(pos) = self.controllers[ci].master.mvs.iter().position(|m| m.name == name) {
            return pos;
        }
        let mut mv = StudioMv::new(self.controllers[ci].master.mvs.len() + 1);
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
        self.controllers[ci].master.mvs.push(mv);
        self.sync_all();
        self.controllers[ci].master.mvs.len() - 1
    }

    /// Find or auto-create a Master Model DV in the active Controller by name,
    /// seeding units/description/limits from datasets if available.
    fn ensure_master_dv(&mut self, name: &str) -> usize {
        let ci = self.active_controller_idx();
        if let Some(pos) = self.controllers[ci].master.dvs.iter().position(|d| d.name == name) {
            return pos;
        }
        let mut dv = StudioDv::new(self.controllers[ci].master.dvs.len() + 1);
        dv.name = name.to_string();
        if let Some(vec) = self.datasets.iter().find_map(|ds| ds.find_vector(name)) {
            dv.description = vec.description.clone();
            dv.units = vec.units.clone();
            let st = crate::vector_ops::compute_stats(&vec.values);
            dv.low = st.min;
            dv.high = st.max;
            dv.typical_move = (st.std * 0.5).max(1.0);
        }
        self.controllers[ci].master.dvs.push(dv);
        self.sync_all();
        self.controllers[ci].master.dvs.len() - 1
    }

    /// Promote an identified curve from a Case candidate into the active Controller's Master Model.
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
        let ci = self.active_controller_idx();
        let is_dv = match as_dv {
            Some(v) => v,
            None => self.controllers[ci].master.dvs.iter().any(|d| d.name == curve.input_name),
        };
        let master_in_idx = if is_dv {
            self.ensure_master_dv(&curve.input_name)
        } else {
            self.ensure_master_mv(&curve.input_name)
        };

        let ctrl = &mut self.controllers[ci];
        let is_locked = if is_dv {
            ctrl.master.dv_cell_meta[master_cv_idx][master_in_idx].locked
        } else {
            ctrl.master.mv_cell_meta[master_cv_idx][master_in_idx].locked
        };
        if is_locked {
            return false;
        }

        let p = ctrl.master.prediction_horizon;
        let master_ts = ctrl.master.sample_time.max(0.1);
        let src_dt = if curve_dt_sec > 0.05 { curve_dt_sec } else { master_ts };
        if curve.is_integrating {
            ctrl.master.cvs[master_cv_idx].is_integrating = true;
        }
        if let Some(xf) = ctrl
            .cases
            .iter()
            .find(|c| c.name == case_name)
            .and_then(|c| c.dependent_transforms.get(cv_name))
            .filter(|xf| xf.is_active())
            .cloned()
        {
            ctrl.master.cvs[master_cv_idx].transform = xf;
        }
        let is_int = ctrl.master.cvs[master_cv_idx].is_integrating;
        let adapted = crate::model::resample_step_curve(&curve.step_curve, src_dt, master_ts, p, is_int);

        let prov = format!("{} | {} | R²={:.3}", case_name, candidate_label, r2);

        if ctrl.master.kind == ModelKind::Parametric {
            ctrl.master.materialize_fopdt_to_step_coefficients();
            ctrl.master.kind = ModelKind::StepResponse;
        }

        if is_dv {
            ctrl.master.dv_coefficients[master_cv_idx][master_in_idx] = adapted.clone();
            ctrl.master.dv_cell_meta[master_cv_idx][master_in_idx].base_curve = adapted;
            ctrl.master.dv_cell_meta[master_cv_idx][master_in_idx].ops.clear();
            ctrl.dv_provenance[master_cv_idx][master_in_idx] = prov;
            if let Some((k, tau, theta)) = curve.fopdt_params {
                ctrl.master.gain_dv[master_cv_idx][master_in_idx] = k;
                ctrl.master.tau_dv[master_cv_idx][master_in_idx] = tau;
                ctrl.master.dead_time_dv[master_cv_idx][master_in_idx] = theta;
            }
        } else {
            ctrl.master.step_coefficients[master_cv_idx][master_in_idx] = adapted.clone();
            ctrl.master.mv_cell_meta[master_cv_idx][master_in_idx].base_curve = adapted;
            ctrl.master.mv_cell_meta[master_cv_idx][master_in_idx].ops.clear();
            ctrl.mv_provenance[master_cv_idx][master_in_idx] = prov;
            if let Some((k, tau, theta)) = curve.fopdt_params {
                ctrl.master.gain[master_cv_idx][master_in_idx] = k;
                ctrl.master.tau[master_cv_idx][master_in_idx] = tau;
                ctrl.master.dead_time[master_cv_idx][master_in_idx] = theta;
            }
        }
        true
    }

    /// Crash-safe atomic save (`write temp file -> rename`) using fast gzip-compressed JSON so
    /// multi-week projects with 20k+ row datasets, multiple Controllers, and persisted Case
    /// identification results stay compact (~5-8x smaller), save rapidly, and never corrupt.
    pub fn save_to_file(&mut self, path: &Path) -> Result<()> {
        use flate2::{write::GzEncoder, Compression};
        use std::io::Write;

        for ds in &mut self.datasets {
            ds.ensure_raw_values();
        }
        for ctrl in &mut self.controllers {
            for case in &mut ctrl.cases {
                case.sanitize_results_for_save();
            }
        }
        self.schema_version = default_schema_version();
        self.last_saved_utc = chrono::Utc::now().to_rfc3339();

        let json_bytes = serde_json::to_vec(self).context("Failed to serialize project")?;
        let mut encoder = GzEncoder::new(Vec::with_capacity(json_bytes.len() / 4), Compression::fast());
        encoder
            .write_all(&json_bytes)
            .context("Failed to compress project")?;
        let compressed = encoder.finish().context("Failed to finalize gzip project")?;

        let tmp_path = path.with_extension("amsp.tmp");
        std::fs::write(&tmp_path, &compressed)
            .with_context(|| format!("Failed to write temp file {}", tmp_path.display()))?;
        // Keep a rolling `.bak` copy of the previously saved project before replacing it
        if path.exists() {
            let mut bak_os = path.as_os_str().to_os_string();
            bak_os.push(".bak");
            let bak_path = std::path::PathBuf::from(bak_os);
            let _ = std::fs::copy(path, &bak_path);
        }
        std::fs::rename(&tmp_path, path)
            .with_context(|| format!("Failed to atomically save {}", path.display()))
    }

    /// Fast structural fingerprint of editable project state (skips large immutable raw step-test
    /// time-series buffers so dirty detection runs in microseconds even on 20k+ sample datasets).
    pub fn structural_fingerprint(&self) -> u64 {
        use std::collections::hash_map::DefaultHasher;
        use std::hash::{Hash, Hasher};

        fn hash_f64(h: &mut DefaultHasher, v: f64) {
            let norm = if v == 0.0 { 0.0 } else { v };
            norm.to_bits().hash(h);
        }

        let mut h = DefaultHasher::new();
        self.project_name.hash(&mut h);
        self.active_controller.hash(&mut h);

        // Datasets: metadata, vector names/formulas, interpolations, slices, and folder lists
        self.datasets.len().hash(&mut h);
        for ds in &self.datasets {
            ds.name.hash(&mut h);
            ds.source.hash(&mut h);
            if let Some(ep) = ds.start_epoch_sec {
                hash_f64(&mut h, ep);
            }
            ds.timestamps_sec.len().hash(&mut h);
            ds.vectors.len().hash(&mut h);
            for v in &ds.vectors {
                v.name.hash(&mut h);
                v.description.hash(&mut h);
                v.units.hash(&mut h);
                v.formula.hash(&mut h);
            }
            ds.interpolations.len().hash(&mut h);
            for e in &ds.interpolations {
                e.id.hash(&mut h);
                e.vector_names.hash(&mut h);
                hash_f64(&mut h, e.start_sec);
                hash_f64(&mut h, e.end_sec);
                e.enabled.hash(&mut h);
                e.note.hash(&mut h);
            }
            ds.slices.len().hash(&mut h);
            for s in &ds.slices {
                s.name.hash(&mut h);
                hash_f64(&mut h, s.start_sec);
                hash_f64(&mut h, s.end_sec);
                (s.kind as u8).hash(&mut h);
                s.enabled.hash(&mut h);
                s.vector_names.hash(&mut h);
            }
            ds.vector_lists.len().hash(&mut h);
            for vl in &ds.vector_lists {
                vl.name.hash(&mut h);
                vl.is_calculated_folder.hash(&mut h);
                vl.vector_names.hash(&mut h);
            }
        }

        // Controllers: Master Model, Cases, Folders, Provenance, and SS Operating Point
        self.controllers.len().hash(&mut h);
        for ctrl in &self.controllers {
            ctrl.case_folders.hash(&mut h);
            ctrl.mv_provenance.hash(&mut h);
            ctrl.dv_provenance.hash(&mut h);

            // Serialize compact master + ss_op + case definitions (no raw datasets involved!)
            if let Ok(bytes) = serde_json::to_vec(&ctrl.master) {
                bytes.hash(&mut h);
            }
            if let Ok(bytes) = serde_json::to_vec(&ctrl.ss_op) {
                bytes.hash(&mut h);
            }
            if let Ok(bytes) = serde_json::to_vec(&ctrl.lp_cost_calc) {
                bytes.hash(&mut h);
            }
            ctrl.cases.len().hash(&mut h);
            for c in &ctrl.cases {
                c.name.hash(&mut h);
                (c.kind as u8).hash(&mut h);
                c.folder.hash(&mut h);
                c.dataset_indices.hash(&mut h);
                if let Ok(bytes) = serde_json::to_vec(&c.synthesis_recipes) {
                    bytes.hash(&mut h);
                }
                c.dependents.hash(&mut h);
                c.independents.hash(&mut h);
                c.active_dependents.hash(&mut h);
                c.active_independents.hash(&mut h);
                c.dependent_is_ramp.hash(&mut h);
                c.gain_constraints.hash(&mut h);
                c.trial_template.hash(&mut h);
                c.run_subspace.hash(&mut h);
                c.results.len().hash(&mut h);
                for r in &c.results {
                    r.cv_name.hash(&mut h);
                    r.selected_candidate.hash(&mut h);
                    r.candidates.len().hash(&mut h);
                }
            }
        }

        h.finish()
    }

    pub fn load_from_file(path: &Path) -> Result<Self> {
        use flate2::read::GzDecoder;
        use std::io::Read;

        let raw_bytes = std::fs::read(path)
            .with_context(|| format!("Failed to read {}", path.display()))?;
        let json_bytes = if raw_bytes.len() >= 2 && raw_bytes[0] == 0x1f && raw_bytes[1] == 0x8b {
            let mut decoder = GzDecoder::new(&raw_bytes[..]);
            let mut out = Vec::new();
            decoder
                .read_to_end(&mut out)
                .context("Failed to decompress gzip AuTHRity project file")?;
            out
        } else {
            raw_bytes
        };
        let mut proj: Self = serde_json::from_slice(&json_bytes)
            .context("Failed to parse AuTHRity Model Studio project file")?;
        for ds in &mut proj.datasets {
            ds.recompute_effective_vectors();
        }
        proj.sync_all();
        Ok(proj)
    }
}

/// Saved `controller_host` connection profile persisted in workstation preferences.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedHostProfile {
    pub name: String,
    pub url: String,
    #[serde(default)]
    pub api_key: String,
}

impl SavedHostProfile {
    pub fn default_localhost() -> Self {
        Self {
            name: "Localhost".to_string(),
            url: "http://127.0.0.1:8080".to_string(),
            api_key: "secret-deploy-key".to_string(),
        }
    }
}

/// Persistent workstation preferences (Recent Projects, Theme & Saved Controller Host profiles),
/// stored under `~/.config/authrity_model_studio/settings.json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AppPreferences {
    #[serde(default)]
    pub recent_projects: Vec<String>,
    #[serde(default)]
    pub theme_name: String,
    #[serde(default)]
    pub saved_hosts: Vec<SavedHostProfile>,
    #[serde(default)]
    pub selected_host_idx: usize,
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
        let mut prefs = Self::config_path()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .and_then(|s| serde_json::from_str::<Self>(&s).ok())
            .unwrap_or_default();
        prefs.ensure_default_host();
        prefs
    }

    pub fn ensure_default_host(&mut self) {
        if self.saved_hosts.is_empty() {
            self.saved_hosts.push(SavedHostProfile::default_localhost());
            self.selected_host_idx = 0;
        } else if self.selected_host_idx >= self.saved_hosts.len() {
            self.selected_host_idx = 0;
        }
    }

    pub fn active_host(&self) -> SavedHostProfile {
        self.saved_hosts
            .get(self.selected_host_idx)
            .cloned()
            .unwrap_or_else(SavedHostProfile::default_localhost)
    }

    pub fn upsert_host(&mut self, name: &str, url: &str, api_key: &str) -> usize {
        let clean_url = url.trim().trim_end_matches('/').to_string();
        let clean_name = if name.trim().is_empty() {
            clean_url.clone()
        } else {
            name.trim().to_string()
        };
        let clean_key = api_key.trim().to_string();
        if let Some(pos) = self
            .saved_hosts
            .iter()
            .position(|h| h.url.eq_ignore_ascii_case(&clean_url) || h.name.eq_ignore_ascii_case(&clean_name))
        {
            self.saved_hosts[pos].name = clean_name;
            self.saved_hosts[pos].url = clean_url;
            self.saved_hosts[pos].api_key = clean_key;
            self.selected_host_idx = pos;
            self.save();
            pos
        } else {
            self.saved_hosts.push(SavedHostProfile {
                name: clean_name,
                url: clean_url,
                api_key: clean_key,
            });
            self.selected_host_idx = self.saved_hosts.len() - 1;
            self.save();
            self.selected_host_idx
        }
    }

    pub fn remove_host(&mut self, idx: usize) -> bool {
        if self.saved_hosts.len() <= 1 || idx >= self.saved_hosts.len() {
            return false;
        }
        self.saved_hosts.remove(idx);
        if self.selected_host_idx >= self.saved_hosts.len() {
            self.selected_host_idx = self.saved_hosts.len() - 1;
        }
        self.save();
        true
    }

    pub fn save(&self) {
        #[cfg(test)]
        {
            return;
        }
        #[cfg(not(test))]
        {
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
    }

    pub fn record_recent(&mut self, path: &Path) {
        let s = path.to_string_lossy().to_string();
        self.recent_projects.retain(|p| p != &s);
        self.recent_projects.insert(0, s);
        self.recent_projects.truncate(8);
        self.save();
    }
}

// =========================================================================
// ZERO-RAW-COPY PROJECT SNAPSHOT & UNDO / REDO HISTORY STACK
// =========================================================================

#[derive(Clone)]
struct VectorMetaSnapshot {
    name: String,
    description: String,
    units: String,
    role: VectorRole,
    formula: Option<String>,
    /// Ordinal index among non-calculated raw vectors (`None` for calculated vectors).
    raw_ordinal: Option<usize>,
}

#[derive(Clone)]
struct DatasetMetaSnapshot {
    name: String,
    source: String,
    start_epoch_sec: Option<f64>,
    row_count: usize,
    raw_vector_count: usize,
    vector_meta: Vec<VectorMetaSnapshot>,
    slices: Vec<DataSlice>,
    interpolations: Vec<InterpolationEdit>,
    vector_lists: Vec<VectorList>,
    next_edit_id: u64,
}

impl DatasetMetaSnapshot {
    fn capture(ds: &StudioDataset) -> Self {
        let mut raw_ord = 0usize;
        let mut vector_meta = Vec::with_capacity(ds.vectors.len());
        for v in &ds.vectors {
            let ord = if v.formula.is_none() {
                let o = raw_ord;
                raw_ord += 1;
                Some(o)
            } else {
                None
            };
            vector_meta.push(VectorMetaSnapshot {
                name: v.name.clone(),
                description: v.description.clone(),
                units: v.units.clone(),
                role: v.role,
                formula: v.formula.clone(),
                raw_ordinal: ord,
            });
        }
        Self {
            name: ds.name.clone(),
            source: ds.source.clone(),
            start_epoch_sec: ds.start_epoch_sec,
            row_count: ds.timestamps_sec.len(),
            raw_vector_count: raw_ord,
            vector_meta,
            slices: ds.slices.clone(),
            interpolations: ds.interpolations.clone(),
            vector_lists: ds.vector_lists.clone(),
            next_edit_id: ds.next_edit_id,
        }
    }

    /// Apply metadata back onto `ds` without ever cloning or mutating sacred `raw_values`,
    /// then deterministically replay interpolations and calculated formulas.
    fn apply_to(&self, ds: &mut StudioDataset) -> bool {
        ds.ensure_raw_values();
        let mut live_raws: Vec<Vec<f64>> = Vec::new();
        for v in &mut ds.vectors {
            if v.formula.is_none() {
                live_raws.push(std::mem::take(&mut v.raw_values));
            }
        }
        if ds.timestamps_sec.len() != self.row_count || live_raws.len() != self.raw_vector_count {
            // Put raw_values back untouched if dataset identity doesn't match
            let mut it = live_raws.into_iter();
            for v in &mut ds.vectors {
                if v.formula.is_none() {
                    if let Some(rv) = it.next() {
                        v.raw_values = rv;
                    }
                }
            }
            return false;
        }

        let mut raw_slots: Vec<Option<Vec<f64>>> = live_raws.into_iter().map(Some).collect();
        let mut rebuilt = Vec::with_capacity(self.vector_meta.len());
        for vm in &self.vector_meta {
            let raw_values = match vm.raw_ordinal {
                Some(o) => raw_slots.get_mut(o).and_then(|s| s.take()).unwrap_or_default(),
                None => Vec::new(),
            };
            rebuilt.push(DataVector {
                name: vm.name.clone(),
                description: vm.description.clone(),
                units: vm.units.clone(),
                role: vm.role,
                formula: vm.formula.clone(),
                raw_values,
                values: Vec::new(),
            });
        }

        ds.name = self.name.clone();
        ds.source = self.source.clone();
        ds.start_epoch_sec = self.start_epoch_sec;
        ds.vectors = rebuilt;
        ds.slices = self.slices.clone();
        ds.interpolations = self.interpolations.clone();
        ds.vector_lists = self.vector_lists.clone();
        ds.next_edit_id = self.next_edit_id;
        ds.recompute_effective_vectors();
        true
    }
}

/// Lightweight project snapshot for Undo / Redo.
/// Normal edits store ONLY dataset metadata (0 bytes of `raw_values` or `timestamps_sec` copied);
/// `full_datasets` is populated ONLY when a dataset is deleted or added so even dataset deletion is undoable.
#[derive(Clone)]
pub struct ProjectSnapshot {
    project_name: String,
    active_controller: usize,
    controllers: Vec<StudioController>,
    datasets_meta: Vec<DatasetMetaSnapshot>,
    full_datasets: Option<Vec<StudioDataset>>,
}

impl ProjectSnapshot {
    pub fn capture(project: &StudioProject) -> Self {
        Self {
            project_name: project.project_name.clone(),
            active_controller: project.active_controller,
            controllers: project.controllers.clone(),
            datasets_meta: project
                .datasets
                .iter()
                .map(DatasetMetaSnapshot::capture)
                .collect(),
            full_datasets: None,
        }
    }

    fn capture_with_full_datasets(project: &StudioProject) -> Self {
        let mut s = Self::capture(project);
        s.full_datasets = Some(project.datasets.clone());
        s
    }

    fn apply_to(self, project: &mut StudioProject) {
        project.project_name = self.project_name;
        project.active_controller = self.active_controller;
        project.controllers = self.controllers;

        if let Some(full) = self.full_datasets {
            project.datasets = full;
            for ds in &mut project.datasets {
                ds.recompute_effective_vectors();
            }
        } else {
            // If Undo rolls back a newly-imported dataset at the end, truncate cleanly
            if project.datasets.len() > self.datasets_meta.len() {
                project.datasets.truncate(self.datasets_meta.len());
            }
            for (ds, meta) in project.datasets.iter_mut().zip(self.datasets_meta.iter()) {
                let _ = meta.apply_to(ds);
            }
        }
        project.sync_all();
    }
}

/// Bounded Undo / Redo history stack driven automatically by `StudioProject::structural_fingerprint()`.
pub struct UndoHistory {
    undo_stack: std::collections::VecDeque<ProjectSnapshot>,
    redo_stack: Vec<ProjectSnapshot>,
    current_snapshot: ProjectSnapshot,
    current_fp: u64,
    max_steps: usize,
}

impl UndoHistory {
    pub const DEFAULT_MAX_STEPS: usize = 25;

    pub fn new(project: &StudioProject) -> Self {
        Self {
            undo_stack: std::collections::VecDeque::with_capacity(Self::DEFAULT_MAX_STEPS),
            redo_stack: Vec::new(),
            current_snapshot: ProjectSnapshot::capture(project),
            current_fp: project.structural_fingerprint(),
            max_steps: Self::DEFAULT_MAX_STEPS,
        }
    }

    pub fn reset(&mut self, project: &StudioProject) {
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.current_snapshot = ProjectSnapshot::capture(project);
        self.current_fp = project.structural_fingerprint();
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    pub fn undo_len(&self) -> usize {
        self.undo_stack.len()
    }

    pub fn redo_len(&self) -> usize {
        self.redo_stack.len()
    }

    /// Call right before deleting a Dataset so Undo can restore the full deleted dataset.
    pub fn record_before_dataset_delete(&mut self, project: &StudioProject) {
        self.current_snapshot = ProjectSnapshot::capture_with_full_datasets(project);
        self.current_fp = project.structural_fingerprint();
    }

    /// Detect any structural change since the last captured state and push the prior state to Undo.
    pub fn record_if_changed(&mut self, project: &StudioProject) -> bool {
        let cur_fp = project.structural_fingerprint();
        if cur_fp == self.current_fp {
            return false;
        }
        let prev = std::mem::replace(&mut self.current_snapshot, ProjectSnapshot::capture(project));
        self.undo_stack.push_back(prev);
        while self.undo_stack.len() > self.max_steps {
            self.undo_stack.pop_front();
        }
        self.redo_stack.clear();
        self.current_fp = cur_fp;
        true
    }

    /// Undo the most recent change. Returns `true` if a state was restored.
    pub fn undo(&mut self, project: &mut StudioProject) -> bool {
        let Some(prev) = self.undo_stack.pop_back() else {
            return false;
        };
        // If current project has more datasets than `prev` (e.g. undoing a dataset import),
        // preserve full datasets on the Redo entry so Redo restores the imported dataset cleanly.
        let redo_entry = if project.datasets.len() != prev.datasets_meta.len() {
            ProjectSnapshot::capture_with_full_datasets(project)
        } else {
            ProjectSnapshot::capture(project)
        };
        self.redo_stack.push(redo_entry);
        prev.apply_to(project);
        self.current_snapshot = ProjectSnapshot::capture(project);
        self.current_fp = project.structural_fingerprint();
        true
    }

    /// Redo the most recently undone change. Returns `true` if a state was restored.
    pub fn redo(&mut self, project: &mut StudioProject) -> bool {
        let Some(next) = self.redo_stack.pop() else {
            return false;
        };
        let undo_entry = if project.datasets.len() != next.datasets_meta.len() {
            ProjectSnapshot::capture_with_full_datasets(project)
        } else {
            ProjectSnapshot::capture(project)
        };
        self.undo_stack.push_back(undo_entry);
        while self.undo_stack.len() > self.max_steps {
            self.undo_stack.pop_front();
        }
        next.apply_to(project);
        self.current_snapshot = ProjectSnapshot::capture(project);
        self.current_fp = project.structural_fingerprint();
        true
    }
}
