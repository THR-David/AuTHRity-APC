// src/dmc.rs
use crate::config::UnifiedModel;
use crate::steady_state::{solve_steady_state, SteadyStateInput};
use clarabel::algebra::CscMatrix;
use clarabel::solver::{
    DefaultSettings, DefaultSolver, IPSolver, SolverStatus, SupportedConeT,
};
use nalgebra::{DMatrix, DVector};

/// Filtered velocity/ramp observer gain for integrating CVs (dual-integrator disturbance model).
/// 0.5 converges exponentially with zero steady-state offset while damping measurement noise.
const INTEGRATOR_RAMP_GAIN: f64 = 0.5;

/// The Rich Output from the DMC Controller
#[derive(Debug, Clone)]
pub struct DmcResult {
    pub next_move: Vec<f64>,
    pub future_plan: Vec<f64>,
    pub predicted_pvs: Vec<f64>,
    pub status: SolverStatus,
    pub cv_bias: Vec<f64>,           // Raw prediction error (actual - predicted) per CV
    pub objective_value: f64,        // Stage 2 QP objective function value
    pub mv_ss_targets: Vec<f64>,     // Stage 1 LP/QP optimal steady-state MV targets
    pub cv_ss_targets: Vec<f64>,     // Stage 1 LP/QP optimal steady-state CV targets
}

pub struct DmcController {
    // Math
    matrix_a: DMatrix<f64>,
    gain_matrix: DMatrix<f64>,             // Steady-state gain matrix G (num_cv × num_mv)
    step_coefficients: Vec<Vec<Vec<f64>>>, // [cv][mv][time]

    // Dimensions
    p_horizon: usize,
    m_horizon: usize,
    num_cv: usize,
    num_mv: usize,
    num_dv: usize,
    num_slack_half: usize, // num_cv * p_horizon (upper slacks ε+, lower slacks ε-)

    // Constraint matrix (structure is constant across scans)
    a_constraints_csc: CscMatrix<f64>,

    // Solver tuning
    solver_tolerance: f64,
    max_iterations: usize,

    // Stored Limits & Execution Guards
    mv_rate_limits: Vec<f64>,
    mv_max_ss_moves: Vec<f64>,
    mv_min_moves: Vec<f64>,
    #[allow(dead_code)] // Stored for diagnostics/future dynamic limit updates
    mv_abs_min: Vec<f64>,
    #[allow(dead_code)]
    mv_abs_max: Vec<f64>,

    // MV Weights, Modes & LP Costs
    mv_base_move_weights: Vec<f64>,
    mv_target_weights: Vec<f64>,
    mv_lp_costs: Vec<f64>,
    mv_lp_quad_costs: Vec<f64>,
    mv_optimization_modes: Vec<crate::config::MvOptimizationMode>,

    // Open-loop free-response memory (unforced trajectory for [k, k+1, ..., k+P-1], in transformed Xf space)
    free_response_state: Option<Vec<f64>>,
    prev_mvs: Option<Vec<f64>>,
    last_raw_pvs: Option<Vec<f64>>,
    scans_since_pv_change: Vec<usize>,
    sample_time_sec: f64,

    // CV Configuration (Split Ranks, SS vs Dyn ECE, LP Cost, Bias Filter, Intermittent, Ramps, Transforms)
    #[allow(dead_code)]
    cv_alphas: Vec<f64>,
    cv_ece_high: Vec<f64>,
    cv_ece_low: Vec<f64>,
    cv_dyn_ece_high: Vec<f64>,
    cv_dyn_ece_low: Vec<f64>,
    cv_ranks_high: Vec<u32>,
    cv_ranks_low: Vec<u32>,
    cv_lp_costs: Vec<f64>,
    cv_bias_filters: Vec<f64>,
    cv_slack_weights: Vec<f64>,
    cv_optimization_modes: Vec<crate::config::OptimizationMode>,
    cv_is_integrating: Vec<bool>,
    cv_ramp_max_imbalance: Vec<f64>,
    cv_is_intermittent: Vec<bool>,
    cv_intermittent_timeout_scans: Vec<usize>,
    cv_transforms: Vec<crate::config::VariableTransform>,
    terminal_weight_factor: f64,

    // DV (Disturbance Variable) Support
    dv_coefficients: Vec<Vec<Vec<f64>>>, // [cv][dv][time]
    prev_dv_values: Option<Vec<f64>>,    // Last measured DV values
}

