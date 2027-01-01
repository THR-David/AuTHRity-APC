// src/opc_sync.rs
//
// Single-Source-of-Truth OPC UA Node Map Generator, Non-Destructive OPC Server Sync,
// and Release Bundle (.zip) Extractor + SHA-256 Verification for `controller_host`.
//
// `controller_host` owns turning a deployed `UnifiedModel` JSON into the pure-RCAS
// OPC UA node YAML expected by `opcua_server` — eliminating manual YAML management
// from `model_studio` and preventing JSON/YAML drift.

use anyhow::{anyhow, Context, Result};
use serde_json::Value;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

/// Quote a YAML string safely.
fn yaml_quote(s: &str) -> String {
    let escaped = s
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', " ");
    format!("\"{}\"", escaped)
}

fn push_var(
    out: &mut String,
    node_id: &str,
    data_type: &str,
    initial_value: &str,
    desc: Option<&str>,
    units: Option<&str>,
) {
    out.push_str(&format!("  - nodeId: {}\n", yaml_quote(node_id)));
    out.push_str("    nodeClass: \"Variable\"\n");
    out.push_str(&format!("    dataType: \"{}\"\n", data_type));
    out.push_str(&format!("    initialValue: {}\n", initial_value));
    if let Some(d) = desc {
        if !d.is_empty() {
            out.push_str(&format!("    description: {}\n", yaml_quote(d)));
        }
    }
    if let Some(u) = units {
        if !u.is_empty() {
            out.push_str(&format!("    engineeringUnits: {}\n", yaml_quote(u)));
        }
    }
}

fn str_field<'a>(obj: &'a Value, key: &str) -> Option<&'a str> {
    obj.get(key)
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn f64_field(obj: &Value, key: &str, default: f64) -> f64 {
    obj.get(key)
        .and_then(|v| v.as_f64())
        .filter(|v| v.is_finite())
        .unwrap_or(default)
}

fn sibling_node_id(base_node_id: &str, fallback_var: &str, suffix: &str) -> String {
    if let Some((prefix, _)) = base_node_id.rsplit_once(':') {
        format!("{}:{}", prefix, suffix)
    } else if let Some((prefix, _)) = base_node_id.rsplit_once('.') {
        format!("{}.{}", prefix, suffix)
    } else {
        format!("{}:{}", fallback_var, suffix)
    }
}

