// src/ui/convoluted_tab.rs
// Convoluted Case Workbench (Model Synthesis & Cascade Convolution):
//   • Synthesis — Quick Cascade Builder (All A_i -> B * B -> C), editable Recipe Table
//                 (Convolve & Linear Combine), and Inputs × Outputs Synthesized Step-Response Matrix
//                 with Master & Source Curve overlays and Promote -> Master.
//   • Predict   — Reuses Cases Predict tab to validate synthesized curves against real plant datasets.

use crate::icons::Icon;
use crate::project::{
    AvailableCurveInfo, ConvolutionRecipe, CurveSourceRef, StudioProject, SynthesisOp,
};
use crate::sysid::run_convoluted_case;
use crate::theme::ThemeTokens;
use crate::ui::cases_tab::{CaseSubTab, CasesTabState};
use crate::ui::help::{card_help_button, HelpTopic};
use crate::ui::num_f64;
use eframe::egui::{self, RichText};
use egui_plot::{HLine, Legend, Line, LineStyle, Plot, PlotBounds, PlotPoints};
use std::collections::{BTreeSet, HashMap};

/// UI-only state for the Quick Cascade Chain Builder inside a Convoluted Case.
#[derive(Default)]
pub struct ConvolutedUiState {
    pub up_source: String,   // "" = Master, or Case name
    pub down_source: String, // "" = Master, or Case name
    pub through_b: String,
    pub target_c: String,
    pub cascade_scale: f64,
    pub show_source_curves: bool,
    initialized: bool,
}

impl ConvolutedUiState {
    fn ensure_init(&mut self) {
        if !self.initialized {
            self.cascade_scale = 1.0;
            self.show_source_curves = false;
            self.initialized = true;
        }
    }
}

pub fn show(
    ui: &mut egui::Ui,
    project: &mut StudioProject,
    case_idx: usize,
    state: &mut CasesTabState,
    curve_clipboard: &mut Option<crate::ui::matrix::CurveClipboard>,
    tokens: &ThemeTokens,
    trigger_run: bool,
    promote_all: bool,
) {
    state.conv_ui.ensure_init();
    let case_folders_snapshot = project.ctrl().case_folders.clone();
    let ds_names: Vec<String> = project.datasets.iter().map(|d| d.name.clone()).collect();
    let (master_p, master_ts, master_ttss) = {
        let m = &project.ctrl().master;
        (m.prediction_horizon, m.sample_time, m.tss_minutes())
    };

    // --- Top Clean Single-Row Convoluted Case Strip ---
    tokens.subcard_block(ui, |ui| {
        let case = &mut project.ctrl_mut().cases[case_idx];

        ui.horizontal_wrapped(|ui| {
            tokens.section_micro_label(ui, "Convoluted Case", tokens.teal);
            ui.add(egui::TextEdit::singleline(&mut case.name).desired_width(160.0));

            if !case_folders_snapshot.is_empty() || !case.folder.is_empty() {
                ui.label(RichText::new("Folder:").small().color(tokens.text_secondary));
                let cur_folder = if case.folder.is_empty() {
                    "(Root)"
                } else {
                    case.folder.as_str()
                };
                egui::ComboBox::from_id_salt(("conv_folder_combo", case_idx))
                    .width(120.0)
                    .selected_text(cur_folder)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut case.folder, String::new(), "(Root)");
                        for f in &case_folders_snapshot {
                            ui.selectable_value(&mut case.folder, f.clone(), f);
                        }
                    });
            }

            if !ds_names.is_empty() {
                ui.separator();
                ui.label(RichText::new("Validate on:").small().color(tokens.text_secondary));
                let cur_ds_idx = case.dataset_indices.first().copied();
                let cur_ds_lbl = cur_ds_idx
                    .and_then(|i| ds_names.get(i))
                    .map(|s| s.as_str())
                    .unwrap_or("(None — curves only)");
                egui::ComboBox::from_id_salt(("conv_ds_combo", case_idx))
                    .width(170.0)
                    .selected_text(cur_ds_lbl)
                    .show_ui(ui, |ui| {
                        if ui.selectable_label(cur_ds_idx.is_none(), "(None — curves only)").clicked() {
                            case.dataset_indices.clear();
                        }
                        for (di, dname) in ds_names.iter().enumerate() {
                            if ui.selectable_label(cur_ds_idx == Some(di), dname).clicked() {
                                case.dataset_indices = vec![di];
                            }
                        }
                    });
            }

            ui.separator();
            let active_rec = case.synthesis_recipes.iter().filter(|r| r.enabled).count();
            let total_curves: usize = case
                .results
                .iter()
                .filter_map(|b| b.candidates.get(b.selected_candidate))
                .map(|c| c.curves.len())
                .sum();
            tokens.kpi_pill(
                ui,
                "RECIPES",
                &format!("{}/{}", active_rec, case.synthesis_recipes.len()),
                tokens.teal,
            );
            tokens.kpi_pill(
                ui,
                "GRID",
                &format!("{:.0}m ({} × {:.0}s)", master_ttss, master_p, master_ts),
                tokens.info,
            );
            if total_curves > 0 {
                tokens.kpi_pill(ui, "SYNTHESIZED", &format!("{} curves", total_curves), tokens.ok);
            }

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                card_help_button(ui, HelpTopic::ConvolutedCase, tokens, tokens.teal);
                ui.label(RichText::new(&case.last_status).small().color(tokens.text_secondary));
            });
        });
    });

    let mut run_now = trigger_run;

    if promote_all {
        let case_name = project.ctrl().cases[case_idx].name.clone();
        let banks_clone = project.ctrl().cases[case_idx].results.clone();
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
                "Promoted {} synthesized curve(s) -> Master Model ({} locked skipped).",
                count, skipped_locked
            )
        } else {
            format!("Promoted {} synthesized curve(s) -> Master Model.", count)
        };
    }

    ui.add_space(8.0);

    match state.sub_tab {
        CaseSubTab::Predict => {
            let mut run_from_empty = false;
            crate::ui::cases_tab::show_predict_subtab_pub(
                ui,
                project,
                case_idx,
                state,
                tokens,
                &mut run_from_empty,
            );
            if run_from_empty {
                run_now = true;
            }
        }
        _ => {
            show_synthesis_subtab(ui, project, case_idx, state, curve_clipboard, tokens, &mut run_now);
        }
    }

    if run_now {
        execute_convoluted_case(project, case_idx, state);
    }
}

