// src/plant/heavy_oil_fractionator.rs
//
// Heavy Oil Fractionator Benchmark Simulator (`VP_HeavyOilFractionator`)
// Based on the classic Prett & Morari (1987) Heavy Oil Fractionator control benchmark:
//   - 3 Manipulated Variables (MVs):
//       u1 = TOP_DRAW_SP   (Top Product Draw,        [-0.5, +0.5])
//       u2 = SIDE_DRAW_SP  (Side Product Draw,       [-0.5, +0.5])
//       u3 = BTM_REFLUX_SP (Bottoms Reflux Duty,     [-0.5, +0.5], minimize duty / maximize steam)
//   - 2 Disturbance Variables (DVs):
//       d1 = INT_REFLUX_DV (Intermediate Reflux Duty, [-0.5, +0.5])
//       d2 = UPP_REFLUX_DV (Upper Reflux Duty,        [-0.5, +0.5])
//   - 7 Controlled Variables (CVs):
//       y1 = TOP_EP_CV           (Top End Point,                 [-0.5, +0.5], 27-28 min deadtime)
//       y2 = SIDE_EP_CV          (Side End Point,                [-0.5, +0.5], 14-18 min deadtime)
//       y3 = TOP_TEMP_CV         (Top Temperature,               indication / secondary)
//       y4 = UPP_REFLUX_TEMP_CV  (Upper Reflux Temperature,      indication / secondary)
//       y5 = SIDE_TEMP_CV        (Side Draw Temperature,         indication / secondary)
//       y6 = INT_REFLUX_TEMP_CV  (Intermediate Reflux Temp,      indication / secondary)
//       y7 = BTM_REFLUX_TEMP_CV  (Bottoms Reflux Temperature,    [-0.5, +0.5], 0-22 min deadtime)
//   - Parametric Plant-Model Mismatch Dials:
//       eps1, eps2, eps3 in [-1.0, +1.0] perturbing MV gains K_ij(eps) = K_ij + dK_ij * eps_j
//       (plus eps4, eps5 for DV gain uncertainty), enabling live Robustness & Kalman observer tests.

use anyhow::{Context, Result};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::fs;
use std::path::Path;

pub const HOF_NUM_CV: usize = 7;
pub const HOF_NUM_MV: usize = 3;
pub const HOF_NUM_DV: usize = 2;
pub const HOF_NUM_IN: usize = HOF_NUM_MV + HOF_NUM_DV;
pub const HOF_HORIZON_MIN: usize = 210; // Covers theta=28m + 3*tau=180m = 208m settling
pub const HOF_CONTROL_HORIZON: usize = 20;

pub const HOF_MV_NAMES: [&str; HOF_NUM_MV] = ["TOP_DRAW_SP", "SIDE_DRAW_SP", "BTM_REFLUX_SP"];
pub const HOF_DV_NAMES: [&str; HOF_NUM_DV] = ["INT_REFLUX_DV", "UPP_REFLUX_DV"];
pub const HOF_CV_NAMES: [&str; HOF_NUM_CV] = [
    "TOP_EP_CV",
    "SIDE_EP_CV",
    "TOP_TEMP_CV",
    "UPP_REFLUX_TEMP_CV",
    "SIDE_TEMP_CV",
    "INT_REFLUX_TEMP_CV",
    "BTM_REFLUX_TEMP_CV",
];

/// Published Prett & Morari (1987) FOPDT transfer function cell:
///   G(s) = (k + dk * eps) * exp(-theta * s) / (tau * s + 1)   (tau, theta in minutes)
#[derive(Debug, Clone, Copy)]
pub struct FoptdCell {
    pub k: f64,
    pub dk: f64,
    pub tau_min: f64,
    pub theta_min: f64,
}

