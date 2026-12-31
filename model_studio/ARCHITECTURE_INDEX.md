# AuTHRity Model Studio — Architecture & Resume Index

> **Purpose**: High-signal context index for human engineers and AI coding agents resuming work on `model_studio` after a pause. Read this file first before modifying code.

---

## 1. APC Domain Philosophy & Hard Invariants (Do Not Break)

These design decisions come directly from real-world industrial APC engineering practice and must be preserved across future changes:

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
   - Pure native DCS **RCAS** only — never emit `ModeTarget` in OPC UA YAML or JSON exports; use split unidirectional `SP` (`DCS -> APC`) and `SP_Target` (`APC -> DCS`).
   - Pure `step_response` models only (`apc_engine` rejects `parametric` FOPDT).
   - Dynamic CV weighting is owned exclusively by `Dyn ECE`; CV Setpoint vs. Zone is owned purely by `[Low, High]` (`Low == High` = Setpoint, `Low < High` = Zone); `move_blocking` defaults to `true` (`M` increasing-spacing blocks across ~75% of $P$).
   - MV `MvOptimizationMode` is strictly `MinCost` / `MinMove` / `Target`.
   - Legacy `Alpha`, `CV:Weight`, `CV:Target`, CV `OptimizationMode`, CV `lp_cost`, `ece_factor`, `slack_weight`, and `terminal_weight_factor` are completely removed.

---

## 2. Codebase Map (`model_studio/src/`)

