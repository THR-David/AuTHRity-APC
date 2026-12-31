// src/dmc.rs
use crate::config::{DisturbanceModel, MvWindupStatus, UnifiedModel};
use crate::steady_state::{is_limit_active, solve_steady_state, SteadyStateInput};
use clarabel::algebra::CscMatrix;
use clarabel::solver::{
    DefaultSettings, DefaultSolver, IPSolver, SolverStatus, SupportedConeT,
};
use nalgebra::{DMatrix, DVector};
use std::collections::VecDeque;

/// Filtered velocity/ramp observer gain for integrating CVs (dual-integrator disturbance model).
/// 0.5 converges exponentially with zero steady-state offset while damping measurement noise.
const INTEGRATOR_RAMP_GAIN: f64 = 0.5;

/// Base Stage-2 soft-constraint penalty scale (scaled per CV by `1 / DynECE^2` and rank tier separation).
const BASE_SLACK_WEIGHT: f64 = 1000.0;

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
    /// Active Stage-2 soft upper/lower CV slack slots `(t, cv_i)` in strictly ascending row order
    /// (skips disabled sides AND initial deadtime / inverse-response steps `t < cv_p_start_scans[cv_i]`).
    hi_slack_slots: Vec<(usize, usize)>,
    lo_slack_slots: Vec<(usize, usize)>,
    cv_p_start_scans: Vec<usize>,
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
    /// Temporary Stage-1 target overrides used during AuTHRity Identify (`OperatingMode = 3`).
    /// Strictly lower priority than all active CV constraint ranks.
    mv_excitation_targets: Vec<Option<f64>>,
    mv_excitation_weight: f64,

    // Open-loop free-response memory (unforced trajectory for [k, k+1, ..., k+P-1], in transformed Xf space)
    free_response_state: Option<Vec<f64>>,
    /// Per-CV ring buffer of past one-step predictions `[ŷ(k-D), ..., ŷ(k-1)]` for deadtime-compensated analyzer bias.
    predicted_history: Vec<VecDeque<f64>>,
    prev_mvs: Option<Vec<f64>>,
    last_raw_pvs: Option<Vec<f64>>,
    scans_since_pv_change: Vec<usize>,
    sample_time_sec: f64,

    // CV Configuration (Split Ranks, SS vs Dyn ECE, LP Cost, Bias Filter, Disturbance Observer, Intermittent, Ramps, Transforms)
    cv_ece_high: Vec<f64>,
    cv_ece_low: Vec<f64>,
    cv_dyn_ece_high: Vec<f64>,
    cv_dyn_ece_low: Vec<f64>,
    cv_ranks_high: Vec<u32>,
    cv_ranks_low: Vec<u32>,
    cv_bias_filters: Vec<f64>,
    cv_disturbance_model: Vec<DisturbanceModel>,
    cv_disturbance_alpha: Vec<f64>,
    cv_analyzer_delay_scans: Vec<usize>,
    cv_is_integrating: Vec<bool>,
    cv_ramp_horizon_min: Vec<f64>,
    cv_ramp_max_imbalance: Vec<f64>,
    cv_is_intermittent: Vec<bool>,
    cv_intermittent_timeout_scans: Vec<usize>,
    cv_bias_frozen: Vec<bool>,
    cv_transforms: Vec<crate::config::VariableTransform>,
    /// Master dynamic robustness detuning dial (`0.0` = nominal .. `10.0` = conservative).
    robustness: f64,

    // DV (Disturbance Variable) Support
    dv_coefficients: Vec<Vec<Vec<f64>>>, // [cv][dv][time]
    prev_dv_values: Option<Vec<f64>>,    // Last measured DV values
}

impl DmcController {
    /// Solve the 2×2 Discrete Algebraic Riccati Equation (Joseph-form recursion) for a scalar-output
    /// disturbance state model `x(k+1) = A x(k) + [0, w]^T`, `y(k) = x_0(k) + v(k)`, returning steady-state
    /// Kalman filter gains `(L_0, L_1)` guaranteed to place observer poles strictly inside the unit circle.
    pub fn solve_2x2_kalman_gains(a: [[f64; 2]; 2], q_22: f64, r: f64) -> (f64, f64) {
        let q22 = q_22.max(1e-9);
        let rv = r.max(1e-9);
        let mut p = [[1.0, 0.0], [0.0, 1.0]];
        let mut l0 = 0.0;
        let mut l1 = 0.0;

        for _ in 0..160 {
            // P_pred = A P A^T + Q
            let ap00 = a[0][0] * p[0][0] + a[0][1] * p[1][0];
            let ap01 = a[0][0] * p[0][1] + a[0][1] * p[1][1];
            let ap10 = a[1][0] * p[0][0] + a[1][1] * p[1][0];
            let ap11 = a[1][0] * p[0][1] + a[1][1] * p[1][1];

            let pp00 = ap00 * a[0][0] + ap01 * a[0][1];
            let pp01 = ap00 * a[1][0] + ap01 * a[1][1];
            let pp10 = ap10 * a[0][0] + ap11 * a[0][1];
            let pp11 = ap10 * a[1][0] + ap11 * a[1][1] + q22;

            // S = C P_pred C^T + R = pp00 + R
            let s = (pp00 + rv).max(1e-12);
            let nl0 = pp00 / s;
            let nl1 = pp10 / s;

            // Joseph update: P = (I - L C) P_pred (I - L C)^T + L R L^T
            // I - L C = [[1 - nl0, 0], [-nl1, 1]]
            let k00 = 1.0 - nl0;
            let k10 = -nl1;
            let kp00 = k00 * pp00;
            let kp01 = k00 * pp01;
            let kp10 = k10 * pp00 + pp10;
            let kp11 = k10 * pp01 + pp11;

            p[0][0] = kp00 * k00 + nl0 * nl0 * rv;
            p[0][1] = kp00 * k10 + kp01 + nl0 * nl1 * rv;
            p[1][0] = kp10 * k00 + nl1 * nl0 * rv;
            p[1][1] = kp10 * k10 + kp11 + nl1 * nl1 * rv;

            if (nl0 - l0).abs() < 1e-11 && (nl1 - l1).abs() < 1e-11 {
                l0 = nl0;
                l1 = nl1;
                break;
            }
            l0 = nl0;
            l1 = nl1;
        }
        (l0.clamp(0.0, 1.0), l1)
    }

