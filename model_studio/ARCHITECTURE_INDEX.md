# AuTHRity Model Studio — Architecture & Resume Index

> **Purpose**: High-signal context index for human engineers and AI coding agents resuming work on `model_studio` after a pause. Read this file first before modifying code.

---

## 1. APC Domain Philosophy & Hard Invariants (Do Not Break)

These design decisions come directly from real-world Aspen DMCplus / APC engineering practice and must be preserved across future changes:

1. **Raw Step-Test Data Is Sacred**:
   - Never mutate or overwrite `.clc` / `.csv` files on disk.
   - `DataVector.raw_values` is immutable after load. Effective `DataVector.values` (`#[serde(default, skip_serializing)]`) is **always** deterministically reconstructed via `StudioDataset::recompute_effective_vectors()` by replaying enabled `InterpolationEdit` entries and derived `formula` expressions on top of `raw_values`.
   - Every interpolation is logged in `StudioDataset.interpolations`, visually highlighted in teal on the plot, and removable by marking an overlapping timeframe (which restores exact raw data).
   - No "Quick Clean" / blind auto-despike buttons in Datasets — engineers require explicit, auditable control.

2. **Datasets Stay Pure Data (No Controller Roles)**:
   - The Datasets workspace does **not** show a `Role` column, stats summary table (`Min/Max/Mean/Std/%Flat`), or `Sync Roles → Master`.
   - All vectors live in the Left Project Browser displaying only plot toggle + **Name**, **Description**, and **Units**, organized into user-created `VectorList` folders (e.g. `Independent`, `Dependent`) plus the auto-managed `fx Calculated` folder.
   - `Data Modifications & Slices` shows interpolations/formulas **only for currently plotted vectors** by default (with an optional `Show All Vectors` toggle).

3. **Cases Model Dependents & Independents — Empty by Default**:
   - Every brand-new `IdCase` starts **completely empty** (`dependents = []`, `independents = []`, `gain_constraints = []`).
   - During identification, variables are simply **Dependents ($Y$)** and **Independents ($U$)** picked freely from selected Dataset(s) or Dataset Folders — **never** split into MV/DV/CV in Cases.
   - Controller roles (`CV`, `MV`, `DV`) belong strictly to the **Master Model** and are assigned/preserved only when promoting curves (`promote_curve_to_master_by_name`).

4. **Steady-State Gain Constraints (Blank by Default)**:
   - No always-visible `+ / -` sign constraint matrix.
   - Instead, an optional collapsible **Gain Constraints** table has blank input boxes (`"free"`) by default:
     - `""` (blank) → `GainConstraint::Free`
     - `"0"` → `GainConstraint::Zero` (excludes that input–output pair from regression)
     - Finite non-zero number (e.g. `"1.25"`, `"-0.4"`) → `GainConstraint::FixedGain(k)` (enforced as an exact linear equality constraint $K_{ss} = k$ in Clarabel QP)
     - `"+"` / `"-"` → optional sign-constraint shorthand (`GainConstraint::Positive` / `Negative`)

5. **Controller / Engine Contracts**:
   - Pure native DCS **RCAS** only — never emit `ModeTarget` in OPC UA YAML or JSON exports.
   - Dynamic CV weighting is owned exclusively by `Dyn ECE`; `move_blocking` defaults to `true` (`M` increasing-spacing blocks across ~75% of $P$).
   - Legacy `Alpha`, `CV:Weight`, `ece_factor`, `slack_weight`, and `terminal_weight_factor` are completely removed.

---

## 2. Codebase Map (`model_studio/src/`)

