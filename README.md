<p align="left">
  <img src="assets/authrity-icon.svg" alt="AuTHRity" width="52" align="left" />
</p>

# AuTHRity

**Industrial Advanced Process Control (APC) in Rust over OPC UA.** · **[Project Website](https://thr-david.github.io/AuTHRity-APC/)** · **[Latest Release](https://github.com/THR-David/AuTHRity-APC/releases/latest)** · **[Discussions](https://github.com/THR-David/AuTHRity-APC/discussions)**

AuTHRity is an end-to-end, vendor-neutral platform for modeling, simulating, deploying, and operating Two-Stage Ranked LP/QP + Dynamic QP DMC/MPC controllers against live plant tags over OPC UA.

---

## Platform Showcase

<table>
  <tr>
    <td width="50%" align="center">
      <a href="assets/studio-master-matrix.png"><img src="assets/studio-master-matrix.png" alt="Model Studio — Master Step-Response Matrix" /></a><br/>
      <sub><b>Model Studio — Master Step-Response Matrix</b> (<code>VP_Splitter</code> 9 CV × 5 MV + 1 DV, integrating Ramp CV &amp; RGA health)</sub>
    </td>
    <td width="50%" align="center">
      <a href="assets/studio-simulator.png"><img src="assets/studio-simulator.png" alt="Model Studio — Dynamic DMC Simulator" /></a><br/>
      <sub><b>Model Studio — Closed-Loop Dynamic DMC Simulator</b> (live Stage-1/Stage-2 Clarabel solver &amp; Horizon Trend Wall)</sub>
    </td>
  </tr>
  <tr>
    <td width="50%" align="center">
      <a href="assets/studio-identification.png"><img src="assets/studio-identification.png" alt="Model Studio — Subspace &amp; FIR Identification" /></a><br/>
      <sub><b>Model Studio — Multi-TTSS Subspace &amp; FIR Identification</b> (overlaid candidate models &amp; steady-state gain comparison)</sub>
    </td>
    <td width="50%" align="center">
      <a href="assets/studio-predict.png"><img src="assets/studio-predict.png" alt="Model Studio — Validation Predict &amp; Residuals" /></a><br/>
      <sub><b>Model Studio — Step-Test Validation</b> (measured vs. predicted impurity response &amp; residual analysis)</sub>
    </td>
  </tr>
  <tr>
    <td colspan="2" align="center">
      <a href="assets/hmi-overview.png"><img src="assets/hmi-overview.png" alt="Web HMI — Live Controller Overview &amp; Prediction Horizon" /></a><br/>
      <sub><b>Web HMI — Live Controller Overview &amp; Prediction Horizon</b> (real-time CV/DV/MV tables, pure native DCS RCAS status, and closed-loop trajectory)</sub>
    </td>
  </tr>
</table>

---

## Platform Components

AuTHRity separates offline engineering, real-time control execution, supervision, operator HMI, and process simulation across clean Rust services sharing a single pure-RCAS OPC UA tag contract:

- **`model_studio`** *(Native Rust / `egui` APC Modeling Workbench)* — Step-test data acquisition (`.clc`, CSV/TXT, QuestDB), non-destructive vector conditioning, Multi-TTSS Block-Hankel SVD **Subspace** + **Regularized FIR** identification (with exact steady-state gain Clarabel QP constraints), **Convoluted Cases** (cascade convolution & linear curve synthesis), Master Model assembly with **Curve Workbench** & right-click Case-to-Master Curve Copy/Paste, **Visual RGA Gain Matrix & Collinearity Explorer**, **LP Cost Calculator**, **Stage-1 Steady-State Simulator**, interactive **Dynamic Simulator** (with multi-monitor Pop-Out Trend Wall), multi-controller gzip `.amsp` workspaces with Undo/Redo, global top-bar **Online** Host workspace (Saved Host Profiles, live snapshots, log tail, Open as Project / Import Sibling), and single-gateway deployment (`.json` / SHA-256 `.zip` Release Bundles).
- **`apc_engine`** *(Controller Runtime)* — Pure `step_response` Two-Stage Ranked LP/QP + Sparse Dynamic QP DMC controller (`clarabel`) executing over OPC UA with split High/Low CV ranks, `Dyn ECE`, pure `[Low, High]` Setpoint/Zone bounds, integrating/ramp CVs, non-uniform `move_blocking`, online `Robustness`, Kalman disturbance observers (`OutputStep`, `InputDisturbance`, `OutputRamp`), deadtime-compensated analyzer bias, nonlinear PWL/Log transforms, directional anti-windup, watchdog shedding, graceful bumpless shutdown (`--stop-file` / signals), safe boot modes (`--boot-mode 0|1`), and Pure Native DCS Remote Cascade (`Mode == 3`, split unidirectional `SP` / `SP_Target`).
- **`controller_host`** *(Single-Gateway Supervisor)* — Stores versioned model JSONs, validates `step_response` `.json` or SHA-256 `.zip` Release Bundles, automatically generates pure-RCAS OPC UA node maps and non-destructively merges them into `opcua_server`, persists desired runtime state (`runtime_state.json`) for safe boot auto-resume (`OFF` / `OPEN LOOP`), supervises worker restarts with exponential backoff & crash-loop protection, and gracefully stops workers bumplessly on shutdown.
- **`hmi`** *(Rust Axum Backend + React/TS Frontend)* — Real-time WebSocket operator/engineer HMI with Auth/RBAC (SQLite + Argon2id, persistent sessions, audit log), multi-host Controller Host registry, QuestDB historian trends, live `SP` vs `SP_Target` / `Robustness` / `WhyOff` / `CV:Status` / `ActiveConstraints` diagnostics, per-controller **Auto-Start on Boot** controls, and single-file `.json` / `.zip` Release Bundle deployment.
- **`opcua_server`** *(OPC UA Process Server)* — Hosts the live process namespace with non-destructive YAML node merge hot-reload (preserving active operator limits and values), automatic X.509 certificate SAN generation covering configured LAN IPs/hosts, and endpoint security management.
- **`virtual_plant`** *(Pure-RCAS Plant Simulator & Step-Test Generator)* — Three built-in plants + an optional generic model-driven runner, all enforcing native DCS RCAS (`SP`/`SP_Target` + heartbeat watchdog), plus built-in `--generate-steptest` CSV and `--extract-model` JSON/YAML CLI modes.

---

## Architecture Overview

```
┌─────────────────┐      OPC UA       ┌──────────────────┐
│  DCS / PLC (or  │◄────────────────► │   OPC UA Server  │
│  Virtual Plant) │  SP / SP_Target   └────┬─────────▲───┘
└─────────────────┘    Mode == 3           │         │ Non-destructive
                                    OPC UA │         │ YAML node merge
┌─────────────────┐   .json / .zip         ▼         │ (HTTP :9090)
│  Model Studio   │──────────────────►┌──────────────┴───┐      spawns      ┌──────────────────┐
│ (Offline Eng.)  │   HTTP (:8080)    │ Controller Host  │─────────────────►│    APC Engine    │
└─────────────────┘                   │ (Single Gateway) │                  │  (DMC Workers)   │
                                      └────────▲─────────┘                  └──────────────────┘
                                               │ HTTP (Deploy & Lifecycle)
                                      ┌────────┴──────────────────────┐     ┌──────────────────┐
                                      │      HMI Backend (Rust)       │────►│     QuestDB      │
                                      │  WebSocket · Auth/RBAC · OPC  │ ILP │  Historian/Trend │
                                      └────────▲──────────────────────┘     └──────────────────┘
                                               │ WebSocket / HTTP (:3000)
                                      ┌────────┴──────────────────────┐
                                      │    HMI Frontend (React/TS)    │
                                      │  Tables · Tuning · Deploy     │
                                      └───────────────────────────────┘
```

---

## Download & Run Pre-Built Releases (Windows & Linux)

Pre-built binaries are attached to [GitHub Releases](../../releases) — no Rust or Node.js toolchain required:

- **Model Studio (`AuTHRity-ModelStudio-<version>-<os>-x64`)**
  1. Unzip and launch `authrity-model-studio` (or `authrity-model-studio.exe`).
  2. Open one of the bundled demo projects in `sample_projects/` (`VP_Splitter.amsp`, `VP_HeavyOilFractionator.amsp`, or `VP_PassBalancing.amsp`) to explore the Master Model Matrix, Visual RGA, LP Cost Calculator, and Dynamic Simulator immediately — or import raw CSVs from `sample_datasets/` to run step-test identification from scratch.
- **Full Runtime Demo (`AuTHRity-Runtime-<version>-<os>-x64`)**
  1. Unzip and run `./start-demo.sh` (Linux) or double-click `start-demo.bat` (Windows; use `stop-demo.bat` to stop).
  2. Open `http://localhost:3000` in your browser and sign in with the default admin credentials (`admin` / `password` — you will be prompted to change it on first login).
  3. Open a controller (`VP_PassBalancing`, `VP_Splitter`, or `VP_HeavyOilFractionator`), start it under **Manage**, and switch the header mode selector from **OFF** → **OPEN LOOP** → **CLOSED LOOP**.

*(Windows note: pre-release `.exe` binaries are currently unsigned, so Windows SmartScreen may ask you to click **More info → Run anyway**.)*

---

## Linux `systemd` & Proxmox VE LXC Deployment (Single & Multi-Host)

Ready-to-run Linux `systemd` units, an in-place release updater (`authrity-update`), and an interactive Proxmox LXC helper script live in [deploy/systemd/](deploy/systemd/):

- **Proxmox VE One-Liner** *(run on your Proxmox host shell)*:
  ```bash
  bash -c "$(curl -fsSL https://raw.githubusercontent.com/THR-David/AuTHRity-APC/main/deploy/systemd/proxmox-create-lxc.sh)"
  ```
  Prompts for either:
  1. **Full Stack** (`OPC UA Server + Controller Host + Web HMI + Virtual Plant`, with optional LAN OPC UA binding for multi-host networks), or
  2. **Controller Host Only** (lean worker node wired to an existing OPC UA Server IP — register it in HMI `Settings → Infrastructure → Controller Host Registry`).
- **Ubuntu 24.04+ VM / Bare-Metal Bootstrap**: run [deploy/systemd/install-linux.sh](deploy/systemd/install-linux.sh) (`--plain-http --opc-bind-lan` for Full Stack, or `--controller-host-only --opc-host <ip>` for a worker host).
- **Safe In-Place Upgrades**: run `authrity-update` (or `pct exec <CTID> -- authrity-update` from Proxmox) to pull the latest GitHub Release with SHA-256 verification while preserving all configs, PKI certs, SQLite DB, and deployed models.

---

## Included Virtual Plants & Step-Test Datasets

AuTHRity ships with three distinct, 100% original virtual plants and ready-to-import step-test CSV datasets so you can test the entire workflow from raw data to closed-loop control out of the box:

![AuTHRity Web HMI Plant Overview](assets/hmi-plant-overview.png)
*Live multi-controller Plant Overview in the AuTHRity Web HMI running all three built-in Virtual Plants over OPC UA.*

| Plant | Process | Dimensions | Sample Project / Step-Test CSV | What It Showcases |
|---|---|---|---|---|
| **`VP_PassBalancing`** | 6-Pass Fired Heater | 6 MV × 7 CV (`Ts = 10s`) | [VP_PassBalancing.amsp](model_studio/sample_projects/VP_PassBalancing.amsp) | Rapid 2-minute live pass equalization, Rank-1 zero-sum bias constraint, cyclic coking disturbances |
| **`VP_Splitter`** | Nonlinear 31-Stage C3/C4 Splitter (tray-by-tray VLE + Francis weir hydraulics) | 5 MV (`FC_FEED_SP` MV/DV-switchable) × 1 DV (`TI_FEED_PV`) × 9 CV (`Ts = 20s`) | [VP_Splitter.amsp](model_studio/sample_projects/VP_Splitter.amsp) · [VP_Splitter_steptest.csv](virtual_plant/datasets/VP_Splitter_steptest.csv) *(120 h @ 15 s)* | Feed maximization, floating pressure vs. flooding ΔP, integrating drum level (Ramp CV), GC deadtime, valve saturation, and logarithmic purity nonlinearity |
| **`VP_HeavyOilFractionator`** | Prett & Morari (1987) Heavy Oil Fractionator Benchmark | 3 MV × 2 DV × 7 CV (`Ts = 60s`) | [VP_HeavyOilFractionator.amsp](model_studio/sample_projects/VP_HeavyOilFractionator.amsp) · [VP_HeavyOilFractionator_steptest.csv](virtual_plant/datasets/VP_HeavyOilFractionator_steptest.csv) *(160 h @ 30 s)* | 27–28 min deadtimes, high-RGA coupling, bottoms duty minimization, and live parametric gain-uncertainty dials (`Eps1..Eps3`) |
| **`[generic_plant]`** | Any Local `step_response` JSON | Any | Custom | Point `virtual_plant/config/settings.toml` at any private local `model.json` to simulate it live over OPC UA |

---

## Try Model Studio Immediately (No Server Required)

Run the native workbench in release mode (recommended for 60 FPS plotting and fast identification):

```bash
cargo run --release -p authrity-model-studio
```

1. Click **Import CSV** and open [virtual_plant/datasets/VP_Splitter_steptest.csv](virtual_plant/datasets/VP_Splitter_steptest.csv) (or [VP_HeavyOilFractionator_steptest.csv](virtual_plant/datasets/VP_HeavyOilFractionator_steptest.csv)).
2. Create an Identification Case, select Independents & Dependents (mark `LI_DRUM_PV` as **Ramp**), and run Multi-TTSS **Subspace + FIR** identification.
3. Promote curves into the **Master Model** (`FC_FEED_SP` can be promoted as `→ MV` for feed maximization or `→ DV` for feedforward), inspect the **Visual RGA Gain Matrix**, configure economics in the **LP Cost Calculator**, and test closed-loop behavior in the **Dynamic Simulator**.
4. Export a SHA-256 **`.zip` Release Bundle** or deploy directly to `controller_host`.

---

## Quick Start (Full Local Live Stack)

### Prerequisites
- Rust (1.94+)
- Node.js (20+)
- *(Optional)* QuestDB for historical trends — set `historian.enabled = false` in [hmi/config/settings.toml](hmi/config/settings.toml) to run without QuestDB.

### 1) Configure Endpoints
Defaults run locally on `127.0.0.1`. For multi-host / Proxmox / process-network setups, see [CONFIGURATION_GUIDE.md](CONFIGURATION_GUIDE.md) and update:
- [opcua_server/config/serversettings.env](opcua_server/config/serversettings.env)
- [hmi/config/settings.toml](hmi/config/settings.toml)
- [virtual_plant/config/settings.toml](virtual_plant/config/settings.toml)

### 2) Start Services

```bash
# Terminal 1: OPC UA server (loads VP_PassBalancing, VP_Splitter, VP_HeavyOilFractionator YAMLs)
cd opcua_server && cargo run --release

# Terminal 2: Virtual plant simulator (pure native DCS RCAS)
cd virtual_plant && cargo run --release

# Terminal 3: Single-gateway Controller Host supervisor
cd controller_host && cargo run --release

# Terminal 4: HMI frontend build + backend server (HTTP + WebSocket)
cd hmi/frontend && npm install && npm run build
cd .. && cargo run --release
```

Open `http://localhost:3000` (for production, place HMI behind HTTPS/TLS reverse proxy and expose `https://` / `wss://` only).

### Regenerate Custom Virtual Plant Datasets or Models (CLI)

```bash
# Generate a custom step-test CSV
cargo run --release -p authrity-virtual-plant -- \
  --generate-steptest splitter --hours 120 --sample-sec 15

# Extract nominal AuTHRity step_response JSON & pure-RCAS YAML
cargo run --release -p authrity-virtual-plant -- --extract-model splitter     # add --feed-as-dv for 4-MV + 2-DV variant
cargo run --release -p authrity-virtual-plant -- --extract-model fractionator
```

---

## Build & Test

AuTHRity is structured as a single root Cargo workspace (`Cargo.toml` + unified `Cargo.lock`):

```bash
# Build all runtime services (release)
cargo build --release -p authrity-opcua-server -p authrity-apc-engine -p authrity-hmi -p authrity-virtual-plant -p controller_host

# Run the full workspace test suite (release recommended for SVD & closed-loop tests)
cargo test --release --workspace

# Build HMI frontend
cd hmi/frontend && npm ci && npm run build
```

Platform-specific build and packaging scripts live in `Build_scripts/`.

---

## Documentation

- [SYSTEM_OVERVIEW.md](SYSTEM_OVERVIEW.md) — Cross-service architecture and API surface
- [model_studio/README.md](model_studio/README.md) · [model_studio/ARCHITECTURE_INDEX.md](model_studio/ARCHITECTURE_INDEX.md)
- [apc_engine/APC_ENGINE_OVERVIEW.md](apc_engine/APC_ENGINE_OVERVIEW.md) · [apc_engine/DCS_ADAPTER_GUIDE.md](apc_engine/DCS_ADAPTER_GUIDE.md)
- [virtual_plant/ROADMAP.md](virtual_plant/ROADMAP.md) · [virtual_plant/MIGRATION_NOTES.md](virtual_plant/MIGRATION_NOTES.md)
- [hmi/ROADMAP.md](hmi/ROADMAP.md) · [controller_host/ROADMAP.md](controller_host/ROADMAP.md)
- [CONFIGURATION_GUIDE.md](CONFIGURATION_GUIDE.md) · [hmi/QUESTDB_SETUP.md](hmi/QUESTDB_SETUP.md)

---

## Safety Notice

AuTHRity is **supervisory APC software only** — not a SIL-rated safety controller. Always enforce limit blocks, range checks, rate-of-change limits, and heartbeat watchdogs in your DCS/PLC.

## License

Apache-2.0. See [LICENSE](LICENSE).

Copyright (c) 2026 THR.
