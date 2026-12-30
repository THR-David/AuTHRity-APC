// src/ui/matrix.rs
// Master Model Matrix:
//   • Inputs (MVs + DVs) as Rows × Outputs (CVs) as Columns with inline Typical Move column
//   • Shared symmetric ±Y scale per Output column & optional Typical Move scaling
//   • Right-click context menu on every cell: Curve Workbench..., Lock/Unlock, Copy/Paste, Reset, Zero/Clear
//   • Non-destructive Curve Workbench modal (Time Shift, Gain Scale, Target K, Fit FOPDT, Smooth, Flatten Tail, Pure Ramp)
//   • Ramp badges & rate readout (EU/min) for Integrating CVs + Collapsible RGA Diagnostics

use crate::icons::Icon;
use crate::model::{apply_curve_ops, CurveOp, CurveOpStep, ModelKind, RgaPair2x2, StudioModel};
use crate::project::{StudioController, StudioProject};
use crate::sysid::fit_fopdt_to_step_curve;
use crate::theme::ThemeTokens;
use crate::ui::help::{card_help_button, HelpTopic};
use crate::ui::{num_f64, num_usize};
use eframe::egui::{self, Color32, CornerRadius, RichText, Stroke};
use egui_extras::{Column, TableBuilder};
use egui_plot::{HLine, Line, LineStyle, Plot, PlotBounds, PlotPoints};

#[derive(Clone)]
pub struct CurveClipboard {
    pub source_label: String,
    pub base_curve: Vec<f64>,
    pub dt_sec: f64,
    pub is_integrating: bool,
    pub ops: Vec<CurveOpStep>,
}

