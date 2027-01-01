mod calcs;
mod config;
mod dmc;
mod identify;
mod interlocks;
mod opc_interface;
mod modelloader;
mod steady_state;

use anyhow::{Result, anyhow, Context}; 
use clap::Parser;
use config::{UnifiedModel, AppSettings, AuthMode};
use dmc::DmcController;
use modelloader::load_stepresponse_model;
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::Duration;
use serde_json::json;

use opcua::{
    client::{ClientBuilder, IdentityToken, Session},
    crypto::SecurityPolicy,
    crypto::{X509, PrivateKey},
    types::{MessageSecurityMode, NodeId, UserTokenPolicy, UserTokenType},
};

/// APC Engine Worker
/// 
/// A dedicated process for running a single Model Predictive Control loop.
/// Controlled via CLI arguments by the 'controller_host'.
#[derive(Parser, Debug)]
#[command(author, version, about, long_about = None)]
struct Args {
    /// Path to the JSON model file (Physics)
    #[arg(short, long)]
    model: String,

    /// OPC UA Server URL
    #[arg(short, long, default_value = "opc.tcp://127.0.0.1:4855")]
    opc: String,

    /// PKI Root Directory
    #[arg(long, default_value = "pki")]
    pki: String,

    /// OPC UA auth mode: username or x509
    #[arg(long, default_value = "username")]
    auth_mode: String,
    
    /// OPC UA security policy (None or Basic256Sha256)
    #[arg(long, default_value = "Basic256Sha256")]
    security_policy: String,
    
    /// OPC UA message security mode (None, Sign, SignAndEncrypt)
    #[arg(long, default_value = "SignAndEncrypt")]
    message_mode: String,

    /// Username for OPC UA username/password auth
    #[arg(long)]
    username: Option<String>,

    /// Password for OPC UA username/password auth
    #[arg(long)]
    password: Option<String>,

    /// Optional safe initial OperatingMode on startup (0=Off, 1=Open Loop; strictly clamped to 0..=1)
    #[arg(long)]
    boot_mode: Option<i32>,

    /// Optional cross-platform graceful stop trigger file created by controller_host
    #[arg(long)]
    stop_file: Option<PathBuf>,
}

fn shutdown_requested(flag: &AtomicBool, stop_file: Option<&Path>) -> bool {
    flag.load(Ordering::SeqCst) || stop_file.is_some_and(|p| p.exists())
}

