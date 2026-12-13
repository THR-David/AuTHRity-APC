// src/ui/matrix.rs
// Master Model Matrix (SolidCraft Dark/Light Style):
//   • Inputs (MVs + DVs) as Rows × Outputs (CVs) as Columns with inline Typical Move column
//   • Shared symmetric ±Y scale per Output column & optional Typical Move scaling
//   • Right-click context menu on every cell: Curve Workbench..., Lock/Unlock, Copy/Paste, Reset, Zero/Clear
//   • Non-destructive Curve Workbench modal (Time Shift, Gain Scale, Target K, Fit FOPDT, Smooth, Flatten Tail, Pure Ramp)
//   • Ramp badges & rate readout (EU/min) for Integrating CVs + Collapsible RGA Diagnostics

use crate::model::{apply_curve_ops, CurveOp, CurveOpStep, ModelKind};
use crate::project::{StudioController, StudioProject};
use crate::sysid::fit_fopdt_to_step_curve;
use crate::theme::ThemeTokens;
use crate::ui::{num_f64, num_usize};
use eframe::egui::{self, Color32, CornerRadius, RichText, Stroke};
use egui_plot::{HLine, Line, LineStyle, Plot, PlotBounds, PlotPoints};

#[derive(Clone)]
pub struct CurveClipboard {
    pub source_label: String,
    pub base_curve: Vec<f64>,
    pub ops: Vec<CurveOpStep>,
}

pub struct MatrixTabState {
    pub hide_dvs: bool,
    pub scale_by_typical_move: bool,
    pub shared_column_y: bool,
    pub show_diagnostics: bool,
    pub selected_cell: Option<(usize, usize, bool)>, // (cv_idx, input_idx, is_dv)
    pub workbench_open: bool,
    pub clipboard: Option<CurveClipboard>,
}

impl Default for MatrixTabState {
    fn default() -> Self {
        Self {
            hide_dvs: false,
            scale_by_typical_move: true,
            shared_column_y: true,
            show_diagnostics: false,
            selected_cell: None,
            workbench_open: false,
            clipboard: None,
        }
    }
}

/// Helper: compute steady-state ramp rate (EU/min per unit input) from the tail of a step curve.
pub fn curve_tail_ramp_rate_per_min(curve: &[f64], ts_sec: f64) -> f64 {
    let n = curve.len();
    if n < 3 || ts_sec <= 0.0 {
        return 0.0;
    }
    let tail_span = (n / 5).clamp(2, 12).min(n - 1);
    let dy = curve[n - 1] - curve[n - 1 - tail_span];
    let dt_min = (tail_span as f64 * ts_sec) / 60.0;
    if dt_min > 1e-9 { dy / dt_min } else { 0.0 }
}

