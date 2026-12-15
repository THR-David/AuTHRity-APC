// src/dmc.rs
use crate::config::{MvWindupStatus, UnifiedModel};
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
    pub predicted_pvs: Vec<f64>,     // Closed-loop predicted CV trajectory [t * num_cv + cv_i] in raw EU
    #[allow(dead_code)]
    pub open_loop_pvs: Vec<f64>,     // Open-loop free-response CV trajectory [t * num_cv + cv_i] in raw EU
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

    // Dimensions & active dynamic soft-constraint indices (disabled Rank 9999 / Dyn ECE >= 1e6 sides omitted!)
    p_horizon: usize,
    m_horizon: usize,
    /// Number of QP move blocks (`== m_horizon` in dense mode, or `<= 12` logarithmic blocks when `move_blocking` is enabled).
    n_blocks: usize,
    move_times: Vec<usize>,
    block_spans: Vec<usize>,
    plan_horizon: usize,
    num_cv: usize,
    num_mv: usize,
    num_dv: usize,
    active_hi_cvs: Vec<usize>,
    active_lo_cvs: Vec<usize>,
    num_slack_hi: usize,
    num_slack_lo: usize,

    // Constraint matrix (structure is constant across scans)
    a_constraints_csc: CscMatrix<f64>,

    // Solver tuning
    solver_tolerance: f64,
    max_iterations: usize,

    // Stored Limits & Execution Guards
    mv_rate_up: Vec<f64>,
    mv_rate_down: Vec<f64>,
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
    cv_ramp_horizon_min: Vec<f64>,
    cv_ramp_max_imbalance: Vec<f64>,
    cv_is_intermittent: Vec<bool>,
    cv_intermittent_timeout_scans: Vec<usize>,
    cv_transforms: Vec<crate::config::VariableTransform>,
    terminal_weight_factor: f64,
    /// Master dynamic robustness detuning dial (`0.0` = nominal .. `10.0` = conservative).
    robustness: f64,

    // DV (Disturbance Variable) Support
    dv_coefficients: Vec<Vec<Vec<f64>>>, // [cv][dv][time]
    prev_dv_values: Option<Vec<f64>>,    // Last measured DV values
}

impl DmcController {
    /// Build the Stage-2 MV move schedule `(move_times, block_spans)`.
    /// - When `move_blocking == false` (or tiny horizon `P <= 12` / `M <= 3`): classic dense `[0, 1, ..., M-1]`, spans `[1; M]`.
    /// - When `move_blocking == true`: keeps first 3 scans exact (`[0, 1, 2]`) and places remaining blocks logarithmically
    ///   across `~65%` of `P` (at most 12 blocks total), giving ~5-8x faster QP solves and smooth long-horizon moves.
    pub fn build_move_block_schedule(
        p_horizon: usize,
        m_horizon: usize,
        move_blocking: bool,
    ) -> (Vec<usize>, Vec<usize>) {
        let p = p_horizon.max(1);
        let m = m_horizon.clamp(1, p);
        if !move_blocking || p <= 12 || m <= 3 {
            return ((0..m).collect(), vec![1; m]);
        }
        let n_blocks = m.clamp(4, 12).min(p);
        let t_end = ((p as f64 * 0.65).round() as usize)
            .max(n_blocks)
            .min(p - 1);

        let mut times = Vec::with_capacity(n_blocks);
        times.push(0);
        times.push(1);
        times.push(2);
        let rem = n_blocks - 3;
        let t_start_f = 3.0_f64;
        let t_end_f = (t_end as f64).max(t_start_f + rem as f64);
        for k in 0..rem {
            let frac = if rem <= 1 {
                1.0
            } else {
                (k as f64) / ((rem - 1) as f64)
            };
            let raw = (t_start_f * (t_end_f / t_start_f).powf(frac)).round() as usize;
            let prev = *times.last().unwrap();
            let max_allowed = p - 1 - (rem - 1 - k);
            times.push(raw.max(prev + 1).min(max_allowed));
        }

        let mut spans = Vec::with_capacity(n_blocks);
        for b in 0..n_blocks {
            if b + 1 < n_blocks {
                spans.push((times[b + 1] - times[b]).max(1));
            } else {
                let prev_span = spans.last().copied().unwrap_or(1);
                let tail_avail = p.saturating_sub(times[b]).max(1);
                spans.push((tail_avail / 3).clamp(1, prev_span).min(tail_avail));
            }
        }
        (times, spans)
    }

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
        let m_horizon = model.tuning.control_horizon.clamp(1, p_horizon);
        let (move_times, block_spans) =
            Self::build_move_block_schedule(p_horizon, m_horizon, model.tuning.move_blocking);
        let n_blocks = move_times.len();
        let plan_horizon = move_times
            .last()
            .zip(block_spans.last())
            .map(|(&t, &s)| (t + s).min(p_horizon))
            .unwrap_or(m_horizon)
            .max(m_horizon)
            .min(p_horizon);
        let n_delta_u = num_mv * n_blocks;