| File | Primary Responsibility & Key Symbols |
|---|---|
| `src/main.rs` | Top-level `eframe::App` (`ModelStudioApp`), CAD shell: Desktop Menu Bar (`File`/`Edit`/`View`/`Tools`/`Help`), global top-bar **`Online`** mode switcher, 3-card Welcome screen (`New Project` \| `Open Project` \| `Connect Online`), global shortcuts (`Ctrl+N/O/S/Shift+S/Z/Y/B`), Recent Projects / Saved Host Profiles & Theme persistence, dirty-state close confirmation modal, controller-scoped `push_id` + deferred controller switching (`pending_controller_switch`), Main Viewport router, Bottom Status Bar, headless `--build-amsp` CLI, and integration tests. |
| `src/ui/ribbon.rs` | Contextual top command ribbon aligned to the content viewport (Welcome/Online actions, Master `RGA & Conditioning` / `Properties` / `Unlock All` toggles, Case sub-views, Optimization sub-views, Simulator controls, Deployment sub-views & file export/import actions). |
| `src/ui/sidebar.rs` | Left Project Browser with **`Datasets` \| `Controller`** mode switcher inside `PROJECT` (Datasets: expandable `All Vectors`, custom & `fx Calculated` folders; Controller: Multi-controller switcher, `Master Model`, `Cases` with **Case Folders**, `Configuration`, `Optimization`, `Simulation`, `Deployment`), plus dedicated **`Online`** sidebar (`<- Back to Project`, Saved Hosts, Live Controllers) when toggled into global Online mode. |
| `src/theme.rs` | Token-driven CAD design system (`ThemeTokens`) with 4 presets (`SolidDark`, `SolidLight`, `NordSlate`, `AmberPhosphor`), crisp system font loader (`install_crisp_fonts` with math-glyph fallback), `card_frame`/`card_block`, `subcard_frame`/`subcard_block`, `accent_button`, `toggle_button`, `icon_tab_button`, `icon_tree_item`/`vector_tree_row`, `section_micro_label`, `kpi_pill`, `plot_palette`. |
| `src/icons.rs` | Pixel-aligned geometric CAD vector icon set (`Icon` enum + `icons::paint`) drawn directly via `egui::Painter` in a 16×16 coordinate system (100% theme-reactive, HiDPI-sharp, zero external image assets). |
| `src/project.rs` | Persistent gzip `.amsp` workspace schema (`schema_version = 3`): `StudioProject`, `StudioController`, `StudioDataset`, `DataVector` (`raw_values` + derived `values`), `InterpolationEdit`, `DataSlice`, `VectorList`, `IdCase`, `LpCostCalculatorConfig`, `PricedCvItem`, `SteadyStateOperatingPoint`, `import_controller_model`, `UndoHistory` / `ProjectSnapshot`, `structural_fingerprint`, rolling `.amsp.bak` backup + atomic save (`*.amsp.tmp` → `rename`), and `AppPreferences` (including persisted `SavedHostProfile` list). |
| `src/sysid.rs` | Data loaders (`load_dataset_from_clc`, `load_dataset_from_file`, `load_dataset_from_csv`, `load_dataset_from_questdb`, `list_questdb_tags`, `generate_coupled_mimo_dataset`) and Multi-TTSS Identification Engine (`run_identification_case`, `build_differenced_normal_equations`, `identify_subspace_candidate`, `identify_fir_candidate`, `solve_dense_qp_triplets`, `simulate_step_curves_on_segments`, `fit_fopdt_to_step_curve`). |
| `src/vector_ops.rs` | Extensible formula parser & evaluator (`evaluate_formula`, `REGISTERED_FUNCTIONS`, `compute_stats`) plus modal variable helpers (`extract_formula_variables`, `substitute_formula_bindings`). |
| `src/model.rs` | `StudioModel`, `StudioCv`, `StudioMv`, `StudioDv`, `CurveOp`, `MvOptType`, Gain/Scaled Non-Square RGA/2×2 Collinearity Sweep/Controller Diff math, `to_unified_model`/`from_unified_model`, `to_json_pretty` (`UnifiedModel`), `to_opcua_yaml`, `build_io_rows`, `to_dcs_io_csv`. |
| `src/simulator.rs` | Interactive in-process Dynamic DMC Simulator wrapping `authrity_apc_engine::dmc::DmcController` (`DynamicSimState`, `refresh_preview`, `step_one`, `reset`, open-loop vs. closed-loop horizon predictions, per-MV windup/RCAS & DV step injection). |
| `src/ui/mod.rs` | Shared UI helpers — notably `configure_plot(plot, unlocked)` and clean numeric text inputs (`edit_f64` / `edit_opt_f64` without accidental click-drag mutation). |
| `src/ui/datasets_tab.rs` | Hero Vector Trends & Slice Editor (`Distributed` \| `Overlay` \| `Common`, real Date/Time X-axis, `[START, END]` gutters, X-only zoom, decimation, `Mark Timeframe` actions, `Data Modifications & Slices`, `Create / Edit Calculated Vector` modal). |
| `src/ui/cases_tab.rs` | Sub-tabbed Identification Case workbench (**`Variables` \| `Constraints` \| `Parameter Trials` \| `Models` \| `Predict`**): Case Folders, per-Case Sample Time (`dt`), Independents/Dependents excitation stats & `Stable`/`Ramp` toggles, `Inputs × Outputs` Gain Constraints grid, Multi-TTSS candidate comparison + step-response overlays, and full-canvas `Predict` validation. |
| `src/ui/convoluted_tab.rs` | **Convoluted Case** workbench (**`Synthesis` \| `Predict`**): Quick Cascade Chain Builder (`All A_i -> B * B -> C`), editable `Convolve` / `Linear Combine` recipe table pulling curves from Master or any other Case, `Inputs × Outputs` synthesized step-response matrix with Master & source curve overlays, Dataset `Predict` validation, and `Promote -> Master`. |
| `src/ui/matrix.rs` | Full-bleed **Master Model** matrix (Inputs × Outputs, internal Y-axis ticks & top-right gain pills, `Typical Move` scaling, shared column scale, `RAMP` badges, Ref Controller ghost overlay), **Visual RGA Gain Matrix & Conditioning Workbench** (2×2 violation heat-map, live gain sandbox + `Apply Tweaks to Master`, Scaled Non-Square SVD RGA), **Properties** variable reorder modal, and **Controller Tuning Diff** drawer. |
| `src/ui/curve_workbench.rs` | Non-destructive **Curve Workbench** modal (`Time Shift`, `Gain Scale / Target K`, `Fit FOPDT`, `Smooth`, `Flatten Tail`, `Pure Ramp`, `Lock`) with live Original vs. Modified step-response comparison. |
| `src/ui/variables.rs` | Controller **Configuration** workspace: Metadata & Watchdog, Horizons & Solver (`Move Blocking`, `Robustness`), MV, DV, and CV (Limits/Split Ranks/SS & Dyn ECE + Observer/Ramps/Analyzers/PWL Transforms) tables with inline duplicate-name guards. |
| `src/ui/opt_tab.rs` | **Optimization** workspace (**`Objectives` \| `Priority Ladder` \| `Steady-State Simulator`**): MV `Min Cost`/`Min Move`/`Target` table, **LP Cost Calculator** modal (direct MV + priced CV gain projection), Rank-sorted Constraint Priority Ladder, and live Stage-1 Clarabel Steady-State Simulator with exact dual shadow prices. |
| `src/ui/sim_tab.rs` | Interactive **Dynamic Simulator** workspace (`Solve`, `Reset`, `Step 1`, `Step +N`, `Play/Pause`, live `M` & `Block` & `Robustness` tuning, Open-Loop vs. Closed-Loop Trend Wall, and native multi-monitor **Pop-Out Trend Wall** via `show_viewport_deferred`). |
| `src/bundle.rs` | Pure-Rust PKZIP Release Bundle (`.zip`) & SHA-256 `manifest.json` builder (`model.json` + `<Ctrl>_DCS_IO.csv` + `manifest.json` with zero external zip crates). |
| `src/ui/deploy_tab.rs` | Dual workspace: (1) Global **`Online`** Host workspace (`show_online`: Saved Host Profiles, live controllers & HMI snapshot version picker, auto-start/restart badges, live `apc_engine` log tail viewer via `/logs/tail`, `Open as Project`, `Import Sibling`, `Diff vs. Active`, `Start`/`Stop`); and (2) streamlined **`Deployment`** workspace (**`IO & System Tags` \| `Deploy & Export`**: collapsible 1-line Pre-Deploy Readiness checklist, Target Host selector + single-JSON Deploy/Redeploy + `Diff vs. Live`, and collapsed-by-default Artifact Preview). |
| `src/ui/help.rs` | Context-sensitive scrollable `?` **Parameter Guide** modals covering Configuration, Optimization, LP Cost Calculator, Visual RGA Workbench, and Dynamic Simulator. |