impl DmcController {
    /// Create a new DMC Controller from pre-computed step response coefficients
    /// step_coefficients[cv_idx][mv_idx][time_step]
    /// dv_coefficients[cv_idx][dv_idx][time_step]
    pub fn new_from_coefficients(
        step_coefficients: Vec<Vec<Vec<f64>>>,
        dv_coefficients: Vec<Vec<Vec<f64>>>,
        model: &UnifiedModel,
    ) -> Self {
        println!("🧠 Initializing Two-Stage Constrained DMC (Ranked LP/QP + Dynamic QP)...");

        let num_cv = model.variables.cvs.len();
        let num_mv = model.variables.mvs.len();
        let num_dv = model.variables.dvs.len();
        let p_horizon = model.tuning.prediction_horizon.max(1);
        let m_horizon = model.tuning.control_horizon.max(1);
        let n_delta_u = num_mv * m_horizon;
        let num_slack_half = num_cv * p_horizon;
        let num_slack = 2 * num_slack_half; // Separate ε+ (upper) and ε- (lower) for asymmetric ECE
        let n_total_vars = n_delta_u + num_slack;

        let sample_time_sec = model.tuning.sample_time.max(0.1);
        let cv_alphas: Vec<f64> = model.variables.cvs.iter().map(|cv| cv.alpha).collect();
        let cv_ece_high: Vec<f64> = model.variables.cvs.iter().map(|cv| cv.effective_ece_high()).collect();
        let cv_ece_low: Vec<f64> = model.variables.cvs.iter().map(|cv| cv.effective_ece_low()).collect();
        let cv_dyn_ece_high: Vec<f64> = model.variables.cvs.iter().map(|cv| cv.effective_dyn_ece_high()).collect();
        let cv_dyn_ece_low: Vec<f64> = model.variables.cvs.iter().map(|cv| cv.effective_dyn_ece_low()).collect();
        let cv_ranks_high: Vec<u32> = model.variables.cvs.iter().map(|cv| cv.effective_rank_high()).collect();
        let cv_ranks_low: Vec<u32> = model.variables.cvs.iter().map(|cv| cv.effective_rank_low()).collect();
        let cv_lp_costs: Vec<f64> = model.variables.cvs.iter().map(|cv| cv.lp_cost).collect();
        let cv_bias_filters: Vec<f64> = model.variables.cvs.iter()
            .map(|cv| if cv.bias_filter.is_finite() { cv.bias_filter.clamp(0.01, 1.0) } else { 1.0 })
            .collect();
        let cv_slack_weights: Vec<f64> = model.variables.cvs.iter()
            .map(|cv| cv.slack_weight.max(0.0))
            .collect();
        let cv_optimization_modes = model.variables.cvs.iter()
            .map(|cv| cv.optimization_mode.clone())
            .collect();
        let cv_is_integrating: Vec<bool> = model.variables.cvs.iter()
            .map(|cv| cv.is_integrating)
            .collect();
        let cv_ramp_max_imbalance: Vec<f64> = model.variables.cvs.iter()
            .map(|cv| cv.ramp_max_imbalance.max(0.0))
            .collect();
        let cv_is_intermittent: Vec<bool> = model.variables.cvs.iter()
            .map(|cv| cv.is_intermittent)
            .collect();
        let cv_intermittent_timeout_scans: Vec<usize> = model.variables.cvs.iter()
            .map(|cv| ((cv.intermittent_timeout_min.max(1.0) * 60.0) / sample_time_sec).round().max(1.0) as usize)
            .collect();
        let cv_transforms: Vec<crate::config::VariableTransform> = model.variables.cvs.iter()
            .map(|cv| cv.transform.clone())
            .collect();

        let terminal_weight_factor = if model.tuning.terminal_weight_factor.is_finite()
            && model.tuning.terminal_weight_factor > 0.0
        {
            model.tuning.terminal_weight_factor
        } else {
            1.0
        };

        println!(
            "   -> Dimensions: {} CVs, {} MVs, {} DVs, {} ΔU Vars, {} Slacks (ε+, ε-)",
            num_cv, num_mv, num_dv, n_delta_u, num_slack
        );
        println!(
            "   -> Features: Soft Constraints={}, Integrators={}, Terminal Weight={:.1}x, Ranks={:?}",
            cv_slack_weights.iter().any(|&w| w > 0.0),
            cv_is_integrating.iter().any(|&x| x),
            terminal_weight_factor,
            cv_ranks_high
        );

        // --- 1. Build Dynamic Matrix A & Steady-State Gain Matrix G ---
        // For self-regulating CVs: G[i,j] = S[P-1].
        // For integrating (ramp) CVs: G[i,j] = per-scan tail ramp slope (S[P-1] - S[P-2]) for Stage-1 zero-slope balance!
        let rows = num_cv * p_horizon;
        let cols = num_mv * m_horizon;
        let mut matrix_a = DMatrix::zeros(rows, cols);
        let mut gain_matrix = DMatrix::zeros(num_cv, num_mv);

        for cv_idx in 0..num_cv {
            let is_int = cv_is_integrating[cv_idx];
            let ramp_rot = model.variables.cvs[cv_idx].ramp_rotation;
            let ramp_rot = if ramp_rot.is_finite() && ramp_rot > 0.0 { ramp_rot } else { 1.0 };
            for mv_idx in 0..num_mv {
                let curve = &step_coefficients[cv_idx][mv_idx];
                gain_matrix[(cv_idx, mv_idx)] = if is_int && curve.len() >= 2 {
                    (curve[curve.len() - 1] - curve[curve.len() - 2]) * ramp_rot
                } else {
                    curve.last().copied().unwrap_or(0.0)
                };

                for col_step in 0..m_horizon {
                    for row_step in col_step..p_horizon {
                        let effect_time_idx = row_step - col_step;
                        let val = curve.get(effect_time_idx).copied().unwrap_or(0.0);
                        let r = (row_step * num_cv) + cv_idx;
                        let c = (col_step * num_mv) + mv_idx;
                        matrix_a[(r, c)] = val;
                    }
                }
            }
        }

        // --- 2. Build Constraint Matrix A_con (with Separate Upper/Lower Slacks ε+, ε-) ---
        // Decision vector: [ΔU (n_delta_u), ε+ (num_slack_half), ε- (num_slack_half)]
        // Block 1 & 2: MV Rate Limits       (2 * n_delta_u)
        // Block 3 & 4: MV Absolute Limits   (2 * n_delta_u)
        // Block 5:     Soft CV Upper        (num_slack_half):  A·ΔU - ε+ <= high - free
        // Block 6:     Soft CV Lower        (num_slack_half): -A·ΔU - ε- <= free - low
        // Block 7:     Slack Non-negativity (2 * num_slack_half): -ε+ <= 0, -ε- <= 0
        let mv_constraints = 4 * n_delta_u;
        let soft_cv_constraints = 2 * num_slack_half;
        let slack_positive_constraints = num_slack;
        let total_constraints = mv_constraints + soft_cv_constraints + slack_positive_constraints;
        let mut a_dense = DMatrix::zeros(total_constraints, n_total_vars);

        let eps_hi_offset = n_delta_u;
        let eps_lo_offset = n_delta_u + num_slack_half;

        // Block 1 & 2: MV Rate Constraints (ΔU <= max_move, -ΔU <= max_move)
        for i in 0..n_delta_u {
            a_dense[(i, i)] = 1.0;
            a_dense[(n_delta_u + i, i)] = -1.0;
        }

        // Block 3 & 4: MV Absolute Constraints (cumsum(ΔU) <= high - u0, -cumsum(ΔU) <= u0 - low)
        for mv_i in 0..num_mv {
            for step_k in 0..m_horizon {
                for step_j in 0..=step_k {
                    let col_idx = (step_j * num_mv) + mv_i;
                    let row_idx_upper = (2 * n_delta_u) + (step_k * num_mv) + mv_i;
                    let row_idx_lower = (3 * n_delta_u) + (step_k * num_mv) + mv_i;
                    a_dense[(row_idx_upper, col_idx)] = 1.0;
                    a_dense[(row_idx_lower, col_idx)] = -1.0;
                }
            }
        }

        // Block 5 & 6: Asymmetric Soft CV Constraints
        let soft_constraint_start = mv_constraints;
        for t in 0..p_horizon {
            for cv_i in 0..num_cv {
                let flat = (t * num_cv) + cv_i;
                let row_high = soft_constraint_start + flat;
                let row_low = soft_constraint_start + num_slack_half + flat;

                for mv_i in 0..num_mv {
                    for step_k in 0..=t.min(m_horizon - 1) {
                        let col_idx = (step_k * num_mv) + mv_i;
                        let a_val = matrix_a[(flat, col_idx)];
                        a_dense[(row_high, col_idx)] = a_val;
                        a_dense[(row_low, col_idx)] = -a_val;
                    }
                }
                a_dense[(row_high, eps_hi_offset + flat)] = -1.0;
                a_dense[(row_low, eps_lo_offset + flat)] = -1.0;
            }
        }

        // Block 7: Slack Non-negativity (-ε+ <= 0, -ε- <= 0)
        let slack_nn_start = mv_constraints + soft_cv_constraints;
        for i in 0..num_slack {
            a_dense[(slack_nn_start + i, n_delta_u + i)] = -1.0;
        }

        let a_constraints_csc = to_csc(&a_dense);

        let mv_base_move_weights: Vec<f64> = model.variables.mvs.iter()
            .map(|mv| mv.weight_r.max(0.0))
            .collect();
        let mv_target_weights: Vec<f64> = model.variables.mvs.iter()
            .map(|mv| mv.target_weight.max(0.0))
            .collect();
        let mv_lp_costs: Vec<f64> = model.variables.mvs.iter()
            .map(|mv| mv.lp_cost)
            .collect();
        let mv_lp_quad_costs: Vec<f64> = model.variables.mvs.iter()
            .map(|mv| if mv.lp_quad_cost.is_finite() && mv.lp_quad_cost > 0.0 { mv.lp_quad_cost } else { 1e-4 })
            .collect();
        let mv_optimization_modes = model.variables.mvs.iter()
            .map(|mv| mv.optimization_mode.clone())
            .collect();

        let mv_rate_limits: Vec<f64> = model.variables.mvs.iter()
            .map(|mv| mv.max_move.max(0.0))
            .collect();
        let mv_max_ss_moves: Vec<f64> = model.variables.mvs.iter()
            .map(|mv| mv.max_ss_move.max(0.0))
            .collect();
        let mv_min_moves: Vec<f64> = model.variables.mvs.iter()
            .map(|mv| mv.min_move.max(0.0))
            .collect();
        let mv_abs_min: Vec<f64> = model.variables.mvs.iter()
            .map(|mv| mv.limits.low)
            .collect();
        let mv_abs_max: Vec<f64> = model.variables.mvs.iter()
            .map(|mv| mv.limits.high)
            .collect();

        Self {
            matrix_a,
            gain_matrix,
            step_coefficients,
            p_horizon,
            m_horizon,
            num_cv,
            num_mv,
            num_dv,
            num_slack_half,
            a_constraints_csc,
            solver_tolerance: model.tuning.solver_tolerance,
            max_iterations: model.tuning.max_iterations,
            mv_rate_limits,
            mv_max_ss_moves,
            mv_min_moves,
            mv_abs_min,
            mv_abs_max,
            mv_base_move_weights,
            mv_target_weights,
            mv_lp_costs,
            mv_lp_quad_costs,
            mv_optimization_modes,
            free_response_state: None,
            prev_mvs: None,
            last_raw_pvs: None,
            scans_since_pv_change: vec![0; num_cv],
            sample_time_sec,
            cv_alphas,
            cv_ece_high,
            cv_ece_low,
            cv_dyn_ece_high,
            cv_dyn_ece_low,
            cv_ranks_high,
            cv_ranks_low,
            cv_lp_costs,
            cv_bias_filters,
            cv_slack_weights,
            cv_optimization_modes,
            cv_is_integrating,
            cv_ramp_max_imbalance,
            cv_is_intermittent,
            cv_intermittent_timeout_scans,
            cv_transforms,
            terminal_weight_factor,
            dv_coefficients,
            prev_dv_values: None,
        }
    }