| File | Primary Responsibility & Key Symbols |
|---|---|
| `src/main.rs` | Top-level `eframe::App` (`ModelStudioApp`), SolidCraft CAD shell: Desktop Menu Bar (`File`/`Edit`/`View`/`Tools`/`Help`), global shortcuts (`Ctrl+N/O/S/Shift+S/B`), Recent Projects & Theme persistence, Contextual Command Ribbon (with Case sub-view switcher), Left Project Browser with **`Datasets` \| `Controller` mode switcher** (Datasets: expandable `All Vectors`, custom & `Calculated` folders, right-click `Edit / Properties...` on calculated vectors; Controller: `Master Model` → `Cases` with **Case Folders** → `Configuration` → `Simulation` → `Deployment`), Main Viewport router, Bottom Status Bar, and integration tests. |
| `src/theme.rs` | Token-driven SolidCraft design system (`ThemeTokens`) with 4 presets (`SolidDark`, `SolidLight`, `NordSlate`, `AmberPhosphor`), crisp system font loader (`install_crisp_fonts` with math-glyph fallback), `card_frame`/`card_block`, `subcard_frame`/`subcard_block`, `accent_button`/`icon_accent_button`, `toggle_button`/`icon_toggle_button`, `icon_tab_button`, `icon_small_button`, `icon_tree_item`/`vector_tree_row`, `section_micro_label`, `kpi_pill`, `plot_palette`. |
| `src/icons.rs` | SolidCraft CAD vector icon set (`Icon` enum + `icons::paint`): 26 pixel-aligned geometric vector icons drawn directly via `egui::Painter` in a 16×16 coordinate system (100% theme-reactive, HiDPI-sharp, zero external image assets). |
| `src/project.rs` | Persistent workspace schema (`schema_version = 2`): `StudioProject`, `StudioDataset`, `DataVector` (`raw_values` + derived `values`), `InterpolationEdit`, `DataSlice` (`ExcludeBad`/`IncludeOnly`), `VectorList`, `IdCase` (`dependents`, `independents`, `gain_constraints`), `GainConstraint`, `CandidateModelResult`, `CaseCvBankResult`, `promote_curve_to_master_by_name`, atomic `.amsp` save (`*.amsp.tmp` → `rename`) & load, `AppPreferences` (`~/.config/authrity_model_studio/settings.json`). |
| `src/sysid.rs` | Data loaders (`load_dataset_from_clc`, `load_dataset_from_file`, `load_dataset_from_csv`, `load_dataset_from_questdb`, `list_questdb_tags`, `generate_coupled_mimo_dataset`) and Multi-TTSS Identification Engine (`run_identification_case`, `build_differenced_normal_equations`, `identify_subspace_candidate`, `identify_fir_candidate`, `solve_dense_qp_triplets`, `simulate_step_curves_on_segments`, `fit_fopdt_to_step_curve`). |
| `src/vector_ops.rs` | Extensible formula parser & evaluator (`evaluate_formula`, `REGISTERED_FUNCTIONS`, `compute_stats`) plus modal variable helpers (`extract_formula_variables`, `substitute_formula_bindings`). Supports `[Tag:Name]`, arithmetic, `ln`, `log10`, `exp`, `abs`, `sqrt`, `clamp`, `min`, `max`, `ema`, `ma`, `despike`, `delay`, `lead`, `diff`, `norm`. |
| `src/model.rs` | `StudioModel`, `StudioCv`, `StudioMv`, `StudioDv`, `ModelKind` (`Parametric` / `StepResponse`), `fopdt_curve`, `materialize_fopdt_to_step_coefficients`, Gain/RGA/Condition-Number math, `to_json_pretty` (`UnifiedModel`), `to_opcua_yaml`. |
| `src/simulator.rs` | In-process closed-loop DMC simulator wrapping `authrity_apc_engine::dmc::DmcController` (`run_closed_loop_sim`, `SimConfig`, `SimResult`). |
| `src/ui/mod.rs` | Shared UI helpers — notably `configure_plot(plot, unlocked)` which locks step plots permanently and keeps time-series plots from hijacking page scroll. |
| `src/ui/datasets_tab.rs` | Hero Vector Trends & Slice Editor with **`Distributed` \| `Overlay` \| `Common`** plot modes (stacked synchronized subplots, 0–100% normalized overlay, or shared physical Y), tight `[START, END]` framing with bottom labels & 1.5% clickable gutters, real Date/Time X-axis, X-only zoom, draggable resize splitter, viewport-aware `decimate_window_min_max`, `Mark Timeframe` actions, vectors-only legend, collapsible `Data Modifications & Slices` card, and `Create / Edit Calculated Vector` modal (`a + b` variable binder). |
| `src/ui/cases_tab.rs` | Sub-tabbed Identification Case workbench (**`Variables` \| `Constraints` \| `Models` \| `Predict`**): compact top Case strip with Folder picker & per-Case Sample Time (`dt`), DMC3-inspired Source Datasets + Independents & Dependents tables (with live `Min/Avg/Max/Std/Avg Move` excitation stats & `Stable`/`Ramp` stability toggles), dedicated `Constraints` steady-state gain matrix, `Models` Candidate Comparison Table + overlaid step-response grid (`→ MV` / `→ DV` / `Promote`), and full-canvas `Predict` validation fit + residuals. |
| `src/ui/variables.rs` | Controller **Configuration** workspace: CV, MV, and DV limits, Ranks, ECE, LP Costs, and tuning tables. |
| `src/ui/matrix.rs` | Upgraded **Master Model** matrix: Inputs (MVs + DVs) as rows × Outputs (CVs) as columns with inline `Typical Move` column, optional `Scale by Typical Move` vs Unit Step, shared symmetric ±Y scale per Output column, sparse blank cells for zero pairs, `RAMP` badges, click-to-edit Cell Inspector (`Zero`, `Smooth with FOPDT`, `Scale`), and collapsible Gain Matrix / $\kappa(G)$ / RGA diagnostics. |
| `src/ui/sim_tab.rs` | Closed-Loop DMC Simulator controls, MV/CV trend plots, and stability/solver KPIs. |
| `src/ui/deploy_tab.rs` | JSON / YAML preview, file export, and HTTP deployment to `controller_host` / `opcua_server`. |