fn execute_convoluted_case(
    project: &mut StudioProject,
    case_idx: usize,
    state: &mut CasesTabState,
) {
    match run_convoluted_case(project, case_idx) {
        Ok(banks) => {
            let total_curves: usize = banks
                .iter()
                .filter_map(|b| b.candidates.first())
                .map(|c| c.curves.len())
                .sum();
            let validated_cnt = banks
                .iter()
                .filter(|b| b.candidates.first().map(|c| c.n_samples > 0).unwrap_or(false))
                .count();
            let case = &mut project.ctrl_mut().cases[case_idx];
            case.last_status = if validated_cnt > 0 {
                format!(
                    "Synthesized {} curve(s) across {} output(s) ({} validated on Dataset).",
                    total_curves,
                    banks.len(),
                    validated_cnt
                )
            } else {
                format!(
                    "Synthesized {} curve(s) across {} output(s).",
                    total_curves,
                    banks.len()
                )
            };
            case.results = banks;
            state.selected_result_cv = 0;
        }
        Err(e) => {
            project.ctrl_mut().cases[case_idx].last_status = format!("Synthesis error: {}", e);
        }
    }
}

fn show_synthesis_subtab(
    ui: &mut egui::Ui,
    project: &mut StudioProject,
    case_idx: usize,
    state: &mut CasesTabState,
    curve_clipboard: &mut Option<crate::ui::matrix::CurveClipboard>,
    tokens: &ThemeTokens,
    run_now: &mut bool,
) {
    // Snapshot all available source curves from Master Model + all other Cases in this controller
    let avail_curves: Vec<AvailableCurveInfo> = project.ctrl().list_available_curves(Some(case_idx));
    let mut source_names: Vec<String> = vec![String::new()]; // "" = Master Model
    {
        let mut seen = BTreeSet::new();
        seen.insert(String::new());
        for c in &avail_curves {
            if seen.insert(c.source.case_name.clone()) {
                source_names.push(c.source.case_name.clone());
            }
        }
    }

    let source_display = |name: &str| -> String {
        if name.is_empty() {
            "Master Model".to_string()
        } else {
            format!("Case: {}", name)
        }
    };

    // Quick lookup by CurveSourceRef for live gain preview
    let avail_lookup: HashMap<(&str, &str, &str), &AvailableCurveInfo> = avail_curves
        .iter()
        .map(|c| {
            (
                (
                    c.source.case_name.as_str(),
                    c.source.input_name.as_str(),
                    c.source.output_name.as_str(),
                ),
                c,
            )
        })
        .collect();

    let mut promote_col_cv: Option<usize> = None;
    let mut single_cell_promote: Option<(usize, String, Option<bool>)> = None;
    let mut copy_cell_req: Option<(usize, String)> = None;

    egui::ScrollArea::vertical()
        .id_salt(("conv_main_scroll", case_idx))
        .show(ui, |ui| {
            if avail_curves.is_empty() {
                tokens.card_block(ui, |ui| {
                    ui.label(
                        RichText::new("No source curves available yet in this Controller.")
                            .strong()
                            .color(tokens.warn),
                    );
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(
                            "Run at least one Identification Case (or populate the Master Model) first, then synthesize cascade convolutions (A -> B * B -> C) or linear combinations (a*S1 + b*S2) here.",
                        )
                        .small()
                        .color(tokens.text_secondary),
                    );
                });
                return;
            }

            // =====================================================================
            // 1. QUICK CASCADE CHAIN BUILDER (All A_i -> B * B -> C in one click)
            // =====================================================================
            tokens.subcard_block(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    tokens.section_micro_label(ui, "Quick Cascade Chain", tokens.teal);
                    ui.label(
                        RichText::new("Add all upstream inputs A_i -> B convolved with B -> C:")
                            .small()
                            .color(tokens.text_secondary),
                    );
                });
                ui.add_space(4.0);

                // Ensure valid source selections
                if !source_names.contains(&state.conv_ui.up_source) {
                    state.conv_ui.up_source = source_names[0].clone();
                }
                if !source_names.contains(&state.conv_ui.down_source) {
                    state.conv_ui.down_source = source_names[0].clone();
                }

                // Candidate intermediate B variables: outputs of `up_source`
                let up_outputs: Vec<String> = {
                    let mut set = BTreeSet::new();
                    for c in &avail_curves {
                        if c.source.case_name == state.conv_ui.up_source {
                            set.insert(c.source.output_name.clone());
                        }
                    }
                    set.into_iter().collect()
                };
                // Inputs present in `down_source` (for highlighting true bridge variables!)
                let down_inputs: BTreeSet<String> = avail_curves
                    .iter()
                    .filter(|c| c.source.case_name == state.conv_ui.down_source)
                    .map(|c| c.source.input_name.clone())
                    .collect();

                if !up_outputs.contains(&state.conv_ui.through_b) {
                    // Prefer an output that also exists as a downstream input!
                    state.conv_ui.through_b = up_outputs
                        .iter()
                        .find(|b| down_inputs.contains(*b))
                        .or_else(|| up_outputs.first())
                        .cloned()
                        .unwrap_or_default();
                }

                // Target outputs C driven by `through_b` in `down_source`
                let down_outputs_for_b: Vec<String> = {
                    let mut set = BTreeSet::new();
                    for c in &avail_curves {
                        if c.source.case_name == state.conv_ui.down_source
                            && c.source.input_name == state.conv_ui.through_b
                        {
                            set.insert(c.source.output_name.clone());
                        }
                    }
                    set.into_iter().collect()
                };
                if !down_outputs_for_b.contains(&state.conv_ui.target_c) {
                    state.conv_ui.target_c = down_outputs_for_b.first().cloned().unwrap_or_default();
                }

                let matching_upstream: Vec<&AvailableCurveInfo> = avail_curves
                    .iter()
                    .filter(|c| {
                        c.source.case_name == state.conv_ui.up_source
                            && c.source.output_name == state.conv_ui.through_b
                    })
                    .collect();
                let has_down_curve = avail_curves.iter().any(|c| {
                    c.source.case_name == state.conv_ui.down_source
                        && c.source.input_name == state.conv_ui.through_b
                        && c.source.output_name == state.conv_ui.target_c
                });

                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Upstream:").small().color(tokens.text_secondary));
                    egui::ComboBox::from_id_salt(("conv_up_src", case_idx))
                        .width(135.0)
                        .selected_text(source_display(&state.conv_ui.up_source))
                        .show_ui(ui, |ui| {
                            for s in &source_names {
                                ui.selectable_value(&mut state.conv_ui.up_source, s.clone(), source_display(s));
                            }
                        });

                    ui.label(RichText::new("Through (B):").small().color(tokens.text_secondary));
                    egui::ComboBox::from_id_salt(("conv_b_var", case_idx))
                        .width(135.0)
                        .selected_text(if state.conv_ui.through_b.is_empty() {
                            "(none)"
                        } else {
                            state.conv_ui.through_b.as_str()
                        })
                        .show_ui(ui, |ui| {
                            for b in &up_outputs {
                                let lbl = if down_inputs.contains(b) {
                                    format!("* {}", b)
                                } else {
                                    b.clone()
                                };
                                ui.selectable_value(&mut state.conv_ui.through_b, b.clone(), lbl);
                            }
                        });

                    ui.label(RichText::new("Downstream:").small().color(tokens.text_secondary));
                    egui::ComboBox::from_id_salt(("conv_dn_src", case_idx))
                        .width(135.0)
                        .selected_text(source_display(&state.conv_ui.down_source))
                        .show_ui(ui, |ui| {
                            for s in &source_names {
                                ui.selectable_value(&mut state.conv_ui.down_source, s.clone(), source_display(s));
                            }
                        });

                    ui.label(RichText::new("Output (C):").small().color(tokens.text_secondary));
                    egui::ComboBox::from_id_salt(("conv_c_var", case_idx))
                        .width(135.0)
                        .selected_text(if state.conv_ui.target_c.is_empty() {
                            "(no B -> C curve)"
                        } else {
                            state.conv_ui.target_c.as_str()
                        })
                        .show_ui(ui, |ui| {
                            for c in &down_outputs_for_b {
                                ui.selectable_value(&mut state.conv_ui.target_c, c.clone(), c);
                            }
                        });

                    ui.label(RichText::new("Scale:").small().color(tokens.text_secondary));
                    num_f64(ui, &mut state.conv_ui.cascade_scale)
                        .width(52.0)
                        .decimals(3)
                        .show();

                    let n_match = matching_upstream.len();
                    let can_add = n_match > 0 && has_down_curve;
                    ui.add_enabled_ui(can_add, |ui| {
                        if tokens
                            .icon_accent_button(
                                ui,
                                Icon::Plus,
                                &format!("Add Cascade ({})", n_match),
                                tokens.teal,
                            )
                            .clicked()
                        {
                            let case = &mut project.ctrl_mut().cases[case_idx];
                            for up in &matching_upstream {
                                let rec = ConvolutionRecipe {
                                    enabled: true,
                                    target_input: up.source.input_name.clone(),
                                    target_output: state.conv_ui.target_c.clone(),
                                    op: SynthesisOp::Convolve,
                                    source_a: up.source.clone(),
                                    source_b: CurveSourceRef {
                                        case_name: state.conv_ui.down_source.clone(),
                                        input_name: state.conv_ui.through_b.clone(),
                                        output_name: state.conv_ui.target_c.clone(),
                                    },
                                    coeff_a: state.conv_ui.cascade_scale,
                                    coeff_b: 1.0,
                                };
                                case.synthesis_recipes.push(rec);
                            }
                            *run_now = true;
                        }
                    });
                });
            });

            ui.add_space(8.0);

            // =====================================================================
            // 2. SYNTHESIS RECIPES TABLE
            // =====================================================================
            tokens.card_block(ui, |ui| {
                let mut add_recipe: Option<SynthesisOp> = None;
                let mut clear_all = false;

                ui.horizontal_wrapped(|ui| {
                    tokens.section_micro_label(ui, "Synthesis Recipes", tokens.accent_cases);
                    ui.separator();
                    if ui.small_button("+ Add Convolve").clicked() {
                        add_recipe = Some(SynthesisOp::Convolve);
                    }
                    if ui.small_button("+ Add Linear Combine").clicked() {
                        add_recipe = Some(SynthesisOp::LinearCombine);
                    }
                    if !project.ctrl().cases[case_idx].synthesis_recipes.is_empty()
                        && ui
                            .small_button(RichText::new("Clear All").color(tokens.danger))
                            .clicked()
                    {
                        clear_all = true;
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if tokens.icon_accent_button(ui, Icon::Play, "Synthesize", tokens.ok).clicked() {
                            *run_now = true;
                        }
                    });
                });

                if let Some(op) = add_recipe {
                    let mut rec = ConvolutionRecipe::default();
                    rec.op = op;
                    if let Some(first) = avail_curves.first() {
                        rec.source_a = first.source.clone();
                        rec.target_input = first.source.input_name.clone();
                        rec.target_output = first.source.output_name.clone();
                    }
                    if op == SynthesisOp::LinearCombine {
                        rec.coeff_a = 1.0;
                        rec.coeff_b = -1.0;
                    }
                    project.ctrl_mut().cases[case_idx].synthesis_recipes.push(rec);
                }
                if clear_all {
                    let case = &mut project.ctrl_mut().cases[case_idx];
                    case.synthesis_recipes.clear();
                    case.results.clear();
                    case.last_status = "Cleared synthesis recipes.".to_string();
                }

                ui.add_space(6.0);

                let mut delete_row: Option<usize> = None;
                let recipes_len = project.ctrl().cases[case_idx].synthesis_recipes.len();

                if recipes_len == 0 {
                    ui.label(
                        RichText::new(
                            "No recipes yet — use Quick Cascade Chain above or click '+ Add Convolve' / '+ Add Linear Combine'.",
                        )
                        .small()
                        .color(tokens.text_muted),
                    );
                } else {
                    egui::ScrollArea::horizontal()
                        .id_salt(("conv_recipes_hscroll", case_idx))
                        .show(ui, |ui| {
                            egui::Grid::new(("conv_recipes_grid", case_idx))
                                .striped(true)
                                .spacing([8.0, 4.0])
                                .show(ui, |ui| {
                                    // Header row
                                    for h in [
                                        "On",
                                        "Operation",
                                        "Target Input",
                                        "Target Output",
                                        "Source A (S1)",
                                        "a / Scale",
                                        "Source B (S2)",
                                        "b",
                                        "Est. K",
                                        "",
                                    ] {
                                        ui.label(RichText::new(h).small().strong().color(tokens.text_secondary));
                                    }
                                    ui.end_row();

                                    let case = &mut project.ctrl_mut().cases[case_idx];
                                    for (ri, rec) in case.synthesis_recipes.iter_mut().enumerate() {
                                        ui.checkbox(&mut rec.enabled, "");

                                        egui::ComboBox::from_id_salt(("rec_op", case_idx, ri))
                                            .width(86.0)
                                            .selected_text(rec.op.short_label())
                                            .show_ui(ui, |ui| {
                                                ui.selectable_value(&mut rec.op, SynthesisOp::Convolve, SynthesisOp::Convolve.label());
                                                ui.selectable_value(&mut rec.op, SynthesisOp::LinearCombine, SynthesisOp::LinearCombine.label());
                                            });

                                        ui.add(
                                            egui::TextEdit::singleline(&mut rec.target_input)
                                                .desired_width(115.0)
                                                .hint_text("Input A"),
                                        );
                                        ui.add(
                                            egui::TextEdit::singleline(&mut rec.target_output)
                                                .desired_width(115.0)
                                                .hint_text("Output C"),
                                        );

                                        // Source A picker
                                        let prev_a_in = rec.source_a.input_name.clone();
                                        let changed_a = draw_curve_source_picker(
                                            ui,
                                            ("rec_src_a", case_idx, ri),
                                            &mut rec.source_a,
                                            &avail_curves,
                                            false,
                                        );
                                        if changed_a
                                            && (rec.target_input.is_empty() || rec.target_input == prev_a_in)
                                        {
                                            rec.target_input = rec.source_a.input_name.clone();
                                        }

                                        num_f64(ui, &mut rec.coeff_a).width(54.0).decimals(3).show();

                                        // Source B picker
                                        let prev_b_out = rec.source_b.output_name.clone();
                                        let allow_none = rec.op == SynthesisOp::LinearCombine;
                                        let changed_b = draw_curve_source_picker(
                                            ui,
                                            ("rec_src_b", case_idx, ri),
                                            &mut rec.source_b,
                                            &avail_curves,
                                            allow_none,
                                        );
                                        if changed_b
                                            && rec.op == SynthesisOp::Convolve
                                            && (rec.target_output.is_empty() || rec.target_output == prev_b_out)
                                        {
                                            rec.target_output = rec.source_b.output_name.clone();
                                        }

                                        if rec.op == SynthesisOp::LinearCombine {
                                            num_f64(ui, &mut rec.coeff_b).width(54.0).decimals(3).show();
                                        } else {
                                            ui.label(RichText::new("—").small().color(tokens.text_muted));
                                        }

                                        // Live estimated gain preview
                                        let ka = avail_lookup
                                            .get(&(
                                                rec.source_a.case_name.as_str(),
                                                rec.source_a.input_name.as_str(),
                                                rec.source_a.output_name.as_str(),
                                            ))
                                            .map(|c| c.steady_state_gain);
                                        let kb = avail_lookup
                                            .get(&(
                                                rec.source_b.case_name.as_str(),
                                                rec.source_b.input_name.as_str(),
                                                rec.source_b.output_name.as_str(),
                                            ))
                                            .map(|c| c.steady_state_gain);
                                        let est_k = match rec.op {
                                            SynthesisOp::Convolve => ka.zip(kb).map(|(a, b)| rec.coeff_a * a * b),
                                            SynthesisOp::LinearCombine => ka.map(|a| {
                                                rec.coeff_a * a + rec.coeff_b * kb.unwrap_or(0.0)
                                            }),
                                        };
                                        if let Some(k) = est_k {
                                            let col = if k >= 0.0 { tokens.ok } else { tokens.danger };
                                            ui.label(
                                                RichText::new(format!("{:+.4}", k))
                                                    .monospace()
                                                    .small()
                                                    .color(col),
                                            );
                                        } else {
                                            ui.label(RichText::new("missing").small().color(tokens.warn));
                                        }

                                        if ui.small_button("×").on_hover_text("Remove recipe").clicked() {
                                            delete_row = Some(ri);
                                        }
                                        ui.end_row();
                                    }
                                });
                        });
                }

                if let Some(ri) = delete_row {
                    let case = &mut project.ctrl_mut().cases[case_idx];
                    if ri < case.synthesis_recipes.len() {
                        case.synthesis_recipes.remove(ri);
                    }
                }
            });

            ui.add_space(8.0);

            // =====================================================================
            // 3. SYNTHESIZED STEP-RESPONSE MATRIX (Inputs × Outputs)
            // =====================================================================
            let ctrl = project.ctrl();
            let case = &ctrl.cases[case_idx];
            if case.results.is_empty() {
                tokens.card_block(ui, |ui| {
                    ui.vertical_centered(|ui| {
                        ui.add_space(20.0);
                        ui.label(
                            RichText::new("Click 'Synthesize' to compute and inspect the convoluted step-response curves.")
                                .color(tokens.text_muted),
                        );
                        ui.add_space(20.0);
                    });
                });
                return;
            }

            let master_ts = ctrl.master.sample_time.max(0.1);
            let master_mv_curves = ctrl.master.active_mv_curves();
            let master_dv_curves = ctrl.master.active_dv_curves();

            // Build unique ordered Inputs list across all synthesized banks
            let mut input_order: Vec<String> = Vec::new();
            for bank in &case.results {
                if let Some(cand) = bank.candidates.get(bank.selected_candidate) {
                    for ic in &cand.curves {
                        if !input_order.contains(&ic.input_name) {
                            input_order.push(ic.input_name.clone());
                        }
                    }
                }
            }

            // Build per-(input, output) recipe lookup for source curve overlay & formula caption
            let recipe_map: HashMap<(&str, &str), &ConvolutionRecipe> = case
                .synthesis_recipes
                .iter()
                .filter(|r| r.enabled)
                .map(|r| ((r.target_input.trim(), r.target_output.trim()), r))
                .collect();

            tokens.card_block(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    tokens.section_micro_label(
                        ui,
                        "Synthesized Step-Response Matrix (Right-click cell -> Copy Curve)",
                        tokens.teal,
                    );
                    ui.separator();
                    ui.checkbox(&mut state.show_master_overlay, "Master Overlay")
                        .on_hover_text("Overlay existing Master Model curve (dotted gray) for direct comparison");
                    ui.checkbox(&mut state.conv_ui.show_source_curves, "Show Source Curves")
                        .on_hover_text("Overlay input Source A and Source B curves (faint dashed)");
                    ui.checkbox(&mut state.scale_by_typical_move, "Scale by Typical Move");
                    ui.checkbox(&mut state.shared_y_scale, "Shared Column Y-Scale");
                    ui.checkbox(&mut state.show_plot_legends, "Legends");
                });

                ui.add_space(6.0);

                // Compute global max time & per-output shared symmetric Y-limit
                let mut global_t_max = ctrl.master.tss_minutes().max(5.0);
                let mut col_y_max: Vec<f64> = vec![1e-4; case.results.len()];
                for (cv_slot, bank) in case.results.iter().enumerate() {
                    if let Some(cand) = bank.candidates.get(bank.selected_candidate) {
                        let dt = if cand.dt_sec > 0.05 { cand.dt_sec } else { master_ts };
                        global_t_max = global_t_max.max((cand.horizon_steps as f64) * dt / 60.0);
                        for ic in &cand.curves {
                            let mult = if state.scale_by_typical_move {
                                ctrl.master
                                    .mvs
                                    .iter()
                                    .find(|m| m.name == ic.input_name)
                                    .map(|m| m.typical_move)
                                    .or_else(|| {
                                        ctrl.master
                                            .dvs
                                            .iter()
                                            .find(|d| d.name == ic.input_name)
                                            .map(|d| d.typical_move)
                                    })
                                    .unwrap_or(1.0)
                            } else {
                                1.0
                            };
                            for &v in &ic.step_curve {
                                col_y_max[cv_slot] = col_y_max[cv_slot].max((v * mult).abs());
                            }
                        }
                    }
                    col_y_max[cv_slot] = (col_y_max[cv_slot] * 1.15).max(1e-3);
                }

                let avail_w = (ui.available_width() - 18.0).max(400.0);
                let n_cols = case.results.len().max(1);
                let label_w = 136.0_f32;
                let cell_w = ((avail_w - label_w - (n_cols as f32) * 8.0) / (n_cols as f32)).clamp(230.0, 440.0);
                let plot_w = (cell_w - 14.0).max(190.0);
                let plot_h = 155.0_f32;

                egui::ScrollArea::horizontal()
                    .id_salt(("conv_matrix_hscroll", case_idx))
                    .show(ui, |ui| {
                        egui::Grid::new(("conv_matrix_grid", case_idx))
                            .spacing([8.0, 8.0])
                            .show(ui, |ui| {
                                // Column headers (Outputs)
                                ui.allocate_ui(egui::vec2(label_w, 34.0), |ui| {
                                    ui.label(
                                        RichText::new("Input \\ Output")
                                            .small()
                                            .strong()
                                            .color(tokens.text_secondary),
                                    );
                                });
                                for (cv_slot, bank) in case.results.iter().enumerate() {
                                    let cand = bank.candidates.get(bank.selected_candidate);
                                    let has_val = cand.map(|c| c.n_samples > 0).unwrap_or(false);
                                    let r2 = cand.map(|c| c.r2).unwrap_or(0.0);
                                    ui.allocate_ui(egui::vec2(cell_w, 34.0), |ui| {
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                RichText::new(&bank.cv_name)
                                                    .strong()
                                                    .color(tokens.text_primary),
                                            );
                                            if has_val {
                                                let r2_col = if r2 > 0.85 {
                                                    tokens.ok
                                                } else if r2 > 0.60 {
                                                    tokens.warn
                                                } else {
                                                    tokens.danger
                                                };
                                                ui.label(
                                                    RichText::new(format!("R²={:.3}", r2))
                                                        .small()
                                                        .color(r2_col),
                                                );
                                            }
                                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                                if ui
                                                    .small_button("Promote Col")
                                                    .on_hover_text("Promote all synthesized curves for this Output -> Master Model")
                                                    .clicked()
                                                {
                                                    promote_col_cv = Some(cv_slot);
                                                }
                                            });
                                        });
                                    });
                                }
                                ui.end_row();

                                // Rows (Inputs)
                                for (in_i, in_name) in input_order.iter().enumerate() {
                                    let is_last_row = in_i + 1 == input_order.len();
                                    let existing_role = if ctrl.master.mvs.iter().any(|m| m.name == *in_name) {
                                        Some("MV")
                                    } else if ctrl.master.dvs.iter().any(|d| d.name == *in_name) {
                                        Some("DV")
                                    } else {
                                        None
                                    };
                                    let mult = if state.scale_by_typical_move {
                                        ctrl.master
                                            .mvs
                                            .iter()
                                            .find(|m| m.name == *in_name)
                                            .map(|m| m.typical_move)
                                            .or_else(|| {
                                                ctrl.master
                                                    .dvs
                                                    .iter()
                                                    .find(|d| d.name == *in_name)
                                                    .map(|d| d.typical_move)
                                            })
                                            .unwrap_or(1.0)
                                    } else {
                                        1.0
                                    };

                                    ui.allocate_ui(egui::vec2(label_w, plot_h + 44.0), |ui| {
                                        ui.vertical(|ui| {
                                            ui.add_space(6.0);
                                            ui.label(
                                                RichText::new(in_name)
                                                    .strong()
                                                    .color(tokens.text_primary),
                                            );
                                            let role_str = existing_role.unwrap_or("New Input");
                                            ui.label(
                                                RichText::new(role_str)
                                                    .small()
                                                    .color(if existing_role.is_some() {
                                                        tokens.info
                                                    } else {
                                                        tokens.text_muted
                                                    }),
                                            );
                                        });
                                    });

                                    for (cv_slot, bank) in case.results.iter().enumerate() {
                                        let Some(sel_cand) = bank.candidates.get(bank.selected_candidate) else {
                                            ui.label("—");
                                            continue;
                                        };
                                        let Some(sel_curve) = sel_cand.curves.iter().find(|c| c.input_name == *in_name) else {
                                            tokens.subcard_frame().show(ui, |ui| {
                                                ui.set_width(plot_w);
                                                ui.set_height(plot_h + 38.0);
                                                ui.centered_and_justified(|ui| {
                                                    ui.label(RichText::new("—").color(tokens.text_muted));
                                                });
                                            });
                                            continue;
                                        };

                                        let shared_y_lim = col_y_max[cv_slot];
                                        let rec_opt = recipe_map.get(&(in_name.as_str(), bank.cv_name.as_str())).copied();

                                        tokens.subcard_frame().show(ui, |ui| {
                                            ui.set_width(plot_w);
                                            ui.vertical(|ui| {
                                                // Top compact bar: Gain + Promote buttons
                                                ui.horizontal(|ui| {
                                                    let k_disp = sel_curve.steady_state_gain * mult;
                                                    let k_str = if sel_curve.is_integrating {
                                                        format!("{:+.4}/m", k_disp)
                                                    } else {
                                                        format!("K={:+.4}", k_disp)
                                                    };
                                                    let k_col = if k_disp >= 0.0 { tokens.ok } else { tokens.danger };
                                                    ui.label(RichText::new(k_str).monospace().small().strong().color(k_col));

                                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                                        if existing_role.is_some() {
                                                            if ui
                                                                .small_button("Promote")
                                                                .on_hover_text("Promote this synthesized curve into Master Model")
                                                                .clicked()
                                                            {
                                                                single_cell_promote = Some((cv_slot, in_name.clone(), None));
                                                            }
                                                        } else {
                                                            if ui.small_button("-> DV").clicked() {
                                                                single_cell_promote = Some((cv_slot, in_name.clone(), Some(true)));
                                                            }
                                                            if ui.small_button("-> MV").clicked() {
                                                                single_cell_promote = Some((cv_slot, in_name.clone(), Some(false)));
                                                            }
                                                        }
                                                    });
                                                });

                                                if let Some(rec) = rec_opt {
                                                    ui.label(
                                                        RichText::new(rec.formula_summary())
                                                            .size(10.0)
                                                            .color(tokens.text_muted),
                                                    );
                                                }

                                                let existing_curve: Option<&Vec<f64>> = {
                                                    let m_cv = ctrl.master.cvs.iter().position(|c| c.name == bank.cv_name);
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

                                                let mut plot_builder = Plot::new(("conv_step_plot", case_idx, cv_slot, in_i))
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

                                                    if state.conv_ui.show_source_curves {
                                                        if let Some(rec) = rec_opt {
                                                            if let Some(sa) = avail_lookup.get(&(
                                                                rec.source_a.case_name.as_str(),
                                                                rec.source_a.input_name.as_str(),
                                                                rec.source_a.output_name.as_str(),
                                                            )) {
                                                                let pts: PlotPoints = sa
                                                                    .step_curve
                                                                    .iter()
                                                                    .enumerate()
                                                                    .map(|(t, &v)| [(((t + 1) as f64) * sa.dt_sec) / 60.0, v * mult])
                                                                    .collect();
                                                                plot_ui.line(
                                                                    Line::new("Source A", pts)
                                                                        .color(tokens.info.gamma_multiply(0.6))
                                                                        .style(LineStyle::dashed_dense())
                                                                        .width(1.3_f32),
                                                                );
                                                            }
                                                            if let Some(sb) = avail_lookup.get(&(
                                                                rec.source_b.case_name.as_str(),
                                                                rec.source_b.input_name.as_str(),
                                                                rec.source_b.output_name.as_str(),
                                                            )) {
                                                                let pts: PlotPoints = sb
                                                                    .step_curve
                                                                    .iter()
                                                                    .enumerate()
                                                                    .map(|(t, &v)| [(((t + 1) as f64) * sb.dt_sec) / 60.0, v * mult])
                                                                    .collect();
                                                                plot_ui.line(
                                                                    Line::new("Source B", pts)
                                                                        .color(tokens.warn.gamma_multiply(0.6))
                                                                        .style(LineStyle::dashed_dense())
                                                                        .width(1.3_f32),
                                                                );
                                                            }
                                                        }
                                                    }

                                                    let sel_dt = if sel_cand.dt_sec > 0.05 { sel_cand.dt_sec } else { master_ts };
                                                    let sel_pts: PlotPoints = sel_curve
                                                        .step_curve
                                                        .iter()
                                                        .enumerate()
                                                        .map(|(t, &v)| [(((t + 1) as f64) * sel_dt) / 60.0, v * mult])
                                                        .collect();
                                                    plot_ui.line(
                                                        Line::new("Synthesized", sel_pts)
                                                            .color(tokens.teal)
                                                            .width(2.5_f32),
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
                                                        RichText::new(format!("{} <- {}", bank.cv_name, in_name))
                                                            .small()
                                                            .strong()
                                                            .color(tokens.teal),
                                                    );
                                                    ui.separator();
                                                    if ui
                                                        .button("Copy Curve (for Master Paste)")
                                                        .on_hover_text("Copy this synthesized curve — right-click any Master Model cell -> Paste Curve")
                                                        .clicked()
                                                    {
                                                        copy_cell_req = Some((cv_slot, in_name.clone()));
                                                        ui.close();
                                                    }
                                                    ui.separator();
                                                    if existing_role.is_some() {
                                                        if ui.button("Promote to Master").clicked() {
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

    // Deferred promotions
    if let Some(cv_slot) = promote_col_cv {
        let case_name = project.ctrl().cases[case_idx].name.clone();
        let bank = project.ctrl().cases[case_idx].results[cv_slot].clone();
        if let Some(cand) = bank.candidates.get(bank.selected_candidate) {
            let mut promoted = 0usize;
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
                    promoted += 1;
                }
            }
            project.ctrl_mut().cases[case_idx].last_status = format!(
                "Promoted {} ({} curves) from Convoluted Case '{}' -> Master Model.",
                bank.cv_name, promoted, case_name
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
                let src_lbl = format!("{}: {} <- {} [Conv]", case_name, bank.cv_name, curve.input_name);
                *curve_clipboard = Some(crate::ui::matrix::CurveClipboard {
                    source_label: src_lbl.clone(),
                    base_curve: curve.step_curve.clone(),
                    dt_sec,
                    is_integrating: curve.is_integrating,
                    ops: Vec::new(),
                });
                project.ctrl_mut().cases[case_idx].last_status = format!(
                    "Copied synthesized curve '{}' — right-click any Master Model cell -> Paste Curve.",
                    src_lbl
                );
            }
        }
    }

    if let Some((cv_slot, in_name, as_dv)) = single_cell_promote {
        let case_name = project.ctrl().cases[case_idx].name.clone();
        let bank = project.ctrl().cases[case_idx].results[cv_slot].clone();
        if let Some(cand) = bank.candidates.get(bank.selected_candidate) {
            if let Some(curve) = cand.curves.iter().find(|c| c.input_name == in_name) {
                let ok = project.promote_curve_to_master_by_name(
                    &case_name,
                    &cand.label,
                    cand.r2,
                    &bank.cv_name,
                    curve,
                    cand.dt_sec,
                    as_dv,
                );
                project.ctrl_mut().cases[case_idx].last_status = if ok {
                    format!(
                        "Promoted {} <- {} from '{}' -> Master Model.",
                        bank.cv_name, curve.input_name, case_name
                    )
                } else {
                    format!("Cell {} <- {} is locked in Master Model (skipped).", bank.cv_name, curve.input_name)
                };
            }
        }
    }
}

fn draw_curve_source_picker(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    target: &mut CurveSourceRef,
    avail: &[AvailableCurveInfo],
    allow_none: bool,
) -> bool {
    let mut changed = false;
    let selected_lbl = if target.is_valid() {
        target.short_desc()
    } else if allow_none {
        "(None)".to_string()
    } else {
        "(select curve)".to_string()
    };

    egui::ComboBox::from_id_salt(id_salt)
        .width(230.0)
        .selected_text(selected_lbl)
        .show_ui(ui, |ui| {
            if allow_none && ui.selectable_label(!target.is_valid(), "(None)").clicked() {
                *target = CurveSourceRef::default();
                changed = true;
            }
            for item in avail {
                let k_str = if item.is_integrating {
                    format!("{:+.3}/m", item.steady_state_gain)
                } else {
                    format!("K={:+.3}", item.steady_state_gain)
                };
                let lbl = format!(
                    "[{}] {} -> {}  ({})",
                    item.source.source_label(),
                    item.source.input_name,
                    item.source.output_name,
                    k_str
                );
                let is_sel = *target == item.source;
                if ui.selectable_label(is_sel, lbl).clicked() {
                    *target = item.source.clone();
                    changed = true;
                }
            }
        });

    changed
}
