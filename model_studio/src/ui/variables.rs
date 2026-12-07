// src/ui/variables.rs
// Master Model Metadata, Horizons/Tuning, and CV / MV / DV Engineering Tables

use crate::model::{CvModeChoice, ModelKind, MvModeChoice, StudioCv, StudioDv, StudioModel, StudioMv};
use crate::theme::ThemeTokens;
use eframe::egui::{self, RichText};
use egui_extras::{Column, TableBuilder};

pub fn show(ui: &mut egui::Ui, model: &mut StudioModel, tokens: &ThemeTokens) {
    egui::ScrollArea::vertical().show(ui, |ui| {
        // --- Metadata & Tuning Row (Equal-Width 2-Column Split aligned to 100% Canvas) ---
        ui.columns(2, |cols| {
            tokens.card_block(&mut cols[0], |ui| {
                ui.vertical(|ui| {
                    tokens.section_micro_label(ui, "Model Metadata", tokens.accent_master);
                    ui.add_space(4.0);
                    egui::Grid::new("meta_grid").num_columns(2).spacing([10.0, 5.0]).show(ui, |ui| {
                        ui.label(RichText::new("Controller Name:").color(tokens.text_secondary));
                        ui.add(egui::TextEdit::singleline(&mut model.name).desired_width(220.0));
                        ui.end_row();

                        ui.label(RichText::new("Description:").color(tokens.text_secondary));
                        ui.add(egui::TextEdit::singleline(&mut model.description).desired_width(220.0));
                        ui.end_row();

                        ui.label(RichText::new("Model Type:").color(tokens.text_secondary));
                        ui.horizontal(|ui| {
                            if ui.selectable_label(model.kind == ModelKind::Parametric, "Parametric (FOPDT)").clicked() {
                                model.kind = ModelKind::Parametric;
                            }
                            if ui.selectable_label(model.kind == ModelKind::StepResponse, "Step Response").clicked() {
                                if model.kind != ModelKind::StepResponse {
                                    model.materialize_fopdt_to_step_coefficients();
                                    model.kind = ModelKind::StepResponse;
                                }
                            }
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
                        ui.add(egui::DragValue::new(&mut model.sample_time).speed(0.5).range(0.5..=600.0));
                        ui.label(RichText::new("Pred Horizon (P):").color(tokens.text_secondary));
                        if ui.add(egui::DragValue::new(&mut model.prediction_horizon).speed(1).range(5..=200)).changed() {
                            model.sync_dimensions();
                        }
                        ui.end_row();

                        ui.label(RichText::new("Control Horizon (M):").color(tokens.text_secondary));
                        ui.add(egui::DragValue::new(&mut model.control_horizon).speed(1).range(1..=model.prediction_horizon));
                        ui.label(RichText::new("TSS (min):").color(tokens.text_secondary));
                        ui.label(RichText::new(format!("{:.2} min", model.tss_minutes())).strong().color(tokens.ok));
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
                ui.label(
                    RichText::new("Rank: 1=highest priority · ECE Hi/Lo: engineering units · LP Cost: <0 maximize, >0 minimize · Bias Flt: (0.01..1.0]")
                        .small()
                        .color(tokens.text_muted),
                );
            });
            ui.add_space(5.0);

            let mut cv_to_remove: Option<usize> = None;
            egui::ScrollArea::horizontal().id_salt("cv_table_scroll").show(ui, |ui| {
                TableBuilder::new(ui)
                    .striped(true)
                    .resizable(true)
                    .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                    .column(Column::initial(95.0))  // Tag
                    .column(Column::initial(55.0))  // Units
                    .column(Column::initial(80.0))  // Mode
                    .column(Column::initial(46.0))  // Rank
                    .column(Column::initial(64.0))  // ECE Hi
                    .column(Column::initial(64.0))  // ECE Lo
                    .column(Column::initial(64.0))  // LP Cost
                    .column(Column::initial(56.0))  // Weight
                    .column(Column::initial(52.0))  // Alpha
                    .column(Column::initial(60.0))  // Bias Flt
                    .column(Column::initial(36.0))  // Int
                    .column(Column::initial(58.0))  // LL
                    .column(Column::initial(58.0))  // Low
                    .column(Column::initial(58.0))  // Target
                    .column(Column::initial(58.0))  // High
                    .column(Column::initial(58.0))  // HH
                    .column(Column::initial(32.0))  // Del
                    .header(22.0, |mut header| {
                        for (label, color) in [
                            ("Tag", tokens.text_primary),
                            ("Units", tokens.text_secondary),
                            ("Mode", tokens.info),
                            ("Rank", tokens.warn),
                            ("ECE Hi", tokens.purple),
                            ("ECE Lo", tokens.purple),
                            ("LP Cost", tokens.teal),
                            ("Weight", tokens.text_secondary),
                            ("Alpha", tokens.accent_master),
                            ("Bias Flt", tokens.text_secondary),
                            ("Int", tokens.text_secondary),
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
                                        .width(74.0)
                                        .selected_text(cv.mode.label())
                                        .show_ui(ui, |ui| {
                                            for opt in [CvModeChoice::Target, CvModeChoice::Zone, CvModeChoice::Maximize, CvModeChoice::Minimize] {
                                                ui.selectable_value(&mut cv.mode, opt, opt.label());
                                            }
                                        });
                                });
                                row.col(|ui| { ui.add(egui::DragValue::new(&mut cv.rank).range(1..=10)); });
                                row.col(|ui| { ui.add(egui::DragValue::new(&mut cv.ece_high).speed(0.1).range(1e-4..=1e6)); });
                                row.col(|ui| { ui.add(egui::DragValue::new(&mut cv.ece_low).speed(0.1).range(1e-4..=1e6)); });
                                row.col(|ui| { ui.add(egui::DragValue::new(&mut cv.lp_cost).speed(0.1)); });
                                row.col(|ui| { ui.add(egui::DragValue::new(&mut cv.weight).speed(0.1).range(0.0..=1e5)); });
                                row.col(|ui| { ui.add(egui::DragValue::new(&mut cv.alpha).speed(0.02).range(0.0..=0.99)); });
                                row.col(|ui| { ui.add(egui::DragValue::new(&mut cv.bias_filter).speed(0.02).range(0.01..=1.0)); });
                                row.col(|ui| { ui.checkbox(&mut cv.is_integrating, ""); });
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
            });

            if let Some(idx) = cv_to_remove {
                if model.cvs.len() > 1 {
                    model.cvs.remove(idx);
                    if idx < model.gain.len() { model.gain.remove(idx); }
                    if idx < model.tau.len() { model.tau.remove(idx); }
                    if idx < model.dead_time.len() { model.dead_time.remove(idx); }
                    if idx < model.gain_dv.len() { model.gain_dv.remove(idx); }
                    if idx < model.tau_dv.len() { model.tau_dv.remove(idx); }
                    if idx < model.dead_time_dv.len() { model.dead_time_dv.remove(idx); }
                    if idx < model.step_coefficients.len() { model.step_coefficients.remove(idx); }
                    if idx < model.dv_coefficients.len() { model.dv_coefficients.remove(idx); }
                    model.sync_dimensions();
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
                    RichText::new("LP Cost ($/unit): negative = maximize (profit), positive = minimize (utility cost)")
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
                    .column(Column::initial(55.0)) // Units
                    .column(Column::initial(80.0)) // Mode
                    .column(Column::initial(64.0)) // LP Cost
                    .column(Column::initial(56.0)) // R-Wt
                    .column(Column::initial(62.0)) // MaxMove
                    .column(Column::initial(60.0)) // Tgt Wt
                    .column(Column::initial(58.0)) // LL
                    .column(Column::initial(58.0)) // Low
                    .column(Column::initial(58.0)) // High
                    .column(Column::initial(58.0)) // HH
                    .column(Column::initial(32.0)) // Del
                    .header(22.0, |mut header| {
                        for (label, color) in [
                            ("Tag", tokens.text_primary),
                            ("Units", tokens.text_secondary),
                            ("Mode", tokens.info),
                            ("LP Cost", tokens.teal),
                            ("R-Wt", tokens.text_secondary),
                            ("MaxMove", tokens.warn),
                            ("Tgt Wt", tokens.info),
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
                        for (idx, mv) in model.mvs.iter_mut().enumerate() {
                            body.row(24.0, |mut row| {
                                row.col(|ui| { ui.text_edit_singleline(&mut mv.name); });
                                row.col(|ui| { ui.text_edit_singleline(&mut mv.units); });
                                row.col(|ui| {
                                    egui::ComboBox::from_id_salt(("mv_mode", idx))
                                        .width(74.0)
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
                                row.col(|ui| { ui.add(egui::DragValue::new(&mut mv.target_weight).speed(0.05).range(0.0..=1e4)); });
                                row.col(|ui| { ui.add(egui::DragValue::new(&mut mv.low_low).speed(0.5)); });
                                row.col(|ui| { ui.add(egui::DragValue::new(&mut mv.low).speed(0.5)); });
                                row.col(|ui| { ui.add(egui::DragValue::new(&mut mv.high).speed(0.5)); });
                                row.col(|ui| { ui.add(egui::DragValue::new(&mut mv.high_high).speed(0.5)); });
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
                    model.mvs.remove(idx);
                    for r in &mut model.gain { if idx < r.len() { r.remove(idx); } }
                    for r in &mut model.tau { if idx < r.len() { r.remove(idx); } }
                    for r in &mut model.dead_time { if idx < r.len() { r.remove(idx); } }
                    for r in &mut model.step_coefficients { if idx < r.len() { r.remove(idx); } }
                    model.sync_dimensions();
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
                TableBuilder::new(ui)
                    .striped(true)
                    .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                    .column(Column::initial(110.0))
                    .column(Column::initial(160.0))
                    .column(Column::initial(65.0))
                    .column(Column::initial(70.0))
                    .column(Column::initial(70.0))
                    .column(Column::initial(36.0))
                    .header(22.0, |mut header| {
                        for label in ["Tag", "Description", "Units", "Low", "High", ""] {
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
                                row.col(|ui| { ui.add(egui::DragValue::new(&mut dv.low).speed(0.5)); });
                                row.col(|ui| { ui.add(egui::DragValue::new(&mut dv.high).speed(0.5)); });
                                row.col(|ui| {
                                    if ui.small_button("×").clicked() {
                                        dv_to_remove = Some(idx);
                                    }
                                });
                            });
                        }
                    });
            } else {
                ui.label(
                    RichText::new("No DVs configured (optional feedforward).")
                        .small()
                        .color(tokens.text_muted),
                );
            }

            if let Some(idx) = dv_to_remove {
                model.dvs.remove(idx);
                for r in &mut model.gain_dv { if idx < r.len() { r.remove(idx); } }
                for r in &mut model.tau_dv { if idx < r.len() { r.remove(idx); } }
                for r in &mut model.dead_time_dv { if idx < r.len() { r.remove(idx); } }
                for r in &mut model.dv_coefficients { if idx < r.len() { r.remove(idx); } }
                model.sync_dimensions();
            }
        });
    });
}
