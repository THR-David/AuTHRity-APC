// src/ui/variables.rs
// Controller Configuration:
//   • Model Metadata, Horizons & Solver Tuning, Controller Watchdog & Health
//   • CVs Table (Split Rank Hi/Lo, SS ECE vs. Dyn ECE, Intermittent Analyzers, Ramp Parameters, Validity Clamps)
//   • MVs Table (Move Suppression, Max Move, SS Move Limit, Min Move Deadband, PV-SP Windup Tol, Validity Clamps)
//   • DVs Table (Typical Move, Limits, Validity Clamps)

use crate::model::{
    CvModeChoice, MvModeChoice, StudioCv, StudioDv, StudioModel, StudioMv, VariableTransform,
};
use crate::theme::ThemeTokens;
use eframe::egui::{self, RichText};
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
        if ui.checkbox(&mut active, "").changed() {
            *val = if active { Some(default_seed) } else { None };
        }
        if let Some(v) = val.as_mut() {
            ui.add(egui::DragValue::new(v).speed(1.0));
        } else {
            ui.label(RichText::new("off").small().color(ui.visuals().weak_text_color()));
        }
    });
}

pub fn show(ui: &mut egui::Ui, model: &mut StudioModel, tokens: &ThemeTokens) {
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
                    tokens.section_micro_label(ui, "Model Metadata & Watchdog", tokens.accent_master);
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
                            ui.add(egui::DragValue::new(&mut model.watchdog.heartbeat_sec).speed(1.0).range(1.0..=300.0).suffix("s"))
                                .on_hover_text("OPC UA watchdog heartbeat toggle period (seconds)");
                            ui.label(RichText::new("Fail").small().color(tokens.text_muted));
                            ui.add(egui::DragValue::new(&mut model.watchdog.max_solver_failures).range(1..=50))
                                .on_hover_text("Max consecutive solver failures before auto-shed to OFF");
                            ui.label(RichText::new("Miss").small().color(tokens.text_muted));
                            ui.add(egui::DragValue::new(&mut model.watchdog.max_missed_cycles).range(1..=50))
                                .on_hover_text("Max consecutive missed scan cycles before auto-shed");
                            ui.label(RichText::new("MinCV/MV").small().color(tokens.text_muted));
                            ui.add(egui::DragValue::new(&mut model.watchdog.min_good_cvs).range(0..=100))
                                .on_hover_text("Minimum good CVs required to stay ON");
                            ui.add(egui::DragValue::new(&mut model.watchdog.min_good_mvs).range(0..=100))
                                .on_hover_text("Minimum active RCAS MVs required to stay ON");
                        });
                        ui.end_row();
                    });
                });
            });

            tokens.card_block(&mut cols[1], |ui| {
                ui.vertical(|ui| {
                    tokens.section_micro_label(ui, "Horizons & Solver Tuning", tokens.info);
                    ui.add_space(4.0);
                    egui::Grid::new("tuning_grid").num_columns(4).spacing([10.0, 5.0]).show(ui, |ui| {
                        ui.label(RichText::new("Sample Time (s):").color(tokens.text_secondary));
                        let mut ts_val = model.sample_time;
                        if ui
                            .add(egui::DragValue::new(&mut ts_val).speed(1.0).range(0.5..=600.0).suffix(" s"))
                            .on_hover_text("Controller execution interval (resamples StepResponse curves automatically)")
                            .changed()
                        {
                            let cur_ttss = model.tss_minutes();
                            model.set_timing(ts_val, cur_ttss);
                        }
                        ui.label(RichText::new("Master TTSS:").color(tokens.text_secondary));
                        let mut ttss_val = model.tss_minutes();
                        if ui
                            .add(egui::DragValue::new(&mut ttss_val).speed(5.0).range(1.0..=1440.0).suffix(" min"))
                            .on_hover_text("Time to Steady State (resamples/extends StepResponse curves automatically)")
                            .changed()
                        {
                            let cur_ts = model.sample_time;
                            model.set_timing(cur_ts, ttss_val);
                        }
                        ui.end_row();

                        ui.label(RichText::new("Pred Horizon (P):").color(tokens.text_secondary));
                        if ui
                            .add(egui::DragValue::new(&mut model.prediction_horizon).speed(1).range(5..=600))
                            .changed()
                        {
                            model.control_horizon = model.control_horizon.clamp(1, model.prediction_horizon);
                            model.sync_dimensions();
                        }
                        ui.label(RichText::new("Control Horizon (M):").color(tokens.text_secondary));
                        ui.add(egui::DragValue::new(&mut model.control_horizon).speed(1).range(1..=model.prediction_horizon));
                        ui.end_row();

                        ui.label(RichText::new("Terminal Weight:").color(tokens.text_secondary));
                        ui.add(egui::DragValue::new(&mut model.terminal_weight_factor).speed(0.1).range(1.0..=50.0));
                        ui.label(RichText::new("Solver Tol / Iter:").color(tokens.text_secondary));
                        ui.horizontal(|ui| {
                            ui.add(egui::DragValue::new(&mut model.solver_tolerance).speed(1e-6).range(1e-8..=1e-2));
                            ui.add(egui::DragValue::new(&mut model.max_iterations).speed(5).range(20..=500));
                        });
                        ui.end_row();
                    });
                });
            });
        });

        ui.add_space(10.0);

        // --- CVs Card ---
        tokens.card_block(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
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
                    .selectable_label(cv_view == CvTableView::RampsAnalyzersValidity, "Ramps, Analyzers & Validity")
                    .clicked()
                {
                    cv_view = CvTableView::RampsAnalyzersValidity;
                }
            });
            ui.add_space(5.0);

            let mut cv_to_remove: Option<usize> = None;
            egui::ScrollArea::horizontal().id_salt("cv_table_scroll").show(ui, |ui| {
                match cv_view {
                    CvTableView::LimitsAndTuning => {
                        TableBuilder::new(ui)
                            .striped(true)
                            .resizable(true)
                            .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                            .column(Column::initial(95.0)) // Tag
                            .column(Column::initial(50.0)) // Units
                            .column(Column::initial(78.0)) // Mode
                            .column(Column::initial(48.0)) // Rank Hi
                            .column(Column::initial(48.0)) // Rank Lo
                            .column(Column::initial(62.0)) // SS ECE Hi
                            .column(Column::initial(62.0)) // SS ECE Lo
                            .column(Column::initial(64.0)) // Dyn ECE Hi
                            .column(Column::initial(64.0)) // Dyn ECE Lo
                            .column(Column::initial(58.0)) // LP Cost
                            .column(Column::initial(48.0)) // Alpha
                            .column(Column::initial(54.0)) // Bias Flt
                            .column(Column::initial(54.0)) // LL
                            .column(Column::initial(54.0)) // Low
                            .column(Column::initial(54.0)) // Target
                            .column(Column::initial(54.0)) // High
                            .column(Column::initial(54.0)) // HH
                            .column(Column::initial(28.0)) // Del
                            .header(22.0, |mut header| {
                                for (label, color) in [
                                    ("Tag", tokens.text_primary),
                                    ("Units", tokens.text_secondary),
                                    ("Mode", tokens.info),
                                    ("Rk Hi", tokens.warn),
                                    ("Rk Lo", tokens.warn),
                                    ("SS Hi", tokens.purple),
                                    ("SS Lo", tokens.purple),
                                    ("Dyn Hi", tokens.teal),
                                    ("Dyn Lo", tokens.teal),
                                    ("LP Cost", tokens.teal),
                                    ("Alpha", tokens.accent_master),
                                    ("Bias", tokens.text_secondary),
                                    ("LL", tokens.danger),
                                    ("Low", tokens.ok),
                                    ("Target", tokens.accent_primary),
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
                                    body.row(24.0, |mut row| {
                                        row.col(|ui| { ui.text_edit_singleline(&mut cv.name); });
                                        row.col(|ui| { ui.text_edit_singleline(&mut cv.units); });
                                        row.col(|ui| {
                                            egui::ComboBox::from_id_salt(("cv_mode", idx))
                                                .width(72.0)
                                                .selected_text(cv.mode.label())
                                                .show_ui(ui, |ui| {
                                                    for opt in [CvModeChoice::Target, CvModeChoice::Zone, CvModeChoice::Maximize, CvModeChoice::Minimize] {
                                                        ui.selectable_value(&mut cv.mode, opt, opt.label());
                                                    }
                                                });
                                        });
                                        row.col(|ui| { ui.add(egui::DragValue::new(&mut cv.rank).range(1..=10)); });
                                        row.col(|ui| { ui.add(egui::DragValue::new(&mut cv.rank_low).range(1..=10)); });
                                        row.col(|ui| { ui.add(egui::DragValue::new(&mut cv.ece_high).speed(0.1).range(1e-4..=1e6)); });
                                        row.col(|ui| { ui.add(egui::DragValue::new(&mut cv.ece_low).speed(0.1).range(1e-4..=1e6)); });
                                        row.col(|ui| { ui.add(egui::DragValue::new(&mut cv.dyn_ece_high).speed(0.1).range(1e-4..=1e6)); });
                                        row.col(|ui| { ui.add(egui::DragValue::new(&mut cv.dyn_ece_low).speed(0.1).range(1e-4..=1e6)); });
                                        row.col(|ui| { ui.add(egui::DragValue::new(&mut cv.lp_cost).speed(0.1)); });
                                        row.col(|ui| { ui.add(egui::DragValue::new(&mut cv.alpha).speed(0.02).range(0.0..=0.99)); });
                                        row.col(|ui| { ui.add(egui::DragValue::new(&mut cv.bias_filter).speed(0.02).range(0.01..=1.0)); });
                                        row.col(|ui| { ui.add(egui::DragValue::new(&mut cv.low_low).speed(0.5)); });
                                        row.col(|ui| { ui.add(egui::DragValue::new(&mut cv.low).speed(0.5)); });
                                        row.col(|ui| { ui.add(egui::DragValue::new(&mut cv.target).speed(0.5)); });
                                        row.col(|ui| { ui.add(egui::DragValue::new(&mut cv.high).speed(0.5)); });
                                        row.col(|ui| { ui.add(egui::DragValue::new(&mut cv.high_high).speed(0.5)); });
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
                            .striped(true)
                            .resizable(true)
                            .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                            .column(Column::initial(110.0)) // Tag
                            .column(Column::initial(84.0))  // Stability
                            .column(Column::initial(92.0))  // Transform
                            .column(Column::initial(74.0))  // Ramp Horizon
                            .column(Column::initial(74.0))  // Max Imbalance
                            .column(Column::initial(62.0))  // Ramp Rot
                            .column(Column::initial(76.0))  // Intermittent
                            .column(Column::initial(74.0))  // Timeout
                            .column(Column::initial(56.0))  // Bias Flt
                            .column(Column::initial(90.0))  // Valid Lo
                            .column(Column::initial(90.0))  // Valid Hi
                            .header(22.0, |mut header| {
                                for (label, color) in [
                                    ("Tag", tokens.text_primary),
                                    ("Stability", tokens.warn),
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
                                    body.row(24.0, |mut row| {
                                        row.col(|ui| { ui.label(RichText::new(&cv.name).strong()); });
                                        row.col(|ui| {
                                            let lbl = if cv.is_integrating { "Integrating" } else { "Stable" };
                                            let col = if cv.is_integrating { tokens.warn } else { tokens.ok };
                                            if ui.small_button(RichText::new(lbl).color(col)).clicked() {
                                                cv.is_integrating = !cv.is_integrating;
                                            }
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
                                                ui.add(egui::DragValue::new(&mut cv.ramp_horizon_min).speed(5.0).range(1.0..=1440.0).suffix("m"));
                                            } else {
                                                ui.label(RichText::new("—").color(tokens.text_muted));
                                            }
                                        });
                                        row.col(|ui| {
                                            if cv.is_integrating {
                                                ui.add(egui::DragValue::new(&mut cv.ramp_max_imbalance).speed(0.1).range(0.0..=1e6));
                                            } else {
                                                ui.label(RichText::new("—").color(tokens.text_muted));
                                            }
                                        });
                                        row.col(|ui| {
                                            if cv.is_integrating {
                                                ui.add(egui::DragValue::new(&mut cv.ramp_rotation).speed(0.05).range(0.1..=10.0));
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
                                                ui.add(egui::DragValue::new(&mut cv.intermittent_timeout_min).speed(5.0).range(1.0..=1440.0).suffix("m"));
                                            } else {
                                                ui.label(RichText::new("—").color(tokens.text_muted));
                                            }
                                        });
                                        row.col(|ui| {
                                            ui.add(egui::DragValue::new(&mut cv.bias_filter).speed(0.02).range(0.01..=1.0));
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

            if let Some(idx) = cv_to_remove {
                if model.cvs.len() > 1 {
                    model.remove_cv_row(idx);
                }
            }
        });

        ui.add_space(10.0);

        // --- MVs Card ---
        tokens.card_block(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                tokens.section_micro_label(ui, "Manipulated Variables (MVs)", tokens.info);
                if ui.small_button("+ Add MV").clicked() {
                    let next_idx = model.mvs.len() + 1;
                    model.mvs.push(StudioMv::new(next_idx));
                    model.sync_dimensions();
                }
                ui.label(
                    RichText::new("SS Max: steady-state travel limit (0=off) · MinMove: valve deadband · PV-SP Tol: anti-windup guard")
                        .small()
                        .color(tokens.text_muted),
                );
            });
            ui.add_space(5.0);

            let mut mv_to_remove: Option<usize> = None;
            egui::ScrollArea::horizontal().id_salt("mv_table_scroll").show(ui, |ui| {
                TableBuilder::new(ui)
                    .striped(true)
                    .resizable(true)
                    .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                    .column(Column::initial(95.0)) // Tag
                    .column(Column::initial(50.0)) // Units
                    .column(Column::initial(78.0)) // Mode
                    .column(Column::initial(58.0)) // LP Cost
                    .column(Column::initial(52.0)) // R-Wt
                    .column(Column::initial(58.0)) // MaxMove
                    .column(Column::initial(58.0)) // SS Max
                    .column(Column::initial(58.0)) // MinMove
                    .column(Column::initial(60.0)) // PV-SP Tol
                    .column(Column::initial(54.0)) // Tgt Wt
                    .column(Column::initial(54.0)) // LL
                    .column(Column::initial(54.0)) // Low
                    .column(Column::initial(54.0)) // High
                    .column(Column::initial(54.0)) // HH
                    .column(Column::initial(88.0)) // Valid Lo
                    .column(Column::initial(88.0)) // Valid Hi
                    .column(Column::initial(28.0)) // Del
                    .header(22.0, |mut header| {
                        for (label, color) in [
                            ("Tag", tokens.text_primary),
                            ("Units", tokens.text_secondary),
                            ("Mode", tokens.info),
                            ("LP Cost", tokens.teal),
                            ("R-Wt", tokens.text_secondary),
                            ("MaxMove", tokens.warn),
                            ("SS Max", tokens.warn),
                            ("MinMove", tokens.purple),
                            ("PV-SP Tol", tokens.purple),
                            ("Tgt Wt", tokens.info),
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
                            body.row(24.0, |mut row| {
                                row.col(|ui| { ui.text_edit_singleline(&mut mv.name); });
                                row.col(|ui| { ui.text_edit_singleline(&mut mv.units); });
                                row.col(|ui| {
                                    egui::ComboBox::from_id_salt(("mv_mode", idx))
                                        .width(72.0)
                                        .selected_text(mv.mode.label())
                                        .show_ui(ui, |ui| {
                                            for opt in [MvModeChoice::Target, MvModeChoice::Maximize, MvModeChoice::Minimize] {
                                                ui.selectable_value(&mut mv.mode, opt, opt.label());
                                            }
                                        });
                                });
                                row.col(|ui| { ui.add(egui::DragValue::new(&mut mv.lp_cost).speed(0.1)); });
                                row.col(|ui| { ui.add(egui::DragValue::new(&mut mv.weight_r).speed(0.05).range(0.0..=1e5)); });
                                row.col(|ui| { ui.add(egui::DragValue::new(&mut mv.max_move).speed(0.2).range(0.0..=1e5)); });
                                row.col(|ui| { ui.add(egui::DragValue::new(&mut mv.max_ss_move).speed(0.5).range(0.0..=1e6)); });
                                row.col(|ui| { ui.add(egui::DragValue::new(&mut mv.min_move).speed(0.01).range(0.0..=1e4)); });
                                row.col(|ui| { ui.add(egui::DragValue::new(&mut mv.mv_pv_tol).speed(0.1).range(0.0..=1e5)); });
                                row.col(|ui| { ui.add(egui::DragValue::new(&mut mv.target_weight).speed(0.05).range(0.0..=1e4)); });
                                row.col(|ui| { ui.add(egui::DragValue::new(&mut mv.low_low).speed(0.5)); });
                                row.col(|ui| { ui.add(egui::DragValue::new(&mut mv.low).speed(0.5)); });
                                row.col(|ui| { ui.add(egui::DragValue::new(&mut mv.high).speed(0.5)); });
                                row.col(|ui| { ui.add(egui::DragValue::new(&mut mv.high_high).speed(0.5)); });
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

            if let Some(idx) = mv_to_remove {
                if model.mvs.len() > 1 {
                    model.remove_mv_col(idx);
                }
            }
        });

        ui.add_space(10.0);

        // --- DVs Card ---
        tokens.card_block(ui, |ui| {
            ui.horizontal(|ui| {
                tokens.section_micro_label(ui, "Disturbance Variables (DVs — Feedforward)", tokens.pink);
                if ui.small_button("+ Add DV").clicked() {
                    let next_idx = model.dvs.len() + 1;
                    model.dvs.push(StudioDv::new(next_idx));
                    model.sync_dimensions();
                }
            });
            ui.add_space(5.0);

            let mut dv_to_remove: Option<usize> = None;
            if !model.dvs.is_empty() {
                egui::ScrollArea::horizontal().id_salt("dv_table_scroll").show(ui, |ui| {
                    TableBuilder::new(ui)
                        .striped(true)
                        .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                        .column(Column::initial(105.0))
                        .column(Column::initial(150.0))
                        .column(Column::initial(58.0))
                        .column(Column::initial(64.0))
                        .column(Column::initial(64.0))
                        .column(Column::initial(64.0))
                        .column(Column::initial(88.0))
                        .column(Column::initial(88.0))
                        .column(Column::initial(30.0))
                        .header(22.0, |mut header| {
                            for label in ["Tag", "Description", "Units", "TypMove", "Low", "High", "Valid Lo", "Valid Hi", ""] {
                                header.col(|ui| {
                                    ui.label(RichText::new(label).small().strong().color(tokens.text_secondary));
                                });
                            }
                        })
                        .body(|mut body| {
                            for (idx, dv) in model.dvs.iter_mut().enumerate() {
                                body.row(24.0, |mut row| {
                                    row.col(|ui| { ui.text_edit_singleline(&mut dv.name); });
                                    row.col(|ui| { ui.text_edit_singleline(&mut dv.description); });
                                    row.col(|ui| { ui.text_edit_singleline(&mut dv.units); });
                                    row.col(|ui| { ui.add(egui::DragValue::new(&mut dv.typical_move).speed(0.5).range(0.001..=1e6)); });
                                    row.col(|ui| { ui.add(egui::DragValue::new(&mut dv.low).speed(0.5)); });
                                    row.col(|ui| { ui.add(egui::DragValue::new(&mut dv.high).speed(0.5)); });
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

            if let Some(idx) = dv_to_remove {
                model.remove_dv_col(idx);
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
                        ui.add(egui::DragValue::new(offset).speed(0.01).range(-1e6..=1e6));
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
                                    ui.add(egui::DragValue::new(eu).speed(0.5));
                                    ui.add(egui::DragValue::new(xf).speed(0.5));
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
