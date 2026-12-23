// src/ui/opt_tab.rs
//
// Controller Optimization Workbench:
//   • Objectives      — Per-MV Opt Type (Min Cost / Min Move / Target), LP Costs, SS Move Limits & CV Economics
//   • Priority Ladder — Rank-sorted CV constraint hierarchy with inline Rank & SS Concern (ECE) editing
//   • SS Simulator    — Live Stage-1 Clarabel LP/QP Steady-State Simulator with active-limit status & shadow prices

use crate::model::{MvOptType, StudioModel};
use crate::project::{PricedCvItem, StudioController};
use crate::theme::ThemeTokens;
use crate::ui::help::{card_help_button, HelpTopic};
use crate::ui::{num_ece, num_f64, num_rank};
use authrity_apc_engine::steady_state::{
    is_limit_active, is_rank_active, solve_steady_state, SteadyStateInput, SteadyStateResult,
};
use eframe::egui::{self, Color32, RichText};
use egui_extras::{Column, TableBuilder};
use nalgebra::DMatrix;
use std::time::Instant;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OptSubTab {
    Objectives,
    PriorityLadder,
    SteadyStateSim,
}

impl OptSubTab {
    pub const ALL: &'static [OptSubTab] = &[
        OptSubTab::Objectives,
        OptSubTab::PriorityLadder,
        OptSubTab::SteadyStateSim,
    ];

    pub fn label(self) -> &'static str {
        match self {
            OptSubTab::Objectives => "Objectives",
            OptSubTab::PriorityLadder => "Priority Ladder",
            OptSubTab::SteadyStateSim => "Steady-State Simulator",
        }
    }
}

#[derive(Debug, Clone)]
pub struct SsSimSnapshot {
    pub result: SteadyStateResult,
    /// Display CV steady-state values in engineering units (inverse-transformed for nonlinear CVs;
    /// for integrating CVs, displays the steady-state measurement when zero-slope balanced).
    pub cv_ss_eu: Vec<f64>,
    pub cv_ss_move_eu: Vec<f64>,
    /// For integrating CVs: net steady-state ramp rate residual (EU/min).
    pub cv_ramp_residual: Vec<Option<f64>>,
    pub solve_ms: f64,
    pub total_lp_cost: f64,
}

pub struct OptTabState {
    pub sub_tab: OptSubTab,
    pub auto_calc: bool,
    pub pending_calc: bool,
    pub last_sim: Option<SsSimSnapshot>,
    // LP Cost Calculator UI state
    pub lp_calc_open: bool,
    pub lp_calc_add_cv_idx: usize,
}

impl Default for OptTabState {
    fn default() -> Self {
        Self {
            sub_tab: OptSubTab::SteadyStateSim,
            auto_calc: true,
            pending_calc: false,
            last_sim: None,
            lp_calc_open: false,
            lp_calc_add_cv_idx: 0,
        }
    }
}

impl OptTabState {
    pub fn run_ss_sim(&mut self, ctrl: &mut StudioController) {
        ctrl.ss_op.ensure_synced(&ctrl.master);
        let dv_ss: Vec<f64> = ctrl
            .ss_op
            .dv_meas
            .iter()
            .zip(ctrl.ss_op.dv_step.iter())
            .map(|(&b, &s)| b + s)
            .collect();
        self.last_sim = Some(compute_steady_state_snapshot(
            &ctrl.master,
            &ctrl.ss_op.mv_meas,
            &ctrl.ss_op.mv_on,
            &dv_ss,
            &ctrl.ss_op.dv_meas,
            &ctrl.ss_op.cv_meas,
            &ctrl.ss_op.cv_on,
        ));
    }
}