---

## 3. Aspen DMC Collect (`.clc`) Format Reference

Verified against real plant test file `resources/DC4 2011 Response Test.clc` (6.1 MB, 64,613 lines, CRLF):

- **7-line Header**:
  1. Dataset name (`DC4 2010 Response Test`)
  2. Description
  3. Total tag count (`21`)
  4. Tags per data block (`10` → 21 tags split across 3 `====`-separated blocks of 10 + 10 + 1)
  5. Start timestamp (`03-15-2010 12:15:15`, parsed into `start_epoch_sec`)
  6. **True plant sample period in seconds** (`20` → `dt_sec = 20.0`; note that accelerated simulators may log wall-clock row timestamps faster than plant time, so line 6 is authoritative!)
  7. Row count (`21527`; final row is often `-9999.00,B` bad sentinel across all blocks and is automatically trimmed if all-bad)
- **Tag Table** (between first two `====` lines): `TagName~~~Alias~~~Description~~~Units`
- **Data Blocks** (separated by `====`): timestamp + comma-separated values with `,G` (Good) or `,B` (Bad, e.g. `-9999.00,B`). Interior bad samples are forward/back-filled on import; trailing all-bad rows are dropped.

---

## 4. Identification Math & Clarabel QP Details (`src/sysid.rs`)

- **Per-Trial Cadence, Anti-Aliased Resampling & Differenced Normal Equations**:
  - Every `SubspaceTrial` / `FirTrial` (`Parameter Trials` sub-tab, seeded from TTSS templates `15 to 60`, `30 to 90`, `45 to 180`, `90 to 360`, `75 to 600`) defines its own `ttss_min` and `coeffs`, computing its own trial cadence `dt_trial = (ttss_min * 60.0) / coeffs` (never clamped to Master `Ts`, avoiding horizon truncation on long TTSS runs!).
  - `extract_miso_segments` applies all enabled `ExcludeBad` / `IncludeOnly` slices and resamples via `StudioDataset::resample_vector_anti_aliased` (boxcar bin-averaging over `[t - dt/2, t + dt/2]` when downsampling `dt > raw_dt * 1.4`, linear interpolation otherwise).
  - `seg_cache` caches extracted segments by `dt_ms`, and `eq_cache` caches differenced `(X^T X, X^T y)` per `(dt_ms, n_steps)`.
  - `build_differenced_normal_equations` skips the first `n_steps` samples per segment (`start_k = n_steps`) to eliminate pre-segment initial-condition bias.
