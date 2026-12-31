// src/ui/deploy_tab.rs
// Single-Gateway Deployment (`controller_host` only), Live Supervisor Inspector,
// Pre-Deploy Diff vs. Live Model, Release Bundle (.zip) Export, and DCS IO Contract.
//
// Manual OPC UA YAML handling is eliminated from Model Studio:
// `controller_host` derives & non-destructively merges OPC UA nodes directly from `model.json`.

use crate::bundle::build_release_bundle;
use crate::model::{
    DeployCheckSeverity, IoCategory, IoDirection, IoRow, StudioModel,
};
use crate::project::{AppPreferences, SavedHostProfile, StudioProject};
use crate::theme::ThemeTokens;
use authrity_apc_engine::config::UnifiedModel;
use eframe::egui::{self, Color32, RichText, Stroke};
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::mpsc::{self, Receiver};

#[derive(Debug, Clone)]
pub enum DeployNavAction {
    /// Stay on active Master Model, jump to Master Matrix, and open Reference Controller Diff against `idx`.
    CompareWithController(usize),
    /// Switch active controller in the workspace to the newly imported controller `idx`.
    SwitchToController(usize),
    /// Open a pulled live/snapshot model as a fresh standalone workspace project.
    OpenAsNewProject {
        model: Box<StudioModel>,
        label: String,
    },
    /// Jump to the top-level Online Host workspace.
    OpenOnlineWorkspace,
}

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
    Csv,
    Manifest,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RemoteControllerSummary {
    pub id: String,
    #[serde(default)]
    pub models: Vec<String>,
    #[serde(default)]
    pub active_model: Option<String>,
    #[serde(default)]
    pub state: serde_json::Value,
    #[serde(default)]
    pub last_error: Option<String>,
    #[serde(default)]
    pub autostart: bool,
    #[serde(default)]
    pub boot_mode: i32,
    #[serde(default)]
    pub restart_count: u32,
}

impl RemoteControllerSummary {
    pub fn state_label(&self) -> (String, bool) {
        if let Some(s) = self.state.as_str() {
            return (s.to_string(), false);
        }
        if let Some(pid) = self.state.get("Running").and_then(|v| v.as_u64()) {
            return (format!("Running (PID {})", pid), true);
        }
        ("Stopped".to_string(), false)
    }
}

enum DeployAsyncResult {
    Status {
        ok: bool,
        message: String,
        refresh_controllers: bool,
    },
    Controllers {
        ok: bool,
        message: String,
        list: Vec<RemoteControllerSummary>,
    },
    LiveModelFetched {
        ok: bool,
        message: String,
        controller_id: String,
        live_model: Option<Box<StudioModel>>,
    },
    SnapshotImported {
        ok: bool,
        message: String,
        label_hint: String,
        model: Option<Box<StudioModel>>,
        as_new_project: bool,
    },
    LogTailFetched {
        ok: bool,
        message: String,
        controller_id: String,
        lines: Vec<String>,
    },
}

pub struct DeployTabState {
    pub sub_tab: DeploySubTab,
    pub io_filter: IoFilter,
    pub io_search: String,
    pub host_profile_name: String,
    pub supervisor_url: String,
    pub supervisor_api_key: String,
    pub status_message: String,
    pub status_is_error: bool,
    pub preview_mode: PreviewKind,
    pub show_checklist_details: bool,
    pub show_artifact_preview: bool,
    pub remote_controllers: Vec<RemoteControllerSummary>,
    pub selected_remote_version: HashMap<String, String>,
    pub live_diff_target: Option<(String, StudioModel)>,
    pub log_tail_viewer: Option<(String, Vec<String>)>,
    pub last_imported_controller: Option<(usize, String)>,
    pub pending_open_as_project: Option<(Box<StudioModel>, String)>,
    pending_http: Option<Receiver<DeployAsyncResult>>,
    pending_label: String,
}

impl Default for DeployTabState {
    fn default() -> Self {
        Self {
            sub_tab: DeploySubTab::IoAndSystemTags,
            io_filter: IoFilter::DcsInterfaceOnly,
            io_search: String::new(),
            host_profile_name: "Localhost".to_string(),
            supervisor_url: "http://127.0.0.1:8080".to_string(),
            supervisor_api_key: "secret-deploy-key".to_string(),
            status_message: "Ready — connect to a Controller Host or export a .zip Release Bundle.".to_string(),
            status_is_error: false,
            preview_mode: PreviewKind::Json,
            show_checklist_details: false,
            show_artifact_preview: false,
            remote_controllers: Vec::new(),
            selected_remote_version: HashMap::new(),
            live_diff_target: None,
            log_tail_viewer: None,
            last_imported_controller: None,
            pending_open_as_project: None,
            pending_http: None,
            pending_label: String::new(),
        }
    }
}

impl DeployTabState {
    pub fn is_busy(&self) -> bool {
        self.pending_http.is_some()
    }

    pub fn sync_from_host_profile(&mut self, profile: &SavedHostProfile) {
        self.host_profile_name = profile.name.clone();
        self.supervisor_url = profile.url.clone();
        self.supervisor_api_key = profile.api_key.clone();
    }

    pub fn trigger_connect_refresh(&mut self) {
        if self.is_busy() {
            return;
        }
        let sup = self.supervisor_url.clone();
        let key = self.supervisor_api_key.clone();
        self.spawn_http("Connecting to Controller Host", move || {
            fetch_remote_controllers(&sup, &key)
        });
    }

    pub fn poll_background(&mut self, ctx: &egui::Context, project: &mut StudioProject) {
        let mut auto_refresh = false;
        if let Some(rx) = &self.pending_http {
            match rx.try_recv() {
                Ok(out) => {
                    self.pending_http = None;
                    self.pending_label.clear();
                    match out {
                        DeployAsyncResult::Status {
                            ok,
                            message,
                            refresh_controllers,
                        } => {
                            self.status_message = message;
                            self.status_is_error = !ok;
                            auto_refresh = ok && refresh_controllers;
                        }
                        DeployAsyncResult::Controllers { ok, message, list } => {
                            self.status_message = message;
                            self.status_is_error = !ok;
                            if ok {
                                for rc in &list {
                                    let entry = self
                                        .selected_remote_version
                                        .entry(rc.id.clone())
                                        .or_default();
                                    let still_valid =
                                        !entry.is_empty() && rc.models.iter().any(|m| m == entry);
                                    if !still_valid {
                                        *entry = rc
                                            .active_model
                                            .clone()
                                            .or_else(|| rc.models.first().cloned())
                                            .unwrap_or_default();
                                    }
                                }
                                self.remote_controllers = list;
                            }
                        }
                        DeployAsyncResult::LiveModelFetched {
                            ok,
                            message,
                            controller_id,
                            live_model,
                        } => {
                            self.status_message = message;
                            self.status_is_error = !ok;
                            if let Some(m) = live_model {
                                self.live_diff_target = Some((controller_id, *m));
                            }
                        }
                        DeployAsyncResult::SnapshotImported {
                            ok,
                            message,
                            label_hint,
                            model,
                            as_new_project,
                        } => {
                            self.status_is_error = !ok;
                            if let Some(m) = model {
                                if as_new_project {
                                    self.pending_open_as_project = Some((m, label_hint.clone()));
                                    self.status_message = format!(
                                        "{} -> Opening '{}' as workspace project.",
                                        message, label_hint
                                    );
                                } else {
                                    let new_idx = project.import_controller_model(*m, &label_hint);
                                    let imported_name = project.controllers[new_idx].master.name.clone();
                                    self.last_imported_controller = Some((new_idx, imported_name.clone()));
                                    self.status_message = format!(
                                        "{} -> Imported as sibling controller '{}'.",
                                        message, imported_name
                                    );
                                }
                            } else {
                                self.status_message = message;
                            }
                        }
                        DeployAsyncResult::LogTailFetched {
                            ok,
                            message,
                            controller_id,
                            lines,
                        } => {
                            self.status_message = message;
                            self.status_is_error = !ok;
                            if ok {
                                self.log_tail_viewer = Some((controller_id, lines));
                            }
                        }
                    }
                    ctx.request_repaint();
                }
                Err(mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(std::time::Duration::from_millis(60));
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.status_message =
                        "Background deployment worker terminated unexpectedly.".to_string();
                    self.status_is_error = true;
                    self.pending_http = None;
                    self.pending_label.clear();
                }
            }
        }
        if auto_refresh && !self.is_busy() {
            let sup = self.supervisor_url.clone();
            let key = self.supervisor_api_key.clone();
            let keep_msg = self.status_message.clone();
            self.spawn_http("Refreshing controllers", move || {
                let mut res = fetch_remote_controllers(&sup, &key);
                if let DeployAsyncResult::Controllers { ok: true, ref mut message, .. } = res {
                    *message = keep_msg;
                }
                res
            });
        }
    }

