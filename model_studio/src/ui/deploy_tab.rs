// src/ui/deploy_tab.rs
// OPC UA IO & System Tag Contract, Pre-Deploy Readiness Checks, DCS CSV Export & Live Push

use crate::model::{
    DeployCheckSeverity, IoCategory, IoDirection, IoRow, StudioModel,
};
use crate::theme::ThemeTokens;
use authrity_apc_engine::config::UnifiedModel;
use eframe::egui::{self, Color32, RichText, Stroke};
use std::sync::mpsc::{self, Receiver};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeploySubTab {
    IoAndSystemTags,
    DeployAndExport,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IoFilter {
    DcsInterfaceOnly,
    All,
    InputsOnly,
    OutputsOnly,
    OverridesOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewKind {
    Json,
    Yaml,
    Csv,
}

struct DeployHttpOutcome {
    ok: bool,
    message: String,
}

pub struct DeployTabState {
    pub sub_tab: DeploySubTab,
    pub io_filter: IoFilter,
    pub io_search: String,
    pub supervisor_url: String,
    pub supervisor_api_key: String,
    pub opc_api_url: String,
    pub status_message: String,
    pub status_is_error: bool,
    pub preview_mode: PreviewKind,
    pending_http: Option<Receiver<DeployHttpOutcome>>,
    pending_label: String,
}

impl Default for DeployTabState {
    fn default() -> Self {
        Self {
            sub_tab: DeploySubTab::IoAndSystemTags,
            io_filter: IoFilter::DcsInterfaceOnly,
            io_search: String::new(),
            supervisor_url: "http://127.0.0.1:8080".to_string(),
            supervisor_api_key: String::new(),
            opc_api_url: "http://127.0.0.1:9090".to_string(),
            status_message: "Ready.".to_string(),
            status_is_error: false,
            preview_mode: PreviewKind::Json,
            pending_http: None,
            pending_label: String::new(),
        }
    }
}

impl DeployTabState {
    pub fn is_busy(&self) -> bool {
        self.pending_http.is_some()
    }

    pub fn poll_background(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.pending_http {
            match rx.try_recv() {
                Ok(out) => {
                    self.status_message = out.message;
                    self.status_is_error = !out.ok;
                    self.pending_http = None;
                    self.pending_label.clear();
                    ctx.request_repaint();
                }
                Err(mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(std::time::Duration::from_millis(60));
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.status_message = "Background deployment worker terminated unexpectedly.".to_string();
                    self.status_is_error = true;
                    self.pending_http = None;
                    self.pending_label.clear();
                }
            }
        }
    }

    pub fn trigger_open_json(&mut self, model: &mut StudioModel) {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("AuTHRity Model JSON", &["json"])
            .pick_file()
        {
            match UnifiedModel::load(path.to_string_lossy().as_ref()) {
                Ok(u) => {
                    *model = StudioModel::from_unified_model(u);
                    self.status_message = format!("Loaded JSON: {}", path.display());
                    self.status_is_error = false;
                }
                Err(e) => {
                    self.status_message = format!("Error loading JSON: {}", e);
                    self.status_is_error = true;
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
                    let stem = path
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("Imported_DMC");
                    match StudioModel::import_legacy_dmc_text(&txt, stem) {
                        Ok(m) => {
                            *model = m;
                            self.status_message =
                                format!("Imported legacy DMC: {}", path.display());
                            self.status_is_error = false;
                        }
                        Err(e) => {
                            self.status_message = format!("Legacy import error: {}", e);
                            self.status_is_error = true;
                        }
                    }
                }
                Err(e) => {
                    self.status_message = format!("Read error: {}", e);
                    self.status_is_error = true;
                }
            }
        }
    }

    pub fn trigger_save_json(&mut self, model: &StudioModel) {
        if let Some(path) = rfd::FileDialog::new()
            .set_file_name(format!("{}.json", model.clean_name()))
            .add_filter("JSON", &["json"])
            .save_file()
        {
            match model
                .to_json_pretty()
                .and_then(|s| Ok(std::fs::write(&path, s)?))
            {
                Ok(()) => {
                    self.status_message = format!("Saved Model JSON to {}", path.display());
                    self.status_is_error = false;
                }
                Err(e) => {
                    self.status_message = format!("Save error: {}", e);
                    self.status_is_error = true;
                }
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
                Ok(()) => {
                    self.status_message = format!("Saved OPC UA YAML to {}", path.display());
                    self.status_is_error = false;
                }
                Err(e) => {
                    self.status_message = format!("Save error: {}", e);
                    self.status_is_error = true;
                }
            }
        }
    }

    pub fn trigger_save_io_csv(&mut self, model: &StudioModel) {
        if let Some(path) = rfd::FileDialog::new()
            .set_file_name(format!("{}_DCS_IO.csv", model.clean_name()))
            .add_filter("CSV", &["csv"])
            .save_file()
        {
            let csv = model.to_dcs_io_csv();
            match std::fs::write(&path, csv) {
                Ok(()) => {
                    self.status_message = format!("Exported DCS IO List to {}", path.display());
                    self.status_is_error = false;
                }
                Err(e) => {
                    self.status_message = format!("CSV export error: {}", e);
                    self.status_is_error = true;
                }
            }
        }
    }

    fn spawn_http<F>(&mut self, label: &str, job: F)
    where
        F: FnOnce() -> DeployHttpOutcome + Send + 'static,
    {
        let (tx, rx) = mpsc::channel();
        self.pending_http = Some(rx);
        self.pending_label = label.to_string();
        self.status_message = format!("{}...", label);
        self.status_is_error = false;
        std::thread::spawn(move || {
            let out = job();
            let _ = tx.send(out);
        });
    }
}

pub fn show(
    ui: &mut egui::Ui,
    model: &mut StudioModel,
    state: &mut DeployTabState,
    tokens: &ThemeTokens,
) {
    state.poll_background(ui.ctx());

    match state.sub_tab {
        DeploySubTab::IoAndSystemTags => show_io_and_system_tags(ui, model, state, tokens),
        DeploySubTab::DeployAndExport => show_deploy_and_export(ui, model, state, tokens),
    }
}

fn direction_pill(ui: &mut egui::Ui, dir: IoDirection, tokens: &ThemeTokens) {
    let color = match dir {
        IoDirection::DcsToApc => tokens.info,
        IoDirection::ApcToDcs => tokens.ok,
        IoDirection::Bidirectional => tokens.warn,
    };
    let fill = Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 34);
    egui::Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0, color))
        .corner_radius(3.0)
        .inner_margin(egui::Margin::symmetric(5, 1))
        .show(ui, |ui| {
            ui.label(RichText::new(dir.label()).size(10.5).strong().color(color));
        });
}