    /// Reset internal open-loop prediction memory (call when entering Idle or after fault/reconnect).
    pub fn reset_state(&mut self) {
        self.free_response_state = None;
        self.prev_mvs = None;
        self.prev_dv_values = None;
        self.last_raw_pvs = None;
        self.scans_since_pv_change.fill(0);
    }

    /// Compute the next DMC control move assuming all MVs are available (in Remote Cascade).
    #[allow(dead_code, clippy::too_many_arguments)]
    pub fn next_move(
        &mut self,
        current_pvs: &[f64],
        targets: &[f64],
        current_mvs: &[f64],
        current_dvs: &[f64],
        mv_targets: &[f64],
        dynamic_min: &[f64],
        dynamic_max: &[f64],
        cv_min: &[f64],
        cv_max: &[f64],
        cv_weights: &[f64],
        cv_alphas: &[f64],
        mv_weights: &[f64],
        commit: bool,
    ) -> DmcResult {
        let all_available = vec![true; self.num_mv];
        self.next_move_with_availability(
            current_pvs,
            targets,
            current_mvs,
            current_dvs,
            mv_targets,
            dynamic_min,
            dynamic_max,
            cv_min,
            cv_max,
            cv_weights,
            cv_alphas,
            mv_weights,
            &all_available,
            commit,
        )
    }