    /// Import an offline `.json` model/snapshot file from disk as a brand-new sibling controller
    /// inside `project`, preserving the active Master Model, Cases, Datasets, and CurveOp history.
    pub fn trigger_import_offline_snapshot(&mut self, project: &mut StudioProject) {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("AuTHRity Model / Snapshot JSON", &["json"])
            .pick_file()
        {
            match UnifiedModel::load(path.to_string_lossy().as_ref()) {
                Ok(u) => {
                    let stem = path
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or(&u.metadata.name)
                        .to_string();
                    let studio_model = StudioModel::from_unified_model(u);
                    let new_idx = project.import_controller_model(studio_model, &stem);
                    let imported_name = project.controllers[new_idx].master.name.clone();
                    self.last_imported_controller = Some((new_idx, imported_name.clone()));
                    self.status_message = format!(
                        "Imported offline snapshot '{}' as sibling controller '{}' (active Master untouched).",
                        path.display(),
                        imported_name
                    );
                    self.status_is_error = false;
                }
                Err(e) => {
                    self.status_message = format!("Error importing snapshot JSON: {}", e);
                    self.status_is_error = true;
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

    pub fn trigger_save_release_bundle(&mut self, model: &StudioModel) {
        let stamp = chrono::Local::now().format("%Y%m%d").to_string();
        let default_name = format!("{}_Release_{}.zip", model.clean_name(), stamp);
        if let Some(path) = rfd::FileDialog::new()
            .set_file_name(default_name)
            .add_filter("AuTHRity Release Bundle (.zip)", &["zip"])
            .save_file()
        {
            match build_release_bundle(model).and_then(|(_manifest, bytes)| {
                std::fs::write(&path, bytes)?;
                Ok(())
            }) {
                Ok(()) => {
                    self.status_message = format!(
                        "Exported Release Bundle (.zip with model.json + DCS IO CSV + SHA-256 manifest) to {}",
                        path.display()
                    );
                    self.status_is_error = false;
                }
                Err(e) => {
                    self.status_message = format!("Bundle export error: {}", e);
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
        F: FnOnce() -> DeployAsyncResult + Send + 'static,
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
    project: &mut StudioProject,
    prefs: &mut AppPreferences,
    state: &mut DeployTabState,
    tokens: &ThemeTokens,
) -> Option<DeployNavAction> {
    state.poll_background(ui.ctx(), project);
    if let Some((model, label)) = state.pending_open_as_project.take() {
        return Some(DeployNavAction::OpenAsNewProject { model, label });
    }

    match state.sub_tab {
        DeploySubTab::IoAndSystemTags => {
            show_io_and_system_tags(ui, &mut project.ctrl_mut().master, state, tokens);
            None
        }
        DeploySubTab::DeployAndExport => {
            show_deploy_and_export(ui, project, prefs, state, tokens)
        }
    }
}

/// Dedicated top-level Online Host workspace (accessible even before opening a `.amsp` project).
pub fn show_online(
    ui: &mut egui::Ui,
    project: &mut StudioProject,
    prefs: &mut AppPreferences,
    state: &mut DeployTabState,
    tokens: &ThemeTokens,
) -> Option<DeployNavAction> {
    state.poll_background(ui.ctx(), project);
    if let Some((model, label)) = state.pending_open_as_project.take() {
        return Some(DeployNavAction::OpenAsNewProject { model, label });
    }
    prefs.ensure_default_host();

    let mut nav_action: Option<DeployNavAction> = None;
    let busy = state.is_busy();
    let has_active_model =
        !project.ctrl().master.cvs.is_empty() || !project.ctrl().master.mvs.is_empty();

    egui::ScrollArea::vertical()
        .id_salt("online_host_main_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            // --- 1. Host Connection & Saved Profiles ---
            tokens.card_block(ui, |ui| {
                ui.horizontal(|ui| {
                    tokens.section_micro_label(
                        ui,
                        "Controller Host Connection & Saved Profiles",
                        tokens.teal,
                    );
                    if busy {
                        ui.spinner();
                        ui.label(
                            RichText::new(&state.pending_label)
                                .size(11.0)
                                .color(tokens.info),
                        );
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let running_cnt = state
                            .remote_controllers
                            .iter()
                            .filter(|c| c.state_label().1)
                            .count();
                        if !state.remote_controllers.is_empty() {
                            tokens.kpi_pill(
                                ui,
                                "RUNNING",
                                &format!("{}/{}", running_cnt, state.remote_controllers.len()),
                                if running_cnt > 0 {
                                    tokens.ok
                                } else {
                                    tokens.text_muted
                                },
                            );
                        }
                        tokens.kpi_pill(
                            ui,
                            "PROFILES",
                            &prefs.saved_hosts.len().to_string(),
                            tokens.teal,
                        );
                    });
                });

                ui.add_space(6.0);
                let mut switched_profile: Option<usize> = None;
                let mut save_profile_clicked = false;
                let mut delete_profile_clicked = false;

                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Saved Host:").color(tokens.text_secondary));
                    let sel_label = prefs
                        .saved_hosts
                        .get(prefs.selected_host_idx)
                        .map(|h| format!("{}  ({})", h.name, h.url))
                        .unwrap_or_else(|| "Select host...".to_string());
                    egui::ComboBox::from_id_salt("online_saved_host_combo")
                        .width(260.0)
                        .selected_text(RichText::new(sel_label).size(11.5))
                        .show_ui(ui, |ui| {
                            for (idx, host) in prefs.saved_hosts.iter().enumerate() {
                                let label = format!("{}  ({})", host.name, host.url);
                                if ui
                                    .selectable_label(prefs.selected_host_idx == idx, label)
                                    .clicked()
                                {
                                    switched_profile = Some(idx);
                                }
                            }
                        });

                    if ui
                        .add_enabled(!busy, egui::Button::new("Save Profile"))
                        .on_hover_text("Save or update this host profile in Model Studio preferences")
                        .clicked()
                    {
                        save_profile_clicked = true;
                    }
                    if ui
                        .add_enabled(
                            !busy && prefs.saved_hosts.len() > 1,
                            egui::Button::new("Delete"),
                        )
                        .on_hover_text("Remove the selected saved host profile")
                        .clicked()
                    {
                        delete_profile_clicked = true;
                    }

                    ui.add_space(8.0);
                    if ui
                        .add_enabled_ui(!busy, |ui| {
                            tokens.accent_button(ui, "Connect / Refresh", tokens.teal)
                        })
                        .inner
                        .on_hover_text("Fetch controllers, snapshots, and runtime status from this host")
                        .clicked()
                    {
                        state.trigger_connect_refresh();
                    }
                });

                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Name:").color(tokens.text_secondary));
                    ui.add_enabled(
                        !busy,
                        egui::TextEdit::singleline(&mut state.host_profile_name)
                            .hint_text("e.g. Proxmox LXC")
                            .desired_width(140.0),
                    );
                    ui.add_space(6.0);
                    ui.label(RichText::new("URL:").color(tokens.text_secondary));
                    ui.add_enabled(
                        !busy,
                        egui::TextEdit::singleline(&mut state.supervisor_url)
                            .hint_text("http://192.168.x.x:8080")
                            .font(egui::TextStyle::Monospace)
                            .desired_width(240.0),
                    );
                    ui.add_space(6.0);
                    ui.label(RichText::new("API Key:").color(tokens.text_secondary));
                    ui.add_enabled(
                        !busy,
                        egui::TextEdit::singleline(&mut state.supervisor_api_key)
                            .password(true)
                            .desired_width(155.0),
                    );
                });

                if let Some(idx) = switched_profile {
                    prefs.selected_host_idx = idx;
                    prefs.save();
                    let active = prefs.active_host();
                    state.sync_from_host_profile(&active);
                    state.log_tail_viewer = None;
                    state.trigger_connect_refresh();
                } else if save_profile_clicked {
                    if state.supervisor_url.trim().is_empty() {
                        state.status_message = "Enter a valid Controller Host URL before saving.".to_string();
                        state.status_is_error = true;
                    } else {
                        let idx = prefs.upsert_host(
                            &state.host_profile_name,
                            &state.supervisor_url,
                            &state.supervisor_api_key,
                        );
                        let saved = prefs.saved_hosts[idx].clone();
                        state.sync_from_host_profile(&saved);
                        state.status_message =
                            format!("Saved host profile '{}' ({}).", saved.name, saved.url);
                        state.status_is_error = false;
                    }
                } else if delete_profile_clicked {
                    let removed_name = prefs.active_host().name;
                    if prefs.remove_host(prefs.selected_host_idx) {
                        let next = prefs.active_host();
                        state.sync_from_host_profile(&next);
                        state.status_message = format!("Deleted host profile '{}'.", removed_name);
                        state.status_is_error = false;
                    }
                }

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

            // Optional post-import banner (if user imported a sibling into the open workspace)
            if let Some(act) = render_post_import_banner(ui, project, state, tokens) {
                nav_action = Some(act);
            }

            ui.add_space(8.0);

            // --- 2. Live Controllers & Snapshots on Host ---
            tokens.card_block(ui, |ui| {
                ui.horizontal(|ui| {
                    tokens.section_micro_label(
                        ui,
                        &format!(
                            "Controllers & Snapshots on Host ({})",
                            state.remote_controllers.len()
                        ),
                        tokens.teal,
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            RichText::new(&state.supervisor_url)
                                .size(11.0)
                                .monospace()
                                .color(tokens.text_muted),
                        );
                    });
                });
                ui.add_space(6.0);

                if state.remote_controllers.is_empty() {
                    ui.label(
                        RichText::new(
                            "No controllers loaded yet. Pick a saved host profile above (or enter your host IP) and click 'Connect / Refresh' to browse live controllers, snapshots, and engine logs.",
                        )
                        .size(11.5)
                        .color(tokens.text_muted),
                    );
                } else {
                    let mut open_proj_req: Option<(String, Option<String>)> = None;
                    let mut import_req: Option<(String, Option<String>)> = None;
                    let mut diff_req: Option<String> = None;
                    let mut log_req: Option<String> = None;
                    let mut start_req: Option<(String, String)> = None;
                    let mut stop_req: Option<String> = None;
                    let active_clean = project.ctrl().master.clean_name();

                    egui::Grid::new("online_remote_controllers_grid")
                        .striped(true)
                        .spacing([12.0, 6.0])
                        .show(ui, |ui| {
                            for hdr in [
                                "Controller",
                                "State",
                                "Active / Snapshot Version",
                                "Actions",
                            ] {
                                ui.label(
                                    RichText::new(hdr)
                                        .size(11.0)
                                        .strong()
                                        .color(tokens.text_secondary),
                                );
                            }
                            ui.end_row();

                            for rc in &state.remote_controllers {
                                let is_match = has_active_model && rc.id == active_clean;
                                let (st_lbl, is_running) = rc.state_label();
                                let st_col = if is_running {
                                    tokens.ok
                                } else if st_lbl == "Failed" {
                                    tokens.danger
                                } else {
                                    tokens.text_muted
                                };

                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(&rc.id)
                                            .size(12.0)
                                            .strong()
                                            .color(if is_match {
                                                tokens.teal
                                            } else {
                                                tokens.text_primary
                                            }),
                                    );
                                    if is_match {
                                        ui.label(
                                            RichText::new("(active)")
                                                .size(10.5)
                                                .color(tokens.teal),
                                        );
                                    }
                                });

                                ui.horizontal(|ui| {
                                    let st_resp = ui.label(
                                        RichText::new(&st_lbl).size(11.0).strong().color(st_col),
                                    );
                                    if let Some(err) = &rc.last_error {
                                        if !err.trim().is_empty() {
                                            st_resp.on_hover_text(err);
                                        }
                                    }
                                    if rc.autostart {
                                        let mode_txt = if rc.boot_mode == 1 {
                                            "Auto: Open Loop"
                                        } else {
                                            "Auto: Off"
                                        };
                                        let fill = Color32::from_rgba_unmultiplied(
                                            tokens.info.r(),
                                            tokens.info.g(),
                                            tokens.info.b(),
                                            28,
                                        );
                                        egui::Frame::new()
                                            .fill(fill)
                                            .stroke(Stroke::new(1.0_f32, tokens.info))
                                            .corner_radius(3.0)
                                            .inner_margin(egui::Margin::symmetric(5, 1))
                                            .show(ui, |ui| {
                                                ui.label(
                                                    RichText::new(mode_txt)
                                                        .size(9.5)
                                                        .strong()
                                                        .color(tokens.info),
                                                );
                                            });
                                    }
                                    if rc.restart_count > 0 {
                                        ui.label(
                                            RichText::new(format!("↻{}", rc.restart_count))
                                                .size(10.5)
                                                .color(tokens.warn),
                                        )
                                        .on_hover_text("Crash supervision restarts since last start");
                                    }
                                });

                                let selected_ver = state
                                    .selected_remote_version
                                    .entry(rc.id.clone())
                                    .or_insert_with(|| {
                                        rc.active_model
                                            .clone()
                                            .or_else(|| rc.models.first().cloned())
                                            .unwrap_or_default()
                                    });
                                if rc.models.is_empty() {
                                    ui.label(
                                        RichText::new("—")
                                            .size(11.0)
                                            .monospace()
                                            .color(tokens.text_muted),
                                    );
                                } else {
                                    let active_fname = rc.active_model.as_deref();
                                    let format_ver = |fname: &str| -> String {
                                        if active_fname == Some(fname) {
                                            format!("{} (active)", fname)
                                        } else {
                                            fname.to_string()
                                        }
                                    };
                                    egui::ComboBox::from_id_salt(("online_remote_ver", &rc.id))
                                        .width(260.0)
                                        .selected_text(
                                            RichText::new(format_ver(selected_ver))
                                                .size(11.0)
                                                .monospace(),
                                        )
                                        .show_ui(ui, |ui| {
                                            for m in &rc.models {
                                                ui.selectable_value(
                                                    selected_ver,
                                                    m.clone(),
                                                    RichText::new(format_ver(m))
                                                        .size(11.0)
                                                        .monospace(),
                                                );
                                            }
                                        });
                                }
                                let chosen_ver = selected_ver.clone();

                                ui.horizontal(|ui| {
                                    if ui
                                        .add_enabled_ui(!busy, |ui| {
                                            tokens.accent_button(ui, "Open as Project", tokens.teal)
                                        })
                                        .inner
                                        .on_hover_text(
                                            "Pull this live/snapshot model and open it directly in Master Matrix as a standalone workspace",
                                        )
                                        .clicked()
                                    {
                                        let fname = if chosen_ver.is_empty() {
                                            None
                                        } else {
                                            Some(chosen_ver.clone())
                                        };
                                        open_proj_req = Some((rc.id.clone(), fname));
                                    }

                                    if ui
                                        .add_enabled(
                                            !busy && has_active_model,
                                            egui::Button::new("Import Sibling").small(),
                                        )
                                        .on_hover_text(
                                            "Add this snapshot as a sibling controller in your currently open .amsp project (preserves active Master, Cases & Datasets)",
                                        )
                                        .on_disabled_hover_text(
                                            "Open a project first to import a sibling, or use 'Open as Project' instead.",
                                        )
                                        .clicked()
                                    {
                                        let fname = if chosen_ver.is_empty() {
                                            None
                                        } else {
                                            Some(chosen_ver.clone())
                                        };
                                        import_req = Some((rc.id.clone(), fname));
                                    }

                                    if ui
                                        .add_enabled(
                                            !busy && has_active_model,
                                            egui::Button::new("Diff vs. Active").small(),
                                        )
                                        .on_hover_text(
                                            "Diff this live controller against your currently open Master Model",
                                        )
                                        .on_disabled_hover_text(
                                            "Open a project with a Master Model to compare against this live controller.",
                                        )
                                        .clicked()
                                    {
                                        diff_req = Some(rc.id.clone());
                                    }

                                    if ui
                                        .add_enabled(!busy, egui::Button::new("Logs").small())
                                        .on_hover_text("Inspect the latest apc_engine stdout/stderr log tail")
                                        .clicked()
                                    {
                                        log_req = Some(rc.id.clone());
                                    }

                                    if is_running {
                                        if ui
                                            .add_enabled(!busy, egui::Button::new("Stop").small())
                                            .clicked()
                                        {
                                            stop_req = Some(rc.id.clone());
                                        }
                                    } else if !chosen_ver.is_empty() {
                                        if ui
                                            .add_enabled(!busy, egui::Button::new("Start").small())
                                            .on_hover_text(format!("Start controller with {}", chosen_ver))
                                            .clicked()
                                        {
                                            start_req = Some((rc.id.clone(), chosen_ver));
                                        }
                                    }
                                });
                                ui.end_row();
                            }
                        });

                    if let Some((cid, fname)) = open_proj_req {
                        let sup = state.supervisor_url.clone();
                        let key = state.supervisor_api_key.clone();
                        let lbl = match &fname {
                            Some(f) => format!("Opening '{}/{}'", cid, f),
                            None => format!("Opening live '{}'", cid),
                        };
                        state.spawn_http(&lbl, move || {
                            fetch_remote_snapshot_for_import(
                                &sup,
                                &key,
                                &cid,
                                fname.as_deref(),
                                true,
                            )
                        });
                    } else if let Some((cid, fname)) = import_req {
                        let sup = state.supervisor_url.clone();
                        let key = state.supervisor_api_key.clone();
                        let lbl = match &fname {
                            Some(f) => format!("Importing '{}/{}'", cid, f),
                            None => format!("Importing live '{}'", cid),
                        };
                        state.spawn_http(&lbl, move || {
                            fetch_remote_snapshot_for_import(
                                &sup,
                                &key,
                                &cid,
                                fname.as_deref(),
                                false,
                            )
                        });
                    } else if let Some(cid) = diff_req {
                        let sup = state.supervisor_url.clone();
                        let key = state.supervisor_api_key.clone();
                        state.spawn_http(&format!("Fetching live model '{}'", cid), move || {
                            fetch_live_model_for_diff(&sup, &key, &cid)
                        });
                    } else if let Some(cid) = log_req {
                        let sup = state.supervisor_url.clone();
                        let key = state.supervisor_api_key.clone();
                        state.spawn_http(&format!("Fetching logs for '{}'", cid), move || {
                            fetch_controller_log_tail(&sup, &key, &cid, 120)
                        });
                    } else if let Some(cid) = stop_req {
                        let sup = state.supervisor_url.clone();
                        let key = state.supervisor_api_key.clone();
                        state.spawn_http(&format!("Stopping '{}'", cid), move || {
                            stop_remote_controller(&sup, &key, &cid)
                        });
                    } else if let Some((cid, fname)) = start_req {
                        let sup = state.supervisor_url.clone();
                        let key = state.supervisor_api_key.clone();
                        state.spawn_http(&format!("Starting '{}'", cid), move || {
                            start_remote_controller(&sup, &key, &cid, &fname)
                        });
                    }
                }
            });

            // --- 3. Optional Diff vs. Active Master ---
            render_live_diff_card(ui, project, state, tokens);

            // --- 4. Optional Live Controller Log Tail Viewer ---
            let mut close_logs = false;
            let mut refresh_logs_id: Option<String> = None;
            if let Some((cid, lines)) = &state.log_tail_viewer {
                ui.add_space(8.0);
                tokens.card_block(ui, |ui| {
                    ui.horizontal(|ui| {
                        tokens.section_micro_label(
                            ui,
                            &format!("Engine Log Tail — '{}'", cid),
                            tokens.info,
                        );
                        tokens.kpi_pill(ui, "LINES", &lines.len().to_string(), tokens.info);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("Close").clicked() {
                                close_logs = true;
                            }
                            if ui.small_button("Copy").clicked() {
                                ui.ctx().copy_text(lines.join("\n"));
                            }
                            if ui
                                .add_enabled(!busy, egui::Button::new("Refresh").small())
                                .clicked()
                            {
                                refresh_logs_id = Some(cid.clone());
                            }
                        });
                    });
                    ui.add_space(4.0);
                    let log_text = if lines.is_empty() {
                        "(log file is empty)".to_string()
                    } else {
                        lines.join("\n")
                    };
                    egui::ScrollArea::vertical()
                        .id_salt("online_log_tail_scroll")
                        .max_height(260.0)
                        .stick_to_bottom(true)
                        .show(ui, |ui| {
                            ui.add(
                                egui::TextEdit::multiline(&mut log_text.as_str())
                                    .font(egui::TextStyle::Monospace)
                                    .desired_width(f32::INFINITY)
                                    .desired_rows(12),
                            );
                        });
                });
            }
            if close_logs {
                state.log_tail_viewer = None;
            } else if let Some(cid) = refresh_logs_id {
                let sup = state.supervisor_url.clone();
                let key = state.supervisor_api_key.clone();
                state.spawn_http(&format!("Refreshing logs for '{}'", cid), move || {
                    fetch_controller_log_tail(&sup, &key, &cid, 120)
                });
            }
        });

    nav_action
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
        .stroke(Stroke::new(1.0_f32, color))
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
        .stroke(Stroke::new(1.0_f32, color))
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
                .stroke(Stroke::new(1.0_f32, tokens.ok))
                .corner_radius(3.0)
                .inner_margin(egui::Margin::symmetric(6, 1))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new("Single Source of Truth: model.json -> controller_host auto-syncs OPC UA")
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
            let preview_id = model.deploy.default_node_id(sample_mv, "SP_Target");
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