pub fn show(
    ui: &mut egui::Ui,
    project: &mut StudioProject,
    state: &mut MatrixTabState,
    tokens: &ThemeTokens,
) {
    project.sync_all();
    let ds_count = project.datasets.len();
    let ctrl = project.ctrl_mut();

    let mv_curves = ctrl.master.active_mv_curves();
    let dv_curves = ctrl.master.active_dv_curves();
    let ts = ctrl.master.sample_time.max(0.1);
    let p_horizon = ctrl.master.prediction_horizon.max(1);
    let t_max_min = ((p_horizon as f64) * ts) / 60.0;

    if ctrl.master.cvs.is_empty() || (ctrl.master.mvs.is_empty() && ctrl.master.dvs.is_empty()) {
        tokens.card_block(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space(40.0);
                ui.label(
                    RichText::new("Master Model is empty.")
                        .size(15.0)
                        .strong()
                        .color(tokens.text_primary),
                );
                ui.add_space(4.0);
                ui.label(
                    RichText::new("Run an Identification Case and promote curves to Master Model, or add variables in Configuration.")
                        .small()
                        .color(tokens.text_muted),
                );
                ui.add_space(40.0);
            });
        });
        return;
    }

    struct InputRow {
        idx: usize,
        is_dv: bool,
        name: String,
        units: String,
        typical_move: f64,
    }
    let mut rows: Vec<InputRow> = Vec::new();
    for (j, mv) in ctrl.master.mvs.iter().enumerate() {
        rows.push(InputRow {
            idx: j,
            is_dv: false,
            name: mv.name.clone(),
            units: mv.units.clone(),
            typical_move: mv.typical_move,
        });
    }
    if !state.hide_dvs {
        for (d, dv) in ctrl.master.dvs.iter().enumerate() {
            rows.push(InputRow {
                idx: d,
                is_dv: true,
                name: dv.name.clone(),
                units: dv.units.clone(),
                typical_move: dv.typical_move,
            });
        }
    }

    // Precompute per-Output-column symmetric Y limit so every plot in a CV column shares one scale
    let n_cv = ctrl.master.cvs.len();
    let mut col_y_max = vec![1.0_f64; n_cv];
    for cv_i in 0..n_cv {
        let mut peak = 0.0_f64;
        for r in &rows {
            let curve = if r.is_dv {
                &dv_curves[cv_i][r.idx]
            } else {
                &mv_curves[cv_i][r.idx]
            };
            let mult = if state.scale_by_typical_move { r.typical_move } else { 1.0 };
            for &v in curve {
                peak = peak.max((v * mult).abs());
            }
        }
        col_y_max[cv_i] = if peak > 1e-9 { peak * 1.12 } else { 1.0 };
    }

    // Compact Matrix View & Master Timing Controls Bar
    tokens.subcard_block(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            tokens.section_micro_label(ui, "Master Model Matrix", tokens.accent_master);
            tokens.kpi_pill(
                ui,
                "DIMS",
                &format!("{} CV × {} MV + {} DV", ctrl.master.cvs.len(), ctrl.master.mvs.len(), ctrl.master.dvs.len()),
                tokens.info,
            );

            ui.separator();
            ui.label(RichText::new("Master TTSS:").small().strong().color(tokens.teal));
            let mut ttss_val = ctrl.master.tss_minutes();
            if num_f64(ui, &mut ttss_val)
                .width(56.0)
                .range(1.0..=1440.0)
                .decimals(1)
                .suffix("min")
                .show()
                .on_hover_text("Change Master Model Time-to-Steady-State (automatically extends/resamples existing curves)")
                .changed()
            {
                let cur_ts = ctrl.master.sample_time;
                ctrl.master.set_timing(cur_ts, ttss_val);
            }
            ui.label(RichText::new("Ts:").small().color(tokens.text_secondary));
            let mut ts_val = ctrl.master.sample_time;
            if num_f64(ui, &mut ts_val)
                .width(48.0)
                .range(1.0..=600.0)
                .decimals(1)
                .suffix("s")
                .show()
                .on_hover_text("Controller scan sample time (automatically resamples existing curves)")
                .changed()
            {
                let cur_ttss = ctrl.master.tss_minutes();
                ctrl.master.set_timing(ts_val, cur_ttss);
            }
            ui.label(
                RichText::new(format!("(P={})", ctrl.master.prediction_horizon))
                    .small()
                    .monospace()
                    .color(tokens.text_muted),
            );

            ui.separator();
            ui.checkbox(&mut state.scale_by_typical_move, "Scale by Typical Move")
                .on_hover_text("Scale each row's step curves by its Typical Move to show real engineering impact");
            ui.checkbox(&mut state.shared_column_y, "Shared Column Y-Scale")
                .on_hover_text("Give every plot in an Output column the same symmetric ±Y scale so dominant gains stand out");
            if !ctrl.master.dvs.is_empty() {
                ui.checkbox(&mut state.hide_dvs, "Hide DVs");
            }
            ui.separator();
            ui.label(
                RichText::new("Right-click any cell -> Curve Workbench")
                    .small()
                    .color(tokens.text_muted),
            );
        });
    });

    ui.add_space(8.0);

    // Deferred context-menu actions so we never mutate `ctrl.master` mid-borrow
    enum CellAction {
        OpenWorkbench(usize, usize, bool),
        ToggleLock(usize, usize, bool),
        Copy(usize, usize, bool),
        Paste(usize, usize, bool),
        ResetToBase(usize, usize, bool),
        ZeroCell(usize, usize, bool),
        RemoveCv(usize),
        RemoveInput(usize, bool),
    }
    let mut pending_action: Option<CellAction> = None;

    egui::ScrollArea::both().show(ui, |ui| {
        let cell_w = 182.0_f32;
        let cell_h = 92.0_f32;

        // --- 1. Master Step-Response Matrix (Inputs as Rows × Outputs as Columns) ---
        tokens.card_block(ui, |ui| {
            egui::Grid::new(("master_step_matrix_grid", state.hide_dvs, state.scale_by_typical_move))
                .spacing([6.0, 6.0])
                .show(ui, |ui| {
                    // Header row
                    ui.label(RichText::new("Input \\ Output").small().strong().color(tokens.text_muted));
                    ui.label(RichText::new("Typical\nMove").small().strong().color(tokens.warn));
                    for (cv_i, cv) in ctrl.master.cvs.iter().enumerate() {
                        let col_resp = ui.vertical(|ui| {
                            ui.set_width(cell_w + 14.0);
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(&cv.name).strong().color(tokens.text_primary));
                                if cv.is_integrating {
                                    ui.label(RichText::new("RAMP").size(9.5).strong().color(tokens.warn));
                                }
                                if cv.is_intermittent {
                                    ui.label(RichText::new("LAB").size(9.5).strong().color(tokens.purple));
                                }
                            });
                            let hi_act = authrity_apc_engine::steady_state::is_limit_active(cv.rank, cv.ece_high);
                            let lo_act = authrity_apc_engine::steady_state::is_limit_active(cv.rank_low, cv.ece_low);
                            let rank_str = match (hi_act, lo_act) {
                                (false, false) => "Indication".to_string(),
                                (true, true) if cv.rank == cv.rank_low => format!("Rank {}", cv.rank),
                                (true, true) => format!("R:{}/{}", cv.rank, cv.rank_low),
                                (true, false) => format!("R:{}/off", cv.rank),
                                (false, true) => format!("R:off/{}", cv.rank_low),
                            };
                            let sub = if cv.units.is_empty() {
                                rank_str
                            } else {
                                format!("{} · {}", rank_str, cv.units)
                            };
                            ui.label(RichText::new(sub).size(10.0).color(tokens.text_muted));
                        });
                        ui.interact(col_resp.response.rect, ui.id().with(("cv_hdr_ctx", cv_i)), egui::Sense::click())
                            .context_menu(|ui| {
                                if ui.button(format!("Remove CV '{}' from Master", cv.name)).clicked() {
                                    pending_action = Some(CellAction::RemoveCv(cv_i));
                                    ui.close_menu();
                                }
                            });
                    }
                    ui.end_row();

                    // Data rows (MVs, then DVs)
                    for r in &rows {
                        let row_resp = ui.vertical(|ui| {
                            ui.set_min_width(120.0);
                            let name_col = if r.is_dv { tokens.pink } else { tokens.info };
                            ui.label(RichText::new(&r.name).strong().color(name_col));
                            let role_tag = if r.is_dv { "DV" } else { "MV" };
                            let sub = if r.units.is_empty() {
                                role_tag.to_string()
                            } else {
                                format!("{} · {}", role_tag, r.units)
                            };
                            ui.label(RichText::new(sub).size(10.0).color(tokens.text_muted));
                        });
                        ui.interact(row_resp.response.rect, ui.id().with(("in_hdr_ctx", r.is_dv, r.idx)), egui::Sense::click())
                            .context_menu(|ui| {
                                let role = if r.is_dv { "DV" } else { "MV" };
                                if ui.button(format!("Remove {} '{}' from Master", role, r.name)).clicked() {
                                    pending_action = Some(CellAction::RemoveInput(r.idx, r.is_dv));
                                    ui.close_menu();
                                }
                            });

                        // Inline editable Typical Move cell
                        ui.vertical_centered(|ui| {
                            let val = if r.is_dv {
                                &mut ctrl.master.dvs[r.idx].typical_move
                            } else {
                                &mut ctrl.master.mvs[r.idx].typical_move
                            };
                            num_f64(ui, val).width(58.0).range(0.001..=1e6).decimals(3).show();
                        });

                        let mult = if state.scale_by_typical_move { r.typical_move } else { 1.0 };

                        for cv_i in 0..n_cv {
                            let curve = if r.is_dv {
                                &dv_curves[cv_i][r.idx]
                            } else {
                                &mv_curves[cv_i][r.idx]
                            };
                            let peak_abs = curve.iter().map(|v| v.abs()).fold(0.0_f64, f64::max);
                            let is_empty_cell = peak_abs < 1e-9;
                            let is_selected = state.selected_cell == Some((cv_i, r.idx, r.is_dv));
                            let is_int = ctrl.master.cvs[cv_i].is_integrating;
                            let prov = if r.is_dv {
                                ctrl.dv_provenance[cv_i][r.idx].as_str()
                            } else {
                                ctrl.mv_provenance[cv_i][r.idx].as_str()
                            };
                            let meta = if r.is_dv {
                                &ctrl.master.dv_cell_meta[cv_i][r.idx]
                            } else {
                                &ctrl.master.mv_cell_meta[cv_i][r.idx]
                            };
                            let is_locked = meta.locked;
                            let active_ops_count = meta.ops.iter().filter(|s| s.enabled).count();
                            let has_base = !meta.base_curve.is_empty();
                            let has_clipboard = state.clipboard.is_some();

                            let cell_frame_resp = if is_empty_cell {
                                let fill = if is_selected {
                                    tokens.active_bg
                                } else {
                                    tokens.input_bg.gamma_multiply(0.55)
                                };
                                let border = if is_selected {
                                    tokens.accent_master
                                } else if is_locked {
                                    tokens.warn
                                } else {
                                    tokens.border_subtle.gamma_multiply(0.6)
                                };
                                egui::Frame::new()
                                    .fill(fill)
                                    .stroke(Stroke::new(1.0, border))
                                    .corner_radius(CornerRadius::same(tokens.radius_sm))
                                    .inner_margin(egui::Margin::symmetric(6, 5))
                                    .show(ui, |ui| {
                                        ui.set_min_size(egui::vec2(cell_w, cell_h + 22.0));
                                        ui.centered_and_justified(|ui| {
                                            let lbl = if is_locked { "— [LOCK]" } else { "—" };
                                            let btn = ui
                                                .add(
                                                    egui::Button::new(
                                                        RichText::new(lbl).small().color(if is_locked { tokens.warn } else { tokens.text_muted }),
                                                    )
                                                    .frame(false),
                                                )
                                                .on_hover_text(format!(
                                                    "No relationship ({} <- {})\nRight-click for Curve Workbench / Paste / Lock",
                                                    ctrl.master.cvs[cv_i].name, r.name
                                                ));
                                            if btn.clicked() {
                                                state.selected_cell = Some((cv_i, r.idx, r.is_dv));
                                            }
                                            if btn.double_clicked() {
                                                pending_action = Some(CellAction::OpenWorkbench(cv_i, r.idx, r.is_dv));
                                            }
                                        });
                                    })
                            } else {
                                let ss_val = curve.last().copied().unwrap_or(0.0) * mult;
                                let ramp_rate = if is_int {
                                    curve_tail_ramp_rate_per_min(curve, ts) * mult
                                } else {
                                    0.0
                                };
                                let sign_ref = if is_int { ramp_rate } else { ss_val };
                                let line_col = if sign_ref > 1e-6 {
                                    tokens.ok
                                } else if sign_ref < -1e-6 {
                                    tokens.danger
                                } else {
                                    tokens.info
                                };
                                let border_col = if is_selected {
                                    tokens.accent_master
                                } else if is_locked {
                                    tokens.warn.gamma_multiply(0.85)
                                } else {
                                    tokens.border_subtle
                                };

                                egui::Frame::new()
                                    .fill(tokens.card_header_bg)
                                    .stroke(Stroke::new(if is_selected { 1.5 } else { 1.0 }, border_col))
                                    .corner_radius(CornerRadius::same(tokens.radius_sm))
                                    .inner_margin(egui::Margin::symmetric(6, 5))
                                    .show(ui, |ui| {
                                        ui.set_width(cell_w);
                                        ui.vertical(|ui| {
                                            ui.horizontal(|ui| {
                                                let val_lbl = if is_int {
                                                    format!("{:+.4}/m", ramp_rate)
                                                } else if state.scale_by_typical_move {
                                                    format!("{:+.3}", ss_val)
                                                } else {
                                                    format!("K={:+.3}", ss_val)
                                                };
                                                let ops_summary = if active_ops_count > 0 {
                                                    let list: Vec<String> = meta
                                                        .ops
                                                        .iter()
                                                        .filter(|s| s.enabled)
                                                        .map(|s| s.op.short_label())
                                                        .collect();
                                                    format!("\nOps: {}", list.join(" -> "))
                                                } else {
                                                    String::new()
                                                };
                                                let hover = if is_int {
                                                    format!(
                                                        "{} <- {} [RAMP]\nSource: {}\nUnit ramp rate = {:+.5} {}/min{}\nRight-click for Curve Workbench",
                                                        ctrl.master.cvs[cv_i].name,
                                                        r.name,
                                                        prov,
                                                        curve_tail_ramp_rate_per_min(curve, ts),
                                                        ctrl.master.cvs[cv_i].units,
                                                        ops_summary
                                                    )
                                                } else {
                                                    format!(
                                                        "{} <- {}\nSource: {}\nUnit gain K = {:+.4}{}\nRight-click for Curve Workbench",
                                                        ctrl.master.cvs[cv_i].name,
                                                        r.name,
                                                        prov,
                                                        curve.last().copied().unwrap_or(0.0),
                                                        ops_summary
                                                    )
                                                };
                                                ui.label(RichText::new(val_lbl).small().strong().color(line_col))
                                                    .on_hover_text(hover);

                                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                                    if ui
                                                        .small_button("Ops")
                                                        .on_hover_text("Open non-destructive Curve Workbench")
                                                        .clicked()
                                                    {
                                                        pending_action = Some(CellAction::OpenWorkbench(cv_i, r.idx, r.is_dv));
                                                    }
                                                    if active_ops_count > 0 {
                                                        ui.label(
                                                            RichText::new(format!("fx{}", active_ops_count))
                                                                .size(9.5)
                                                                .strong()
                                                                .color(tokens.teal),
                                                        );
                                                    }
                                                    if is_locked {
                                                        ui.label(
                                                            RichText::new("LOCK")
                                                                .size(9.0)
                                                                .strong()
                                                                .color(tokens.warn),
                                                        );
                                                    }
                                                });
                                            });

                                            let y_lim = if state.shared_column_y {
                                                col_y_max[cv_i]
                                            } else {
                                                (peak_abs * mult * 1.15).max(1e-4)
                                            };
                                            let pts: PlotPoints = curve
                                                .iter()
                                                .enumerate()
                                                .map(|(t, &v)| [(((t + 1) as f64) * ts) / 60.0, v * mult])
                                                .collect();

                                            let plot_resp = crate::ui::configure_plot(
                                                Plot::new(("cell_plot", r.is_dv, cv_i, r.idx))
                                                    .height(cell_h)
                                                    .width(cell_w - 4.0)
                                                    .set_margin_fraction(egui::vec2(0.0, 0.0))
                                                    .show_axes([false, true]),
                                                false,
                                            )
                                            .show(ui, |plot_ui| {
                                                plot_ui.hline(
                                                    HLine::new(0.0)
                                                        .color(tokens.border_strong.gamma_multiply(0.6))
                                                        .style(LineStyle::dotted_dense())
                                                        .width(1.0),
                                                );
                                                plot_ui.line(
                                                    Line::new(pts)
                                                        .color(line_col)
                                                        .width(2.0)
                                                        .name(format!("{}<-{}", ctrl.master.cvs[cv_i].name, r.name)),
                                                );
                                                plot_ui.set_plot_bounds(PlotBounds::from_min_max(
                                                    [0.0, -y_lim],
                                                    [t_max_min.max(1.0), y_lim],
                                                ));
                                            });

                                            // Draw a crisp ramp corner triangle in bottom-right of integrating cells (DMC3-style cue)
                                            if is_int {
                                                let rect = plot_resp.response.rect;
                                                let tri = vec![
                                                    egui::pos2(rect.right() - 12.0, rect.bottom() - 2.0),
                                                    egui::pos2(rect.right() - 2.0, rect.bottom() - 2.0),
                                                    egui::pos2(rect.right() - 2.0, rect.bottom() - 12.0),
                                                ];
                                                ui.painter().add(egui::Shape::convex_polygon(
                                                    tri,
                                                    tokens.warn.gamma_multiply(0.85),
                                                    Stroke::NONE,
                                                ));
                                            }
                                        });
                                    })
                            };

                            // Attach right-click context menu to the entire cell rect!
                            let cell_interact = ui.interact(
                                cell_frame_resp.response.rect,
                                ui.id().with(("master_cell_ctx", r.is_dv, cv_i, r.idx)),
                                egui::Sense::click(),
                            );
                            if cell_interact.clicked() {
                                state.selected_cell = Some((cv_i, r.idx, r.is_dv));
                            }
                            if cell_interact.double_clicked() {
                                pending_action = Some(CellAction::OpenWorkbench(cv_i, r.idx, r.is_dv));
                            }
                            cell_interact.context_menu(|ui| {
                                ui.label(
                                    RichText::new(format!("{} <- {}", ctrl.master.cvs[cv_i].name, r.name))
                                        .small()
                                        .strong()
                                        .color(tokens.accent_master),
                                );
                                ui.separator();
                                if ui.button("Curve Workbench...").clicked() {
                                    pending_action = Some(CellAction::OpenWorkbench(cv_i, r.idx, r.is_dv));
                                    ui.close_menu();
                                }
                                let lock_lbl = if is_locked { "Unlock Curve" } else { "Lock Curve (Protect from Promote)" };
                                if ui.button(lock_lbl).clicked() {
                                    pending_action = Some(CellAction::ToggleLock(cv_i, r.idx, r.is_dv));
                                    ui.close_menu();
                                }
                                ui.separator();
                                if ui.button("Copy Curve").clicked() {
                                    pending_action = Some(CellAction::Copy(cv_i, r.idx, r.is_dv));
                                    ui.close_menu();
                                }
                                if ui.add_enabled(has_clipboard, egui::Button::new("Paste Curve")).clicked() {
                                    pending_action = Some(CellAction::Paste(cv_i, r.idx, r.is_dv));
                                    ui.close_menu();
                                }
                                ui.separator();
                                if ui
                                    .add_enabled(has_base && active_ops_count > 0, egui::Button::new("Reset to Promoted Base"))
                                    .clicked()
                                {
                                    pending_action = Some(CellAction::ResetToBase(cv_i, r.idx, r.is_dv));
                                    ui.close_menu();
                                }
                                if ui.button("Zero / Clear Cell").clicked() {
                                    pending_action = Some(CellAction::ZeroCell(cv_i, r.idx, r.is_dv));
                                    ui.close_menu();
                                }
                            });
                        }
                        ui.end_row();
                    }
                });
        });

        // --- 2. Collapsible Build Diagnostics: Steady-State Gain / Ramp Matrix & RGA ---
        ui.add_space(10.0);
        let (g, rga_opt, cond_opt) = ctrl.master.steady_state_gain_and_rga();
        tokens.card_block(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                let arrow = if state.show_diagnostics { "v" } else { ">" };
                if ui
                    .button(
                        RichText::new(format!("{} Build Diagnostics: Steady-State Gain & RGA", arrow))
                            .strong()
                            .color(tokens.warn),
                    )
                    .clicked()
                {
                    state.show_diagnostics = !state.show_diagnostics;
                }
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

            if state.show_diagnostics {
                ui.add_space(6.0);
                if let Some(rga) = rga_opt {
                    ui.label(
                        RichText::new("Relative Gain Array (RGA = G ∘ (G⁻¹)ᵀ):")
                            .small()
                            .color(tokens.text_muted),
                    );
                    egui::Grid::new("rga_grid").striped(true).spacing([14.0, 4.0]).show(ui, |ui| {
                        ui.label("");
                        for mv in &ctrl.master.mvs {
                            ui.label(RichText::new(&mv.name).strong().color(tokens.info));
                        }
                        ui.end_row();
                        for (i, cv) in ctrl.master.cvs.iter().enumerate() {
                            let lbl = if cv.is_integrating {
                                format!("{} [RAMP]", cv.name)
                            } else {
                                cv.name.clone()
                            };
                            ui.label(RichText::new(lbl).strong().color(tokens.text_primary));
                            for j in 0..ctrl.master.mvs.len() {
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
            }
        });
    });

    // Execute deferred context-menu action cleanly
    if let Some(act) = pending_action {
        match act {
            CellAction::OpenWorkbench(cv_i, in_j, is_dv) => {
                ctrl.master.ensure_cell_base_curve(cv_i, in_j, is_dv);
                state.selected_cell = Some((cv_i, in_j, is_dv));
                state.workbench_open = true;
            }
            CellAction::ToggleLock(cv_i, in_j, is_dv) => {
                if is_dv {
                    let m = &mut ctrl.master.dv_cell_meta[cv_i][in_j];
                    m.locked = !m.locked;
                } else {
                    let m = &mut ctrl.master.mv_cell_meta[cv_i][in_j];
                    m.locked = !m.locked;
                }
            }
            CellAction::Copy(cv_i, in_j, is_dv) => {
                ctrl.master.ensure_cell_base_curve(cv_i, in_j, is_dv);
                let in_name = if is_dv {
                    &ctrl.master.dvs[in_j].name
                } else {
                    &ctrl.master.mvs[in_j].name
                };
                let meta = if is_dv {
                    &ctrl.master.dv_cell_meta[cv_i][in_j]
                } else {
                    &ctrl.master.mv_cell_meta[cv_i][in_j]
                };
                state.clipboard = Some(CurveClipboard {
                    source_label: format!("{} <- {}", ctrl.master.cvs[cv_i].name, in_name),
                    base_curve: meta.base_curve.clone(),
                    ops: meta.ops.clone(),
                });
            }
            CellAction::Paste(cv_i, in_j, is_dv) => {
                if let Some(cb) = state.clipboard.clone() {
                    if ctrl.master.kind == ModelKind::Parametric {
                        ctrl.master.materialize_fopdt_to_step_coefficients();
                        ctrl.master.kind = ModelKind::StepResponse;
                    }
                    if is_dv {
                        let m = &mut ctrl.master.dv_cell_meta[cv_i][in_j];
                        m.base_curve = cb.base_curve;
                        m.ops = cb.ops;
                        ctrl.dv_provenance[cv_i][in_j] = format!("Pasted ({})", cb.source_label);
                    } else {
                        let m = &mut ctrl.master.mv_cell_meta[cv_i][in_j];
                        m.base_curve = cb.base_curve;
                        m.ops = cb.ops;
                        ctrl.mv_provenance[cv_i][in_j] = format!("Pasted ({})", cb.source_label);
                    }
                    ctrl.master.recompute_cell_curve(cv_i, in_j, is_dv);
                }
            }
            CellAction::ResetToBase(cv_i, in_j, is_dv) => {
                ctrl.master.reset_cell_to_base(cv_i, in_j, is_dv);
            }
            CellAction::ZeroCell(cv_i, in_j, is_dv) => {
                ctrl.master.zero_cell(cv_i, in_j, is_dv);
                if is_dv {
                    ctrl.dv_provenance[cv_i][in_j] = "Zeroed".to_string();
                } else {
                    ctrl.mv_provenance[cv_i][in_j] = "Zeroed".to_string();
                }
            }
            CellAction::RemoveCv(cv_i) => {
                ctrl.master.remove_cv_row(cv_i);
                if cv_i < ctrl.mv_provenance.len() {
                    ctrl.mv_provenance.remove(cv_i);
                }
                if cv_i < ctrl.dv_provenance.len() {
                    ctrl.dv_provenance.remove(cv_i);
                }
                state.selected_cell = None;
                state.workbench_open = false;
                ctrl.sync_dimensions(ds_count);
            }
            CellAction::RemoveInput(in_j, is_dv) => {
                if is_dv {
                    ctrl.master.remove_dv_col(in_j);
                    for r in &mut ctrl.dv_provenance {
                        if in_j < r.len() { r.remove(in_j); }
                    }
                } else {
                    ctrl.master.remove_mv_col(in_j);
                    for r in &mut ctrl.mv_provenance {
                        if in_j < r.len() { r.remove(in_j); }
                    }
                }
                state.selected_cell = None;
                state.workbench_open = false;
                ctrl.sync_dimensions(ds_count);
            }
        }
    }

    // --- 3. Floating Non-Destructive Curve Workbench Modal ---
    if state.workbench_open {
        if let Some((cv_i, in_j, is_dv)) = state.selected_cell {
            let valid = cv_i < ctrl.master.cvs.len()
                && ((is_dv && in_j < ctrl.master.dvs.len()) || (!is_dv && in_j < ctrl.master.mvs.len()));
            if valid {
                show_curve_workbench_modal(ui.ctx(), ctrl, state, cv_i, in_j, is_dv, tokens);
            } else {
                state.workbench_open = false;
            }
        } else {
            state.workbench_open = false;
        }
    }
}

fn show_curve_workbench_modal(
    ctx: &egui::Context,
    ctrl: &mut StudioController,
    state: &mut MatrixTabState,
    cv_i: usize,
    in_j: usize,
    is_dv: bool,
    tokens: &ThemeTokens,
) {
    let cv_name = ctrl.master.cvs[cv_i].name.clone();
    let cv_units = ctrl.master.cvs[cv_i].units.clone();
    let is_int = ctrl.master.cvs[cv_i].is_integrating;
    let in_name = if is_dv {
        ctrl.master.dvs[in_j].name.clone()
    } else {
        ctrl.master.mvs[in_j].name.clone()
    };
    let prov = if is_dv {
        ctrl.dv_provenance[cv_i][in_j].clone()
    } else {
        ctrl.mv_provenance[cv_i][in_j].clone()
    };
    let ts = ctrl.master.sample_time.max(0.1);
    let p = ctrl.master.prediction_horizon.max(2);

    let mut open = state.workbench_open;
    let mut close_clicked = false;
    let mut dirty = false;

    egui::Window::new(format!("Curve Workbench — {} <- {}", cv_name, in_name))
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .min_width(680.0)
        .max_width(680.0)
        .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
        .show(ctx, |ui| {
            let meta = if is_dv {
                &mut ctrl.master.dv_cell_meta[cv_i][in_j]
            } else {
                &mut ctrl.master.mv_cell_meta[cv_i][in_j]
            };

            let base_curve = meta.base_curve.clone();
            let eff_curve = apply_curve_ops(&base_curve, &meta.ops, ts, p, is_int);
            let base_k = base_curve.last().copied().unwrap_or(0.0);
            let eff_k = eff_curve.last().copied().unwrap_or(0.0);
            let (k_approx, tau_approx, theta_approx) = fit_fopdt_to_step_curve(&eff_curve, ts);
            let eff_rate = curve_tail_ramp_rate_per_min(&eff_curve, ts);

            // Top summary strip
            ui.horizontal_wrapped(|ui| {
                tokens.kpi_pill(ui, "SOURCE", &prov, tokens.text_secondary);
                if is_int {
                    tokens.kpi_pill(ui, "RAMP RATE", &format!("{:+.4} {}/min", eff_rate, cv_units), tokens.warn);
                } else {
                    tokens.kpi_pill(ui, "BASE K", &format!("{:+.4}", base_k), tokens.text_muted);
                    tokens.kpi_pill(ui, "EFF K", &format!("{:+.4}", eff_k), tokens.ok);
                    ui.label(
                        RichText::new(format!("FOPDT: K={:+.3}, τ={:.0}s, θ={:.0}s", k_approx, tau_approx, theta_approx))
                            .small()
                            .color(tokens.text_muted),
                    );
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.checkbox(&mut meta.locked, "Lock Curve")
                        .on_hover_text("Prevent Promote All from overwriting this tuned curve");
                });
            });

            ui.add_space(6.0);

            // Live Original (dashed) vs. Modified (solid) Step Plot
            let base_pts: PlotPoints = base_curve
                .iter()
                .enumerate()
                .map(|(t, &v)| [(((t + 1) as f64) * ts) / 60.0, v])
                .collect();
            let eff_pts: PlotPoints = eff_curve
                .iter()
                .enumerate()
                .map(|(t, &v)| [(((t + 1) as f64) * ts) / 60.0, v])
                .collect();

            crate::ui::configure_plot(
                Plot::new(("curve_wb_plot", is_dv, cv_i, in_j))
                    .height(210.0)
                    .x_axis_label("Time (min)")
                    .y_axis_label("Unit Step Response (Δu = 1)")
                    .legend(egui_plot::Legend::default().position(egui_plot::Corner::RightBottom)),
                false,
            )
            .show(ui, |plot_ui| {
                plot_ui.hline(
                    HLine::new(0.0)
                        .color(Color32::from_rgba_unmultiplied(150, 160, 180, 90))
                        .style(LineStyle::dotted_dense()),
                );
                plot_ui.line(
                    Line::new(base_pts)
                        .color(tokens.text_muted)
                        .style(LineStyle::dashed_loose())
                        .width(1.6)
                        .name("Promoted Base"),
                );
                plot_ui.line(
                    Line::new(eff_pts)
                        .color(tokens.accent_primary)
                        .width(2.5)
                        .name("Modified Curve"),
                );
            });

            ui.add_space(8.0);

            // Add-Operation Toolbar
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Add Operation:").small().strong().color(tokens.info));
                if ui.small_button("+ Time Shift").clicked() {
                    meta.ops.push(CurveOpStep { enabled: true, op: CurveOp::TimeShift { delta_sec: ts } });
                    dirty = true;
                }
                if ui.small_button("+ Gain Scale").clicked() {
                    meta.ops.push(CurveOpStep { enabled: true, op: CurveOp::GainScale { factor: 1.0 } });
                    dirty = true;
                }
                if ui.small_button("+ Target K").clicked() {
                    meta.ops.push(CurveOpStep { enabled: true, op: CurveOp::TargetGain { target_k: eff_k } });
                    dirty = true;
                }
                if ui.small_button("+ Fit FOPDT").clicked() {
                    meta.ops.push(CurveOpStep {
                        enabled: true,
                        op: CurveOp::FitFopdt {
                            k: k_approx,
                            tau_sec: tau_approx.max(ts),
                            theta_sec: theta_approx.max(0.0),
                        },
                    });
                    dirty = true;
                }
                if ui.small_button("+ Smooth").clicked() {
                    meta.ops.push(CurveOpStep {
                        enabled: true,
                        op: CurveOp::Smooth { half_window: 2, passes: 2 },
                    });
                    dirty = true;
                }
                if ui.small_button("+ Flatten Tail").clicked() {
                    meta.ops.push(CurveOpStep {
                        enabled: true,
                        op: CurveOp::FlattenTail { tail_fraction: 0.20 },
                    });
                    dirty = true;
                }
                if ui.small_button("+ Pure Ramp").clicked() {
                    let seed_rate = if eff_rate.abs() > 1e-6 { eff_rate } else { 0.01 };
                    meta.ops.push(CurveOpStep {
                        enabled: true,
                        op: CurveOp::PureRamp {
                            rate_per_min: seed_rate,
                            dead_time_sec: 0.0,
                            response_time_sec: ts * 2.0,
                        },
                    });
                    dirty = true;
                }
            });

            ui.add_space(6.0);

            // Non-destructive Curve Operation Stack
            let mut remove_idx: Option<usize> = None;
            let mut move_up: Option<usize> = None;
            let mut move_dn: Option<usize> = None;
            let op_count = meta.ops.len();

            if op_count == 0 {
                ui.label(
                    RichText::new("No active operations — showing exact promoted base curve. Click any operation above to transform non-destructively.")
                        .small()
                        .color(tokens.text_muted),
                );
            } else {
                egui::ScrollArea::vertical().max_height(180.0).show(ui, |ui| {
                    for (idx, step) in meta.ops.iter_mut().enumerate() {
                        tokens.subcard_block(ui, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                if ui.checkbox(&mut step.enabled, "").changed() {
                                    dirty = true;
                                }
                                ui.label(RichText::new(format!("#{}", idx + 1)).small().strong().color(tokens.text_muted));
                                match &mut step.op {
                                    CurveOp::TimeShift { delta_sec } => {
                                        ui.label(RichText::new("Time Shift:").small().strong().color(tokens.teal));
                                        if num_f64(ui, delta_sec).width(64.0).range(-3600.0..=3600.0).decimals(1).suffix("s").show().changed() {
                                            dirty = true;
                                        }
                                        ui.label(RichText::new(format!("({:+.1} min)", *delta_sec / 60.0)).small().color(tokens.text_muted));
                                    }
                                    CurveOp::GainScale { factor } => {
                                        ui.label(RichText::new("Gain Scale (×):").small().strong().color(tokens.ok));
                                        if num_f64(ui, factor).width(64.0).range(-20.0..=20.0).decimals(4).show().changed() {
                                            dirty = true;
                                        }
                                    }
                                    CurveOp::TargetGain { target_k } => {
                                        ui.label(RichText::new("Target Steady-State K:").small().strong().color(tokens.ok));
                                        if num_f64(ui, target_k).width(74.0).decimals(5).show().changed() {
                                            dirty = true;
                                        }
                                    }
                                    CurveOp::FitFopdt { k, tau_sec, theta_sec } => {
                                        ui.label(RichText::new("FOPDT:").small().strong().color(tokens.info));
                                        ui.label(RichText::new("K").small());
                                        if num_f64(ui, k).width(62.0).decimals(4).show().changed() { dirty = true; }
                                        ui.label(RichText::new("τ").small());
                                        if num_f64(ui, tau_sec).width(58.0).range(0.0..=20000.0).decimals(1).suffix("s").show().changed() { dirty = true; }
                                        ui.label(RichText::new("θ").small());
                                        if num_f64(ui, theta_sec).width(54.0).range(0.0..=10000.0).decimals(1).suffix("s").show().changed() { dirty = true; }
                                    }
                                    CurveOp::Smooth { half_window, passes } => {
                                        ui.label(RichText::new("Smooth:").small().strong().color(tokens.purple));
                                        ui.label(RichText::new("Window ±").small());
                                        if num_usize(ui, half_window).width(44.0).range(1..=20).show().changed() { dirty = true; }
                                        ui.label(RichText::new("Passes").small());
                                        if num_usize(ui, passes).width(44.0).range(1..=10).show().changed() { dirty = true; }
                                    }
                                    CurveOp::FlattenTail { tail_fraction } => {
                                        ui.label(RichText::new("Flatten Tail:").small().strong().color(tokens.purple));
                                        let mut pct = *tail_fraction * 100.0;
                                        if num_f64(ui, &mut pct).width(54.0).range(5.0..=50.0).decimals(1).suffix("%").show().changed() {
                                            *tail_fraction = pct / 100.0;
                                            dirty = true;
                                        }
                                    }
                                    CurveOp::PureRamp { rate_per_min, dead_time_sec, response_time_sec } => {
                                        ui.label(RichText::new("Pure Ramp:").small().strong().color(tokens.warn));
                                        ui.label(RichText::new("Rate").small());
                                        if num_f64(ui, rate_per_min).width(66.0).decimals(4).suffix("/m").show().changed() { dirty = true; }
                                        ui.label(RichText::new("θ").small());
                                        if num_f64(ui, dead_time_sec).width(54.0).range(0.0..=10000.0).decimals(1).suffix("s").show().changed() { dirty = true; }
                                        ui.label(RichText::new("τ").small());
                                        if num_f64(ui, response_time_sec).width(54.0).range(0.0..=10000.0).decimals(1).suffix("s").show().changed() { dirty = true; }
                                    }
                                }

                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    if ui.small_button("×").on_hover_text("Remove operation").clicked() {
                                        remove_idx = Some(idx);
                                    }
                                    if idx + 1 < op_count && ui.small_button("v").on_hover_text("Move down").clicked() {
                                        move_dn = Some(idx);
                                    }
                                    if idx > 0 && ui.small_button("^").on_hover_text("Move up").clicked() {
                                        move_up = Some(idx);
                                    }
                                });
                            });
                        });
                        ui.add_space(3.0);
                    }
                });
            }

            if let Some(i) = remove_idx {
                meta.ops.remove(i);
                dirty = true;
            } else if let Some(i) = move_up {
                meta.ops.swap(i - 1, i);
                dirty = true;
            } else if let Some(i) = move_dn {
                meta.ops.swap(i, i + 1);
                dirty = true;
            }

            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui.button("Reset All Ops").clicked() {
                    meta.ops.clear();
                    dirty = true;
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Done").clicked() {
                        close_clicked = true;
                    }
                });
            });
        });

    if close_clicked {
        open = false;
    }

    if dirty {
        ctrl.master.recompute_cell_curve(cv_i, in_j, is_dv);
    }
    state.workbench_open = open;
}
