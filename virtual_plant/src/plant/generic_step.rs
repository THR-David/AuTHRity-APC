// src/plant/generic_step.rs
//
// Generic Step-Response Plant Simulator driven directly by any AuTHRity 2.0 `step_response`
// `UnifiedModel` JSON file. Allows live closed-loop testing of any locally exported controller
// against `opcua_server` + `apc_engine` + `hmi` without hardcoding plant physics.

use anyhow::{anyhow, Context, Result};
use serde_json::Value;
use std::collections::VecDeque;

pub struct GenericCvSpec {
    #[allow(dead_code)]
    pub name: String,
    pub pv_node: String,
    pub nominal: f64,
    pub is_integrating: bool,
}

pub struct GenericMvSpec {
    #[allow(dead_code)]
    pub name: String,
    pub pv_node: String,
    pub sp_node: String,
    pub sp_target_node: String,
    pub op_node: String,
    pub mode_node: String,
    pub low: f64,
    pub high: f64,
    pub nominal: f64,
}

pub struct GenericDvSpec {
    #[allow(dead_code)]
    pub name: String,
    pub pv_node: String,
    pub nominal: f64,
}

pub struct GenericStepPlant {
    pub controller_name: String,
    pub heartbeat_node: String,
    pub sample_time_sec: f64,
    pub horizon: usize,
    pub cvs: Vec<GenericCvSpec>,
    pub mvs: Vec<GenericMvSpec>,
    pub dvs: Vec<GenericDvSpec>,
    step_coeffs: Vec<Vec<Vec<f64>>>,
    dv_coeffs: Vec<Vec<Vec<f64>>>,
    gain_mismatch: f64,
    noise_amplitude: f64,

    // Live simulation state
    pub mv_sp: Vec<f64>,
    pub mv_pv: Vec<f64>,
    pub dv_pv: Vec<f64>,
    pub cv_pv: Vec<f64>,
    mv_du_hist: Vec<VecDeque<f64>>,
    dv_dd_hist: Vec<VecDeque<f64>>,
    cv_steady_offset: Vec<f64>,
    cv_integrator_rate: Vec<f64>,
    tick_counter: u64,
}