/// Apply a `CurveClipboard` payload onto a target Master Model `(cv_i, in_j, is_dv)` cell,
/// automatically time-resampling if the copied curve's `(dt_sec, len)` differs from the Master Model.
/// Returns `false` if the target cell is locked or indices are out of bounds.
pub fn paste_clipboard_into_master_cell(
    ctrl: &mut StudioController,
    cv_i: usize,
    in_j: usize,
    is_dv: bool,
    cb: &CurveClipboard,
) -> bool {
    if cv_i >= ctrl.master.cvs.len() {
        return false;
    }
    if is_dv {
        if in_j >= ctrl.master.dvs.len() {
            return false;
        }
    } else if in_j >= ctrl.master.mvs.len() {
        return false;
    }

    if ctrl.master.kind == ModelKind::Parametric {
        ctrl.master.materialize_fopdt_to_step_coefficients();
        ctrl.master.kind = ModelKind::StepResponse;
    }
    ctrl.master.sync_dimensions();

    let locked = if is_dv {
        ctrl.master.dv_cell_meta[cv_i][in_j].locked
    } else {
        ctrl.master.mv_cell_meta[cv_i][in_j].locked
    };
    if locked {
        return false;
    }

    let master_ts = ctrl.master.sample_time.max(0.1);
    let master_p = ctrl.master.prediction_horizon.max(1);
    let src_dt = if cb.dt_sec > 0.05 { cb.dt_sec } else { master_ts };
    let is_ramp = cb.is_integrating || ctrl.master.cvs[cv_i].is_integrating;

    let resampled_base =
        if (src_dt - master_ts).abs() > 1e-6 || cb.base_curve.len() != master_p {
            crate::model::resample_step_curve(&cb.base_curve, src_dt, master_ts, master_p, is_ramp)
        } else {
            cb.base_curve.clone()
        };

    if is_dv {
        let m = &mut ctrl.master.dv_cell_meta[cv_i][in_j];
        m.base_curve = resampled_base;
        m.ops = cb.ops.clone();
        if cv_i < ctrl.dv_provenance.len() && in_j < ctrl.dv_provenance[cv_i].len() {
            ctrl.dv_provenance[cv_i][in_j] = format!("Pasted ({})", cb.source_label);
        }
    } else {
        let m = &mut ctrl.master.mv_cell_meta[cv_i][in_j];
        m.base_curve = resampled_base;
        m.ops = cb.ops.clone();
        if cv_i < ctrl.mv_provenance.len() && in_j < ctrl.mv_provenance[cv_i].len() {
            ctrl.mv_provenance[cv_i][in_j] = format!("Pasted ({})", cb.source_label);
        }
    }
    ctrl.master.recompute_cell_curve(cv_i, in_j, is_dv);
    true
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
    // Visual RGA Gain Matrix & Conditioning Sandbox state
    pub rga_tolerance: f64,
    pub rga_exclude_integrating: bool,
    pub rga_sandbox_gains: Vec<Vec<f64>>,
    pub rga_sandbox_ctrl_name: String,
    pub rga_selected_pair: Option<(usize, usize, usize, usize)>, // (mv1, mv2, cv1, cv2)
    pub rga_filter_cell: Option<(usize, usize)>,                 // (cv, mv)
    pub rga_show_all_pairs: bool,
    pub rga_show_nonsquare: bool,
    pub rga_status_msg: String,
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
            rga_tolerance: 7.0,
            rga_exclude_integrating: true,
            rga_sandbox_gains: Vec::new(),
            rga_sandbox_ctrl_name: String::new(),
            rga_selected_pair: None,
            rga_filter_cell: None,
            rga_show_all_pairs: false,
            rga_show_nonsquare: false,
            rga_status_msg: String::new(),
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

    // Dedicated full-canvas Visual RGA & Gain-Conditioning Workbench when toggled ON
    if state.show_diagnostics {
        show_rga_workbench(ui, ctrl, state, tokens);
        if state.show_properties {
            show_properties_modal(ui.ctx(), ctrl, state, tokens);
        }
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
                RichText::new("Double-click or right-click any cell -> Curve Workbench")
                    .small()
                    .color(tokens.text_muted),
            );
        });
    });

    ui.add_space(6.0);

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

    // Dynamically size matrix cells to maximize graph real estate across the viewport
    let vp_w = ui.available_width();
    let vp_h = ui.available_height();
    let grid_gap = 4.0_f32;
    let left_overhead = 196.0 + ((n_cv + 2) as f32) * grid_gap;
    let cell_w = if n_cv > 0 {
        ((vp_w - left_overhead) / (n_cv as f32) - 6.0).clamp(164.0, 290.0)
    } else {
        200.0
    };
    let vert_overhead = 104.0 + (rows.len() as f32) * grid_gap;
    let cell_h = if !rows.is_empty() {
        ((vp_h - vert_overhead) / (rows.len() as f32) - 6.0).clamp(108.0, 185.0)
    } else {
        126.0
    };

    egui::ScrollArea::both().show(ui, |ui| {
        // --- 1. Master Step-Response Matrix (Inputs as Rows × Outputs as Columns) ---
        tokens.card_block(ui, |ui| {
            egui::Grid::new(("master_step_matrix_grid", state.hide_dvs, state.scale_by_typical_move))
                .spacing([grid_gap, grid_gap])
                .show(ui, |ui| {
                    // Header row
                    ui.label(RichText::new("Input \\ Output").small().strong().color(tokens.text_muted));
                    ui.label(RichText::new("Typical\nMove").small().strong().color(tokens.warn));
                    for (cv_i, cv) in ctrl.master.cvs.iter().enumerate() {
                        let col_resp = ui.vertical(|ui| {
                            ui.set_width(cell_w + 4.0);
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
                        ui.interact(col_resp.response.rect, ui.scope_id().with(("cv_hdr_ctx", cv_i)), egui::Sense::click())
                            .context_menu(|ui| {
                                if ui.button(format!("Remove CV '{}' from Master", cv.name)).clicked() {
                                    pending_action = Some(CellAction::RemoveCv(cv_i));
                                    ui.close();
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
                        ui.interact(row_resp.response.rect, ui.scope_id().with(("in_hdr_ctx", r.is_dv, r.idx)), egui::Sense::click())
                            .context_menu(|ui| {
                                let role = if r.is_dv { "DV" } else { "MV" };
                                if ui.button(format!("Remove {} '{}' from Master", role, r.name)).clicked() {
                                    pending_action = Some(CellAction::RemoveInput(r.idx, r.is_dv));
                                    ui.close();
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

                            let mut cell_hover_opt: Option<String> = None;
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
                                    .stroke(Stroke::new(1.0_f32, border))
                                    .corner_radius(CornerRadius::same(tokens.radius_sm))
                                    .inner_margin(egui::Margin::same(2))
                                    .show(ui, |ui| {
                                        ui.set_min_size(egui::vec2(cell_w, cell_h));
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
                                                    "No relationship ({} <- {})\nDouble-click or right-click for Curve Workbench / Paste / Lock",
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
                                let cell_hover = if is_int {
                                    format!(
                                        "{} <- {} [RAMP]\nSource: {}\nUnit ramp rate = {:+.5} {}/min{}{}\nDouble-click or right-click for Curve Workbench",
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
                                        "{} <- {}\nSource: {}\nUnit gain K = {:+.4}{}{}\nDouble-click or right-click for Curve Workbench",
                                        ctrl.master.cvs[cv_i].name,
                                        r.name,
                                        prov,
                                        curve.last().copied().unwrap_or(0.0),
                                        ops_summary,
                                        ref_hover_extra
                                    )
                                };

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
                                let ref_overlay_pts: Option<PlotPoints> = ref_curve_opt.map(|(rc, _)| {
                                    rc.iter()
                                        .enumerate()
                                        .map(|(t, &v)| [(((t + 1) as f64) * ts) / 60.0, v * mult])
                                        .collect()
                                });

                                let frame_resp = egui::Frame::new()
                                    .fill(tokens.card_header_bg)
                                    .stroke(Stroke::new(if is_selected { 1.5 } else { 1.0_f32 }, border_col))
                                    .corner_radius(CornerRadius::same(tokens.radius_sm))
                                    .inner_margin(egui::Margin::same(2))
                                    .show(ui, |ui| {
                                        let plot_resp = crate::ui::configure_plot(
                                            Plot::new(("cell_plot", r.is_dv, cv_i, r.idx))
                                                .height(cell_h)
                                                .width(cell_w)
                                                .set_margin_fraction(egui::vec2(0.0, 0.0))
                                                .show_grid(false)
                                                .show_axes([false, false]),
                                            false,
                                        )
                                        .show(ui, |plot_ui| {
                                            let t_span = t_max_min.max(1.0);
                                            let grid_col = tokens.border_subtle.gamma_multiply(0.55);
                                            for frac in [0.25_f64, 0.50, 0.75] {
                                                plot_ui.vline(
                                                    egui_plot::VLine::new("", t_span * frac)
                                                        .color(grid_col)
                                                        .width(0.8_f32),
                                                );
                                            }
                                            for y_frac in [-0.5_f64, 0.5] {
                                                plot_ui.hline(
                                                    HLine::new("", y_lim * y_frac)
                                                        .color(grid_col)
                                                        .width(0.8_f32),
                                                );
                                            }
                                            plot_ui.hline(
                                                HLine::new("", 0.0)
                                                    .color(tokens.border_strong.gamma_multiply(0.65))
                                                    .style(LineStyle::dotted_dense())
                                                    .width(1.0_f32),
                                            );
                                            if let Some(rpts) = ref_overlay_pts {
                                                plot_ui.line(
                                                    Line::new("Reference", rpts)
                                                        .color(tokens.warn.gamma_multiply(0.85))
                                                        .style(LineStyle::dashed_dense())
                                                        .width(1.5_f32),
                                                );
                                            }
                                            plot_ui.line(
                                                Line::new(format!("{}<-{}", ctrl.master.cvs[cv_i].name, r.name), pts)
                                                    .color(line_col)
                                                    .width(2.0_f32),
                                            );
                                            plot_ui.set_plot_bounds(PlotBounds::from_min_max(
                                                [0.0, -y_lim],
                                                [t_span, y_lim],
                                            ));
                                        });

                                        // Paint in-plot Y-axis bounds (left edge) and gain + status badges (top-right)
                                        let pf = *plot_resp.transform.frame();
                                        let painter = ui.painter().with_clip_rect(pf);
                                        let pill_bg = Color32::from_rgba_unmultiplied(
                                            tokens.card_bg.r(),
                                            tokens.card_bg.g(),
                                            tokens.card_bg.b(),
                                            210,
                                        );
                                        let axis_bg = Color32::from_rgba_unmultiplied(
                                            tokens.card_bg.r(),
                                            tokens.card_bg.g(),
                                            tokens.card_bg.b(),
                                            165,
                                        );

                                        let fmt_y_bound = |v: f64| -> String {
                                            let av = v.abs();
                                            let s = if av >= 100.0 {
                                                format!("{:.0}", v)
                                            } else if av >= 10.0 {
                                                format!("{:.1}", v)
                                            } else if av >= 0.1 {
                                                format!("{:.2}", v)
                                            } else {
                                                format!("{:.3}", v)
                                            };
                                            if s.contains('.') {
                                                s.trim_end_matches('0').trim_end_matches('.').to_string()
                                            } else {
                                                s
                                            }
                                        };
                                        let axis_font = egui::FontId::monospace(9.0);
                                        let axis_col = tokens.text_muted;

                                        // +Y bound (top-left)
                                        let top_y_g = painter.layout_no_wrap(fmt_y_bound(y_lim), axis_font.clone(), axis_col);
                                        let top_y_pos = egui::pos2(pf.left() + 4.0, pf.top() + 2.0);
                                        painter.rect_filled(
                                            egui::Rect::from_min_size(top_y_pos - egui::vec2(2.0, 0.5), top_y_g.size() + egui::vec2(4.0, 1.0)),
                                            CornerRadius::same(2),
                                            axis_bg,
                                        );
                                        painter.galley(top_y_pos, top_y_g, axis_col);

                                        // 0 reference (mid-left, tucked neatly above zero line)
                                        let zero_g = painter.layout_no_wrap("0".to_string(), axis_font.clone(), axis_col.gamma_multiply(0.8));
                                        let zero_pos = egui::pos2(pf.left() + 4.0, pf.center().y - zero_g.size().y - 1.0);
                                        painter.galley(zero_pos, zero_g, axis_col.gamma_multiply(0.8));

                                        // -Y bound (bottom-left)
                                        let bot_y_g = painter.layout_no_wrap(fmt_y_bound(-y_lim), axis_font, axis_col);
                                        let bot_y_pos = egui::pos2(pf.left() + 4.0, pf.bottom() - bot_y_g.size().y - 2.0);
                                        painter.rect_filled(
                                            egui::Rect::from_min_size(bot_y_pos - egui::vec2(2.0, 0.5), bot_y_g.size() + egui::vec2(4.0, 1.0)),
                                            CornerRadius::same(2),
                                            axis_bg,
                                        );
                                        painter.galley(bot_y_pos, bot_y_g, axis_col);

                                        // Gain readout (top-right) + optional compact status badges (LOCK / fxN / ref dK)
                                        let mut right_cursor = pf.right() - 5.0;
                                        let gain_galley = painter.layout_no_wrap(val_lbl, crate::theme::bold_font(10.5), line_col);
                                        let gain_pos = egui::pos2(right_cursor - gain_galley.size().x, pf.top() + 3.0);
                                        let gain_bg = egui::Rect::from_min_size(
                                            gain_pos - egui::vec2(3.0, 1.0),
                                            gain_galley.size() + egui::vec2(6.0, 2.0),
                                        );
                                        painter.rect_filled(gain_bg, CornerRadius::same(3), pill_bg);
                                        painter.galley(gain_pos, gain_galley, line_col);
                                        right_cursor = gain_bg.left() - 3.0;

                                        let mut draw_right_badge = |txt: String, col: Color32| {
                                            let g = painter.layout_no_wrap(txt, crate::theme::bold_font(9.5), col);
                                            let pos = egui::pos2(right_cursor - g.size().x, pf.top() + 3.5);
                                            let bg = egui::Rect::from_min_size(
                                                pos - egui::vec2(3.0, 1.0),
                                                g.size() + egui::vec2(6.0, 2.0),
                                            );
                                            painter.rect_filled(bg, CornerRadius::same(3), pill_bg);
                                            painter.galley(pos, g, col);
                                            right_cursor = bg.left() - 3.0;
                                        };
                                        if is_locked {
                                            draw_right_badge("LOCK".to_string(), tokens.warn);
                                        }
                                        if active_ops_count > 0 {
                                            draw_right_badge(format!("fx{}", active_ops_count), tokens.teal);
                                        }
                                        if let Some((_, dk)) = ref_delta_note {
                                            if dk.abs() > 1e-4 {
                                                draw_right_badge(format!("d{:+.2}", dk * mult), tokens.warn);
                                            }
                                        }

                                        // Draw a crisp ramp corner triangle in bottom-right of integrating cells
                                        if is_int {
                                            let tri = vec![
                                                egui::pos2(pf.right() - 12.0, pf.bottom() - 2.0),
                                                egui::pos2(pf.right() - 2.0, pf.bottom() - 2.0),
                                                egui::pos2(pf.right() - 2.0, pf.bottom() - 12.0),
                                            ];
                                            painter.add(egui::Shape::convex_polygon(
                                                tri,
                                                tokens.warn.gamma_multiply(0.85),
                                                Stroke::NONE,
                                            ));
                                        }
                                    });
                                cell_hover_opt = Some(cell_hover);
                                frame_resp
                            };

                            // Attach right-click context menu & hover tooltip to the entire cell rect!
                            let mut cell_interact = ui.interact(
                                cell_frame_resp.response.rect,
                                ui.scope_id().with(("master_cell_ctx", r.is_dv, cv_i, r.idx)),
                                egui::Sense::click(),
                            );
                            if let Some(hover) = cell_hover_opt {
                                cell_interact = cell_interact.on_hover_text(hover);
                            }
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
                                    ui.close();
                                }
                                let lock_lbl = if is_locked { "Unlock Curve" } else { "Lock Curve (Protect from Promote)" };
                                if ui.button(lock_lbl).clicked() {
                                    pending_action = Some(CellAction::ToggleLock(cv_i, r.idx, r.is_dv));
                                    ui.close();
                                }
                                ui.separator();
                                if ui.button("Copy Curve").clicked() {
                                    pending_action = Some(CellAction::Copy(cv_i, r.idx, r.is_dv));
                                    ui.close();
                                }
                                let paste_lbl = if let Some(cb) = &state.clipboard {
                                    format!("Paste Curve ({})", cb.source_label)
                                } else {
                                    "Paste Curve".to_string()
                                };
                                let paste_btn = ui
                                    .add_enabled(has_clipboard && !is_locked, egui::Button::new(paste_lbl))
                                    .on_disabled_hover_text(if is_locked {
                                        "Unlock this curve before pasting"
                                    } else {
                                        "Right-click any Master or Case curve and choose 'Copy Curve' first"
                                    });
                                if paste_btn.clicked() {
                                    pending_action = Some(CellAction::Paste(cv_i, r.idx, r.is_dv));
                                    ui.close();
                                }
                                ui.separator();
                                if ui
                                    .add_enabled(has_base && active_ops_count > 0, egui::Button::new("Reset to Promoted Base"))
                                    .clicked()
                                {
                                    pending_action = Some(CellAction::ResetToBase(cv_i, r.idx, r.is_dv));
                                    ui.close();
                                }
                                if ui.button("Zero / Clear Cell").clicked() {
                                    pending_action = Some(CellAction::ZeroCell(cv_i, r.idx, r.is_dv));
                                    ui.close();
                                }
                            });
                        }
                        ui.end_row();
                    }
                });
        });

        // --- 2. Compact 1-Line RGA Health Bar (opens full Visual RGA & Gain-Conditioning Workbench) ---
        ui.add_space(6.0);
        let live_gains = ctrl.master.current_mv_gain_matrix();
        let sweep = ctrl
            .master
            .sweep_all_2x2_rga(&live_gains, state.rga_tolerance, state.rga_exclude_integrating);
        let full_rga = ctrl.master.analyze_full_rga();
        tokens.subcard_block(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                tokens.section_micro_label(ui, "RGA Health", tokens.warn);
                let v_col = if sweep.violation_count == 0 { tokens.ok } else { tokens.danger };
                tokens.kpi_pill(
                    ui,
                    &format!("2×2 > {:.0}", state.rga_tolerance),
                    &sweep.violation_count.to_string(),
                    v_col,
                );
                let rga_col = if sweep.max_abs_rga <= 3.0 {
                    tokens.ok
                } else if sweep.max_abs_rga <= state.rga_tolerance {
                    tokens.warn
                } else {
                    tokens.danger
                };
                tokens.kpi_pill(ui, "MAX |RGA|", &format!("{:.2}", sweep.max_abs_rga), rga_col);
                if let Some(full) = &full_rga {
                    let cond_col = if full.cond_scaled < 10.0 {
                        tokens.ok
                    } else if full.cond_scaled < 25.0 {
                        tokens.warn
                    } else {
                        tokens.danger
                    };
                    let cond_lbl = if full.cond_scaled.is_finite() {
                        format!("{:.1}", full.cond_scaled)
                    } else {
                        "INF".to_string()
                    };
                    tokens.kpi_pill(ui, "SCALED κ(Gs)", &cond_lbl, cond_col);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if tokens.accent_button(ui, "Open RGA Gain Matrix ->", tokens.warn).clicked() {
                        state.show_diagnostics = true;
                    }
                });
            });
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
                    dt_sec: ctrl.master.sample_time,
                    is_integrating: ctrl.master.cvs[cv_i].is_integrating,
                    ops: meta.ops.clone(),
                });
            }
            CellAction::Paste(cv_i, in_j, is_dv) => {
                if let Some(cb) = state.clipboard.clone() {
                    paste_clipboard_into_master_cell(ctrl, cv_i, in_j, is_dv, &cb);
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
        .id(egui::Id::unique("master_model_properties_modal"))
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
                    HLine::new("", 0.0)
                        .color(Color32::from_rgba_unmultiplied(150, 160, 180, 90))
                        .style(LineStyle::dotted_dense()),
                );
                plot_ui.line(
                    Line::new("Promoted Base", base_pts)
                        .color(tokens.text_muted)
                        .style(LineStyle::dashed_loose())
                        .width(1.6_f32),
                );
                plot_ui.line(
                    Line::new("Modified Curve", eff_pts)
                        .color(tokens.accent_primary)
                        .width(2.5_f32),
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

// =========================================================================
// VISUAL RGA GAIN MATRIX & CONDITIONING WORKBENCH
// =========================================================================
fn show_rga_workbench(
    ui: &mut egui::Ui,
    ctrl: &mut StudioController,
    state: &mut MatrixTabState,
    tokens: &ThemeTokens,
) {
    let n_cv = ctrl.master.cvs.len();
    let n_mv = ctrl.master.mvs.len();
    let master_gains = ctrl.master.current_mv_gain_matrix();

    // Auto-sync sandbox gains when switching controllers or dimensions change
    let dims_match = state.rga_sandbox_gains.len() == n_cv
        && state.rga_sandbox_gains.iter().all(|r| r.len() == n_mv);
    if !dims_match || state.rga_sandbox_ctrl_name != ctrl.master.name {
        state.rga_sandbox_gains = master_gains.clone();
        state.rga_sandbox_ctrl_name = ctrl.master.name.clone();
        state.rga_selected_pair = None;
        state.rga_filter_cell = None;
        state.rga_status_msg.clear();
    }

    // Count tweaked cells vs Master Model
    let mut tweaked_count = 0usize;
    for ci in 0..n_cv {
        for mj in 0..n_mv {
            let orig = master_gains[ci][mj];
            let sb = state.rga_sandbox_gains[ci][mj];
            if (sb - orig).abs() > 1e-6 * orig.abs().max(1.0) {
                tweaked_count += 1;
            }
        }
    }

    let sweep = ctrl.master.sweep_all_2x2_rga(
        &state.rga_sandbox_gains,
        state.rga_tolerance,
        state.rga_exclude_integrating,
    );
    let full_rga = ctrl.master.analyze_full_rga();

    // Auto-pick worst pair if current selection is invalid or unset
    if let Some((m1, m2, c1, c2)) = state.rga_selected_pair {
        if m1 >= n_mv || m2 >= n_mv || c1 >= n_cv || c2 >= n_cv {
            state.rga_selected_pair = None;
        }
    }
    if state.rga_selected_pair.is_none() {
        if let Some(first) = sweep.pairs.first() {
            state.rga_selected_pair = Some((first.mv1, first.mv2, first.cv1, first.cv2));
        }
    }

    // --- 1. Top Control & KPI Bar ---
    tokens.subcard_block(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            if ui.button("<- Step Matrix").clicked() {
                state.show_diagnostics = false;
            }
            ui.separator();
            tokens.section_micro_label(ui, "RGA Gain Matrix & Conditioning", tokens.warn);

            ui.label(RichText::new("RGA Tolerance:").small().strong().color(tokens.text_secondary));
            num_f64(ui, &mut state.rga_tolerance)
                .width(52.0)
                .range(1.0..=1000.0)
                .decimals(1)
                .show()
                .on_hover_text("Highlight every 2×2 sub-matrix with |RGA| > Tolerance");

            ui.checkbox(&mut state.rga_exclude_integrating, "Exclude Ramp CVs")
                .on_hover_text("Exclude integrating level CVs from steady-state 2×2 quality RGA sweep");

            ui.separator();
            let v_col = if sweep.violation_count == 0 { tokens.ok } else { tokens.danger };
            tokens.kpi_pill(
                ui,
                &format!("VIOLATIONS (>{:.0})", state.rga_tolerance),
                &sweep.violation_count.to_string(),
                v_col,
            );
            let max_col = if sweep.max_abs_rga <= 3.0 {
                tokens.ok
            } else if sweep.max_abs_rga <= state.rga_tolerance {
                tokens.warn
            } else {
                tokens.danger
            };
            tokens.kpi_pill(ui, "MAX |RGA|", &format!("{:.2}", sweep.max_abs_rga), max_col);
            if let Some(full) = &full_rga {
                let cond_lbl = if full.cond_scaled.is_finite() {
                    format!("{:.1}", full.cond_scaled)
                } else {
                    "INF".to_string()
                };
                let cond_col = if full.cond_scaled < 10.0 {
                    tokens.ok
                } else if full.cond_scaled < 25.0 {
                    tokens.warn
                } else {
                    tokens.danger
                };
                tokens.kpi_pill(ui, "SCALED κ(Gs)", &cond_lbl, cond_col);
            }

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                card_help_button(ui, HelpTopic::MasterRga, tokens, tokens.warn);
                ui.add_space(4.0);
                if ui
                    .add_enabled(tweaked_count > 0, egui::Button::new("Reset Tweaks"))
                    .on_hover_text("Discard sandbox gain adjustments and reload live Master Model gains")
                    .clicked()
                {
                    state.rga_sandbox_gains = master_gains.clone();
                    state.rga_status_msg.clear();
                }
                let apply_lbl = if tweaked_count > 0 {
                    format!("Apply Tweaks to Master ({})", tweaked_count)
                } else {
                    "Apply Tweaks to Master".to_string()
                };
                let apply_resp = ui.add_enabled_ui(tweaked_count > 0, |ui| {
                    tokens.accent_button(ui, &apply_lbl, tokens.ok)
                });
                if apply_resp
                    .inner
                    .on_hover_text(
                        "Apply sandbox gain tweaks to Master Model as non-destructive Curve Workbench GainScale ops",
                    )
                    .clicked()
                {
                    let (upd, locked) = ctrl.master.apply_rga_gain_tweaks(&state.rga_sandbox_gains);
                    state.rga_sandbox_gains = ctrl.master.current_mv_gain_matrix();
                    state.rga_status_msg = if locked > 0 {
                        format!(
                            "Applied {} non-destructive GainScale op(s) to Master ({} locked cell(s) skipped).",
                            upd, locked
                        )
                    } else {
                        format!("Applied {} non-destructive GainScale op(s) to Master Model.", upd)
                    };
                }
            });
        });

        if !state.rga_status_msg.is_empty() {
            ui.add_space(4.0);
            ui.label(RichText::new(&state.rga_status_msg).small().strong().color(tokens.ok));
        }
    });

    ui.add_space(8.0);

    egui::ScrollArea::vertical().id_salt("rga_wb_vscroll").show(ui, |ui| {
        // --- 2. Visual Gain Matrix & Problem Heat-Map (MVs × CVs) ---
        tokens.card_block(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                tokens.section_micro_label(
                    ui,
                    "Visual Gain Matrix & 2×2 Problem Heat-Map (Edit any Gain to Test Conditioning Live)",
                    tokens.accent_master,
                );
                ui.label(
                    RichText::new("Amber = 1–2 violations · Red = 3+ violations · Click 'N prob' badge to filter pairs below")
                        .small()
                        .color(tokens.text_muted),
                );
            });
            ui.add_space(6.0);

            let vp_w = ui.available_width();
            let cell_w = if n_cv > 0 {
                ((vp_w - 155.0) / (n_cv as f32) - 8.0).clamp(108.0, 172.0)
            } else {
                120.0
            };

            egui::ScrollArea::horizontal().id_salt("rga_gain_hscroll").show(ui, |ui| {
                egui::Grid::new("rga_visual_gain_matrix")
                    .spacing([5.0, 5.0])
                    .show(ui, |ui| {
                        ui.label(RichText::new("MV \\ CV").small().strong().color(tokens.text_muted));
                        for (ci, cv) in ctrl.master.cvs.iter().enumerate() {
                            ui.vertical(|ui| {
                                ui.set_width(cell_w);
                                ui.horizontal(|ui| {
                                    let excluded = state.rga_exclude_integrating && cv.is_integrating;
                                    let col = if excluded { tokens.text_muted } else { tokens.text_primary };
                                    ui.label(RichText::new(&cv.name).small().strong().color(col));
                                    if cv.is_integrating {
                                        ui.label(RichText::new("RAMP").size(9.0).strong().color(tokens.warn));
                                    }
                                });
                                let col_probs: usize = sweep
                                    .problem_counts
                                    .get(ci)
                                    .map(|row| row.iter().sum())
                                    .unwrap_or(0);
                                let sub = if state.rga_exclude_integrating && cv.is_integrating {
                                    "Excluded".to_string()
                                } else if col_probs > 0 {
                                    format!("{} hit(s)", col_probs)
                                } else {
                                    "Clean".to_string()
                                };
                                let sub_col = if col_probs > 0 { tokens.danger } else { tokens.text_muted };
                                ui.label(RichText::new(sub).size(9.5).color(sub_col));
                            });
                        }
                        ui.end_row();

                        for (mj, mv) in ctrl.master.mvs.iter().enumerate() {
                            ui.vertical(|ui| {
                                ui.set_min_width(120.0);
                                ui.label(RichText::new(&mv.name).strong().color(tokens.info));
                                let row_probs: usize = (0..n_cv)
                                    .map(|ci| sweep.problem_counts[ci][mj])
                                    .sum();
                                let sub = if row_probs > 0 {
                                    format!("{} · {} hit(s)", mv.units, row_probs)
                                } else {
                                    mv.units.clone()
                                };
                                let sub_col = if row_probs > 0 { tokens.warn } else { tokens.text_muted };
                                ui.label(RichText::new(sub).size(9.5).color(sub_col));
                            });

                            for ci in 0..n_cv {
                                let excluded = state.rga_exclude_integrating && ctrl.master.cvs[ci].is_integrating;
                                let orig_k = master_gains[ci][mj];
                                let sb_k = state.rga_sandbox_gains[ci][mj];
                                let prob = sweep.problem_counts[ci][mj];
                                let is_locked = ctrl.master.mv_cell_meta[ci][mj].locked;
                                let is_empty = orig_k.abs() < 1e-9 && sb_k.abs() < 1e-9;

                                let in_selected_pair = state.rga_selected_pair.is_some_and(|(m1, m2, c1, c2)| {
                                    (mj == m1 || mj == m2) && (ci == c1 || ci == c2)
                                });
                                let is_filtered_cell = state.rga_filter_cell == Some((ci, mj));

                                let fill = if excluded || is_empty {
                                    tokens.input_bg.gamma_multiply(0.45)
                                } else if prob >= 3 {
                                    Color32::from_rgba_unmultiplied(239, 68, 68, 48)
                                } else if prob >= 1 {
                                    Color32::from_rgba_unmultiplied(245, 158, 11, 36)
                                } else {
                                    tokens.card_header_bg
                                };

                                let (stroke_w, border_col) = if is_filtered_cell {
                                    (2.0, tokens.teal)
                                } else if in_selected_pair {
                                    (2.0, tokens.info)
                                } else if prob >= 3 {
                                    (1.2, tokens.danger.gamma_multiply(0.8))
                                } else if prob >= 1 {
                                    (1.0, tokens.warn.gamma_multiply(0.75))
                                } else {
                                    (1.0_f32, tokens.border_subtle)
                                };

                                egui::Frame::new()
                                    .fill(fill)
                                    .stroke(Stroke::new(stroke_w, border_col))
                                    .corner_radius(CornerRadius::same(tokens.radius_sm))
                                    .inner_margin(egui::Margin::symmetric(5, 4))
                                    .show(ui, |ui| {
                                        ui.set_width(cell_w - 10.0);
                                        if is_empty {
                                            ui.vertical_centered(|ui| {
                                                ui.add_space(10.0);
                                                ui.label(RichText::new("—").small().color(tokens.text_muted));
                                                ui.add_space(10.0);
                                            });
                                        } else {
                                            ui.vertical(|ui| {
                                                // Editable gain box
                                                let k_val = &mut state.rga_sandbox_gains[ci][mj];
                                                num_f64(ui, k_val)
                                                    .width(cell_w - 18.0)
                                                    .decimals(4)
                                                    .enabled(!excluded && !is_locked)
                                                    .show()
                                                    .on_hover_text(format!(
                                                        "{} <- {}\nMaster Gain K = {:+.5}\nSandbox Gain K = {:+.5}{}",
                                                        ctrl.master.cvs[ci].name,
                                                        mv.name,
                                                        orig_k,
                                                        sb_k,
                                                        if is_locked { "\n(Locked in Master Model)" } else { "" }
                                                    ));

                                                ui.add_space(2.0);
                                                ui.horizontal(|ui| {
                                                    if prob > 0 {
                                                        let p_col = if prob >= 3 { tokens.danger } else { tokens.warn };
                                                        let lbl = format!("{} prob", prob);
                                                        if ui
                                                            .add(
                                                                egui::Button::new(
                                                                    RichText::new(lbl).size(9.5).strong().color(p_col),
                                                                )
                                                                .frame(false),
                                                            )
                                                            .on_hover_text("Click to filter 2×2 violations involving this cell")
                                                            .clicked()
                                                        {
                                                            state.rga_filter_cell = if is_filtered_cell {
                                                                None
                                                            } else {
                                                                Some((ci, mj))
                                                            };
                                                        }
                                                    } else if !excluded {
                                                        ui.label(RichText::new("ok").size(9.0).color(tokens.ok.gamma_multiply(0.75)));
                                                    }

                                                    // Show %Delta Gain whenever tweaked vs Master
                                                    if orig_k.abs() > 1e-12 {
                                                        let pct = ((sb_k - orig_k) / orig_k) * 100.0;
                                                        if pct.abs() > 0.05 {
                                                            let pct_col = if pct.abs() > 15.0 {
                                                                tokens.warn
                                                            } else {
                                                                tokens.teal
                                                            };
                                                            ui.label(
                                                                RichText::new(format!("{:+.1}%", pct))
                                                                    .size(9.5)
                                                                    .strong()
                                                                    .color(pct_col),
                                                            )
                                                            .on_hover_text(format!(
                                                                "Change vs Master Gain ({:+.4} -> {:+.4})",
                                                                orig_k, sb_k
                                                            ));
                                                        }
                                                    }

                                                    if is_locked {
                                                        ui.label(RichText::new("LOCK").size(8.5).strong().color(tokens.warn));
                                                    }
                                                });
                                            });
                                        }
                                    });
                            }
                            ui.end_row();
                        }
                    });
            });
        });

        ui.add_space(10.0);

        // --- 3. Bottom Two-Column Split: 2×2 Violations List | Selected 2×2 Inspector & Move Check ---
        ui.columns(2, |cols| {
            // LEFT: 2×2 Violations Table
            tokens.card_block(&mut cols[0], |ui| {
                ui.horizontal_wrapped(|ui| {
                    let title = if state.rga_show_all_pairs {
                        format!("All Connected 2×2 Pairs ({})", sweep.pairs.len())
                    } else {
                        format!("2×2 RGA Violations > {:.1} ({})", state.rga_tolerance, sweep.violation_count)
                    };
                    tokens.section_micro_label(ui, &title, tokens.warn);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.checkbox(&mut state.rga_show_all_pairs, "Show All Pairs");
                    });
                });

                if let Some((fc, fm)) = state.rga_filter_cell {
                    if fc < n_cv && fm < n_mv {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!(
                                    "Filtered to cell: {} × {}",
                                    ctrl.master.mvs[fm].name, ctrl.master.cvs[fc].name
                                ))
                                .small()
                                .strong()
                                .color(tokens.teal),
                            );
                            if ui.small_button("Clear Filter").clicked() {
                                state.rga_filter_cell = None;
                            }
                        });
                    }
                }
                ui.add_space(4.0);

                let visible_pairs: Vec<&RgaPair2x2> = sweep
                    .pairs
                    .iter()
                    .filter(|p| {
                        if !state.rga_show_all_pairs && p.max_abs_rga <= state.rga_tolerance {
                            return false;
                        }
                        if let Some((fc, fm)) = state.rga_filter_cell {
                            (p.cv1 == fc || p.cv2 == fc) && (p.mv1 == fm || p.mv2 == fm)
                        } else {
                            true
                        }
                    })
                    .collect();

                if visible_pairs.is_empty() {
                    ui.add_space(16.0);
                    ui.vertical_centered(|ui| {
                        let msg = if sweep.violation_count == 0 {
                            format!("Zero 2×2 RGA violations above {:.1} — matrix is cleanly conditioned!", state.rga_tolerance)
                        } else {
                            "No violations match the active cell filter.".to_string()
                        };
                        ui.label(RichText::new(msg).strong().color(tokens.ok));
                    });
                    ui.add_space(16.0);
                } else {
                    TableBuilder::new(ui)
                        .id_salt("rga_2x2_violations_tbl")
                        .striped(true)
                        .resizable(true)
                        .max_scroll_height(260.0)
                        .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                        .column(Column::initial(96.0))
                        .column(Column::initial(96.0))
                        .column(Column::initial(96.0))
                        .column(Column::initial(96.0))
                        .column(Column::initial(64.0))
                        .column(Column::initial(60.0))
                        .column(Column::remainder().at_least(52.0))
                        .header(20.0, |mut h| {
                            for t in ["MV 1", "MV 2", "CV 1", "CV 2", "RGA λ11", "|RGA|", "κ"] {
                                h.col(|ui| {
                                    ui.label(RichText::new(t).small().strong().color(tokens.text_muted));
                                });
                            }
                        })
                        .body(|mut body| {
                            for p in &visible_pairs {
                                let is_sel = state.rga_selected_pair == Some((p.mv1, p.mv2, p.cv1, p.cv2));
                                body.row(22.0, |mut row| {
                                    row.set_selected(is_sel);
                                    let mut clicked = false;
                                    let mv1_n = &ctrl.master.mvs[p.mv1].name;
                                    let mv2_n = &ctrl.master.mvs[p.mv2].name;
                                    let cv1_n = &ctrl.master.cvs[p.cv1].name;
                                    let cv2_n = &ctrl.master.cvs[p.cv2].name;
                                    let rga_col = if p.max_abs_rga > state.rga_tolerance {
                                        tokens.danger
                                    } else if p.max_abs_rga > 3.0 {
                                        tokens.warn
                                    } else {
                                        tokens.ok
                                    };

                                    row.col(|ui| {
                                        if ui.selectable_label(is_sel, RichText::new(mv1_n).small().color(tokens.info)).clicked() {
                                            clicked = true;
                                        }
                                    });
                                    row.col(|ui| {
                                        if ui.selectable_label(is_sel, RichText::new(mv2_n).small().color(tokens.info)).clicked() {
                                            clicked = true;
                                        }
                                    });
                                    row.col(|ui| {
                                        if ui.selectable_label(is_sel, RichText::new(cv1_n).small()).clicked() {
                                            clicked = true;
                                        }
                                    });
                                    row.col(|ui| {
                                        if ui.selectable_label(is_sel, RichText::new(cv2_n).small()).clicked() {
                                            clicked = true;
                                        }
                                    });
                                    row.col(|ui| {
                                        ui.label(RichText::new(format!("{:+.2}", p.rga11)).small().monospace().color(rga_col));
                                    });
                                    row.col(|ui| {
                                        ui.label(RichText::new(format!("{:.2}", p.max_abs_rga)).small().monospace().strong().color(rga_col));
                                    });
                                    row.col(|ui| {
                                        ui.label(RichText::new(format!("{:.1}", p.cond_scaled)).small().monospace().color(tokens.text_secondary));
                                    });
                                    if clicked {
                                        state.rga_selected_pair = Some((p.mv1, p.mv2, p.cv1, p.cv2));
                                    }
                                });
                            }
                        });
                }
            });

            // RIGHT: Selected 2×2 Block Inspector & Physical Move Sanity Check
            tokens.card_block(&mut cols[1], |ui| {
                let sel_pair = state.rga_selected_pair.and_then(|(m1, m2, c1, c2)| {
                    sweep
                        .pairs
                        .iter()
                        .find(|p| p.mv1 == m1 && p.mv2 == m2 && p.cv1 == c1 && p.cv2 == c2)
                });
                draw_2x2_inspector(ui, &ctrl.master, sel_pair, state.rga_tolerance, tokens);
            });
        });

        ui.add_space(10.0);

        // --- 4. Collapsible Advanced: Full Non-Square SVD & Custom Sub-Matrix RGA ---
        tokens.card_block(ui, |ui| {
            let arrow = if state.rga_show_nonsquare { "v" } else { ">" };
            if ui
                .button(
                    RichText::new(format!(
                        "{} Advanced: Full Non-Square SVD & Custom Sub-Matrix RGA (3×3, 4×4, Full Matrix)",
                        arrow
                    ))
                    .strong()
                    .color(tokens.text_secondary),
                )
                .clicked()
            {
                state.rga_show_nonsquare = !state.rga_show_nonsquare;
            }

            if state.rga_show_nonsquare {
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Selection:").small().strong().color(tokens.text_secondary));
                    if ui.small_button("All").clicked() {
                        state.rga_sel_cvs.fill(true);
                        state.rga_sel_mvs.fill(true);
                    }
                    if ui.small_button("Active Ranked CVs").clicked() {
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
                    let sv_str: Vec<String> = sub.singular_values.iter().map(|s| format!("{:.3}", s)).collect();
                    ui.label(
                        RichText::new(format!(
                            "{}×{} {}  |  Max |RGA|={:.2}  |  Scaled κ={:.2}  (Raw κ={:.1})  |  RGA#={:.2}  |  σ = [{}]",
                            sub.cv_indices.len(),
                            sub.mv_indices.len(),
                            if sub.is_square { "Square RGA" } else { "Non-Square Pseudoinverse RGA" },
                            sub.max_abs_rga,
                            sub.cond_scaled.min(9999.0),
                            sub.cond_raw.min(9999.0),
                            sub.rga_number,
                            sv_str.join(", ")
                        ))
                        .small()
                        .monospace()
                        .color(tokens.text_muted),
                    );
                    ui.add_space(4.0);
                    egui::Grid::new("rga_nonsquare_grid")
                        .striped(true)
                        .spacing([12.0, 4.0])
                        .show(ui, |ui| {
                            ui.label("");
                            for &mj in &sub.mv_indices {
                                ui.label(RichText::new(&ctrl.master.mvs[mj].name).small().strong().color(tokens.info));
                            }
                            ui.label(RichText::new("Row Sum").small().strong().color(tokens.text_muted));
                            ui.end_row();
                            for (ri, &ci) in sub.cv_indices.iter().enumerate() {
                                ui.label(RichText::new(&ctrl.master.cvs[ci].name).small().strong());
                                let mut rsum = 0.0;
                                for cj in 0..sub.mv_indices.len() {
                                    let v = sub.rga[(ri, cj)];
                                    rsum += v;
                                    let col = if v < -0.05 || v.abs() > state.rga_tolerance {
                                        tokens.danger
                                    } else if (v - 1.0).abs() < 0.3 {
                                        tokens.ok
                                    } else {
                                        tokens.text_secondary
                                    };
                                    ui.label(RichText::new(format!("{:+.3}", v)).small().monospace().color(col))
                                        .on_hover_text(format!(
                                            "Raw G = {:+.4} | Scaled Gs = {:+.4} | RGA λ = {:+.4}",
                                            sub.g_raw[(ri, cj)],
                                            sub.g_scaled[(ri, cj)],
                                            v
                                        ));
                                }
                                ui.label(RichText::new(format!("{:.3}", rsum)).small().monospace().color(tokens.text_muted));
                                ui.end_row();
                            }
                        });
                }
            }
        });
    });
}

