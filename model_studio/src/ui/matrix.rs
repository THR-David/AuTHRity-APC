// src/ui/matrix.rs
// Master Model Matrix (SolidCraft Dark/Light Style):
//   • Inputs (MVs + DVs) as Rows × Outputs (CVs) as Columns with inline Typical Move column
//   • Shared symmetric ±Y scale per Output column & optional Typical Move scaling
//   • Right-click context menu on every cell: Curve Workbench..., Lock/Unlock, Copy/Paste, Reset, Zero/Clear
//   • Non-destructive Curve Workbench modal (Time Shift, Gain Scale, Target K, Fit FOPDT, Smooth, Flatten Tail, Pure Ramp)
//   • Ramp badges & rate readout (EU/min) for Integrating CVs + Collapsible RGA Diagnostics

use crate::icons::Icon;
use crate::model::{apply_curve_ops, CurveOp, CurveOpStep, ModelKind, StudioModel};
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
    pub show_properties: bool,
    pub selected_cell: Option<(usize, usize, bool)>, // (cv_idx, input_idx, is_dv)
    pub workbench_open: bool,
    pub clipboard: Option<CurveClipboard>,
    // Sub-matrix RGA explorer selections (empty = all)
    pub rga_sel_cvs: Vec<bool>,
    pub rga_sel_mvs: Vec<bool>,
    // Controller-vs-Controller overlay & tuning diff
    pub compare_controller: Option<usize>,
    pub show_diff_drawer: bool,
}

impl Default for MatrixTabState {
    fn default() -> Self {
        Self {
            hide_dvs: false,
            scale_by_typical_move: true,
            shared_column_y: true,
            show_diagnostics: false,
            show_properties: false,
            selected_cell: None,
            workbench_open: false,
            clipboard: None,
            rga_sel_cvs: Vec::new(),
            rga_sel_mvs: Vec::new(),
            compare_controller: None,
            show_diff_drawer: false,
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
    let active_ci = project.active_controller_idx();
    let siblings: Vec<(usize, String)> = project
        .controllers
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != active_ci)
        .map(|(i, c)| (i, c.master.name.clone()))
        .collect();
    if let Some(cmp_i) = state.compare_controller {
        if cmp_i == active_ci || cmp_i >= project.controllers.len() {
            state.compare_controller = None;
        }
    }
    let ref_model: Option<StudioModel> = state
        .compare_controller
        .and_then(|i| project.controllers.get(i))
        .map(|c| c.master.clone());

    let ctrl = project.ctrl_mut();

    // Keep RGA sub-matrix checkbox vectors synchronized to current controller dimensions
    if state.rga_sel_cvs.len() != ctrl.master.cvs.len() {
        state.rga_sel_cvs = vec![true; ctrl.master.cvs.len()];
    }
    if state.rga_sel_mvs.len() != ctrl.master.mvs.len() {
        state.rga_sel_mvs = vec![true; ctrl.master.mvs.len()];
    }

    let diff_summary = ref_model
        .as_ref()
        .map(|rm| ctrl.master.diff_against(rm));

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
            if let Some(rm) = &ref_model {
                if let Some((rcurve, _)) = rm.lookup_resampled_curve_by_name(
                    &ctrl.master.cvs[cv_i].name,
                    &r.name,
                    r.is_dv,
                    ts,
                    p_horizon,
                ) {
                    for &v in &rcurve {
                        peak = peak.max((v * mult).abs());
                    }
                }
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
            if !siblings.is_empty() {
                ui.separator();
                ui.label(RichText::new("Compare vs:").small().strong().color(tokens.warn));
                let sel_label = state
                    .compare_controller
                    .and_then(|ci| siblings.iter().find(|(i, _)| *i == ci).map(|(_, n)| n.as_str()))
                    .unwrap_or("None");
                egui::ComboBox::from_id_salt("matrix_compare_ctrl_cb")
                    .width(140.0)
                    .selected_text(sel_label)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut state.compare_controller, None, "None");
                        for (ci, name) in &siblings {
                            ui.selectable_value(&mut state.compare_controller, Some(*ci), name);
                        }
                    });
                if let Some(diff) = &diff_summary {
                    let lbl = format!("Diff ({})", diff.total_changes());
                    tokens.toggle_button(ui, &mut state.show_diff_drawer, &lbl, tokens.warn);
                }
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
                                                let ref_curve_opt = ref_model.as_ref().and_then(|rm| {
                                                    rm.lookup_resampled_curve_by_name(
                                                        &ctrl.master.cvs[cv_i].name,
                                                        &r.name,
                                                        r.is_dv,
                                                        ts,
                                                        p_horizon,
                                                    )
                                                });
                                                let ref_delta_note = ref_curve_opt.as_ref().map(|(rc, rint)| {
                                                    let rk = StudioModel::steady_or_ramp_gain(rc, ts, *rint);
                                                    let ak = StudioModel::steady_or_ramp_gain(curve, ts, is_int);
                                                    (rk, ak - rk)
                                                });
                                                let ref_hover_extra = match (&ref_model, ref_delta_note) {
                                                    (Some(rm), Some((rk, dk))) => format!(
                                                        "\nRef ({}) K = {:+.4}  (dK = {:+.4})",
                                                        rm.name, rk, dk
                                                    ),
                                                    _ => String::new(),
                                                };
                                                let hover = if is_int {
                                                    format!(
                                                        "{} <- {} [RAMP]\nSource: {}\nUnit ramp rate = {:+.5} {}/min{}{}\nRight-click for Curve Workbench",
                                                        ctrl.master.cvs[cv_i].name,
                                                        r.name,
                                                        prov,
                                                        curve_tail_ramp_rate_per_min(curve, ts),
                                                        ctrl.master.cvs[cv_i].units,
                                                        ops_summary,
                                                        ref_hover_extra
                                                    )
                                                } else {
                                                    format!(
                                                        "{} <- {}\nSource: {}\nUnit gain K = {:+.4}{}{}\nRight-click for Curve Workbench",
                                                        ctrl.master.cvs[cv_i].name,
                                                        r.name,
                                                        prov,
                                                        curve.last().copied().unwrap_or(0.0),
                                                        ops_summary,
                                                        ref_hover_extra
                                                    )
                                                };
                                                ui.label(RichText::new(val_lbl).small().strong().color(line_col))
                                                    .on_hover_text(hover);
                                                if let Some((_, dk)) = ref_delta_note {
                                                    if dk.abs() > 1e-4 {
                                                        ui.label(
                                                            RichText::new(format!("d{:+.2}", dk * mult))
                                                                .size(9.5)
                                                                .strong()
                                                                .color(tokens.warn),
                                                        );
                                                    }
                                                }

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

