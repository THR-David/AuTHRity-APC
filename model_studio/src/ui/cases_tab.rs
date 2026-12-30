// src/ui/cases_tab.rs
// Sub-Tabbed Identification Case Workbench:
//   • Variables        — Source Datasets + Independents (U) & Dependents (Y) tables with live excitation stats
//   • Parameter Trials — TTSS Templates (15..60, 30..90, 45..180, 90..360, 75..600) + Subspace & FIR trial tables
//   • Constraints      — Dedicated Steady-State Gain Constraints matrix (blank = free, number = exact K_ss, 0 = exclude)
//   • Models           — Multi-TTSS Subspace & FIR Candidate Comparison Table + Overlaid Step-Response Grid
//   • Predict          — Full-canvas Measured vs. Predicted validation fit (Date/Time X-axis, broken at excluded slices) + Residuals

use crate::icons::Icon;
use crate::project::{
    CaseCvBankResult, FirTrial, GainConstraint, ModelFamily, StudioDataset, StudioProject,
    SubspaceTrial, TRIAL_TEMPLATES,
};
use crate::sysid::run_identification_case_with_progress;
use crate::theme::ThemeTokens;
use crate::ui::{num_f64, num_usize};
use crate::vector_ops::compute_stats;
use eframe::egui::{self, RichText};
use egui_extras::{Column, TableBuilder};
use egui_plot::{GridMark, HLine, Legend, Line, LineStyle, Plot, PlotBounds, PlotPoints};
use std::collections::HashMap;
use std::sync::{mpsc, Arc, Mutex};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaseSubTab {
    Variables,
    Trials,
    Constraints,
    Models,
    Predict,
}

impl CaseSubTab {
    pub const ALL: &'static [CaseSubTab] = &[
        CaseSubTab::Variables,
        CaseSubTab::Trials,
        CaseSubTab::Constraints,
        CaseSubTab::Models,
        CaseSubTab::Predict,
    ];

    pub fn label(self) -> &'static str {
        match self {
            CaseSubTab::Variables => "Variables",
            CaseSubTab::Trials => "Parameter Trials",
            CaseSubTab::Constraints => "Constraints",
            CaseSubTab::Models => "Models",
            CaseSubTab::Predict => "Predict",
        }
    }
}

pub struct ActiveIdJob {
    pub controller_idx: usize,
    pub case_idx: usize,
    pub progress: Arc<Mutex<(usize, usize, String)>>,
    pub rx: mpsc::Receiver<Result<Vec<CaseCvBankResult>, String>>,
}

pub struct CasesTabState {
    pub selected_case: usize,
    pub sub_tab: CaseSubTab,
    pub selected_result_cv: usize,

    // Ribbon trigger flags
    pub pending_run: bool,
    pub pending_promote_all: bool,

    // Non-blocking background identification job + live progress
    pub active_job: Option<ActiveIdJob>,

    // Overlay & scaling filters
    pub show_subspace: bool,
    pub show_fir: bool,
    pub show_unconstrained: bool,
    pub show_constrained: bool,
    pub show_master_overlay: bool,
    pub show_plot_legends: bool,
    pub shared_y_scale: bool,
    pub scale_by_typical_move: bool,
    pub show_all_dependents_matrix: bool,
    pub unlock_fit_zoom: bool,
    pub conv_ui: crate::ui::convoluted_tab::ConvolutedUiState,
}

impl CasesTabState {
    pub fn is_running(&self) -> bool {
        self.active_job.is_some()
    }

    pub fn progress_snapshot(&self) -> Option<(usize, usize, String)> {
        self.active_job
            .as_ref()
            .and_then(|j| j.progress.lock().ok().map(|g| g.clone()))
    }

    /// Poll active background identification job (call each frame so UI updates seamlessly even across view switches).
    pub fn poll_job(&mut self, project: &mut StudioProject, ctx: &egui::Context) {
        let Some(job) = self.active_job.as_ref() else {
            return;
        };
        ctx.request_repaint_after(std::time::Duration::from_millis(50));
        match job.rx.try_recv() {
            Ok(res) => {
                let controller_idx = job.controller_idx;
                let case_idx = job.case_idx;
                self.active_job = None;
                if let Some(ctrl) = project.controllers.get_mut(controller_idx) {
                if case_idx < ctrl.cases.len() {
                    let case = &mut ctrl.cases[case_idx];
                    match res {
                        Ok(bank) => {
                            let total_cands: usize = bank.iter().map(|b| b.candidates.len()).sum();
                            let avg_best_r2 = bank
                                .iter()
                                .map(|b| b.candidates.get(b.selected_candidate).map(|c| c.r2).unwrap_or(0.0))
                                .sum::<f64>()
                                / (bank.len().max(1) as f64);
                            case.last_status = format!(
                                "Identified {} candidate models across {} Dependent(s) | Avg Best R² = {:.4}",
                                total_cands,
                                bank.len(),
                                avg_best_r2
                            );
                            case.results = bank;
                            if controller_idx == project.active_controller_idx() {
                                self.selected_result_cv = 0;
                                if matches!(
                                    self.sub_tab,
                                    CaseSubTab::Variables | CaseSubTab::Trials | CaseSubTab::Constraints
                                ) {
                                    self.sub_tab = CaseSubTab::Models;
                                }
                            }
                        }
                        Err(e) => {
                            case.last_status = format!("Identification error: {}", e);
                        }
                    }
                }
                }
            }
            Err(mpsc::TryRecvError::Empty) => {}
            Err(mpsc::TryRecvError::Disconnected) => {
                self.active_job = None;
            }
        }
    }
}

impl Default for CasesTabState {
    fn default() -> Self {
        Self {
            selected_case: 0,
            sub_tab: CaseSubTab::Variables,
            selected_result_cv: 0,
            pending_run: false,
            pending_promote_all: false,
            active_job: None,
            show_subspace: true,
            show_fir: true,
            show_unconstrained: true,
            show_constrained: true,
            show_master_overlay: true,
            show_plot_legends: false,
            shared_y_scale: true,
            scale_by_typical_move: false,
            show_all_dependents_matrix: true,
            unlock_fit_zoom: false,
            conv_ui: crate::ui::convoluted_tab::ConvolutedUiState::default(),
        }
    }
}

struct VectorSummary {
    description: String,
    units: String,
    min: f64,
    avg: f64,
    max: f64,
    std: f64,
    avg_move: f64,
}

pub fn show(
    ui: &mut egui::Ui,
    project: &mut StudioProject,
    state: &mut CasesTabState,
    curve_clipboard: &mut Option<crate::ui::matrix::CurveClipboard>,
    tokens: &ThemeTokens,
) {
    if project.ctrl_mut().cases.is_empty() {
        tokens.card_frame().show(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space(40.0);
                ui.label(
                    RichText::new("No Identification Cases yet. Click '+ New' under Cases in the Project Browser.")
                        .color(tokens.text_muted),
                );
                ui.add_space(40.0);
            });
        });
        return;
    }

    state.selected_case = state.selected_case.min(project.ctrl_mut().cases.len() - 1);
    let case_idx = state.selected_case;

    let trigger_run = std::mem::take(&mut state.pending_run);
    let promote_all = std::mem::take(&mut state.pending_promote_all);

    // Dispatch Convoluted Cases cleanly to their dedicated Synthesis | Predict workbench
    if project.ctrl().cases[case_idx].is_convoluted() {
        crate::ui::convoluted_tab::show(
            ui,
            project,
            case_idx,
            state,
            curve_clipboard,
            tokens,
            trigger_run,
            promote_all,
        );
        return;
    }

    let case_folders_snapshot = project.ctrl().case_folders.clone();

    // --- Top Clean Single-Row Case Strip ---
    tokens.subcard_block(ui, |ui| {
        let case = &mut project.ctrl_mut().cases[case_idx];

        ui.horizontal_wrapped(|ui| {
            tokens.section_micro_label(ui, "Case", tokens.accent_cases);
            ui.add(egui::TextEdit::singleline(&mut case.name).desired_width(150.0));

            if !case_folders_snapshot.is_empty() || !case.folder.is_empty() {
                ui.label(RichText::new("Folder:").small().color(tokens.text_secondary));
                let cur_folder = if case.folder.is_empty() { "(Root)" } else { case.folder.as_str() };
                egui::ComboBox::from_id_salt(("case_folder_combo", case_idx))
                    .width(120.0)
                    .selected_text(cur_folder)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut case.folder, String::new(), "(Root)");
                        for f in &case_folders_snapshot {
                            ui.selectable_value(&mut case.folder, f.clone(), f);
                        }
                    });
            }

            ui.separator();
            let active_sub = if case.run_subspace {
                case.subspace_trials.iter().filter(|t| t.enabled).count()
            } else {
                0
            };
            let active_fir = if case.run_fir {
                case.fir_trials.iter().filter(|t| t.enabled).count()
            } else {
                0
            };
            let tmpl = if case.trial_template.is_empty() { "Custom" } else { case.trial_template.as_str() };
            tokens.kpi_pill(
                ui,
                "TRIALS",
                &format!("{} ({} Sub / {} FIR)", tmpl, active_sub, active_fir),
                tokens.info,
            );

            ui.separator();
            ui.checkbox(&mut case.run_unconstrained, "Unconstrained");
            let con_count = case.active_constraint_count();
            let con_lbl = if con_count > 0 {
                format!("Constrained ({})", con_count)
            } else {
                "Constrained".to_string()
            };
            ui.checkbox(&mut case.run_constrained, con_lbl)
                .on_hover_text("Runs an additional constrained Clarabel QP bank whenever Gain Constraints are entered");

            ui.separator();
            ui.label(RichText::new(&case.last_status).small().color(tokens.ok));
        });
    });

    // Live animated progress bar while background identification is running!
    if let Some((done, total, stage_lbl)) = state.progress_snapshot() {
        ui.add_space(6.0);
        tokens.subcard_block(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spinner();
                let frac = if total > 0 {
                    (done as f32 / total as f32).clamp(0.05, 0.99)
                } else {
                    0.15
                };
                ui.add(
                    egui::ProgressBar::new(frac)
                        .animate(true)
                        .text(format!("{}/{}  ·  {}", done.min(total), total, stage_lbl)),
                );
            });
        });
    }

    if trigger_run && !state.is_running() {
        start_case_identification_bg(project, case_idx, state, ui.ctx().clone());
    }

    if promote_all {
        let case_name = project.ctrl_mut().cases[case_idx].name.clone();
        let banks_clone = project.ctrl_mut().cases[case_idx].results.clone();
        let mut count = 0usize;
        let mut skipped_locked = 0usize;
        for bank in &banks_clone {
            if let Some(cand) = bank.candidates.get(bank.selected_candidate) {
                for curve in &cand.curves {
                    if project.promote_curve_to_master_by_name(
                        &case_name,
                        &cand.label,
                        cand.r2,
                        &bank.cv_name,
                        curve,
                        cand.dt_sec,
                        None,
                    ) {
                        count += 1;
                    } else {
                        skipped_locked += 1;
                    }
                }
            }
        }
        project.ctrl_mut().cases[case_idx].last_status = if skipped_locked > 0 {
            format!(
                "Promoted {} curve(s) from '{}' -> Master Model ({} locked skipped).",
                count, case_name, skipped_locked
            )
        } else {
            format!("Promoted {} curve(s) from '{}' -> Master Model.", count, case_name)
        };
    }

    ui.add_space(8.0);

    // --- Active Sub-Tab Viewport ---
    match state.sub_tab {
        CaseSubTab::Variables => {
            show_variables_subtab(ui, project, case_idx, tokens);
        }
        CaseSubTab::Trials => {
            show_trials_subtab(ui, project, case_idx, tokens);
        }
        CaseSubTab::Constraints => {
            show_constraints_subtab(ui, project, case_idx, tokens);
        }
        CaseSubTab::Models => {
            let mut run_from_empty = false;
            show_models_subtab(
                ui,
                project,
                case_idx,
                state,
                curve_clipboard,
                tokens,
                &mut run_from_empty,
            );
            if run_from_empty && !state.is_running() {
                start_case_identification_bg(project, case_idx, state, ui.ctx().clone());
            }
        }
        CaseSubTab::Predict => {
            let mut run_from_empty = false;
            show_predict_subtab(ui, project, case_idx, state, tokens, &mut run_from_empty);
            if run_from_empty && !state.is_running() {
                start_case_identification_bg(project, case_idx, state, ui.ctx().clone());
            }
        }
    }
}