fn render_post_import_banner(
    ui: &mut egui::Ui,
    project: &StudioProject,
    state: &mut DeployTabState,
    tokens: &ThemeTokens,
) -> Option<DeployNavAction> {
    let mut nav_action = None;
    let mut dismiss_import_banner = false;
    if let Some((imp_idx, imp_name)) = state.last_imported_controller.clone() {
        if imp_idx < project.controllers.len() {
            ui.add_space(6.0);
            let fill = Color32::from_rgba_unmultiplied(
                tokens.teal.r(),
                tokens.teal.g(),
                tokens.teal.b(),
                24,
            );
            egui::Frame::new()
                .fill(fill)
                .stroke(Stroke::new(1.0_f32, tokens.teal))
                .corner_radius(4.0)
                .inner_margin(egui::Margin::symmetric(8, 6))
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new(format!(
                                "Imported sibling controller '{}' — ready for side-by-side comparison:",
                                imp_name
                            ))
                            .size(11.5)
                            .strong()
                            .color(tokens.teal),
                        );
                        if tokens
                            .accent_button(ui, "Compare in Master Matrix (Ref Diff)", tokens.teal)
                            .on_hover_text("Open Master Matrix with this imported snapshot overlaid as Reference Controller + Tuning Diff drawer")
                            .clicked()
                        {
                            nav_action = Some(DeployNavAction::CompareWithController(imp_idx));
                        }
                        if ui
                            .button("Switch to Imported")
                            .on_hover_text("Make the imported snapshot controller active in the workspace")
                            .clicked()
                        {
                            nav_action = Some(DeployNavAction::SwitchToController(imp_idx));
                        }
                        if ui.small_button("Dismiss").clicked() {
                            dismiss_import_banner = true;
                        }
                    });
                });
        } else {
            dismiss_import_banner = true;
        }
    }
    if dismiss_import_banner {
        state.last_imported_controller = None;
    }
    nav_action
}