                                            let ref_overlay_pts: Option<PlotPoints> =
                                                ref_model.as_ref().and_then(|rm| {
                                                    rm.lookup_resampled_curve_by_name(
                                                        &ctrl.master.cvs[cv_i].name,
                                                        &r.name,
                                                        r.is_dv,
                                                        ts,
                                                        p_horizon,
                                                    )
                                                    .map(|(rc, _)| {
                                                        rc.iter()
                                                            .enumerate()
                                                            .map(|(t, &v)| {
                                                                [(((t + 1) as f64) * ts) / 60.0, v * mult]
                                                            })
                                                            .collect()
                                                    })
                                                });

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
                                                if let Some(rpts) = ref_overlay_pts {
                                                    plot_ui.line(
                                                        Line::new(rpts)
                                                            .color(tokens.warn.gamma_multiply(0.85))
                                                            .style(LineStyle::dashed_dense())
                                                            .width(1.5)
                                                            .name("Reference"),
                                                    );
                                                }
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

        // --- 2. Collapsible Build Diagnostics: Scaled Non-Square RGA & Sub-Matrix Collinearity Explorer ---
        ui.add_space(10.0);
        let full_rga = ctrl.master.analyze_full_rga();
        tokens.card_block(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                let arrow = if state.show_diagnostics { "v" } else { ">" };
                if ui
                    .button(
                        RichText::new(format!(
                            "{} Build Diagnostics: Scaled Non-Square RGA & Collinearity Explorer",
                            arrow
                        ))
                        .strong()
                        .color(tokens.warn),
                    )
                    .clicked()
                {
                    state.show_diagnostics = !state.show_diagnostics;
                }
                if let Some(full) = &full_rga {
                    let cond_color = if full.cond_scaled < 10.0 {
                        tokens.ok
                    } else if full.cond_scaled < 25.0 {
                        tokens.warn
                    } else {
                        tokens.danger
                    };
                    let rga_color = if full.max_abs_rga < 3.0 {
                        tokens.ok
                    } else if full.max_abs_rga < 8.0 {
                        tokens.warn
                    } else {
                        tokens.danger
                    };
                    let cond_lbl = if full.cond_scaled.is_finite() {
                        format!("{:.2}", full.cond_scaled)
                    } else {
                        "INF".to_string()
                    };
                    tokens.kpi_pill(ui, "SCALED κ(Gs)", &cond_lbl, cond_color);
                    tokens.kpi_pill(ui, "MAX |RGA|", &format!("{:.2}", full.max_abs_rga), rga_color);
                }
            });

            if state.show_diagnostics {
                ui.add_space(6.0);
                // Auto-detected hot 2×2 collinearity blocks
                let hot_blocks = ctrl.master.worst_collinear_2x2_blocks(6);
                if !hot_blocks.is_empty() {
                    ui.label(
                        RichText::new("HIGH-COLLINEARITY 2×2 SUB-MATRICES (CLICK TO INSPECT)")
                            .size(10.5)
                            .strong()
                            .color(tokens.warn),
                    );
                    ui.add_space(3.0);
                    ui.horizontal_wrapped(|ui| {
                        for &(c1, c2, m1, m2, cond, max_rga) in &hot_blocks {
                            let badge_col = if max_rga >= 5.0 || cond >= 20.0 {
                                tokens.danger
                            } else {
                                tokens.warn
                            };
                            let lbl = format!(
                                "{{{}, {}}} × {{{}, {}}}  |  |RGA|={:.2}  κ={:.1}",
                                ctrl.master.cvs[c1].name,
                                ctrl.master.cvs[c2].name,
                                ctrl.master.mvs[m1].name,
                                ctrl.master.mvs[m2].name,
                                max_rga,
                                cond
                            );
                            if ui
                                .button(RichText::new(lbl).size(11.0).color(badge_col))
                                .on_hover_text("Select this 2×2 block in the Sub-Matrix RGA Explorer below")
                                .clicked()
                            {
                                state.rga_sel_cvs.fill(false);
                                state.rga_sel_mvs.fill(false);
                                state.rga_sel_cvs[c1] = true;
                                state.rga_sel_cvs[c2] = true;
                                state.rga_sel_mvs[m1] = true;
                                state.rga_sel_mvs[m2] = true;
                            }
                        }
                    });
                    ui.add_space(6.0);
                }

                // Sub-matrix selector checkboxes
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Sub-Matrix Selection:").small().strong().color(tokens.text_secondary));
                    if ui.small_button("All").clicked() {
                        state.rga_sel_cvs.fill(true);
                        state.rga_sel_mvs.fill(true);
                    }
                    if ui
                        .small_button("Active Ranked CVs")
                        .on_hover_text("Select all CVs that have at least one active High/Low priority rank")
                        .clicked()
                    {
                        for (i, cv) in ctrl.master.cvs.iter().enumerate() {
                            state.rga_sel_cvs[i] =
                                authrity_apc_engine::steady_state::is_limit_active(cv.rank, cv.ece_high)
                                    || authrity_apc_engine::steady_state::is_limit_active(cv.rank_low, cv.ece_low);
                        }
                        state.rga_sel_mvs.fill(true);
                    }
                    if ui.small_button("Clear").clicked() {
                        state.rga_sel_cvs.fill(false);
                        state.rga_sel_mvs.fill(false);
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("CVs:").small().strong().color(tokens.ok));
                    for (i, cv) in ctrl.master.cvs.iter().enumerate() {
                        ui.checkbox(&mut state.rga_sel_cvs[i], &cv.name);
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("MVs:").small().strong().color(tokens.info));
                    for (j, mv) in ctrl.master.mvs.iter().enumerate() {
                        ui.checkbox(&mut state.rga_sel_mvs[j], &mv.name);
                    }
                });

                let sel_cvs: Vec<usize> = state
                    .rga_sel_cvs
                    .iter()
                    .enumerate()
                    .filter_map(|(i, &on)| on.then_some(i))
                    .collect();
                let sel_mvs: Vec<usize> = state
                    .rga_sel_mvs
                    .iter()
                    .enumerate()
                    .filter_map(|(j, &on)| on.then_some(j))
                    .collect();

                ui.add_space(6.0);
                if let Some(sub) = ctrl.master.analyze_rga_submatrix(&sel_cvs, &sel_mvs) {
                    let mode_tag = if sub.is_square {
                        format!("Square {}×{} RGA = Gs ∘ (Gs⁻¹)ᵀ", sub.cv_indices.len(), sub.mv_indices.len())
                    } else {
                        format!(
                            "Non-Square {}×{} RGA = Gs ∘ (Gs⁺)ᵀ (Scaled by MV TypicalMove / CV Span)",
                            sub.cv_indices.len(),
                            sub.mv_indices.len()
                        )
                    };
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(mode_tag).small().strong().color(tokens.text_secondary));
                        let sv_str: Vec<String> = sub
                            .singular_values
                            .iter()
                            .map(|s| format!("{:.3}", s))
                            .collect();
                        ui.label(
                            RichText::new(format!(
                                "  |  Scaled κ={:.2}  (Raw κ={:.1})  |  RGA#={:.2}  |  σ = [{}]",
                                sub.cond_scaled.min(9999.0),
                                sub.cond_raw.min(9999.0),
                                sub.rga_number,
                                sv_str.join(", ")
                            ))
                            .small()
                            .monospace()
                            .color(tokens.text_muted),
                        );
                    });

                    // Engineering verdict
                    let (verdict, v_col) = if !sub.cond_scaled.is_finite() || sub.max_abs_rga > 10.0 || sub.cond_scaled > 30.0 {
                        (
                            "SEVERE COLLINEARITY / ILL-CONDITIONED — high sensitivity to small gain errors; inspect gain ratios or decouple via Curve Workbench.",
                            tokens.danger,
                        )
                    } else if sub.max_abs_rga > 4.0 || sub.cond_scaled > 12.0 {
                        (
                            "MODERATE INTERACTION — check gain signs & relative magnitudes before tightening CV ranks.",
                            tokens.warn,
                        )
                    } else {
                        (
                            "WELL-CONDITIONED — healthy multivariable decoupling across selected CVs and MVs.",
                            tokens.ok,
                        )
                    };
                    ui.label(RichText::new(verdict).small().strong().color(v_col));
                    ui.add_space(4.0);

                    egui::Grid::new("rga_grid")
                        .striped(true)
                        .spacing([14.0, 4.0])
                        .show(ui, |ui| {
                            ui.label("");
                            for &mj in &sub.mv_indices {
                                ui.label(RichText::new(&ctrl.master.mvs[mj].name).strong().color(tokens.info));
                            }
                            ui.label(RichText::new("Row Sum").small().strong().color(tokens.text_muted));
                            ui.end_row();

                            for (ri, &ci) in sub.cv_indices.iter().enumerate() {
                                let cv = &ctrl.master.cvs[ci];
                                let lbl = if cv.is_integrating {
                                    format!("{} [RAMP]", cv.name)
                                } else {
                                    cv.name.clone()
                                };
                                ui.label(RichText::new(lbl).strong().color(tokens.text_primary));
                                let mut row_sum = 0.0;
                                for cj in 0..sub.mv_indices.len() {
                                    let v = sub.rga[(ri, cj)];
                                    row_sum += v;
                                    let col = if v < -0.05 || v.abs() > 5.0 {
                                        tokens.danger
                                    } else if (v - 1.0).abs() < 0.3 {
                                        tokens.ok
                                    } else {
                                        tokens.text_secondary
                                    };
                                    ui.label(
                                        RichText::new(format!(
                                            "{:+.3}  (Gs={:+.2})",
                                            v,
                                            sub.g_scaled[(ri, cj)]
                                        ))
                                        .monospace()
                                        .size(11.5)
                                        .color(col),
                                    )
                                    .on_hover_text(format!(
                                        "Raw Gain G = {:+.4}\nScaled Gain Gs = {:+.4}\nRGA λ = {:+.4}",
                                        sub.g_raw[(ri, cj)],
                                        sub.g_scaled[(ri, cj)],
                                        v
                                    ));
                                }
                                ui.label(
                                    RichText::new(format!("{:.3}", row_sum))
                                        .small()
                                        .monospace()
                                        .color(tokens.text_muted),
                                );
                                ui.end_row();
                            }

                            ui.label(RichText::new("Col Sum").small().strong().color(tokens.text_muted));
                            for cj in 0..sub.mv_indices.len() {
                                let col_sum: f64 = (0..sub.cv_indices.len())
                                    .map(|ri| sub.rga[(ri, cj)])
                                    .sum();
                                ui.label(
                                    RichText::new(format!("{:.3}", col_sum))
                                        .small()
                                        .monospace()
                                        .color(tokens.text_muted),
                                );
                            }
                            ui.label("");
                            ui.end_row();
                        });
                } else {
                    ui.label(
                        RichText::new("Select at least 1 CV and 1 MV above to compute Scaled RGA.")
                            .small()
                            .color(tokens.text_muted),
                    );
                }
            }
        });

        // --- 3. Controller-vs-Controller Diff Drawer (when a reference sibling is selected) ---
        if let (Some(rm), Some(diff)) = (&ref_model, &diff_summary) {
            if state.show_diff_drawer {
                ui.add_space(10.0);
                tokens.card_block(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        tokens.section_micro_label(
                            ui,
                            &format!(
                                "Controller Comparison: {} (Active)  vs.  {} (Reference)",
                                ctrl.master.name, rm.name
                            ),
                            tokens.warn,
                        );
                        tokens.kpi_pill(ui, "GAIN DIFFS", &diff.gain_diffs.len().to_string(), tokens.info);
                        tokens.kpi_pill(ui, "TUNING DIFFS", &diff.tuning_diffs.len().to_string(), tokens.warn);
                    });

                    // Added / Removed tags summary
                    if !diff.added_cvs.is_empty()
                        || !diff.removed_cvs.is_empty()
                        || !diff.added_mvs.is_empty()
                        || !diff.removed_mvs.is_empty()
                        || !diff.added_dvs.is_empty()
                        || !diff.removed_dvs.is_empty()
                    {
                        ui.add_space(4.0);
                        ui.horizontal_wrapped(|ui| {
                            if !diff.added_cvs.is_empty() {
                                ui.label(RichText::new(format!("+CVs: {}", diff.added_cvs.join(", "))).small().color(tokens.ok));
                            }
                            if !diff.removed_cvs.is_empty() {
                                ui.label(RichText::new(format!("-CVs: {}", diff.removed_cvs.join(", "))).small().color(tokens.danger));
                            }
                            if !diff.added_mvs.is_empty() {
                                ui.label(RichText::new(format!("+MVs: {}", diff.added_mvs.join(", "))).small().color(tokens.ok));
                            }
                            if !diff.removed_mvs.is_empty() {
                                ui.label(RichText::new(format!("-MVs: {}", diff.removed_mvs.join(", "))).small().color(tokens.danger));
                            }
                            if !diff.added_dvs.is_empty() {
                                ui.label(RichText::new(format!("+DVs: {}", diff.added_dvs.join(", "))).small().color(tokens.ok));
                            }
                            if !diff.removed_dvs.is_empty() {
                                ui.label(RichText::new(format!("-DVs: {}", diff.removed_dvs.join(", "))).small().color(tokens.danger));
                            }
                        });
                    }

                    if diff.total_changes() == 0 {
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new("No differences detected — both controllers have identical variables, gains, and tuning.")
                                .small()
                                .color(tokens.ok),
                        );
                    } else {
                        ui.add_space(6.0);
                        ui.columns(2, |cols| {
                            cols[0].label(
                                RichText::new(format!("STEADY-STATE GAIN DIFFERENCES ({})", diff.gain_diffs.len()))
                                    .size(10.5)
                                    .strong()
                                    .color(tokens.info),
                            );
                            if diff.gain_diffs.is_empty() {
                                cols[0].label(RichText::new("All shared curve gains match.").small().color(tokens.text_muted));
                            } else {
                                egui::Grid::new("ctrl_gain_diff_grid")
                                    .striped(true)
                                    .spacing([10.0, 3.0])
                                    .show(&mut cols[0], |ui| {
                                        for h in ["CV", "Input", "Active K", "Ref K", "Delta"] {
                                            ui.label(RichText::new(h).small().strong().color(tokens.text_secondary));
                                        }
                                        ui.end_row();
                                        for row in &diff.gain_diffs {
                                            ui.label(RichText::new(&row.cv_name).small().strong());
                                            let in_lbl = if row.is_dv {
                                                format!("{} [DV]", row.input_name)
                                            } else {
                                                row.input_name.clone()
                                            };
                                            ui.label(RichText::new(in_lbl).small().color(tokens.info));
                                            ui.label(RichText::new(format!("{:+.4}", row.active_k)).small().monospace());
                                            ui.label(RichText::new(format!("{:+.4}", row.ref_k)).small().monospace().color(tokens.text_muted));
                                            let d_col = if row.delta_k > 0.0 { tokens.ok } else { tokens.danger };
                                            ui.label(RichText::new(format!("{:+.4}", row.delta_k)).small().monospace().strong().color(d_col));
                                            ui.end_row();
                                        }
                                    });
                            }

                            cols[1].label(
                                RichText::new(format!("TUNING & LIMIT DIFFERENCES ({})", diff.tuning_diffs.len()))
                                    .size(10.5)
                                    .strong()
                                    .color(tokens.warn),
                            );
                            if diff.tuning_diffs.is_empty() {
                                cols[1].label(RichText::new("All shared tuning & limits match.").small().color(tokens.text_muted));
                            } else {
                                egui::Grid::new("ctrl_tuning_diff_grid")
                                    .striped(true)
                                    .spacing([10.0, 3.0])
                                    .show(&mut cols[1], |ui| {
                                        for h in ["Variable", "Parameter", "Active", "Reference"] {
                                            ui.label(RichText::new(h).small().strong().color(tokens.text_secondary));
                                        }
                                        ui.end_row();
                                        for row in &diff.tuning_diffs {
                                            ui.label(RichText::new(format!("{} ({})", row.variable, row.role)).small().strong());
                                            ui.label(RichText::new(&row.parameter).small().color(tokens.text_secondary));
                                            ui.label(RichText::new(&row.active_val).small().monospace().strong().color(tokens.warn));
                                            ui.label(RichText::new(&row.ref_val).small().monospace().color(tokens.text_muted));
                                            ui.end_row();
                                        }
                                    });
                            }
                        });
                    }
                });
            }
        }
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

    // --- 4. Floating Master Model Properties Modal (Reorder Independents & Dependents) ---
    if state.show_properties {
        show_properties_modal(ui.ctx(), ctrl, state, tokens);
    }
}

