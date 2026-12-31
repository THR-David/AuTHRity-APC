use std::collections::BTreeSet;
use std::sync::Arc;
use std::fs;
use std::path::{Path, PathBuf};

use opcua::crypto::{X509, X509Data};
use opcua::nodes::AccessLevel;
use log::warn;
use opcua::server::address_space::Variable;
use opcua::server::diagnostics::NamespaceMetadata;
use opcua::server::node_manager::memory::{simple_node_manager, InMemoryNodeManager, SimpleNodeManagerImpl};
use opcua::server::{Server, ServerBuilder, ServerHandle};
use opcua::types::{BuildInfo, DateTime, NodeId, UAString, Variant, LocalizedText};
use serde_yaml::Value as YamlValue;

use crate::config;
use crate::models::NodesFile;

fn extract_host_from_opc_url(url: &str) -> Option<String> {
    let rest = url.trim().strip_prefix("opc.tcp://")?;
    let authority = rest.split('/').next()?;
    let host = if authority.starts_with('[') {
        authority.split(']').next()?.trim_start_matches('[')
    } else {
        authority.split(':').next()?
    };
    let h = host.trim();
    if h.is_empty() {
        None
    } else {
        Some(h.to_string())
    }
}

fn encode_pem(label: &str, der: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut b64 = String::with_capacity((der.len() + 2) / 3 * 4);
    for chunk in der.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        b64.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        b64.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        b64.push(if chunk.len() > 1 {
            TABLE[((n >> 6) & 0x3f) as usize] as char
        } else {
            '='
        });
        b64.push(if chunk.len() > 2 {
            TABLE[(n & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    let mut out = format!("-----BEGIN {}-----\n", label);
    for line in b64.as_bytes().chunks(64) {
        out.push_str(std::str::from_utf8(line).unwrap_or(""));
        out.push('\n');
    }
    out.push_str(&format!("-----END {}-----\n", label));
    out
}

/// Ensures the auto-generated self-signed OPC UA server certificate includes `tcp_config.host`
/// and every host/IP in `discovery_urls` inside its X.509 Subject Alternative Name (SAN).
///
/// On Linux containers (e.g. Proxmox LXC), `/etc/hosts` maps the hostname to `127.0.1.1`, so
/// default hostname-only SAN generation omits the LAN IP and triggers `BadCertificateHostNameInvalid`
/// when remote clients connect over `Basic256Sha256` + `SignAndEncrypt`.
fn ensure_server_cert_includes_configured_hosts(conf_path: &Path) {
    let Ok(raw) = fs::read_to_string(conf_path) else {
        return;
    };
    let Ok(yaml) = serde_yaml::from_str::<YamlValue>(&raw) else {
        return;
    };

    if !yaml
        .get("create_sample_keypair")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
    {
        return;
    }

    let app_name = yaml
        .get("application_name")
        .and_then(|v| v.as_str())
        .unwrap_or("AuTHRity_OPC_UA_Server");
    let app_uri = yaml
        .get("application_uri")
        .and_then(|v| v.as_str())
        .unwrap_or("authrity:opcua-server");
    let pki_dir = PathBuf::from(
        yaml.get("pki_dir")
            .and_then(|v| v.as_str())
            .unwrap_or("./pki"),
    );
    let cert_rel = yaml
        .get("certificate_path")
        .and_then(|v| v.as_str())
        .unwrap_or("own/cert.der");
    let key_rel = yaml
        .get("private_key_path")
        .and_then(|v| v.as_str())
        .unwrap_or("private/private.pem");

    let tcp_host = yaml
        .get("tcp_config")
        .and_then(|t| t.get("host"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|h| !h.is_empty())
        .unwrap_or("localhost");

    let mut required_hosts: BTreeSet<String> = BTreeSet::new();
    required_hosts.insert("localhost".to_string());
    required_hosts.insert("127.0.0.1".to_string());
    if tcp_host != "0.0.0.0" && tcp_host != "::" {
        required_hosts.insert(tcp_host.to_string());
    }
    if let Some(urls) = yaml.get("discovery_urls").and_then(|v| v.as_sequence()) {
        for u in urls.iter().filter_map(|v| v.as_str()) {
            if let Some(h) = extract_host_from_opc_url(u) {
                if h != "0.0.0.0" && h != "::" {
                    required_hosts.insert(h);
                }
            }
        }
    }

    let cert_fs_path = pki_dir.join(cert_rel);
    let key_fs_path = pki_dir.join(key_rel);

    // Check if an existing matched cert+key already covers every configured host/IP
    let mut needs_regen = !cert_fs_path.exists() || !key_fs_path.exists();
    if !needs_regen {
        match fs::read(&cert_fs_path).ok().and_then(|b| X509::from_der(&b).ok()) {
            Some(cert) => {
                for h in &required_hosts {
                    if cert.is_hostname_valid(h).is_err() {
                        println!(
                            "🔐 Regenerating OPC UA server certificate to include '{}' in SAN...",
                            h
                        );
                        needs_regen = true;
                        break;
                    }
                }
            }
            None => {
                needs_regen = true;
            }
        }
    }

    if !needs_regen {
        return;
    }

    let mut alt_host_names = vec![app_uri.to_string()];
    for h in required_hosts {
        alt_host_names.push(h);
    }
    let x509_data = X509Data {
        key_size: 2048,
        common_name: app_name.to_string(),
        organization: "AuTHRity".to_string(),
        organizational_unit: "OPC UA Server".to_string(),
        country: "NO".to_string(),
        state: String::new(),
        alt_host_names: alt_host_names.into(),
        certificate_duration_days: 3650,
    };

    match X509::cert_and_pkey(&x509_data) {
        Ok((cert, pkey)) => {
            let write_res = (|| -> std::io::Result<()> {
                if let Some(p) = cert_fs_path.parent() {
                    fs::create_dir_all(p)?;
                }
                if let Some(p) = key_fs_path.parent() {
                    fs::create_dir_all(p)?;
                }
                let cert_der = cert
                    .to_der()
                    .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, format!("{:?}", e)))?;
                let key_der = pkey
                    .to_der()
                    .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, format!("{:?}", e)))?;
                // Try PKCS#8 first, fall back to PKCS#1 header so `PrivateKey::from_pem` always round-trips cleanly
                let pkcs8_pem = encode_pem("PRIVATE KEY", key_der.as_bytes());
                let key_pem = if opcua::crypto::PrivateKey::from_pem(pkcs8_pem.as_bytes()).is_ok() {
                    pkcs8_pem
                } else {
                    encode_pem("RSA PRIVATE KEY", key_der.as_bytes())
                };
                fs::write(&cert_fs_path, cert_der)?;
                fs::write(&key_fs_path, key_pem)?;
                Ok(())
            })();
            match write_res {
                Ok(()) => println!(
                    "🔐 Generated OPC UA server certificate covering configured host '{}' ({})",
                    tcp_host,
                    cert_fs_path.display()
                ),
                Err(e) => warn!("Failed to write OPC UA server certificate/key: {}", e),
            }
        }
        Err(e) => warn!(
            "Failed to generate OPC UA server certificate with configured host SAN: {:?}",
            e
        ),
    }
}

/// Build and configure the OPC UA server
pub fn build_opcua_server() -> (Server, ServerHandle) {
    ensure_server_cert_includes_configured_hosts(Path::new(config::SERVER_CONF));

    ServerBuilder::new()
        .with_config_from(config::SERVER_CONF)
        .build_info(BuildInfo {
            product_uri: "urn:ModelPredictiveControlServer".into(),
            manufacturer_name: "David Thor".into(),
            product_name: "Rust OPC-UA".into(),
            software_version: env!("CARGO_PKG_VERSION").into(),
            build_number: "1".into(),
            build_date: DateTime::now(),
        })
        .with_node_manager(simple_node_manager(
            NamespaceMetadata { 
                namespace_uri: config::NAMESPACE_URI.to_owned(), 
                ..Default::default() 
            },
            "mpc_manager", 
        ))
        .trust_client_certs(true)
        .diagnostics_enabled(true)
        .build()
        .unwrap()
}

/// Load all YAML model files from the models directory
pub fn load_initial_models(
    ns: u16,
    node_manager: Arc<InMemoryNodeManager<SimpleNodeManagerImpl>>,
) -> usize {
    let mut models_count = 0;

    if let Err(e) = fs::create_dir_all(config::MODELS_DIR) {
        warn!("Could not create directory '{}': {}", config::MODELS_DIR, e);
    }

    if let Ok(entries) = fs::read_dir(config::MODELS_DIR) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|s| s.to_str()) == Some("yaml") {
                let model_name = path.file_stem().unwrap().to_str().unwrap();
                println!("--- Loading Model: {} ---", model_name);
                
                match add_nodes_from_file(ns, node_manager.clone(), &path, model_name) {
                    Ok(_) => {
                        println!("Successfully loaded: {}", model_name);
                        models_count += 1;
                    },
                    Err(e) => {
                        eprintln!("  ❌ Failed to load model {}: {}", model_name, e);
                        warn!("Failed to load model {}: {}", model_name, e);
                    }
                }
            }
        }
    }

    models_count
}