/// Run the real `apc_engine::steady_state::solve_steady_state` Stage-1 Clarabel LP/QP solver
/// on the given operating point and model parameters (shared by UI and unit tests).
pub fn compute_steady_state_snapshot(
    model: &StudioModel,
    mv_meas: &[f64],
    mv_on: &[bool],
    dv_meas: &[f64],
    dv_base: &[f64],
    cv_meas: &[f64],
    cv_on: &[bool],
) -> SsSimSnapshot {
    let n_cv = model.cvs.len();
    let n_mv = model.mvs.len();
    let n_dv = model.dvs.len();

    let mv_curves = model.active_mv_curves();
    let dv_curves = model.active_dv_curves();
    let ts_min = (model.sample_time.max(0.1)) / 60.0;

    // Build steady-state gain matrix G (n_cv x n_mv) and DV gain matrix G_dv (n_cv x n_dv).
    // For integrating (ramp) CVs, Stage 1 balances steady-state ramp slope (EU/min per unit input) to 0.
    let mut g_mat = DMatrix::<f64>::zeros(n_cv, n_mv);
    let mut g_dv = DMatrix::<f64>::zeros(n_cv, n_dv);

    let ramp_slope = |curve: &[f64]| -> f64 {
        let len = curve.len();
        if len < 3 {
            return 0.0;
        }
        let span = (len / 5).clamp(2, 12).min(len - 1);
        (curve[len - 1] - curve[len - 1 - span]) / ((span as f64) * ts_min)
    };

    for i in 0..n_cv {
        let is_int = model.cvs[i].is_integrating;
        for j in 0..n_mv {
            let curve = mv_curves.get(i).and_then(|r| r.get(j));
            g_mat[(i, j)] = match curve {
                Some(c) if !c.is_empty() => {
                    if is_int {
                        ramp_slope(c)
                    } else {
                        *c.last().unwrap_or(&0.0)
                    }
                }
                _ => 0.0,
            };
        }
        for d in 0..n_dv {
            let curve = dv_curves.get(i).and_then(|r| r.get(d));
            g_dv[(i, d)] = match curve {
                Some(c) if !c.is_empty() => {
                    if is_int {
                        ramp_slope(c)
                    } else {
                        *c.last().unwrap_or(&0.0)
                    }
                }
                _ => 0.0,
            };
        }
    }

    let mut y_ss_free = vec![0.0; n_cv];
    let mut cv_low = vec![0.0; n_cv];
    let mut cv_high = vec![0.0; n_cv];
    let mut cv_ranks_hi = vec![1u32; n_cv];
    let mut cv_ranks_lo = vec![1u32; n_cv];
    let mut cv_ece_hi = vec![1.0; n_cv];
    let mut cv_ece_lo = vec![1.0; n_cv];

    for i in 0..n_cv {
        let cv = &model.cvs[i];
        let active = cv_on.get(i).copied().unwrap_or(true);
        let dv_contrib: f64 = (0..n_dv)
            .map(|d| g_dv[(i, d)] * (dv_meas.get(d).copied().unwrap_or(0.0) - dv_base.get(d).copied().unwrap_or(0.0)))
            .sum();

        cv_ranks_hi[i] = cv.rank.max(1);
        cv_ranks_lo[i] = if cv.rank_low > 0 { cv.rank_low } else { cv.rank.max(1) };
        cv_ece_hi[i] = cv.ece_high.max(1e-4);
        cv_ece_lo[i] = cv.ece_low.max(1e-4);

        if !active {
            y_ss_free[i] = cv.transform.forward(cv_meas.get(i).copied().unwrap_or(0.0)) + dv_contrib;
            cv_low[i] = -1e9;
            cv_high[i] = 1e9;
        } else if cv.is_integrating {
            // Integrating (Ramp) CV: at steady state, net ramp slope MUST be 0.0 EU/min whenever
            // the level is inside [low, high]. If the level is currently outside [low, high],
            // compute the corrective ramp rate over `ramp_horizon_min`, clamped by `ramp_max_imbalance`.
            y_ss_free[i] = dv_contrib;
            let meas = cv_meas.get(i).copied().unwrap_or(0.0);
            let lo_eu = cv.low.min(cv.high);
            let hi_eu = cv.low.max(cv.high);
            let h_min = cv.ramp_horizon_min.max(1.0);
            let max_imb = cv.ramp_max_imbalance.max(0.0);
            let req_slope = if meas > hi_eu {
                let raw = (hi_eu - meas) / h_min; // negative (drain back to hi)
                if max_imb > 1e-9 { raw.max(-max_imb) } else { raw }
            } else if meas < lo_eu {
                let raw = (lo_eu - meas) / h_min; // positive (fill back to lo)
                if max_imb > 1e-9 { raw.min(max_imb) } else { raw }
            } else {
                0.0
            };
            cv_low[i] = req_slope;
            cv_high[i] = req_slope;
        } else {
            let meas_xf = cv.transform.forward(cv_meas.get(i).copied().unwrap_or(0.0));
            y_ss_free[i] = meas_xf + dv_contrib;
            let lo_eu = cv.low.min(cv.high);
            let hi_eu = cv.low.max(cv.high);
            let a = cv.transform.forward(lo_eu);
            let b = cv.transform.forward(hi_eu);
            cv_low[i] = a.min(b);
            cv_high[i] = a.max(b);
        }
    }

    let mv_low: Vec<f64> = model.mvs.iter().map(|m| m.low.min(m.high)).collect();
    let mv_high: Vec<f64> = model.mvs.iter().map(|m| m.low.max(m.high)).collect();
    let mv_max_ss_move: Vec<f64> = model.mvs.iter().map(|m| m.max_ss_move.max(0.0)).collect();
    let mv_lp_costs: Vec<f64> = model.mvs.iter().map(|m| m.effective_lp_cost()).collect();
    let mv_quad_costs: Vec<f64> = model.mvs.iter().map(|m| m.effective_quad_cost()).collect();
    let mv_target_weights: Vec<f64> = model.mvs.iter().map(|m| m.effective_target_weight()).collect();
    let mv_targets_in: Vec<f64> = model
        .mvs
        .iter()
        .enumerate()
        .map(|(j, m)| m.target.unwrap_or_else(|| mv_meas.get(j).copied().unwrap_or(0.0)))
        .collect();

    let t0 = Instant::now();
    let result = solve_steady_state(&SteadyStateInput {
        gain_matrix: &g_mat,
        y_ss_free: &y_ss_free,
        u_curr: mv_meas,
        mv_low: &mv_low,
        mv_high: &mv_high,
        mv_available: mv_on,
        mv_windup: &[],
        mv_max_ss_move: &mv_max_ss_move,
        mv_lp_costs: &mv_lp_costs,
        mv_quad_costs: &mv_quad_costs,
        mv_target_weights: &mv_target_weights,
        mv_targets: &mv_targets_in,
        cv_low: &cv_low,
        cv_high: &cv_high,
        cv_ranks_high: &cv_ranks_hi,
        cv_ranks_low: &cv_ranks_lo,
        cv_ece_high: &cv_ece_hi,
        cv_ece_low: &cv_ece_lo,
        solver_tolerance: model.solver_tolerance,
        max_iterations: model.max_iterations,
    });
    let solve_ms = t0.elapsed().as_secs_f64() * 1000.0;

    let mut cv_ss_eu = Vec::with_capacity(n_cv);
    let mut cv_ss_move_eu = Vec::with_capacity(n_cv);
    let mut cv_ramp_residual = Vec::with_capacity(n_cv);
    for i in 0..n_cv {
        let cv = &model.cvs[i];
        let m0 = cv_meas.get(i).copied().unwrap_or(0.0);
        if cv.is_integrating {
            let slope_res = result.cv_targets.get(i).copied().unwrap_or(0.0);
            cv_ss_eu.push(m0);
            cv_ss_move_eu.push(0.0);
            cv_ramp_residual.push(Some(slope_res));
        } else {
            let y_xf = result.cv_targets.get(i).copied().unwrap_or(m0);
            let y_eu = cv.transform.inverse(y_xf);
            cv_ss_eu.push(y_eu);
            cv_ss_move_eu.push(y_eu - m0);
            cv_ramp_residual.push(None);
        }
    }

    let mut total_lp_cost = 0.0;
    for j in 0..n_mv {
        total_lp_cost += mv_lp_costs[j] * result.mv_targets.get(j).copied().unwrap_or(0.0);
    }

    SsSimSnapshot {
        result,
        cv_ss_eu,
        cv_ss_move_eu,
        cv_ramp_residual,
        solve_ms,
        total_lp_cost,
    }
}

pub fn show(
    ui: &mut egui::Ui,
    ctrl: &mut StudioController,
    state: &mut OptTabState,
    tokens: &ThemeTokens,
) {
    ctrl.ss_op.ensure_synced(&ctrl.master);

    if state.pending_calc {
        state.pending_calc = false;
        state.run_ss_sim(ctrl);
    }

    if ctrl.master.cvs.is_empty() && ctrl.master.mvs.is_empty() {
        tokens.card_block(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space(36.0);
                ui.label(
                    RichText::new("No Master Model variables configured yet.")
                        .size(15.0)
                        .strong()
                        .color(tokens.text_primary),
                );
                ui.add_space(4.0);
                ui.label(
                    RichText::new("Promote identified curves into the Master Model or add variables in Configuration.")
                        .small()
                        .color(tokens.text_muted),
                );
                ui.add_space(36.0);
            });
        });
        return;
    }

    match state.sub_tab {
        OptSubTab::Objectives => show_objectives(ui, ctrl, state, tokens),
        OptSubTab::PriorityLadder => show_priority_ladder(ui, &mut ctrl.master, tokens),
        OptSubTab::SteadyStateSim => show_steady_state_sim(ui, ctrl, state, tokens),
    }
}