fn start_case_identification_bg(
    project: &mut StudioProject,
    case_idx: usize,
    state: &mut CasesTabState,
    ctx: egui::Context,
) {
    let controller_idx = project.active_controller_idx();
    let case_clone = project.ctrl().cases[case_idx].clone();
    let master_clone = project.ctrl().master.clone();
    let datasets_clone = project.datasets.clone();

    project.ctrl_mut().cases[case_idx].last_status = "Identifying model bank...".to_string();

    let progress = Arc::new(Mutex::new((0usize, 1usize, "Starting identification...".to_string())));
    let progress_bg = Arc::clone(&progress);
    let (tx, rx) = mpsc::channel();

    std::thread::spawn(move || {
        let res = run_identification_case_with_progress(
            &case_clone,
            &master_clone,
            &datasets_clone,
            |done, total, stage| {
                if let Ok(mut g) = progress_bg.lock() {
                    *g = (done, total, stage);
                }
                ctx.request_repaint();
            },
        )
        .map_err(|e| e.to_string());
        let _ = tx.send(res);
        ctx.request_repaint();
    });

    state.active_job = Some(ActiveIdJob {
        controller_idx,
        case_idx,
        progress,
        rx,
    });
}

// =========================================================================
// SUB-TAB 1: VARIABLES (Datasets + Independents Table + Dependents Table)
// =========================================================================
fn show_variables_subtab(
    ui: &mut egui::Ui,
    project: &mut StudioProject,
    case_idx: usize,
    tokens: &ThemeTokens,
) {
    let mut vec_meta: HashMap<String, VectorSummary> = HashMap::new();
    let mut avail_vectors: Vec<(String, String, String)> = Vec::new();
    let mut avail_folders: Vec<(String, Vec<String>)> = Vec::new();
    {
        let mut seen = std::collections::HashSet::new();
        let ci = project.active_controller_idx();
        for &di in &project.controllers[ci].cases[case_idx].dataset_indices {
            if let Some(ds) = project.datasets.get(di) {
                for v in &ds.vectors {
                    if seen.insert(v.name.clone()) {
                        let st = compute_stats(&v.values);
                        let avg_move = compute_avg_move(&v.values);
                        vec_meta.insert(
                            v.name.clone(),
                            VectorSummary {
                                description: v.description.clone(),
                                units: v.units.clone(),
                                min: st.min,
                                avg: st.mean,
                                max: st.max,
                                std: st.std,
                                avg_move,
                            },
                        );
                        avail_vectors.push((v.name.clone(), v.description.clone(), v.units.clone()));
                    }
                }
                for l in &ds.vector_lists {
                    avail_folders.push((format!("{}: {}", ds.name, l.name), l.vector_names.clone()));
                }
            }
        }
    }

    egui::ScrollArea::vertical().show(ui, |ui| {
        // --- 1. Source Datasets Card ---
        tokens.card_block(ui, |ui| {
            tokens.section_micro_label(ui, "Source Datasets (Slices & Interpolations Applied)", tokens.accent_datasets);
            ui.add_space(5.0);

            if project.datasets.is_empty() {
                ui.label(
                    RichText::new("No datasets in project yet — import a .clc / .csv file in Datasets first.")
                        .color(tokens.danger),
                );
            } else {
                egui::Grid::new(("case_ds_table", case_idx))
                    .striped(true)
                    .spacing([14.0, 4.0])
                    .show(ui, |ui| {
                        for hdr in ["Use", "Dataset", "Rows", "dt", "Start Time", "End Time", "Slices", "Clean Data"] {
                            ui.label(RichText::new(hdr).small().strong().color(tokens.text_muted));
                        }
                        ui.end_row();

                        let ci = project.active_controller_idx();
                        let case = &mut project.controllers[ci].cases[case_idx];
                        for (d_i, ds) in project.datasets.iter().enumerate() {
                            let mut selected = case.dataset_indices.contains(&d_i);
                            if ui.checkbox(&mut selected, "").changed() {
                                if selected {
                                    if !case.dataset_indices.contains(&d_i) {
                                        case.dataset_indices.push(d_i);
                                    }
                                } else {
                                    case.dataset_indices.retain(|&x| x != d_i);
                                }
                            }
                            ui.label(RichText::new(&ds.name).strong().color(tokens.text_primary));
                            ui.label(RichText::new(ds.row_count().to_string()).monospace().small());
                            ui.label(RichText::new(format!("{:.1}s", ds.median_dt())).monospace().small());
                            ui.label(RichText::new(ds.format_time(0.0, false)).monospace().small().color(tokens.text_secondary));
                            ui.label(
                                RichText::new(ds.format_time(ds.duration_sec(), false))
                                    .monospace()
                                    .small()
                                    .color(tokens.text_secondary),
                            );
                            ui.label(RichText::new(ds.slices.len().to_string()).small());
                            let valid_sec: f64 = ds.valid_time_intervals().iter().map(|(a, b)| b - a).sum();
                            let clean_lbl = if valid_sec >= 7200.0 {
                                format!("{:.1} hr", valid_sec / 3600.0)
                            } else {
                                format!("{:.1} min", valid_sec / 60.0)
                            };
                            ui.label(RichText::new(clean_lbl).small().color(tokens.ok));
                            ui.end_row();
                        }
                    });
            }
        });

        ui.add_space(8.0);

        // --- 2. Independents (Inputs / U) Card ---
        tokens.card_block(ui, |ui| {
            let case = &mut project.ctrl_mut().cases[case_idx];
            let mut rm_ind: Option<usize> = None;
            let mut mv_ind: Option<(usize, usize)> = None;

            ui.horizontal_wrapped(|ui| {
                tokens.section_micro_label(
                    ui,
                    &format!("Independents — Inputs ({})", case.independents.len()),
                    tokens.info,
                );
                egui::ComboBox::from_id_salt(("case_add_ind", case_idx))
                    .width(155.0)
                    .selected_text("+ Add Independent...")
                    .show_ui(ui, |ui| {
                        for (vname, desc, units) in &avail_vectors {
                            if !case.independents.contains(vname) {
                                let lbl = format_var_picker_label(vname, desc, units);
                                if ui.selectable_label(false, lbl).clicked() {
                                    case.add_independent(vname.clone());
                                }
                            }
                        }
                    });
                if !avail_folders.is_empty() {
                    egui::ComboBox::from_id_salt(("case_add_folder_ind", case_idx))
                        .width(135.0)
                        .selected_text("From Folder...")
                        .show_ui(ui, |ui| {
                            for (flbl, vecs) in &avail_folders {
                                if ui.selectable_label(false, format!("{} ({})", flbl, vecs.len())).clicked() {
                                    for v in vecs {
                                        case.add_independent(v.clone());
                                    }
                                }
                            }
                        });
                }
                if !case.independents.is_empty() && ui.small_button("Clear").clicked() {
                    case.clear_independents();
                }
            });

            ui.add_space(5.0);

            if case.independents.is_empty() {
                ui.label(
                    RichText::new("No Independents added yet — add vectors or load a folder above.")
                        .small()
                        .color(tokens.text_muted),
                );
            } else {
                egui::ScrollArea::horizontal()
                    .id_salt(("case_ind_table_scroll", case_idx))
                    .show(ui, |ui| {
                        egui::Grid::new(("case_ind_table", case_idx))
                            .striped(true)
                            .spacing([12.0, 4.0])
                            .show(ui, |ui| {
                                for hdr in [
                                    "In Model",
                                    "Variable",
                                    "Description",
                                    "Units",
                                    "Minimum",
                                    "Average",
                                    "Maximum",
                                    "Avg Move",
                                    "Std Dev",
                                    "",
                                ] {
                                    ui.label(RichText::new(hdr).small().strong().color(tokens.text_muted));
                                }
                                ui.end_row();

                                let n_ind = case.independents.len();
                                for (j, ind_name) in case.independents.iter().enumerate() {
                                    ui.checkbox(&mut case.active_independents[j], "");
                                    ui.label(RichText::new(ind_name).strong().color(tokens.info));
                                    if let Some(m) = vec_meta.get(ind_name) {
                                        ui.label(RichText::new(&m.description).small().color(tokens.text_secondary));
                                        ui.label(RichText::new(&m.units).small().color(tokens.text_muted));
                                        ui.label(RichText::new(format!("{:.3}", m.min)).monospace().small());
                                        ui.label(RichText::new(format!("{:.3}", m.avg)).monospace().small());
                                        ui.label(RichText::new(format!("{:.3}", m.max)).monospace().small());
                                        let move_col = if m.avg_move > 1e-5 { tokens.ok } else { tokens.warn };
                                        ui.label(RichText::new(format!("{:.4}", m.avg_move)).monospace().small().color(move_col));
                                        ui.label(RichText::new(format!("{:.3}", m.std)).monospace().small());
                                    } else {
                                        for _ in 0..7 {
                                            ui.label(RichText::new("—").small().color(tokens.text_muted));
                                        }
                                    }
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 2.0;
                                        if ui
                                            .add_enabled_ui(j > 0, |ui| {
                                                tokens.icon_small_button(ui, Icon::ArrowUp, tokens.text_primary)
                                            })
                                            .inner
                                            .on_hover_text("Move Up")
                                            .clicked()
                                        {
                                            mv_ind = Some((j, j - 1));
                                        }
                                        if ui
                                            .add_enabled_ui(j + 1 < n_ind, |ui| {
                                                tokens.icon_small_button(ui, Icon::ArrowDown, tokens.text_primary)
                                            })
                                            .inner
                                            .on_hover_text("Move Down")
                                            .clicked()
                                        {
                                            mv_ind = Some((j, j + 1));
                                        }
                                        if ui.small_button("×").on_hover_text("Remove Independent").clicked() {
                                            rm_ind = Some(j);
                                        }
                                    });
                                    ui.end_row();
                                }
                            });
                    });
            }

            if let Some((from, to)) = mv_ind {
                case.move_independent(from, to);
            } else if let Some(j) = rm_ind {
                case.remove_independent(j);
            }
        });

        ui.add_space(8.0);

        // --- 3. Dependents (Outputs / Y) Card ---
        tokens.card_block(ui, |ui| {
            let case = &mut project.ctrl_mut().cases[case_idx];
            let mut rm_dep: Option<usize> = None;
            let mut mv_dep: Option<(usize, usize)> = None;

            ui.horizontal_wrapped(|ui| {
                tokens.section_micro_label(
                    ui,
                    &format!("Dependents — Outputs ({})", case.dependents.len()),
                    tokens.accent_cases,
                );
                egui::ComboBox::from_id_salt(("case_add_dep", case_idx))
                    .width(155.0)
                    .selected_text("+ Add Dependent...")
                    .show_ui(ui, |ui| {
                        for (vname, desc, units) in &avail_vectors {
                            if !case.dependents.contains(vname) {
                                let lbl = format_var_picker_label(vname, desc, units);
                                if ui.selectable_label(false, lbl).clicked() {
                                    case.add_dependent(vname.clone());
                                }
                            }
                        }
                    });
                if !avail_folders.is_empty() {
                    egui::ComboBox::from_id_salt(("case_add_folder_dep", case_idx))
                        .width(135.0)
                        .selected_text("From Folder...")
                        .show_ui(ui, |ui| {
                            for (flbl, vecs) in &avail_folders {
                                if ui.selectable_label(false, format!("{} ({})", flbl, vecs.len())).clicked() {
                                    for v in vecs {
                                        case.add_dependent(v.clone());
                                    }
                                }
                            }
                        });
                }
                if !case.dependents.is_empty() && ui.small_button("Clear").clicked() {
                    case.clear_dependents();
                }
            });

            ui.add_space(5.0);

            if case.dependents.is_empty() {
                ui.label(
                    RichText::new("No Dependents added yet — add vectors or load a folder above.")
                        .small()
                        .color(tokens.text_muted),
                );
            } else {
                egui::ScrollArea::horizontal()
                    .id_salt(("case_dep_table_scroll", case_idx))
                    .show(ui, |ui| {
                        egui::Grid::new(("case_dep_table", case_idx))
                            .striped(true)
                            .spacing([12.0, 4.0])
                            .show(ui, |ui| {
                                for hdr in [
                                    "In Model",
                                    "Variable",
                                    "Description",
                                    "Units",
                                    "Stability",
                                    "Transform",
                                    "Minimum",
                                    "Average",
                                    "Maximum",
                                    "Std Dev",
                                    "",
                                ] {
                                    ui.label(RichText::new(hdr).small().strong().color(tokens.text_muted));
                                }
                                ui.end_row();

                                let xf_case_id = ui.scope_id().with(("case_dep_xf_edit", case_idx));
                                let mut edit_dep_xf: Option<String> = ui
                                    .ctx()
                                    .data_mut(|d| d.get_temp::<Option<String>>(xf_case_id).unwrap_or(None));

                                let n_dep = case.dependents.len();
                                for (i, dep_name) in case.dependents.iter().enumerate() {
                                    ui.checkbox(&mut case.active_dependents[i], "");
                                    ui.label(RichText::new(dep_name).strong().color(tokens.text_primary));
                                    if let Some(m) = vec_meta.get(dep_name) {
                                        ui.label(RichText::new(&m.description).small().color(tokens.text_secondary));
                                        ui.label(RichText::new(&m.units).small().color(tokens.text_muted));
                                    } else {
                                        ui.label(RichText::new("—").small().color(tokens.text_muted));
                                        ui.label(RichText::new("—").small().color(tokens.text_muted));
                                    }
                                    if let Some(ramp_flag) = case.dependent_is_ramp.get_mut(i) {
                                        let stab_lbl = if *ramp_flag { "Ramp" } else { "Stable" };
                                        let stab_col = if *ramp_flag { tokens.warn } else { tokens.ok };
                                        if ui
                                            .small_button(RichText::new(stab_lbl).color(stab_col))
                                            .on_hover_text("Toggle Stable (self-regulating) vs Ramp (integrating level)")
                                            .clicked()
                                        {
                                            *ramp_flag = !*ramp_flag;
                                        }
                                    } else {
                                        ui.label(RichText::new("Stable").small().color(tokens.ok));
                                    }
                                    let cur_xf = case
                                        .dependent_transforms
                                        .get(dep_name)
                                        .cloned()
                                        .unwrap_or_default();
                                    let xf_col = if cur_xf.is_active() { tokens.teal } else { tokens.text_muted };
                                    if ui
                                        .small_button(RichText::new(cur_xf.short_label()).color(xf_col))
                                        .on_hover_text("Configure Piecewise Linear (PWL) or Log nonlinear transform before identification")
                                        .clicked()
                                    {
                                        edit_dep_xf = Some(dep_name.clone());
                                    }
                                    if let Some(m) = vec_meta.get(dep_name) {
                                        ui.label(RichText::new(format!("{:.3}", m.min)).monospace().small());
                                        ui.label(RichText::new(format!("{:.3}", m.avg)).monospace().small());
                                        ui.label(RichText::new(format!("{:.3}", m.max)).monospace().small());
                                        ui.label(RichText::new(format!("{:.3}", m.std)).monospace().small());
                                    } else {
                                        for _ in 0..4 {
                                            ui.label(RichText::new("—").small().color(tokens.text_muted));
                                        }
                                    }
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 2.0;
                                        if ui
                                            .add_enabled_ui(i > 0, |ui| {
                                                tokens.icon_small_button(ui, Icon::ArrowUp, tokens.text_primary)
                                            })
                                            .inner
                                            .on_hover_text("Move Up")
                                            .clicked()
                                        {
                                            mv_dep = Some((i, i - 1));
                                        }
                                        if ui
                                            .add_enabled_ui(i + 1 < n_dep, |ui| {
                                                tokens.icon_small_button(ui, Icon::ArrowDown, tokens.text_primary)
                                            })
                                            .inner
                                            .on_hover_text("Move Down")
                                            .clicked()
                                        {
                                            mv_dep = Some((i, i + 1));
                                        }
                                        if ui.small_button("×").on_hover_text("Remove Dependent").clicked() {
                                            rm_dep = Some(i);
                                        }
                                    });
                                    ui.end_row();
                                }

                                if let Some(ref target_dep) = edit_dep_xf.clone() {
                                    let (lo, hi) = vec_meta
                                        .get(target_dep)
                                        .map(|m| (m.min, m.max))
                                        .unwrap_or((0.0, 100.0));
                                    let entry = case.dependent_transforms.entry(target_dep.clone()).or_default();
                                    let mut open = true;
                                    crate::ui::variables::show_transform_editor_modal(
                                        ui.ctx(),
                                        ("case_dep_xf_modal", case_idx, target_dep),
                                        target_dep,
                                        lo,
                                        hi,
                                        entry,
                                        &mut open,
                                        tokens,
                                    );
                                    if !open {
                                        if !entry.is_active() {
                                            case.dependent_transforms.remove(target_dep);
                                        }
                                        edit_dep_xf = None;
                                    }
                                }
                                ui.ctx().data_mut(|d| d.insert_temp(xf_case_id, edit_dep_xf));
                            });
                    });
            }

            if let Some((from, to)) = mv_dep {
                case.move_dependent(from, to);
            } else if let Some(i) = rm_dep {
                case.remove_dependent(i);
            }
        });
    });
}