fn render_live_diff_card(
    ui: &mut egui::Ui,
    project: &mut StudioProject,
    state: &mut DeployTabState,
    tokens: &ThemeTokens,
) {
    let mut clear_diff = false;
    let mut import_live_diff = false;
    if let Some((live_id, live_model)) = &state.live_diff_target {
        ui.add_space(8.0);
        let diff = project.ctrl().master.diff_against(live_model);
        let total = diff.total_changes();
        tokens.card_block(ui, |ui| {
            ui.horizontal(|ui| {
                tokens.section_micro_label(
                    ui,
                    &format!("Pre-Deploy Diff vs. Live '{}'", live_id),
                    tokens.warn,
                );
                tokens.kpi_pill(
                    ui,
                    "CHANGES",
                    &total.to_string(),
                    if total == 0 { tokens.ok } else { tokens.warn },
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button("Close Diff").clicked() {
                        clear_diff = true;
                    }
                    if ui
                        .small_button("Import Live as Sibling")
                        .on_hover_text("Add this fetched live model as a new sibling controller in the .amsp workspace")
                        .clicked()
                    {
                        import_live_diff = true;
                    }
                });
            });

            ui.add_space(4.0);
            if total == 0 {
                ui.label(
                    RichText::new("Master Model matches the live/latest deployed model on Controller Host.")
                        .size(11.5)
                        .color(tokens.ok),
                );
            } else {
                for (lbl, items, col) in [
                    ("Added CVs", &diff.added_cvs, tokens.ok),
                    ("Removed CVs", &diff.removed_cvs, tokens.danger),
                    ("Added MVs", &diff.added_mvs, tokens.ok),
                    ("Removed MVs", &diff.removed_mvs, tokens.danger),
                    ("Added DVs", &diff.added_dvs, tokens.ok),
                    ("Removed DVs", &diff.removed_dvs, tokens.danger),
                ] {
                    if !items.is_empty() {
                        ui.label(
                            RichText::new(format!("{}: {}", lbl, items.join(", ")))
                                .size(11.5)
                                .color(col),
                        );
                    }
                }

                if !diff.gain_diffs.is_empty() {
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(format!("Changed Steady-State Gains ({}):", diff.gain_diffs.len()))
                            .size(11.0)
                            .strong()
                            .color(tokens.text_secondary),
                    );
                    egui::Grid::new("deploy_live_gain_diff")
                        .striped(true)
                        .spacing([12.0, 2.0])
                        .show(ui, |ui| {
                            for r in diff.gain_diffs.iter().take(20) {
                                let kind = if r.is_dv { "DV" } else { "MV" };
                                ui.label(RichText::new(format!("{} ({}) -> {}", r.input_name, kind, r.cv_name)).size(11.0).monospace());
                                ui.label(RichText::new(format!("Live {:+.4}", r.ref_k)).size(11.0).color(tokens.text_muted));
                                ui.label(RichText::new(format!("New {:+.4}", r.active_k)).size(11.0).color(tokens.text_primary));
                                ui.label(RichText::new(format!("Δ {:+.4}", r.delta_k)).size(11.0).color(tokens.warn));
                                ui.end_row();
                            }
                        });
                }

                if !diff.tuning_diffs.is_empty() {
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(format!("Changed Limits / Tuning ({}):", diff.tuning_diffs.len()))
                            .size(11.0)
                            .strong()
                            .color(tokens.text_secondary),
                    );
                    egui::Grid::new("deploy_live_tuning_diff")
                        .striped(true)
                        .spacing([12.0, 2.0])
                        .show(ui, |ui| {
                            for r in diff.tuning_diffs.iter().take(25) {
                                ui.label(RichText::new(format!("[{}] {}.{}", r.role, r.variable, r.parameter)).size(11.0).monospace());
                                ui.label(RichText::new(format!("Live: {}", r.ref_val)).size(11.0).color(tokens.text_muted));
                                ui.label(RichText::new(format!("New: {}", r.active_val)).size(11.0).color(tokens.warn));
                                ui.end_row();
                            }
                        });
                }
            }
        });
    }
    if import_live_diff {
        if let Some((live_id, live_model)) = state.live_diff_target.clone() {
            let hint = format!("{}_Live", live_id);
            let new_idx = project.import_controller_model(live_model, &hint);
            let imported_name = project.controllers[new_idx].master.name.clone();
            state.last_imported_controller = Some((new_idx, imported_name.clone()));
            state.status_message = format!(
                "Imported live '{}' as sibling controller '{}' (active Master untouched).",
                live_id, imported_name
            );
            state.status_is_error = false;
        }
    }
    if clear_diff {
        state.live_diff_target = None;
    }
}