// =========================================================================
// SUB-TAB 1: OBJECTIVES (Per-MV Min Cost / Min Move / Target + LP Cost Calculator + CV Economics)
// =========================================================================
fn show_objectives(
    ui: &mut egui::Ui,
    ctrl: &mut StudioController,
    state: &mut OptTabState,
    tokens: &ThemeTokens,
) {
    egui::ScrollArea::vertical().show(ui, |ui| {
        tokens.card_block(ui, |ui| {
            let model = &mut ctrl.master;
            ui.horizontal(|ui| {
                tokens.section_micro_label(
                    ui,
                    &format!("MV Optimization Objectives ({})", model.mvs.len()),
                    tokens.accent_master,
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    card_help_button(ui, HelpTopic::OptObjectives, tokens, tokens.accent_master);
                    ui.add_space(6.0);
                    if tokens
                        .accent_button(ui, "LP Cost Calculator...", tokens.warn)
                        .on_hover_text(
                            "Open modal calculator to project priced CV / utility costs onto MVs using live Master Model gains",
                        )
                        .clicked()
                    {
                        state.lp_calc_open = true;
                    }
                });
            });
            ui.label(
                RichText::new("Min Cost: minimize linear LP Cost · Min Move: move only to hold CV constraints · Target: track resting target")
                    .small()
                    .color(tokens.text_muted),
            );
            ui.add_space(6.0);

            TableBuilder::new(ui)
                .id_salt("opt_mv_objectives")
                .striped(true)
                .resizable(true)
                .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                .column(Column::initial(135.0)) // MV
                .column(Column::initial(55.0))  // Units
                .column(Column::initial(110.0)) // Opt Type
                .column(Column::initial(85.0))  // LP Cost
                .column(Column::initial(105.0)) // Target
                .column(Column::initial(75.0))  // Target Wt
                .column(Column::initial(85.0))  // SS Move Lim
                .column(Column::remainder().at_least(120.0)) // Description
                .header(22.0, |mut h| {
                    for title in [
                        "MV", "Units", "Opt Type", "LP Cost", "Ideal Target", "Target Wt",
                        "SS Max Move", "Description",
                    ] {
                        h.col(|ui| {
                            ui.label(RichText::new(title).small().strong().color(tokens.text_muted));
                        });
                    }
                })
                .body(|mut body| {
                    for (j, mv) in model.mvs.iter_mut().enumerate() {
                        body.row(24.0, |mut row| {
                            row.col(|ui| {
                                ui.label(RichText::new(&mv.name).strong().color(tokens.text_primary));
                            });
                            row.col(|ui| {
                                ui.label(RichText::new(&mv.units).small().color(tokens.text_secondary));
                            });
                            row.col(|ui| {
                                egui::ComboBox::from_id_salt(("mv_opt_type", j))
                                    .width(96.0)
                                    .selected_text(mv.opt_type.label())
                                    .show_ui(ui, |ui| {
                                        for &ot in MvOptType::ALL {
                                            ui.selectable_value(&mut mv.opt_type, ot, ot.label());
                                        }
                                    });
                            });
                            row.col(|ui| {
                                let enabled = mv.opt_type == MvOptType::MinCost;
                                num_f64(ui, &mut mv.lp_cost)
                                    .width(74.0)
                                    .decimals(4)
                                    .enabled(enabled)
                                    .show()
                                    .on_hover_text("< 0 maximizes MV, > 0 minimizes MV (active in Min Cost mode)");
                            });
                            row.col(|ui| {
                                let enabled = mv.opt_type == MvOptType::Target;
                                let mut t = mv.target.unwrap_or(0.5 * (mv.low + mv.high));
                                if num_f64(ui, &mut t).width(88.0).decimals(3).enabled(enabled).show().changed() {
                                    mv.target = Some(t);
                                }
                                if enabled && mv.target.is_none() {
                                    mv.target = Some(t);
                                }
                            });
                            row.col(|ui| {
                                let enabled = mv.opt_type == MvOptType::Target;
                                num_f64(ui, &mut mv.target_weight)
                                    .width(64.0)
                                    .range(0.0..=1000.0)
                                    .decimals(2)
                                    .enabled(enabled)
                                    .show();
                            });
                            row.col(|ui| {
                                num_f64(ui, &mut mv.max_ss_move)
                                    .width(74.0)
                                    .range(0.0..=1e6)
                                    .decimals(3)
                                    .show()
                                    .on_hover_text("Max steady-state travel from current MV (0 = unlimited inside [Lo, Hi])");
                            });
                            row.col(|ui| {
                                ui.label(RichText::new(&mv.description).small().color(tokens.text_muted));
                            });
                        });
                    }
                });
        });

        ui.add_space(10.0);

        tokens.card_block(ui, |ui| {
            let model = &mut ctrl.master;
            ui.horizontal(|ui| {
                tokens.section_micro_label(
                    ui,
                    &format!("CV Integrating & Ramp Balance ({})", model.cvs.len()),
                    tokens.info,
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    card_help_button(ui, HelpTopic::OptObjectives, tokens, tokens.info);
                });
            });
            ui.add_space(5.0);

            TableBuilder::new(ui)
                .id_salt("opt_cv_objectives")
                .striped(true)
                .resizable(true)
                .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                .column(Column::initial(135.0))
                .column(Column::initial(55.0))
                .column(Column::initial(85.0))
                .column(Column::initial(95.0))
                .column(Column::remainder().at_least(120.0))
                .header(22.0, |mut h| {
                    for title in ["CV", "Units", "Integrating", "Ramp Max Imb", "Description"] {
                        h.col(|ui| {
                            ui.label(RichText::new(title).small().strong().color(tokens.text_muted));
                        });
                    }
                })
                .body(|mut body| {
                    for cv in model.cvs.iter_mut() {
                        body.row(24.0, |mut row| {
                            row.col(|ui| {
                                ui.label(RichText::new(&cv.name).strong().color(tokens.text_primary));
                            });
                            row.col(|ui| {
                                ui.label(RichText::new(&cv.units).small().color(tokens.text_secondary));
                            });
                            row.col(|ui| {
                                let ramp_lbl = if cv.is_integrating { "Ramp" } else { "Stable" };
                                ui.checkbox(&mut cv.is_integrating, ramp_lbl);
                            });
                            row.col(|ui| {
                                num_f64(ui, &mut cv.ramp_max_imbalance)
                                    .width(78.0)
                                    .range(0.0..=1e4)
                                    .decimals(3)
                                    .enabled(cv.is_integrating)
                                    .show();
                            });
                            row.col(|ui| {
                                ui.label(RichText::new(&cv.description).small().color(tokens.text_muted));
                            });
                        });
                    }
                });
        });
    });

    if state.lp_calc_open {
        show_lp_cost_calculator_modal(ui.ctx(), ctrl, state, tokens);
    }
}

