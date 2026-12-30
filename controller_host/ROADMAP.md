# AuTHRity Controller Host & APC Engine Runtime Roadmap

Focused roadmap for operational reliability, OS service auto-start, worker supervision, and runtime control extensions across `controller_host/` and `apc_engine/`.

**Primary Production Target**: **Windows Server 2025** (and Windows Server 2022+ standard refinery/industrial OT servers managed via `services.msc`), with **Linux (`systemd`)** kept cleanly supported for homelab/Proxmox and Linux deployments.

---

## Completed Baseline (AuTHRity 2.0)

### `apc_engine` (Controller Runtime)
- [x] Pure `step_response` Two-Stage Ranked LP/QP + Sparse Dynamic QP DMC controller (`clarabel`) with split High/Low CV ranks, `SS ECE` / `Dyn ECE`, pure `[Low, High]` CV Setpoint/Zone bounds, MV `MinCost` / `MinMove` / `Target`, integrating/ramp CVs, DV feedforward, non-uniform increasing-spacing `move_blocking`, online `Robustness`, asymmetric `MaxUp`/`MaxDn`, directional anti-windup, `P_start` deadtime/inverse-response skip, 2-state DARE Kalman disturbance observers (`OutputStep` / `InputDisturbance` / `OutputRamp`), deadtime-compensated analyzer bias, intermittent analyzer hold, and PWL/Log nonlinear transforms.
- [x] Pure Native DCS Remote Cascade (`Mode == 3`, zero `ModeTarget`) with split unidirectional `SP` (`DCS -> APC`) and `SP_Target` (`APC -> DCS`, bumpless echo whenever not in RCAS/Engage).
- [x] Live OPC UA tuning/limits read every scan, `WatchdogConfig` enforcement (`heartbeat_sec`, `max_missed_cycles`, `max_consecutive_solver_failures`, `min_good_cvs/mvs`), OPC UA diagnostic publishing (`ControllerStatus`, `WhyOff`, `LastRunTime`, `Feasible`, `ActiveConstraints`, per-MV `WhyOff`, per-CV `Status`), and runtime `SaveConfiguration` snapshot persistence.

### `controller_host` (Single-Gateway Supervisor)
- [x] Single-gateway `POST /api/deploy` accepting `model.json` or SHA-256 `.zip` Release Bundles, validating pure `step_response`, saving versioned snapshots, generating pure-RCAS OPC UA YAML, and non-destructively merging nodes into `opcua_server` (`--opc-api-url`).
- [x] Worker process lifecycle API (`/api/controllers`, `/start`, `/stop`, `/config`, `/models/...`, `/logs/tail`, `/api/opc-client/defaults`, `/api/health`) with API-key protection.

---

## Phase 1: Native Windows Services, Reboot Recovery & Crash Safety *(Top Priority)*

Goal: When a Windows Server (e.g., after Windows Updates / power cycle) or Linux server reboots, `opcua_server`, `controller_host`, and configured `apc_engine` workers come back up automatically, cleanly, and **safely** — with zero orphaned processes.

### 1.1 Native Windows Services & Executable-Relative Paths
- [ ] **Executable-Relative / `--data-dir` Path Resolution**: Resolve `models/`, `config/`, `pki/`, and `logs/` relative to `--data-dir` (defaulting to the `.exe`'s parent directory instead of `cwd`, since Windows SCM starts services from `C:\Windows\System32`).
- [ ] **Native Windows Service Mode (`windows-service` crate, `#[cfg(windows)]`)**:
  - Add `--service` flag to `opcua_server.exe`, `controller_host.exe` (and optional `virtual_plant.exe`) so all services run natively under Windows Service Control Manager (`services.msc`, Automatic Delayed Start, Recovery = Restart on failure) with zero unsigned third-party wrappers (no NSSM required).
  - Ship PowerShell install/uninstall/status scripts (`deploy/windows/install-services.ps1`) configuring `sc.exe`, service dependencies, Windows Firewall rules, and service account permissions on `C:\ProgramData\AuTHRity\`.
- [x] **Companion Linux `systemd` Units (`deploy/systemd/`)**: Shipped `authrity-opcua.service`, `authrity-controller-host.service`, `authrity-hmi.service`, `authrity-virtual-plant.service`, `authrity-update` (SHA-256 verified in-place release updater), `install-linux.sh`, and `proxmox-create-lxc.sh` for Proxmox/Linux servers.

### 1.2 Windows Job Objects & Cross-Platform Graceful Bumpless Shutdown
- [ ] **Windows Job Object (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`)**: Attach every spawned `apc_engine.exe` child process to a Windows Job Object owned by `controller_host.exe` so if `controller_host.exe` ever crashes or is killed, Windows **guarantees no orphaned `apc_engine.exe` worker can remain running and writing to the DCS**.
- [ ] **Cross-Platform Graceful Stop Handshake**:
  - Intercept Windows SCM `SERVICE_CONTROL_STOP` / `SERVICE_CONTROL_SHUTDOWN` (and POSIX `SIGTERM` / `SIGINT`) in `controller_host`.
  - Signal each running `apc_engine` worker via a clean cross-platform stop trigger (instead of immediate `TerminateProcess`) so `apc_engine` performs a bumpless shed (`SP_Target = SP`, `ControllerStatus = "Off"`, `WhyOff = "Service Stopped"`) and closes its OPC UA session cleanly before a bounded timeout fallback.

