# AuTHRity System Overview (code-aligned)

This document reflects the current implementation across `model_studio`, `apc_engine`, `controller_host`, `hmi`, `opcua_server`, and `virtual_plant`.

---

## Architecture Overview

```
┌─────────────────┐      OPC UA       ┌──────────────────┐
│     DCS/PLC     │◄────────────────► │  OPC UA Server   │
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
│  • Auth/RBAC + Admin APIs              │      │       QuestDB         │
└────────────────────────────────────────┘      │  • Process Historian  │
         ▲                                      │  • Trends             │
         │ WebSocket/HTTP                       │  • Step response      │
         ▼                                      └───────────────────────┘
┌────────────────────────────────────────┐
│       HMI Frontend (React/TS)          │
│  • Login + RBAC UI                     │
│  • Online monitoring / tuning / deploy │
│  • Real-time visualization             │
└────────────────────────────────────────┘
```

---

## Service Responsibilities

## `model_studio` (Offline APC Modeling Workbench)
- Native Rust (`eframe` / `egui` / `egui_plot`) desktop workbench for the full offline modeling, tuning, and commissioning lifecycle.
- Imports step-test `.clc`, CSV/TXT, or QuestDB historian data with immutable raw samples and non-destructive interpolation/slice replay + calculated vectors.
- Runs Multi-TTSS Block-Hankel SVD Subspace and Regularized FIR identification over Dependents & Independents (including integrating/ramp CVs and nonlinear PWL/Log transforms) with optional exact steady-state gain Clarabel QP constraints.
- Assembles Master Models across multi-controller `.amsp` workspaces with a Curve Workbench, right-click Case-to-Master Curve Copy/Paste, Convoluted Cases (cascade convolution & linear synthesis), Controller-vs-Controller overlay & diff, **Visual RGA Gain Matrix & Conditioning Workbench**, **LP Cost Calculator**, **Stage-1 Steady-State Simulator** (with exact dual shadow prices), interactive **Dynamic Simulator** (with Pop-Out Trend Wall) backed by `authrity_apc_engine::dmc::DmcController`, and zero-raw-copy Undo/Redo.
- Includes a global top-bar **Online** workspace (usable before opening any `.amsp` project) with **Saved Host Profiles**, live controller & snapshot inspection, engine log tail viewer, `Open as Project`, `Import Sibling`, and `Diff vs. Active`.
- Exports/deploys pure `step_response` `UnifiedModel` `.json` or SHA-256 `.zip` Release Bundles directly to `controller_host` (plus DCS IO `.csv`); `controller_host` owns OPC UA node generation and non-destructive merge into `opcua_server`.
- Detailed index: [model_studio/ARCHITECTURE_INDEX.md](model_studio/ARCHITECTURE_INDEX.md).

## `controller_host` (Single-Gateway Supervisor)
- Hosts controller lifecycle & deployment API (`/api/controllers`, `/start`, `/stop`, `/autostart`, `/logs/tail`, `/config`, `/models/...`, `/api/deploy`, `/api/opc-client/defaults`).
- Accepts `model.json` or SHA-256 `.zip` Release Bundles, validates pure `step_response`, stores versioned model snapshots by controller folder, and automatically generates + non-destructively merges pure-RCAS OPC UA nodes into `opcua_server` (`--opc-api-url` / `OPC_API_URL`).
- Persists desired controller state (`config/runtime_state.json`) for safe boot auto-resume (`--boot-mode 0|1` — strictly `OFF` or `OPEN LOOP`, never blindly Closed Loop), supervises crashed workers with bounded exponential backoff & crash-loop protection, and gracefully stops running workers bumplessly (`--stop-file` + signal) on host shutdown.
- Spawns `apc_engine` as a child process with runtime CLI args (`--model`, `--opc`, `--pki`, `--boot-mode`, `--stop-file`).
- Enforces API-key middleware (`x-api-key` / `HOST_API_KEY`) on control routes and exposes `/api/health`.

## `apc_engine` (Controller Runtime)
- Loads pure `step_response` `UnifiedModel` JSON (`physics.step_coefficients` + `physics.dv_coefficients`).
- Runs periodic **Two-Stage Ranked LP/QP + Dynamic QP DMC** (`clarabel`) with:
  - Sequential lexicographic Stage-1 steady-state LP/QP (split High/Low CV ranks, SS ECE, MV `MinCost` / `MinMove` / `Target`, integrating zero-slope balance, `max_ss_move`).
  - Sparse Stage-2 Dynamic QP (`Dyn ECE` sole owner of dynamic CV weighting, non-uniform increasing-spacing `move_blocking`, `Robustness` dial, asymmetric `MaxUp`/`MaxDn`, directional anti-windup, `P_start` deadtime/inverse-response skip, `min_move` deadband).
  - Per-CV Kalman disturbance observers (`OutputStep`, `InputDisturbance`, `OutputRamp`) + deadtime-compensated analyzer bias + intermittent analyzer hold + nonlinear PWL/Log transforms.