async fn wait_for_os_shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        let mut sigterm = signal(SignalKind::terminate()).ok();
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = async {
                if let Some(ref mut s) = sigterm {
                    s.recv().await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

async fn sleep_or_shutdown(
    duration: Duration,
    flag: &AtomicBool,
    notify: &tokio::sync::Notify,
    stop_file: Option<&Path>,
) -> bool {
    let deadline = tokio::time::Instant::now() + duration;
    loop {
        if shutdown_requested(flag, stop_file) {
            return true;
        }
        let now = tokio::time::Instant::now();
        if now >= deadline {
            return false;
        }
        let step = (deadline - now).min(Duration::from_millis(200));
        tokio::select! {
            _ = tokio::time::sleep(step) => {}
            _ = notify.notified() => {
                if shutdown_requested(flag, stop_file) {
                    return true;
                }
            }
        }
    }
}

async fn perform_graceful_shutdown(
    session: &Arc<Session>,
    mv_sp_nodes: &[NodeId],
    mv_sp_target_nodes: &[NodeId],
    mv_has_split_sp_target: &[bool],
    node_op_mode: &NodeId,
    node_ctrl_status: &NodeId,
    node_why_off: &NodeId,
    node_next_run: &NodeId,
    node_config_status: &NodeId,
    stop_file: Option<&Path>,
) {
    println!("🛑 Graceful shutdown requested — performing bumpless shed (SP_Target = SP, Mode = 0)...");
    if let Ok(current_mvs) = opc_interface::read_bulk(session, mv_sp_nodes).await {
        for (i, &u_cur) in current_mvs.iter().enumerate() {
            if mv_has_split_sp_target.get(i).copied().unwrap_or(false) && u_cur.is_finite() {
                let _ = opc_interface::write_single(session, &mv_sp_target_nodes[i], u_cur).await;
            }
        }
    }
    let _ = opc_interface::write_int32(session, node_op_mode, 0).await;
    let _ = opc_interface::write_string(session, node_ctrl_status, "Off").await;
    let _ = opc_interface::write_string(session, node_why_off, "Service Stopped").await;
    let _ = opc_interface::write_single(session, node_next_run, 0.0).await;
    let _ = opc_interface::write_string(session, node_config_status, "Stopped").await;

    let _ = tokio::time::timeout(Duration::from_secs(2), session.disconnect()).await;
    if let Some(p) = stop_file {
        let _ = std::fs::remove_file(p);
    }
    println!("✅ Graceful bumpless shutdown complete.");
}

fn parse_auth_mode(mode: &str) -> Result<AuthMode> {
    match mode.to_ascii_lowercase().as_str() {
        "username" => Ok(AuthMode::Username),
        "x509" => Ok(AuthMode::X509),
        _ => Err(anyhow!("Invalid --auth-mode '{}'. Use 'username' or 'x509'", mode)),
    }
}

fn parse_security_policy(policy: &str) -> Result<&'static str> {
    match policy.trim().to_ascii_lowercase().as_str() {
        "none" => Ok(SecurityPolicy::None.to_str()),
        "basic256sha256" => Ok(SecurityPolicy::Basic256Sha256.to_str()),
        other => Err(anyhow!(
            "Invalid --security-policy '{}'. Use 'None' or 'Basic256Sha256'",
            other
        )),
    }
}

fn parse_message_mode(mode: &str) -> Result<MessageSecurityMode> {
    match mode.trim().to_ascii_lowercase().as_str() {
        "none" => Ok(MessageSecurityMode::None),
        "sign" => Ok(MessageSecurityMode::Sign),
        "signandencrypt" | "sign_and_encrypt" | "sign-and-encrypt" => {
            Ok(MessageSecurityMode::SignAndEncrypt)
        }
        other => Err(anyhow!(
            "Invalid --message-mode '{}'. Use 'None', 'Sign', or 'SignAndEncrypt'",
            other
        )),
    }
}

/// Save current configuration to new JSON file by reading OPC UA values
async fn save_configuration(
    session: &Session,
    model: &UnifiedModel,
    model_dir: &str,
    ns: u16,
    _sys_node_base: &str,
) -> Result<String> {
    use chrono::Local;
    
    // Build timestamped filename
    let timestamp = Local::now().format("%Y%m%d_%H%M%S");
    let new_filename = format!("{}_saved_{}_model.json", model.metadata.name, timestamp);
    let new_path = PathBuf::from(model_dir).join(&new_filename);
    
    println!("💾 Saving configuration to: {}", new_filename);
    
    // Read current values from OPC UA
    let mut updated_model = model.clone();

    if let Ok(vals) = opc_interface::read_bulk(session, &[NodeId::new(ns, format!("{}:Robustness", _sys_node_base))]).await {
        if let Some(&rob) = vals.first() {
            if rob.is_finite() {
                updated_model.tuning.robustness = rob.clamp(0.0, 10.0);
            }
        }
    }
    if let Ok(raw_id) = opc_interface::read_string(session, &NodeId::new(ns, format!("{}:IdentifyConfig", _sys_node_base))).await {
        if let Ok(parsed) = serde_json::from_str::<config::IdentifyConfig>(&raw_id) {
            updated_model.identify = parsed;
        }
    }
    if let Ok(raw_calcs) = opc_interface::read_string(session, &NodeId::new(ns, format!("{}:CalcConfig", _sys_node_base))).await {
        if let Ok(parsed) = serde_json::from_str::<Vec<config::CalcRule>>(&raw_calcs) {
            updated_model.calculations = parsed;
        }
    }
    
    // Update CV parameters from OPC UA
    for cv in &mut updated_model.variables.cvs {
        if let Ok(vals) = opc_interface::read_bulk(session, &[NodeId::new(ns, format!("{}:LowLimit", cv.name))]).await {
            if let Some(&low) = vals.first() { cv.limits.low = low; }
        }
        if let Ok(vals) = opc_interface::read_bulk(session, &[NodeId::new(ns, format!("{}:HighLimit", cv.name))]).await {
            if let Some(&high) = vals.first() { cv.limits.high = high; }
        }
        if let Ok(vals) = opc_interface::read_bulk(session, &[NodeId::new(ns, format!("{}:LowLowLimit", cv.name))]).await {
            if let Some(&ll) = vals.first() { cv.limits.low_low = ll; }
        }
        if let Ok(vals) = opc_interface::read_bulk(session, &[NodeId::new(ns, format!("{}:HighHighLimit", cv.name))]).await {
            if let Some(&hh) = vals.first() { cv.limits.high_high = hh; }
        }
        if let Ok(vals) = opc_interface::read_bulk(session, &[NodeId::new(ns, format!("{}:RankHigh", cv.name))]).await {
            if let Some(&rk) = vals.first() { if rk.is_finite() { cv.rank = (rk.round() as i64).clamp(1, 9999) as u32; } }
        }
        if let Ok(vals) = opc_interface::read_bulk(session, &[NodeId::new(ns, format!("{}:RankLow", cv.name))]).await {
            if let Some(&rk) = vals.first() { if rk.is_finite() { cv.rank_low = Some((rk.round() as i64).clamp(1, 9999) as u32); } }
        }
        if let Ok(vals) = opc_interface::read_bulk(session, &[NodeId::new(ns, format!("{}:EceHigh", cv.name))]).await {
            if let Some(&v) = vals.first() { if v.is_finite() && v > 1e-9 { cv.ece_high = Some(v); } }
        }
        if let Ok(vals) = opc_interface::read_bulk(session, &[NodeId::new(ns, format!("{}:EceLow", cv.name))]).await {
            if let Some(&v) = vals.first() { if v.is_finite() && v > 1e-9 { cv.ece_low = Some(v); } }
        }
        if let Ok(vals) = opc_interface::read_bulk(session, &[NodeId::new(ns, format!("{}:DynEceHigh", cv.name))]).await {
            if let Some(&v) = vals.first() { if v.is_finite() && v > 1e-9 { cv.dyn_ece_high = Some(v); } }
        }
        if let Ok(vals) = opc_interface::read_bulk(session, &[NodeId::new(ns, format!("{}:DynEceLow", cv.name))]).await {
            if let Some(&v) = vals.first() { if v.is_finite() && v > 1e-9 { cv.dyn_ece_low = Some(v); } }
        }
        if let Ok(vals) = opc_interface::read_bulk(session, &[NodeId::new(ns, format!("{}:BiasFilter", cv.name))]).await {
            if let Some(&v) = vals.first() { if v.is_finite() { cv.bias_filter = v.clamp(0.01, 1.0); } }
        }
    }
    
    // Update MV parameters from OPC UA
    for mv in &mut updated_model.variables.mvs {
        if let Ok(vals) = opc_interface::read_bulk(session, &[NodeId::new(ns, format!("{}:Weight", mv.name))]).await {
            if let Some(&weight) = vals.first() { mv.weight_r = weight; }
        }
        if let Ok(vals) = opc_interface::read_bulk(session, &[NodeId::new(ns, format!("{}:LowLimit", mv.name))]).await {
            if let Some(&low) = vals.first() { mv.limits.low = low; }
        }
        if let Ok(vals) = opc_interface::read_bulk(session, &[NodeId::new(ns, format!("{}:HighLimit", mv.name))]).await {
            if let Some(&high) = vals.first() { mv.limits.high = high; }
        }
        if let Ok(vals) = opc_interface::read_bulk(session, &[NodeId::new(ns, format!("{}:LowLowLimit", mv.name))]).await {
            if let Some(&ll) = vals.first() { mv.limits.low_low = ll; }
        }
        if let Ok(vals) = opc_interface::read_bulk(session, &[NodeId::new(ns, format!("{}:HighHighLimit", mv.name))]).await {
            if let Some(&hh) = vals.first() { mv.limits.high_high = hh; }
        }
        if let Ok(vals) = opc_interface::read_bulk(session, &[NodeId::new(ns, format!("{}:LpCost", mv.name))]).await {
            if let Some(&v) = vals.first() { if v.is_finite() { mv.lp_cost = v; } }
        }
        if let Ok(vals) = opc_interface::read_bulk(session, &[NodeId::new(ns, format!("{}:MaxUp", mv.name))]).await {
            if let Some(&v) = vals.first() { if v.is_finite() { mv.max_move = v.abs(); } }
        }
        if let Ok(vals) = opc_interface::read_bulk(session, &[NodeId::new(ns, format!("{}:MaxDn", mv.name))]).await {
            if let Some(&v) = vals.first() { if v.is_finite() { mv.max_move_down = Some(v.abs()); } }
        }
        if let Ok(vals) = opc_interface::read_bulk(session, &[NodeId::new(ns, format!("{}:MaxSsMove", mv.name))]).await {
            if let Some(&v) = vals.first() { if v.is_finite() { mv.max_ss_move = v.max(0.0); } }
        }
        if let Ok(vals) = opc_interface::read_bulk(session, &[NodeId::new(ns, format!("{}:MinMove", mv.name))]).await {
            if let Some(&v) = vals.first() { if v.is_finite() { mv.min_move = v.max(0.0); } }
        }
        if let Ok(vals) = opc_interface::read_bulk(session, &[NodeId::new(ns, format!("{}:PvSpTol", mv.name))]).await {
            if let Some(&v) = vals.first() { if v.is_finite() { mv.mv_pv_tol = v.max(0.0); } }
        }
        if let Ok(vals) = opc_interface::read_bulk(session, &[NodeId::new(ns, format!("{}:Target", mv.name))]).await {
            if let Some(&target) = vals.first() { if target.is_finite() { mv.target = Some(target); } }
        }
    }

    // Update DV limits from OPC UA
    for dv in &mut updated_model.variables.dvs {
        if let Ok(vals) = opc_interface::read_bulk(session, &[NodeId::new(ns, format!("{}:LowLimit", dv.name))]).await {
            if let Some(&low) = vals.first() { dv.limits.low = low; }
        }
        if let Ok(vals) = opc_interface::read_bulk(session, &[NodeId::new(ns, format!("{}:HighLimit", dv.name))]).await {
            if let Some(&high) = vals.first() { dv.limits.high = high; }
        }
    }
    
    // Build JSON structure (matching ModelGenerator.tsx format)
    let json_output = json!({
        "metadata": {
            "name": format!("{}_saved_{}", updated_model.metadata.name, timestamp),
            "description": format!("{} (Saved Configuration)", updated_model.metadata.description),
            "version": updated_model.metadata.version,
            "model_type": updated_model.metadata.model_type
        },
        "tuning": {
            "prediction_horizon": updated_model.tuning.prediction_horizon,
            "control_horizon": updated_model.tuning.control_horizon,
            "sample_time": updated_model.tuning.sample_time,
            "solver_tolerance": updated_model.tuning.solver_tolerance,
            "max_iterations": updated_model.tuning.max_iterations,
            "robustness": updated_model.tuning.robustness,
            "move_blocking": updated_model.tuning.move_blocking
        },
        "variables": {
            "cvs": updated_model.variables.cvs.iter().map(|cv| json!({
                "name": cv.name,
                "description": cv.description,
                "units": cv.units,
                "ece_high": cv.effective_ece_high(),
                "ece_low": cv.effective_ece_low(),
                "dyn_ece_high": cv.effective_dyn_ece_high(),
                "dyn_ece_low": cv.effective_dyn_ece_low(),
                "rank": cv.rank,
                "rank_low": cv.effective_rank_low(),
                "bias_filter": cv.bias_filter,
                "disturbance_model": cv.disturbance_model,
                "disturbance_tau_min": cv.disturbance_tau_min,
                "analyzer_delay_min": cv.analyzer_delay_min,
                "prediction_start_min": cv.prediction_start_min,
                "is_integrating": cv.is_integrating,
                "limits": {
                    "low_low": cv.limits.low_low,
                    "low": cv.limits.low,
                    "high": cv.limits.high,
                    "high_high": cv.limits.high_high
                },
                "node_ids": {
                    "pv": cv.node_ids.pv,
                    "prediction": cv.node_ids.prediction,
                    "limits": {
                        "high": cv.node_ids.limits.high,
                        "low": cv.node_ids.limits.low,
                        "hh": cv.node_ids.limits.hh,
                        "ll": cv.node_ids.limits.ll
                    }
                }
            })).collect::<Vec<_>>(),
            "mvs": updated_model.variables.mvs.iter().map(|mv| {
                let mut mv_json = json!({
                    "name": mv.name,
                    "description": mv.description,
                    "units": mv.units,
                    "weight_r": mv.weight_r,
                    "max_move": mv.max_move,
                    "max_move_down": mv.effective_max_move_down(),
                    "max_ss_move": mv.max_ss_move,
                    "min_move": mv.min_move,
                    "mv_pv_tol": mv.mv_pv_tol,
                    "target_weight": mv.target_weight,
                    "lp_cost": mv.lp_cost,
                    "lp_quad_cost": mv.lp_quad_cost,
                    "optimization_mode": mv.optimization_mode,
                    "limits": {
                        "low_low": mv.limits.low_low,
                        "low": mv.limits.low,
                        "high": mv.limits.high,
                        "high_high": mv.limits.high_high
                    },
                    "node_ids": {
                        "pv": mv.node_ids.pv,
                        "sp": mv.node_ids.sp,
                        "op": mv.node_ids.op,
                        "mode": mv.node_ids.mode,
                        "future_plan": mv.node_ids.future_plan,
                        "limits": {
                            "high": mv.node_ids.limits.high,
                            "low": mv.node_ids.limits.low,
                            "hh": mv.node_ids.limits.hh,
                            "ll": mv.node_ids.limits.ll
                        }
                    }
                });
                if let Some(sp_target_node) = &mv.node_ids.sp_target {
                    mv_json["node_ids"]["sp_target"] = json!(sp_target_node);
                }
                if let Some(why_off_node) = &mv.node_ids.why_off {
                    mv_json["node_ids"]["why_off"] = json!(why_off_node);
                }
                // Add optional economic target
                if let Some(target) = mv.target {
                    mv_json["target"] = json!(target);
                }
                if let Some(target_node) = &mv.node_ids.target {
                    mv_json["node_ids"]["target"] = json!(target_node);
                }
                mv_json
            }).collect::<Vec<_>>(),
            "dvs": updated_model.variables.dvs.iter().map(|dv| json!({
                "name": dv.name,
                "description": dv.description,
                "units": dv.units,
                "limits": {
                    "low": dv.limits.low,
                    "high": dv.limits.high
                },
                "node_ids": {
                    "pv": dv.node_ids.pv,
                    "limits": {
                        "high": dv.node_ids.limits.high,
                        "low": dv.node_ids.limits.low
                    }
                }
            })).collect::<Vec<_>>()
        },
        "physics": {
            "step_coefficients": updated_model.physics.step_coefficients,
            "dv_coefficients": updated_model.physics.dv_coefficients
        },
        "permissive_tags": updated_model.permissive_tags,
        "interlocks": updated_model.interlocks,
        "identify": updated_model.identify,
        "user_entries": updated_model.user_entries,
        "calculations": updated_model.calculations
    });
    
    // Write to file
    std::fs::write(&new_path, serde_json::to_string_pretty(&json_output)?)?;
    
    println!("✅ Configuration saved to: {}", new_filename);
    Ok(new_filename)
}

/// Load model and initialize controller (non-parametric `step_response` models only).
fn load_model_and_controller(model_path: &str) -> Result<(UnifiedModel, DmcController)> {
    let model = UnifiedModel::load(model_path)?;
    println!("✅ Model Loaded: {}", model.metadata.name);

    println!("📊 Loading step response coefficients...");
    let (step_coefficients, dv_coefficients) = load_stepresponse_model(&model)?;

    let controller = DmcController::new_from_coefficients(step_coefficients, dv_coefficients, &model);
    Ok((model, controller))
}

#[tokio::main]
async fn main() -> Result<()> {
    env_logger::init();
    
    let args = Args::parse();
    println!("🔐 Starting Industrial DMC (Worker Mode)...");
    let auth_mode = parse_auth_mode(&args.auth_mode)?;
    let security_policy = parse_security_policy(&args.security_policy)?;
    let message_mode = parse_message_mode(&args.message_mode)?;
    
    // Construct AppSettings from Args (Migration from settings.toml)
    let pki_path = PathBuf::from(&args.pki);
    let settings = AppSettings {
        opcua: config::OpcuaConfig {
            endpoint_url: args.opc.clone(),
            security_policy: args.security_policy.clone(),
            message_mode: args.message_mode.clone(),
            namespace_index: 2,
        },
        identity: config::IdentityConfig {
            app_name: "AuTHRity APC Engine".to_string(),
            // Shared stable Application URI matching the single PKI certificate in `--pki`.
            // All worker processes launched by controller_host share this client certificate,
            // so OPC UA servers only need to trust one `apc_engine` certificate (and strict
            // OPC UA X.509 URI validation passes for every controller).
            app_uri: "urn:authrity:apc-engine".to_string(),
            auto_create_keys: true,
            trust_server_certs: true,
        },
        auth: config::AuthConfig {
            mode: auth_mode,
            username: args.username.clone(),
            password: args.password.clone(),
        },
        runtime: config::RuntimeConfig {
            model_path: args.model.clone(),
            reconnect_delay_sec: 5,
        },
        paths: config::PathConfig {
            pki_dir: args.pki.clone(),
            cert_path: "own/cert.der".to_string(),
            key_path: "own/private.pem".to_string(),
        }
    };

    // Load initial model
    let (model, mut controller) = load_model_and_controller(&settings.runtime.model_path)?;

    // Determine Identity: Strictly from Model Name > Filename
    let engine_id = if !model.metadata.name.is_empty() {
        model.metadata.name.clone()
    } else {
        std::path::Path::new(&settings.runtime.model_path)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("UnknownEngine") 
            .to_string()
    };

    println!("⚙️ Engine ID: {}", engine_id);
    println!("⚙️ App URI: {}", settings.identity.app_uri);
    println!("⚙️ Model Path: {}", settings.runtime.model_path);
    println!("⚙️ Target OPC: {}", settings.opcua.endpoint_url);
    println!("⚙️ Security Policy: {}", settings.opcua.security_policy);
    println!("⚙️ Message Mode: {}", settings.opcua.message_mode);

    // 3. Security Config
    let _ = std::fs::create_dir_all(&pki_path);

    if settings.auth.mode == AuthMode::Username {
        let user = settings.auth.username.as_deref().map(str::trim);
        let pass = settings.auth.password.as_deref().map(str::trim);
        if user.is_none() || pass.is_none() || user == Some("") || pass == Some("") {
            return Err(anyhow!("Invalid OPC auth config: username mode requires --username and --password"));
        }
    }

    let mut client = ClientBuilder::new()
        .application_name(&settings.identity.app_name)
        .application_uri(&settings.identity.app_uri)
        .pki_dir(pki_path.clone())
        .certificate_path(&settings.paths.cert_path)
        .private_key_path(&settings.paths.key_path)

        .create_sample_keypair(settings.identity.auto_create_keys)
        .trust_server_certs(settings.identity.trust_server_certs)
        .session_retry_limit(3)
        .client()
        .map_err(|e| anyhow!("Failed to build client: {:?}", e))?;

    let x509_identity = if settings.auth.mode == AuthMode::X509 {
        let cert_fs_path = pki_path.join(&settings.paths.cert_path);
        let key_fs_path = pki_path.join(&settings.paths.key_path);
        let cert_bytes = std::fs::read(&cert_fs_path)
            .context(format!("Failed to read cert: {}", cert_fs_path.display()))?;
        let x509 = X509::from_der(&cert_bytes).map_err(|e| anyhow!("Parse Cert Error: {:?}", e))?;

        let key_bytes = std::fs::read(&key_fs_path)
            .context(format!("Failed to read key: {}", key_fs_path.display()))?;
        let private_key = PrivateKey::from_pem(&key_bytes).map_err(|e| anyhow!("Parse Key Error: {:?}", e))?;

        Some((x509, private_key))
    } else {
        None
    };

    let shutdown_flag = Arc::new(AtomicBool::new(false));
    let shutdown_notify = Arc::new(tokio::sync::Notify::new());
    {
        let flag_bg = shutdown_flag.clone();
        let notify_bg = shutdown_notify.clone();
        tokio::spawn(async move {
            wait_for_os_shutdown_signal().await;
            flag_bg.store(true, Ordering::SeqCst);
            notify_bg.notify_waiters();
        });
    }
    let safe_boot_mode = args.boot_mode.map(|m| m.clamp(0, 1));
    let mut boot_mode_applied = false;

    // --- OUTER LOOP: RECONNECTION MANAGER ---
    loop {
        if shutdown_requested(&shutdown_flag, args.stop_file.as_deref()) {
            if let Some(p) = args.stop_file.as_deref() {
                let _ = std::fs::remove_file(p);
            }
            println!("🛑 Shutdown requested before OPC UA connection. Exiting cleanly.");
            return Ok(());
        }

        println!("🔄 Connecting to server...");

        let (token_type, identity_token) = match settings.auth.mode {
            AuthMode::Username => (
                UserTokenType::UserName,
                IdentityToken::UserName(
                    settings.auth.username.clone().unwrap_or_default(),
                    settings.auth.password.clone().unwrap_or_default().into(),
                ),
            ),
            AuthMode::X509 => (
                UserTokenType::Certificate,
                {
                    let (x509, private_key) = x509_identity
                        .as_ref()
                        .ok_or_else(|| anyhow!("Missing x509 identity for x509 auth mode"))?;
                    IdentityToken::X509(Box::new(x509.clone()), Box::new(private_key.clone()))
                },
            ),
        };

        let session = match client.connect_to_matching_endpoint(
            (
                settings.opcua.endpoint_url.as_str(),
                security_policy,
                message_mode,
                UserTokenPolicy {
                    token_type,
                    ..Default::default()
                },
            ),
            identity_token,
        ).await {
            Ok((s, _loop_handle)) => {
                let _ = _loop_handle.spawn(); 
                s
            },
            Err(e) => {
                println!("❌ Connection failed: {}. Retrying in 5s...", e);
                tokio::time::sleep(Duration::from_secs(5)).await;
                continue;
            }
        };

        session.wait_for_connection().await;
        println!("✅ Secure Session Active.");

        // --- PREPARE NODES (Once per connection) ---
        let ns = settings.opcua.namespace_index;

        // Use Engine ID as absolute system node base (single source of truth)
        let sys_node_base = engine_id.clone();
        let sys_cfg = model.system_nodes.as_ref();
        let resolve_sys = |opt: Option<&String>, suffix: &str| -> NodeId {
            let s = opt
                .filter(|v| !v.trim().is_empty())
                .cloned()
                .unwrap_or_else(|| format!("{}:{}", sys_node_base, suffix));
            NodeId::new(ns, s)
        };
        println!("🔗 Binding to System Node: {}", sys_node_base);

        // Strict validation: fail fast if model metadata/name and OPC node prefix diverge
        let op_mode_probe = resolve_sys(sys_cfg.and_then(|s| s.operating_mode.as_ref()), "OperatingMode");
        if let Err(e) = opc_interface::read_bulk(&session, &[op_mode_probe.clone()]).await {
            return Err(anyhow!(
                "System node prefix mismatch. Expected '{}' from model metadata.name, but '{:?}' is not readable ({}). Ensure model generator writes identical system node prefix in OPC YAML.",
                sys_node_base,
                op_mode_probe,
                e
            ));
        }

        // ✅ SYSTEM & DIAGNOSTIC NODES
        let node_op_mode = op_mode_probe;
        let node_exec_time = resolve_sys(sys_cfg.and_then(|s| s.execution_time_ms.as_ref()), "ExecutionTimeMs");
        let node_next_run = resolve_sys(sys_cfg.and_then(|s| s.next_run.as_ref()), "NextRun");
        let node_solver_status = resolve_sys(sys_cfg.and_then(|s| s.solver_status.as_ref()), "SolverStatus");
        let node_heartbeat = resolve_sys(sys_cfg.and_then(|s| s.heartbeat.as_ref()), "Heartbeat");
        let node_ctrl_status = resolve_sys(sys_cfg.and_then(|s| s.controller_status.as_ref()), "ControllerStatus");
        let node_why_off = resolve_sys(sys_cfg.and_then(|s| s.why_off.as_ref()), "WhyOff");
        let node_last_run_time = resolve_sys(sys_cfg.and_then(|s| s.last_run_time.as_ref()), "LastRunTime");
        let node_feasible = resolve_sys(sys_cfg.and_then(|s| s.feasible.as_ref()), "Feasible");
        let node_active_constraints = resolve_sys(sys_cfg.and_then(|s| s.active_constraints.as_ref()), "ActiveConstraints");
        let node_robustness = resolve_sys(sys_cfg.and_then(|s| s.robustness.as_ref()), "Robustness");

        // Configuration Management & Reference Horizon Nodes
        let node_save_config = resolve_sys(sys_cfg.and_then(|s| s.save_configuration.as_ref()), "SaveConfiguration");
        let node_config_status = resolve_sys(sys_cfg.and_then(|s| s.configuration_status.as_ref()), "ConfigurationStatus");
        let node_objective_function = resolve_sys(sys_cfg.and_then(|s| s.objective_function.as_ref()), "ObjectiveFunction");
        let node_pred_horizon = resolve_sys(sys_cfg.and_then(|s| s.prediction_horizon.as_ref()), "PredictionHorizon");
        let node_ctrl_horizon = resolve_sys(sys_cfg.and_then(|s| s.control_horizon.as_ref()), "ControlHorizon");
        let node_sample_time = resolve_sys(sys_cfg.and_then(|s| s.sample_time.as_ref()), "SampleTime");
        let node_active_interlocks = resolve_sys(sys_cfg.and_then(|s| s.active_interlocks.as_ref()), "ActiveInterlocks");
        let node_interlock_status = resolve_sys(sys_cfg.and_then(|s| s.interlock_status.as_ref()), "InterlockStatus");
        let node_reset_interlocks = resolve_sys(sys_cfg.and_then(|s| s.reset_interlocks.as_ref()), "ResetInterlocks");
        let node_identify_status = resolve_sys(sys_cfg.and_then(|s| s.identify_status.as_ref()), "IdentifyStatus");
        let node_identify_config = resolve_sys(sys_cfg.and_then(|s| s.identify_config.as_ref()), "IdentifyConfig");
        let node_calc_status = resolve_sys(sys_cfg.and_then(|s| s.calc_status.as_ref()), "CalcStatus");
        let node_calc_config = resolve_sys(sys_cfg.and_then(|s| s.calc_config.as_ref()), "CalcConfig");

        let user_entry_nodes: Vec<NodeId> = model
            .user_entries
            .iter()
            .map(|ue| NodeId::new(ns, ue.opc_node_id(&sys_node_base)))
            .collect();
        let mut calc_scratch_nodes: std::collections::HashMap<String, NodeId> =
            std::collections::HashMap::new();
        for rule in &model.calculations {
            if rule.target_kind == config::CalcTargetKind::Scratch {
                let tag = rule.clean_target_tag();
                if !tag.is_empty() {
                    calc_scratch_nodes
                        .entry(tag.clone())
                        .or_insert_with(|| NodeId::new(ns, format!("{}:Calc:{}", sys_node_base, tag)));
                }
            }
        }
        let mut calc_engine = calcs::CalcEngine::new(model.calculations.clone());

        let permissive_nodes: Vec<NodeId> = model
            .permissive_tags
            .iter()
            .map(|p| NodeId::new(ns, p.effective_node_id()))
            .collect();
        let mut interlock_engine = interlocks::InterlockEngine::new(model.interlocks.clone());

        let mv_specs: Vec<(String, f64, f64, f64)> = model
            .variables
            .mvs
            .iter()
            .map(|m| (m.name.clone(), m.limits.low, m.limits.high, m.max_move))
            .collect();
        let cv_specs: Vec<(String, f64, f64, f64, f64)> = model
            .variables
            .cvs
            .iter()
            .map(|c| (c.name.clone(), c.limits.low, c.limits.high, c.limits.low_low, c.limits.high_high))
            .collect();
        let has_seed_model = identify::IdentifyEngine::detect_seed_models(
            &model.physics.step_coefficients,
            model.variables.mvs.len(),
        );
        let mut identify_engine = identify::IdentifyEngine::new(
            model.identify.clone(),
            &mv_specs,
            &cv_specs,
            has_seed_model,
        );

        let mut heartbeat_counter = 0;

        // 1. PVs, Targets & Per-CV Status
        let pv_nodes: Vec<NodeId> = model.variables.cvs.iter()
            .map(|cv| NodeId::new(ns, cv.node_ids.pv.clone()))
            .collect();
        let cv_status_nodes: Vec<NodeId> = model.variables.cvs.iter()
            .map(|cv| {
                let s = cv.node_ids.status.clone().unwrap_or_else(|| format!("{}:Status", cv.name));
                NodeId::new(ns, s)
            })
            .collect();

        // 2. MVs (Read live DCS SP + Write APC SP_Target in RCAS + PV/OP feedback for directional anti-windup)
        let mv_nodes: Vec<NodeId> = model.variables.mvs.iter()
            .map(|mv| NodeId::new(ns, mv.node_ids.sp.clone()))
            .collect();
        let mv_sp_target_nodes: Vec<NodeId> = model.variables.mvs.iter()
            .map(|mv| {
                let s = mv.node_ids.sp_target.clone().unwrap_or_else(|| mv.node_ids.sp.clone());
                NodeId::new(ns, s)
            })
            .collect();
        let mv_has_split_sp_target: Vec<bool> = model.variables.mvs.iter()
            .map(|mv| mv.node_ids.sp_target.as_deref().is_some_and(|t| t != mv.node_ids.sp))
            .collect();
        let mv_pv_nodes: Vec<NodeId> = model.variables.mvs.iter()
            .map(|mv| NodeId::new(ns, mv.node_ids.pv.clone()))
            .collect();
        let mv_op_nodes: Vec<NodeId> = model.variables.mvs.iter()
            .map(|mv| NodeId::new(ns, mv.node_ids.op.clone()))
            .collect();
        let mv_why_off_nodes: Vec<NodeId> = model.variables.mvs.iter()
            .map(|mv| {
                let s = mv.node_ids.why_off.clone().unwrap_or_else(|| format!("{}:WhyOff", mv.name));
                NodeId::new(ns, s)
            })
            .collect();
        
        // 2a. MV Modes (Read Only - check if PID is in RCAS = 3) & APC-side MV Commissioning Enable toggle
        let mv_mode_nodes: Vec<NodeId> = model.variables.mvs.iter()
            .map(|mv| NodeId::new(ns, mv.node_ids.mode.clone()))
            .collect();
        let mv_enabled_nodes: Vec<NodeId> = model.variables.mvs.iter()
            .map(|mv| {
                let s = mv.node_ids.enabled.clone().unwrap_or_else(|| format!("{}:Enabled", mv.name));
                NodeId::new(ns, s)
            })
            .collect();
        
        // 2b. MV Economic Targets (always resolve `<MV>:Target` so live tuning works even if JSON omitted target node_id)
        let mv_target_nodes: Vec<NodeId> = model.variables.mvs.iter()
            .map(|mv| {
                let id = mv.node_ids.target.clone().unwrap_or_else(|| format!("{}:Target", mv.name));
                NodeId::new(ns, id)
            })
            .collect();
        
        // 2c. DVs (Read Only)
        let dv_nodes: Vec<NodeId> = model.variables.dvs.iter()
            .map(|dv| NodeId::new(ns, dv.node_ids.pv.clone()))
            .collect();
        
        // 2d. DV Limits (Dynamic Read)
        let dv_high_nodes: Vec<NodeId> = model.variables.dvs.iter()
            .map(|dv| NodeId::new(ns, dv.node_ids.limits.high.clone()))
            .collect();
        let dv_low_nodes: Vec<NodeId> = model.variables.dvs.iter()
            .map(|dv| NodeId::new(ns, dv.node_ids.limits.low.clone()))
            .collect();

        // 3. Visualization Nodes (Future Plan & Prediction)
        let mv_plan_nodes: Vec<NodeId> = model.variables.mvs.iter()
            .map(|mv| NodeId::new(ns, mv.node_ids.future_plan.clone())) 
            .collect();
        let mv_steadystate_nodes: Vec<NodeId> = model.variables.mvs.iter()
            .map(|mv| NodeId::new(ns, format!("{}:SteadyState", mv.name)))
            .collect();
        let mv_lastmove_nodes: Vec<NodeId> = model.variables.mvs.iter()
            .map(|mv| NodeId::new(ns, format!("{}:LastMove", mv.name)))
            .collect();
        let cv_pred_nodes: Vec<NodeId> = model.variables.cvs.iter()
            .map(|cv| NodeId::new(ns, cv.node_ids.prediction.clone())) 
            .collect();
        let cv_steadystate_nodes: Vec<NodeId> = model.variables.cvs.iter()
            .map(|cv| NodeId::new(ns, format!("{}:SteadyState", cv.name)))
            .collect();
        let cv_bias_nodes: Vec<NodeId> = model.variables.cvs.iter()
            .map(|cv| NodeId::new(ns, format!("{}:Bias", cv.name)))
            .collect();

        // 4. Limit Nodes (Dynamic Read)
        let mv_high_nodes: Vec<NodeId> = model.variables.mvs.iter()
            .map(|mv| NodeId::new(ns, mv.node_ids.limits.high.clone())) 
            .collect();
        let mv_low_nodes: Vec<NodeId> = model.variables.mvs.iter()
            .map(|mv| NodeId::new(ns, mv.node_ids.limits.low.clone())) 
            .collect();
        let mv_hh_nodes: Vec<NodeId> = model.variables.mvs.iter()
            .map(|mv| NodeId::new(ns, mv.node_ids.limits.hh.clone())) 
            .collect();
        let mv_ll_nodes: Vec<NodeId> = model.variables.mvs.iter()
            .map(|mv| NodeId::new(ns, mv.node_ids.limits.ll.clone())) 
            .collect();        
        // 5. Operating mode 

        // --- PUSH INITIAL MODEL VALUES TO OPC UA ---
        println!("📤 Pushing initial model configuration to OPC UA...");
        
        // CV Limit & Live Tuning nodes
        let cv_high_nodes: Vec<NodeId> = model.variables.cvs.iter()
            .map(|cv| NodeId::new(ns, format!("{}:HighLimit", cv.name)))
            .collect();
        let cv_low_nodes: Vec<NodeId> = model.variables.cvs.iter()
            .map(|cv| NodeId::new(ns, format!("{}:LowLimit", cv.name)))
            .collect();
        let cv_hh_nodes: Vec<NodeId> = model.variables.cvs.iter()
            .map(|cv| NodeId::new(ns, format!("{}:HighHighLimit", cv.name)))
            .collect();
        let cv_ll_nodes: Vec<NodeId> = model.variables.cvs.iter()
            .map(|cv| NodeId::new(ns, format!("{}:LowLowLimit", cv.name)))
            .collect();
        let cv_rank_hi_nodes: Vec<NodeId> = model.variables.cvs.iter()
            .map(|cv| NodeId::new(ns, format!("{}:RankHigh", cv.name)))
            .collect();
        let cv_rank_lo_nodes: Vec<NodeId> = model.variables.cvs.iter()
            .map(|cv| NodeId::new(ns, format!("{}:RankLow", cv.name)))
            .collect();
        let cv_ece_hi_nodes: Vec<NodeId> = model.variables.cvs.iter()
            .map(|cv| NodeId::new(ns, format!("{}:EceHigh", cv.name)))
            .collect();
        let cv_ece_lo_nodes: Vec<NodeId> = model.variables.cvs.iter()
            .map(|cv| NodeId::new(ns, format!("{}:EceLow", cv.name)))
            .collect();
        let cv_dyn_ece_hi_nodes: Vec<NodeId> = model.variables.cvs.iter()
            .map(|cv| NodeId::new(ns, format!("{}:DynEceHigh", cv.name)))
            .collect();
        let cv_dyn_ece_lo_nodes: Vec<NodeId> = model.variables.cvs.iter()
            .map(|cv| NodeId::new(ns, format!("{}:DynEceLow", cv.name)))
            .collect();
        let cv_bias_filter_nodes: Vec<NodeId> = model.variables.cvs.iter()
            .map(|cv| NodeId::new(ns, format!("{}:BiasFilter", cv.name)))
            .collect();
        
        // MV Live Tuning nodes
        let mv_weight_nodes: Vec<NodeId> = model.variables.mvs.iter()
            .map(|mv| NodeId::new(ns, format!("{}:Weight", mv.name)))
            .collect();
        let mv_lp_cost_nodes: Vec<NodeId> = model.variables.mvs.iter()
            .map(|mv| NodeId::new(ns, format!("{}:LpCost", mv.name)))
            .collect();
        let mv_max_up_nodes: Vec<NodeId> = model.variables.mvs.iter()
            .map(|mv| NodeId::new(ns, format!("{}:MaxUp", mv.name)))
            .collect();
        let mv_max_dn_nodes: Vec<NodeId> = model.variables.mvs.iter()
            .map(|mv| NodeId::new(ns, format!("{}:MaxDn", mv.name)))
            .collect();
        let mv_max_ss_nodes: Vec<NodeId> = model.variables.mvs.iter()
            .map(|mv| NodeId::new(ns, format!("{}:MaxSsMove", mv.name)))
            .collect();
        let mv_min_move_nodes: Vec<NodeId> = model.variables.mvs.iter()
            .map(|mv| NodeId::new(ns, format!("{}:MinMove", mv.name)))
            .collect();
        let mv_pv_tol_nodes: Vec<NodeId> = model.variables.mvs.iter()
            .map(|mv| NodeId::new(ns, format!("{}:PvSpTol", mv.name)))
            .collect();
        
        // Push initial controller Robustness factor & read-only horizon/sample-time metadata
        let _ = opc_interface::write_single(&session, &node_robustness, model.tuning.robustness).await;
        let _ = opc_interface::write_int32(&session, &node_pred_horizon, model.tuning.prediction_horizon as i32).await;
        let _ = opc_interface::write_int32(&session, &node_ctrl_horizon, model.tuning.control_horizon as i32).await;
        let _ = opc_interface::write_single(&session, &node_sample_time, model.tuning.sample_time).await;

        // Push CV parameters
        for (i, cv) in model.variables.cvs.iter().enumerate() {
            let _ = opc_interface::write_single(&session, &cv_high_nodes[i], cv.limits.high).await;
            let _ = opc_interface::write_single(&session, &cv_low_nodes[i], cv.limits.low).await;
            let _ = opc_interface::write_single(&session, &cv_hh_nodes[i], cv.limits.high_high).await;
            let _ = opc_interface::write_single(&session, &cv_ll_nodes[i], cv.limits.low_low).await;
            let _ = opc_interface::write_int32(&session, &cv_rank_hi_nodes[i], cv.effective_rank_high() as i32).await;
            let _ = opc_interface::write_int32(&session, &cv_rank_lo_nodes[i], cv.effective_rank_low() as i32).await;
            let _ = opc_interface::write_single(&session, &cv_ece_hi_nodes[i], cv.effective_ece_high()).await;
            let _ = opc_interface::write_single(&session, &cv_ece_lo_nodes[i], cv.effective_ece_low()).await;
            let _ = opc_interface::write_single(&session, &cv_dyn_ece_hi_nodes[i], cv.effective_dyn_ece_high()).await;
            let _ = opc_interface::write_single(&session, &cv_dyn_ece_lo_nodes[i], cv.effective_dyn_ece_low()).await;
            let _ = opc_interface::write_single(&session, &cv_bias_filter_nodes[i], cv.bias_filter).await;
            println!("   ✅ {}: Limits=[{:.2}, {:.2}]", cv.name, cv.limits.low, cv.limits.high);
        }
        
        // Push DV limits
        for (i, dv) in model.variables.dvs.iter().enumerate() {
            let _ = opc_interface::write_single(&session, &dv_high_nodes[i], dv.limits.high).await;
            let _ = opc_interface::write_single(&session, &dv_low_nodes[i], dv.limits.low).await;
            println!("   ✅ {}: Limits=[{:.1}, {:.1}]", dv.name, dv.limits.low, dv.limits.high);
        }
        
        // Push MV parameters
        for (i, mv) in model.variables.mvs.iter().enumerate() {
            let _ = opc_interface::write_single(&session, &mv_weight_nodes[i], mv.weight_r).await;
            let _ = opc_interface::write_single(&session, &mv_high_nodes[i], mv.limits.high).await;
            let _ = opc_interface::write_single(&session, &mv_low_nodes[i], mv.limits.low).await;
            let _ = opc_interface::write_single(&session, &mv_hh_nodes[i], mv.limits.high_high).await;
            let _ = opc_interface::write_single(&session, &mv_ll_nodes[i], mv.limits.low_low).await;
            let _ = opc_interface::write_single(&session, &mv_lp_cost_nodes[i], mv.lp_cost).await;
            let _ = opc_interface::write_single(&session, &mv_max_up_nodes[i], mv.effective_max_move_up()).await;
            let _ = opc_interface::write_single(&session, &mv_max_dn_nodes[i], mv.effective_max_move_down()).await;
            let _ = opc_interface::write_single(&session, &mv_max_ss_nodes[i], mv.max_ss_move).await;
            let _ = opc_interface::write_single(&session, &mv_min_move_nodes[i], mv.min_move).await;
            let _ = opc_interface::write_single(&session, &mv_pv_tol_nodes[i], mv.mv_pv_tol).await;
            if let Some(tgt) = mv.target {
                let _ = opc_interface::write_single(&session, &mv_target_nodes[i], tgt).await;
            }
            println!("   ✅ {}: Weight={:.2}, Limits=[{:.1}, {:.1}]", mv.name, mv.weight_r, mv.limits.low, mv.limits.high);
        }
        
        println!("✅ Initial configuration pushed to OPC UA");

        // Publish normalized AuTHRity Identify config & idle status snapshot if IdentifyConfig is empty
        let default_id_json = serde_json::to_string(identify_engine.config()).unwrap_or_else(|_| "{}".to_string());
        let mut last_identify_cfg_json = match opc_interface::read_string(&session, &node_identify_config).await {
            Ok(existing) if existing.trim().len() > 2 => {
                if let Ok(parsed) = serde_json::from_str::<config::IdentifyConfig>(&existing) {
                    identify_engine.update_config(parsed, &mv_specs, &cv_specs);
                    existing
                } else {
                    let _ = opc_interface::write_string(&session, &node_identify_config, &default_id_json).await;
                    default_id_json
                }
            }
            _ => {
                let _ = opc_interface::write_string(&session, &node_identify_config, &default_id_json).await;
                default_id_json
            }
        };
        let _ = opc_interface::write_string(
            &session,
            &node_identify_status,
            &identify_engine.status_snapshot().to_json(),
        )
        .await;

        // Publish or adopt live Online Calculations config JSON
        let default_calc_json =
            serde_json::to_string(&model.calculations).unwrap_or_else(|_| "[]".to_string());
        let mut last_calc_cfg_json =
            match opc_interface::read_string(&session, &node_calc_config).await {
                Ok(existing) if existing.trim().len() > 2 => {
                    if let Ok(parsed) = serde_json::from_str::<Vec<config::CalcRule>>(&existing) {
                        calc_engine = calcs::CalcEngine::new(parsed.clone());
                        calc_scratch_nodes.clear();
                        for rule in &parsed {
                            if rule.target_kind == config::CalcTargetKind::Scratch {
                                let tag = rule.clean_target_tag();
                                if !tag.is_empty() {
                                    calc_scratch_nodes.entry(tag.clone()).or_insert_with(|| {
                                        NodeId::new(ns, format!("{}:Calc:{}", sys_node_base, tag))
                                    });
                                }
                            }
                        }
                        existing
                    } else {
                        let _ = opc_interface::write_string(
                            &session,
                            &node_calc_config,
                            &default_calc_json,
                        )
                        .await;
                        default_calc_json
                    }
                }
                _ => {
                    let _ = opc_interface::write_string(
                        &session,
                        &node_calc_config,
                        &default_calc_json,
                    )
                    .await;
                    default_calc_json
                }
            };
        if calc_engine.is_empty() {
            let _ = opc_interface::write_string(&session, &node_calc_status, "[]").await;
        }
        
        match opc_interface::write_string(&session, &node_config_status, "Running").await {
            Ok(_) => println!("✅ Successfully wrote ConfigurationStatus"),
            Err(e) => println!("❌ Failed to write ConfigurationStatus: {}", e),
        }

        // Safe boot / recovery mode enforcement (strictly 0=Off or 1=Open Loop, never 2=Closed Loop)
        if !boot_mode_applied {
            if let Some(mode_val) = safe_boot_mode {
                let label = if mode_val == 1 { "Open Loop (1)" } else { "Off (0)" };
                let _ = opc_interface::write_int32(&session, &node_op_mode, mode_val).await;
                let _ = opc_interface::write_string(
                    &session,
                    &node_why_off,
                    if mode_val == 1 {
                        "Auto-Resumed in Safe Open Loop"
                    } else {
                        "Auto-Resumed Safely in Off"
                    },
                )
                .await;
                println!("🛡️ Safe boot mode applied: OperatingMode = {}", label);
            }
            boot_mode_applied = true;
        }
        
        // --- SOLVER & WATCHDOG TRACKING ---
        let mut consecutive_failures: u32 = 0;
        let mut consecutive_missed_cycles: u32 = 0;
        const MAX_FAILURES_BEFORE_MONITOR: u32 = 2;   // Switch to Monitor after 2 failures
        const MAX_FAILURES_BEFORE_IDLE: u32 = 10;     // Critical stop after 10 total failures
        let mut tick_count: u32 = 0;
        let mut last_logged_mode: i32 = -1;
        let heartbeat_period = Duration::from_secs_f64(model.tuning.watchdog.heartbeat_sec.max(1.0));
        let mut last_heartbeat = tokio::time::Instant::now() - heartbeat_period;

        // --- INNER LOOP: CONTROL LOGIC ---
        loop {
            if shutdown_requested(&shutdown_flag, args.stop_file.as_deref()) {
                perform_graceful_shutdown(
                    &session,
                    &mv_nodes,
                    &mv_sp_target_nodes,
                    &mv_has_split_sp_target,
                    &node_op_mode,
                    &node_ctrl_status,
                    &node_why_off,
                    &node_next_run,
                    &node_config_status,
                    args.stop_file.as_deref(),
                )
                .await;
                return Ok(());
            }

            let tick_start = tokio::time::Instant::now();

            // NOTE: Model Hot-Swap Logic Removed (Engine is now process-isolated)
            
            // CHECK FOR SAVE CONFIGURATION TRIGGER
            if let Ok(should_save) = opc_interface::read_bool(&session, &node_save_config).await {
                if should_save {
                    println!("💾 Configuration save requested...");
                    let _ = opc_interface::write_string(&session, &node_config_status, "Saving configuration...").await;
                    let _ = opc_interface::write_bool(&session, &node_save_config, false).await; // Reset trigger
                    
                    let model_dir = std::path::Path::new(&settings.runtime.model_path)
                        .parent()
                        .and_then(|p| p.to_str())
                        .unwrap_or(".");

                    match save_configuration(&session, &model, model_dir, ns, &sys_node_base).await {
                        Ok(filename) => {
                            let msg = format!("✅ Configuration saved: {}", filename);
                            println!("{}", msg);
                            let _ = opc_interface::write_string(&session, &node_config_status, &msg).await;
                            // Note: We no longer republish AvailableModels as this engine is isolated
                        }
                        Err(e) => {
                            let msg = format!("❌ Failed to save configuration: {}", e);
                            println!("{}", msg);
                            let _ = opc_interface::write_string(&session, &node_config_status, &msg).await;
                        }
                    }
                }
            }

            // A. READ ABSOLUTE TRUTH
            // Includes Operating Mode check
            let mode_res = opc_interface::read_bulk(&session, &[node_op_mode.clone()]).await;
            
            // Standard reads
            let pvs_res = opc_interface::read_bulk(&session, &pv_nodes).await;
            
            // Read MV SP (engineering units) as current MV state — NOT OP (valve %),
            // because DMC writes incremental moves to SP (u_proposed = u_current + delta).
            let mvs_res = opc_interface::read_bulk(&session, &mv_nodes).await;
            let mv_modes_res = opc_interface::read_bulk(&session, &mv_mode_nodes).await;
            
            // Read MV targets (falls back to JSON target if node is absent)
            let mut mv_target_values: Vec<f64> = opc_interface::read_bulk(&session, &mv_target_nodes)
                .await
                .unwrap_or_else(|_| {
                    model.variables.mvs.iter().map(|m| m.target.unwrap_or(0.0)).collect()
                });
            
            let dvs_res = if !dv_nodes.is_empty() {
                opc_interface::read_bulk(&session, &dv_nodes).await
            } else {
                Ok(Vec::new())
            };
            
            // DV Limits (Dynamic Read)
            let dv_high_res = if !dv_high_nodes.is_empty() {
                opc_interface::read_bulk(&session, &dv_high_nodes).await
            } else {
                Ok(Vec::new())
            };
            let dv_low_res = if !dv_low_nodes.is_empty() {
                opc_interface::read_bulk(&session, &dv_low_nodes).await
            } else {
                Ok(Vec::new())
            };
            
            // Limits (MV)
            let high_res = opc_interface::read_bulk(&session, &mv_high_nodes).await;
            let low_res = opc_interface::read_bulk(&session, &mv_low_nodes).await;
            let hh_res = opc_interface::read_bulk(&session, &mv_hh_nodes).await;
            let ll_res = opc_interface::read_bulk(&session, &mv_ll_nodes).await;
            
            // Limits (CV) - Read dynamically for input validation
            let cv_high_res = opc_interface::read_bulk(&session, &cv_high_nodes).await;
            let cv_low_res = opc_interface::read_bulk(&session, &cv_low_nodes).await;
            let cv_hh_res = opc_interface::read_bulk(&session, &cv_hh_nodes).await;
            let cv_ll_res = opc_interface::read_bulk(&session, &cv_ll_nodes).await;
            
            // Live controller Robustness factor (optional node — falls back to model baseline)
            if let Ok(rob_vals) = opc_interface::read_bulk(&session, &[node_robustness.clone()]).await {
                if let Some(&rob) = rob_vals.first() {
                    controller.set_robustness(rob);
                }
            }
            
            // Tuning Parameters (MV) - Read dynamically for live tuning
            let mv_weight_res = opc_interface::read_bulk(&session, &mv_weight_nodes).await;
            // Optional live CV tuning parameters (fallback cleanly to model JSON baseline)
            let mut live_cv_rk_hi: Vec<u32> = opc_interface::read_bulk(&session, &cv_rank_hi_nodes)
                .await
                .map(|v| v.into_iter().map(|x| if x.is_finite() { (x.round() as i64).clamp(1, 9999) as u32 } else { 1 }).collect())
                .unwrap_or_else(|_| model.variables.cvs.iter().map(|c| c.effective_rank_high()).collect());
            let mut live_cv_rk_lo: Vec<u32> = opc_interface::read_bulk(&session, &cv_rank_lo_nodes)
                .await
                .map(|v| v.into_iter().map(|x| if x.is_finite() { (x.round() as i64).clamp(1, 9999) as u32 } else { 1 }).collect())
                .unwrap_or_else(|_| model.variables.cvs.iter().map(|c| c.effective_rank_low()).collect());
            let live_cv_ece_hi: Vec<f64> = opc_interface::read_bulk(&session, &cv_ece_hi_nodes)
                .await
                .unwrap_or_else(|_| model.variables.cvs.iter().map(|c| c.effective_ece_high()).collect());
            let live_cv_ece_lo: Vec<f64> = opc_interface::read_bulk(&session, &cv_ece_lo_nodes)
                .await
                .unwrap_or_else(|_| model.variables.cvs.iter().map(|c| c.effective_ece_low()).collect());
            let live_cv_dyn_hi: Vec<f64> = opc_interface::read_bulk(&session, &cv_dyn_ece_hi_nodes)
                .await
                .unwrap_or_else(|_| model.variables.cvs.iter().map(|c| c.effective_dyn_ece_high()).collect());
            let live_cv_dyn_lo: Vec<f64> = opc_interface::read_bulk(&session, &cv_dyn_ece_lo_nodes)
                .await
                .unwrap_or_else(|_| model.variables.cvs.iter().map(|c| c.effective_dyn_ece_low()).collect());
            let live_cv_kf: Vec<f64> = opc_interface::read_bulk(&session, &cv_bias_filter_nodes)
                .await
                .unwrap_or_else(|_| model.variables.cvs.iter().map(|c| c.bias_filter).collect());
            controller.set_live_cv_tuning(
                &live_cv_rk_hi,
                &live_cv_rk_lo,
                &live_cv_ece_hi,
                &live_cv_ece_lo,
                &live_cv_dyn_hi,
                &live_cv_dyn_lo,
                &live_cv_kf,
            );

            // Live MV tuning parameters (fallback to model JSON baseline if node omitted)
            let mut live_mv_lp_cost: Vec<f64> = opc_interface::read_bulk(&session, &mv_lp_cost_nodes)
                .await
                .unwrap_or_else(|_| model.variables.mvs.iter().map(|m| m.lp_cost).collect());
            let mut live_mv_max_up: Vec<f64> = opc_interface::read_bulk(&session, &mv_max_up_nodes)
                .await
                .unwrap_or_else(|_| model.variables.mvs.iter().map(|m| m.effective_max_move_up()).collect());
            let mut live_mv_max_dn: Vec<f64> = opc_interface::read_bulk(&session, &mv_max_dn_nodes)
                .await
                .unwrap_or_else(|_| model.variables.mvs.iter().map(|m| m.effective_max_move_down()).collect());
            let live_mv_max_ss: Vec<f64> = opc_interface::read_bulk(&session, &mv_max_ss_nodes)
                .await
                .unwrap_or_else(|_| model.variables.mvs.iter().map(|m| m.max_ss_move).collect());
            let live_mv_min_move: Vec<f64> = opc_interface::read_bulk(&session, &mv_min_move_nodes)
                .await
                .unwrap_or_else(|_| model.variables.mvs.iter().map(|m| m.min_move).collect());
            let live_mv_pv_tol: Vec<f64> = opc_interface::read_bulk(&session, &mv_pv_tol_nodes)
                .await
                .unwrap_or_else(|_| model.variables.mvs.iter().map(|m| m.mv_pv_tol).collect());
            controller.set_live_mv_tuning(
                &live_mv_lp_cost,
                &live_mv_max_up,
                &live_mv_max_dn,
                &live_mv_max_ss,
                &live_mv_min_move,
            );

            // MV PV & OP feedback (optional — used for directional anti-windup clamping)
            let mv_pvs_opt = opc_interface::read_bulk(&session, &mv_pv_nodes).await.ok();
            let mv_ops_opt = opc_interface::read_bulk(&session, &mv_op_nodes).await.ok();
            // APC-side MV commissioning Enable/Disable toggles (default true if node absent)
            let mut mv_enabled_flags = opc_interface::read_bool_bulk(&session, &mv_enabled_nodes, true).await;
            // External Permissive tags, User Entries & Latched Interlock Reset trigger
            let permissive_vals = opc_interface::read_bulk_optional(&session, &permissive_nodes).await;
            let raw_user_entries = opc_interface::read_bulk_optional(&session, &user_entry_nodes).await;
            let user_entry_vals: Vec<f64> = model
                .user_entries
                .iter()
                .enumerate()
                .map(|(i, ue)| {
                    let raw = raw_user_entries
                        .get(i)
                        .copied()
                        .flatten()
                        .unwrap_or(ue.default_value);
                    ue.clamp_value(raw)
                })
                .collect();
            let reset_interlocks_req = opc_interface::read_bool_bulk(
                &session,
                &[node_reset_interlocks.clone()],
                false,
            )
            .await
            .first()
            .copied()
            .unwrap_or(false);
            if reset_interlocks_req {
                let _ = opc_interface::write_bool(&session, &node_reset_interlocks, false).await;
            }

            // Debug: Check which read failed
            if mode_res.is_err() {
                println!("❌ Failed to read OperatingMode node: {:?}", node_op_mode);
            }
            if pvs_res.is_err() {
                println!("❌ Failed to read PV nodes. First node: {:?}", pv_nodes.first());
                println!("   Expected {} CV PVs", pv_nodes.len());
            }
            if mvs_res.is_err() {
                println!("❌ Failed to read MV SP nodes. First node: {:?}", mv_nodes.first());
                println!("   Expected {} MV SPs", mv_nodes.len());
            }
            if mv_modes_res.is_err() {
                println!("❌ Failed to read MV Mode nodes. First node: {:?}", mv_mode_nodes.first());
                println!("   Expected {} MV Modes", mv_mode_nodes.len());
            }
            if dvs_res.is_err() {
                println!("❌ Failed to read DV PV nodes. First node: {:?}", dv_nodes.first());
                println!("   Expected {} DV PVs", dv_nodes.len());
            }
            if high_res.is_err() {
                println!("❌ Failed to read MV High Limit nodes. First node: {:?}", mv_high_nodes.first());
            }
            if low_res.is_err() {
                println!("❌ Failed to read MV Low Limit nodes. First node: {:?}", mv_low_nodes.first());
            }
            if hh_res.is_err() {
                println!("❌ Failed to read MV HighHigh Limit nodes. First node: {:?}", mv_hh_nodes.first());
            }
            if ll_res.is_err() {
                println!("❌ Failed to read MV LowLow Limit nodes. First node: {:?}", mv_ll_nodes.first());
            }
            if cv_hh_res.is_err() {
                println!("❌ Failed to read CV HighHigh Limit nodes. First node: {:?}", cv_hh_nodes.first());
            }
            if cv_ll_res.is_err() {
                println!("❌ Failed to read CV LowLow Limit nodes. First node: {:?}", cv_ll_nodes.first());
            }
            if cv_high_res.is_err() {
                println!("❌ Failed to read CV High Limit nodes. First node: {:?}", cv_high_nodes.first());
            }
            if cv_low_res.is_err() {
                println!("❌ Failed to read CV Low Limit nodes. First node: {:?}", cv_low_nodes.first());
            }
            if mv_weight_res.is_err() {
                println!("❌ Failed to read MV Weight nodes. First node: {:?}", mv_weight_nodes.first());
            }
            if dv_high_res.is_err() && !dv_high_nodes.is_empty() {
                println!("❌ Failed to read DV High Limit nodes. First node: {:?}", dv_high_nodes.first());
            }
            if dv_low_res.is_err() && !dv_low_nodes.is_empty() {
                println!("❌ Failed to read DV Low Limit nodes. First node: {:?}", dv_low_nodes.first());
            }

            match (pvs_res, mvs_res, mv_modes_res, dvs_res, high_res, low_res, hh_res, ll_res, cv_high_res, cv_low_res, cv_hh_res, cv_ll_res, mv_weight_res, dv_high_res, dv_low_res, mode_res) {
                (Ok(mut pvs), Ok(current_mvs), Ok(mv_modes), Ok(current_dvs), Ok(mut lim_h), Ok(mut lim_l), Ok(lim_hh), Ok(lim_ll), Ok(mut cv_lim_h), Ok(mut cv_lim_l), Ok(cv_lim_hh), Ok(cv_lim_ll), Ok(mut mv_weights), Ok(dv_lim_h), Ok(dv_lim_l), Ok(mode_vec)) => {
                    consecutive_missed_cycles = 0;

                    // Hot-read live Online Calculations config JSON if updated by Engineer/Admin in HMI
                    if let Ok(raw_calc_cfg) = opc_interface::read_string(&session, &node_calc_config).await {
                        if !raw_calc_cfg.trim().is_empty() && raw_calc_cfg != last_calc_cfg_json {
                            if let Ok(parsed) = serde_json::from_str::<Vec<config::CalcRule>>(&raw_calc_cfg) {
                                let n_rules = parsed.len();
                                calc_engine = calcs::CalcEngine::new(parsed.clone());
                                calc_scratch_nodes.clear();
                                for rule in &parsed {
                                    if rule.target_kind == config::CalcTargetKind::Scratch {
                                        let tag = rule.clean_target_tag();
                                        if !tag.is_empty() {
                                            calc_scratch_nodes.entry(tag.clone()).or_insert_with(|| {
                                                NodeId::new(ns, format!("{}:Calc:{}", sys_node_base, tag))
                                            });
                                        }
                                    }
                                }
                                last_calc_cfg_json = raw_calc_cfg;
                                if calc_engine.is_empty() {
                                    let _ = opc_interface::write_string(&session, &node_calc_status, "[]").await;
                                }
                                println!("[{}] Updated live Calculations configuration ({} rules)", engine_id, n_rules);
                            }
                        }
                    }

                    // -1. PRE-SOLVE ONLINE CALCULATIONS (Derived CV PVs, Dynamic Limits, Economics & Scratch)
                    let mut calc_ctx = calcs::CalcContext::default();
                    if !calc_engine.is_empty() {
                        for (i, cv) in model.variables.cvs.iter().enumerate() {
                            if let Some(&v) = pvs.get(i) { calc_ctx.insert_tag_field(&cv.name, "PV", v); }
                            if let Some(&v) = cv_lim_l.get(i) { calc_ctx.insert_tag_field(&cv.name, "LowLimit", v); }
                            if let Some(&v) = cv_lim_h.get(i) { calc_ctx.insert_tag_field(&cv.name, "HighLimit", v); }
                            if let Some(&v) = live_cv_rk_hi.get(i) { calc_ctx.insert_tag_field(&cv.name, "RankHigh", v as f64); }
                            if let Some(&v) = live_cv_rk_lo.get(i) { calc_ctx.insert_tag_field(&cv.name, "RankLow", v as f64); }
                        }
                        for (i, mv) in model.variables.mvs.iter().enumerate() {
                            if let Some(&v) = current_mvs.get(i) { calc_ctx.insert_tag_field(&mv.name, "SP", v); }
                            if let Some(v) = mv_pvs_opt.as_ref().and_then(|arr| arr.get(i).copied()) {
                                calc_ctx.insert_tag_field(&mv.name, "PV", v);
                            }
                            if let Some(v) = mv_ops_opt.as_ref().and_then(|arr| arr.get(i).copied()) {
                                calc_ctx.insert_tag_field(&mv.name, "OP", v);
                            }
                            if let Some(&v) = mv_modes.get(i) { calc_ctx.insert_tag_field(&mv.name, "Mode", v); }
                            if let Some(&v) = lim_l.get(i) { calc_ctx.insert_tag_field(&mv.name, "LowLimit", v); }
                            if let Some(&v) = lim_h.get(i) { calc_ctx.insert_tag_field(&mv.name, "HighLimit", v); }
                            if let Some(&v) = live_mv_lp_cost.get(i) { calc_ctx.insert_tag_field(&mv.name, "LpCost", v); }
                            if let Some(&v) = mv_target_values.get(i) { calc_ctx.insert_tag_field(&mv.name, "Target", v); }
                            if let Some(&v) = mv_weights.get(i) { calc_ctx.insert_tag_field(&mv.name, "Weight", v); }
                            if let Some(&v) = live_mv_max_up.get(i) { calc_ctx.insert_tag_field(&mv.name, "MaxUp", v); }
                            if let Some(&v) = live_mv_max_dn.get(i) { calc_ctx.insert_tag_field(&mv.name, "MaxDn", v); }
                            calc_ctx.insert_tag_field(&mv.name, "Enabled", if mv_enabled_flags.get(i).copied().unwrap_or(true) { 1.0 } else { 0.0 });
                        }
                        for (i, dv) in model.variables.dvs.iter().enumerate() {
                            if let Some(&v) = current_dvs.get(i) { calc_ctx.insert_tag_field(&dv.name, "PV", v); }
                        }
                        for (i, perm) in model.permissive_tags.iter().enumerate() {
                            if let Some(v) = permissive_vals.get(i).copied().flatten() {
                                calc_ctx.insert(format!("Perm:{}", perm.name), v);
                                calc_ctx.insert_tag_field(&perm.name, "Value", v);
                            }
                        }
                        for (i, ue) in model.user_entries.iter().enumerate() {
                            if let Some(&v) = user_entry_vals.get(i) {
                                calc_ctx.insert(format!("UE:{}", ue.clean_name()), v);
                                calc_ctx.insert(format!("UE:{}", ue.name.trim()), v);
                            }
                        }

                        let pre_out = calc_engine.evaluate_phase(config::CalcPhase::PreSolve, &mut calc_ctx);
                        let mut cv_tuning_dirty = false;
                        let mut mv_tuning_dirty = false;
                        for asgn in pre_out.assignments {
                            match asgn.target_kind {
                                config::CalcTargetKind::Scratch => {
                                    if let Some(node) = calc_scratch_nodes.get(&asgn.target_tag) {
                                        let _ = opc_interface::write_single(&session, node, asgn.value).await;
                                    }
                                }
                                config::CalcTargetKind::CvPv => {
                                    if let Some(i) = model.variables.cvs.iter().position(|c| c.name == asgn.target_tag) {
                                        pvs[i] = asgn.value;
                                        let _ = opc_interface::write_single(&session, &pv_nodes[i], asgn.value).await;
                                    }
                                }
                                config::CalcTargetKind::CvLowLimit => {
                                    if let Some(i) = model.variables.cvs.iter().position(|c| c.name == asgn.target_tag) {
                                        let clamped = asgn.value.clamp(cv_lim_ll[i], cv_lim_hh[i]).min(cv_lim_h[i]);
                                        cv_lim_l[i] = clamped;
                                        let _ = opc_interface::write_single(&session, &cv_low_nodes[i], clamped).await;
                                    }
                                }
                                config::CalcTargetKind::CvHighLimit => {
                                    if let Some(i) = model.variables.cvs.iter().position(|c| c.name == asgn.target_tag) {
                                        let clamped = asgn.value.clamp(cv_lim_ll[i], cv_lim_hh[i]).max(cv_lim_l[i]);
                                        cv_lim_h[i] = clamped;
                                        let _ = opc_interface::write_single(&session, &cv_high_nodes[i], clamped).await;
                                    }
                                }
                                config::CalcTargetKind::CvRankHigh => {
                                    if let Some(i) = model.variables.cvs.iter().position(|c| c.name == asgn.target_tag) {
                                        live_cv_rk_hi[i] = (asgn.value.round() as i64).clamp(1, 9999) as u32;
                                        cv_tuning_dirty = true;
                                    }
                                }
                                config::CalcTargetKind::CvRankLow => {
                                    if let Some(i) = model.variables.cvs.iter().position(|c| c.name == asgn.target_tag) {
                                        live_cv_rk_lo[i] = (asgn.value.round() as i64).clamp(1, 9999) as u32;
                                        cv_tuning_dirty = true;
                                    }
                                }
                                config::CalcTargetKind::MvLowLimit => {
                                    if let Some(i) = model.variables.mvs.iter().position(|m| m.name == asgn.target_tag) {
                                        let clamped = asgn.value.clamp(lim_ll[i], lim_hh[i]).min(lim_h[i]);
                                        lim_l[i] = clamped;
                                        let _ = opc_interface::write_single(&session, &mv_low_nodes[i], clamped).await;
                                    }
                                }
                                config::CalcTargetKind::MvHighLimit => {
                                    if let Some(i) = model.variables.mvs.iter().position(|m| m.name == asgn.target_tag) {
                                        let clamped = asgn.value.clamp(lim_ll[i], lim_hh[i]).max(lim_l[i]);
                                        lim_h[i] = clamped;
                                        let _ = opc_interface::write_single(&session, &mv_high_nodes[i], clamped).await;
                                    }
                                }
                                config::CalcTargetKind::MvLpCost => {
                                    if let Some(i) = model.variables.mvs.iter().position(|m| m.name == asgn.target_tag) {
                                        live_mv_lp_cost[i] = asgn.value;
                                        mv_tuning_dirty = true;
                                    }
                                }
                                config::CalcTargetKind::MvTarget => {
                                    if let Some(i) = model.variables.mvs.iter().position(|m| m.name == asgn.target_tag) {
                                        mv_target_values[i] = asgn.value.clamp(lim_l[i], lim_h[i]);
                                    }
                                }
                                config::CalcTargetKind::MvWeight => {
                                    if let Some(i) = model.variables.mvs.iter().position(|m| m.name == asgn.target_tag) {
                                        mv_weights[i] = asgn.value.max(0.0);
                                    }
                                }
                                config::CalcTargetKind::MvMaxUp => {
                                    if let Some(i) = model.variables.mvs.iter().position(|m| m.name == asgn.target_tag) {
                                        live_mv_max_up[i] = asgn.value.abs();
                                        mv_tuning_dirty = true;
                                    }
                                }
                                config::CalcTargetKind::MvMaxDn => {
                                    if let Some(i) = model.variables.mvs.iter().position(|m| m.name == asgn.target_tag) {
                                        live_mv_max_dn[i] = asgn.value.abs();
                                        mv_tuning_dirty = true;
                                    }
                                }
                                config::CalcTargetKind::MvEnabled => {
                                    if let Some(i) = model.variables.mvs.iter().position(|m| m.name == asgn.target_tag) {
                                        mv_enabled_flags[i] = asgn.value > 0.5;
                                    }
                                }
                            }
                        }
                        if cv_tuning_dirty {
                            controller.set_live_cv_tuning(
                                &live_cv_rk_hi,
                                &live_cv_rk_lo,
                                &live_cv_ece_hi,
                                &live_cv_ece_lo,
                                &live_cv_dyn_hi,
                                &live_cv_dyn_lo,
                                &live_cv_kf,
                            );
                        }
                        if mv_tuning_dirty {
                            controller.set_live_mv_tuning(
                                &live_mv_lp_cost,
                                &live_mv_max_up,
                                &live_mv_max_dn,
                                &live_mv_max_ss,
                                &live_mv_min_move,
                            );
                        }
                        let _ = opc_interface::write_string(&session, &node_calc_status, &calc_engine.statuses_json()).await;
                    }
                    
                    // 0. PHASE-0 OPERATIONAL INTERLOCKS & PERMISSIVES
                    // Evaluated every scan (even in Mode 0) so HMI always shows live armed/tripped status.
                    let mut il_snap = interlocks::InterlockSnapshot::default();
                    for (i, cv) in model.variables.cvs.iter().enumerate() {
                        il_snap.insert(&cv.name, config::InterlockField::Pv, pvs.get(i).copied());
                    }
                    for (i, mv) in model.variables.mvs.iter().enumerate() {
                        il_snap.insert(&mv.name, config::InterlockField::Sp, current_mvs.get(i).copied());
                        il_snap.insert(
                            &mv.name,
                            config::InterlockField::Pv,
                            mv_pvs_opt.as_ref().and_then(|v| v.get(i).copied()),
                        );
                        il_snap.insert(
                            &mv.name,
                            config::InterlockField::Op,
                            mv_ops_opt.as_ref().and_then(|v| v.get(i).copied()),
                        );
                        il_snap.insert(&mv.name, config::InterlockField::Mode, mv_modes.get(i).copied());
                    }
                    for (i, dv) in model.variables.dvs.iter().enumerate() {
                        il_snap.insert(&dv.name, config::InterlockField::Pv, current_dvs.get(i).copied());
                    }
                    for (i, perm) in model.permissive_tags.iter().enumerate() {
                        let v = permissive_vals.get(i).copied().flatten();
                        il_snap.insert(&perm.name, config::InterlockField::Value, v);
                    }
                    let il_outcome = interlock_engine.evaluate(
                        model.tuning.sample_time,
                        &il_snap,
                        reset_interlocks_req,
                    );
                    let _ = opc_interface::write_int32(
                        &session,
                        &node_active_interlocks,
                        il_outcome.active_count,
                    )
                    .await;
                    let _ = opc_interface::write_string(
                        &session,
                        &node_interlock_status,
                        &il_outcome.statuses_json(),
                    )
                    .await;

                    // 1. DETERMINE MODE
                    // 0 = Off/Idle, 1 = Open Loop/Monitor, 2 = Closed Loop/Engage, 3 = Identify (Engineer-only)
                    let mut operating_mode = mode_vec.first().cloned().unwrap_or(0.0) as i32;
                    let mut interlock_ctrl_reason: Option<String> = None;

                    // Hot-read live AuTHRity Identify config JSON if updated by Engineer/Admin in HMI
                    if let Ok(raw_id_cfg) = opc_interface::read_string(&session, &node_identify_config).await {
                        if !raw_id_cfg.trim().is_empty() && raw_id_cfg != last_identify_cfg_json {
                            if let Ok(parsed) = serde_json::from_str::<config::IdentifyConfig>(&raw_id_cfg) {
                                identify_engine.update_config(parsed, &mv_specs, &cv_specs);
                                last_identify_cfg_json = raw_id_cfg;
                                println!("[{}] Updated live Identify configuration", engine_id);
                            }
                        }
                    }

                    // Controller-scope Phase-0 interlock actions
                    if let Some(reason) = &il_outcome.shed_to_off {
                        if operating_mode != 0 {
                            println!("🚨 INTERLOCK SHED TO OFF: {}", reason);
                            let _ = opc_interface::write_int32(&session, &node_op_mode, 0).await;
                        }
                        if identify_engine.is_active() {
                            identify_engine.stop();
                            controller.clear_mv_excitation_targets();
                        }
                        operating_mode = 0;
                        interlock_ctrl_reason = Some(reason.clone());
                    } else if let Some(reason) = &il_outcome.drop_to_open_loop {
                        if operating_mode == 2 || operating_mode == 3 {
                            println!("⚠️ INTERLOCK DROP TO OPEN LOOP: {}", reason);
                            let _ = opc_interface::write_int32(&session, &node_op_mode, 1).await;
                            if identify_engine.is_active() {
                                identify_engine.stop();
                                controller.clear_mv_excitation_targets();
                            }
                            operating_mode = 1;
                            interlock_ctrl_reason = Some(reason.clone());
                        } else if operating_mode == 1 {
                            interlock_ctrl_reason = Some(reason.clone());
                        }
                    }

                    // Cleanly stop Identify session whenever exiting Mode 3
                    if operating_mode != 3 && identify_engine.is_active() {
                        identify_engine.stop();
                        controller.clear_mv_excitation_targets();
                    }

                    // Log mode changes (not every tick)
                    if operating_mode != last_logged_mode {
                        last_logged_mode = operating_mode;
                        let mode_name = match operating_mode {
                            0 => "Off",
                            1 => "Open Loop",
                            2 => "Closed Loop",
                            3 => "Identify",
                            _ => "Unknown",
                        };
                        println!("[{}] Operating mode → {} ({})", engine_id, mode_name, operating_mode);
                    }

                    // If Idle, skip calculation, reset prediction state, echo SP -> SP_Target bumplessly, and keep heartbeat alive
                    if operating_mode == 0 {
                        controller.reset_state();
                        controller.clear_mv_excitation_targets();
                        let _ = opc_interface::write_string(
                            &session,
                            &node_identify_status,
                            &identify_engine.status_snapshot().to_json(),
                        )
                        .await;
                        for (i, &u_cur) in current_mvs.iter().enumerate() {
                            if mv_has_split_sp_target[i] && u_cur.is_finite() {
                                let _ = opc_interface::write_single(&session, &mv_sp_target_nodes[i], u_cur).await;
                            }
                        }
                        let _ = opc_interface::write_int32(&session, &node_solver_status, 0).await;
                        if let Some(reason) = &interlock_ctrl_reason {
                            let _ = opc_interface::write_string(&session, &node_ctrl_status, "Shed").await;
                            let _ = opc_interface::write_string(&session, &node_why_off, reason).await;
                        } else {
                            let _ = opc_interface::write_string(&session, &node_ctrl_status, "Off").await;
                            let _ = opc_interface::write_string(&session, &node_why_off, "Operator Off (Mode 0)").await;
                        }
                        let _ = opc_interface::write_string(&session, &node_last_run_time, &chrono::Utc::now().to_rfc3339()).await;
                    } else {
                        // === INPUT VALIDATION (Defense in Depth) ===
                        let mut input_valid = true;
                        let mut fault_reason = String::new();
                        
                        // 1. Validate CVs (Process Variables)
                        for (i, &pv) in pvs.iter().enumerate() {
                            let cv = &model.variables.cvs[i];
                            let cv_high_high = cv_lim_hh[i];  // ✅ Dynamic limits from OPC UA
                            let cv_low_low = cv_lim_ll[i];    // ✅ Dynamic limits from OPC UA
                            
                            // Check A: Data corruption (NaN, Inf)
                            if !pv.is_finite() {
                                println!("🔥 CRITICAL: CV '{}' has invalid value: {} (NaN/Inf)", cv.name, pv);
                                println!("   Likely cause: OPC UA communication error or DCS math fault");
                                input_valid = false;
                                break;
                            }
                            
                            // Check B: Validity clamps & physical range violation (sensor failure or new operating window)
                            if let Some(v_lo) = cv.validity_low {
                                if pv < v_lo {
                                    println!("🚨 CRITICAL: CV '{}' below validity low clamp ({:.2} < {:.2})", cv.name, pv, v_lo);
                                    input_valid = false;
                                    break;
                                }
                            }
                            if let Some(v_hi) = cv.validity_high {
                                if pv > v_hi {
                                    println!("🚨 CRITICAL: CV '{}' above validity high clamp ({:.2} > {:.2})", cv.name, pv, v_hi);
                                    input_valid = false;
                                    break;
                                }
                            }
                            if pv > cv_high_high || pv < cv_low_low {
                                println!("🚨 CRITICAL: CV '{}' outside operating range: {:.2}", cv.name, pv);
                                println!("   Current limits: [{:.2}, {:.2}]", cv_low_low, cv_high_high);
                                println!("   Possible causes: Sensor failure, wiring issue, or operating window changed");
                                println!("   Action: Adjust limits via HMI or verify sensor health");
                                input_valid = false;
                                break;
                            }
                        }
                        
                        // 2. Validate MVs (Manipulated Variables - feedback)
                        if input_valid {
                            for (i, &mv) in current_mvs.iter().enumerate() {
                                let mv_cfg = &model.variables.mvs[i];
                                let mv_high_high = lim_hh[i];  // ✅ Dynamic limits from OPC UA
                                let mv_low_low = lim_ll[i];    // ✅ Dynamic limits from OPC UA
                                
                                if !mv.is_finite() {
                                    println!("🔥 CRITICAL: MV '{}' feedback invalid: {} (NaN/Inf)", mv_cfg.name, mv);
                                    println!("   DCS may be sending corrupted data");
                                    input_valid = false;
                                    break;
                                }
                                if let Some(v_lo) = mv_cfg.validity_low {
                                    if mv < v_lo {
                                        println!("🚨 CRITICAL: MV '{}' below validity low clamp ({:.2} < {:.2})", mv_cfg.name, mv, v_lo);
                                        input_valid = false;
                                        break;
                                    }
                                }
                                if let Some(v_hi) = mv_cfg.validity_high {
                                    if mv > v_hi {
                                        println!("🚨 CRITICAL: MV '{}' above validity high clamp ({:.2} > {:.2})", mv_cfg.name, mv, v_hi);
                                        input_valid = false;
                                        break;
                                    }
                                }
                                
                                if mv > mv_high_high || mv < mv_low_low {
                                    println!("⚠️ WARNING: MV '{}' feedback outside limits: {:.2}", mv_cfg.name, mv);
                                    println!("   Current limits: [{:.2}, {:.2}]", mv_low_low, mv_high_high);
                                    println!("   Continuing - bias correction will handle discrepancy");
                                    // Don't fail - MV feedback can be outside limits temporarily
                                }
                            }
                        }
                        
                        // 3. Validate DVs (Disturbance Variables)
                        if input_valid && !current_dvs.is_empty() {
                            for (i, &dv) in current_dvs.iter().enumerate() {
                                let dv_cfg = &model.variables.dvs[i];
                                let dv_high = dv_lim_h.get(i).copied().unwrap_or(dv_cfg.limits.high);  // ✅ Dynamic or fallback
                                let dv_low = dv_lim_l.get(i).copied().unwrap_or(dv_cfg.limits.low);    // ✅ Dynamic or fallback
                                
                                if !dv.is_finite() {
                                    println!("🔥 CRITICAL: DV '{}' has invalid value: {} (NaN/Inf)", dv_cfg.name, dv);
                                    input_valid = false;
                                    break;
                                }
                                if let Some(v_lo) = dv_cfg.validity_low {
                                    if dv < v_lo {
                                        println!("🚨 CRITICAL: DV '{}' below validity low clamp ({:.2} < {:.2})", dv_cfg.name, dv, v_lo);
                                        input_valid = false;
                                        break;
                                    }
                                }
                                if let Some(v_hi) = dv_cfg.validity_high {
                                    if dv > v_hi {
                                        println!("🚨 CRITICAL: DV '{}' above validity high clamp ({:.2} > {:.2})", dv_cfg.name, dv, v_hi);
                                        input_valid = false;
                                        break;
                                    }
                                }
                                
                                // DVs only have low/high limits (not low_low/high_high)
                                if dv_high > dv_low {
                                    if dv > dv_high || dv < dv_low {
                                        println!("⚠️ WARNING: DV '{}' outside expected range: {:.2}", dv_cfg.name, dv);
                                        println!("   Current range: [{:.2}, {:.2}]", dv_low, dv_high);
                                        println!("   Note: DVs are measured disturbances - warning only, control continues");
                                    }
                                }
                            }
                        }
                        
                        // If any input is invalid, skip this scan to prevent solver crash
                        if !input_valid {
                            controller.reset_state();
                            for (i, &u_cur) in current_mvs.iter().enumerate() {
                                if mv_has_split_sp_target[i] && u_cur.is_finite() {
                                    let _ = opc_interface::write_single(&session, &mv_sp_target_nodes[i], u_cur).await;
                                }
                            }
                            if fault_reason.is_empty() {
                                fault_reason = "Invalid CV/MV/DV measurement or validity clamp tripped".to_string();
                            }
                            println!("🛑 SKIPPING control scan due to invalid inputs.");
                            println!("   Controller will retry in {} seconds.", model.tuning.sample_time);
                            let _ = opc_interface::write_int32(&session, &node_solver_status, 99).await; // Status 99 = Input Error
                            let _ = opc_interface::write_string(&session, &node_ctrl_status, "Fault").await;
                            let _ = opc_interface::write_string(&session, &node_why_off, &fault_reason).await;
                            let _ = opc_interface::write_bool(&session, &node_feasible, false).await;
                            let _ = opc_interface::write_string(&session, &node_last_run_time, &chrono::Utc::now().to_rfc3339()).await;
                            
                            // Sleep for sample_time before retrying to avoid flooding terminal
                            let sample_time_duration = Duration::from_secs_f64(model.tuning.sample_time);
                            tokio::time::sleep(sample_time_duration).await;
                            continue; // Skip to next iteration
                        }
                        
                        // === INPUTS VALIDATED - PROCEED WITH CONTROL ===

                        // Apply CV-scope Phase-0 interlocks (`DisableCv` and `FreezeCvBias`)
                        let mut eff_cv_rk_hi = live_cv_rk_hi.clone();
                        let mut eff_cv_rk_lo = live_cv_rk_lo.clone();
                        let mut eff_cv_ece_hi = live_cv_ece_hi.clone();
                        let mut eff_cv_ece_lo = live_cv_ece_lo.clone();
                        let mut eff_cv_dyn_hi = live_cv_dyn_hi.clone();
                        let mut eff_cv_dyn_lo = live_cv_dyn_lo.clone();
                        let mut cv_bias_frozen = vec![false; model.variables.cvs.len()];
                        let mut cv_disabled_by_il = vec![false; model.variables.cvs.len()];
                        for (j, cv_cfg) in model.variables.cvs.iter().enumerate() {
                            if il_outcome.cv_disable.contains_key(&cv_cfg.name) {
                                eff_cv_rk_hi[j] = 9999;
                                eff_cv_rk_lo[j] = 9999;
                                eff_cv_ece_hi[j] = 1e6;
                                eff_cv_ece_lo[j] = 1e6;
                                eff_cv_dyn_hi[j] = 1e6;
                                eff_cv_dyn_lo[j] = 1e6;
                                cv_disabled_by_il[j] = true;
                            }
                            if il_outcome.cv_freeze_bias.contains_key(&cv_cfg.name) {
                                cv_bias_frozen[j] = true;
                            }
                        }
                        if cv_disabled_by_il.iter().any(|&b| b) {
                            controller.set_live_cv_tuning(
                                &eff_cv_rk_hi,
                                &eff_cv_rk_lo,
                                &eff_cv_ece_hi,
                                &eff_cv_ece_lo,
                                &eff_cv_dyn_hi,
                                &eff_cv_dyn_lo,
                                &live_cv_kf,
                            );
                        }
                        controller.set_cv_bias_frozen(&cv_bias_frozen);

                        // Determine per-MV availability & directional anti-windup clamp:
                        //   0. APC-side MV commissioning toggle (`<MV>:Enabled`) & Phase-0 Interlocks (`FreezeMv`/`ClampMvHigh`/`ClampMvLow`)
                        //   1. Native DCS Remote Cascade gating (`Mode == 3`)
                        //   2. Directional PV-SP tracking guard (`mv_pv_tol > 0`): SP > PV + tol -> High clamp (can still move Down!)
                        //   3. DCS valve output saturation (`OP >= 99.5` -> High clamp, `OP <= 0.5` -> Low clamp)
                        let mut mv_available: Vec<bool> = Vec::with_capacity(model.variables.mvs.len());
                        let mut mv_windup: Vec<config::MvWindupStatus> = Vec::with_capacity(model.variables.mvs.len());
                        let mut mv_why_off_reasons: Vec<String> = Vec::with_capacity(model.variables.mvs.len());
                        for (i, mv_cfg) in model.variables.mvs.iter().enumerate() {
                            if !mv_enabled_flags.get(i).copied().unwrap_or(true) {
                                mv_available.push(false);
                                mv_windup.push(config::MvWindupStatus::Both);
                                mv_why_off_reasons.push("Disabled (Out of Service)".to_string());
                                continue;
                            }
                            if let Some(il_reasons) = il_outcome.mv_freeze.get(&mv_cfg.name) {
                                mv_available.push(false);
                                mv_windup.push(config::MvWindupStatus::Both);
                                mv_why_off_reasons.push(il_reasons.join("; "));
                                continue;
                            }
                            let mode_i = mv_modes.get(i).copied().unwrap_or(0.0) as i32;
                            if mode_i != 3 {
                                mv_available.push(false);
                                mv_windup.push(config::MvWindupStatus::Both);
                                mv_why_off_reasons.push(format!("Not RCAS (Mode={})", mode_i));
                                continue;
                            }
                            let mut block_up = false;
                            let mut block_dn = false;
                            let mut reasons: Vec<String> = Vec::new();
                            if let Some(il_hi) = il_outcome.mv_clamp_high.get(&mv_cfg.name) {
                                block_up = true;
                                reasons.extend(il_hi.iter().cloned());
                            }
                            if let Some(il_lo) = il_outcome.mv_clamp_low.get(&mv_cfg.name) {
                                block_dn = true;
                                reasons.extend(il_lo.iter().cloned());
                            }
                            let pv_tol = live_mv_pv_tol.get(i).copied().unwrap_or(mv_cfg.mv_pv_tol).max(0.0);
                            if pv_tol > 0.0 {
                                if let Some(mv_pv) = mv_pvs_opt.as_ref().and_then(|v| v.get(i).copied()) {
                                    let mv_sp = current_mvs[i];
                                    if mv_pv.is_finite() {
                                        if mv_sp - mv_pv > pv_tol {
                                            block_up = true;
                                            reasons.push(format!("Windup High (SP-PV={:.2})", mv_sp - mv_pv));
                                        } else if mv_pv - mv_sp > pv_tol {
                                            block_dn = true;
                                            reasons.push(format!("Windup Low (PV-SP={:.2})", mv_pv - mv_sp));
                                        }
                                    }
                                }
                            }
                            if let Some(op_val) = mv_ops_opt.as_ref().and_then(|v| v.get(i).copied()) {
                                if op_val.is_finite() {
                                    if op_val >= 99.5 {
                                        block_up = true;
                                        reasons.push(format!("Valve Sat High (OP={:.1}%)", op_val));
                                    } else if op_val <= 0.5 && op_val >= 0.0 {
                                        // Only clamp low when OP is an active 0..100% valve reading (ignore 0.0 uninitialized placeholder unless SP != 0)
                                        if current_mvs[i].abs() > 1e-6 && op_val > 0.0 {
                                            block_dn = true;
                                            reasons.push(format!("Valve Sat Low (OP={:.1}%)", op_val));
                                        }
                                    }
                                }
                            }
                            let wu = match (block_up, block_dn) {
                                (false, false) => config::MvWindupStatus::Free,
                                (true, false) => config::MvWindupStatus::High,
                                (false, true) => config::MvWindupStatus::Low,
                                (true, true) => config::MvWindupStatus::Both,
                            };
                            mv_available.push(true);
                            mv_windup.push(wu);
                            if reasons.is_empty() {
                                mv_why_off_reasons.push("OK".to_string());
                            } else {
                                mv_why_off_reasons.push(reasons.join("; "));
                            }
                        }

                        // Watchdog health check: enforce minimum good CVs & active RCAS MVs
                        let good_mvs = mv_available.iter().filter(|&&ok| ok).count() as u32;
                        let good_cvs = pvs.iter().filter(|v| v.is_finite()).count() as u32;
                        let wd = &model.tuning.watchdog;
                        let mut watchdog_shed_reason: Option<String> = None;
                        if (operating_mode == 2 || operating_mode == 3)
                            && (good_cvs < wd.min_good_cvs || good_mvs < wd.min_good_mvs)
                        {
                            let reason = format!(
                                "Watchdog Shed: Good CVs={}/{}, Active RCAS MVs={}/{}",
                                good_cvs, wd.min_good_cvs, good_mvs, wd.min_good_mvs
                            );
                            println!("🚨 {} — switching to OPEN LOOP.", reason);
                            if identify_engine.is_active() {
                                identify_engine.stop();
                                controller.clear_mv_excitation_targets();
                            }
                            operating_mode = 1;
                            let _ = opc_interface::write_int32(&session, &node_op_mode, 1).await;
                            let _ = opc_interface::write_string(&session, &node_ctrl_status, "Shed").await;
                            let _ = opc_interface::write_string(&session, &node_why_off, &reason).await;
                            watchdog_shed_reason = Some(reason);
                        }

                        // AuTHRity Identify (`OperatingMode = 3`): MV test bounds + opt-in CV guards
                        let mut identify_plan_opt: Option<identify::IdentifyScanPlan> = None;
                        let mut identify_completed_this_scan = false;
                        let mut solve_mv_low = lim_l.clone();
                        let mut solve_mv_high = lim_h.clone();
                        let mut solve_cv_low = cv_lim_l.clone();
                        let mut solve_cv_high = cv_lim_h.clone();

                        if operating_mode == 3 && watchdog_shed_reason.is_none() {
                            let id_plan = identify_engine.prepare_scan(
                                model.tuning.sample_time,
                                &current_mvs,
                                &lim_l,
                                &lim_h,
                                &mv_available,
                                &pvs,
                                &cv_lim_l,
                                &cv_lim_h,
                            );
                            if id_plan.completed {
                                println!("✅ [{}] AuTHRity Identify session completed — dropping safely to Open Loop (Mode 1).", engine_id);
                                controller.clear_mv_excitation_targets();
                                operating_mode = 1;
                                identify_completed_this_scan = true;
                                let _ = opc_interface::write_int32(&session, &node_op_mode, 1).await;
                            } else {
                                solve_mv_low = id_plan.eff_mv_low.clone();
                                solve_mv_high = id_plan.eff_mv_high.clone();
                                if id_plan.strategy == config::IdentifyStrategy::ConstrainedSeedModel {
                                    // Enforce ONLY explicitly protected CVs at their wide [guard_low, guard_high]
                                    // so unchecked quality/setpoint CVs never induce MV collinearity!
                                    solve_cv_low = id_plan.eff_cv_low.clone();
                                    solve_cv_high = id_plan.eff_cv_high.clone();
                                    for j in 0..model.variables.cvs.len() {
                                        if !id_plan.protected_cv_mask.get(j).copied().unwrap_or(false) {
                                            eff_cv_rk_hi[j] = 9999;
                                            eff_cv_rk_lo[j] = 9999;
                                            eff_cv_ece_hi[j] = 1e6;
                                            eff_cv_ece_lo[j] = 1e6;
                                            eff_cv_dyn_hi[j] = 1e6;
                                            eff_cv_dyn_lo[j] = 1e6;
                                        }
                                    }
                                    controller.set_live_cv_tuning(
                                        &eff_cv_rk_hi,
                                        &eff_cv_rk_lo,
                                        &eff_cv_ece_hi,
                                        &eff_cv_ece_lo,
                                        &eff_cv_dyn_hi,
                                        &eff_cv_dyn_lo,
                                        &live_cv_kf,
                                    );
                                    controller.set_mv_excitation_targets(
                                        &id_plan.dmc_target_overrides,
                                        id_plan.excitation_weight,
                                    );
                                } else {
                                    controller.clear_mv_excitation_targets();
                                }
                                identify_plan_opt = Some(id_plan);
                            }
                        } else {
                            controller.clear_mv_excitation_targets();
                        }

                        // B. SOLVE
                        let solve_start = tokio::time::Instant::now();
                        
                        let dmc_result = controller.next_move_with_windup(
                            &pvs, 
                            &current_mvs,
                            &current_dvs,
                            &mv_target_values,
                            &solve_mv_low,  // MV lower limits (intersected with test_low in Identify)
                            &solve_mv_high, // MV upper limits (intersected with test_high in Identify)
                            &solve_cv_low,  // CV lower limits (protected guard_low in Constrained Identify)
                            &solve_cv_high, // CV upper limits (protected guard_high in Constrained Identify)
                            &mv_weights,    // Dynamic MV weights from OPC UA
                            &mv_available,  // Freeze non-RCAS MVs inside QP
                            &mv_windup,     // Directional anti-windup clamp (Free/High/Low/Both)
                            operating_mode == 2 || operating_mode == 3  // Commit open-loop state in Closed Loop & Identify
                        );

                        // Calc Execution Time
                        let exec_ms = solve_start.elapsed().as_secs_f64() * 1000.0;
                        
                        // Write System Stats
                        let _ = opc_interface::write_single(&session, &node_exec_time, exec_ms).await;
                        
                        // Map solver status to numeric code
                        let status_code: i32 = match dmc_result.status {
                            clarabel::solver::SolverStatus::Solved => 0,
                            clarabel::solver::SolverStatus::AlmostSolved => 1,
                            clarabel::solver::SolverStatus::PrimalInfeasible => 2,
                            clarabel::solver::SolverStatus::DualInfeasible => 3,
                            clarabel::solver::SolverStatus::MaxIterations => 4,
                            clarabel::solver::SolverStatus::MaxTime => 5,
                            _ => 99,
                        };
                        let _ = opc_interface::write_int32(&session, &node_solver_status, status_code).await;

                        // ✅ CHECK SOLVER STATUS - Only write if solved successfully
                        if status_code >= 2 {
                            // SOLVER FAILED - Increment failure counter
                            consecutive_failures += 1;
                            
                            let status_name = match status_code {
                                2 => "PrimalInfeasible (constraints conflict)",
                                3 => "DualInfeasible (unbounded)",
                                4 => "MaxIterations (timeout)",
                                5 => "MaxTime (timeout)",
                                _ => "Unknown error",
                            };
                            
                            println!("⚠️ Solver failed: {} (status code {})", status_name, status_code);
                            println!("   Consecutive failures: {}", consecutive_failures);
                            println!("   Action: Skipping all MV writes - last values preserved.");
                            
                            // CRITICAL STOP: Too many failures (honoring configured Watchdog max_solver_failures)
                            let wd_idle_limit = model.tuning.watchdog.max_solver_failures.max(1).min(MAX_FAILURES_BEFORE_IDLE);
                            if consecutive_failures >= wd_idle_limit {
                                println!("🔴 CRITICAL: {} consecutive solver failures!", consecutive_failures);
                                println!("   Auto-switching to IDLE mode (Mode 0).");
                                println!("   Reason: Model or constraints likely invalid.");
                                println!("   Operator action required: Review model, constraints, or operating conditions.");
                                let _ = opc_interface::write_int32(&session, &node_op_mode, 0).await;
                            }
                            // SAFETY MODE: Multiple failures - switch to MONITOR
                            else if consecutive_failures >= MAX_FAILURES_BEFORE_MONITOR
                                && (operating_mode == 2 || operating_mode == 3)
                            {
                                if identify_engine.is_active() {
                                    identify_engine.stop();
                                    controller.clear_mv_excitation_targets();
                                }
                                println!("🚨 {} consecutive failures while active.", consecutive_failures);
                                println!("   Auto-switching to MONITOR mode (Mode 1).");
                                println!("   Reason: Allows solver to stabilize without sending commands.");
                                println!("   Solver will continue calculating - operator can re-engage when status recovers.");
                                let _ = opc_interface::write_int32(&session, &node_op_mode, 1).await;
                            }
                            
                            let _ = opc_interface::write_string(&session, &node_ctrl_status, "Fault").await;
                            let _ = opc_interface::write_string(&session, &node_why_off, &format!("Solver Failed: {}", status_name)).await;
                            let _ = opc_interface::write_bool(&session, &node_feasible, false).await;
                            let _ = opc_interface::write_string(&session, &node_last_run_time, &chrono::Utc::now().to_rfc3339()).await;
                            for (i, &u_cur) in current_mvs.iter().enumerate() {
                                if mv_has_split_sp_target[i] && u_cur.is_finite() {
                                    let _ = opc_interface::write_single(&session, &mv_sp_target_nodes[i], u_cur).await;
                                }
                            }

                            // Skip visualization and MV writes to preserve last good state
                            continue;
                        } else {
                            // SOLVER SUCCEEDED - Reset failure counter
                            if consecutive_failures > 0 {
                                println!("✅ Solver recovered after {} failure(s).", consecutive_failures);
                                consecutive_failures = 0;
                            }

                            // Periodic alive confirmation (every 60 ticks)
                            tick_count += 1;
                            if tick_count % 60 == 1 {
                                let mode_str = match operating_mode {
                                    3 => "Identify",
                                    2 => "Engage",
                                    _ => "Monitor",
                                };
                                println!("[Tick {}] {} | Solve: {}ms", tick_count, mode_str, exec_ms as i32);
                            }
                        }

                        let mut delta_mvs = dmc_result.next_move;

                        // Post-solve Identify feedback & Open-Loop / cold-start direct MV stepping
                        if operating_mode == 3 {
                            if let Some(ref id_plan) = identify_plan_opt {
                                identify_engine.post_solve_feedback(
                                    &dmc_result.mv_ss_targets,
                                    &current_mvs,
                                    &id_plan.eff_mv_low,
                                    &id_plan.eff_mv_high,
                                );
                                for i in 0..delta_mvs.len() {
                                    if id_plan.strategy == config::IdentifyStrategy::OpenLoopBounded {
                                        // Pure uncorrelated stepping: zero seed-model moves on unselected MVs!
                                        delta_mvs[i] = 0.0;
                                    }
                                    if let Some(direct_tgt) = id_plan.direct_targets.get(i).copied().flatten() {
                                        if mv_available[i] {
                                            let max_up = live_mv_max_up.get(i).copied().unwrap_or(model.variables.mvs[i].effective_max_move_up()).abs();
                                            let max_dn = live_mv_max_dn.get(i).copied().unwrap_or(model.variables.mvs[i].effective_max_move_down()).abs();
                                            let mut d = (direct_tgt - current_mvs[i]).clamp(-max_dn, max_up);
                                            match mv_windup[i] {
                                                config::MvWindupStatus::High => d = d.min(0.0),
                                                config::MvWindupStatus::Low => d = d.max(0.0),
                                                config::MvWindupStatus::Both => d = 0.0,
                                                config::MvWindupStatus::Free => {}
                                            }
                                            let elo = id_plan.eff_mv_low[i];
                                            let ehi = id_plan.eff_mv_high[i];
                                            let u_next = (current_mvs[i] + d).clamp(elo, ehi);
                                            delta_mvs[i] = u_next - current_mvs[i];
                                        }
                                    }
                                }
                            }
                        }
                        let _ = opc_interface::write_string(
                            &session,
                            &node_identify_status,
                            &identify_engine.status_snapshot().to_json(),
                        )
                        .await;

                        // --- D. WRITE MV FUTURE PLAN & STEADY STATE ---
                        // Publish the full expanded trajectory across P scans (applying blocked moves
                        // over `plan_steps` ~75% of P, then holding flat to P) so HMI graphs align
                        // 1:1 with the CV prediction horizon instead of truncating at M blocks.
                        let p_horizon_mv = model.tuning.prediction_horizon as usize;
                        let num_mv = model.variables.mvs.len();
                        let plan_steps = if num_mv > 0 {
                            dmc_result.future_plan.len() / num_mv
                        } else {
                            0
                        };
                        
                        for (i, _mv) in model.variables.mvs.iter().enumerate() {
                            let u_current = current_mvs[i];
                            let mut plan_absolute = Vec::with_capacity(p_horizon_mv);
                            let mut running_val = u_current;
                            
                            for step in 0..p_horizon_mv {
                                if step < plan_steps {
                                    let idx = (step * num_mv) + i;
                                    running_val += dmc_result.future_plan[idx];
                                }
                                plan_absolute.push(running_val.clamp(lim_l[i], lim_h[i]));
                            }
                            
                            // Write future plan visualization
                            let _ = opc_interface::write_array(&session, &mv_plan_nodes[i], plan_absolute.clone()).await;
                            
                            // Write MV steady state (Stage 1 LP optimal target, clamped to limits)
                            let ss_mv = dmc_result
                                .mv_ss_targets
                                .get(i)
                                .copied()
                                .or_else(|| plan_absolute.last().copied());
                            if let Some(last_mv) = ss_mv {
                                let _ = opc_interface::write_single(&session, &mv_steadystate_nodes[i], last_mv.clamp(lim_l[i], lim_h[i])).await;
                            }
                            
                            // Write last move delta (in Engage or Identify mode)
                            if operating_mode == 2 || operating_mode == 3 {
                                let _ = opc_interface::write_single(&session, &mv_lastmove_nodes[i], delta_mvs[i]).await;
                            }
                        }

                        // --- E. WRITE MV SETPOINTS (MODE & LIMIT CHECKING) ---
                        for (i, delta) in delta_mvs.iter().enumerate() {
                            let u_current = current_mvs[i];
                            let u_proposed = u_current + delta;

                            // 1. Check MV Availability (Native DCS RCAS == 3 and anti-windup ok)
                            // DCS owns SP when not in RCAS; echo SP -> SP_Target for bumpless transfer into RCAS.
                            // Non-RCAS or wound-up MVs are already frozen at Δu=0 inside the QP.
                            if !mv_available[i] {
                                let _ = opc_interface::write_string(&session, &mv_why_off_nodes[i], &mv_why_off_reasons[i]).await;
                                if mv_has_split_sp_target[i] && u_current.is_finite() {
                                    let _ = opc_interface::write_single(&session, &mv_sp_target_nodes[i], u_current).await;
                                }
                                continue;
                            }

                            // 2. Safety Limit Check
                            if u_proposed > lim_hh[i] || u_proposed < lim_ll[i] {
                                println!("🚨 SAFETY TRIP: {} requested {:.2} (Limits: {:.2}/{:.2})", 
                                    model.variables.mvs[i].name, u_proposed, lim_ll[i], lim_hh[i]);
                                let _ = opc_interface::write_string(&session, &mv_why_off_nodes[i], "Safety Trip (LL/HH)").await;
                                if mv_has_split_sp_target[i] && u_current.is_finite() {
                                    let _ = opc_interface::write_single(&session, &mv_sp_target_nodes[i], u_current).await;
                                }
                                continue; 
                            }

                            let _ = opc_interface::write_string(&session, &mv_why_off_nodes[i], &mv_why_off_reasons[i]).await;

                            // 3. WRITE MV TARGET (ONLY IN MODE 2 OR MODE 3 AND RCAS; otherwise echo live SP bumplessly)
                            if (operating_mode == 2 || operating_mode == 3) && watchdog_shed_reason.is_none() {
                                let _ = opc_interface::write_single(&session, &mv_sp_target_nodes[i], u_proposed).await;
                                println!("   → {}: {:.2} (Δ{:+.3})", model.variables.mvs[i].name, u_proposed, delta);
                            } else if mv_has_split_sp_target[i] && u_current.is_finite() {
                                let _ = opc_interface::write_single(&session, &mv_sp_target_nodes[i], u_current).await;
                            }
                        }

                        // --- F. WRITE CV PREDICTIONS, BIAS, STEADY STATE & DIAGNOSTIC STATUS ---
                        let p_horizon = model.tuning.prediction_horizon as usize;
                        let num_cv = model.variables.cvs.len();
                        let mut active_constraints: i32 = 0;

                        for (j, _cv) in model.variables.cvs.iter().enumerate() {
                            let mut cv_trajectory = Vec::with_capacity(p_horizon);
                            for step in 0..p_horizon {
                                let idx = (step * num_cv) + j;
                                cv_trajectory.push(dmc_result.predicted_pvs[idx]);
                            }
                            
                            // Write prediction trajectory
                            let _ = opc_interface::write_array(&session, &cv_pred_nodes[j], cv_trajectory.clone()).await;
                            
                            // Write CV steady state (Stage 1 LP optimal target)
                            let ss_cv = dmc_result
                                .cv_ss_targets
                                .get(j)
                                .copied()
                                .or_else(|| cv_trajectory.last().copied());
                            if let Some(last_cv) = ss_cv {
                                let _ = opc_interface::write_single(&session, &cv_steadystate_nodes[j], last_cv).await;
                            }
                            
                            // Write CV bias correction value
                            let _ = opc_interface::write_single(&session, &cv_bias_nodes[j], dmc_result.cv_bias[j]).await;

                            // Compute & publish CV diagnostic status
                            let cv_ss_val = ss_cv.unwrap_or(pvs[j]);
                            let tol = ((cv_lim_h[j] - cv_lim_l[j]).abs() * 2.5e-3).max(1e-3);
                            let cv_status = if cv_disabled_by_il[j] {
                                "InterlockDisabled"
                            } else if cv_bias_frozen[j] {
                                "BiasFrozen"
                            } else if cv_ss_val > cv_lim_h[j] + tol {
                                active_constraints += 1;
                                "HighViolation"
                            } else if cv_ss_val < cv_lim_l[j] - tol {
                                active_constraints += 1;
                                "LowViolation"
                            } else if (cv_ss_val - cv_lim_h[j]).abs() <= tol {
                                active_constraints += 1;
                                "HighLimit"
                            } else if (cv_ss_val - cv_lim_l[j]).abs() <= tol {
                                active_constraints += 1;
                                "LowLimit"
                            } else {
                                "Normal"
                            };
                            let _ = opc_interface::write_string(&session, &cv_status_nodes[j], cv_status).await;
                        }
                        for i in 0..num_mv {
                            if let Some(&mv_ss) = dmc_result.mv_ss_targets.get(i) {
                                let tol = ((lim_h[i] - lim_l[i]).abs() * 1e-3).max(1e-4);
                                if (mv_ss - lim_h[i]).abs() <= tol || (mv_ss - lim_l[i]).abs() <= tol {
                                    active_constraints += 1;
                                }
                            }
                        }

                        // Write objective function & Controller System Diagnostics
                        let _ = opc_interface::write_single(&session, &node_objective_function, dmc_result.objective_value).await;
                        let _ = opc_interface::write_bool(&session, &node_feasible, true).await;
                        let _ = opc_interface::write_int32(&session, &node_active_constraints, active_constraints).await;
                        let _ = opc_interface::write_string(&session, &node_last_run_time, &chrono::Utc::now().to_rfc3339()).await;

                        // POST-SOLVE ONLINE CALCULATIONS (KPIs & Auxiliary Outputs)
                        if !calc_engine.is_empty() {
                            for (j, cv) in model.variables.cvs.iter().enumerate() {
                                if let Some(&v) = dmc_result.cv_ss_targets.get(j) {
                                    calc_ctx.insert_tag_field(&cv.name, "SteadyState", v);
                                }
                                if let Some(&v) = dmc_result.cv_bias.get(j) {
                                    calc_ctx.insert_tag_field(&cv.name, "Bias", v);
                                }
                            }
                            for (i, mv) in model.variables.mvs.iter().enumerate() {
                                if let Some(&v) = dmc_result.mv_ss_targets.get(i) {
                                    calc_ctx.insert_tag_field(&mv.name, "SteadyState", v);
                                }
                                if let Some(&d) = delta_mvs.get(i) {
                                    calc_ctx.insert_tag_field(&mv.name, "LastMove", d);
                                    calc_ctx.insert_tag_field(&mv.name, "SP_Target", current_mvs[i] + d);
                                }
                            }
                            calc_ctx.insert("SYS:ObjectiveFunction", dmc_result.objective_value);
                            calc_ctx.insert("SYS:ActiveConstraints", active_constraints as f64);
                            calc_ctx.insert("SYS:Feasible", 1.0);
                            let post_out = calc_engine.evaluate_phase(config::CalcPhase::PostSolve, &mut calc_ctx);
                            for asgn in post_out.assignments {
                                if asgn.target_kind == config::CalcTargetKind::Scratch {
                                    if let Some(node) = calc_scratch_nodes.get(&asgn.target_tag) {
                                        let _ = opc_interface::write_single(&session, node, asgn.value).await;
                                    }
                                }
                            }
                            let _ = opc_interface::write_string(&session, &node_calc_status, &calc_engine.statuses_json()).await;
                        }
                        if watchdog_shed_reason.is_none() {
                            if let Some(reason) = &interlock_ctrl_reason {
                                let _ = opc_interface::write_string(&session, &node_ctrl_status, "Shed").await;
                                let _ = opc_interface::write_string(&session, &node_why_off, reason).await;
                            } else if operating_mode == 3 {
                                let snap = identify_engine.status_snapshot();
                                let _ = opc_interface::write_string(&session, &node_ctrl_status, "Identify").await;
                                let _ = opc_interface::write_string(&session, &node_why_off, &snap.summary).await;
                            } else if operating_mode == 2 {
                                let _ = opc_interface::write_string(&session, &node_ctrl_status, "Active").await;
                                let _ = opc_interface::write_string(&session, &node_why_off, "OK").await;
                            } else if identify_completed_this_scan {
                                let _ = opc_interface::write_string(&session, &node_ctrl_status, "Monitor").await;
                                let _ = opc_interface::write_string(&session, &node_why_off, "Identify Completed").await;
                            } else {
                                let _ = opc_interface::write_string(&session, &node_ctrl_status, "Monitor").await;
                                let _ = opc_interface::write_string(&session, &node_why_off, "Monitor Mode (Mode 1)").await;
                            }
                        }
                    }
                }
                _ => {
                    controller.reset_state();
                    consecutive_missed_cycles += 1;
                    let max_missed = model.tuning.watchdog.max_missed_cycles.max(1);
                    println!(
                        "⚠️ Communication Error: Failed to read tags (missed cycle {}/{}).",
                        consecutive_missed_cycles, max_missed
                    );
                    if consecutive_missed_cycles >= max_missed {
                        let reason = format!(
                            "Watchdog: {} consecutive missed scan cycles",
                            consecutive_missed_cycles
                        );
                        println!("🔴 {} — shedding to OFF (Mode 0) and reconnecting.", reason);
                        let _ = opc_interface::write_int32(&session, &node_op_mode, 0).await;
                        let _ = opc_interface::write_string(&session, &node_ctrl_status, "Fault").await;
                        let _ = opc_interface::write_string(&session, &node_why_off, &reason).await;
                        break; // Trigger Reconnect
                    }
                }
            }

            // ✅ SYSTEM HEARTBEAT (Honors configured `watchdog.heartbeat_sec` even on long scan cycles!)
            if last_heartbeat.elapsed() >= heartbeat_period {
                heartbeat_counter += 1;
                let _ = opc_interface::write_int32(&session, &node_heartbeat, heartbeat_counter as i32).await;
                last_heartbeat = tokio::time::Instant::now();
            }

            // D. SLEEP (Countdown Loop + Periodic Heartbeat)
            let target_tick = Duration::from_secs_f64(model.tuning.sample_time.max(0.1));
            
            loop {
                let elapsed = tick_start.elapsed();
                if elapsed >= target_tick {
                    break; // Time is up! Start next run.
                }

                if last_heartbeat.elapsed() >= heartbeat_period {
                    heartbeat_counter += 1;
                    let _ = opc_interface::write_int32(&session, &node_heartbeat, heartbeat_counter as i32).await;
                    last_heartbeat = tokio::time::Instant::now();
                }

                let remaining = target_tick - elapsed;
                
                // Write Time Remaining (e.g., 19.0, 18.0... 0.5)
                // We ignore errors here because missing a timer update isn't critical
                let _ = opc_interface::write_single(
                    &session, 
                    &node_next_run, 
                    remaining.as_secs_f64()
                ).await;

                // Logic: Sleep for 1 second, OR the remaining time if < 1s
                let sleep_step = if remaining.as_secs() > 0 {
                    Duration::from_secs(1)
                } else {
                    remaining // Precise sleep for the final milliseconds
                };

                if sleep_or_shutdown(
                    sleep_step,
                    &shutdown_flag,
                    &shutdown_notify,
                    args.stop_file.as_deref(),
                )
                .await
                {
                    perform_graceful_shutdown(
                        &session,
                        &mv_nodes,
                        &mv_sp_target_nodes,
                        &mv_has_split_sp_target,
                        &node_op_mode,
                        &node_ctrl_status,
                        &node_why_off,
                        &node_next_run,
                        &node_config_status,
                        args.stop_file.as_deref(),
                    )
                    .await;
                    return Ok(());
                }
            }
        }

        println!("⏳ Waiting 5s before reconnecting...");
        if sleep_or_shutdown(
            Duration::from_secs(5),
            &shutdown_flag,
            &shutdown_notify,
            args.stop_file.as_deref(),
        )
        .await
        {
            if let Some(p) = args.stop_file.as_deref() {
                let _ = std::fs::remove_file(p);
            }
            println!("🛑 Shutdown requested during reconnect backoff. Exiting cleanly.");
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vp_pass_balancing_model_loads_and_solves() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../controller_host/models/VP_PassBalancing/VP_PassBalancing.json"
        );
        let (model, mut ctrl) =
            load_model_and_controller(path).expect("VP_PassBalancing.json must load cleanly");
        assert_eq!(model.variables.cvs.len(), 7);
        assert_eq!(model.variables.mvs.len(), 6);
        assert_eq!(model.variables.dvs.len(), 0);
        assert_eq!(model.tuning.prediction_horizon, 30);

        // Simulate a 2°C hotter Pass 1 and -2°C cooler Pass 6; controller should raise FC1_Bias and lower FC6_Bias while keeping Sum_Bias ≈ 0
        let pvs = vec![2.0, 0.0, 0.0, 0.0, 0.0, -2.0, 0.0];
        let mvs = vec![0.0; 6];
        let dvs: Vec<f64> = vec![];
        let mv_targets = vec![0.0; 6];
        let mv_min = vec![-15.0; 6];
        let mv_max = vec![15.0; 6];
        let cv_min = vec![0.0; 7];
        let cv_max = vec![0.0; 7];
        let mv_weights = vec![0.5; 6];

        let res = ctrl.next_move(
            &pvs,
            &mvs,
            &dvs,
            &mv_targets,
            &mv_min,
            &mv_max,
            &cv_min,
            &cv_max,
            &mv_weights,
            true,
        );
        assert_eq!(res.next_move.len(), 6);
        assert!(res.next_move[0] > 0.0, "Hot Pass 1 should increase FC1_Bias: {:?}", res.next_move);
        assert!(res.next_move[5] < 0.0, "Cold Pass 6 should decrease FC6_Bias: {:?}", res.next_move);
        let sum_moves: f64 = res.next_move.iter().sum();
        assert!(sum_moves.abs() < 0.25, "Sum_Bias constraint should keep net bias move near 0: {}", sum_moves);
    }

    #[test]
    fn vp_splitter_model_loads_and_executes_floating_pressure_optimization() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../controller_host/models/VP_Splitter/VP_Splitter.json"
        );
        let (model, mut ctrl) =
            load_model_and_controller(path).expect("VP_Splitter.json must load cleanly");
        assert_eq!(model.variables.cvs.len(), 9);
        assert_eq!(model.variables.mvs.len(), 5);
        assert_eq!(model.variables.dvs.len(), 1);
        assert_eq!(model.tuning.prediction_horizon, 360);
        assert!((model.tuning.sample_time - 20.0).abs() < 1e-6);
        assert!(model.variables.cvs[4].is_integrating, "LI_DRUM_PV must be integrating");

        // Nominal operating point inside all CV limits (AI_TOP_C4 ~2.0%, AI_BTM_C3 ~2.0%, DP ~24 kPa, PC_TOP_OP ~52%)
        let pvs = vec![2.0, 2.0, 50.0, 90.0, 50.0, 24.0, 52.0, 55.0, 52.0];
        let mvs = vec![125.0, 175.0, 14.0, 50.0, 100.0];
        let dvs = vec![68.0];
        let mv_targets = mvs.clone();
        let mv_min: Vec<f64> = model.variables.mvs.iter().map(|m| m.limits.low).collect();
        let mv_max: Vec<f64> = model.variables.mvs.iter().map(|m| m.limits.high).collect();
        let cv_min: Vec<f64> = model.variables.cvs.iter().map(|c| c.limits.low).collect();
        let cv_max: Vec<f64> = model.variables.cvs.iter().map(|c| c.limits.high).collect();
        let mv_weights: Vec<f64> = model.variables.mvs.iter().map(|m| m.weight_r).collect();

        let res = ctrl.next_move(
            &pvs,
            &mvs,
            &dvs,
            &mv_targets,
            &mv_min,
            &mv_max,
            &cv_min,
            &cv_max,
            &mv_weights,
            true,
        );
        assert_eq!(res.next_move.len(), 5);
        // Because FC_FEED_SP has strong negative LP cost (-25.0) and lowering PC_TOP_SP improves volatility alpha(P),
        // Stage-1 LP should maximize feed throughput AND float column pressure down!
        assert!(
            res.mv_ss_targets[4] > mvs[4] + 1.0,
            "Expected LP optimizer to maximize feed FC_FEED_SP (ss={} vs init={})",
            res.mv_ss_targets[4],
            mvs[4]
        );
        assert!(
            res.mv_ss_targets[2] < mvs[2] - 0.1,
            "Expected LP optimizer to float pressure PC_TOP_SP down (ss={} vs init={})",
            res.mv_ss_targets[2],
            mvs[2]
        );
    }

    #[test]
    fn vp_heavy_oil_fractionator_loads_and_minimizes_bottoms_duty() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../controller_host/models/VP_HeavyOilFractionator/VP_HeavyOilFractionator.json"
        );
        let (model, mut ctrl) =
            load_model_and_controller(path).expect("VP_HeavyOilFractionator.json must load cleanly");
        assert_eq!(model.variables.cvs.len(), 7);
        assert_eq!(model.variables.mvs.len(), 3);
        assert_eq!(model.variables.dvs.len(), 2);
        assert_eq!(model.tuning.prediction_horizon, 210);
        assert!(model.tuning.move_blocking);

        let pvs = vec![0.0; 7];
        let mvs = vec![0.0; 3];
        let dvs = vec![0.0; 2];
        let mv_targets = vec![0.0; 3];
        let mv_min: Vec<f64> = model.variables.mvs.iter().map(|m| m.limits.low).collect();
        let mv_max: Vec<f64> = model.variables.mvs.iter().map(|m| m.limits.high).collect();
        let cv_min: Vec<f64> = model.variables.cvs.iter().map(|c| c.limits.low).collect();
        let cv_max: Vec<f64> = model.variables.cvs.iter().map(|c| c.limits.high).collect();
        let mv_weights: Vec<f64> = model.variables.mvs.iter().map(|m| m.weight_r).collect();

        let res = ctrl.next_move(
            &pvs,
            &mvs,
            &dvs,
            &mv_targets,
            &mv_min,
            &mv_max,
            &cv_min,
            &cv_max,
            &mv_weights,
            true,
        );
        assert_eq!(res.next_move.len(), 3);
        // Classic Prett & Morari (1987) objective: minimize BTM_REFLUX_SP (+10.0) while respecting
        // TOP_EP_CV, SIDE_EP_CV, and BTM_REFLUX_TEMP_CV >= -0.5!
        assert!(
            res.mv_ss_targets[2] < -0.05,
            "Expected LP optimizer to minimize BTM_REFLUX_SP (ss={})",
            res.mv_ss_targets[2]
        );
        assert!(
            res.cv_ss_targets[6] >= -0.51,
            "Expected BTM_REFLUX_TEMP_CV steady-state to respect -0.5 lower bound (ss={})",
            res.cv_ss_targets[6]
        );
    }

    #[test]
    fn identify_excitation_respects_cv_constraints_and_coordinates_other_mvs() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../controller_host/models/VP_HeavyOilFractionator/VP_HeavyOilFractionator.json"
        );
        let (model, mut ctrl) =
            load_model_and_controller(path).expect("VP_HeavyOilFractionator.json must load cleanly");

        let pvs = vec![0.0; 7];
        let mvs = vec![0.0; 3];
        let dvs = vec![0.0; 2];
        let mv_targets = vec![0.0; 3];
        let mv_min: Vec<f64> = model.variables.mvs.iter().map(|m| m.limits.low).collect();
        let mv_max: Vec<f64> = model.variables.mvs.iter().map(|m| m.limits.high).collect();
        let cv_min: Vec<f64> = model.variables.cvs.iter().map(|c| c.limits.low).collect();
        let cv_max: Vec<f64> = model.variables.cvs.iter().map(|c| c.limits.high).collect();
        let mv_weights: Vec<f64> = model.variables.mvs.iter().map(|m| m.weight_r).collect();

        // Request an aggressive +0.25 step on TOP_DRAW_SP (MV0) while leaving MV1/MV2 passive to coordinate.
        ctrl.set_mv_excitation_targets(&[Some(0.25), None, None], 15.0);
        let res = ctrl.next_move(
            &pvs,
            &mvs,
            &dvs,
            &mv_targets,
            &mv_min,
            &mv_max,
            &cv_min,
            &cv_max,
            &mv_weights,
            true,
        );
        assert!(
            res.mv_ss_targets[0] > 0.05,
            "Expected Identify target to drive TOP_DRAW_SP positively (ss={})",
            res.mv_ss_targets[0]
        );
        // Every active CV steady-state target must remain inside [Low, High] (with small numerical tol)!
        for j in 0..model.variables.cvs.len() {
            assert!(
                res.cv_ss_targets[j] >= cv_min[j] - 0.05 && res.cv_ss_targets[j] <= cv_max[j] + 0.05,
                "CV {} violated bounds during Identify excitation: ss={} vs [{}, {}]",
                model.variables.cvs[j].name,
                res.cv_ss_targets[j],
                cv_min[j],
                cv_max[j]
            );
        }
        // Clear overrides and confirm normal LP optimization resumes
        ctrl.clear_mv_excitation_targets();
        let res_normal = ctrl.next_move(
            &pvs,
            &mvs,
            &dvs,
            &mv_targets,
            &mv_min,
            &mv_max,
            &cv_min,
            &cv_max,
            &mv_weights,
            false,
        );
        assert!(res_normal.mv_ss_targets[2] < -0.05);
    }
}
