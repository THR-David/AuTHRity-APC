// src/ui/ribbon.rs
// Contextual Command Ribbon aligned flush with the active workspace content.

use crate::icons::Icon;
use crate::theme::ThemeTokens;
use crate::ui::{
    self,
    cases_tab::CaseSubTab,
    deploy_tab::DeploySubTab,
    opt_tab::OptSubTab,
};
use crate::{ActiveView, ModelStudioApp, PendingUnsavedAction};
use eframe::egui::{self, Frame, Margin, RichText, Stroke};

impl ModelStudioApp {
    pub(crate) fn show_contextual_ribbon(&mut self, root_ui: &mut egui::Ui, tokens: &ThemeTokens) {
        let ctx = root_ui.ctx().clone();
        let active_accent = self.active_view.accent(tokens);
        egui::Panel::top("solid_ribbon")
            .frame(
                Frame::new()
                    .fill(tokens.ribbon_bg)
                    .inner_margin(Margin::symmetric(10, 5)),
            )
            .show(root_ui, |ui| {
                let ctx = &ctx;
                ui.horizontal(|ui| {
                    match self.active_view {
                        ActiveView::Welcome => {
                            if tokens
                                .icon_accent_button(ui, Icon::Plus, "New Project", tokens.accent_primary)
                                .clicked()
                            {
                                self.request_guarded_action(PendingUnsavedAction::NewProject, ctx);
                            }
                            if tokens
                                .icon_accent_button(ui, Icon::FolderOpen, "Open Project...", tokens.accent_master)
                                .clicked()
                            {
                                self.request_guarded_action(PendingUnsavedAction::OpenProjectDialog, ctx);
                            }
                            if tokens
                                .icon_accent_button(ui, Icon::Deploy, "Connect Online", tokens.teal)
                                .clicked()
                            {
                                self.open_online_workspace(true);
                            }
                        }
                        ActiveView::Online => {
                            let busy = self.deploy_state.is_busy();
                            if ui
                                .add_enabled_ui(!busy, |ui| {
                                    tokens.icon_accent_button(ui, Icon::Deploy, "Connect / Refresh", tokens.teal)
                                })
                                .inner
                                .on_hover_text("Fetch controllers, snapshots, and runtime status from selected host")
                                .clicked()
                            {
                                self.deploy_state.trigger_connect_refresh();
                            }
                            ui.separator();
                            if ui
                                .add_enabled(!busy, egui::Button::new("Import Offline Snapshot (.json)..."))
                                .on_hover_text("Import an offline model or HMI-saved snapshot .json as a sibling controller")
                                .clicked()
                            {
                                self.deploy_state.trigger_import_offline_snapshot(&mut self.project);
                                self.project.sync_all();
                                self.project_status = self.deploy_state.status_message.clone();
                            }
                        }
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
                        ActiveView::MasterVariables => {}
                        ActiveView::MasterMatrix => {
                            tokens.toggle_button(
                                ui,
                                &mut self.matrix_state.show_diagnostics,
                                "RGA & Conditioning",
                                tokens.warn,
                            );
                            tokens.icon_toggle_button(
                                ui,
                                &mut self.matrix_state.show_properties,
                                Icon::Sliders,
                                "Properties",
                                tokens.accent_master,
                            )
                            .on_hover_text("Reorder Master Model Independents (MVs/DVs) and Dependents (CVs)");
                            let locked_cnt: usize = {
                                let m = &self.project.ctrl().master;
                                m.mv_cell_meta
                                    .iter()
                                    .flatten()
                                    .chain(m.dv_cell_meta.iter().flatten())
                                    .filter(|c| c.locked)
                                    .count()
                            };
                            if locked_cnt > 0
                                && ui
                                    .button(format!("Unlock All ({})", locked_cnt))
                                    .on_hover_text("Unlock all protected Master Model cells")
                                    .clicked()
                            {
                                let m = &mut self.project.ctrl_mut().master;
                                for c in m.mv_cell_meta.iter_mut().flatten() {
                                    c.locked = false;
                                }
                                for c in m.dv_cell_meta.iter_mut().flatten() {
                                    c.locked = false;
                                }
                            }
                        }
                        ActiveView::CaseWorkbench => {
                            let is_conv = self
                                .project
                                .ctrl()
                                .cases
                                .get(self.cases_state.selected_case)
                                .map(|c| c.is_convoluted())
                                .unwrap_or(false);
                            if is_conv {
                                // Convoluted Case Sub-Views: Synthesis | Predict
                                for &(tab, icon, lbl) in &[
                                    (CaseSubTab::Models, Icon::Formula, "Synthesis"),
                                    (CaseSubTab::Predict, Icon::PredictFit, "Predict"),
                                ] {
                                    let mut is_on = self.cases_state.sub_tab == tab;
                                    if tokens
                                        .icon_toggle_button(ui, &mut is_on, icon, lbl, tokens.teal)
                                        .clicked()
                                    {
                                        self.cases_state.sub_tab = tab;
                                    }
                                }

                                ui.separator();

                                if tokens
                                    .icon_accent_button(ui, Icon::Play, "Synthesize", tokens.ok)
                                    .clicked()
                                {
                                    self.cases_state.pending_run = true;
                                }
                                let has_results = self
                                    .project
                                    .ctrl()
                                    .cases
                                    .get(self.cases_state.selected_case)
                                    .map(|c| !c.results.is_empty())
                                    .unwrap_or(false);
                                if has_results
                                    && tokens
                                        .icon_accent_button(ui, Icon::Promote, "Promote All -> Master", tokens.teal)
                                        .clicked()
                                {
                                    self.cases_state.pending_promote_all = true;
                                }
                            } else {
                                // Identification Case Sub-Views: Variables | Parameter Trials | Constraints | Models | Predict
                                let active_con = self
                                    .project
                                    .ctrl()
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
                                    .ctrl()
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
                            }
                        }
                        ActiveView::Optimization => {
                            for &tab in OptSubTab::ALL {
                                let icon = match tab {
                                    OptSubTab::Objectives => Icon::Sliders,
                                    OptSubTab::PriorityLadder => Icon::ConstraintLock,
                                    OptSubTab::SteadyStateSim => Icon::Play,
                                };
                                let mut is_on = self.opt_state.sub_tab == tab;
                                if tokens
                                    .icon_toggle_button(ui, &mut is_on, icon, tab.label(), tokens.warn)
                                    .clicked()
                                {
                                    self.opt_state.sub_tab = tab;
                                }
                            }
                            if self.opt_state.sub_tab == OptSubTab::SteadyStateSim {
                                ui.separator();
                                if tokens
                                    .icon_accent_button(ui, Icon::Play, "Calculate SS", tokens.ok)
                                    .clicked()
                                {
                                    self.opt_state.pending_calc = true;
                                }
                            }
                        }
                        ActiveView::Simulator => {
                            let busy = self.sim_state.is_busy();
                            if tokens
                                .icon_accent_button(ui, Icon::Play, "Solve", tokens.ok)
                                .on_hover_text("Solve current scan in the background to compute Open-Loop, Closed-Loop & Planned MV horizon")
                                .clicked()
                                && !busy
                            {
                                self.sim_state.pending_solve = true;
                            }
                            if ui
                                .add_enabled(!busy, egui::Button::new("Reset (t=0)"))
                                .on_hover_text("Reset time to 0 from your starting Measurements and solve the t=0 horizon")
                                .clicked()
                            {
                                self.sim_state.pending_init = true;
                            }
                            if tokens
                                .icon_accent_button(ui, Icon::Play, "Step 1", tokens.accent_sim)
                                .on_hover_text("Advance simulation by 1 scan in the background")
                                .clicked()
                                && !busy
                            {
                                self.sim_state.pending_step_one = true;
                            }
                            if ui
                                .add_enabled(!busy, egui::Button::new(format!("Step +{}", self.sim_state.step_n_count)))
                                .on_hover_text("Advance simulation by N scans in the background")
                                .clicked()
                            {
                                self.sim_state.pending_step_n = true;
                            }
                            ui::num_usize(ui, &mut self.sim_state.step_n_count)
                                .width(38.0)
                                .range(1..=200)
                                .enabled(!busy)
                                .show();
                            let play_lbl = if self.sim_state.is_playing { "Pause" } else { "Play" };
                            tokens.toggle_button(ui, &mut self.sim_state.is_playing, play_lbl, tokens.ok);
                            if busy {
                                ui.spinner();
                            }
                            ui.separator();
                            let pop_lbl = if self.sim_state.popout_open {
                                "Pop Out Trends (Open)"
                            } else {
                                "Pop Out Trends"
                            };
                            tokens.toggle_button(ui, &mut self.sim_state.popout_open, pop_lbl, tokens.info);
                            tokens.toggle_button(ui, &mut self.sim_state.unlock_zoom, "Unlock Zoom", tokens.info);
                        }
                        ActiveView::Calculations => {
                            if tokens
                                .icon_accent_button(ui, Icon::Play, "Test All (Dry Run)", tokens.ok)
                                .on_hover_text("Evaluate all enabled Pre-Solve and Post-Solve calculations against nominal operating point")
                                .clicked()
                            {
                                crate::ui::calcs_tab::run_dry_run(
                                    self.project.ctrl(),
                                    &mut self.calcs_state,
                                );
                            }
                            tokens.toggle_button(
                                ui,
                                &mut self.calcs_state.show_token_helper,
                                "Tag / Function Helper",
                                tokens.info,
                            );
                        }
                        ActiveView::Deploy => {
                            let mut io_on = self.deploy_state.sub_tab == DeploySubTab::IoAndSystemTags;
                            if tokens
                                .icon_toggle_button(
                                    ui,
                                    &mut io_on,
                                    Icon::VariablesTable,
                                    "IO & System Tags",
                                    tokens.accent_deploy,
                                )
                                .clicked()
                            {
                                self.deploy_state.sub_tab = DeploySubTab::IoAndSystemTags;
                            }
                            let mut push_on = self.deploy_state.sub_tab == DeploySubTab::DeployAndExport;
                            if tokens
                                .icon_toggle_button(
                                    ui,
                                    &mut push_on,
                                    Icon::Deploy,
                                    "Deploy & Export",
                                    tokens.accent_deploy,
                                )
                                .clicked()
                            {
                                self.deploy_state.sub_tab = DeploySubTab::DeployAndExport;
                            }
                            ui.separator();
                            if tokens
                                .icon_accent_button(ui, Icon::Save, "Export Release Bundle (.zip)...", tokens.accent_deploy)
                                .on_hover_text("Export single MOC / air-gapped archive (model.json + DCS IO CSV + SHA-256 manifest)")
                                .clicked()
                            {
                                self.deploy_state.trigger_save_release_bundle(&self.project.ctrl().master);
                                self.project_status = self.deploy_state.status_message.clone();
                            }
                            if ui.button("Save Model JSON...").clicked() {
                                self.deploy_state.trigger_save_json(&self.project.ctrl().master);
                                self.project_status = self.deploy_state.status_message.clone();
                            }
                            if ui.button("Export DCS IO CSV...").clicked() {
                                self.deploy_state.trigger_save_io_csv(&self.project.ctrl().master);
                                self.project_status = self.deploy_state.status_message.clone();
                            }
                            ui.separator();
                            if ui
                                .button("Import Snapshot (.json)...")
                                .on_hover_text("Import a saved snapshot or model JSON as a new sibling controller in this .amsp workspace")
                                .clicked()
                            {
                                self.deploy_state.trigger_import_offline_snapshot(&mut self.project);
                                self.project.sync_all();
                                self.project_status = self.deploy_state.status_message.clone();
                            }
                            if ui
                                .button("Replace Active from JSON...")
                                .on_hover_text("Overwrite the active controller's Master Model from a JSON file")
                                .clicked()
                            {
                                self.deploy_state.trigger_open_json(&mut self.project.ctrl_mut().master);
                                self.project.sync_all();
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
                    Stroke::new(1.0_f32, tokens.border_subtle),
                );
            });
    }
}
