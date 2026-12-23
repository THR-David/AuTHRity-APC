# Virtual Plant Roadmap (AuTHRity 2.0)

This roadmap tracks the first-principles process simulators, step-test dataset generators, and live OPC UA benchmark plants in `virtual_plant/`.

Every virtual plant in AuTHRity 2.0 follows the **Pure Native DCS RCAS** contract:
- Reads `<MV>:Mode` and `<MV>:SP_Target` (`APC -> DCS`).
- When `Mode == 3` (RCAS): adopts `SP_Target`, drives the simulated regulatory loop, and publishes live `<MV>:SP` (`DCS -> APC`).
- When `Mode != 3` (Manual/Auto/Cascade): ignores `SP_Target` and holds local/operator `<MV>:SP`.
- Enforces a simulated DCS **Heartbeat Watchdog** (`Mode 3 -> 1` if `<Ctrl>:Heartbeat` freezes past `runtime.watchdog_timeout_sec`).

---

## Plant Suite Architecture

| Plant | Type | Dimensions | Sample Time | Purpose | Status |
|---|---|---|---|---|---|
| **`VP_PassBalancing`** | 6-Pass Fired Heater | 6 MV × 7 CV | 10 s | Fast 2-minute live demo of equalization + Rank-1 zero-sum bias constraint + cyclic coking disturbances | ✅ Completed |
| **`VP_Splitter`** | Nonlinear 31-Stage C3/C4 Splitter (Column A VLE/tray ODE core + industrial hydraulics, floating pressure, valves, GC deadtime, feed thermal quality) | 5 MV (`FC_FEED_SP` MV/DV-switchable) × 1 DV (`TI_FEED_PV`) × 9 CV | 60 s | Flagship refinery APC workflow: built-in `--generate-steptest` CSV exporter → full `model_studio` identification → live closed-loop control with Feed Maximization or Feedforward, Ramp CV, floating pressure vs. flooding ΔP, GC deadtime, valve anti-windup, LP economics, and real nonlinear mismatch | ✅ Completed |
| **`VP_HeavyOilFractionator`** | Prett & Morari (1987) Heavy Oil Fractionator Academic Benchmark | 3 MV × 2 DV × 7 CV | 60 s | Classic MPC robustness & long-deadtime benchmark (up to 27–28 min deadtime + live configurable parametric gain-uncertainty dials $\varepsilon_1, \varepsilon_2, \varepsilon_3 \in [-1, 1]$ + 160h step-test CSV) | ✅ Completed |
| **`GenericStepPlant`** | Model-Driven Runner (`[generic_plant]`) | Any local `model.json` | Model `Ts` | Run any private/custom exported AuTHRity 2.0 `step_response` JSON live over OPC UA with optional gain mismatch & noise | ✅ Completed |

---

## Phase 1: `VP_Splitter` — Flagship Nonlinear Refinery Column *(Completed)*

### 1.1 First-Principles Nonlinear Physics Core (`src/plant/splitter.rs`)
- [x] **31-stage binary C3/C4 tray-by-tray ODE model** (reboiler + 29 trays with feed at tray 15 + total condenser/reflux drum) with pressure-dependent relative volatility $\alpha(P)$ and Francis-weir liquid hydraulics ($\tau_L$).
- [x] **Integrating Reflux Drum Level (`LI_DRUM_PV`)**: Open-loop drum material balance driven by $V - L - D$ so `FC_DIST_SP` acts as a true APC MV on a Ramp CV.
- [x] **Floating Pressure & Condenser Valve (`PC_TOP_SP` / `PC_TOP_OP`)**: Lowering pressure improves $\alpha(P)$ (saves reboiler steam) while reducing condenser $\Delta T$ and driving `PC_TOP_OP` toward saturation.
- [x] **Column Flooding Hydraulics (`DP_COL_PV`)**: Scales with $V^2 / \rho_V(P)$ + liquid load, creating the real-world tradeoff between floating pressure and flooding ΔP.
- [x] **GC Analyzers (`AI_TOP_C4`, `AI_BTM_C3`)**: Ring-buffer chromatograph deadtime (6 min top, 8 min bottom) + realistic sensor noise.
- [x] **Unmeasured Disturbance Injection**: Live OPC UA tags (`VP_Splitter:FeedComp`, `VP_Splitter:DisturbanceEnable`) to inject unmeasured feed composition ($z_F$) steps/drifts for closed-loop disturbance rejection testing.

