// src/steady_state.rs
//
// Stage 1 Steady-State Target Optimizer (Lexicographic Ranked LP/QP)
//
// Runs before the Stage 2 Dynamic Move Calculator each scan:
//   1. Resolves CV constraint feasibility strictly by CV Rank (Rank 1 -> Rank 2 -> ... -> Rank N).
//      Within the same rank, unavoidable violations are shared by engineering-unit ECE High / ECE Low.
//   2. Within the rank-optimal feasible region, minimizes linear economic LP Cost
//      (c_mv^T * u_ss + c_cv^T * y_ss) plus a small quadratic tie-breaker for unique targets.

use crate::config::MvWindupStatus;
use clarabel::algebra::CscMatrix;
use clarabel::solver::{DefaultSettings, DefaultSolver, IPSolver, SolverStatus, SupportedConeT};
use nalgebra::DMatrix;
use std::collections::BTreeSet;

const SLACK_UNLOCKED_BOUND: f64 = 1e9;
const SLACK_LOCK_TOL: f64 = 1e-5;
const FEASIBILITY_ZERO_TOL: f64 = 1e-4;

/// Sentinel CV priority rank indicating a disabled / monitoring-only limit side
/// (matches the classic DMCplus/DMC3 convention where Rank 9999 is ignored).
pub const RANK_DISABLED: u32 = 9999;

/// Sentinel Equal Concern Error (ECE) indicating a disabled / zero-concern limit side
/// (`>= 1e6` drives `1 / ECE^2` to zero and skips the limit side completely).
pub const ECE_DISABLED: f64 = 1e6;

/// Returns `true` when a priority rank is active (`1..9999`).
/// `0` and `>= 9999` mean disabled / monitoring-only.
#[inline]
pub fn is_rank_active(rank: u32) -> bool {
    rank > 0 && rank < RANK_DISABLED
}

/// Returns `true` when an Equal Concern Error value is active (`< 1e6`).
/// Note: small values (`<= 0`) are clamped to a tight positive floor, never treated as Off.
#[inline]
pub fn is_ece_active(ece: f64) -> bool {
    ece.is_finite() && ece < ECE_DISABLED
}

/// Returns `true` when a CV limit side (High or Low) is actively enforced by the solver.
#[inline]
pub fn is_limit_active(rank: u32, ece: f64) -> bool {
    is_rank_active(rank) && is_ece_active(ece)
}

/// Inputs for Stage 1 Steady-State LP/QP target calculation.
pub struct SteadyStateInput<'a> {
    /// Steady-state gain matrix G (num_cv × num_mv), typically S[P - 1]
    pub gain_matrix: &'a DMatrix<f64>,
    /// Open-loop steady-state CV prediction (free_response at t = P - 1)
    pub y_ss_free: &'a [f64],
    /// Current MV values (engineering units)
    pub u_curr: &'a [f64],
    /// Sanitized MV lower limits (mv_low[j] <= mv_high[j])
    pub mv_low: &'a [f64],
    /// Sanitized MV upper limits
    pub mv_high: &'a [f64],
    /// Per-MV availability (true = RCAS active, false = frozen at Δu_ss = 0)
    pub mv_available: &'a [bool],
    /// Optional directional anti-windup clamp per MV (empty slice = all `Free`).
    /// `High` blocks upward SS travel (`Δu_ss <= 0`), `Low` blocks downward SS travel (`Δu_ss >= 0`).
    pub mv_windup: &'a [MvWindupStatus],
    /// Optional per-MV steady-state travel limit (0.0 = unlimited within [mv_low, mv_high])
    pub mv_max_ss_move: &'a [f64],
    /// Linear economic LP cost per MV ($/unit: <0 maximize, >0 minimize)
    pub mv_lp_costs: &'a [f64],
    /// Small quadratic regularization per MV for unique steady-state solution
    pub mv_quad_costs: &'a [f64],
    /// Optional explicit MV target tracking weight (>0 pulls toward mv_targets)
    pub mv_target_weights: &'a [f64],
    /// Explicit MV economic targets (used when mv_target_weights[j] > 0)
    pub mv_targets: &'a [f64],
    /// Effective steady-state CV lower bounds (Target mode with active weight sets low == high == target)
    pub cv_low: &'a [f64],
    /// Effective steady-state CV upper bounds
    pub cv_high: &'a [f64],
    /// CV High-limit priority ranks (1 = highest priority, higher number = lower priority)
    pub cv_ranks_high: &'a [u32],
    /// CV Low-limit priority ranks (1 = highest priority, higher number = lower priority)
    pub cv_ranks_low: &'a [u32],
    /// Equal Concern Error Upper per CV (engineering units, > 0)
    pub cv_ece_high: &'a [f64],
    /// Equal Concern Error Lower per CV (engineering units, > 0)
    pub cv_ece_low: &'a [f64],
    /// Linear economic LP cost per CV ($/unit: <0 maximize, >0 minimize)
    pub cv_lp_costs: &'a [f64],
    /// Solver tolerance
    pub solver_tolerance: f64,
    /// Solver max iterations
    pub max_iterations: usize,
}

