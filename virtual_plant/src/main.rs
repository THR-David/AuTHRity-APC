// src/main.rs
//
// AuTHRity 2.0 Virtual Plant Simulator
//   • Runs `VP_PassBalancing` (6-pass furnace balancing with cyclic coking disturbances)
//   • Optionally runs a generic step-response plant from `[generic_plant] model_path`
//   • Implements Pure Native DCS RCAS:
//       - Reads `<MV>:Mode` and `<MV>:SP_Target` (`APC -> DCS`)
//       - When `Mode == 3` (RCAS): adopts `SP_Target` and publishes live `<MV>:SP` (`DCS -> APC`)
//       - When `Mode != 3`: ignores `SP_Target` and holds local/operator `<MV>:SP`
//       - Watchdog: drops `Mode 3 -> 1` if `<Ctrl>:Heartbeat` freezes > `watchdog_timeout_sec`

mod config;
mod opc_interface;
mod plant;

use anyhow::{anyhow, Context, Result};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use opcua::{
    client::{ClientBuilder, IdentityToken},
    crypto::{PrivateKey, SecurityPolicy, X509},
    types::{MessageSecurityMode, NodeId, UserTokenPolicy, UserTokenType},
};

use config::{AppSettings, AuthMode};
use plant::generic_step::GenericStepPlant;
use plant::heavy_oil_fractionator::{
    FractionatorInputs, HeavyOilFractionatorPlant, HOF_CV_NAMES, HOF_DV_NAMES, HOF_MV_NAMES,
    HOF_NUM_CV, HOF_NUM_DV, HOF_NUM_MV,
};
use plant::pass_balancing::{PassBalancingConfig, PassBalancingInputs, PassBalancingModel};
use plant::splitter::{
    SplitterInputs, SplitterPlant, NOM_BOILUP, NOM_DISTILLATE, NOM_FEED, NOM_FEED_COMP,
    NOM_FEED_TEMP, NOM_PRESSURE, NOM_REFLUX,
};

// --- VP_PassBalancing NODE CONSTANTS ---
const NODE_PASS_HEARTBEAT: &str = "VP_PassBalancing:Heartbeat";
const NODE_FLOW_MASTER_OP: &str = "FlowMaster:OP";
const NODE_FLOW_MASTER_SP: &str = "FlowMaster:SP";
const NODE_FLOW_MASTER_PV: &str = "FlowMaster:PV";
const NODE_COKE_ENABLE: &str = "PassBalancing:CokeEnable";
const NODE_DISTURBANCE_ENABLE: &str = "PassBalancing:DisturbanceEnable";
const NODE_SUM_BIAS: &str = "PassBalancing:Sum_Bias";
const NODE_SUM_BIAS_CV_PV: &str = "Sum_Bias:PV";

// --- VP_Splitter NODE CONSTANTS ---
const NODE_SPLITTER_HEARTBEAT: &str = "VP_Splitter:Heartbeat";
const NODE_SPLITTER_FEED_COMP: &str = "VP_Splitter:FeedComp";
const NODE_SPLITTER_DISTURBANCE: &str = "VP_Splitter:DisturbanceEnable";
const NODE_SPLITTER_FEED_TEMP_PV: &str = "TI_FEED_PV:PV";
const SPLITTER_MV_NAMES: [&str; 5] = [
    "FC_REFLUX_SP",
    "FC_REBOIL_SP",
    "PC_TOP_SP",
    "FC_DIST_SP",
    "FC_FEED_SP",
];
const SPLITTER_MV_NOMINALS: [f64; 5] = [
    NOM_REFLUX,
    NOM_BOILUP,
    NOM_PRESSURE,
    NOM_DISTILLATE,
    NOM_FEED,
];
const SPLITTER_CV_NAMES: [&str; 9] = [
    "AI_TOP_C4",
    "AI_BTM_C3",
    "TI_TOP_PV",
    "TI_STRIP_PV",
    "LI_DRUM_PV",
    "DP_COL_PV",
    "PC_TOP_OP",
    "FC_REBOIL_OP",
    "FC_REFLUX_OP",
];

// --- VP_HeavyOilFractionator NODE CONSTANTS ---
const NODE_HOF_HEARTBEAT: &str = "VP_HeavyOilFractionator:Heartbeat";
const NODE_HOF_EPS1: &str = "VP_HeavyOilFractionator:Eps1";
const NODE_HOF_EPS2: &str = "VP_HeavyOilFractionator:Eps2";
const NODE_HOF_EPS3: &str = "VP_HeavyOilFractionator:Eps3";
const NODE_HOF_DISTURBANCE: &str = "VP_HeavyOilFractionator:DisturbanceEnable";

const DISTURBANCE_TEST_OFFSETS: [f64; 6] = [1.8, 1.2, 0.8, 0.8, 1.2, 1.8];
const DISTURBANCE_TEST_RAMPS_PER_MIN: [f64; 6] = [0.04, 0.03, 0.025, 0.025, 0.03, 0.04];

struct HeartbeatWatchdog {
    last_hb: Option<i64>,
    last_change: Instant,
    ever_active: bool,
    timeout: Duration,
}

impl HeartbeatWatchdog {
    fn new(timeout_sec: u64) -> Self {
        Self {
            last_hb: None,
            last_change: Instant::now(),
            ever_active: false,
            timeout: Duration::from_secs(timeout_sec.max(5)),
        }
    }

    /// Returns `true` if the APC heartbeat was active and has now timed out (DCS should shed RCAS -> AUTO).
    fn check(&mut self, hb_val: Option<f64>) -> bool {
        if let Some(v) = hb_val {
            let hb = v.round() as i64;
            match self.last_hb {
                None => {
                    self.last_hb = Some(hb);
                    self.last_change = Instant::now();
                    if hb > 0 {
                        self.ever_active = true;
                    }
                }
                Some(prev) if prev != hb => {
                    self.last_hb = Some(hb);
                    self.last_change = Instant::now();
                    self.ever_active = true;
                }
                Some(_) => {}
            }
        }
        self.ever_active && self.last_change.elapsed() > self.timeout
    }

    fn reset(&mut self) {
        self.ever_active = false;
        self.last_change = Instant::now();
    }
}