- **Subspace Identification (`identify_subspace_candidate`)**:
  1. Stage 1: Unit-invariant per-channel regularized Markov parameters $H_1 \dots H_N$ (`lambda = 3.0`).
  2. Stage 2: Per-channel $L_2$-normalized Block-Hankel SVD → automatic order selection (`97.5%` energy or singular value drop `< 6%`, capped `1..=8`, or manual override up to `trial_max_order`) → Observability $O_n$ → $(A, C)$ with **surgical per-pole Real Schur BIBO stabilization** (`stabilize_real_schur`, contracting only individual 1×1/2×2 blocks with $|\lambda| > 0.990$ down to `0.985` without distorting fast/medium poles).
  3. Stage 3: Impulse basis $\Phi_k = C A^k$ and cumulative step basis $\Psi_k = \sum_{l=0}^k C A^l$; hybrid **Exact Output-Error (level-domain free-run simulation) + Differenced** normal equations projected onto the tiny $(m \cdot n)$-dimensional subspace $B$-refit with unit-invariant per-channel ridge & gentle 15% tail-settling penalty.
- **Regularized FIR (`identify_fir_candidate`)**:
  - Unit-invariant per-channel 1st-difference impulse smoothness penalty (`smoothness_lambda`) + final-10% tail settling + tiny ridge.
- **Exact Steady-State Gain & Sign Constraints (`solve_dense_qp_triplets`)**:
  - Uses Clarabel convex QP with stacked constraints:
    - **Equality rows (`ZeroConeT(n_eq)`)**:
      - FIR `FixedGain(K)`: $\sum_{l=0}^{N-1} h_{j,l} = K$
      - Subspace `FixedGain(K)`: $\sum_{o=0}^{n-1} \Psi[N-1, o] \, b_{j,o} = K$
    - **Inequality rows (`NonnegativeConeT(n_ineq)`)**: optional `+` / `-` sign constraints.
  - `GainConstraint::Zero` removes the input from `active_inputs` before building `X^T X`.
- **Master Model Resampling (`src/model.rs`)**:
  - Promoting any candidate curve time-resamples from `cand.dt_sec` onto Master `(Ts, P)` via `resample_step_curve`. Editing Master `TTSS (min)` or `Ts (s)` (`StudioModel::set_timing`) cleanly resamples/extends all Master curves in place (flat hold for self-regulating CVs, linear continuation for integrating CVs).
- **Validation Simulation**: Exact $O(N \cdot P)$ telescoping simulation computes `predicted`, `segment_lengths` (so `Predict` plots break cleanly across excluded slices with real Date/Time X-axis), $R^2$, and RMSE across all clean segments.

---

## 5. Solved `egui` / `egui_plot` Pitfalls (Avoid Regressing)

1. **Expanding frames/modals on mouse move**:
   - `card_block` / `subcard_block` in `theme.rs` MUST subtract both horizontal `inner_margin` AND the `2px` (`1px` left + `1px` right) border stroke (`- 26.0` and `- 20.0`), otherwise nested frames inside auto-sizing windows grow `+2px` per frame.
   - Modal `egui::Window` popups (e.g. `Create Calculated Vector`) must use `.resizable(false).min_width(W).max_width(W)` (never `.fixed_size(vec2(W, 0.0))` which collapses height, and never `desired_width(f32::INFINITY)` inside a resizable window).
2. **Sidebar tree expansion & blank gaps**:
   - `tree_item` and `vector_tree_row` in `theme.rs` use fixed-height `allocate_space` + `ui.interact(full_rect, ...)` + custom clipped painter — never `Layout::top_down_justified` inside a `horizontal` row inside a `ScrollArea`.
3. **Reversed or overlapping status-bar pills**:
   - `kpi_pill` renders `KEY  VALUE` as a single `egui::text::LayoutJob` inside `egui::Label::new(job).extend()` (NEVER `with_layout(Layout::left_to_right)` inside a `Frame` inside a `right_to_left` bar, which greedily consumes the entire row width and shoves sibling pills on top of the left status text!).