    /// Estimate a CV's dominant lag time constant (in scans) directly from its active MV step-response curves
    /// (`t_63 - t_05` median across non-zero curves) for zero-tuning `Auto` disturbance lag.
    fn estimate_dominant_tau_scans(cv_curves: &[Vec<f64>], p_horizon: usize) -> f64 {
        let mut taus: Vec<f64> = Vec::new();
        for curve in cv_curves {
            if curve.len() < 3 {
                continue;
            }
            let ss = curve.last().copied().unwrap_or(0.0).abs();
            if ss < 1e-9 {
                continue;
            }
            let mut t05: Option<usize> = None;
            let mut t63: Option<usize> = None;
            for (k, &v) in curve.iter().enumerate() {
                let frac = v.abs() / ss;
                if t05.is_none() && frac >= 0.05 {
                    t05 = Some(k);
                }
                if t63.is_none() && frac >= 0.632 {
                    t63 = Some(k);
                    break;
                }
            }
            if let (Some(a), Some(b)) = (t05, t63) {
                let tau = (b.saturating_sub(a)).max(2) as f64;
                taus.push(tau);
            }
        }
        if taus.is_empty() {
            return (p_horizon as f64 * 0.15).clamp(3.0, 20.0);
        }
        taus.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let med = taus[taus.len() / 2];
        med.clamp(2.0, (p_horizon as f64 * 0.4).max(3.0))
    }

    /// Auto-detect minimum MV deadtime (in scans) for a CV: the earliest step `t` where any active
    /// MV curve reaches >= 2% of its peak magnitude (clamped to leave >= 2 active horizon steps).
    fn estimate_min_deadtime_scans(cv_curves: &[Vec<f64>], p_horizon: usize) -> usize {
        let max_skip = p_horizon.saturating_sub(2);
        let mut best: Option<usize> = None;
        for curve in cv_curves {
            let peak = curve.iter().map(|v| v.abs()).fold(0.0_f64, f64::max);
            if peak < 1e-9 {
                continue;
            }
            let thresh = 0.02 * peak;
            if let Some(first_t) = curve.iter().position(|v| v.abs() >= thresh) {
                best = Some(best.map_or(first_t, |prev| prev.min(first_t)));
            }
        }
        best.unwrap_or(0).min(max_skip)
    }

