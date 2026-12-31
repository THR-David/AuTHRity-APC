# AuTHRity Configuration Guide (code-derived)

This guide lists the runtime configuration surfaces used by the codebase across single-node and multi-host deployments.

## OPC UA Server

- [opcua_server/config/serversettings.env](opcua_server/config/serversettings.env) *(seeded from `serversettings.env.sample` on first run)*
  - `application_name`, `application_uri`
  - `tcp_config.host`, `tcp_config.port` *(set `host` to the server's LAN IP and add `opc.tcp://<LAN-IP>:4855/` under `discovery_urls` for multi-host deployments; when `create_sample_keypair: true`, `authrity-opcua-server` automatically generates/regenerates its X.509 certificate with `tcp_config.host` and `discovery_urls` included in the SAN)*
  - `pki_dir`, `certificate_path`, `private_key_path`
- [opcua_server/config/config.toml](opcua_server/config/config.toml)
  - `[api] port = 9090` (Hot-Reload REST API bound to `0.0.0.0:9090`)

## Controller Host Supervisor

- CLI flags & environment variables:
  - `--port` (default `8080`)
  - `--model-dir` (default `./models`)
  - `--api-key` / `HOST_API_KEY` (default `secret-deploy-key` — must match `services.supervisor_api_key` in `hmi/config/settings.toml`)
  - `--opc-api-url` / `OPC_API_URL` (default `http://127.0.0.1:9090` — set to `http://<opcua-server-ip>:9090` on remote Controller Host nodes)
  - `--opc-defaults-path` (default `./config/opc_client.env`)
  - `--state-path` (default `./config/runtime_state.json` — persists per-controller `autostart`, `boot_mode`, and active model version)
  - `--no-auto-resume` (optional flag to skip boot auto-resume on startup)
- Runtime files:
  - `config/opc_client.env` — `OPC_URL`, `AUTH_MODE`, `SECURITY_POLICY`, `MESSAGE_MODE`, `USERNAME`, `PASSWORD` (also editable live from HMI **Settings → Infrastructure → Controller Host OPC UA Clients**)
  - `config/runtime_state.json` — atomically persisted desired state for safe boot auto-resume (`0 = OFF`, `1 = OPEN LOOP`)
  - `/etc/authrity/controller-host.env` *(Linux `systemd`)* — optional environment file (`OPC_API_URL`, `HOST_API_KEY`) preserved across `authrity-update`

## APC Engine

- CLI args (passed automatically by `controller_host`):
  - `--model <path>`
  - `--opc opc.tcp://host:port`
  - `--pki <dir>`
  - `--boot-mode <0|1>` (strictly clamped to `0 = OFF` or `1 = OPEN LOOP`)
  - `--stop-file <path>` (cross-platform graceful bumpless shutdown trigger)

## HMI Backend

- [hmi/config/settings.toml](hmi/config/settings.toml)
  - `[opcua]` `endpoint_url`, `namespace_index`
  - `[identity]` `app_name`, `app_uri`, `auto_create_keys`, `trust_server_certs`
  - `[services]` `supervisor_url`, `supervisor_api_key`, `opc_hot_reload_url`
  - `[hmi_auth]` `database_url`, `session_cookie_secure` (`false` for plain-HTTP LAN, `true` behind HTTPS), `session_inactivity_minutes`
  - `[historian]` QuestDB settings (ILP + REST)
- [hmi/config/hosts.json](hmi/config/hosts.json) *(initial seed for SQLite Infrastructure Registry; edit live via HMI **Settings → Infrastructure**)*
  - `supervisors[]`: one or more Controller Host URLs (`http://<host-ip>:8080`)
  - `opc_servers[]`: OPC UA Server hot-reload API (`http://<ip>:9090`) and endpoint (`opc.tcp://<ip>:4855`)

## Virtual Plant

- [virtual_plant/config/settings.toml](virtual_plant/config/settings.toml)
  - `[opcua]` `endpoint_url`, `security_policy`, `message_mode`, `namespace_index`
  - `[identity]` `app_name`, `app_uri`, `auto_create_keys`, `trust_server_certs`
  - `[auth]` `mode`, `username`, `password`
  - `[runtime]` `speed_multiplier`, `cycle_time_ms`, `watchdog_timeout_sec`
  - `[plants]` `pass_balancing`, `splitter`, `heavy_oil_fractionator`
  - `[generic_plant]` optional local `model_path` to simulate any `step_response` model live

## Model Studio (Desktop)

- User preferences & **Saved Controller Host Profiles** persist in:
  - Linux: `~/.config/authrity_model_studio/settings.json`
  - Windows: `%APPDATA%\authrity_model_studio\settings.json`

## Linux `systemd` & Proxmox Multi-Host Deployment

- See [deploy/systemd/proxmox-create-lxc.sh](deploy/systemd/proxmox-create-lxc.sh) and [deploy/systemd/install-linux.sh](deploy/systemd/install-linux.sh) for automated Full Stack and Controller-Host-only setups, plus [deploy/systemd/authrity-update](deploy/systemd/authrity-update) for SHA-256 verified in-place upgrades.

## Portable Windows Configuration

If you build a portable bundle with `Build_scripts/windows/copy_portable.ps1`, run `portable-windows/CONFIGURE.ps1` to update IPs/hosts in the packaged configs.