// =========================================================================
// SUB-TAB 2: PARAMETER TRIALS (Multi-TTSS Templates + Trial Tables)
// =========================================================================
fn show_trials_subtab(
    ui: &mut egui::Ui,
    project: &mut StudioProject,
    case_idx: usize,
    tokens: &ThemeTokens,
) {
    let case = &mut project.ctrl_mut().cases[case_idx];

    egui::ScrollArea::vertical().show(ui, |ui| {
        // --- Template Selector Card ---
        tokens.card_block(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                tokens.section_micro_label(ui, "TTSS Trial Template", tokens.info);
                let cur_tmpl = if case.trial_template.is_empty() {
                    "Custom".to_string()
                } else {
                    case.trial_template.clone()
                };
                egui::ComboBox::from_id_salt(("trial_template_combo", case_idx))
                    .width(135.0)
                    .selected_text(&cur_tmpl)
                    .show_ui(ui, |ui| {
                        for &t_name in TRIAL_TEMPLATES {
                            if ui.selectable_label(cur_tmpl == t_name, t_name).clicked() {
                                case.apply_trial_template(t_name);
                            }
                        }
                    });

                ui.separator();
                ui.label(RichText::new("Subspace Order Override:").small().color(tokens.text_secondary));
                let ord_lbl = match case.subspace_order {
                    None => "Auto (SVD)".to_string(),
                    Some(n) => format!("Fixed n = {}", n),
                };
                egui::ComboBox::from_id_salt(("trials_subspace_order", case_idx))
                    .width(96.0)
                    .selected_text(ord_lbl)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut case.subspace_order, None, "Auto (SVD)");
                        for n in 1..=12 {
                            ui.selectable_value(&mut case.subspace_order, Some(n), format!("n = {}", n));
                        }
                    });
            });
            ui.add_space(4.0);
            ui.label(
                RichText::new("Each trial identifies on its own anti-aliased cadence dt = TTSS / Coefficients (e.g. 360 min / 120 coeffs = 3.0 min/step), covering the full TTSS horizon without clamping.")
                    .small()
                    .color(tokens.text_muted),
            );
        });

        ui.add_space(8.0);

        // --- Subspace Trials Table ---
        tokens.card_block(ui, |ui| {
            let mut rm_sub: Option<usize> = None;
            ui.horizontal_wrapped(|ui| {
                ui.checkbox(&mut case.run_subspace, "");
                tokens.section_micro_label(ui, "Subspace Trials", tokens.info);
                if ui.small_button("+ Add Trial").clicked() {
                    let next_ttss = case
                        .subspace_trials
                        .last()
                        .map(|t| t.ttss_min + 60.0)
                        .unwrap_or(180.0);
                    case.subspace_trials.push(SubspaceTrial {
                        ttss_min: next_ttss,
                        coeffs: 90,
                        oversample: 3,
                        max_order: 12,
                        enabled: true,
                    });
                    case.trial_template = "Custom".to_string();
                }
            });
            ui.add_space(5.0);

            if case.subspace_trials.is_empty() {
                ui.label(RichText::new("No Subspace trials configured — pick a Template above or click '+ Add Trial'.").small().color(tokens.text_muted));
            } else {
                egui::Grid::new(("subspace_trials_grid", case_idx))
                    .striped(true)
                    .spacing([14.0, 5.0])
                    .show(ui, |ui| {
                        for hdr in ["Use", "Time to Steady State (min)", "Coefficients", "Step dt", "Oversample", "Max Order", ""] {
                            ui.label(RichText::new(hdr).small().strong().color(tokens.text_muted));
                        }
                        ui.end_row();

                        for (idx, tr) in case.subspace_trials.iter_mut().enumerate() {
                            ui.add_enabled(case.run_subspace, egui::Checkbox::new(&mut tr.enabled, ""));
                            if num_f64(ui, &mut tr.ttss_min)
                                .width(64.0)
                                .range(1.0..=1440.0)
                                .decimals(1)
                                .suffix("min")
                                .enabled(case.run_subspace)
                                .show()
                                .changed()
                            {
                                case.trial_template = "Custom".to_string();
                            }
                            if num_usize(ui, &mut tr.coeffs)
                                .width(54.0)
                                .range(12..=240)
                                .enabled(case.run_subspace)
                                .show()
                                .changed()
                            {
                                case.trial_template = "Custom".to_string();
                            }
                            let dt_s = tr.dt_sec();
                            let dt_lbl = if dt_s >= 60.0 {
                                format!("{:.2} min", dt_s / 60.0)
                            } else {
                                format!("{:.1} s", dt_s)
                            };
                            ui.label(RichText::new(dt_lbl).monospace().small().color(tokens.teal));
                            num_usize(ui, &mut tr.oversample)
                                .width(44.0)
                                .range(1..=10)
                                .enabled(case.run_subspace)
                                .show();
                            num_usize(ui, &mut tr.max_order)
                                .width(44.0)
                                .range(2..=30)
                                .enabled(case.run_subspace)
                                .show();
                            if ui.small_button("×").on_hover_text("Remove Subspace trial").clicked() {
                                rm_sub = Some(idx);
                            }
                            ui.end_row();
                        }
                    });
            }
            if let Some(idx) = rm_sub {
                case.subspace_trials.remove(idx);
                case.trial_template = "Custom".to_string();
            }
        });

        ui.add_space(8.0);

        // --- FIR Trials Table ---
        tokens.card_block(ui, |ui| {
            let mut rm_fir: Option<usize> = None;
            ui.horizontal_wrapped(|ui| {
                ui.checkbox(&mut case.run_fir, "");
                tokens.section_micro_label(ui, "FIR Trials", tokens.teal);
                if ui.small_button("+ Add Trial").clicked() {
                    let next_ttss = case
                        .fir_trials
                        .last()
                        .map(|t| t.ttss_min + 60.0)
                        .unwrap_or(120.0);
                    case.fir_trials.push(FirTrial {
                        ttss_min: next_ttss,
                        coeffs: 90,
                        smoothing: 5.0,
                        enabled: true,
                    });
                    case.trial_template = "Custom".to_string();
                }
            });
            ui.add_space(5.0);

            if case.fir_trials.is_empty() {
                ui.label(RichText::new("No FIR trials configured — pick a Template above or click '+ Add Trial'.").small().color(tokens.text_muted));
            } else {
                egui::Grid::new(("fir_trials_grid", case_idx))
                    .striped(true)
                    .spacing([14.0, 5.0])
                    .show(ui, |ui| {
                        for hdr in ["Use", "Time to Steady State (min)", "Coefficients", "Step dt", "Smoothing (λ)", ""] {
                            ui.label(RichText::new(hdr).small().strong().color(tokens.text_muted));
                        }
                        ui.end_row();

                        for (idx, tr) in case.fir_trials.iter_mut().enumerate() {
                            ui.add_enabled(case.run_fir, egui::Checkbox::new(&mut tr.enabled, ""));
                            if num_f64(ui, &mut tr.ttss_min)
                                .width(64.0)
                                .range(1.0..=1440.0)
                                .decimals(1)
                                .suffix("min")
                                .enabled(case.run_fir)
                                .show()
                                .changed()
                            {
                                case.trial_template = "Custom".to_string();
                            }
                            if num_usize(ui, &mut tr.coeffs)
                                .width(54.0)
                                .range(12..=240)
                                .enabled(case.run_fir)
                                .show()
                                .changed()
                            {
                                case.trial_template = "Custom".to_string();
                            }
                            let dt_s = tr.dt_sec();
                            let dt_lbl = if dt_s >= 60.0 {
                                format!("{:.2} min", dt_s / 60.0)
                            } else {
                                format!("{:.1} s", dt_s)
                            };
                            ui.label(RichText::new(dt_lbl).monospace().small().color(tokens.teal));
                            num_f64(ui, &mut tr.smoothing)
                                .width(58.0)
                                .range(0.01..=500.0)
                                .decimals(2)
                                .enabled(case.run_fir)
                                .show();
                            if ui.small_button("×").on_hover_text("Remove FIR trial").clicked() {
                                rm_fir = Some(idx);
                            }
                            ui.end_row();
                        }
                    });
            }
            if let Some(idx) = rm_fir {
                case.fir_trials.remove(idx);
                case.trial_template = "Custom".to_string();
            }
        });
    });
}

