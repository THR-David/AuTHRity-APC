# AuTHRity

Advanced Process Control in Rust over OPC UA.

AuTHRity is an industrial Advanced Process Control (APC) platform for deploying and operating DMC/MPC controllers against live plant tags through OPC UA. It is designed for the full controller lifecycle: model creation, simulation, deployment, supervision, and operator visibility.

## Quick Overview

This system provides a practical path from model to closed-loop execution:

- **Offline modeling & identification**: `model_studio` is a native Rust (`egui`) DMCplus-style engineering workbench for Aspen `.clc` / CSV / QuestDB step-test preparation, non-destructive vector conditioning, Multi-TTSS Subspace + FIR identification (with exact steady-state gain Clarabel QP constraints), Master Model assembly, and in-process closed-loop DMC simulation.
- **Controller execution**: `apc_engine` runs a Two-Stage Ranked LP/QP + Dynamic QP DMC loop each scan over OPC UA, reads live CV/MV/DV states and limits, solves constrained moves, and writes setpoints under pure native DCS Remote Cascade (RCAS).
- **Operational supervision**: `controller_host` handles deployment/versioned model storage and starts/stops controller instances as managed processes.
- **Education and system testing**: `virtual_plant` simulates representative unit behavior (Debutanizer/CSTR) for learning APC workflows and testing the AuTHRity stack behavior end-to-end.
- **Operator and engineer workflow**: `hmi` provides real-time visibility, tuning, RBAC, historian trends, and deployment actions through a Rust backend + React frontend.
- **Interoperability**: `opcua_server` exposes/hosts process nodes so the stack can integrate with DCS/PLC environments using standard OPC UA patterns.

The design separates concerns across services so control logic, supervision, simulation, and UI can evolve independently while sharing a consistent tag model.

## Node-RED Bridge (Optional)

Node-RED can be used as an OPC UA ⇄ OPC DA translation layer between AuTHRity and legacy DCS systems.
This provides a practical way to handle mode handshakes and write mapping without building a custom bridge service.

## Architecture Overview

```
┌─────────────────┐      OPC UA       ┌──────────────────┐
│     DCS/PLC     │◄────────────────► │  OPC UA Server   │
│                 │                   │                  │
└─────────────────┘                   └───────────────┬──┘
                                         ▲            │
                                  OPC UA │            │ OPC UA
                                         ▼            │
┌─────────────────┐           ┌──────────────────┐    │
│ Controller Host │──────────►│    APC Engine    │    │
│  (Supervisor)   │   spawns  │  (Child Process) │    │
└─────────────────┘           └──────────────────┘    │
         ▲                                            │
         │ HTTP (Control API)                         │
         │                                            │
┌────────┴───────────────────────────────┐            │
│         HMI Backend (Rust)             │◄───────────┘
│  • WebSocket Server                    │
│  • OPC UA Bridge                       │◄────►┌───────────────────────┐
└────────────────────────────────────────┘      │       QuestDB         │
         ▲                                      │  • Process Historian  │ 
         │                                      │  • Trends             │
         │ WebSocket/HTTP                       │  • step-response      │                                   
         ▼                                      └───────────────────────┘
┌────────────────────────────────────────┐
│       HMI Frontend (React/TS)          │
│  • Process Tables & Tuning             │
│  • Real-time Visualization             │
└────────────────────────────────────────┘
```

## Screenshots

Live screenshots from local runs:

### HMI Overview
![AuTHRity HMI Screenshot](assets/HMIscreenshot.png)

### Plant Overview
![Plant Overview](assets/plant_overview.png)

### Model Management
![Models Overview](assets/models%20overview.png)

### Model Generator (Setup)
![Model Generator](assets/modelgenerator1.png)

### Model Generator (Visualization)
![Generator Visualization](assets/generator%20visuallize.png)

### Prediction & Control Horizon (Pass Balancing)
![Prediction and Control Horizon](assets/prediction_control.png)

### FOPDT Physics View
![FOPDT Physics](assets/fopdt%20physics.png)

## What Is Here

- `model_studio`: Native Rust DMCplus-style modeling workbench (`.clc`/CSV/QuestDB, Multi-TTSS Subspace & FIR sysid, Master Model, closed-loop DMC simulator, `.amsp` projects). Guide: [model_studio/README.md](model_studio/README.md) · Resume index: [model_studio/ARCHITECTURE_INDEX.md](model_studio/ARCHITECTURE_INDEX.md)
- `opcua_server`: OPC UA server with YAML node hot-reload API.
- `virtual_plant`: Debutanizer + CSTR simulator writing OPC UA tags.
- `apc_engine`: Two-Stage Ranked DMC/MPC worker that reads PV/targets and writes MV setpoints over native RCAS. APC concept overview: [apc_engine/APC_ENGINE_OVERVIEW.md](apc_engine/APC_ENGINE_OVERVIEW.md)
- `controller_host`: Supervisor API that deploys model JSON and starts `apc_engine`.
- `hmi`: Rust backend + React frontend over WebSocket for real-time operator/engineer monitoring, tuning, and deployment.

