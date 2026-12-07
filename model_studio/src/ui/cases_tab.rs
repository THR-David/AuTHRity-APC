// src/ui/cases_tab.rs
// DMCplus-style Controller Identification Cases Workbench:
//   • Select Datasets (automatically honoring Exclude/Include slices & non-destructive interpolations)
//   • Two clean variable lists: Dependents (Outputs / Y) & Independents (Inputs / U) — no MV/CV/DV overhead during modeling
//   • Optional collapsible Steady-State Gain Constraints matrix (blank = Free, number = exact K_ss, 0 = Exclude, + / - = Sign)
//   • Run Multi-TTSS Subspace (Hankel SVD, Auto or fixed order) + FIR in Unconstrained & Constrained sets
//   • Overlay all candidate step curves per Dependent × Independent cell (classic DMCplus comparison)
//   • Inspect Candidate Comparison Table, Measured vs. Predicted, Residuals, and Promote → Master (MV or DV)

use crate::project::{
    default_ttss_brackets, format_ttss_list, GainConstraint, ModelFamily, StudioProject,
};
use crate::sysid::run_identification_case;
use crate::theme::ThemeTokens;
use eframe::egui::{self, RichText};
use egui_extras::{Column, TableBuilder};
use egui_plot::{Legend, Line, LineStyle, Plot, PlotPoints};
use std::collections::HashMap;

pub struct CasesTabState {
    pub selected_case: usize,
    pub selected_result_cv: usize,
    pub show_tag_mapping: bool,
    pub show_constraints: bool,

    // Ribbon trigger flags
    pub pending_run: bool,
    pub pending_promote_all: bool,

    // Overlay visibility filters
    pub show_subspace: bool,
    pub show_fir: bool,
    pub show_unconstrained: bool,
    pub show_constrained: bool,
    pub show_master_overlay: bool,
    pub show_plot_legends: bool,
    pub unlock_fit_zoom: bool,
}

impl Default for CasesTabState {
    fn default() -> Self {
        Self {
            selected_case: 0,
            selected_result_cv: 0,
            show_tag_mapping: false,
            show_constraints: false,
            pending_run: false,
            pending_promote_all: false,
            show_subspace: true,
            show_fir: true,
            show_unconstrained: true,
            show_constrained: true,
            show_master_overlay: true,
            show_plot_legends: false,
            unlock_fit_zoom: false,
        }
    }
}

