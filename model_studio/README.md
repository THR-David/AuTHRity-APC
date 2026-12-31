# AuTHRity Model Studio

Native Rust (`eframe` / `egui` / `egui_plot`) APC modeling, conditioning, and verification workbench for plant step-test data inspection, non-destructive vector conditioning, multi-horizon Subspace & FIR system identification, Master Model assembly, Visual RGA & LP Cost optimization, interactive DMC simulation, and deployment.

> **Resuming work or onboarding an AI coding agent?** Read [ARCHITECTURE_INDEX.md](ARCHITECTURE_INDEX.md) first — it captures the complete file index, APC domain invariants, math details, active parameter contract, `.clc` format notes, and UI patterns.

---

## Core Workflow

### 1. Datasets & Vector Trends (`Datasets` Workspace)
- **Data Acquisition**: Import step-test **`.clc`** files, **CSV / TXT** exports, **QuestDB Historian** queries, or generate the built-in coupled 2×2+DV demo dataset.
- **Sacred Raw Data**: Original `.clc` / CSV files are never modified on disk. Raw samples are stored immutably in `DataVector.raw_values`, and all edits are replayed non-destructively.
- **Left Project Browser**:
  - Lists all vectors with **Name**, **Description**, and **Units** + plot checkboxes.
  - Right-click any Dataset, Folder, or Vector to organize custom folders (e.g., `Independent`, `Dependent`, auto-managed `fx Calculated`), **Rename**, **Copy**, **Paste**, or **Delete**.
- **Hero Vector Trends Plot**:
  - **`Distributed` | `Overlay` | `Common`** plot modes, real Date/Time X-axis (`MM-DD HH:MM[:SS]`), tight `[START, END]` timeframe framing with clickable 1.5% edge gutters, draggable vertical height splitter, X-only zoom (`Unlock X-Zoom` / `Reset X`), `Auto Y` or manual `Y Min` / `Y Max`, and viewport-aware min/max decimation for smooth 60 FPS on large datasets.
  - **Mark Timeframe**: click two points on the plot (or in the `START`/`END` gutters) to **Mark Bad (Exclude)**, **Mark Good (Include)**, **Interpolate** spikes (with reason note & teal highlight band + optional dotted `Raw Underlay`), or **Remove Interp** to restore exact raw data.
- **Data Modifications & Slices**: Unified bottom audit log showing interpolations (filtered to plotted vectors by default, with `Show All Vectors` toggle), calculated vector formulas, and Exclude/Include slices.
- **Create / Edit Calculated Vector Modal**: Define formulas using simple variables (`a - b`, `(a + b) / c`, `lead(a, 15)`, `ema(a, 0.25)`, etc.), bind each variable to any Dataset Vector or numeric Constant, preview stats live, and save directly into the auto-managed `fx Calculated` folder.

### 2. Identification Cases (`Cases` Workspace)
- **Empty by Default**: Every new Case starts completely blank and can be organized into **Case Folders**.
- **Dependents & Independents**: Choose **Dependents (Outputs / Y)** and **Independents (Inputs / U)** freely from selected Dataset(s) or Dataset Folders — with live excitation stats (`Min/Avg/Max/Std/Avg Move`) and `Stable` / `Ramp` toggles, without MV / DV / CV role separation.
- **Optional Steady-State Gain Constraints**: Dedicated `Constraints` matrix (`Inputs × Outputs`, matching Master Model orientation) with blank (`free`) cells by default: blank = free fit, number (e.g. `1.25` or `-0.4`) = exact steady-state gain $K_{ss}$, `0` = exclude, `+`/`-` = optional sign constraint.
- **Multi-TTSS Model Bank**: Run **Subspace (Block-Hankel SVD + Real Schur stabilization + Output-Error $B$-refit)** and **Regularized MISO FIR** across configurable TTSS/coeff trial templates (`Parameter Trials`) in both **Unconstrained** and **Constrained (Clarabel QP)** sets.
- **Compare, Predict & Promote**: Inspect candidate metrics ($R^2$, RMSE, gains), overlaid step-response grids, and full-canvas `Predict` time-series validation. Promote winning curves into the Master Model (choosing `→ MV` or `→ DV` for new inputs), or right-click any curve in an Identification or Convoluted Case to **Copy Curve** and **Paste Curve** directly into any unlocked Master cell (with automatic `dt`/horizon resampling).
- **Convoluted Cases**: Build cascade convolutions ($S_{A \to C} = \text{scale} \cdot \Delta S_{A \to B} * S_{B \to C}$) and linear combinations ($a \cdot S_1 + b \cdot S_2$) pulling curves from Master or any other Case, validate against plant data in `Predict`, and promote into Master.

