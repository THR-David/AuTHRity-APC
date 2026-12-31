use std::sync::Arc;
use std::fs;
use std::path::Path;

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

/// Build and configure the OPC UA server
pub fn build_opcua_server() -> (Server, ServerHandle) {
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
}
