// src/main.rs
//
// AuTHRity Model Studio — DMCplus-Style Native Rust/egui Engineering Workbench
// Styled with a SolidCraft-inspired token-driven CAD workstation shell:
//   • Top Application Bar (Brand Mark, Workspace Tabs with Bottom Accent Bars, Theme Switcher)
//   • Contextual Command Ribbon (Project I/O, Quick Actions, Active Workspace Context)
//   • Left Project Browser (Opaque Sidebar, Micro-Headers, Left Accent-Rail Tree Rows)
//   • Main Viewport Canvas (Layered Opaque Surface Cards & Theme-Aware 60 FPS Plots)
//   • Bottom Status Bar (Live Telemetry, Model Dimensions, Active Theme)

mod model;
mod project;
mod simulator;
mod sysid;
mod theme;
mod ui;
mod vector_ops;

use eframe::egui::{self, CornerRadius, Frame, Margin, RichText, Stroke};
use model::{ModelKind, StudioCv, StudioDv, StudioMv};
use project::{AppPreferences, IdCase, StudioDataset, StudioProject, VectorList, VectorRole};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use theme::{ThemePreset, ThemeTokens};
use ui::{
    cases_tab::CasesTabState, datasets_tab::DatasetsTabState, deploy_tab::DeployTabState,
    matrix::MatrixTabState, sim_tab::SimTabState,
};

#[derive(PartialEq, Eq, Clone, Copy)]
enum ActiveView {
    Datasets,
    MasterVariables,
    MasterMatrix,
    CaseWorkbench,
    Simulator,
    Deploy,
}

impl ActiveView {
    fn accent(&self, tokens: &ThemeTokens) -> egui::Color32 {
        match self {
            ActiveView::Datasets => tokens.accent_datasets,
            ActiveView::MasterVariables | ActiveView::MasterMatrix => tokens.accent_master,
            ActiveView::CaseWorkbench => tokens.accent_cases,
            ActiveView::Simulator => tokens.accent_sim,
            ActiveView::Deploy => tokens.accent_deploy,
        }
    }

    fn breadcrumb(&self) -> &'static str {
        match self {
            ActiveView::Datasets => "DATASETS & VECTORS  /  Historian, Formulas & Slice Editor",
            ActiveView::MasterVariables => "CONTROLLER  /  Master Variables, Rank, ECE & LP Economics",
            ActiveView::MasterMatrix => "CONTROLLER  /  Master Step-Response Matrix & RGA Conditioning",
            ActiveView::CaseWorkbench => "CONTROLLER  /  MISO Identification Case Workbench",
            ActiveView::Simulator => "VERIFY  /  In-Process Closed-Loop Clarabel DMC Simulator",
            ActiveView::Deploy => "DEPLOY  /  UnifiedModel JSON, Pure-RCAS YAML & Live Push",
        }
    }
}

#[derive(Clone)]
enum SidebarClipboard {
    Dataset(StudioDataset),
    VectorList(VectorList),
    Case(IdCase),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RenameTarget {
    Dataset(usize),
    VectorList(usize, usize),
    Case(usize),
}

struct ModelStudioApp {
    project: StudioProject,
    current_project_path: Option<PathBuf>,
    prefs: AppPreferences,
    active_view: ActiveView,
    theme_preset: ThemePreset,
    theme_applied: Option<ThemePreset>,
    show_sidebar: bool,
    show_shortcuts_modal: bool,
    show_about_modal: bool,

    datasets_state: DatasetsTabState,
    matrix_state: MatrixTabState,
    cases_state: CasesTabState,
    sim_state: SimTabState,
    deploy_state: DeployTabState,
    project_status: String,

    // Sidebar folder tree, right-click Copy/Paste clipboard, and inline Rename state
    collapsed_datasets: HashSet<usize>,
    expanded_all_vectors: HashSet<usize>,
    expanded_folders: HashSet<(usize, usize)>,
    clipboard: Option<SidebarClipboard>,
    rename_target: Option<RenameTarget>,
    rename_buf: String,
    rename_focus_next: bool,
}

impl Default for ModelStudioApp {
    fn default() -> Self {
        let prefs = AppPreferences::load();
        let theme_preset = ThemePreset::from_label(&prefs.theme_name);
        Self {
            project: StudioProject::default(),
            current_project_path: None,
            prefs,
            active_view: ActiveView::Datasets,
            theme_preset,
            theme_applied: None,
            show_sidebar: true,
            show_shortcuts_modal: false,
            show_about_modal: false,
            datasets_state: DatasetsTabState::default(),
            matrix_state: MatrixTabState::default(),
            cases_state: CasesTabState::default(),
            sim_state: SimTabState::default(),
            deploy_state: DeployTabState::default(),
            project_status: "Ready".to_string(),
            collapsed_datasets: HashSet::new(),
            expanded_all_vectors: HashSet::from([0]),
            expanded_folders: HashSet::new(),
            clipboard: None,
            rename_target: None,
            rename_buf: String::new(),
            rename_focus_next: false,
        }
    }
}

impl ModelStudioApp {
    fn new_project(&mut self) {
        self.project = StudioProject::new_blank();
        self.current_project_path = None;
        self.datasets_state = DatasetsTabState::default();
        self.matrix_state = MatrixTabState::default();
        self.cases_state = CasesTabState::default();
        self.sim_state = SimTabState::default();
        self.collapsed_datasets.clear();
        self.expanded_all_vectors = HashSet::from([0]);
        self.expanded_folders.clear();
        self.active_view = ActiveView::Datasets;
        self.project_status = "Created new blank project.".to_string();
    }

    fn open_project_path(&mut self, path: &Path) {
        match StudioProject::load_from_file(path) {
            Ok(proj) => {
                self.project = proj;
                self.current_project_path = Some(path.to_path_buf());
                self.prefs.record_recent(path);
                self.datasets_state.selected_dataset = 0;
                self.datasets_state.selected_vector_list = None;
                self.datasets_state.plotted_vectors.clear();
                if let Some(ds0) = self.project.datasets.first() {
                    if let Some(v0) = ds0.vectors.first() {
                        self.datasets_state.plotted_vectors.insert(v0.name.clone());
                    }
                }
                self.datasets_state.marked_range = None;
                self.datasets_state.mark_draft_start = None;
                self.datasets_state.reset_x_next = true;
                self.cases_state.selected_case = 0;
                self.collapsed_datasets.clear();
                self.expanded_all_vectors = HashSet::from([0]);
                self.expanded_folders.clear();
                self.project_status = format!("Opened {}", path.display());
            }
            Err(e) => self.project_status = format!("Open error: {}", e),
        }
    }

    fn open_project_dialog(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("AuTHRity Model Studio Project", &["amsp", "json"])
            .pick_file()
        {
            self.open_project_path(&path);
        }
    }

    fn save_project(&mut self) {
        if let Some(path) = self.current_project_path.clone() {
            match self.project.save_to_file(&path) {
                Ok(()) => {
                    self.prefs.record_recent(&path);
                    self.project_status = format!("Saved {}", path.display());
                }
                Err(e) => self.project_status = format!("Save error: {}", e),
            }
        } else {
            self.save_project_as_dialog();
        }
    }

    fn save_project_as_dialog(&mut self) {
        let default_name = format!(
            "{}.amsp",
            self.project.project_name.replace(' ', "_")
        );
        if let Some(path) = rfd::FileDialog::new()
            .set_file_name(default_name)
            .add_filter("AuTHRity Model Studio Project (*.amsp)", &["amsp"])
            .add_filter("JSON Project (*.json)", &["json"])
            .save_file()
        {
            match self.project.save_to_file(&path) {
                Ok(()) => {
                    self.current_project_path = Some(path.clone());
                    self.prefs.record_recent(&path);
                    self.project_status = format!("Saved {}", path.display());
                }
                Err(e) => self.project_status = format!("Save error: {}", e),
            }
        }
    }

    fn create_new_case(&mut self) {
        let idx = self.project.cases.len() + 1;
        let new_case = IdCase::new(
            format!("Case_{}", idx),
            &self.project.master,
            self.project.datasets.len(),
        );
        self.project.cases.push(new_case);
        self.cases_state.selected_case = self.project.cases.len() - 1;
        self.active_view = ActiveView::CaseWorkbench;
        self.project_status = format!("Created identification case Case_{}", idx);
    }

    fn set_theme(&mut self, preset: ThemePreset) {
        self.theme_preset = preset;
        self.prefs.theme_name = preset.label().to_string();
        self.prefs.save();
    }
}

impl eframe::App for ModelStudioApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let tokens = ThemeTokens::for_preset(self.theme_preset);
        if self.theme_applied != Some(self.theme_preset) {
            tokens.apply(ctx);
            self.theme_applied = Some(self.theme_preset);
        }

        // Global CAD keyboard shortcuts
        let (k_new, k_open, k_save, k_save_as, k_sidebar) = ctx.input(|i| {
            let cmd = i.modifiers.command;
            let shift = i.modifiers.shift;
            (
                cmd && !shift && i.key_pressed(egui::Key::N),
                cmd && !shift && i.key_pressed(egui::Key::O),
                cmd && !shift && i.key_pressed(egui::Key::S),
                cmd && shift && i.key_pressed(egui::Key::S),
                cmd && !shift && i.key_pressed(egui::Key::B),
            )
        });
        if k_new {
            self.new_project();
        } else if k_open {
            self.open_project_dialog();
        } else if k_save_as {
            self.save_project_as_dialog();
        } else if k_save {
            self.save_project();
        } else if k_sidebar {
            self.show_sidebar = !self.show_sidebar;
        }

        let active_accent = self.active_view.accent(&tokens);