fn category_pill(ui: &mut egui::Ui, cat: IoCategory, tokens: &ThemeTokens) {
    let color = match cat {
        IoCategory::System => tokens.accent_deploy,
        IoCategory::Mv => tokens.info,
        IoCategory::Dv => tokens.warn,
        IoCategory::Cv => tokens.ok,
    };
    let fill = Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 32);
    egui::Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0, color))
        .corner_radius(3.0)
        .inner_margin(egui::Margin::symmetric(5, 1))
        .show(ui, |ui| {
            ui.label(RichText::new(cat.label()).size(10.5).strong().color(color));
        });
}

fn render_node_id_editor(
    ui: &mut egui::Ui,
    model: &mut StudioModel,
    row: &IoRow,
    tokens: &ThemeTokens,
    width: f32,
) {
    ui.horizontal(|ui| {
        let mut buf = model
            .deploy
            .io_overrides
            .get(&row.logical_key)
            .cloned()
            .unwrap_or_default();
        let edit = egui::TextEdit::singleline(&mut buf)
            .hint_text(&row.default_node_id)
            .font(egui::TextStyle::Monospace)
            .desired_width(width)
            .text_color(if row.is_overridden {
                tokens.warn
            } else {
                tokens.text_primary
            });
        let resp = ui.add(edit);
        if resp.changed() {
            model
                .deploy
                .set_override(&row.logical_key, &buf, &row.default_node_id);
        }
        if row.is_overridden {
            if ui
                .small_button("Reset")
                .on_hover_text(format!("Revert to template default: {}", row.default_node_id))
                .clicked()
            {
                model.deploy.io_overrides.remove(&row.logical_key);
            }
        }
    });
}