// =========================================================================
// SUB-TAB 3: CONSTRAINTS (Exact Steady-State Gain Constraints Matrix)
// =========================================================================
fn show_constraints_subtab(
    ui: &mut egui::Ui,
    project: &mut StudioProject,
    case_idx: usize,
    tokens: &ThemeTokens,
) {
    egui::ScrollArea::vertical().show(ui, |ui| {
        tokens.card_block(ui, |ui| {
            let case = &mut project.ctrl_mut().cases[case_idx];
            let active_con = case.active_constraint_count();

            ui.horizontal_wrapped(|ui| {
                tokens.section_micro_label(ui, "Steady-State Gain Constraints", tokens.warn);
                tokens.kpi_pill(
                    ui,
                    "ACTIVE",
                    &format!("{} cell(s)", active_con),
                    if active_con > 0 { tokens.warn } else { tokens.text_muted },
                );
                if active_con > 0 && ui.small_button("Clear All").clicked() {
                    case.clear_gain_constraints();
                }
            });

            ui.add_space(5.0);
            ui.label(
                RichText::new("Leave blank = free fit  ·  Number (e.g. 1.25 or -0.4) = fixed steady-state gain K_ss  ·  0 = exclude relationship  ·  + / - = sign constraint")
                    .small()
                    .color(tokens.text_muted),
            );
            ui.add_space(8.0);

            if case.dependents.is_empty() || case.independents.is_empty() {
                ui.label(
                    RichText::new("Add at least one Independent and one Dependent in the Variables tab first.")
                        .color(tokens.text_muted),
                );
            } else {
                egui::ScrollArea::horizontal()
                    .id_salt(("gain_constraints_scroll", case_idx))
                    .show(ui, |ui| {
                        // Inputs (Independents) as Rows × Outputs (Dependents) as Columns
                        // — matches Master Model & Case Models Matrix orientation!
                        egui::Grid::new(("case_gain_constraints_grid", case_idx))
                            .striped(true)
                            .spacing([10.0, 5.0])
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new("Independent \\ Dependent")
                                        .small()
                                        .strong()
                                        .color(tokens.text_muted),
                                );
                                for (i, dep_name) in case.dependents.iter().enumerate() {
                                    let col = if case.active_dependents[i] {
                                        tokens.text_primary
                                    } else {
                                        tokens.text_muted
                                    };
                                    ui.label(RichText::new(dep_name).small().strong().color(col));
                                }
                                ui.end_row();

                                for (j, ind_name) in case.independents.iter().enumerate() {
                                    let row_col = if case.active_independents[j] {
                                        tokens.info
                                    } else {
                                        tokens.text_muted
                                    };
                                    ui.label(RichText::new(ind_name).small().strong().color(row_col));

                                    for i in 0..case.dependents.len() {
                                        let enabled_cell = case.active_dependents[i] && case.active_independents[j];
                                        let cell_str = &mut case.gain_constraints[i][j];
                                        let parsed = GainConstraint::parse(cell_str);
                                        let text_col = match parsed {
                                            None => tokens.danger,
                                            Some(GainConstraint::Free) => tokens.text_primary,
                                            Some(GainConstraint::Zero) => tokens.text_muted,
                                            Some(GainConstraint::FixedGain(_)) => tokens.warn,
                                            Some(GainConstraint::Positive) => tokens.ok,
                                            Some(GainConstraint::Negative) => tokens.danger,
                                        };
                                        let resp = ui.add_enabled(
                                            enabled_cell,
                                            egui::TextEdit::singleline(cell_str)
                                                .hint_text("free")
                                                .desired_width(72.0)
                                                .text_color(text_col),
                                        );
                                        if parsed.is_none() {
                                            resp.on_hover_text(
                                                "Invalid value — use blank (free), 0 (exclude), a number (e.g. 1.25), +, or -",
                                            );
                                        }
                                    }
                                    ui.end_row();
                                }
                            });
                    });
            }
        });
    });
}