    /// Compute the next DMC control move with per-MV availability flags.
    /// Any MV with `mv_available[i] == false` (e.g., not in Remote Cascade) is frozen at Δu = 0
    /// in both Stage 1 (LP/QP) and Stage 2 (Dynamic QP) so active MVs compensate cleanly.
    #[allow(clippy::too_many_arguments)]
    pub fn next_move_with_availability(
        &mut self,
        current_pvs: &[f64],
        targets: &[f64],
        current_mvs: &[f64],
        current_dvs: &[f64],
        mv_targets: &[f64],      // MV economic targets
        dynamic_min: &[f64],     // MV lower limits
        dynamic_max: &[f64],     // MV upper limits
        cv_min: &[f64],          // CV lower limits
        cv_max: &[f64],          // CV upper limits
        cv_weights: &[f64],      // CV weights (dynamic from OPC UA)
        cv_alphas: &[f64],       // CV alphas (dynamic from OPC UA)
        mv_weights: &[f64],      // MV move suppression weights (dynamic from OPC UA)
        mv_available: &[bool],   // Per-MV availability (true = RCAS active, false = frozen)
        commit: bool,
    ) -> DmcResult {
        let n_delta_u = self.num_mv * self.m_horizon;
        let n_slack_half = self.num_slack_half;
        let n_slack = 2 * n_slack_half;
        let n_vars = n_delta_u + n_slack;
        let total_preds = self.num_cv * self.p_horizon;
        let eps_hi_offset = n_delta_u;
        let eps_lo_offset = n_delta_u + n_slack_half;

        // --- 0. Map CVs through optional Nonlinear Transforms (EU -> Xf) & track Intermittent updates ---
        let raw_pvs = current_pvs;
        let current_pvs: Vec<f64> = (0..self.num_cv)
            .map(|i| self.cv_transforms[i].forward(raw_pvs[i]))
            .collect();
        let targets: Vec<f64> = (0..self.num_cv)
            .map(|i| self.cv_transforms[i].forward(targets[i]))
            .collect();
        let xf_slopes: Vec<f64> = (0..self.num_cv)
            .map(|i| {
                if self.cv_transforms[i].is_active() {
                    self.cv_transforms[i].local_slope(raw_pvs[i])
                } else {
                    1.0
                }
            })
            .collect();
        let eff_ss_ece_hi: Vec<f64> = (0..self.num_cv)
            .map(|i| (self.cv_ece_high[i] * xf_slopes[i]).max(1e-6))
            .collect();
        let eff_ss_ece_lo: Vec<f64> = (0..self.num_cv)
            .map(|i| (self.cv_ece_low[i] * xf_slopes[i]).max(1e-6))
            .collect();
        let eff_dyn_ece_hi: Vec<f64> = (0..self.num_cv)
            .map(|i| (self.cv_dyn_ece_high[i] * xf_slopes[i]).max(1e-6))
            .collect();
        let eff_dyn_ece_lo: Vec<f64> = (0..self.num_cv)
            .map(|i| (self.cv_dyn_ece_low[i] * xf_slopes[i]).max(1e-6))
            .collect();

        // Detect fresh updates on Intermittent / Lab Analyzers
        let mut pv_fresh = vec![true; self.num_cv];
        if let Some(prev_raw) = &self.last_raw_pvs {
            for i in 0..self.num_cv {
                if self.cv_is_intermittent[i] {
                    if (raw_pvs[i] - prev_raw[i]).abs() > 1e-9 {
                        self.scans_since_pv_change[i] = 0;
                        pv_fresh[i] = true;
                    } else {
                        self.scans_since_pv_change[i] = self.scans_since_pv_change[i].saturating_add(1);
                        pv_fresh[i] = false;
                    }
                }
            }
        }

        // --- 1. SHIFT-AND-CORRECT: Open-Loop Free Response Update ---
        let mut free_response = DVector::zeros(total_preds);
        let mut cv_bias = vec![0.0; self.num_cv];

        if let Some(prev_free) = &self.free_response_state {
            // Step 1a: Propagate actual realized MV deltas from scan k-1 -> k
            let mut y_curr = prev_free.clone();
            if let Some(prev_mvs) = &self.prev_mvs {
                for mv_i in 0..self.num_mv {
                    let du_act = current_mvs[mv_i] - prev_mvs[mv_i];
                    if du_act.abs() > 1e-12 {
                        for cv_i in 0..self.num_cv {
                            let curve = &self.step_coefficients[cv_i][mv_i];
                            for t in 0..self.p_horizon {
                                if let Some(&s_t) = curve.get(t) {
                                    y_curr[t * self.num_cv + cv_i] += du_act * s_t;
                                }
                            }
                        }
                    }
                }
            }

            // Step 1b: Measure raw prediction error at NOW (index t = 0 of y_curr)
            for cv_i in 0..self.num_cv {
                cv_bias[cv_i] = current_pvs[cv_i] - y_curr[cv_i];
            }

            // Step 1c: Shift left by 1 scan so free_response covers [k+1, k+2, ..., k+P]
            for t in 0..(self.p_horizon.saturating_sub(1)) {
                for cv_i in 0..self.num_cv {
                    let dst = t * self.num_cv + cv_i;
                    let src = (t + 1) * self.num_cv + cv_i;
                    free_response[dst] = y_curr[src];
                }
            }

            // Tail extrapolation at t = P - 1
            let last_t = self.p_horizon - 1;
            for cv_i in 0..self.num_cv {
                let last_idx = last_t * self.num_cv + cv_i;
                if self.cv_is_integrating[cv_i] && self.p_horizon >= 2 {
                    let prev_last_idx = (self.p_horizon - 2) * self.num_cv + cv_i;
                    let slope = y_curr[last_idx] - y_curr[prev_last_idx];
                    free_response[last_idx] = y_curr[last_idx] + slope;
                } else {
                    free_response[last_idx] = y_curr[last_idx];
                }
            }

            // Step 1d: Feedback correction with per-CV bias filter gain kf in (0, 1]
            // For Intermittent analyzers: update bias ONLY on fresh sample within timeout; hold bias constant in between!
            for cv_i in 0..self.num_cv {
                let apply_update = if self.cv_is_intermittent[cv_i] {
                    pv_fresh[cv_i]
                        && self.scans_since_pv_change[cv_i] <= self.cv_intermittent_timeout_scans[cv_i]
                } else {
                    true
                };
                if !apply_update {
                    continue;
                }
                let kf = self.cv_bias_filters[cv_i];
                let filtered_err = kf * cv_bias[cv_i];
                if self.cv_is_integrating[cv_i] {
                    for t in 0..self.p_horizon {
                        let idx = t * self.num_cv + cv_i;
                        free_response[idx] +=
                            filtered_err + INTEGRATOR_RAMP_GAIN * filtered_err * ((t + 1) as f64);
                    }
                } else {
                    for t in 0..self.p_horizon {
                        let idx = t * self.num_cv + cv_i;
                        free_response[idx] += filtered_err;
                    }
                }
            }
        } else {
            // Cold start: initialize flat open-loop prediction at current PV
            for t in 0..self.p_horizon {
                for cv_i in 0..self.num_cv {
                    free_response[t * self.num_cv + cv_i] = current_pvs[cv_i];
                }
            }
        }

        // --- 2. DV Feedforward Effects (measured DV changes at scan k) ---
        if self.num_dv > 0 && current_dvs.len() == self.num_dv {
            if let Some(prev_dvs) = &self.prev_dv_values {
                for dv_i in 0..self.num_dv {
                    let dv_delta = current_dvs[dv_i] - prev_dvs[dv_i];
                    if dv_delta.abs() > 1e-12 {
                        for cv_i in 0..self.num_cv {
                            if cv_i < self.dv_coefficients.len()
                                && dv_i < self.dv_coefficients[cv_i].len()
                            {
                                let dv_curve = &self.dv_coefficients[cv_i][dv_i];
                                for t in 0..self.p_horizon.min(dv_curve.len()) {
                                    free_response[t * self.num_cv + cv_i] += dv_delta * dv_curve[t];
                                }
                            }
                        }
                    }
                }
            }
        }

        // Sanitize MV and CV min/max pairs in case limits were accidentally inverted
        let sanitized_mv_bounds: Vec<(f64, f64)> = (0..self.num_mv)
            .map(|mv_i| {
                let lo = dynamic_min[mv_i];
                let hi = dynamic_max[mv_i];
                if lo <= hi { (lo, hi) } else { let mid = 0.5 * (lo + hi); (mid, mid) }
            })
            .collect();
        let mv_lo_vec: Vec<f64> = sanitized_mv_bounds.iter().map(|&(lo, _)| lo).collect();
        let mv_hi_vec: Vec<f64> = sanitized_mv_bounds.iter().map(|&(_, hi)| hi).collect();

        let sanitized_cv_bounds: Vec<(f64, f64)> = (0..self.num_cv)
            .map(|cv_i| {
                let a = self.cv_transforms[cv_i].forward(cv_min[cv_i]);
                let b = self.cv_transforms[cv_i].forward(cv_max[cv_i]);
                let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
                if lo <= hi { (lo, hi) } else { let mid = 0.5 * (lo + hi); (mid, mid) }
            })
            .collect();

        // --- 3. STAGE 1: Lexicographic Ranked Steady-State LP/QP Target Optimizer ---
        // For integrating CVs: balance open-loop tail ramp slope (`free[P-1] - free[P-2]`) to 0 ± max_imbalance!
        let last_t = self.p_horizon - 1;
        let y_ss_free: Vec<f64> = (0..self.num_cv)
            .map(|cv_i| {
                if self.cv_is_integrating[cv_i] && self.p_horizon >= 2 {
                    free_response[last_t * self.num_cv + cv_i]
                        - free_response[(last_t - 1) * self.num_cv + cv_i]
                } else {
                    free_response[last_t * self.num_cv + cv_i]
                }
            })
            .collect();

        let mut ss_cv_low = Vec::with_capacity(self.num_cv);
        let mut ss_cv_high = Vec::with_capacity(self.num_cv);
        let mut eff_cv_lp_costs = Vec::with_capacity(self.num_cv);
        let mut any_cv_economic = false;

        for cv_i in 0..self.num_cv {
            let (lo, hi) = sanitized_cv_bounds[cv_i];
            let live_w = cv_weights.get(cv_i).copied().unwrap_or(0.0).max(0.0);
            let explicit_cost = self.cv_lp_costs[cv_i];

            if self.cv_is_integrating[cv_i] {
                // Stage 1 zero-slope balance: keep net per-scan ramp rate within [-imbal, +imbal]
                let imbal_per_scan = self.cv_ramp_max_imbalance[cv_i] * (self.sample_time_sec / 60.0);
                ss_cv_low.push(-imbal_per_scan);
                ss_cv_high.push(imbal_per_scan);
                eff_cv_lp_costs.push(0.0);
                continue;
            }

            match &self.cv_optimization_modes[cv_i] {
                crate::config::OptimizationMode::Target { .. } => {
                    if live_w > 0.0 {
                        let clamped_tgt = targets[cv_i].clamp(lo, hi);
                        ss_cv_low.push(clamped_tgt);
                        ss_cv_high.push(clamped_tgt);
                    } else {
                        ss_cv_low.push(lo);
                        ss_cv_high.push(hi);
                    }
                    eff_cv_lp_costs.push(explicit_cost);
                    if explicit_cost.abs() > 1e-12 {
                        any_cv_economic = true;
                    }
                }
                crate::config::OptimizationMode::Zone => {
                    ss_cv_low.push(lo);
                    ss_cv_high.push(hi);
                    eff_cv_lp_costs.push(explicit_cost);
                    if explicit_cost.abs() > 1e-12 {
                        any_cv_economic = true;
                    }
                }
                crate::config::OptimizationMode::Maximize => {
                    ss_cv_low.push(lo);
                    ss_cv_high.push(hi);
                    let cost = if explicit_cost.abs() > 1e-12 {
                        explicit_cost
                    } else {
                        -1.0 / eff_ss_ece_hi[cv_i]
                    };
                    eff_cv_lp_costs.push(cost);
                    any_cv_economic = true;
                }
                crate::config::OptimizationMode::Minimize => {
                    ss_cv_low.push(lo);
                    ss_cv_high.push(hi);
                    let cost = if explicit_cost.abs() > 1e-12 {
                        explicit_cost
                    } else {
                        1.0 / eff_ss_ece_lo[cv_i]
                    };
                    eff_cv_lp_costs.push(cost);
                    any_cv_economic = true;
                }
            }
        }

        let mut eff_mv_lp_costs = Vec::with_capacity(self.num_mv);
        let mut ss_mv_target_weights = Vec::with_capacity(self.num_mv);
        let mut ss_mv_targets_in = Vec::with_capacity(self.num_mv);
        let mut any_mv_economic = false;

        for mv_i in 0..self.num_mv {
            let explicit_cost = self.mv_lp_costs[mv_i];
            let mode = &self.mv_optimization_modes[mv_i];
            let cfg_tgt_w = self.mv_target_weights[mv_i];

            let mv_cost = if explicit_cost.abs() > 1e-12 {
                any_mv_economic = true;
                explicit_cost
            } else {
                match mode {
                    crate::config::MvOptimizationMode::Maximize => {
                        any_mv_economic = true;
                        -1.0
                    }
                    crate::config::MvOptimizationMode::Minimize => {
                        any_mv_economic = true;
                        1.0
                    }
                    crate::config::MvOptimizationMode::Target { .. } => 0.0,
                }
            };
            eff_mv_lp_costs.push(mv_cost);

            if matches!(mode, crate::config::MvOptimizationMode::Target { .. }) && cfg_tgt_w > 0.0 {
                any_mv_economic = true;
                ss_mv_target_weights.push(cfg_tgt_w);
                ss_mv_targets_in.push(mv_targets.get(mv_i).copied().unwrap_or(current_mvs[mv_i]));
            } else {
                ss_mv_target_weights.push(0.0);
                ss_mv_targets_in.push(current_mvs[mv_i]);
            }
        }

        let ss_res = solve_steady_state(&SteadyStateInput {
            gain_matrix: &self.gain_matrix,
            y_ss_free: &y_ss_free,
            u_curr: current_mvs,
            mv_low: &mv_lo_vec,
            mv_high: &mv_hi_vec,
            mv_available,
            mv_max_ss_move: &self.mv_max_ss_moves,
            mv_lp_costs: &eff_mv_lp_costs,
            mv_quad_costs: &self.mv_lp_quad_costs,
            mv_target_weights: &ss_mv_target_weights,
            mv_targets: &ss_mv_targets_in,
            cv_low: &ss_cv_low,
            cv_high: &ss_cv_high,
            cv_ranks_high: &self.cv_ranks_high,
            cv_ranks_low: &self.cv_ranks_low,
            cv_ece_high: &eff_ss_ece_hi,
            cv_ece_low: &eff_ss_ece_lo,
            cv_lp_costs: &eff_cv_lp_costs,
            solver_tolerance: self.solver_tolerance,
            max_iterations: self.max_iterations,
        });

        let has_economic_or_conflict = any_mv_economic || any_cv_economic || !ss_res.feasible;

        // --- 4. STAGE 2: Dynamic Targets & Effective Weights (Consistent across P and q, using Dynamic ECEs!) ---
        let mut active_targets = targets.to_vec();
        let mut effective_cv_base_weights = vec![0.0; self.num_cv];

        for cv_i in 0..self.num_cv {
            let live_w = cv_weights.get(cv_i).copied().unwrap_or(0.0).max(0.0);
            let (lo, hi) = sanitized_cv_bounds[cv_i];
            let ss_cv_tgt = if self.cv_is_integrating[cv_i] {
                // Integrating CV Stage 1 solved zero-slope balance; Stage 2 steers level cleanly to target clamped in [lo, hi]
                targets[cv_i].clamp(lo, hi)
            } else if ss_res.solved {
                ss_res.cv_targets[cv_i]
            } else {
                targets[cv_i].clamp(lo, hi)
            };

            match &self.cv_optimization_modes[cv_i] {
                crate::config::OptimizationMode::Maximize
                | crate::config::OptimizationMode::Minimize => {
                    active_targets[cv_i] = ss_cv_tgt;
                    let ece = if current_pvs[cv_i] >= active_targets[cv_i] {
                        eff_dyn_ece_hi[cv_i]
                    } else {
                        eff_dyn_ece_lo[cv_i]
                    };
                    effective_cv_base_weights[cv_i] = live_w / (ece * ece);
                }
                crate::config::OptimizationMode::Zone => {
                    if self.cv_slack_weights[cv_i] > 0.0 {
                        effective_cv_base_weights[cv_i] = 0.0;
                    } else {
                        let pv = current_pvs[cv_i];
                        if pv > hi {
                            active_targets[cv_i] = hi;
                            effective_cv_base_weights[cv_i] =
                                live_w / (eff_dyn_ece_hi[cv_i] * eff_dyn_ece_hi[cv_i]);
                        } else if pv < lo {
                            active_targets[cv_i] = lo;
                            effective_cv_base_weights[cv_i] =
                                live_w / (eff_dyn_ece_lo[cv_i] * eff_dyn_ece_lo[cv_i]);
                        } else {
                            effective_cv_base_weights[cv_i] = 0.0;
                        }
                    }
                }
                crate::config::OptimizationMode::Target { .. } => {
                    active_targets[cv_i] = ss_cv_tgt;
                    let ece = if current_pvs[cv_i] >= active_targets[cv_i] {
                        eff_dyn_ece_hi[cv_i]
                    } else {
                        eff_dyn_ece_lo[cv_i]
                    };
                    effective_cv_base_weights[cv_i] = live_w / (ece * ece);
                }
            }
        }

        // Per-step effective CV weight vector W_eff (live CV weights, ECE High/Low, terminal weight)
        let mut w_eff = DVector::zeros(total_preds);
        for t in 0..self.p_horizon {
            let term_mult = if t == self.p_horizon - 1 {
                self.terminal_weight_factor
            } else {
                1.0
            };
            for cv_i in 0..self.num_cv {
                w_eff[t * self.num_cv + cv_i] = effective_cv_base_weights[cv_i] * term_mult;
            }
        }

        // Reference trajectory & raw error vector: e = ref_traj - free_response
        let mut raw_error_vec = DVector::zeros(total_preds);
        for t in 0..self.p_horizon {
            for cv_i in 0..self.num_cv {
                let alpha = cv_alphas.get(cv_i).copied().unwrap_or(0.0).clamp(0.0, 0.9999);
                let current_deviation = active_targets[cv_i] - current_pvs[cv_i];
                let decay_factor = alpha.powi((t + 1) as i32);
                let reference_trajectory = active_targets[cv_i] - (current_deviation * decay_factor);

                let idx = t * self.num_cv + cv_i;
                raw_error_vec[idx] = reference_trajectory - free_response[idx];
            }
        }

        // --- 5. Build Consistent Stage 2 Hessian P and Gradient q ---
        let mut p_dynamic_dense = DMatrix::zeros(n_vars, n_vars);
        let mut q_vec = DVector::zeros(n_vars);

        let mut weighted_a = self.matrix_a.clone();
        for r in 0..total_preds {
            let w = w_eff[r];
            for c in 0..n_delta_u {
                weighted_a[(r, c)] *= w;
            }
        }
        let a_t = self.matrix_a.transpose();
        let p_cv = 2.0 * (&a_t * &weighted_a);
        for r in 0..n_delta_u {
            for c in 0..n_delta_u {
                p_dynamic_dense[(r, c)] = p_cv[(r, c)];
            }
        }

        let weighted_error = raw_error_vec.component_mul(&w_eff);
        let q_delta_u = -2.0 * (&a_t * &weighted_error);
        for i in 0..n_delta_u {
            q_vec[i] = q_delta_u[i];
        }

        // MV Move Suppression (R): 2 * r_live on ΔU diagonal
        for mv_i in 0..self.num_mv {
            let base_weight = self.mv_base_move_weights[mv_i];
            let live_weight = mv_weights.get(mv_i).copied().unwrap_or(base_weight).max(0.0);
            let diag_val = 2.0 * live_weight;
            for step_k in 0..self.m_horizon {
                let idx = (step_k * self.num_mv) + mv_i;
                p_dynamic_dense[(idx, idx)] += diag_val;
            }
        }

        // MV Steady-State Target Guidance (from Stage 1 LP/QP)
        // Drives MVs smoothly toward Stage 1's rank-feasible, economically optimal steady-state targets.
        if has_economic_or_conflict && ss_res.solved {
            for mv_i in 0..self.num_mv {
                if !mv_available.get(mv_i).copied().unwrap_or(true) {
                    continue;
                }
                let configured_weight = self.mv_target_weights[mv_i];
                let econ_weight = if configured_weight > 0.0 {
                    configured_weight
                } else if eff_mv_lp_costs[mv_i].abs() > 1e-12 || any_cv_economic {
                    1.0
                } else if !ss_res.feasible {
                    0.5
                } else {
                    0.0
                };

                if econ_weight <= 0.0 {
                    continue;
                }

                let target_error = ss_res.mv_targets[mv_i] - current_mvs[mv_i];

                for step_j in 0..self.m_horizon {
                    let idx_j = (step_j * self.num_mv) + mv_i;
                    let influence_count = (self.m_horizon - step_j) as f64;
                    q_vec[idx_j] += -2.0 * econ_weight * target_error * influence_count;
                }

                for step_j in 0..self.m_horizon {
                    let idx_j = (step_j * self.num_mv) + mv_i;
                    for step_k in 0..self.m_horizon {
                        let idx_k = (step_k * self.num_mv) + mv_i;
                        let shared_count = (self.m_horizon - usize::max(step_j, step_k)) as f64;
                        p_dynamic_dense[(idx_j, idx_k)] += 2.0 * econ_weight * shared_count;
                    }
                }
            }
        }

        // Asymmetric Soft CV Slack Penalties: Separate ε+ (Dyn ECE High, Rank High) and ε- (Dyn ECE Low, Rank Low)
        let max_rank = self
            .cv_ranks_high
            .iter()
            .chain(self.cv_ranks_low.iter())
            .copied()
            .max()
            .unwrap_or(1);
        for cv_i in 0..self.num_cv {
            let slack_weight = self.cv_slack_weights[cv_i];
            let rank_diff_hi = max_rank.saturating_sub(self.cv_ranks_high[cv_i]).min(4) as i32;
            let rank_diff_lo = max_rank.saturating_sub(self.cv_ranks_low[cv_i]).min(4) as i32;
            let scaled_w_hi = slack_weight * 10.0_f64.powi(rank_diff_hi);
            let scaled_w_lo = slack_weight * 10.0_f64.powi(rank_diff_lo);

            let ece_hi = eff_dyn_ece_hi[cv_i];
            let ece_lo = eff_dyn_ece_lo[cv_i];

            let quad_hi = 2.0 * (scaled_w_hi / (ece_hi * ece_hi));
            let lin_hi = scaled_w_hi / ece_hi;
            let quad_lo = 2.0 * (scaled_w_lo / (ece_lo * ece_lo));
            let lin_lo = scaled_w_lo / ece_lo;

            for t in 0..self.p_horizon {
                let flat = (t * self.num_cv) + cv_i;
                let idx_hi = eps_hi_offset + flat;
                let idx_lo = eps_lo_offset + flat;
                p_dynamic_dense[(idx_hi, idx_hi)] = quad_hi;
                q_vec[idx_hi] = lin_hi;
                p_dynamic_dense[(idx_lo, idx_lo)] = quad_lo;
                q_vec[idx_lo] = lin_lo;
            }
        }

        let q_slice: Vec<f64> = q_vec.as_slice().to_vec();
        let p_dynamic_csc = to_upper_csc(&p_dynamic_dense);

        // --- 6. Build Stage 2 Constraint Bounds ---
        let eff_rate_limits: Vec<f64> = (0..self.num_mv)
            .map(|mv_i| {
                let available = mv_available.get(mv_i).copied().unwrap_or(true);
                if available { self.mv_rate_limits[mv_i] } else { 0.0 }
            })
            .collect();

        let mv_constraints = 4 * n_delta_u;
        let soft_cv_constraints = 2 * n_slack_half;
        let slack_nn_constraints = n_slack;
        let total_constraint_rows = mv_constraints + soft_cv_constraints + slack_nn_constraints;
        let mut b_constraints = Vec::with_capacity(total_constraint_rows);

        // Block 1 & 2: MV Rate Limits
        for _ in 0..2 {
            for _step in 0..self.m_horizon {
                for mv_i in 0..self.num_mv {
                    b_constraints.push(eff_rate_limits[mv_i]);
                }
            }
        }

        // Block 3: MV Absolute Upper Limits (with ramp-back relaxation if currently above high)
        for step in 0..self.m_horizon {
            let max_reach = (step + 1) as f64;
            for mv_i in 0..self.num_mv {
                let (_, hi) = sanitized_mv_bounds[mv_i];
                let dist_to_high = hi - current_mvs[mv_i];
                let min_feasible = -(max_reach * eff_rate_limits[mv_i]);
                b_constraints.push(dist_to_high.max(min_feasible));
            }
        }

        // Block 4: MV Absolute Lower Limits (with ramp-back relaxation if currently below low)
        for step in 0..self.m_horizon {
            let max_reach = (step + 1) as f64;
            for mv_i in 0..self.num_mv {
                let (lo, _) = sanitized_mv_bounds[mv_i];
                let dist_to_low = current_mvs[mv_i] - lo;
                let min_feasible = -(max_reach * eff_rate_limits[mv_i]);
                b_constraints.push(dist_to_low.max(min_feasible));
            }
        }

        // Block 5: Soft CV Upper Bounds (A·ΔU - ε+ <= high - free_response)
        for t in 0..self.p_horizon {
            for cv_i in 0..self.num_cv {
                let flat = (t * self.num_cv) + cv_i;
                let (_, hi) = sanitized_cv_bounds[cv_i];
                b_constraints.push(hi - free_response[flat]);
            }
        }

        // Block 6: Soft CV Lower Bounds (-A·ΔU - ε- <= free_response - low)
        for t in 0..self.p_horizon {
            for cv_i in 0..self.num_cv {
                let flat = (t * self.num_cv) + cv_i;
                let (lo, _) = sanitized_cv_bounds[cv_i];
                b_constraints.push(free_response[flat] - lo);
            }
        }

        // Block 7: Slack Non-negativity (-ε+ <= 0, -ε- <= 0)
        for _ in 0..n_slack {
            b_constraints.push(0.0);
        }

        // --- 7. Solve Stage 2 QP ---
        let cones = [SupportedConeT::NonnegativeConeT(b_constraints.len())];
        let mut settings = DefaultSettings::default();
        settings.presolve_enable = false;
        settings.verbose = false;
        if self.solver_tolerance.is_finite() && self.solver_tolerance > 0.0 {
            settings.tol_gap_abs = self.solver_tolerance;
            settings.tol_gap_rel = self.solver_tolerance;
            settings.tol_feas = self.solver_tolerance;
        }
        if self.max_iterations > 0 {
            settings.max_iter = self.max_iterations as u32;
        }

        let solver_result = DefaultSolver::new(
            &p_dynamic_csc,
            &q_slice,
            &self.a_constraints_csc,
            &b_constraints,
            &cones,
            settings,
        );

        let mut solver = match solver_result {
            Ok(solver) => solver,
            Err(e) => {
                println!("   ❌ Solver initialization failed: {:?}", e);
                return DmcResult {
                    next_move: vec![0.0; self.num_mv],
                    future_plan: vec![0.0; n_delta_u],
                    predicted_pvs: vec![0.0; total_preds],
                    status: SolverStatus::Unsolved,
                    cv_bias: vec![0.0; self.num_cv],
                    objective_value: 0.0,
                    mv_ss_targets: ss_res.mv_targets,
                    cv_ss_targets: ss_res.cv_targets,
                };
            }
        };

        solver.solve();

        // --- 8. Extract Solution & Commit Open-Loop State ---
        match solver.solution.status {
            SolverStatus::Solved | SolverStatus::AlmostSolved => {
                let solution_full = solver.solution.x.clone();
                let delta_u: Vec<f64> = solution_full[0..n_delta_u].to_vec();
                let slack_vars: Vec<f64> = solution_full[n_delta_u..n_vars].to_vec();

                let max_slack = slack_vars.iter().cloned().fold(0.0, f64::max);
                if max_slack > 0.01 {
                    log::debug!("Soft Constraint Violation: max slack = {:.4}", max_slack);
                }

                // Apply per-MV move deadband (`min_move`) to prevent tiny valve-dither moves
                let next_move: Vec<f64> = (0..self.num_mv)
                    .map(|i| {
                        let du = delta_u[i];
                        let db = self.mv_min_moves[i];
                        if db > 0.0 && du.abs() < db { 0.0 } else { du }
                    })
                    .collect();

                let plan_vec = DVector::from_vec(delta_u.clone());
                let forced_response = &self.matrix_a * plan_vec;
                let total_prediction = &free_response + &forced_response;

                // Invert predicted PVs and SS CV targets back from transformed Xf -> Raw Engineering Units!
                let mut predicted_pvs_eu = total_prediction.as_slice().to_vec();
                for t in 0..self.p_horizon {
                    for cv_i in 0..self.num_cv {
                        if self.cv_transforms[cv_i].is_active() {
                            let idx = t * self.num_cv + cv_i;
                            predicted_pvs_eu[idx] = self.cv_transforms[cv_i].inverse(predicted_pvs_eu[idx]);
                        }
                    }
                }
                let cv_ss_targets_eu: Vec<f64> = (0..self.num_cv)
                    .map(|cv_i| {
                        let v = if self.cv_is_integrating[cv_i] {
                            active_targets[cv_i]
                        } else {
                            ss_res.cv_targets.get(cv_i).copied().unwrap_or(active_targets[cv_i])
                        };
                        self.cv_transforms[cv_i].inverse(v)
                    })
                    .collect();

                if commit {
                    self.free_response_state = Some(free_response.as_slice().to_vec());
                    self.prev_mvs = Some(current_mvs.to_vec());
                    self.last_raw_pvs = Some(raw_pvs.to_vec());
                    self.prev_dv_values = if self.num_dv > 0 && current_dvs.len() == self.num_dv {
                        Some(current_dvs.to_vec())
                    } else {
                        None
                    };
                } else {
                    self.free_response_state = None;
                    self.prev_mvs = None;
                    self.last_raw_pvs = None;
                    self.prev_dv_values = None;
                }

                DmcResult {
                    next_move,
                    future_plan: delta_u,
                    predicted_pvs: predicted_pvs_eu,
                    status: solver.solution.status.clone(),
                    cv_bias,
                    objective_value: solver.solution.obj_val,
                    mv_ss_targets: ss_res.mv_targets,
                    cv_ss_targets: cv_ss_targets_eu,
                }
            }
            _ => {
                let status = solver.solution.status.clone();
                println!("🔥 QP Solver Failed: {:?}. MVs will be HELD at last values.", status);
                self.free_response_state = None;
                self.prev_mvs = None;
                self.prev_dv_values = None;

                DmcResult {
                    next_move: vec![0.0; self.num_mv],
                    future_plan: vec![0.0; n_delta_u],
                    predicted_pvs: vec![0.0; total_preds],
                    status,
                    cv_bias: vec![0.0; self.num_cv],
                    objective_value: 0.0,
                    mv_ss_targets: ss_res.mv_targets,
                    cv_ss_targets: ss_res.cv_targets,
                }
            }
        }
    }
}