fn show_io_and_system_tags(
    ui: &mut egui::Ui,
    model: &mut StudioModel,
    state: &mut DeployTabState,
    tokens: &ThemeTokens,
) {
    let io_rows = model.build_io_rows();
    let total_nodes = io_rows.len();
    let dcs_nodes = io_rows.iter().filter(|r| r.is_dcs_interface).count();
    let override_count = model.deploy.io_overrides.len();
    let clean_name = model.clean_name();
    let default_ns = format!("urn:authrity:plant:{}", clean_name);

    // --- 1. OPC UA Server Architecture & Naming Template ---
    tokens.card_block(ui, |ui| {
        ui.horizontal(|ui| {
            tokens.section_micro_label(
                ui,
                "OPC UA Server Naming Template & DCS Contract",
                tokens.accent_deploy,
            );
            ui.add_space(6.0);
            let badge_fill = Color32::from_rgba_unmultiplied(
                tokens.ok.r(),
                tokens.ok.g(),
                tokens.ok.b(),
                30,
            );
            egui::Frame::new()
                .fill(badge_fill)
                .stroke(Stroke::new(1.0, tokens.ok))
                .corner_radius(3.0)
                .inner_margin(egui::Margin::symmetric(6, 1))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new("DCS = OPC UA Client  |  AuTHRity = OPC UA Server (Pure RCAS)")
                            .size(10.5)
                            .strong()
                            .color(tokens.ok),
                    );
                });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if tokens
                    .accent_button(ui, "Export DCS IO List (.csv)", tokens.accent_deploy)
                    .on_hover_text("Export complete OPC UA tag contract for DCS engineer integration")
                    .clicked()
                {
                    state.trigger_save_io_csv(model);
                }
                tokens.kpi_pill(
                    ui,
                    "DCS TAGS",
                    &format!("{} / {}", dcs_nodes, total_nodes),
                    tokens.info,
                );
            });
        });

        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Namespace URI:").size(11.5).color(tokens.text_secondary));
            ui.add(
                egui::TextEdit::singleline(&mut model.deploy.namespace_uri)
                    .hint_text(&default_ns)
                    .font(egui::TextStyle::Monospace)
                    .desired_width(250.0),
            );
            ui.add_space(8.0);

            ui.label(RichText::new("Tag Prefix:").size(11.5).color(tokens.text_secondary));
            ui.add(
                egui::TextEdit::singleline(&mut model.deploy.node_prefix)
                    .hint_text("(none)")
                    .font(egui::TextStyle::Monospace)
                    .desired_width(100.0),
            )
            .on_hover_text("Optional prefix prepended to all default OPC UA NodeIds (e.g. 'DC4.')");
            ui.add_space(8.0);

            ui.label(RichText::new("Separator:").size(11.5).color(tokens.text_secondary));
            ui.add(
                egui::TextEdit::singleline(&mut model.deploy.separator)
                    .hint_text(":")
                    .font(egui::TextStyle::Monospace)
                    .desired_width(36.0),
            )
            .on_hover_text("Delimiter between Master Model tag name and parameter (default ':')");

            ui.add_space(8.0);
            let sample_mv = model
                .mvs
                .first()
                .map(|m| m.name.as_str())
                .unwrap_or("MV_TAG");
            let preview_id = model.deploy.default_node_id(sample_mv, "SP");
            ui.label(
                RichText::new(format!("Example: {}", preview_id))
                    .size(11.0)
                    .monospace()
                    .color(tokens.text_muted),
            );

            if override_count > 0 {
                ui.add_space(8.0);
                if ui
                    .button(format!("Clear {} Override(s)", override_count))
                    .clicked()
                {
                    model.deploy.io_overrides.clear();
                }
            }
        });
    });

    ui.add_space(8.0);

    // Split remaining vertical space between System Diagnostics (collapsible) and Variable IO Contract
    let system_rows: Vec<&IoRow> = io_rows
        .iter()
        .filter(|r| r.category == IoCategory::System)
        .collect();
    let var_rows: Vec<&IoRow> = io_rows
        .iter()
        .filter(|r| r.category != IoCategory::System)
        .collect();

    egui::ScrollArea::vertical()
        .id_salt("deploy_io_main_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            // --- 2. Controller System & Watchdog Diagnostics ---
            tokens.card_block(ui, |ui| {
                egui::CollapsingHeader::new(
                    RichText::new(format!(
                        "CONTROLLER SYSTEM & WATCHDOG DIAGNOSTICS ({} tags — Heartbeat, WhyOff, LastRunTime)",
                        system_rows.len()
                    ))
                    .size(11.5)
                    .strong()
                    .color(tokens.accent_deploy),
                )
                .id_salt("deploy_sys_tags_hdr")
                .default_open(true)
                .show(ui, |ui| {
                    ui.add_space(4.0);
                    egui::Grid::new("deploy_sys_tags_grid")
                        .striped(true)
                        .spacing([12.0, 4.0])
                        .min_col_width(48.0)
                        .show(ui, |ui| {
                            for hdr in [
                                "Parameter",
                                "Direction",
                                "DCS",
                                "Type",
                                "OPC UA NodeId (blank = default)",
                                "Description",
                            ] {
                                ui.label(
                                    RichText::new(hdr)
                                        .size(11.0)
                                        .strong()
                                        .color(tokens.text_secondary),
                                );
                            }
                            ui.end_row();

                            for row in &system_rows {
                                ui.label(
                                    RichText::new(&row.parameter)
                                        .size(11.5)
                                        .strong()
                                        .color(tokens.text_primary),
                                );
                                direction_pill(ui, row.direction, tokens);
                                ui.label(
                                    RichText::new(if row.is_dcs_interface { "Yes" } else { "HMI" })
                                        .size(11.0)
                                        .color(if row.is_dcs_interface {
                                            tokens.ok
                                        } else {
                                            tokens.text_muted
                                        }),
                                );
                                ui.label(
                                    RichText::new(row.data_type)
                                        .size(11.0)
                                        .monospace()
                                        .color(tokens.text_secondary),
                                );
                                render_node_id_editor(ui, model, row, tokens, 310.0);
                                ui.label(
                                    RichText::new(&row.description)
                                        .size(11.0)
                                        .color(tokens.text_muted),
                                );
                                ui.end_row();
                            }
                        });
                });
            });

            ui.add_space(8.0);

            // --- 3. Variable IO Contract Table (MVs / DVs / CVs) ---
            tokens.card_block(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    tokens.section_micro_label(
                        ui,
                        "Variable IO Contract (MVs / DVs / CVs)",
                        tokens.info,
                    );
                    ui.separator();
                    ui.selectable_value(
                        &mut state.io_filter,
                        IoFilter::DcsInterfaceOnly,
                        "DCS Interface Only",
                    );
                    ui.selectable_value(&mut state.io_filter, IoFilter::All, "All Tags");
                    ui.selectable_value(
                        &mut state.io_filter,
                        IoFilter::InputsOnly,
                        "Inputs (MVs/DVs)",
                    );
                    ui.selectable_value(
                        &mut state.io_filter,
                        IoFilter::OutputsOnly,
                        "Outputs (CVs)",
                    );
                    ui.selectable_value(
                        &mut state.io_filter,
                        IoFilter::OverridesOnly,
                        format!("Overrides ({})", override_count),
                    );
                    ui.separator();
                    ui.add(
                        egui::TextEdit::singleline(&mut state.io_search)
                            .hint_text("Search tag or parameter...")
                            .desired_width(170.0),
                    );
                });

                ui.add_space(4.0);
                let q = state.io_search.trim().to_lowercase();
                let filtered: Vec<&&IoRow> = var_rows
                    .iter()
                    .filter(|r| match state.io_filter {
                        IoFilter::DcsInterfaceOnly => r.is_dcs_interface,
                        IoFilter::All => true,
                        IoFilter::InputsOnly => {
                            r.category == IoCategory::Mv || r.category == IoCategory::Dv
                        }
                        IoFilter::OutputsOnly => r.category == IoCategory::Cv,
                        IoFilter::OverridesOnly => r.is_overridden,
                    })
                    .filter(|r| {
                        q.is_empty()
                            || r.variable.to_lowercase().contains(&q)
                            || r.parameter.to_lowercase().contains(&q)
                            || r.effective_node_id.to_lowercase().contains(&q)
                    })
                    .collect();

                if filtered.is_empty() {
                    ui.label(
                        RichText::new("No IO rows match the current filter.")
                            .size(11.5)
                            .color(tokens.text_muted),
                    );
                } else {
                    ui.label(
                        RichText::new(format!(
                            "Showing {} of {} variable tags (type in NodeId to override individual brownfield tags; leave blank to follow Master Model name).",
                            filtered.len(),
                            var_rows.len()
                        ))
                        .size(11.0)
                        .color(tokens.text_muted),
                    );
                    ui.add_space(4.0);

                    egui::Grid::new("deploy_var_io_grid")
                        .striped(true)
                        .spacing([12.0, 4.0])
                        .min_col_width(44.0)
                        .show(ui, |ui| {
                            for hdr in [
                                "Variable",
                                "Role",
                                "Param",
                                "Direction",
                                "Type",
                                "OPC UA NodeId (blank = default)",
                                "Init",
                                "Description",
                            ] {
                                ui.label(
                                    RichText::new(hdr)
                                        .size(11.0)
                                        .strong()
                                        .color(tokens.text_secondary),
                                );
                            }
                            ui.end_row();

                            for row in filtered {
                                ui.label(
                                    RichText::new(&row.variable)
                                        .size(11.5)
                                        .strong()
                                        .color(tokens.text_primary),
                                );
                                category_pill(ui, row.category, tokens);
                                ui.label(
                                    RichText::new(&row.parameter)
                                        .size(11.5)
                                        .monospace()
                                        .color(tokens.text_primary),
                                );
                                direction_pill(ui, row.direction, tokens);
                                ui.label(
                                    RichText::new(row.data_type)
                                        .size(11.0)
                                        .monospace()
                                        .color(tokens.text_secondary),
                                );
                                render_node_id_editor(ui, model, row, tokens, 260.0);
                                ui.label(
                                    RichText::new(&row.initial_value)
                                        .size(11.0)
                                        .monospace()
                                        .color(tokens.text_muted),
                                );
                                ui.label(
                                    RichText::new(&row.description)
                                        .size(11.0)
                                        .color(tokens.text_muted),
                                );
                                ui.end_row();
                            }
                        });
                }
            });
        });
}