fn maybe_run_offline_cli() -> Result<bool> {
    let args: Vec<String> = std::env::args().collect();
    if args.len() <= 1 {
        return Ok(false);
    }

    let flag = args[1].as_str();
    match flag {
        "--help" | "-h" => {
            println!("AuTHRity 2.0 Virtual Plant Simulator");
            println!("Usage:");
            println!("  authrity-virtual-plant");
            println!("      Run live OPC UA virtual plants configured in config/settings.toml");
            println!("  authrity-virtual-plant --generate-steptest <splitter|fractionator> [--hours N] [--sample-sec N] [--out path.csv]");
            println!("      Generate an offline step-test CSV dataset for Model Studio");
            println!("  authrity-virtual-plant --extract-model <splitter|fractionator> [--feed-as-dv] [--json path.json] [--yaml path.yaml]");
            println!("      Extract nominal AuTHRity 2.0 step_response model JSON and pure-RCAS OPC UA YAML");
            Ok(true)
        }
        "--generate-steptest" => {
            let plant_name = args.get(2).map(String::as_str).unwrap_or("splitter");
            if plant_name != "splitter" && plant_name != "fractionator" {
                return Err(anyhow!(
                    "Unknown plant '{}' for --generate-steptest (supported: splitter, fractionator)",
                    plant_name
                ));
            }
            let mut hours: usize = if plant_name == "fractionator" { 160 } else { 120 };
            let mut sample_sec: usize = if plant_name == "fractionator" { 30 } else { 15 };
            let mut out_path = PathBuf::from(if plant_name == "fractionator" {
                "datasets/VP_HeavyOilFractionator_steptest.csv"
            } else {
                "datasets/VP_Splitter_steptest.csv"
            });
            let mut i = 3;
            while i < args.len() {
                match args[i].as_str() {
                    "--hours" if i + 1 < args.len() => {
                        hours = args[i + 1].parse().context("Invalid --hours integer")?;
                        i += 2;
                    }
                    "--sample-sec" if i + 1 < args.len() => {
                        sample_sec = args[i + 1].parse().context("Invalid --sample-sec integer")?;
                        i += 2;
                    }
                    "--out" if i + 1 < args.len() => {
                        out_path = PathBuf::from(&args[i + 1]);
                        i += 2;
                    }
                    other => return Err(anyhow!("Unknown option '{}'", other)),
                }
            }
            let rows = if plant_name == "fractionator" {
                HeavyOilFractionatorPlant::generate_steptest_csv(hours, sample_sec, &out_path)?
            } else {
                SplitterPlant::generate_steptest_csv(hours, sample_sec, &out_path)?
            };
            println!(
                "Generated {} step-test CSV ({} rows / {} hours @ {}s) -> {}",
                if plant_name == "fractionator" { "VP_HeavyOilFractionator" } else { "VP_Splitter" },
                rows,
                hours,
                sample_sec,
                out_path.display()
            );
            Ok(true)
        }
        "--extract-model" => {
            let plant_name = args.get(2).map(String::as_str).unwrap_or("splitter");
            if plant_name != "splitter" && plant_name != "fractionator" {
                return Err(anyhow!(
                    "Unknown plant '{}' for --extract-model (supported: splitter, fractionator)",
                    plant_name
                ));
            }
            let mut json_path = PathBuf::from(if plant_name == "fractionator" {
                "../controller_host/models/VP_HeavyOilFractionator/VP_HeavyOilFractionator.json"
            } else {
                "../controller_host/models/VP_Splitter/VP_Splitter.json"
            });
            let mut yaml_path = PathBuf::from(if plant_name == "fractionator" {
                "../opcua_server/models/VP_HeavyOilFractionator.yaml"
            } else {
                "../opcua_server/models/VP_Splitter.yaml"
            });
            let mut feed_as_mv = true;
            let mut i = 3;
            while i < args.len() {
                match args[i].as_str() {
                    "--feed-as-dv" => {
                        feed_as_mv = false;
                        i += 1;
                    }
                    "--json" if i + 1 < args.len() => {
                        json_path = PathBuf::from(&args[i + 1]);
                        i += 2;
                    }
                    "--yaml" if i + 1 < args.len() => {
                        yaml_path = PathBuf::from(&args[i + 1]);
                        i += 2;
                    }
                    other => return Err(anyhow!("Unknown option '{}'", other)),
                }
            }

            let (model_json, yaml_str, label) = if plant_name == "fractionator" {
                (
                    HeavyOilFractionatorPlant::build_unified_model_json(),
                    HeavyOilFractionatorPlant::build_opcua_yaml(),
                    "VP_HeavyOilFractionator",
                )
            } else {
                (
                    SplitterPlant::build_unified_model_json(feed_as_mv),
                    SplitterPlant::build_opcua_yaml(),
                    "VP_Splitter",
                )
            };

            if let Some(parent) = json_path.parent() {
                if !parent.as_os_str().is_empty() {
                    std::fs::create_dir_all(parent)?;
                }
            }
            std::fs::write(&json_path, serde_json::to_string_pretty(&model_json)?)?;

            if let Some(parent) = yaml_path.parent() {
                if !parent.as_os_str().is_empty() {
                    std::fs::create_dir_all(parent)?;
                }
            }
            std::fs::write(&yaml_path, yaml_str)?;

            println!("Extracted {} AuTHRity 2.0 model:", label);
            println!("  - JSON: {}", json_path.display());
            println!("  - YAML: {}", yaml_path.display());
            Ok(true)
        }
        other => Err(anyhow!(
            "Unknown CLI argument '{}'. Run with --help for usage.",
            other
        )),
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    env_logger::init();
    if maybe_run_offline_cli()? {
        return Ok(());
    }
    println!("Starting AuTHRity 2.0 Virtual Plant Simulator...");

    let settings_path = "config/settings.toml";
    let settings = AppSettings::load(settings_path)
        .with_context(|| format!("Failed to load config from {}", settings_path))?;

    println!("Configuration loaded:");
    println!("   - OPC UA: {}", settings.opcua.endpoint_url);
    println!("   - App: {} ({})", settings.identity.app_name, settings.identity.app_uri);
    println!(
        "   - Speed: {}x | Cycle: {}ms | DCS Watchdog: {}s",
        settings.runtime.speed_multiplier,
        settings.runtime.cycle_time_ms,
        settings.runtime.watchdog_timeout_sec
    );

    if settings.auth.mode == AuthMode::Username {
        let user = settings.auth.username.as_deref().unwrap_or("").trim();
        let pass = settings.auth.password.as_deref().unwrap_or("").trim();
        if user.is_empty() || pass.is_empty() {
            return Err(anyhow!(
                "Invalid OPC auth config: username mode requires non-empty auth.username and auth.password"
            ));
        }
    }

    let project_root = PathBuf::from(".");
    let pki_dir = project_root.join(&settings.paths.pki_dir);
    let _ = std::fs::create_dir_all(&pki_dir);
    let cert_fs_path = pki_dir.join(&settings.paths.cert_path);
    let key_fs_path = pki_dir.join(&settings.paths.key_path);

    let mut client_builder = ClientBuilder::new()
        .application_name(&settings.identity.app_name)
        .application_uri(&settings.identity.app_uri)
        .pki_dir(pki_dir)
        .certificate_path(&settings.paths.cert_path)
        .private_key_path(&settings.paths.key_path)
        .create_sample_keypair(settings.identity.auto_create_keys)
        .trust_server_certs(settings.identity.trust_server_certs)
        .session_retry_limit(3)
        .client()
        .map_err(|e| anyhow!("Config error: {:?}", e))?;

    let x509_identity = if settings.auth.mode == AuthMode::X509 {
        let cert_bytes = std::fs::read(&cert_fs_path)
            .with_context(|| format!("Read cert at {}", cert_fs_path.display()))?;
        let x509 = X509::from_der(&cert_bytes).map_err(|e| anyhow!("Parse Cert: {:?}", e))?;
        let key_bytes = std::fs::read(&key_fs_path)
            .with_context(|| format!("Read key at {}", key_fs_path.display()))?;
        let private_key =
            PrivateKey::from_pem(&key_bytes).map_err(|e| anyhow!("Parse Key: {:?}", e))?;
        Some((x509, private_key))
    } else {
        None
    };

    let namespace = settings.opcua.namespace_index;

    // --- VP_PassBalancing Nodes (Pure Native DCS RCAS: split SP / SP_Target) ---
    let node_pass_hb = NodeId::new(namespace, NODE_PASS_HEARTBEAT);
    let node_flow_master_op = NodeId::new(namespace, NODE_FLOW_MASTER_OP);
    let node_flow_master_sp = NodeId::new(namespace, NODE_FLOW_MASTER_SP);
    let write_flow_master_pv = NodeId::new(namespace, NODE_FLOW_MASTER_PV);
    let node_coke_enable = NodeId::new(namespace, NODE_COKE_ENABLE);
    let node_disturbance_enable = NodeId::new(namespace, NODE_DISTURBANCE_ENABLE);
    let write_sum_bias = NodeId::new(namespace, NODE_SUM_BIAS);
    let write_sum_bias_cv_pv = NodeId::new(namespace, NODE_SUM_BIAS_CV_PV);

    let fc_bias_sp_nodes: Vec<NodeId> = (1..=6)
        .map(|i| NodeId::new(namespace, format!("FC{}_Bias:SP", i)))
        .collect();
    let fc_bias_sp_target_nodes: Vec<NodeId> = (1..=6)
        .map(|i| NodeId::new(namespace, format!("FC{}_Bias:SP_Target", i)))
        .collect();
    let fc_bias_mode_nodes: Vec<NodeId> = (1..=6)
        .map(|i| NodeId::new(namespace, format!("FC{}_Bias:Mode", i)))
        .collect();
    let fc_bias_pv_nodes: Vec<NodeId> = (1..=6)
        .map(|i| NodeId::new(namespace, format!("FC{}_Bias:PV", i)))
        .collect();
    let fc_bias_op_nodes: Vec<NodeId> = (1..=6)
        .map(|i| NodeId::new(namespace, format!("FC{}_Bias:OP", i)))
        .collect();
    let fc_op_nodes: Vec<NodeId> = (1..=6)
        .map(|i| NodeId::new(namespace, format!("FC{}:OP", i)))
        .collect();
    let fc_pv_nodes: Vec<NodeId> = (1..=6)
        .map(|i| NodeId::new(namespace, format!("FC{}:PV", i)))
        .collect();
    let t_pv_nodes: Vec<NodeId> = (1..=6)
        .map(|i| NodeId::new(namespace, format!("T{}:PV", i)))
        .collect();
    let tdev_pv_nodes: Vec<NodeId> = (1..=6)
        .map(|i| NodeId::new(namespace, format!("T{}_Dev:PV", i)))
        .collect();
    let pass_flow_nodes: Vec<NodeId> = (1..=6)
        .map(|i| NodeId::new(namespace, format!("Pass{}:Flow", i)))
        .collect();
    let coke_offset_nodes: Vec<NodeId> = (1..=6)
        .map(|i| NodeId::new(namespace, format!("Pass{}:CokeOffset", i)))
        .collect();
    let coke_ramp_nodes: Vec<NodeId> = (1..=6)
        .map(|i| NodeId::new(namespace, format!("Pass{}:CokeRampPerMin", i)))
        .collect();

    // --- VP_Splitter Nodes (Pure Native DCS RCAS: split SP / SP_Target) ---
    let node_splitter_hb = NodeId::new(namespace, NODE_SPLITTER_HEARTBEAT);
    let node_splitter_feed_comp = NodeId::new(namespace, NODE_SPLITTER_FEED_COMP);
    let node_splitter_disturbance = NodeId::new(namespace, NODE_SPLITTER_DISTURBANCE);
    let node_splitter_feed_temp_pv = NodeId::new(namespace, NODE_SPLITTER_FEED_TEMP_PV);

    let splitter_mv_sp_nodes: Vec<NodeId> = SPLITTER_MV_NAMES
        .iter()
        .map(|n| NodeId::new(namespace, format!("{}:SP", n)))
        .collect();
    let splitter_mv_spt_nodes: Vec<NodeId> = SPLITTER_MV_NAMES
        .iter()
        .map(|n| NodeId::new(namespace, format!("{}:SP_Target", n)))
        .collect();
    let splitter_mv_mode_nodes: Vec<NodeId> = SPLITTER_MV_NAMES
        .iter()
        .map(|n| NodeId::new(namespace, format!("{}:Mode", n)))
        .collect();
    let splitter_mv_pv_nodes: Vec<NodeId> = SPLITTER_MV_NAMES
        .iter()
        .map(|n| NodeId::new(namespace, format!("{}:PV", n)))
        .collect();
    let splitter_mv_op_nodes: Vec<NodeId> = SPLITTER_MV_NAMES
        .iter()
        .map(|n| NodeId::new(namespace, format!("{}:OP", n)))
        .collect();
    let splitter_cv_pv_nodes: Vec<NodeId> = SPLITTER_CV_NAMES
        .iter()
        .map(|n| NodeId::new(namespace, format!("{}:PV", n)))
        .collect();

    // --- VP_HeavyOilFractionator Nodes (Pure Native DCS RCAS + Uncertainty Dials) ---
    let node_hof_hb = NodeId::new(namespace, NODE_HOF_HEARTBEAT);
    let node_hof_eps1 = NodeId::new(namespace, NODE_HOF_EPS1);
    let node_hof_eps2 = NodeId::new(namespace, NODE_HOF_EPS2);
    let node_hof_eps3 = NodeId::new(namespace, NODE_HOF_EPS3);
    let node_hof_disturbance = NodeId::new(namespace, NODE_HOF_DISTURBANCE);
    let hof_mv_sp_nodes: Vec<NodeId> = HOF_MV_NAMES
        .iter()
        .map(|n| NodeId::new(namespace, format!("{}:SP", n)))
        .collect();
    let hof_mv_spt_nodes: Vec<NodeId> = HOF_MV_NAMES
        .iter()
        .map(|n| NodeId::new(namespace, format!("{}:SP_Target", n)))
        .collect();
    let hof_mv_mode_nodes: Vec<NodeId> = HOF_MV_NAMES
        .iter()
        .map(|n| NodeId::new(namespace, format!("{}:Mode", n)))
        .collect();
    let hof_mv_pv_nodes: Vec<NodeId> = HOF_MV_NAMES
        .iter()
        .map(|n| NodeId::new(namespace, format!("{}:PV", n)))
        .collect();
    let hof_mv_op_nodes: Vec<NodeId> = HOF_MV_NAMES
        .iter()
        .map(|n| NodeId::new(namespace, format!("{}:OP", n)))
        .collect();
    let hof_dv_pv_nodes: Vec<NodeId> = HOF_DV_NAMES
        .iter()
        .map(|n| NodeId::new(namespace, format!("{}:PV", n)))
        .collect();
    let hof_cv_pv_nodes: Vec<NodeId> = HOF_CV_NAMES
        .iter()
        .map(|n| NodeId::new(namespace, format!("{}:PV", n)))
        .collect();

    // Initialize Physics Engines
    let mut plant_pass = PassBalancingModel::new(1.0, PassBalancingConfig::default());
    let mut plant_splitter = SplitterPlant::new(settings.plants.splitter_noise_scale, 2026_06_01);
    let mut splitter_sim_min = 0.0_f64;
    let mut plant_hof =
        HeavyOilFractionatorPlant::new(settings.plants.hof_noise_scale, 2026_07_01);
    let mut hof_sim_min = 0.0_f64;
    let mut generic_plant: Option<GenericStepPlant> =
        if !settings.generic_plant.model_path.trim().is_empty() {
            let gp = GenericStepPlant::load_from_json(
                settings.generic_plant.model_path.trim(),
                settings.generic_plant.gain_mismatch,
                settings.generic_plant.noise_amplitude,
            )?;
            println!(
                "Loaded optional Generic Model-Driven Plant '{}' ({} CVs × {} MVs + {} DVs, Ts={}s)",
                gp.controller_name,
                gp.cvs.len(),
                gp.mvs.len(),
                gp.dvs.len(),
                gp.sample_time_sec
            );
            Some(gp)
        } else {
            None
        };

    let security_policy = match settings.opcua.security_policy.as_str() {
        "None" => SecurityPolicy::None,
        "Basic128Rsa15" => SecurityPolicy::Basic128Rsa15,
        "Basic256" => SecurityPolicy::Basic256,
        "Basic256Sha256" => SecurityPolicy::Basic256Sha256,
        "Aes128Sha256RsaOaep" => SecurityPolicy::Aes128Sha256RsaOaep,
        "Aes256Sha256RsaPss" => SecurityPolicy::Aes256Sha256RsaPss,
        _ => SecurityPolicy::Basic256Sha256,
    };
    let message_mode = match settings.opcua.message_mode.as_str() {
        "None" => MessageSecurityMode::None,
        "Sign" => MessageSecurityMode::Sign,
        "SignAndEncrypt" => MessageSecurityMode::SignAndEncrypt,
        _ => MessageSecurityMode::SignAndEncrypt,
    };

    // Connection Loop
    loop {
        println!("Connecting to {}...", settings.opcua.endpoint_url);
        let (identity, token_type) = match settings.auth.mode {
            AuthMode::Username => (
                IdentityToken::UserName(
                    settings.auth.username.clone().unwrap_or_default(),
                    settings.auth.password.clone().unwrap_or_default().into(),
                ),
                UserTokenType::UserName,
            ),
            AuthMode::X509 => {
                let (x509, private_key) = x509_identity
                    .as_ref()
                    .ok_or_else(|| anyhow!("X509 auth configured but identity was not loaded"))?;
                (
                    IdentityToken::X509(Box::new(x509.clone()), Box::new(private_key.clone())),
                    UserTokenType::Certificate,
                )
            }
        };

        let connect_result = tokio::time::timeout(
            Duration::from_secs(15),
            client_builder.connect_to_matching_endpoint(
                (
                    settings.opcua.endpoint_url.as_str(),
                    security_policy.to_str(),
                    message_mode,
                    UserTokenPolicy {
                        token_type,
                        ..Default::default()
                    },
                ),
                identity,
            ),
        )
        .await;

        let session = match connect_result {
            Ok(Ok((s, h))) => {
                let _ = h.spawn();
                s
            }
            Ok(Err(e)) => {
                println!(
                    "Connect failed: {}. Retrying in {}s...",
                    e, settings.runtime.reconnect_delay_sec
                );
                tokio::time::sleep(Duration::from_secs(settings.runtime.reconnect_delay_sec)).await;
                continue;
            }
            Err(_) => {
                println!(
                    "Connect timed out after 15s. Retrying in {}s...",
                    settings.runtime.reconnect_delay_sec
                );
                tokio::time::sleep(Duration::from_secs(settings.runtime.reconnect_delay_sec)).await;
                continue;
            }
        };

        let connected = tokio::time::timeout(Duration::from_secs(10), session.wait_for_connection())
            .await
            .unwrap_or(false);
        if !connected {
            println!(
                "Connection dropped before session activation. Retrying in {}s...",
                settings.runtime.reconnect_delay_sec
            );
            let _ = tokio::time::timeout(Duration::from_secs(3), session.disconnect()).await;
            tokio::time::sleep(Duration::from_secs(settings.runtime.reconnect_delay_sec)).await;
            continue;
        }

        println!(
            "Connected! Initializing Virtual Plants (PassBalancing={}, Splitter={}, Fractionator={}, Generic={})...",
            settings.plants.pass_balancing,
            settings.plants.splitter,
            settings.plants.heavy_oil_fractionator,
            generic_plant.is_some()
        );
        tokio::time::sleep(Duration::from_secs(2)).await;

        // Seed VP_PassBalancing initial DCS state (starts in RCAS Mode 3 for quick lab testing)
        if settings.plants.pass_balancing {
            let _ = opc_interface::write_single(&session, &node_flow_master_op, 50.0).await;
            let _ = opc_interface::write_single(&session, &node_flow_master_sp, 300.0).await;
            let _ = opc_interface::write_single(&session, &write_flow_master_pv, 300.0).await;
            let _ = opc_interface::write_bool(&session, &node_coke_enable, false).await;
            let _ = opc_interface::write_bool(&session, &node_disturbance_enable, false).await;
            let _ = opc_interface::write_single(&session, &write_sum_bias, 0.0).await;
            let _ = opc_interface::write_single(&session, &write_sum_bias_cv_pv, 0.0).await;
            for i in 0..6 {
                let _ = opc_interface::write_single(&session, &fc_bias_sp_nodes[i], 0.0).await;
                let _ = opc_interface::write_single(&session, &fc_bias_sp_target_nodes[i], 0.0).await;
                let _ = opc_interface::write_int32(&session, &fc_bias_mode_nodes[i], 3).await;
                let _ = opc_interface::write_single(&session, &fc_bias_pv_nodes[i], 0.0).await;
                let _ = opc_interface::write_single(&session, &fc_bias_op_nodes[i], 50.0).await;
                let _ = opc_interface::write_single(&session, &coke_offset_nodes[i], DISTURBANCE_TEST_OFFSETS[i]).await;
                let _ = opc_interface::write_single(&session, &coke_ramp_nodes[i], DISTURBANCE_TEST_RAMPS_PER_MIN[i]).await;
            }
        }

        // Seed VP_Splitter initial DCS state (converged steady state, starts in RCAS Mode 3)
        if settings.plants.splitter {
            let y0 = plant_splitter.read_outputs();
            let y0_arr = y0.cv_array();
            let _ = opc_interface::write_single(&session, &node_splitter_feed_temp_pv, NOM_FEED_TEMP).await;
            let _ = opc_interface::write_single(&session, &node_splitter_feed_comp, NOM_FEED_COMP).await;
            let _ = opc_interface::write_bool(&session, &node_splitter_disturbance, false).await;
            for i in 0..5 {
                let nom = SPLITTER_MV_NOMINALS[i];
                let _ = opc_interface::write_single(&session, &splitter_mv_sp_nodes[i], nom).await;
                let _ = opc_interface::write_single(&session, &splitter_mv_spt_nodes[i], nom).await;
                let _ = opc_interface::write_single(&session, &splitter_mv_pv_nodes[i], nom).await;
                let _ = opc_interface::write_int32(&session, &splitter_mv_mode_nodes[i], 3).await;
            }
            for i in 0..9 {
                let _ = opc_interface::write_single(&session, &splitter_cv_pv_nodes[i], y0_arr[i]).await;
            }
        }

        // Seed VP_HeavyOilFractionator initial DCS state (starts at nominal 0.0 in RCAS Mode 3)
        if settings.plants.heavy_oil_fractionator {
            let _ = opc_interface::write_single(&session, &node_hof_eps1, 0.0).await;
            let _ = opc_interface::write_single(&session, &node_hof_eps2, 0.0).await;
            let _ = opc_interface::write_single(&session, &node_hof_eps3, 0.0).await;
            let _ = opc_interface::write_bool(&session, &node_hof_disturbance, false).await;
            for i in 0..HOF_NUM_MV {
                let _ = opc_interface::write_single(&session, &hof_mv_sp_nodes[i], 0.0).await;
                let _ = opc_interface::write_single(&session, &hof_mv_spt_nodes[i], 0.0).await;
                let _ = opc_interface::write_single(&session, &hof_mv_pv_nodes[i], 0.0).await;
                let _ = opc_interface::write_single(&session, &hof_mv_op_nodes[i], 50.0).await;
                let _ = opc_interface::write_int32(&session, &hof_mv_mode_nodes[i], 3).await;
            }
            for d in 0..HOF_NUM_DV {
                let _ = opc_interface::write_single(&session, &hof_dv_pv_nodes[d], 0.0).await;
            }
            for i in 0..HOF_NUM_CV {
                let _ = opc_interface::write_single(&session, &hof_cv_pv_nodes[i], 0.0).await;
            }
        }

        // Seed optional Generic Step Plant initial DCS state
        if let Some(gp) = &generic_plant {
            for j in 0..gp.mvs.len() {
                let m = &gp.mvs[j];
                let _ = opc_interface::write_single(&session, &NodeId::new(namespace, m.sp_node.as_str()), gp.mv_sp[j]).await;
                let _ = opc_interface::write_single(&session, &NodeId::new(namespace, m.sp_target_node.as_str()), gp.mv_sp[j]).await;
                let _ = opc_interface::write_single(&session, &NodeId::new(namespace, m.pv_node.as_str()), gp.mv_pv[j]).await;
                let _ = opc_interface::write_single(&session, &NodeId::new(namespace, m.op_node.as_str()), gp.mv_op_pct(j)).await;
                let _ = opc_interface::write_int32(&session, &NodeId::new(namespace, m.mode_node.as_str()), 3).await;
            }
            for d in 0..gp.dvs.len() {
                let _ = opc_interface::write_single(&session, &NodeId::new(namespace, gp.dvs[d].pv_node.as_str()), gp.dv_pv[d]).await;
            }
            for i in 0..gp.cvs.len() {
                let _ = opc_interface::write_single(&session, &NodeId::new(namespace, gp.cvs[i].pv_node.as_str()), gp.cv_pv[i]).await;
            }
        }

        let mut pass_wd = HeartbeatWatchdog::new(settings.runtime.watchdog_timeout_sec);
        let mut splitter_wd = HeartbeatWatchdog::new(settings.runtime.watchdog_timeout_sec);
        let mut hof_wd = HeartbeatWatchdog::new(settings.runtime.watchdog_timeout_sec);
        let mut generic_wd = HeartbeatWatchdog::new(settings.runtime.watchdog_timeout_sec);
        let mut generic_accum_sec = 0.0_f64;

        // Simulation Loop
        loop {
            let steps = settings.runtime.speed_multiplier.max(1);
            let sim_dt_sec = (settings.runtime.cycle_time_ms as f64 / 1000.0) * (steps as f64);
            let mut log_parts: Vec<String> = Vec::new();

            // 1. VP_PassBalancing tick
            if settings.plants.pass_balancing {
                let modes = match opc_interface::read_bulk(&session, &fc_bias_mode_nodes).await {
                    Ok(v) => v,
                    Err(e) => {
                        println!("OPC read error (VP_PassBalancing modes): {}.", e);
                        if e.to_string().contains("BadNodeIdUnknown") {
                            println!("  Hint: Ensure opcua_server loaded VP_PassBalancing.yaml in opcua_server/models/ and was restarted.");
                        }
                        break;
                    }
                };
                let live_sps = opc_interface::read_bulk(&session, &fc_bias_sp_nodes)
                    .await
                    .unwrap_or_else(|_| vec![0.0; 6]);
                let sp_targets = opc_interface::read_bulk(&session, &fc_bias_sp_target_nodes)
                    .await
                    .unwrap_or_else(|_| live_sps.clone());
                let hb_val = opc_interface::read_bulk(&session, &[node_pass_hb.clone()])
                    .await
                    .ok()
                    .and_then(|v| v.first().copied());

                let wd_tripped = pass_wd.check(hb_val);
                let mut bias_sp = [0.0; 6];
                let mut rcas_count = 0usize;
                for i in 0..6 {
                    let mut mode = modes.get(i).copied().unwrap_or(1.0).round() as i32;
                    if wd_tripped && mode == 3 {
                        println!(
                            "WATCHDOG TRIP: VP_PassBalancing:Heartbeat frozen >{}s -> dropping FC{}_Bias Mode 3 -> 1 (AUTO)",
                            settings.runtime.watchdog_timeout_sec,
                            i + 1
                        );
                        mode = 1;
                        let _ = opc_interface::write_int32(&session, &fc_bias_mode_nodes[i], 1).await;
                    }
                    if mode == 3 {
                        rcas_count += 1;
                        bias_sp[i] = sp_targets.get(i).copied().unwrap_or(0.0);
                        let _ = opc_interface::write_single(&session, &fc_bias_sp_nodes[i], bias_sp[i]).await;
                    } else {
                        bias_sp[i] = live_sps.get(i).copied().unwrap_or(0.0);
                    }
                }
                if wd_tripped {
                    pass_wd.reset();
                }

                let flow_master_op = opc_interface::read_bulk(&session, &[node_flow_master_op.clone()])
                    .await
                    .ok()
                    .and_then(|v| v.first().copied())
                    .unwrap_or(50.0);
                let coke_enable = opc_interface::read_bulk(&session, &[node_coke_enable.clone()])
                    .await
                    .ok()
                    .and_then(|v| v.first().copied())
                    .unwrap_or(0.0)
                    >= 0.5;
                let disturbance_enable =
                    opc_interface::read_bulk(&session, &[node_disturbance_enable.clone()])
                        .await
                        .ok()
                        .and_then(|v| v.first().copied())
                        .unwrap_or(0.0)
                        >= 0.5;

                let mut coke_offset = [0.0; 6];
                if let Ok(vals) = opc_interface::read_bulk(&session, &coke_offset_nodes).await {
                    for i in 0..6 {
                        coke_offset[i] = *vals.get(i).unwrap_or(&0.0);
                    }
                }
                let mut coke_ramp_per_min = [0.0; 6];
                if let Ok(vals) = opc_interface::read_bulk(&session, &coke_ramp_nodes).await {
                    for i in 0..6 {
                        coke_ramp_per_min[i] = *vals.get(i).unwrap_or(&0.0);
                    }
                }

                let pass_inputs = PassBalancingInputs {
                    flow_master_op,
                    bias_sp,
                    coke_enable: disturbance_enable || coke_enable,
                    coke_offset,
                    coke_ramp_per_min,
                };

                let mut pass_out = plant_pass.step(&pass_inputs);
                for _ in 1..steps {
                    pass_out = plant_pass.step(&pass_inputs);
                }

                let _ = opc_interface::write_single(&session, &write_flow_master_pv, pass_out.total_flow).await;
                let _ = opc_interface::write_single(&session, &write_sum_bias, pass_out.sum_bias).await;
                let _ = opc_interface::write_single(&session, &write_sum_bias_cv_pv, pass_out.sum_bias).await;
                for i in 0..6 {
                    let _ = opc_interface::write_single(&session, &t_pv_nodes[i], pass_out.temperatures[i]).await;
                    let _ = opc_interface::write_single(&session, &tdev_pv_nodes[i], pass_out.temp_deviation[i]).await;
                    let _ = opc_interface::write_single(&session, &fc_op_nodes[i], pass_out.valve_op[i]).await;
                    let _ = opc_interface::write_single(&session, &fc_pv_nodes[i], pass_out.valve_op[i]).await;
                    let _ = opc_interface::write_single(&session, &fc_bias_pv_nodes[i], bias_sp[i]).await;
                    let _ = opc_interface::write_single(&session, &fc_bias_op_nodes[i], pass_out.valve_op[i]).await;
                    let _ = opc_interface::write_single(&session, &pass_flow_nodes[i], pass_out.pass_flow[i]).await;
                }

                log_parts.push(format!(
                    "[PASS RCAS:{}/6 TDev1:{:+.2} Sum:{:+.2}]",
                    rcas_count, pass_out.temp_deviation[0], pass_out.sum_bias
                ));
            }

            // 2. VP_Splitter tick (Nonlinear 31-Stage C3/C4 Splitter, Pure Native DCS RCAS)
            if settings.plants.splitter {
                let sp_modes = match opc_interface::read_bulk(&session, &splitter_mv_mode_nodes).await {
                    Ok(v) => v,
                    Err(e) => {
                        println!("OPC read error (VP_Splitter modes): {}.", e);
                        if e.to_string().contains("BadNodeIdUnknown") {
                            println!("  Hint: Ensure opcua_server loaded VP_Splitter.yaml in opcua_server/models/ and was restarted.");
                        }
                        break;
                    }
                };
                let sp_live = opc_interface::read_bulk(&session, &splitter_mv_sp_nodes)
                    .await
                    .unwrap_or_else(|_| SPLITTER_MV_NOMINALS.to_vec());
                let sp_targets = opc_interface::read_bulk(&session, &splitter_mv_spt_nodes)
                    .await
                    .unwrap_or_else(|_| sp_live.clone());
                let sp_hb = opc_interface::read_bulk(&session, &[node_splitter_hb.clone()])
                    .await
                    .ok()
                    .and_then(|v| v.first().copied());

                let sp_wd_tripped = splitter_wd.check(sp_hb);
                let mut mv_sp = SPLITTER_MV_NOMINALS;
                let mut sp_rcas = 0usize;
                let mut feed_in_rcas = false;
                for i in 0..5 {
                    let mut mode = sp_modes.get(i).copied().unwrap_or(1.0).round() as i32;
                    if sp_wd_tripped && mode == 3 {
                        println!(
                            "WATCHDOG TRIP: VP_Splitter:Heartbeat frozen >{}s -> dropping {} Mode 3 -> 1 (AUTO)",
                            settings.runtime.watchdog_timeout_sec,
                            SPLITTER_MV_NAMES[i]
                        );
                        mode = 1;
                        let _ = opc_interface::write_int32(&session, &splitter_mv_mode_nodes[i], 1).await;
                    }
                    if mode == 3 {
                        sp_rcas += 1;
                        if i == 4 {
                            feed_in_rcas = true;
                        }
                        mv_sp[i] = sp_targets.get(i).copied().unwrap_or(SPLITTER_MV_NOMINALS[i]);
                        let _ = opc_interface::write_single(&session, &splitter_mv_sp_nodes[i], mv_sp[i]).await;
                    } else {
                        mv_sp[i] = sp_live.get(i).copied().unwrap_or(SPLITTER_MV_NOMINALS[i]);
                    }
                }
                if sp_wd_tripped {
                    splitter_wd.reset();
                }

                let mut feed_temp = opc_interface::read_bulk(&session, &[node_splitter_feed_temp_pv.clone()])
                    .await
                    .ok()
                    .and_then(|v| v.first().copied())
                    .unwrap_or(NOM_FEED_TEMP);
                let mut feed_comp = opc_interface::read_bulk(&session, &[node_splitter_feed_comp.clone()])
                    .await
                    .ok()
                    .and_then(|v| v.first().copied())
                    .unwrap_or(NOM_FEED_COMP);
                let sp_dist_on = opc_interface::read_bulk(&session, &[node_splitter_disturbance.clone()])
                    .await
                    .ok()
                    .and_then(|v| v.first().copied())
                    .unwrap_or(0.0)
                    >= 0.5;

                splitter_sim_min += sim_dt_sec / 60.0;
                if sp_dist_on {
                    // Realistic cyclic feed preheat temp + unmeasured feed composition disturbance;
                    // also varies feed rate automatically when FC_FEED_SP is NOT in RCAS (DV mode).
                    let phase = splitter_sim_min * 2.0 * std::f64::consts::PI / 180.0;
                    feed_temp = (NOM_FEED_TEMP + 7.0 * phase.sin()).clamp(45.0, 95.0);
                    feed_comp = (NOM_FEED_COMP + 0.025 * (phase * 0.7).cos()).clamp(0.42, 0.58);
                    let _ = opc_interface::write_single(&session, &node_splitter_feed_temp_pv, feed_temp).await;
                    let _ = opc_interface::write_single(&session, &node_splitter_feed_comp, feed_comp).await;
                    if !feed_in_rcas {
                        mv_sp[4] = (NOM_FEED + 10.0 * (phase * 0.5).sin()).clamp(60.0, 140.0);
                        let _ = opc_interface::write_single(&session, &splitter_mv_sp_nodes[4], mv_sp[4]).await;
                    }
                }

                let sp_inputs = SplitterInputs {
                    reflux_sp: mv_sp[0],
                    reboil_sp: mv_sp[1],
                    pressure_sp: mv_sp[2],
                    distillate_sp: mv_sp[3],
                    feed_sp: mv_sp[4],
                    feed_temp_pv: feed_temp,
                    feed_comp,
                };
                let sp_out = plant_splitter.step_seconds(sp_inputs, sim_dt_sec);
                let sp_cvs = sp_out.cv_array();
                for i in 0..9 {
                    let _ = opc_interface::write_single(&session, &splitter_cv_pv_nodes[i], sp_cvs[i]).await;
                }
                let mv_pvs = [
                    sp_out.fc_reflux_pv,
                    sp_out.fc_reboil_pv,
                    sp_out.pc_top_pv,
                    sp_out.fc_dist_pv,
                    sp_out.fc_feed_pv,
                ];
                let mv_ops = [
                    sp_out.fc_reflux_op,
                    sp_out.fc_reboil_op,
                    sp_out.pc_top_op,
                    (sp_out.fc_dist_pv / 1.0).clamp(0.0, 100.0),
                    sp_out.fc_feed_op,
                ];
                for i in 0..5 {
                    let _ = opc_interface::write_single(&session, &splitter_mv_pv_nodes[i], mv_pvs[i]).await;
                    let _ = opc_interface::write_single(&session, &splitter_mv_op_nodes[i], mv_ops[i]).await;
                }
                if !sp_dist_on {
                    let _ = opc_interface::write_single(&session, &node_splitter_feed_temp_pv, sp_out.ti_feed_pv).await;
                }

                log_parts.push(format!(
                    "[SPLITTER RCAS:{}/5 F:{:.1} C4:{:.2}% C3:{:.2}% P:{:.1} DP:{:.1} LI:{:.1}%]",
                    sp_rcas, sp_out.fc_feed_pv, sp_out.ai_top_c4, sp_out.ai_btm_c3, sp_out.pc_top_pv, sp_out.dp_col_pv, sp_out.li_drum_pv
                ));
            }

            // 3. VP_HeavyOilFractionator tick (Prett & Morari 1987 Benchmark, Pure Native DCS RCAS)
            if settings.plants.heavy_oil_fractionator {
                let hof_modes = match opc_interface::read_bulk(&session, &hof_mv_mode_nodes).await {
                    Ok(v) => v,
                    Err(e) => {
                        println!(
                            "OPC read error (VP_HeavyOilFractionator modes): {}.",
                            e
                        );
                        if e.to_string().contains("BadNodeIdUnknown") {
                            println!("  Hint: Ensure opcua_server loaded VP_HeavyOilFractionator.yaml in opcua_server/models/ and was restarted.");
                        }
                        break;
                    }
                };
                let hof_live = opc_interface::read_bulk(&session, &hof_mv_sp_nodes)
                    .await
                    .unwrap_or_else(|_| vec![0.0; HOF_NUM_MV]);
                let hof_targets = opc_interface::read_bulk(&session, &hof_mv_spt_nodes)
                    .await
                    .unwrap_or_else(|_| hof_live.clone());
                let hof_hb = opc_interface::read_bulk(&session, &[node_hof_hb.clone()])
                    .await
                    .ok()
                    .and_then(|v| v.first().copied());

                let hof_wd_tripped = hof_wd.check(hof_hb);
                let mut hof_mvs = [0.0; HOF_NUM_MV];
                let mut hof_rcas = 0usize;
                for i in 0..HOF_NUM_MV {
                    let mut mode = hof_modes.get(i).copied().unwrap_or(1.0).round() as i32;
                    if hof_wd_tripped && mode == 3 {
                        println!(
                            "WATCHDOG TRIP: VP_HeavyOilFractionator:Heartbeat frozen >{}s -> dropping {} Mode 3 -> 1 (AUTO)",
                            settings.runtime.watchdog_timeout_sec,
                            HOF_MV_NAMES[i]
                        );
                        mode = 1;
                        let _ = opc_interface::write_int32(&session, &hof_mv_mode_nodes[i], 1).await;
                    }
                    if mode == 3 {
                        hof_rcas += 1;
                        hof_mvs[i] = hof_targets.get(i).copied().unwrap_or(0.0);
                        let _ = opc_interface::write_single(&session, &hof_mv_sp_nodes[i], hof_mvs[i]).await;
                    } else {
                        hof_mvs[i] = hof_live.get(i).copied().unwrap_or(0.0);
                    }
                }
                if hof_wd_tripped {
                    hof_wd.reset();
                }

                let mut hof_dvs = [0.0; HOF_NUM_DV];
                if let Ok(vals) = opc_interface::read_bulk(&session, &hof_dv_pv_nodes).await {
                    for d in 0..HOF_NUM_DV {
                        hof_dvs[d] = vals.get(d).copied().unwrap_or(0.0);
                    }
                }
                let eps_vals = opc_interface::read_bulk(
                    &session,
                    &[node_hof_eps1.clone(), node_hof_eps2.clone(), node_hof_eps3.clone()],
                )
                .await
                .unwrap_or_else(|_| vec![0.0; 3]);
                let hof_dist_on = opc_interface::read_bulk(&session, &[node_hof_disturbance.clone()])
                    .await
                    .ok()
                    .and_then(|v| v.first().copied())
                    .unwrap_or(0.0)
                    >= 0.5;

                hof_sim_min += sim_dt_sec / 60.0;
                if hof_dist_on {
                    // Classic benchmark disturbance: cyclic +/-0.5 reflux duty swings on d1 & d2
                    let phase = hof_sim_min * 2.0 * std::f64::consts::PI / 240.0;
                    hof_dvs[0] = (0.40 * phase.sin()).clamp(-0.5, 0.5);
                    hof_dvs[1] = (0.40 * (phase * 0.65).cos()).clamp(-0.5, 0.5);
                    for d in 0..HOF_NUM_DV {
                        let _ = opc_interface::write_single(&session, &hof_dv_pv_nodes[d], hof_dvs[d]).await;
                    }
                }

                let hof_inputs = FractionatorInputs {
                    mvs: hof_mvs,
                    dvs: hof_dvs,
                    eps: [
                        eps_vals.first().copied().unwrap_or(0.0),
                        eps_vals.get(1).copied().unwrap_or(0.0),
                        eps_vals.get(2).copied().unwrap_or(0.0),
                        0.0,
                        0.0,
                    ],
                };
                let hof_out = plant_hof.step_seconds(hof_inputs, sim_dt_sec);
                for i in 0..HOF_NUM_CV {
                    let _ = opc_interface::write_single(&session, &hof_cv_pv_nodes[i], hof_out.cvs[i]).await;
                }
                for i in 0..HOF_NUM_MV {
                    let _ = opc_interface::write_single(&session, &hof_mv_pv_nodes[i], hof_out.mv_pvs[i]).await;
                    let _ = opc_interface::write_single(&session, &hof_mv_op_nodes[i], hof_out.mv_ops[i]).await;
                }

                log_parts.push(format!(
                    "[HOF RCAS:{}/3 TopEP:{:+.2} SideEP:{:+.2} BtmT:{:+.2}]",
                    hof_rcas, hof_out.cvs[0], hof_out.cvs[1], hof_out.cvs[6]
                ));
            }

            // 4. Optional Generic Model-Driven Plant tick (if `generic_plant.model_path` configured)
            if let Some(gp) = &mut generic_plant {
                generic_accum_sec += sim_dt_sec;
                if generic_accum_sec >= gp.sample_time_sec {
                    generic_accum_sec -= gp.sample_time_sec;
                    let m_nodes: Vec<NodeId> = gp.mvs.iter().map(|m| NodeId::new(namespace, m.mode_node.as_str())).collect();
                    let sp_nodes: Vec<NodeId> = gp.mvs.iter().map(|m| NodeId::new(namespace, m.sp_node.as_str())).collect();
                    let spt_nodes: Vec<NodeId> = gp.mvs.iter().map(|m| NodeId::new(namespace, m.sp_target_node.as_str())).collect();
                    let dv_nodes: Vec<NodeId> = gp.dvs.iter().map(|d| NodeId::new(namespace, d.pv_node.as_str())).collect();
                    let gp_hb = opc_interface::read_bulk(&session, &[NodeId::new(namespace, gp.heartbeat_node.as_str())])
                        .await
                        .ok()
                        .and_then(|v| v.first().copied());
                    let gp_wd = generic_wd.check(gp_hb);

                    let g_modes = opc_interface::read_bulk(&session, &m_nodes).await.unwrap_or_else(|_| vec![1.0; gp.mvs.len()]);
                    let g_sps = opc_interface::read_bulk(&session, &sp_nodes).await.unwrap_or_else(|_| gp.mv_sp.clone());
                    let g_spts = opc_interface::read_bulk(&session, &spt_nodes).await.unwrap_or_else(|_| g_sps.clone());
                    let g_dvs = opc_interface::read_bulk(&session, &dv_nodes).await.unwrap_or_else(|_| gp.dv_pv.clone());

                    let mut next_sp = Vec::with_capacity(gp.mvs.len());
                    for j in 0..gp.mvs.len() {
                        let mut mode = g_modes.get(j).copied().unwrap_or(1.0).round() as i32;
                        if gp_wd && mode == 3 {
                            mode = 1;
                            let _ = opc_interface::write_int32(&session, &m_nodes[j], 1).await;
                        }
                        if mode == 3 {
                            let val = g_spts.get(j).copied().unwrap_or(gp.mv_sp[j]);
                            let _ = opc_interface::write_single(&session, &sp_nodes[j], val).await;
                            next_sp.push(val);
                        } else {
                            next_sp.push(g_sps.get(j).copied().unwrap_or(gp.mv_sp[j]));
                        }
                    }
                    if gp_wd {
                        generic_wd.reset();
                    }
                    gp.step_scan(&next_sp, &g_dvs);

                    for j in 0..gp.mvs.len() {
                        let _ = opc_interface::write_single(&session, &NodeId::new(namespace, gp.mvs[j].pv_node.as_str()), gp.mv_pv[j]).await;
                        let _ = opc_interface::write_single(&session, &NodeId::new(namespace, gp.mvs[j].op_node.as_str()), gp.mv_op_pct(j)).await;
                    }
                    for i in 0..gp.cvs.len() {
                        let _ = opc_interface::write_single(&session, &NodeId::new(namespace, gp.cvs[i].pv_node.as_str()), gp.cv_pv[i]).await;
                    }
                }
            }

            println!("Tick (+{:.0}s): {}", sim_dt_sec, log_parts.join(" | "));

            tokio::time::sleep(Duration::from_millis(settings.runtime.cycle_time_ms)).await;
        }

        // Cleanly close the OPC UA session before backing off & reconnecting
        // so opcua_server never accumulates stale sessions (BadTooManySessions).
        println!(
            "Disconnecting session and retrying in {}s...",
            settings.runtime.reconnect_delay_sec
        );
        let _ = tokio::time::timeout(Duration::from_secs(3), session.disconnect()).await;
        tokio::time::sleep(Duration::from_secs(settings.runtime.reconnect_delay_sec)).await;
    }
}