// =========================================================================
// SUB-TAB 4: MODELS (Candidate Bank Comparison + Overlaid Step Curves)
// =========================================================================
fn show_models_subtab(
    ui: &mut egui::Ui,
    project: &mut StudioProject,
    case_idx: usize,
    state: &mut CasesTabState,
    curve_clipboard: &mut Option<crate::ui::matrix::CurveClipboard>,
    tokens: &ThemeTokens,
    run_requested: &mut bool,
) {
    if project.ctrl_mut().cases[case_idx].results.is_empty() {
        tokens.card_block(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space(36.0);
                ui.label(RichText::new("No identified models yet for this Case.").size(14.5).strong());
                ui.add_space(4.0);
                ui.label(
                    RichText::new("Configure Independents & Dependents in Variables and TTSS horizons in Parameter Trials, then run Identify Case.")
                        .small()
                        .color(tokens.text_muted),
                );
                ui.add_space(12.0);
                if tokens.icon_accent_button(ui, Icon::Play, "Identify Case", tokens.accent_cases).clicked() {
                    *run_requested = true;
                }
                ui.add_space(36.0);
            });
        });
        return;
    }

    let results_len = project.ctrl_mut().cases[case_idx].results.len();
    state.selected_result_cv = state.selected_result_cv.min(results_len - 1);
    let sel_cv_slot = state.selected_result_cv;

    let mut promote_col_cv: Option<usize> = None;
    let mut sync_master_ttss: Option<f64> = None;
    let mut single_cell_promote: Option<(usize, String, Option<bool>)> = None;
    let mut copy_cell_req: Option<(usize, String)> = None;

    egui::ScrollArea::vertical().show(ui, |ui| {
        tokens.card_block(ui, |ui| {
            // Dependent selector + overlay & scaling controls
            ui.horizontal_wrapped(|ui| {
                tokens.section_micro_label(ui, "Dependent", tokens.ok);
                for (r_i, b) in project.ctrl_mut().cases[case_idx].results.iter().enumerate() {
                    let best_r2 = b.candidates.get(b.selected_candidate).map(|c| c.r2).unwrap_or(0.0);
                    let r2_col = r2_color(best_r2, tokens);
                    ui.selectable_value(
                        &mut state.selected_result_cv,
                        r_i,
                        RichText::new(format!("{} (R²={:.3})", b.cv_name, best_r2)).color(r2_col),
                    );
                }
                if results_len > 1 {
                    ui.separator();
                    ui.checkbox(&mut state.show_all_dependents_matrix, "All Dependents Matrix")
                        .on_hover_text("Display all Dependents as columns (Inputs as rows × Outputs as columns), matching Master Model");
                }
                ui.separator();
                ui.label(RichText::new("OVERLAY:").size(10.0).strong().color(tokens.text_muted));
                ui.checkbox(&mut state.show_subspace, "Subspace");
                ui.checkbox(&mut state.show_fir, "FIR");
                ui.checkbox(&mut state.show_unconstrained, "Unc");
                ui.checkbox(&mut state.show_constrained, "Con");
                ui.checkbox(&mut state.show_master_overlay, "Master");
                ui.checkbox(&mut state.show_plot_legends, "Legends");
                ui.separator();
                ui.checkbox(&mut state.shared_y_scale, "Shared Column Y-Scale")
                    .on_hover_text("Use one symmetric ±Y scale down each Output column so dominant gains stand out (matches Master Model)");
                ui.checkbox(&mut state.scale_by_typical_move, "Typical Move")
                    .on_hover_text("Scale curves by Master Model Typical Move (if configured) instead of unit step");
            });

            ui.add_space(6.0);

            // Candidate Model Comparison Table (for the currently focused Dependent)
            let master_ttss_min = project.ctrl().master.tss_minutes();
            // Build ordered union of all input names across ALL results in this Case (respecting Case.independents order)
            // so `0`-excluded inputs stay aligned to their exact input name and never shift into another input's row!
            let matrix_input_names: Vec<String> = {
                let c = &project.ctrl().cases[case_idx];
                let mut seen: Vec<String> = Vec::new();
                for (j, name) in c.independents.iter().enumerate() {
                    if c.active_independents.get(j).copied().unwrap_or(true) {
                        let present = c.results.iter().any(|b| {
                            b.candidates
                                .iter()
                                .any(|cand| cand.curves.iter().any(|cv| cv.input_name == *name))
                        });
                        if present && !seen.contains(name) {
                            seen.push(name.clone());
                        }
                    }
                }
                for b in &c.results {
                    for cand in &b.candidates {
                        for cv in &cand.curves {
                            if !seen.contains(&cv.input_name) {
                                seen.push(cv.input_name.clone());
                            }
                        }
                    }
                }
                seen
            };

            let bank = &mut project.ctrl_mut().cases[case_idx].results[sel_cv_slot];
            bank.selected_candidate = bank.selected_candidate.min(bank.candidates.len().saturating_sub(1));
            let table_input_names: Vec<String> = {
                let mut cols: Vec<String> = matrix_input_names
                    .iter()
                    .filter(|name| {
                        bank.candidates
                            .iter()
                            .any(|cand| cand.curves.iter().any(|cv| &cv.input_name == *name))
                    })
                    .cloned()
                    .collect();
                if cols.is_empty() {
                    if let Some(c0) = bank.candidates.first() {
                        cols = c0.curves.iter().map(|cv| cv.input_name.clone()).collect();
                    }
                }
                cols
            };

            tokens.subcard_frame().show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    tokens.section_micro_label(
                        ui,
                        &format!("Candidate Model Comparison — {} (Click to Highlight)", bank.cv_name),
                        tokens.info,
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if let Some(sel) = bank.candidates.get(bank.selected_candidate) {
                            if tokens
                                .icon_accent_button(ui, Icon::Promote, "Promote Dependent -> Master", tokens.accent_cases)
                                .clicked()
                            {
                                promote_col_cv = Some(sel_cv_slot);
                            }
                            if (sel.ttss_min - master_ttss_min).abs() > 1.0
                                && ui
                                    .button(format!("Set Master TTSS = {:.0}m", sel.ttss_min))
                                    .on_hover_text("Update Master Model TTSS to match this candidate's horizon")
                                    .clicked()
                            {
                                sync_master_ttss = Some(sel.ttss_min);
                            }
                        }
                    });
                });
                ui.add_space(4.0);

                let palette = tokens.plot_palette();
                let mut tb = TableBuilder::new(ui)
                    .id_salt(("cand_bank_table", case_idx, sel_cv_slot))
                    .striped(true)
                    .resizable(true)
                    .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                    .column(Column::initial(205.0))
                    .column(Column::initial(55.0))
                    .column(Column::initial(58.0))
                    .column(Column::initial(44.0))
                    .column(Column::initial(44.0))
                    .column(Column::initial(62.0))
                    .column(Column::initial(64.0));
                for _ in &table_input_names {
                    tb = tb.column(Column::initial(78.0));
                }

                tb.header(22.0, |mut h| {
                    for title in ["Candidate Model", "TTSS", "dt", "Set", "Order", "R²", "RMSE"] {
                        h.col(|ui| {
                            ui.label(RichText::new(title).small().strong().color(tokens.text_secondary));
                        });
                    }
                    for in_name in &table_input_names {
                        h.col(|ui| {
                            ui.label(RichText::new(format!("K({})", in_name)).small().strong().color(tokens.info));
                        });
                    }
                })
                .body(|mut body| {
                    for (c_idx, cand) in bank.candidates.iter().enumerate() {
                        let is_sel = c_idx == bank.selected_candidate;
                        let swatch_col = if is_sel {
                            match cand.family {
                                ModelFamily::Subspace => tokens.info,
                                ModelFamily::Fir => tokens.ok,
                                ModelFamily::Synthesized => tokens.teal,
                            }
                        } else {
                            palette[c_idx % palette.len()]
                        };
                        body.row(23.0, |mut row| {
                            row.col(|ui| {
                                let (dot_r, _) = ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
                                ui.painter().rect_filled(dot_r, 2.0, swatch_col);
                                if ui
                                    .selectable_label(
                                        is_sel,
                                        RichText::new(&cand.label)
                                            .strong()
                                            .color(if is_sel { tokens.text_primary } else { tokens.text_secondary }),
                                    )
                                    .clicked()
                                {
                                    bank.selected_candidate = c_idx;
                                }
                            });
                            row.col(|ui| {
                                ui.label(format!("{:.0}m", cand.ttss_min));
                            });
                            row.col(|ui| {
                                let dt_lbl = if cand.dt_sec >= 60.0 {
                                    format!("{:.1}m", cand.dt_sec / 60.0)
                                } else {
                                    format!("{:.0}s", cand.dt_sec)
                                };
                                ui.label(RichText::new(dt_lbl).small().monospace().color(tokens.text_muted));
                            });
                            row.col(|ui| {
                                let (txt, col) = if cand.constrained {
                                    ("Con", tokens.warn)
                                } else {
                                    ("Unc", tokens.text_secondary)
                                };
                                ui.label(RichText::new(txt).small().strong().color(col));
                            });
                            row.col(|ui| {
                                let txt = cand.state_order.map(|n| format!("n={}", n)).unwrap_or_else(|| "—".into());
                                ui.label(RichText::new(txt).small().color(tokens.text_muted));
                            });
                            row.col(|ui| {
                                ui.label(RichText::new(format!("{:.4}", cand.r2)).strong().color(r2_color(cand.r2, tokens)));
                            });
                            row.col(|ui| {
                                ui.label(format!("{:.4}", cand.rmse));
                            });
                            for in_name in &table_input_names {
                                row.col(|ui| {
                                    if let Some(curve) = cand.curves.iter().find(|c| c.input_name == *in_name) {
                                        let gcol = if curve.steady_state_gain >= 0.0 { tokens.ok } else { tokens.danger };
                                        ui.label(RichText::new(format!("{:+.4}", curve.steady_state_gain)).color(gcol));
                                    } else {
                                        ui.label(RichText::new("0").color(tokens.text_muted));
                                    }
                                });
                            }
                        });
                    }
                });
            });

            ui.add_space(10.0);

            // Overlaid Step-Response Matrix (Inputs as Rows × Dependents as Columns — matching Master Model!)
            let ctrl = project.ctrl();
            let all_results = &ctrl.cases[case_idx].results;
            let visible_cv_slots: Vec<usize> = if results_len > 1 && state.show_all_dependents_matrix {
                (0..results_len).collect()
            } else {
                vec![sel_cv_slot]
            };

            let master_ts = ctrl.master.sample_time.max(0.1);
            let master_mv_curves = ctrl.master.active_mv_curves();
            let master_dv_curves = ctrl.master.active_dv_curves();
            let palette = tokens.plot_palette();

            // Lookup input metadata (units, Master role, Typical Move)
            let find_units = |tag: &str| -> String {
                if let Some(m) = ctrl.master.mvs.iter().find(|m| m.name == tag) {
                    if !m.units.is_empty() {
                        return m.units.clone();
                    }
                }
                if let Some(d) = ctrl.master.dvs.iter().find(|d| d.name == tag) {
                    if !d.units.is_empty() {
                        return d.units.clone();
                    }
                }
                if let Some(c) = ctrl.master.cvs.iter().find(|c| c.name == tag) {
                    if !c.units.is_empty() {
                        return c.units.clone();
                    }
                }
                for ds in &project.datasets {
                    if let Some(v) = ds.vectors.iter().find(|v| v.name == tag) {
                        if !v.units.is_empty() {
                            return v.units.clone();
                        }
                    }
                }
                String::new()
            };

            let typ_val_for = |in_name: &str| -> f64 {
                ctrl.master
                    .mvs
                    .iter()
                    .find(|m| m.name == in_name)
                    .map(|m| m.typical_move)
                    .or_else(|| {
                        ctrl.master
                            .dvs
                            .iter()
                            .find(|d| d.name == in_name)
                            .map(|d| d.typical_move)
                    })
                    .unwrap_or(1.0)
            };

            // Precompute per-Dependent-column symmetric ±Y limit and max TTSS (exact match to Master Model!)
            let mut col_y_lim: Vec<f64> = Vec::with_capacity(visible_cv_slots.len());
            let mut col_t_max: Vec<f64> = Vec::with_capacity(visible_cv_slots.len());
            for &cv_slot in &visible_cv_slots {
                let b = &all_results[cv_slot];
                let act_c = b.selected_candidate.min(b.candidates.len().saturating_sub(1));
                let mut y_peak = 0.0_f64;
                let mut t_max = b.candidates.get(act_c).map(|c| c.ttss_min).unwrap_or(1.0).max(1.0);
                for (c_idx, cand) in b.candidates.iter().enumerate() {
                    if c_idx != act_c && !candidate_visible(cand, state) {
                        continue;
                    }
                    t_max = t_max.max(cand.ttss_min);
                    for curve in &cand.curves {
                        let mult = if state.scale_by_typical_move { typ_val_for(&curve.input_name) } else { 1.0 };
                        for &v in &curve.step_curve {
                            y_peak = y_peak.max((v * mult).abs());
                        }
                    }
                }
                col_y_lim.push(if y_peak > 1e-9 { y_peak * 1.15 } else { 1.0 });
                col_t_max.push(t_max);
            }

            let focused_cand_lbl = all_results[sel_cv_slot]
                .candidates
                .get(all_results[sel_cv_slot].selected_candidate)
                .map(|c| c.label.as_str())
                .unwrap_or("—");
            tokens.section_micro_label(
                ui,
                &format!(
                    "Overlaid Step-Response Matrix (Inputs × Outputs) — Highlighted: {}  (Thick Solid = Selected · Dashed = Unconstrained · Dotted = Master · Right-click cell -> Copy Curve)",
                    focused_cand_lbl
                ),
                tokens.accent_master,
            );
            ui.add_space(5.0);

            let n_cols = visible_cv_slots.len();
            let avail_w = ui.available_width().max(320.0);
            let plot_w = if n_cols == 1 {
                (avail_w - 235.0).clamp(320.0, 520.0)
            } else if n_cols <= 3 {
                ((avail_w - 235.0 - 16.0 * (n_cols as f32)) / (n_cols as f32)).clamp(250.0, 360.0)
            } else {
                245.0
            };
            let plot_h = if n_cols == 1 { 132.0 } else { 122.0 };
            let n_inputs = matrix_input_names.len();

            egui::ScrollArea::horizontal()
                .id_salt(("case_matrix_hscroll", case_idx, n_cols))
                .show(ui, |ui| {
                    egui::Grid::new(("case_overlay_matrix", case_idx, n_cols, state.scale_by_typical_move))
                        .spacing([8.0, 8.0])
                        .show(ui, |ui| {
                            // --- Matrix Header Row (matches Master Model!) ---
                            ui.label(RichText::new("Input \\ Output").small().strong().color(tokens.text_muted));
                            ui.label(RichText::new("Typical\nMove").small().strong().color(tokens.warn));
                            for &cv_slot in &visible_cv_slots {
                                let b = &all_results[cv_slot];
                                let act_c = b.selected_candidate.min(b.candidates.len().saturating_sub(1));
                                let cand_opt = b.candidates.get(act_c);
                                let best_r2 = cand_opt.map(|c| c.r2).unwrap_or(0.0);
                                let cand_lbl = cand_opt.map(|c| c.label.as_str()).unwrap_or("—");
                                let cv_units = find_units(&b.cv_name);
                                let is_focused = cv_slot == sel_cv_slot;

                                ui.vertical(|ui| {
                                    ui.set_width(plot_w + 14.0);
                                    ui.horizontal(|ui| {
                                        let title_col = if is_focused { tokens.accent_cases } else { tokens.text_primary };
                                        if ui
                                            .selectable_label(
                                                is_focused && n_cols > 1,
                                                RichText::new(&b.cv_name).strong().color(title_col),
                                            )
                                            .on_hover_text("Click to inspect & switch candidates for this Dependent above")
                                            .clicked()
                                        {
                                            state.selected_result_cv = cv_slot;
                                        }
                                        ui.label(
                                            RichText::new(format!("R²={:.3}", best_r2))
                                                .small()
                                                .strong()
                                                .color(r2_color(best_r2, tokens)),
                                        );
                                        if n_cols > 1 {
                                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                                if ui
                                                    .small_button("Promote Col")
                                                    .on_hover_text("Promote all inputs for this Dependent to Master Model")
                                                    .clicked()
                                                {
                                                    promote_col_cv = Some(cv_slot);
                                                }
                                            });
                                        }
                                    });
                                    let sub = if cv_units.is_empty() {
                                        cand_lbl.to_string()
                                    } else {
                                        format!("{} · {}", cv_units, cand_lbl)
                                    };
                                    ui.label(RichText::new(sub).size(10.0).color(tokens.text_muted));
                                });
                            }
                            ui.end_row();

                            // --- Matrix Body Rows: One Row per Independent (Input) ---
                            for (in_i, in_name) in matrix_input_names.iter().enumerate() {
                                let in_master_mv = ctrl.master.mvs.iter().any(|m| m.name == *in_name);
                                let in_master_dv = ctrl.master.dvs.iter().any(|d| d.name == *in_name);
                                let in_units = find_units(in_name);
                                let typ_m = typ_val_for(in_name);
                                let mult = if state.scale_by_typical_move { typ_m } else { 1.0 };

                                // Left input header cell (matching Master Model!)
                                ui.vertical(|ui| {
                                    ui.set_min_width(126.0);
                                    let name_col = if in_master_dv { tokens.pink } else { tokens.info };
                                    ui.label(RichText::new(in_name).strong().color(name_col));
                                    let role_tag = if in_master_dv {
                                        "DV"
                                    } else if in_master_mv {
                                        "MV"
                                    } else {
                                        "Indep"
                                    };
                                    let sub = if in_units.is_empty() {
                                        role_tag.to_string()
                                    } else {
                                        format!("{} · {}", role_tag, in_units)
                                    };
                                    ui.label(RichText::new(sub).size(10.0).color(tokens.text_muted));
                                });

                                // Typical Move column
                                ui.vertical_centered(|ui| {
                                    ui.set_min_width(50.0);
                                    let col = if state.scale_by_typical_move { tokens.warn } else { tokens.text_muted };
                                    ui.label(RichText::new(format!("{:.3}", typ_m)).monospace().small().color(col));
                                });

                                // One overlaid step-response cell per Dependent column
                                let is_last_row = in_i + 1 == n_inputs;
                                for (col_pos, &cv_slot) in visible_cv_slots.iter().enumerate() {
                                    let b = &all_results[cv_slot];
                                    let act_c = b.selected_candidate.min(b.candidates.len().saturating_sub(1));
                                    let Some(sel_cand) = b.candidates.get(act_c) else {
                                        ui.label("—");
                                        continue;
                                    };
                                    let Some(sel_curve) = sel_cand.curves.iter().find(|c| c.input_name == *in_name) else {
                                        tokens.subcard_frame().show(ui, |ui| {
                                            ui.set_min_size(egui::vec2(plot_w, plot_h + 24.0));
                                            ui.centered_and_justified(|ui| {
                                                ui.label(
                                                    RichText::new("0 (excluded)")
                                                        .small()
                                                        .color(tokens.text_muted),
                                                );
                                            });
                                        });
                                        continue;
                                    };
                                    let shared_y_lim = col_y_lim[col_pos];
                                    let global_t_max = col_t_max[col_pos];

                                    tokens.subcard_frame().show(ui, |ui| {
                                        ui.set_width(plot_w);
                                        ui.vertical(|ui| {
                                            ui.horizontal(|ui| {
                                                let disp_gain = sel_curve.steady_state_gain * mult;
                                                let gcol = if disp_gain >= 0.0 { tokens.ok } else { tokens.danger };
                                                let badge = sel_curve.constraint.badge();
                                                let val_lbl = if state.scale_by_typical_move {
                                                    format!("{:+.4}", disp_gain)
                                                } else {
                                                    format!("K={:+.4}", disp_gain)
                                                };
                                                let hdr = if badge.is_empty() {
                                                    val_lbl
                                                } else {
                                                    format!("[{}] {}", badge, val_lbl)
                                                };
                                                ui.label(RichText::new(hdr).small().monospace().strong().color(gcol));
                                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                                    if in_master_mv || in_master_dv {
                                                        let lbl = if in_master_dv { "Promote (DV)" } else { "Promote (MV)" };
                                                        if ui.small_button(lbl).clicked() {
                                                            single_cell_promote = Some((cv_slot, in_name.clone(), None));
                                                        }
                                                    } else {
                                                        if ui
                                                            .small_button("-> DV")
                                                            .on_hover_text("Promote this curve to Master Model as a Disturbance Variable (DV)")
                                                            .clicked()
                                                        {
                                                            single_cell_promote = Some((cv_slot, in_name.clone(), Some(true)));
                                                        }
                                                        if ui
                                                            .small_button("-> MV")
                                                            .on_hover_text("Promote this curve to Master Model as a Manipulated Variable (MV)")
                                                            .clicked()
                                                        {
                                                            single_cell_promote = Some((cv_slot, in_name.clone(), Some(false)));
                                                        }
                                                    }
                                                });
                                            });
                                            ui.add_space(2.0);

                                            let existing_curve: Option<&Vec<f64>> = {
                                                let m_cv = ctrl.master.cvs.iter().position(|c| c.name == b.cv_name);
                                                m_cv.and_then(|ci| {
                                                    ctrl.master
                                                        .mvs
                                                        .iter()
                                                        .position(|m| m.name == sel_curve.input_name)
                                                        .and_then(|mj| master_mv_curves.get(ci).and_then(|r| r.get(mj)))
                                                        .or_else(|| {
                                                            ctrl.master
                                                                .dvs
                                                                .iter()
                                                                .position(|d| d.name == sel_curve.input_name)
                                                                .and_then(|md| master_dv_curves.get(ci).and_then(|r| r.get(md)))
                                                        })
                                                })
                                            };

                                            let mut plot_builder = Plot::new(("case_overlay_step", case_idx, b.cv_idx, in_i))
                                                .height(plot_h)
                                                .width(plot_w);
                                            if is_last_row {
                                                plot_builder = plot_builder.x_axis_label("Time (min)");
                                            }
                                            let mut plot = crate::ui::configure_plot(plot_builder, false);
                                            if state.show_plot_legends {
                                                plot = plot.legend(Legend::default());
                                            }

                                            let plot_resp = plot.show(ui, |plot_ui| {
                                                plot_ui.hline(
                                                    HLine::new("", 0.0)
                                                        .color(tokens.border_strong.gamma_multiply(0.6))
                                                        .style(LineStyle::dotted_dense())
                                                        .width(1.0_f32),
                                                );

                                                if state.show_master_overlay {
                                                    if let Some(ex) = existing_curve {
                                                        let ex_pts: PlotPoints = ex
                                                            .iter()
                                                            .enumerate()
                                                            .map(|(t, &v)| [(((t + 1) as f64) * master_ts) / 60.0, v * mult])
                                                            .collect();
                                                        plot_ui.line(
                                                            Line::new("Master", ex_pts)
                                                                .color(tokens.text_muted)
                                                                .style(LineStyle::dotted_dense())
                                                                .width(1.6_f32),
                                                        );
                                                    }
                                                }

                                                for (c_idx, cand) in b.candidates.iter().enumerate() {
                                                    if c_idx == act_c || !candidate_visible(cand, state) {
                                                        continue;
                                                    }
                                                    let Some(curve) = cand.curves.iter().find(|c| c.input_name == *in_name) else { continue; };
                                                    let c_dt = if cand.dt_sec > 0.05 { cand.dt_sec } else { master_ts };
                                                    let pts: PlotPoints = curve
                                                        .step_curve
                                                        .iter()
                                                        .enumerate()
                                                        .map(|(t, &v)| [(((t + 1) as f64) * c_dt) / 60.0, v * mult])
                                                        .collect();
                                                    let col = palette[c_idx % palette.len()].gamma_multiply(0.85);
                                                    let mut line = Line::new(&cand.label, pts).color(col).width(1.5_f32);
                                                    if !cand.constrained {
                                                        line = line.style(LineStyle::dashed_dense());
                                                    }
                                                    plot_ui.line(line);
                                                }

                                                let sel_dt = if sel_cand.dt_sec > 0.05 { sel_cand.dt_sec } else { master_ts };
                                                let sel_pts: PlotPoints = sel_curve
                                                    .step_curve
                                                    .iter()
                                                    .enumerate()
                                                    .map(|(t, &v)| [(((t + 1) as f64) * sel_dt) / 60.0, v * mult])
                                                    .collect();
                                                let sel_col = match sel_cand.family {
                                                    ModelFamily::Subspace => tokens.info,
                                                    ModelFamily::Fir => tokens.ok,
                                                    ModelFamily::Synthesized => tokens.teal,
                                                };
                                                plot_ui.line(
                                                    Line::new(format!("* {}", sel_cand.label), sel_pts)
                                                        .color(sel_col)
                                                        .width(2.6_f32),
                                                );

                                                if state.shared_y_scale {
                                                    plot_ui.set_plot_bounds(PlotBounds::from_min_max(
                                                        [0.0, -shared_y_lim],
                                                        [global_t_max, shared_y_lim],
                                                    ));
                                                }
                                            }).response;

                                            plot_resp.context_menu(|ui| {
                                                ui.label(
                                                    RichText::new(format!("{} <- {}", b.cv_name, in_name))
                                                        .small()
                                                        .strong()
                                                        .color(tokens.accent_cases),
                                                );
                                                ui.label(
                                                    RichText::new(format!("Active: {}", sel_cand.label))
                                                        .size(10.5)
                                                        .color(tokens.text_muted),
                                                );
                                                ui.separator();
                                                if ui
                                                    .button("Copy Curve (for Master Paste)")
                                                    .on_hover_text("Copy this step curve to clipboard — right-click any Master Model cell -> Paste Curve")
                                                    .clicked()
                                                {
                                                    copy_cell_req = Some((cv_slot, in_name.clone()));
                                                    ui.close();
                                                }
                                                ui.separator();
                                                if in_master_mv || in_master_dv {
                                                    let lbl = if in_master_dv { "Promote to Master (DV)" } else { "Promote to Master (MV)" };
                                                    if ui.button(lbl).clicked() {
                                                        single_cell_promote = Some((cv_slot, in_name.clone(), None));
                                                        ui.close();
                                                    }
                                                } else {
                                                    if ui.button("Promote -> Master MV").clicked() {
                                                        single_cell_promote = Some((cv_slot, in_name.clone(), Some(false)));
                                                        ui.close();
                                                    }
                                                    if ui.button("Promote -> Master DV").clicked() {
                                                        single_cell_promote = Some((cv_slot, in_name.clone(), Some(true)));
                                                        ui.close();
                                                    }
                                                }
                                            });
                                        });
                                    });
                                }
                                ui.end_row();
                            }
                        });
                });
        });
    });

    // Apply deferred mutations after immutable borrows finish
    if let Some(new_ttss) = sync_master_ttss {
        let cur_ts = project.ctrl().master.sample_time;
        project.ctrl_mut().master.set_timing(cur_ts, new_ttss);
        project.sync_all();
        let (ttss_m, p_h, ts_s) = {
            let m = &project.ctrl().master;
            (m.tss_minutes(), m.prediction_horizon, m.sample_time)
        };
        project.ctrl_mut().cases[case_idx].last_status = format!(
            "Updated Master Model TTSS = {:.0} min (P = {} at Ts = {:.0}s).",
            ttss_m, p_h, ts_s
        );
    }

    if let Some(cv_slot) = promote_col_cv {
        let case_name = project.ctrl_mut().cases[case_idx].name.clone();
        let bank = project.ctrl_mut().cases[case_idx].results[cv_slot].clone();
        if let Some(cand) = bank.candidates.get(bank.selected_candidate) {
            for curve in &cand.curves {
                project.promote_curve_to_master_by_name(
                    &case_name,
                    &cand.label,
                    cand.r2,
                    &bank.cv_name,
                    curve,
                    cand.dt_sec,
                    None,
                );
            }
            project.ctrl_mut().cases[case_idx].last_status = format!(
                "Promoted {} ({} curves) from '{}' -> Master Model.",
                bank.cv_name,
                cand.curves.len(),
                cand.label
            );
        }
    }

    if let Some((cv_slot, in_name)) = copy_cell_req {
        let master_ts = project.ctrl().master.sample_time.max(0.1);
        let case_name = project.ctrl().cases[case_idx].name.clone();
        let bank = project.ctrl().cases[case_idx].results[cv_slot].clone();
        if let Some(cand) = bank.candidates.get(bank.selected_candidate) {
            if let Some(curve) = cand.curves.iter().find(|c| c.input_name == in_name) {
                let dt_sec = if cand.dt_sec > 0.05 { cand.dt_sec } else { master_ts };
                let src_lbl = format!("{}: {} <- {} [{}]", case_name, bank.cv_name, curve.input_name, cand.label);
                *curve_clipboard = Some(crate::ui::matrix::CurveClipboard {
                    source_label: src_lbl.clone(),
                    base_curve: curve.step_curve.clone(),
                    dt_sec,
                    is_integrating: curve.is_integrating,
                    ops: Vec::new(),
                });
                project.ctrl_mut().cases[case_idx].last_status = format!(
                    "Copied curve '{}' — right-click any Master Model cell -> Paste Curve.",
                    src_lbl
                );
            }
        }
    }

    if let Some((cv_slot, in_name, as_dv)) = single_cell_promote {
        let case_name = project.ctrl_mut().cases[case_idx].name.clone();
        let bank = project.ctrl_mut().cases[case_idx].results[cv_slot].clone();
        if let Some(cand) = bank.candidates.get(bank.selected_candidate) {
            if let Some(curve) = cand.curves.iter().find(|c| c.input_name == in_name) {
                project.promote_curve_to_master_by_name(
                    &case_name,
                    &cand.label,
                    cand.r2,
                    &bank.cv_name,
                    curve,
                    cand.dt_sec,
                    as_dv,
                );
                project.ctrl_mut().cases[case_idx].last_status = format!(
                    "Promoted {} <- {} ({}) -> Master Model.",
                    bank.cv_name, curve.input_name, cand.label
                );
            }
        }
    }
}