fn show_deploy_and_export(
    ui: &mut egui::Ui,
    model: &mut StudioModel,
    state: &mut DeployTabState,
    tokens: &ThemeTokens,
) {
    let checks = model.pre_deploy_checks();
    let err_count = checks
        .iter()
        .filter(|c| c.severity == DeployCheckSeverity::Error)
        .count();
    let warn_count = checks
        .iter()
        .filter(|c| c.severity == DeployCheckSeverity::Warn)
        .count();
    let ok_count = checks
        .iter()
        .filter(|c| c.severity == DeployCheckSeverity::Ok)
        .count();

    // --- 1. Pre-Deploy Readiness Checklist ---
    tokens.card_block(ui, |ui| {
        ui.horizontal(|ui| {
            tokens.section_micro_label(ui, "Pre-Deploy Readiness Checklist", tokens.accent_deploy);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                tokens.kpi_pill(ui, "PASSED", &ok_count.to_string(), tokens.ok);
                tokens.kpi_pill(
                    ui,
                    "WARNINGS",
                    &warn_count.to_string(),
                    if warn_count > 0 {
                        tokens.warn
                    } else {
                        tokens.text_muted
                    },
                );
                tokens.kpi_pill(
                    ui,
                    "ERRORS",
                    &err_count.to_string(),
                    if err_count > 0 {
                        tokens.danger
                    } else {
                        tokens.ok
                    },
                );
            });
        });

        ui.add_space(4.0);
        egui::Grid::new("deploy_checks_grid")
            .spacing([10.0, 3.0])
            .show(ui, |ui| {
                for chk in &checks {
                    let (badge, color) = match chk.severity {
                        DeployCheckSeverity::Ok => ("PASS", tokens.ok),
                        DeployCheckSeverity::Warn => ("WARN", tokens.warn),
                        DeployCheckSeverity::Error => ("FAIL", tokens.danger),
                    };
                    let fill = Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 34);
                    egui::Frame::new()
                        .fill(fill)
                        .stroke(Stroke::new(1.0, color))
                        .corner_radius(3.0)
                        .inner_margin(egui::Margin::symmetric(5, 1))
                        .show(ui, |ui| {
                            ui.label(RichText::new(badge).size(10.0).strong().color(color));
                        });
                    ui.label(
                        RichText::new(&chk.title)
                            .size(11.5)
                            .strong()
                            .color(tokens.text_primary),
                    );
                    ui.label(
                        RichText::new(&chk.detail)
                            .size(11.5)
                            .color(if chk.severity == DeployCheckSeverity::Error {
                                tokens.danger
                            } else {
                                tokens.text_secondary
                            }),
                    );
                    ui.end_row();
                }
            });
    });

    ui.add_space(8.0);

    // --- 2. Direct Push to Live Services ---
    tokens.card_block(ui, |ui| {
        ui.horizontal(|ui| {
            tokens.section_micro_label(ui, "Direct Push to Live Services", tokens.info);
            if state.is_busy() {
                ui.spinner();
                ui.label(
                    RichText::new(&state.pending_label)
                        .size(11.0)
                        .color(tokens.info),
                );
            }
        });
        ui.add_space(4.0);

        let busy = state.is_busy();
        let blocked = err_count > 0;

        egui::Grid::new("deploy_grid")
            .num_columns(4)
            .spacing([10.0, 5.0])
            .show(ui, |ui| {
                ui.label(RichText::new("Controller Host URL:").color(tokens.text_secondary));
                ui.add_enabled(
                    !busy,
                    egui::TextEdit::singleline(&mut state.supervisor_url).desired_width(220.0),
                );
                ui.label(RichText::new("API Key (optional):").color(tokens.text_secondary));
                ui.add_enabled(
                    !busy,
                    egui::TextEdit::singleline(&mut state.supervisor_api_key)
                        .password(true)
                        .desired_width(180.0),
                );
                ui.end_row();

                ui.label(RichText::new("OPC UA Server API:").color(tokens.text_secondary));
                ui.add_enabled(
                    !busy,
                    egui::TextEdit::singleline(&mut state.opc_api_url).desired_width(220.0),
                );
                ui.label("");
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(!busy, egui::Button::new("Test Connections"))
                        .on_hover_text("Check HTTP reachability of Controller Host and OPC UA Server APIs")
                        .clicked()
                    {
                        let sup = state.supervisor_url.clone();
                        let key = state.supervisor_api_key.clone();
                        let opc = state.opc_api_url.clone();
                        state.spawn_http("Testing endpoints", move || {
                            test_live_endpoints(&sup, &key, &opc)
                        });
                    }

                    let push_sup_resp = ui.add_enabled_ui(!busy && !blocked, |ui| {
                        tokens.accent_button(ui, "Push Model JSON -> Supervisor", tokens.ok)
                    });
                    let push_sup_btn = push_sup_resp.inner.on_disabled_hover_text(if blocked {
                        "Resolve blocking Pre-Deploy Checklist errors before pushing."
                    } else {
                        "Deployment request already in progress."
                    });
                    if push_sup_btn.clicked() {
                        let json_res = model.to_json_pretty();
                        let clean = model.clean_name();
                        let sup = state.supervisor_url.clone();
                        let key = state.supervisor_api_key.clone();
                        state.spawn_http("Pushing Model JSON to Supervisor", move || {
                            push_model_to_supervisor(json_res, &clean, &sup, &key)
                        });
                    }

                    let push_opc_btn = ui
                        .add_enabled(
                            !busy && !blocked,
                            egui::Button::new("Push Nodes YAML -> OPC Server"),
                        )
                        .on_disabled_hover_text(if blocked {
                            "Resolve blocking Pre-Deploy Checklist errors before pushing."
                        } else {
                            "Deployment request already in progress."
                        });
                    if push_opc_btn.clicked() {
                        let yaml = model.to_opcua_yaml();
                        let clean = model.clean_name();
                        let opc = state.opc_api_url.clone();
                        state.spawn_http("Pushing OPC UA Nodes YAML", move || {
                            push_yaml_to_opc(yaml, &clean, &opc)
                        });
                    }
                });
                ui.end_row();
            });

        ui.add_space(5.0);
        let status_color = if state.status_is_error {
            tokens.danger
        } else {
            tokens.ok
        };
        ui.label(
            RichText::new(&state.status_message)
                .small()
                .color(status_color),
        );
    });

    ui.add_space(8.0);

    // --- 3. Live Artifact Preview Card ---
    tokens.card_block(ui, |ui| {
        let preview_text = match state.preview_mode {
            PreviewKind::Json => model
                .to_json_pretty()
                .unwrap_or_else(|e| format!("Error: {}", e)),
            PreviewKind::Yaml => model.to_opcua_yaml(),
            PreviewKind::Csv => model.to_dcs_io_csv(),
        };
        let line_count = preview_text.lines().count();
        let kb = (preview_text.len() as f64) / 1024.0;

        ui.horizontal(|ui| {
            tokens.section_micro_label(ui, "Artifact Preview", tokens.accent_deploy);
            ui.separator();
            ui.selectable_value(&mut state.preview_mode, PreviewKind::Json, "Model JSON");
            ui.selectable_value(
                &mut state.preview_mode,
                PreviewKind::Yaml,
                "OPC UA Nodes YAML (Pure RCAS)",
            );
            ui.selectable_value(
                &mut state.preview_mode,
                PreviewKind::Csv,
                "DCS IO List (CSV)",
            );

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.small_button("Copy to Clipboard").clicked() {
                    ui.ctx().copy_text(preview_text.clone());
                    state.status_message = format!(
                        "Copied {} lines ({:.1} KB) to clipboard.",
                        line_count, kb
                    );
                    state.status_is_error = false;
                }
                ui.label(
                    RichText::new(format!("{} lines | {:.1} KB", line_count, kb))
                        .size(11.0)
                        .color(tokens.text_muted),
                );
            });
        });
        ui.add_space(4.0);

        egui::ScrollArea::vertical()
            .id_salt("deploy_artifact_preview_scroll")
            .show(ui, |ui| {
                ui.add(
                    egui::TextEdit::multiline(&mut preview_text.as_str())
                        .font(egui::TextStyle::Monospace)
                        .desired_width(f32::INFINITY)
                        .desired_rows(22),
                );
            });
    });
}

