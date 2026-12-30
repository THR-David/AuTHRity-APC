# AuTHRity HMI & Historian Roadmap

Focused roadmap for the real-time WebSocket HMI (`hmi/` Rust Axum backend + React/TypeScript frontend) and QuestDB historian integration.

**Primary Production Target**: **Windows Server 2025** (and Windows Server 2022+ on air-gapped or segmented OT Active Directory networks), with **Linux (`systemd`)** kept cleanly supported for homelab/Proxmox and Linux deployments.

---

## Completed Baseline (AuTHRity 2.0)

- [x] **AuTHRity 2.0 Tag Contract & Unified Suite UI**:
  - Pure `[LowLimit, HighLimit]` CV Setpoint/Zone display (`Low == High` badge), single read-only DCS `SP` column (with `SP_Target` diagnostic tooltip), native DCS RCAS (`Mode == 3`, zero `ModeTarget`), live global `Robustness` dial, read-only `P` / `M` / `Ts` metadata, and full-horizon blocked `FuturePlan` curves.
  - Two-sub-tab live **Tuning** UI (`Limits & Economics` + Engineer-only `Advanced Dynamics`: split `RankHigh/Low`, `SS/Dyn ECE`, `BiasFilter`, `LpCost`, `MaxUp`/`MaxDn`, `MaxSsMove`, `MinMove`, `PvSpTol`) with `SaveConfiguration` persistence.
  - Model Studio-aligned **Master Model Matrix** (`ModelsTab.tsx`: Inputs as rows, CVs as columns, shared column Y-scale, inline Y-bounds & gain readouts, `RAMP` badges, and click-to-inspect curve modal).
- [x] **Single-Gateway Deployment**: Single-file `.json` / SHA-256 `.zip` Release Bundle upload via `POST /api/deploy` → `controller_host` (auto-syncs `opcua_server` nodes and reconnects HMI OPC worker + refreshes Sidebar).
- [x] **Auth, RBAC, Persistent Sessions & Security Hardening**:
  - SQLite + Argon2id password hashing, 4-tier RBAC (`Viewer` / `Operator` / `Engineer` / `Admin`) enforced on all REST routes, all WebSocket value types (including Engineer-only `SaveConfiguration`, `SP`, `SP_Target`, and Advanced Dynamics), and gated in `ManageTab` / `DeploymentPanel`.
  - Persistent SQLite-backed `tower-sessions` store (`hmi_sessions` in `config/hmi.db`) surviving HMI restarts with a 7-day sliding inactivity window (`session_inactivity_minutes = 10080`), active keepalive refresh, `session.cycle_id()`, constant-time CSRF check, `HttpOnly` + configurable `Secure` + `SameSite::Strict` cookies, WebSocket `Origin` validation, and live per-write revocation re-check.
  - Strict SQL identifier allowlist on QuestDB queries (SQL injection protection), QuestDB historian filtering out noisy/array tags (`NextRun`, `Heartbeat`, `LastRunTime`, `Prediction`, `FuturePlan`, arrays), and full `username_secrets` redaction on `GET /api/infrastructure`.
- [x] **Zustand & WebSocket Performance**: Selective subscriptions across `useWriteNode` and `PredictionGraph`, `requestAnimationFrame`-batched WebSocket tag ingestion (`updateTags`), exponential-backoff WebSocket auto-reconnect, and clean state reset on logout.
- [x] **Legacy Cleanup**: Retired dead browser model-generator components (`MatrixEditor`, `ConfigurationTab`) and unused `/api/stepresponse/*` + `/api/physics/:id` routes.

---

## Phase 1: Native HTTPS/TLS & Always-On Windows / Linux Services *(Next Priority)*

### 1.1 Built-In Native HTTPS / WSS (`rustls`) & Security Headers
- [ ] **Direct TLS Inside `hmi` (`axum-server` + `rustls`)**: Add optional `[server]` config (`bind_addr`, `tls_enabled`, `tls_cert_path`, `tls_key_path`) in `hmi/config/settings.toml` so refinery Windows Server admins can drop an internal AD CS certificate into `config/certs/` with **zero IIS/Nginx/Caddy dependency** (plus optional `--generate-self-signed-cert` for lab testing).
- [ ] **HTTP Security Headers**: Add standard response headers (`Strict-Transport-Security` when TLS enabled, `X-Content-Type-Options: nosniff`, `X-Frame-Options: DENY`, `Referrer-Policy: no-referrer`, CSP).
- [ ] **Reverse-Proxy Templates (`deploy/caddy/` & `deploy/nginx/`)**: Also provide ready-to-use templates for Linux / Proxmox setups preferring external TLS termination.

