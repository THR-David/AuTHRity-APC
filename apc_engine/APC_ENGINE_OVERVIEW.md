# APC Engine Overview (Two-Stage DMC)

This document explains how `apc_engine` executes Two-Stage Dynamic Matrix Control (DMC) at runtime over OPC UA.

- For DCS mode mapping and tag handshake details, see [DCS_ADAPTER_GUIDE.md](DCS_ADAPTER_GUIDE.md).
- For the complete JSON & OPC UA parameter contract, see Section 6 of [model_studio/ARCHITECTURE_INDEX.md](../model_studio/ARCHITECTURE_INDEX.md).

---

## Two-Stage Receding-Horizon Architecture

At every scan interval $T_s$, `apc_engine` solves a two-stage constrained optimization (`clarabel`) and applies **only the first move** $\Delta u[0]$:

### Stage 1 — Lexicographic Ranked Steady-State LP/QP (`steady_state.rs`)
1. **Priority-ordered constraint feasibility**: Solves active CV `[Low, High]` steady-state limits strictly in ascending priority rank (`1` = highest, split `rank` / `rank_low`; `9999` or `SS ECE >= 1e6` = disabled / indication-only). Conflicts within the same rank tier are balanced by Steady-State Equal Concern Error (`ece_high` / `ece_low`).
2. **Integrating / ramp CVs**: Balances the open-loop tail ramp slope to zero net steady-state ramp rate (or a corrective slope toward `[Low, High]` over `ramp_horizon_min`, capped by `ramp_max_imbalance`).
3. **Economic & resting-value optimization**: Within the feasible steady-state space, optimizes MV objectives according to each MV's `optimization_mode`:
   - `MinCost`: minimizes linear `lp_cost * Δu_ss` (negative = maximize MV, positive = minimize MV) with small quadratic tie-breaker `lp_quad_cost`.
   - `MinMove`: ignores `lp_cost` and minimizes movement needed to hold CV constraints.
   - `Target`: tracks an Ideal Resting Value (`target`, weighted by `target_weight`).
4. Respects MV limits, RCAS availability, directional anti-windup clamps, and steady-state travel limit (`max_ss_move`).

### Stage 2 — Sparse Constrained Dynamic QP (`dmc.rs`)
1. **Prediction & Control Horizons**: Predicts CVs over $P$ scans and optimizes $M$ MV move degrees of freedom. With `move_blocking = true` (default), $M$ non-uniform increasing-spacing blocks span ~75% of $P$ (first 3 scans exact 1-scan moves) with exact $R / L$ scaling and $L \cdot \text{MaxMove}$ block limits, then expands into a per-scan `future_plan`.
2. **Setpoint vs. Zone CVs**:
   - **Setpoint CV** (`Low == High`): smoothly tracks Stage-1's rank-feasible target weighted solely by `1 / dyn_ece²` (never double-penalized by L1/L2 zone slacks, so `R` and `Robustness` damp moves cleanly).
   - **Zone CV** (`Low < High`): zero tracking penalty inside `[Low, High]`; ranked L1+L2 soft-constraint slacks (`dyn_ece_high` / `dyn_ece_low` across all active rank tiers) activate only outside `[Low, High]`.
   - **Prediction Start Window (`P_start`)**: skips Stage-2 slacks and weights before `prediction_start_min` (auto-detected from minimum active MV deadtime when `0`), preventing over-kicking during unavoidable deadtime or inverse-response dips.
3. **MV Move Suppression & Limits**: Live MV `Weight` ($R$) scaled by the master `Robustness` dial (`R × 10^(0.2 · robustness)`), asymmetric per-scan rate limits (`MaxUp` / `MaxDn`), directional anti-windup clamps (`Free | High | Low | Both`), and `min_move` valve deadband.

---

## Disturbance Observers & Signal Conditioning