fn test_live_endpoints(sup_url: &str, api_key: &str, opc_url: &str) -> DeployHttpOutcome {
    let client = match reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(3))
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            return DeployHttpOutcome {
                ok: false,
                message: format!("HTTP client error: {}", e),
            }
        }
    };

    let sup_target = format!("{}/api/status", sup_url.trim_end_matches('/'));
    let mut sup_req = client.get(&sup_target);
    if !api_key.trim().is_empty() {
        sup_req = sup_req.header("X-API-Key", api_key.trim());
    }
    let (sup_ok, sup_msg) = match sup_req.send() {
        Ok(r) => (
            r.status().is_success() || r.status().as_u16() == 404,
            format!("Supervisor: reachable (HTTP {})", r.status().as_u16()),
        ),
        Err(e) => (false, format!("Supervisor: unreachable ({})", e)),
    };

    let opc_target = format!("{}/health", opc_url.trim_end_matches('/'));
    let (opc_ok, opc_msg) = match client.get(&opc_target).send() {
        Ok(r) => (
            r.status().is_success() || r.status().as_u16() == 404,
            format!("OPC UA API: reachable (HTTP {})", r.status().as_u16()),
        ),
        Err(e) => (false, format!("OPC UA API: unreachable ({})", e)),
    };

    DeployHttpOutcome {
        ok: sup_ok && opc_ok,
        message: format!("{}  |  {}", sup_msg, opc_msg),
    }
}

