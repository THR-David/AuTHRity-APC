# Virtual Plant Migration Notes (AuTHRity 2.0)

Status: **Completed** for the active repository workspace.

## Summary of Completed Changes

1. **Retired Demo Plants Removed**:
   - `VP_CSTR` and `VP_Debutanizer` have been retired and removed from `virtual_plant/`, `controller_host/models/`, and `opcua_server/models/`.
2. **`VP_PassBalancing` Converted to Pure AuTHRity 2.0 `step_response`**:
   - [VP_PassBalancing.json](file:///run/media/david/Shared/RUST/authrity/controller_host/models/VP_PassBalancing/VP_PassBalancing.json) now uses explicit `7 × 6 × 30` `physics.step_coefficients` (`T1_Dev..T6_Dev` + `Sum_Bias` vs `FC1_Bias..FC6_Bias`, `sample_time = 10s`).
   - Removed the legacy fake `DisturbanceEnable` CV (which caused a 8-CV vs 7-row gain mismatch) — disturbance triggering stays cleanly on the simulator tag `PassBalancing:DisturbanceEnable`.
   - Removed all retired schema fields (`weight`, `alpha`, `ece_factor`, `limits.target`, `node_ids.target`, `node_ids.mode_target`, `terminal_weight_factor`).
   - Set `limits.low == limits.high == 0.0` (Setpoint mode) for all 7 CVs (`Sum_Bias` Rank 1, `T1_Dev..T6_Dev` Rank 10) and added split `sp_target`, `why_off`, `status`, and `system_nodes`.
3. **OPC UA Node Map Updated**:
   - [VP_PassBalancing.yaml](file:///run/media/david/Shared/RUST/authrity/opcua_server/models/VP_PassBalancing.yaml) regenerated for pure native DCS RCAS (`SP` + `SP_Target`, `WhyOff`, `Status`, `Robustness`, `ActiveConstraints`, `LastRunTime`, `Feasible`, zero `ModeTarget`, zero `CV:Target`/`Weight`/`Alpha`) plus the Pass Balancing auxiliary tags (`FlowMaster`, `PassBalancing:CokeEnable/DisturbanceEnable/Sum_Bias`, `T1..6:PV`, `FC1..6:PV/OP`, `Pass1..6:*`).
4. **`virtual_plant` Runtime Updated**:
   - [main.rs](file:///run/media/david/Shared/RUST/authrity/virtual_plant/src/main.rs) implements pure native DCS RCAS (`Mode == 3` adopts `<MV>:SP_Target` and publishes `<MV>:SP`; `Mode != 3` ignores `SP_Target` and holds local `SP`; `HeartbeatWatchdog` drops `Mode 3 -> 1` if `<Ctrl>:Heartbeat` freezes past `runtime.watchdog_timeout_sec`).
   - Added an optional **Generic Step-Response Plant Runner** ([generic_step.rs](file:///run/media/david/Shared/RUST/authrity/virtual_plant/src/plant/generic_step.rs)) configured via `[generic_plant] model_path` in [settings.toml](file:///run/media/david/Shared/RUST/authrity/virtual_plant/config/settings.toml) (disabled by default) so any locally exported AuTHRity 2.0 `model.json` can be tested live without committing private plant data.

## Remaining Packaging Note

- On the next portable release build, sync `portable-linux/` and `portable-windows-cross/` copies of `VP_PassBalancing.json` and `VP_PassBalancing.yaml` from `controller_host/models/VP_PassBalancing/` and `opcua_server/models/`.