- Pure native DCS Remote Cascade (`Mode == 3`, zero `ModeTarget`) with split unidirectional MV setpoints: `SP` (`DCS -> APC`, live setpoint) and `SP_Target` (`APC -> DCS`, APC target — echoes `SP` whenever not in RCAS/Engage for bumpless transfer).
- CV Setpoint vs. Zone is owned purely by `[LowLimit, HighLimit]` (`Low == High` = Setpoint, `Low < High` = Zone; no `<CV>:Target`).
- Enforces `WatchdogConfig` (`heartbeat_sec`, `max_missed_cycles`, `max_consecutive_solver_failures`, `min_good_cvs`, `min_good_mvs`) and publishes rich OPC UA diagnostics (`WhyOff`, `LastRunTime`, `ControllerStatus`, `Feasible`, `ActiveConstraints`, per-MV `WhyOff`, per-CV `Status`).
- Reads live tuning/limits (`Robustness`, MV `Weight`, CV/MV/DV limits) from OPC UA each scan (JSON is baseline; OPC UA is live truth) and supports runtime `SaveConfiguration` snapshots.

## `hmi` backend (Rust/Axum)
- Serves frontend assets and API routes.
- Bridges OPC UA updates to browser via WebSocket broadcast.
- Accepts browser write commands and forwards to OPC worker command channel.
- Proxies deployment and controller lifecycle calls.
- Hosts auth/session/RBAC + admin user/audit APIs.
- Runs historian task for QuestDB logging and trend/step-response data endpoints.

## `hmi` frontend (React)
- Login/session bootstrap (`/api/auth/me`) and role-gated experience.
- Real-time process views over `/ws`.
- Trend tooling and deployment integration through backend APIs.
- Settings view for infrastructure, user management, and audit events.

## `opcua_server`
- Hosts/serves node maps and OPC UA process namespace.
- Automatically ensures auto-generated self-signed X.509 server certificates (`create_sample_keypair: true`) include `tcp_config.host` and all `discovery_urls` hosts/IPs in their Subject Alternative Name (SAN), regenerating cleanly if the configured LAN IP changes.
- Supports non-destructive YAML node merge hot-reload (`POST /api/nodes`) used automatically by `controller_host` during deployment (creating missing nodes and resizing arrays while preserving live operator limits, values, and operating mode).

## `virtual_plant`
- Pure-RCAS virtual plant suite (`VP_PassBalancing`, nonlinear 31-stage `VP_Splitter`, Prett & Morari 1987 `VP_HeavyOilFractionator`, and optional local `[generic_plant]` step-response runner) enforcing `Mode == 3` / `SP` / `SP_Target` and heartbeat watchdog shedding, plus built-in `--generate-steptest` CSV and `--extract-model` JSON/YAML CLI modes. See [virtual_plant/ROADMAP.md](virtual_plant/ROADMAP.md).

---

## HMI API Surface (Current)

### Authentication / Session
- `POST /api/auth/login`
- `POST /api/auth/logout`
- `GET /api/auth/me`
- `POST /api/auth/change-password`

### Admin / RBAC
- `GET /api/admin/audit`
- `GET|POST /api/admin/users`
- `POST /api/admin/users/:id/role`
- `POST /api/admin/users/:id/disable`
- `POST /api/admin/users/:id/password`

### Runtime / Integration
- `GET /ws`
- `GET /api/models`
- `GET /api/model?file=...`
- `GET /api/controller/model`
- `GET /api/controller/:controller_id/models/:model_filename`
- `GET /api/trends`
- `POST /api/deploy`
- `GET|POST /api/infrastructure`
- `POST /api/infrastructure/controller-host-clients`
- `POST /api/infrastructure/opc-reconnect`
- `GET /api/prox/controllers`
- `POST /api/prox/controllers/:id/start`
- `POST /api/prox/controllers/:id/stop`
- `POST /api/prox/controllers/:id/autostart`
- `GET /api/prox/controllers/:id/logs/tail`

---

## Auth & RBAC Model (Current)

### Roles
- Viewer
- Operator
- Engineer
- Admin

### Permission Map
- `read:view`
- `runtime:write_basic`
- `runtime:write_limits_operational`
- `runtime:write_limits_safety`
- `model:deploy`
- `controller:lifecycle`
- `infra:write`
- `user:manage`
- `audit:read`

### Enforcement
- Backend is the security boundary.
- HTTP routes enforce role/permission checks server-side.
- WebSocket requires authenticated session; WRITE is checked per-message.
- CSRF is required for state-changing HTTP endpoints.
- Session invalidation uses `auth_version` (role/disable/password/reset effects).

### Current runtime-write policy
- Viewer: read-only.
- Operator: basic writes + operational limits (`LOW/HIGH`).
- Engineer/Admin: includes safety limit writes (`LOWLOW/HIGHHIGH`) and advanced operations.

---

## Data Flow (Operational)

