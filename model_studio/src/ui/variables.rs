// src/ui/variables.rs
// Controller Configuration:
//   • Model Metadata, Horizons & Solver Tuning, Controller Watchdog & Health
//   • CVs Table (Split Rank Hi/Lo, SS ECE vs. Dyn ECE, Intermittent Analyzers, Ramp Parameters, Validity Clamps)
//   • MVs Table (Move Suppression, Max Move, SS Move Limit, Min Move Deadband, PV-SP Windup Tol, Validity Clamps)
//   • DVs Table (Typical Move, Limits, Validity Clamps)

use crate::model::{
    DisturbanceModel, MvOptType, StudioCv, StudioDv, StudioModel, StudioMv, VariableTransform,
};
use crate::theme::ThemeTokens;
use crate::ui::help::{card_help_button, HelpTopic};
use crate::ui::{num_ece, num_f64, num_rank, num_u32, num_usize};
use eframe::egui::{self, Color32, RichText};
use egui_extras::{Column, TableBuilder};
use egui_plot::{Line, LineStyle, Plot, PlotPoints};

#[derive(Clone, Copy, PartialEq, Eq)]
enum CvTableView {
    LimitsAndTuning,
    RampsAnalyzersValidity,
}

fn edit_opt_limit(ui: &mut egui::Ui, val: &mut Option<f64>, default_seed: f64) {
    let mut active = val.is_some();
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        if ui.checkbox(&mut active, "").changed() {
            *val = if active { Some(default_seed) } else { None };
        }
        if let Some(v) = val.as_mut() {
            num_f64(ui, v).width(62.0).decimals(3).show();
        } else {
            ui.label(RichText::new("off").small().color(ui.visuals().weak_text_color()));
        }
    });
}