// =========================================================================
// SUB-TAB 5: PREDICT (Date/Time X-Axis + Clean Breaks Across Excluded Slices)
// =========================================================================
pub(crate) fn show_predict_subtab_pub(
    ui: &mut egui::Ui,
    project: &mut StudioProject,
    case_idx: usize,
    state: &mut CasesTabState,
    tokens: &ThemeTokens,
    run_requested: &mut bool,
) {
    show_predict_subtab(ui, project, case_idx, state, tokens, run_requested);
}

fn show_predict_subtab(
    ui: &mut egui::Ui,
    project: &mut StudioProject,
    case_idx: usize,
    state: &mut CasesTabState,
    tokens: &ThemeTokens,
    run_requested: &mut bool,
) {
    let is_conv = project.ctrl().cases[case_idx].is_convoluted();
    if project.ctrl_mut().cases[case_idx].results.is_empty() {
        tokens.card_block(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space(36.0);
                let msg = if is_conv {
                    "No synthesized curves yet — click Synthesize first."
                } else {
                    "No predictions yet — run Identify Case first."
                };
                let btn = if is_conv { "Synthesize" } else { "Identify Case" };
                ui.label(RichText::new(msg).size(14.5).strong());
                ui.add_space(10.0);
                if tokens.icon_accent_button(ui, Icon::Play, btn, tokens.accent_cases).clicked() {
                    *run_requested = true;
                }
                ui.add_space(36.0);
            });
        });
        return;
    }

    let results_len = project.ctrl_mut().cases[case_idx].results.len();
    state.selected_result_cv = state.selected_result_cv.min(results_len - 1);
    let sel_cv_slot = state.selected_result_cv;

    egui::ScrollArea::vertical().show(ui, |ui| {
        tokens.card_block(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                tokens.section_micro_label(ui, "Validation Predict", tokens.ok);
                for (r_i, b) in project.ctrl_mut().cases[case_idx].results.iter().enumerate() {
                    let best_r2 = b.candidates.get(b.selected_candidate).map(|c| c.r2).unwrap_or(0.0);
                    ui.selectable_value(
                        &mut state.selected_result_cv,
                        r_i,
                        RichText::new(format!("{} (R²={:.3})", b.cv_name, best_r2))
                            .color(r2_color(best_r2, tokens)),
                    );
                }
                ui.separator();

                let bank = &mut project.ctrl_mut().cases[case_idx].results[sel_cv_slot];
                bank.selected_candidate = bank.selected_candidate.min(bank.candidates.len().saturating_sub(1));
                let sel_lbl = bank.candidates[bank.selected_candidate].label.clone();
                ui.label(RichText::new("Model:").small().color(tokens.text_secondary));
                egui::ComboBox::from_id_salt(("predict_cand_combo", case_idx, sel_cv_slot))
                    .width(210.0)
                    .selected_text(sel_lbl)
                    .show_ui(ui, |ui| {
                        for (c_i, cand) in bank.candidates.iter().enumerate() {
                            ui.selectable_value(
                                &mut bank.selected_candidate,
                                c_i,
                                format!("{} (R²={:.4})", cand.label, cand.r2),
                            );
                        }
                    });
            });

            ui.add_space(6.0);

            let bank_ro = &project.ctrl_mut().cases[case_idx].results[sel_cv_slot];
            let sel_cand = &bank_ro.candidates[bank_ro.selected_candidate];
            if sel_cand.times.is_empty() {
                ui.vertical_centered(|ui| {
                    ui.add_space(28.0);
                    ui.label(
                        RichText::new(format!(
                            "No validation time-series for '{}' — select a Validation Dataset containing both Target Input(s) and '{}', then click Synthesize.",
                            bank_ro.cv_name, bank_ro.cv_name
                        ))
                        .color(tokens.text_muted),
                    );
                    ui.add_space(28.0);
                });
                return;
            }
            let epoch0 = sel_cand.start_epoch_sec;

            ui.horizontal_wrapped(|ui| {
                tokens.kpi_pill(ui, "R²", &format!("{:.4}", sel_cand.r2), r2_color(sel_cand.r2, tokens));
                tokens.kpi_pill(ui, "RMSE", &format!("{:.4}", sel_cand.rmse), tokens.text_secondary);
                tokens.kpi_pill(ui, "SAMPLES", &sel_cand.n_samples.to_string(), tokens.text_muted);
                tokens.kpi_pill(
                    ui,
                    "SEGMENTS",
                    &sel_cand.segment_lengths.len().max(1).to_string(),
                    tokens.teal,
                );
                ui.separator();
                tokens
                    .toggle_button(ui, &mut state.unlock_fit_zoom, "Unlock Zoom/Pan", tokens.info)
                    .on_hover_text("Locked by default so plots auto-fit and page scrolling stays smooth");
            });

            ui.add_space(6.0);

            // Split times/measured/predicted by contiguous clean segment so excluded slices NEVER show fake diagonal lines!
            let seg_ranges: Vec<(usize, usize)> = if sel_cand.segment_lengths.is_empty() {
                vec![(0, sel_cand.times.len())]
            } else {
                let mut ranges = Vec::with_capacity(sel_cand.segment_lengths.len());
                let mut cur = 0usize;
                for &len in &sel_cand.segment_lengths {
                    let end = (cur + len).min(sel_cand.times.len());
                    if end > cur {
                        ranges.push((cur, end));
                    }
                    cur = end;
                }
                ranges
            };

            let fit_link_id = egui::Id::unique(("case_fit_x", case_idx, bank_ro.cv_idx));

            crate::ui::configure_plot(
                Plot::new(("case_fit_plot", case_idx, bank_ro.cv_idx))
                    .height(330.0)
                    .link_axis(fit_link_id, [true, false])
                    .link_cursor(fit_link_id, [true, false])
                    .legend(Legend::default())
                    .x_axis_label(if epoch0.is_some() { "Date / Time" } else { "Elapsed Time" })
                    .x_axis_formatter(move |mark: GridMark, range: &std::ops::RangeInclusive<f64>| {
                        let span = (range.end() - range.start()).abs();
                        format_predict_time(epoch0, mark.value, span < 1800.0)
                    })
                    .label_formatter(move |hover: &egui_plot::HoverPosition<'_>| {
                        let (name, pt) = match hover {
                            egui_plot::HoverPosition::NearDataPoint { plot_name, position, .. } => (*plot_name, position),
                            egui_plot::HoverPosition::Elsewhere { position } => ("", position),
                        };
                        let t_str = format_predict_time(epoch0, pt.x, true);
                        Some(if name.is_empty() {
                            format!("{}\ny = {:.4}", t_str, pt.y)
                        } else {
                            format!("{}\n{}\ny = {:.4}", name, t_str, pt.y)
                        })
                    })
                    .y_axis_label(&bank_ro.cv_name),
                state.unlock_fit_zoom,
            )
            .show(ui, |plot_ui| {
                for (seg_i, &(s, e)) in seg_ranges.iter().enumerate() {
                    let meas_pts: PlotPoints = sel_cand.times[s..e]
                        .iter()
                        .zip(sel_cand.measured[s..e].iter())
                        .map(|(&t, &y)| [t, y])
                        .collect();
                    let pred_pts: PlotPoints = sel_cand.times[s..e]
                        .iter()
                        .zip(sel_cand.predicted[s..e].iter())
                        .map(|(&t, &y)| [t, y])
                        .collect();
                    let m_name = if seg_i == 0 { "Measured" } else { "" };
                    let p_name = if seg_i == 0 { sel_cand.label.as_str() } else { "" };
                    let m_line = Line::new(m_name, meas_pts).color(tokens.ok).width(1.7_f32);
                    let p_line = Line::new(p_name, pred_pts).color(tokens.pink).width(2.0_f32);
                    plot_ui.line(m_line);
                    plot_ui.line(p_line);
                }
            });

            ui.add_space(6.0);

            crate::ui::configure_plot(
                Plot::new(("case_resid_plot", case_idx, bank_ro.cv_idx))
                    .height(145.0)
                    .link_axis(fit_link_id, [true, false])
                    .link_cursor(fit_link_id, [true, false])
                    .legend(Legend::default())
                    .x_axis_label(if epoch0.is_some() { "Date / Time" } else { "Elapsed Time" })
                    .x_axis_formatter(move |mark: GridMark, range: &std::ops::RangeInclusive<f64>| {
                        let span = (range.end() - range.start()).abs();
                        format_predict_time(epoch0, mark.value, span < 1800.0)
                    })
                    .y_axis_label("Residual"),
                state.unlock_fit_zoom,
            )
            .show(ui, |plot_ui| {
                plot_ui.hline(
                    HLine::new("", 0.0)
                        .color(tokens.border_strong.gamma_multiply(0.6))
                        .style(LineStyle::dotted_dense()),
                );
                for (seg_i, &(s, e)) in seg_ranges.iter().enumerate() {
                    let resid_pts: PlotPoints = sel_cand.times[s..e]
                        .iter()
                        .zip(sel_cand.measured[s..e].iter().zip(sel_cand.predicted[s..e].iter()))
                        .map(|(&t, (&m, &p))| [t, m - p])
                        .collect();
                    let r_name = if seg_i == 0 { "Residual (Meas - Pred)" } else { "" };
                    let r_line = Line::new(r_name, resid_pts).color(tokens.text_muted).width(1.4_f32);
                    plot_ui.line(r_line);
                }
            });
        });
    });
}