/// Generate a pure-RCAS AuTHRity OPC UA node YAML directly from a `UnifiedModel` JSON.
/// Returns `(clean_controller_name, yaml_string)`.
///
/// Invariants enforced:
/// - Zero `ModeTarget` nodes (pure native DCS RCAS `Mode == 3`).
/// - Split unidirectional MV `SP` (`DCS -> APC`) and `SP_Target` (`APC -> DCS`).
/// - Zero retired CV `Target`, `Weight`, or `Alpha` nodes (`Low == High` = Setpoint).
/// - Safe initial `OperatingMode: 0` (Idle) for brand-new controllers (`opcua_server`
///   preserves live values on redeploy).
pub fn generate_opcua_yaml_from_model_json(doc: &Value) -> Result<(String, String)> {
    let raw_name = doc
        .get("metadata")
        .and_then(|m| str_field(m, "name"))
        .ok_or_else(|| anyhow!("Missing metadata.name in model JSON"))?;
    let clean_name: String = raw_name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let ctrl_name = if clean_name.is_empty() {
        "Controller".to_string()
    } else {
        clean_name
    };

    let tuning = doc.get("tuning").unwrap_or(&Value::Null);
    let p_horizon = tuning
        .get("prediction_horizon")
        .and_then(|v| v.as_u64())
        .unwrap_or(60)
        .clamp(1, 2000) as usize;
    let m_horizon = tuning
        .get("control_horizon")
        .and_then(|v| v.as_u64())
        .unwrap_or(15)
        .clamp(1, 500) as usize;
    let sample_time = f64_field(tuning, "sample_time", 60.0);
    let robustness = f64_field(tuning, "robustness", 0.0);

    let sys = doc.get("system_nodes");
    let sys_node = |key: &str, default_suffix: &str| -> String {
        sys.and_then(|s| str_field(s, key))
            .map(|s| s.to_string())
            .unwrap_or_else(|| format!("{}:{}", ctrl_name, default_suffix))
    };

    let mut out = String::with_capacity(4096);
    out.push_str("nodes:\n");
    out.push_str(&format!("  # --- SYSTEM: {} ---\n", ctrl_name));
    out.push_str(&format!(
        "  - nodeId: {}\n    nodeClass: \"Object\"\n    browseName: {}\n",
        yaml_quote(&format!("{}:ControlNodes", ctrl_name)),
        yaml_quote(&format!("{}:ControlNodes", ctrl_name)),
    ));

    push_var(
        &mut out,
        &sys_node("operating_mode", "OperatingMode"),
        "Int32",
        "0",
        Some("Controller operating mode (0=Off, 1=Open Loop, 2=Closed Loop, 3=Identify)"),
        None,
    );
    push_var(
        &mut out,
        &sys_node("heartbeat", "Heartbeat"),
        "Int32",
        "0",
        Some("Watchdog heartbeat counter"),
        None,
    );
    push_var(
        &mut out,
        &sys_node("robustness", "Robustness"),
        "Double",
        &format!("{}", robustness),
        Some("Live dynamic robustness detuning dial (0..10)"),
        None,
    );
    push_var(
        &mut out,
        &sys_node("next_run", "NextRun"),
        "Double",
        "0.0",
        Some("Countdown seconds to next scan"),
        Some("s"),
    );
    push_var(
        &mut out,
        &sys_node("execution_time_ms", "ExecutionTimeMs"),
        "Double",
        "0.0",
        Some("Last scan solve time"),
        Some("ms"),
    );
    push_var(
        &mut out,
        &sys_node("solver_status", "SolverStatus"),
        "Int32",
        "0",
        Some("Clarabel solver status code"),
        None,
    );
    push_var(
        &mut out,
        &sys_node("controller_status", "ControllerStatus"),
        "String",
        "\"IDLE\"",
        Some("Controller status summary"),
        None,
    );
    push_var(
        &mut out,
        &sys_node("why_off", "WhyOff"),
        "String",
        "\"\"",
        Some("Reason controller is off, monitoring, or shed"),
        None,
    );
    push_var(
        &mut out,
        &sys_node("last_run_time", "LastRunTime"),
        "String",
        "\"\"",
        Some("UTC timestamp of last completed scan"),
        None,
    );
    push_var(
        &mut out,
        &sys_node("feasible", "Feasible"),
        "Boolean",
        "true",
        Some("Stage-1 steady-state feasibility flag"),
        None,
    );
    push_var(
        &mut out,
        &sys_node("active_constraints", "ActiveConstraints"),
        "Int32",
        "0",
        Some("Number of active or binding CV/MV limits"),
        None,
    );
    push_var(
        &mut out,
        &sys_node("objective_function", "ObjectiveFunction"),
        "Double",
        "0.0",
        Some("Stage-1 LP/QP objective value"),
        None,
    );
    push_var(
        &mut out,
        &format!("{}:ModelSelect", ctrl_name),
        "String",
        "\"\"",
        Some("Model hot-swap filename"),
        None,
    );
    push_var(
        &mut out,
        &format!("{}:AvailableModels", ctrl_name),
        "StringArray",
        "[]",
        Some("Available model filenames"),
        None,
    );
    push_var(
        &mut out,
        &format!("{}:ConfigurationStatus", ctrl_name),
        "String",
        "\"\"",
        Some("Model load and configuration status"),
        None,
    );
    push_var(
        &mut out,
        &sys_node("prediction_horizon", "PredictionHorizon"),
        "Int32",
        &format!("{}", p_horizon),
        Some("Prediction horizon P (scans, read-only from model)"),
        None,
    );
    push_var(
        &mut out,
        &sys_node("control_horizon", "ControlHorizon"),
        "Int32",
        &format!("{}", m_horizon),
        Some("Control horizon M (move blocks across ~75% of P, read-only from model)"),
        None,
    );
    push_var(
        &mut out,
        &sys_node("sample_time", "SampleTime"),
        "Double",
        &format!("{}", sample_time),
        Some("Controller execution sample time (seconds, read-only from model)"),
        Some("s"),
    );
    push_var(
        &mut out,
        &format!("{}:SaveConfiguration", ctrl_name),
        "Boolean",
        "false",
        Some("Trigger live parameter snapshot export"),
        None,
    );
    push_var(
        &mut out,
        &sys_node("active_interlocks", "ActiveInterlocks"),
        "Int32",
        "0",
        Some("Number of currently tripped Phase-0 interlocks"),
        None,
    );
    push_var(
        &mut out,
        &sys_node("interlock_status", "InterlockStatus"),
        "String",
        "\"[]\"",
        Some("Live JSON status array of configured Phase-0 interlocks"),
        None,
    );
    push_var(
        &mut out,
        &sys_node("reset_interlocks", "ResetInterlocks"),
        "Boolean",
        "false",
        Some("Operator/Engineer command to reset latched Phase-0 interlocks"),
        None,
    );
    let identify_cfg_initial = doc
        .get("identify")
        .and_then(|v| serde_json::to_string(v).ok())
        .unwrap_or_else(|| "{}".to_string());
    push_var(
        &mut out,
        &sys_node("identify_status", "IdentifyStatus"),
        "String",
        "\"{\\\"active\\\":false}\"",
        Some("Live JSON telemetry for AuTHRity Identify constrained excitation mode"),
        None,
    );
    push_var(
        &mut out,
        &sys_node("identify_config", "IdentifyConfig"),
        "String",
        &yaml_quote(&identify_cfg_initial),
        Some("Live Engineer-only JSON configuration for AuTHRity Identify mode"),
        None,
    );
    let calc_cfg_initial = doc
        .get("calculations")
        .and_then(|v| serde_json::to_string(v).ok())
        .unwrap_or_else(|| "[]".to_string());
    push_var(
        &mut out,
        &sys_node("calc_status", "CalcStatus"),
        "String",
        "\"[]\"",
        Some("Live JSON evaluation status of Pre/Post-Solve online calculations"),
        None,
    );
    push_var(
        &mut out,
        &sys_node("calc_config", "CalcConfig"),
        "String",
        &yaml_quote(&calc_cfg_initial),
        Some("Live Engineer-only JSON configuration for Pre/Post-Solve online calculations"),
        None,
    );

    // --- USER ENTRIES (Operator / Engineer Writable Numeric Inputs) ---
    if let Some(ues) = doc.get("user_entries").and_then(|v| v.as_array()) {
        for ue in ues {
            let raw_name = str_field(ue, "name").unwrap_or("Entry");
            let clean_ue: String = raw_name
                .chars()
                .map(|c| if c.is_alphanumeric() || c == '_' || c == '-' { c } else { '_' })
                .collect();
            let op_edit = ue
                .get("operator_editable")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            let prefix = if op_edit { "UE" } else { "UE_ENG" };
            let def_val = f64_field(ue, "default_value", 0.0);
            let desc = str_field(ue, "description").unwrap_or("User Entry parameter");
            let units = str_field(ue, "units");
            push_var(
                &mut out,
                &format!("{}:{}:{}", ctrl_name, prefix, clean_ue),
                "Double",
                &format!("{}", def_val),
                Some(desc),
                units,
            );
        }
    }

    // --- CALC SCRATCH / KPI OUTPUTS ---
    if let Some(calcs) = doc.get("calculations").and_then(|v| v.as_array()) {
        let mut emitted = std::collections::BTreeSet::new();
        for c in calcs {
            let kind = str_field(c, "target_kind").unwrap_or("");
            if kind == "Scratch" {
                if let Some(tag) = str_field(c, "target_tag") {
                    if emitted.insert(tag.to_string()) {
                        let desc = str_field(c, "description")
                            .or_else(|| str_field(c, "name"))
                            .unwrap_or("Online calculation output");
                        push_var(
                            &mut out,
                            &format!("{}:Calc:{}", ctrl_name, tag),
                            "Double",
                            "0.0",
                            Some(desc),
                            None,
                        );
                    }
                }
            }
        }
    }

    let zeros_p = format!("[{}]", vec!["0.0"; p_horizon].join(", "));

    let vars = doc
        .get("variables")
        .ok_or_else(|| anyhow!("Missing variables section in model JSON"))?;

    // --- CVs ---
    if let Some(cvs) = vars.get("cvs").and_then(|v| v.as_array()) {
        for cv in cvs {
            let name = str_field(cv, "name").unwrap_or("CV");
            let desc = str_field(cv, "description");
            let units = str_field(cv, "units");
            let limits = cv.get("limits").unwrap_or(&Value::Null);
            let nodes = cv.get("node_ids").unwrap_or(&Value::Null);
            let lim_nodes = nodes.get("limits").unwrap_or(&Value::Null);

            let pv_id = str_field(nodes, "pv")
                .map(str::to_string)
                .unwrap_or_else(|| format!("{}:PV", name));
            let pred_id = str_field(nodes, "prediction")
                .map(str::to_string)
                .unwrap_or_else(|| sibling_node_id(&pv_id, name, "Prediction"));
            let status_id = str_field(nodes, "status")
                .map(str::to_string)
                .unwrap_or_else(|| sibling_node_id(&pv_id, name, "Status"));
            let lo_id = str_field(lim_nodes, "low")
                .map(str::to_string)
                .unwrap_or_else(|| sibling_node_id(&pv_id, name, "LowLimit"));
            let hi_id = str_field(lim_nodes, "high")
                .map(str::to_string)
                .unwrap_or_else(|| sibling_node_id(&pv_id, name, "HighLimit"));
            let ll_id = str_field(lim_nodes, "ll")
                .map(str::to_string)
                .unwrap_or_else(|| sibling_node_id(&pv_id, name, "LowLowLimit"));
            let hh_id = str_field(lim_nodes, "hh")
                .map(str::to_string)
                .unwrap_or_else(|| sibling_node_id(&pv_id, name, "HighHighLimit"));

            let lo = f64_field(limits, "low", 0.0);
            let hi = f64_field(limits, "high", 100.0);
            let ll = f64_field(limits, "low_low", lo);
            let hh = f64_field(limits, "high_high", hi);
            let mid = 0.5 * (lo + hi);
            let rank_hi = cv.get("rank").and_then(|v| v.as_u64()).unwrap_or(1).clamp(1, 9999);
            let rank_lo = cv.get("rank_low").and_then(|v| v.as_u64()).unwrap_or(rank_hi).clamp(1, 9999);
            let ece_hi = f64_field(cv, "ece_high", 1.0);
            let ece_lo = f64_field(cv, "ece_low", 1.0);
            let dyn_ece_hi = f64_field(cv, "dyn_ece_high", ece_hi);
            let dyn_ece_lo = f64_field(cv, "dyn_ece_low", ece_lo);
            let bias_filter = f64_field(cv, "bias_filter", 1.0);

            out.push_str(&format!("\n  # CV: {}\n", name));
            out.push_str(&format!(
                "  - nodeId: {}\n    nodeClass: \"Object\"\n",
                yaml_quote(name)
            ));
            if let Some(d) = desc {
                out.push_str(&format!("    description: {}\n", yaml_quote(d)));
            }
            push_var(&mut out, &pv_id, "Double", &format!("{}", mid), desc, units);
            push_var(&mut out, &lo_id, "Double", &format!("{}", lo), None, units);
            push_var(&mut out, &hi_id, "Double", &format!("{}", hi), None, units);
            push_var(&mut out, &ll_id, "Double", &format!("{}", ll), None, units);
            push_var(&mut out, &hh_id, "Double", &format!("{}", hh), None, units);
            push_var(&mut out, &sibling_node_id(&pv_id, name, "RankHigh"), "Int32", &format!("{}", rank_hi), Some("CV high-limit priority rank (1=highest, 9999=off)"), None);
            push_var(&mut out, &sibling_node_id(&pv_id, name, "RankLow"), "Int32", &format!("{}", rank_lo), Some("CV low-limit priority rank (1=highest, 9999=off)"), None);
            push_var(&mut out, &sibling_node_id(&pv_id, name, "EceHigh"), "Double", &format!("{}", ece_hi), Some("Steady-State Equal Concern Error High"), units);
            push_var(&mut out, &sibling_node_id(&pv_id, name, "EceLow"), "Double", &format!("{}", ece_lo), Some("Steady-State Equal Concern Error Low"), units);
            push_var(&mut out, &sibling_node_id(&pv_id, name, "DynEceHigh"), "Double", &format!("{}", dyn_ece_hi), Some("Dynamic Equal Concern Error High"), units);
            push_var(&mut out, &sibling_node_id(&pv_id, name, "DynEceLow"), "Double", &format!("{}", dyn_ece_lo), Some("Dynamic Equal Concern Error Low"), units);
            push_var(&mut out, &sibling_node_id(&pv_id, name, "BiasFilter"), "Double", &format!("{}", bias_filter), Some("Observer bias filter Kf (0.01..1.0)"), None);
            push_var(&mut out, &sibling_node_id(&pv_id, name, "Bias"), "Double", "0.0", None, units);
            push_var(&mut out, &sibling_node_id(&pv_id, name, "SteadyState"), "Double", &format!("{}", mid), None, units);
            push_var(&mut out, &status_id, "String", "\"Normal\"", None, None);
            push_var(&mut out, &pred_id, "DoubleArray", &zeros_p, None, units);
        }
    }

    // --- MVs (Pure Native RCAS: split unidirectional SP + SP_Target, zero ModeTarget) ---
    if let Some(mvs) = vars.get("mvs").and_then(|v| v.as_array()) {
        for mv in mvs {
            let name = str_field(mv, "name").unwrap_or("MV");
            let desc = str_field(mv, "description");
            let units = str_field(mv, "units");
            let weight_r = f64_field(mv, "weight_r", 1.0);
            let limits = mv.get("limits").unwrap_or(&Value::Null);
            let nodes = mv.get("node_ids").unwrap_or(&Value::Null);
            let lim_nodes = nodes.get("limits").unwrap_or(&Value::Null);

            let pv_id = str_field(nodes, "pv")
                .map(str::to_string)
                .unwrap_or_else(|| format!("{}:PV", name));
            let sp_id = str_field(nodes, "sp")
                .map(str::to_string)
                .unwrap_or_else(|| sibling_node_id(&pv_id, name, "SP"));
            let sp_target_id = str_field(nodes, "sp_target")
                .map(str::to_string)
                .unwrap_or_else(|| sibling_node_id(&sp_id, name, "SP_Target"));
            let op_id = str_field(nodes, "op")
                .map(str::to_string)
                .unwrap_or_else(|| sibling_node_id(&pv_id, name, "OP"));
            let mode_id = str_field(nodes, "mode")
                .map(str::to_string)
                .unwrap_or_else(|| sibling_node_id(&pv_id, name, "Mode"));
            let why_off_id = str_field(nodes, "why_off")
                .map(str::to_string)
                .unwrap_or_else(|| sibling_node_id(&pv_id, name, "WhyOff"));
            let plan_id = str_field(nodes, "future_plan")
                .map(str::to_string)
                .unwrap_or_else(|| sibling_node_id(&pv_id, name, "FuturePlan"));
            let lo_id = str_field(lim_nodes, "low")
                .map(str::to_string)
                .unwrap_or_else(|| sibling_node_id(&pv_id, name, "LowLimit"));
            let hi_id = str_field(lim_nodes, "high")
                .map(str::to_string)
                .unwrap_or_else(|| sibling_node_id(&pv_id, name, "HighLimit"));
            let ll_id = str_field(lim_nodes, "ll")
                .map(str::to_string)
                .unwrap_or_else(|| sibling_node_id(&pv_id, name, "LowLowLimit"));
            let hh_id = str_field(lim_nodes, "hh")
                .map(str::to_string)
                .unwrap_or_else(|| sibling_node_id(&pv_id, name, "HighHighLimit"));

            let lo = f64_field(limits, "low", 0.0);
            let hi = f64_field(limits, "high", 100.0);
            let ll = f64_field(limits, "low_low", lo);
            let hh = f64_field(limits, "high_high", hi);
            let mid = 0.5 * (lo + hi);
            let lp_cost = f64_field(mv, "lp_cost", 0.0);
            let max_up = f64_field(mv, "max_move", 1.0).abs();
            let max_dn = mv
                .get("max_move_down")
                .and_then(|v| v.as_f64())
                .filter(|v| v.is_finite() && *v > 0.0)
                .unwrap_or(max_up);
            let max_ss_move = f64_field(mv, "max_ss_move", 0.0).max(0.0);
            let min_move = f64_field(mv, "min_move", 0.0).max(0.0);
            let pv_sp_tol = f64_field(mv, "mv_pv_tol", 0.0).max(0.0);
            let tgt_id = str_field(nodes, "target")
                .map(str::to_string)
                .unwrap_or_else(|| sibling_node_id(&pv_id, name, "Target"));
            let tgt_val = f64_field(mv, "target", mid);

            out.push_str(&format!("\n  # MV: {}\n", name));
            out.push_str(&format!(
                "  - nodeId: {}\n    nodeClass: \"Object\"\n",
                yaml_quote(name)
            ));
            if let Some(d) = desc {
                out.push_str(&format!("    description: {}\n", yaml_quote(d)));
            }
            push_var(&mut out, &pv_id, "Double", &format!("{}", mid), desc, units);
            push_var(&mut out, &sp_id, "Double", &format!("{}", mid), Some("DCS live SP (DCS -> APC)"), units);
            push_var(&mut out, &sp_target_id, "Double", &format!("{}", mid), Some("APC target SP (APC -> DCS)"), units);
            push_var(&mut out, &op_id, "Double", "50.0", None, Some("%"));
            push_var(&mut out, &mode_id, "Int32", "1", Some("Native DCS loop mode (3=RCAS)"), None);
            let enabled_id = str_field(nodes, "enabled")
                .map(str::to_string)
                .unwrap_or_else(|| sibling_node_id(&pv_id, name, "Enabled"));
            push_var(&mut out, &enabled_id, "Boolean", "true", Some("APC-side MV commissioning enable/disable toggle"), None);
            push_var(&mut out, &why_off_id, "String", "\"\"", None, None);
            push_var(&mut out, &sibling_node_id(&pv_id, name, "Weight"), "Double", &format!("{}", weight_r), Some("Move suppression weight R"), None);
            push_var(&mut out, &sibling_node_id(&pv_id, name, "LpCost"), "Double", &format!("{}", lp_cost), Some("Steady-state linear LP cost"), None);
            push_var(&mut out, &sibling_node_id(&pv_id, name, "MaxUp"), "Double", &format!("{}", max_up), Some("Max upward move per scan"), units);
            push_var(&mut out, &sibling_node_id(&pv_id, name, "MaxDn"), "Double", &format!("{}", max_dn), Some("Max downward move per scan"), units);
            push_var(&mut out, &sibling_node_id(&pv_id, name, "MaxSsMove"), "Double", &format!("{}", max_ss_move), Some("Steady-state max travel limit (0=off)"), units);
            push_var(&mut out, &sibling_node_id(&pv_id, name, "MinMove"), "Double", &format!("{}", min_move), Some("Minimum move deadband (0=off)"), units);
            push_var(&mut out, &sibling_node_id(&pv_id, name, "PvSpTol"), "Double", &format!("{}", pv_sp_tol), Some("PV-SP anti-windup tracking guard (0=off)"), units);
            push_var(&mut out, &lo_id, "Double", &format!("{}", lo), None, units);
            push_var(&mut out, &hi_id, "Double", &format!("{}", hi), None, units);
            push_var(&mut out, &ll_id, "Double", &format!("{}", ll), None, units);
            push_var(&mut out, &hh_id, "Double", &format!("{}", hh), None, units);
            push_var(&mut out, &tgt_id, "Double", &format!("{}", tgt_val), Some("MV Ideal Resting Value"), units);
            push_var(&mut out, &sibling_node_id(&pv_id, name, "SteadyState"), "Double", &format!("{}", mid), None, units);
            push_var(&mut out, &sibling_node_id(&pv_id, name, "LastMove"), "Double", "0.0", None, units);
            push_var(&mut out, &plan_id, "DoubleArray", &zeros_p, None, units);
        }
    }

    // --- DVs ---
    if let Some(dvs) = vars.get("dvs").and_then(|v| v.as_array()) {
        for dv in dvs {
            let name = str_field(dv, "name").unwrap_or("DV");
            let desc = str_field(dv, "description");
            let units = str_field(dv, "units");
            let limits = dv.get("limits").unwrap_or(&Value::Null);
            let nodes = dv.get("node_ids").unwrap_or(&Value::Null);
            let lim_nodes = nodes.get("limits").unwrap_or(&Value::Null);

            let pv_id = str_field(nodes, "pv")
                .map(str::to_string)
                .unwrap_or_else(|| format!("{}:PV", name));
            let lo_id = str_field(lim_nodes, "low")
                .map(str::to_string)
                .unwrap_or_else(|| sibling_node_id(&pv_id, name, "LowLimit"));
            let hi_id = str_field(lim_nodes, "high")
                .map(str::to_string)
                .unwrap_or_else(|| sibling_node_id(&pv_id, name, "HighLimit"));

            let lo = f64_field(limits, "low", 0.0);
            let hi = f64_field(limits, "high", 100.0);
            let mid = 0.5 * (lo + hi);

            out.push_str(&format!("\n  # DV: {}\n", name));
            out.push_str(&format!(
                "  - nodeId: {}\n    nodeClass: \"Object\"\n",
                yaml_quote(name)
            ));
            if let Some(d) = desc {
                out.push_str(&format!("    description: {}\n", yaml_quote(d)));
            }
            push_var(&mut out, &pv_id, "Double", &format!("{}", mid), desc, units);
            push_var(&mut out, &lo_id, "Double", &format!("{}", lo), None, units);
            push_var(&mut out, &hi_id, "Double", &format!("{}", hi), None, units);
        }
    }

    // --- External Read-Only Permissive Tags (for Phase-0 Interlocks) ---
    if let Some(perms) = doc.get("permissive_tags").and_then(|v| v.as_array()) {
        if !perms.is_empty() {
            out.push_str("\n  # --- EXTERNAL PERMISSIVE TAGS ---\n");
            for p in perms {
                let name = str_field(p, "name").unwrap_or("Permissive");
                let desc = str_field(p, "description");
                let node_id = str_field(p, "node_id")
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("{}:PV", name));
                let init_val = f64_field(p, "initial_value", 1.0);
                push_var(&mut out, &node_id, "Double", &format!("{}", init_val), desc, None);
            }
        }
    }

    Ok((ctrl_name, out))
}