fn show_deploy_and_export(
    ui: &mut egui::Ui,
    project: &mut StudioProject,
    prefs: &mut AppPreferences,
    state: &mut DeployTabState,
    tokens: &ThemeTokens,
) -> Option<DeployNavAction> {
    prefs.ensure_default_host();
    let mut nav_action: Option<DeployNavAction> = None;
    let checks = project.ctrl().master.pre_deploy_checks();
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
    let all_green = err_count == 0 && warn_count == 0;

    egui::ScrollArea::vertical()
        .id_salt("deploy_export_main_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            // --- 1. Pre-Deploy Readiness Checklist (1-line summary when all green; auto-expanded on warn/fail) ---
            tokens.card_block(ui, |ui| {
                ui.horizontal(|ui| {
                    tokens.section_micro_label(
                        ui,
                        "Pre-Deploy Readiness",
                        if all_green { tokens.ok } else if err_count > 0 { tokens.danger } else { tokens.warn },
                    );
                    ui.add_space(6.0);
                    if all_green {
                        let fill = Color32::from_rgba_unmultiplied(
                            tokens.ok.r(),
                            tokens.ok.g(),
                            tokens.ok.b(),
                            30,
                        );
                        egui::Frame::new()
                            .fill(fill)
                            .stroke(Stroke::new(1.0_f32, tokens.ok))
                            .corner_radius(3.0)
                            .inner_margin(egui::Margin::symmetric(6, 1))
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new(format!("{}/{} Checks Passed — Ready to Deploy", ok_count, checks.len()))
                                        .size(11.0)
                                        .strong()
                                        .color(tokens.ok),
                                );
                            });
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if all_green {
                            let toggle_lbl = if state.show_checklist_details {
                                "Hide Details ▴"
                            } else {
                                "Details ▾"
                            };
                            if ui.small_button(toggle_lbl).clicked() {
                                state.show_checklist_details = !state.show_checklist_details;
                            }
                        }
                        tokens.kpi_pill(ui, "PASSED", &ok_count.to_string(), tokens.ok);
                        if warn_count > 0 {
                            tokens.kpi_pill(ui, "WARNINGS", &warn_count.to_string(), tokens.warn);
                        }
                        if err_count > 0 {
                            tokens.kpi_pill(ui, "ERRORS", &err_count.to_string(), tokens.danger);
                        }
                    });
                });

                if !all_green || state.show_checklist_details {
                    ui.add_space(6.0);
                    egui::Grid::new("deploy_checks_grid")
                        .spacing([10.0, 3.0])
                        .show(ui, |ui| {
                            for chk in &checks {
                                let (badge, color) = match chk.severity {
                                    DeployCheckSeverity::Ok => ("PASS", tokens.ok),
                                    DeployCheckSeverity::Warn => ("WARN", tokens.warn),
                                    DeployCheckSeverity::Error => ("FAIL", tokens.danger),
                                };
                                let fill = Color32::from_rgba_unmultiplied(
                                    color.r(),
                                    color.g(),
                                    color.b(),
                                    34,
                                );
                                egui::Frame::new()
                                    .fill(fill)
                                    .stroke(Stroke::new(1.0_f32, color))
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
                }
            });

            ui.add_space(8.0);

            // --- 2. Push to Controller Host (Streamlined — host profiles & fleet live in Online tab) ---
            tokens.card_block(ui, |ui| {
                let busy = state.is_busy();
                let blocked = err_count > 0;
                let clean_name = project.ctrl().master.clean_name();

                ui.horizontal(|ui| {
                    tokens.section_micro_label(
                        ui,
                        &format!("Push '{}' to Controller Host", clean_name),
                        tokens.info,
                    );
                    if busy {
                        ui.spinner();
                        ui.label(
                            RichText::new(&state.pending_label)
                                .size(11.0)
                                .color(tokens.info),
                        );
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .small_button("Open Online Host ->")
                            .on_hover_text("Manage saved host profiles, live controllers, snapshots, and logs in the Online workspace")
                            .clicked()
                        {
                            nav_action = Some(DeployNavAction::OpenOnlineWorkspace);
                        }
                    });
                });
                ui.add_space(6.0);

                let mut switched_profile: Option<usize> = None;
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Target Host:").color(tokens.text_secondary));
                    let sel_label = prefs
                        .saved_hosts
                        .get(prefs.selected_host_idx)
                        .map(|h| format!("{}  ({})", h.name, h.url))
                        .unwrap_or_else(|| state.supervisor_url.clone());
                    egui::ComboBox::from_id_salt("deploy_saved_host_combo")
                        .width(280.0)
                        .selected_text(RichText::new(sel_label).size(11.5))
                        .show_ui(ui, |ui| {
                            for (idx, host) in prefs.saved_hosts.iter().enumerate() {
                                let label = format!("{}  ({})", host.name, host.url);
                                if ui
                                    .selectable_label(prefs.selected_host_idx == idx, label)
                                    .clicked()
                                {
                                    switched_profile = Some(idx);
                                }
                            }
                        });

                    ui.add_space(8.0);

                    let deploy_resp = ui.add_enabled_ui(!busy && !blocked, |ui| {
                        tokens.accent_button(ui, "Deploy / Redeploy -> Controller Host", tokens.ok)
                    });
                    let deploy_btn = deploy_resp.inner.on_disabled_hover_text(if blocked {
                        "Resolve blocking Pre-Deploy Readiness errors before deploying."
                    } else {
                        "Deployment request already in progress."
                    });
                    if deploy_btn.clicked() {
                        let json_res = project.ctrl().master.to_json_pretty();
                        let clean = clean_name.clone();
                        let sup = state.supervisor_url.clone();
                        let key = state.supervisor_api_key.clone();
                        state.spawn_http("Deploying model & syncing OPC UA", move || {
                            push_model_to_supervisor(json_res, &clean, &sup, &key)
                        });
                    }

                    if ui
                        .add_enabled(!busy, egui::Button::new("Diff vs. Live"))
                        .on_hover_text(format!(
                            "Fetch live '{}' from Controller Host and compare gains, limits, and tuning before deploying",
                            clean_name
                        ))
                        .clicked()
                    {
                        let cid = clean_name.clone();
                        let sup = state.supervisor_url.clone();
                        let key = state.supervisor_api_key.clone();
                        state.spawn_http(&format!("Fetching live model '{}'", cid), move || {
                            fetch_live_model_for_diff(&sup, &key, &cid)
                        });
                    }
                });

                if let Some(idx) = switched_profile {
                    prefs.selected_host_idx = idx;
                    prefs.save();
                    let active = prefs.active_host();
                    state.sync_from_host_profile(&active);
                }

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

                if let Some(act) = render_post_import_banner(ui, project, state, tokens) {
                    nav_action = Some(act);
                }
            });

            // --- 3. Pre-Deploy Diff vs. Live Controller (shown when requested) ---
            render_live_diff_card(ui, project, state, tokens);

            ui.add_space(8.0);

            // --- 4. Artifact Preview Card (Collapsed by default so Deployment stays clean & snappy) ---
            tokens.card_block(ui, |ui| {
                ui.horizontal(|ui| {
                    tokens.section_micro_label(ui, "Artifact Preview", tokens.accent_deploy);
                    if state.show_artifact_preview {
                        ui.separator();
                        ui.selectable_value(&mut state.preview_mode, PreviewKind::Json, "Model JSON");
                        ui.selectable_value(
                            &mut state.preview_mode,
                            PreviewKind::Csv,
                            "DCS IO List (CSV)",
                        );
                        ui.selectable_value(
                            &mut state.preview_mode,
                            PreviewKind::Manifest,
                            "Bundle Manifest (SHA-256)",
                        );
                    } else {
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new("Model JSON · DCS IO List (CSV) · SHA-256 Release Manifest")
                                .size(11.0)
                                .color(tokens.text_muted),
                        );
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let btn_lbl = if state.show_artifact_preview {
                            "Hide Preview ▴"
                        } else {
                            "Show Preview ▸"
                        };
                        if ui.small_button(btn_lbl).clicked() {
                            state.show_artifact_preview = !state.show_artifact_preview;
                        }
                    });
                });

                if state.show_artifact_preview {
                    let active_model = &project.ctrl().master;
                    let preview_text = match state.preview_mode {
                        PreviewKind::Json => active_model
                            .to_json_pretty()
                            .unwrap_or_else(|e| format!("Error: {}", e)),
                        PreviewKind::Csv => active_model.to_dcs_io_csv(),
                        PreviewKind::Manifest => build_release_bundle(active_model)
                            .map(|(m, _)| m)
                            .unwrap_or_else(|e| format!("Error: {}", e)),
                    };
                    let line_count = preview_text.lines().count();
                    let kb = (preview_text.len() as f64) / 1024.0;

                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!("{} lines  |  {:.1} KB", line_count, kb))
                                .size(11.0)
                                .color(tokens.text_muted),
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
                        });
                    });
                    ui.add_space(4.0);

                    egui::ScrollArea::vertical()
                        .id_salt("deploy_artifact_preview_scroll")
                        .max_height(340.0)
                        .show(ui, |ui| {
                            ui.add(
                                egui::TextEdit::multiline(&mut preview_text.as_str())
                                    .font(egui::TextStyle::Monospace)
                                    .desired_width(f32::INFINITY)
                                    .desired_rows(18),
                            );
                        });
                }
            });
        });

    nav_action
}