See [SYSTEM_OVERVIEW.md](SYSTEM_OVERVIEW.md) for data flow details and [roadmap/ROADMAP.md](roadmap/ROADMAP.md) for active priorities.

## Model Studio (Offline Modeling Workbench)

Run the standalone native workbench:

```bash
cargo run --release --manifest-path model_studio/Cargo.toml
```

- Import Aspen DMC Collect (`.clc`), CSV/TXT, or QuestDB historian datasets with sacred non-destructive raw data.
- Organize vectors into custom folders in the sidebar, mark bad slices, interpolate spikes (with audit log & raw underlay), and create calculated vectors with an `a + b` variable binder.
- Run empty-by-default Identification Cases over **Dependents ($Y$)** and **Independents ($U$)** with optional exact steady-state gain constraints (`Clarabel` QP), comparing Multi-TTSS **Subspace** and **FIR** step-response overlays.
- Promote winning curves into the Master Model (`→ MV` / `→ DV`), verify in the in-process Closed-Loop DMC Simulator, save crash-safe `.amsp` projects, and export `UnifiedModel` `.json` + pure-RCAS OPC UA `.yaml`.

## Quick Start (Local Dev)

### Prerequisites

- Rust (1.70+)
- Node.js (18+)

### 1) Configure OPC UA Endpoints

Update IP/host in:

- [opcua_server/config/serversettings.env](opcua_server/config/serversettings.env)
- [hmi/config/settings.toml](hmi/config/settings.toml)
- [virtual_plant/config/settings.toml](virtual_plant/config/settings.toml)

Details in [CONFIGURATION_GUIDE.md](CONFIGURATION_GUIDE.md).

If you build a portable bundle with `Build_scripts/windows/copy_portable.ps1`, run `portable-windows/CONFIGURE.ps1` to update IPs in the packaged configs.

### 2) Start Services (4 Terminals)

```bash
# Terminal 1: OPC UA server
cd opcua_server
cargo run
```

```bash
# Terminal 2: Simulator
cd virtual_plant
cargo run
```

```bash
# Terminal 3: Supervisor API
cd controller_host
cargo run
```

```bash
# Terminal 4: HMI backend (HTTP + WebSocket)
cd hmi
cargo run
```

Build the frontend before running the HMI:

```bash
cd hmi/frontend
npm install
npm run build
```

Then open http://localhost:3000.

For local development, HTTP is fine. For plant or production deployments, place HMI behind HTTPS/TLS (typically via reverse proxy) and expose `https://` / `wss://` only.


### 3) Start a Controller

- Use the HMI deploy flow to upload a model JSON, or
- Call the supervisor API to start a controller (it spawns `apc_engine`).

The engine uses CLI args for runtime config: `--model`, `--opc`, `--pki`.

## Models and Nodes

- Controller models are JSON files loaded by `apc_engine`.
- OPC UA node definitions are YAML files loaded by `opcua_server` and read by HMI.

See [apc_engine/src/config.rs](apc_engine/src/config.rs) and [apc_engine/src/modelloader.rs](apc_engine/src/modelloader.rs).

## Historian (Recommended but optional)

QuestDB logging is enabled in the HMI backend. Setup notes are in [hmi/QUESTDB_SETUP.md](hmi/QUESTDB_SETUP.md).

## Build and Test

```bash
just build-all
```

Organized platform-specific build and packaging entry points are available in `Build_scripts/`:

- `Build_scripts/linux/` for native Linux build/package wrappers.
- `Build_scripts/windows/` for native Windows PowerShell wrappers.
- `Build_scripts/linux_cross_compile/` for Linux -> Windows `.exe` cross-compile + packaging.

```bash
cd apc_engine
cargo test
```

## Docs

- [AGENTS.md](AGENTS.md) — Workspace & AI-agent context guide
- [model_studio/README.md](model_studio/README.md) & [model_studio/ARCHITECTURE_INDEX.md](model_studio/ARCHITECTURE_INDEX.md)
- [SYSTEM_OVERVIEW.md](SYSTEM_OVERVIEW.md)
- [roadmap/ROADMAP.md](roadmap/ROADMAP.md)
- [CONFIGURATION_GUIDE.md](CONFIGURATION_GUIDE.md)
- [apc_engine/APC_ENGINE_OVERVIEW.md](apc_engine/APC_ENGINE_OVERVIEW.md)
- [apc_engine/DCS_ADAPTER_GUIDE.md](apc_engine/DCS_ADAPTER_GUIDE.md)
- [hmi/QUESTDB_SETUP.md](hmi/QUESTDB_SETUP.md)

## Safety Notice

This project is not certified for safety-critical use. Treat it as experimental software and validate thoroughly before any real-world deployment.

Operational guidance: validate all MPC/DMC outputs in your DCS/PLC. Use limit blocks, range checks, and rate-of-change limits on incoming setpoints, and never blindly trust any controller.

## Trademark and Affiliation Notice

This project is independent software and is not affiliated with, endorsed by, or sponsored by any DCS/PLC vendor.

Any third-party product or platform names are used only for interoperability/context. All third-party trademarks are the property of their respective owners.

## License

Apache-2.0. See [LICENSE](LICENSE).

Copyright (c) 2026 THR.