### 1.2 Native Windows Service & Linux `systemd` Auto-Start
- [ ] **Executable-Relative / `--data-dir` Path Resolution**: Resolve `config/`, `pki/`, `frontend/dist/`, and `logs/` relative to `--data-dir` (defaulting to the executable's directory instead of `cwd`, since Windows SCM launches services from `C:\Windows\System32`).
- [ ] **Native Windows Service Mode (`windows-service` crate, `#[cfg(windows)]`)**: Add `--service` flag to `authrity-hmi.exe` so it runs natively under Windows Service Control Manager (`services.msc`, Automatic Delayed Start, Recovery = Restart on failure, zero unsigned third-party wrappers) with a PowerShell installer (`deploy/windows/install-services.ps1`).
- [x] **Linux `systemd` Unit (`deploy/systemd/authrity-hmi.service`)**: Companion unit file (`Restart=on-failure`, `After=network-online.target`) plus `authrity-update`, `install-linux.sh`, and `proxmox-create-lxc.sh` for Proxmox/Linux servers.
- [x] **Persistent SQLite Session Store**: SQLite-backed `tower-sessions` store (`hmi_sessions` in `config/hmi.db`) with 7-day sliding inactivity window so active operator sessions survive Windows Updates / service restarts cleanly.
- [ ] **Daily Rotating File Logs**: Write structured service logs to `<data-dir>/logs/hmi.log` (and Windows Event Log for fatal startup errors) since Windows Services have no stdout console.

---

## Phase 2: Operator UX & AuTHRity 2.0 Feature Parity

- [ ] **Interlocks & Permissives View**: Live panel displaying active Phase-0 interlock conditions, trip timers, latched resets (with RBAC + audit logging), and `WhyOff` root-cause drill-down once Interlocks land in `apc_engine`.
- [ ] **Pre/Post-Solve User Entries Panel**: Safe operator/engineer entry grid for model-defined `User Entries` (with range validation and audit logging) once Online Calculations land in `apc_engine`.
- [ ] **Live IO Health & Bad-Quality Banner**: Surface per-tag OPC UA bad quality codes, stale heartbeat warnings, and MV `PV - SP` tracking divergence directly on the Overview and Details views.
- [ ] **Graceful Session-Expiry UX**: Detect WebSocket `401/403` close codes and show a clean "Session Expired — Sign In Again" banner instead of looping background reconnects.
- [ ] **Plant Overview Live Health Summary**: Add active constraint counts, RCAS engagement ratio (e.g., `4/5 MVs in RCAS`), and quick-filter search across multi-unit plants.

---

## Phase 3: OT Active Directory, OPC Governance & Historian Ops

- [ ] **Active Directory (`LDAPS`) & Optional OIDC Integration**: Prioritize internal OT Active Directory group mapping (`LDAPS` — works air-gapped!) onto the existing `Viewer`/`Operator`/`Engineer`/`Admin` RBAC roles, with optional OIDC SSO and local break-glass admin fallback.
- [ ] **OPC UA Security & Config Governance**: Config revision history (draft/active), validation-before-apply, last-known-good rollback, and encrypted-at-rest credential storage (Windows DPAPI / keyfile encryption replacing plaintext SQLite secret vault).
- [ ] **QuestDB Operations, Retention & Configurable Deadbands**:
  - Windows Service installation guide for QuestDB alongside `hmi`, automated retention/partition-drop guidance, historian buffer/flush health metrics in HMI Settings, and disk-space warning indicators.
  - **Configurable Per-Tag Historian Deadband**: Seed initial deadband values automatically from each CV/MV's `[Low, High]` span (e.g., `0.1%` of span) while letting engineers explicitly inspect and override per-tag / per-field deadbands in Settings/config (never opaque hidden autoscaling).
  - **Optional Built-In 24h SQLite Ring-Buffer Fallback**: Evaluate adding a lightweight local 24h SQLite history ring buffer used only when QuestDB is disabled or unreachable, so HMI Trends work out-of-the-box on minimal single-server deployments while keeping QuestDB as the primary historian.
