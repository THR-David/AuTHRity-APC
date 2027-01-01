// src/ui/calcs_tab.rs
//
// Dedicated "Calculations" workbench (left tree, right before Deployment):
// - User Entries (Operator/Engineer-writable OPC UA numeric inputs: UE:<Name>)
// - Ordered Pre-Solve & Post-Solve declarative calculation rules
// - Live syntax checking, clickable tag/function helper chips, and 1-click dry-run evaluation

use crate::model::{CalcPhase, CalcRule, CalcTargetKind, StudioModel, UserEntryConfig};
use crate::project::StudioController;
use crate::theme::ThemeTokens;
use crate::ui::help::{card_help_button, HelpTopic};
use authrity_apc_engine::calcs::{validate_expression, CalcContext, CalcEngine, CalcRuleStatus};
use eframe::egui::{self, RichText};

#[derive(Default)]
pub struct CalcsTabState {
    pub selected_rule: Option<usize>,
    pub show_token_helper: bool,
    pub dry_run_statuses: Vec<CalcRuleStatus>,
}

fn build_dry_run_context(ctrl: &StudioController) -> CalcContext {
    let model = &ctrl.master;
    let mut ctx = CalcContext::default();
    for (i, cv) in model.cvs.iter().enumerate() {
        let pv = ctrl
            .ss_op
            .cv_meas
            .get(i)
            .copied()
            .unwrap_or_else(|| 0.5 * (cv.low + cv.high));
        ctx.insert_tag_field(&cv.name, "PV", pv);
        ctx.insert_tag_field(&cv.name, "LowLimit", cv.low);
        ctx.insert_tag_field(&cv.name, "HighLimit", cv.high);
        ctx.insert_tag_field(&cv.name, "RankHigh", cv.rank as f64);
        ctx.insert_tag_field(&cv.name, "RankLow", cv.rank_low as f64);
        ctx.insert_tag_field(&cv.name, "SteadyState", pv);
        ctx.insert_tag_field(&cv.name, "Bias", 0.0);
    }
    for (i, mv) in model.mvs.iter().enumerate() {
        let sp = ctrl
            .ss_op
            .mv_meas
            .get(i)
            .copied()
            .unwrap_or_else(|| 0.5 * (mv.low + mv.high));
        ctx.insert_tag_field(&mv.name, "SP", sp);
        ctx.insert_tag_field(&mv.name, "PV", sp);
        ctx.insert_tag_field(&mv.name, "OP", 50.0);
        ctx.insert_tag_field(&mv.name, "Mode", 3.0);
        ctx.insert_tag_field(&mv.name, "LowLimit", mv.low);
        ctx.insert_tag_field(&mv.name, "HighLimit", mv.high);
        ctx.insert_tag_field(&mv.name, "LpCost", mv.lp_cost);
        ctx.insert_tag_field(&mv.name, "Target", mv.target.unwrap_or(sp));
        ctx.insert_tag_field(&mv.name, "Weight", mv.weight_r);
        ctx.insert_tag_field(&mv.name, "MaxUp", mv.max_move);
        ctx.insert_tag_field(&mv.name, "MaxDn", mv.effective_max_move_down());
        ctx.insert_tag_field(&mv.name, "Enabled", 1.0);
        ctx.insert_tag_field(&mv.name, "SteadyState", sp);
        ctx.insert_tag_field(&mv.name, "LastMove", 0.0);
        ctx.insert_tag_field(&mv.name, "SP_Target", sp);
    }
    for (i, dv) in model.dvs.iter().enumerate() {
        let pv = ctrl
            .ss_op
            .dv_meas
            .get(i)
            .copied()
            .unwrap_or_else(|| 0.5 * (dv.low + dv.high));
        ctx.insert_tag_field(&dv.name, "PV", pv);
    }
    for perm in &model.permissive_tags {
        ctx.insert(format!("Perm:{}", perm.name), perm.initial_value);
        ctx.insert_tag_field(&perm.name, "Value", perm.initial_value);
    }
    for ue in &model.user_entries {
        let v = ue.clamp_value(ue.default_value);
        ctx.insert(format!("UE:{}", ue.clean_name()), v);
        ctx.insert(format!("UE:{}", ue.name.trim()), v);
    }
    ctx.insert("SYS:ObjectiveFunction", 0.0);
    ctx.insert("SYS:ActiveConstraints", 0.0);
    ctx.insert("SYS:Feasible", 1.0);
    ctx
}