fn show_properties_modal(
    ctx: &egui::Context,
    ctrl: &mut StudioController,
    state: &mut MatrixTabState,
    tokens: &ThemeTokens,
) {
    let mut open = state.show_properties;
    let mut close_clicked = false;
    let mut mv_move: Option<(usize, usize)> = None;
    let mut dv_move: Option<(usize, usize)> = None;
    let mut cv_move: Option<(usize, usize)> = None;
    let mut sort_mvs_az = false;
    let mut sort_dvs_az = false;
    let mut sort_cvs_az = false;
    let mut sort_cvs_rank = false;

    egui::Window::new(format!("Model Properties — {}", ctrl.master.name))
        .id(egui::Id::new("master_model_properties_modal"))
        .open(&mut open)
        .collapsible(false)
        .resizable(true)
        .default_width(760.0)
        .min_width(640.0)
        .default_height(480.0)
        .show(ctx, |ui| {
            ui.label(
                RichText::new("Reorder Independents (Matrix Rows) and Dependents (Matrix Columns). Curves, metadata, provenance, and Steady-State measurements stay synchronized.")
                    .small()
                    .color(tokens.text_muted),
            );
            ui.add_space(6.0);

            ui.columns(2, |cols| {
                // --- LEFT COLUMN: INDEPENDENTS (MVs + DVs) ---
                cols[0].vertical(|ui| {
                    tokens.subcard_block(ui, |ui| {
                        ui.horizontal(|ui| {
                            tokens.section_micro_label(
                                ui,
                                &format!("Manipulated Variables — MVs ({})", ctrl.master.mvs.len()),
                                tokens.info,
                            );
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ctrl.master.mvs.len() > 1 && ui.small_button("Sort A-Z").clicked() {
                                    sort_mvs_az = true;
                                }
                            });
                        });
                        ui.add_space(4.0);
                        let n_mv = ctrl.master.mvs.len();
                        egui::ScrollArea::vertical()
                            .id_salt("props_mvs_scroll")
                            .max_height(185.0)
                            .show(ui, |ui| {
                                egui::Grid::new("props_mvs_grid")
                                    .striped(true)
                                    .spacing([6.0, 3.0])
                                    .show(ui, |ui| {
                                        for (j, mv) in ctrl.master.mvs.iter().enumerate() {
                                            ui.label(RichText::new(format!("{}.", j + 1)).small().monospace().color(tokens.text_muted));
                                            ui.label(RichText::new(&mv.name).strong().color(tokens.info));
                                            ui.label(RichText::new(&mv.units).small().color(tokens.text_muted));
                                            ui.horizontal(|ui| {
                                                ui.spacing_mut().item_spacing.x = 2.0;
                                                if ui.add_enabled(j > 0, egui::Button::new("Top").small()).clicked() {
                                                    mv_move = Some((j, 0));
                                                }
                                                if ui
                                                    .add_enabled_ui(j > 0, |ui| {
                                                        tokens.icon_small_button(ui, Icon::ArrowUp, tokens.text_primary)
                                                    })
                                                    .inner
                                                    .on_hover_text("Move Up")
                                                    .clicked()
                                                {
                                                    mv_move = Some((j, j - 1));
                                                }
                                                if ui
                                                    .add_enabled_ui(j + 1 < n_mv, |ui| {
                                                        tokens.icon_small_button(ui, Icon::ArrowDown, tokens.text_primary)
                                                    })
                                                    .inner
                                                    .on_hover_text("Move Down")
                                                    .clicked()
                                                {
                                                    mv_move = Some((j, j + 1));
                                                }
                                                if ui.add_enabled(j + 1 < n_mv, egui::Button::new("Bot").small()).clicked() {
                                                    mv_move = Some((j, n_mv - 1));
                                                }
                                            });
                                            ui.end_row();
                                        }
                                    });
                            });
                    });

                    ui.add_space(8.0);

                    tokens.subcard_block(ui, |ui| {
                        ui.horizontal(|ui| {
                            tokens.section_micro_label(
                                ui,
                                &format!("Disturbance Variables — DVs ({})", ctrl.master.dvs.len()),
                                tokens.pink,
                            );
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ctrl.master.dvs.len() > 1 && ui.small_button("Sort A-Z").clicked() {
                                    sort_dvs_az = true;
                                }
                            });
                        });
                        ui.add_space(4.0);
                        let n_dv = ctrl.master.dvs.len();
                        if n_dv == 0 {
                            ui.label(RichText::new("No DVs configured.").small().color(tokens.text_muted));
                        } else {
                            egui::ScrollArea::vertical()
                                .id_salt("props_dvs_scroll")
                                .max_height(135.0)
                                .show(ui, |ui| {
                                    egui::Grid::new("props_dvs_grid")
                                        .striped(true)
                                        .spacing([6.0, 3.0])
                                        .show(ui, |ui| {
                                            for (d, dv) in ctrl.master.dvs.iter().enumerate() {
                                                ui.label(RichText::new(format!("{}.", d + 1)).small().monospace().color(tokens.text_muted));
                                                ui.label(RichText::new(&dv.name).strong().color(tokens.pink));
                                                ui.label(RichText::new(&dv.units).small().color(tokens.text_muted));
                                                ui.horizontal(|ui| {
                                                    ui.spacing_mut().item_spacing.x = 2.0;
                                                    if ui.add_enabled(d > 0, egui::Button::new("Top").small()).clicked() {
                                                        dv_move = Some((d, 0));
                                                    }
                                                    if ui
                                                        .add_enabled_ui(d > 0, |ui| {
                                                            tokens.icon_small_button(ui, Icon::ArrowUp, tokens.text_primary)
                                                        })
                                                        .inner
                                                        .on_hover_text("Move Up")
                                                        .clicked()
                                                    {
                                                        dv_move = Some((d, d - 1));
                                                    }
                                                    if ui
                                                        .add_enabled_ui(d + 1 < n_dv, |ui| {
                                                            tokens.icon_small_button(ui, Icon::ArrowDown, tokens.text_primary)
                                                        })
                                                        .inner
                                                        .on_hover_text("Move Down")
                                                        .clicked()
                                                    {
                                                        dv_move = Some((d, d + 1));
                                                    }
                                                    if ui.add_enabled(d + 1 < n_dv, egui::Button::new("Bot").small()).clicked() {
                                                        dv_move = Some((d, n_dv - 1));
                                                    }
                                                });
                                                ui.end_row();
                                            }
                                        });
                                });
                        }
                    });
                });

                // --- RIGHT COLUMN: DEPENDENTS (CVs) ---
                cols[1].vertical(|ui| {
                    tokens.subcard_block(ui, |ui| {
                        ui.horizontal(|ui| {
                            tokens.section_micro_label(
                                ui,
                                &format!("Controlled Variables — CVs ({})", ctrl.master.cvs.len()),
                                tokens.ok,
                            );
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ctrl.master.cvs.len() > 1 {
                                    if ui.small_button("Sort A-Z").clicked() {
                                        sort_cvs_az = true;
                                    }
                                    if ui
                                        .small_button("Sort by Rank")
                                        .on_hover_text("Order CVs by highest active priority rank (Rank 1 first, Indications last)")
                                        .clicked()
                                    {
                                        sort_cvs_rank = true;
                                    }
                                }
                            });
                        });
                        ui.add_space(4.0);
                        let n_cv = ctrl.master.cvs.len();
                        egui::ScrollArea::vertical()
                            .id_salt("props_cvs_scroll")
                            .max_height(345.0)
                            .show(ui, |ui| {
                                egui::Grid::new("props_cvs_grid")
                                    .striped(true)
                                    .spacing([6.0, 3.0])
                                    .show(ui, |ui| {
                                        for (i, cv) in ctrl.master.cvs.iter().enumerate() {
                                            ui.label(RichText::new(format!("{}.", i + 1)).small().monospace().color(tokens.text_muted));
                                            ui.horizontal(|ui| {
                                                ui.label(RichText::new(&cv.name).strong().color(tokens.text_primary));
                                                if cv.is_integrating {
                                                    ui.label(RichText::new("RAMP").size(9.5).strong().color(tokens.warn));
                                                }
                                            });
                                            let min_rk = cv.rank.min(cv.rank_low);
                                            let rk_txt = if min_rk >= 9999 {
                                                "Ind".to_string()
                                            } else {
                                                format!("R{}", min_rk)
                                            };
                                            ui.label(RichText::new(rk_txt).small().monospace().color(tokens.text_muted));
                                            ui.horizontal(|ui| {
                                                ui.spacing_mut().item_spacing.x = 2.0;
                                                if ui.add_enabled(i > 0, egui::Button::new("Top").small()).clicked() {
                                                    cv_move = Some((i, 0));
                                                }
                                                if ui
                                                    .add_enabled_ui(i > 0, |ui| {
                                                        tokens.icon_small_button(ui, Icon::ArrowUp, tokens.text_primary)
                                                    })
                                                    .inner
                                                    .on_hover_text("Move Up")
                                                    .clicked()
                                                {
                                                    cv_move = Some((i, i - 1));
                                                }
                                                if ui
                                                    .add_enabled_ui(i + 1 < n_cv, |ui| {
                                                        tokens.icon_small_button(ui, Icon::ArrowDown, tokens.text_primary)
                                                    })
                                                    .inner
                                                    .on_hover_text("Move Down")
                                                    .clicked()
                                                {
                                                    cv_move = Some((i, i + 1));
                                                }
                                                if ui.add_enabled(i + 1 < n_cv, egui::Button::new("Bot").small()).clicked() {
                                                    cv_move = Some((i, n_cv - 1));
                                                }
                                            });
                                            ui.end_row();
                                        }
                                    });
                            });
                    });
                });
            });

            ui.add_space(8.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Close").clicked() {
                    close_clicked = true;
                }
            });
        });

    let mut reordered = false;
    if let Some((from, to)) = mv_move {
        ctrl.move_mv(from, to);
        if from < state.rga_sel_mvs.len() && to < state.rga_sel_mvs.len() {
            let v = state.rga_sel_mvs.remove(from);
            state.rga_sel_mvs.insert(to, v);
        }
        reordered = true;
    } else if let Some((from, to)) = dv_move {
        ctrl.move_dv(from, to);
        reordered = true;
    } else if let Some((from, to)) = cv_move {
        ctrl.move_cv(from, to);
        if from < state.rga_sel_cvs.len() && to < state.rga_sel_cvs.len() {
            let v = state.rga_sel_cvs.remove(from);
            state.rga_sel_cvs.insert(to, v);
        }
        reordered = true;
    } else if sort_mvs_az {
        let mut names: Vec<String> = ctrl.master.mvs.iter().map(|m| m.name.clone()).collect();
        names.sort_by_key(|s| s.to_lowercase());
        for (target_idx, target_name) in names.iter().enumerate() {
            if let Some(cur_idx) = ctrl.master.mvs.iter().position(|m| &m.name == target_name) {
                ctrl.move_mv(cur_idx, target_idx);
            }
        }
        state.rga_sel_mvs.clear();
        reordered = true;
    } else if sort_dvs_az {
        let mut names: Vec<String> = ctrl.master.dvs.iter().map(|d| d.name.clone()).collect();
        names.sort_by_key(|s| s.to_lowercase());
        for (target_idx, target_name) in names.iter().enumerate() {
            if let Some(cur_idx) = ctrl.master.dvs.iter().position(|d| &d.name == target_name) {
                ctrl.move_dv(cur_idx, target_idx);
            }
        }
        reordered = true;
    } else if sort_cvs_az {
        let mut names: Vec<String> = ctrl.master.cvs.iter().map(|c| c.name.clone()).collect();
        names.sort_by_key(|s| s.to_lowercase());
        for (target_idx, target_name) in names.iter().enumerate() {
            if let Some(cur_idx) = ctrl.master.cvs.iter().position(|c| &c.name == target_name) {
                ctrl.move_cv(cur_idx, target_idx);
            }
        }
        state.rga_sel_cvs.clear();
        reordered = true;
    } else if sort_cvs_rank {
        let mut keyed: Vec<(u32, String)> = ctrl
            .master
            .cvs
            .iter()
            .map(|c| (c.rank.min(c.rank_low), c.name.clone()))
            .collect();
        keyed.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.to_lowercase().cmp(&b.1.to_lowercase())));
        for (target_idx, (_, target_name)) in keyed.iter().enumerate() {
            if let Some(cur_idx) = ctrl.master.cvs.iter().position(|c| &c.name == target_name) {
                ctrl.move_cv(cur_idx, target_idx);
            }
        }
        state.rga_sel_cvs.clear();
        reordered = true;
    }

    if reordered {
        state.selected_cell = None;
        state.workbench_open = false;
    }
    if close_clicked {
        open = false;
    }
    state.show_properties = open;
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