    /// Build the Stage-2 MV move schedule `(move_times, block_spans)`.
    /// - When `move_blocking == false` (or `P <= 6` / `M <= 3` / `M >= P`): classic dense `[0, 1, ..., M-1]`, spans `[1; M]`.
    /// - When `move_blocking == true`: places EXACTLY `M` non-uniform blocks with increasing spacing across `~75%` of `P`
    ///   (keeping `[0, 1, 2]` exact 1-scan moves, then smoothly stretching blocks toward steady state).
    pub fn build_move_block_schedule(
        p_horizon: usize,
        m_horizon: usize,
        move_blocking: bool,
    ) -> (Vec<usize>, Vec<usize>) {
        let p = p_horizon.max(1);
        let m = m_horizon.clamp(1, p);
        if !move_blocking || p <= 6 || m <= 3 || m >= p {
            return ((0..m).collect(), vec![1; m]);
        }
        let n_blocks = m;
        let t_end = ((p as f64 * 0.75).round() as usize)
            .max(n_blocks)
            .min(p - 1);

        let mut times = Vec::with_capacity(n_blocks);
        times.push(0);
        times.push(1);
        times.push(2);
        let rem = n_blocks - 3;
        let n_gaps = rem.saturating_sub(1);
        let total_span = t_end.saturating_sub(3);
        let extra = total_span.saturating_sub(n_gaps) as f64;
        for k in 0..rem {
            let t_k = if n_gaps == 0 {
                t_end
            } else {
                let frac = (k as f64) / (n_gaps as f64);
                3 + ((k as f64) + extra * frac.powf(2.2)).round() as usize
            };
            let prev = *times.last().unwrap();
            let max_allowed = p - 1 - (rem - 1 - k);
            times.push(t_k.max(prev + 1).min(max_allowed));
        }

        let mut spans = Vec::with_capacity(n_blocks);
        for b in 0..n_blocks {
            if b + 1 < n_blocks {
                spans.push((times[b + 1] - times[b]).max(1));
            } else {
                let prev_span = spans.last().copied().unwrap_or(1);
                let tail_avail = p.saturating_sub(times[b]).max(1);
                spans.push(prev_span.min(tail_avail).max(1));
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

        // Per-CV Prediction Start Window (`P_start`): skip Stage-2 slacks & tracking weights during
        // unavoidable initial MV deadtime (auto) or explicit inverse-response window (`prediction_start_min > 0`).
        let max_p_skip = p_horizon.saturating_sub(2);
        let cv_p_start_scans: Vec<usize> = model.variables.cvs.iter().enumerate()
            .map(|(cv_i, cv)| {
                if cv.prediction_start_min.is_finite() && cv.prediction_start_min > 1e-6 {
                    (((cv.prediction_start_min * 60.0) / sample_time_sec).round() as usize).min(max_p_skip)
                } else {
                    let curves = step_coefficients.get(cv_i).map(|v| v.as_slice()).unwrap_or(&[]);
                    Self::estimate_min_deadtime_scans(curves, p_horizon)
                }
            })
            .collect();

        // Only allocate Stage-2 slack variables & rows for ACTIVE dynamic limit sides at `t >= P_start[cv_i]`!
        let mut hi_slack_slots: Vec<(usize, usize)> = Vec::new();
        let mut lo_slack_slots: Vec<(usize, usize)> = Vec::new();
        for t in 0..p_horizon {
            for cv_i in 0..num_cv {
                if t >= cv_p_start_scans[cv_i]
                    && crate::steady_state::is_limit_active(cv_ranks_high[cv_i], cv_dyn_ece_high[cv_i])
                {
                    hi_slack_slots.push((t, cv_i));
                }
            }
        }
        for t in 0..p_horizon {
            for cv_i in 0..num_cv {
                if t >= cv_p_start_scans[cv_i]
                    && crate::steady_state::is_limit_active(cv_ranks_low[cv_i], cv_dyn_ece_low[cv_i])
                {
                    lo_slack_slots.push((t, cv_i));
                }
            }
        }
        let num_slack_hi = hi_slack_slots.len();
        let num_slack_lo = lo_slack_slots.len();
        let num_slack = num_slack_hi + num_slack_lo;
        let n_total_vars = n_delta_u + num_slack;
        let cv_bias_filters: Vec<f64> = model.variables.cvs.iter()
            .map(|cv| if cv.bias_filter.is_finite() { cv.bias_filter.clamp(0.01, 1.0) } else { 1.0 })
            .collect();
        let cv_disturbance_model: Vec<DisturbanceModel> = model.variables.cvs.iter()
            .map(|cv| cv.disturbance_model)
            .collect();
        let cv_disturbance_alpha: Vec<f64> = model.variables.cvs.iter().enumerate()
            .map(|(cv_i, cv)| {
                let tau_scans = if cv.disturbance_tau_min.is_finite() && cv.disturbance_tau_min > 1e-6 {
                    ((cv.disturbance_tau_min * 60.0) / sample_time_sec).clamp(1.0, (p_horizon as f64).max(2.0))
                } else {
                    let curves = step_coefficients.get(cv_i).map(|v| v.as_slice()).unwrap_or(&[]);
                    Self::estimate_dominant_tau_scans(curves, p_horizon)
                };
                (-1.0 / tau_scans).exp().clamp(0.2, 0.985)
            })
            .collect();
        let cv_analyzer_delay_scans: Vec<usize> = model.variables.cvs.iter()
            .map(|cv| {
                if cv.analyzer_delay_min.is_finite() && cv.analyzer_delay_min > 1e-6 {
                    ((cv.analyzer_delay_min * 60.0) / sample_time_sec)
                        .round()
                        .clamp(1.0, (p_horizon as f64).max(1.0)) as usize
                } else {
                    0
                }
            })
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

        println!(
            "   -> Dimensions: {} CVs, {} MVs, {} DVs, {} ΔU Vars ({} blocks -> {} scans), {} Slacks (ε+, ε-)",
            num_cv, num_mv, num_dv, n_delta_u, n_blocks, plan_horizon, num_slack
        );
        println!(
            "   -> Features: MoveBlocking={}, Integrators={}, Ranks={:?}",
            model.tuning.move_blocking,
            cv_is_integrating.iter().any(|&x| x),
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

        let mut col_ptr = Vec::with_capacity(n_total_vars + 1);
        let mut row_val = Vec::with_capacity(2 * num_slack + n_delta_u * (4 + num_slack / 2));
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

                // Block 5: Soft CV Upper (+A * ΔU) for ACTIVE upper limits at t >= P_start[cv_i]
                for (s_idx, &(t, cv_i)) in hi_slack_slots.iter().enumerate() {
                    if t < t_start {
                        continue;
                    }
                    let flat = (t * num_cv) + cv_i;
                    let a_val = matrix_a[(flat, col_idx)];
                    if a_val.abs() > 1e-12 {
                        row_val.push(soft_constraint_start + s_idx);
                        values.push(a_val);
                    }
                }

                // Block 6: Soft CV Lower (-A * ΔU) for ACTIVE lower limits at t >= P_start[cv_i]
                for (s_idx, &(t, cv_i)) in lo_slack_slots.iter().enumerate() {
                    if t < t_start {
                        continue;
                    }
                    let flat = (t * num_cv) + cv_i;
                    let a_val = matrix_a[(flat, col_idx)];
                    if a_val.abs() > 1e-12 {
                        row_val.push(soft_constraint_start + num_slack_hi + s_idx);
                        values.push(-a_val);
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
            .map(|mv| mv.optimization_mode)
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
            hi_slack_slots,
            lo_slack_slots,
            cv_p_start_scans,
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
            mv_excitation_targets: vec![None; num_mv],
            mv_excitation_weight: 10.0,
            free_response_state: None,
            predicted_history: (0..num_cv).map(|_| VecDeque::new()).collect(),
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
            cv_bias_filters,
            cv_disturbance_model,
            cv_disturbance_alpha,
            cv_analyzer_delay_scans,
            cv_is_integrating,
            cv_ramp_horizon_min,
            cv_ramp_max_imbalance,
            cv_is_intermittent,
            cv_intermittent_timeout_scans,
            cv_bias_frozen: vec![false; num_cv],
            cv_transforms,
            robustness: model.tuning.robustness.clamp(0.0, 10.0),
            dv_coefficients,
            prev_dv_values: None,
        }
    }

    /// Reset internal open-loop prediction memory (call when entering Idle or after fault/reconnect).
    pub fn reset_state(&mut self) {
        self.free_response_state = None;
        for q in &mut self.predicted_history {
            q.clear();
        }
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

    /// Rebuild Stage-2 active soft-CV slack slots and CSC constraint matrix whenever a CV limit side
    /// transitions between active and disabled (`rank >= 9999` or `dyn_ece >= 1e6`) live online.
    fn rebuild_dynamic_constraints(&mut self) {
        let n_delta_u = self.num_mv * self.n_blocks;
        let mut hi_slack_slots: Vec<(usize, usize)> = Vec::new();
        let mut lo_slack_slots: Vec<(usize, usize)> = Vec::new();
        for t in 0..self.p_horizon {
            for cv_i in 0..self.num_cv {
                if t >= self.cv_p_start_scans[cv_i]
                    && crate::steady_state::is_limit_active(
                        self.cv_ranks_high[cv_i],
                        self.cv_dyn_ece_high[cv_i],
                    )
                {
                    hi_slack_slots.push((t, cv_i));
                }
            }
        }
        for t in 0..self.p_horizon {
            for cv_i in 0..self.num_cv {
                if t >= self.cv_p_start_scans[cv_i]
                    && crate::steady_state::is_limit_active(
                        self.cv_ranks_low[cv_i],
                        self.cv_dyn_ece_low[cv_i],
                    )
                {
                    lo_slack_slots.push((t, cv_i));
                }
            }
        }
        let num_slack_hi = hi_slack_slots.len();
        let num_slack_lo = lo_slack_slots.len();
        let num_slack = num_slack_hi + num_slack_lo;
        let n_total_vars = n_delta_u + num_slack;

        let mv_constraints = 4 * n_delta_u;
        let soft_cv_constraints = num_slack;
        let slack_positive_constraints = num_slack;
        let total_constraints = mv_constraints + soft_cv_constraints + slack_positive_constraints;

        let soft_constraint_start = mv_constraints;
        let slack_nn_start = mv_constraints + soft_cv_constraints;

        let mut col_ptr = Vec::with_capacity(n_total_vars + 1);
        let mut row_val = Vec::with_capacity(2 * num_slack + n_delta_u * (4 + num_slack / 2));
        let mut values = Vec::with_capacity(row_val.capacity());
        col_ptr.push(0);

        for step_j in 0..self.n_blocks {
            let t_start = self.move_times[step_j];
            for mv_i in 0..self.num_mv {
                let col_idx = (step_j * self.num_mv) + mv_i;

                row_val.push(col_idx);
                values.push(1.0);
                row_val.push(n_delta_u + col_idx);
                values.push(-1.0);

                for step_k in step_j..self.n_blocks {
                    row_val.push((2 * n_delta_u) + (step_k * self.num_mv) + mv_i);
                    values.push(1.0);
                }
                for step_k in step_j..self.n_blocks {
                    row_val.push((3 * n_delta_u) + (step_k * self.num_mv) + mv_i);
                    values.push(-1.0);
                }
                for (s_idx, &(t, cv_i)) in hi_slack_slots.iter().enumerate() {
                    if t < t_start {
                        continue;
                    }
                    let flat = (t * self.num_cv) + cv_i;
                    let a_val = self.matrix_a[(flat, col_idx)];
                    if a_val.abs() > 1e-12 {
                        row_val.push(soft_constraint_start + s_idx);
                        values.push(a_val);
                    }
                }
                for (s_idx, &(t, cv_i)) in lo_slack_slots.iter().enumerate() {
                    if t < t_start {
                        continue;
                    }
                    let flat = (t * self.num_cv) + cv_i;
                    let a_val = self.matrix_a[(flat, col_idx)];
                    if a_val.abs() > 1e-12 {
                        row_val.push(soft_constraint_start + num_slack_hi + s_idx);
                        values.push(-a_val);
                    }
                }
                col_ptr.push(values.len());
            }
        }

        for s_idx in 0..num_slack_hi {
            row_val.push(soft_constraint_start + s_idx);
            values.push(-1.0);
            row_val.push(slack_nn_start + s_idx);
            values.push(-1.0);
            col_ptr.push(values.len());
        }
        for s_idx in 0..num_slack_lo {
            row_val.push(soft_constraint_start + num_slack_hi + s_idx);
            values.push(-1.0);
            row_val.push(slack_nn_start + num_slack_hi + s_idx);
            values.push(-1.0);
            col_ptr.push(values.len());
        }

        self.hi_slack_slots = hi_slack_slots;
        self.lo_slack_slots = lo_slack_slots;
        self.num_slack_hi = num_slack_hi;
        self.num_slack_lo = num_slack_lo;
        self.a_constraints_csc =
            CscMatrix::new(total_constraints, n_total_vars, col_ptr, row_val, values);
    }

    /// Update live per-CV tuning parameters from OPC UA (`RankHigh/Low`, `EceHigh/Low`,
    /// `DynEceHigh/Low`, `BiasFilter`). Rebuilds Stage-2 slack slots only if an active-side mask flips.
    #[allow(clippy::too_many_arguments)]
    pub fn set_live_cv_tuning(
        &mut self,
        ranks_high: &[u32],
        ranks_low: &[u32],
        ece_high: &[f64],
        ece_low: &[f64],
        dyn_ece_high: &[f64],
        dyn_ece_low: &[f64],
        bias_filters: &[f64],
    ) {
        let mut active_mask_changed = false;
        for i in 0..self.num_cv {
            let old_hi = crate::steady_state::is_limit_active(
                self.cv_ranks_high[i],
                self.cv_dyn_ece_high[i],
            );
            let old_lo = crate::steady_state::is_limit_active(
                self.cv_ranks_low[i],
                self.cv_dyn_ece_low[i],
            );

            if let Some(&r) = ranks_high.get(i) {
                self.cv_ranks_high[i] = r.clamp(1, 9999);
            }
            if let Some(&r) = ranks_low.get(i) {
                self.cv_ranks_low[i] = r.clamp(1, 9999);
            }
            if let Some(&v) = ece_high.get(i) {
                if v.is_finite() && v > 1e-9 {
                    self.cv_ece_high[i] = v;
                }
            }
            if let Some(&v) = ece_low.get(i) {
                if v.is_finite() && v > 1e-9 {
                    self.cv_ece_low[i] = v;
                }
            }
            if let Some(&v) = dyn_ece_high.get(i) {
                if v.is_finite() && v > 1e-9 {
                    self.cv_dyn_ece_high[i] = v;
                }
            }
            if let Some(&v) = dyn_ece_low.get(i) {
                if v.is_finite() && v > 1e-9 {
                    self.cv_dyn_ece_low[i] = v;
                }
            }
            if let Some(&v) = bias_filters.get(i) {
                if v.is_finite() {
                    self.cv_bias_filters[i] = v.clamp(0.01, 1.0);
                }
            }

            let new_hi = crate::steady_state::is_limit_active(
                self.cv_ranks_high[i],
                self.cv_dyn_ece_high[i],
            );
            let new_lo = crate::steady_state::is_limit_active(
                self.cv_ranks_low[i],
                self.cv_dyn_ece_low[i],
            );
            if old_hi != new_hi || old_lo != new_lo {
                active_mask_changed = true;
            }
        }
        if active_mask_changed {
            self.rebuild_dynamic_constraints();
        }
    }

    /// Freeze/unfreeze per-CV disturbance observer updates (e.g. during Phase-0 FreezeCvBias interlock).
    pub fn set_cv_bias_frozen(&mut self, frozen: &[bool]) {
        for i in 0..self.num_cv {
            self.cv_bias_frozen[i] = frozen.get(i).copied().unwrap_or(false);
        }
    }

    /// Set temporary Stage-1 MV excitation targets for AuTHRity Identify (`OperatingMode = 3`).
    /// Excited MVs track their requested target strictly below all active CV constraint ranks,
    /// while passive MVs suppress normal LP economics and coordinate to protect CV limits.
    pub fn set_mv_excitation_targets(&mut self, targets: &[Option<f64>], weight: f64) {
        self.mv_excitation_weight = if weight.is_finite() && weight > 0.0 {
            weight.clamp(0.1, 1000.0)
        } else {
            10.0
        };
        for i in 0..self.num_mv {
            self.mv_excitation_targets[i] = targets
                .get(i)
                .copied()
                .flatten()
                .filter(|v| v.is_finite());
        }
    }

    /// Clear all Identify excitation overrides and restore normal MV optimization objectives.
    pub fn clear_mv_excitation_targets(&mut self) {
        for slot in &mut self.mv_excitation_targets {
            *slot = None;
        }
    }

    /// Update live per-MV tuning parameters from OPC UA (`LpCost`, `MaxUp`, `MaxDn`,
    /// `MaxSsMove`, `MinMove`).
    pub fn set_live_mv_tuning(
        &mut self,
        lp_costs: &[f64],
        max_up: &[f64],
        max_dn: &[f64],
        max_ss_moves: &[f64],
        min_moves: &[f64],
    ) {
        for i in 0..self.num_mv {
            if let Some(&v) = lp_costs.get(i) {
                if v.is_finite() {
                    self.mv_lp_costs[i] = v;
                }
            }
            if let Some(&v) = max_up.get(i) {
                if v.is_finite() {
                    self.mv_rate_up[i] = v.abs();
                }
            }
            if let Some(&v) = max_dn.get(i) {
                if v.is_finite() {
                    self.mv_rate_down[i] = v.abs();
                }
            }
            if let Some(&v) = max_ss_moves.get(i) {
                if v.is_finite() {
                    self.mv_max_ss_moves[i] = v.max(0.0);
                }
            }
            if let Some(&v) = min_moves.get(i) {
                if v.is_finite() {
                    self.mv_min_moves[i] = v.max(0.0);
                }
            }
        }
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
        current_mvs: &[f64],
        current_dvs: &[f64],
        mv_targets: &[f64],
        dynamic_min: &[f64],
        dynamic_max: &[f64],
        cv_min: &[f64],
        cv_max: &[f64],
        mv_weights: &[f64],
        commit: bool,
    ) -> DmcResult {
        let all_available = vec![true; self.num_mv];
        self.next_move_with_availability(
            current_pvs,
            current_mvs,
            current_dvs,
            mv_targets,
            dynamic_min,
            dynamic_max,
            cv_min,
            cv_max,
            mv_weights,
            &all_available,
            commit,
        )
    }

    /// Non-destructive preview solve: computes the exact next move, open-loop free response,
    /// closed-loop prediction horizon, and Stage-1 targets WITHOUT altering internal observer memory.
    #[allow(clippy::too_many_arguments)]
    #[allow(dead_code)]
    pub fn preview_move_with_availability(
        &mut self,
        current_pvs: &[f64],
        current_mvs: &[f64],
        current_dvs: &[f64],
        mv_targets: &[f64],
        dynamic_min: &[f64],
        dynamic_max: &[f64],
        cv_min: &[f64],
        cv_max: &[f64],
        mv_weights: &[f64],
        mv_available: &[bool],
    ) -> DmcResult {
        let free_windup = vec![MvWindupStatus::Free; self.num_mv];
        self.preview_move_with_windup(
            current_pvs,
            current_mvs,
            current_dvs,
            mv_targets,
            dynamic_min,
            dynamic_max,
            cv_min,
            cv_max,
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
        current_mvs: &[f64],
        current_dvs: &[f64],
        mv_targets: &[f64],
        dynamic_min: &[f64],
        dynamic_max: &[f64],
        cv_min: &[f64],
        cv_max: &[f64],
        mv_weights: &[f64],
        mv_available: &[bool],
        mv_windup: &[MvWindupStatus],
    ) -> DmcResult {
        let saved_free = self.free_response_state.clone();
        let saved_pred_hist = self.predicted_history.clone();
        let saved_mvs = self.prev_mvs.clone();
        let saved_raw_pvs = self.last_raw_pvs.clone();
        let saved_dvs = self.prev_dv_values.clone();
        let saved_stale = self.scans_since_pv_change.clone();

        let res = self.next_move_with_windup(
            current_pvs,
            current_mvs,
            current_dvs,
            mv_targets,
            dynamic_min,
            dynamic_max,
            cv_min,
            cv_max,
            mv_weights,
            mv_available,
            mv_windup,
            false,
        );

        self.free_response_state = saved_free;
        self.predicted_history = saved_pred_hist;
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
        current_mvs: &[f64],
        current_dvs: &[f64],
        mv_targets: &[f64],      // MV Ideal Resting Value targets (Target mode)
        dynamic_min: &[f64],     // MV lower limits
        dynamic_max: &[f64],     // MV upper limits
        cv_min: &[f64],          // CV lower limits (Low == High = Setpoint; Low < High = Zone)
        cv_max: &[f64],          // CV upper limits
        mv_weights: &[f64],      // MV move suppression weights (dynamic from OPC UA)
        mv_available: &[bool],   // Per-MV availability (true = RCAS active, false = frozen)
        commit: bool,
    ) -> DmcResult {
        let free_windup = vec![MvWindupStatus::Free; self.num_mv];
        self.next_move_with_windup(
            current_pvs,
            current_mvs,
            current_dvs,
            mv_targets,
            dynamic_min,
            dynamic_max,
            cv_min,
            cv_max,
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
        current_mvs: &[f64],
        current_dvs: &[f64],
        mv_targets: &[f64],          // MV Ideal Resting Value targets (Target mode)
        dynamic_min: &[f64],         // MV lower limits
        dynamic_max: &[f64],         // MV upper limits
        cv_min: &[f64],              // CV lower limits (Low == High = Setpoint; Low < High = Zone)
        cv_max: &[f64],              // CV upper limits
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

        // --- 1. SHIFT-AND-CORRECT: Open-Loop Free Response & Kalman State Observer Update ---
        let mut free_response = DVector::zeros(total_preds);
        let mut cv_bias = vec![0.0; self.num_cv];
        let mut next_pred_history = self.predicted_history.clone();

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

            // Step 1b: Measure raw innovation e(k) — deadtime-compensated against ŷ(k - D) when analyzer_delay > 0!
            for cv_i in 0..self.num_cv {
                let d_scans = self.cv_analyzer_delay_scans[cv_i];
                let ref_pred = if d_scans > 0 && next_pred_history[cv_i].len() >= d_scans {
                    next_pred_history[cv_i].front().copied().unwrap_or(y_curr[cv_i])
                } else {
                    y_curr[cv_i]
                };
                cv_bias[cv_i] = current_pvs[cv_i] - ref_pred;
            }

            // Step 1c: Shift left by 1 scan so free_response covers [k+1, k+2, ..., k+P]
            for t in 0..(self.p_horizon.saturating_sub(1)) {
                for cv_i in 0..self.num_cv {
                    let dst = t * self.num_cv + cv_i;
                    let src = (t + 1) * self.num_cv + cv_i;
                    free_response[dst] = y_curr[src];
                }
            }

            // Tail extrapolation at t = P - 1 (exact exponential decay for Kalman InputDist/OutputRamp, linear for Integrators)
            let last_t = self.p_horizon - 1;
            for cv_i in 0..self.num_cv {
                let last_idx = last_t * self.num_cv + cv_i;
                if self.p_horizon >= 2 {
                    let prev_last_idx = (self.p_horizon - 2) * self.num_cv + cv_i;
                    let slope = y_curr[last_idx] - y_curr[prev_last_idx];
                    if self.cv_is_integrating[cv_i] {
                        free_response[last_idx] = y_curr[last_idx] + slope;
                    } else if matches!(
                        self.cv_disturbance_model[cv_i],
                        DisturbanceModel::InputDisturbance | DisturbanceModel::OutputRamp
                    ) {
                        free_response[last_idx] =
                            y_curr[last_idx] + self.cv_disturbance_alpha[cv_i] * slope;
                    } else {
                        free_response[last_idx] = y_curr[last_idx];
                    }
                } else {
                    free_response[last_idx] = y_curr[last_idx];
                }
            }

            // Step 1d: Kalman Disturbance State Observer correction (with Intermittent & Deadtime Compensation)
            let rob_bias_scale = Self::robustness_bias_scale(self.robustness);
            for cv_i in 0..self.num_cv {
                let d_scans = self.cv_analyzer_delay_scans[cv_i];
                let apply_update = if self.cv_bias_frozen[cv_i] {
                    false
                } else if self.cv_is_intermittent[cv_i] {
                    pv_fresh[cv_i]
                        && self.scans_since_pv_change[cv_i] <= self.cv_intermittent_timeout_scans[cv_i]
                } else {
                    true
                };

                if !apply_update {
                    // Still advance the deadtime prediction ring buffer in lockstep with real time!
                    if d_scans > 0 {
                        if next_pred_history[cv_i].len() >= d_scans {
                            next_pred_history[cv_i].pop_front();
                        }
                        next_pred_history[cv_i].push_back(y_curr[cv_i]);
                    }
                    continue;
                }

                let kf = (self.cv_bias_filters[cv_i] * rob_bias_scale).clamp(0.01, 1.0);
                let err = cv_bias[cv_i];

                if self.cv_is_integrating[cv_i] {
                    let filtered_err = kf * err;
                    for t in 0..self.p_horizon {
                        let idx = t * self.num_cv + cv_i;
                        let lag_j = (d_scans + t + 1) as f64;
                        free_response[idx] +=
                            filtered_err + INTEGRATOR_RAMP_GAIN * filtered_err * lag_j;
                    }
                    if d_scans > 0 {
                        let hist_len = next_pred_history[cv_i].len();
                        for (s, h_val) in next_pred_history[cv_i].iter_mut().enumerate() {
                            *h_val += filtered_err + INTEGRATOR_RAMP_GAIN * filtered_err * (s as f64);
                        }
                        if hist_len >= d_scans {
                            next_pred_history[cv_i].pop_front();
                        }
                        next_pred_history[cv_i].push_back(
                            y_curr[cv_i]
                                + filtered_err
                                + INTEGRATOR_RAMP_GAIN * filtered_err * (d_scans as f64),
                        );
                    }
                } else {
                    match self.cv_disturbance_model[cv_i] {
                        DisturbanceModel::OutputStep => {
                            let filtered_err = kf * err;
                            for t in 0..self.p_horizon {
                                free_response[t * self.num_cv + cv_i] += filtered_err;
                            }
                            if d_scans > 0 {
                                for h_val in next_pred_history[cv_i].iter_mut() {
                                    *h_val += filtered_err;
                                }
                                if next_pred_history[cv_i].len() >= d_scans {
                                    next_pred_history[cv_i].pop_front();
                                }
                                next_pred_history[cv_i].push_back(y_curr[cv_i] + filtered_err);
                            }
                        }
                        DisturbanceModel::InputDisturbance => {
                            // Exact 2-state Input-Load Kalman Observer:
                            //   x_d(k+1) = α x_d(k) + (1 - α) d(k),  d(k+1) = d(k) + w(k)
                            //   Δy(k + j) = [α^j L_x + (1 - α^j) L_d] * e(k)
                            // Scale Q_dd inversely with (1 - α)^2 so observer bandwidth is invariant to τ_d!
                            let alpha = self.cv_disturbance_alpha[cv_i];
                            let one_minus_a = (1.0 - alpha).max(0.02);
                            let q22 = 1.5 * (kf / one_minus_a) * (kf / one_minus_a);
                            let (l_x, l_d_raw) = Self::solve_2x2_kalman_gains(
                                [[alpha, 1.0 - alpha], [0.0, 1.0]],
                                q22,
                                1.0,
                            );
                            let l_d = l_d_raw.clamp(l_x, 6.0);
                            let eval_step = |j: usize| -> f64 {
                                let aj = alpha.powi(j as i32);
                                (aj * l_x + (1.0 - aj) * l_d) * err
                            };
                            for t in 0..self.p_horizon {
                                free_response[t * self.num_cv + cv_i] += eval_step(d_scans + t + 1);
                            }
                            if d_scans > 0 {
                                for (s, h_val) in next_pred_history[cv_i].iter_mut().enumerate() {
                                    *h_val += eval_step(s);
                                }
                                if next_pred_history[cv_i].len() >= d_scans {
                                    next_pred_history[cv_i].pop_front();
                                }
                                next_pred_history[cv_i].push_back(y_curr[cv_i] + eval_step(d_scans));
                            }
                        }
                        DisturbanceModel::OutputRamp => {
                            // Exact 2-state Damped-Ramp Kalman Observer:
                            //   p(k+1) = p(k) + v(k),  v(k+1) = γ v(k) + w(k)
                            //   Δy(k + j) = [L_p + L_v * (1 - γ^j)/(1 - γ)] * e(k)
                            let gamma = self.cv_disturbance_alpha[cv_i];
                            let q22 = 0.5 * kf * kf;
                            let (l_p, l_v_raw) = Self::solve_2x2_kalman_gains(
                                [[1.0, 1.0], [0.0, gamma]],
                                q22,
                                1.0,
                            );
                            let inv_one_minus_g = 1.0 / (1.0 - gamma).max(1e-4);
                            let l_v = l_v_raw.clamp(0.0, 1.0);
                            let eval_step = |j: usize| -> f64 {
                                let geom = (1.0 - gamma.powi(j as i32)) * inv_one_minus_g;
                                (l_p + l_v * geom) * err
                            };
                            for t in 0..self.p_horizon {
                                free_response[t * self.num_cv + cv_i] += eval_step(d_scans + t + 1);
                            }
                            if d_scans > 0 {
                                for (s, h_val) in next_pred_history[cv_i].iter_mut().enumerate() {
                                    *h_val += eval_step(s);
                                }
                                if next_pred_history[cv_i].len() >= d_scans {
                                    next_pred_history[cv_i].pop_front();
                                }
                                next_pred_history[cv_i].push_back(y_curr[cv_i] + eval_step(d_scans));
                            }
                        }
                    }
                }
            }
        } else {
            // Cold start: initialize flat open-loop prediction at current PV & seed deadtime history ring buffer
            for t in 0..self.p_horizon {
                for cv_i in 0..self.num_cv {
                    free_response[t * self.num_cv + cv_i] = current_pvs[cv_i];
                }
            }
            for cv_i in 0..self.num_cv {
                let d_scans = self.cv_analyzer_delay_scans[cv_i];
                next_pred_history[cv_i].clear();
                for _ in 0..d_scans {
                    next_pred_history[cv_i].push_back(current_pvs[cv_i]);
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

        for cv_i in 0..self.num_cv {
            let (lo, hi) = sanitized_cv_bounds[cv_i];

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
            } else {
                // Pure bounds: Low == High is a Setpoint CV; Low < High is a Zone CV.
                ss_cv_low.push(lo);
                ss_cv_high.push(hi);
            }
        }

        let mut eff_mv_lp_costs = Vec::with_capacity(self.num_mv);
        let mut ss_mv_target_weights = Vec::with_capacity(self.num_mv);
        let mut ss_mv_targets_in = Vec::with_capacity(self.num_mv);
        let mut any_mv_economic = false;
        let any_excitation_active = self.mv_excitation_targets.iter().any(|t| t.is_some());

        for mv_i in 0..self.num_mv {
            if any_excitation_active {
                // During AuTHRity Identify, suppress normal LP economics so passive MVs do not
                // drive the unit into corners, and let excited MVs track their excitation target
                // strictly below all active CV constraint ranks.
                eff_mv_lp_costs.push(0.0);
                if let Some(exc_tgt) = self.mv_excitation_targets[mv_i] {
                    any_mv_economic = true;
                    ss_mv_target_weights.push(self.mv_excitation_weight);
                    ss_mv_targets_in.push(exc_tgt);
                } else {
                    ss_mv_target_weights.push(0.0);
                    ss_mv_targets_in.push(current_mvs[mv_i]);
                }
                continue;
            }

            let mode = self.mv_optimization_modes[mv_i];
            let cfg_tgt_w = self.mv_target_weights[mv_i];

            let mv_cost = match mode {
                crate::config::MvOptimizationMode::MinCost => {
                    let c = self.mv_lp_costs[mv_i];
                    if c.abs() > 1e-12 {
                        any_mv_economic = true;
                    }
                    c
                }
                crate::config::MvOptimizationMode::MinMove
                | crate::config::MvOptimizationMode::Target => 0.0,
            };
            eff_mv_lp_costs.push(mv_cost);

            if mode == crate::config::MvOptimizationMode::Target && cfg_tgt_w > 0.0 {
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
            solver_tolerance: self.solver_tolerance,
            max_iterations: self.max_iterations,
        });

        let has_economic_or_conflict = any_mv_economic || !ss_res.feasible;

        // --- 4. STAGE 2: Dynamic Targets & Effective Weights (Owned exclusively by Dyn ECE!) ---
        let mut active_targets = vec![0.0; self.num_cv];
        let mut effective_cv_base_weights = vec![0.0; self.num_cv];
        let mut integrating_center_weights = vec![0.0; self.num_cv];
        let mut is_setpoint_cv = vec![false; self.num_cv];

        for cv_i in 0..self.num_cv {
            let (lo, hi) = sanitized_cv_bounds[cv_i];
            let mid = 0.5 * (lo + hi);
            let ss_cv_tgt = if self.cv_is_integrating[cv_i] {
                mid
            } else if ss_res.solved {
                ss_res.cv_targets[cv_i]
            } else {
                mid
            };
            active_targets[cv_i] = ss_cv_tgt;

            let is_setpoint = (hi - lo).abs() <= 1e-6;
            let hi_dyn_act = is_limit_active(self.cv_ranks_high[cv_i], self.cv_dyn_ece_high[cv_i]);
            let lo_dyn_act = is_limit_active(self.cv_ranks_low[cv_i], self.cv_dyn_ece_low[cv_i]);
            if is_setpoint && (hi_dyn_act || lo_dyn_act) {
                is_setpoint_cv[cv_i] = true;
                let ece = if current_pvs[cv_i] >= active_targets[cv_i] {
                    if hi_dyn_act { eff_dyn_ece_hi[cv_i] } else { eff_dyn_ece_lo[cv_i] }
                } else if lo_dyn_act {
                    eff_dyn_ece_lo[cv_i]
                } else {
                    eff_dyn_ece_hi[cv_i]
                };
                effective_cv_base_weights[cv_i] = 1.0 / (ece * ece);
            } else if self.cv_is_integrating[cv_i] && hi_dyn_act && lo_dyn_act && (hi - lo) > 1e-6 {
                // Smooth nonlinear averaging ("funnel") level centering for two-sided integrating zones:
                //   - Ultra-gentle near midpoint so the drum absorbs disturbances without whipping the MV
                //   - Smoothly intensifies via (1 + 15 * d^2) as PV approaches Low/High edges (e.g. 35%/65% on [30,70])
                //   - Tail-weighted over the horizon (see w_eff below) and normalized by 1/(P * ece * half_band)
                //     so total restoring pull is invariant to horizon length P and engineering units.
                let half_band = 0.5 * (hi - lo);
                let dist_norm = ((current_pvs[cv_i] - mid).abs() / half_band).clamp(0.0, 1.0);
                let ece = 0.5 * (eff_dyn_ece_hi[cv_i] + eff_dyn_ece_lo[cv_i]);
                let urgency = 1.0 + 15.0 * dist_norm * dist_norm;
                // Total integrated weight across horizon (sum_t phi(t) ≈ P / 3) = urgency / (8 * ece * half_band)
                integrating_center_weights[cv_i] =
                    (3.0 * urgency) / (8.0 * (self.p_horizon as f64) * ece * half_band);
            } else {
                // Self-regulating Zone CVs (and one-sided integrators) rely purely on L1+L2 soft constraints.
                effective_cv_base_weights[cv_i] = 0.0;
            }
        }

        // Per-step effective CV weight vector W_eff (skips t < P_start[cv_i] deadtime/inverse-response window!)
        let mut w_eff = DVector::zeros(total_preds);
        let p_denom = (self.p_horizon as f64).max(1.0);
        for t in 0..self.p_horizon {
            let tail_frac = ((t + 1) as f64) / p_denom;
            let tail_weight = tail_frac * tail_frac;
            for cv_i in 0..self.num_cv {
                if t >= self.cv_p_start_scans[cv_i] {
                    if integrating_center_weights[cv_i] > 0.0 {
                        w_eff[t * self.num_cv + cv_i] = integrating_center_weights[cv_i] * tail_weight;
                    } else {
                        w_eff[t * self.num_cv + cv_i] = effective_cv_base_weights[cv_i];
                    }
                }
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
        let any_cv_w = effective_cv_base_weights.iter().any(|&w| w > 1e-15)
            || integrating_center_weights.iter().any(|&w| w > 1e-15);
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
                // A pure-integrator MV (e.g. distillate draw FC_DIST_SP affecting ONLY an integrating
                // drum level) uses its full `lp_cost` in Stage 1 to optimize the product split, but in
                // Stage 2 must remain free to balance & center the integrating level (conservation of
                // mass naturally lands it at `mv_ss_targets[mv_i]` at steady state without draining the drum).
                let affects_self_reg = (0..self.num_cv).any(|cv_i| {
                    !self.cv_is_integrating[cv_i]
                        && self.gain_matrix[(cv_i, mv_i)].abs() > 1e-9
                });
                let affects_integrating = (0..self.num_cv).any(|cv_i| {
                    self.cv_is_integrating[cv_i]
                        && self.gain_matrix[(cv_i, mv_i)].abs() > 1e-9
                });
                let is_pure_integrator_mv = affects_integrating && !affects_self_reg;

                let configured_weight = self.mv_target_weights[mv_i];
                let econ_weight = if self.mv_excitation_targets[mv_i].is_some() {
                    self.mv_excitation_weight.max(1.0)
                } else if any_excitation_active {
                    if is_pure_integrator_mv { 0.0 } else { 1.0 }
                } else if configured_weight > 0.0 {
                    configured_weight
                } else if is_pure_integrator_mv {
                    0.0
                } else if eff_mv_lp_costs[mv_i].abs() > 1e-12 {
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

        let mut cv_quad_hi = vec![0.0_f64; self.num_cv];
        let mut cv_lin_hi = vec![0.0_f64; self.num_cv];
        let mut cv_quad_lo = vec![0.0_f64; self.num_cv];
        let mut cv_lin_lo = vec![0.0_f64; self.num_cv];
        for cv_i in 0..self.num_cv {
            if dyn_hi_active[cv_i] {
                let tier_pos = active_rank_tiers
                    .binary_search(&self.cv_ranks_high[cv_i])
                    .unwrap_or(max_tier);
                let tier_diff = max_tier.saturating_sub(tier_pos) as i32;
                let scaled_w_hi = BASE_SLACK_WEIGHT * tier_ratio.powi(tier_diff);
                let ece_hi = eff_dyn_ece_hi[cv_i];
                cv_quad_hi[cv_i] = 2.0 * (scaled_w_hi / (ece_hi * ece_hi));
                cv_lin_hi[cv_i] = scaled_w_hi / ece_hi;
            }
            if dyn_lo_active[cv_i] {
                let tier_pos = active_rank_tiers
                    .binary_search(&self.cv_ranks_low[cv_i])
                    .unwrap_or(max_tier);
                let tier_diff = max_tier.saturating_sub(tier_pos) as i32;
                let scaled_w_lo = BASE_SLACK_WEIGHT * tier_ratio.powi(tier_diff);
                let ece_lo = eff_dyn_ece_lo[cv_i];
                cv_quad_lo[cv_i] = 2.0 * (scaled_w_lo / (ece_lo * ece_lo));
                cv_lin_lo[cv_i] = scaled_w_lo / ece_lo;
            }
        }

        for (s_idx, &(_t, cv_i)) in self.hi_slack_slots.iter().enumerate() {
            q_vec[eps_hi_offset + s_idx] = cv_lin_hi[cv_i];
        }
        for (s_idx, &(_t, cv_i)) in self.lo_slack_slots.iter().enumerate() {
            q_vec[eps_lo_offset + s_idx] = cv_lin_lo[cv_i];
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
        for (s_idx, &(_t, cv_i)) in self.hi_slack_slots.iter().enumerate() {
            let col = eps_hi_offset + s_idx;
            let val = cv_quad_hi[cv_i];
            if val.abs() > 1e-12 {
                p_row_val.push(col);
                p_values.push(val);
            }
            p_col_ptr.push(p_values.len());
        }
        for (s_idx, &(_t, cv_i)) in self.lo_slack_slots.iter().enumerate() {
            let col = eps_lo_offset + s_idx;
            let val = cv_quad_lo[cv_i];
            if val.abs() > 1e-12 {
                p_row_val.push(col);
                p_values.push(val);
            }
            p_col_ptr.push(p_values.len());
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

        // Block 5: Soft CV Upper Bounds (ACTIVE upper limits at t >= P_start[cv_i] only!)
        // Setpoint CVs (lo == hi) are tracked smoothly via w_eff = 1/dyn_ece^2 toward Stage 1's rank-feasible
        // target so they aren't swamped by the 1000x L1+L2 limit-breach penalty against R / Robustness.
        for &(t, cv_i) in &self.hi_slack_slots {
            if is_setpoint_cv[cv_i] {
                b_constraints.push(1e9);
            } else {
                let flat = (t * self.num_cv) + cv_i;
                let (_, hi) = sanitized_cv_bounds[cv_i];
                b_constraints.push(hi - free_response[flat]);
            }
        }

        // Block 6: Soft CV Lower Bounds (ACTIVE lower limits at t >= P_start[cv_i] only!)
        for &(t, cv_i) in &self.lo_slack_slots {
            if is_setpoint_cv[cv_i] {
                b_constraints.push(1e9);
            } else {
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
                let fallback_ss_eu: Vec<f64> = (0..self.num_cv)
                    .map(|cv_i| {
                        if self.cv_is_integrating[cv_i] {
                            open_loop_pvs_eu[(self.p_horizon - 1) * self.num_cv + cv_i]
                        } else {
                            let v = ss_res.cv_targets.get(cv_i).copied().unwrap_or(active_targets[cv_i]);
                            self.cv_transforms[cv_i].inverse(v)
                        }
                    })
                    .collect();
                return DmcResult {
                    next_move: vec![0.0; self.num_mv],
                    future_plan: vec![0.0; self.plan_horizon * self.num_mv],
                    predicted_pvs: open_loop_pvs_eu.clone(),
                    open_loop_pvs: open_loop_pvs_eu,
                    status: SolverStatus::Unsolved,
                    cv_bias: vec![0.0; self.num_cv],
                    objective_value: 0.0,
                    mv_ss_targets: ss_res.mv_targets,
                    cv_ss_targets: fallback_ss_eu,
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
                        if self.cv_is_integrating[cv_i] {
                            // Stage 1 balances an integrating CV's slope (dy/dt = 0) rather than
                            // pinning it to midpoint; its predicted steady-state level is where
                            // Stage 2 settles at the end of the prediction horizon (t = P - 1).
                            predicted_pvs_eu[(self.p_horizon - 1) * self.num_cv + cv_i]
                        } else {
                            let v = ss_res.cv_targets.get(cv_i).copied().unwrap_or(active_targets[cv_i]);
                            self.cv_transforms[cv_i].inverse(v)
                        }
                    })
                    .collect();

                if commit {
                    self.free_response_state = Some(free_response.as_slice().to_vec());
                    self.predicted_history = next_pred_history;
                    self.prev_mvs = Some(current_mvs.to_vec());
                    self.last_raw_pvs = Some(raw_pvs.to_vec());
                    self.prev_dv_values = if self.num_dv > 0 && current_dvs.len() == self.num_dv {
                        Some(current_dvs.to_vec())
                    } else {
                        None
                    };
                } else {
                    self.free_response_state = None;
                    for q in &mut self.predicted_history {
                        q.clear();
                    }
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

                let fallback_ss_eu: Vec<f64> = (0..self.num_cv)
                    .map(|cv_i| {
                        if self.cv_is_integrating[cv_i] {
                            open_loop_pvs_eu[(self.p_horizon - 1) * self.num_cv + cv_i]
                        } else {
                            let v = ss_res.cv_targets.get(cv_i).copied().unwrap_or(active_targets[cv_i]);
                            self.cv_transforms[cv_i].inverse(v)
                        }
                    })
                    .collect();

                DmcResult {
                    next_move: vec![0.0; self.num_mv],
                    future_plan: vec![0.0; self.plan_horizon * self.num_mv],
                    predicted_pvs: open_loop_pvs_eu.clone(),
                    open_loop_pvs: open_loop_pvs_eu,
                    status,
                    cv_bias: vec![0.0; self.num_cv],
                    objective_value: 0.0,
                    mv_ss_targets: ss_res.mv_targets,
                    cv_ss_targets: fallback_ss_eu,
                }
            }
        }
    }
}