fn format_predict_time(epoch0: Option<f64>, t_sec: f64, include_seconds: bool) -> String {
    let dummy = StudioDataset {
        name: String::new(),
        source: String::new(),
        start_epoch_sec: epoch0,
        timestamps_sec: Vec::new(),
        vectors: Vec::new(),
        slices: Vec::new(),
        interpolations: Vec::new(),
        vector_lists: Vec::new(),
        next_edit_id: 0,
    };
    dummy.format_time(t_sec, include_seconds)
}

fn compute_avg_move(vals: &[f64]) -> f64 {
    if vals.len() < 2 {
        return 0.0;
    }
    let mut sum = 0.0;
    let mut cnt = 0usize;
    for w in vals.windows(2) {
        if w[0].is_finite() && w[1].is_finite() {
            sum += (w[1] - w[0]).abs();
            cnt += 1;
        }
    }
    if cnt > 0 { sum / (cnt as f64) } else { 0.0 }
}

fn format_var_picker_label(name: &str, desc: &str, units: &str) -> String {
    match (desc.is_empty(), units.is_empty()) {
        (true, true) => name.to_string(),
        (true, false) => format!("{} [{}]", name, units),
        (false, true) => format!("{} — {}", name, desc),
        (false, false) => format!("{} — {} [{}]", name, desc, units),
    }
}

fn candidate_visible(cand: &crate::project::CandidateModelResult, state: &CasesTabState) -> bool {
    let fam_ok = match cand.family {
        ModelFamily::Subspace => state.show_subspace,
        ModelFamily::Fir => state.show_fir,
        ModelFamily::Synthesized => true,
    };
    let con_ok = if cand.constrained {
        state.show_constrained
    } else {
        state.show_unconstrained
    };
    fam_ok && con_ok
}

fn r2_color(r2: f64, tokens: &ThemeTokens) -> egui::Color32 {
    if r2 > 0.85 {
        tokens.ok
    } else if r2 > 0.60 {
        tokens.warn
    } else {
        tokens.danger
    }
}