/// Push generated node YAML to `opcua_server`'s `POST /api/nodes` endpoint over HTTP/1.1
/// using pure `tokio::net::TcpStream` (zero extra crate dependencies).
pub async fn sync_yaml_to_opcua_server(opc_api_url: &str, yaml: &str) -> Result<String> {
    let trimmed = opc_api_url.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return Err(anyhow!("OPC API URL is empty"));
    }
    let without_scheme = trimmed
        .strip_prefix("http://")
        .or_else(|| trimmed.strip_prefix("https://"))
        .unwrap_or(trimmed);
    let (host_port, base_path) = match without_scheme.find('/') {
        Some(idx) => (&without_scheme[..idx], &without_scheme[idx..]),
        None => (without_scheme, ""),
    };
    let path = format!("{}/api/nodes", base_path.trim_end_matches('/'));
    let connect_addr = if host_port.contains(':') {
        host_port.to_string()
    } else {
        format!("{}:80", host_port)
    };

    let mut stream = tokio::time::timeout(Duration::from_secs(5), TcpStream::connect(&connect_addr))
        .await
        .context("Timed out connecting to OPC UA server API")?
        .with_context(|| format!("Failed to connect to OPC UA server API at {}", connect_addr))?;

    let body = yaml.as_bytes();
    let req = format!(
        "POST {} HTTP/1.1\r\nHost: {}\r\nContent-Type: text/yaml; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        path,
        host_port,
        body.len()
    );
    stream.write_all(req.as_bytes()).await?;
    stream.write_all(body).await?;
    stream.flush().await?;

    let mut raw_resp = Vec::new();
    tokio::time::timeout(Duration::from_secs(10), stream.read_to_end(&mut raw_resp))
        .await
        .context("Timed out reading OPC UA server API response")??;

    let resp_str = String::from_utf8_lossy(&raw_resp);
    let (head, resp_body) = resp_str.split_once("\r\n\r\n").unwrap_or((resp_str.as_ref(), ""));
    let status_line = head.lines().next().unwrap_or("");
    let code: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);

    if (200..300).contains(&code) {
        Ok(resp_body.trim().to_string())
    } else {
        Err(anyhow!(
            "OPC UA server returned HTTP {}: {}",
            code,
            resp_body.trim()
        ))
    }
}