        // =====================================================================
        // 1. TOP APPLICATION MENU BAR (File / Edit / View / Tools / Help)
        // =====================================================================
        egui::TopBottomPanel::top("solid_app_bar")
            .frame(
                Frame::new()
                    .fill(tokens.app_bar_bg)
                    .inner_margin(Margin::symmetric(10, 4)),
            )
            .show(ctx, |ui| {
                egui::menu::bar(ui, |ui| {
                    // Geometric CAD Brand Mark
                    Frame::new()
                        .fill(tokens.accent_primary)
                        .corner_radius(CornerRadius::same(tokens.radius_sm))
                        .inner_margin(Margin::symmetric(7, 2))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new("AT")
                                    .size(11.5)
                                    .strong()
                                    .color(tokens.text_on_accent),
                            );
                        });

                    ui.label(
                        RichText::new("MODEL STUDIO")
                            .size(12.5)
                            .strong()
                            .color(tokens.text_primary),
                    );

                    ui.add_space(10.0);

                    // --- FILE MENU ---
                    ui.menu_button("File", |ui| {
                        if ui.button("New Project\tCtrl+N").clicked() {
                            self.new_project();
                            ui.close_menu();
                        }
                        if ui.button("Open Project...\tCtrl+O").clicked() {
                            self.open_project_dialog();
                            ui.close_menu();
                        }

                        let recent_clone = self.prefs.recent_projects.clone();
                        ui.menu_button("Open Recent", |ui| {
                            if recent_clone.is_empty() {
                                ui.label(RichText::new("(No recent projects)").small().color(tokens.text_muted));
                            } else {
                                for p_str in &recent_clone {
                                    let p = Path::new(p_str);
                                    let short = p
                                        .file_name()
                                        .and_then(|s| s.to_str())
                                        .unwrap_or(p_str);
                                    if ui.button(short).on_hover_text(p_str).clicked() {
                                        self.open_project_path(p);
                                        ui.close_menu();
                                    }
                                }
                                ui.separator();
                                if ui.button("Clear Recent List").clicked() {
                                    self.prefs.recent_projects.clear();
                                    self.prefs.save();
                                    ui.close_menu();
                                }
                            }
                        });

                        ui.separator();

                        if ui.button("Save Project\tCtrl+S").clicked() {
                            self.save_project();
                            ui.close_menu();
                        }
                        if ui.button("Save Project As...\tCtrl+Shift+S").clicked() {
                            self.save_project_as_dialog();
                            ui.close_menu();
                        }

                        ui.separator();

                        if ui.button("Import Plant Data (.clc / .csv)...").clicked() {
                            self.active_view = ActiveView::Datasets;
                            if self.datasets_state.trigger_import_file(&mut self.project) {
                                self.expanded_all_vectors
                                    .insert(self.datasets_state.selected_dataset);
                            }
                            self.project_status = self.datasets_state.status.clone();
                            ui.close_menu();
                        }
                        if ui.button("Import from QuestDB Historian...").clicked() {
                            self.active_view = ActiveView::Datasets;
                            self.datasets_state.show_questdb = true;
                            ui.close_menu();
                        }
                        if ui.button("Export Master Model JSON...").clicked() {
                            self.deploy_state.trigger_save_json(&self.project.master);
                            self.project_status = self.deploy_state.status_message.clone();
                            ui.close_menu();
                        }
                        if ui.button("Export OPC UA YAML (Pure RCAS)...").clicked() {
                            self.deploy_state.trigger_save_yaml(&self.project.master);
                            self.project_status = self.deploy_state.status_message.clone();
                            ui.close_menu();
                        }

                        ui.separator();

                        if ui.button("Exit").clicked() {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                            ui.close_menu();
                        }
                    });

                    // --- EDIT MENU ---
                    ui.menu_button("Edit", |ui| {
                        let has_ds = !self.project.datasets.is_empty();
                        if ui
                            .add_enabled(has_ds, egui::Button::new("Create Calculated Vector..."))
                            .clicked()
                        {
                            self.active_view = ActiveView::Datasets;
                            self.datasets_state.open_create_calc_modal();
                            ui.close_menu();
                        }
                        if ui.button("New Identification Case").clicked() {
                            self.create_new_case();
                            ui.close_menu();
                        }
                        ui.separator();
                        if ui
                            .add_enabled(
                                !self.datasets_state.plotted_vectors.is_empty(),
                                egui::Button::new("Clear Plotted Vectors"),
                            )
                            .clicked()
                        {
                            self.datasets_state.plotted_vectors.clear();
                            ui.close_menu();
                        }
                    });

                    // --- VIEW MENU ---
                    ui.menu_button("View", |ui| {
                        let sb_lbl = if self.show_sidebar {
                            "Hide Project Browser\tCtrl+B"
                        } else {
                            "Show Project Browser\tCtrl+B"
                        };
                        if ui.button(sb_lbl).clicked() {
                            self.show_sidebar = !self.show_sidebar;
                            ui.close_menu();
                        }
                        ui.menu_button("Theme", |ui| {
                            for &preset in ThemePreset::ALL {
                                let selected = self.theme_preset == preset;
                                if ui.selectable_label(selected, preset.label()).clicked() {
                                    self.set_theme(preset);
                                    ui.close_menu();
                                }
                            }
                        });
                        ui.separator();
                        if ui.button("Reset Dataset Plot Zoom").clicked() {
                            self.datasets_state.reset_x_next = true;
                            self.datasets_state.last_x_bounds = None;
                            ui.close_menu();
                        }
                    });

                    // --- TOOLS MENU ---
                    ui.menu_button("Tools", |ui| {
                        if ui.button("Connect QuestDB Historian...").clicked() {
                            self.active_view = ActiveView::Datasets;
                            self.datasets_state.show_questdb = true;
                            ui.close_menu();
                        }
                        ui.separator();
                        if ui.button("Closed-Loop DMC Simulator").clicked() {
                            self.active_view = ActiveView::Simulator;
                            ui.close_menu();
                        }
                        if ui.button("Import / Export / Deploy").clicked() {
                            self.active_view = ActiveView::Deploy;
                            ui.close_menu();
                        }
                    });

                    // --- HELP MENU ---
                    ui.menu_button("Help", |ui| {
                        if ui.button("Keyboard Shortcuts").clicked() {
                            self.show_shortcuts_modal = true;
                            ui.close_menu();
                        }
                        if ui.button("About AuTHRity Model Studio").clicked() {
                            self.show_about_modal = true;
                            ui.close_menu();
                        }
                    });

                    // Right side: Active Project File Indicator + Quick Save
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("Save").on_hover_text("Save Project (Ctrl+S)").clicked() {
                            self.save_project();
                        }
                        let file_label = self
                            .current_project_path
                            .as_ref()
                            .and_then(|p| p.file_name())
                            .and_then(|s| s.to_str())
                            .unwrap_or("Unsaved Project");
                        let file_col = if self.current_project_path.is_some() {
                            tokens.ok
                        } else {
                            tokens.warn
                        };
                        tokens.kpi_pill(ui, "PROJECT", file_label, file_col);
                    });
                });

                // 1px bottom hairline divider
                let rect = ui.max_rect();
                ui.painter().hline(
                    rect.x_range(),
                    rect.bottom(),
                    Stroke::new(1.0, tokens.border_subtle),
                );
            });

        // =====================================================================
        // 2. CONTEXTUAL COMMAND RIBBON (Dynamic Commands for Active Workspace)
        // =====================================================================
        egui::TopBottomPanel::top("solid_ribbon")
            .frame(
                Frame::new()
                    .fill(tokens.ribbon_bg)
                    .inner_margin(Margin::symmetric(10, 5)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    match self.active_view {
                        ActiveView::Datasets => {
                            if !self.project.datasets.is_empty() {
                                if tokens
                                    .accent_button(ui, "+ Calculated Vector...", tokens.teal)
                                    .clicked()
                                {
                                    self.datasets_state.open_create_calc_modal();
                                }
                            } else {
                                ui.label(
                                    RichText::new("Use File → Import or '+ Add' in Project Browser to load plant data.")
                                        .small()
                                        .color(tokens.text_muted),
                                );
                            }
                        }
                        ActiveView::MasterVariables => {
                            if ui.button("+ Add CV").clicked() {
                                let idx = self.project.master.cvs.len() + 1;
                                self.project.master.cvs.push(StudioCv::new(idx));
                                self.project.sync_all();
                            }
                            if ui.button("+ Add MV").clicked() {
                                let idx = self.project.master.mvs.len() + 1;
                                self.project.master.mvs.push(StudioMv::new(idx));
                                self.project.sync_all();
                            }
                            if ui.button("+ Add DV").clicked() {
                                let idx = self.project.master.dvs.len() + 1;
                                self.project.master.dvs.push(StudioDv::new(idx));
                                self.project.sync_all();
                            }
                            ui.separator();
                            if ui
                                .selectable_label(self.project.master.kind == ModelKind::Parametric, "Parametric (FOPDT)")
                                .clicked()
                            {
                                self.project.master.kind = ModelKind::Parametric;
                            }
                            if ui
                                .selectable_label(self.project.master.kind == ModelKind::StepResponse, "Step Response")
                                .clicked()
                            {
                                if self.project.master.kind != ModelKind::StepResponse {
                                    self.project.master.materialize_fopdt_to_step_coefficients();
                                    self.project.master.kind = ModelKind::StepResponse;
                                }
                            }
                        }
                        ActiveView::MasterMatrix => {
                            ui.selectable_value(
                                &mut self.matrix_state.show_dv_matrix,
                                false,
                                format!("CV × MV ({}×{})", self.project.master.cvs.len(), self.project.master.mvs.len()),
                            );
                            if !self.project.master.dvs.is_empty() {
                                ui.selectable_value(
                                    &mut self.matrix_state.show_dv_matrix,
                                    true,
                                    format!("CV × DV ({}×{})", self.project.master.cvs.len(), self.project.master.dvs.len()),
                                );
                            }
                            ui.separator();
                            if self.project.master.kind == ModelKind::Parametric {
                                if tokens
                                    .accent_button(ui, "Bake FOPDT → Step Response", tokens.accent_master)
                                    .clicked()
                                {
                                    self.project.master.materialize_fopdt_to_step_coefficients();
                                    self.project.master.kind = ModelKind::StepResponse;
                                    self.project_status = "Baked FOPDT curves into explicit step coefficients.".to_string();
                                }
                            } else {
                                tokens.kpi_pill(ui, "MODE", "Step Response", tokens.ok);
                            }
                        }
                        ActiveView::CaseWorkbench => {
                            if tokens.accent_button(ui, "▶ Identify Case Bank", tokens.ok).clicked() {
                                self.cases_state.pending_run = true;
                            }
                            let has_results = self
                                .project
                                .cases
                                .get(self.cases_state.selected_case)
                                .map(|c| !c.results.is_empty())
                                .unwrap_or(false);
                            if has_results
                                && tokens
                                    .accent_button(ui, "⬆ Promote Selected → Master", tokens.accent_cases)
                                    .clicked()
                            {
                                self.cases_state.pending_promote_all = true;
                            }
                            ui.separator();
                            tokens.toggle_button(
                                ui,
                                &mut self.cases_state.show_tag_mapping,
                                "Tag Mapping",
                                tokens.info,
                            );
                            if ui.button("+ New Case").clicked() {
                                self.create_new_case();
                            }
                        }
                        ActiveView::Simulator => {
                            if tokens
                                .accent_button(ui, "▶ Run Simulation", tokens.accent_sim)
                                .clicked()
                            {
                                self.sim_state.trigger_run(&self.project.master);
                                self.project_status = "Closed-loop DMC simulation completed.".to_string();
                            }
                            ui.separator();
                            tokens.toggle_button(
                                ui,
                                &mut self.sim_state.unlock_zoom,
                                "Unlock Zoom/Pan",
                                tokens.info,
                            );
                        }
                        ActiveView::Deploy => {
                            if ui.button("Open Model JSON...").clicked() {
                                self.deploy_state.trigger_open_json(&mut self.project.master);
                                self.project.sync_all();
                                self.project_status = self.deploy_state.status_message.clone();
                            }
                            if ui.button("Import Legacy (.mdl)...").clicked() {
                                self.deploy_state.trigger_import_legacy(&mut self.project.master);
                                self.project.sync_all();
                                self.project_status = self.deploy_state.status_message.clone();
                            }
                            ui.separator();
                            if tokens
                                .accent_button(ui, "Save Model JSON...", tokens.accent_deploy)
                                .clicked()
                            {
                                self.deploy_state.trigger_save_json(&self.project.master);
                                self.project_status = self.deploy_state.status_message.clone();
                            }
                            if ui.button("Save OPC UA YAML...").clicked() {
                                self.deploy_state.trigger_save_yaml(&self.project.master);
                                self.project_status = self.deploy_state.status_message.clone();
                            }
                        }
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            RichText::new(self.active_view.breadcrumb())
                                .size(11.0)
                                .color(tokens.text_muted),
                        );
                        let (dot_rect, _) = ui.allocate_exact_size(egui::vec2(6.0, 6.0), egui::Sense::hover());
                        ui.painter().rect_filled(dot_rect, 2.0, active_accent);
                    });
                });

                let rect = ui.max_rect();
                ui.painter().hline(
                    rect.x_range(),
                    rect.bottom(),
                    Stroke::new(1.0, tokens.border_subtle),
                );
            });

        // =====================================================================
        // 3. BOTTOM STATUS BAR (Telemetry & Active Controller Specs)
        // =====================================================================
        egui::TopBottomPanel::bottom("solid_status_bar")
            .frame(
                Frame::new()
                    .fill(tokens.status_bar_bg)
                    .inner_margin(Margin::symmetric(10, 4)),
            )
            .show(ctx, |ui| {
                let rect = ui.max_rect();
                ui.painter().hline(
                    rect.x_range(),
                    rect.top(),
                    Stroke::new(1.0, tokens.border_subtle),
                );

                ui.horizontal(|ui| {
                    let (dot, _) = ui.allocate_exact_size(egui::vec2(6.0, 6.0), egui::Sense::hover());
                    ui.painter().rect_filled(dot, 3.0, tokens.ok);
                    ui.label(
                        RichText::new(&self.project_status)
                            .size(11.0)
                            .color(tokens.text_secondary),
                    );

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        tokens.kpi_pill(ui, "THEME", self.theme_preset.label(), tokens.text_primary);
                        tokens.kpi_pill(
                            ui,
                            "HORIZON",
                            &format!(
                                "P={} M={} Ts={}s",
                                self.project.master.prediction_horizon,
                                self.project.master.control_horizon,
                                self.project.master.sample_time
                            ),
                            tokens.info,
                        );
                        tokens.kpi_pill(
                            ui,
                            "DIMS",
                            &format!(
                                "{} CV × {} MV × {} DV",
                                self.project.master.cvs.len(),
                                self.project.master.mvs.len(),
                                self.project.master.dvs.len()
                            ),
                            tokens.accent_master,
                        );
                        tokens.kpi_pill(
                            ui,
                            "MASTER",
                            &self.project.master.clean_name(),
                            tokens.ok,
                        );
                    });
                });
            });

        // =====================================================================
        // 4. LEFT PROJECT BROWSER (Toggleable via View menu or Ctrl+B)
        // =====================================================================
        if self.show_sidebar {
        egui::SidePanel::left("solid_project_tree")
            .resizable(true)
            .default_width(292.0)
            .min_width(210.0)
            .max_width(540.0)
            .frame(
                Frame::new()
                    .fill(tokens.sidebar_bg)
                    .inner_margin(Margin::symmetric(10, 10))
                    .stroke(Stroke::new(1.0, tokens.border_subtle)),
            )
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                    tokens.section_micro_label(ui, "Project", tokens.accent_primary);
                    ui.add_space(3.0);
                    ui.with_layout(egui::Layout::top_down_justified(egui::Align::LEFT), |ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut self.project.project_name)
                                .desired_width(0.0),
                        );
                    });

                    ui.add_space(12.0);
                    ui.separator();
                    ui.add_space(6.0);

                    // --- 1. DATASETS, FOLDERS & VECTORS (Name, Description, Units) ---
                    ui.horizontal(|ui| {
                        tokens.section_micro_label(
                            ui,
                            &format!("1. Datasets ({})", self.project.datasets.len()),
                            tokens.accent_datasets,
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.menu_button("+ Add", |ui| {
                                if ui.button("Import CLC / CSV...").clicked() {
                                    self.active_view = ActiveView::Datasets;
                                    if self.datasets_state.trigger_import_file(&mut self.project) {
                                        self.expanded_all_vectors
                                            .insert(self.datasets_state.selected_dataset);
                                    }
                                    self.project_status = self.datasets_state.status.clone();
                                    ui.close_menu();
                                }
                                if ui.button("Connect QuestDB Historian...").clicked() {
                                    self.active_view = ActiveView::Datasets;
                                    self.datasets_state.show_questdb = true;
                                    ui.close_menu();
                                }
                            });
                        });
                    });
                    ui.add_space(3.0);

                    enum DsTreeAction {
                        NewEmptyList(usize),
                        NewIndependentList(usize),
                        NewDependentList(usize),
                        OpenCalcModal(usize),
                        StartRename(RenameTarget, String),
                        CommitRename,
                        CancelRename,
                        CopyDataset(usize),
                        PasteIntoDatasets(usize),
                        DeleteDataset(usize),
                        CopyList(usize, usize),
                        PasteIntoList(usize, usize),
                        PlotList(usize, usize),
                        DeleteList(usize, usize),
                        TogglePlotVector(usize, String),
                        PlotOnlyVector(usize, String),
                        CopyVectorName(String),
                        AddVectorToFolder(usize, usize, String),
                        RemoveVectorFromFolder(usize, usize, String),
                        EditCalculatedVector(usize, String),
                        DeleteCalculatedVector(usize, String),
                    }
                    let mut ds_action: Option<DsTreeAction> = None;

                    if self.project.datasets.is_empty() {
                        let resp = tokens.tree_item(
                            ui,
                            "Load / Acquire Plant Data...",
                            self.active_view == ActiveView::Datasets,
                            tokens.accent_datasets,
                        );
                        if resp.clicked() {
                            self.active_view = ActiveView::Datasets;
                        }
                        if matches!(self.clipboard, Some(SidebarClipboard::Dataset(_))) {
                            resp.context_menu(|ui| {
                                if ui.button("Paste Dataset").clicked() {
                                    ds_action = Some(DsTreeAction::PasteIntoDatasets(0));
                                    ui.close_menu();
                                }
                            });
                        }
                    } else {
                        let has_ds_clip = matches!(self.clipboard, Some(SidebarClipboard::Dataset(_)));
                        let has_list_clip = matches!(self.clipboard, Some(SidebarClipboard::VectorList(_)));
                        let has_vec_clip = !self.datasets_state.copied_vector_names.is_empty();

                        for (i, ds) in self.project.datasets.iter().enumerate() {
                            let is_collapsed = self.collapsed_datasets.contains(&i);
                            let ds_selected = self.active_view == ActiveView::Datasets
                                && self.datasets_state.selected_dataset == i
                                && self.datasets_state.selected_vector_list.is_none();

                            let modified_vecs: HashSet<&str> = ds
                                .interpolations
                                .iter()
                                .filter(|e| e.enabled)
                                .flat_map(|e| e.vector_names.iter().map(|s| s.as_str()))
                                .collect();
                            let user_folders: Vec<(usize, String)> = ds
                                .vector_lists
                                .iter()
                                .enumerate()
                                .filter(|(_, l)| !l.is_calculated_folder)
                                .map(|(idx, l)| (idx, l.name.clone()))
                                .collect();

                            // Dataset row
                            if self.rename_target == Some(RenameTarget::Dataset(i)) {
                                let edit = ui.add(
                                    egui::TextEdit::singleline(&mut self.rename_buf)
                                        .desired_width(f32::INFINITY),
                                );
                                if self.rename_focus_next {
                                    edit.request_focus();
                                    self.rename_focus_next = false;
                                }
                                if ui.input(|inp| inp.key_pressed(egui::Key::Escape)) {
                                    ds_action = Some(DsTreeAction::CancelRename);
                                } else if ui.input(|inp| inp.key_pressed(egui::Key::Enter))
                                    || edit.lost_focus()
                                {
                                    ds_action = Some(DsTreeAction::CommitRename);
                                }
                            } else {
                                let arrow = if is_collapsed { "▸" } else { "▾" };
                                let label = format!("{} {} ({}v)", arrow, ds.name, ds.vectors.len());
                                let resp = tokens.tree_item(ui, &label, ds_selected, tokens.accent_datasets);
                                if resp.clicked() {
                                    if self.active_view == ActiveView::Datasets
                                        && self.datasets_state.selected_dataset == i
                                        && self.datasets_state.selected_vector_list.is_none()
                                    {
                                        if is_collapsed {
                                            self.collapsed_datasets.remove(&i);
                                        } else {
                                            self.collapsed_datasets.insert(i);
                                        }
                                    } else {
                                        self.datasets_state.selected_dataset = i;
                                        self.datasets_state.selected_vector_list = None;
                                        self.active_view = ActiveView::Datasets;
                                        self.collapsed_datasets.remove(&i);
                                    }
                                }
                                resp.context_menu(|ui| {
                                    if ui.button("Add Vector List (Folder)...").clicked() {
                                        ds_action = Some(DsTreeAction::NewEmptyList(i));
                                        ui.close_menu();
                                    }
                                    ui.menu_button("Quick Folder Presets", |ui| {
                                        if ui.button("Independent (SP / Feed tags)").clicked() {
                                            ds_action = Some(DsTreeAction::NewIndependentList(i));
                                            ui.close_menu();
                                        }
                                        if ui.button("Dependent (PV / OP tags)").clicked() {
                                            ds_action = Some(DsTreeAction::NewDependentList(i));
                                            ui.close_menu();
                                        }
                                    });
                                    if ui.button("Create Calculated Vector...").clicked() {
                                        ds_action = Some(DsTreeAction::OpenCalcModal(i));
                                        ui.close_menu();
                                    }
                                    ui.separator();
                                    if ui.button("Rename").clicked() {
                                        ds_action = Some(DsTreeAction::StartRename(
                                            RenameTarget::Dataset(i),
                                            ds.name.clone(),
                                        ));
                                        ui.close_menu();
                                    }
                                    if ui.button("Copy").clicked() {
                                        ds_action = Some(DsTreeAction::CopyDataset(i));
                                        ui.close_menu();
                                    }
                                    let paste_label = if has_list_clip {
                                        "Paste Vector List"
                                    } else {
                                        "Paste Dataset"
                                    };
                                    if ui.add_enabled(has_ds_clip || has_list_clip, egui::Button::new(paste_label)).clicked() {
                                        ds_action = Some(DsTreeAction::PasteIntoDatasets(i));
                                        ui.close_menu();
                                    }
                                    ui.separator();
                                    if ui.button(RichText::new("Delete Dataset").color(tokens.danger)).clicked() {
                                        ds_action = Some(DsTreeAction::DeleteDataset(i));
                                        ui.close_menu();
                                    }
                                });
                            }

                            // Child folder & vector tree under expanded dataset
                            if !is_collapsed {
                                // 1. Expandable "All Vectors" branch
                                let all_exp = self.expanded_all_vectors.contains(&i);
                                let all_arrow = if all_exp { "▾" } else { "▸" };
                                let all_lbl = format!("  {} All Vectors ({})", all_arrow, ds.vectors.len());
                                if tokens.tree_item(ui, &all_lbl, false, tokens.accent_datasets).clicked() {
                                    self.datasets_state.selected_dataset = i;
                                    self.datasets_state.selected_vector_list = None;
                                    self.active_view = ActiveView::Datasets;
                                    if all_exp {
                                        self.expanded_all_vectors.remove(&i);
                                    } else {
                                        self.expanded_all_vectors.insert(i);
                                    }
                                }
                                if all_exp {
                                    for v in &ds.vectors {
                                        let is_plotted = self.datasets_state.selected_dataset == i
                                            && self.datasets_state.plotted_vectors.contains(&v.name);
                                        let is_mod = modified_vecs.contains(v.name.as_str());
                                        let v_accent = if v.formula.is_some() { tokens.teal } else { tokens.accent_datasets };
                                        let hover_txt = if v.description.is_empty() {
                                            format!("{} ({})", v.name, v.units)
                                        } else {
                                            format!("{}\n{}\nUnits: {}", v.name, v.description, v.units)
                                        };
                                        let vresp = tokens
                                            .vector_tree_row(ui, &v.name, &v.description, &v.units, is_plotted, is_mod, v_accent)
                                            .on_hover_text(hover_txt);
                                        if vresp.clicked() {
                                            ds_action = Some(DsTreeAction::TogglePlotVector(i, v.name.clone()));
                                        }
                                        let vname = v.name.clone();
                                        let is_calc = v.formula.is_some();
                                        vresp.context_menu(|ui| {
                                            if ui.button(if is_plotted { "Hide from Plot" } else { "Show on Plot" }).clicked() {
                                                ds_action = Some(DsTreeAction::TogglePlotVector(i, vname.clone()));
                                                ui.close_menu();
                                            }
                                            if ui.button("Plot Only This").clicked() {
                                                ds_action = Some(DsTreeAction::PlotOnlyVector(i, vname.clone()));
                                                ui.close_menu();
                                            }
                                            ui.separator();
                                            if ui.button("Copy Vector").clicked() {
                                                ds_action = Some(DsTreeAction::CopyVectorName(vname.clone()));
                                                ui.close_menu();
                                            }
                                            if !user_folders.is_empty() {
                                                ui.menu_button("Add to Folder", |ui| {
                                                    for (l_idx, lname) in &user_folders {
                                                        if ui.button(lname).clicked() {
                                                            ds_action = Some(DsTreeAction::AddVectorToFolder(i, *l_idx, vname.clone()));
                                                            ui.close_menu();
                                                        }
                                                    }
                                                });
                                            }
                                            if is_calc {
                                                ui.separator();
                                                if ui.button("Edit / Properties...").clicked() {
                                                    ds_action = Some(DsTreeAction::EditCalculatedVector(i, vname.clone()));
                                                    ui.close_menu();
                                                }
                                                if ui.button(RichText::new("Delete Calculated Vector").color(tokens.danger)).clicked() {
                                                    ds_action = Some(DsTreeAction::DeleteCalculatedVector(i, vname.clone()));
                                                    ui.close_menu();
                                                }
                                            }
                                        });
                                    }
                                }

                                // 2. Expandable User & Auto-Calculated Vector List Folders
                                for (li, list) in ds.vector_lists.iter().enumerate() {
                                    let f_exp = self.expanded_folders.contains(&(i, li));
                                    let list_sel = self.active_view == ActiveView::Datasets
                                        && self.datasets_state.selected_dataset == i
                                        && self.datasets_state.selected_vector_list == Some(li);
                                    let list_accent = if list.is_calculated_folder {
                                        tokens.teal
                                    } else {
                                        tokens.accent_datasets
                                    };

                                    if self.rename_target == Some(RenameTarget::VectorList(i, li)) {
                                        let edit = ui.add(
                                            egui::TextEdit::singleline(&mut self.rename_buf)
                                                .desired_width(f32::INFINITY),
                                        );
                                        if self.rename_focus_next {
                                            edit.request_focus();
                                            self.rename_focus_next = false;
                                        }
                                        if ui.input(|inp| inp.key_pressed(egui::Key::Escape)) {
                                            ds_action = Some(DsTreeAction::CancelRename);
                                        } else if ui.input(|inp| inp.key_pressed(egui::Key::Enter))
                                            || edit.lost_focus()
                                        {
                                            ds_action = Some(DsTreeAction::CommitRename);
                                        }
                                    } else {
                                        let farrow = if f_exp { "▾" } else { "▸" };
                                        let tag = if list.is_calculated_folder { "fx " } else { "" };
                                        let flbl = format!("  {} {}{} ({})", farrow, tag, list.name, list.vector_names.len());
                                        let resp = tokens.tree_item(ui, &flbl, list_sel, list_accent);
                                        if resp.clicked() {
                                            self.datasets_state.selected_dataset = i;
                                            self.datasets_state.selected_vector_list = Some(li);
                                            self.active_view = ActiveView::Datasets;
                                            if f_exp {
                                                self.expanded_folders.remove(&(i, li));
                                            } else {
                                                self.expanded_folders.insert((i, li));
                                            }
                                        }
                                        resp.context_menu(|ui| {
                                            if ui.button("Plot All in Folder").clicked() {
                                                ds_action = Some(DsTreeAction::PlotList(i, li));
                                                ui.close_menu();
                                            }
                                            if list.is_calculated_folder && ui.button("Create Calculated Vector...").clicked() {
                                                ds_action = Some(DsTreeAction::OpenCalcModal(i));
                                                ui.close_menu();
                                            }
                                            ui.separator();
                                            if !list.is_calculated_folder && ui.button("Rename").clicked() {
                                                ds_action = Some(DsTreeAction::StartRename(
                                                    RenameTarget::VectorList(i, li),
                                                    list.name.clone(),
                                                ));
                                                ui.close_menu();
                                            }
                                            if ui.button("Copy").clicked() {
                                                ds_action = Some(DsTreeAction::CopyList(i, li));
                                                ui.close_menu();
                                            }
                                            let paste_lbl = if has_vec_clip && !list.is_calculated_folder {
                                                "Paste Vector(s) Here"
                                            } else {
                                                "Paste Vector List"
                                            };
                                            if ui
                                                .add_enabled(
                                                    has_list_clip || (has_vec_clip && !list.is_calculated_folder),
                                                    egui::Button::new(paste_lbl),
                                                )
                                                .clicked()
                                            {
                                                ds_action = Some(DsTreeAction::PasteIntoList(i, li));
                                                ui.close_menu();
                                            }
                                            if !list.is_calculated_folder {
                                                ui.separator();
                                                if ui
                                                    .button(RichText::new("Delete Folder").color(tokens.danger))
                                                    .clicked()
                                                {
                                                    ds_action = Some(DsTreeAction::DeleteList(i, li));
                                                    ui.close_menu();
                                                }
                                            }
                                        });
                                    }

                                    // Show member vectors directly inside the expanded folder!
                                    if f_exp {
                                        for vname in &list.vector_names {
                                            let Some(v) = ds.find_vector(vname) else {
                                                continue;
                                            };
                                            let is_plotted = self.datasets_state.selected_dataset == i
                                                && self.datasets_state.plotted_vectors.contains(&v.name);
                                            let is_mod = modified_vecs.contains(v.name.as_str());
                                            let hover_txt = if v.description.is_empty() {
                                                format!("{} ({})", v.name, v.units)
                                            } else {
                                                format!("{}\n{}\nUnits: {}", v.name, v.description, v.units)
                                            };
                                            let vresp = tokens
                                                .vector_tree_row(ui, &v.name, &v.description, &v.units, is_plotted, is_mod, list_accent)
                                                .on_hover_text(hover_txt);
                                            if vresp.clicked() {
                                                ds_action = Some(DsTreeAction::TogglePlotVector(i, v.name.clone()));
                                            }
                                            let vname_c = v.name.clone();
                                            let is_calc_vec = v.formula.is_some();
                                            let is_calc_dir = list.is_calculated_folder;
                                            vresp.context_menu(|ui| {
                                                if ui.button(if is_plotted { "Hide from Plot" } else { "Show on Plot" }).clicked() {
                                                    ds_action = Some(DsTreeAction::TogglePlotVector(i, vname_c.clone()));
                                                    ui.close_menu();
                                                }
                                                if ui.button("Plot Only This").clicked() {
                                                    ds_action = Some(DsTreeAction::PlotOnlyVector(i, vname_c.clone()));
                                                    ui.close_menu();
                                                }
                                                ui.separator();
                                                if ui.button("Copy Vector").clicked() {
                                                    ds_action = Some(DsTreeAction::CopyVectorName(vname_c.clone()));
                                                    ui.close_menu();
                                                }
                                                if !is_calc_dir {
                                                    if ui.button("Remove from Folder").clicked() {
                                                        ds_action = Some(DsTreeAction::RemoveVectorFromFolder(i, li, vname_c.clone()));
                                                        ui.close_menu();
                                                    }
                                                }
                                                if is_calc_vec {
                                                    ui.separator();
                                                    if ui.button("Edit / Properties...").clicked() {
                                                        ds_action = Some(DsTreeAction::EditCalculatedVector(i, vname_c.clone()));
                                                        ui.close_menu();
                                                    }
                                                    if ui.button(RichText::new("Delete Calculated Vector").color(tokens.danger)).clicked() {
                                                        ds_action = Some(DsTreeAction::DeleteCalculatedVector(i, vname_c.clone()));
                                                        ui.close_menu();
                                                    }
                                                }
                                            });
                                        }
                                    }
                                }
                            }
                        }
                    }

                    // Execute deferred dataset/folder/vector tree action cleanly
                    if let Some(act) = ds_action {
                        match act {
                            DsTreeAction::NewEmptyList(di) => {
                                if let Some(ds) = self.project.datasets.get_mut(di) {
                                    let idx = ds.vector_lists.len() + 1;
                                    let li = ds.add_vector_list(format!("Vector_List_{}", idx), Vec::new());
                                    self.collapsed_datasets.remove(&di);
                                    self.expanded_folders.insert((di, li));
                                    self.datasets_state.selected_dataset = di;
                                    self.datasets_state.selected_vector_list = Some(li);
                                    self.active_view = ActiveView::Datasets;
                                    self.rename_target = Some(RenameTarget::VectorList(di, li));
                                    self.rename_buf = ds.vector_lists[li].name.clone();
                                    self.rename_focus_next = true;
                                }
                            }
                            DsTreeAction::NewIndependentList(di) => {
                                if let Some(ds) = self.project.datasets.get_mut(di) {
                                    let names: Vec<String> = ds
                                        .vectors
                                        .iter()
                                        .filter(|v| matches!(v.role, VectorRole::Mv | VectorRole::Dv))
                                        .map(|v| v.name.clone())
                                        .collect();
                                    let n = names.len();
                                    let li = ds.add_vector_list("Independent".to_string(), names);
                                    self.collapsed_datasets.remove(&di);
                                    self.expanded_folders.insert((di, li));
                                    self.datasets_state.selected_dataset = di;
                                    self.datasets_state.selected_vector_list = Some(li);
                                    self.active_view = ActiveView::Datasets;
                                    self.project_status = format!("Created 'Independent' folder ({} vectors).", n);
                                }
                            }
                            DsTreeAction::NewDependentList(di) => {
                                if let Some(ds) = self.project.datasets.get_mut(di) {
                                    let names: Vec<String> = ds
                                        .vectors
                                        .iter()
                                        .filter(|v| v.role == VectorRole::Cv)
                                        .map(|v| v.name.clone())
                                        .collect();
                                    let n = names.len();
                                    let li = ds.add_vector_list("Dependent".to_string(), names);
                                    self.collapsed_datasets.remove(&di);
                                    self.expanded_folders.insert((di, li));
                                    self.datasets_state.selected_dataset = di;
                                    self.datasets_state.selected_vector_list = Some(li);
                                    self.active_view = ActiveView::Datasets;
                                    self.project_status = format!("Created 'Dependent' folder ({} vectors).", n);
                                }
                            }
                            DsTreeAction::OpenCalcModal(di) => {
                                self.datasets_state.selected_dataset = di;
                                self.active_view = ActiveView::Datasets;
                                self.datasets_state.open_create_calc_modal();
                            }
                            DsTreeAction::StartRename(target, current) => {
                                self.rename_target = Some(target);
                                self.rename_buf = current;
                                self.rename_focus_next = true;
                            }
                            DsTreeAction::CommitRename => {
                                let new_name = self.rename_buf.trim().to_string();
                                if !new_name.is_empty() {
                                    match self.rename_target {
                                        Some(RenameTarget::Dataset(di)) => {
                                            if let Some(ds) = self.project.datasets.get_mut(di) {
                                                ds.name = new_name;
                                            }
                                        }
                                        Some(RenameTarget::VectorList(di, li)) => {
                                            if let Some(list) = self
                                                .project
                                                .datasets
                                                .get_mut(di)
                                                .and_then(|d| d.vector_lists.get_mut(li))
                                            {
                                                list.name = new_name;
                                            }
                                        }
                                        Some(RenameTarget::Case(ci)) => {
                                            if let Some(c) = self.project.cases.get_mut(ci) {
                                                c.name = new_name;
                                            }
                                        }
                                        None => {}
                                    }
                                }
                                self.rename_target = None;
                            }
                            DsTreeAction::CancelRename => {
                                self.rename_target = None;
                            }
                            DsTreeAction::CopyDataset(di) => {
                                if let Some(ds) = self.project.datasets.get(di).cloned() {
                                    self.project_status = format!("Copied dataset '{}'.", ds.name);
                                    self.clipboard = Some(SidebarClipboard::Dataset(ds));
                                }
                            }
                            DsTreeAction::PasteIntoDatasets(di) => {
                                match self.clipboard.clone() {
                                    Some(SidebarClipboard::Dataset(mut ds)) => {
                                        ds.name = format!("{}_copy", ds.name);
                                        self.project_status = format!("Pasted dataset '{}'.", ds.name);
                                        self.project.datasets.push(ds);
                                        let new_di = self.project.datasets.len() - 1;
                                        self.datasets_state.selected_dataset = new_di;
                                        self.datasets_state.selected_vector_list = None;
                                        self.expanded_all_vectors.insert(new_di);
                                        self.project.sync_all();
                                    }
                                    Some(SidebarClipboard::VectorList(mut list)) => {
                                        if let Some(ds) = self.project.datasets.get_mut(di) {
                                            list.is_calculated_folder = false;
                                            list.name = format!("{}_copy", list.name);
                                            let lname = list.name.clone();
                                            ds.vector_lists.push(list);
                                            let new_li = ds.vector_lists.len() - 1;
                                            self.expanded_folders.insert((di, new_li));
                                            self.datasets_state.selected_dataset = di;
                                            self.datasets_state.selected_vector_list = Some(new_li);
                                            self.project_status = format!("Pasted folder '{}'.", lname);
                                        }
                                    }
                                    _ => {}
                                }
                            }
                            DsTreeAction::DeleteDataset(di) => {
                                if di < self.project.datasets.len() {
                                    let rm = self.project.datasets.remove(di);
                                    self.datasets_state.selected_dataset = di.saturating_sub(1);
                                    self.datasets_state.selected_vector_list = None;
                                    self.project_status = format!("Deleted dataset '{}'.", rm.name);
                                    self.project.sync_all();
                                }
                            }
                            DsTreeAction::CopyList(di, li) => {
                                if let Some(list) = self
                                    .project
                                    .datasets
                                    .get(di)
                                    .and_then(|d| d.vector_lists.get(li))
                                    .cloned()
                                {
                                    self.project_status = format!("Copied folder '{}'.", list.name);
                                    self.clipboard = Some(SidebarClipboard::VectorList(list));
                                }
                            }
                            DsTreeAction::PasteIntoList(di, li) => {
                                if !self.datasets_state.copied_vector_names.is_empty() {
                                    if let Some(list) = self
                                        .project
                                        .datasets
                                        .get_mut(di)
                                        .and_then(|d| d.vector_lists.get_mut(li))
                                    {
                                        if !list.is_calculated_folder {
                                            for n in &self.datasets_state.copied_vector_names {
                                                if !list.vector_names.contains(n) {
                                                    list.vector_names.push(n.clone());
                                                }
                                            }
                                            self.expanded_folders.insert((di, li));
                                            self.project_status = format!("Pasted vector(s) into '{}'.", list.name);
                                        }
                                    }
                                } else if let Some(SidebarClipboard::VectorList(mut list)) = self.clipboard.clone() {
                                    if let Some(ds) = self.project.datasets.get_mut(di) {
                                        list.is_calculated_folder = false;
                                        list.name = format!("{}_copy", list.name);
                                        ds.vector_lists.push(list);
                                        let new_li = ds.vector_lists.len() - 1;
                                        self.expanded_folders.insert((di, new_li));
                                        self.datasets_state.selected_dataset = di;
                                        self.datasets_state.selected_vector_list = Some(new_li);
                                    }
                                }
                            }
                            DsTreeAction::PlotList(di, li) => {
                                if let Some(list) = self
                                    .project
                                    .datasets
                                    .get(di)
                                    .and_then(|d| d.vector_lists.get(li))
                                {
                                    if self.datasets_state.selected_dataset != di {
                                        self.datasets_state.plotted_vectors.clear();
                                    }
                                    self.datasets_state.selected_dataset = di;
                                    self.datasets_state.selected_vector_list = Some(li);
                                    self.active_view = ActiveView::Datasets;
                                    for n in &list.vector_names {
                                        self.datasets_state.plotted_vectors.insert(n.clone());
                                    }
                                }
                            }
                            DsTreeAction::DeleteList(di, li) => {
                                if let Some(ds) = self.project.datasets.get_mut(di) {
                                    if li < ds.vector_lists.len() {
                                        let rm = ds.vector_lists.remove(li);
                                        self.datasets_state.selected_vector_list = None;
                                        self.project_status = format!("Deleted folder '{}' (raw vectors preserved).", rm.name);
                                    }
                                }
                            }
                            DsTreeAction::TogglePlotVector(di, vname) => {
                                if self.datasets_state.selected_dataset != di {
                                    self.datasets_state.selected_dataset = di;
                                    self.datasets_state.plotted_vectors.clear();
                                }
                                self.active_view = ActiveView::Datasets;
                                if self.datasets_state.plotted_vectors.contains(&vname) {
                                    self.datasets_state.plotted_vectors.remove(&vname);
                                } else {
                                    self.datasets_state.plotted_vectors.insert(vname);
                                }
                            }
                            DsTreeAction::PlotOnlyVector(di, vname) => {
                                self.datasets_state.selected_dataset = di;
                                self.active_view = ActiveView::Datasets;
                                self.datasets_state.plotted_vectors.clear();
                                self.datasets_state.plotted_vectors.insert(vname);
                            }
                            DsTreeAction::CopyVectorName(vname) => {
                                self.project_status = format!("Copied '{}' (paste into any folder).", vname);
                                self.datasets_state.copied_vector_names = vec![vname];
                            }
                            DsTreeAction::AddVectorToFolder(di, li, vname) => {
                                if let Some(list) = self
                                    .project
                                    .datasets
                                    .get_mut(di)
                                    .and_then(|d| d.vector_lists.get_mut(li))
                                {
                                    if !list.vector_names.contains(&vname) {
                                        list.vector_names.push(vname.clone());
                                        self.expanded_folders.insert((di, li));
                                        self.project_status = format!("Added '{}' to '{}'.", vname, list.name);
                                    }
                                }
                            }
                            DsTreeAction::RemoveVectorFromFolder(di, li, vname) => {
                                if let Some(list) = self
                                    .project
                                    .datasets
                                    .get_mut(di)
                                    .and_then(|d| d.vector_lists.get_mut(li))
                                {
                                    list.vector_names.retain(|n| n != &vname);
                                }
                            }
                            DsTreeAction::EditCalculatedVector(di, vname) => {
                                if let Some(ds) = self.project.datasets.get(di) {
                                    self.datasets_state.selected_dataset = di;
                                    self.active_view = ActiveView::Datasets;
                                    self.datasets_state.open_edit_calc_modal(ds, &vname);
                                }
                            }
                            DsTreeAction::DeleteCalculatedVector(di, vname) => {
                                if let Some(ds) = self.project.datasets.get_mut(di) {
                                    ds.vectors.retain(|v| !(v.name == vname && v.formula.is_some()));
                                    for list in &mut ds.vector_lists {
                                        list.vector_names.retain(|n| n != &vname);
                                    }
                                    self.datasets_state.plotted_vectors.remove(&vname);
                                    self.project_status = format!("Deleted calculated vector '{}'.", vname);
                                }
                            }
                        }
                    }

                    ui.add_space(12.0);
                    ui.separator();
                    ui.add_space(6.0);

                    // --- 2. CONTROLLER / MASTER ---
                    tokens.section_micro_label(ui, "2. Controller", tokens.accent_master);
                    ui.add_space(3.0);
                    if tokens
                        .tree_item(
                            ui,
                            "Master Variables & Tuning",
                            self.active_view == ActiveView::MasterVariables,
                            tokens.accent_master,
                        )
                        .clicked()
                    {
                        self.active_view = ActiveView::MasterVariables;
                    }
                    if tokens
                        .tree_item(
                            ui,
                            "Master Matrix & RGA",
                            self.active_view == ActiveView::MasterMatrix,
                            tokens.accent_master,
                        )
                        .clicked()
                    {
                        self.active_view = ActiveView::MasterMatrix;
                    }

                    ui.add_space(10.0);

                    // --- IDENTIFICATION CASES ---
                    ui.horizontal(|ui| {
                        tokens.section_micro_label(
                            ui,
                            &format!("Identification Cases ({})", self.project.cases.len()),
                            tokens.accent_cases,
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("+ New").clicked() {
                                self.create_new_case();
                            }
                        });
                    });
                    ui.add_space(3.0);

                    let mut case_to_delete: Option<usize> = None;
                    let mut case_to_clone: Option<usize> = None;
                    let mut case_to_copy: Option<usize> = None;
                    let mut case_paste = false;
                    let mut case_start_rename: Option<(usize, String)> = None;
                    let mut case_commit_rename = false;
                    let mut case_cancel_rename = false;
                    let has_case_clip = matches!(self.clipboard, Some(SidebarClipboard::Case(_)));
                    let n_cases = self.project.cases.len();

                    for (i, case) in self.project.cases.iter().enumerate() {
                        let selected = self.active_view == ActiveView::CaseWorkbench
                            && self.cases_state.selected_case == i;
                        if self.rename_target == Some(RenameTarget::Case(i)) {
                            let edit = ui.add(
                                egui::TextEdit::singleline(&mut self.rename_buf)
                                    .desired_width(f32::INFINITY),
                            );
                            if self.rename_focus_next {
                                edit.request_focus();
                                self.rename_focus_next = false;
                            }
                            if ui.input(|inp| inp.key_pressed(egui::Key::Escape)) {
                                case_cancel_rename = true;
                            } else if ui.input(|inp| inp.key_pressed(egui::Key::Enter))
                                || edit.lost_focus()
                            {
                                case_commit_rename = true;
                            }
                        } else {
                            ui.horizontal(|ui| {
                                ui.set_height(24.0);
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    ui.spacing_mut().item_spacing.x = 3.0;
                                    if n_cases > 1
                                        && ui.small_button("×").on_hover_text("Delete Case").clicked()
                                    {
                                        case_to_delete = Some(i);
                                    }
                                    if ui.small_button("C").on_hover_text("Clone Case").clicked() {
                                        case_to_clone = Some(i);
                                    }
                                    let resp = tokens.tree_item(ui, &case.name, selected, tokens.accent_cases);
                                    if resp.clicked() {
                                        self.cases_state.selected_case = i;
                                        self.active_view = ActiveView::CaseWorkbench;
                                    }
                                    resp.context_menu(|ui| {
                                        if ui.button("Rename").clicked() {
                                            case_start_rename = Some((i, case.name.clone()));
                                            ui.close_menu();
                                        }
                                        if ui.button("Copy").clicked() {
                                            case_to_copy = Some(i);
                                            ui.close_menu();
                                        }
                                        if ui.add_enabled(has_case_clip, egui::Button::new("Paste Case")).clicked() {
                                            case_paste = true;
                                            ui.close_menu();
                                        }
                                        if n_cases > 1 {
                                            ui.separator();
                                            if ui.button(RichText::new("Delete Case").color(tokens.danger)).clicked() {
                                                case_to_delete = Some(i);
                                                ui.close_menu();
                                            }
                                        }
                                    });
                                });
                            });
                        }
                    }
                    if let Some((ci, cur)) = case_start_rename {
                        self.rename_target = Some(RenameTarget::Case(ci));
                        self.rename_buf = cur;
                        self.rename_focus_next = true;
                    }
                    if case_commit_rename {
                        let new_name = self.rename_buf.trim().to_string();
                        if !new_name.is_empty() {
                            if let Some(RenameTarget::Case(ci)) = self.rename_target {
                                if let Some(c) = self.project.cases.get_mut(ci) {
                                    c.name = new_name;
                                }
                            }
                        }
                        self.rename_target = None;
                    }
                    if case_cancel_rename {
                        self.rename_target = None;
                    }
                    if let Some(ci) = case_to_copy {
                        if let Some(c) = self.project.cases.get(ci).cloned() {
                            self.project_status = format!("Copied case '{}'.", c.name);
                            self.clipboard = Some(SidebarClipboard::Case(c));
                        }
                    }
                    if case_paste {
                        if let Some(SidebarClipboard::Case(mut c)) = self.clipboard.clone() {
                            c.name = format!("{}_copy", c.name);
                            c.results.clear();
                            self.project.cases.push(c);
                            self.cases_state.selected_case = self.project.cases.len() - 1;
                            self.active_view = ActiveView::CaseWorkbench;
                        }
                    }
                    if let Some(ci) = case_to_clone {
                        let mut cloned = self.project.cases[ci].clone();
                        cloned.name = format!("{}_copy", cloned.name);
                        cloned.results.clear();
                        self.project.cases.push(cloned);
                        self.cases_state.selected_case = self.project.cases.len() - 1;
                        self.active_view = ActiveView::CaseWorkbench;
                    }
                    if let Some(di) = case_to_delete {
                        self.project.cases.remove(di);
                        self.cases_state.selected_case = di.saturating_sub(1);
                    }

                    ui.add_space(12.0);
                    ui.separator();
                    ui.add_space(6.0);

                    // --- 3. VERIFY & DEPLOY ---
                    tokens.section_micro_label(ui, "3. Verify & Deploy", tokens.accent_sim);
                    ui.add_space(3.0);
                    if tokens
                        .tree_item(
                            ui,
                            "Closed-Loop Simulator",
                            self.active_view == ActiveView::Simulator,
                            tokens.accent_sim,
                        )
                        .clicked()
                    {
                        self.active_view = ActiveView::Simulator;
                    }
                    if tokens
                        .tree_item(
                            ui,
                            "Import / Export / Deploy",
                            self.active_view == ActiveView::Deploy,
                            tokens.accent_deploy,
                        )
                        .clicked()
                    {
                        self.active_view = ActiveView::Deploy;
                    }
                });
            });

        // =====================================================================
        // 5. MAIN VIEWPORT CANVAS
        // =====================================================================
        } // end if self.show_sidebar
        egui::CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(tokens.canvas_bg)
                    .inner_margin(Margin::same(10)),
            )
            .show(ctx, |ui| match self.active_view {
                ActiveView::Datasets => {
                    ui::datasets_tab::show(ui, &mut self.project, &mut self.datasets_state, &tokens);
                }
                ActiveView::MasterVariables => {
                    ui::variables::show(ui, &mut self.project.master, &tokens);
                    self.project.sync_all();
                }
                ActiveView::MasterMatrix => {
                    ui::matrix::show(ui, &mut self.project, &mut self.matrix_state, &tokens);
                }
                ActiveView::CaseWorkbench => {
                    ui::cases_tab::show(ui, &mut self.project, &mut self.cases_state, &tokens);
                }
                ActiveView::Simulator => {
                    ui::sim_tab::show(ui, &self.project.master, &mut self.sim_state, &tokens);
                }
                ActiveView::Deploy => {
                    ui::deploy_tab::show(ui, &mut self.project.master, &mut self.deploy_state, &tokens);
                    self.project.sync_all();
                }
            });

        // --- Help -> Keyboard Shortcuts Modal ---
        if self.show_shortcuts_modal {
            let mut open = self.show_shortcuts_modal;
            egui::Window::new("Keyboard Shortcuts")
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
                .show(ctx, |ui| {
                    egui::Grid::new("shortcuts_grid").spacing([18.0, 6.0]).show(ui, |ui| {
                        for (k, desc) in [
                            ("Ctrl + N", "New blank project"),
                            ("Ctrl + O", "Open project (.amsp / .json)"),
                            ("Ctrl + S", "Save project (atomic crash-safe write)"),
                            ("Ctrl + Shift + S", "Save project as..."),
                            ("Ctrl + B", "Toggle left Project Browser sidebar"),
                            ("Right-Click", "Context menu on Datasets, Folders, Vectors & Cases"),
                        ] {
                            ui.label(RichText::new(k).monospace().strong().color(tokens.info));
                            ui.label(desc);
                            ui.end_row();
                        }
                    });
                });
            self.show_shortcuts_modal = open;
        }

        // --- Help -> About Modal ---
        if self.show_about_modal {
            let mut open = self.show_about_modal;
            egui::Window::new("About AuTHRity Model Studio")
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
                .show(ctx, |ui| {
                    ui.label(RichText::new("AuTHRity Model Studio").size(16.0).strong().color(tokens.accent_primary));
                    ui.label(RichText::new("Native Rust DMCplus-Style APC Modeling Workbench").color(tokens.text_secondary));
                    ui.add_space(6.0);
                    ui.label("• Non-destructive data layer (raw .clc / CSV / QuestDB values are sacred)");
                    ui.label("• Multi-TTSS Subspace (Hankel SVD) + Regularized FIR (Unconstrained & Clarabel QP Constrained)");
                    ui.label("• In-process Two-Stage Ranked LP/QP + Dynamic QP DMC Simulator");
                    ui.label("• Crash-safe atomic .amsp project persistence");
                });
            self.show_about_modal = open;
        }
    }
}

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1460.0, 900.0])
            .with_min_inner_size([1024.0, 640.0])
            .with_title("AuTHRity Model Studio — DMCplus Workbench"),
        ..Default::default()
    };

    eframe::run_native(
        "AuTHRity Model Studio",
        options,
        Box::new(|cc| {
            theme::install_crisp_fonts(&cc.egui_ctx);
            ThemeTokens::for_preset(ThemePreset::SolidDark).apply(&cc.egui_ctx);
            Ok(Box::new(ModelStudioApp::default()))
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::{GainConstraint, ModelFamily};
    use crate::simulator::{run_closed_loop_sim, SimConfig};
    use crate::sysid::{generate_coupled_mimo_dataset, run_identification_case};
    use crate::vector_ops::evaluate_formula;
    use std::collections::HashMap;

    #[test]
    fn test_extensible_vector_ops_formulas() {
        let mut map = HashMap::new();
        map.insert("T1:PV".to_string(), vec![100.0, 102.0, 150.0, 101.0, 100.0, 101.0, 100.0]);
        map.insert("T2:PV".to_string(), vec![90.0, 91.0, 90.0, 90.0, 91.0, 90.0, 90.0]);

        let diff = evaluate_formula("[T1:PV] - [T2:PV]", &map, 7).unwrap();
        assert!((diff[0] - 10.0).abs() < 1e-9);
        assert!((diff[1] - 11.0).abs() < 1e-9);

        // Despike should remove the 150.0 outlier at index 2!
        let clean = evaluate_formula("despike([T1:PV], 3.0)", &map, 7).unwrap();
        assert!(clean[2] < 105.0, "Spike 150.0 should be replaced by local median, got {}", clean[2]);

        // Composed nonlinear + filter formula
        let composed = evaluate_formula("ema(ln(abs([T1:PV] - [T2:PV])), 0.5)", &map, 7).unwrap();
        assert_eq!(composed.len(), 7);
        assert!(composed.iter().all(|v| v.is_finite()));
    }

    #[test]
    fn test_dmcplus_multi_ttss_subspace_fir_unconstrained_and_constrained_bank() {
        let mut project = StudioProject::default();
        // Verify every brand-new Case starts completely empty (no pre-populated variables!)
        assert!(project.cases[0].dependents.is_empty());
        assert!(project.cases[0].independents.is_empty());
        assert_eq!(project.cases[0].active_constraint_count(), 0);

        let ds = generate_coupled_mimo_dataset(project.master.sample_time);
        assert_eq!(ds.valid_time_intervals().len(), 2, "Exclude slice should split dataset into 2 clean segments");
        project.datasets.push(ds);
        project.sync_all();

        // Pick Dependents & Independents freely (no MV/CV/DV split during modeling!)
        let c0 = &mut project.cases[0];
        c0.add_dependent("Top_Comp".to_string());
        c0.add_dependent("Btm_Temp".to_string());
        c0.add_independent("Reflux".to_string());
        c0.add_independent("Steam".to_string());
        c0.add_independent("Feed_Flow".to_string());

        // Configure DMCplus multi-TTSS bank: 3 Subspace + 3 FIR horizons, both Unconstrained & Constrained
        c0.subspace_ttss_text = "3, 5, 8".to_string();
        c0.fir_ttss_text = "3, 5, 8".to_string();
        c0.fir_smoothness = 0.5;
        c0.run_subspace = true;
        c0.run_fir = true;
        c0.run_unconstrained = true;
        c0.run_constrained = true;

        // Default gain constraints are all blank (Free)
        assert_eq!(c0.parsed_constraint(0, 0), GainConstraint::Free);

        // Set exact steady-state gain constraint on Top_Comp <- Reflux = 0.20, plus sign constraint on Top_Comp <- Steam = -
        c0.set_gain_constraint(0, 0, "0.20");
        c0.set_gain_constraint(0, 1, "-");
        // And exact steady-state gain on Btm_Temp <- Steam = 0.90 (matches true energy-balance gain)
        c0.set_gain_constraint(1, 1, "0.90");
        assert_eq!(c0.parsed_constraint(0, 0), GainConstraint::FixedGain(0.20));
        assert_eq!(c0.parsed_constraint(0, 1), GainConstraint::Negative);

        let bank = run_identification_case(&project.cases[0], &project.master, &project.datasets).unwrap();
        assert_eq!(bank.len(), 2, "Should identify both Top_Comp and Btm_Temp");

        let top_bank = &bank[0];
        // 3 Subspace (Unc+Con = 6) + 3 FIR (Unc+Con = 6) = 12 candidates!
        assert_eq!(top_bank.candidates.len(), 12, "Expected 12 candidate models (3 Sub + 3 FIR × Unc/Con)");

        // Check Unconstrained & Constrained Subspace + FIR at 5m TTSS
        let sub_unc_5m = top_bank
            .candidates
            .iter()
            .find(|c| c.family == ModelFamily::Subspace && !c.constrained && (c.ttss_min - 5.0).abs() < 1e-6)
            .expect("Subspace 5m [Unc] missing");
        let sub_con_5m = top_bank
            .candidates
            .iter()
            .find(|c| c.family == ModelFamily::Subspace && c.constrained && (c.ttss_min - 5.0).abs() < 1e-6)
            .expect("Subspace 5m [Con] missing");
        let fir_unc_5m = top_bank
            .candidates
            .iter()
            .find(|c| c.family == ModelFamily::Fir && !c.constrained && (c.ttss_min - 5.0).abs() < 1e-6)
            .expect("FIR 5m [Unc] missing");
        let fir_con_5m = top_bank
            .candidates
            .iter()
            .find(|c| c.family == ModelFamily::Fir && c.constrained && (c.ttss_min - 5.0).abs() < 1e-6)
            .expect("FIR 5m [Con] missing");

        assert!(sub_unc_5m.r2 > 0.90, "Subspace 5m [Unc] R² should be >0.90, got {:.4}", sub_unc_5m.r2);
        assert!(sub_con_5m.r2 > 0.90, "Subspace 5m [Con] R² should be >0.90, got {:.4}", sub_con_5m.r2);
        assert!(fir_unc_5m.r2 > 0.90, "FIR 5m [Unc] R² should be >0.90, got {:.4}", fir_unc_5m.r2);
        assert!(fir_con_5m.r2 > 0.90, "FIR 5m [Con] R² should be >0.90, got {:.4}", fir_con_5m.r2);

        // Verify steady-state gains on Subspace 5m [Unc] match true coupled physics:
        // Top_Comp <- Reflux (+0.18), Steam (-0.25), Feed (-0.08)
        let sub_reflux = sub_unc_5m.curves.iter().find(|c| c.input_name == "Reflux").unwrap();
        let sub_steam = sub_unc_5m.curves.iter().find(|c| c.input_name == "Steam").unwrap();
        let sub_feed = sub_unc_5m.curves.iter().find(|c| c.input_name == "Feed_Flow").unwrap();
        assert!((sub_reflux.steady_state_gain - 0.18).abs() < 0.06, "Subspace Top<-Reflux gain ~+0.18, got {}", sub_reflux.steady_state_gain);
        assert!((sub_steam.steady_state_gain - (-0.25)).abs() < 0.06, "Subspace Top<-Steam gain ~-0.25, got {}", sub_steam.steady_state_gain);
        assert!((sub_feed.steady_state_gain - (-0.08)).abs() < 0.05, "Subspace Top<-Feed gain ~-0.08, got {}", sub_feed.steady_state_gain);

        // Verify EXACT steady-state gain equality constraint (K = 0.20) & negative sign constraint in BOTH Subspace & FIR!
        for cand in [sub_con_5m, fir_con_5m] {
            let c_ref = cand.curves.iter().find(|c| c.input_name == "Reflux").unwrap();
            assert!(
                (c_ref.steady_state_gain - 0.20).abs() < 1e-4,
                "{} FixedGain(0.20) must be exact, got {:.6}",
                cand.label,
                c_ref.steady_state_gain
            );
            let c_stm = cand.curves.iter().find(|c| c.input_name == "Steam").unwrap();
            assert!(
                c_stm.step_curve.iter().all(|&v| v <= 1e-5),
                "{} negative constraint violated on Steam",
                cand.label
            );
        }

        // Promote winning 5m Subspace model for all Dependents to Master Model (auto-detects Feed_Flow as existing DV!)
        for b in &bank {
            let sub = b
                .candidates
                .iter()
                .find(|c| c.family == ModelFamily::Subspace && c.constrained && (c.ttss_min - 5.0).abs() < 1e-6)
                .unwrap();
            for curve in &sub.curves {
                project.promote_curve_to_master_by_name("Case_1_Main", &sub.label, sub.r2, &b.cv_name, curve, None);
            }
        }
        assert!(project.mv_provenance[0][0].contains("Subspace"));
        assert!(project.dv_provenance[0][0].contains("Subspace"));

        let sim = run_closed_loop_sim(&project.master, &SimConfig { num_scans: 50, ..Default::default() });
        assert_eq!(sim.solver_failures, 0);
        assert_eq!(sim.bang_bang_flips, 0);

        // Verify Pure-RCAS YAML & UnifiedModel JSON export
        let json_str = project.master.to_json_pretty().unwrap();
        let parsed: authrity_apc_engine::config::UnifiedModel = serde_json::from_str(&json_str).unwrap();
        assert_eq!(parsed.variables.cvs.len(), 2);
        assert!(!project.master.to_opcua_yaml().contains("ModeTarget"));
    }

    #[test]
    fn test_load_real_dc4_clc_and_run_subspace_fir_bank() {
        let clc_path = std::path::Path::new("../resources/DC4 2011 Response Test.clc");
        if !clc_path.exists() {
            return;
        }
        let mut ds = crate::sysid::load_dataset_from_file(clc_path).expect("Should parse DC4 .clc");
        assert_eq!(ds.vectors.len(), 21, "DC4 .clc has 21 tags across 3 blocks (10+10+1)");
        assert_eq!(ds.row_count(), 21526, "Trailing -9999,B sentinel row should be dropped");
        assert!((ds.median_dt() - 20.0).abs() < 0.1, "DC4 header sample interval should be 20.0s");
        assert!(ds.start_epoch_sec.is_some(), "Start date/time should be parsed from header line 5");
        assert_eq!(ds.format_time(0.0, true), "03-15 12:15:15");

        // Verify non-destructive interpolation ledger:
        //   1. Sacred raw_values are never overwritten
        //   2. Removing an overlapping interpolation immediately restores exact raw values
        //   3. Calculated vectors automatically create & populate the "Calculated" folder
        let orig_raw = ds.vectors[0].raw_values[100];
        ds.vectors[0].raw_values[100] = 999.0; // simulate a raw spike in the test vector
        ds.recompute_effective_vectors();
        assert!((ds.vectors[0].values[100] - 999.0).abs() < 1e-9);

        let replaced = ds.add_interpolation(
            vec![ds.vectors[0].name.clone()],
            1995.0,
            2005.0,
            "Test spike".to_string(),
        );
        assert_eq!(replaced, 1);
        assert_eq!(ds.interpolations.len(), 1);
        assert!((ds.vectors[0].raw_values[100] - 999.0).abs() < 1e-9, "raw_values must NEVER be mutated!");
        assert!((ds.vectors[0].values[100] - orig_raw).abs() < 0.05, "Effective values should bridge the spike");

        // Mark over the interpolated area and remove -> exact raw value restored!
        let removed = ds.remove_interpolations_overlapping(1990.0, 2010.0);
        assert_eq!(removed, 1);
        assert_eq!(ds.interpolations.len(), 0);
        assert!((ds.vectors[0].values[100] - 999.0).abs() < 1e-9, "Removing interpolation must restore sacred raw value");

        // Restore original test value cleanly
        ds.vectors[0].raw_values[100] = orig_raw;
        ds.recompute_effective_vectors();

        // Creating a Calculated vector must auto-create & populate the "Calculated" folder
        ds.add_formula_vector("Delta_T_Top_Reb", "degF", "[TC_REBOIL_PV] - [TI_TOPTR_PV]").unwrap();
        let calc_folder = ds
            .vector_lists
            .iter()
            .find(|l| l.is_calculated_folder)
            .expect("Calculated folder should be auto-created");
        assert!(calc_folder.vector_names.contains(&"Delta_T_Top_Reb".to_string()));

        // Verify unpacking & editing an existing Calculated vector (formula + units + rename!)
        let (unpacked_expr, unpacked_pairs) =
            crate::vector_ops::unpack_formula_to_bindings("[TC_REBOIL_PV] - [TI_TOPTR_PV]");
        assert_eq!(unpacked_expr, "a - b");
        assert_eq!(
            unpacked_pairs,
            vec![
                ("a".to_string(), "TC_REBOIL_PV".to_string()),
                ("b".to_string(), "TI_TOPTR_PV".to_string()),
            ]
        );
        ds.update_formula_vector(
            "Delta_T_Top_Reb",
            "Delta_T_Edited",
            "F",
            "([TC_REBOIL_PV] - [TI_TOPTR_PV]) * 0.5",
        )
        .expect("Editing calculated vector should succeed");
        assert!(ds.find_vector("Delta_T_Top_Reb").is_none());
        let edited_v = ds.find_vector("Delta_T_Edited").expect("Renamed calc vector missing");
        assert_eq!(edited_v.units, "F");
        assert!(ds
            .vector_lists
            .iter()
            .find(|l| l.is_calculated_folder)
            .unwrap()
            .vector_names
            .contains(&"Delta_T_Edited".to_string()));
        // Rename back for the roundtrip assertion below
        ds.update_formula_vector(
            "Delta_T_Edited",
            "Delta_T_Top_Reb",
            "degF",
            "[TC_REBOIL_PV] - [TI_TOPTR_PV]",
        )
        .unwrap();

        // Verify metadata & clean values (no -9999 sentinels!)
        let rvp = ds.find_vector("AI_RVP_PV").expect("AI_RVP_PV missing");
        assert_eq!(rvp.units, "psi");
        assert!(rvp.description.contains("RVP"));
        assert!(rvp.values.iter().all(|&v| v > 0.0 && v < 50.0), "No -9999 bad values should remain");

        let top_tr = ds.find_vector("TI_TOPTR_PV").expect("TI_TOPTR_PV missing");
        assert_eq!(top_tr.units, "degF");
        assert!(top_tr.values.iter().all(|&v| v > 50.0 && v < 400.0));

        // Run a real Multi-TTSS Subspace + FIR bank on DC4 Debutanizer directly from Case variables
        // (WITHOUT pre-populating Master Model — Master is auto-populated only when promoting!)
        let mut project = StudioProject::default();
        project.master.sample_time = 60.0;
        project.master.prediction_horizon = 90;
        project.master.cvs.clear();
        project.master.mvs.clear();
        project.master.dvs.clear();

        project.datasets.push(ds);
        project.sync_all();

        let case = &mut project.cases[0];
        assert!(case.dependents.is_empty());
        assert!(case.independents.is_empty());
        case.add_dependent("AI_RVP_PV".to_string());
        case.add_dependent("TI_TOPTR_PV".to_string());
        case.add_independent("FC_REFLUX_SP".to_string());
        case.add_independent("TC_REBOIL_SP".to_string());
        case.add_independent("PC_TOP_SP".to_string());
        case.add_independent("FI_FEED_PV".to_string());
        case.subspace_ttss_text = "45, 90, 120".to_string();
        case.fir_ttss_text = "45, 90, 120".to_string();
        case.run_unconstrained = true;
        case.run_constrained = false;

        let bank = run_identification_case(case, &project.master, &project.datasets)
            .expect("Real DC4 Subspace + FIR identification should succeed");
        assert_eq!(bank.len(), 2);
        for b in &bank {
            assert_eq!(b.candidates.len(), 6, "3 Subspace + 3 FIR horizons");
            let best = &b.candidates[b.selected_candidate];
            assert!(best.r2 > 0.70, "Real DC4 {} R² should be strong (>0.70), got {:.4}", b.cv_name, best.r2);
        }

        // Promoting from Case automatically creates CVs / MVs / DVs in Master Model (role chosen on promote!)
        for b in &bank {
            let best = &b.candidates[b.selected_candidate];
            for curve in &best.curves {
                let is_dv = curve.input_name == "FI_FEED_PV";
                project.promote_curve_to_master_by_name("DC4_Case", &best.label, best.r2, &b.cv_name, curve, Some(is_dv));
            }
        }
        assert_eq!(project.master.cvs.len(), 2);
        assert_eq!(project.master.mvs.len(), 3);
        assert_eq!(project.master.dvs.len(), 1);

        // Verify full crash-safe atomic Save & Reload round-trip on the 21,526-row DC4 project!
        project.datasets[0].add_vector_list(
            "Independent".to_string(),
            vec!["FC_REFLUX_SP".into(), "TC_REBOIL_SP".into(), "PC_TOP_SP".into()],
        );
        project.datasets[0].add_interpolation(
            vec!["AI_RVP_PV".into()],
            2000.0,
            2060.0,
            "Roundtrip test interp".into(),
        );
        project.cases[0].set_gain_constraint(0, 0, "-0.05");
        let save_path = std::env::temp_dir().join("authrity_dc4_roundtrip_test.amsp");
        project.save_to_file(&save_path).expect("Atomic project save should succeed");
        let reloaded = StudioProject::load_from_file(&save_path).expect("Project reload should succeed");
        let _ = std::fs::remove_file(&save_path);

        assert_eq!(reloaded.datasets.len(), 1);
        assert_eq!(reloaded.datasets[0].row_count(), 21526);
        assert_eq!(reloaded.datasets[0].vectors.len(), 22); // 21 raw + 1 calculated
        assert_eq!(reloaded.datasets[0].interpolations.len(), 1);
        assert_eq!(reloaded.datasets[0].vector_lists.len(), 2); // Calculated + Independent
        assert_eq!(reloaded.cases[0].dependents.len(), 2);
        assert_eq!(reloaded.cases[0].independents.len(), 4);
        assert_eq!(reloaded.cases[0].parsed_constraint(0, 0), GainConstraint::FixedGain(-0.05));
        assert_eq!(reloaded.master.cvs.len(), 2);
        assert_eq!(reloaded.master.mvs.len(), 3);
        // Verify effective values were deterministically reconstructed on load
        assert_eq!(reloaded.datasets[0].find_vector("Delta_T_Top_Reb").unwrap().values.len(), 21526);
    }
}