pub fn show(ui: &mut egui::Ui, model: &mut StudioModel, tokens: &ThemeTokens) {
    let dup_names = model.duplicate_variable_names();
    if !dup_names.is_empty() {
        let fill = Color32::from_rgba_unmultiplied(
            tokens.danger.r(),
            tokens.danger.g(),
            tokens.danger.b(),
            32,
        );
        egui::Frame::new()
            .fill(fill)
            .stroke(egui::Stroke::new(1.0, tokens.danger))
            .corner_radius(4.0)
            .inner_margin(egui::Margin::symmetric(10, 6))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("DUPLICATE TAG NAME")
                            .size(11.0)
                            .strong()
                            .color(tokens.danger),
                    );
                    ui.label(
                        RichText::new(format!(
                            "Duplicate variable name(s) detected: {}. Rename so every CV, MV, and DV tag is unique.",
                            dup_names.join(", ")
                        ))
                        .size(11.5)
                        .color(tokens.text_primary),
                    );
                });
            });
        ui.add_space(6.0);
    }

    let view_id = ui.id().with("cv_config_view_mode");
    let mut cv_view = ui
        .ctx()
        .data_mut(|d| d.get_temp::<CvTableView>(view_id).unwrap_or(CvTableView::LimitsAndTuning));
    let xf_edit_id = ui.id().with("cv_config_xf_edit_idx");
    let mut xf_edit_idx: Option<usize> = ui
        .ctx()
        .data_mut(|d| d.get_temp::<Option<usize>>(xf_edit_id).unwrap_or(None));

    egui::ScrollArea::vertical().show(ui, |ui| {
        // --- Top Row: Metadata + Watchdog | Horizons & Solver Tuning ---
        ui.columns(2, |cols| {
            tokens.card_block(&mut cols[0], |ui| {
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        tokens.section_micro_label(ui, "Model Metadata & Watchdog", tokens.accent_master);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            card_help_button(ui, HelpTopic::ConfigMetadataWatchdog, tokens, tokens.accent_master);
                        });
                    });
                    ui.add_space(4.0);
                    egui::Grid::new("meta_grid").num_columns(2).spacing([10.0, 5.0]).show(ui, |ui| {
                        ui.label(RichText::new("Controller Name:").color(tokens.text_secondary));
                        ui.add(egui::TextEdit::singleline(&mut model.name).desired_width(220.0));
                        ui.end_row();

                        ui.label(RichText::new("Description:").color(tokens.text_secondary));
                        ui.add(egui::TextEdit::singleline(&mut model.description).desired_width(220.0));
                        ui.end_row();

                        ui.label(RichText::new("Watchdog Health:").color(tokens.warn));
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new("HB").small().color(tokens.text_muted));
                            num_f64(ui, &mut model.watchdog.heartbeat_sec)
                                .width(42.0)
                                .range(1.0..=300.0)
                                .decimals(1)
                                .suffix("s")
                                .show()
                                .on_hover_text("OPC UA watchdog heartbeat toggle period (seconds)");
                            ui.label(RichText::new("Fail").small().color(tokens.text_muted));
                            num_u32(ui, &mut model.watchdog.max_solver_failures)
                                .width(34.0)
                                .range(1..=50)
                                .show()
                                .on_hover_text("Max consecutive solver failures before auto-shed to OFF");
                            ui.label(RichText::new("Miss").small().color(tokens.text_muted));
                            num_u32(ui, &mut model.watchdog.max_missed_cycles)
                                .width(34.0)
                                .range(1..=50)
                                .show()
                                .on_hover_text("Max consecutive missed scan cycles before auto-shed");
                            ui.label(RichText::new("MinCV/MV").small().color(tokens.text_muted));
                            num_u32(ui, &mut model.watchdog.min_good_cvs)
                                .width(32.0)
                                .range(0..=100)
                                .show()
                                .on_hover_text("Minimum good CVs required to stay ON");
                            num_u32(ui, &mut model.watchdog.min_good_mvs)
                                .width(32.0)
                                .range(0..=100)
                                .show()
                                .on_hover_text("Minimum active RCAS MVs required to stay ON");
                        });
                        ui.end_row();
                    });
                });
            });

            tokens.card_block(&mut cols[1], |ui| {
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        tokens.section_micro_label(ui, "Horizons & Solver Tuning", tokens.info);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            card_help_button(ui, HelpTopic::ConfigHorizonsTuning, tokens, tokens.info);
                        });
                    });
                    ui.add_space(4.0);
                    egui::Grid::new("tuning_grid").num_columns(4).spacing([10.0, 5.0]).show(ui, |ui| {
                        ui.label(RichText::new("Sample Time (s):").color(tokens.text_secondary));
                        let mut ts_val = model.sample_time;
                        if num_f64(ui, &mut ts_val)
                            .width(58.0)
                            .range(0.5..=600.0)
                            .decimals(2)
                            .suffix("s")
                            .show()
                            .on_hover_text("Controller execution interval (resamples StepResponse curves automatically)")
                            .changed()
                        {
                            let cur_ttss = model.tss_minutes();
                            model.set_timing(ts_val, cur_ttss);
                        }
                        ui.label(RichText::new("Master TTSS:").color(tokens.text_secondary));
                        let mut ttss_val = model.tss_minutes();
                        if num_f64(ui, &mut ttss_val)
                            .width(58.0)
                            .range(1.0..=1440.0)
                            .decimals(1)
                            .suffix("min")
                            .show()
                            .on_hover_text("Time to Steady State (resamples/extends StepResponse curves automatically)")
                            .changed()
                        {
                            let cur_ts = model.sample_time;
                            model.set_timing(cur_ts, ttss_val);
                        }
                        ui.end_row();

                        ui.label(RichText::new("Pred Horizon (P):").color(tokens.text_secondary));
                        if num_usize(ui, &mut model.prediction_horizon)
                            .width(58.0)
                            .range(5..=600)
                            .show()
                            .changed()
                        {
                            model.control_horizon = model.control_horizon.clamp(1, model.prediction_horizon);
                            model.sync_dimensions();
                        }
                        ui.label(RichText::new("Control Horizon (M):").color(tokens.text_secondary));
                        ui.horizontal(|ui| {
                            num_usize(ui, &mut model.control_horizon)
                                .width(46.0)
                                .range(1..=model.prediction_horizon)
                                .show();
                            ui.checkbox(&mut model.move_blocking, "Move Blocking")
                                .on_hover_text("Increasing-spacing move blocking: places M moves across ~75% of P (first 3 scans exact, then smoothly widening blocks)");
                        });
                        ui.end_row();

                        ui.label(RichText::new("Robustness:").color(tokens.text_secondary));
                        ui.horizontal(|ui| {
                            num_f64(ui, &mut model.robustness)
                                .width(58.0)
                                .range(0.0..=10.0)
                                .decimals(1)
                                .show()
                                .on_hover_text("Master dynamic detuning factor (0.0 = Nominal .. 10.0 = Conservative; scales R and damps bias feedback without altering steady-state optimum)");
                            let r_mult = 10.0_f64.powf(0.2 * model.robustness.clamp(0.0, 10.0));
                            ui.label(
                                RichText::new(if model.robustness <= 1e-6 {
                                    "Nominal".to_string()
                                } else {
                                    format!("R×{:.1}", r_mult)
                                })
                                .small()
                                .monospace()
                                .color(if model.robustness > 1e-6 { tokens.warn } else { tokens.text_muted }),
                            );
                        });
                        ui.label(RichText::new("Solver Tol / Iter:").color(tokens.text_secondary));
                        ui.horizontal(|ui| {
                            num_f64(ui, &mut model.solver_tolerance)
                                .width(68.0)
                                .range(1e-8..=1e-2)
                                .decimals(6)
                                .show();
                            num_usize(ui, &mut model.max_iterations)
                                .width(46.0)
                                .range(20..=500)
                                .show();
                        });
                        ui.end_row();
                    });
                });
            });
        });

        ui.add_space(10.0);

        // --- MVs Card (Inputs) ---
        tokens.card_block(ui, |ui| {
            ui.horizontal(|ui| {
                tokens.section_micro_label(ui, "Manipulated Variables (MVs)", tokens.info);
                if ui.small_button("+ Add MV").clicked() {
                    let next_idx = model.mvs.len() + 1;
                    model.mvs.push(StudioMv::new(next_idx));
                    model.sync_dimensions();
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    card_help_button(ui, HelpTopic::ConfigMvs, tokens, tokens.info);
                });
            });
            ui.add_space(5.0);

            let mut mv_to_remove: Option<usize> = None;
            let mut mv_renames: Vec<(String, String)> = Vec::new();
            egui::ScrollArea::horizontal().id_salt("mv_table_scroll").show(ui, |ui| {
                TableBuilder::new(ui)
                    .id_salt("cfg_mv_tbl")
                    .striped(true)
                    .resizable(false)
                    .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                    .column(Column::exact(126.0).clip(true)) // Tag
                    .column(Column::exact(54.0).clip(true))  // Units
                    .column(Column::exact(82.0).clip(true))  // Mode
                    .column(Column::exact(60.0).clip(true))  // LP Cost
                    .column(Column::exact(56.0).clip(true))  // R-Wt
                    .column(Column::exact(58.0).clip(true))  // MaxUp
                    .column(Column::exact(58.0).clip(true))  // MaxDn
                    .column(Column::exact(60.0).clip(true))  // SS Max
                    .column(Column::exact(60.0).clip(true))  // MinMove
                    .column(Column::exact(62.0).clip(true))  // PV-SP Tol
                    .column(Column::exact(68.0).clip(true))  // LL
                    .column(Column::exact(68.0).clip(true))  // Low
                    .column(Column::exact(68.0).clip(true))  // High
                    .column(Column::exact(68.0).clip(true))  // HH
                    .column(Column::exact(98.0).clip(true))  // Valid Lo
                    .column(Column::exact(98.0).clip(true))  // Valid Hi
                    .column(Column::exact(28.0).clip(true))  // Del
                    .header(22.0, |mut header| {
                        for (label, color) in [
                            ("Tag", tokens.text_primary),
                            ("Units", tokens.text_secondary),
                            ("Opt Type", tokens.info),
                            ("LP Cost", tokens.teal),
                            ("R-Wt", tokens.text_secondary),
                            ("MaxUp", tokens.warn),
                            ("MaxDn", tokens.warn),
                            ("SS Max", tokens.warn),
                            ("MinMove", tokens.purple),
                            ("PV-SP Tol", tokens.purple),
                            ("LL", tokens.danger),
                            ("Low", tokens.ok),
                            ("High", tokens.ok),
                            ("HH", tokens.danger),
                            ("Valid Lo", tokens.danger),
                            ("Valid Hi", tokens.danger),
                            ("", tokens.text_muted),
                        ] {
                            header.col(|ui| {
                                ui.label(RichText::new(label).small().strong().color(color));
                            });
                        }
                    })
                    .body(|mut body| {
                        for (idx, mv) in model.mvs.iter_mut().enumerate() {
                            body.row(25.0, |mut row| {
                                row.col(|ui| {
                                    let old = mv.name.clone();
                                    if ui.add(egui::TextEdit::singleline(&mut mv.name).desired_width(118.0)).changed() {
                                        mv_renames.push((old, mv.name.clone()));
                                    }
                                });
                                row.col(|ui| { ui.add(egui::TextEdit::singleline(&mut mv.units).desired_width(46.0)); });
                                row.col(|ui| {
                                    egui::ComboBox::from_id_salt(("mv_opt_type_cfg", idx))
                                        .width(74.0)
                                        .selected_text(mv.opt_type.label())
                                        .show_ui(ui, |ui| {
                                            for &opt in MvOptType::ALL {
                                                ui.selectable_value(&mut mv.opt_type, opt, opt.label());
                                            }
                                        });
                                });
                                row.col(|ui| {
                                    num_f64(ui, &mut mv.lp_cost)
                                        .width(52.0)
                                        .decimals(3)
                                        .enabled(mv.opt_type == MvOptType::MinCost)
                                        .show()
                                        .on_hover_text("> 0 minimizes MV, < 0 maximizes MV (used in Min Cost mode)");
                                });
                                row.col(|ui| { num_f64(ui, &mut mv.weight_r).width(48.0).range(0.0..=1e5).decimals(3).show(); });
                                row.col(|ui| {
                                    let old_up = mv.max_move;
                                    let was_sym = mv.max_move_down <= 0.0 || (mv.max_move_down - old_up).abs() < 1e-9;
                                    if num_f64(ui, &mut mv.max_move)
                                        .width(50.0)
                                        .range(0.0..=1e5)
                                        .decimals(3)
                                        .show()
                                        .on_hover_text("Max upward move per scan (symmetric with MaxDn until MaxDn is edited independently)")
                                        .changed()
                                        && was_sym
                                    {
                                        mv.max_move_down = 0.0;
                                    }
                                });
                                row.col(|ui| {
                                    let mut dn = mv.effective_max_move_down();
                                    if num_f64(ui, &mut dn)
                                        .width(50.0)
                                        .range(0.0..=1e5)
                                        .decimals(3)
                                        .show()
                                        .on_hover_text("Max downward move per scan (e.g. allow faster emergency cutback than opening)")
                                        .changed()
                                    {
                                        mv.max_move_down = if (dn - mv.max_move).abs() < 1e-9 { 0.0 } else { dn };
                                    }
                                });
                                row.col(|ui| { num_f64(ui, &mut mv.max_ss_move).width(52.0).range(0.0..=1e6).decimals(3).show(); });
                                row.col(|ui| { num_f64(ui, &mut mv.min_move).width(52.0).range(0.0..=1e4).decimals(3).show(); });
                                row.col(|ui| { num_f64(ui, &mut mv.mv_pv_tol).width(54.0).range(0.0..=1e5).decimals(3).show(); });
                                row.col(|ui| { num_f64(ui, &mut mv.low_low).width(60.0).decimals(3).show(); });
                                row.col(|ui| { num_f64(ui, &mut mv.low).width(60.0).decimals(3).show(); });
                                row.col(|ui| { num_f64(ui, &mut mv.high).width(60.0).decimals(3).show(); });
                                row.col(|ui| { num_f64(ui, &mut mv.high_high).width(60.0).decimals(3).show(); });
                                row.col(|ui| { edit_opt_limit(ui, &mut mv.validity_low, mv.low_low - 10.0); });
                                row.col(|ui| { edit_opt_limit(ui, &mut mv.validity_high, mv.high_high + 10.0); });
                                row.col(|ui| {
                                    if ui.small_button("×").clicked() {
                                        mv_to_remove = Some(idx);
                                    }
                                });
                            });
                        }
                    });
            });

            for (old, new) in mv_renames {
                model.propagate_variable_rename("MV", &old, &new);
            }
            if let Some(idx) = mv_to_remove {
                if model.mvs.len() > 1 {
                    model.remove_mv_col(idx);
                }
            }
        });

        ui.add_space(10.0);

        // --- DVs Card (Feedforward Inputs) ---
        tokens.card_block(ui, |ui| {
            ui.horizontal(|ui| {
                tokens.section_micro_label(ui, "Disturbance Variables (DVs — Feedforward)", tokens.pink);
                if ui.small_button("+ Add DV").clicked() {
                    let next_idx = model.dvs.len() + 1;
                    model.dvs.push(StudioDv::new(next_idx));
                    model.sync_dimensions();
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    card_help_button(ui, HelpTopic::ConfigDvs, tokens, tokens.pink);
                });
            });
            ui.add_space(5.0);

            let mut dv_to_remove: Option<usize> = None;
            let mut dv_renames: Vec<(String, String)> = Vec::new();
            if !model.dvs.is_empty() {
                egui::ScrollArea::horizontal().id_salt("dv_table_scroll").show(ui, |ui| {
                    TableBuilder::new(ui)
                        .id_salt("cfg_dv_tbl")
                        .striped(true)
                        .resizable(false)
                        .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                        .column(Column::exact(126.0).clip(true))
                        .column(Column::exact(160.0).clip(true))
                        .column(Column::exact(58.0).clip(true))
                        .column(Column::exact(68.0).clip(true))
                        .column(Column::exact(68.0).clip(true))
                        .column(Column::exact(68.0).clip(true))
                        .column(Column::exact(98.0).clip(true))
                        .column(Column::exact(98.0).clip(true))
                        .column(Column::exact(28.0).clip(true))
                        .header(22.0, |mut header| {
                            for label in ["Tag", "Description", "Units", "TypMove", "Low", "High", "Valid Lo", "Valid Hi", ""] {
                                header.col(|ui| {
                                    ui.label(RichText::new(label).small().strong().color(tokens.text_secondary));
                                });
                            }
                        })
                        .body(|mut body| {
                            for (idx, dv) in model.dvs.iter_mut().enumerate() {
                                body.row(25.0, |mut row| {
                                    row.col(|ui| {
                                        let old = dv.name.clone();
                                        if ui.add(egui::TextEdit::singleline(&mut dv.name).desired_width(118.0)).changed() {
                                            dv_renames.push((old, dv.name.clone()));
                                        }
                                    });
                                    row.col(|ui| { ui.add(egui::TextEdit::singleline(&mut dv.description).desired_width(152.0)); });
                                    row.col(|ui| { ui.add(egui::TextEdit::singleline(&mut dv.units).desired_width(50.0)); });
                                    row.col(|ui| { num_f64(ui, &mut dv.typical_move).width(60.0).range(0.001..=1e6).decimals(3).show(); });
                                    row.col(|ui| { num_f64(ui, &mut dv.low).width(60.0).decimals(3).show(); });
                                    row.col(|ui| { num_f64(ui, &mut dv.high).width(60.0).decimals(3).show(); });
                                    row.col(|ui| { edit_opt_limit(ui, &mut dv.validity_low, dv.low - 10.0); });
                                    row.col(|ui| { edit_opt_limit(ui, &mut dv.validity_high, dv.high + 10.0); });
                                    row.col(|ui| {
                                        if ui.small_button("×").clicked() {
                                            dv_to_remove = Some(idx);
                                        }
                                    });
                                });
                            }
                        });
                });
            }

            for (old, new) in dv_renames {
                model.propagate_variable_rename("DV", &old, &new);
            }
            if let Some(idx) = dv_to_remove {
                model.remove_dv_col(idx);
            }
        });

        ui.add_space(10.0);

        // --- CVs Card (Outputs) ---
        tokens.card_block(ui, |ui| {
            ui.horizontal(|ui| {
                tokens.section_micro_label(ui, "Controlled Variables (CVs)", tokens.accent_master);
                if ui.small_button("+ Add CV").clicked() {
                    let next_idx = model.cvs.len() + 1;
                    model.cvs.push(StudioCv::new(next_idx));
                    model.sync_dimensions();
                }
                ui.separator();
                if ui
                    .selectable_label(cv_view == CvTableView::LimitsAndTuning, "Limits & Tuning (Split Ranks / SS & Dyn ECE)")
                    .clicked()
                {
                    cv_view = CvTableView::LimitsAndTuning;
                }
                if ui
                    .selectable_label(cv_view == CvTableView::RampsAnalyzersValidity, "Observer, Ramps, Analyzers & Validity")
                    .clicked()
                {
                    cv_view = CvTableView::RampsAnalyzersValidity;
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    card_help_button(ui, HelpTopic::ConfigCvs, tokens, tokens.accent_master);
                });
            });
            ui.add_space(5.0);

            let mut cv_to_remove: Option<usize> = None;
            let mut cv_renames: Vec<(String, String)> = Vec::new();
            egui::ScrollArea::horizontal().id_salt("cv_table_scroll").show(ui, |ui| {
                match cv_view {
                    CvTableView::LimitsAndTuning => {
                        TableBuilder::new(ui)
                            .id_salt("cfg_cv_limits_tbl")
                            .striped(true)
                            .resizable(false)
                            .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                            .column(Column::exact(126.0).clip(true)) // Tag
                            .column(Column::exact(54.0).clip(true))  // Units
                            .column(Column::exact(48.0).clip(true))  // Rank Hi
                            .column(Column::exact(48.0).clip(true))  // Rank Lo
                            .column(Column::exact(62.0).clip(true))  // SS ECE Hi
                            .column(Column::exact(62.0).clip(true))  // SS ECE Lo
                            .column(Column::exact(62.0).clip(true))  // Dyn ECE Hi
                            .column(Column::exact(62.0).clip(true))  // Dyn ECE Lo
                            .column(Column::exact(60.0).clip(true))  // LP Cost
                            .column(Column::exact(68.0).clip(true))  // LL
                            .column(Column::exact(68.0).clip(true))  // Low
                            .column(Column::exact(68.0).clip(true))  // High
                            .column(Column::exact(68.0).clip(true))  // HH
                            .column(Column::exact(28.0).clip(true))  // Del
                            .header(22.0, |mut header| {
                                for (label, color) in [
                                    ("Tag", tokens.text_primary),
                                    ("Units", tokens.text_secondary),
                                    ("Rk Hi", tokens.warn),
                                    ("Rk Lo", tokens.warn),
                                    ("SS Hi", tokens.purple),
                                    ("SS Lo", tokens.purple),
                                    ("Dyn Hi", tokens.teal),
                                    ("Dyn Lo", tokens.teal),
                                    ("LP Cost", tokens.teal),
                                    ("LL", tokens.danger),
                                    ("Low", tokens.ok),
                                    ("High", tokens.ok),
                                    ("HH", tokens.danger),
                                    ("", tokens.text_muted),
                                ] {
                                    header.col(|ui| {
                                        ui.label(RichText::new(label).small().strong().color(color));
                                    });
                                }
                            })
                            .body(|mut body| {
                                for (idx, cv) in model.cvs.iter_mut().enumerate() {
                                    body.row(25.0, |mut row| {
                                        row.col(|ui| {
                                            let old = cv.name.clone();
                                            if ui.add(egui::TextEdit::singleline(&mut cv.name).desired_width(118.0)).changed() {
                                                cv_renames.push((old, cv.name.clone()));
                                            }
                                        });
                                        row.col(|ui| { ui.add(egui::TextEdit::singleline(&mut cv.units).desired_width(46.0)); });
                                        row.col(|ui| { num_rank(ui, &mut cv.rank).width(40.0).show(); });
                                        row.col(|ui| { num_rank(ui, &mut cv.rank_low).width(40.0).show(); });
                                        row.col(|ui| { num_ece(ui, &mut cv.ece_high).width(54.0).decimals(3).show(); });
                                        row.col(|ui| { num_ece(ui, &mut cv.ece_low).width(54.0).decimals(3).show(); });
                                        row.col(|ui| { num_ece(ui, &mut cv.dyn_ece_high).width(54.0).decimals(3).show(); });
                                        row.col(|ui| { num_ece(ui, &mut cv.dyn_ece_low).width(54.0).decimals(3).show(); });
                                        row.col(|ui| { num_f64(ui, &mut cv.lp_cost).width(52.0).decimals(3).show(); });
                                        row.col(|ui| { num_f64(ui, &mut cv.low_low).width(60.0).decimals(3).show(); });
                                        row.col(|ui| { num_f64(ui, &mut cv.low).width(60.0).decimals(3).show(); });
                                        row.col(|ui| { num_f64(ui, &mut cv.high).width(60.0).decimals(3).show(); });
                                        row.col(|ui| { num_f64(ui, &mut cv.high_high).width(60.0).decimals(3).show(); });
                                        row.col(|ui| {
                                            if ui.small_button("×").clicked() {
                                                cv_to_remove = Some(idx);
                                            }
                                        });
                                    });
                                }
                            });
                    }
                    CvTableView::RampsAnalyzersValidity => {
                        TableBuilder::new(ui)
                            .id_salt("cfg_cv_ramps_tbl")
                            .striped(true)
                            .resizable(false)
                            .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                            .column(Column::exact(126.0).clip(true)) // Tag
                            .column(Column::exact(84.0).clip(true))  // Stability
                            .column(Column::exact(118.0).clip(true)) // Observer (Kalman)
                            .column(Column::exact(68.0).clip(true))  // Dist Tau
                            .column(Column::exact(68.0).clip(true))  // Anlz Delay
                            .column(Column::exact(68.0).clip(true))  // P_start
                            .column(Column::exact(92.0).clip(true))  // Transform
                            .column(Column::exact(72.0).clip(true))  // Ramp Horizon
                            .column(Column::exact(72.0).clip(true))  // Max Imbalance
                            .column(Column::exact(64.0).clip(true))  // Ramp Rot
                            .column(Column::exact(78.0).clip(true))  // Intermittent
                            .column(Column::exact(72.0).clip(true))  // Timeout
                            .column(Column::exact(56.0).clip(true))  // Bias Flt
                            .column(Column::exact(96.0).clip(true))  // Valid Lo
                            .column(Column::exact(96.0).clip(true))  // Valid Hi
                            .header(22.0, |mut header| {
                                for (label, color) in [
                                    ("Tag", tokens.text_primary),
                                    ("Stability", tokens.warn),
                                    ("Observer", tokens.info),
                                    ("Dist τ", tokens.info),
                                    ("Delay", tokens.purple),
                                    ("P_start", tokens.info),
                                    ("Transform", tokens.teal),
                                    ("Ramp Hor", tokens.warn),
                                    ("Max Imbal", tokens.warn),
                                    ("Ramp Rot", tokens.warn),
                                    ("Intermittent", tokens.purple),
                                    ("Timeout", tokens.purple),
                                    ("Bias Flt", tokens.text_secondary),
                                    ("Valid Lo", tokens.danger),
                                    ("Valid Hi", tokens.danger),
                                ] {
                                    header.col(|ui| {
                                        ui.label(RichText::new(label).small().strong().color(color));
                                    });
                                }
                            })
                            .body(|mut body| {
                                for (idx, cv) in model.cvs.iter_mut().enumerate() {
                                    body.row(25.0, |mut row| {
                                        row.col(|ui| { ui.label(RichText::new(&cv.name).strong()); });
                                        row.col(|ui| {
                                            let lbl = if cv.is_integrating { "Integrating" } else { "Stable" };
                                            let col = if cv.is_integrating { tokens.warn } else { tokens.ok };
                                            if ui.small_button(RichText::new(lbl).color(col)).clicked() {
                                                cv.is_integrating = !cv.is_integrating;
                                            }
                                        });
                                        row.col(|ui| {
                                            if cv.is_integrating {
                                                ui.label(RichText::new("Dual-Int Ramp").small().color(tokens.warn))
                                                    .on_hover_text("Integrating CVs automatically use the dual-integrator ramp observer");
                                            } else {
                                                let col = match cv.disturbance_model {
                                                    DisturbanceModel::OutputStep => tokens.text_secondary,
                                                    DisturbanceModel::InputDisturbance => tokens.info,
                                                    DisturbanceModel::OutputRamp => tokens.teal,
                                                };
                                                egui::ComboBox::from_id_salt(("cv_dist_obs", idx))
                                                    .width(110.0)
                                                    .selected_text(RichText::new(cv.disturbance_model.short_label()).small().color(col))
                                                    .show_ui(ui, |ui| {
                                                        for &m in DisturbanceModel::ALL {
                                                            ui.selectable_value(&mut cv.disturbance_model, m, m.label());
                                                        }
                                                    });
                                            }
                                        });
                                        row.col(|ui| {
                                            if !cv.is_integrating && cv.disturbance_model != DisturbanceModel::OutputStep {
                                                if cv.disturbance_tau_min <= 1e-6 {
                                                    let mut v = 0.0;
                                                    if num_f64(ui, &mut v)
                                                        .width(58.0)
                                                        .range(0.0..=1440.0)
                                                        .decimals(1)
                                                        .suffix("m")
                                                        .show()
                                                        .on_hover_text("Disturbance lag τ in minutes (0 = Auto estimated from step-response lag)")
                                                        .changed()
                                                    {
                                                        cv.disturbance_tau_min = v;
                                                    }
                                                } else {
                                                    num_f64(ui, &mut cv.disturbance_tau_min)
                                                        .width(58.0)
                                                        .range(0.0..=1440.0)
                                                        .decimals(1)
                                                        .suffix("m")
                                                        .show()
                                                        .on_hover_text("Disturbance lag τ in minutes (0 = Auto estimated from step-response lag)");
                                                }
                                            } else {
                                                ui.label(RichText::new("—").color(tokens.text_muted));
                                            }
                                        });
                                        row.col(|ui| {
                                            num_f64(ui, &mut cv.analyzer_delay_min)
                                                .width(56.0)
                                                .range(0.0..=240.0)
                                                .decimals(1)
                                                .suffix("m")
                                                .show()
                                                .on_hover_text("Analyzer sample/transport delay (minutes) for deadtime-compensated bias. Leave at 0m if deadtime is already baked into the MV/CV step curves; use for unshifted models or late lab samples.");
                                        });
                                        row.col(|ui| {
                                            num_f64(ui, &mut cv.prediction_start_min)
                                                .width(56.0)
                                                .range(0.0..=240.0)
                                                .decimals(1)
                                                .suffix("m")
                                                .show()
                                                .on_hover_text("Stage-2 coincidence start window P_start in minutes (0 = Auto skip initial MV deadtime; set > 0 to skip inverse-response dips)");
                                        });
                                        row.col(|ui| {
                                            let lbl = cv.transform.short_label();
                                            let col = if cv.transform.is_active() { tokens.teal } else { tokens.text_muted };
                                            if ui
                                                .small_button(RichText::new(lbl).color(col))
                                                .on_hover_text("Configure Piecewise Linear (PWL) or Log nonlinear transform")
                                                .clicked()
                                            {
                                                xf_edit_idx = Some(idx);
                                            }
                                        });
                                        row.col(|ui| {
                                            if cv.is_integrating {
                                                num_f64(ui, &mut cv.ramp_horizon_min).width(50.0).range(1.0..=1440.0).decimals(1).suffix("m").show();
                                            } else {
                                                ui.label(RichText::new("—").color(tokens.text_muted));
                                            }
                                        });
                                        row.col(|ui| {
                                            if cv.is_integrating {
                                                num_f64(ui, &mut cv.ramp_max_imbalance).width(64.0).range(0.0..=1e6).decimals(3).show();
                                            } else {
                                                ui.label(RichText::new("—").color(tokens.text_muted));
                                            }
                                        });
                                        row.col(|ui| {
                                            if cv.is_integrating {
                                                num_f64(ui, &mut cv.ramp_rotation).width(56.0).range(0.1..=10.0).decimals(2).show();
                                            } else {
                                                ui.label(RichText::new("—").color(tokens.text_muted));
                                            }
                                        });
                                        row.col(|ui| {
                                            ui.checkbox(&mut cv.is_intermittent, "Lab/GC")
                                                .on_hover_text("Update bias only when PV changes; hold bias constant between analyzer samples");
                                        });
                                        row.col(|ui| {
                                            if cv.is_intermittent {
                                                num_f64(ui, &mut cv.intermittent_timeout_min).width(50.0).range(1.0..=1440.0).decimals(1).suffix("m").show();
                                            } else {
                                                ui.label(RichText::new("—").color(tokens.text_muted));
                                            }
                                        });
                                        row.col(|ui| {
                                            num_f64(ui, &mut cv.bias_filter).width(48.0).range(0.01..=1.0).decimals(2).show();
                                        });
                                        row.col(|ui| {
                                            edit_opt_limit(ui, &mut cv.validity_low, cv.low_low - 10.0);
                                        });
                                        row.col(|ui| {
                                            edit_opt_limit(ui, &mut cv.validity_high, cv.high_high + 10.0);
                                        });
                                    });
                                }
                            });
                    }
                }
            });

            for (old, new) in cv_renames {
                model.propagate_variable_rename("CV", &old, &new);
            }
            if let Some(idx) = cv_to_remove {
                if model.cvs.len() > 1 {
                    model.remove_cv_row(idx);
                }
            }
        });
    });

    if let Some(cv_idx) = xf_edit_idx {
        if cv_idx < model.cvs.len() {
            let mut open = true;
            let cv = &mut model.cvs[cv_idx];
            show_transform_editor_modal(
                ui.ctx(),
                ("master_cv_xf_modal", cv_idx),
                &cv.name,
                cv.low,
                cv.high,
                &mut cv.transform,
                &mut open,
                tokens,
            );
            if !open {
                xf_edit_idx = None;
            }
        } else {
            xf_edit_idx = None;
        }
    }

    ui.ctx().data_mut(|d| {
        d.insert_temp(view_id, cv_view);
        d.insert_temp(xf_edit_id, xf_edit_idx);
    });
}