/// Optimal steady-state targets returned by Stage 1.
#[derive(Debug, Clone)]
pub struct SteadyStateResult {
    pub mv_targets: Vec<f64>,
    pub cv_targets: Vec<f64>,
    #[allow(dead_code)]
    pub delta_u_ss: Vec<f64>,
    #[allow(dead_code)]
    pub slack_high: Vec<f64>,
    #[allow(dead_code)]
    pub slack_low: Vec<f64>,
    /// Dual shadow prices from the final economic LP/QP pass (>= 0; > 0 when constraint is active & binding)
    #[allow(dead_code)]
    pub mv_shadow_high: Vec<f64>,
    #[allow(dead_code)]
    pub mv_shadow_low: Vec<f64>,
    #[allow(dead_code)]
    pub cv_shadow_high: Vec<f64>,
    #[allow(dead_code)]
    pub cv_shadow_low: Vec<f64>,
    pub feasible: bool,
    pub solved: bool,
}

/// Solve the Stage 1 Lexicographic Ranked Steady-State LP/QP.
pub fn solve_steady_state(input: &SteadyStateInput) -> SteadyStateResult {
    let num_cv = input.y_ss_free.len();
    let num_mv = input.u_curr.len();

    if num_mv == 0 || num_cv == 0 {
        return SteadyStateResult {
            mv_targets: input.u_curr.to_vec(),
            cv_targets: input.y_ss_free.to_vec(),
            delta_u_ss: vec![0.0; num_mv],
            slack_high: vec![0.0; num_cv],
            slack_low: vec![0.0; num_cv],
            mv_shadow_high: vec![0.0; num_mv],
            mv_shadow_low: vec![0.0; num_mv],
            cv_shadow_high: vec![0.0; num_cv],
            cv_shadow_low: vec![0.0; num_cv],
            feasible: true,
            solved: true,
        };
    }

    // Decision vector: z = [Δu_ss (num_mv), ε+ (num_cv), ε- (num_cv)]
    let n_vars = num_mv + 2 * num_cv;
    let eps_hi_offset = num_mv;
    let eps_lo_offset = num_mv + num_cv;

    // Constraints (A_ss * z <= b_ss):
    //   [0 .. num_mv]                   :  Δu_ss <= u_ub
    //   [num_mv .. 2*num_mv]            : -Δu_ss <= u_lb
    //   [2*num_mv .. +num_cv]           :  G*Δu_ss - ε+ <= y_hi - y_ss_free
    //   [+num_cv .. +num_cv]            : -G*Δu_ss - ε- <= y_ss_free - y_lo
    //   [+num_cv .. +2*num_cv]          : -ε+ <= 0, -ε- <= 0
    //   [+2*num_cv .. +2*num_cv]        :  ε+ <= lock_hi, ε- <= lock_lo
    let n_con = 2 * num_mv + 6 * num_cv;
    let mut a_dense = DMatrix::zeros(n_con, n_vars);

    let row_mv_ub = 0;
    let row_mv_lb = num_mv;
    let row_cv_ub = 2 * num_mv;
    let row_cv_lb = row_cv_ub + num_cv;
    let row_eps_hi_nn = row_cv_lb + num_cv;
    let row_eps_lo_nn = row_eps_hi_nn + num_cv;
    let row_eps_hi_lock = row_eps_lo_nn + num_cv;
    let row_eps_lo_lock = row_eps_hi_lock + num_cv;

    for j in 0..num_mv {
        a_dense[(row_mv_ub + j, j)] = 1.0;
        a_dense[(row_mv_lb + j, j)] = -1.0;
    }

    // Determine per-side limit activity: Rank == 0 / >= 9999 or ECE >= 1e6 disables that side completely.
    let hi_active: Vec<bool> = (0..num_cv)
        .map(|i| is_limit_active(input.cv_ranks_high[i], input.cv_ece_high[i]))
        .collect();
    let lo_active: Vec<bool> = (0..num_cv)
        .map(|i| is_limit_active(input.cv_ranks_low[i], input.cv_ece_low[i]))
        .collect();

    for i in 0..num_cv {
        for j in 0..num_mv {
            let g_ij = input.gain_matrix[(i, j)];
            if hi_active[i] {
                a_dense[(row_cv_ub + i, j)] = g_ij;
            }
            if lo_active[i] {
                a_dense[(row_cv_lb + i, j)] = -g_ij;
            }
        }
        a_dense[(row_cv_ub + i, eps_hi_offset + i)] = -1.0;
        a_dense[(row_cv_lb + i, eps_lo_offset + i)] = -1.0;

        a_dense[(row_eps_hi_nn + i, eps_hi_offset + i)] = -1.0;
        a_dense[(row_eps_lo_nn + i, eps_lo_offset + i)] = -1.0;

        a_dense[(row_eps_hi_lock + i, eps_hi_offset + i)] = 1.0;
        a_dense[(row_eps_lo_lock + i, eps_lo_offset + i)] = 1.0;
    }

    let a_csc = to_csc(&a_dense);

    // Base RHS vector (constant except for lock_hi / lock_lo rows updated per pass)
    let mut b = vec![0.0; n_con];
    for j in 0..num_mv {
        let avail = input.mv_available.get(j).copied().unwrap_or(true);
        let windup = input.mv_windup.get(j).copied().unwrap_or(MvWindupStatus::Free);
        if avail {
            let ss_cap = input.mv_max_ss_move.get(j).copied().unwrap_or(0.0);
            let ub = input.mv_high[j] - input.u_curr[j];
            let lb = input.u_curr[j] - input.mv_low[j];
            let mut eff_ub = if ss_cap > 1e-9 && ub > 0.0 { ub.min(ss_cap) } else { ub };
            let mut eff_lb = if ss_cap > 1e-9 && lb > 0.0 { lb.min(ss_cap) } else { lb };
            if windup.blocks_up() {
                eff_ub = eff_ub.min(0.0);
            }
            if windup.blocks_down() {
                eff_lb = eff_lb.min(0.0);
            }
            b[row_mv_ub + j] = eff_ub;
            b[row_mv_lb + j] = eff_lb;
        } else {
            b[row_mv_ub + j] = 0.0;
            b[row_mv_lb + j] = 0.0;
        }
    }
    for i in 0..num_cv {
        // Inactive sides have zeroed G rows so 0 - ε <= 1.0 is trivially satisfied at ε = 0 (O(1) RHS, zero 1e9 scaling noise!).
        b[row_cv_ub + i] = if hi_active[i] {
            input.cv_high[i] - input.y_ss_free[i]
        } else {
            1.0
        };
        b[row_cv_lb + i] = if lo_active[i] {
            input.y_ss_free[i] - input.cv_low[i]
        } else {
            1.0
        };
        b[row_eps_hi_nn + i] = 0.0;
        b[row_eps_lo_nn + i] = 0.0;
        b[row_eps_hi_lock + i] = if hi_active[i] { SLACK_UNLOCKED_BOUND } else { 1.0 };
        b[row_eps_lo_lock + i] = if lo_active[i] { SLACK_UNLOCKED_BOUND } else { 1.0 };
    }

    // Collect distinct ACTIVE CV ranks across BOTH High and Low limits, sorted ascending (1 = highest priority)
    let ranks: Vec<u32> = (0..num_cv)
        .flat_map(|i| {
            let mut v = Vec::with_capacity(2);
            if hi_active[i] {
                v.push(input.cv_ranks_high[i]);
            }
            if lo_active[i] {
                v.push(input.cv_ranks_low[i]);
            }
            v
        })
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();

    let mut locked_hi: Vec<f64> = (0..num_cv)
        .map(|i| if hi_active[i] { SLACK_UNLOCKED_BOUND } else { 1.0 })
        .collect();
    let mut locked_lo: Vec<f64> = (0..num_cv)
        .map(|i| if lo_active[i] { SLACK_UNLOCKED_BOUND } else { 1.0 })
        .collect();
    let mut best_delta_u = vec![0.0; num_mv];
    let mut best_slack_hi = vec![0.0; num_cv];
    let mut best_slack_lo = vec![0.0; num_cv];
    let mut mv_shadow_high = vec![0.0; num_mv];
    let mut mv_shadow_low = vec![0.0; num_mv];
    let mut cv_shadow_high = vec![0.0; num_cv];
    let mut cv_shadow_low = vec![0.0; num_cv];
    let mut any_solved = false;

    // --- Pass 1..K: Lexicographic Split High/Low CV Rank Feasibility ---
    for &rank in &ranks {
        let mut p_diag = vec![0.0; n_vars];
        let mut q = vec![0.0; n_vars];

        // Tiny regularization on Δu_ss keeps Hessian PD
        for j in 0..num_mv {
            p_diag[j] = 1e-8;
        }

        // Penalize ONLY active limits belonging to the current rank using asymmetric engineering-unit ECE
        for i in 0..num_cv {
            if hi_active[i] && input.cv_ranks_high[i] == rank {
                let ece_hi = input.cv_ece_high[i].max(1e-4);
                p_diag[eps_hi_offset + i] = 2.0 / (ece_hi * ece_hi);
                q[eps_hi_offset + i] = 1e-2 / ece_hi;
            }
            if lo_active[i] && input.cv_ranks_low[i] == rank {
                let ece_lo = input.cv_ece_low[i].max(1e-4);
                p_diag[eps_lo_offset + i] = 2.0 / (ece_lo * ece_lo);
                q[eps_lo_offset + i] = 1e-2 / ece_lo;
            }
        }

        for i in 0..num_cv {
            b[row_eps_hi_lock + i] = locked_hi[i];
            b[row_eps_lo_lock + i] = locked_lo[i];
        }

        let p_csc = diag_csc(&p_diag);
        if let Some((x, _z)) = solve_clarabel(&p_csc, &q, &a_csc, &b, input.solver_tolerance, input.max_iterations) {
            any_solved = true;
            best_delta_u = x[0..num_mv].to_vec();

            // Compute exact physical limit violations for ACTIVE limit sides only.
            for i in 0..num_cv {
                let mut y_i = input.y_ss_free[i];
                for j in 0..num_mv {
                    y_i += input.gain_matrix[(i, j)] * best_delta_u[j];
                }
                best_slack_hi[i] = if hi_active[i] { (y_i - input.cv_high[i]).max(0.0) } else { 0.0 };
                best_slack_lo[i] = if lo_active[i] { (input.cv_low[i] - y_i).max(0.0) } else { 0.0 };
            }

            // Lock each active high/low limit in this rank to its optimal minimum violation
            for i in 0..num_cv {
                if hi_active[i] && input.cv_ranks_high[i] == rank {
                    locked_hi[i] = best_slack_hi[i] + SLACK_LOCK_TOL;
                }
                if lo_active[i] && input.cv_ranks_low[i] == rank {
                    locked_lo[i] = best_slack_lo[i] + SLACK_LOCK_TOL;
                }
            }

            // Fast path: if all lower-priority ACTIVE limits are ALSO zero-violation at this point,
            // lock them at 0 and jump straight to the economic LP pass.
            let remaining_all_feasible = (0..num_cv).all(|i| {
                (!hi_active[i] || input.cv_ranks_high[i] <= rank || best_slack_hi[i] <= FEASIBILITY_ZERO_TOL)
                    && (!lo_active[i] || input.cv_ranks_low[i] <= rank || best_slack_lo[i] <= FEASIBILITY_ZERO_TOL)
            });
            if remaining_all_feasible {
                for i in 0..num_cv {
                    if hi_active[i] && input.cv_ranks_high[i] > rank {
                        locked_hi[i] = SLACK_LOCK_TOL;
                    }
                    if lo_active[i] && input.cv_ranks_low[i] > rank {
                        locked_lo[i] = SLACK_LOCK_TOL;
                    }
                }
                break;
            }
        } else {
            break;
        }
    }

    // --- Final Pass: Economic LP/QP Optimization inside Rank-Optimal Feasible Set ---
    if any_solved || ranks.is_empty() {
        let mut p_diag = vec![0.0; n_vars];
        let mut q = vec![0.0; n_vars];

        // MV linear LP cost + quadratic tie-breaker + optional MV target tracking
        for j in 0..num_mv {
            let quad_reg = input.mv_quad_costs.get(j).copied().unwrap_or(1e-4).max(1e-6);
            let mut p_jj = 2.0 * quad_reg;
            let mut q_j = input.mv_lp_costs.get(j).copied().unwrap_or(0.0);

            let tgt_w = input.mv_target_weights.get(j).copied().unwrap_or(0.0).max(0.0);
            if tgt_w > 0.0 {
                let tgt = input.mv_targets.get(j).copied().unwrap_or(input.u_curr[j]);
                let err = tgt - input.u_curr[j];
                // tgt_w * (Δu - err)^2 = tgt_w * Δu^2 - 2 * tgt_w * err * Δu + const
                p_jj += 2.0 * tgt_w;
                q_j += -2.0 * tgt_w * err;
            }

            p_diag[j] = p_jj;
            q[j] = q_j;
        }

        // CV linear LP cost: c_cv^T * (y_ss_free + G * Δu_ss) => (G^T * c_cv)^T * Δu_ss
        for i in 0..num_cv {
            let c_cv = input.cv_lp_costs.get(i).copied().unwrap_or(0.0);
            if c_cv.abs() > 1e-12 {
                for j in 0..num_mv {
                    q[j] += c_cv * input.gain_matrix[(i, j)];
                }
            }
        }

        // Keep tiny positive slack penalty so active slacks stay tightly at minimum inside lock tolerance,
        // and inactive slacks stay at 0 with clean PD conditioning.
        for i in 0..num_cv {
            if hi_active[i] {
                let ece_hi = input.cv_ece_high[i].max(1e-4);
                p_diag[eps_hi_offset + i] = 1e-4 / (ece_hi * ece_hi);
                q[eps_hi_offset + i] = 1e-3 / ece_hi;
            } else {
                p_diag[eps_hi_offset + i] = 1.0;
                q[eps_hi_offset + i] = 0.0;
            }
            if lo_active[i] {
                let ece_lo = input.cv_ece_low[i].max(1e-4);
                p_diag[eps_lo_offset + i] = 1e-4 / (ece_lo * ece_lo);
                q[eps_lo_offset + i] = 1e-3 / ece_lo;
            } else {
                p_diag[eps_lo_offset + i] = 1.0;
                q[eps_lo_offset + i] = 0.0;
            }

            b[row_eps_hi_lock + i] = locked_hi[i];
            b[row_eps_lo_lock + i] = locked_lo[i];
        }

        let p_csc = diag_csc(&p_diag);
        if let Some((x, z)) = solve_clarabel(&p_csc, &q, &a_csc, &b, input.solver_tolerance, input.max_iterations) {
            any_solved = true;
            best_delta_u = x[0..num_mv].to_vec();
            if z.len() >= row_cv_lb + num_cv {
                mv_shadow_high = z[row_mv_ub..row_mv_ub + num_mv].to_vec();
                mv_shadow_low = z[row_mv_lb..row_mv_lb + num_mv].to_vec();
                cv_shadow_high = (0..num_cv)
                    .map(|i| if hi_active[i] { z[row_cv_ub + i] } else { 0.0 })
                    .collect();
                cv_shadow_low = (0..num_cv)
                    .map(|i| if lo_active[i] { z[row_cv_lb + i] } else { 0.0 })
                    .collect();
            }
        }
    }

    let mv_targets: Vec<f64> = (0..num_mv)
        .map(|j| input.u_curr[j] + best_delta_u[j])
        .collect();

    let mut cv_targets = vec![0.0; num_cv];
    for i in 0..num_cv {
        let mut y = input.y_ss_free[i];
        for j in 0..num_mv {
            y += input.gain_matrix[(i, j)] * best_delta_u[j];
        }
        cv_targets[i] = y;
        best_slack_hi[i] = if hi_active[i] { (y - input.cv_high[i]).max(0.0) } else { 0.0 };
        best_slack_lo[i] = if lo_active[i] { (input.cv_low[i] - y).max(0.0) } else { 0.0 };
    }

    let feasible = best_slack_hi.iter().all(|&s| s <= FEASIBILITY_ZERO_TOL)
        && best_slack_lo.iter().all(|&s| s <= FEASIBILITY_ZERO_TOL);

    SteadyStateResult {
        mv_targets,
        cv_targets,
        delta_u_ss: best_delta_u,
        slack_high: best_slack_hi,
        slack_low: best_slack_lo,
        mv_shadow_high,
        mv_shadow_low,
        cv_shadow_high,
        cv_shadow_low,
        feasible,
        solved: any_solved,
    }
}

