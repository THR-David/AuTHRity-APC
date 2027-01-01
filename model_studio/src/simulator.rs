// src/simulator.rs
//
// In-process Closed-Loop DMC Simulator running the REAL `authrity_apc_engine::dmc::DmcController`
// (Two-Stage Lexicographic Ranked LP/QP + Dynamic QP) against a configurable MIMO plant
// with optional gain mismatch, extra dead time, measurement noise, sinusoidal/step disturbances,
// setpoint steps, and per-MV RCAS availability toggles.

use crate::model::StudioModel;
use crate::project::StudioController;
use authrity_apc_engine::calcs::{CalcContext, CalcEngine, CalcRuleStatus};
use authrity_apc_engine::config::{CalcPhase, CalcTargetKind, InterlockField, MvWindupStatus};
use authrity_apc_engine::dmc::{DmcController, DmcResult};
use authrity_apc_engine::interlocks::{InterlockEngine, InterlockOutcome, InterlockSnapshot};
use authrity_apc_engine::steady_state::{ECE_DISABLED, RANK_DISABLED};
use clarabel::solver::SolverStatus;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::time::Instant;

#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisturbanceKind {
    None,
    Step,
    Sinusoid,
    Ramp,
}

#[allow(dead_code)]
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

#[allow(dead_code)]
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
    pub dv_step_idx: usize,
    pub dv_step_delta: f64,
    pub dv_step_scan: usize,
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
            dv_step_idx: 0,
            dv_step_delta: 0.0,
            dv_step_scan: 20,
            mv_in_rcas: Vec::new(),
        }
    }
}

