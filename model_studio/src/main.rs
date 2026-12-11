// src/main.rs
//
// AuTHRity Model Studio — DMCplus-Style Native Rust/egui Engineering Workbench
// Styled with a SolidCraft-inspired token-driven CAD workstation shell:
//   • Top Application Bar (Brand Mark, Workspace Tabs with Bottom Accent Bars, Theme Switcher)
//   • Contextual Command Ribbon (Project I/O, Quick Actions, Active Workspace Context)
//   • Left Project Browser (Opaque Sidebar, Micro-Headers, Left Accent-Rail Tree Rows)
//   • Main Viewport Canvas (Layered Opaque Surface Cards & Theme-Aware 60 FPS Plots)
//   • Bottom Status Bar (Live Telemetry, Model Dimensions, Active Theme)

mod icons;
mod model;
mod project;
mod simulator;
mod sysid;
mod theme;
mod ui;
mod vector_ops;

use eframe::egui::{self, CornerRadius, Frame, Margin, RichText, Stroke};
use icons::Icon;
use model::{StudioCv, StudioDv, StudioMv};
use project::{AppPreferences, IdCase, StudioDataset, StudioProject, VectorList, VectorRole};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use theme::{ThemePreset, ThemeTokens};
use ui::{
    cases_tab::{CaseSubTab, CasesTabState},
    datasets_tab::DatasetsTabState,
    deploy_tab::DeployTabState,
    matrix::MatrixTabState,
    sim_tab::SimTabState,
};

#[derive(PartialEq, Eq, Clone, Copy)]
enum SidebarSection {
    Datasets,
    Controller,
}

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
    CaseFolder(usize),
}