---

## 3. Step-Test `.clc` Format Reference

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
5. **Cross-controller `TextEdit` / `num_f64` edit leakage on sidebar switch**:
   - Because the Left Sidebar renders *before* `CentralPanel`, mutating `project.active_controller` inside the sidebar causes a blurred `TextEdit`'s `lost_focus()` commit to land on the *newly selected* controller if both share auto-generated widget IDs.
   - Always scope controller-dependent `CentralPanel` views under `ui.push_id(("ctrl_scope", ctrl_scope), ...)` **and** route sidebar switches through `request_switch_active_controller(ctx, idx)` (surrendering focus and applying `pending_controller_switch` *after* `CentralPanel` commits on the outgoing controller).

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
| `disturbance_model` / `disturbance_tau_min` | `OutputStep` / `InputDisturbance` / `OutputRamp`, `0m = Auto` | — | Per-CV Kalman disturbance observer + lag/drift time constant |
| `bias_filter` | `0.01..1.0` (`0.5`) | — | Observer innovation gain $K_f$ |
| `analyzer_delay_min` | `0.0` min | — | Deadtime-compensated analyzer bias delay (leave `0` if deadtime is already in step curves) |
| `prediction_start_min` | `0.0` min (`0 = Auto`) | — | Stage-2 coincidence start window $P_{\text{start}}$ (auto-skips deadtime; set `>0` for inverse-response dips) |
| `is_integrating`, `ramp_horizon_min`, `ramp_max_imbalance`, `ramp_rotation` | `false`, `60m`, `0`, `1.0` | — | Integrating / ramp CV Stage-1 zero-slope balance & dual-integrator observer |
| `is_intermittent`, `intermittent_timeout_min` | `false`, `60m` | — | Lab/GC hold bias between fresh PV updates |
| `validity_low` / `validity_high` | `Option<f64>` | — | Instrument bad-quality clamp bounds |
| `transform` | `None` / `PiecewiseLinear` / `Log` | — | Monotonic nonlinear EU ↔ Xf transform |
| *(Runtime Outputs)* | — | `PV`, `Prediction`, `Bias`, `SteadyState`, `Status` | Live measurements, horizon predictions & constraint status (`Low == High` = Setpoint; `Low < High` = Zone) |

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
| *(Runtime IO — Pure Unidirectional RCAS)* | — | `PV` (DCS→APC), `SP` (DCS→APC live SP / `RCAS_OUT`), `SP_Target` (APC→DCS target / `RCAS_IN`, echoes `SP` when not in RCAS), `OP` (DCS→APC), `Mode` (DCS→APC, `3 = RCAS`), `WhyOff`, `FuturePlan`, `SteadyState`, `LastMove` | Native unidirectional DCS RCAS handshake (zero `ModeTarget`) |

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

- **`model_studio`**: **21/21 release tests passed (0 warnings)** — covering formula ops, real `DC4 2011 Response Test.clc` & virtual plant CSV identification (`VP_Splitter`, `VP_HeavyOilFractionator`, `AI_RVP_PV`, `DP_DEBUT_PV`, `LI_ACCUM_PV` integrating ramp), vector-scoped vs. global slices, Curve Workbench ops & lock, Case-to-Master Curve Copy/Paste resampling & lock protection, PWL/Log transforms, multi-controller gzip `.amsp` round-trip, live/offline snapshot import as sibling controller + tuning diff, `AppPreferences` saved host profiles, dirty fingerprint + `.amsp.bak` + scaled non-square RGA + Controller Diff, LP Cost Calculator + 2×2 RGA sweep & conditioning, Convoluted Case cascade/linear synthesis + `Predict` validation + `.amsp` round-trip, zero-raw-copy Undo/Redo (including Dataset Delete recovery), steady-state shadow prices, and Deployment IO/pre-deploy contract.
- **`apc_engine`**: **49/49 tests passed (0 warnings)** — covering pure `step_response` validation, shipped Virtual Plant closed-loop/LP solves, sequential lexicographic Stage-1 LP/QP, rank-strict 6-tier Stage-2 QP, increasing-spacing Move Blocking (`M` exact blocks), `Robustness` dial (with smooth Stage-2 Setpoint `Low == High` tracking), Directional Anti-Windup + Asymmetric `MaxUp/MaxDn`, 2-state DARE Kalman `InputDisturbance` / `OutputRamp` observers + deadtime-compensated analyzer bias, `P_start` inverse-response skip, integrating zero-slope balance, intermittent analyzer hold, and PWL/Log transforms.
