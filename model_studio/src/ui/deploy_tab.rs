// src/ui/deploy_tab.rs
// Import/Export (AuTHRity JSON, OPC UA YAML, Legacy DMC .mdl/.txt) & Direct HTTP Deploy

use crate::model::StudioModel;
use crate::theme::ThemeTokens;
use authrity_apc_engine::config::UnifiedModel;
use eframe::egui::{self, RichText};

pub struct DeployTabState {
    pub supervisor_url: String,
    pub supervisor_api_key: String,
    pub opc_api_url: String,
    pub status_message: String,
    pub preview_mode: PreviewKind,
}

#[derive(PartialEq, Eq)]
pub enum PreviewKind {
    Json,
    Yaml,
}

impl Default for DeployTabState {
    fn default() -> Self {
        Self {
            supervisor_url: "http://127.0.0.1:8080".to_string(),
            supervisor_api_key: String::new(),
            opc_api_url: "http://127.0.0.1:9090".to_string(),
            status_message: "Ready.".to_string(),
            preview_mode: PreviewKind::Json,
        }
    }
}

impl DeployTabState {
    pub fn trigger_open_json(&mut self, model: &mut StudioModel) {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("AuTHRity Model JSON", &["json"])
            .pick_file()
        {
            match UnifiedModel::load(path.to_string_lossy().as_ref()) {
                Ok(u) => {
                    *model = StudioModel::from_unified_model(u);
                    self.status_message = format!("Loaded JSON: {}", path.display());
                }
                Err(e) => {
                    self.status_message = format!("Error loading JSON: {}", e);
                }
            }
        }
    }

    pub fn trigger_import_legacy(&mut self, model: &mut StudioModel) {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("Legacy DMC Model", &["mdl", "txt"])
            .pick_file()
        {
            match std::fs::read_to_string(&path) {
                Ok(txt) => {
                    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("Imported_DMC");
                    match StudioModel::import_legacy_dmc_text(&txt, stem) {
                        Ok(m) => {
                            *model = m;
                            self.status_message = format!("Imported legacy DMC: {}", path.display());
                        }
                        Err(e) => self.status_message = format!("Legacy import error: {}", e),
                    }
                }
                Err(e) => self.status_message = format!("Read error: {}", e),
            }
        }
    }

    pub fn trigger_save_json(&mut self, model: &StudioModel) {
        if let Some(path) = rfd::FileDialog::new()
            .set_file_name(format!("{}.json", model.clean_name()))
            .add_filter("JSON", &["json"])
            .save_file()
        {
            match model.to_json_pretty().and_then(|s| Ok(std::fs::write(&path, s)?)) {
                Ok(()) => self.status_message = format!("Saved Model JSON to {}", path.display()),
                Err(e) => self.status_message = format!("Save error: {}", e),
            }
        }
    }

    pub fn trigger_save_yaml(&mut self, model: &StudioModel) {
        if let Some(path) = rfd::FileDialog::new()
            .set_file_name(format!("{}.yaml", model.clean_name()))
            .add_filter("YAML", &["yaml", "yml"])
            .save_file()
        {
            let yaml = model.to_opcua_yaml();
            match std::fs::write(&path, yaml) {
                Ok(()) => self.status_message = format!("Saved OPC UA YAML to {}", path.display()),
                Err(e) => self.status_message = format!("Save error: {}", e),
            }
        }
    }
}