4. **Plot drift & scroll hijacking**:
   - All step-response plots are locked via `ui::configure_plot(..., false)`.
   - The Datasets plot locks Y (Auto Y or manual Y Min/Max), frames X tightly to `[-1.5%, duration + 1.5%]` with `START`/`END` markers, and only enables X-axis zoom/pan when `Unlock X-Zoom` is toggled on.

---

## 6. Active `UnifiedModel` JSON & OPC UA Parameter Contract (HMI / Runtime Reference)

Single source of truth for the parameters exported by `model_studio`, executed by `apc_engine`, and exposed to the **HMI** & **DCS** (OPC UA Client ↔ AuTHRity OPC UA Server, Pure Native RCAS):

### Global Tuning (`tuning` & Controller System OPC UA Nodes)
| JSON Field | Default / Units | OPC UA Tag (`<Ctrl>:<Suffix>`) | Purpose |
|---|---|---|---|
| `sample_time` | `60.0` s | — | Controller scan interval $T_s$ |
| `prediction_horizon` | `180` scans | — | Horizon $P$ (`TTSS = P · Ts / 60` min) |
| `control_horizon` | `30` blocks | — | Move degrees of freedom $M$ (when `move_blocking = true`, exact $M$ increasing-spacing blocks spanning ~75% of $P$) |
| `move_blocking` | `true` | — | Non-uniform increasing-spacing blocking (default ON) vs. dense 1-scan moves |
| `robustness` | `0.0` (`0..10`) | `Robustness` (R/W) | Master dynamic detuning dial (`R × 10^(0.2·rob)` + damped observer feedback; never alters Stage-1 SS optimum) |
| `solver_tolerance` / `max_iterations` | `1e-5` / `100` | — | Clarabel LP/QP convergence settings |
| `watchdog` | `HB 10s, Fail 3, Miss 3, MinCV/MV 1` | `Heartbeat`, `OperatingMode`, `ControllerStatus`, `WhyOff`, `LastRunTime`, `SolverStatus`, `Feasible`, `ActiveConstraints`, `ExecutionTimeMs`, `NextRun`, `ObjectiveFunction`, `SaveConfiguration`, `ConfigurationStatus` | Safety interlocks, DCS watchdog & HMI diagnostics |

### Controlled Variables (`variables.cvs[]`)
| JSON Field | Units / Default | OPC UA Tag (`<CV>:<Suffix>`) | Purpose |
|---|---|---|---|
| `limits.{low_low, low, high, high_high}` | EU | `LowLowLimit`, `LowLimit`, `HighLimit`, `HighHighLimit` | Engineering & operator bounds (`Low == High` = Setpoint; `Low < High` = Zone) |
| `rank` / `rank_low` | `1..9999` (`9999` = off) | — | Split High / Low lexicographic priority ranks (`1` = highest) |
| `ece_high` / `ece_low` | EU (`>=1e6` = off) | — | Steady-State Equal Concern Error (Stage-1 LP/QP) |
| `dyn_ece_high` / `dyn_ece_low` | EU (`>=1e6` = off) | — | Dynamic Equal Concern Error (Stage-2 QP — sole owner of dynamic CV weighting) |
| `lp_cost` | `$/EU` (`0.0`) | — | Optional CV economic linear cost (`<0` maximize, `>0` minimize) |
| `disturbance_model` / `disturbance_tau_min` | `OutputStep` / `InputDisturbance` / `OutputRamp`, `0m = Auto` | — | Per-CV Kalman disturbance observer + lag/drift time constant |
| `bias_filter` | `0.01..1.0` (`0.5`) | — | Observer innovation gain $K_f$ |
| `analyzer_delay_min` | `0.0` min | — | Deadtime-compensated analyzer bias delay (leave `0` if deadtime is already in step curves) |
| `prediction_start_min` | `0.0` min (`0 = Auto`) | — | Stage-2 coincidence start window $P_{\text{start}}$ (auto-skips deadtime; set `>0` for inverse-response dips) |
| `is_integrating`, `ramp_horizon_min`, `ramp_max_imbalance`, `ramp_rotation` | `false`, `60m`, `0`, `1.0` | — | Integrating / ramp CV Stage-1 zero-slope balance & dual-integrator observer |
| `is_intermittent`, `intermittent_timeout_min` | `false`, `60m` | — | Lab/GC hold bias between fresh PV updates |
| `validity_low` / `validity_high` | `Option<f64>` | — | Instrument bad-quality clamp bounds |
| `transform` | `None` / `PiecewiseLinear` / `Log` | — | Monotonic nonlinear EU ↔ Xf transform |
| *(Runtime Outputs)* | — | `PV`, `Target`, `Prediction`, `Bias`, `SteadyState`, `Status` | Live measurements, horizon predictions & constraint status |