/// Complete 7 × 5 Prett & Morari (1987) transfer function matrix:
/// Columns: `[u1=TOP_DRAW, u2=SIDE_DRAW, u3=BTM_REFLUX, d1=INT_REFLUX, d2=UPP_REFLUX]`
pub const HOF_MATRIX: [[FoptdCell; HOF_NUM_IN]; HOF_NUM_CV] = [
    // y1: TOP_EP_CV (Top End Point)
    [
        FoptdCell { k: 4.05, dk: 2.11, tau_min: 50.0, theta_min: 27.0 },
        FoptdCell { k: 1.77, dk: 0.39, tau_min: 60.0, theta_min: 28.0 },
        FoptdCell { k: 5.88, dk: 0.59, tau_min: 50.0, theta_min: 27.0 },
        FoptdCell { k: 1.20, dk: 0.12, tau_min: 45.0, theta_min: 27.0 },
        FoptdCell { k: 1.44, dk: 0.16, tau_min: 40.0, theta_min: 27.0 },
    ],
    // y2: SIDE_EP_CV (Side End Point)
    [
        FoptdCell { k: 5.39, dk: 3.29, tau_min: 50.0, theta_min: 18.0 },
        FoptdCell { k: 5.72, dk: 0.57, tau_min: 60.0, theta_min: 14.0 },
        FoptdCell { k: 6.90, dk: 0.89, tau_min: 40.0, theta_min: 15.0 },
        FoptdCell { k: 1.52, dk: 0.13, tau_min: 25.0, theta_min: 15.0 },
        FoptdCell { k: 1.83, dk: 0.13, tau_min: 20.0, theta_min: 15.0 },
    ],
    // y3: TOP_TEMP_CV (Top Temperature)
    [
        FoptdCell { k: 3.66, dk: 2.29, tau_min: 9.0,  theta_min: 2.0 },
        FoptdCell { k: 1.65, dk: 0.35, tau_min: 30.0, theta_min: 20.0 },
        FoptdCell { k: 5.53, dk: 0.67, tau_min: 40.0, theta_min: 2.0 },
        FoptdCell { k: 1.16, dk: 0.08, tau_min: 11.0, theta_min: 0.0 },
        FoptdCell { k: 1.27, dk: 0.08, tau_min: 6.0,  theta_min: 0.0 },
    ],
    // y4: UPP_REFLUX_TEMP_CV (Upper Reflux Temperature)
    [
        FoptdCell { k: 5.92, dk: 2.34, tau_min: 12.0, theta_min: 11.0 },
        FoptdCell { k: 2.54, dk: 0.24, tau_min: 27.0, theta_min: 12.0 },
        FoptdCell { k: 8.10, dk: 0.32, tau_min: 20.0, theta_min: 2.0 },
        FoptdCell { k: 1.73, dk: 0.02, tau_min: 5.0,  theta_min: 0.0 },
        FoptdCell { k: 1.79, dk: 0.04, tau_min: 19.0, theta_min: 0.0 },
    ],
    // y5: SIDE_TEMP_CV (Side Draw Temperature)
    [
        FoptdCell { k: 4.13, dk: 1.71, tau_min: 8.0,  theta_min: 5.0 },
        FoptdCell { k: 2.38, dk: 0.93, tau_min: 19.0, theta_min: 7.0 },
        FoptdCell { k: 6.23, dk: 0.30, tau_min: 10.0, theta_min: 2.0 },
        FoptdCell { k: 1.31, dk: 0.03, tau_min: 2.0,  theta_min: 0.0 },
        FoptdCell { k: 1.26, dk: 0.02, tau_min: 22.0, theta_min: 0.0 },
    ],
    // y6: INT_REFLUX_TEMP_CV (Intermediate Reflux Temperature)
    [
        FoptdCell { k: 4.06, dk: 2.39, tau_min: 13.0, theta_min: 8.0 },
        FoptdCell { k: 4.18, dk: 0.35, tau_min: 33.0, theta_min: 4.0 },
        FoptdCell { k: 6.53, dk: 0.72, tau_min: 9.0,  theta_min: 1.0 },
        FoptdCell { k: 1.19, dk: 0.08, tau_min: 19.0, theta_min: 0.0 },
        FoptdCell { k: 1.17, dk: 0.01, tau_min: 24.0, theta_min: 0.0 },
    ],
    // y7: BTM_REFLUX_TEMP_CV (Bottoms Reflux Temperature)
    [
        FoptdCell { k: 4.38, dk: 3.11, tau_min: 33.0, theta_min: 20.0 },
        FoptdCell { k: 4.42, dk: 0.73, tau_min: 44.0, theta_min: 22.0 },
        FoptdCell { k: 7.20, dk: 1.33, tau_min: 19.0, theta_min: 0.0 },
        FoptdCell { k: 1.14, dk: 0.18, tau_min: 27.0, theta_min: 0.0 },
        FoptdCell { k: 1.26, dk: 0.18, tau_min: 32.0, theta_min: 0.0 },
    ],
];

/// Regulatory slave-loop lag on each MV (fast, 0.25 min = 15s, so step response stays faithful to benchmark).
const MV_SLAVE_TAU_MIN: f64 = 0.25;
/// Internal discrete delay-line resolution (5 seconds = 1/12 min) for exact deadtime fidelity.
const INTERNAL_DT_SEC: f64 = 5.0;
const INTERNAL_DT_MIN: f64 = INTERNAL_DT_SEC / 60.0;

#[derive(Debug, Clone, Copy, Default)]
pub struct FractionatorInputs {
    pub mvs: [f64; HOF_NUM_MV],     // [TOP_DRAW_SP, SIDE_DRAW_SP, BTM_REFLUX_SP] in [-0.5, 0.5]
    pub dvs: [f64; HOF_NUM_DV],     // [INT_REFLUX_DV, UPP_REFLUX_DV] in [-0.5, 0.5]
    pub eps: [f64; HOF_NUM_IN],     // Gain uncertainty eps_1..eps_5 in [-1.0, +1.0] (0.0 = nominal)
}

#[derive(Debug, Clone, Copy)]
pub struct FractionatorOutputs {
    pub cvs: [f64; HOF_NUM_CV],
    pub mv_pvs: [f64; HOF_NUM_MV],
    pub mv_ops: [f64; HOF_NUM_MV],
    #[allow(dead_code)]
    pub dv_pvs: [f64; HOF_NUM_DV],
}

#[derive(Debug, Clone)]
struct Rng64 {
    state: u64,
}

impl Rng64 {
    fn new(seed: u64) -> Self {
        Self { state: seed.max(1) }
    }

    fn next_u64(&mut self) -> u64 {
        let mut x = self.state;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.state = x;
        x
    }

    fn next_normal(&mut self) -> f64 {
        let mut sum = 0.0;
        for _ in 0..6 {
            sum += (self.next_u64() as f64) / (u64::MAX as f64);
        }
        (sum - 3.0) * 1.41421356237
    }
}

/// Exact discrete FOPDT channel state at 5-second internal resolution.
#[derive(Debug, Clone)]
struct FoptdChannel {
    state: f64,
    delay_line: VecDeque<f64>,
}

impl FoptdChannel {
    fn new(theta_min: f64) -> Self {
        let delay_steps = ((theta_min / INTERNAL_DT_MIN).round() as usize).max(0);
        Self {
            state: 0.0,
            delay_line: VecDeque::from(vec![0.0; delay_steps]),
        }
    }

    fn tick(&mut self, u_in: f64, cell: FoptdCell, eps: f64) -> f64 {
        let u_delayed = if self.delay_line.is_empty() {
            u_in
        } else {
            let out = self.delay_line.pop_front().unwrap_or(0.0);
            self.delay_line.push_back(u_in);
            out
        };
        let k_eff = cell.k + cell.dk * eps.clamp(-1.0, 1.0);
        let alpha = 1.0 - (-INTERNAL_DT_MIN / cell.tau_min.max(0.05)).exp();
        self.state += alpha * (k_eff * u_delayed - self.state);
        self.state
    }
}

