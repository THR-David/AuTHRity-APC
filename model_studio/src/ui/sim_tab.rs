// src/ui/sim_tab.rs
// In-Process Closed-Loop DMC Simulator (runs the real `authrity_apc_engine::DmcController`)

use crate::model::StudioModel;
use crate::simulator::{run_closed_loop_sim, DisturbanceKind, SimConfig, SimResult};
use crate::theme::ThemeTokens;
use eframe::egui::{self, RichText};
use egui_plot::{HLine, Legend, Line, LineStyle, Plot, PlotPoints};

pub struct SimTabState {
    pub config: SimConfig,
    pub last_result: Option<SimResult>,
    pub selected_cv: usize,
    pub selected_mv: usize,
    pub unlock_zoom: bool,
}

impl Default for SimTabState {
    fn default() -> Self {
        Self {
            config: SimConfig::default(),
            last_result: None,
            selected_cv: 0,
            selected_mv: 0,
            unlock_zoom: false,
        }
    }
}

impl SimTabState {
    pub fn trigger_run(&mut self, model: &StudioModel) {
        if self.config.mv_in_rcas.len() != model.mvs.len() {
            self.config.mv_in_rcas = vec![true; model.mvs.len()];
        }
        self.last_result = Some(run_closed_loop_sim(model, &self.config));
    }
}