- **Per-CV Kalman Disturbance Observers**:
  - `OutputStep`: classic constant output-step bias feedback (damped by `bias_filter` and `Robustness`).
  - `InputDisturbance`: 2-state DARE Kalman observer modeling slow unmeasured input loads (auto-estimated $\tau_d$ from step-response lag or explicit `disturbance_tau_min`).
  - `OutputRamp`: 2-state damped-ramp Kalman observer for persistent unmeasured drift.
- **Deadtime-Compensated Analyzer Bias (`analyzer_delay_min`)**: Compares delayed analyzer measurements against the synchronized prediction from $d$ scans ago to prevent double-correction hunting.
- **Intermittent Analyzers (`is_intermittent`)**: Holds bias between fresh lab/GC updates until `intermittent_timeout_min`.
- **Nonlinear Transforms (`VariableTransform`)**: Monotonic Piecewise-Linear (PWL) and Log transforms applied consistently across predictions and bounds, with outputs inverted back to raw engineering units.

---

## Runtime Scan Loop & Write Gating (`main.rs`)

Each scan:
1. **Read live OPC UA state**: CV PVs/limits, MV PV/SP/OP/Mode/limits/weights, DV PVs, `OperatingMode`, and `Robustness`. Consecutive read failures are counted against `watchdog.max_missed_cycles`; exceeding the threshold sheds `OperatingMode` to `0` (Idle), writes `WhyOff`, and triggers reconnection.
2. **Validate & detect windup**: Checks NaN/Inf, instrument `validity_low`/`validity_high` bounds, minimum good CV/MV watchdog counts (`min_good_cvs`, `min_good_mvs`), and directional anti-windup (`OP >= 99.5%` / `<= 0.5%` or `|PV - SP| > mv_pv_tol`).
3. **Solve**:
   - Mode `0` (**Idle**): skips solve; echoes `SP_Target = SP` on every MV.
   - Mode `1` (**Monitor**): solves with `commit = false` (preview only); publishes predictions and diagnostics while echoing `SP_Target = SP`.
   - Mode `2` (**Engage**): solves with `commit = true`; updates open-loop prediction memory and writes `SP_Target = SP + Δu[0]` for each MV in native DCS RCAS (`Mode == 3`) within `[LowLowLimit, HighHighLimit]`. Any MV not in RCAS (or tripped) gets `SP_Target = SP` for bumpless transfer and is frozen at $\Delta u = 0$ inside the QP so active MVs compensate.
4. **Publish diagnostics & heartbeat**: Writes CV predictions / steady-state / bias / `Status`, MV `FuturePlan` / `SteadyState` / `LastMove` / `WhyOff`, and controller `ControllerStatus` / `WhyOff` / `LastRunTime` / `SolverStatus` / `Feasible` / `ActiveConstraints` / `ExecutionTimeMs` / `NextRun`. Updates `Heartbeat` every `watchdog.heartbeat_sec` seconds (including during the scan countdown wait).
5. **Failure shedding**: Consecutive solver failures exceeding `watchdog.max_consecutive_solver_failures` auto-shed from Engage to Monitor/Idle with an explicit `WhyOff` reason.

---

## Model Format

`apc_engine` loads **pure `step_response` models only** (`metadata.model_type == "step_response"` with explicit `physics.step_coefficients` and `physics.dv_coefficients`). Legacy parametric FOPDT models must be converted to step-response coefficients before deployment (see [virtual_plant/MIGRATION_NOTES.md](../virtual_plant/MIGRATION_NOTES.md)).

---

## Related Docs

- [apc_engine/DCS_ADAPTER_GUIDE.md](DCS_ADAPTER_GUIDE.md)
- [SYSTEM_OVERVIEW.md](../SYSTEM_OVERVIEW.md)
- [model_studio/ARCHITECTURE_INDEX.md](../model_studio/ARCHITECTURE_INDEX.md)
- [apc_engine/src/dmc.rs](src/dmc.rs) · [apc_engine/src/steady_state.rs](src/steady_state.rs) · [apc_engine/src/main.rs](src/main.rs)