        let sample_time_sec = model.tuning.sample_time.max(0.1);
        let cv_ece_high: Vec<f64> = model.variables.cvs.iter().map(|cv| cv.effective_ece_high()).collect();
        let cv_ece_low: Vec<f64> = model.variables.cvs.iter().map(|cv| cv.effective_ece_low()).collect();
        let cv_dyn_ece_high: Vec<f64> = model.variables.cvs.iter().map(|cv| cv.effective_dyn_ece_high()).collect();
        let cv_dyn_ece_low: Vec<f64> = model.variables.cvs.iter().map(|cv| cv.effective_dyn_ece_low()).collect();
        let cv_ranks_high: Vec<u32> = model.variables.cvs.iter().map(|cv| cv.effective_rank_high()).collect();
        let cv_ranks_low: Vec<u32> = model.variables.cvs.iter().map(|cv| cv.effective_rank_low()).collect();

        // Only allocate Stage-2 slack variables & rows for ACTIVE dynamic limit sides!
        // Disabled sides (Rank 0/9999 or Dyn ECE >= 1e6) are skipped completely (exact, faster QP!).
        let active_hi_cvs: Vec<usize> = (0..num_cv)
            .filter(|&i| crate::steady_state::is_limit_active(cv_ranks_high[i], cv_dyn_ece_high[i]))
            .collect();
        let active_lo_cvs: Vec<usize> = (0..num_cv)
            .filter(|&i| crate::steady_state::is_limit_active(cv_ranks_low[i], cv_dyn_ece_low[i]))
            .collect();
        let num_slack_hi = active_hi_cvs.len() * p_horizon;
        let num_slack_lo = active_lo_cvs.len() * p_horizon;
        let num_slack = num_slack_hi + num_slack_lo;
        let n_total_vars = n_delta_u + num_slack;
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
        let cv_ramp_horizon_min: Vec<f64> = model.variables.cvs.iter()
            .map(|cv| cv.ramp_horizon_min.max(1.0))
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
        let cols = num_mv * n_blocks;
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