fn show_lp_cost_calculator_modal(
    ctx: &egui::Context,
    ctrl: &mut StudioController,
    state: &mut OptTabState,
    tokens: &ThemeTokens,
) {
    let mut open = state.lp_calc_open;
    let mut close_now = false;

    egui::Window::new("LP Cost Calculator")
        .id(egui::Id::unique("authrity_lp_cost_calc_modal"))
        .open(&mut open)
        .collapsible(false)
        .resizable(true)
        .default_size(egui::vec2(660.0, 360.0))
        .min_size(egui::vec2(480.0, 240.0))
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(
                        "Project monetary Cost (+) or Value (−) from priced CVs onto MVs using live Master Model gains.",
                    )
                    .small()
                    .color(tokens.text_secondary),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    card_help_button(ui, HelpTopic::OptLpCostCalc, tokens, tokens.warn);
                });
            });
            ui.add_space(6.0);

            // Priced CV picker bar
            let avail_cvs: Vec<(usize, String, String)> = ctrl
                .master
                .cvs
                .iter()
                .enumerate()
                .filter(|(_, cv)| !ctrl.lp_cost_calc.priced_cvs.iter().any(|p| p.cv_name == cv.name))
                .map(|(i, cv)| (i, cv.name.clone(), cv.units.clone()))
                .collect();

            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Add Priced CV:").small().strong().color(tokens.info));
                if !avail_cvs.is_empty() {
                    if state.lp_calc_add_cv_idx >= avail_cvs.len() {
                        state.lp_calc_add_cv_idx = 0;
                    }
                    let sel_lbl = if avail_cvs[state.lp_calc_add_cv_idx].2.is_empty() {
                        avail_cvs[state.lp_calc_add_cv_idx].1.clone()
                    } else {
                        format!(
                            "{} ({})",
                            avail_cvs[state.lp_calc_add_cv_idx].1, avail_cvs[state.lp_calc_add_cv_idx].2
                        )
                    };
                    egui::ComboBox::from_id_salt("lp_calc_modal_add_cv_cb")
                        .width(185.0)
                        .selected_text(sel_lbl)
                        .show_ui(ui, |ui| {
                            for (idx, (_, name, units)) in avail_cvs.iter().enumerate() {
                                let lbl = if units.is_empty() {
                                    name.clone()
                                } else {
                                    format!("{} ({})", name, units)
                                };
                                ui.selectable_value(&mut state.lp_calc_add_cv_idx, idx, lbl);
                            }
                        });
                    if tokens.accent_button(ui, "+ Add", tokens.info).clicked() {
                        let name = avail_cvs[state.lp_calc_add_cv_idx].1.clone();
                        ctrl.lp_cost_calc.priced_cvs.push(PricedCvItem {
                            cv_name: name,
                            cost_per_unit: 0.0,
                            gain_scale: 1.0,
                        });
                    }
                } else {
                    ui.label(RichText::new("All Master CVs added").small().color(tokens.text_muted));
                }
            });

            if ctrl.lp_cost_calc.priced_cvs.is_empty() {
                ui.add_space(4.0);
                ui.label(
                    RichText::new(
                        "Tip: Pick any CV representing a utility or product stream above to add its column, or enter Direct Cost directly on MVs below.",
                    )
                    .small()
                    .italics()
                    .color(tokens.text_muted),
                );
            }

            ui.add_space(8.0);

            // Single unified table: Cost/Scale headers + Live Model Gains + Total LP Cost
            let eval_now = ctrl.lp_cost_calc.evaluate(&ctrl.master);
            let cv_units: std::collections::HashMap<String, String> = ctrl
                .master
                .cvs
                .iter()
                .map(|c| (c.name.clone(), c.units.clone()))
                .collect();
            let mut rm_cv_idx: Option<usize> = None;

            egui::ScrollArea::both()
                .id_salt("lp_calc_modal_scroll")
                .max_height(ui.available_height().max(120.0) - 42.0)
                .show(ui, |ui| {
                    egui::Grid::new("lp_calc_single_table")
                        .striped(true)
                        .spacing([12.0, 5.0])
                        .show(ui, |ui| {
                            // Header row: MV | Direct Cost | [Priced CVs + units...] | Total LP Cost
                            ui.label(RichText::new("MV").small().strong().color(tokens.text_muted));
                            ui.label(RichText::new("Direct Cost").small().strong().color(tokens.text_muted));
                            for (k, item) in ctrl.lp_cost_calc.priced_cvs.iter().enumerate() {
                                let u = cv_units.get(&item.cv_name).map(|s| s.as_str()).unwrap_or("");
                                ui.vertical(|ui| {
                                    ui.horizontal(|ui| {
                                        ui.label(RichText::new(&item.cv_name).small().strong().color(tokens.info));
                                        if ui.small_button("x").on_hover_text("Remove priced CV").clicked() {
                                            rm_cv_idx = Some(k);
                                        }
                                    });
                                    if !u.is_empty() {
                                        ui.label(RichText::new(u).size(9.5).color(tokens.text_muted));
                                    }
                                });
                            }
                            ui.label(RichText::new("Total LP Cost").small().strong().color(tokens.warn));
                            ui.end_row();

                            // Row 1: Cost (+) / Value (-) per priced CV
                            ui.label(RichText::new("Cost (+) / Value (-)").small().strong().color(tokens.text_secondary));
                            ui.label(RichText::new("—").small().color(tokens.text_muted));
                            for item in &mut ctrl.lp_cost_calc.priced_cvs {
                                num_f64(ui, &mut item.cost_per_unit)
                                    .width(74.0)
                                    .decimals(3)
                                    .show()
                                    .on_hover_text("Monetary cost (+) or product value (-) per unit");
                            }
                            ui.label("");
                            ui.end_row();

                            // Row 2: Optional Gain Scale (e.g. 0.5 for %OP -> Flow)
                            ui.label(RichText::new("Gain Scale").small().color(tokens.text_muted))
                                .on_hover_text("Optional conversion factor multiplied by model gain (e.g. 0.5 to convert %OP into flow; default 1.0)");
                            ui.label(RichText::new("—").small().color(tokens.text_muted));
                            for item in &mut ctrl.lp_cost_calc.priced_cvs {
                                num_f64(ui, &mut item.gain_scale)
                                    .width(74.0)
                                    .decimals(4)
                                    .show()
                                    .on_hover_text("Multiplier on Master Model gain (default 1.0)");
                            }
                            ui.label("");
                            ui.end_row();

                            // Divider cue row
                            ui.label(RichText::new("Model Gains (× Scale)").size(10.0).strong().color(tokens.accent_master));
                            ui.label("");
                            for _ in &ctrl.lp_cost_calc.priced_cvs {
                                ui.label("");
                            }
                            ui.label(RichText::new("Direct + Indirect").size(10.0).color(tokens.text_muted));
                            ui.end_row();

                            // MV rows: Direct Cost | Effective Gains | Total LP Cost
                            for (j, mv) in ctrl.master.mvs.iter().enumerate() {
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new(&mv.name).strong().color(tokens.text_primary));
                                    if !mv.units.is_empty() {
                                        ui.label(RichText::new(format!("({})", mv.units)).size(9.5).color(tokens.text_muted));
                                    }
                                });
                                let direct_entry = ctrl
                                    .lp_cost_calc
                                    .direct_mv_costs
                                    .entry(mv.name.clone())
                                    .or_insert(0.0);
                                num_f64(ui, direct_entry)
                                    .width(74.0)
                                    .decimals(3)
                                    .show()
                                    .on_hover_text("Direct monetary cost (+) or value (-) per unit MV");

                                let (_, ref breakdown, total) = eval_now[j];
                                for (k, &(eff_gain, indirect)) in breakdown.iter().enumerate() {
                                    let g_col = if eff_gain.abs() < 1e-6 {
                                        tokens.text_muted
                                    } else if eff_gain > 0.0 {
                                        tokens.ok
                                    } else {
                                        tokens.danger
                                    };
                                    let cv_cost = ctrl.lp_cost_calc.priced_cvs[k].cost_per_unit;
                                    ui.label(
                                        RichText::new(format!("{:+.3}", eff_gain))
                                            .monospace()
                                            .color(g_col),
                                    )
                                    .on_hover_text(format!(
                                        "Effective Gain = {:+.4}\nIndirect Cost = {:+.4} × {:+.3} = {:+.3}",
                                        eff_gain, eff_gain, cv_cost, indirect
                                    ));
                                }

                                let tot_col = if total.abs() < 1e-6 {
                                    tokens.text_muted
                                } else if total < 0.0 {
                                    tokens.ok
                                } else {
                                    tokens.warn
                                };
                                ui.label(
                                    RichText::new(format!("{:+.3}", total))
                                        .monospace()
                                        .strong()
                                        .color(tot_col),
                                );
                                ui.end_row();
                            }
                        });
                });

            if let Some(idx) = rm_cv_idx {
                ctrl.lp_cost_calc.priced_cvs.remove(idx);
            }

            ui.add_space(6.0);
            ui.separator();
            ui.add_space(4.0);

            // Footer actions
            let eval_apply = ctrl.lp_cost_calc.evaluate(&ctrl.master);
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Close").clicked() {
                        close_now = true;
                    }
                    if tokens
                        .accent_button(ui, "Apply to MVs & Close", tokens.ok)
                        .clicked()
                    {
                        for (j, (_, _, total)) in eval_apply.iter().enumerate() {
                            if let Some(mv) = ctrl.master.mvs.get_mut(j) {
                                let rounded = (*total * 10000.0).round() / 10000.0;
                                mv.lp_cost = rounded;
                                if rounded.abs() > 1e-6 {
                                    mv.opt_type = MvOptType::MinCost;
                                }
                            }
                        }
                        close_now = true;
                    }
                });
            });
        });

    if close_now {
        open = false;
    }
    state.lp_calc_open = open;
}