struct ModelStudioApp {
    project: StudioProject,
    current_project_path: Option<PathBuf>,
    prefs: AppPreferences,
    active_view: ActiveView,
    sidebar_section: SidebarSection,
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
    collapsed_case_folders: HashSet<String>,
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
            project: StudioProject::new_blank(),
            current_project_path: None,
            prefs,
            active_view: ActiveView::Datasets,
            sidebar_section: SidebarSection::Datasets,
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
            collapsed_case_folders: HashSet::new(),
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
        self.collapsed_case_folders.clear();
        self.active_view = ActiveView::Datasets;
        self.sidebar_section = SidebarSection::Datasets;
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
        self.create_new_case_in_folder(String::new());
    }

    fn create_new_case_in_folder(&mut self, folder: String) {
        let idx = self.project.cases.len() + 1;
        let mut new_case = IdCase::new(
            format!("Case_{}", idx),
            &self.project.master,
            self.project.datasets.len(),
        );
        new_case.folder = folder;
        self.project.cases.push(new_case);
        self.cases_state.selected_case = self.project.cases.len() - 1;
        self.cases_state.sub_tab = CaseSubTab::Variables;
        self.active_view = ActiveView::CaseWorkbench;
        self.sidebar_section = SidebarSection::Controller;
        self.project_status = format!("Created empty case Case_{}", idx);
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
        self.cases_state.poll_job(&mut self.project, ctx);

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
                            self.sidebar_section = SidebarSection::Datasets;
                            if self.datasets_state.trigger_import_file(&mut self.project) {
                                self.expanded_all_vectors
                                    .insert(self.datasets_state.selected_dataset);
                            }
                            self.project_status = self.datasets_state.status.clone();
                            ui.close_menu();
                        }
                        if ui.button("Import from QuestDB Historian...").clicked() {
                            self.active_view = ActiveView::Datasets;
                            self.sidebar_section = SidebarSection::Datasets;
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
                            self.sidebar_section = SidebarSection::Datasets;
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
                            self.sidebar_section = SidebarSection::Datasets;
                            self.datasets_state.show_questdb = true;
                            ui.close_menu();
                        }
                        ui.separator();
                        if ui.button("Closed-Loop DMC Simulator").clicked() {
                            self.active_view = ActiveView::Simulator;
                            self.sidebar_section = SidebarSection::Controller;
                            ui.close_menu();
                        }
                        if ui.button("Import / Export / Deploy").clicked() {
                            self.active_view = ActiveView::Deploy;
                            self.sidebar_section = SidebarSection::Controller;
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
                        if tokens
                            .icon_small_button(ui, Icon::Save, tokens.text_primary)
                            .on_hover_text("Save Project (Ctrl+S)")
                            .clicked()
                        {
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
                                    .icon_accent_button(ui, Icon::Formula, "Calculated Vector...", tokens.teal)
                                    .clicked()
                                {
                                    self.datasets_state.open_create_calc_modal();
                                }
                            } else {
                                ui.label(
                                    RichText::new("Use File -> Import or '+ Add' in Project Browser to load plant data.")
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
                        }
                        ActiveView::MasterMatrix => {
                            tokens.toggle_button(
                                ui,
                                &mut self.matrix_state.show_diagnostics,
                                "RGA & Conditioning",
                                tokens.warn,
                            );
                            let locked_cnt: usize = self
                                .project
                                .master
                                .mv_cell_meta
                                .iter()
                                .flatten()
                                .chain(self.project.master.dv_cell_meta.iter().flatten())
                                .filter(|m| m.locked)
                                .count();
                            if locked_cnt > 0
                                && ui
                                    .button(format!("Unlock All ({})", locked_cnt))
                                    .on_hover_text("Unlock all protected Master Model cells")
                                    .clicked()
                            {
                                for m in self.project.master.mv_cell_meta.iter_mut().flatten() {
                                    m.locked = false;
                                }
                                for m in self.project.master.dv_cell_meta.iter_mut().flatten() {
                                    m.locked = false;
                                }
                            }
                            if tokens
                                .icon_small_button(ui, Icon::Deploy, tokens.accent_deploy)
                                .on_hover_text("Open Deployment & JSON Export")
                                .clicked()
                            {
                                self.active_view = ActiveView::Deploy;
                            }
                        }
                        ActiveView::CaseWorkbench => {
                            // DMC3-inspired Case Sub-Views: Variables | Parameter Trials | Constraints | Models | Predict
                            let active_con = self
                                .project
                                .cases
                                .get(self.cases_state.selected_case)
                                .map(|c| c.active_constraint_count())
                                .unwrap_or(0);
                            for &tab in CaseSubTab::ALL {
                                let icon = match tab {
                                    CaseSubTab::Variables => Icon::VariablesTable,
                                    CaseSubTab::Trials => Icon::Sliders,
                                    CaseSubTab::Constraints => Icon::ConstraintLock,
                                    CaseSubTab::Models => Icon::StepModels,
                                    CaseSubTab::Predict => Icon::PredictFit,
                                };
                                let lbl = if tab == CaseSubTab::Constraints && active_con > 0 {
                                    format!("Constraints ({})", active_con)
                                } else {
                                    tab.label().to_string()
                                };
                                let mut is_on = self.cases_state.sub_tab == tab;
                                if tokens
                                    .icon_toggle_button(ui, &mut is_on, icon, &lbl, tokens.accent_cases)
                                    .clicked()
                                {
                                    self.cases_state.sub_tab = tab;
                                }
                            }

                            ui.separator();

                            if self.cases_state.is_running() {
                                ui.horizontal(|ui| {
                                    ui.spinner();
                                    ui.label(
                                        RichText::new("Identifying...")
                                            .small()
                                            .strong()
                                            .color(tokens.warn),
                                    );
                                });
                            } else if tokens.icon_accent_button(ui, Icon::Play, "Identify Case", tokens.ok).clicked() {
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
                                    .icon_accent_button(ui, Icon::Promote, "Promote All -> Master", tokens.accent_cases)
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
                            if tokens
                                .icon_small_button(ui, Icon::Plus, tokens.accent_cases)
                                .on_hover_text("Create a new empty Identification Case")
                                .clicked()
                            {
                                self.create_new_case();
                            }
                        }
                        ActiveView::Simulator => {
                            if tokens
                                .icon_accent_button(ui, Icon::Play, "Run Simulation", tokens.accent_sim)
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
                                .icon_accent_button(ui, Icon::Save, "Save Model JSON...", tokens.accent_deploy)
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

                    ui.add_space(8.0);
                    // Crisp 2-tab Sidebar Switcher: Datasets | Controller (gives 100% height to active workflow!)
                    ui.columns(2, |cols| {
                        let is_ds = self.sidebar_section == SidebarSection::Datasets;
                        if tokens
                            .icon_tab_button(&mut cols[0], is_ds, Icon::Database, "Datasets", tokens.accent_datasets)
                            .clicked()
                        {
                            self.sidebar_section = SidebarSection::Datasets;
                            self.active_view = ActiveView::Datasets;
                        }
                        let is_ctrl = self.sidebar_section == SidebarSection::Controller;
                        if tokens
                            .icon_tab_button(&mut cols[1], is_ctrl, Icon::MatrixGrid, "Controller", tokens.accent_master)
                            .clicked()
                        {
                            self.sidebar_section = SidebarSection::Controller;
                            if self.active_view == ActiveView::Datasets {
                                self.active_view = ActiveView::MasterMatrix;
                            }
                        }
                    });
                    ui.add_space(6.0);
                    ui.separator();
                    ui.add_space(6.0);

                    if self.sidebar_section == SidebarSection::Datasets {
                    // --- 1. DATASETS, FOLDERS & VECTORS (Name, Description, Units) ---
                    ui.horizontal(|ui| {
                        tokens.section_micro_label(
                            ui,
                            &format!("Datasets ({})", self.project.datasets.len()),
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
                        let resp = tokens.icon_tree_item(
                            ui,
                            Icon::Database,
                            "Load / Acquire Plant Data...",
                            0.0,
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
                                let resp = tokens.icon_tree_item(ui, Icon::Database, &label, 0.0, ds_selected, tokens.accent_datasets);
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
                                let all_lbl = format!("{} All Vectors ({})", all_arrow, ds.vectors.len());
                                if tokens.icon_tree_item(ui, Icon::Wave, &all_lbl, 12.0, false, tokens.accent_datasets).clicked() {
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
                                        let ficon = if list.is_calculated_folder {
                                            Icon::Formula
                                        } else if f_exp {
                                            Icon::FolderOpen
                                        } else {
                                            Icon::FolderClosed
                                        };
                                        let flbl = format!("{} {} ({})", farrow, list.name, list.vector_names.len());
                                        let resp = tokens.icon_tree_item(ui, ficon, &flbl, 12.0, list_sel, list_accent);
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
                                        Some(RenameTarget::CaseFolder(fi)) => {
                                            if let Some(old_name) = self.project.case_folders.get(fi).cloned() {
                                                self.project.case_folders[fi] = new_name.clone();
                                                for c in &mut self.project.cases {
                                                    if c.folder == old_name {
                                                        c.folder = new_name.clone();
                                                    }
                                                }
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
                    } else {
                    // =============================================================
                    // CONTROLLER SIDEBAR (Real APC Lifecycle Order):
                    //   1. Master Model (Step-Response Matrix & RGA)
                    //   2. Identification Cases (with Case Folders!)
                    //   3. Configuration (Limits, Ranks, ECE, LP Economics)
                    //   4. Simulation & Deployment
                    // =============================================================
                    tokens.section_micro_label(ui, &self.project.master.name.clone(), tokens.accent_master);
                    ui.add_space(3.0);
                    if tokens
                        .icon_tree_item(
                            ui,
                            Icon::MatrixGrid,
                            "Master Model",
                            0.0,
                            self.active_view == ActiveView::MasterMatrix,
                            tokens.accent_master,
                        )
                        .clicked()
                    {
                        self.active_view = ActiveView::MasterMatrix;
                    }

                    ui.add_space(10.0);

                    // --- IDENTIFICATION CASES & CASE FOLDERS ---
                    let mut create_case_folder = false;
                    let mut new_case_in_folder: Option<String> = None;
                    ui.horizontal(|ui| {
                        tokens.section_micro_label(
                            ui,
                            &format!("Cases ({})", self.project.cases.len()),
                            tokens.accent_cases,
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("+ New").on_hover_text("Create a new empty Identification Case").clicked() {
                                new_case_in_folder = Some(String::new());
                            }
                            if ui.small_button("+ Folder").on_hover_text("Create a Case Folder (e.g. Product Qualities, Mass Balance)").clicked() {
                                create_case_folder = true;
                            }
                        });
                    });
                    ui.add_space(3.0);

                    if create_case_folder {
                        let idx = self.project.case_folders.len() + 1;
                        let fname = format!("Case_Folder_{}", idx);
                        self.project.case_folders.push(fname.clone());
                        let fi = self.project.case_folders.len() - 1;
                        self.rename_target = Some(RenameTarget::CaseFolder(fi));
                        self.rename_buf = fname;
                        self.rename_focus_next = true;
                    }

                    let mut case_to_delete: Option<usize> = None;
                    let mut case_to_clone: Option<usize> = None;
                    let mut case_to_copy: Option<usize> = None;
                    let mut case_paste_folder: Option<String> = None;
                    let mut case_move_to_folder: Option<(usize, String)> = None;
                    let mut case_start_rename: Option<(RenameTarget, String)> = None;
                    let mut case_commit_rename = false;
                    let mut case_cancel_rename = false;
                    let mut folder_to_delete: Option<usize> = None;
                    let has_case_clip = matches!(self.clipboard, Some(SidebarClipboard::Case(_)));
                    let n_cases = self.project.cases.len();
                    let all_folders = self.project.case_folders.clone();

                    // Helper closure pattern via index rendering:
                    // 1) Named Case Folders + their member Cases
                    for (fi, fname) in all_folders.iter().enumerate() {
                        let is_collapsed = self.collapsed_case_folders.contains(fname);
                        let member_indices: Vec<usize> = self
                            .project
                            .cases
                            .iter()
                            .enumerate()
                            .filter(|(_, c)| &c.folder == fname)
                            .map(|(idx, _)| idx)
                            .collect();

                        if self.rename_target == Some(RenameTarget::CaseFolder(fi)) {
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
                            let arrow = if is_collapsed { "▸" } else { "▾" };
                            let ficon = if is_collapsed { Icon::FolderClosed } else { Icon::FolderOpen };
                            let flbl = format!("{} {} ({})", arrow, fname, member_indices.len());
                            let resp = tokens.icon_tree_item(ui, ficon, &flbl, 0.0, false, tokens.accent_cases);
                            if resp.clicked() {
                                if is_collapsed {
                                    self.collapsed_case_folders.remove(fname);
                                } else {
                                    self.collapsed_case_folders.insert(fname.clone());
                                }
                            }
                            resp.context_menu(|ui| {
                                if ui.button("New Case in Folder").clicked() {
                                    new_case_in_folder = Some(fname.clone());
                                    ui.close_menu();
                                }
                                if ui.add_enabled(has_case_clip, egui::Button::new("Paste Case Here")).clicked() {
                                    case_paste_folder = Some(fname.clone());
                                    ui.close_menu();
                                }
                                ui.separator();
                                if ui.button("Rename Folder").clicked() {
                                    case_start_rename = Some((RenameTarget::CaseFolder(fi), fname.clone()));
                                    ui.close_menu();
                                }
                                if ui.button(RichText::new("Delete Folder").color(tokens.danger)).clicked() {
                                    folder_to_delete = Some(fi);
                                    ui.close_menu();
                                }
                            });
                        }

                        if !is_collapsed {
                            for i in member_indices {
                                let case = &self.project.cases[i];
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
                                            if tokens
                                                .icon_small_button(ui, Icon::Clone, tokens.text_secondary)
                                                .on_hover_text("Clone Case")
                                                .clicked()
                                            {
                                                case_to_clone = Some(i);
                                            }
                                            let resp = tokens.icon_tree_item(ui, Icon::CaseCurve, &case.name, 14.0, selected, tokens.accent_cases);
                                            if resp.clicked() {
                                                self.cases_state.selected_case = i;
                                                self.active_view = ActiveView::CaseWorkbench;
                                            }
                                            resp.context_menu(|ui| {
                                                if ui.button("Rename").clicked() {
                                                    case_start_rename = Some((RenameTarget::Case(i), case.name.clone()));
                                                    ui.close_menu();
                                                }
                                                if ui.button("Copy").clicked() {
                                                    case_to_copy = Some(i);
                                                    ui.close_menu();
                                                }
                                                if ui.add_enabled(has_case_clip, egui::Button::new("Paste Case")).clicked() {
                                                    case_paste_folder = Some(case.folder.clone());
                                                    ui.close_menu();
                                                }
                                                ui.menu_button("Move to Folder", |ui| {
                                                    if ui.button("(Root)").clicked() {
                                                        case_move_to_folder = Some((i, String::new()));
                                                        ui.close_menu();
                                                    }
                                                    for target_f in &all_folders {
                                                        if ui.button(target_f).clicked() {
                                                            case_move_to_folder = Some((i, target_f.clone()));
                                                            ui.close_menu();
                                                        }
                                                    }
                                                });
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
                        }
                    }

                    // 2) Ungrouped (root) Cases
                    for (i, case) in self.project.cases.iter().enumerate() {
                        if !case.folder.is_empty() && all_folders.contains(&case.folder) {
                            continue;
                        }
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
                                    if tokens
                                        .icon_small_button(ui, Icon::Clone, tokens.text_secondary)
                                        .on_hover_text("Clone Case")
                                        .clicked()
                                    {
                                        case_to_clone = Some(i);
                                    }
                                    let resp = tokens.icon_tree_item(ui, Icon::CaseCurve, &case.name, 0.0, selected, tokens.accent_cases);
                                    if resp.clicked() {
                                        self.cases_state.selected_case = i;
                                        self.active_view = ActiveView::CaseWorkbench;
                                    }
                                    resp.context_menu(|ui| {
                                        if ui.button("Rename").clicked() {
                                            case_start_rename = Some((RenameTarget::Case(i), case.name.clone()));
                                            ui.close_menu();
                                        }
                                        if ui.button("Copy").clicked() {
                                            case_to_copy = Some(i);
                                            ui.close_menu();
                                        }
                                        if ui.add_enabled(has_case_clip, egui::Button::new("Paste Case")).clicked() {
                                            case_paste_folder = Some(String::new());
                                            ui.close_menu();
                                        }
                                        if !all_folders.is_empty() {
                                            ui.menu_button("Move to Folder", |ui| {
                                                for target_f in &all_folders {
                                                    if ui.button(target_f).clicked() {
                                                        case_move_to_folder = Some((i, target_f.clone()));
                                                        ui.close_menu();
                                                    }
                                                }
                                            });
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

                    // Deferred Case / Folder actions
                    if let Some(folder) = new_case_in_folder {
                        self.collapsed_case_folders.remove(&folder);
                        self.create_new_case_in_folder(folder);
                    }
                    if let Some((target, cur)) = case_start_rename {
                        self.rename_target = Some(target);
                        self.rename_buf = cur;
                        self.rename_focus_next = true;
                    }
                    if case_commit_rename {
                        let new_name = self.rename_buf.trim().to_string();
                        if !new_name.is_empty() {
                            match self.rename_target {
                                Some(RenameTarget::Case(ci)) => {
                                    if let Some(c) = self.project.cases.get_mut(ci) {
                                        c.name = new_name;
                                    }
                                }
                                Some(RenameTarget::CaseFolder(fi)) => {
                                    if let Some(old_name) = self.project.case_folders.get(fi).cloned() {
                                        self.project.case_folders[fi] = new_name.clone();
                                        for c in &mut self.project.cases {
                                            if c.folder == old_name {
                                                c.folder = new_name.clone();
                                            }
                                        }
                                    }
                                }
                                _ => {}
                            }
                        }
                        self.rename_target = None;
                    }
                    if case_cancel_rename {
                        self.rename_target = None;
                    }
                    if let Some(fi) = folder_to_delete {
                        if fi < self.project.case_folders.len() {
                            let removed = self.project.case_folders.remove(fi);
                            for c in &mut self.project.cases {
                                if c.folder == removed {
                                    c.folder.clear();
                                }
                            }
                            self.project_status = format!("Deleted folder '{}' (cases moved to root).", removed);
                        }
                    }
                    if let Some((ci, folder)) = case_move_to_folder {
                        if let Some(c) = self.project.cases.get_mut(ci) {
                            c.folder = folder;
                        }
                    }
                    if let Some(ci) = case_to_copy {
                        if let Some(c) = self.project.cases.get(ci).cloned() {
                            self.project_status = format!("Copied case '{}'.", c.name);
                            self.clipboard = Some(SidebarClipboard::Case(c));
                        }
                    }
                    if let Some(folder) = case_paste_folder {
                        if let Some(SidebarClipboard::Case(mut c)) = self.clipboard.clone() {
                            c.name = format!("{}_copy", c.name);
                            c.folder = folder;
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

                    // --- CONFIGURATION, SIMULATION & DEPLOYMENT (After Identification!) ---
                    tokens.section_micro_label(ui, "Configure & Verify", tokens.accent_sim);
                    ui.add_space(3.0);
                    if tokens
                        .icon_tree_item(
                            ui,
                            Icon::Sliders,
                            "Configuration",
                            0.0,
                            self.active_view == ActiveView::MasterVariables,
                            tokens.accent_master,
                        )
                        .clicked()
                    {
                        self.active_view = ActiveView::MasterVariables;
                    }
                    if tokens
                        .icon_tree_item(
                            ui,
                            Icon::SimLoop,
                            "Simulation",
                            0.0,
                            self.active_view == ActiveView::Simulator,
                            tokens.accent_sim,
                        )
                        .clicked()
                    {
                        self.active_view = ActiveView::Simulator;
                    }
                    if tokens
                        .icon_tree_item(
                            ui,
                            Icon::Deploy,
                            "Deployment",
                            0.0,
                            self.active_view == ActiveView::Deploy,
                            tokens.accent_deploy,
                        )
                        .clicked()
                    {
                        self.active_view = ActiveView::Deploy;
                    }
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
        c0.subspace_trials = [3.0, 5.0, 8.0]
            .iter()
            .map(|&ttss| crate::project::SubspaceTrial {
                enabled: true,
                ttss_min: ttss,
                coeffs: ((ttss * 60.0 / project.master.sample_time).round() as usize).max(12),
                oversample: 1,
                max_order: 20,
            })
            .collect();
        c0.fir_trials = [3.0, 5.0, 8.0]
            .iter()
            .map(|&ttss| crate::project::FirTrial {
                enabled: true,
                ttss_min: ttss,
                coeffs: ((ttss * 60.0 / project.master.sample_time).round() as usize).max(12),
                smoothing: 0.5,
            })
            .collect();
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
                project.promote_curve_to_master_by_name(
                    "Case_1_Main",
                    &sub.label,
                    sub.r2,
                    &b.cv_name,
                    curve,
                    sub.dt_sec,
                    None,
                );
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
        case.subspace_trials = [45.0, 90.0, 120.0]
            .iter()
            .map(|&ttss| crate::project::SubspaceTrial {
                enabled: true,
                ttss_min: ttss,
                coeffs: 90,
                oversample: 2,
                max_order: 30,
            })
            .collect();
        case.fir_trials = [45.0, 90.0, 120.0]
            .iter()
            .map(|&ttss| crate::project::FirTrial {
                enabled: true,
                ttss_min: ttss,
                coeffs: 90,
                smoothing: 5.0,
            })
            .collect();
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
                project.promote_curve_to_master_by_name(
                    "DC4_Case",
                    &best.label,
                    best.r2,
                    &b.cv_name,
                    curve,
                    best.dt_sec,
                    Some(is_dv),
                );
            }
        }
        assert_eq!(project.master.cvs.len(), 2);
        assert_eq!(project.master.mvs.len(), 3);
        assert_eq!(project.master.dvs.len(), 1);

        // Verify editable Master TTSS & Sample Time resampling (e.g., extend 90m -> 180m @ Ts=60s)
        let prev_gain = *project.master.step_coefficients[0][0].last().unwrap();
        project.master.set_timing(60.0, 180.0);
        assert_eq!(project.master.prediction_horizon, 180);
        assert_eq!(project.master.step_coefficients[0][0].len(), 180);
        let new_gain = *project.master.step_coefficients[0][0].last().unwrap();
        assert!(
            (new_gain - prev_gain).abs() < 1e-6,
            "Extending Master TTSS must preserve steady-state gain ({} vs {})",
            prev_gain,
            new_gain
        );

        // Benchmark DP_DEBUT_PV with the exact DMC3 "90 to 360" template (even when Master Ts = 10s!)
        project.master.sample_time = 10.0;
        let mut dp_case = crate::project::IdCase::new(
            "DP_Benchmark".to_string(),
            &project.master,
            project.datasets.len(),
        );
        dp_case.add_dependent("DP_DEBUT_PV".to_string());
        dp_case.add_independent("TC_REBOIL_SP".to_string());
        dp_case.add_independent("FC_REFLUX_SP".to_string());
        dp_case.add_independent("PC_TOP_SP".to_string());
        dp_case.add_independent("FI_FEED_PV".to_string());
        dp_case.apply_trial_template("90 to 360");
        dp_case.run_unconstrained = true;
        dp_case.run_constrained = false;

        let dp_bank = run_identification_case(&dp_case, &project.master, &project.datasets)
            .expect("DP_DEBUT_PV 90..360 benchmark should succeed");
        let dp_cands = &dp_bank[0].candidates;
        assert_eq!(dp_cands.len(), 9, "3 Subspace (240/300/360) + 6 FIR (90..360)");

        for c in dp_cands {
            let actual_min = (c.horizon_steps as f64) * c.dt_sec / 60.0;
            assert!(
                (actual_min - c.ttss_min).abs() < 1.5,
                "{} horizon should match TTSS {:.0}m (not clamped to 40m!), got {:.1}m (P={}, dt={}s)",
                c.label,
                c.ttss_min,
                actual_min,
                c.horizon_steps,
                c.dt_sec
            );
            let g_str: Vec<String> = c
                .curves
                .iter()
                .map(|cv| format!("{}={:+.4}", cv.input_name, cv.steady_state_gain))
                .collect();
            println!(
                "  [DP_DEBUT_PV] {:<22} dt={:>4.0}s P={:>3} R2={:.4}  {}",
                c.label,
                c.dt_sec,
                c.horizon_steps,
                c.r2,
                g_str.join("  ")
            );
        }
        let sub_360 = dp_cands
            .iter()
            .find(|c| c.family == ModelFamily::Subspace && (c.ttss_min - 360.0).abs() < 1.0)
            .expect("Subspace 360m candidate missing");
        assert!(
            sub_360.r2 > 0.85,
            "Subspace 360m on DP_DEBUT_PV should exceed 0.85 R² (was 0.6057 before fix), got {:.4}",
            sub_360.r2
        );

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

    #[test]
    fn test_phase1_curve_workbench_ops_lock_and_config() {
        use crate::model::{apply_curve_ops, CurveOp, CurveOpStep};
        let mut proj = StudioProject::default();
        proj.master.materialize_fopdt_to_step_coefficients();
        proj.master.kind = crate::model::ModelKind::StepResponse;
        proj.master.ensure_cell_base_curve(0, 0, false);

        let base = proj.master.mv_cell_meta[0][0].base_curve.clone();
        let base_k = *base.last().unwrap();

        // Apply non-destructive CurveOp stack: TimeShift (+20s) -> TargetGain(0.50) -> FlattenTail(0.20)
        proj.master.mv_cell_meta[0][0].ops = vec![
            CurveOpStep { enabled: true, op: CurveOp::TimeShift { delta_sec: 20.0 } },
            CurveOpStep { enabled: true, op: CurveOp::TargetGain { target_k: 0.50 } },
            CurveOpStep { enabled: true, op: CurveOp::FlattenTail { tail_fraction: 0.20 } },
        ];
        proj.master.recompute_cell_curve(0, 0, false);
        let eff = &proj.master.step_coefficients[0][0];
        assert!((eff[0]).abs() < 1e-9, "TimeShift +20s should add leading deadtime");
        assert!((*eff.last().unwrap() - 0.50).abs() < 0.02, "TargetGain should reach ~0.50, got {}", eff.last().unwrap());

        // Reset restores exact base curve!
        proj.master.reset_cell_to_base(0, 0, false);
        assert!((*proj.master.step_coefficients[0][0].last().unwrap() - base_k).abs() < 1e-9);

        // PureRamp analytical curve check: rate = +0.60 EU/min, theta = 0, tau = 0 at Ts=10s, P=30 -> at t=5 min, S = 3.0
        let ramp = apply_curve_ops(
            &vec![0.0; 30],
            &[CurveOpStep {
                enabled: true,
                op: CurveOp::PureRamp { rate_per_min: 0.60, dead_time_sec: 0.0, response_time_sec: 0.0 },
            }],
            10.0,
            30,
            true,
        );
        assert!((*ramp.last().unwrap() - 3.0).abs() < 1e-9, "PureRamp 0.6/m over 5m should equal 3.0, got {}", ramp.last().unwrap());

        // Lock protection prevents Promote from overwriting a locked cell!
        proj.master.mv_cell_meta[0][0].locked = true;
        let dummy_curve = crate::project::IdentifiedInputCurve {
            input_idx: 0,
            input_name: proj.master.mvs[0].name.clone(),
            constraint: GainConstraint::Free,
            steady_state_gain: 99.0,
            is_integrating: false,
            step_curve: vec![99.0; 30],
            fopdt_params: None,
        };
        let promoted = proj.promote_curve_to_master_by_name("Case", "Test", 0.99, &proj.master.cvs[0].name.clone(), &dummy_curve, 10.0, Some(false));
        assert!(!promoted, "Locked cell must refuse promotion overwrite");
        assert!((*proj.master.step_coefficients[0][0].last().unwrap() - base_k).abs() < 1e-9);
    }

    #[test]
    fn test_phase2_integrating_ramp_cv_identification_on_real_dc4_level() {
        // 1. Exact synthetic integrating drum level: d(Level)/dt = +0.50 * (Inflow - 50) - 0.80 * (Outflow - 50) [%/min]
        let dt = 60.0; // 1 min steps
        let n = 300;
        let mut ts = Vec::with_capacity(n);
        let mut inflow = vec![50.0; n];
        let mut outflow = vec![50.0; n];
        let mut level = vec![50.0; n];
        for k in 0..n {
            ts.push(k as f64 * dt);
            inflow[k] = if k < 30 { 50.0 } else if k < 100 { 54.0 } else if k < 180 { 47.0 } else { 52.0 };
            outflow[k] = if k < 60 { 50.0 } else if k < 140 { 53.0 } else if k < 220 { 48.0 } else { 51.0 };
            if k > 0 {
                let rate_per_min = 0.50 * (inflow[k] - 50.0) - 0.80 * (outflow[k] - 50.0);
                level[k] = level[k - 1] + rate_per_min * (dt / 60.0);
            }
        }
        let mk_vec = |name: &str, vals: Vec<f64>| crate::project::DataVector {
            name: name.to_string(),
            description: name.to_string(),
            units: "%".to_string(),
            role: crate::project::VectorRole::Unused,
            formula: None,
            raw_values: vals.clone(),
            values: vals,
        };
        let ds = crate::project::StudioDataset {
            name: "SynthRamp".to_string(),
            source: "Synth".to_string(),
            start_epoch_sec: None,
            timestamps_sec: ts,
            vectors: vec![mk_vec("Level", level), mk_vec("Inflow", inflow), mk_vec("Outflow", outflow)],
            slices: Vec::new(),
            interpolations: Vec::new(),
            vector_lists: Vec::new(),
            next_edit_id: 0,
        };

        let mut proj = StudioProject::default();
        proj.master.sample_time = 60.0;
        proj.master.prediction_horizon = 20;
        proj.master.cvs.clear();
        proj.master.mvs.clear();
        proj.master.dvs.clear();
        proj.datasets.push(ds);
        proj.sync_all();

        let c0 = &mut proj.cases[0];
        c0.add_dependent("Level".to_string());
        c0.dependent_is_ramp[0] = true; // Mark as Integrating / Ramp!
        c0.add_independent("Inflow".to_string());
        c0.add_independent("Outflow".to_string());
        c0.subspace_trials = vec![crate::project::SubspaceTrial {
            ttss_min: 15.0,
            coeffs: 15,
            oversample: 1,
            max_order: 6,
            enabled: true,
        }];
        c0.fir_trials = vec![crate::project::FirTrial {
            ttss_min: 15.0,
            coeffs: 15,
            smoothing: 0.5,
            enabled: true,
        }];
        c0.run_unconstrained = true;
        c0.run_constrained = true;
        // Exact ramp-rate constraint on Outflow: -0.80 %/min per unit!
        c0.set_gain_constraint(0, 1, "-0.80");

        let bank = run_identification_case(&proj.cases[0], &proj.master, &proj.datasets)
            .expect("Integrating CV identification should succeed");
        let fir_unc = bank[0]
            .candidates
            .iter()
            .find(|c| c.family == ModelFamily::Fir && !c.constrained)
            .expect("FIR [Unc] missing");
        assert!(fir_unc.is_integrating);
        assert!(fir_unc.r2 > 0.98, "Synthetic ramp Level R² should be >0.98, got {:.4}", fir_unc.r2);
        let r_in = fir_unc.curves.iter().find(|c| c.input_name == "Inflow").unwrap();
        let r_out = fir_unc.curves.iter().find(|c| c.input_name == "Outflow").unwrap();
        assert!((r_in.steady_state_gain - 0.50).abs() < 0.05, "Inflow ramp rate ~+0.50/m, got {:.4}", r_in.steady_state_gain);
        assert!((r_out.steady_state_gain - (-0.80)).abs() < 0.05, "Outflow ramp rate ~-0.80/m, got {:.4}", r_out.steady_state_gain);
        // Step curve must ramp linearly (at t=15m, S ≈ 0.50 * 15 = 7.5)!
        assert!((*r_in.step_curve.last().unwrap() - 7.5).abs() < 0.8, "Integrated ramp curve at 15m ~7.5, got {:.3}", r_in.step_curve.last().unwrap());

        // Promoting an integrating curve automatically marks the Master CV as `is_integrating = true`!
        for curve in &fir_unc.curves {
            proj.promote_curve_to_master_by_name("RampCase", &fir_unc.label, fir_unc.r2, "Level", curve, fir_unc.dt_sec, Some(false));
        }
        assert!(proj.master.cvs[0].is_integrating, "Promoted ramp curve must set Master CV is_integrating=true");

        // 2. Real plant DC4 Accumulator Level (`LI_ACCUM_PV`) integrating identification!
        let clc_path = std::path::Path::new("../resources/DC4 2011 Response Test.clc");
        if clc_path.exists() {
            let dc4 = crate::sysid::load_dataset_from_file(clc_path).expect("Load DC4");
            let mut dp = StudioProject::default();
            dp.master.sample_time = 60.0;
            dp.datasets.push(dc4);
            dp.sync_all();
            let lc = &mut dp.cases[0];
            lc.add_dependent("LI_ACCUM_PV".to_string());
            lc.dependent_is_ramp[0] = true;
            lc.add_independent("TC_REBOIL_SP".to_string());
            lc.add_independent("FC_REFLUX_SP".to_string());
            lc.add_independent("PC_TOP_SP".to_string());
            lc.add_independent("FC_DIST_SP".to_string());
            lc.add_independent("FI_FEED_PV".to_string());
            lc.subspace_trials = vec![crate::project::SubspaceTrial {
                ttss_min: 180.0,
                coeffs: 90,
                oversample: 2,
                max_order: 8,
                enabled: true,
            }];
            lc.fir_trials = vec![crate::project::FirTrial {
                ttss_min: 180.0,
                coeffs: 90,
                smoothing: 5.0,
                enabled: true,
            }];
            lc.run_unconstrained = true;
            lc.run_constrained = false;

            let lbank = run_identification_case(lc, &dp.master, &dp.datasets)
                .expect("Real DC4 LI_ACCUM_PV ramp ID should succeed");
            for cand in &lbank[0].candidates {
                let rates: Vec<String> = cand
                    .curves
                    .iter()
                    .map(|cv| format!("{}={:+.4}/m", cv.input_name, cv.steady_state_gain))
                    .collect();
                println!("  [LI_ACCUM_PV RAMP] {:<28} R2={:.4}  {}", cand.label, cand.r2, rates.join("  "));
            }
            // Verify physical mass-balance signs: FC_DIST_SP (overhead draw) MUST drain the drum (< 0)!
            let best = &lbank[0].candidates[lbank[0].selected_candidate];
            let dist_curve = best.curves.iter().find(|c| c.input_name == "FC_DIST_SP").unwrap();
            assert!(
                dist_curve.steady_state_gain < -0.05,
                "Opening distillate draw FC_DIST_SP must drain drum level (< -0.05 %/min), got {:+.4}",
                dist_curve.steady_state_gain
            );
        }
    }

    #[test]
    fn test_phase3a_nonlinear_transforms_pwl_and_log() {
        use crate::model::VariableTransform;

        // 1. Real DC4 PC_TOP_OP 9-point PWL table round-trip (forward -> inverse exact!)
        let pwl = VariableTransform::PiecewiseLinear {
            points: vec![
                (35.1092, 35.1092),
                (39.8650, 46.0970),
                (43.1098, 53.7302),
                (46.3207, 61.4106),
                (49.7340, 68.9304),
                (54.8691, 74.2753),
                (64.4109, 83.6539),
                (80.3142, 94.6336),
                (97.4195, 97.4195),
            ],
        };
        for eu in [30.0, 35.1092, 44.5, 52.0, 72.0, 97.4195, 102.0] {
            let xf = pwl.forward(eu);
            let back = pwl.inverse(xf);
            assert!((back - eu).abs() < 1e-6, "PWL inverse mismatch at {}: got {}", eu, back);
        }

        // 2. Log transform round-trip (impurity analyzer)
        let log_xf = VariableTransform::Log { offset: 0.05 };
        for eu in [0.01, 0.5, 2.5, 12.0] {
            let xf = log_xf.forward(eu);
            let back = log_xf.inverse(xf);
            assert!((back - eu).abs() < 1e-9, "Log inverse mismatch at {}: got {}", eu, back);
        }

        // 3. Valve presets must be strictly monotonic & invertible
        let eq_valve = VariableTransform::preset_equal_pct_valve(10.0, 90.0);
        let qo_valve = VariableTransform::preset_quick_opening_valve(10.0, 90.0);
        for v in [eq_valve, qo_valve] {
            let mut prev = f64::NEG_INFINITY;
            for eu in [10.0, 25.0, 50.0, 75.0, 90.0] {
                let xf = v.forward(eu);
                assert!(xf > prev, "Valve preset must be strictly increasing");
                prev = xf;
                assert!((v.inverse(xf) - eu).abs() < 1e-6);
            }
        }
    }
}