### Manipulated Variables (`variables.mvs[]`)
| JSON Field | Units / Default | OPC UA Tag (`<MV>:<Suffix>`) | Purpose |
|---|---|---|---|
| `limits.{low_low, low, high, high_high}` | EU | `LowLowLimit`, `LowLimit`, `HighLimit`, `HighHighLimit` | Engineering & operator MV bounds |
| `weight_r` | `> 0` | `Weight` (R/W) | Dynamic move suppression $R$ |
| `max_move` / `max_move_down` | EU/scan (`None` = symmetric) | — | Asymmetric per-scan rate limits (`MaxUp` / `MaxDn`) |
| `max_ss_move` / `min_move` | EU (`0` = off) | — | Steady-state travel limit & minimum valve deadband |
| `mv_pv_tol` | EU (`0` = off) | — | Directional PV–SP anti-windup guard (combined with `OP >= 99.5%` / `<= 0.5%`) |
| `optimization_mode`, `lp_cost`, `lp_quad_cost`, `target`, `target_weight` | `MinCost` / `MinMove` / `Target` | `Target` (when IRV active) | Stage-1 economic objective or Ideal Resting Value (IRV) |
| `validity_low` / `validity_high` | `Option<f64>` | — | MV instrument validity range |
| *(Runtime IO — Pure RCAS)* | — | `PV`, `SP`, `OP`, `Mode` (`3 = RCAS`), `WhyOff`, `FuturePlan`, `SteadyState`, `LastMove` | Native DCS RCAS handshake (zero `ModeTarget`) |

### Disturbance Variables (`variables.dvs[]`)
| JSON Field | Units / Default | OPC UA Tag (`<DV>:<Suffix>`) | Purpose |
|---|---|---|---|
| `limits.{low, high}`, `validity_low`, `validity_high` | EU | `PV`, `LowLimit`, `HighLimit` | Feedforward measured disturbances |

---

## 7. Verification & Tests

Run all tests offline inside the workspace:

```bash
cargo test --offline --release --manifest-path model_studio/Cargo.toml
cargo test --offline --manifest-path apc_engine/Cargo.toml
```

- **`model_studio`**: **13/13 release tests passed (0 warnings)** — covering formula ops, real `DC4 2011 Response Test.clc` identification (`AI_RVP_PV`, `DP_DEBUT_PV`, `LI_ACCUM_PV` integrating ramp), vector-scoped vs. global slices, Curve Workbench ops & lock, PWL/Log transforms, multi-controller gzip `.amsp` round-trip, dirty fingerprint + `.amsp.bak` + scaled non-square RGA + Controller Diff, steady-state shadow prices, and Deployment YAML/CSV/pre-deploy contract.
- **`apc_engine`**: **55/55 tests passed (0 warnings in lib/bin)** — covering sequential lexicographic Stage-1 LP/QP, rank-strict 6-tier Stage-2 QP, increasing-spacing Move Blocking (`M` exact blocks), `Robustness` dial, Directional Anti-Windup + Asymmetric `MaxUp/MaxDn`, 2-state DARE Kalman `InputDisturbance` / `OutputRamp` observers + deadtime-compensated analyzer bias, `P_start` inverse-response skip, integrating zero-slope balance, intermittent analyzer hold, and PWL/Log transforms.
