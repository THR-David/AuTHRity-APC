use anyhow::{anyhow, Result};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::broadcast;
use tokio::sync::mpsc::Receiver;

use crate::infrastructure::InfrastructureConfig;
use opcua::{
    client::{ClientBuilder, DataChangeCallback, IdentityToken, Session},
    crypto::{PrivateKey, X509},
    types::{
        AttributeId, MessageSecurityMode, MonitoredItemCreateRequest, MonitoringMode, MonitoringParameters,
        NodeId, NumericRange, ReadValueId, TimestampsToReturn, UserTokenPolicy, Variant,
    },
};

// --- DATA STRUCTURES ---

#[derive(Debug)]
pub enum OpcCommand {
    WriteNumber(String, f64),
    WriteString(String, String),
    WriteBool(String, bool),
    ReadAll,
    Reconnect,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OpcUpdate {
    pub node_id: String,
    pub value: serde_json::Value,
    pub timestamp: String,
    pub status: u32,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct NodesFile {
    pub nodes: Vec<NodeSpec>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct NodeSpec {
    #[serde(rename(deserialize = "nodeId"))]
    pub node_id: String,
    #[serde(rename(deserialize = "nodeClass"))]
    pub node_class: Option<String>,
    #[serde(rename(deserialize = "dataType"))]
    pub data_type: Option<String>,
    pub description: Option<String>,
}

// --- HELPER: BROADCAST SYSTEM STATUS ---
fn broadcast_sys(tx: &broadcast::Sender<OpcUpdate>, tag: &str, val: i32) {
    let _ = tx.send(OpcUpdate {
        node_id: format!("System:{}", tag),
        value: serde_json::json!(val),
        timestamp: chrono::Local::now().to_rfc3339(),
        status: 1,
    });
}

fn broadcast_sys_text(tx: &broadcast::Sender<OpcUpdate>, tag: &str, val: &str) {
    let _ = tx.send(OpcUpdate {
        node_id: format!("System:{}", tag),
        value: serde_json::json!(val),
        timestamp: chrono::Local::now().to_rfc3339(),
        status: 1,
    });
}

// --- MAIN WORKER ---

pub async fn run_opc_worker(
    settings: crate::config::AppSettings,
    mut cmd_rx: tokio::sync::mpsc::Receiver<OpcCommand>,
    tx: broadcast::Sender<OpcUpdate>,
) -> Result<()> {
    
    let pki_dir = std::path::PathBuf::from(&settings.paths.pki_dir);
    let _ = std::fs::create_dir_all(&pki_dir);

    let mut client_builder = ClientBuilder::new()
        .application_name(&settings.identity.app_name)
        .application_uri(&settings.identity.app_uri)
        .trust_server_certs(settings.identity.trust_server_certs)
        .create_sample_keypair(settings.identity.auto_create_keys) 
        .session_retry_limit(3)
        .pki_dir(pki_dir.clone())
        .certificate_path(&settings.paths.cert_path)
        .private_key_path(&settings.paths.key_path)
        .client()
        .map_err(|e| anyhow!("Failed to build client: {:?}", e))?;

    let cert_fs_path = pki_dir.join(&settings.paths.cert_path);
    let key_fs_path = pki_dir.join(&settings.paths.key_path);

    let mut heartbeat_counter = 0;
    let mut connect_failures: u32 = 0;
    let base_retry = settings.runtime.reconnect_delay_sec.max(2);

    loop {
        // Dynamic Config Lookup: Prioritize SQLite infrastructure settings over settings.toml
        let mut target_endpoint = settings.opcua.endpoint_url.clone();
        let mut target_security_policy = settings.opcua.security_policy.clone();
        let mut target_security_mode = parse_message_mode(&settings.opcua.message_mode);
        let mut target_auth_mode = settings.auth.mode.as_str().to_string();
        let mut target_username = settings.auth.username.clone().unwrap_or_default();
        let mut target_password = settings.auth.password.clone().unwrap_or_default();
        
        if let Ok(infra) = crate::infrastructure::InfrastructureConfig::load_from_db(&settings.hmi_auth.database_url).await {
             if let Some(opc_srv) = infra.opc_servers.first() {
                 if let Some(ep) = &opc_srv.opc_endpoint {
                     if !ep.is_empty() {
                         target_endpoint = ep.clone();
                     }
                 }
             }

             target_security_policy = infra.hmi_client.security_policy.clone();
             target_security_mode = parse_message_mode(&infra.hmi_client.security_mode);
             target_auth_mode = infra.hmi_client.auth_mode.clone();
               let (resolved_username, resolved_password) = infra.resolve_hmi_username_password();
               target_username = resolved_username.unwrap_or_default();
               target_password = resolved_password.unwrap_or_default();
        }

        println!("🔄 HMI Worker: Connecting to {}...", target_endpoint);
        broadcast_sys(&tx, "PlcConnection", 0);

        let (user_token_policy, identity_token) = match normalize_auth_mode(&target_auth_mode).as_str() {
            "anonymous" => (
                UserTokenPolicy {
                    token_type: opcua::types::UserTokenType::Anonymous,
                    ..Default::default()
                },
                IdentityToken::Anonymous,
            ),
            "username" => {
                if target_username.trim().is_empty() || target_password.trim().is_empty() {
                    connect_failures = connect_failures.saturating_add(1);
                    let delay = compute_retry_delay(base_retry, connect_failures, true);
                    broadcast_sys(&tx, "PlcAuthError", 1);
                    broadcast_sys_text(&tx, "PlcLastError", "Username auth selected but username/password is empty");
                    println!(
                        "❌ Username auth selected but credentials are empty. Retrying in {}s...",
                        delay
                    );
                    let _ = wait_retry_or_reconnect(&mut cmd_rx, delay).await;
                    continue;
                }
                (
                    UserTokenPolicy {
                        token_type: opcua::types::UserTokenType::UserName,
                        ..Default::default()
                    },
                    IdentityToken::UserName(target_username.clone(), target_password.clone().into()),
                )
            }
            _ => {
                let x509_res = std::fs::read(&cert_fs_path)
                    .map_err(|e| anyhow!("Failed to read {}: {}", cert_fs_path.display(), e))
                    .and_then(|bytes| X509::from_der(&bytes).map_err(|e| anyhow!("Invalid cert {}: {:?}", cert_fs_path.display(), e)));
                let key_res = std::fs::read(&key_fs_path)
                    .map_err(|e| anyhow!("Failed to read {}: {}", key_fs_path.display(), e))
                    .and_then(|bytes| PrivateKey::from_pem(&bytes).map_err(|e| anyhow!("Invalid key {}: {:?}", key_fs_path.display(), e)));
                match (x509_res, key_res) {
                    (Ok(x509), Ok(private_key)) => (
                        UserTokenPolicy {
                            token_type: opcua::types::UserTokenType::Certificate,
                            ..Default::default()
                        },
                        IdentityToken::X509(Box::new(x509), Box::new(private_key)),
                    ),
                    (Err(e), _) | (_, Err(e)) => {
                        connect_failures = connect_failures.saturating_add(1);
                        let delay = compute_retry_delay(base_retry, connect_failures, true);
                        broadcast_sys(&tx, "PlcAuthError", 1);
                        broadcast_sys_text(&tx, "PlcLastError", &e.to_string());
                        println!("❌ X.509 identity load failed: {}. Retrying in {}s...", e, delay);
                        let _ = wait_retry_or_reconnect(&mut cmd_rx, delay).await;
                        continue;
                    }
                }
            }
        };

        let session = match client_builder.connect_to_matching_endpoint(
            (
                target_endpoint.as_str(),
                target_security_policy.as_str(),
                target_security_mode,
                user_token_policy,
            ),
            identity_token,
        ).await {
            Ok((s, handle)) => {
                let _ = handle.spawn();
                s
            },
            Err(e) => {
                connect_failures = connect_failures.saturating_add(1);
                let error_text = e.to_string();
                let lowered = error_text.to_ascii_lowercase();
                let is_auth_error = lowered.contains("baduseraccessdenied")
                    || lowered.contains("identity")
                    || lowered.contains("user access denied")
                    || lowered.contains("badidentitytoken");
                let delay = compute_retry_delay(base_retry, connect_failures, is_auth_error);
                if is_auth_error {
                    broadcast_sys(&tx, "PlcAuthError", 1);
                }
                broadcast_sys_text(&tx, "PlcLastError", &error_text);
                println!("❌ Connection Error: {}. Retrying in {}s...", e, delay);
                broadcast_sys(&tx, "PlcConnection", 0);
                let _ = wait_retry_or_reconnect(&mut cmd_rx, delay).await;
                continue;
            }
        };

        if let Err(err_text) = validate_session_connection(&session).await {
            connect_failures = connect_failures.saturating_add(1);
            let lowered = err_text.to_ascii_lowercase();
            let is_auth_error = lowered.contains("badidentitytokenrejected")
                || lowered.contains("badidentitytoken")
                || lowered.contains("baduseraccessdenied")
                || lowered.contains("identity")
                || lowered.contains("user access denied")
                || lowered.contains("authenticate");
            let delay = compute_retry_delay(base_retry, connect_failures, is_auth_error);
            if is_auth_error {
                broadcast_sys(&tx, "PlcAuthError", 1);
            }
            broadcast_sys_text(&tx, "PlcLastError", &err_text);
            broadcast_sys(&tx, "PlcConnection", 0);
            println!("❌ Session validation failed: {}. Retrying in {}s...", err_text, delay);
            let _ = wait_retry_or_reconnect(&mut cmd_rx, delay).await;
            continue;
        }

        connect_failures = 0;
        broadcast_sys(&tx, "PlcAuthError", 0);
        broadcast_sys_text(&tx, "PlcLastError", "");

        println!("✅ Connected via OPC UA!");
        broadcast_sys(&tx, "PlcConnection", 1);
        
        tokio::time::sleep(Duration::from_secs(1)).await;

        // --- SUBSCRIBE & COLLECT TAGS ---
        let ns = settings.opcua.namespace_index;
        let mut all_monitored_nodes: Vec<NodeId> = Vec::new();
        let mut subscribed_node_ids: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut node_data_types: std::collections::HashMap<String, String> = std::collections::HashMap::new();
        let http_client = Client::builder()
            .timeout(Duration::from_secs(3))
            .build()
            .unwrap_or_else(|_| Client::new());

        let opc_mgmt_url: Option<String> =
            InfrastructureConfig::load_from_db(&settings.hmi_auth.database_url)
                .await
                .ok()
                .and_then(|infra| infra.opc_servers.first().map(|s| s.url.clone()));

        if let Some(mgmt_url) = opc_mgmt_url.as_deref() {
            println!("🔍 Discovering nodes from: {}", mgmt_url);
            let added = sync_new_nodes_from_opc_api(
                &http_client,
                mgmt_url,
                &session,
                ns,
                &mut all_monitored_nodes,
                &mut subscribed_node_ids,
                &mut node_data_types,
                &tx,
            )
            .await;
            println!("✅ Worker Ready. Tracking {} tags (+{} newly subscribed).", all_monitored_nodes.len(), added);
        } else {
            println!("✅ Worker Ready. Tracking {} tags.", all_monitored_nodes.len());
        }

        let mut discovery_ticks: u32 = 0;

        // 5. Main Loop
        loop {
            tokio::select! {
                Some(cmd) = cmd_rx.recv() => {
                    match cmd {
                        OpcCommand::WriteNumber(node_id, value) => {
                            let variant = numeric_variant_for_node(
                                &node_id,
                                node_data_types.get(&node_id).map(String::as_str),
                                value,
                            );
                            println!("📝 Writing {:?} to {}", variant, node_id);
                            let node_to_write = NodeId::new(ns, node_id.clone());
                            let write_value = opcua::types::DataValue::new_now(variant);

                            let write_req = opcua::types::WriteValue {
                                node_id: node_to_write,
                                attribute_id: AttributeId::Value as u32,
                                index_range: NumericRange::None,
                                value: write_value,
                            };

                            match session.write(&[write_req]).await {
                                Ok(results) => {
                                    if let Some(code) = results.first().filter(|c| c.is_bad()) {
                                        println!("❌ OPC UA server rejected write to {}: {}", node_id, code);
                                    }
                                }
                                Err(e) => println!("❌ Write Transport Error on {}: {}", node_id, e),
                            }
                        },

                        OpcCommand::WriteString(node_id, value) => {
                            println!("📝 Writing string '{}' to {}", value, node_id);
                            let node_to_write = NodeId::new(ns, node_id.clone());
                            let write_value = opcua::types::DataValue::new_now(opcua::types::Variant::String(value.into()));

                            let write_req = opcua::types::WriteValue {
                                node_id: node_to_write,
                                attribute_id: AttributeId::Value as u32,
                                index_range: NumericRange::None,
                                value: write_value,
                            };

                            match session.write(&[write_req]).await {
                                Ok(results) => {
                                    if let Some(code) = results.first().filter(|c| c.is_bad()) {
                                        println!("❌ OPC UA server rejected string write to {}: {}", node_id, code);
                                    }
                                }
                                Err(e) => println!("❌ Write Transport Error on {}: {}", node_id, e),
                            }
                        },

                        OpcCommand::WriteBool(node_id, value) => {
                            println!("📝 Writing bool {} to {}", value, node_id);
                            let node_to_write = NodeId::new(ns, node_id.clone());
                            let write_value = opcua::types::DataValue::new_now(opcua::types::Variant::Boolean(value));

                            let write_req = opcua::types::WriteValue {
                                node_id: node_to_write,
                                attribute_id: AttributeId::Value as u32,
                                index_range: NumericRange::None,
                                value: write_value,
                            };

                            match session.write(&[write_req]).await {
                                Ok(results) => {
                                    if let Some(code) = results.first().filter(|c| c.is_bad()) {
                                        println!("❌ OPC UA server rejected bool write to {}: {}", node_id, code);
                                    }
                                }
                                Err(e) => println!("❌ Write Transport Error on {}: {}", node_id, e),
                            }
                        },
                        
                        OpcCommand::ReadAll => {
                            println!("♻️ Refreshing all tags for new client...");
                            if let Some(mgmt_url) = opc_mgmt_url.as_deref() {
                                let added = sync_new_nodes_from_opc_api(
                                    &http_client,
                                    mgmt_url,
                                    &session,
                                    ns,
                                    &mut all_monitored_nodes,
                                    &mut subscribed_node_ids,
                                    &mut node_data_types,
                                    &tx,
                                )
                                .await;
                                if added > 0 {
                                    println!("🆕 Auto-subscribed {} newly deployed OPC UA tags (total {}).", added, all_monitored_nodes.len());
                                }
                            }
                            if !all_monitored_nodes.is_empty() {
                                let _ = read_and_broadcast(&session, &all_monitored_nodes, &tx).await;
                                broadcast_sys(&tx, "PlcConnection", 1);
                            }
                        },
                        OpcCommand::Reconnect => {
                            println!("🔁 Reconnect requested by settings change.");
                            break;
                        }
                    }
                }

                _ = tokio::time::sleep(Duration::from_secs(1)) => {
                    heartbeat_counter += 1;
                    if heartbeat_counter > 999 { heartbeat_counter = 0; }
                    broadcast_sys(&tx, "Heartbeat", heartbeat_counter);
                    broadcast_sys(&tx, "PlcConnection", 1);

                    let ping_node = ReadValueId {
                        node_id: NodeId::new(0, 2259), 
                        attribute_id: AttributeId::Value as u32,
                        index_range: NumericRange::None,
                        data_encoding: opcua::types::QualifiedName::null(),
                    };
                    
                    if let Err(_) = session.read(&[ping_node], TimestampsToReturn::Neither, 0.0).await {
                        println!("⚠️ Heartbeat Failed. Reconnecting...");
                        break; 
                    }

                    // Periodically pick up newly hot-reloaded models or tags (e.g. from remote controller hosts)
                    discovery_ticks += 1;
                    if discovery_ticks >= 15 {
                        discovery_ticks = 0;
                        if let Some(mgmt_url) = opc_mgmt_url.as_deref() {
                            let added = sync_new_nodes_from_opc_api(
                                &http_client,
                                mgmt_url,
                                &session,
                                ns,
                                &mut all_monitored_nodes,
                                &mut subscribed_node_ids,
                                &mut node_data_types,
                                &tx,
                            )
                            .await;
                            if added > 0 {
                                println!("🆕 Auto-subscribed {} newly deployed OPC UA tags (total {}).", added, all_monitored_nodes.len());
                            }
                        }
                    }
                }
            }
        }
    }
}

// --- HELPER: INCREMENTAL DISCOVERY & SUBSCRIPTION FOR HOT-RELOADED MODELS ---

async fn sync_new_nodes_from_opc_api(
    client: &Client,
    mgmt_url: &str,
    session: &Arc<Session>,
    ns: u16,
    all_monitored_nodes: &mut Vec<NodeId>,
    subscribed_node_ids: &mut std::collections::HashSet<String>,
    node_data_types: &mut std::collections::HashMap<String, String>,
    tx: &broadcast::Sender<OpcUpdate>,
) -> usize {
    let mut newly_added = 0usize;
    let Ok(resp) = client.get(format!("{}/api/nodes", mgmt_url)).send().await else {
        return 0;
    };
    let Ok(models) = resp.json::<Vec<String>>().await else {
        return 0;
    };

    for model_id in models {
        let model_url = format!("{}/api/nodes/{}", mgmt_url, model_id);
        let Ok(resp) = client.get(&model_url).send().await else { continue; };
        let Ok(content) = resp.text().await else { continue; };
        let Ok(nodes_file) = serde_yaml::from_str::<NodesFile>(&content) else { continue; };

        let mut delta_nodes = Vec::new();
        for spec in nodes_file.nodes {
            if let Some(dt) = &spec.data_type {
                node_data_types.insert(spec.node_id.clone(), dt.clone());
            }
            if spec.node_class.as_deref() != Some("Object")
                && !subscribed_node_ids.contains(&spec.node_id)
            {
                delta_nodes.push(spec);
            }
        }

        if delta_nodes.is_empty() {
            continue;
        }

        let delta_ids: Vec<String> = delta_nodes.iter().map(|n| n.node_id.clone()).collect();
        match subscribe_to_nodes(session, ns, NodesFile { nodes: delta_nodes }, tx.clone()).await {
            Ok(nodes) => {
                newly_added += nodes.len();
                all_monitored_nodes.extend(nodes);
                subscribed_node_ids.extend(delta_ids);
            }
            Err(e) => println!("   -> Failed to subscribe new nodes for {}: {}", model_id, e),
        }
    }

    newly_added
}

// --- HELPER: SUBSCRIBE FROM YAML FLAT LIST ---

async fn subscribe_to_nodes(
    session: &Arc<Session>,
    ns: u16,
    nodes_file: NodesFile,
    tx: broadcast::Sender<OpcUpdate>,
) -> Result<Vec<NodeId>> {
    
    // Filter out Objects, keep variables
    let variables: Vec<NodeId> = nodes_file.nodes.into_iter()
        .filter(|n| n.node_class.as_deref() != Some("Object"))
        .map(|n| NodeId::new(ns, n.node_id))
        .collect();

    if variables.is_empty() { return Ok(vec![]); }

    let tx_cb = tx.clone(); 

    let callback = DataChangeCallback::new(move |dv, item| {
        let node_id_obj = &item.item_to_monitor().node_id;
        let node_id = match &node_id_obj.identifier {
            opcua::types::Identifier::String(s) => s.to_string(),
            opcua::types::Identifier::Numeric(n) => n.to_string(),
            _ => node_id_obj.to_string(), 
        };
        
        let value = if let Some(ref val) = dv.value {
            variant_to_json(val)
        } else {
            serde_json::Value::Null
        };

        let _ = tx_cb.send(OpcUpdate {
            node_id, 
            value,
            timestamp: chrono::Local::now().to_rfc3339(),
            status: dv.status.map(|s| s.bits()).unwrap_or(0),
        });
    });

    let sub_id = session.create_subscription(
        Duration::from_secs(1),
        100, 10, 0, 0, true, callback
    ).await.map_err(|e| anyhow!("Failed to create subscription: {}", e))?;

    let items_req: Vec<MonitoredItemCreateRequest> = variables.iter().enumerate()
        .map(|(i, node_id)| {
            MonitoredItemCreateRequest {
                item_to_monitor: ReadValueId {
                    node_id: node_id.clone(),
                    attribute_id: AttributeId::Value as u32,
                    index_range: NumericRange::None,
                    data_encoding: opcua::types::QualifiedName::null(),
                },
                monitoring_mode: MonitoringMode::Reporting,
                requested_parameters: MonitoringParameters {
                    client_handle: i as u32 + 1,
                    sampling_interval: 250.0,
                    filter: Default::default(),
                    queue_size: 1,
                    discard_oldest: true,
                },
            }
        }).collect();

    // Chunk monitored item creation so large models never hit OPC UA server operation/message limits
    for chunk in items_req.chunks(100) {
        let _ = session
            .create_monitored_items(sub_id, TimestampsToReturn::Both, chunk.to_vec())
            .await?;
    }

    read_and_broadcast(session, &variables, &tx).await?;

    Ok(variables)
}

async fn read_and_broadcast(
    session: &Arc<Session>,
    nodes: &[NodeId],
    tx: &broadcast::Sender<OpcUpdate>
) -> Result<()> {
    // Chunk bulk reads (50 nodes per request) so multi-controller REFRESH never exceeds
    // OPC UA max_nodes_per_read or max_message_size (especially with 360-pt Prediction arrays).
    const READ_CHUNK_SIZE: usize = 50;

    for node_chunk in nodes.chunks(READ_CHUNK_SIZE) {
        let read_ids: Vec<ReadValueId> = node_chunk
            .iter()
            .map(|node_id| ReadValueId {
                node_id: node_id.clone(),
                attribute_id: AttributeId::Value as u32,
                index_range: NumericRange::None,
                data_encoding: opcua::types::QualifiedName::null(),
            })
            .collect();

        match session.read(&read_ids, TimestampsToReturn::Both, 0.0).await {
            Ok(results) => {
                for (i, val) in results.iter().enumerate() {
                    let value = if let Some(ref variant) = val.value {
                        variant_to_json(variant)
                    } else {
                        serde_json::Value::Null
                    };

                    let node_id_str = match &node_chunk[i].identifier {
                        opcua::types::Identifier::String(s) => s.to_string(),
                        opcua::types::Identifier::Numeric(n) => n.to_string(),
                        _ => node_chunk[i].to_string(),
                    };

                    let _ = tx.send(OpcUpdate {
                        node_id: node_id_str,
                        value,
                        timestamp: chrono::Local::now().to_rfc3339(),
                        status: val.status.map(|s| s.bits()).unwrap_or(0),
                    });
                }
            }
            Err(e) => {
                eprintln!(
                    "⚠️ OPC UA chunked ReadAll failed ({} nodes, first={}): {}",
                    node_chunk.len(),
                    node_chunk.first().map(|n| n.to_string()).unwrap_or_default(),
                    e
                );
            }
        }
    }
    Ok(())
}

fn variant_to_json(var: &Variant) -> serde_json::Value {
    match var {
        Variant::Double(d) => serde_json::json!(d),
        Variant::Float(f) => serde_json::json!(f),
        Variant::Int32(i) => serde_json::json!(i),
        Variant::Int64(i) => serde_json::json!(i),
        Variant::UInt32(u) => serde_json::json!(u),
        Variant::UInt64(u) => serde_json::json!(u),
        Variant::Boolean(b) => serde_json::json!(b),
        Variant::String(s) => serde_json::json!(s.as_ref()),
        Variant::Array(arr) => {
            let json_arr: Vec<serde_json::Value> = arr.values.iter()
                .map(variant_to_json)
                .collect();
            serde_json::Value::Array(json_arr)
        },
        _ => serde_json::json!("Unsupported"),
    }
}

fn parse_message_mode(mode: &str) -> MessageSecurityMode {
    match mode.trim().to_ascii_lowercase().as_str() {
        "none" => MessageSecurityMode::None,
        "sign" => MessageSecurityMode::Sign,
        "signandencrypt" | "sign_and_encrypt" | "sign&encrypt" => MessageSecurityMode::SignAndEncrypt,
        _ => MessageSecurityMode::SignAndEncrypt,
    }
}

fn normalize_auth_mode(mode: &str) -> String {
    match mode.trim().to_ascii_lowercase().as_str() {
        "anonymous" | "anon" => "anonymous".to_string(),
        "credentials" | "credential" | "username/password" | "username" => "username".to_string(),
        "certificate" | "cert" | "x509" => "x509".to_string(),
        _ => "username".to_string(),
    }
}

fn compute_retry_delay(base_retry: u64, failures: u32, auth_related: bool) -> u64 {
    let multiplier = if auth_related { 3 } else { 1 };
    let power = failures.saturating_sub(1).min(3);
    let exponential = 1u64 << power;
    (base_retry * multiplier * exponential).min(60)
}

async fn wait_retry_or_reconnect(cmd_rx: &mut Receiver<OpcCommand>, delay_secs: u64) -> bool {
    let sleeper = tokio::time::sleep(Duration::from_secs(delay_secs));
    tokio::pin!(sleeper);

    loop {
        tokio::select! {
            _ = &mut sleeper => return false,
            cmd = cmd_rx.recv() => {
                match cmd {
                    Some(OpcCommand::Reconnect) => return true,
                    Some(_) => continue,
                    None => return false,
                }
            }
        }
    }
}

async fn validate_session_connection(session: &Arc<Session>) -> std::result::Result<(), String> {
    let ping_node = ReadValueId {
        node_id: NodeId::new(0, 2259),
        attribute_id: AttributeId::Value as u32,
        index_range: NumericRange::None,
        data_encoding: opcua::types::QualifiedName::null(),
    };

    let mut last_error = String::new();
    for _ in 0..6 {
        match session.read(&[ping_node.clone()], TimestampsToReturn::Neither, 0.0).await {
            Ok(values) => {
                if let Some(value) = values.first() {
                    if let Some(status) = value.status {
                        if status.is_bad() {
                            let status_text = format!("{:?}", status).to_ascii_lowercase();
                            let is_auth_or_session = status_text.contains("identity")
                                || status_text.contains("access")
                                || status_text.contains("session")
                                || status_text.contains("user");
                            if is_auth_or_session {
                                return Err(format!("OPC read status: {:?}", status));
                            }

                            if status_text.contains("notconnected") {
                                last_error = format!("OPC read status: {:?}", status);
                                tokio::time::sleep(Duration::from_millis(300)).await;
                                continue;
                            }
                        }
                    }
                }
                return Ok(());
            }
            Err(e) => {
                let err_text = e.to_string();
                if err_text.to_ascii_lowercase().contains("badnotconnected") {
                    last_error = err_text;
                    tokio::time::sleep(Duration::from_millis(300)).await;
                    continue;
                }
                return Err(err_text);
            }
        }
    }

    Err(if last_error.is_empty() {
        "OPC session validation failed".to_string()
    } else {
        last_error
    })
}

/// Choose the exact OPC UA Variant type matching the server node's declared `dataType`
/// (with suffix-based fallback for standard AuTHRity Int32 control/tuning nodes).
fn numeric_variant_for_node(node_id: &str, declared_type: Option<&str>, value: f64) -> Variant {
    match declared_type.map(|t| t.trim().to_ascii_lowercase()).as_deref() {
        Some("int32") => Variant::Int32(value.round() as i32),
        Some("int64") => Variant::Int64(value.round() as i64),
        Some("uint32") => Variant::UInt32(value.round().max(0.0) as u32),
        Some("uint64") => Variant::UInt64(value.round().max(0.0) as u64),
        Some("float") => Variant::Float(value as f32),
        Some("double") => Variant::Double(value),
        _ => {
            let suffix = node_id.rsplit(':').next().unwrap_or("");
            if matches!(
                suffix,
                "OperatingMode"
                    | "Heartbeat"
                    | "Mode"
                    | "RankHigh"
                    | "RankLow"
                    | "SolverStatus"
                    | "PredictionHorizon"
                    | "ControlHorizon"
                    | "ActiveConstraints"
            ) {
                Variant::Int32(value.round() as i32)
            } else {
                Variant::Double(value)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numeric_variant_matches_declared_and_known_int32_nodes() {
        assert_eq!(
            numeric_variant_for_node("VP_Splitter:OperatingMode", Some("Int32"), 1.0),
            Variant::Int32(1)
        );
        assert_eq!(
            numeric_variant_for_node("VP_Splitter:OperatingMode", None, 2.0),
            Variant::Int32(2)
        );
        assert_eq!(
            numeric_variant_for_node("AI_TOP_C4:RankHigh", None, 30.0),
            Variant::Int32(30)
        );
        assert_eq!(
            numeric_variant_for_node("AI_TOP_C4:HighLimit", Some("Double"), 3.2),
            Variant::Double(3.2)
        );
    }

    #[test]
    fn nodes_file_deserializes_camel_case_yaml_and_serializes_snake_case_json() {
        let yaml = r#"
nodes:
  - nodeId: "VP_Splitter:ControlNodes"
    nodeClass: Object
    description: "Splitter System"
  - nodeId: "VP_Splitter:OperatingMode"
    nodeClass: Variable
    dataType: Int32
"#;
        let parsed: NodesFile = serde_yaml::from_str(yaml).expect("parse YAML");
        assert_eq!(parsed.nodes.len(), 2);
        assert_eq!(parsed.nodes[0].node_id, "VP_Splitter:ControlNodes");
        assert_eq!(parsed.nodes[0].node_class.as_deref(), Some("Object"));
        assert_eq!(parsed.nodes[1].data_type.as_deref(), Some("Int32"));

        let json = serde_json::to_value(&parsed).expect("serialize JSON");
        assert_eq!(json["nodes"][0]["node_id"], "VP_Splitter:ControlNodes");
        assert_eq!(json["nodes"][0]["node_class"], "Object");
        assert_eq!(json["nodes"][1]["data_type"], "Int32");
    }
}