fn fetch_remote_snapshot_for_import(
    base_url: &str,
    api_key: &str,
    controller_id: &str,
    filename: Option<&str>,
    as_new_project: bool,
) -> DeployAsyncResult {
    let client = match build_http_client(8) {
        Ok(c) => c,
        Err(e) => {
            return DeployAsyncResult::SnapshotImported {
                ok: false,
                message: e,
                label_hint: controller_id.to_string(),
                model: None,
                as_new_project,
            }
        }
    };

    let (url, label_hint, display_src) = match filename.filter(|f| !f.trim().is_empty()) {
        Some(fname) => {
            let stem = std::path::Path::new(fname)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or(controller_id)
                .to_string();
            (
                format!(
                    "{}/api/controllers/{}/models/{}",
                    base_url.trim_end_matches('/'),
                    controller_id,
                    fname
                ),
                stem,
                format!("{}/{}", controller_id, fname),
            )
        }
        None => (
            format!(
                "{}/api/controllers/{}/config",
                base_url.trim_end_matches('/'),
                controller_id
            ),
            format!("{}_Live", controller_id),
            format!("{} (live)", controller_id),
        ),
    };

    let mut req = client.get(&url);
    if !api_key.trim().is_empty() {
        req = req.header("x-api-key", api_key.trim());
    }
    match req.send() {
        Ok(resp) => {
            let code = resp.status();
            let text = resp.text().unwrap_or_default();
            if code.is_success() {
                match serde_json::from_str::<UnifiedModel>(&text) {
                    Ok(u) => DeployAsyncResult::SnapshotImported {
                        ok: true,
                        message: format!("Fetched snapshot '{}'", display_src),
                        label_hint,
                        model: Some(Box::new(StudioModel::from_unified_model(u))),
                        as_new_project,
                    },
                    Err(e) => DeployAsyncResult::SnapshotImported {
                        ok: false,
                        message: format!(
                            "Snapshot '{}' uses incompatible/legacy schema ({}).",
                            display_src, e
                        ),
                        label_hint,
                        model: None,
                        as_new_project,
                    },
                }
            } else {
                DeployAsyncResult::SnapshotImported {
                    ok: false,
                    message: format!(
                        "Failed to fetch snapshot '{}' (HTTP {}): {}",
                        display_src,
                        code.as_u16(),
                        text
                    ),
                    label_hint,
                    model: None,
                    as_new_project,
                }
            }
        }
        Err(e) => DeployAsyncResult::SnapshotImported {
            ok: false,
            message: format!("Failed to reach {}: {}", url, e),
            label_hint,
            model: None,
            as_new_project,
        },
    }
}