pub fn show(
    ui: &mut egui::Ui,
    model: &mut StudioModel,
    state: &mut DeployTabState,
    tokens: &ThemeTokens,
) {
    // --- Direct Deploy Panel (File Open/Save/Import live in the Contextual Ribbon) ---
    tokens.card_block(ui, |ui| {
        tokens.section_micro_label(ui, "Direct Push to Live Services (Optional)", tokens.info);
        ui.add_space(4.0);
        egui::Grid::new("deploy_grid").num_columns(4).spacing([10.0, 5.0]).show(ui, |ui| {
            ui.label(RichText::new("Controller Host URL:").color(tokens.text_secondary));
            ui.add(egui::TextEdit::singleline(&mut state.supervisor_url).desired_width(220.0));
            ui.label(RichText::new("API Key (optional):").color(tokens.text_secondary));
            ui.add(egui::TextEdit::singleline(&mut state.supervisor_api_key).password(true).desired_width(180.0));
            ui.end_row();

            ui.label(RichText::new("OPC UA Server API:").color(tokens.text_secondary));
            ui.add(egui::TextEdit::singleline(&mut state.opc_api_url).desired_width(220.0));
            ui.label("");
            ui.horizontal(|ui| {
                if tokens.accent_button(ui, "Push Model JSON → Supervisor", tokens.ok).clicked() {
                    state.status_message = push_model_to_supervisor(model, &state.supervisor_url, &state.supervisor_api_key);
                }
                if ui.button("Push Nodes YAML → OPC Server").clicked() {
                    state.status_message = push_yaml_to_opc(model, &state.opc_api_url);
                }
            });
            ui.end_row();
        });

        ui.add_space(5.0);
        ui.label(RichText::new(&state.status_message).small().color(tokens.ok));
    });

    ui.add_space(8.0);

    // --- Live Export Preview Card ---
    tokens.card_block(ui, |ui| {
        ui.horizontal(|ui| {
            tokens.section_micro_label(ui, "Artifact Preview", tokens.accent_deploy);
            ui.separator();
            ui.selectable_value(&mut state.preview_mode, PreviewKind::Json, "Model JSON Preview");
            ui.selectable_value(&mut state.preview_mode, PreviewKind::Yaml, "OPC UA Nodes YAML (Pure RCAS)");
        });
        ui.add_space(4.0);

        let preview_text = match state.preview_mode {
            PreviewKind::Json => model.to_json_pretty().unwrap_or_else(|e| format!("Error: {}", e)),
            PreviewKind::Yaml => model.to_opcua_yaml(),
        };

        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.add(
                egui::TextEdit::multiline(&mut preview_text.as_str())
                    .font(egui::TextStyle::Monospace)
                    .desired_width(f32::INFINITY)
                    .desired_rows(26),
            );
        });
    });
}

fn push_model_to_supervisor(model: &StudioModel, base_url: &str, api_key: &str) -> String {
    let json_str = match model.to_json_pretty() {
        Ok(s) => s,
        Err(e) => return format!("Serialization error: {}", e),
    };
    let filename = format!("{}.json", model.clean_name());
    let part = reqwest::blocking::multipart::Part::bytes(json_str.into_bytes())
        .file_name(filename)
        .mime_str("application/json");
    let form = match part {
        Ok(p) => reqwest::blocking::multipart::Form::new().part("model_json", p),
        Err(e) => return format!("Multipart error: {}", e),
    };

    let client = match reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()
    {
        Ok(c) => c,
        Err(e) => return format!("HTTP client error: {}", e),
    };

    let url = format!("{}/api/deploy", base_url.trim_end_matches('/'));
    let mut req = client.post(&url).multipart(form);
    if !api_key.trim().is_empty() {
        req = req.header("X-API-Key", api_key.trim());
    }

    match req.send() {
        Ok(resp) => {
            let code = resp.status();
            let body = resp.text().unwrap_or_default();
            if code.is_success() {
                format!("Deployed to Supervisor ({}): {}", code, body)
            } else {
                format!("Supervisor rejected ({}): {}", code, body)
            }
        }
        Err(e) => format!("Failed to reach Supervisor at {}: {}", url, e),
    }
}

fn push_yaml_to_opc(model: &StudioModel, base_url: &str) -> String {
    let yaml = model.to_opcua_yaml();
    let filename = format!("{}.yaml", model.clean_name());
    let part = reqwest::blocking::multipart::Part::bytes(yaml.into_bytes())
        .file_name(filename)
        .mime_str("text/yaml");
    let form = match part {
        Ok(p) => reqwest::blocking::multipart::Form::new().part("file", p),
        Err(e) => return format!("Multipart error: {}", e),
    };

    let client = match reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()
    {
        Ok(c) => c,
        Err(e) => return format!("HTTP client error: {}", e),
    };

    let url = format!("{}/api/reload", base_url.trim_end_matches('/'));
    match client.post(&url).multipart(form).send() {
        Ok(resp) => {
            let code = resp.status();
            let body = resp.text().unwrap_or_default();
            if code.is_success() {
                format!("Pushed OPC YAML ({}): {}", code, body)
            } else {
                format!("OPC server rejected ({}): {}", code, body)
            }
        }
        Err(e) => format!("Failed to reach OPC server at {}: {}", url, e),
    }
}