// --- Helpers ---
fn to_csc(dense: &DMatrix<f64>) -> CscMatrix<f64> {
    let (nrows, ncols) = dense.shape();
    let mut col_ptr = vec![0; ncols + 1];
    let mut row_val = Vec::new();
    let mut values = Vec::new();
    let mut count = 0;
    for c in 0..ncols {
        for r in 0..nrows {
            let val = dense[(r, c)];
            if val.abs() > 1e-12 {
                values.push(val);
                row_val.push(r);
                count += 1;
            }
        }
        col_ptr[c + 1] = count;
    }
    CscMatrix::new(nrows, ncols, col_ptr, row_val, values)
}

/// Convert a symmetric Hessian P to upper-triangular CSC as expected by Clarabel.
fn to_upper_csc(dense: &DMatrix<f64>) -> CscMatrix<f64> {
    let (nrows, ncols) = dense.shape();
    let mut col_ptr = vec![0; ncols + 1];
    let mut row_val = Vec::new();
    let mut values = Vec::new();
    let mut count = 0;
    for c in 0..ncols {
        for r in 0..=c.min(nrows.saturating_sub(1)) {
            let val = dense[(r, c)];
            if val.abs() > 1e-12 {
                values.push(val);
                row_val.push(r);
                count += 1;
            }
        }
        col_ptr[c + 1] = count;
    }
    CscMatrix::new(nrows, ncols, col_ptr, row_val, values)
}