/// Load nodes from a YAML file and inject into the address space
pub fn add_nodes_from_file(
    ns: u16,
    manager: Arc<InMemoryNodeManager<SimpleNodeManagerImpl>>,
    path: &Path,
    model_name: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let s = fs::read_to_string(path)?;
    let nodes_file: NodesFile = serde_yaml::from_str(&s)?;
    let _ = inject_nodes(ns, manager, nodes_file, model_name)?;
    Ok(())
}

/// Summary returned by non-destructive node merge (`inject_nodes`).
#[derive(Debug, Clone, Copy, Default)]
pub struct NodeMergeSummary {
    pub created: usize,
    pub preserved: usize,
    pub resized: usize,
}

/// Inject or non-destructively merge nodes into the OPC UA address space.
/// Existing live variables retain their current operator/process values (`LowLimit`, `HighLimit`,
/// `OperatingMode`, `Robustness`, `Weight`, `PV`, `SP`, `SP_Target`, `Mode`); only missing nodes
/// are created and resized `DoubleArray` nodes (e.g. `Prediction`, `FuturePlan`) have their length updated.
pub fn inject_nodes(
    ns: u16,
    manager: Arc<InMemoryNodeManager<SimpleNodeManagerImpl>>,
    nodes_file: NodesFile,
    model_name: &str,
) -> Result<NodeMergeSummary, Box<dyn std::error::Error>> {

    let address_space = manager.address_space();
    let mut address_space = address_space.write();

    // 1. Root Folder for the Model (e.g., "DC4_RGA_2026")
    let model_root_id = NodeId::new(ns, model_name.to_string());

    if address_space.find_node(&model_root_id).is_none() {
        address_space.add_folder(&model_root_id, model_name, model_name, &NodeId::objects_folder_id());
        println!("  📁 Created root: ns={};s={}", ns, model_name);
    }

    let mut current_parent_id = model_root_id.clone();
    let mut summary = NodeMergeSummary::default();

    for spec in nodes_file.nodes {
        let node_id = NodeId::new(ns, spec.node_id.clone());
        let browse = spec.browse_name.clone().unwrap_or_else(|| spec.node_id.clone());
        let display = spec.display_name.clone().unwrap_or_else(|| browse.clone());
        let class = spec.node_class.unwrap_or_else(|| "Variable".to_string());

        match class.as_str() {
            "Object" => {
                if address_space.find_node(&node_id).is_some() {
                    if let Some(desc) = &spec.description {
                        if let Some(node) = address_space.find_node_mut(&node_id) {
                            node.as_mut_node().set_description(LocalizedText::new("en", desc));
                        }
                    }
                    summary.preserved += 1;
                } else {
                    address_space.add_folder(&node_id, &browse, &display, &model_root_id);
                    if let Some(desc) = &spec.description {
                        if let Some(node) = address_space.find_node_mut(&node_id) {
                            node.as_mut_node().set_description(LocalizedText::new("en", desc));
                        }
                    }
                    let desc_info = spec.description.as_deref().unwrap_or("");
                    println!("  📁 Object: ns={};s={} [{}]", ns, spec.node_id, desc_info);
                    summary.created += 1;
                }
                current_parent_id = node_id.clone();
            }
            "Variable" | _ => {
                let dt_str = spec.data_type.unwrap_or_else(|| "Double".to_string());
                let is_array = spec.value_rank.unwrap_or(0) == 1;
                let array_len = spec.array_dimensions.as_ref().and_then(|v| v.get(0)).cloned().unwrap_or(0);

                let initial_variant: Variant = match dt_str.to_lowercase().as_str() {
                    "double" | "f64" => {
                        let val = spec.initial_value.as_ref().and_then(|v| v.as_f64()).unwrap_or(0.0);
                        if is_array { vec![val; array_len].into() } else { val.into() }
                    }
                    "doublearray" => {
                        if let Some(YamlValue::Sequence(seq)) = &spec.initial_value {
                            let vals: Vec<f64> = seq.iter()
                                .filter_map(|v| v.as_f64())
                                .collect();
                            if vals.is_empty() {
                                vec![0.0f64].into()
                            } else {
                                Variant::from(vals)
                            }
                        } else {
                            vec![0.0f64].into()
                        }
                    }
                    "int32" | "i32" => {
                        let val = spec.initial_value.as_ref().and_then(|v| v.as_i64()).unwrap_or(0) as i32;
                        if is_array { vec![val; array_len].into() } else { val.into() }
                    }
                    "string" => {
                        let val = spec.initial_value.as_ref().and_then(|v| v.as_str()).unwrap_or("");
                        let ua_str = UAString::from(val);
                        if is_array { vec![ua_str; array_len].into() } else { ua_str.into() }
                    }
                    "stringarray" => {
                        if let Some(YamlValue::Sequence(seq)) = &spec.initial_value {
                            let vals: Vec<UAString> = seq.iter()
                                .filter_map(|v| v.as_str())
                                .map(|s| UAString::from(s))
                                .collect();
                            if vals.is_empty() {
                                vec![UAString::from("")].into()
                            } else {
                                Variant::from(vals)
                            }
                        } else {
                            vec![UAString::from("")].into()
                        }
                    }
                    "boolean" | "bool" => {
                        let val = spec.initial_value.as_ref().and_then(|v| v.as_bool()).unwrap_or(false);
                        val.into()
                    }
                    _ => 0.0f64.into(),
                };

                // Non-destructive merge: preserve existing live variable values on redeploy!
                if let Some(existing_node) = address_space.find_node_mut(&node_id) {
                    if let Some(desc) = &spec.description {
                        existing_node.as_mut_node().set_description(LocalizedText::new("en", desc));
                    }
                    if dt_str.eq_ignore_ascii_case("doublearray") {
                        if let opcua::server::address_space::NodeType::Variable(var) = existing_node {
                            let cur_len = match var.value(
                                opcua::types::TimestampsToReturn::Neither,
                                &opcua::types::NumericRange::None,
                                &opcua::types::DataEncoding::default(),
                                0.0,
                            ).value {
                                Some(Variant::Array(arr)) => arr.values.len(),
                                _ => 0,
                            };
                            let target_len = match &initial_variant {
                                Variant::Array(arr) => arr.values.len(),
                                _ => 0,
                            };
                            if target_len > 0 && cur_len != target_len {
                                let _ = var.set_value(
                                    &opcua::types::NumericRange::None,
                                    initial_variant,
                                );
                                summary.resized += 1;
                            }
                        }
                    }
                    summary.preserved += 1;
                    continue;
                }

                let mut var = Variable::new(&node_id, &browse, &display, initial_variant);
                var.set_writable(true);
                var.set_user_access_level(AccessLevel::CURRENT_READ | AccessLevel::CURRENT_WRITE);
                let _ = address_space.add_variables(vec![var], &current_parent_id);

                if let Some(desc) = &spec.description {
                    if let Some(node) = address_space.find_node_mut(&node_id) {
                        node.as_mut_node().set_description(LocalizedText::new("en", desc));
                    }
                }

                let desc_info = spec.description.as_deref().unwrap_or("");
                let unit_info = spec.engineering_units.as_deref().unwrap_or("");
                let info = if !desc_info.is_empty() || !unit_info.is_empty() {
                    format!(" [{}{}]", desc_info, if !unit_info.is_empty() { format!(" {}", unit_info) } else { String::new() })
                } else {
                    String::new()
                };
                println!("  ✅ Variable: ns={};s={} ({}){}", ns, spec.node_id, dt_str, info);
                summary.created += 1;
            }
        }
    }

    println!(
        "  ✅ Node merge complete for '{}': {} created, {} preserved live, {} arrays resized",
        model_name, summary.created, summary.preserved, summary.resized
    );
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn shipped_virtual_plant_yamls_parse_and_have_expected_rcas_nodes() {
        let models_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("models");
        let expected: [(&str, &[&str]); 3] = [
            (
                "VP_PassBalancing.yaml",
                &[
                    "VP_PassBalancing:Heartbeat",
                    "FC1_Bias:Mode",
                    "FC1_Bias:SP",
                    "FC1_Bias:SP_Target",
                ],
            ),
            (
                "VP_Splitter.yaml",
                &[
                    "VP_Splitter:Heartbeat",
                    "FC_REFLUX_SP:Mode",
                    "FC_REFLUX_SP:SP",
                    "FC_REFLUX_SP:SP_Target",
                    "FC_FEED_SP:Mode",
                    "TI_FEED_PV:PV",
                    "AI_TOP_C4:PV",
                ],
            ),
            (
                "VP_HeavyOilFractionator.yaml",
                &[
                    "VP_HeavyOilFractionator:Heartbeat",
                    "VP_HeavyOilFractionator:Eps1",
                    "TOP_DRAW_SP:Mode",
                    "TOP_DRAW_SP:SP",
                    "TOP_DRAW_SP:SP_Target",
                    "TOP_EP_CV:PV",
                    "INT_REFLUX_DV:PV",
                ],
            ),
        ];

        for (file_name, required_ids) in expected {
            let path = models_dir.join(file_name);
            let raw = fs::read_to_string(&path)
                .unwrap_or_else(|e| panic!("Failed to read {}: {}", path.display(), e));
            let parsed: NodesFile = serde_yaml::from_str(&raw)
                .unwrap_or_else(|e| panic!("Failed to parse {}: {}", path.display(), e));
            let node_ids: Vec<&str> = parsed.nodes.iter().map(|n| n.node_id.as_str()).collect();
            for req in required_ids {
                assert!(
                    node_ids.contains(req),
                    "{} missing required nodeId '{}'",
                    file_name,
                    req
                );
            }
            // Enforce AuTHRity 2.0 pure-RCAS invariant: never emit ModeTarget
            assert!(
                !node_ids.iter().any(|id| id.ends_with(":ModeTarget")),
                "{} must not contain legacy ModeTarget nodes",
                file_name
            );
        }
    }

    #[test]
    fn server_cert_auto_includes_configured_lan_ip_and_regenerates_on_change() {
        let tmp_dir = std::env::temp_dir().join(format!(
            "authrity_opcua_cert_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp_dir);
        fs::create_dir_all(&tmp_dir).unwrap();

        let pki_dir = tmp_dir.join("pki");
        let conf_path = tmp_dir.join("serversettings.env");
        let write_conf = |host: &str| {
            let content = format!(
                "application_name: AuTHRity_OPC_UA_Server\n\
                 application_uri: authrity:opcua-server\n\
                 create_sample_keypair: true\n\
                 certificate_path: own/cert.der\n\
                 private_key_path: private/private.pem\n\
                 pki_dir: {}\n\
                 tcp_config:\n\
                   host: {}\n\
                   port: 4855\n\
                 discovery_urls:\n\
                 - opc.tcp://{}:4855/\n",
                pki_dir.display(),
                host,
                host
            );
            fs::write(&conf_path, content).unwrap();
        };

        // 1. Fresh generation covers configured LAN IP + localhost
        write_conf("192.168.1.10");
        ensure_server_cert_includes_configured_hosts(&conf_path);

        let cert_bytes = fs::read(pki_dir.join("own/cert.der")).expect("cert.der created");
        let key_bytes = fs::read(pki_dir.join("private/private.pem")).expect("private.pem created");
        let _pkey = opcua::crypto::PrivateKey::from_pem(&key_bytes).expect("valid PEM private key");
        let cert = X509::from_der(&cert_bytes).expect("valid DER cert");
        assert!(cert.is_hostname_valid("192.168.1.10").is_ok());
        assert!(cert.is_hostname_valid("localhost").is_ok());
        assert!(cert.is_hostname_valid("127.0.0.1").is_ok());
        assert!(cert.is_hostname_valid("192.168.1.25").is_err());

        // 2. Changing configured host triggers automatic regeneration covering the new IP
        write_conf("192.168.1.25");
        ensure_server_cert_includes_configured_hosts(&conf_path);

        let cert2_bytes = fs::read(pki_dir.join("own/cert.der")).expect("cert.der regenerated");
        let cert2 = X509::from_der(&cert2_bytes).expect("valid regenerated DER cert");
        assert!(cert2.is_hostname_valid("192.168.1.25").is_ok());

        let _ = fs::remove_dir_all(&tmp_dir);
    }
}