fn push_model_to_supervisor(
    json_res: anyhow::Result<String>,
    clean_name: &str,
    base_url: &str,
    api_key: &str,
) -> DeployHttpOutcome {
    let json_str = match json_res {
        Ok(s) => s,
        Err(e) => {
            return DeployHttpOutcome {
                ok: false,
                message: format!("Serialization error: {}", e),
            }
        }
    };
    let filename = format!("{}.json", clean_name);
    let part = reqwest::blocking::multipart::Part::bytes(json_str.into_bytes())
        .file_name(filename)
        .mime_str("application/json");
    let form = match part {
        Ok(p) => reqwest::blocking::multipart::Form::new().part("model_json", p),
        Err(e) => {
            return DeployHttpOutcome {
                ok: false,
                message: format!("Multipart error: {}", e),
            }
        }
    };

    let client = match reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            return DeployHttpOutcome {
                ok: false,
                message: format!("HTTP client error: {}", e),
            }
        }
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
                DeployHttpOutcome {
                    ok: true,
                    message: format!("Deployed to Supervisor ({}): {}", code, body),
                }
            } else {
                DeployHttpOutcome {
                    ok: false,
                    message: format!("Supervisor rejected ({}): {}", code, body),
                }
            }
        }
        Err(e) => DeployHttpOutcome {
            ok: false,
            message: format!("Failed to reach Supervisor at {}: {}", url, e),
        },
    }
}