fn fetch_controller_log_tail(
    base_url: &str,
    api_key: &str,
    controller_id: &str,
    lines: usize,
) -> DeployAsyncResult {
    let client = match build_http_client(6) {
        Ok(c) => c,
        Err(e) => {
            return DeployAsyncResult::LogTailFetched {
                ok: false,
                message: e,
                controller_id: controller_id.to_string(),
                lines: vec![],
            }
        }
    };
    let url = format!(
        "{}/api/controllers/{}/logs/tail?lines={}",
        base_url.trim_end_matches('/'),
        controller_id,
        lines
    );
    let mut req = client.get(&url);
    if !api_key.trim().is_empty() {
        req = req.header("x-api-key", api_key.trim());
    }
    match req.send() {
        Ok(resp) => {
            let code = resp.status();
            let text = resp.text().unwrap_or_default();
            if code.is_success() {
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) {
                    let tail: Vec<String> = v
                        .get("lines")
                        .and_then(|arr| arr.as_array())
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|x| x.as_str().map(|s| s.to_string()))
                                .collect()
                        })
                        .unwrap_or_default();
                    let n = tail.len();
                    DeployAsyncResult::LogTailFetched {
                        ok: true,
                        message: format!("Loaded last {} log lines for '{}'.", n, controller_id),
                        controller_id: controller_id.to_string(),
                        lines: tail,
                    }
                } else {
                    DeployAsyncResult::LogTailFetched {
                        ok: false,
                        message: format!("Unexpected log tail response for '{}'.", controller_id),
                        controller_id: controller_id.to_string(),
                        lines: vec![],
                    }
                }
            } else {
                let err_msg = serde_json::from_str::<serde_json::Value>(&text)
                    .ok()
                    .and_then(|v| v.get("error").and_then(|x| x.as_str()).map(|s| s.to_string()))
                    .unwrap_or(text);
                DeployAsyncResult::LogTailFetched {
                    ok: false,
                    message: format!(
                        "Logs unavailable for '{}' (HTTP {}): {}",
                        controller_id,
                        code.as_u16(),
                        err_msg
                    ),
                    controller_id: controller_id.to_string(),
                    lines: vec![],
                }
            }
        }
        Err(e) => DeployAsyncResult::LogTailFetched {
            ok: false,
            message: format!("Failed to reach {}: {}", url, e),
            controller_id: controller_id.to_string(),
            lines: vec![],
        },
    }
}

fn build_http_client(secs: u64) -> Result<reqwest::blocking::Client, String> {
    reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(secs))
        .build()
        .map_err(|e| format!("HTTP client error: {}", e))
}

fn fetch_remote_controllers(base_url: &str, api_key: &str) -> DeployAsyncResult {
    let client = match build_http_client(5) {
        Ok(c) => c,
        Err(e) => {
            return DeployAsyncResult::Controllers {
                ok: false,
                message: e,
                list: vec![],
            }
        }
    };
    let url = format!("{}/api/controllers", base_url.trim_end_matches('/'));
    let mut req = client.get(&url);
    if !api_key.trim().is_empty() {
        req = req.header("x-api-key", api_key.trim());
    }
    match req.send() {
        Ok(resp) => {
            let code = resp.status();
            let text = resp.text().unwrap_or_default();
            if code.is_success() {
                match serde_json::from_str::<Vec<RemoteControllerSummary>>(&text) {
                    Ok(mut list) => {
                        list.sort_by(|a, b| a.id.cmp(&b.id));
                        let running = list.iter().filter(|c| c.state_label().1).count();
                        DeployAsyncResult::Controllers {
                            ok: true,
                            message: format!(
                                "Connected to Controller Host ({} controllers, {} running).",
                                list.len(),
                                running
                            ),
                            list,
                        }
                    }
                    Err(e) => DeployAsyncResult::Controllers {
                        ok: false,
                        message: format!("Failed to parse controller list: {}", e),
                        list: vec![],
                    },
                }
            } else {
                DeployAsyncResult::Controllers {
                    ok: false,
                    message: format!("Controller Host returned HTTP {}: {}", code.as_u16(), text),
                    list: vec![],
                }
            }
        }
        Err(e) => DeployAsyncResult::Controllers {
            ok: false,
            message: format!("Cannot reach Controller Host at {}: {}", url, e),
            list: vec![],
        },
    }
}