## 1) Deployment flow (Single-Gateway)
1. `model_studio` or the Web HMI sends a single pure `step_response` `model.json` or SHA-256 `.zip` Release Bundle (`POST /api/deploy`) to `controller_host`.
2. `controller_host` validates the model (and `.zip` SHA-256 manifest if bundled), stores the versioned JSON under `models/<controller_id>/`, generates the pure-RCAS OPC UA YAML node map, and pushes it to `opcua_server`'s non-destructive merge endpoint (`OPC_API_URL/api/nodes`).
3. Operator/Engineer starts the controller (and optionally configures **Auto-Start on Boot** + safe **Boot Mode** `0 = OFF` / `1 = OPEN LOOP`) via Supervisor / HMI proxy (`/api/prox/controllers/:id/start` & `/autostart`).
4. Supervisor persists desired state to `config/runtime_state.json`, spawns `apc_engine` with selected model + OPC/PKI/`--boot-mode`/`--stop-file` args, and supervises crashes with bounded exponential backoff.

## 2) Control cycle flow
1. Engine reads CV PVs/Limits, MV PV/SP/OP/Mode/Limits/Weights, DV PVs, `OperatingMode`, and `Robustness` from OPC UA (tracking consecutive read failures against `max_missed_cycles`).
2. Validates measurements against instrument `validity_low`/`validity_high` bounds and evaluates directional anti-windup (`OP >= 99.5%` / `<= 0.5%` and `mv_pv_tol`).
3. If `OperatingMode > 0` (`1 = Monitor`, `2 = Engage`), runs Two-Stage DMC (`commit = false` in Monitor, `commit = true` in Engage).
4. Writes `<MV>:SP_Target = SP + Δu` for MVs in RCAS (`Mode == 3`) when engaged and within `[LL, HH]`; echoes `<MV>:SP_Target = SP` for non-RCAS/Idle/Monitor/shed MVs for bumpless transfer.
5. Publishes predictions, steady-state targets, future plans, `WhyOff`, `CV:Status`, `ActiveConstraints`, `LastRunTime`, and periodic `Heartbeat` (every `heartbeat_sec`).

## 3) HMI real-time flow
1. OPC worker reads/subscribes nodes.
2. Worker publishes `OpcUpdate` to broadcast channel.
3. WS clients receive updates and refresh UI.
4. UI write actions send WS `WRITE` messages.
5. Backend checks permission and forwards approved writes to OPC worker command channel.

## 4) Historian flow
1. HMI historian consumes OPC updates from broadcast stream.
2. Writes process history to QuestDB.
3. Trend/step-response endpoints query historian data for frontend tools and `model_studio`.

---

## Model Sources and Loading

## HMI model/node source
- `GET /api/models`: uses configured remote OPC server (`config/hosts.json`) as model source.
- `GET /api/model?file=...`: fetches node map from remote OPC server (`/api/nodes/{model}`).
- No local fallback model source is used in this flow.

## Physics/model retrieval
- HMI can fetch active controller model and specific model file content via supervisor-proxy routes.

## Engine model handling
- Loads pure `step_response` `UnifiedModel` JSON only (`step_coefficients` + `dv_coefficients`).
- Runtime `SaveConfiguration` path persists current tuned limits/weights to a versioned snapshot.

---

## HMI Frontend State Notes

- OPC tag values and pending writes are managed with Zustand store.
- Pending write entries are cleared on observed node update acknowledgment.
- Write UX includes role-based denial messaging in modal paths.
- Login/account UX includes self-service password change and logout menu.

---

## Security and Operations Notes

- Current HMI runtime is HTTP for local/dev; production should use HTTPS/WSS at edge/reverse proxy.
- Auth cookies are configured secure/samesite in session layer.
- First-run seed behavior creates default admin user only when user store is empty.
- Forced password change is enforced for seeded/reset credentials.

---

## File Anchors

- Model Studio entry & shell: `model_studio/src/main.rs` (index: `model_studio/ARCHITECTURE_INDEX.md`)
- HMI app/bootstrap/routes: `hmi/src/main.rs`
- HMI auth/RBAC: `hmi/src/auth.rs`
- HMI route handlers + WS authorization: `hmi/src/web_routes.rs`
- HMI OPC worker: `hmi/src/opc_worker.rs`
- HMI shared state: `hmi/src/state.rs`
- Supervisor: `controller_host/src/main.rs`
- APC engine loop & DMC solver: `apc_engine/src/main.rs`, `apc_engine/src/dmc.rs`, `apc_engine/src/steady_state.rs`

---

## Related Docs

- `AGENTS.md`
- `README.md`
- `model_studio/README.md`
- `model_studio/ARCHITECTURE_INDEX.md`
- `apc_engine/APC_ENGINE_OVERVIEW.md`
- `apc_engine/DCS_ADAPTER_GUIDE.md`
- `roadmap/ROADMAP.md`
- `roadmap/modelstudioroadmap.md`
- `virtual_plant/MIGRATION_NOTES.md`
- `CONFIGURATION_GUIDE.md`
- `hmi/QUESTDB_SETUP.md`
