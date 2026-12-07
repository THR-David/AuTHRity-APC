# AuTHRity Model Studio

Native Rust (`eframe` / `egui` / `egui_plot`) DMCplus-style APC modeling workbench for plant step-test data inspection, non-destructive vector conditioning, multi-horizon Subspace & FIR system identification, master model assembly, closed-loop DMC simulation, and deployment.

> **Resuming work or onboarding an AI coding agent?** Read [ARCHITECTURE_INDEX.md](ARCHITECTURE_INDEX.md) first — it captures the complete file index, APC domain invariants, math details, `.clc` format notes, and UI patterns.

---

## Core Workflow

### 1. Datasets & Vector Trends (`Datasets` Workspace)
- **Data Acquisition**: Import **Aspen DMC Collect (`.clc`)** step-test files, **CSV / TXT** exports, **QuestDB Historian** queries, or generate the built-in coupled 2×2+DV demo dataset.
- **Sacred Raw Data**: Original `.clc` / CSV files are never modified on disk. Raw samples are stored immutably in `DataVector.raw_values`, and all edits are replayed non-destructively.
- **Left Project Browser**:
  - Lists all vectors with **Name**, **Description**, and **Units** + plot checkboxes.
  - Right-click any Dataset, Folder, or Vector to organize custom folders (e.g., `Independent`, `Dependent`, auto-managed `fx Calculated`), **Rename**, **Copy**, **Paste**, or **Delete**.
- **Hero Vector Trends Plot**:
  - Real Date/Time X-axis (`MM-DD HH:MM[:SS]`), tight `[START, END]` timeframe framing with clickable 1.5% edge gutters, draggable vertical height splitter, X-only zoom (`Unlock X-Zoom` / `Reset X`), `Auto Y` or manual `Y Min` / `Y Max`, and viewport-aware min/max decimation for smooth 60 FPS on 20k–500k+ row datasets.
  - **Mark Timeframe**: click two points on the plot (or in the `START`/`END` gutters) to **Mark Bad (Exclude)**, **Mark Good (Include)**, **Interpolate** spikes (with reason note & teal highlight band + optional dotted `Raw Underlay`), or **Remove Interp** to restore exact raw data.
- **Data Modifications & Slices**: Unified bottom audit log showing interpolations (filtered to plotted vectors by default, with `Show All Vectors` toggle), calculated vector formulas, and Exclude/Include slices.
- **Create Calculated Vector Popup**: Define formulas using simple variables (`a - b`, `(a + b) / c`, `lead(a, 15)`, `ema(a, 0.25)`, etc.), bind each variable to any Dataset Vector or numeric Constant, preview stats live, and save directly into the auto-managed `fx Calculated` folder.

### 2. Identification Cases (`Cases` Workspace)
- **Empty by Default**: Every new Case starts completely blank.
- **Dependents & Independents**: Choose **Dependents (Outputs / Y)** and **Independents (Inputs / U)** freely from selected Dataset(s) or Dataset Folders — no MV / DV / CV controller role assignment required during modeling.
- **Optional Steady-State Gain Constraints**: Collapsible `Dependent × Independent` input grid (blank = free fit, number e.g. `1.25` or `-0.4` = exact steady-state gain $K_{ss}$, `0` = exclude relationship, `+`/`-` = optional sign constraint).
- **Multi-TTSS Model Bank**: Run **Subspace (Block-Hankel SVD)** (auto or fixed state order `n = 1..8`) and **Regularized MISO FIR** across multiple TTSS horizons (e.g., `45, 90, 120` min) in both **Unconstrained** and **Constrained (Clarabel QP)** sets.
- **Compare & Promote**: Inspect the Candidate Comparison Table ($R^2$, RMSE, gains), overlaid step-response plots, and time-series validation fit/residuals. Promote winning curves into the Master Model (choosing `→ MV` or `→ DV` for new inputs on promotion).

### 3. Master Model, Matrix, Simulator & Deploy
- **Master Model (`Master Model` & `Matrix & RGA`)**: Configure CVs (Rank, ECE Hi/Lo, LP Cost, Bias Filter, Alpha, Integrating), MVs (LP Cost, R-Wt, MaxMove), and DVs; inspect the full step-response matrix, Gain Matrix $G$, Condition Number $\kappa(G)$, and **RGA**.
- **Closed-Loop Simulator (`Simulator`)**: Runs the real `authrity_apc_engine::dmc::DmcController` (Two-Stage Ranked LP/QP + Dynamic QP) in-process with gain mismatch, extra dead time, noise, setpoint steps, disturbances, and per-MV RCAS toggles.
- **Project Persistence & Export (`File` menu & `Deploy`)**:
  - Crash-safe atomic `.amsp` / `.json` project save/open (`Ctrl+N`, `Ctrl+O`, `Ctrl+S`, `Ctrl+Shift+S`, `Ctrl+B`), Recent Projects, and 4 live SolidCraft themes (`Solid Dark`, `Solid Light`, `Nord Slate`, `Amber Phosphor`).
  - Export `UnifiedModel` `.json` and pure-RCAS OPC UA `.yaml` (no `ModeTarget`).

---

## Build, Run & Test

```bash
# Recommended: release mode for smooth 60 FPS plotting & fast Subspace/FIR solves
cargo run --release --manifest-path model_studio/Cargo.toml

# Run full unit & real DC4 .clc integration test suite
cargo test --release --manifest-path model_studio/Cargo.toml

# Offline check / test (no network required)
cargo check --offline --manifest-path model_studio/Cargo.toml
cargo test --offline --release --manifest-path model_studio/Cargo.toml
```