pub fn show(
    ui: &mut egui::Ui,
    project: &mut StudioProject,
    state: &mut CasesTabState,
    tokens: &ThemeTokens,
) {
    if project.cases.is_empty() {
        tokens.card_frame().show(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space(40.0);
                ui.label(
                    RichText::new("No Cases yet. Click '+ New' under Identification Cases in the Project Browser.")
                        .color(tokens.text_muted),
                );
                ui.add_space(40.0);
            });
        });
        return;
    }

    state.selected_case = state.selected_case.min(project.cases.len() - 1);
    let case_idx = state.selected_case;

    // --- Top Case Configuration Card (Full Width; Primary Run/Promote live in Contextual Ribbon) ---
    let mut trigger_run = std::mem::take(&mut state.pending_run);
    let mut promote_all = std::mem::take(&mut state.pending_promote_all);
    let master_tss = project.master.tss_minutes();

    tokens.card_block(ui, |ui| {
        let case = &mut project.cases[case_idx];

        ui.horizontal_wrapped(|ui| {
            tokens.section_micro_label(ui, "Identification Bank", tokens.accent_cases);
            ui.label(RichText::new("Case:").small().color(tokens.text_secondary));
            ui.add(egui::TextEdit::singleline(&mut case.name).desired_width(150.0));

            ui.separator();
            ui.checkbox(&mut case.run_unconstrained, "Unconstrained");
            let con_count = case.active_constraint_count();
            let con_lbl = if con_count > 0 {
                format!("Constrained ({})", con_count)
            } else {
                "Constrained (Gains)".to_string()
            };
            ui.checkbox(&mut case.run_constrained, con_lbl)
                .on_hover_text("Runs an additional constrained model bank whenever any Gain Constraints are entered below");

            ui.separator();
            if ui.small_button("Auto (Master TSS)").on_hover_text("Bracket 3 horizons around Master Model TSS").clicked() {
                let s = format_ttss_list(&default_ttss_brackets(master_tss));
                case.subspace_ttss_text = s.clone();
                case.fir_ttss_text = s;
            }
            if ui.small_button("45, 90, 120m").on_hover_text("Classic column TTSS horizons").clicked() {
                case.subspace_ttss_text = "45, 90, 120".to_string();
                case.fir_ttss_text = "45, 90, 120".to_string();
            }
        });

        ui.add_space(5.0);

        // Multi-TTSS Horizon Specifications (DMCplus style: e.g. 45, 90, 120 min)
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut case.run_subspace, RichText::new("Subspace TTSS (min):").strong().color(tokens.info));
            ui.add_enabled(
                case.run_subspace,
                egui::TextEdit::singleline(&mut case.subspace_ttss_text)
                    .hint_text("e.g. 45, 90, 120")
                    .desired_width(125.0),
            );

            ui.label(RichText::new("Order:").small().color(tokens.text_secondary));
            let order_label = match case.subspace_order {
                None => "Auto (SVD)".to_string(),
                Some(n) => format!("n = {}", n),
            };
            egui::ComboBox::from_id_salt(("subspace_order_combo", case_idx))
                .width(88.0)
                .selected_text(order_label)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut case.subspace_order, None, "Auto (SVD)");
                    for n in 1..=8 {
                        ui.selectable_value(&mut case.subspace_order, Some(n), format!("n = {}", n));
                    }
                });

            ui.separator();

            ui.checkbox(&mut case.run_fir, RichText::new("FIR TTSS (min):").strong().color(tokens.teal));
            ui.add_enabled(
                case.run_fir,
                egui::TextEdit::singleline(&mut case.fir_ttss_text)
                    .hint_text("e.g. 45, 90, 120")
                    .desired_width(125.0),
            );
            ui.label(RichText::new("λ:").small().color(tokens.text_secondary));
            ui.add_enabled(
                case.run_fir,
                egui::DragValue::new(&mut case.fir_smoothness).speed(0.1).range(0.01..=500.0),
            );
        });

        ui.add_space(4.0);
        ui.label(RichText::new(&case.last_status).small().color(tokens.ok));
    });
    let _ = &mut trigger_run;
    let _ = &mut promote_all;

    if trigger_run {
        let res = run_identification_case(&project.cases[case_idx], &project.master, &project.datasets);
        let case = &mut project.cases[case_idx];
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
                state.selected_result_cv = 0;
            }
            Err(e) => {
                case.last_status = format!("Identification error: {}", e);
            }
        }
    }

    if promote_all {
        let case_name = project.cases[case_idx].name.clone();
        let banks_clone = project.cases[case_idx].results.clone();
        let mut count = 0usize;
        for bank in &banks_clone {
            if let Some(cand) = bank.candidates.get(bank.selected_candidate) {
                for curve in &cand.curves {
                    project.promote_curve_to_master_by_name(&case_name, &cand.label, cand.r2, &bank.cv_name, curve, None);
                    count += 1;
                }
            }
        }
        project.cases[case_idx].last_status =
            format!("Promoted {} curve(s) from selected candidates in '{}' → Master Model.", count, case_name);
    }

    ui.add_space(8.0);

    egui::ScrollArea::vertical().show(ui, |ui| {
        // --- 1. Source Dataset Picker ---
        tokens.card_block(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                tokens.section_micro_label(ui, "Source Datasets (Slices & Interpolations Applied)", tokens.accent_datasets);
                if project.datasets.is_empty() {
                    ui.label(
                        RichText::new("No datasets in project yet — import one in Datasets first.")
                            .color(tokens.danger),
                    );
                } else {
                    let case = &mut project.cases[case_idx];
                    for (d_i, ds) in project.datasets.iter().enumerate() {
                        let mut selected = case.dataset_indices.contains(&d_i);
                        let label = format!("{} ({} rows, {} slices)", ds.name, ds.row_count(), ds.slices.len());
                        if ui.checkbox(&mut selected, label).changed() {
                            if selected {
                                if !case.dataset_indices.contains(&d_i) {
                                    case.dataset_indices.push(d_i);
                                }
                            } else {
                                case.dataset_indices.retain(|&x| x != d_i);
                            }
                        }
                    }
                }
            });
        });

        ui.add_space(6.0);

        // --- 1b. Two Clean Variable Lists: Dependents (Outputs / Y) & Independents (Inputs / U) ---
        let mut vec_meta: HashMap<String, (String, String)> = HashMap::new();
        let avail_vectors: Vec<(String, String, String)> = {
            let mut seen = std::collections::HashSet::new();
            let mut out = Vec::new();
            for &di in &project.cases[case_idx].dataset_indices {
                if let Some(ds) = project.datasets.get(di) {
                    for v in &ds.vectors {
                        if seen.insert(v.name.clone()) {
                            vec_meta.insert(v.name.clone(), (v.description.clone(), v.units.clone()));
                            out.push((v.name.clone(), v.description.clone(), v.units.clone()));
                        }
                    }
                }
            }
            out
        };
        let avail_folders: Vec<(String, Vec<String>)> = {
            let mut out = Vec::new();
            for &di in &project.cases[case_idx].dataset_indices {
                if let Some(ds) = project.datasets.get(di) {
                    for l in &ds.vector_lists {
                        out.push((format!("{}: {}", ds.name, l.name), l.vector_names.clone()));
                    }
                }
            }
            out
        };

        tokens.card_block(ui, |ui| {
            let case = &mut project.cases[case_idx];
            let mut rm_dep: Option<usize> = None;
            let mut rm_ind: Option<usize> = None;

            ui.columns(2, |cols| {
                // LEFT COLUMN: Dependents (Outputs / Y)
                cols[0].vertical(|ui| {
                    ui.horizontal_wrapped(|ui| {
                        tokens.section_micro_label(
                            ui,
                            &format!("Dependents (Outputs · {})", case.dependents.len()),
                            tokens.accent_cases,
                        );
                        egui::ComboBox::from_id_salt(("case_add_dep", case_idx))
                            .width(138.0)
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
                                .width(118.0)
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
                            RichText::new("Empty — add Dependent vectors or load a folder above.")
                                .small()
                                .color(tokens.text_muted),
                        );
                    } else {
                        for (i, dep_name) in case.dependents.iter().enumerate() {
                            let (desc, units) = vec_meta
                                .get(dep_name)
                                .map(|(d, u)| (d.as_str(), u.as_str()))
                                .unwrap_or(("", ""));
                            ui.horizontal(|ui| {
                                ui.checkbox(
                                    &mut case.active_dependents[i],
                                    RichText::new(dep_name).strong().color(tokens.text_primary),
                                );
                                if !units.is_empty() {
                                    ui.label(RichText::new(format!("[{}]", units)).small().color(tokens.text_muted));
                                }
                                if !desc.is_empty() {
                                    ui.label(RichText::new(desc).small().color(tokens.text_secondary));
                                }
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    if ui.small_button("×").on_hover_text("Remove Dependent").clicked() {
                                        rm_dep = Some(i);
                                    }
                                });
                            });
                        }
                    }
                });

                // RIGHT COLUMN: Independents (Inputs / U)
                cols[1].vertical(|ui| {
                    ui.horizontal_wrapped(|ui| {
                        tokens.section_micro_label(
                            ui,
                            &format!("Independents (Inputs · {})", case.independents.len()),
                            tokens.info,
                        );
                        egui::ComboBox::from_id_salt(("case_add_ind", case_idx))
                            .width(142.0)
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
                                .width(118.0)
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
                            RichText::new("Empty — add Independent vectors or load a folder above.")
                                .small()
                                .color(tokens.text_muted),
                        );
                    } else {
                        for (j, ind_name) in case.independents.iter().enumerate() {
                            let (desc, units) = vec_meta
                                .get(ind_name)
                                .map(|(d, u)| (d.as_str(), u.as_str()))
                                .unwrap_or(("", ""));
                            ui.horizontal(|ui| {
                                ui.checkbox(
                                    &mut case.active_independents[j],
                                    RichText::new(ind_name).strong().color(tokens.info),
                                );
                                if !units.is_empty() {
                                    ui.label(RichText::new(format!("[{}]", units)).small().color(tokens.text_muted));
                                }
                                if !desc.is_empty() {
                                    ui.label(RichText::new(desc).small().color(tokens.text_secondary));
                                }
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    if ui.small_button("×").on_hover_text("Remove Independent").clicked() {
                                        rm_ind = Some(j);
                                    }
                                });
                            });
                        }
                    }
                });
            });

            if let Some(i) = rm_dep {
                case.remove_dependent(i);
            }
            if let Some(j) = rm_ind {
                case.remove_independent(j);
            }
        });

        // Optional Tag-to-Vector Mapping Override Panel
        if state.show_tag_mapping {
            ui.add_space(6.0);
            tokens.card_block(ui, |ui| {
                tokens.section_micro_label(
                    ui,
                    "Variable → Dataset Vector Override (blank = exact name match)",
                    tokens.info,
                );
                ui.add_space(4.0);
                let case = &mut project.cases[case_idx];
                egui::Grid::new("tag_map_grid").num_columns(4).spacing([8.0, 4.0]).show(ui, |ui| {
                    for dep in &case.dependents.clone() {
                        ui.label(format!("Dep {}", dep));
                        let entry = case.tag_to_vector.entry(dep.clone()).or_default();
                        ui.add(egui::TextEdit::singleline(entry).hint_text(dep).desired_width(140.0));
                        ui.end_row();
                    }
                    for ind in &case.independents.clone() {
                        ui.label(format!("Ind {}", ind));
                        let entry = case.tag_to_vector.entry(ind.clone()).or_default();
                        ui.add(egui::TextEdit::singleline(entry).hint_text(ind).desired_width(140.0));
                        ui.end_row();
                    }
                });
            });
        }

        ui.add_space(6.0);

        // --- 2. Optional Collapsible Steady-State Gain Constraints ---
        tokens.card_block(ui, |ui| {
            let case = &mut project.cases[case_idx];
            let active_con = case.active_constraint_count();

            ui.horizontal_wrapped(|ui| {
                let arrow = if state.show_constraints { "▾" } else { "▸" };
                if ui
                    .button(
                        RichText::new(format!("{} Gain Constraints (Optional)", arrow))
                            .strong()
                            .color(if active_con > 0 { tokens.warn } else { tokens.text_primary }),
                    )
                    .clicked()
                {
                    state.show_constraints = !state.show_constraints;
                }
                if active_con > 0 {
                    tokens.kpi_pill(ui, "CONSTRAINED", &format!("{} cell(s)", active_con), tokens.warn);
                    if ui.small_button("Clear All").clicked() {
                        case.clear_gain_constraints();
                    }
                } else {
                    ui.label(
                        RichText::new("All relationships free — expand to fix a known steady-state gain or enter 0 to exclude.")
                            .small()
                            .color(tokens.text_muted),
                    );
                }
            });

            if state.show_constraints {
                ui.add_space(6.0);
                if case.dependents.is_empty() || case.independents.is_empty() {
                    ui.label(
                        RichText::new("Add at least one Dependent and one Independent above to configure gain constraints.")
                            .small()
                            .color(tokens.text_muted),
                    );
                } else {
                    ui.label(
                        RichText::new("Leave blank = free fit  ·  Number (e.g. 1.25 or -0.4) = fixed steady-state gain K_ss  ·  0 = exclude relationship  ·  + / - = sign")
                            .small()
                            .color(tokens.text_muted),
                    );
                    ui.add_space(4.0);
                    egui::ScrollArea::horizontal()
                        .id_salt(("gain_constraints_scroll", case_idx))
                        .show(ui, |ui| {
                            egui::Grid::new(("case_gain_constraints_grid", case_idx))
                                .striped(true)
                                .spacing([8.0, 4.0])
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new("Dependent \\ Independent")
                                            .small()
                                            .strong()
                                            .color(tokens.text_muted),
                                    );
                                    for (j, ind_name) in case.independents.iter().enumerate() {
                                        let col = if case.active_independents[j] {
                                            tokens.info
                                        } else {
                                            tokens.text_muted
                                        };
                                        ui.label(RichText::new(ind_name).small().strong().color(col));
                                    }
                                    ui.end_row();

                                    for (i, dep_name) in case.dependents.iter().enumerate() {
                                        let row_col = if case.active_dependents[i] {
                                            tokens.text_primary
                                        } else {
                                            tokens.text_muted
                                        };
                                        ui.label(RichText::new(dep_name).small().strong().color(row_col));

                                        for j in 0..case.independents.len() {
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
                                                    .desired_width(68.0)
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
            }
        });

        ui.add_space(8.0);

        // --- 3. Multi-TTSS Model Bank Comparison & Overlaid Step Curves ---
        if !project.cases[case_idx].results.is_empty() {
            let results_len = project.cases[case_idx].results.len();
            state.selected_result_cv = state.selected_result_cv.min(results_len - 1);
            let sel_cv_slot = state.selected_result_cv;

            let mut promote_selected_cv = false;
            let mut sync_master_p_to: Option<usize> = None;
            let mut single_cell_promote: Option<(usize, Option<bool>)> = None;

            tokens.card_block(ui, |ui| {
                // Dependent selector + overlay filter bar
                ui.horizontal_wrapped(|ui| {
                    tokens.section_micro_label(ui, "Inspect Dependent Bank", tokens.ok);
                    for (r_i, b) in project.cases[case_idx].results.iter().enumerate() {
                        let best_r2 = b.candidates.get(b.selected_candidate).map(|c| c.r2).unwrap_or(0.0);
                        let r2_col = r2_color(best_r2, tokens);
                        ui.selectable_value(
                            &mut state.selected_result_cv,
                            r_i,
                            RichText::new(format!("{} (R²={:.3})", b.cv_name, best_r2)).color(r2_col),
                        );
                    }
                    ui.separator();
                    ui.label(RichText::new("OVERLAY:").size(10.0).strong().color(tokens.text_muted));
                    ui.checkbox(&mut state.show_subspace, "Subspace");
                    ui.checkbox(&mut state.show_fir, "FIR");
                    ui.checkbox(&mut state.show_unconstrained, "Unc");
                    ui.checkbox(&mut state.show_constrained, "Con");
                    ui.checkbox(&mut state.show_master_overlay, "Master");
                    ui.checkbox(&mut state.show_plot_legends, "Legends");
                });

                ui.add_space(6.0);

                // Candidate Model Comparison Table
                let bank = &mut project.cases[case_idx].results[sel_cv_slot];
                bank.selected_candidate = bank.selected_candidate.min(bank.candidates.len().saturating_sub(1));
                let active_cand_idx = bank.selected_candidate;
                let input_names: Vec<String> = bank
                    .candidates
                    .first()
                    .map(|c| c.curves.iter().map(|cv| cv.input_name.clone()).collect())
                    .unwrap_or_default();

                tokens.subcard_frame().show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        tokens.section_micro_label(ui, "Candidate Model Comparison (Click a Model to Highlight & Promote)", tokens.info);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if let Some(sel) = bank.candidates.get(bank.selected_candidate) {
                                if tokens
                                    .accent_button(ui, "⬆ Promote Selected CV Model → Master", tokens.accent_cases)
                                    .clicked()
                                {
                                    promote_selected_cv = true;
                                }
                                if sel.horizon_steps != project.master.prediction_horizon
                                    && ui
                                        .button(format!("Sync Master P = {}", sel.horizon_steps))
                                        .on_hover_text("Update Master Model prediction horizon P to match this candidate's TTSS")
                                        .clicked()
                                {
                                    sync_master_p_to = Some(sel.horizon_steps);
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
                        .column(Column::initial(195.0)) // Swatch + Model label
                        .column(Column::initial(55.0))  // TTSS
                        .column(Column::initial(48.0))  // Mode (Unc/Con)
                        .column(Column::initial(44.0))  // Order
                        .column(Column::initial(62.0))  // R²
                        .column(Column::initial(64.0)); // RMSE
                    for _ in &input_names {
                        tb = tb.column(Column::initial(78.0));
                    }

                    tb.header(22.0, |mut h| {
                        for title in ["Candidate Model", "TTSS", "Set", "Order", "R²", "RMSE"] {
                            h.col(|ui| {
                                ui.label(RichText::new(title).small().strong().color(tokens.text_secondary));
                            });
                        }
                        for in_name in &input_names {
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
                                    ui.label(format!("{:.1}m", cand.ttss_min));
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
                                for curve in &cand.curves {
                                    row.col(|ui| {
                                        let gcol = if curve.steady_state_gain >= 0.0 { tokens.ok } else { tokens.danger };
                                        ui.label(RichText::new(format!("{:+.3}", curve.steady_state_gain)).color(gcol));
                                    });
                                }
                            });
                        }
                    });
                });

                ui.add_space(10.0);

                // --- Per-Input Overlaid Step Curve Grid (DMCplus Multi-Model Overlay!) ---
                let bank_ro = &project.cases[case_idx].results[sel_cv_slot];
                let sel_cand = &bank_ro.candidates[bank_ro.selected_candidate];
                let ts = project.master.sample_time.max(0.1);
                let master_mv_curves = project.master.active_mv_curves();
                let master_dv_curves = project.master.active_dv_curves();
                let palette = tokens.plot_palette();

                tokens.section_micro_label(
                    ui,
                    &format!(
                        "Overlaid Step Responses — Highlighted: {}  (Thick Solid = Selected · Dashed = Unconstrained · Gray = Master)",
                        sel_cand.label
                    ),
                    tokens.accent_master,
                );
                ui.add_space(5.0);

                let n_inputs = sel_cand.curves.len();
                let avail_w = ui.available_width().max(320.0);
                let cols = ((avail_w / 320.0).floor() as usize).clamp(1, 3).min(n_inputs.max(1));
                let gap = 8.0;
                let card_outer_w = ((avail_w - gap * ((cols.saturating_sub(1)) as f32)) / (cols as f32)).max(240.0);
                let plot_w = (card_outer_w - 20.0).max(200.0);

                egui::Grid::new(("case_overlay_grid", case_idx, bank_ro.cv_idx, cols))
                    .spacing([gap, gap])
                    .show(ui, |ui| {
                        for (in_i, sel_curve) in sel_cand.curves.iter().enumerate() {
                            tokens.subcard_frame().show(ui, |ui| {
                                ui.set_width(plot_w);
                                ui.vertical(|ui| {
                                    ui.horizontal(|ui| {
                                        let gcol = if sel_curve.steady_state_gain >= 0.0 {
                                            tokens.ok
                                        } else {
                                            tokens.danger
                                        };
                                        let badge = sel_curve.constraint.badge();
                                        let hdr = if badge.is_empty() {
                                            format!("← {}  K={:+.3}", sel_curve.input_name, sel_curve.steady_state_gain)
                                        } else {
                                            format!(
                                                "← {} [{}]  K={:+.3}",
                                                sel_curve.input_name, badge, sel_curve.steady_state_gain
                                            )
                                        };
                                        ui.label(RichText::new(hdr).strong().color(gcol));
                                        let in_master_mv = project.master.mvs.iter().any(|m| m.name == sel_curve.input_name);
                                        let in_master_dv = project.master.dvs.iter().any(|d| d.name == sel_curve.input_name);
                                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                            if in_master_mv || in_master_dv {
                                                let lbl = if in_master_dv { "Promote (DV)" } else { "Promote (MV)" };
                                                if ui.small_button(lbl).clicked() {
                                                    single_cell_promote = Some((in_i, None));
                                                }
                                            } else {
                                                if ui
                                                    .small_button("→ DV")
                                                    .on_hover_text("Promote this curve to Master Model as a Disturbance Variable (DV)")
                                                    .clicked()
                                                {
                                                    single_cell_promote = Some((in_i, Some(true)));
                                                }
                                                if ui
                                                    .small_button("→ MV")
                                                    .on_hover_text("Promote this curve to Master Model as a Manipulated Variable (MV)")
                                                    .clicked()
                                                {
                                                    single_cell_promote = Some((in_i, Some(false)));
                                                }
                                            }
                                        });
                                    });
                                    ui.add_space(3.0);

                                    let existing_curve: Option<&Vec<f64>> = {
                                        let m_cv = project.master.cvs.iter().position(|c| c.name == bank_ro.cv_name);
                                        m_cv.and_then(|ci| {
                                            project
                                                .master
                                                .mvs
                                                .iter()
                                                .position(|m| m.name == sel_curve.input_name)
                                                .and_then(|mj| master_mv_curves.get(ci).and_then(|r| r.get(mj)))
                                                .or_else(|| {
                                                    project
                                                        .master
                                                        .dvs
                                                        .iter()
                                                        .position(|d| d.name == sel_curve.input_name)
                                                        .and_then(|md| master_dv_curves.get(ci).and_then(|r| r.get(md)))
                                                })
                                        })
                                    };

                                    let mut plot = crate::ui::configure_plot(
                                        Plot::new(("case_overlay_step", case_idx, bank_ro.cv_idx, in_i))
                                            .height(185.0)
                                            .width(plot_w)
                                            .x_axis_label("Time (min)"),
                                        false,
                                    );
                                    if state.show_plot_legends {
                                        plot = plot.legend(Legend::default());
                                    }

                                    plot.show(ui, |plot_ui| {
                                        // 1. Current Master reference curve
                                        if state.show_master_overlay {
                                            if let Some(ex) = existing_curve {
                                                let ex_pts: PlotPoints = ex
                                                    .iter()
                                                    .enumerate()
                                                    .map(|(t, &v)| [(((t + 1) as f64) * ts) / 60.0, v])
                                                    .collect();
                                                plot_ui.line(
                                                    Line::new(ex_pts)
                                                        .color(tokens.text_muted)
                                                        .style(LineStyle::dotted_dense())
                                                        .width(1.6)
                                                        .name("Master"),
                                                );
                                            }
                                        }

                                        // 2. All non-selected visible candidates in the bank
                                        for (c_idx, cand) in bank_ro.candidates.iter().enumerate() {
                                            if c_idx == active_cand_idx {
                                                continue;
                                            }
                                            if !candidate_visible(cand, state) {
                                                continue;
                                            }
                                            let Some(curve) = cand.curves.get(in_i) else { continue; };
                                            let pts: PlotPoints = curve
                                                .step_curve
                                                .iter()
                                                .enumerate()
                                                .map(|(t, &v)| [(((t + 1) as f64) * ts) / 60.0, v])
                                                .collect();
                                            let col = palette[c_idx % palette.len()].gamma_multiply(0.85);
                                            let mut line = Line::new(pts).color(col).width(1.5).name(&cand.label);
                                            if !cand.constrained {
                                                line = line.style(LineStyle::dashed_dense());
                                            }
                                            plot_ui.line(line);
                                        }

                                        // 3. Draw the currently selected candidate on top (extra crisp & bold)
                                        let sel_pts: PlotPoints = sel_curve
                                            .step_curve
                                            .iter()
                                            .enumerate()
                                            .map(|(t, &v)| [(((t + 1) as f64) * ts) / 60.0, v])
                                            .collect();
                                        let sel_col = match sel_cand.family {
                                            ModelFamily::Subspace => tokens.info,
                                            ModelFamily::Fir => tokens.ok,
                                        };
                                        plot_ui.line(
                                            Line::new(sel_pts)
                                                .color(sel_col)
                                                .width(2.8)
                                                .name(format!("★ {}", sel_cand.label)),
                                        );
                                    });
                                });
                            });

                            if (in_i + 1) % cols == 0 {
                                ui.end_row();
                            }
                        }
                    });

                ui.add_space(10.0);

                // --- Time-Series Validation Fit & Residuals for Selected Candidate ---
                ui.horizontal_wrapped(|ui| {
                    tokens.section_micro_label(
                        ui,
                        &format!("Time-Series Validation Fit — {}", sel_cand.label),
                        tokens.ok,
                    );
                    tokens.kpi_pill(ui, "R²", &format!("{:.4}", sel_cand.r2), r2_color(sel_cand.r2, tokens));
                    tokens.kpi_pill(ui, "RMSE", &format!("{:.4}", sel_cand.rmse), tokens.text_secondary);
                    tokens.kpi_pill(ui, "SAMPLES", &sel_cand.n_samples.to_string(), tokens.text_muted);
                    ui.toggle_value(&mut state.unlock_fit_zoom, "Unlock Zoom/Pan")
                        .on_hover_text("Locked by default so plots auto-fit and page scrolling stays smooth");
                });
                ui.add_space(4.0);

                let meas_pts: PlotPoints = sel_cand.times.iter().zip(sel_cand.measured.iter()).map(|(&t, &y)| [t, y]).collect();
                let pred_pts: PlotPoints = sel_cand.times.iter().zip(sel_cand.predicted.iter()).map(|(&t, &y)| [t, y]).collect();
                let resid_pts: PlotPoints = sel_cand
                    .times
                    .iter()
                    .zip(sel_cand.measured.iter().zip(sel_cand.predicted.iter()))
                    .map(|(&t, (&m, &p))| [t, m - p])
                    .collect();

                crate::ui::configure_plot(
                    Plot::new(("case_fit_plot", case_idx, bank_ro.cv_idx))
                        .height(190.0)
                        .link_axis("case_fit_x", [true, false])
                        .legend(Legend::default())
                        .x_axis_label("Time (s)"),
                    state.unlock_fit_zoom,
                )
                .show(ui, |plot_ui| {
                    plot_ui.line(Line::new(meas_pts).color(tokens.ok).width(1.8).name("Measured"));
                    plot_ui.line(Line::new(pred_pts).color(tokens.pink).width(2.2).name(&sel_cand.label));
                });

                crate::ui::configure_plot(
                    Plot::new(("case_resid_plot", case_idx, bank_ro.cv_idx))
                        .height(90.0)
                        .link_axis("case_fit_x", [true, false])
                        .legend(Legend::default())
                        .x_axis_label("Time (s)")
                        .y_axis_label("Residual"),
                    state.unlock_fit_zoom,
                )
                .show(ui, |plot_ui| {
                    plot_ui.line(Line::new(resid_pts).color(tokens.text_muted).width(1.4).name("Residual (Meas - Pred)"));
                });
            });

            // Apply deferred mutations after immutable borrows of `project.cases` finish
            if let Some(new_p) = sync_master_p_to {
                project.master.prediction_horizon = new_p.clamp(5, 240);
                project.sync_all();
                project.cases[case_idx].last_status =
                    format!("Synced Master Model prediction horizon P = {} steps.", project.master.prediction_horizon);
            }

            if promote_selected_cv {
                let case_name = project.cases[case_idx].name.clone();
                let bank = project.cases[case_idx].results[sel_cv_slot].clone();
                if let Some(cand) = bank.candidates.get(bank.selected_candidate) {
                    for curve in &cand.curves {
                        project.promote_curve_to_master_by_name(&case_name, &cand.label, cand.r2, &bank.cv_name, curve, None);
                    }
                    project.cases[case_idx].last_status = format!(
                        "Promoted {} ({} curves) from '{}' → Master Model.",
                        bank.cv_name,
                        cand.curves.len(),
                        cand.label
                    );
                }
            }

            if let Some((in_i, as_dv)) = single_cell_promote {
                let case_name = project.cases[case_idx].name.clone();
                let bank = project.cases[case_idx].results[sel_cv_slot].clone();
                if let Some(cand) = bank.candidates.get(bank.selected_candidate) {
                    if let Some(curve) = cand.curves.get(in_i) {
                        project.promote_curve_to_master_by_name(
                            &case_name,
                            &cand.label,
                            cand.r2,
                            &bank.cv_name,
                            curve,
                            as_dv,
                        );
                        project.cases[case_idx].last_status = format!(
                            "Promoted {} ← {} ({}) → Master Model.",
                            bank.cv_name, curve.input_name, cand.label
                        );
                    }
                }
            }
        }
    });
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