impl GenericStepPlant {
    pub fn load_from_json(path: &str, gain_mismatch: f64, noise_amplitude: f64) -> Result<Self> {
        let raw = std::fs::read_to_string(path)
            .with_context(|| format!("Failed to read generic_plant model '{}'", path))?;
        let doc: Value = serde_json::from_str(&raw).context("Invalid model JSON")?;

        let controller_name = doc
            .get("metadata")
            .and_then(|m| m.get("name"))
            .and_then(|v| v.as_str())
            .unwrap_or("GenericPlant")
            .to_string();
        let heartbeat_node = doc
            .get("system_nodes")
            .and_then(|s| s.get("heartbeat"))
            .and_then(|v| v.as_str())
            .map(str::to_string)
            .unwrap_or_else(|| format!("{}:Heartbeat", controller_name));

        let tuning = doc.get("tuning").unwrap_or(&Value::Null);
        let sample_time_sec = tuning
            .get("sample_time")
            .and_then(|v| v.as_f64())
            .unwrap_or(60.0)
            .max(1.0);
        let horizon = tuning
            .get("prediction_horizon")
            .and_then(|v| v.as_u64())
            .unwrap_or(60)
            .max(1) as usize;

        let vars = doc
            .get("variables")
            .ok_or_else(|| anyhow!("Missing variables in model JSON"))?;

        let mut cvs = Vec::new();
        for cv in vars
            .get("cvs")
            .and_then(|v| v.as_array())
            .ok_or_else(|| anyhow!("Missing variables.cvs"))?
        {
            let name = cv.get("name").and_then(|v| v.as_str()).unwrap_or("CV").to_string();
            let pv_node = cv
                .get("node_ids")
                .and_then(|n| n.get("pv"))
                .and_then(|v| v.as_str())
                .map(str::to_string)
                .unwrap_or_else(|| format!("{}:PV", name));
            let lim = cv.get("limits").unwrap_or(&Value::Null);
            let lo = lim.get("low").and_then(|v| v.as_f64()).unwrap_or(0.0);
            let hi = lim.get("high").and_then(|v| v.as_f64()).unwrap_or(100.0);
            let is_integrating = cv
                .get("is_integrating")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            cvs.push(GenericCvSpec {
                name,
                pv_node,
                nominal: 0.5 * (lo + hi),
                is_integrating,
            });
        }

        let mut mvs = Vec::new();
        for mv in vars
            .get("mvs")
            .and_then(|v| v.as_array())
            .ok_or_else(|| anyhow!("Missing variables.mvs"))?
        {
            let name = mv.get("name").and_then(|v| v.as_str()).unwrap_or("MV").to_string();
            let n = mv.get("node_ids").unwrap_or(&Value::Null);
            let pv_node = n
                .get("pv")
                .and_then(|v| v.as_str())
                .map(str::to_string)
                .unwrap_or_else(|| format!("{}:PV", name));
            let sp_node = n
                .get("sp")
                .and_then(|v| v.as_str())
                .map(str::to_string)
                .unwrap_or_else(|| format!("{}:SP", name));
            let sp_target_node = n
                .get("sp_target")
                .and_then(|v| v.as_str())
                .map(str::to_string)
                .unwrap_or_else(|| format!("{}:SP_Target", name));
            let op_node = n
                .get("op")
                .and_then(|v| v.as_str())
                .map(str::to_string)
                .unwrap_or_else(|| format!("{}:OP", name));
            let mode_node = n
                .get("mode")
                .and_then(|v| v.as_str())
                .map(str::to_string)
                .unwrap_or_else(|| format!("{}:Mode", name));
            let lim = mv.get("limits").unwrap_or(&Value::Null);
            let low = lim.get("low").and_then(|v| v.as_f64()).unwrap_or(0.0);
            let high = lim.get("high").and_then(|v| v.as_f64()).unwrap_or(100.0);
            mvs.push(GenericMvSpec {
                name,
                pv_node,
                sp_node,
                sp_target_node,
                op_node,
                mode_node,
                low,
                high,
                nominal: 0.5 * (low + high),
            });
        }

        let mut dvs = Vec::new();
        if let Some(dv_arr) = vars.get("dvs").and_then(|v| v.as_array()) {
            for dv in dv_arr {
                let name = dv.get("name").and_then(|v| v.as_str()).unwrap_or("DV").to_string();
                let pv_node = dv
                    .get("node_ids")
                    .and_then(|n| n.get("pv"))
                    .and_then(|v| v.as_str())
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("{}:PV", name));
                let lim = dv.get("limits").unwrap_or(&Value::Null);
                let lo = lim.get("low").and_then(|v| v.as_f64()).unwrap_or(0.0);
                let hi = lim.get("high").and_then(|v| v.as_f64()).unwrap_or(100.0);
                dvs.push(GenericDvSpec {
                    name,
                    pv_node,
                    nominal: 0.5 * (lo + hi),
                });
            }
        }

        let phys = doc
            .get("physics")
            .ok_or_else(|| anyhow!("Missing physics in model JSON"))?;
        let step_coeffs: Vec<Vec<Vec<f64>>> = serde_json::from_value(
            phys.get("step_coefficients")
                .cloned()
                .unwrap_or_else(|| Value::Array(vec![])),
        )
        .context("Failed to parse physics.step_coefficients")?;
        let dv_coeffs: Vec<Vec<Vec<f64>>> = serde_json::from_value(
            phys.get("dv_coefficients")
                .cloned()
                .unwrap_or_else(|| Value::Array(vec![])),
        )
        .unwrap_or_default();

        let mv_sp: Vec<f64> = mvs.iter().map(|m| m.nominal).collect();
        let mv_pv = mv_sp.clone();
        let dv_pv: Vec<f64> = dvs.iter().map(|d| d.nominal).collect();
        let cv_pv: Vec<f64> = cvs.iter().map(|c| c.nominal).collect();
        let n_cv = cvs.len();
        let n_mv = mvs.len();
        let n_dv = dvs.len();