pub fn show(
    ui: &mut egui::Ui,
    model: &StudioModel,
    state: &mut SimTabState,
    tokens: &ThemeTokens,
) {
    if state.config.mv_in_rcas.len() != model.mvs.len() {
        state.config.mv_in_rcas = vec![true; model.mvs.len()];
    }
    state.config.setpoint_step_cv = state.config.setpoint_step_cv.min(model.cvs.len().saturating_sub(1));
    state.config.disturbance_cv = state.config.disturbance_cv.min(model.cvs.len().saturating_sub(1));
    state.selected_cv = state.selected_cv.min(model.cvs.len().saturating_sub(1));
    state.selected_mv = state.selected_mv.min(model.mvs.len().saturating_sub(1));

    // --- Simulation Parameters Card (Full Width; Run button lives in Contextual Ribbon) ---
    tokens.card_block(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            tokens.section_micro_label(ui, "Plant & Mismatch Setup", tokens.accent_sim);
            ui.label("Scans:");
            ui.add(egui::DragValue::new(&mut state.config.num_scans).range(20..=1500));
            ui.label("Gain Mismatch (×):");
            ui.add(egui::DragValue::new(&mut state.config.gain_mismatch_factor).speed(0.05).range(0.2..=4.0));
            ui.label("Extra Deadtime (scans):");
            ui.add(egui::DragValue::new(&mut state.config.extra_dead_steps).range(0..=10));
            ui.label("Noise:");
            ui.add(egui::DragValue::new(&mut state.config.noise_std).speed(0.05).range(0.0..=5.0));
        });

        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.label("SP Step CV:");
            if !model.cvs.is_empty() {
                egui::ComboBox::from_id_salt("sim_sp_cv")
                    .selected_text(&model.cvs[state.config.setpoint_step_cv].name)
                    .show_ui(ui, |ui| {
                        for (i, cv) in model.cvs.iter().enumerate() {
                            ui.selectable_value(&mut state.config.setpoint_step_cv, i, &cv.name);
                        }
                    });
            }
            ui.label("ΔSP:");
            ui.add(egui::DragValue::new(&mut state.config.setpoint_step_delta).speed(0.2));
            ui.label("@ Scan:");
            ui.add(egui::DragValue::new(&mut state.config.setpoint_step_scan).range(0..=state.config.num_scans));

            ui.separator();
            ui.label("Disturbance:");
            egui::ComboBox::from_id_salt("sim_dist_kind")
                .selected_text(state.config.disturbance_kind.label())
                .show_ui(ui, |ui| {
                    for kind in [DisturbanceKind::None, DisturbanceKind::Step, DisturbanceKind::Sinusoid, DisturbanceKind::Ramp] {
                        ui.selectable_value(&mut state.config.disturbance_kind, kind, kind.label());
                    }
                });
            if state.config.disturbance_kind != DisturbanceKind::None && !model.cvs.is_empty() {
                egui::ComboBox::from_id_salt("sim_dist_cv")
                    .selected_text(&model.cvs[state.config.disturbance_cv].name)
                    .show_ui(ui, |ui| {
                        for (i, cv) in model.cvs.iter().enumerate() {
                            ui.selectable_value(&mut state.config.disturbance_cv, i, &cv.name);
                        }
                    });
                ui.label("Amp:");
                ui.add(egui::DragValue::new(&mut state.config.disturbance_amp).speed(0.1));
                if state.config.disturbance_kind == DisturbanceKind::Sinusoid {
                    ui.label("Period (scans):");
                    ui.add(egui::DragValue::new(&mut state.config.disturbance_period_scans).range(8..=500));
                }
            }
        });

        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("MV RCAS ACTIVE:").size(10.5).strong().color(tokens.text_muted));
            for (j, mv) in model.mvs.iter().enumerate() {
                ui.checkbox(&mut state.config.mv_in_rcas[j], &mv.name);
            }
        });
    });

    ui.add_space(8.0);

    let Some(res) = &state.last_result else {
        tokens.card_block(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space(44.0);
                ui.label(
                    RichText::new("Closed-Loop DMC Verification Bench")
                        .size(15.0)
                        .strong()
                        .color(tokens.text_primary),
                );
                ui.add_space(4.0);
                ui.label(
                    RichText::new("Click '▶ Run Simulation' in the ribbon above to test your model, CV Ranks, ECE Hi/Lo, LP Cost, and Bias Filter against the real Clarabel DMC engine.")
                        .color(tokens.text_muted),
                );
                ui.add_space(12.0);
                if tokens.accent_button(ui, "▶ Run Closed-Loop Simulation", tokens.accent_sim).clicked() {
                    state.last_result = Some(run_closed_loop_sim(model, &state.config));
                }
                ui.add_space(36.0);
            });
        });
        return;
    };

    // --- KPI Telemetry Strip ---
    tokens.subcard_block(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            tokens.kpi_pill(ui, "AVG SOLVE", &format!("{:.2} ms/scan", res.avg_solve_ms), tokens.info);
            let fail_col = if res.solver_failures == 0 { tokens.ok } else { tokens.danger };
            tokens.kpi_pill(ui, "SOLVER FAILURES", &res.solver_failures.to_string(), fail_col);
            let bb_col = if res.bang_bang_flips == 0 { tokens.ok } else { tokens.danger };
            tokens.kpi_pill(ui, "±MAXMOVE FLIPS", &res.bang_bang_flips.to_string(), bb_col);
            tokens.kpi_pill(ui, "TOTAL IAE", &format!("{:.2}", res.total_iae), tokens.text_primary);
        });
    });

    ui.add_space(8.0);

    egui::ScrollArea::vertical().show(ui, |ui| {
        // --- CV Plot Card ---
        if !model.cvs.is_empty() && state.selected_cv < res.cv_pvs.len() {
            tokens.card_block(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    tokens.section_micro_label(ui, "Controlled Variable Response", tokens.ok);
                    for (i, cv) in model.cvs.iter().enumerate() {
                        ui.selectable_value(&mut state.selected_cv, i, format!("{} (R{})", cv.name, cv.rank));
                    }
                });
                ui.add_space(4.0);
                let ci = state.selected_cv;
                let cv_cfg = &model.cvs[ci];
                let pv_pts: PlotPoints = res.time_min.iter().zip(res.cv_pvs[ci].iter()).map(|(&t, &v)| [t, v]).collect();
                let tgt_pts: PlotPoints = res.time_min.iter().zip(res.cv_targets[ci].iter()).map(|(&t, &v)| [t, v]).collect();
                let ss_pts: PlotPoints = res.time_min.iter().zip(res.cv_ss_targets[ci].iter()).map(|(&t, &v)| [t, v]).collect();

                crate::ui::configure_plot(
                    Plot::new("sim_cv_plot")
                        .height(215.0)
                        .link_axis("sim_x", [true, false])
                        .legend(Legend::default())
                        .x_axis_label("Time (min)")
                        .y_axis_label(format!("{} ({})", cv_cfg.name, cv_cfg.units)),
                    state.unlock_zoom,
                )
                .show(ui, |plot_ui| {
                    plot_ui.line(Line::new(pv_pts).color(tokens.ok).width(2.2).name("CV PV"));
                    plot_ui.line(Line::new(tgt_pts).color(tokens.accent_primary).style(LineStyle::dashed_dense()).name("CV Target"));
                    plot_ui.line(Line::new(ss_pts).color(tokens.pink).style(LineStyle::dotted_dense()).width(2.0).name("Stage-1 LP Target"));
                    plot_ui.hline(HLine::new(cv_cfg.high).color(tokens.danger).style(LineStyle::dashed_loose()).name("High Limit"));
                    plot_ui.hline(HLine::new(cv_cfg.low).color(tokens.danger).style(LineStyle::dashed_loose()).name("Low Limit"));
                });
            });
        }

        ui.add_space(8.0);

        // --- MV Plot Card ---
        if !model.mvs.is_empty() && state.selected_mv < res.mv_vals.len() {
            tokens.card_block(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    tokens.section_micro_label(ui, "Manipulated Variable & Move Effort", tokens.info);
                    for (j, mv) in model.mvs.iter().enumerate() {
                        ui.selectable_value(&mut state.selected_mv, j, format!("{} (LP={:+.1})", mv.name, mv.lp_cost));
                    }
                });
                ui.add_space(4.0);
                let mi = state.selected_mv;
                let mv_cfg = &model.mvs[mi];
                let mv_pts: PlotPoints = res.time_min.iter().zip(res.mv_vals[mi].iter()).map(|(&t, &v)| [t, v]).collect();
                let mv_ss_pts: PlotPoints = res.time_min.iter().zip(res.mv_ss_targets[mi].iter()).map(|(&t, &v)| [t, v]).collect();
                let du_pts: PlotPoints = res.time_min.iter().zip(res.mv_deltas[mi].iter()).map(|(&t, &v)| [t, v]).collect();

                crate::ui::configure_plot(
                    Plot::new("sim_mv_plot")
                        .height(185.0)
                        .link_axis("sim_x", [true, false])
                        .legend(Legend::default())
                        .x_axis_label("Time (min)")
                        .y_axis_label(format!("{} ({})", mv_cfg.name, mv_cfg.units)),
                    state.unlock_zoom,
                )
                .show(ui, |plot_ui| {
                    plot_ui.line(Line::new(mv_pts).color(tokens.info).width(2.2).name("MV SP"));
                    plot_ui.line(Line::new(mv_ss_pts).color(tokens.warn).style(LineStyle::dashed_dense()).name("Stage-1 LP Target"));
                    plot_ui.hline(HLine::new(mv_cfg.high).color(tokens.danger).style(LineStyle::dashed_loose()).name("MV High"));
                    plot_ui.hline(HLine::new(mv_cfg.low).color(tokens.danger).style(LineStyle::dashed_loose()).name("MV Low"));
                });

                ui.add_space(4.0);
                crate::ui::configure_plot(
                    Plot::new("sim_du_plot")
                        .height(125.0)
                        .link_axis("sim_x", [true, false])
                        .legend(Legend::default())
                        .x_axis_label("Time (min)")
                        .y_axis_label("Δu / scan"),
                    state.unlock_zoom,
                )
                .show(ui, |plot_ui| {
                    plot_ui.line(Line::new(du_pts).color(tokens.purple).width(1.8).name("Δu"));
                    plot_ui.hline(HLine::new(mv_cfg.max_move).color(tokens.warn).style(LineStyle::dotted_dense()).name("+MaxMove"));
                    plot_ui.hline(HLine::new(-mv_cfg.max_move).color(tokens.warn).style(LineStyle::dotted_dense()).name("-MaxMove"));
                });
            });
        }
    });
}