### 1.2 Offline Step-Test Dataset Generator & Model Extraction CLI
- [x] `virtual_plant --generate-steptest splitter --hours 120 --sample-sec 15 --out datasets/VP_Splitter_steptest.csv`: Runs the nonlinear column offline (36h one-at-a-time + 84h asynchronous multi-variable steps) and exports a clean, 100% original 5-day step-test CSV (28,800 rows @ 15s; 5 MVs incl. `FC_FEED_SP` + `TI_FEED_PV` thermal DV + 9 CVs) ready to import into `model_studio`.
- [x] `virtual_plant --extract-model splitter [--feed-as-dv]`: Extracts the nominal `step_response` model (`9 × 5 × 120` + `9 × 1 × 120`, or 4 MV + 2 DV with `--feed-as-dv`) directly from the nonlinear plant, outputting ready-to-run `controller_host/models/VP_Splitter/VP_Splitter.json` and `opcua_server/models/VP_Splitter.yaml`.

### 1.3 Live OPC UA Integration & Verification
- [x] Per-plant enable flags in `virtual_plant/config/settings.toml` (`[plants] pass_balancing = true`, `splitter = true`, `splitter_noise_scale = 0.25`).
- [x] Full native DCS RCAS loop in `virtual_plant/src/main.rs` for `VP_Splitter` (with `HeartbeatWatchdog`, `SP`/`SP_Target`, and `VP_Splitter:FeedComp` / `DisturbanceEnable` hooks).
- [x] Regression tests: nonlinear steady-state mass balance conservation, step-response gain sign sanity, high-purity nonlinearity check, and `apc_engine` load + floating-pressure optimization verification on `VP_Splitter.json`.

---

## Phase 2: `VP_HeavyOilFractionator` — Academic Robustness Benchmark *(Completed)*

- [x] Implemented the published Prett & Morari (1987) **Heavy Oil Fractionator** transfer-function plant (`3 MV`: `TOP_DRAW_SP`, `SIDE_DRAW_SP`, `BTM_REFLUX_SP`; `2 DV`: `INT_REFLUX_DV`, `UPP_REFLUX_DV`; `7 CV`: `TOP_EP_CV`, `SIDE_EP_CV`, 4 intermediate tray temperatures, `BTM_REFLUX_TEMP_CV`) in `src/plant/heavy_oil_fractionator.rs`.
- [x] Added live OPC UA mismatch parameters (`Eps1`, `Eps2`, `Eps3` $\in [-1, 1]$) implementing the published parametric gain-uncertainty envelope so engineers can test `Robustness` and Kalman observers against the classic benchmark scenarios.
- [x] Added `--generate-steptest fractionator` (160h @ 30s, two-phase OAT + asynchronous MIMO) and `--extract-model fractionator` CLI modes plus shipped `VP_HeavyOilFractionator.json` / `.yaml` / `VP_HeavyOilFractionator_steptest.csv`.

---

## Phase 3: End-to-End Scenarios & Training Guides *(Planned)*

- [ ] Add a `virtual_plant/README.md` step-by-step tutorial walking through:
  1. Importing `virtual_plant/datasets/VP_Splitter_steptest.csv` into `model_studio`.
  2. Identifying stable + integrating (`LI_DRUM_PV`) models, conditioning RGA, configuring LP costs for floating-pressure steam minimization, and verifying closed-loop response in the Dynamic Simulator.
  3. Exporting a `.zip` Release Bundle, deploying via HMI / `controller_host`, and controlling live `VP_Splitter` in RCAS.