        Ok(Self {
            controller_name,
            heartbeat_node,
            sample_time_sec,
            horizon,
            cvs,
            mvs,
            dvs,
            step_coeffs,
            dv_coeffs,
            gain_mismatch,
            noise_amplitude,
            mv_sp,
            mv_pv,
            dv_pv,
            cv_pv,
            mv_du_hist: (0..n_mv).map(|_| VecDeque::from(vec![0.0; horizon])).collect(),
            dv_dd_hist: (0..n_dv).map(|_| VecDeque::from(vec![0.0; horizon])).collect(),
            cv_steady_offset: vec![0.0; n_cv],
            cv_integrator_rate: vec![0.0; n_cv],
            tick_counter: 0,
        })
    }

    /// Advance one controller sample interval `sample_time_sec` given new MV setpoints and DV values.
    pub fn step_scan(&mut self, new_mv_sp: &[f64], new_dv_pv: &[f64]) {
        self.tick_counter += 1;
        let p = self.horizon;

        // 1. Compute realized MV increments (1st-order inner loop lag tau ~ 0.35 scan)
        for j in 0..self.mvs.len() {
            let sp = new_mv_sp.get(j).copied().unwrap_or(self.mv_sp[j]);
            let prev_pv = self.mv_pv[j];
            let next_pv = prev_pv + 0.75 * (sp - prev_pv);
            let du = next_pv - prev_pv;
            self.mv_sp[j] = sp;
            self.mv_pv[j] = next_pv;

            // Oldest increment rolling off horizon P becomes permanent steady-state/ramp contribution
            if let Some(oldest) = self.mv_du_hist[j].pop_back() {
                if oldest.abs() > 1e-12 {
                    for i in 0..self.cvs.len() {
                        if let Some(curve) = self.step_coeffs.get(i).and_then(|r| r.get(j)) {
                            if self.cvs[i].is_integrating && curve.len() >= 2 {
                                let slope = curve[curve.len() - 1] - curve[curve.len() - 2];
                                self.cv_integrator_rate[i] += self.gain_mismatch * slope * oldest;
                                self.cv_steady_offset[i] +=
                                    self.gain_mismatch * curve[curve.len() - 1] * oldest;
                            } else if let Some(&ss) = curve.last() {
                                self.cv_steady_offset[i] += self.gain_mismatch * ss * oldest;
                            }
                        }
                    }
                }
            }
            self.mv_du_hist[j].push_front(du);
        }

        // 2. Compute DV increments
        for d in 0..self.dvs.len() {
            let val = new_dv_pv.get(d).copied().unwrap_or(self.dv_pv[d]);
            let dd = val - self.dv_pv[d];
            self.dv_pv[d] = val;
            if let Some(oldest) = self.dv_dd_hist[d].pop_back() {
                if oldest.abs() > 1e-12 {
                    for i in 0..self.cvs.len() {
                        if let Some(curve) = self.dv_coeffs.get(i).and_then(|r| r.get(d)) {
                            if self.cvs[i].is_integrating && curve.len() >= 2 {
                                let slope = curve[curve.len() - 1] - curve[curve.len() - 2];
                                self.cv_integrator_rate[i] += self.gain_mismatch * slope * oldest;
                                self.cv_steady_offset[i] +=
                                    self.gain_mismatch * curve[curve.len() - 1] * oldest;
                            } else if let Some(&ss) = curve.last() {
                                self.cv_steady_offset[i] += self.gain_mismatch * ss * oldest;
                            }
                        }
                    }
                }
            }
            self.dv_dd_hist[d].push_front(dd);
        }

        // 3. Evaluate all CVs via exact step-response convolution
        for i in 0..self.cvs.len() {
            if self.cvs[i].is_integrating {
                self.cv_steady_offset[i] += self.cv_integrator_rate[i];
            }
            let mut y = self.cvs[i].nominal + self.cv_steady_offset[i];
            for j in 0..self.mvs.len() {
                if let Some(curve) = self.step_coeffs.get(i).and_then(|r| r.get(j)) {
                    for (age, &du) in self.mv_du_hist[j].iter().enumerate() {
                        if du.abs() > 1e-12 {
                            let idx = age.min(p - 1).min(curve.len().saturating_sub(1));
                            y += self.gain_mismatch * curve[idx] * du;
                        }
                    }
                }
            }
            for d in 0..self.dvs.len() {
                if let Some(curve) = self.dv_coeffs.get(i).and_then(|r| r.get(d)) {
                    for (age, &dd) in self.dv_dd_hist[d].iter().enumerate() {
                        if dd.abs() > 1e-12 {
                            let idx = age.min(p - 1).min(curve.len().saturating_sub(1));
                            y += self.gain_mismatch * curve[idx] * dd;
                        }
                    }
                }
            }
            if self.noise_amplitude > 0.0 {
                // Deterministic pseudo-noise (no external rand crate needed)
                let phase = (self.tick_counter as f64) * 1.6180339 + (i as f64) * 2.71828;
                y += self.noise_amplitude * (phase.sin() * 0.6 + (phase * 2.3).cos() * 0.4);
            }
            self.cv_pv[i] = y;
        }
    }

    /// Estimate simulated valve OP % from MV PV position within `[low, high]`.
    pub fn mv_op_pct(&self, j: usize) -> f64 {
        let m = &self.mvs[j];
        let span = (m.high - m.low).max(1e-6);
        (((self.mv_pv[j] - m.low) / span) * 80.0 + 10.0).clamp(0.0, 100.0)
    }
}