/// Reusable floating Nonlinear Transform Editor modal (shared by Configuration & Case Variables).
/// Supports Identity, Log(y + offset), and strictly monotonic Piecewise Linear (PWL) tables + 1-click valve presets.
pub fn show_transform_editor_modal(
    ctx: &egui::Context,
    id_salt: impl std::hash::Hash,
    var_name: &str,
    range_lo: f64,
    range_hi: f64,
    transform: &mut VariableTransform,
    open: &mut bool,
    tokens: &ThemeTokens,
) {
    let (lo, hi) = if range_hi > range_lo + 1e-6 {
        (range_lo, range_hi)
    } else {
        (0.0, 100.0)
    };
    let mut close_clicked = false;

    egui::Window::new(format!("Nonlinear Transform — {}", var_name))
        .id(egui::Id::new(id_salt))
        .open(open)
        .collapsible(false)
        .resizable(false)
        .min_width(560.0)
        .max_width(560.0)
        .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
        .show(ctx, |ui| {
            // Type / Preset bar
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Type:").small().strong().color(tokens.info));
                let is_none = matches!(transform, VariableTransform::None);
                let is_log = matches!(transform, VariableTransform::Log { .. });
                let is_pwl = matches!(transform, VariableTransform::PiecewiseLinear { .. });

                if ui.selectable_label(is_none, "None (Linear)").clicked() {
                    *transform = VariableTransform::None;
                }
                if ui.selectable_label(is_log, "Log (Impurity)").clicked() && !is_log {
                    *transform = VariableTransform::Log { offset: 0.01 };
                }
                if ui.selectable_label(is_pwl, "Piecewise Linear (PWL)").clicked() && !is_pwl {
                    *transform = VariableTransform::PiecewiseLinear {
                        points: vec![(lo, lo), (0.5 * (lo + hi), 0.5 * (lo + hi)), (hi, hi)],
                    };
                }
            });

            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Valve / Plant Presets:").small().color(tokens.text_muted));
                if ui.small_button("Equal-% Valve (9pt)").clicked() {
                    *transform = VariableTransform::preset_equal_pct_valve(lo, hi);
                }
                if ui.small_button("Quick-Opening Valve (9pt)").clicked() {
                    *transform = VariableTransform::preset_quick_opening_valve(lo, hi);
                }
            });

            ui.add_space(6.0);

            // Live Forward Transform Curve Plot (Raw EU -> Transformed Xf)
            let mut curve_pts = Vec::with_capacity(65);
            let mut diag_pts = Vec::with_capacity(2);
            let (p_lo, p_hi) = match transform {
                VariableTransform::PiecewiseLinear { points } if points.len() >= 2 => {
                    let min_x = points.iter().map(|p| p.0).fold(f64::INFINITY, f64::min);
                    let max_x = points.iter().map(|p| p.0).fold(f64::NEG_INFINITY, f64::max);
                    if max_x > min_x + 1e-6 { (min_x, max_x) } else { (lo, hi) }
                }
                _ => (lo, hi),
            };
            for i in 0..=64 {
                let x = p_lo + (i as f64 / 64.0) * (p_hi - p_lo);
                curve_pts.push([x, transform.forward(x)]);
            }
            diag_pts.push([p_lo, p_lo]);
            diag_pts.push([p_hi, p_hi]);

            crate::ui::configure_plot(
                Plot::new(("xf_preview_plot", var_name))
                    .height(175.0)
                    .x_axis_label("Raw Engineering Units (EU)")
                    .y_axis_label("Transformed (Xf)"),
                false,
            )
            .show(ui, |plot_ui| {
                if !matches!(transform, VariableTransform::Log { .. }) {
                    plot_ui.line(
                        Line::new(PlotPoints::new(diag_pts))
                            .color(tokens.text_muted.gamma_multiply(0.5))
                            .style(LineStyle::dashed_loose())
                            .width(1.2)
                            .name("Identity (1:1)"),
                    );
                }
                plot_ui.line(
                    Line::new(PlotPoints::new(curve_pts))
                        .color(tokens.teal)
                        .width(2.4)
                        .name("Transform f(EU)"),
                );
            });

            ui.add_space(6.0);

            match transform {
                VariableTransform::None => {
                    ui.label(
                        RichText::new("Linear pass-through (no nonlinear transform applied).")
                            .small()
                            .color(tokens.text_muted),
                    );
                }
                VariableTransform::Log { offset } => {
                    ui.horizontal(|ui| {
                        ui.label("Formula:  Xf = ln( max(EU + offset, 1e-9) )    Offset:");
                        num_f64(ui, offset).width(74.0).range(-1e6..=1e6).decimals(4).show();
                    });
                    ui.label(
                        RichText::new("Ideal for trace overhead/bottoms composition analyzers (e.g. C5 in distillate).")
                            .small()
                            .color(tokens.text_muted),
                    );
                }
                VariableTransform::PiecewiseLinear { points } => {
                    ui.horizontal(|ui| {
                        if ui.small_button("+ Add Breakpoint").clicked() {
                            let (nx, ny) = points
                                .last()
                                .map(|&(x, y)| (x + (hi - lo) * 0.1, y + (hi - lo) * 0.1))
                                .unwrap_or((hi, hi));
                            points.push((nx, ny));
                        }
                        if ui.small_button("Sort by EU").clicked() {
                            points.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
                        }
                        ui.label(
                            RichText::new(format!("{} points (keep strictly monotonic for clean inverse)", points.len()))
                                .small()
                                .color(tokens.text_muted),
                        );
                    });
                    ui.add_space(4.0);
                    let mut rm_idx: Option<usize> = None;
                    egui::ScrollArea::vertical().max_height(160.0).show(ui, |ui| {
                        egui::Grid::new(("pwl_table_grid", var_name))
                            .striped(true)
                            .spacing([12.0, 4.0])
                            .show(ui, |ui| {
                                ui.label(RichText::new("#").small().strong().color(tokens.text_muted));
                                ui.label(RichText::new("Raw EU").small().strong().color(tokens.info));
                                ui.label(RichText::new("Transformed Xf").small().strong().color(tokens.teal));
                                ui.label("");
                                ui.end_row();
                                let n_pts = points.len();
                                for (i, (eu, xf)) in points.iter_mut().enumerate() {
                                    ui.label(RichText::new(format!("{}", i + 1)).small().color(tokens.text_muted));
                                    num_f64(ui, eu).width(84.0).decimals(4).show();
                                    num_f64(ui, xf).width(84.0).decimals(4).show();
                                    if n_pts > 2 && ui.small_button("×").clicked() {
                                        rm_idx = Some(i);
                                    } else {
                                        ui.label("");
                                    }
                                    ui.end_row();
                                }
                            });
                    });
                    if let Some(i) = rm_idx {
                        points.remove(i);
                    }
                }
            }

            ui.add_space(6.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Done").clicked() {
                    close_clicked = true;
                }
            });
        });

    if close_clicked {
        *open = false;
    }
}