// =========================================================================
// SUB-TAB 2: PRIORITY LADDER (Rank-Sorted Constraint Shedding Hierarchy)
// =========================================================================
fn show_priority_ladder(ui: &mut egui::Ui, model: &mut StudioModel, tokens: &ThemeTokens) {
    struct ConRow {
        cv_idx: usize,
        is_high: bool,
        rank: u32,
        active: bool,
    }
    let mut active_rows: Vec<ConRow> = Vec::with_capacity(model.cvs.len() * 2);
    let mut inactive_rows: Vec<ConRow> = Vec::new();
    for (i, cv) in model.cvs.iter().enumerate() {
        let rk_hi = cv.rank;
        let act_hi = is_limit_active(rk_hi, cv.ece_high);
        let r_hi = ConRow { cv_idx: i, is_high: true, rank: rk_hi, active: act_hi };
        if act_hi { active_rows.push(r_hi); } else { inactive_rows.push(r_hi); }

        let rk_lo = if cv.rank_low > 0 { cv.rank_low } else { cv.rank };
        let act_lo = is_limit_active(rk_lo, cv.ece_low);
        let r_lo = ConRow { cv_idx: i, is_high: false, rank: rk_lo, active: act_lo };
        if act_lo { active_rows.push(r_lo); } else { inactive_rows.push(r_lo); }
    }
    active_rows.sort_by_key(|r| (r.rank, r.cv_idx, !r.is_high));

    let render_ladder_table = |ui: &mut egui::Ui, id_salt: &str, rows: &[ConRow], model: &mut StudioModel| {
        TableBuilder::new(ui)
            .id_salt(id_salt)
            .striped(true)
            .resizable(true)
            .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
            .column(Column::initial(72.0))  // Rank
            .column(Column::initial(145.0)) // Variable
            .column(Column::initial(95.0))  // Limit Side
            .column(Column::initial(95.0))  // SS Concern (ECE)
            .column(Column::initial(95.0))  // Operator Limit
            .column(Column::initial(60.0))  // Units
            .column(Column::remainder().at_least(120.0))
            .header(22.0, |mut h| {
                for title in [
                    "Rank", "CV Variable", "Constraint", "SS Concern (ECE)", "Limit", "Units", "Description",
                ] {
                    h.col(|ui| {
                        ui.label(RichText::new(title).small().strong().color(tokens.text_muted));
                    });
                }
            })
            .body(|mut body| {
                for r in rows {
                    let cv = &mut model.cvs[r.cv_idx];
                    body.row(24.0, |mut row| {
                        row.col(|ui| {
                            let rk_ref = if r.is_high { &mut cv.rank } else { &mut cv.rank_low };
                            let rk_col = if !is_rank_active(*rk_ref) {
                                tokens.text_muted
                            } else {
                                match *rk_ref {
                                    1..=5 => tokens.danger,
                                    6..=15 => tokens.warn,
                                    16..=35 => tokens.info,
                                    _ => tokens.text_secondary,
                                }
                            };
                            ui.visuals_mut().override_text_color = Some(rk_col);
                            num_rank(ui, rk_ref).width(56.0).show();
                            ui.visuals_mut().override_text_color = None;
                        });
                        row.col(|ui| {
                            let tag = if cv.is_integrating {
                                format!("{} [RAMP]", cv.name)
                            } else {
                                cv.name.clone()
                            };
                            let col = if r.active { tokens.text_primary } else { tokens.text_muted };
                            ui.label(RichText::new(tag).strong().color(col));
                        });
                        row.col(|ui| {
                            let (lbl, col) = if r.is_high {
                                ("Upper Limit", if r.active { tokens.warn } else { tokens.text_muted })
                            } else {
                                ("Lower Limit", if r.active { tokens.info } else { tokens.text_muted })
                            };
                            ui.label(RichText::new(lbl).small().strong().color(col));
                        });
                        row.col(|ui| {
                            let ece = if r.is_high { &mut cv.ece_high } else { &mut cv.ece_low };
                            num_ece(ui, ece).width(80.0).decimals(4).show();
                        });
                        row.col(|ui| {
                            let lim = if r.is_high { &mut cv.high } else { &mut cv.low };
                            num_f64(ui, lim).width(80.0).decimals(3).show();
                        });
                        row.col(|ui| {
                            ui.label(RichText::new(&cv.units).small().color(tokens.text_secondary));
                        });
                        row.col(|ui| {
                            ui.label(RichText::new(&cv.description).small().color(tokens.text_muted));
                        });
                    });
                }
            });
    };

    egui::ScrollArea::vertical().show(ui, |ui| {
        tokens.card_block(ui, |ui| {
            ui.horizontal(|ui| {
                tokens.section_micro_label(
                    ui,
                    &format!(
                        "Active Constraint Priority Ladder ({}) — Rank 1 = Protected First · Higher Rank Sheds First",
                        active_rows.len()
                    ),
                    tokens.warn,
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    card_help_button(ui, HelpTopic::OptPriorityLadder, tokens, tokens.warn);
                });
            });
            ui.label(
                RichText::new("Stage 1 resolves feasibility strictly from lowest Rank to highest; ties share violation by SS Concern (ECE). Clear Rank or ECE to disable a limit side.")
                    .small()
                    .color(tokens.text_muted),
            );
            ui.add_space(6.0);
            render_ladder_table(ui, "opt_priority_ladder_active", &active_rows, model);
        });

        if !inactive_rows.is_empty() {
            ui.add_space(10.0);
            tokens.card_block(ui, |ui| {
                egui::CollapsingHeader::new(
                    RichText::new(format!(
                        "Monitoring Only / Inactive Limits ({}) — Ignored by Stage 1 LP",
                        inactive_rows.len()
                    ))
                    .small()
                    .strong()
                    .color(tokens.text_muted),
                )
                .id_salt("opt_priority_ladder_inactive_hdr")
                .default_open(false)
                .show(ui, |ui| {
                    ui.add_space(4.0);
                    render_ladder_table(ui, "opt_priority_ladder_inactive", &inactive_rows, model);
                });
            });
        }
    });
}