fn solve_clarabel(
    p: &CscMatrix<f64>,
    q: &[f64],
    a: &CscMatrix<f64>,
    b: &[f64],
    tol: f64,
    max_iter: usize,
) -> Option<(Vec<f64>, Vec<f64>)> {
    let cones = [SupportedConeT::NonnegativeConeT(b.len())];
    let mut settings = DefaultSettings::default();
    settings.presolve_enable = false;
    settings.verbose = false;
    let eff_tol = if tol.is_finite() && tol > 0.0 {
        tol.min(1e-6)
    } else {
        1e-7
    };
    settings.tol_gap_abs = eff_tol;
    settings.tol_gap_rel = eff_tol;
    settings.tol_feas = eff_tol;
    if max_iter > 0 {
        settings.max_iter = max_iter.max(100) as u32;
    }

    let mut solver = DefaultSolver::new(p, q, a, b, &cones, settings).ok()?;
    solver.solve();
    match solver.solution.status {
        SolverStatus::Solved | SolverStatus::AlmostSolved => Some((solver.solution.x, solver.solution.z)),
        _ => None,
    }
}

fn diag_csc(diag: &[f64]) -> CscMatrix<f64> {
    let n = diag.len();
    let mut col_ptr = vec![0; n + 1];
    let mut row_val = Vec::with_capacity(n);
    let mut values = Vec::with_capacity(n);
    let mut count = 0;
    for (i, &v) in diag.iter().enumerate() {
        if v.abs() > 1e-15 {
            row_val.push(i);
            values.push(v);
            count += 1;
        }
        col_ptr[i + 1] = count;
    }
    CscMatrix::new(n, n, col_ptr, row_val, values)
}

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