#[derive(Debug, Clone)]
pub struct HeavyOilFractionatorPlant {
    channels: Vec<Vec<FoptdChannel>>, // [HOF_NUM_CV][HOF_NUM_IN]
    mv_pv: [f64; HOF_NUM_MV],
    dv_pv: [f64; HOF_NUM_DV],
    accum_sec: f64,
    noise_scale: f64,
    rng: Rng64,
}

impl HeavyOilFractionatorPlant {
    pub fn new(noise_scale: f64, seed: u64) -> Self {
        let mut channels = Vec::with_capacity(HOF_NUM_CV);
        for i in 0..HOF_NUM_CV {
            let mut row = Vec::with_capacity(HOF_NUM_IN);
            for j in 0..HOF_NUM_IN {
                row.push(FoptdChannel::new(HOF_MATRIX[i][j].theta_min));
            }
            channels.push(row);
        }
        Self {
            channels,
            mv_pv: [0.0; HOF_NUM_MV],
            dv_pv: [0.0; HOF_NUM_DV],
            accum_sec: 0.0,
            noise_scale: noise_scale.max(0.0),
            rng: Rng64::new(seed),
        }
    }

    /// Advance the fractionator by `dt_sec` seconds using exact 5-second FOPDT sub-steps.
    pub fn step_seconds(&mut self, inputs: FractionatorInputs, dt_sec: f64) -> FractionatorOutputs {
        self.accum_sec += dt_sec.max(0.0);
        let slave_alpha = 1.0 - (-INTERNAL_DT_MIN / MV_SLAVE_TAU_MIN).exp();

        while self.accum_sec >= INTERNAL_DT_SEC - 1e-9 {
            self.accum_sec = (self.accum_sec - INTERNAL_DT_SEC).max(0.0);

            // Clamp physical actuators to [-0.5, +0.5] benchmark bounds
            for j in 0..HOF_NUM_MV {
                let target = inputs.mvs[j].clamp(-0.5, 0.5);
                self.mv_pv[j] += slave_alpha * (target - self.mv_pv[j]);
            }
            for d in 0..HOF_NUM_DV {
                self.dv_pv[d] = inputs.dvs[d].clamp(-0.5, 0.5);
            }

            let u_all = [
                self.mv_pv[0],
                self.mv_pv[1],
                self.mv_pv[2],
                self.dv_pv[0],
                self.dv_pv[1],
            ];

            for i in 0..HOF_NUM_CV {
                for j in 0..HOF_NUM_IN {
                    self.channels[i][j].tick(u_all[j], HOF_MATRIX[i][j], inputs.eps[j]);
                }
            }
        }

        self.read_outputs()
    }

    pub fn read_outputs(&mut self) -> FractionatorOutputs {
        let mut cvs = [0.0; HOF_NUM_CV];
        let ns = self.noise_scale;
        for i in 0..HOF_NUM_CV {
            let mut y = 0.0;
            for j in 0..HOF_NUM_IN {
                y += self.channels[i][j].state;
            }
            // Small realistic sensor noise (sigma = 0.015 normalized units at noise_scale=1.0)
            let noise = if ns > 0.0 {
                ns * 0.015 * self.rng.next_normal()
            } else {
                0.0
            };
            cvs[i] = y + noise;
        }

        let mut mv_ops = [50.0; HOF_NUM_MV];
        for j in 0..HOF_NUM_MV {
            mv_ops[j] = (50.0 + self.mv_pv[j] * 80.0).clamp(0.0, 100.0);
        }

        FractionatorOutputs {
            cvs,
            mv_pvs: self.mv_pv,
            mv_ops,
            dv_pvs: self.dv_pv,
        }
    }

    /// Analytical exact nominal FOPDT step response evaluated at `t = 1..=horizon` minutes (Ts = 60s).
    pub fn extract_nominal_step_coefficients(
        horizon: usize,
    ) -> (Vec<Vec<Vec<f64>>>, Vec<Vec<Vec<f64>>>) {
        let eval_cell = |cell: FoptdCell| -> Vec<f64> {
            let mut curve = Vec::with_capacity(horizon);
            for step in 1..=horizon {
                let t = step as f64; // minutes (Ts = 60s)
                if t <= cell.theta_min {
                    curve.push(0.0);
                } else {
                    let v = cell.k * (1.0 - (-(t - cell.theta_min) / cell.tau_min).exp());
                    curve.push(v);
                }
            }
            curve
        };

        let mut step_coeffs = Vec::with_capacity(HOF_NUM_CV);
        let mut dv_coeffs = Vec::with_capacity(HOF_NUM_CV);
        for i in 0..HOF_NUM_CV {
            let mut mv_row = Vec::with_capacity(HOF_NUM_MV);
            for j in 0..HOF_NUM_MV {
                mv_row.push(eval_cell(HOF_MATRIX[i][j]));
            }
            let mut dv_row = Vec::with_capacity(HOF_NUM_DV);
            for d in 0..HOF_NUM_DV {
                dv_row.push(eval_cell(HOF_MATRIX[i][HOF_NUM_MV + d]));
            }
            step_coeffs.push(mv_row);
            dv_coeffs.push(dv_row);
        }
        (step_coeffs, dv_coeffs)
    }