                for b in 0..n_blocks {
                    let t_b = move_times[b];
                    let span_b = block_spans[b].max(1);
                    let c = (b * num_mv) + mv_idx;
                    for row_step in t_b..p_horizon {
                        let steps_active = (row_step - t_b + 1).min(span_b);
                        let mut acc = 0.0;
                        for s in 0..steps_active {
                            let lag = row_step - (t_b + s);
                            acc += curve.get(lag).copied().unwrap_or(0.0);
                        }
                        let r = (row_step * num_cv) + cv_idx;
                        matrix_a[(r, c)] = acc / (span_b as f64);
                    }
                }
            }
        }

        // --- 2. Build Sparse Constraint Matrix A_con Directly in CSC (ACTIVE dynamic limit sides only!) ---
        // Decision vector: [ΔU (n_delta_u), ε+ (num_slack_hi), ε- (num_slack_lo)]
        let mv_constraints = 4 * n_delta_u;
        let soft_cv_constraints = num_slack;
        let slack_positive_constraints = num_slack;
        let total_constraints = mv_constraints + soft_cv_constraints + slack_positive_constraints;

        let soft_constraint_start = mv_constraints;
        let slack_nn_start = mv_constraints + soft_cv_constraints;
        let n_hi_cv = active_hi_cvs.len();
        let n_lo_cv = active_lo_cvs.len();

        let mut col_ptr = Vec::with_capacity(n_total_vars + 1);
        let mut row_val = Vec::with_capacity(2 * num_slack + n_delta_u * (4 + (n_hi_cv + n_lo_cv) * p_horizon / 2));
        let mut values = Vec::with_capacity(row_val.capacity());
        col_ptr.push(0);

        // Columns 0..n_delta_u (ΔU block columns, strictly ascending row order per column)
        for step_j in 0..n_blocks {
            let t_start = move_times[step_j];
            for mv_i in 0..num_mv {
                let col_idx = (step_j * num_mv) + mv_i;

                // Block 1: ΔU_b <= span_b * max_move
                row_val.push(col_idx);
                values.push(1.0);

                // Block 2: -ΔU_b <= span_b * max_move
                row_val.push(n_delta_u + col_idx);
                values.push(-1.0);

                // Block 3: cumsum(ΔU_b) <= high - u0
                for step_k in step_j..n_blocks {
                    row_val.push((2 * n_delta_u) + (step_k * num_mv) + mv_i);
                    values.push(1.0);
                }

                // Block 4: -cumsum(ΔU_b) <= u0 - low
                for step_k in step_j..n_blocks {
                    row_val.push((3 * n_delta_u) + (step_k * num_mv) + mv_i);
                    values.push(-1.0);
                }

                // Block 5: Soft CV Upper (+A * ΔU) for ACTIVE upper limits only
                for t in t_start..p_horizon {
                    for (hi_pos, &cv_i) in active_hi_cvs.iter().enumerate() {
                        let flat = (t * num_cv) + cv_i;
                        let a_val = matrix_a[(flat, col_idx)];
                        if a_val.abs() > 1e-12 {
                            row_val.push(soft_constraint_start + (t * n_hi_cv) + hi_pos);
                            values.push(a_val);
                        }
                    }
                }

                // Block 6: Soft CV Lower (-A * ΔU) for ACTIVE lower limits only
                for t in t_start..p_horizon {
                    for (lo_pos, &cv_i) in active_lo_cvs.iter().enumerate() {
                        let flat = (t * num_cv) + cv_i;
                        let a_val = matrix_a[(flat, col_idx)];
                        if a_val.abs() > 1e-12 {
                            row_val.push(soft_constraint_start + num_slack_hi + (t * n_lo_cv) + lo_pos);
                            values.push(-a_val);
                        }
                    }
                }

                col_ptr.push(values.len());
            }
        }

        // Columns n_delta_u .. n_delta_u + num_slack_hi (ε+ upper slacks)
        for s_idx in 0..num_slack_hi {
            row_val.push(soft_constraint_start + s_idx);
            values.push(-1.0);
            row_val.push(slack_nn_start + s_idx);
            values.push(-1.0);
            col_ptr.push(values.len());
        }

        // Columns n_delta_u + num_slack_hi .. n_total_vars (ε- lower slacks)
        for s_idx in 0..num_slack_lo {
            row_val.push(soft_constraint_start + num_slack_hi + s_idx);
            values.push(-1.0);
            row_val.push(slack_nn_start + num_slack_hi + s_idx);
            values.push(-1.0);
            col_ptr.push(values.len());
        }

        let a_constraints_csc = CscMatrix::new(total_constraints, n_total_vars, col_ptr, row_val, values);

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

        let mv_rate_up: Vec<f64> = model.variables.mvs.iter()
            .map(|mv| mv.effective_max_move_up())
            .collect();
        let mv_rate_down: Vec<f64> = model.variables.mvs.iter()
            .map(|mv| mv.effective_max_move_down())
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
            n_blocks,
            move_times,
            block_spans,
            plan_horizon,
            num_cv,
            num_mv,
            num_dv,
            active_hi_cvs,
            active_lo_cvs,
            num_slack_hi,
            num_slack_lo,
            a_constraints_csc,
            solver_tolerance: model.tuning.solver_tolerance,
            max_iterations: model.tuning.max_iterations,
            mv_rate_up,
            mv_rate_down,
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
            cv_ramp_horizon_min,
            cv_ramp_max_imbalance,
            cv_is_intermittent,
            cv_intermittent_timeout_scans,
            cv_transforms,
            terminal_weight_factor,
            robustness: model.tuning.robustness.clamp(0.0, 10.0),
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

    /// Current master dynamic robustness factor (`0.0` = nominal .. `10.0` = conservative).
    #[allow(dead_code)]
    pub fn robustness(&self) -> f64 {
        self.robustness
    }

    /// Update the master dynamic robustness factor live (`0.0..=10.0`).
    /// Scales Stage-2 MV move suppression `R` by `10^(0.2 * rob)` and damps prediction-error feedback
    /// by `1 / (1 + 0.35 * rob)` while leaving Stage-1 steady-state economics untouched.
    pub fn set_robustness(&mut self, rob: f64) {
        self.robustness = if rob.is_finite() {
            rob.clamp(0.0, 10.0)
        } else {
            0.0
        };
    }

    /// Effective MV move suppression multiplier from the current Robustness factor.
    pub fn robustness_r_scale(rob: f64) -> f64 {
        let r = if rob.is_finite() { rob.clamp(0.0, 10.0) } else { 0.0 };
        if r > 0.0 { 10.0_f64.powf(0.2 * r) } else { 1.0 }
    }

    /// Effective prediction-error bias-filter damping factor from the current Robustness factor.
    pub fn robustness_bias_scale(rob: f64) -> f64 {
        let r = if rob.is_finite() { rob.clamp(0.0, 10.0) } else { 0.0 };
        if r > 0.0 { 1.0 / (1.0 + 0.35 * r) } else { 1.0 }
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
            mv_weights,
            &all_available,
            commit,
        )
    }

    /// Compute the next DMC control move with per-MV availability flags.
    /// Any MV with `mv_available[i] == false` (e.g., not in Remote Cascade) is frozen at Δu = 0
    /// in both Stage 1 (LP/QP) and Stage 2 (Dynamic QP) so active MVs compensate cleanly.
    /// Non-destructive preview solve: computes the exact next move, open-loop free response,
    /// closed-loop prediction horizon, and Stage-1 targets WITHOUT altering internal observer memory.
    #[allow(clippy::too_many_arguments)]
    #[allow(dead_code)]
    pub fn preview_move_with_availability(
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
        mv_weights: &[f64],
        mv_available: &[bool],
    ) -> DmcResult {
        let free_windup = vec![MvWindupStatus::Free; self.num_mv];
        self.preview_move_with_windup(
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
            mv_weights,
            mv_available,
            &free_windup,
        )
    }

    /// Non-destructive preview solve with per-MV directional windup clamps (`Free / High / Low / Both`).
    #[allow(clippy::too_many_arguments)]
    #[allow(dead_code)]
    pub fn preview_move_with_windup(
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
        mv_weights: &[f64],
        mv_available: &[bool],
        mv_windup: &[MvWindupStatus],
    ) -> DmcResult {
        let saved_free = self.free_response_state.clone();
        let saved_mvs = self.prev_mvs.clone();
        let saved_raw_pvs = self.last_raw_pvs.clone();
        let saved_dvs = self.prev_dv_values.clone();
        let saved_stale = self.scans_since_pv_change.clone();

        let res = self.next_move_with_windup(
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
            mv_weights,
            mv_available,
            mv_windup,
            false,
        );

        self.free_response_state = saved_free;
        self.prev_mvs = saved_mvs;
        self.last_raw_pvs = saved_raw_pvs;
        self.prev_dv_values = saved_dvs;
        self.scans_since_pv_change = saved_stale;
        res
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
        mv_weights: &[f64],      // MV move suppression weights (dynamic from OPC UA)
        mv_available: &[bool],   // Per-MV availability (true = RCAS active, false = frozen)
        commit: bool,
    ) -> DmcResult {
        let free_windup = vec![MvWindupStatus::Free; self.num_mv];
        self.next_move_with_windup(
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
            mv_weights,
            mv_available,
            &free_windup,
            commit,
        )
    }

    /// Compute the next DMC control move with per-MV availability AND directional anti-windup status
    /// (`Free`, `High` = block upward moves only, `Low` = block downward moves only, `Both` = frozen).
    #[allow(clippy::too_many_arguments)]
    pub fn next_move_with_windup(
        &mut self,
        current_pvs: &[f64],
        targets: &[f64],
        current_mvs: &[f64],
        current_dvs: &[f64],
        mv_targets: &[f64],          // MV economic targets
        dynamic_min: &[f64],         // MV lower limits
        dynamic_max: &[f64],         // MV upper limits
        cv_min: &[f64],              // CV lower limits
        cv_max: &[f64],              // CV upper limits
        cv_weights: &[f64],          // CV weights (dynamic from OPC UA)
        mv_weights: &[f64],          // MV move suppression weights (dynamic from OPC UA)
        mv_available: &[bool],       // Per-MV availability (true = RCAS active, false = frozen)
        mv_windup: &[MvWindupStatus],// Per-MV directional anti-windup clamp
        commit: bool,
    ) -> DmcResult {
        let n_delta_u = self.num_mv * self.n_blocks;
        let n_slack_hi = self.num_slack_hi;
        let n_slack_lo = self.num_slack_lo;
        let n_slack = n_slack_hi + n_slack_lo;
        let n_vars = n_delta_u + n_slack;
        let total_preds = self.num_cv * self.p_horizon;
        let eps_hi_offset = n_delta_u;
        let eps_lo_offset = n_delta_u + n_slack_hi;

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
        let scale_ece = |raw_ece: f64, slope: f64| -> f64 {
            if !crate::steady_state::is_ece_active(raw_ece) {
                crate::steady_state::ECE_DISABLED
            } else {
                (raw_ece * slope).clamp(1e-4, crate::steady_state::ECE_DISABLED * 0.999)
            }
        };
        let eff_ss_ece_hi: Vec<f64> = (0..self.num_cv)
            .map(|i| scale_ece(self.cv_ece_high[i], xf_slopes[i]))
            .collect();
        let eff_ss_ece_lo: Vec<f64> = (0..self.num_cv)
            .map(|i| scale_ece(self.cv_ece_low[i], xf_slopes[i]))
            .collect();
        let eff_dyn_ece_hi: Vec<f64> = (0..self.num_cv)
            .map(|i| scale_ece(self.cv_dyn_ece_high[i], xf_slopes[i]))
            .collect();
        let eff_dyn_ece_lo: Vec<f64> = (0..self.num_cv)
            .map(|i| scale_ece(self.cv_dyn_ece_low[i], xf_slopes[i]))
            .collect();
        let dyn_hi_active: Vec<bool> = (0..self.num_cv)
            .map(|i| crate::steady_state::is_limit_active(self.cv_ranks_high[i], self.cv_dyn_ece_high[i]))
            .collect();
        let dyn_lo_active: Vec<bool> = (0..self.num_cv)
            .map(|i| crate::steady_state::is_limit_active(self.cv_ranks_low[i], self.cv_dyn_ece_low[i]))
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
                let kf = self.cv_bias_filters[cv_i] * Self::robustness_bias_scale(self.robustness);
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
                // Stage 1 zero-slope balance: at steady state, an integrating CV inside [lo, hi]
                // must have 0.0 net ramp rate. If outside [lo, hi], request a corrective slope
                // over `ramp_horizon_min`, clamped to `ramp_max_imbalance`.
                let pv = current_pvs[cv_i];
                let h_min = self.cv_ramp_horizon_min[cv_i].max(1.0);
                let max_imb = self.cv_ramp_max_imbalance[cv_i].max(0.0);
                let req_per_min = if pv > hi {
                    let raw = (hi - pv) / h_min;
                    if max_imb > 1e-9 { raw.max(-max_imb) } else { raw }
                } else if pv < lo {
                    let raw = (lo - pv) / h_min;
                    if max_imb > 1e-9 { raw.min(max_imb) } else { raw }
                } else {
                    0.0
                };
                let req_per_scan = req_per_min * (self.sample_time_sec / 60.0);
                ss_cv_low.push(req_per_scan);
                ss_cv_high.push(req_per_scan);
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
            mv_windup,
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
                        if pv > hi && dyn_hi_active[cv_i] {
                            active_targets[cv_i] = hi;
                            effective_cv_base_weights[cv_i] =
                                live_w / (eff_dyn_ece_hi[cv_i] * eff_dyn_ece_hi[cv_i]);
                        } else if pv < lo && dyn_lo_active[cv_i] {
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

        // Raw tracking error vector: e = active_target - free_response
        let mut raw_error_vec = DVector::zeros(total_preds);
        for t in 0..self.p_horizon {
            for cv_i in 0..self.num_cv {
                let idx = t * self.num_cv + cv_i;
                raw_error_vec[idx] = active_targets[cv_i] - free_response[idx];
            }
        }

        // --- 5. Build Sparse Stage 2 Hessian P (n_delta_u × n_delta_u block + slack diagonals) and Gradient q ---
        let mut q_vec = vec![0.0_f64; n_vars];

        // Only build the small (n_delta_u × n_delta_u) ΔU Hessian block (e.g. 120×120 instead of 3360×3360!)
        let mut p_du = DMatrix::<f64>::zeros(n_delta_u, n_delta_u);
        let any_cv_w = effective_cv_base_weights.iter().any(|&w| w > 1e-15);
        if any_cv_w {
            let mut weighted_a = self.matrix_a.clone();
            for r in 0..total_preds {
                let w = w_eff[r];
                for c in 0..n_delta_u {
                    weighted_a[(r, c)] *= w;
                }
            }
            let a_t = self.matrix_a.transpose();
            p_du = 2.0 * (&a_t * &weighted_a);

            let weighted_error = raw_error_vec.component_mul(&w_eff);
            let q_delta_u = -2.0 * (&a_t * &weighted_error);
            for i in 0..n_delta_u {
                q_vec[i] = q_delta_u[i];
            }
        }

        // MV Move Suppression (R): 2 * (r_live * robustness_r_scale / span_b) on ΔU_b diagonal
        // (Exact integral of spreading move Δu_b evenly across block_spans[b] scans!)
        let r_rob_scale = Self::robustness_r_scale(self.robustness);
        for mv_i in 0..self.num_mv {
            let base_weight = self.mv_base_move_weights[mv_i];
            let live_weight = mv_weights.get(mv_i).copied().unwrap_or(base_weight).max(0.0);
            for b in 0..self.n_blocks {
                let span_b = self.block_spans[b].max(1) as f64;
                let diag_val = 2.0 * (live_weight * r_rob_scale) / span_b;
                let idx = (b * self.num_mv) + mv_i;
                p_du[(idx, idx)] += diag_val;
            }
        }

        // MV Steady-State Target Guidance (from Stage 1 LP/QP)
        // Drives MVs smoothly toward Stage 1's rank-feasible, economically optimal steady-state targets.
        if has_economic_or_conflict && ss_res.solved {
            let mut rem_span = vec![0.0_f64; self.n_blocks];
            let mut acc_span = 0.0_f64;
            for b in (0..self.n_blocks).rev() {
                acc_span += self.block_spans[b].max(1) as f64;
                rem_span[b] = acc_span;
            }
            let total_span = rem_span.first().copied().unwrap_or(1.0).max(1.0);
            let span_norm = (self.m_horizon as f64) / total_span;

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

                let w_eff_mv = econ_weight * span_norm;
                let target_error = ss_res.mv_targets[mv_i] - current_mvs[mv_i];

                for step_j in 0..self.n_blocks {
                    let idx_j = (step_j * self.num_mv) + mv_i;
                    q_vec[idx_j] += -2.0 * w_eff_mv * target_error * rem_span[step_j];
                }

                for step_j in 0..self.n_blocks {
                    let idx_j = (step_j * self.num_mv) + mv_i;
                    for step_k in 0..self.n_blocks {
                        let idx_k = (step_k * self.num_mv) + mv_i;
                        let shared = rem_span[usize::max(step_j, step_k)];
                        p_du[(idx_j, idx_k)] += 2.0 * w_eff_mv * shared;
                    }
                }
            }
        }

        // Asymmetric Soft CV Slack Penalties: Separate ε+ (Dyn ECE High, Rank High) and ε- (Dyn ECE Low, Rank Low).
        // Rank differentiation uses sorted unique ACTIVE rank tiers with full non-collapsing separation across
        // ALL active tiers (fixes top-tier collapse on 5+ rank controllers like DC4 [5, 10, 20, 30, 40, 50]!).
        let active_rank_tiers: Vec<u32> = (0..self.num_cv)
            .flat_map(|i| {
                let mut v = Vec::with_capacity(2);
                if dyn_hi_active[i] {
                    v.push(self.cv_ranks_high[i]);
                }
                if dyn_lo_active[i] {
                    v.push(self.cv_ranks_low[i]);
                }
                v
            })
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        let max_tier = active_rank_tiers.len().saturating_sub(1);
        let tier_ratio = if max_tier == 0 {
            1.0
        } else {
            10.0_f64.powf(5.5 / (max_tier as f64)).clamp(12.0, 40.0)
        };

        let mut slack_quad_hi = vec![0.0_f64; self.active_hi_cvs.len()];
        let mut slack_quad_lo = vec![0.0_f64; self.active_lo_cvs.len()];
        let n_hi_cv = self.active_hi_cvs.len();
        let n_lo_cv = self.active_lo_cvs.len();

        for (hi_pos, &cv_i) in self.active_hi_cvs.iter().enumerate() {
            let slack_weight = self.cv_slack_weights[cv_i];
            let tier_pos = active_rank_tiers
                .binary_search(&self.cv_ranks_high[cv_i])
                .unwrap_or(max_tier);
            let tier_diff = max_tier.saturating_sub(tier_pos) as i32;
            let scaled_w_hi = slack_weight * tier_ratio.powi(tier_diff);
            let ece_hi = eff_dyn_ece_hi[cv_i];
            let quad_hi = 2.0 * (scaled_w_hi / (ece_hi * ece_hi));
            let lin_hi = scaled_w_hi / ece_hi;
            slack_quad_hi[hi_pos] = quad_hi;
            for t in 0..self.p_horizon {
                q_vec[eps_hi_offset + (t * n_hi_cv) + hi_pos] = lin_hi;
            }
        }
        for (lo_pos, &cv_i) in self.active_lo_cvs.iter().enumerate() {
            let slack_weight = self.cv_slack_weights[cv_i];
            let tier_pos = active_rank_tiers
                .binary_search(&self.cv_ranks_low[cv_i])
                .unwrap_or(max_tier);
            let tier_diff = max_tier.saturating_sub(tier_pos) as i32;
            let scaled_w_lo = slack_weight * tier_ratio.powi(tier_diff);
            let ece_lo = eff_dyn_ece_lo[cv_i];
            let quad_lo = 2.0 * (scaled_w_lo / (ece_lo * ece_lo));
            let lin_lo = scaled_w_lo / ece_lo;
            slack_quad_lo[lo_pos] = quad_lo;
            for t in 0..self.p_horizon {
                q_vec[eps_lo_offset + (t * n_lo_cv) + lo_pos] = lin_lo;
            }
        }

        // Build upper-triangular CSC directly from p_du + active slack diagonals
        let mut p_col_ptr = Vec::with_capacity(n_vars + 1);
        let mut p_row_val = Vec::with_capacity((n_delta_u * (n_delta_u + 1)) / 2 + n_slack);
        let mut p_values = Vec::with_capacity(p_row_val.capacity());
        p_col_ptr.push(0);
        for c in 0..n_delta_u {
            for r in 0..=c {
                let val = p_du[(r, c)];
                if val.abs() > 1e-12 {
                    p_row_val.push(r);
                    p_values.push(val);
                }
            }
            p_col_ptr.push(p_values.len());
        }
        for t in 0..self.p_horizon {
            for hi_pos in 0..n_hi_cv {
                let col = eps_hi_offset + (t * n_hi_cv) + hi_pos;
                let val = slack_quad_hi[hi_pos];
                if val.abs() > 1e-12 {
                    p_row_val.push(col);
                    p_values.push(val);
                }
                p_col_ptr.push(p_values.len());
            }
        }
        for t in 0..self.p_horizon {
            for lo_pos in 0..n_lo_cv {
                let col = eps_lo_offset + (t * n_lo_cv) + lo_pos;
                let val = slack_quad_lo[lo_pos];
                if val.abs() > 1e-12 {
                    p_row_val.push(col);
                    p_values.push(val);
                }
                p_col_ptr.push(p_values.len());
            }
        }
        let p_dynamic_csc = CscMatrix::new(n_vars, n_vars, p_col_ptr, p_row_val, p_values);
        let q_slice = q_vec;

        // --- 6. Build Stage 2 Constraint Bounds (Asymmetric MaxMove Up/Down + Directional Anti-Windup) ---
        let eff_rate_up: Vec<f64> = (0..self.num_mv)
            .map(|mv_i| {
                let available = mv_available.get(mv_i).copied().unwrap_or(true);
                let windup = mv_windup.get(mv_i).copied().unwrap_or(MvWindupStatus::Free);
                if available && !windup.blocks_up() {
                    self.mv_rate_up[mv_i]
                } else {
                    0.0
                }
            })
            .collect();
        let eff_rate_down: Vec<f64> = (0..self.num_mv)
            .map(|mv_i| {
                let available = mv_available.get(mv_i).copied().unwrap_or(true);
                let windup = mv_windup.get(mv_i).copied().unwrap_or(MvWindupStatus::Free);
                if available && !windup.blocks_down() {
                    self.mv_rate_down[mv_i]
                } else {
                    0.0
                }
            })
            .collect();

        let mv_constraints = 4 * n_delta_u;
        let soft_cv_constraints = n_slack;
        let slack_nn_constraints = n_slack;
        let total_constraint_rows = mv_constraints + soft_cv_constraints + slack_nn_constraints;
        let mut b_constraints = Vec::with_capacity(total_constraint_rows);

        // Block 1: MV Upward Rate Limits (+ΔU_b <= span_b * MaxMoveUp; 0 when Windup High/Both)
        for b in 0..self.n_blocks {
            let span_b = self.block_spans[b].max(1) as f64;
            for mv_i in 0..self.num_mv {
                b_constraints.push(eff_rate_up[mv_i] * span_b);
            }
        }

        // Block 2: MV Downward Rate Limits (-ΔU_b <= span_b * MaxMoveDown; 0 when Windup Low/Both)
        for b in 0..self.n_blocks {
            let span_b = self.block_spans[b].max(1) as f64;
            for mv_i in 0..self.num_mv {
                b_constraints.push(eff_rate_down[mv_i] * span_b);
            }
        }

        // Block 3: MV Absolute Upper Limits (with ramp-back relaxation using downward rate if currently above high)
        for b in 0..self.n_blocks {
            let max_reach = (self.move_times[b] + self.block_spans[b]) as f64;
            for mv_i in 0..self.num_mv {
                let (_, hi) = sanitized_mv_bounds[mv_i];
                let dist_to_high = hi - current_mvs[mv_i];
                let min_feasible = -(max_reach * eff_rate_down[mv_i]);
                b_constraints.push(dist_to_high.max(min_feasible));
            }
        }

        // Block 4: MV Absolute Lower Limits (with ramp-back relaxation using upward rate if currently below low)
        for b in 0..self.n_blocks {
            let max_reach = (self.move_times[b] + self.block_spans[b]) as f64;
            for mv_i in 0..self.num_mv {
                let (lo, _) = sanitized_mv_bounds[mv_i];
                let dist_to_low = current_mvs[mv_i] - lo;
                let min_feasible = -(max_reach * eff_rate_up[mv_i]);
                b_constraints.push(dist_to_low.max(min_feasible));
            }
        }

        // Block 5: Soft CV Upper Bounds (ACTIVE upper limits only!)
        for t in 0..self.p_horizon {
            for &cv_i in &self.active_hi_cvs {
                let flat = (t * self.num_cv) + cv_i;
                let (_, hi) = sanitized_cv_bounds[cv_i];
                b_constraints.push(hi - free_response[flat]);
            }
        }

        // Block 6: Soft CV Lower Bounds (ACTIVE lower limits only!)
        for t in 0..self.p_horizon {
            for &cv_i in &self.active_lo_cvs {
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

        let mut open_loop_pvs_eu = free_response.as_slice().to_vec();
        for t in 0..self.p_horizon {
            for cv_i in 0..self.num_cv {
                if self.cv_transforms[cv_i].is_active() {
                    let idx = t * self.num_cv + cv_i;
                    open_loop_pvs_eu[idx] = self.cv_transforms[cv_i].inverse(open_loop_pvs_eu[idx]);
                }
            }
        }

        let mut solver = match solver_result {
            Ok(solver) => solver,
            Err(e) => {
                println!("   ❌ Solver initialization failed: {:?}", e);
                return DmcResult {
                    next_move: vec![0.0; self.num_mv],
                    future_plan: vec![0.0; self.plan_horizon * self.num_mv],
                    predicted_pvs: open_loop_pvs_eu.clone(),
                    open_loop_pvs: open_loop_pvs_eu,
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

                // Apply directional anti-windup safety clamp (eliminates ~1e-9 solver noise) and `min_move` deadband
                let next_move: Vec<f64> = (0..self.num_mv)
                    .map(|i| {
                        let mut du = delta_u[i];
                        let w = mv_windup.get(i).copied().unwrap_or(MvWindupStatus::Free);
                        if w.blocks_up() {
                            du = du.min(0.0);
                        }
                        if w.blocks_down() {
                            du = du.max(0.0);
                        }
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

                // Expand blocked Δu_b back into a per-scan MV delta trajectory over `plan_horizon`
                // so trends, OPC UA `FuturePlan`, and total move sums match the exact physical ramp!
                let mut expanded_plan = vec![0.0_f64; self.plan_horizon * self.num_mv];
                for b in 0..self.n_blocks {
                    let t_b = self.move_times[b];
                    let span_b = self.block_spans[b].max(1);
                    let denom = span_b as f64;
                    for s in 0..span_b {
                        let scan = t_b + s;
                        if scan >= self.plan_horizon {
                            break;
                        }
                        for mv_i in 0..self.num_mv {
                            expanded_plan[scan * self.num_mv + mv_i] =
                                delta_u[b * self.num_mv + mv_i] / denom;
                        }
                    }
                }

                DmcResult {
                    next_move,
                    future_plan: expanded_plan,
                    predicted_pvs: predicted_pvs_eu,
                    open_loop_pvs: open_loop_pvs_eu,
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
                    future_plan: vec![0.0; self.plan_horizon * self.num_mv],
                    predicted_pvs: open_loop_pvs_eu.clone(),
                    open_loop_pvs: open_loop_pvs_eu,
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
