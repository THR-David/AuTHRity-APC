// src/simulator.rs
//
// In-process Closed-Loop DMC Simulator running the REAL `authrity_apc_engine::dmc::DmcController`
// (Two-Stage Lexicographic Ranked LP/QP + Dynamic QP) against a configurable MIMO plant
// with optional gain mismatch, extra dead time, measurement noise, sinusoidal/step disturbances,
// setpoint steps, and per-MV RCAS availability toggles.

use crate::model::StudioModel;
use authrity_apc_engine::dmc::DmcController;
use clarabel::solver::SolverStatus;
use std::time::Instant;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisturbanceKind {
    None,
    Step,
    Sinusoid,
    Ramp,
}

impl DisturbanceKind {
    pub fn label(&self) -> &'static str {
        match self {
            DisturbanceKind::None => "None",
            DisturbanceKind::Step => "Step",
            DisturbanceKind::Sinusoid => "Sinusoid",
            DisturbanceKind::Ramp => "Ramp",
        }
    }
}

#[derive(Debug, Clone)]
pub struct SimConfig {
    pub num_scans: usize,
    pub gain_mismatch_factor: f64, // 1.0 = exact match, 2.0 = plant 2x stronger than model
    pub extra_dead_steps: usize,   // Additional unmodeled plant deadtime (in scans)
    pub noise_std: f64,            // CV measurement noise amplitude
    pub setpoint_step_cv: usize,
    pub setpoint_step_delta: f64,
    pub setpoint_step_scan: usize,
    pub disturbance_kind: DisturbanceKind,
    pub disturbance_cv: usize,
    pub disturbance_amp: f64,
    pub disturbance_period_scans: usize,
    pub disturbance_start_scan: usize,
    pub mv_in_rcas: Vec<bool>,
}