fn draw_2x2_inspector(
    ui: &mut egui::Ui,
    model: &StudioModel,
    pair_opt: Option<&RgaPair2x2>,
    tolerance: f64,
    tokens: &ThemeTokens,
) {
    tokens.section_micro_label(ui, "Selected 2×2 Block — RGA & Physical Move Sanity Check", tokens.info);
    ui.add_space(4.0);

    let Some(p) = pair_opt else {
        ui.label(
            RichText::new("Click any 2×2 row on the left to inspect its gain ratios, RGA matrix, and physical move test.")
                .small()
                .color(tokens.text_muted),
        );
        return;
    };

    let mv1 = &model.mvs[p.mv1];
    let mv2 = &model.mvs[p.mv2];
    let cv1 = &model.cvs[p.cv1];
    let cv2 = &model.cvs[p.cv2];
    let rga12 = 1.0 - p.rga11;

    let rga_col = if p.max_abs_rga > tolerance {
        tokens.danger
    } else if p.max_abs_rga > 3.0 {
        tokens.warn
    } else {
        tokens.ok
    };

    ui.horizontal_wrapped(|ui| {
        tokens.kpi_pill(ui, "RGA λ11", &format!("{:+.2}", p.rga11), rga_col);
        tokens.kpi_pill(ui, "1 − λ11", &format!("{:+.2}", rga12), rga_col);
        tokens.kpi_pill(ui, "SCALED κ", &format!("{:.1}", p.cond_scaled), tokens.info);
        tokens.kpi_pill(ui, "det(G)", &format!("{:+.4}", p.det), tokens.text_secondary);
    });

    ui.add_space(6.0);

    // Side-by-side 2×2 Gains & 2×2 RGA tables
    ui.columns(2, |cols| {
        cols[0].label(RichText::new("2×2 STEADY-STATE GAINS").size(10.0).strong().color(tokens.text_muted));
        egui::Grid::new("insp_2x2_gains")
            .striped(true)
            .spacing([10.0, 4.0])
            .show(&mut cols[0], |ui| {
                ui.label("");
                ui.label(RichText::new(&cv1.name).small().strong());
                ui.label(RichText::new(&cv2.name).small().strong());
                ui.end_row();
                ui.label(RichText::new(&mv1.name).small().strong().color(tokens.info));
                ui.label(RichText::new(format!("{:+.4}", p.k11)).small().monospace());
                ui.label(RichText::new(format!("{:+.4}", p.k21)).small().monospace());
                ui.end_row();
                ui.label(RichText::new(&mv2.name).small().strong().color(tokens.info));
                ui.label(RichText::new(format!("{:+.4}", p.k12)).small().monospace());
                ui.label(RichText::new(format!("{:+.4}", p.k22)).small().monospace());
                ui.end_row();
            });

        cols[1].label(RichText::new("2×2 RGA MATRIX (Λ)").size(10.0).strong().color(tokens.text_muted));
        egui::Grid::new("insp_2x2_rga")
            .striped(true)
            .spacing([10.0, 4.0])
            .show(&mut cols[1], |ui| {
                ui.label("");
                ui.label(RichText::new(&cv1.name).small().strong());
                ui.label(RichText::new(&cv2.name).small().strong());
                ui.end_row();
                ui.label(RichText::new(&mv1.name).small().strong().color(tokens.info));
                ui.label(RichText::new(format!("{:+.2}", p.rga11)).small().monospace().strong().color(rga_col));
                ui.label(RichText::new(format!("{:+.2}", rga12)).small().monospace().strong().color(rga_col));
                ui.end_row();
                ui.label(RichText::new(&mv2.name).small().strong().color(tokens.info));
                ui.label(RichText::new(format!("{:+.2}", rga12)).small().monospace().strong().color(rga_col));
                ui.label(RichText::new(format!("{:+.2}", p.rga11)).small().monospace().strong().color(rga_col));
                ui.end_row();
            });
    });

    ui.add_space(6.0);

    // Gain-ratio diagnostic (plain-English explanation of WHY RGA is high!)
    if p.k12.abs() > 1e-9 && p.k22.abs() > 1e-9 {
        let r1 = p.k11 / p.k12;
        let r2 = p.k21 / p.k22;
        ui.label(
            RichText::new(format!(
                "Gain Ratios (MV1/MV2):  {} = {:+.3}   vs.   {} = {:+.3}",
                cv1.name, r1, cv2.name, r2
            ))
            .small()
            .monospace()
            .color(tokens.text_secondary),
        );
    }

    ui.add_space(6.0);

    // Physical Move Sanity Check: exact 2×2 inverse Δu = G^-1 · [+10% span of CV1, 0]
    let span1 = (cv1.high - cv1.low).abs();
    let dy1 = if span1 > 1e-6 {
        0.10 * span1
    } else {
        let hh_span = (cv1.high_high - cv1.low_low).abs();
        if hh_span > 1e-6 { 0.10 * hh_span } else { 1.0 }
    };

    tokens.subcard_frame().show(ui, |ui| {
        ui.label(
            RichText::new(format!(
                "PHYSICAL MOVE TEST: Move {} by {:+.3} {} while holding {} fixed (Δ=0)",
                cv1.name, dy1, cv1.units, cv2.name
            ))
            .size(10.0)
            .strong()
            .color(tokens.teal),
        );
        ui.add_space(3.0);
        if p.det.abs() < 1e-12 {
            ui.label(
                RichText::new("SINGULAR (det ≈ 0) — impossible to move CV1 independently of CV2!")
                    .small()
                    .strong()
                    .color(tokens.danger),
            );
        } else {
            // [k11 k12; k21 k22] * [du1; du2] = [dy1; 0]  =>  du1 = k22*dy1/det, du2 = -k21*dy1/det
            let du1 = (p.k22 * dy1) / p.det;
            let du2 = (-p.k21 * dy1) / p.det;
            let t1 = mv1.typical_move.abs().max(1e-6);
            let t2 = mv2.typical_move.abs().max(1e-6);
            let mult1 = du1.abs() / t1;
            let mult2 = du2.abs() / t2;
            let max_mult = mult1.max(mult2);

            let mv_col = if max_mult > 5.0 || p.max_abs_rga > tolerance {
                tokens.danger
            } else if max_mult > 2.5 {
                tokens.warn
            } else {
                tokens.ok
            };

            ui.label(
                RichText::new(format!(
                    "  Δ{} = {:+.3} {}  ({:.1}× TypMove)    |    Δ{} = {:+.3} {}  ({:.1}× TypMove)",
                    mv1.name, du1, mv1.units, mult1, mv2.name, du2, mv2.units, mult2
                ))
                .small()
                .monospace()
                .strong()
                .color(mv_col),
            );
            let note = if p.rga11 < -0.1 {
                "Negative RGA (λ11 < 0): sign inversion — check gain ratios & physical direction!"
            } else if p.max_abs_rga > tolerance {
                "Large opposing MV moves required — high sensitivity to small gain errors."
            } else {
                "Sensible MV move sizes — decoupling looks physically healthy."
            };
            ui.label(RichText::new(note).small().color(mv_col));
        }
    });
}