fn fetch_live_model_for_diff(
    base_url: &str,
    api_key: &str,
    controller_id: &str,
) -> DeployAsyncResult {
    let client = match build_http_client(6) {
        Ok(c) => c,
        Err(e) => {
            return DeployAsyncResult::LiveModelFetched {
                ok: false,
                message: e,
                controller_id: controller_id.to_string(),
                live_model: None,
            }
        }
    };
    let url = format!(
        "{}/api/controllers/{}/config",
        base_url.trim_end_matches('/'),
        controller_id
    );
    let mut req = client.get(&url);
    if !api_key.trim().is_empty() {
        req = req.header("x-api-key", api_key.trim());
    }
    match req.send() {
        Ok(resp) => {
            let code = resp.status();
            let text = resp.text().unwrap_or_default();
            if code.is_success() {
                match serde_json::from_str::<UnifiedModel>(&text) {
                    Ok(u) => DeployAsyncResult::LiveModelFetched {
                        ok: true,
                        message: format!("Fetched live model for '{}' for pre-deploy diff.", controller_id),
                        controller_id: controller_id.to_string(),
                        live_model: Some(Box::new(StudioModel::from_unified_model(u))),
                    },
                    Err(e) => DeployAsyncResult::LiveModelFetched {
                        ok: false,
                        message: format!(
                            "Live model '{}' uses legacy/incompatible schema ({}).",
                            controller_id, e
                        ),
                        controller_id: controller_id.to_string(),
                        live_model: None,
                    },
                }
            } else {
                DeployAsyncResult::LiveModelFetched {
                    ok: false,
                    message: format!("Fetch live config failed (HTTP {}): {}", code.as_u16(), text),
                    controller_id: controller_id.to_string(),
                    live_model: None,
                }
            }
        }
        Err(e) => DeployAsyncResult::LiveModelFetched {
            ok: false,
            message: format!("Failed to reach {}: {}", url, e),
            controller_id: controller_id.to_string(),
            live_model: None,
        },
    }
}

fn start_remote_controller(
    base_url: &str,
    api_key: &str,
    controller_id: &str,
    model_filename: &str,
) -> DeployAsyncResult {
    let client = match build_http_client(8) {
        Ok(c) => c,
        Err(e) => {
            return DeployAsyncResult::Status {
                ok: false,
                message: e,
                refresh_controllers: false,
            }
        }
    };
    let url = format!(
        "{}/api/controllers/{}/start",
        base_url.trim_end_matches('/'),
        controller_id
    );
    let mut req = client
        .post(&url)
        .json(&serde_json::json!({ "model_filename": model_filename }));
    if !api_key.trim().is_empty() {
        req = req.header("x-api-key", api_key.trim());
    }
    match req.send() {
        Ok(resp) => {
            let ok = resp.status().is_success();
            let body = resp.text().unwrap_or_default();
            DeployAsyncResult::Status {
                ok,
                message: if ok {
                    format!("Started '{}' ({}): {}", controller_id, model_filename, body)
                } else {
                    format!("Start failed: {}", body)
                },
                refresh_controllers: ok,
            }
        }
        Err(e) => DeployAsyncResult::Status {
            ok: false,
            message: format!("Failed to reach {}: {}", url, e),
            refresh_controllers: false,
        },
    }
}

fn stop_remote_controller(base_url: &str, api_key: &str, controller_id: &str) -> DeployAsyncResult {
    let client = match build_http_client(8) {
        Ok(c) => c,
        Err(e) => {
            return DeployAsyncResult::Status {
                ok: false,
                message: e,
                refresh_controllers: false,
            }
        }
    };
    let url = format!(
        "{}/api/controllers/{}/stop",
        base_url.trim_end_matches('/'),
        controller_id
    );
    let mut req = client.post(&url);
    if !api_key.trim().is_empty() {
        req = req.header("x-api-key", api_key.trim());
    }
    match req.send() {
        Ok(resp) => {
            let ok = resp.status().is_success();
            let body = resp.text().unwrap_or_default();
            DeployAsyncResult::Status {
                ok,
                message: if ok {
                    format!("Stopped '{}': {}", controller_id, body)
                } else {
                    format!("Stop failed: {}", body)
                },
                refresh_controllers: ok,
            }
        }
        Err(e) => DeployAsyncResult::Status {
            ok: false,
            message: format!("Failed to reach {}: {}", url, e),
            refresh_controllers: false,
        },
    }
}

fn push_model_to_supervisor(
    json_res: anyhow::Result<String>,
    clean_name: &str,
    base_url: &str,
    api_key: &str,
) -> DeployAsyncResult {
    let json_str = match json_res {
        Ok(s) => s,
        Err(e) => {
            return DeployAsyncResult::Status {
                ok: false,
                message: format!("Serialization error: {}", e),
                refresh_controllers: false,
            }
        }
    };
    let filename = format!("{}.json", clean_name);
    let part = reqwest::blocking::multipart::Part::bytes(json_str.into_bytes())
        .file_name(filename)
        .mime_str("application/json");
    let form = match part {
        Ok(p) => reqwest::blocking::multipart::Form::new().part("file", p),
        Err(e) => {
            return DeployAsyncResult::Status {
                ok: false,
                message: format!("Multipart error: {}", e),
                refresh_controllers: false,
            }
        }
    };

    let client = match build_http_client(12) {
        Ok(c) => c,
        Err(e) => {
            return DeployAsyncResult::Status {
                ok: false,
                message: e,
                refresh_controllers: false,
            }
        }
    };

    let url = format!("{}/api/deploy", base_url.trim_end_matches('/'));
    let mut req = client.post(&url).multipart(form);
    if !api_key.trim().is_empty() {
        req = req.header("x-api-key", api_key.trim());
    }

    match req.send() {
        Ok(resp) => {
            let code = resp.status();
            let body = resp.text().unwrap_or_default();
            if code.is_success() {
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(&body) {
                    let fname = v.get("filename").and_then(|x| x.as_str()).unwrap_or("model.json");
                    let opc_ok = v.get("opc_sync_ok").and_then(|x| x.as_bool()).unwrap_or(true);
                    let opc_msg = v
                        .get("opc_sync_message")
                        .and_then(|x| x.as_str())
                        .unwrap_or("");
                    DeployAsyncResult::Status {
                        ok: opc_ok,
                        message: format!("Deployed {}  |  OPC UA: {}", fname, opc_msg),
                        refresh_controllers: true,
                    }
                } else {
                    DeployAsyncResult::Status {
                        ok: true,
                        message: format!("Deployed to Controller Host: {}", body),
                        refresh_controllers: true,
                    }
                }
            } else {
                DeployAsyncResult::Status {
                    ok: false,
                    message: format!("Controller Host rejected ({}): {}", code, body),
                    refresh_controllers: false,
                }
            }
        }
        Err(e) => DeployAsyncResult::Status {
            ok: false,
            message: format!("Failed to reach Controller Host at {}: {}", url, e),
            refresh_controllers: false,
        },
    }
}