impl Default for SimConfig {
    fn default() -> Self {
        Self {
            num_scans: 120,
            gain_mismatch_factor: 1.0,
            extra_dead_steps: 0,
            noise_std: 0.0,
            setpoint_step_cv: 0,
            setpoint_step_delta: 2.0,
            setpoint_step_scan: 10,
            disturbance_kind: DisturbanceKind::Sinusoid,
            disturbance_cv: 0,
            disturbance_amp: 1.5,
            disturbance_period_scans: 80,
            disturbance_start_scan: 30,
            mv_in_rcas: Vec::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct SimResult {
    pub time_min: Vec<f64>,
    pub cv_pvs: Vec<Vec<f64>>,        // [cv][scan]
    pub cv_targets: Vec<Vec<f64>>,    // [cv][scan]
    pub cv_ss_targets: Vec<Vec<f64>>, // [cv][scan] (Stage 1 LP targets)
    pub mv_vals: Vec<Vec<f64>>,       // [mv][scan]
    pub mv_ss_targets: Vec<Vec<f64>>, // [mv][scan] (Stage 1 LP targets)
    pub mv_deltas: Vec<Vec<f64>>,     // [mv][scan]
    pub avg_solve_ms: f64,
    pub solver_failures: usize,
    pub bang_bang_flips: usize,
    pub total_iae: f64,
}

/// Run an in-process closed-loop simulation using the exact `DmcController` from `apc_engine`.
pub fn run_closed_loop_sim(model: &StudioModel, cfg: &SimConfig) -> SimResult {
    let n_cv = model.cvs.len();
    let n_mv = model.mvs.len();
    let n_dv = model.dvs.len();
    let p = model.prediction_horizon.max(2);
    let scans = cfg.num_scans.clamp(10, 2000);

    let unified = model.to_unified_model();
    let mv_curves = model.active_mv_curves();
    let dv_curves = model.active_dv_curves();

    let mut controller = DmcController::new_from_coefficients(mv_curves.clone(), dv_curves, &unified);

    // Initial nominal operating point: CVs at target (or midpoint of zone), MVs at midpoint of [low, high]
    let y0: Vec<f64> = model
        .cvs
        .iter()
        .map(|cv| cv.target.clamp(cv.low, cv.high))
        .collect();
    let mut current_mvs: Vec<f64> = model
        .mvs
        .iter()
        .map(|mv| 0.5 * (mv.low + mv.high))
        .collect();
    let current_dvs: Vec<f64> = model
        .dvs
        .iter()
        .map(|dv| 0.5 * (dv.low + dv.high))
        .collect();

    let mv_min: Vec<f64> = model.mvs.iter().map(|m| m.low).collect();
    let mv_max: Vec<f64> = model.mvs.iter().map(|m| m.high).collect();
    let mv_targets: Vec<f64> = model
        .mvs
        .iter()
        .enumerate()
        .map(|(i, m)| m.target.unwrap_or(current_mvs[i]))
        .collect();
    let mv_weights: Vec<f64> = model.mvs.iter().map(|m| m.weight_r).collect();
    let mv_max_moves: Vec<f64> = model.mvs.iter().map(|m| m.max_move).collect();

    let cv_min: Vec<f64> = model.cvs.iter().map(|c| c.low).collect();
    let cv_max: Vec<f64> = model.cvs.iter().map(|c| c.high).collect();
    let cv_weights: Vec<f64> = model.cvs.iter().map(|c| c.weight).collect();
    let cv_alphas: Vec<f64> = model.cvs.iter().map(|c| c.alpha).collect();

    let mv_available: Vec<bool> = (0..n_mv)
        .map(|j| cfg.mv_in_rcas.get(j).copied().unwrap_or(true))
        .collect();

    // Plant step-response convolution history (with optional gain mismatch & extra dead steps)
    let mut du_history: Vec<Vec<f64>> = Vec::with_capacity(scans);
    let mut current_pvs = y0.clone();

    let mut time_min = Vec::with_capacity(scans);
    let mut cv_pvs = vec![Vec::with_capacity(scans); n_cv];
    let mut cv_targets_rec = vec![Vec::with_capacity(scans); n_cv];
    let mut cv_ss_targets = vec![Vec::with_capacity(scans); n_cv];
    let mut mv_vals = vec![Vec::with_capacity(scans); n_mv];
    let mut mv_ss_targets = vec![Vec::with_capacity(scans); n_mv];
    let mut mv_deltas = vec![Vec::with_capacity(scans); n_mv];

    let mut prev_du = vec![0.0; n_mv];
    let mut bang_bang_flips = 0usize;
    let mut solver_failures = 0usize;
    let mut total_solve_ms = 0.0f64;
    let mut total_iae = 0.0f64;
    let mut rng_state: u64 = 0x9E3779B97F4A7C15;

    for k in 0..scans {
        let mut targets = y0.clone();
        if k >= cfg.setpoint_step_scan && cfg.setpoint_step_cv < n_cv {
            targets[cfg.setpoint_step_cv] =
                (targets[cfg.setpoint_step_cv] + cfg.setpoint_step_delta)
                    .clamp(cv_min[cfg.setpoint_step_cv], cv_max[cfg.setpoint_step_cv]);
        }

        let t0 = Instant::now();
        let res = controller.next_move_with_availability(
            &current_pvs,
            &targets,
            &current_mvs,
            &current_dvs,
            &mv_targets,
            &mv_min,
            &mv_max,
            &cv_min,
            &cv_max,
            &cv_weights,
            &cv_alphas,
            &mv_weights,
            &mv_available,
            true,
        );
        total_solve_ms += t0.elapsed().as_secs_f64() * 1000.0;

        if !matches!(res.status, SolverStatus::Solved | SolverStatus::AlmostSolved) {
            solver_failures += 1;
        }

        time_min.push((k as f64 * model.sample_time) / 60.0);
        for i in 0..n_cv {
            cv_pvs[i].push(current_pvs[i]);
            cv_targets_rec[i].push(targets[i]);
            cv_ss_targets[i].push(res.cv_ss_targets.get(i).copied().unwrap_or(targets[i]));
            total_iae += (current_pvs[i] - targets[i]).abs();
        }
        for j in 0..n_mv {
            let du = if mv_available[j] { res.next_move[j] } else { 0.0 };
            if k > 10
                && mv_max_moves[j] > 1e-6
                && prev_du[j] * du < 0.0
                && du.abs() > 0.9 * mv_max_moves[j]
                && prev_du[j].abs() > 0.9 * mv_max_moves[j]
            {
                bang_bang_flips += 1;
            }
            prev_du[j] = du;
            mv_vals[j].push(current_mvs[j]);
            mv_ss_targets[j].push(res.mv_ss_targets.get(j).copied().unwrap_or(current_mvs[j]));
            mv_deltas[j].push(du);
        }

        // Apply executed MV move to plant (honoring per-MV deadband `min_move`)
        let applied_du: Vec<f64> = (0..n_mv)
            .map(|j| {
                if !mv_available[j] {
                    0.0
                } else {
                    let raw = res.next_move[j];
                    let db = model.mvs[j].min_move.max(0.0);
                    if db > 0.0 && raw.abs() < db { 0.0 } else { raw }
                }
            })
            .collect();
        for j in 0..n_mv {
            current_mvs[j] += applied_du[j];
        }
        du_history.push(applied_du);

        // Compute next plant CV state via exact step-response convolution (+ ramp tail + mismatch + disturbance + noise)
        let n_hist = du_history.len();
        for i in 0..n_cv {
            let is_int = model.cvs[i].is_integrating;
            let mut y_next = y0[i];
            for (h_idx, past_du) in du_history.iter().enumerate() {
                let age = n_hist - h_idx; // 1 for the move just made
                if age > cfg.extra_dead_steps {
                    let eff_age = age - cfg.extra_dead_steps;
                    for j in 0..n_mv {
                        let c = &mv_curves[i][j];
                        let base_coeff = if eff_age <= p {
                            c[eff_age - 1]
                        } else if is_int && p >= 2 {
                            // Integrating plant keeps ramping linearly along tail slope beyond horizon P!
                            let slope = c[p - 1] - c[p - 2];
                            c[p - 1] + ((eff_age - p) as f64) * slope
                        } else {
                            c[p - 1]
                        };
                        y_next += base_coeff * cfg.gain_mismatch_factor * past_du[j];
                    }
                }
            }

            // Inject optional unmeasured disturbance
            if i == cfg.disturbance_cv && k >= cfg.disturbance_start_scan {
                let elapsed = (k - cfg.disturbance_start_scan) as f64;
                let dist = match cfg.disturbance_kind {
                    DisturbanceKind::None => 0.0,
                    DisturbanceKind::Step => cfg.disturbance_amp,
                    DisturbanceKind::Sinusoid => {
                        let period = cfg.disturbance_period_scans.max(4) as f64;
                        cfg.disturbance_amp * (2.0 * std::f64::consts::PI * elapsed / period).sin()
                    }
                    DisturbanceKind::Ramp => cfg.disturbance_amp * (elapsed / 30.0),
                };
                y_next += dist;
            }

            // Optional measurement noise
            if cfg.noise_std > 0.0 {
                rng_state = rng_state.wrapping_mul(6364136223846793005).wrapping_add(1);
                let u = ((rng_state >> 33) as f64) / (u32::MAX as f64) - 0.5;
                y_next += 2.0 * cfg.noise_std * u;
            }

            // Intermittent analyzer: only refresh measured PV every 5 scans, holding last sample in between
            if !model.cvs[i].is_intermittent || (k + 1) % 5 == 0 {
                current_pvs[i] = y_next;
            }
        }
    }

    let _ = n_dv;

    SimResult {
        time_min,
        cv_pvs,
        cv_targets: cv_targets_rec,
        cv_ss_targets,
        mv_vals,
        mv_ss_targets,
        mv_deltas,
        avg_solve_ms: total_solve_ms / (scans as f64),
        solver_failures,
        bang_bang_flips,
        total_iae,
    }
}