fn push_yaml_to_opc(yaml: String, clean_name: &str, base_url: &str) -> DeployHttpOutcome {
    let filename = format!("{}.yaml", clean_name);
    let part = reqwest::blocking::multipart::Part::bytes(yaml.into_bytes())
        .file_name(filename)
        .mime_str("text/yaml");
    let form = match part {
        Ok(p) => reqwest::blocking::multipart::Form::new().part("file", p),
        Err(e) => {
            return DeployHttpOutcome {
                ok: false,
                message: format!("Multipart error: {}", e),
            }
        }
    };

    let client = match reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            return DeployHttpOutcome {
                ok: false,
                message: format!("HTTP client error: {}", e),
            }
        }
    };

    let url = format!("{}/api/reload", base_url.trim_end_matches('/'));
    match client.post(&url).multipart(form).send() {
        Ok(resp) => {
            let code = resp.status();
            let body = resp.text().unwrap_or_default();
            if code.is_success() {
                DeployHttpOutcome {
                    ok: true,
                    message: format!("Pushed OPC YAML ({}): {}", code, body),
                }
            } else {
                DeployHttpOutcome {
                    ok: false,
                    message: format!("OPC server rejected ({}): {}", code, body),
                }
            }
        }
        Err(e) => DeployHttpOutcome {
            ok: false,
            message: format!("Failed to reach OPC server at {}: {}", url, e),
        },
    }
}