    /// Generate a two-phase multi-day step-test CSV (default 160h @ 30s = 19,200 rows):
    /// - **Phase A (Hours 0–40)**: Clean One-at-a-Time (OAT) 8-hour step blocks on each of the
    ///   5 inputs (`TOP_DRAW_SP`, `SIDE_DRAW_SP`, `BTM_REFLUX_SP`, `INT_REFLUX_DV`, `UPP_REFLUX_DV`)
    ///   so long deadtimes (27–28 min) vs zero-deadtime loops are immediately visible on the plot.
    /// - **Phase B (Hours 40–160)**: Independent asynchronous multi-level steps across all 5 inputs
    ///   with coprime random holds (low pairwise collinearity `|r| < 0.20`).
    pub fn generate_steptest_csv(
        hours: usize,
        sample_sec: usize,
        out_path: &Path,
    ) -> Result<usize> {
        let dt_sec = sample_sec.clamp(5, 300);
        let total_samples = (hours.max(10) * 3600) / dt_sec;

        let mut plant = HeavyOilFractionatorPlant::new(1.0, 2026_07_01);
        let mut sched_rng = Rng64::new(2026_07_15);

        let mut u = [0.0_f64; HOF_NUM_IN];
        let phase_b_start_min = (hours.min(40) * 60) as f64;
        let mut next_step_min = [
            phase_b_start_min + 25.0,
            phase_b_start_min + 80.0,
            phase_b_start_min + 140.0,
            phase_b_start_min + 60.0,
            phase_b_start_min + 115.0,
        ];

        let levels = [-0.25, -0.15, 0.0, 0.15, 0.25];
        let pick_diff = |rng: &mut Rng64, cur: f64| -> f64 {
            let mut val = cur;
            for _ in 0..8 {
                let idx = (rng.next_u64() as usize) % levels.len();
                if (levels[idx] - cur).abs() > 0.05 {
                    val = levels[idx];
                    break;
                }
            }
            val
        };

        let mut out = String::with_capacity(total_samples * 120);
        out.push_str(
            "Timestamp,TOP_DRAW_SP,SIDE_DRAW_SP,BTM_REFLUX_SP,INT_REFLUX_DV,UPP_REFLUX_DV,\
             TOP_EP_CV,SIDE_EP_CV,TOP_TEMP_CV,UPP_REFLUX_TEMP_CV,SIDE_TEMP_CV,\
             INT_REFLUX_TEMP_CV,BTM_REFLUX_TEMP_CV\n",
        );

        for idx in 0..total_samples {
            let t_sec = idx * dt_sec;
            let t_min = (t_sec as f64) / 60.0;

            if t_min < phase_b_start_min {
                // Phase A: 8-hour (480 min) clean one-at-a-time blocks across 5 inputs = 40 hours
                let block = (t_min / 480.0).floor() as usize;
                let in_block = t_min - (block as f64) * 480.0;
                u = [0.0; HOF_NUM_IN];
                let amp = if in_block < 40.0 {
                    0.0
                } else if in_block < 220.0 {
                    0.20
                } else if in_block < 400.0 {
                    -0.20
                } else {
                    0.0
                };
                if block < HOF_NUM_IN {
                    u[block] = amp;
                }
            } else {
                // Phase B: Asynchronous multi-variable steps (hold 120..240 min to respect 27m deadtime + 60m tau)
                for j in 0..HOF_NUM_IN {
                    if t_min >= next_step_min[j] {
                        u[j] = pick_diff(&mut sched_rng, u[j]);
                        let hold = 120.0 + ((sched_rng.next_u64() % 130) as f64);
                        next_step_min[j] = t_min + hold;
                    }
                }
            }

            let inputs = FractionatorInputs {
                mvs: [u[0], u[1], u[2]],
                dvs: [u[3], u[4]],
                eps: [0.0; HOF_NUM_IN],
            };
            let y = plant.step_seconds(inputs, dt_sec as f64);

            let day = 1 + (t_sec / 86400);
            let hour = (t_sec % 86400) / 3600;
            let minute = (t_sec % 3600) / 60;
            let second = t_sec % 60;

            out.push_str(&format!(
                "2026-07-{:02} {:02}:{:02}:{:02},{:.4},{:.4},{:.4},{:.4},{:.4},{:.4},{:.4},{:.4},{:.4},{:.4},{:.4},{:.4}\n",
                day,
                hour,
                minute,
                second,
                u[0],
                u[1],
                u[2],
                u[3],
                u[4],
                y.cvs[0],
                y.cvs[1],
                y.cvs[2],
                y.cvs[3],
                y.cvs[4],
                y.cvs[5],
                y.cvs[6],
            ));
        }

        if let Some(parent) = out_path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).with_context(|| {
                    format!("Failed to create directory {}", parent.display())
                })?;
            }
        }
        fs::write(out_path, out)
            .with_context(|| format!("Failed to write step-test CSV to {}", out_path.display()))?;
        Ok(total_samples)
    }

    /// Build a complete, ready-to-run AuTHRity `step_response` UnifiedModel JSON for `VP_HeavyOilFractionator`.
    pub fn build_unified_model_json() -> Value {
        let (step_coeffs, dv_coeffs) = Self::extract_nominal_step_coefficients(HOF_HORIZON_MIN);

        let mk_cv = |name: &str,
                     desc: &str,
                     rank_hi: u32,
                     rank_lo: u32,
                     ece: f64,
                     dyn_ece: f64,
                     ll: f64,
                     low: f64,
                     high: f64,
                     hh: f64,
                     deadtime_min: f64| {
            json!({
                "name": name,
                "description": desc,
                "units": "norm",
                "ece_high": ece,
                "ece_low": ece,
                "dyn_ece_high": dyn_ece,
                "dyn_ece_low": dyn_ece,
                "rank": rank_hi,
                "rank_low": rank_lo,
                "bias_filter": if deadtime_min > 0.0 { 0.45 } else { 0.65 },
                "disturbance_model": "OutputStep",
                "analyzer_delay_min": deadtime_min,
                "is_integrating": false,
                "limits": {
                    "low_low": ll,
                    "low": low,
                    "high": high,
                    "high_high": hh
                },
                "node_ids": {
                    "pv": format!("{}:PV", name),
                    "prediction": format!("{}:Prediction", name),
                    "limits": {
                        "high": format!("{}:HighLimit", name),
                        "low": format!("{}:LowLimit", name),
                        "hh": format!("{}:HighHighLimit", name),
                        "ll": format!("{}:LowLowLimit", name)
                    },
                    "steady_state": format!("{}:SteadyState", name),
                    "bias": format!("{}:Bias", name),
                    "status": format!("{}:Status", name)
                }
            })
        };

        let mk_mv = |name: &str, desc: &str, weight_r: f64, lp_cost: f64| {
            json!({
                "name": name,
                "description": desc,
                "units": "norm",
                "weight_r": weight_r,
                "max_move": 0.05,
                "max_move_down": 0.05,
                "max_ss_move": 0.50,
                "lp_cost": lp_cost,
                "optimization_mode": { "type": "MinCost" },
                "limits": {
                    "low_low": -0.60,
                    "low": -0.50,
                    "high": 0.50,
                    "high_high": 0.60
                },
                "node_ids": {
                    "pv": format!("{}:PV", name),
                    "sp": format!("{}:SP", name),
                    "sp_target": format!("{}:SP_Target", name),
                    "op": format!("{}:OP", name),
                    "mode": format!("{}:Mode", name),
                    "why_off": format!("{}:WhyOff", name),
                    "future_plan": format!("{}:FuturePlan", name),
                    "limits": {
                        "high": format!("{}:HighLimit", name),
                        "low": format!("{}:LowLimit", name),
                        "hh": format!("{}:HighHighLimit", name),
                        "ll": format!("{}:LowLowLimit", name)
                    },
                    "weight": format!("{}:Weight", name),
                    "max_up": format!("{}:MaxUp", name),
                    "max_dn": format!("{}:MaxDn", name),
                    "steady_state": format!("{}:SteadyState", name),
                    "last_move": format!("{}:LastMove", name),
                    "target": format!("{}:Target", name)
                }
            })
        };

        // Classic Prett & Morari (1987) benchmark specs:
        // - TOP_EP_CV & SIDE_EP_CV held inside [-0.5, +0.5] (Rank 10)
        // - BTM_REFLUX_TEMP_CV held >= -0.5 (Rank 5 hard lower bound, Rank 10 upper bound +0.5)
        // - Intermediate tray temperatures monitored as wide-zone / indication CVs (Rank 50)
        // Note: benchmark deadtimes (27 min, 14 min) are ALREADY baked into `step_coefficients`,
        // so `analyzer_delay_min` is 0.0 (avoiding double-counting deadtime in the bias observer).
        let cvs = vec![
            mk_cv("TOP_EP_CV", "Top Product End Point (Primary Spec)", 10, 10, 0.15, 0.25, -1.0, -0.5, 0.5, 1.0, 0.0),
            mk_cv("SIDE_EP_CV", "Side Product End Point (Primary Spec)", 10, 10, 0.15, 0.25, -1.0, -0.5, 0.5, 1.0, 0.0),
            mk_cv("TOP_TEMP_CV", "Top Tray Temperature (Secondary)", 50, 50, 1.0, 1.5, -5.0, -3.5, 3.5, 5.0, 0.0),
            mk_cv("UPP_REFLUX_TEMP_CV", "Upper Reflux Temperature (Secondary)", 50, 50, 1.0, 1.5, -6.0, -4.5, 4.5, 6.0, 0.0),
            mk_cv("SIDE_TEMP_CV", "Side Draw Temperature (Secondary)", 50, 50, 1.0, 1.5, -5.0, -3.5, 3.5, 5.0, 0.0),
            mk_cv("INT_REFLUX_TEMP_CV", "Intermediate Reflux Temperature (Secondary)", 50, 50, 1.0, 1.5, -6.0, -4.5, 4.5, 6.0, 0.0),
            mk_cv("BTM_REFLUX_TEMP_CV", "Bottoms Reflux Temperature (Hard Lower Bound)", 10, 5, 0.15, 0.20, -1.0, -0.5, 0.5, 1.0, 0.0),
        ];

        // Classic economic objective: minimize BTM_REFLUX_SP (+10.0) to maximize steam generation
        let mvs = vec![
            mk_mv("TOP_DRAW_SP", "Top Product Draw SP", 1.5, 0.0),
            mk_mv("SIDE_DRAW_SP", "Side Product Draw SP", 1.5, 0.0),
            mk_mv("BTM_REFLUX_SP", "Bottoms Reflux Duty SP (Minimize)", 2.0, 10.0),
        ];

        let dvs = vec![
            json!({
                "name": "INT_REFLUX_DV",
                "description": "Intermediate Reflux Duty Disturbance",
                "units": "norm",
                "limits": { "low": -0.5, "high": 0.5 },
                "node_ids": {
                    "pv": "INT_REFLUX_DV:PV",
                    "limits": {
                        "high": "INT_REFLUX_DV:HighLimit",
                        "low": "INT_REFLUX_DV:LowLimit"
                    }
                }
            }),
            json!({
                "name": "UPP_REFLUX_DV",
                "description": "Upper Reflux Duty Disturbance",
                "units": "norm",
                "limits": { "low": -0.5, "high": 0.5 },
                "node_ids": {
                    "pv": "UPP_REFLUX_DV:PV",
                    "limits": {
                        "high": "UPP_REFLUX_DV:HighLimit",
                        "low": "UPP_REFLUX_DV:LowLimit"
                    }
                }
            }),
        ];

        json!({
            "metadata": {
                "name": "VP_HeavyOilFractionator",
                "description": "Prett & Morari (1987) Heavy Oil Fractionator Benchmark (Long Deadtimes, High RGA Coupling & Parametric Gain Uncertainty)",
                "version": "2.0.0",
                "model_type": "step_response"
            },
            "tuning": {
                "prediction_horizon": HOF_HORIZON_MIN,
                "control_horizon": HOF_CONTROL_HORIZON,
                "sample_time": 60.0,
                "solver_tolerance": 1e-6,
                "max_iterations": 200,
                "move_blocking": true,
                "robustness": 0.0,
                "watchdog": {
                    "heartbeat_sec": 5.0,
                    "max_missed_cycles": 3,
                    "max_solver_failures": 3,
                    "min_good_cvs": 1,
                    "min_good_mvs": 1
                }
            },
            "variables": {
                "cvs": cvs,
                "mvs": mvs,
                "dvs": dvs
            },
            "system_nodes": {
                "operating_mode": "VP_HeavyOilFractionator:OperatingMode",
                "heartbeat": "VP_HeavyOilFractionator:Heartbeat",
                "solver_status": "VP_HeavyOilFractionator:SolverStatus",
                "execution_time_ms": "VP_HeavyOilFractionator:ExecutionTimeMs",
                "next_run": "VP_HeavyOilFractionator:NextRun",
                "control_horizon": "VP_HeavyOilFractionator:ControlHorizon",
                "prediction_horizon": "VP_HeavyOilFractionator:PredictionHorizon",
                "sample_time": "VP_HeavyOilFractionator:SampleTime",
                "objective_function": "VP_HeavyOilFractionator:ObjectiveFunction",
                "save_configuration": "VP_HeavyOilFractionator:SaveConfiguration",
                "configuration_status": "VP_HeavyOilFractionator:ConfigurationStatus",
                "robustness": "VP_HeavyOilFractionator:Robustness",
                "controller_status": "VP_HeavyOilFractionator:ControllerStatus",
                "why_off": "VP_HeavyOilFractionator:WhyOff",
                "last_run_time": "VP_HeavyOilFractionator:LastRunTime",
                "feasible": "VP_HeavyOilFractionator:Feasible",
                "active_constraints": "VP_HeavyOilFractionator:ActiveConstraints"
            },
            "physics": {
                "step_coefficients": step_coeffs,
                "dv_coefficients": dv_coeffs
            }
        })
    }

    /// Generate the matching pure-RCAS OPC UA YAML for `VP_HeavyOilFractionator`
    /// (including live mismatch uncertainty tags `Eps1`, `Eps2`, `Eps3` and `DisturbanceEnable`).
    pub fn build_opcua_yaml() -> String {
        let mut lines: Vec<String> = Vec::new();
        lines.push("# Auto-generated AuTHRity Pure-RCAS OPC UA Node Map for VP_HeavyOilFractionator".to_string());
        lines.push("nodes:".to_string());

        let push_obj = |out: &mut Vec<String>, id: &str, name: &str, desc: &str| {
            out.push(format!("  - nodeId: \"{}\"", id));
            out.push("    nodeClass: Object".to_string());
            out.push(format!("    browseName: \"{}\"", name));
            out.push(format!("    displayName: \"{}\"", name));
            out.push(format!("    description: \"{}\"", desc));
            out.push(String::new());
        };
        let push_var = |out: &mut Vec<String>,
                        id: &str,
                        _parent: &str,
                        name: &str,
                        dtype: &str,
                        val: &str| {
            out.push(format!("  - nodeId: \"{}\"", id));
            out.push("    nodeClass: Variable".to_string());
            out.push(format!("    browseName: \"{}\"", name));
            out.push(format!("    displayName: \"{}\"", name));
            out.push(format!("    dataType: {}", dtype));
            out.push(format!("    initialValue: {}", val));
            out.push(String::new());
        };

        let sys_obj = "VP_HeavyOilFractionator:ControlNodes";
        push_obj(
            &mut lines,
            sys_obj,
            "VP_HeavyOilFractionator System",
            "Heavy Oil Fractionator Controller System, Diagnostics & Uncertainty Dials",
        );
        push_var(&mut lines, "VP_HeavyOilFractionator:OperatingMode", sys_obj, "OperatingMode", "Int32", "0");
        push_var(&mut lines, "VP_HeavyOilFractionator:Heartbeat", sys_obj, "Heartbeat", "Int32", "0");
        push_var(&mut lines, "VP_HeavyOilFractionator:SolverStatus", sys_obj, "SolverStatus", "Int32", "0");
        push_var(&mut lines, "VP_HeavyOilFractionator:ExecutionTimeMs", sys_obj, "ExecutionTimeMs", "Double", "0.0");
        push_var(&mut lines, "VP_HeavyOilFractionator:NextRun", sys_obj, "NextRun", "Double", "60.0");
        push_var(&mut lines, "VP_HeavyOilFractionator:PredictionHorizon", sys_obj, "PredictionHorizon", "Int32", &HOF_HORIZON_MIN.to_string());
        push_var(&mut lines, "VP_HeavyOilFractionator:ControlHorizon", sys_obj, "ControlHorizon", "Int32", &HOF_CONTROL_HORIZON.to_string());
        push_var(&mut lines, "VP_HeavyOilFractionator:SampleTime", sys_obj, "SampleTime", "Double", "60.0");
        push_var(&mut lines, "VP_HeavyOilFractionator:ObjectiveFunction", sys_obj, "ObjectiveFunction", "Double", "0.0");
        push_var(&mut lines, "VP_HeavyOilFractionator:SaveConfiguration", sys_obj, "SaveConfiguration", "Boolean", "false");
        push_var(&mut lines, "VP_HeavyOilFractionator:ConfigurationStatus", sys_obj, "ConfigurationStatus", "String", "\"Ready\"");
        push_var(&mut lines, "VP_HeavyOilFractionator:Robustness", sys_obj, "Robustness", "Double", "0.0");
        push_var(&mut lines, "VP_HeavyOilFractionator:ControllerStatus", sys_obj, "ControllerStatus", "String", "\"Off\"");
        push_var(&mut lines, "VP_HeavyOilFractionator:WhyOff", sys_obj, "WhyOff", "String", "\"OK\"");
        push_var(&mut lines, "VP_HeavyOilFractionator:LastRunTime", sys_obj, "LastRunTime", "String", "\"\"");
        push_var(&mut lines, "VP_HeavyOilFractionator:Feasible", sys_obj, "Feasible", "Boolean", "true");
        push_var(&mut lines, "VP_HeavyOilFractionator:ActiveConstraints", sys_obj, "ActiveConstraints", "Int32", "0");
        push_var(&mut lines, "VP_HeavyOilFractionator:ActiveInterlocks", sys_obj, "ActiveInterlocks", "Int32", "0");
        push_var(&mut lines, "VP_HeavyOilFractionator:InterlockStatus", sys_obj, "InterlockStatus", "String", "\"[]\"");
        push_var(&mut lines, "VP_HeavyOilFractionator:ResetInterlocks", sys_obj, "ResetInterlocks", "Boolean", "false");
        push_var(&mut lines, "VP_HeavyOilFractionator:IdentifyStatus", sys_obj, "IdentifyStatus", "String", "\"{\\\"active\\\":false}\"");
        push_var(&mut lines, "VP_HeavyOilFractionator:IdentifyConfig", sys_obj, "IdentifyConfig", "String", "\"{}\"");
        push_var(&mut lines, "VP_HeavyOilFractionator:CalcStatus", sys_obj, "CalcStatus", "String", "\"[]\"");
        push_var(&mut lines, "VP_HeavyOilFractionator:CalcConfig", sys_obj, "CalcConfig", "String", "\"[]\"");
        // Live benchmark mismatch uncertainty dials (eps1, eps2, eps3 in [-1, +1]) & disturbance toggle
        push_var(&mut lines, "VP_HeavyOilFractionator:Eps1", sys_obj, "Eps1", "Double", "0.0");
        push_var(&mut lines, "VP_HeavyOilFractionator:Eps2", sys_obj, "Eps2", "Double", "0.0");
        push_var(&mut lines, "VP_HeavyOilFractionator:Eps3", sys_obj, "Eps3", "Double", "0.0");
        push_var(&mut lines, "VP_HeavyOilFractionator:DisturbanceEnable", sys_obj, "DisturbanceEnable", "Boolean", "false");

        let zero_p = format!("[{}]", vec!["0.0"; HOF_HORIZON_MIN].join(", "));
        // (tag, desc, ll, low, high, hh, rk_hi, rk_lo, ece, dyn_ece, kf)
        let cv_specs: [(&str, &str, f64, f64, f64, f64, i32, i32, f64, f64, f64); HOF_NUM_CV] = [
            ("TOP_EP_CV", "Top Product End Point", -1.0, -0.5, 0.5, 1.0, 20, 20, 0.1, 0.15, 0.5),
            ("SIDE_EP_CV", "Side Product End Point", -1.0, -0.5, 0.5, 1.0, 20, 20, 0.1, 0.15, 0.5),
            ("TOP_TEMP_CV", "Top Tray Temperature", -5.0, -3.5, 3.5, 5.0, 9999, 9999, 1e6, 1e6, 0.7),
            ("UPP_REFLUX_TEMP_CV", "Upper Reflux Temperature", -6.0, -4.5, 4.5, 6.0, 9999, 9999, 1e6, 1e6, 0.7),
            ("SIDE_TEMP_CV", "Side Draw Temperature", -5.0, -3.5, 3.5, 5.0, 9999, 9999, 1e6, 1e6, 0.7),
            ("INT_REFLUX_TEMP_CV", "Intermediate Reflux Temperature", -6.0, -4.5, 4.5, 6.0, 9999, 9999, 1e6, 1e6, 0.7),
            ("BTM_REFLUX_TEMP_CV", "Bottoms Reflux Temperature", -1.0, -0.5, 0.5, 1.0, 10, 10, 0.1, 0.15, 0.6),
        ];

        for (tag, desc, ll, low, high, hh, rk_hi, rk_lo, ece, dyn_ece, kf) in cv_specs {
            push_obj(&mut lines, tag, tag, desc);
            push_var(&mut lines, &format!("{}:PV", tag), tag, "PV", "Double", "0.0");
            push_var(&mut lines, &format!("{}:Prediction", tag), tag, "Prediction", "DoubleArray", &zero_p);
            push_var(&mut lines, &format!("{}:SteadyState", tag), tag, "SteadyState", "Double", "0.0");
            push_var(&mut lines, &format!("{}:Bias", tag), tag, "Bias", "Double", "0.0");
            push_var(&mut lines, &format!("{}:Status", tag), tag, "Status", "String", "\"Normal\"");
            push_var(&mut lines, &format!("{}:LowLowLimit", tag), tag, "LowLowLimit", "Double", &format!("{:.2}", ll));
            push_var(&mut lines, &format!("{}:LowLimit", tag), tag, "LowLimit", "Double", &format!("{:.2}", low));
            push_var(&mut lines, &format!("{}:HighLimit", tag), tag, "HighLimit", "Double", &format!("{:.2}", high));
            push_var(&mut lines, &format!("{}:HighHighLimit", tag), tag, "HighHighLimit", "Double", &format!("{:.2}", hh));
            push_var(&mut lines, &format!("{}:RankHigh", tag), tag, "RankHigh", "Int32", &rk_hi.to_string());
            push_var(&mut lines, &format!("{}:RankLow", tag), tag, "RankLow", "Int32", &rk_lo.to_string());
            push_var(&mut lines, &format!("{}:EceHigh", tag), tag, "EceHigh", "Double", &format!("{:.3}", ece));
            push_var(&mut lines, &format!("{}:EceLow", tag), tag, "EceLow", "Double", &format!("{:.3}", ece));
            push_var(&mut lines, &format!("{}:DynEceHigh", tag), tag, "DynEceHigh", "Double", &format!("{:.3}", dyn_ece));
            push_var(&mut lines, &format!("{}:DynEceLow", tag), tag, "DynEceLow", "Double", &format!("{:.3}", dyn_ece));
            push_var(&mut lines, &format!("{}:BiasFilter", tag), tag, "BiasFilter", "Double", &format!("{:.2}", kf));
        }

        let mv_specs: [(&str, &str, f64, f64); HOF_NUM_MV] = [
            ("TOP_DRAW_SP", "Top Product Draw SP", 1.5, 0.0),
            ("SIDE_DRAW_SP", "Side Product Draw SP", 1.5, 0.0),
            ("BTM_REFLUX_SP", "Bottoms Reflux Duty SP", 2.0, 10.0),
        ];

        for (tag, desc, r_wt, lp_cost) in mv_specs {
            push_obj(&mut lines, tag, tag, desc);
            push_var(&mut lines, &format!("{}:PV", tag), tag, "PV", "Double", "0.0");
            push_var(&mut lines, &format!("{}:SP", tag), tag, "SP", "Double", "0.0");
            push_var(&mut lines, &format!("{}:SP_Target", tag), tag, "SP_Target", "Double", "0.0");
            push_var(&mut lines, &format!("{}:OP", tag), tag, "OP", "Double", "50.0");
            push_var(&mut lines, &format!("{}:Mode", tag), tag, "Mode", "Int32", "3");
            push_var(&mut lines, &format!("{}:Enabled", tag), tag, "Enabled", "Boolean", "true");
            push_var(&mut lines, &format!("{}:WhyOff", tag), tag, "WhyOff", "String", "\"OK\"");
            push_var(&mut lines, &format!("{}:FuturePlan", tag), tag, "FuturePlan", "DoubleArray", &zero_p);
            push_var(&mut lines, &format!("{}:SteadyState", tag), tag, "SteadyState", "Double", "0.0");
            push_var(&mut lines, &format!("{}:LastMove", tag), tag, "LastMove", "Double", "0.0");
            push_var(&mut lines, &format!("{}:Target", tag), tag, "Target", "Double", "0.0");
            push_var(&mut lines, &format!("{}:Weight", tag), tag, "Weight", "Double", &format!("{:.3}", r_wt));
            push_var(&mut lines, &format!("{}:LpCost", tag), tag, "LpCost", "Double", &format!("{:.3}", lp_cost));
            push_var(&mut lines, &format!("{}:MaxUp", tag), tag, "MaxUp", "Double", "0.05");
            push_var(&mut lines, &format!("{}:MaxDn", tag), tag, "MaxDn", "Double", "0.05");
            push_var(&mut lines, &format!("{}:MaxSsMove", tag), tag, "MaxSsMove", "Double", "0.0");
            push_var(&mut lines, &format!("{}:MinMove", tag), tag, "MinMove", "Double", "0.0");
            push_var(&mut lines, &format!("{}:PvSpTol", tag), tag, "PvSpTol", "Double", "0.0");
            push_var(&mut lines, &format!("{}:LowLowLimit", tag), tag, "LowLowLimit", "Double", "-0.60");
            push_var(&mut lines, &format!("{}:LowLimit", tag), tag, "LowLimit", "Double", "-0.50");
            push_var(&mut lines, &format!("{}:HighLimit", tag), tag, "HighLimit", "Double", "0.50");
            push_var(&mut lines, &format!("{}:HighHighLimit", tag), tag, "HighHighLimit", "Double", "0.60");
        }

        let dv_specs: [(&str, &str); HOF_NUM_DV] = [
            ("INT_REFLUX_DV", "Intermediate Reflux Duty Disturbance"),
            ("UPP_REFLUX_DV", "Upper Reflux Duty Disturbance"),
        ];
        for (tag, desc) in dv_specs {
            push_obj(&mut lines, tag, tag, desc);
            push_var(&mut lines, &format!("{}:PV", tag), tag, "PV", "Double", "0.0");
            push_var(&mut lines, &format!("{}:LowLimit", tag), tag, "LowLimit", "Double", "-0.50");
            push_var(&mut lines, &format!("{}:HighLimit", tag), tag, "HighLimit", "Double", "0.50");
        }

        lines.join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hof_step_response_matches_prett_morari_deadtimes_and_gains() {
        let mut p = HeavyOilFractionatorPlant::new(0.0, 1);
        let inp = FractionatorInputs {
            mvs: [0.5, 0.0, 0.0],
            dvs: [0.0, 0.0],
            eps: [0.0; HOF_NUM_IN],
        };

        // At t = 25 min (< 27 min deadtime on TOP_EP_CV), TOP_EP_CV must still be 0.0 while TOP_TEMP_CV already moved
        let y25 = p.step_seconds(inp, 25.0 * 60.0);
        assert!(
            y25.cvs[0].abs() < 1e-6,
            "TOP_EP_CV must remain zero before 27m deadtime, got {}",
            y25.cvs[0]
        );
        assert!(
            y25.cvs[2] > 1.5,
            "TOP_TEMP_CV (theta=2m, tau=9m) should already respond by t=25m, got {}",
            y25.cvs[2]
        );

        // At t = 400 min (full steady state), y1 = 4.05 * 0.5 = 2.025, y2 = 5.39 * 0.5 = 2.695, y7 = 4.38 * 0.5 = 2.19
        let y_ss = p.step_seconds(inp, 375.0 * 60.0);
        assert!((y_ss.cvs[0] - 4.05 * 0.5).abs() < 0.02, "y1_ss={}", y_ss.cvs[0]);
        assert!((y_ss.cvs[1] - 5.39 * 0.5).abs() < 0.02, "y2_ss={}", y_ss.cvs[1]);
        assert!((y_ss.cvs[6] - 4.38 * 0.5).abs() < 0.02, "y7_ss={}", y_ss.cvs[6]);
    }

    #[test]
    fn hof_parametric_uncertainty_dials_perturb_gains_per_benchmark() {
        let mut p = HeavyOilFractionatorPlant::new(0.0, 1);
        // Classic Case 3 worst-case gain perturbation: eps1 = +1.0 -> K11 = 4.05 + 2.11 = 6.16
        let inp = FractionatorInputs {
            mvs: [0.5, 0.0, 0.0],
            dvs: [0.0, 0.0],
            eps: [1.0, 0.0, 0.0, 0.0, 0.0],
        };
        let y_ss = p.step_seconds(inp, 450.0 * 60.0);
        assert!(
            (y_ss.cvs[0] - (4.05 + 2.11) * 0.5).abs() < 0.02,
            "Expected perturbed y1_ss={}, got {}",
            (4.05 + 2.11) * 0.5,
            y_ss.cvs[0]
        );
    }
}