fn default_target_tag_for_kind(kind: CalcTargetKind, model: &StudioModel, rule_num: usize) -> String {
    if kind.is_cv_target() {
        model.cvs.first().map(|c| c.name.clone()).unwrap_or_default()
    } else if kind.is_mv_target() {
        model.mvs.first().map(|m| m.name.clone()).unwrap_or_default()
    } else {
        format!("Calc_{}", rule_num)
    }
}

pub fn run_dry_run(ctrl: &StudioController, state: &mut CalcsTabState) {
    let mut ctx = build_dry_run_context(ctrl);
    let mut eng = CalcEngine::new(ctrl.master.calculations.clone());
    let _ = eng.evaluate_phase(CalcPhase::PreSolve, &mut ctx);
    let _ = eng.evaluate_phase(CalcPhase::PostSolve, &mut ctx);
    state.dry_run_statuses = eng.all_statuses().to_vec();
}

pub fn show(
    ui: &mut egui::Ui,
    ctrl: &mut StudioController,
    state: &mut CalcsTabState,
    tokens: &ThemeTokens,
) {
    let pre_count = ctrl
        .master
        .calculations
        .iter()
        .filter(|r| r.phase == CalcPhase::PreSolve)
        .count();
    let post_count = ctrl
        .master
        .calculations
        .iter()
        .filter(|r| r.phase == CalcPhase::PostSolve)
        .count();
    let syntax_errors = ctrl
        .master
        .calculations
        .iter()
        .filter(|r| r.enabled && validate_expression(&r.expression).is_err())
        .count();

    // --- TOP SUMMARY BAR ---
    tokens.card_block(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new("ONLINE PRE/POST-SOLVE CALCULATIONS & USER ENTRIES")
                    .strong()
                    .color(tokens.text_primary),
            );
            ui.separator();
            ui.label(
                RichText::new(format!(
                    "User Entries: {}  |  Pre-Solve: {}  |  Post-Solve: {}",
                    ctrl.master.user_entries.len(),
                    pre_count,
                    post_count
                ))
                .small()
                .monospace()
                .color(tokens.text_secondary),
            );
            ui.separator();
            if syntax_errors == 0 {
                ui.label(RichText::new("Syntax: OK").small().strong().color(tokens.ok));
            } else {
                ui.label(
                    RichText::new(format!("Syntax Errors: {}", syntax_errors))
                        .small()
                        .strong()
                        .color(tokens.danger),
                );
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                card_help_button(ui, HelpTopic::CalcsOverview, tokens, tokens.info);
                if ui
                    .button("Test All (Dry Run)")
                    .on_hover_text("Evaluate all enabled Pre-Solve and Post-Solve formulas against current nominal values")
                    .clicked()
                {
                    run_dry_run(ctrl, state);
                }
                ui.toggle_value(&mut state.show_token_helper, "Tag / Function Helper");
            });
        });
    });

    ui.add_space(6.0);

    egui::ScrollArea::vertical().show(ui, |ui| {
        // --- SECTION 1: USER ENTRIES ---
        tokens.card_block(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!(
                        "1. USER ENTRIES ({})",
                        ctrl.master.user_entries.len()
                    ))
                    .strong()
                    .color(tokens.text_primary),
                );
                ui.label(
                    RichText::new(
                        "Writable numeric parameters exposed over OPC UA (UE:<Name> in formulas; editable live in HMI & Simulator)",
                    )
                    .small()
                    .color(tokens.text_muted),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button("+ Add User Entry").clicked() {
                        let idx = ctrl.master.user_entries.len() + 1;
                        let mut ue = UserEntryConfig::default();
                        ue.name = format!("Entry_{}", idx);
                        ctrl.master.user_entries.push(ue);
                    }
                });
            });

            if ctrl.master.user_entries.is_empty() {
                ui.add_space(4.0);
                ui.label(
                    RichText::new(
                        "No User Entries defined. Add one for ratios, product prices, feed targets, or mode switches.",
                    )
                    .small()
                    .italics()
                    .color(tokens.text_muted),
                );
            } else {
                ui.add_space(6.0);
                let ctrl_clean = ctrl.master.clean_name();
                let mut remove_ue: Option<usize> = None;
                egui::Grid::new("calcs_user_entries_grid")
                    .num_columns(9)
                    .striped(true)
                    .spacing([8.0, 4.0])
                    .show(ui, |ui| {
                        for h in [
                            "Name (UE:<Name>)",
                            "Description",
                            "Units",
                            "Default",
                            "Min",
                            "Max",
                            "Operator",
                            "OPC NodeId",
                            "",
                        ] {
                            ui.label(RichText::new(h).small().strong().color(tokens.text_muted));
                        }
                        ui.end_row();

                        for (i, ue) in ctrl.master.user_entries.iter_mut().enumerate() {
                            ui.add(
                                egui::TextEdit::singleline(&mut ue.name)
                                    .desired_width(120.0)
                                    .font(egui::TextStyle::Monospace),
                            );
                            ui.add(
                                egui::TextEdit::singleline(&mut ue.description)
                                    .hint_text("Purpose")
                                    .desired_width(160.0),
                            );
                            ui.add(
                                egui::TextEdit::singleline(&mut ue.units)
                                    .hint_text("ratio")
                                    .desired_width(52.0),
                            );
                            ui.add(
                                egui::DragValue::new(&mut ue.default_value)
                                    .speed(0.1)
                                    .max_decimals(4),
                            );
                            ui.add(
                                egui::DragValue::new(&mut ue.min_value)
                                    .speed(0.5)
                                    .max_decimals(3),
                            );
                            ui.add(
                                egui::DragValue::new(&mut ue.max_value)
                                    .speed(0.5)
                                    .max_decimals(3),
                            );
                            ui.checkbox(&mut ue.operator_editable, "")
                                .on_hover_text("Checked = Operator/Engineer/Admin writable; Unchecked = Engineer/Admin only");
                            ui.label(
                                RichText::new(ue.opc_node_id(&ctrl_clean))
                                    .small()
                                    .monospace()
                                    .color(tokens.text_muted),
                            );
                            if ui.small_button("×").on_hover_text("Remove User Entry").clicked() {
                                remove_ue = Some(i);
                            }
                            ui.end_row();
                        }
                    });
                if let Some(i) = remove_ue {
                    ctrl.master.user_entries.remove(i);
                }
            }
        });

        ui.add_space(8.0);

        // --- OPTIONAL CLICK-TO-INSERT TAG / FUNCTION HELPER ---
        if state.show_token_helper {
            tokens.card_block(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new("CLICK TO APPEND TO SELECTED RULE EXPRESSION:")
                            .small()
                            .strong()
                            .color(tokens.info),
                    );
                    if let Some(idx) = state.selected_rule {
                        if let Some(r) = ctrl.master.calculations.get(idx) {
                            ui.label(
                                RichText::new(format!("(Target: {} — Seq {})", r.name, r.seq))
                                    .small()
                                    .monospace()
                                    .color(tokens.text_secondary),
                            );
                        }
                    } else {
                        ui.label(
                            RichText::new("(Click any rule row below to select it)")
                                .small()
                                .italics()
                                .color(tokens.text_muted),
                        );
                    }
                });
                ui.add_space(4.0);
                let mut append_token: Option<String> = None;
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Functions:").small().strong().color(tokens.text_muted));
                    for snippet in [
                        "if(cond, a, b)",
                        "clamp(x, lo, hi)",
                        "min(a, b)",
                        "max(a, b)",
                        "abs(x)",
                        "prev(0)",
                        "ln(x)",
                        "exp(x)",
                    ] {
                        if ui.small_button(snippet).clicked() {
                            append_token = Some(snippet.to_string());
                        }
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Variables:").small().strong().color(tokens.text_muted));
                    for ue in &ctrl.master.user_entries {
                        let tok = format!("UE:{}", ue.clean_name());
                        if ui.small_button(&tok).clicked() {
                            append_token = Some(tok);
                        }
                    }
                    for dv in &ctrl.master.dvs {
                        let tok = format!("{}:PV", dv.name);
                        if ui.small_button(&tok).clicked() {
                            append_token = Some(tok);
                        }
                    }
                    for cv in &ctrl.master.cvs {
                        let tok = format!("{}:PV", cv.name);
                        if ui.small_button(&tok).clicked() {
                            append_token = Some(tok);
                        }
                    }
                    for mv in &ctrl.master.mvs {
                        let tok = format!("{}:SP", mv.name);
                        if ui.small_button(&tok).clicked() {
                            append_token = Some(tok);
                        }
                    }
                    for perm in &ctrl.master.permissive_tags {
                        let tok = format!("Perm:{}", perm.name);
                        if ui.small_button(&tok).clicked() {
                            append_token = Some(tok);
                        }
                    }
                });
                if let Some(tok) = append_token {
                    if let Some(idx) = state.selected_rule {
                        if let Some(rule) = ctrl.master.calculations.get_mut(idx) {
                            if !rule.expression.trim().is_empty() && !rule.expression.ends_with(' ')
                            {
                                rule.expression.push(' ');
                            }
                            rule.expression.push_str(&tok);
                        }
                    }
                }
            });
            ui.add_space(8.0);
        }

        // --- SECTION 2: ORDERED PRE-SOLVE & POST-SOLVE CALCULATIONS ---
        tokens.card_block(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(format!(
                        "2. PRE-SOLVE & POST-SOLVE CALCULATIONS ({})",
                        ctrl.master.calculations.len()
                    ))
                    .strong()
                    .color(tokens.text_primary),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    card_help_button(ui, HelpTopic::CalcsExamples, tokens, tokens.ok);
                    if ui.small_button("Sort by Seq").clicked() {
                        ctrl.master.calculations.sort_by_key(|r| (r.phase as u8, r.seq));
                    }
                    if ui.small_button("+ Add Post-Solve").clicked() {
                        let next_seq = ctrl
                            .master
                            .calculations
                            .iter()
                            .filter(|r| r.phase == CalcPhase::PostSolve)
                            .map(|r| r.seq)
                            .max()
                            .unwrap_or(0)
                            + 10;
                        let n = ctrl.master.calculations.len() + 1;
                        ctrl.master.calculations.push(CalcRule {
                            seq: next_seq,
                            enabled: true,
                            name: format!("PostCalc_{}", n),
                            phase: CalcPhase::PostSolve,
                            target_kind: CalcTargetKind::Scratch,
                            target_tag: format!("KPI_{}", n),
                            expression: "SYS:ObjectiveFunction".to_string(),
                            description: String::new(),
                        });
                        state.selected_rule = Some(ctrl.master.calculations.len() - 1);
                    }
                    if ui.small_button("+ Add Pre-Solve").clicked() {
                        let next_seq = ctrl
                            .master
                            .calculations
                            .iter()
                            .filter(|r| r.phase == CalcPhase::PreSolve)
                            .map(|r| r.seq)
                            .max()
                            .unwrap_or(0)
                            + 10;
                        let n = ctrl.master.calculations.len() + 1;
                        let default_tag = ctrl
                            .master
                            .mvs
                            .first()
                            .map(|m| m.name.clone())
                            .unwrap_or_else(|| format!("Calc_{}", n));
                        let (kind, expr) = if !ctrl.master.mvs.is_empty() {
                            (
                                CalcTargetKind::MvHighLimit,
                                format!("{}:HighLimit", default_tag),
                            )
                        } else {
                            (CalcTargetKind::Scratch, "0.0".to_string())
                        };
                        ctrl.master.calculations.push(CalcRule {
                            seq: next_seq,
                            enabled: true,
                            name: format!("PreCalc_{}", n),
                            phase: CalcPhase::PreSolve,
                            target_kind: kind,
                            target_tag: default_tag,
                            expression: expr,
                            description: String::new(),
                        });
                        state.selected_rule = Some(ctrl.master.calculations.len() - 1);
                    }
                });
            });

            ui.add_space(4.0);
            ui.label(
                RichText::new(
                    "Evaluated in ascending Seq order every scan. Pre-Solve runs before Interlocks & DMC (clamping dynamic limits safely inside [LL, HH]). Post-Solve computes KPIs/diagnostics after DMC solves.",
                )
                .small()
                .color(tokens.text_muted),
            );

            if ctrl.master.calculations.is_empty() {
                ui.add_space(8.0);
                ui.label(
                    RichText::new(
                        "No calculation rules configured yet. Example: Target = FC_REFLUX_SP:HighLimit, Expression = clamp(FI_FEED_PV:PV * UE:RefluxRatio, 80, 175)",
                    )
                    .small()
                    .italics()
                    .color(tokens.text_muted),
                );
            } else {
                ui.add_space(8.0);
                let cv_names: Vec<String> =
                    ctrl.master.cvs.iter().map(|c| c.name.clone()).collect();
                let mv_names: Vec<String> =
                    ctrl.master.mvs.iter().map(|m| m.name.clone()).collect();
                let model_snapshot = ctrl.master.clone();

                let mut remove_idx: Option<usize> = None;
                let mut duplicate_idx: Option<usize> = None;

                for (ri, rule) in ctrl.master.calculations.iter_mut().enumerate() {
                    let is_sel = state.selected_rule == Some(ri);
                    let border_color = if is_sel {
                        tokens.accent_primary
                    } else {
                        tokens.border_subtle
                    };
                    egui::Frame::new()
                        .fill(if is_sel {
                            tokens.active_bg
                        } else {
                            tokens.card_bg
                        })
                        .stroke(egui::Stroke::new(1.0, border_color))
                        .corner_radius(4.0)
                        .inner_margin(egui::Margin::same(8))
                        .show(ui, |ui| {
                            // Row 1: Seq, On, Name, Phase, Target Kind, Target Tag, Actions
                            ui.horizontal_wrapped(|ui| {
                                ui.checkbox(&mut rule.enabled, "");
                                ui.label(RichText::new("Seq:").small().color(tokens.text_muted));
                                ui.add(
                                    egui::DragValue::new(&mut rule.seq)
                                        .range(1..=9999)
                                        .speed(1),
                                );
                                let name_resp = ui.add(
                                    egui::TextEdit::singleline(&mut rule.name)
                                        .hint_text("Rule name")
                                        .desired_width(135.0),
                                );
                                if name_resp.gained_focus() || name_resp.clicked() {
                                    state.selected_rule = Some(ri);
                                }

                                let prev_phase = rule.phase;
                                egui::ComboBox::from_id_salt(("calc_phase", ri))
                                    .width(86.0)
                                    .selected_text(rule.phase.label())
                                    .show_ui(ui, |ui| {
                                        for &ph in CalcPhase::ALL {
                                            ui.selectable_value(&mut rule.phase, ph, ph.label());
                                        }
                                    });
                                if rule.phase != prev_phase {
                                    let allowed = CalcTargetKind::for_phase(rule.phase);
                                    if !allowed.contains(&rule.target_kind) {
                                        rule.target_kind = allowed[0];
                                        rule.target_tag = default_target_tag_for_kind(
                                            rule.target_kind,
                                            &model_snapshot,
                                            ri + 1,
                                        );
                                    }
                                }

                                let prev_kind = rule.target_kind;
                                let allowed_kinds = CalcTargetKind::for_phase(rule.phase);
                                egui::ComboBox::from_id_salt(("calc_kind", ri))
                                    .width(125.0)
                                    .selected_text(rule.target_kind.label())
                                    .show_ui(ui, |ui| {
                                        for &k in allowed_kinds {
                                            ui.selectable_value(&mut rule.target_kind, k, k.label());
                                        }
                                    });
                                if rule.target_kind != prev_kind {
                                    rule.target_tag = default_target_tag_for_kind(
                                        rule.target_kind,
                                        &model_snapshot,
                                        ri + 1,
                                    );
                                }

                                if rule.target_kind.is_cv_target() {
                                    egui::ComboBox::from_id_salt(("calc_cv_tgt", ri))
                                        .width(140.0)
                                        .selected_text(if rule.target_tag.is_empty() {
                                            "<Select CV>"
                                        } else {
                                            &rule.target_tag
                                        })
                                        .show_ui(ui, |ui| {
                                            for name in &cv_names {
                                                ui.selectable_value(
                                                    &mut rule.target_tag,
                                                    name.clone(),
                                                    name,
                                                );
                                            }
                                        });
                                } else if rule.target_kind.is_mv_target() {
                                    egui::ComboBox::from_id_salt(("calc_mv_tgt", ri))
                                        .width(140.0)
                                        .selected_text(if rule.target_tag.is_empty() {
                                            "<Select MV>"
                                        } else {
                                            &rule.target_tag
                                        })
                                        .show_ui(ui, |ui| {
                                            for name in &mv_names {
                                                ui.selectable_value(
                                                    &mut rule.target_tag,
                                                    name.clone(),
                                                    name,
                                                );
                                            }
                                        });
                                } else {
                                    ui.add(
                                        egui::TextEdit::singleline(&mut rule.target_tag)
                                            .hint_text("CalcName")
                                            .desired_width(130.0)
                                            .font(egui::TextStyle::Monospace),
                                    );
                                }

                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui.small_button("×").on_hover_text("Delete rule").clicked() {
                                            remove_idx = Some(ri);
                                        }
                                        if ui.small_button("Dup").on_hover_text("Duplicate rule").clicked() {
                                            duplicate_idx = Some(ri);
                                        }
                                    },
                                );
                            });

                            ui.add_space(4.0);

                            // Row 2: Expression + Syntax badge + Dry-Run output + Description
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(format!("{} =", rule.target_display()))
                                        .small()
                                        .monospace()
                                        .strong()
                                        .color(tokens.info),
                                );
                                let expr_resp = ui.add(
                                    egui::TextEdit::singleline(&mut rule.expression)
                                        .hint_text("e.g. clamp(FI_FEED_PV:PV * UE:RefluxRatio, 80, 175)")
                                        .desired_width((ui.available_width() - 320.0).max(220.0))
                                        .font(egui::TextStyle::Monospace),
                                );
                                if expr_resp.gained_focus() || expr_resp.clicked() {
                                    state.selected_rule = Some(ri);
                                }

                                match validate_expression(&rule.expression) {
                                    Ok(_) => {
                                        ui.label(RichText::new("OK").small().strong().color(tokens.ok));
                                    }
                                    Err(err) => {
                                        ui.label(
                                            RichText::new("ERR")
                                                .small()
                                                .strong()
                                                .color(tokens.danger),
                                        )
                                        .on_hover_text(err);
                                    }
                                }

                                // Show latest dry-run result for this rule if available
                                if let Some(st) = state
                                    .dry_run_statuses
                                    .iter()
                                    .find(|s| s.name == rule.name && s.seq == rule.seq)
                                {
                                    if let Some(val) = st.value {
                                        ui.label(
                                            RichText::new(format!("=> {:.4}", val))
                                                .small()
                                                .monospace()
                                                .color(tokens.ok),
                                        );
                                    } else if let Some(err) = &st.error {
                                        ui.label(
                                            RichText::new("Dry-Run Err")
                                                .small()
                                                .color(tokens.warn),
                                        )
                                        .on_hover_text(err);
                                    }
                                }

                                ui.add(
                                    egui::TextEdit::singleline(&mut rule.description)
                                        .hint_text("Notes...")
                                        .desired_width(140.0),
                                );
                            });
                        });
                    ui.add_space(4.0);
                }

                if let Some(ri) = duplicate_idx {
                    let mut clone = ctrl.master.calculations[ri].clone();
                    clone.seq += 5;
                    clone.name = format!("{}_copy", clone.name);
                    ctrl.master.calculations.insert(ri + 1, clone);
                    state.selected_rule = Some(ri + 1);
                } else if let Some(ri) = remove_idx {
                    ctrl.master.calculations.remove(ri);
                    if state.selected_rule == Some(ri) {
                        state.selected_rule = None;
                    }
                }
            }
        });
    });
}