// =========================================================================
// SUB-TAB 3: LIVE STEADY-STATE SIMULATOR (Stage-1 Clarabel LP/QP Sandbox)
// =========================================================================
fn show_steady_state_sim(
    ui: &mut egui::Ui,
    ctrl: &mut StudioController,
    state: &mut OptTabState,
    tokens: &ThemeTokens,
) {
    let dims_stale = state.last_sim.as_ref().map_or(true, |s| {
        s.result.mv_targets.len() != ctrl.master.mvs.len() || s.cv_ss_eu.len() != ctrl.master.cvs.len()
    });
    if dims_stale {
        state.run_ss_sim(ctrl);
    }

    let mut dirty = false;

    // --- Compact KPI Banner ---
    if let Some(sim) = &state.last_sim {
        tokens.card_block(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                let (st_txt, st_col) = if !sim.result.solved {
                    ("SOLVER FAILED", tokens.danger)
                } else if sim.result.feasible {
                    ("FEASIBLE", tokens.ok)
                } else {
                    ("CONSTRAINT SHEDDING", tokens.warn)
                };
                tokens.kpi_pill(ui, "STATUS", st_txt, st_col);
                tokens.kpi_pill(ui, "SOLVE", &format!("{:.2} ms", sim.solve_ms), tokens.info);
                tokens.kpi_pill(ui, "LP OBJ", &format!("{:.2}", sim.total_lp_cost), tokens.accent_master);

                let active_con = sim
                    .result
                    .cv_shadow_high
                    .iter()
                    .chain(sim.result.cv_shadow_low.iter())
                    .chain(sim.result.mv_shadow_high.iter())
                    .chain(sim.result.mv_shadow_low.iter())
                    .filter(|&&s| s.abs() > 1e-3)
                    .count();
                tokens.kpi_pill(ui, "BINDING", &active_con.to_string(), tokens.warn);

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.checkbox(&mut state.auto_calc, "Auto-Calculate")
                        .on_hover_text("Re-solve Stage-1 LP/QP instantaneously whenever any measurement, limit, or cost changes");
                });
            });
        });
        ui.add_space(6.0);
    }

    let sim_clone = state.last_sim.clone();

    egui::ScrollArea::vertical().show(ui, |ui| {
        // --- 1. INPUTS (MVs + DVs) ---
        tokens.card_block(ui, |ui| {
            ui.horizontal(|ui| {
                tokens.section_micro_label(
                    ui,
                    &format!("Inputs — MVs ({}) & DVs ({})", ctrl.master.mvs.len(), ctrl.master.dvs.len()),
                    tokens.accent_master,
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    card_help_button(ui, HelpTopic::OptSteadyStateSim, tokens, tokens.accent_master);
                });
            });
            ui.add_space(4.0);

            TableBuilder::new(ui)
                .id_salt("ss_sim_inputs")
                .striped(true)
                .resizable(true)
                .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                .column(Column::initial(130.0)) // Name
                .column(Column::initial(40.0))  // Type
                .column(Column::initial(62.0))  // Service
                .column(Column::initial(85.0))  // Measurement
                .column(Column::initial(72.0))  // Lo
                .column(Column::initial(72.0))  // Hi
                .column(Column::initial(78.0))  // Opt / Cost
                .column(Column::initial(70.0))  // SS Max
                .column(Column::initial(85.0))  // SS Value
                .column(Column::initial(90.0))  // SS Move
                .column(Column::initial(90.0))  // Status
                .column(Column::remainder().at_least(80.0)) // Shadow Price
                .header(22.0, |mut h| {
                    for title in [
                        "Input", "Type", "Service", "Measurement", "Op Low", "Op High",
                        "LP Cost", "SS Lim", "SS Value", "SS Move", "Status", "Shadow Price",
                    ] {
                        h.col(|ui| {
                            ui.label(RichText::new(title).small().strong().color(tokens.text_muted));
                        });
                    }
                })
                .body(|mut body| {
                    // MVs
                    for (j, mv) in ctrl.master.mvs.iter_mut().enumerate() {
                        body.row(24.0, |mut row| {
                            row.col(|ui| {
                                ui.label(RichText::new(&mv.name).strong().color(tokens.text_primary))
                                    .on_hover_text(&mv.description);
                            });
                            row.col(|ui| {
                                ui.label(RichText::new("MV").small().strong().color(tokens.info));
                            });
                            row.col(|ui| {
                                let on = &mut ctrl.ss_op.mv_on[j];
                                if ui.checkbox(on, if *on { "On" } else { "Off" }).changed() {
                                    dirty = true;
                                }
                            });
                            row.col(|ui| {
                                if num_f64(ui, &mut ctrl.ss_op.mv_meas[j]).width(74.0).decimals(3).show().changed() {
                                    dirty = true;
                                }
                            });
                            row.col(|ui| {
                                if num_f64(ui, &mut mv.low).width(62.0).decimals(2).show().changed() {
                                    dirty = true;
                                }
                            });
                            row.col(|ui| {
                                if num_f64(ui, &mut mv.high).width(62.0).decimals(2).show().changed() {
                                    dirty = true;
                                }
                            });
                            row.col(|ui| {
                                if mv.opt_type == MvOptType::MinCost {
                                    if num_f64(ui, &mut mv.lp_cost).width(66.0).decimals(3).show().changed() {
                                        dirty = true;
                                    }
                                } else {
                                    ui.label(RichText::new(mv.opt_type.label()).small().color(tokens.text_muted));
                                }
                            });
                            row.col(|ui| {
                                if num_f64(ui, &mut mv.max_ss_move).width(60.0).range(0.0..=1e6).decimals(2).show().changed() {
                                    dirty = true;
                                }
                            });
                            let ss_val = sim_clone
                                .as_ref()
                                .and_then(|s| s.result.mv_targets.get(j).copied())
                                .unwrap_or(ctrl.ss_op.mv_meas[j]);
                            let ss_du = sim_clone
                                .as_ref()
                                .and_then(|s| s.result.delta_u_ss.get(j).copied())
                                .unwrap_or(0.0);
                            let sh_hi = sim_clone
                                .as_ref()
                                .and_then(|s| s.result.mv_shadow_high.get(j).copied())
                                .unwrap_or(0.0);
                            let sh_lo = sim_clone
                                .as_ref()
                                .and_then(|s| s.result.mv_shadow_low.get(j).copied())
                                .unwrap_or(0.0);

                            row.col(|ui| {
                                ui.label(RichText::new(format!("{:.3}", ss_val)).monospace().strong().color(tokens.text_primary));
                            });
                            row.col(|ui| {
                                draw_move_cell(ui, ss_du, tokens);
                            });
                            row.col(|ui| {
                                let (lbl, bg, fg) = if !ctrl.ss_op.mv_on[j] {
                                    ("Off (Fixed)", Color32::from_rgba_unmultiplied(128, 128, 128, 32), tokens.text_muted)
                                } else if (ss_val - mv.high).abs() <= 1e-2 {
                                    ("High Limit", Color32::from_rgba_unmultiplied(59, 130, 246, 36), tokens.info)
                                } else if (ss_val - mv.low).abs() <= 1e-2 {
                                    ("Low Limit", Color32::from_rgba_unmultiplied(59, 130, 246, 36), tokens.info)
                                } else if mv.max_ss_move > 1e-6 && (ss_du.abs() - mv.max_ss_move).abs() <= 1e-2 {
                                    ("SS Move Lim", Color32::from_rgba_unmultiplied(245, 158, 11, 36), tokens.warn)
                                } else {
                                    ("Normal", Color32::TRANSPARENT, tokens.ok)
                                };
                                draw_status_pill(ui, lbl, bg, fg);
                            });
                            row.col(|ui| {
                                let sh = if sh_hi.abs() >= sh_lo.abs() { sh_hi } else { -sh_lo };
                                if sh.abs() > 1e-3 {
                                    ui.label(RichText::new(format!("{:+.2}", sh)).monospace().color(tokens.warn));
                                } else {
                                    ui.label(RichText::new("0").monospace().small().color(tokens.text_muted));
                                }
                            });
                        });
                    }
                    // DVs
                    for (d, dv) in ctrl.master.dvs.iter_mut().enumerate() {
                        body.row(24.0, |mut row| {
                            row.col(|ui| {
                                ui.label(RichText::new(&dv.name).strong().color(tokens.accent_cases))
                                    .on_hover_text("Measurement sets the current operating point (ΔDV = 0). Edit SS Move to simulate a feedforward disturbance step.");
                            });
                            row.col(|ui| {
                                ui.label(RichText::new("DV").small().strong().color(tokens.accent_cases));
                            });
                            row.col(|ui| {
                                ui.label(RichText::new("FF").small().color(tokens.text_muted));
                            });
                            row.col(|ui| {
                                if num_f64(ui, &mut ctrl.ss_op.dv_meas[d])
                                    .width(74.0)
                                    .decimals(2)
                                    .show()
                                    .on_hover_text("Current DV operating-point measurement (saved in project; does not inject a disturbance step)")
                                    .changed()
                                {
                                    dirty = true;
                                }
                            });
                            row.col(|ui| {
                                ui.label(RichText::new(format!("{:.1}", dv.low)).small().color(tokens.text_muted));
                            });
                            row.col(|ui| {
                                ui.label(RichText::new(format!("{:.1}", dv.high)).small().color(tokens.text_muted));
                            });
                            row.col(|_| {});
                            row.col(|_| {});
                            row.col(|ui| {
                                let dv_ss = ctrl.ss_op.dv_meas[d] + ctrl.ss_op.dv_step[d];
                                ui.label(RichText::new(format!("{:.2}", dv_ss)).monospace().color(tokens.text_secondary));
                            });
                            row.col(|ui| {
                                if num_f64(ui, &mut ctrl.ss_op.dv_step[d])
                                    .width(74.0)
                                    .decimals(2)
                                    .show()
                                    .on_hover_text("Feedforward disturbance step ΔDV (0 = steady at current Measurement)")
                                    .changed()
                                {
                                    dirty = true;
                                }
                            });
                            row.col(|ui| {
                                let ddv = ctrl.ss_op.dv_step[d];
                                let (lbl, bg, fg) = if ddv.abs() > 1e-4 {
                                    ("FF Step", Color32::from_rgba_unmultiplied(245, 158, 11, 36), tokens.warn)
                                } else {
                                    ("Disturbance", Color32::TRANSPARENT, tokens.text_muted)
                                };
                                draw_status_pill(ui, lbl, bg, fg);
                            });
                            row.col(|_| {});
                        });
                    }
                });
        });

        ui.add_space(10.0);

        // --- 2. OUTPUTS (CVs) ---
        tokens.card_block(ui, |ui| {
            ui.horizontal(|ui| {
                tokens.section_micro_label(
                    ui,
                    &format!("Outputs — CVs ({})", ctrl.master.cvs.len()),
                    tokens.info,
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    card_help_button(ui, HelpTopic::OptSteadyStateSim, tokens, tokens.info);
                });
            });
            ui.add_space(4.0);

            TableBuilder::new(ui)
                .id_salt("ss_sim_outputs")
                .striped(true)
                .resizable(true)
                .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                .column(Column::initial(130.0)) // CV
                .column(Column::initial(58.0))  // Service
                .column(Column::initial(82.0))  // Measurement
                .column(Column::initial(70.0))  // Lo
                .column(Column::initial(70.0))  // Hi
                .column(Column::initial(86.0))  // Rank Lo/Hi
                .column(Column::initial(122.0)) // SS ECE Lo/Hi
                .column(Column::initial(82.0))  // SS Value
                .column(Column::initial(88.0))  // SS Move
                .column(Column::initial(114.0)) // Status
                .column(Column::remainder().at_least(80.0)) // Shadow Price
                .header(22.0, |mut h| {
                    for title in [
                        "CV", "Service", "Measurement", "Op Low", "Op High",
                        "Rank Lo/Hi", "SS ECE Lo/Hi", "SS Value", "SS Move", "Status", "Shadow Price",
                    ] {
                        h.col(|ui| {
                            ui.label(RichText::new(title).small().strong().color(tokens.text_muted));
                        });
                    }
                })
                .body(|mut body| {
                    for (i, cv) in ctrl.master.cvs.iter_mut().enumerate() {
                        body.row(24.0, |mut row| {
                            row.col(|ui| {
                                ui.label(RichText::new(&cv.name).strong().color(tokens.text_primary))
                                    .on_hover_text(&cv.description);
                            });
                            row.col(|ui| {
                                let on = &mut ctrl.ss_op.cv_on[i];
                                if ui.checkbox(on, if *on { "On" } else { "Off" }).changed() {
                                    dirty = true;
                                }
                            });
                            row.col(|ui| {
                                if num_f64(ui, &mut ctrl.ss_op.cv_meas[i]).width(72.0).decimals(3).show().changed() {
                                    dirty = true;
                                }
                            });
                            row.col(|ui| {
                                if num_f64(ui, &mut cv.low).width(60.0).decimals(3).show().changed() {
                                    dirty = true;
                                }
                            });
                            row.col(|ui| {
                                if num_f64(ui, &mut cv.high).width(60.0).decimals(3).show().changed() {
                                    dirty = true;
                                }
                            });
                            row.col(|ui| {
                                ui.horizontal(|ui| {
                                    if num_rank(ui, &mut cv.rank_low).width(34.0).show().changed() {
                                        dirty = true;
                                    }
                                    ui.label(RichText::new("/").small().color(tokens.text_muted));
                                    if num_rank(ui, &mut cv.rank).width(34.0).show().changed() {
                                        dirty = true;
                                    }
                                });
                            });
                            row.col(|ui| {
                                ui.horizontal(|ui| {
                                    if num_ece(ui, &mut cv.ece_low).width(50.0).decimals(3).show().changed() {
                                        dirty = true;
                                    }
                                    ui.label(RichText::new("/").small().color(tokens.text_muted));
                                    if num_ece(ui, &mut cv.ece_high).width(50.0).decimals(3).show().changed() {
                                        dirty = true;
                                    }
                                });
                            });

                            let ss_val = sim_clone
                                .as_ref()
                                .and_then(|s| s.cv_ss_eu.get(i).copied())
                                .unwrap_or(ctrl.ss_op.cv_meas[i]);
                            let ss_dy = sim_clone
                                .as_ref()
                                .and_then(|s| s.cv_ss_move_eu.get(i).copied())
                                .unwrap_or(0.0);
                            let sl_hi = sim_clone
                                .as_ref()
                                .and_then(|s| s.result.slack_high.get(i).copied())
                                .unwrap_or(0.0);
                            let sl_lo = sim_clone
                                .as_ref()
                                .and_then(|s| s.result.slack_low.get(i).copied())
                                .unwrap_or(0.0);
                            let sh_hi = sim_clone
                                .as_ref()
                                .and_then(|s| s.result.cv_shadow_high.get(i).copied())
                                .unwrap_or(0.0);
                            let sh_lo = sim_clone
                                .as_ref()
                                .and_then(|s| s.result.cv_shadow_low.get(i).copied())
                                .unwrap_or(0.0);

                            row.col(|ui| {
                                ui.label(RichText::new(format!("{:.3}", ss_val)).monospace().strong().color(tokens.text_primary));
                            });
                            row.col(|ui| {
                                if cv.is_integrating {
                                    let res = sim_clone
                                        .as_ref()
                                        .and_then(|s| s.cv_ramp_residual.get(i).copied().flatten())
                                        .unwrap_or(0.0);
                                    ui.label(RichText::new(format!("{:+.4}/m", res)).monospace().small().color(tokens.text_secondary));
                                } else {
                                    draw_move_cell(ui, ss_dy, tokens);
                                }
                            });
                            row.col(|ui| {
                                let hi_act = is_limit_active(cv.rank, cv.ece_high);
                                let lo_act = is_limit_active(cv.rank_low, cv.ece_low);
                                let (lbl, bg, fg) = if !ctrl.ss_op.cv_on[i] {
                                    ("Off", Color32::from_rgba_unmultiplied(128, 128, 128, 32), tokens.text_muted)
                                } else if !hi_act && !lo_act {
                                    ("Indication", Color32::from_rgba_unmultiplied(128, 128, 128, 28), tokens.text_muted)
                                } else if cv.is_integrating {
                                    if sl_hi > 1e-3 || sl_lo > 1e-3 {
                                        ("Ramp Imbal", Color32::from_rgba_unmultiplied(239, 68, 68, 38), tokens.danger)
                                    } else {
                                        ("Ramp Balanced", Color32::from_rgba_unmultiplied(168, 85, 247, 36), tokens.accent_master)
                                    }
                                } else if hi_act && sl_hi > 1e-3 {
                                    ("High Violation", Color32::from_rgba_unmultiplied(245, 158, 11, 38), tokens.warn)
                                } else if lo_act && sl_lo > 1e-3 {
                                    ("Low Violation", Color32::from_rgba_unmultiplied(245, 158, 11, 38), tokens.warn)
                                } else if hi_act && lo_act && (cv.high - cv.low).abs() < 1e-4 {
                                    ("Set Point", Color32::from_rgba_unmultiplied(59, 130, 246, 36), tokens.info)
                                } else if hi_act && (ss_val - cv.high).abs() <= 1e-2 {
                                    ("High Limit", Color32::from_rgba_unmultiplied(59, 130, 246, 36), tokens.info)
                                } else if lo_act && (ss_val - cv.low).abs() <= 1e-2 {
                                    ("Low Limit", Color32::from_rgba_unmultiplied(59, 130, 246, 36), tokens.info)
                                } else {
                                    ("Normal", Color32::TRANSPARENT, tokens.ok)
                                };
                                draw_status_pill(ui, lbl, bg, fg);
                            });
                            row.col(|ui| {
                                let sh = if sh_hi.abs() >= sh_lo.abs() { sh_hi } else { -sh_lo };
                                if sh.abs() > 1e-3 {
                                    ui.label(RichText::new(format!("{:+.2}", sh)).monospace().strong().color(tokens.warn));
                                } else {
                                    ui.label(RichText::new("0").monospace().small().color(tokens.text_muted));
                                }
                            });
                        });
                    }
                });
        });
    });

    if dirty && state.auto_calc {
        state.run_ss_sim(ctrl);
    }
}

fn draw_move_cell(ui: &mut egui::Ui, delta: f64, tokens: &ThemeTokens) {
    if delta > 1e-4 {
        ui.label(RichText::new(format!("▲ +{:.3}", delta)).monospace().small().color(tokens.ok));
    } else if delta < -1e-4 {
        ui.label(RichText::new(format!("▼ {:.3}", delta)).monospace().small().color(tokens.danger));
    } else {
        ui.label(RichText::new("0.000").monospace().small().color(tokens.text_muted));
    }
}

fn draw_status_pill(ui: &mut egui::Ui, text: &str, bg: Color32, fg: Color32) {
    let stroke = if bg == Color32::TRANSPARENT {
        egui::Stroke::NONE
    } else {
        egui::Stroke::new(1.0_f32, fg.gamma_multiply(0.55))
    };
    egui::Frame::new()
        .fill(bg)
        .stroke(stroke)
        .corner_radius(3.0)
        .inner_margin(egui::Margin::symmetric(6, 2))
        .show(ui, |ui| {
            ui.label(RichText::new(text).small().strong().color(fg));
        });
}