### 3. Master Model, Conditioning, Optimization & Simulation
- **Master Model & Curve Workbench**: Full-bleed Inputs × Outputs step-response matrix with inline `Typical Move` scaling, shared per-CV column Y-scale, gain badges inside each plot, right-click **Curve Workbench** (`Time Shift`, `Gain Scale / Target K`, `Fit FOPDT`, `Smooth`, `Flatten Tail`, `Pure Ramp`, `Lock`), **Variable Reorder (`Properties`)**, and **Controller-vs-Controller Overlay & Tuning Diff**.
- **Visual RGA Gain Matrix & Conditioning Workbench**: Adjustable `RGA Tolerance`, `Exclude Ramp CVs`, color-coded `2×2` collinearity heat-map with clickable violation filter pills, live editable gain sandbox with `%Δ Gain` tracking, non-destructive `Apply Tweaks to Master`, `2×2` Violations Table + Physical Move Sanity Check, and Scaled Non-Square SVD RGA.
- **Configuration**: Clean, modern parameter tables for MVs (`Opt Type`, `LP Cost`, `R-Wt`, asymmetric `MaxUp`/`MaxDn`, `SS Max`, `MinMove`, `PV-SP Tol`, limits/validity), DVs, and CVs (split `Rk Hi/Lo`, `SS Hi/Lo`, `Dyn Hi/Lo`, limits/validity, Kalman `Observer`, `Ramps`, `Analyzers`, `P_start`, `PWL/Log` transforms) + Controller Watchdog and interactive `?` Parameter Guides.
- **Optimization**: Unified MV objectives (`Min Cost` / `Min Move` / `Target`), **LP Cost Calculator** modal (Direct MV cost + priced CV projection via Master gains), Rank-sorted Constraint Priority Ladder, and live **Stage-1 Clarabel Steady-State Simulator** with persisted operating points and exact dual shadow prices.
- **Simulation**: Interactive non-blocking **Dynamic Simulator** backed by `authrity_apc_engine::dmc::DmcController` (`Solve`, `Reset (t=0)`, `Step 1`, `Step +N`, `Play/Pause`, live `M` & `Move Blocking` & `Robustness` tuning, directional windup testing, Open-Loop vs. Closed-Loop Trend Wall, and multi-monitor **Pop-Out Trend Wall**).
- **Global Online Host Workspace**: Accessible from the top application bar **`Online`** button or the Welcome screen even before opening a `.amsp` project. Persist multiple **Saved Host Profiles** in preferences, browse live controllers & HMI-saved snapshots, inspect auto-start/restart badges and live `apc_engine` log tails, Start/Stop workers, **`Open as Project`** directly into Master Matrix, **`Import Sibling`** into an open workspace, or **`Diff vs. Active`**.
- **Persistence & Single-Gateway Deployment**: Crash-safe atomic gzip `.amsp` multi-controller workspaces with zero-raw-copy Undo/Redo (`Ctrl+Z` / `Ctrl+Y`), dirty-state close guard, and rolling `.amsp.bak` backups; 4 live themes (`Solid Dark`, `Solid Light`, `Nord Slate`, `Amber Phosphor`); streamlined **Deployment** view with collapsible Pre-Deploy Readiness checklist, on-demand Artifact Preview, SHA-256 **`.zip` Release Bundle** / `model.json` / DCS IO `.csv` export, and direct single-JSON push to `controller_host` (which automatically derives and non-destructively merges pure-RCAS OPC UA nodes).

---

## Build, Run & Test

```bash
# Recommended: release mode for smooth 60 FPS plotting & fast Subspace/FIR solves
cargo run --release --manifest-path model_studio/Cargo.toml

# Run full unit & real DC4 .clc integration test suite (offline)
cargo test --offline --release --manifest-path model_studio/Cargo.toml
```