### 1.3 Desired-State Persistence & Safe Boot Auto-Resume
- [ ] **Persist Desired Controller State (`runtime_state.json`)**: Record each controller's desired state (`Running` / `Stopped`), `active_model` filename, and OPC client parameters on every `/start` and `/stop`.
- [ ] **Safe Boot Auto-Resume (`auto_resume_on_boot`)**: On `controller_host` startup, automatically re-spawn every controller that was previously `Running`, **starting safely in `Mode 0 (Off)` or `Mode 1 (Monitor)`** (never blindly re-engaging live DCS control after an unplanned reboot — operator re-engages `Mode 2` once plant conditions are verified).
- [ ] **OPC UA Server Readiness Backoff**: During boot, retry OPC UA sync and worker launch cleanly with backoff if `opcua_server` is still initializing on another host.
- [ ] **Active Worker Crash Supervision**: Monitor child `apc_engine` exit status in a background supervisor loop, apply bounded exponential-backoff restarts with crash-loop protection (e.g., max 5 restarts in 10 minutes → mark `Failed` with `last_error`), and log clearly to rotating log files + Windows Event Log.

---

## Phase 2: Deployment Governance, Rollback & Hardened API

- [ ] **Model Version Rollback & Audit Metadata**: Store deployment metadata (`deployed_at`, `sha256`, `source_bundle`, `deployed_by`) alongside each versioned JSON and add `POST /api/controllers/:id/rollback` to revert cleanly to the previous known-good snapshot.
- [ ] **Production API Key & Built-In TLS Hardening**:
  - Reject the default development `secret-deploy-key` when `--production` is set (require explicit key via env var or ACL-protected keyfile).
  - Support optional built-in `rustls` HTTPS on `controller_host` (`--tls-cert` / `--tls-key`) so `hmi` and `model_studio` communicate encrypted over multi-host Windows networks without needing IIS.
- [ ] **Bumpless Online Model Reload**: Optional reload endpoint that swaps updated curves/tuning in Monitor mode without dropping the OPC UA session.
- [ ] **Log Rotation & Structured Telemetry**: Rotate per-controller `apc_engine` log files by size/count (preventing unbounded disk growth on `C:\ProgramData\AuTHRity\logs\`) and expose Prometheus-compatible `/metrics` (solve time, feasibility, active constraints, worker uptime).

---

## Phase 3: `apc_engine` Control Extensions (Parity with `model_studio`)

- [ ] **Phase-0 Interlock Engine**: Evaluate declarative MOC-auditable process permissives (`Condition | Scope | Action | On/Clear Delay | Auto/Latched Reset | WhyOff`) ahead of every DMC scan to shed affected MVs or the entire controller gracefully.
- [ ] **Online Pre/Post-Solve Calculations & User Entries**: Share a deterministic, sandboxed Rust expression evaluator crate with `model_studio` to execute ordered `Pre-Solve` / `Post-Solve` formulas (coupled/dynamic limits, derived CVs, conditional LP costs, and live `User Entries`) every scan.
- [ ] **Subcontrollers**: Partition large coupled unit matrices into independently toggleable MV/CV subcontrollers inside a single `apc_engine` worker.
