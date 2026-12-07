// src/ui/matrix.rs
// Master Model Matrix: 60 FPS Step-Response Curve Grid, Cell Provenance, Curve Editing Tools, and RGA

use crate::model::ModelKind;
use crate::project::StudioProject;
use crate::sysid::fit_fopdt_to_step_curve;
use crate::theme::ThemeTokens;
use eframe::egui::{self, RichText};
use egui_plot::{Line, Plot, PlotPoints};

#[derive(Default)]
pub struct MatrixTabState {
    pub show_dv_matrix: bool,
    pub selected_cell: Option<(usize, usize, bool)>, // (cv_idx, input_idx, is_dv)
    pub scale_factor: f64,
}

pub fn show(
    ui: &mut egui::Ui,
    project: &mut StudioProject,
    state: &mut MatrixTabState,
    tokens: &ThemeTokens,
) {
    if state.scale_factor == 0.0 {
        state.scale_factor = 1.0;
    }
    project.sync_all();

    let mv_curves = project.master.active_mv_curves();
    let dv_curves = project.master.active_dv_curves();
    let ts = project.master.sample_time.max(0.1);

    if project.master.dvs.is_empty() {
        state.show_dv_matrix = false;
    }

    egui::ScrollArea::both().show(ui, |ui| {
        let input_names: Vec<String> = if state.show_dv_matrix {
            project.master.dvs.iter().map(|d| d.name.clone()).collect()
        } else {
            project.master.mvs.iter().map(|m| m.name.clone()).collect()
        };
        let curves = if state.show_dv_matrix { &dv_curves } else { &mv_curves };

        tokens.card_block(ui, |ui| {
            egui::Grid::new("step_matrix_grid")
                .spacing([8.0, 8.0])
                .show(ui, |ui| {
                    ui.label(RichText::new("CV \\ Input").small().strong().color(tokens.text_muted));
                    for name in &input_names {
                        let header_col = if state.show_dv_matrix { tokens.pink } else { tokens.info };
                        ui.label(RichText::new(name).strong().color(header_col));
                    }
                    ui.end_row();

                    for (cv_i, cv) in project.master.cvs.iter().enumerate() {
                        ui.vertical(|ui| {
                            ui.label(RichText::new(&cv.name).strong().color(tokens.text_primary));
                            ui.label(
                                RichText::new(format!("Rank {} · {}", cv.rank, cv.units))
                                    .small()
                                    .color(tokens.text_muted),
                            );
                        });

                        for (in_j, in_name) in input_names.iter().enumerate() {
                            let curve = &curves[cv_i][in_j];
                            let ss_gain = curve.last().copied().unwrap_or(0.0);
                            let color = if ss_gain > 1e-6 {
                                tokens.ok
                            } else if ss_gain < -1e-6 {
                                tokens.danger
                            } else {
                                tokens.text_muted
                            };
                            let prov = if state.show_dv_matrix {
                                project.dv_provenance[cv_i][in_j].as_str()
                            } else {
                                project.mv_provenance[cv_i][in_j].as_str()
                            };

                            tokens.subcard_frame().show(ui, |ui| {
                                ui.set_width(196.0);
                                ui.vertical(|ui| {
                                    ui.horizontal(|ui| {
                                        ui.label(RichText::new(format!("K={:+.3}", ss_gain)).small().strong().color(color));
                                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                            if ui.small_button("Edit").clicked() {
                                                state.selected_cell = Some((cv_i, in_j, state.show_dv_matrix));
                                                state.scale_factor = 1.0;
                                            }
                                        });
                                    });
                                    ui.label(RichText::new(prov).size(10.0).color(tokens.text_muted));

                                    let pts: PlotPoints = curve
                                        .iter()
                                        .enumerate()
                                        .map(|(t, &v)| [((t + 1) as f64) * ts, v])
                                        .collect();
                                    crate::ui::configure_plot(
                                        Plot::new(("cell_plot", state.show_dv_matrix, cv_i, in_j))
                                            .height(78.0)
                                            .width(186.0)
                                            .show_axes([false, true]),
                                        false,
                                    )
                                    .show(ui, |plot_ui| {
                                            plot_ui.line(
                                                Line::new(pts)
                                                    .color(color)
                                                    .width(2.0)
                                                    .name(format!("{}←{}", cv.name, in_name)),
                                            );
                                        });

                                    if project.master.kind == ModelKind::Parametric {
                                        ui.horizontal(|ui| {
                                            if state.show_dv_matrix {
                                                ui.label(RichText::new("K").small().color(tokens.text_muted));
                                                ui.add(egui::DragValue::new(&mut project.master.gain_dv[cv_i][in_j]).speed(0.02));
                                                ui.label(RichText::new("τ").small().color(tokens.text_muted));
                                                ui.add(egui::DragValue::new(&mut project.master.tau_dv[cv_i][in_j]).speed(1.0).range(0.0..=5000.0));
                                                ui.label(RichText::new("θ").small().color(tokens.text_muted));
                                                ui.add(egui::DragValue::new(&mut project.master.dead_time_dv[cv_i][in_j]).speed(1.0).range(0.0..=2000.0));
                                            } else {
                                                ui.label(RichText::new("K").small().color(tokens.text_muted));
                                                ui.add(egui::DragValue::new(&mut project.master.gain[cv_i][in_j]).speed(0.02));
                                                ui.label(RichText::new("τ").small().color(tokens.text_muted));
                                                ui.add(egui::DragValue::new(&mut project.master.tau[cv_i][in_j]).speed(1.0).range(0.0..=5000.0));
                                                ui.label(RichText::new("θ").small().color(tokens.text_muted));
                                                ui.add(egui::DragValue::new(&mut project.master.dead_time[cv_i][in_j]).speed(1.0).range(0.0..=2000.0));
                                            }
                                        });
                                    }
                                });
                            });
                        }
                        ui.end_row();
                    }
                });
        });

        // --- Zoomed Cell Inspector & DMCplus Curve Editing Tools ---
        if let Some((cv_i, in_j, is_dv)) = state.selected_cell {
            let valid = cv_i < project.master.cvs.len()
                && ((is_dv && in_j < project.master.dvs.len()) || (!is_dv && in_j < project.master.mvs.len()));
            if valid {
                ui.add_space(10.0);
                let in_name = if is_dv {
                    project.master.dvs[in_j].name.clone()
                } else {
                    project.master.mvs[in_j].name.clone()
                };
                let curve = if is_dv {
                    dv_curves[cv_i][in_j].clone()
                } else {
                    mv_curves[cv_i][in_j].clone()
                };
                let (k_approx, tau_approx, theta_approx) = fit_fopdt_to_step_curve(&curve, ts);

                tokens.card_block(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        tokens.section_micro_label(
                            ui,
                            &format!("Cell Editor: {} ← {}", project.master.cvs[cv_i].name, in_name),
                            tokens.accent_master,
                        );
                        ui.label(
                            RichText::new(format!("FOPDT approx: K={:+.3}, τ={:.1}s, θ={:.1}s", k_approx, tau_approx, theta_approx))
                                .small()
                                .color(tokens.text_muted),
                        );
                        ui.separator();

                        if ui.small_button("Zero / Null Cell").clicked() {
                            let p = project.master.prediction_horizon;
                            if is_dv {
                                project.master.gain_dv[cv_i][in_j] = 0.0;
                                project.master.dv_coefficients[cv_i][in_j] = vec![0.0; p];
                                project.dv_provenance[cv_i][in_j] = "Zeroed".to_string();
                            } else {
                                project.master.gain[cv_i][in_j] = 0.0;
                                project.master.step_coefficients[cv_i][in_j] = vec![0.0; p];
                                project.mv_provenance[cv_i][in_j] = "Zeroed".to_string();
                            }
                        }

                        if ui.small_button("Smooth with FOPDT").clicked() {
                            let smooth = crate::model::fopdt_curve(
                                k_approx,
                                tau_approx,
                                theta_approx,
                                ts,
                                project.master.prediction_horizon,
                            );
                            if is_dv {
                                project.master.gain_dv[cv_i][in_j] = k_approx;
                                project.master.tau_dv[cv_i][in_j] = tau_approx;
                                project.master.dead_time_dv[cv_i][in_j] = theta_approx;
                                project.master.dv_coefficients[cv_i][in_j] = smooth;
                                project.dv_provenance[cv_i][in_j] = "FOPDT Smoothed".to_string();
                            } else {
                                project.master.gain[cv_i][in_j] = k_approx;
                                project.master.tau[cv_i][in_j] = tau_approx;
                                project.master.dead_time[cv_i][in_j] = theta_approx;
                                project.master.step_coefficients[cv_i][in_j] = smooth;
                                project.mv_provenance[cv_i][in_j] = "FOPDT Smoothed".to_string();
                            }
                        }

                        ui.label("Scale:");
                        ui.add(egui::DragValue::new(&mut state.scale_factor).speed(0.05).range(-10.0..=10.0));
                        if ui.small_button("Apply Scale").clicked() {
                            let f = state.scale_factor;
                            if is_dv {
                                project.master.gain_dv[cv_i][in_j] *= f;
                                for v in &mut project.master.dv_coefficients[cv_i][in_j] { *v *= f; }
                            } else {
                                project.master.gain[cv_i][in_j] *= f;
                                for v in &mut project.master.step_coefficients[cv_i][in_j] { *v *= f; }
                            }
                            state.scale_factor = 1.0;
                        }

                        if ui.small_button("Close").clicked() {
                            state.selected_cell = None;
                        }
                    });
                    ui.add_space(4.0);

                    let pts: PlotPoints = curve
                        .iter()
                        .enumerate()
                        .map(|(t, &v)| [((t + 1) as f64) * ts, v])
                        .collect();
                    crate::ui::configure_plot(
                        Plot::new("zoom_step_plot")
                            .height(200.0)
                            .x_axis_label("Time (s)"),
                        false,
                    )
                    .show(ui, |plot_ui| {
                            plot_ui.line(Line::new(pts).color(tokens.info).width(2.5));
                        });
                });
            }
        }

        // --- Steady-State Gain Matrix & RGA Conditioning Diagnostics ---
        ui.add_space(10.0);
        let (g, rga_opt, cond_opt) = project.master.steady_state_gain_and_rga();
        tokens.card_block(ui, |ui| {
            ui.horizontal(|ui| {
                tokens.section_micro_label(ui, "Build Diagnostics: Steady-State Gain & RGA", tokens.warn);
                if let Some(cond) = cond_opt {
                    let cond_color = if cond < 10.0 {
                        tokens.ok
                    } else if cond < 50.0 {
                        tokens.warn
                    } else {
                        tokens.danger
                    };
                    tokens.kpi_pill(ui, "COND κ(G)", &format!("{:.2}", cond), cond_color);
                }
            });
            ui.add_space(5.0);

            if let Some(rga) = rga_opt {
                ui.label(
                    RichText::new("Relative Gain Array (RGA = G ∘ (G⁻¹)ᵀ):")
                        .small()
                        .color(tokens.text_muted),
                );
                egui::Grid::new("rga_grid").striped(true).spacing([14.0, 4.0]).show(ui, |ui| {
                    ui.label("");
                    for mv in &project.master.mvs {
                        ui.label(RichText::new(&mv.name).strong().color(tokens.info));
                    }
                    ui.end_row();
                    for (i, cv) in project.master.cvs.iter().enumerate() {
                        ui.label(RichText::new(&cv.name).strong().color(tokens.text_primary));
                        for j in 0..project.master.mvs.len() {
                            let v = rga[(i, j)];
                            let col = if v < 0.0 || v.abs() > 5.0 {
                                tokens.danger
                            } else if (v - 1.0).abs() < 0.3 {
                                tokens.ok
                            } else {
                                tokens.text_secondary
                            };
                            ui.label(RichText::new(format!("{:+.3} (G={:+.3})", v, g[(i, j)])).color(col));
                        }
                        ui.end_row();
                    }
                });
            } else {
                ui.label(
                    RichText::new("RGA requires a square, invertible CV × MV gain matrix.")
                        .small()
                        .color(tokens.text_muted),
                );
            }
        });
    });
}