#[allow(dead_code)]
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
#[allow(dead_code)]
pub fn run_closed_loop_sim(model: &StudioModel, cfg: &SimConfig) -> SimResult {
    let n_cv = model.cvs.len();
    let n_mv = model.mvs.len();
    let n_dv = model.dvs.len();
    let p = model.prediction_horizon.max(2);
    let scans = cfg.num_scans.clamp(10, 2000);

    let unified = model.to_unified_model();
    let mv_curves = model.active_mv_curves();
    let dv_curves = model.active_dv_curves();

    let mut controller = DmcController::new_from_coefficients(mv_curves.clone(), dv_curves.clone(), &unified);

    // Initial nominal operating point: CVs at midpoint of [low, high], MVs at midpoint of [low, high]
    let y0: Vec<f64> = model
        .cvs
        .iter()
        .map(|cv| 0.5 * (cv.low + cv.high))
        .collect();
    let mut current_mvs: Vec<f64> = model
        .mvs
        .iter()
        .map(|mv| 0.5 * (mv.low + mv.high))
        .collect();
    let mut current_dvs: Vec<f64> = model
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

    let mv_available: Vec<bool> = (0..n_mv)
        .map(|j| cfg.mv_in_rcas.get(j).copied().unwrap_or(true))
        .collect();

    // Plant step-response convolution history (with optional gain mismatch & extra dead steps)
    let mut du_history: Vec<Vec<f64>> = Vec::with_capacity(scans);
    let mut ddv_history: Vec<Vec<f64>> = Vec::with_capacity(scans);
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
        let mut step_cv_min = cv_min.clone();
        let mut step_cv_max = cv_max.clone();
        let mut targets = y0.clone();
        if k >= cfg.setpoint_step_scan && cfg.setpoint_step_cv < n_cv {
            let lo = cv_min[cfg.setpoint_step_cv].min(cv_max[cfg.setpoint_step_cv]);
            let hi = cv_min[cfg.setpoint_step_cv].max(cv_max[cfg.setpoint_step_cv]);
            let sp = (targets[cfg.setpoint_step_cv] + cfg.setpoint_step_delta).clamp(lo, hi);
            targets[cfg.setpoint_step_cv] = sp;
            step_cv_min[cfg.setpoint_step_cv] = sp;
            step_cv_max[cfg.setpoint_step_cv] = sp;
        }

        // Measured DV step (feedforward enters both the controller and plant convolution)
        let mut step_ddv = vec![0.0; n_dv];
        if k == cfg.dv_step_scan && cfg.dv_step_idx < n_dv && cfg.dv_step_delta.abs() > 1e-12 {
            step_ddv[cfg.dv_step_idx] = cfg.dv_step_delta;
            current_dvs[cfg.dv_step_idx] += cfg.dv_step_delta;
        }
        ddv_history.push(step_ddv);

        let t0 = Instant::now();
        let res = controller.next_move_with_availability(
            &current_pvs,
            &current_mvs,
            &current_dvs,
            &mv_targets,
            &mv_min,
            &mv_max,
            &step_cv_min,
            &step_cv_max,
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
            // Add measured DV step-response convolution to the plant
            for (h_idx, past_ddv) in ddv_history.iter().enumerate() {
                let age = n_hist - h_idx;
                for d in 0..n_dv {
                    if past_ddv[d].abs() < 1e-12 {
                        continue;
                    }
                    let c = &dv_curves[i][d];
                    let base_coeff = if age <= p {
                        c[age - 1]
                    } else if is_int && p >= 2 {
                        let slope = c[p - 1] - c[p - 2];
                        c[p - 1] + ((age - p) as f64) * slope
                    } else {
                        c[p - 1]
                    };
                    y_next += base_coeff * cfg.gain_mismatch_factor * past_ddv[d];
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

// =========================================================================
// INTERACTIVE STEP-BY-STEP DYNAMIC SIMULATOR (`SimSession`)
// =========================================================================

/// Future prediction horizon & planned move snapshot at the current simulation scan.
#[derive(Debug, Clone)]
pub struct SimHorizonSnapshot {
    pub now_min: f64,
    pub horizon_time_min: Vec<f64>,   // [now, now + Ts/60, ..., now + P*Ts/60] (len = P + 1)
    pub control_horizon_end_min: f64, // now + M * Ts / 60
    pub mv_plan: Vec<Vec<f64>>,       // [mv][0..=P] cumulative planned MV trajectory
    pub mv_current_move: Vec<f64>,    // [mv] planned Δu[0] right now
    pub mv_ss_targets: Vec<f64>,      // [mv] Stage-1 LP steady-state target
    pub cv_open_loop: Vec<Vec<f64>>,  // [cv][0..=P] open-loop free response (raw EU)
    pub cv_closed_loop: Vec<Vec<f64>>,// [cv][0..=P] closed-loop predicted trajectory (raw EU)
    pub cv_ss_targets: Vec<f64>,      // [cv] Stage-1 LP steady-state target (raw EU)
    pub cv_prediction_now: Vec<f64>,  // [cv] model prediction at NOW (PV - bias)
    pub cv_bias: Vec<f64>,            // [cv] prediction error (PV - Pred)
    pub solve_ms: f64,
    pub status: SolverStatus,
}

/// Interactive step-by-step Dynamic DMC Simulator session (shares starting point with `ctrl.ss_op`).
pub struct SimSession {
    controller: Option<DmcController>,
    model_sig: u64,
    pub initialized: bool,
    pub scan_index: usize,
    pub solver_failures: usize,

    // Plant mismatch knobs (default exact model match: 1.0x, 0 deadtime, 0 noise)
    pub gain_mismatch_factor: f64,
    pub extra_dead_steps: usize,
    pub noise_std: f64,

    // Plant operating point & convolution memory
    y0: Vec<f64>,
    pub current_mvs: Vec<f64>,
    pub current_dvs: Vec<f64>,
    pub current_pvs: Vec<f64>,
    pub mv_windup: Vec<MvWindupStatus>,
    pub permissive_vals: Vec<f64>,
    pub pending_reset_interlocks: bool,
    interlock_engine: InterlockEngine,
    pub last_interlocks: InterlockOutcome,
    pub user_entry_vals: Vec<f64>,
    calc_engine: CalcEngine,
    calc_sig: u64,
    pub last_calc_statuses: Vec<CalcRuleStatus>,
    prev_dv_for_plant: Vec<f64>,
    du_history: Vec<Vec<f64>>,
    ddv_history: Vec<Vec<f64>>,
    rng_state: u64,

    // Recorded past closed-loop history (len = scan_index + 1, starting at t = 0)
    pub hist_time_min: Vec<f64>,
    pub hist_mv: Vec<Vec<f64>>,
    pub hist_dv: Vec<Vec<f64>>,
    pub hist_cv: Vec<Vec<f64>>,
    pub hist_du: Vec<Vec<f64>>,

    // Latest future horizon snapshot (at `scan_index`)
    pub horizon: Option<SimHorizonSnapshot>,
}

impl Default for SimSession {
    fn default() -> Self {
        Self {
            controller: None,
            model_sig: 0,
            initialized: false,
            scan_index: 0,
            solver_failures: 0,
            gain_mismatch_factor: 1.0,
            extra_dead_steps: 0,
            noise_std: 0.0,
            y0: Vec::new(),
            current_mvs: Vec::new(),
            current_dvs: Vec::new(),
            current_pvs: Vec::new(),
            mv_windup: Vec::new(),
            permissive_vals: Vec::new(),
            pending_reset_interlocks: false,
            interlock_engine: InterlockEngine::new(Vec::new()),
            last_interlocks: InterlockOutcome::default(),
            user_entry_vals: Vec::new(),
            calc_engine: CalcEngine::new(Vec::new()),
            calc_sig: 0,
            last_calc_statuses: Vec::new(),
            prev_dv_for_plant: Vec::new(),
            du_history: Vec::new(),
            ddv_history: Vec::new(),
            rng_state: 0x9E3779B97F4A7C15,
            hist_time_min: Vec::new(),
            hist_mv: Vec::new(),
            hist_dv: Vec::new(),
            hist_cv: Vec::new(),
            hist_du: Vec::new(),
            horizon: None,
        }
    }
}

fn hash_f64(h: &mut DefaultHasher, v: f64) {
    v.to_bits().hash(h);
}

fn compute_calcs_sig(rules: &[crate::model::CalcRule]) -> u64 {
    let mut h = DefaultHasher::new();
    for r in rules {
        r.seq.hash(&mut h);
        r.enabled.hash(&mut h);
        r.name.hash(&mut h);
        (r.phase as u8).hash(&mut h);
        (r.target_kind as u8).hash(&mut h);
        r.target_tag.hash(&mut h);
        r.expression.hash(&mut h);
    }
    h.finish()
}

fn compute_model_sig(model: &StudioModel, cv_on: &[bool]) -> u64 {
    let mut h = DefaultHasher::new();
    model.name.hash(&mut h);
    model.prediction_horizon.hash(&mut h);
    model.control_horizon.hash(&mut h);
    model.move_blocking.hash(&mut h);
    hash_f64(&mut h, model.sample_time);
    hash_f64(&mut h, model.solver_tolerance);
    model.max_iterations.hash(&mut h);
    model.cvs.len().hash(&mut h);
    model.mvs.len().hash(&mut h);
    model.dvs.len().hash(&mut h);
    cv_on.hash(&mut h);
    for cv in &model.cvs {
        cv.rank.hash(&mut h);
        cv.rank_low.hash(&mut h);
        hash_f64(&mut h, cv.ece_high);
        hash_f64(&mut h, cv.ece_low);
        hash_f64(&mut h, cv.dyn_ece_high);
        hash_f64(&mut h, cv.dyn_ece_low);
        hash_f64(&mut h, cv.bias_filter);
        (cv.disturbance_model as u8).hash(&mut h);
        hash_f64(&mut h, cv.disturbance_tau_min);
        hash_f64(&mut h, cv.analyzer_delay_min);
        hash_f64(&mut h, cv.prediction_start_min);
        cv.is_integrating.hash(&mut h);
        cv.is_intermittent.hash(&mut h);
        hash_f64(&mut h, cv.ramp_horizon_min);
        hash_f64(&mut h, cv.ramp_max_imbalance);
        hash_f64(&mut h, cv.ramp_rotation);
        hash_f64(&mut h, cv.low);
        hash_f64(&mut h, cv.high);
    }
    for mv in &model.mvs {
        hash_f64(&mut h, mv.weight_r);
        hash_f64(&mut h, mv.max_move);
        hash_f64(&mut h, mv.effective_max_move_down());
        hash_f64(&mut h, mv.max_ss_move);
        hash_f64(&mut h, mv.min_move);
        (mv.opt_type as u8).hash(&mut h);
        hash_f64(&mut h, mv.lp_cost);
        hash_f64(&mut h, mv.lp_quad_cost);
        hash_f64(&mut h, mv.target_weight);
        hash_f64(&mut h, mv.target.unwrap_or(f64::NAN));
        hash_f64(&mut h, mv.low);
        hash_f64(&mut h, mv.high);
    }
    // Lightweight curve fingerprint (endpoints & midpoints)
    for row in &model.step_coefficients {
        for c in row {
            c.len().hash(&mut h);
            if let Some(&v) = c.first() { hash_f64(&mut h, v); }
            if let Some(&v) = c.get(c.len() / 2) { hash_f64(&mut h, v); }
            if let Some(&v) = c.last() { hash_f64(&mut h, v); }
        }
    }
    h.finish()
}

fn build_controller_with_service(model: &StudioModel, cv_on: &[bool]) -> DmcController {
    let mut unified = model.to_unified_model();
    for (i, cv_cfg) in unified.variables.cvs.iter_mut().enumerate() {
        if !cv_on.get(i).copied().unwrap_or(true) {
            cv_cfg.rank = RANK_DISABLED;
            cv_cfg.rank_low = Some(RANK_DISABLED);
            cv_cfg.ece_high = Some(ECE_DISABLED);
            cv_cfg.ece_low = Some(ECE_DISABLED);
            cv_cfg.dyn_ece_high = Some(ECE_DISABLED);
            cv_cfg.dyn_ece_low = Some(ECE_DISABLED);
        }
    }
    let mv_curves = model.active_mv_curves();
    let dv_curves = model.active_dv_curves();
    DmcController::new_from_coefficients(mv_curves, dv_curves, &unified)
}

impl SimSession {
    pub fn reset_empty(&mut self) {
        self.controller = None;
        self.model_sig = 0;
        self.initialized = false;
        self.scan_index = 0;
        self.solver_failures = 0;
        self.horizon = None;
        self.hist_time_min.clear();
        self.hist_mv.clear();
        self.hist_dv.clear();
        self.hist_cv.clear();
        self.hist_du.clear();
    }

    /// Lightweight instant sync (< 0.05 ms): initializes table state from `ctrl.ss_op`
    /// WITHOUT building `DmcController` or running Clarabel (keeps switching to Simulation instant!).
    pub fn sync_table_only(&mut self, ctrl: &mut StudioController) {
        ctrl.ss_op.ensure_synced(&ctrl.master);
        let model = &ctrl.master;
        let n_cv = model.cvs.len();
        let n_mv = model.mvs.len();
        let n_dv = model.dvs.len();
        if n_cv == 0 || n_mv == 0 {
            self.reset_empty();
            return;
        }
        let dims_mismatch = !self.initialized
            || self.current_mvs.len() != n_mv
            || self.current_dvs.len() != n_dv
            || self.current_pvs.len() != n_cv;
        if dims_mismatch {
            self.controller = None;
            self.model_sig = 0;
            self.initialized = true;
            self.scan_index = 0;
            self.solver_failures = 0;
            self.y0 = ctrl.ss_op.cv_meas.clone();
            self.current_pvs = ctrl.ss_op.cv_meas.clone();
            self.current_mvs = ctrl.ss_op.mv_meas.clone();
            self.current_dvs = ctrl.ss_op.dv_meas.clone();
            self.prev_dv_for_plant = ctrl.ss_op.dv_meas.clone();
            if self.mv_windup.len() != n_mv {
                self.mv_windup = vec![MvWindupStatus::Free; n_mv];
            }
            self.du_history.clear();
            self.ddv_history.clear();
            self.rng_state = 0x9E3779B97F4A7C15;
            self.hist_time_min = vec![0.0];
            self.hist_mv = (0..n_mv).map(|j| vec![self.current_mvs[j]]).collect();
            self.hist_dv = (0..n_dv).map(|d| vec![self.current_dvs[d]]).collect();
            self.hist_cv = (0..n_cv).map(|i| vec![self.current_pvs[i]]).collect();
            self.hist_du = (0..n_mv).map(|_| vec![0.0]).collect();
            self.horizon = None;
        }
    }

    /// Initialize (or reset to t = 0) using the controller's persisted starting measurements (`ctrl.ss_op`),
    /// then immediately solve a non-destructive t = 0 horizon preview so all Open-Loop, Closed-Loop,
    /// and Planned MV trajectories are ready to inspect right away.
    pub fn initialize(&mut self, ctrl: &mut StudioController) {
        ctrl.ss_op.ensure_synced(&ctrl.master);
        let model = &ctrl.master;
        let n_cv = model.cvs.len();
        let n_mv = model.mvs.len();
        let n_dv = model.dvs.len();

        if n_cv == 0 || n_mv == 0 {
            self.reset_empty();
            return;
        }

        self.controller = Some(build_controller_with_service(model, &ctrl.ss_op.cv_on));
        self.model_sig = compute_model_sig(model, &ctrl.ss_op.cv_on);
        self.initialized = true;
        self.scan_index = 0;
        self.solver_failures = 0;
        self.interlock_engine = InterlockEngine::new(model.interlocks.clone());
        self.last_interlocks = InterlockOutcome::default();
        self.pending_reset_interlocks = false;
        self.calc_engine = CalcEngine::new(model.calculations.clone());
        self.calc_sig = compute_calcs_sig(&model.calculations);
        self.last_calc_statuses.clear();
        if self.user_entry_vals.len() != model.user_entries.len() {
            self.user_entry_vals = model
                .user_entries
                .iter()
                .map(|ue| ue.clamp_value(ue.default_value))
                .collect();
        }
        if self.permissive_vals.len() != model.permissive_tags.len() {
            self.permissive_vals = model
                .permissive_tags
                .iter()
                .map(|p| p.initial_value)
                .collect();
        }

        self.y0 = ctrl.ss_op.cv_meas.clone();
        self.current_pvs = ctrl.ss_op.cv_meas.clone();
        self.current_mvs = ctrl.ss_op.mv_meas.clone();
        self.current_dvs = ctrl.ss_op.dv_meas.clone();
        self.prev_dv_for_plant = ctrl.ss_op.dv_meas.clone();
        if self.mv_windup.len() != n_mv {
            self.mv_windup = vec![MvWindupStatus::Free; n_mv];
        }
        self.du_history.clear();
        self.ddv_history.clear();
        self.rng_state = 0x9E3779B97F4A7C15;

        self.hist_time_min = vec![0.0];
        self.hist_mv = (0..n_mv).map(|j| vec![self.current_mvs[j]]).collect();
        self.hist_dv = (0..n_dv).map(|d| vec![self.current_dvs[d]]).collect();
        self.hist_cv = (0..n_cv).map(|i| vec![self.current_pvs[i]]).collect();
        self.hist_du = (0..n_mv).map(|_| vec![0.0]).collect();

        self.refresh_preview(ctrl);
    }

    /// Ensure dimensions and controller tuning are up to date; initializes automatically if needed.
    pub fn ensure_ready(&mut self, ctrl: &mut StudioController) {
        ctrl.ss_op.ensure_synced(&ctrl.master);
        let model = &ctrl.master;
        if model.cvs.is_empty() || model.mvs.is_empty() {
            self.reset_empty();
            return;
        }
        let dims_mismatch = !self.initialized
            || self.current_mvs.len() != model.mvs.len()
            || self.current_dvs.len() != model.dvs.len()
            || self.current_pvs.len() != model.cvs.len();
        if dims_mismatch {
            self.initialize(ctrl);
            return;
        }
        let sig = compute_model_sig(model, &ctrl.ss_op.cv_on);
        if sig != self.model_sig || self.controller.is_none() {
            self.controller = Some(build_controller_with_service(model, &ctrl.ss_op.cv_on));
            self.model_sig = sig;
            self.refresh_preview(ctrl);
        }
    }

    /// Apply a live engineer edit to a CV measurement:
    /// - At t = 0: updates `ctrl.ss_op.cv_meas` & `y0` (changes starting operating point cleanly).
    /// - At t > 0: shifts `y0[i]` by the bump so the plant sees an immediate unmeasured step disturbance.
    pub fn set_cv_measurement(&mut self, ctrl: &mut StudioController, cv_i: usize, new_val: f64) {
        if cv_i >= self.current_pvs.len() {
            return;
        }
        let delta = new_val - self.current_pvs[cv_i];
        self.current_pvs[cv_i] = new_val;
        self.y0[cv_i] += delta;
        if let Some(last) = self.hist_cv.get_mut(cv_i).and_then(|v| v.last_mut()) {
            *last = new_val;
        }
        if self.scan_index == 0 && cv_i < ctrl.ss_op.cv_meas.len() {
            ctrl.ss_op.cv_meas[cv_i] = new_val;
        }
    }

    /// Apply a live engineer edit to an MV measurement:
    /// - At t = 0: updates `ctrl.ss_op.mv_meas` & starting point.
    /// - At t > 0: moves the current MV immediately (like an operator manual bump).
    pub fn set_mv_measurement(&mut self, ctrl: &mut StudioController, mv_j: usize, new_val: f64) {
        if mv_j >= self.current_mvs.len() {
            return;
        }
        self.current_mvs[mv_j] = new_val;
        if let Some(last) = self.hist_mv.get_mut(mv_j).and_then(|v| v.last_mut()) {
            *last = new_val;
        }
        if self.scan_index == 0 && mv_j < ctrl.ss_op.mv_meas.len() {
            ctrl.ss_op.mv_meas[mv_j] = new_val;
        }
    }

    /// Apply a live engineer edit to a DV measurement:
    /// - At t = 0: updates `ctrl.ss_op.dv_meas` & `prev_dv_for_plant` (starting operating point, ΔDV = 0).
    /// - At t > 0: updates `current_dvs[d]` so the next scan sees a live measured feedforward disturbance!
    pub fn set_dv_measurement(&mut self, ctrl: &mut StudioController, dv_d: usize, new_val: f64) {
        if dv_d >= self.current_dvs.len() {
            return;
        }
        self.current_dvs[dv_d] = new_val;
        if let Some(last) = self.hist_dv.get_mut(dv_d).and_then(|v| v.last_mut()) {
            *last = new_val;
        }
        if self.scan_index == 0 {
            self.prev_dv_for_plant[dv_d] = new_val;
            if dv_d < ctrl.ss_op.dv_meas.len() {
                ctrl.ss_op.dv_meas[dv_d] = new_val;
            }
        }
    }

    /// Re-solve the current scan non-destructively to update `self.horizon` (Open-Loop, Closed-Loop,
    /// Planned MV moves across M -> P, Stage-1 SS targets, Current Move) without advancing time.
    pub fn refresh_preview(&mut self, ctrl: &mut StudioController) {
        ctrl.ss_op.ensure_synced(&ctrl.master);
        let model = &ctrl.master;
        if model.cvs.is_empty() || model.mvs.is_empty() {
            return;
        }
        let sig = compute_model_sig(model, &ctrl.ss_op.cv_on);
        if sig != self.model_sig || self.controller.is_none() {
            self.controller = Some(build_controller_with_service(model, &ctrl.ss_op.cv_on));
            self.model_sig = sig;
        }

        let n_mv = model.mvs.len();
        let (mut mv_targets, mut mv_min, mut mv_max, mut mv_weights, mut cv_min, mut cv_max) =
            self.build_scan_vectors(model);

        // Pre-Solve Online Calculations inside the Dynamic Simulator
        let cur_calc_sig = compute_calcs_sig(&model.calculations);
        if cur_calc_sig != self.calc_sig {
            self.calc_engine = CalcEngine::new(model.calculations.clone());
            self.calc_sig = cur_calc_sig;
        }
        if self.user_entry_vals.len() != model.user_entries.len() {
            self.user_entry_vals = model
                .user_entries
                .iter()
                .map(|ue| ue.clamp_value(ue.default_value))
                .collect();
        }
        let mut calc_mv_enabled = vec![true; n_mv];
        let mut calc_cv_rk_hi: Vec<u32> = model.cvs.iter().map(|c| c.rank).collect();
        let mut calc_cv_rk_lo: Vec<u32> = model.cvs.iter().map(|c| c.rank_low).collect();
        let mut calc_mv_lp_cost: Vec<f64> = model.mvs.iter().map(|m| m.lp_cost).collect();
        let mut calc_mv_max_up: Vec<f64> = model.mvs.iter().map(|m| m.max_move).collect();
        let mut calc_mv_max_dn: Vec<f64> = model.mvs.iter().map(|m| m.effective_max_move_down()).collect();
        let mut calc_ctx = CalcContext::default();
        let mut calc_tuning_changed = false;

        if !self.calc_engine.is_empty() {
            for (i, cv) in model.cvs.iter().enumerate() {
                if let Some(&v) = self.current_pvs.get(i) { calc_ctx.insert_tag_field(&cv.name, "PV", v); }
                calc_ctx.insert_tag_field(&cv.name, "LowLimit", cv_min[i]);
                calc_ctx.insert_tag_field(&cv.name, "HighLimit", cv_max[i]);
                calc_ctx.insert_tag_field(&cv.name, "RankHigh", calc_cv_rk_hi[i] as f64);
                calc_ctx.insert_tag_field(&cv.name, "RankLow", calc_cv_rk_lo[i] as f64);
            }
            for (i, mv) in model.mvs.iter().enumerate() {
                if let Some(&v) = self.current_mvs.get(i) {
                    calc_ctx.insert_tag_field(&mv.name, "SP", v);
                    calc_ctx.insert_tag_field(&mv.name, "PV", v);
                }
                calc_ctx.insert_tag_field(&mv.name, "Mode", if ctrl.ss_op.mv_on.get(i).copied().unwrap_or(true) { 3.0 } else { 1.0 });
                calc_ctx.insert_tag_field(&mv.name, "LowLimit", mv_min[i]);
                calc_ctx.insert_tag_field(&mv.name, "HighLimit", mv_max[i]);
                calc_ctx.insert_tag_field(&mv.name, "LpCost", calc_mv_lp_cost[i]);
                calc_ctx.insert_tag_field(&mv.name, "Target", mv_targets[i]);
                calc_ctx.insert_tag_field(&mv.name, "Weight", mv_weights[i]);
                calc_ctx.insert_tag_field(&mv.name, "MaxUp", calc_mv_max_up[i]);
                calc_ctx.insert_tag_field(&mv.name, "MaxDn", calc_mv_max_dn[i]);
                calc_ctx.insert_tag_field(&mv.name, "Enabled", 1.0);
            }
            for (i, dv) in model.dvs.iter().enumerate() {
                if let Some(&v) = self.current_dvs.get(i) { calc_ctx.insert_tag_field(&dv.name, "PV", v); }
            }
            for (i, perm) in model.permissive_tags.iter().enumerate() {
                if let Some(&v) = self.permissive_vals.get(i) {
                    calc_ctx.insert(format!("Perm:{}", perm.name), v);
                    calc_ctx.insert_tag_field(&perm.name, "Value", v);
                }
            }
            for (i, ue) in model.user_entries.iter().enumerate() {
                let v = ue.clamp_value(self.user_entry_vals.get(i).copied().unwrap_or(ue.default_value));
                calc_ctx.insert(format!("UE:{}", ue.clean_name()), v);
                calc_ctx.insert(format!("UE:{}", ue.name.trim()), v);
            }
            let pre_out = self.calc_engine.evaluate_phase(CalcPhase::PreSolve, &mut calc_ctx);
            for asgn in pre_out.assignments {
                match asgn.target_kind {
                    CalcTargetKind::Scratch => {}
                    CalcTargetKind::CvPv => {
                        if let Some(i) = model.cvs.iter().position(|c| c.name == asgn.target_tag) {
                            self.current_pvs[i] = asgn.value;
                        }
                    }
                    CalcTargetKind::CvLowLimit => {
                        if let Some(i) = model.cvs.iter().position(|c| c.name == asgn.target_tag) {
                            let c = &model.cvs[i];
                            cv_min[i] = asgn.value.clamp(c.low_low, c.high_high).min(cv_max[i]);
                        }
                    }
                    CalcTargetKind::CvHighLimit => {
                        if let Some(i) = model.cvs.iter().position(|c| c.name == asgn.target_tag) {
                            let c = &model.cvs[i];
                            cv_max[i] = asgn.value.clamp(c.low_low, c.high_high).max(cv_min[i]);
                        }
                    }
                    CalcTargetKind::CvRankHigh => {
                        if let Some(i) = model.cvs.iter().position(|c| c.name == asgn.target_tag) {
                            calc_cv_rk_hi[i] = (asgn.value.round() as i64).clamp(1, 9999) as u32;
                            calc_tuning_changed = true;
                        }
                    }
                    CalcTargetKind::CvRankLow => {
                        if let Some(i) = model.cvs.iter().position(|c| c.name == asgn.target_tag) {
                            calc_cv_rk_lo[i] = (asgn.value.round() as i64).clamp(1, 9999) as u32;
                            calc_tuning_changed = true;
                        }
                    }
                    CalcTargetKind::MvLowLimit => {
                        if let Some(i) = model.mvs.iter().position(|m| m.name == asgn.target_tag) {
                            let m = &model.mvs[i];
                            mv_min[i] = asgn.value.clamp(m.low_low, m.high_high).min(mv_max[i]);
                        }
                    }
                    CalcTargetKind::MvHighLimit => {
                        if let Some(i) = model.mvs.iter().position(|m| m.name == asgn.target_tag) {
                            let m = &model.mvs[i];
                            mv_max[i] = asgn.value.clamp(m.low_low, m.high_high).max(mv_min[i]);
                        }
                    }
                    CalcTargetKind::MvLpCost => {
                        if let Some(i) = model.mvs.iter().position(|m| m.name == asgn.target_tag) {
                            calc_mv_lp_cost[i] = asgn.value;
                            calc_tuning_changed = true;
                        }
                    }
                    CalcTargetKind::MvTarget => {
                        if let Some(i) = model.mvs.iter().position(|m| m.name == asgn.target_tag) {
                            mv_targets[i] = asgn.value.clamp(mv_min[i], mv_max[i]);
                        }
                    }
                    CalcTargetKind::MvWeight => {
                        if let Some(i) = model.mvs.iter().position(|m| m.name == asgn.target_tag) {
                            mv_weights[i] = asgn.value.max(0.0);
                        }
                    }
                    CalcTargetKind::MvMaxUp => {
                        if let Some(i) = model.mvs.iter().position(|m| m.name == asgn.target_tag) {
                            calc_mv_max_up[i] = asgn.value.abs();
                            calc_tuning_changed = true;
                        }
                    }
                    CalcTargetKind::MvMaxDn => {
                        if let Some(i) = model.mvs.iter().position(|m| m.name == asgn.target_tag) {
                            calc_mv_max_dn[i] = asgn.value.abs();
                            calc_tuning_changed = true;
                        }
                    }
                    CalcTargetKind::MvEnabled => {
                        if let Some(i) = model.mvs.iter().position(|m| m.name == asgn.target_tag) {
                            calc_mv_enabled[i] = asgn.value > 0.5;
                        }
                    }
                }
            }
        }

        let eff_preview_mv_on: Vec<bool> = (0..n_mv)
            .map(|j| calc_mv_enabled[j] && ctrl.ss_op.mv_on.get(j).copied().unwrap_or(true))
            .collect();
        let t0 = Instant::now();
        let windup = if self.mv_windup.len() == model.mvs.len() {
            self.mv_windup.as_slice()
        } else {
            &[]
        };
        let res = {
            let controller = self.controller.as_mut().unwrap();
            controller.set_robustness(model.robustness);
            if calc_tuning_changed {
                let ece_hi: Vec<f64> = model.cvs.iter().map(|c| c.ece_high).collect();
                let ece_lo: Vec<f64> = model.cvs.iter().map(|c| c.ece_low).collect();
                let dyn_hi: Vec<f64> = model.cvs.iter().map(|c| c.dyn_ece_high).collect();
                let dyn_lo: Vec<f64> = model.cvs.iter().map(|c| c.dyn_ece_low).collect();
                let kf: Vec<f64> = model.cvs.iter().map(|c| c.bias_filter).collect();
                controller.set_live_cv_tuning(&calc_cv_rk_hi, &calc_cv_rk_lo, &ece_hi, &ece_lo, &dyn_hi, &dyn_lo, &kf);
                let max_ss: Vec<f64> = model.mvs.iter().map(|m| m.max_ss_move).collect();
                let min_mv: Vec<f64> = model.mvs.iter().map(|m| m.min_move).collect();
                controller.set_live_mv_tuning(&calc_mv_lp_cost, &calc_mv_max_up, &calc_mv_max_dn, &max_ss, &min_mv);
            }
            controller.preview_move_with_windup(
                &self.current_pvs,
                &self.current_mvs,
                &self.current_dvs,
                &mv_targets,
                &mv_min,
                &mv_max,
                &cv_min,
                &cv_max,
                &mv_weights,
                &eff_preview_mv_on,
                windup,
            )
        };
        let solve_ms = t0.elapsed().as_secs_f64() * 1000.0;
        if !self.calc_engine.is_empty() {
            self.last_calc_statuses = self.calc_engine.all_statuses().to_vec();
        }
        self.horizon = Some(self.build_horizon_snapshot(model, &eff_preview_mv_on, &res, solve_ms));
    }

    /// Advance the closed-loop simulation by exactly 1 scan:
    /// commits 1 real `DmcController` solve, applies the first MV move to the simulated plant,
    /// records history, and computes the new future prediction horizon at `t + Ts`.
    pub fn step_one(&mut self, ctrl: &mut StudioController) {
        self.step_one_no_preview(ctrl);
        self.refresh_preview(ctrl);
    }

    pub fn step_n(&mut self, ctrl: &mut StudioController, n: usize) {
        let count = n.clamp(1, 500);
        for _ in 0..count {
            self.step_one_no_preview(ctrl);
        }
        self.refresh_preview(ctrl);
    }

    fn step_one_no_preview(&mut self, ctrl: &mut StudioController) {
        self.ensure_ready(ctrl);
        let model = &ctrl.master;
        let n_cv = model.cvs.len();
        let n_mv = model.mvs.len();
        let n_dv = model.dvs.len();
        if n_cv == 0 || n_mv == 0 {
            return;
        }
        let p = model.prediction_horizon.max(2);

        let n_mv = model.mvs.len();
        let (mut mv_targets, mut mv_min, mut mv_max, mut mv_weights, mut cv_min, mut cv_max) =
            self.build_scan_vectors(model);

        // Pre-Solve Online Calculations inside the Dynamic Simulator
        let cur_calc_sig = compute_calcs_sig(&model.calculations);
        if cur_calc_sig != self.calc_sig {
            self.calc_engine = CalcEngine::new(model.calculations.clone());
            self.calc_sig = cur_calc_sig;
        }
        if self.user_entry_vals.len() != model.user_entries.len() {
            self.user_entry_vals = model
                .user_entries
                .iter()
                .map(|ue| ue.clamp_value(ue.default_value))
                .collect();
        }
        let mut calc_mv_enabled = vec![true; n_mv];
        let mut calc_cv_rk_hi: Vec<u32> = model.cvs.iter().map(|c| c.rank).collect();
        let mut calc_cv_rk_lo: Vec<u32> = model.cvs.iter().map(|c| c.rank_low).collect();
        let mut calc_mv_lp_cost: Vec<f64> = model.mvs.iter().map(|m| m.lp_cost).collect();
        let mut calc_mv_max_up: Vec<f64> = model.mvs.iter().map(|m| m.max_move).collect();
        let mut calc_mv_max_dn: Vec<f64> = model.mvs.iter().map(|m| m.effective_max_move_down()).collect();
        let mut calc_ctx = CalcContext::default();
        let mut calc_tuning_changed = false;

        if !self.calc_engine.is_empty() {
            for (i, cv) in model.cvs.iter().enumerate() {
                if let Some(&v) = self.current_pvs.get(i) { calc_ctx.insert_tag_field(&cv.name, "PV", v); }
                calc_ctx.insert_tag_field(&cv.name, "LowLimit", cv_min[i]);
                calc_ctx.insert_tag_field(&cv.name, "HighLimit", cv_max[i]);
                calc_ctx.insert_tag_field(&cv.name, "RankHigh", calc_cv_rk_hi[i] as f64);
                calc_ctx.insert_tag_field(&cv.name, "RankLow", calc_cv_rk_lo[i] as f64);
            }
            for (i, mv) in model.mvs.iter().enumerate() {
                if let Some(&v) = self.current_mvs.get(i) {
                    calc_ctx.insert_tag_field(&mv.name, "SP", v);
                    calc_ctx.insert_tag_field(&mv.name, "PV", v);
                }
                calc_ctx.insert_tag_field(&mv.name, "Mode", if ctrl.ss_op.mv_on.get(i).copied().unwrap_or(true) { 3.0 } else { 1.0 });
                calc_ctx.insert_tag_field(&mv.name, "LowLimit", mv_min[i]);
                calc_ctx.insert_tag_field(&mv.name, "HighLimit", mv_max[i]);
                calc_ctx.insert_tag_field(&mv.name, "LpCost", calc_mv_lp_cost[i]);
                calc_ctx.insert_tag_field(&mv.name, "Target", mv_targets[i]);
                calc_ctx.insert_tag_field(&mv.name, "Weight", mv_weights[i]);
                calc_ctx.insert_tag_field(&mv.name, "MaxUp", calc_mv_max_up[i]);
                calc_ctx.insert_tag_field(&mv.name, "MaxDn", calc_mv_max_dn[i]);
                calc_ctx.insert_tag_field(&mv.name, "Enabled", 1.0);
            }
            for (i, dv) in model.dvs.iter().enumerate() {
                if let Some(&v) = self.current_dvs.get(i) { calc_ctx.insert_tag_field(&dv.name, "PV", v); }
            }
            for (i, perm) in model.permissive_tags.iter().enumerate() {
                if let Some(&v) = self.permissive_vals.get(i) {
                    calc_ctx.insert(format!("Perm:{}", perm.name), v);
                    calc_ctx.insert_tag_field(&perm.name, "Value", v);
                }
            }
            for (i, ue) in model.user_entries.iter().enumerate() {
                let v = ue.clamp_value(self.user_entry_vals.get(i).copied().unwrap_or(ue.default_value));
                calc_ctx.insert(format!("UE:{}", ue.clean_name()), v);
                calc_ctx.insert(format!("UE:{}", ue.name.trim()), v);
            }
            let pre_out = self.calc_engine.evaluate_phase(CalcPhase::PreSolve, &mut calc_ctx);
            for asgn in pre_out.assignments {
                match asgn.target_kind {
                    CalcTargetKind::Scratch => {}
                    CalcTargetKind::CvPv => {
                        if let Some(i) = model.cvs.iter().position(|c| c.name == asgn.target_tag) {
                            self.current_pvs[i] = asgn.value;
                        }
                    }
                    CalcTargetKind::CvLowLimit => {
                        if let Some(i) = model.cvs.iter().position(|c| c.name == asgn.target_tag) {
                            let c = &model.cvs[i];
                            cv_min[i] = asgn.value.clamp(c.low_low, c.high_high).min(cv_max[i]);
                        }
                    }
                    CalcTargetKind::CvHighLimit => {
                        if let Some(i) = model.cvs.iter().position(|c| c.name == asgn.target_tag) {
                            let c = &model.cvs[i];
                            cv_max[i] = asgn.value.clamp(c.low_low, c.high_high).max(cv_min[i]);
                        }
                    }
                    CalcTargetKind::CvRankHigh => {
                        if let Some(i) = model.cvs.iter().position(|c| c.name == asgn.target_tag) {
                            calc_cv_rk_hi[i] = (asgn.value.round() as i64).clamp(1, 9999) as u32;
                            calc_tuning_changed = true;
                        }
                    }
                    CalcTargetKind::CvRankLow => {
                        if let Some(i) = model.cvs.iter().position(|c| c.name == asgn.target_tag) {
                            calc_cv_rk_lo[i] = (asgn.value.round() as i64).clamp(1, 9999) as u32;
                            calc_tuning_changed = true;
                        }
                    }
                    CalcTargetKind::MvLowLimit => {
                        if let Some(i) = model.mvs.iter().position(|m| m.name == asgn.target_tag) {
                            let m = &model.mvs[i];
                            mv_min[i] = asgn.value.clamp(m.low_low, m.high_high).min(mv_max[i]);
                        }
                    }
                    CalcTargetKind::MvHighLimit => {
                        if let Some(i) = model.mvs.iter().position(|m| m.name == asgn.target_tag) {
                            let m = &model.mvs[i];
                            mv_max[i] = asgn.value.clamp(m.low_low, m.high_high).max(mv_min[i]);
                        }
                    }
                    CalcTargetKind::MvLpCost => {
                        if let Some(i) = model.mvs.iter().position(|m| m.name == asgn.target_tag) {
                            calc_mv_lp_cost[i] = asgn.value;
                            calc_tuning_changed = true;
                        }
                    }
                    CalcTargetKind::MvTarget => {
                        if let Some(i) = model.mvs.iter().position(|m| m.name == asgn.target_tag) {
                            mv_targets[i] = asgn.value.clamp(mv_min[i], mv_max[i]);
                        }
                    }
                    CalcTargetKind::MvWeight => {
                        if let Some(i) = model.mvs.iter().position(|m| m.name == asgn.target_tag) {
                            mv_weights[i] = asgn.value.max(0.0);
                        }
                    }
                    CalcTargetKind::MvMaxUp => {
                        if let Some(i) = model.mvs.iter().position(|m| m.name == asgn.target_tag) {
                            calc_mv_max_up[i] = asgn.value.abs();
                            calc_tuning_changed = true;
                        }
                    }
                    CalcTargetKind::MvMaxDn => {
                        if let Some(i) = model.mvs.iter().position(|m| m.name == asgn.target_tag) {
                            calc_mv_max_dn[i] = asgn.value.abs();
                            calc_tuning_changed = true;
                        }
                    }
                    CalcTargetKind::MvEnabled => {
                        if let Some(i) = model.mvs.iter().position(|m| m.name == asgn.target_tag) {
                            calc_mv_enabled[i] = asgn.value > 0.5;
                        }
                    }
                }
            }
        }

        // Track any live DV step introduced since the previous scan
        let mut step_ddv = vec![0.0; n_dv];
        for d in 0..n_dv {
            step_ddv[d] = self.current_dvs[d] - self.prev_dv_for_plant[d];
            self.prev_dv_for_plant[d] = self.current_dvs[d];
        }
        self.ddv_history.push(step_ddv);

        // Phase-0 Interlocks evaluation inside the Dynamic Simulator
        self.interlock_engine.sync_rules(model.interlocks.clone());
        if self.permissive_vals.len() != model.permissive_tags.len() {
            self.permissive_vals = model
                .permissive_tags
                .iter()
                .map(|p| p.initial_value)
                .collect();
        }
        let mut il_snap = InterlockSnapshot::default();
        for (i, cv) in model.cvs.iter().enumerate() {
            il_snap.insert(&cv.name, InterlockField::Pv, self.current_pvs.get(i).copied());
        }
        for (i, mv) in model.mvs.iter().enumerate() {
            let v = self.current_mvs.get(i).copied();
            il_snap.insert(&mv.name, InterlockField::Sp, v);
            il_snap.insert(&mv.name, InterlockField::Pv, v);
            il_snap.insert(
                &mv.name,
                InterlockField::Mode,
                Some(if ctrl.ss_op.mv_on.get(i).copied().unwrap_or(true) { 3.0 } else { 1.0 }),
            );
        }
        for (i, dv) in model.dvs.iter().enumerate() {
            il_snap.insert(&dv.name, InterlockField::Pv, self.current_dvs.get(i).copied());
        }
        for (i, perm) in model.permissive_tags.iter().enumerate() {
            il_snap.insert(&perm.name, InterlockField::Value, self.permissive_vals.get(i).copied());
        }
        let reset_req = std::mem::take(&mut self.pending_reset_interlocks);
        let il_out = self.interlock_engine.evaluate(model.sample_time, &il_snap, reset_req);
        let ctrl_shed = il_out.shed_to_off.is_some() || il_out.drop_to_open_loop.is_some();

        let eff_mv_on: Vec<bool> = (0..n_mv)
            .map(|j| {
                !ctrl_shed
                    && calc_mv_enabled[j]
                    && ctrl.ss_op.mv_on.get(j).copied().unwrap_or(true)
                    && !il_out.mv_freeze.contains_key(&model.mvs[j].name)
            })
            .collect();
        let eff_windup: Vec<MvWindupStatus> = (0..n_mv)
            .map(|j| {
                let base = self.mv_windup.get(j).copied().unwrap_or(MvWindupStatus::Free);
                let mut up = base.blocks_up() || il_out.mv_clamp_high.contains_key(&model.mvs[j].name);
                let mut dn = base.blocks_down() || il_out.mv_clamp_low.contains_key(&model.mvs[j].name);
                if !eff_mv_on[j] {
                    up = true;
                    dn = true;
                }
                match (up, dn) {
                    (false, false) => MvWindupStatus::Free,
                    (true, false) => MvWindupStatus::High,
                    (false, true) => MvWindupStatus::Low,
                    (true, true) => MvWindupStatus::Both,
                }
            })
            .collect();
        let cv_bias_frozen: Vec<bool> = model
            .cvs
            .iter()
            .map(|c| il_out.cv_freeze_bias.contains_key(&c.name))
            .collect();
        let eff_cv_on: Vec<bool> = (0..n_cv)
            .map(|i| {
                ctrl.ss_op.cv_on.get(i).copied().unwrap_or(true)
                    && !il_out.cv_disable.contains_key(&model.cvs[i].name)
            })
            .collect();
        self.last_interlocks = il_out;

        let sig = compute_model_sig(model, &eff_cv_on);
        if sig != self.model_sig || self.controller.is_none() {
            self.controller = Some(build_controller_with_service(model, &eff_cv_on));
            self.model_sig = sig;
        }

        let t0 = Instant::now();
        let res = {
            let controller = self.controller.as_mut().unwrap();
            controller.set_robustness(model.robustness);
            controller.set_cv_bias_frozen(&cv_bias_frozen);
            if calc_tuning_changed {
                let ece_hi: Vec<f64> = model.cvs.iter().map(|c| c.ece_high).collect();
                let ece_lo: Vec<f64> = model.cvs.iter().map(|c| c.ece_low).collect();
                let dyn_hi: Vec<f64> = model.cvs.iter().map(|c| c.dyn_ece_high).collect();
                let dyn_lo: Vec<f64> = model.cvs.iter().map(|c| c.dyn_ece_low).collect();
                let kf: Vec<f64> = model.cvs.iter().map(|c| c.bias_filter).collect();
                controller.set_live_cv_tuning(&calc_cv_rk_hi, &calc_cv_rk_lo, &ece_hi, &ece_lo, &dyn_hi, &dyn_lo, &kf);
                let max_ss: Vec<f64> = model.mvs.iter().map(|m| m.max_ss_move).collect();
                let min_mv: Vec<f64> = model.mvs.iter().map(|m| m.min_move).collect();
                controller.set_live_mv_tuning(&calc_mv_lp_cost, &calc_mv_max_up, &calc_mv_max_dn, &max_ss, &min_mv);
            }
            controller.next_move_with_windup(
                &self.current_pvs,
                &self.current_mvs,
                &self.current_dvs,
                &mv_targets,
                &mv_min,
                &mv_max,
                &cv_min,
                &cv_max,
                &mv_weights,
                &eff_mv_on,
                &eff_windup,
                !ctrl_shed,
            )
        };
        let _step_solve_ms = t0.elapsed().as_secs_f64() * 1000.0;

        if !matches!(res.status, SolverStatus::Solved | SolverStatus::AlmostSolved) {
            self.solver_failures += 1;
        }

        // Apply executed MV move (honoring RCAS, Phase-0 interlocks, and min_move deadband)
        let applied_du: Vec<f64> = (0..n_mv)
            .map(|j| {
                if !eff_mv_on[j] {
                    0.0
                } else {
                    let raw = res.next_move.get(j).copied().unwrap_or(0.0);
                    let db = model.mvs[j].min_move.max(0.0);
                    if db > 0.0 && raw.abs() < db { 0.0 } else { raw }
                }
            })
            .collect();
        for j in 0..n_mv {
            self.current_mvs[j] += applied_du[j];
        }

        // Post-Solve Online Calculations inside the Dynamic Simulator
        if !self.calc_engine.is_empty() {
            for (j, cv) in model.cvs.iter().enumerate() {
                if let Some(&v) = res.cv_ss_targets.get(j) {
                    calc_ctx.insert_tag_field(&cv.name, "SteadyState", v);
                }
                if let Some(&v) = res.cv_bias.get(j) {
                    calc_ctx.insert_tag_field(&cv.name, "Bias", v);
                }
            }
            for (i, mv) in model.mvs.iter().enumerate() {
                if let Some(&v) = res.mv_ss_targets.get(i) {
                    calc_ctx.insert_tag_field(&mv.name, "SteadyState", v);
                }
                calc_ctx.insert_tag_field(&mv.name, "LastMove", applied_du[i]);
                calc_ctx.insert_tag_field(&mv.name, "SP_Target", self.current_mvs[i]);
            }
            calc_ctx.insert("SYS:ObjectiveFunction", res.objective_value);
            calc_ctx.insert("SYS:Feasible", if matches!(res.status, SolverStatus::Solved | SolverStatus::AlmostSolved) { 1.0 } else { 0.0 });
            let _ = self.calc_engine.evaluate_phase(CalcPhase::PostSolve, &mut calc_ctx);
            self.last_calc_statuses = self.calc_engine.all_statuses().to_vec();
        } else {
            self.last_calc_statuses.clear();
        }
        self.du_history.push(applied_du.clone());

        // Advance simulated plant via exact step-response convolution (+ ramp tail + mismatch + noise)
        let mv_curves = model.active_mv_curves();
        let dv_curves = model.active_dv_curves();
        let n_hist = self.du_history.len();
        for i in 0..n_cv {
            let is_int = model.cvs[i].is_integrating;
            let mut y_next = self.y0[i];
            for (h_idx, past_du) in self.du_history.iter().enumerate() {
                let age = n_hist - h_idx;
                if age > self.extra_dead_steps {
                    let eff_age = age - self.extra_dead_steps;
                    for j in 0..n_mv {
                        if past_du[j].abs() < 1e-15 {
                            continue;
                        }
                        let c = &mv_curves[i][j];
                        let base_coeff = if eff_age <= p {
                            c[eff_age - 1]
                        } else if is_int && p >= 2 {
                            let slope = c[p - 1] - c[p - 2];
                            c[p - 1] + ((eff_age - p) as f64) * slope
                        } else {
                            c[p - 1]
                        };
                        y_next += base_coeff * self.gain_mismatch_factor * past_du[j];
                    }
                }
            }
            for (h_idx, past_ddv) in self.ddv_history.iter().enumerate() {
                let age = n_hist - h_idx;
                for d in 0..n_dv {
                    if past_ddv[d].abs() < 1e-15 {
                        continue;
                    }
                    let c = &dv_curves[i][d];
                    let base_coeff = if age <= p {
                        c[age - 1]
                    } else if is_int && p >= 2 {
                        let slope = c[p - 1] - c[p - 2];
                        c[p - 1] + ((age - p) as f64) * slope
                    } else {
                        c[p - 1]
                    };
                    y_next += base_coeff * self.gain_mismatch_factor * past_ddv[d];
                }
            }
            if self.noise_std > 0.0 {
                self.rng_state = self.rng_state.wrapping_mul(6364136223846793005).wrapping_add(1);
                let u = ((self.rng_state >> 33) as f64) / (u32::MAX as f64) - 0.5;
                y_next += 2.0 * self.noise_std * u;
            }
            if !model.cvs[i].is_intermittent || (self.scan_index + 1) % 5 == 0 {
                self.current_pvs[i] = y_next;
            }
        }

        self.scan_index += 1;
        let now_min = (self.scan_index as f64) * model.sample_time / 60.0;
        self.hist_time_min.push(now_min);
        for j in 0..n_mv {
            self.hist_mv[j].push(self.current_mvs[j]);
            self.hist_du[j].push(applied_du[j]);
        }
        for d in 0..n_dv {
            self.hist_dv[d].push(self.current_dvs[d]);
        }
        for i in 0..n_cv {
            self.hist_cv[i].push(self.current_pvs[i]);
        }
    }

    fn build_scan_vectors(
        &self,
        model: &StudioModel,
    ) -> (
        Vec<f64>,
        Vec<f64>,
        Vec<f64>,
        Vec<f64>,
        Vec<f64>,
        Vec<f64>,
    ) {
        let mv_min: Vec<f64> = model.mvs.iter().map(|m| m.low.min(m.high)).collect();
        let mv_max: Vec<f64> = model.mvs.iter().map(|m| m.low.max(m.high)).collect();
        let mv_targets: Vec<f64> = model
            .mvs
            .iter()
            .enumerate()
            .map(|(j, m)| m.target.unwrap_or(self.current_mvs[j]))
            .collect();
        let mv_weights: Vec<f64> = model.mvs.iter().map(|m| m.weight_r).collect();

        let cv_min: Vec<f64> = model.cvs.iter().map(|c| c.low.min(c.high)).collect();
        let cv_max: Vec<f64> = model.cvs.iter().map(|c| c.low.max(c.high)).collect();

        (mv_targets, mv_min, mv_max, mv_weights, cv_min, cv_max)
    }

    fn build_horizon_snapshot(
        &self,
        model: &StudioModel,
        mv_on: &[bool],
        res: &DmcResult,
        solve_ms: f64,
    ) -> SimHorizonSnapshot {
        let n_cv = model.cvs.len();
        let n_mv = model.mvs.len();
        let p = model.prediction_horizon.max(2);
        let m = model.control_horizon.clamp(1, p);
        let ts_min = model.sample_time.max(0.1) / 60.0;
        let now_min = (self.scan_index as f64) * ts_min;

        let mut horizon_time_min = Vec::with_capacity(p + 1);
        for k in 0..=p {
            horizon_time_min.push(now_min + (k as f64) * ts_min);
        }

        // Cumulative MV plan across full planned horizon (supports both dense M and Move Blocking!)
        let plan_len = if n_mv > 0 { res.future_plan.len() / n_mv } else { 0 };
        let mut mv_plan = vec![Vec::with_capacity(p + 1); n_mv];
        let mut mv_current_move = vec![0.0; n_mv];
        for j in 0..n_mv {
            let active = mv_on.get(j).copied().unwrap_or(true);
            let mut u = self.current_mvs[j];
            mv_plan[j].push(u);
            mv_current_move[j] = if active { res.next_move.get(j).copied().unwrap_or(0.0) } else { 0.0 };
            for k in 0..p {
                if active && k < plan_len {
                    let du_k = res.future_plan.get(k * n_mv + j).copied().unwrap_or(0.0);
                    u += du_k;
                }
                mv_plan[j].push(u);
            }
        }

        // Open-loop and closed-loop CV trajectories across 0..=P
        let mut cv_open_loop = vec![Vec::with_capacity(p + 1); n_cv];
        let mut cv_closed_loop = vec![Vec::with_capacity(p + 1); n_cv];
        let mut cv_prediction_now = vec![0.0; n_cv];
        let mut cv_bias = vec![0.0; n_cv];
        for i in 0..n_cv {
            let pv = self.current_pvs[i];
            let bias = res.cv_bias.get(i).copied().unwrap_or(0.0);
            cv_bias[i] = bias;
            cv_prediction_now[i] = pv - bias;
            cv_open_loop[i].push(pv);
            cv_closed_loop[i].push(pv);
            for t in 0..p {
                let idx = t * n_cv + i;
                cv_open_loop[i].push(res.open_loop_pvs.get(idx).copied().unwrap_or(pv));
                cv_closed_loop[i].push(res.predicted_pvs.get(idx).copied().unwrap_or(pv));
            }
        }

        SimHorizonSnapshot {
            now_min,
            horizon_time_min,
            control_horizon_end_min: now_min + (plan_len.max(m) as f64) * ts_min,
            mv_plan,
            mv_current_move,
            mv_ss_targets: res.mv_ss_targets.clone(),
            cv_open_loop,
            cv_closed_loop,
            cv_ss_targets: res.cv_ss_targets.clone(),
            cv_prediction_now,
            cv_bias,
            solve_ms,
            status: res.status.clone(),
        }
    }
}