/// Pure-Rust SHA-256 hex digest (used to verify Release Bundle `manifest.json` checksums).
pub fn sha256_hex(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
        0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
        0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
        0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
        0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
        0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
        0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
        0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
    ];
    let bit_len = (data.len() as u64) * 8;
    let mut msg = data.to_vec();
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[4 * i],
                chunk[4 * i + 1],
                chunk[4 * i + 2],
                chunk[4 * i + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh.wrapping_add(s1).wrapping_add(ch).wrapping_add(K[i]).wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }

    let mut out = String::with_capacity(64);
    for word in h {
        out.push_str(&format!("{:08x}", word));
    }
    out
}

/// Extract `model.json` (and verify SHA-256 against `manifest.json` if present) from a
/// Store-method `.zip` Release Bundle exported by `model_studio`.
pub fn extract_model_json_from_zip(bytes: &[u8]) -> Result<(String, Vec<u8>)> {
    let mut pos = 0usize;
    let mut model_entry: Option<(String, Vec<u8>)> = None;
    let mut manifest_bytes: Option<Vec<u8>> = None;

    while pos + 30 <= bytes.len() {
        let sig = u32::from_le_bytes([bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]]);
        if sig != 0x04034b50 {
            break; // Reached central directory
        }
        let method = u16::from_le_bytes([bytes[pos + 8], bytes[pos + 9]]);
        let comp_size = u32::from_le_bytes([
            bytes[pos + 18],
            bytes[pos + 19],
            bytes[pos + 20],
            bytes[pos + 21],
        ]) as usize;
        let name_len = u16::from_le_bytes([bytes[pos + 26], bytes[pos + 27]]) as usize;
        let extra_len = u16::from_le_bytes([bytes[pos + 28], bytes[pos + 29]]) as usize;
        let name_start = pos + 30;
        let data_start = name_start + name_len + extra_len;
        let data_end = data_start + comp_size;
        if data_end > bytes.len() {
            return Err(anyhow!("Truncated ZIP entry"));
        }
        let entry_name = String::from_utf8_lossy(&bytes[name_start..name_start + name_len]).to_string();
        if method != 0 {
            return Err(anyhow!(
                "ZIP entry '{}' uses compression method {} (expected uncompressed Store method 0)",
                entry_name,
                method
            ));
        }
        let payload = bytes[data_start..data_end].to_vec();
        let lower = entry_name.to_ascii_lowercase();
        if lower == "manifest.json" || lower.ends_with("/manifest.json") {
            manifest_bytes = Some(payload);
        } else if lower == "model.json"
            || lower.ends_with("/model.json")
            || (lower.ends_with(".json") && model_entry.is_none())
        {
            model_entry = Some((entry_name, payload));
        }
        pos = data_end;
    }

    let (model_name, model_data) =
        model_entry.ok_or_else(|| anyhow!("Release bundle .zip does not contain model.json"))?;

    // Verify SHA-256 against manifest.json when present
    if let Some(mb) = manifest_bytes {
        if let Ok(manifest) = serde_json::from_slice::<Value>(&mb) {
            if let Some(files) = manifest.get("files").and_then(|v| v.as_array()) {
                for f in files {
                    if f.get("name").and_then(|v| v.as_str()) == Some(model_name.as_str()) {
                        if let Some(expected) = f.get("sha256").and_then(|v| v.as_str()) {
                            let actual = sha256_hex(&model_data);
                            if !actual.eq_ignore_ascii_case(expected) {
                                return Err(anyhow!(
                                    "SHA-256 mismatch for '{}' (expected {}, got {})",
                                    model_name,
                                    expected,
                                    actual
                                ));
                            }
                        }
                    }
                }
            }
        }
    }

    Ok((model_name, model_data))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_generate_pure_rcas_yaml_from_model_json() {
        let model = json!({
            "metadata": { "name": "DC4_Unit", "model_type": "step_response" },
            "tuning": { "prediction_horizon": 10, "control_horizon": 4, "robustness": 1.5 },
            "variables": {
                "cvs": [{
                    "name": "RVP_SHIFT",
                    "description": "Naphtha RVP",
                    "units": "psi",
                    "limits": { "low_low": 0.0, "low": 0.0, "high": 10.5, "high_high": 12.0 },
                    "node_ids": {
                        "pv": "RVP_SHIFT:PV",
                        "prediction": "RVP_SHIFT:Prediction",
                        "status": "RVP_SHIFT:Status",
                        "limits": { "low": "RVP_SHIFT:LowLimit", "high": "RVP_SHIFT:HighLimit", "ll": "RVP_SHIFT:LowLowLimit", "hh": "RVP_SHIFT:HighHighLimit" }
                    }
                }],
                "mvs": [{
                    "name": "TC_REBOIL_SP",
                    "description": "Reboil Temp",
                    "units": "degC",
                    "weight_r": 1.5,
                    "limits": { "low_low": 250.0, "low": 260.0, "high": 300.0, "high_high": 310.0 },
                    "node_ids": {
                        "pv": "TC_REBOIL_SP:PV",
                        "sp": "TC_REBOIL_SP:SP",
                        "sp_target": "TC_REBOIL_SP:SP_Target",
                        "op": "TC_REBOIL_SP:OP",
                        "mode": "TC_REBOIL_SP:Mode",
                        "why_off": "TC_REBOIL_SP:WhyOff",
                        "future_plan": "TC_REBOIL_SP:FuturePlan",
                        "limits": { "low": "TC_REBOIL_SP:LowLimit", "high": "TC_REBOIL_SP:HighLimit", "ll": "TC_REBOIL_SP:LowLowLimit", "hh": "TC_REBOIL_SP:HighHighLimit" }
                    }
                }],
                "dvs": []
            }
        });

        let (name, yaml) = generate_opcua_yaml_from_model_json(&model).expect("YAML gen");
        assert_eq!(name, "DC4_Unit");
        assert!(yaml.contains("DC4_Unit:OperatingMode"));
        assert!(yaml.contains("DC4_Unit:Robustness"));
        assert!(yaml.contains("TC_REBOIL_SP:SP_Target"));
        assert!(yaml.contains("RVP_SHIFT:Status"));
        assert!(!yaml.contains("ModeTarget"), "Must NEVER emit ModeTarget");
        assert!(!yaml.contains("RVP_SHIFT:Target"), "Must NEVER emit retired CV:Target");
        assert!(!yaml.contains("RVP_SHIFT:Weight"), "Must NEVER emit retired CV:Weight");
        assert!(!yaml.contains("RVP_SHIFT:Alpha"), "Must NEVER emit retired CV:Alpha");
    }

    #[test]
    fn test_sha256_known_vector() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
