// src/ui/sim_tab.rs
//
// Interactive Step-by-Step Dynamic DMC Simulator (runs the real `authrity_apc_engine::DmcController`
// on a non-blocking background thread so the entire UI + Pop-Out Trend Wall stay silky 60 FPS!):
//   • Instant tab switch (< 0.05 ms): never solves until you press Solve / Step 1 / Step +N / Play.
//   • Shared Starting Operating Point (`ctrl.ss_op`): edit starting Measurements, Limits, R, MaxUp/MaxDn,
//     Windup, Dyn ECE, Robustness, Control Horizon (M), then press Solve to inspect Open-Loop, Closed-Loop & MV Plan.
//   • Selectable Trend Wall (Split MVs | CVs, MVs Only, CVs Only) with native Multi-Monitor Pop-Out!

use crate::icons::Icon;
use crate::project::StudioController;
use crate::simulator::{SimHorizonSnapshot, SimSession};
use crate::theme::ThemeTokens;
use crate::ui::help::{card_help_button, HelpTopic};
use crate::ui::{num_ece, num_f64, num_usize};
use authrity_apc_engine::config::MvWindupStatus;
use authrity_apc_engine::steady_state::is_limit_active;
use clarabel::solver::SolverStatus;
use eframe::egui::{self, Color32, RichText};
use egui_extras::{Column, TableBuilder};
use egui_plot::{HLine, Line, LineStyle, Plot, PlotPoints, VLine};
use std::sync::mpsc;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrendWallLayout {
    Split,
    MvsOnly,
    CvsOnly,
}

impl TrendWallLayout {
    pub const ALL: &'static [TrendWallLayout] = &[
        TrendWallLayout::Split,
        TrendWallLayout::MvsOnly,
        TrendWallLayout::CvsOnly,
    ];

    pub fn label(self) -> &'static str {
        match self {
            TrendWallLayout::Split => "Split (MVs | CVs)",
            TrendWallLayout::MvsOnly => "MVs Only",
            TrendWallLayout::CvsOnly => "CVs Only",
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum SimJobKind {
    SolvePreview,
    InitAndSolve,
    StepOne,
    StepN(usize),
}

/// Lightweight display snapshot mirrored from `SimSession` so Monitor 1 & Monitor 2 render
/// smoothly at 60 FPS with zero flicker while a background thread owns `SimSession` during a solve.
#[derive(Debug, Clone, Default)]
pub struct SimDisplayCache {
    pub scan_index: usize,
    pub solver_failures: usize,
    pub current_mvs: Vec<f64>,
    pub current_dvs: Vec<f64>,
    pub current_pvs: Vec<f64>,
    pub hist_time_min: Vec<f64>,
    pub hist_mv: Vec<Vec<f64>>,
    pub hist_dv: Vec<Vec<f64>>,
    pub hist_cv: Vec<Vec<f64>>,
    pub horizon: Option<SimHorizonSnapshot>,
    pub last_interlocks: authrity_apc_engine::interlocks::InterlockOutcome,
    pub last_calc_statuses: Vec<authrity_apc_engine::calcs::CalcRuleStatus>,
}

impl SimDisplayCache {
    fn sync_from(&mut self, s: &SimSession) {
        self.scan_index = s.scan_index;
        self.solver_failures = s.solver_failures;
        self.current_mvs = s.current_mvs.clone();
        self.current_dvs = s.current_dvs.clone();
        self.current_pvs = s.current_pvs.clone();
        self.hist_time_min = s.hist_time_min.clone();
        self.hist_mv = s.hist_mv.clone();
        self.hist_dv = s.hist_dv.clone();
        self.hist_cv = s.hist_cv.clone();
        self.horizon = s.horizon.clone();
        self.last_interlocks = s.last_interlocks.clone();
        self.last_calc_statuses = s.last_calc_statuses.clone();
    }
}

pub struct SimTabState {
    pub session: Option<SimSession>,
    pub display: SimDisplayCache,
    active_job: Option<mpsc::Receiver<SimSession>>,

    // Cached mismatch knobs (synced into session before spawning a job)
    pub gain_mismatch_factor: f64,
    pub extra_dead_steps: usize,
    pub noise_std: f64,

    pub auto_preview: bool,
    pub needs_solve: bool,
    pub step_n_count: usize,
    pub is_playing: bool,
    pub play_interval_ms: u64,
    pub last_play_finish: Option<Instant>,
    pub show_mismatch_drawer: bool,
    pub unlock_zoom: bool,
    pub popout_open: bool,
    pub trend_layout: TrendWallLayout,
    pub pinned_mvs: Vec<bool>,
    pub pinned_dvs: Vec<bool>,
    pub pinned_cvs: Vec<bool>,
    pub mv_windup: Vec<MvWindupStatus>,
    pub permissive_vals: Vec<f64>,
    pub user_entry_vals: Vec<f64>,
    pub pending_reset_interlocks: bool,

    // Deferred action flags (triggered from ribbon or pop-out window)
    pub pending_solve: bool,
    pub pending_init: bool,
    pub pending_step_one: bool,
    pub pending_step_n: bool,
}

impl Default for SimTabState {
    fn default() -> Self {
        Self {
            session: Some(SimSession::default()),
            display: SimDisplayCache::default(),
            active_job: None,
            gain_mismatch_factor: 1.0,
            extra_dead_steps: 0,
            noise_std: 0.0,
            auto_preview: false, // Explicit Solve by default — zero sluggishness on open or typing!
            needs_solve: true,
            step_n_count: 10,
            is_playing: false,
            play_interval_ms: 450,
            last_play_finish: None,
            show_mismatch_drawer: false,
            unlock_zoom: false,
            popout_open: false,
            trend_layout: TrendWallLayout::Split,
            pinned_mvs: Vec::new(),
            pinned_dvs: Vec::new(),
            pinned_cvs: Vec::new(),
            mv_windup: Vec::new(),
            permissive_vals: Vec::new(),
            user_entry_vals: Vec::new(),
            pending_reset_interlocks: false,
            pending_solve: false,
            pending_init: false,
            pending_step_one: false,
            pending_step_n: false,
        }
    }
}

impl SimTabState {
    pub fn is_busy(&self) -> bool {
        self.active_job.is_some()
    }

    pub fn reset_for_controller_switch(&mut self) {
        self.active_job = None;
        self.session = Some(SimSession::default());
        self.display = SimDisplayCache::default();
        self.is_playing = false;
        self.needs_solve = true;
        self.last_play_finish = None;
        self.pinned_mvs.clear();
        self.pinned_dvs.clear();
        self.pinned_cvs.clear();
        self.mv_windup.clear();
        self.permissive_vals.clear();
        self.user_entry_vals.clear();
        self.pending_reset_interlocks = false;
    }

    pub fn ensure_pins_synced(&mut self, ctrl: &StudioController) {
        let n_mv = ctrl.master.mvs.len();
        let n_dv = ctrl.master.dvs.len();
        let n_cv = ctrl.master.cvs.len();

        if self.pinned_mvs.len() != n_mv {
            self.pinned_mvs = vec![true; n_mv];
        }
        if self.mv_windup.len() != n_mv {
            self.mv_windup = vec![MvWindupStatus::Free; n_mv];
        }
        if self.permissive_vals.len() != ctrl.master.permissive_tags.len() {
            self.permissive_vals = ctrl
                .master
                .permissive_tags
                .iter()
                .map(|p| p.initial_value)
                .collect();
        }
        if self.user_entry_vals.len() != ctrl.master.user_entries.len() {
            self.user_entry_vals = ctrl
                .master
                .user_entries
                .iter()
                .map(|ue| ue.clamp_value(ue.default_value))
                .collect();
        }
        if self.pinned_dvs.len() != n_dv {
            self.pinned_dvs = vec![false; n_dv];
        }
        if self.pinned_cvs.len() != n_cv {
            self.pinned_cvs = ctrl
                .master
                .cvs
                .iter()
                .map(|c| {
                    is_limit_active(c.rank, c.ece_high)
                        || is_limit_active(c.rank_low, c.ece_low)
                        || is_limit_active(c.rank, c.dyn_ece_high)
                        || is_limit_active(c.rank_low, c.dyn_ece_low)
                })
                .collect();
            if self.pinned_cvs.iter().all(|&p| !p) && !self.pinned_cvs.is_empty() {
                self.pinned_cvs[0] = true;
            }
        }
    }

    fn spawn_job(&mut self, ctrl: &StudioController, kind: SimJobKind) {
        if self.active_job.is_some() {
            return;
        }
        let Some(mut sess) = self.session.take() else {
            return;
        };
        sess.gain_mismatch_factor = self.gain_mismatch_factor;
        sess.extra_dead_steps = self.extra_dead_steps;
        sess.noise_std = self.noise_std;
        sess.mv_windup = self.mv_windup.clone();
        sess.permissive_vals = self.permissive_vals.clone();
        sess.user_entry_vals = self.user_entry_vals.clone();
        if self.pending_reset_interlocks {
            sess.pending_reset_interlocks = true;
            self.pending_reset_interlocks = false;
        }
        self.display.sync_from(&sess);

        let mut ctrl_clone = ctrl.clone();
        let (tx, rx) = mpsc::channel();
        self.active_job = Some(rx);

        std::thread::spawn(move || {
            match kind {
                SimJobKind::SolvePreview => {
                    sess.sync_table_only(&mut ctrl_clone);
                    sess.refresh_preview(&mut ctrl_clone);
                }
                SimJobKind::InitAndSolve => {
                    sess.initialize(&mut ctrl_clone);
                }
                SimJobKind::StepOne => {
                    sess.step_one(&mut ctrl_clone);
                }
                SimJobKind::StepN(n) => {
                    sess.step_n(&mut ctrl_clone, n);
                }
            }
            let _ = tx.send(sess);
        });
    }

    /// Poll background worker + dispatch pending actions (always < 0.05 ms on UI thread!).
    pub fn tick(&mut self, ctrl: &mut StudioController, ctx: &egui::Context) {
        self.ensure_pins_synced(ctrl);
        if ctrl.master.cvs.is_empty() || ctrl.master.mvs.is_empty() {
            self.is_playing = false;
            return;
        }

        // 1. Poll active background job
        if let Some(rx) = &self.active_job {
            match rx.try_recv() {
                Ok(finished_sess) => {
                    self.active_job = None;
                    self.display.sync_from(&finished_sess);
                    self.session = Some(finished_sess);
                    self.needs_solve = false;
                    self.last_play_finish = Some(Instant::now());
                    ctx.request_repaint();
                }
                Err(mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(Duration::from_millis(25));
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.active_job = None;
                    self.session = Some(SimSession::default());
                    self.is_playing = false;
                }
            }
        }

        // 2. Instant lightweight table sync when idle (ZERO solver work on tab open!)
        if let Some(sess) = self.session.as_mut() {
            let had_horizon = sess.horizon.is_some();
            sess.sync_table_only(ctrl);
            if !had_horizon && sess.horizon.is_none() {
                self.needs_solve = true;
            }
            self.display.sync_from(sess);
        }

        // 3. Dispatch user-triggered actions on the background thread
        if self.active_job.is_none() {
            if self.pending_init {
                self.pending_init = false;
                self.pending_solve = false;
                self.is_playing = false;
                self.spawn_job(ctrl, SimJobKind::InitAndSolve);
                ctx.request_repaint_after(Duration::from_millis(25));
            } else if self.pending_solve {
                self.pending_solve = false;
                self.spawn_job(ctrl, SimJobKind::SolvePreview);
                ctx.request_repaint_after(Duration::from_millis(25));
            } else if self.pending_step_one {
                self.pending_step_one = false;
                self.spawn_job(ctrl, SimJobKind::StepOne);
                ctx.request_repaint_after(Duration::from_millis(25));
            } else if self.pending_step_n {
                self.pending_step_n = false;
                let n = self.step_n_count;
                self.spawn_job(ctrl, SimJobKind::StepN(n));
                ctx.request_repaint_after(Duration::from_millis(25));
            } else if self.is_playing {
                let now = Instant::now();
                let interval = Duration::from_millis(self.play_interval_ms.max(100));
                let ready = self
                    .last_play_finish
                    .map(|prev| now.duration_since(prev) >= interval)
                    .unwrap_or(true);
                if ready {
                    self.spawn_job(ctrl, SimJobKind::StepOne);
                }
                ctx.request_repaint_after(Duration::from_millis(40));
            }
        }
    }
}

pub fn show(
    ui: &mut egui::Ui,
    ctrl: &mut StudioController,
    state: &mut SimTabState,
    tokens: &ThemeTokens,
) {
    state.tick(ctrl, ui.ctx());

    if ctrl.master.cvs.is_empty() || ctrl.master.mvs.is_empty() {
        tokens.card_block(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space(40.0);
                ui.label(
                    RichText::new("No Master Model variables configured yet.")
                        .size(15.0)
                        .strong()
                        .color(tokens.text_primary),
                );
                ui.add_space(4.0);
                ui.label(
                    RichText::new("Promote identified curves into Master Model or add variables in Configuration to run dynamic simulation.")
                        .small()
                        .color(tokens.text_muted),
                );
                ui.add_space(40.0);
            });
        });
        return;
    }

    let busy = state.is_busy();
    let mut dirty = false;

    // --- 1. Compact Status, Horizon (M / P) & Plant Mismatch Strip ---
    tokens.card_block(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            let now_min = (state.display.scan_index as f64) * ctrl.master.sample_time / 60.0;
            tokens.kpi_pill(
                ui,
                "TIME",
                &format!("{:.1} min (k={})", now_min, state.display.scan_index),
                tokens.accent_sim,
            );

            if busy {
                ui.spinner();
                ui.label(RichText::new("Solving QP...").small().strong().color(tokens.info));
            } else if let Some(hor) = &state.display.horizon {
                let (st_lbl, st_col) = match hor.status {
                    SolverStatus::Solved | SolverStatus::AlmostSolved => ("SOLVED", tokens.ok),
                    _ => ("FAILED", tokens.danger),
                };
                tokens.kpi_pill(ui, "STATUS", st_lbl, st_col);
                tokens.kpi_pill(ui, "SOLVE", &format!("{:.0} ms", hor.solve_ms), tokens.info);
            } else {
                tokens.kpi_pill(ui, "STATUS", "READY (CLICK SOLVE)", tokens.text_muted);
            }

            if !busy && state.needs_solve && state.display.horizon.is_some() {
                draw_badge(
                    ui,
                    "Modified — Click Solve",
                    Color32::from_rgba_unmultiplied(245, 158, 11, 36),
                    tokens.warn,
                );
            }

            if state.display.solver_failures > 0 {
                tokens.kpi_pill(
                    ui,
                    "FAILS",
                    &state.display.solver_failures.to_string(),
                    tokens.danger,
                );
            }

            ui.separator();
            ui.label(RichText::new("M (Control):").small().strong().color(tokens.warn));
            let max_m = ctrl.master.prediction_horizon.max(1);
            if num_usize(ui, &mut ctrl.master.control_horizon)
                .width(42.0)
                .range(1..=max_m)
                .enabled(!busy)
                .show()
                .on_hover_text("Control Horizon M (exact number of increasing-spacing blocks when Block is checked, or dense 1-scan moves when unchecked)")
                .changed()
            {
                dirty = true;
            }
            let (blk_times, blk_spans) = authrity_apc_engine::dmc::DmcController::build_move_block_schedule(
                ctrl.master.prediction_horizon,
                ctrl.master.control_horizon,
                ctrl.master.move_blocking,
            );
            let blk_end_min = blk_times
                .last()
                .zip(blk_spans.last())
                .map(|(&t, &s)| ((t + s) as f64) * ctrl.master.sample_time / 60.0)
                .unwrap_or(0.0);
            let blk_tip = if ctrl.master.move_blocking {
                format!(
                    "Increasing-spacing move blocking: {} blocks spanning {:.0} min (~75% of P; moves at {:?})",
                    blk_times.len(),
                    blk_end_min,
                    blk_times
                )
            } else {
                "Enable increasing-spacing Move Blocking (~75% of P coverage with smooth settling and faster solves)".to_string()
            };
            if ui
                .add_enabled(!busy, egui::Checkbox::new(&mut ctrl.master.move_blocking, "Block"))
                .on_hover_text(blk_tip)
                .changed()
            {
                dirty = true;
            }
            let horiz_lbl = if ctrl.master.move_blocking {
                format!(
                    "P={} ({:.0}m · {} blk→{:.0}m)",
                    ctrl.master.prediction_horizon,
                    ctrl.master.tss_minutes(),
                    blk_times.len(),
                    blk_end_min
                )
            } else {
                format!(
                    "P={} ({:.0}m @ {:.0}s)",
                    ctrl.master.prediction_horizon,
                    ctrl.master.tss_minutes(),
                    ctrl.master.sample_time
                )
            };
            ui.label(
                RichText::new(horiz_lbl)
                    .small()
                    .monospace()
                    .color(tokens.text_muted),
            );

            ui.separator();
            ui.label(RichText::new("Robustness:").small().strong().color(tokens.teal))
                .on_hover_text("Master dynamic detuning dial (0 = Nominal .. 10 = Conservative). Scales MV R by 10^(0.2*Rob) and damps feedback without altering Stage-1 SS targets.");
            if ui
                .add_enabled(
                    !busy,
                    egui::Slider::new(&mut ctrl.master.robustness, 0.0..=10.0)
                        .step_by(0.5)
                        .fixed_decimals(1)
                        .show_value(true),
                )
                .changed()
            {
                dirty = true;
            }
            let r_mult = authrity_apc_engine::dmc::DmcController::robustness_r_scale(ctrl.master.robustness);
            let rob_badge = if ctrl.master.robustness <= 1e-6 {
                "Nominal".to_string()
            } else {
                format!("R×{:.1}", r_mult)
            };
            ui.label(
                RichText::new(rob_badge)
                    .small()
                    .monospace()
                    .color(if ctrl.master.robustness > 1e-6 { tokens.warn } else { tokens.text_muted }),
            );

            ui.separator();
            let mismatch_active = (state.gain_mismatch_factor - 1.0).abs() > 1e-3
                || state.extra_dead_steps > 0
                || state.noise_std > 1e-6;
            let mismatch_lbl = if mismatch_active { "Plant Mismatch *" } else { "Plant Mismatch" };
            tokens.toggle_button(ui, &mut state.show_mismatch_drawer, mismatch_lbl, tokens.warn);

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                card_help_button(ui, HelpTopic::SimControlsAndTrends, tokens, tokens.accent_sim);
                ui.add_space(4.0);
                ui.checkbox(&mut state.auto_preview, "Auto-Solve")
                    .on_hover_text("Automatically re-solve in the background on every edit (off by default for snappy editing)");
            });
        });

        if state.show_mismatch_drawer {
            ui.add_space(6.0);
            ui.separator();
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                tokens.section_micro_label(ui, "Simulated Plant Mismatch (Applied on Step 1 / Step +N)", tokens.warn);
                ui.label(RichText::new("Gain ×:").small().color(tokens.text_secondary));
                num_f64(ui, &mut state.gain_mismatch_factor)
                    .width(50.0)
                    .range(0.2..=4.0)
                    .decimals(2)
                    .enabled(!busy)
                    .show();
                ui.label(RichText::new("Extra Deadtime:").small().color(tokens.text_secondary));
                num_usize(ui, &mut state.extra_dead_steps)
                    .width(42.0)
                    .range(0..=15)
                    .suffix("scans")
                    .enabled(!busy)
                    .show();
                ui.label(RichText::new("Noise σ:").small().color(tokens.text_secondary));
                num_f64(ui, &mut state.noise_std)
                    .width(50.0)
                    .range(0.0..=5.0)
                    .decimals(3)
                    .enabled(!busy)
                    .show();
                if ui.add_enabled(!busy, egui::Button::new("Exact Match (1.0×)").small()).clicked() {
                    state.gain_mismatch_factor = 1.0;
                    state.extra_dead_steps = 0;
                    state.noise_std = 0.0;
                }
            });
        }
    });

    ui.add_space(8.0);

    let hor_clone = state.display.horizon.clone();

    egui::ScrollArea::vertical().id_salt("sim_main_vscroll").show(ui, |ui| {
        // --- 2. LIVE INPUTS TABLE (MVs + DVs) ---
        tokens.card_block(ui, |ui| {
            ui.horizontal(|ui| {
                tokens.section_micro_label(
                    ui,
                    &format!(
                        "Inputs — MVs ({}) & DVs ({})  (Edit Starting Measurement at t=0, then Click Solve or Step 1)",
                        ctrl.master.mvs.len(),
                        ctrl.master.dvs.len()
                    ),
                    tokens.info,
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    card_help_button(ui, HelpTopic::SimInputs, tokens, tokens.info);
                });
            });
            ui.add_space(4.0);

            TableBuilder::new(ui)
                .id_salt("sim_dyn_inputs_tbl")
                .striped(true)
                .resizable(true)
                .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                .column(Column::initial(36.0))  // Plot pin
                .column(Column::initial(122.0)) // Input
                .column(Column::initial(34.0))  // Type
                .column(Column::initial(54.0))  // Service
                .column(Column::initial(80.0))  // Windup
                .column(Column::initial(80.0))  // Measurement
                .column(Column::initial(62.0))  // Op Low
                .column(Column::initial(62.0))  // Op High
                .column(Column::initial(56.0))  // R-Wt
                .column(Column::initial(60.0))  // Max Up
                .column(Column::initial(60.0))  // Max Dn
                .column(Column::initial(84.0))  // Current Move
                .column(Column::initial(78.0))  // SS Value
                .column(Column::remainder().at_least(96.0)) // Status
                .header(22.0, |mut h| {
                    for title in [
                        "Plot", "Input", "Type", "Service", "Windup", "Measurement", "Op Low",
                        "Op High", "R-Wt", "MaxUp", "MaxDn", "Curr Move", "SS Value", "Status",
                    ] {
                        h.col(|ui| {
                            ui.label(RichText::new(title).small().strong().color(tokens.text_muted));
                        });
                    }
                })
                .body(|mut body| {
                    for j in 0..ctrl.master.mvs.len() {
                        body.row(24.0, |mut row| {
                            row.col(|ui| {
                                ui.checkbox(&mut state.pinned_mvs[j], "");
                            });
                            row.col(|ui| {
                                let mv = &ctrl.master.mvs[j];
                                ui.label(RichText::new(&mv.name).strong().color(tokens.text_primary))
                                    .on_hover_text(&mv.description);
                            });
                            row.col(|ui| {
                                ui.label(RichText::new("MV").small().strong().color(tokens.info));
                            });
                            row.col(|ui| {
                                let on = &mut ctrl.ss_op.mv_on[j];
                                if ui.add_enabled(!busy, egui::Checkbox::new(on, if *on { "On" } else { "Off" })).changed() {
                                    dirty = true;
                                }
                            });
                            row.col(|ui| {
                                let w = &mut state.mv_windup[j];
                                let w_color = match *w {
                                    MvWindupStatus::Free => tokens.text_secondary,
                                    MvWindupStatus::High | MvWindupStatus::Low => tokens.warn,
                                    MvWindupStatus::Both => tokens.danger,
                                };
                                ui.add_enabled_ui(!busy && ctrl.ss_op.mv_on[j], |ui| {
                                    egui::ComboBox::from_id_salt(("sim_mv_windup", j))
                                        .width(72.0)
                                        .selected_text(RichText::new(w.label()).small().color(w_color))
                                        .show_ui(ui, |ui| {
                                            for &opt in MvWindupStatus::ALL {
                                                if ui.selectable_value(w, opt, opt.label()).changed() {
                                                    dirty = true;
                                                }
                                            }
                                        });
                                });
                            });
                            row.col(|ui| {
                                let mut val = state.display.current_mvs.get(j).copied().unwrap_or(ctrl.ss_op.mv_meas[j]);
                                if num_f64(ui, &mut val).width(70.0).decimals(3).enabled(!busy).show().changed() {
                                    if let Some(sess) = state.session.as_mut() {
                                        sess.set_mv_measurement(ctrl, j, val);
                                        state.display.sync_from(sess);
                                    }
                                    dirty = true;
                                }
                            });
                            row.col(|ui| {
                                if num_f64(ui, &mut ctrl.master.mvs[j].low).width(54.0).decimals(2).enabled(!busy).show().changed() {
                                    dirty = true;
                                }
                            });
                            row.col(|ui| {
                                if num_f64(ui, &mut ctrl.master.mvs[j].high).width(54.0).decimals(2).enabled(!busy).show().changed() {
                                    dirty = true;
                                }
                            });
                            row.col(|ui| {
                                if num_f64(ui, &mut ctrl.master.mvs[j].weight_r)
                                    .width(48.0)
                                    .range(0.0..=1e5)
                                    .decimals(3)
                                    .enabled(!busy)
                                    .show()
                                    .changed()
                                {
                                    dirty = true;
                                }
                            });
                            row.col(|ui| {
                                let old_up = ctrl.master.mvs[j].max_move;
                                let was_sym = ctrl.master.mvs[j].max_move_down <= 0.0
                                    || (ctrl.master.mvs[j].max_move_down - old_up).abs() < 1e-9;
                                if num_f64(ui, &mut ctrl.master.mvs[j].max_move)
                                    .width(52.0)
                                    .range(0.0..=1e5)
                                    .decimals(3)
                                    .enabled(!busy)
                                    .show()
                                    .on_hover_text("Max upward move per scan")
                                    .changed()
                                {
                                    if was_sym {
                                        ctrl.master.mvs[j].max_move_down = 0.0;
                                    }
                                    dirty = true;
                                }
                            });
                            row.col(|ui| {
                                let mut dn = ctrl.master.mvs[j].effective_max_move_down();
                                if num_f64(ui, &mut dn)
                                    .width(52.0)
                                    .range(0.0..=1e5)
                                    .decimals(3)
                                    .enabled(!busy)
                                    .show()
                                    .on_hover_text("Max downward move per scan (asymmetric rate limit)")
                                    .changed()
                                {
                                    ctrl.master.mvs[j].max_move_down = if (dn - ctrl.master.mvs[j].max_move).abs() < 1e-9 {
                                        0.0
                                    } else {
                                        dn
                                    };
                                    dirty = true;
                                }
                            });

                            let cur_u = state.display.current_mvs.get(j).copied().unwrap_or(ctrl.ss_op.mv_meas[j]);
                            let cur_du = hor_clone
                                .as_ref()
                                .and_then(|h| h.mv_current_move.get(j).copied())
                                .unwrap_or(0.0);
                            let ss_val = hor_clone
                                .as_ref()
                                .and_then(|h| h.mv_ss_targets.get(j).copied())
                                .unwrap_or(cur_u);
                            let mv = &ctrl.master.mvs[j];
                            let max_dn = mv.effective_max_move_down();
                            let w_stat = state.mv_windup.get(j).copied().unwrap_or(MvWindupStatus::Free);

                            row.col(|ui| {
                                if hor_clone.is_some() {
                                    draw_move_cell(ui, cur_du, tokens);
                                } else {
                                    ui.label(RichText::new("—").small().color(tokens.text_muted));
                                }
                            });
                            row.col(|ui| {
                                if hor_clone.is_some() {
                                    ui.label(RichText::new(format!("{:.3}", ss_val)).monospace().strong().color(tokens.text_primary));
                                } else {
                                    ui.label(RichText::new("—").small().color(tokens.text_muted));
                                }
                            });
                            row.col(|ui| {
                                let (lbl, bg, fg) = if !ctrl.ss_op.mv_on[j] {
                                    ("Off (Manual)", Color32::from_rgba_unmultiplied(128, 128, 128, 32), tokens.text_muted)
                                } else if w_stat == MvWindupStatus::Both {
                                    ("Windup Frozen", Color32::from_rgba_unmultiplied(239, 68, 68, 42), tokens.danger)
                                } else if w_stat == MvWindupStatus::High {
                                    ("Windup Hi", Color32::from_rgba_unmultiplied(245, 158, 11, 42), tokens.warn)
                                } else if w_stat == MvWindupStatus::Low {
                                    ("Windup Lo", Color32::from_rgba_unmultiplied(245, 158, 11, 42), tokens.warn)
                                } else if hor_clone.is_none() {
                                    ("Ready", Color32::TRANSPARENT, tokens.text_muted)
                                } else if mv.max_move > 1e-6 && cur_du > 0.0 && (cur_du - mv.max_move).abs() <= 1e-3 {
                                    ("MaxUp Clamp", Color32::from_rgba_unmultiplied(245, 158, 11, 36), tokens.warn)
                                } else if max_dn > 1e-6 && cur_du < 0.0 && (cur_du.abs() - max_dn).abs() <= 1e-3 {
                                    ("MaxDn Clamp", Color32::from_rgba_unmultiplied(245, 158, 11, 36), tokens.warn)
                                } else if (ss_val - mv.high).abs() <= 1e-2 {
                                    ("High Limit", Color32::from_rgba_unmultiplied(59, 130, 246, 36), tokens.info)
                                } else if (ss_val - mv.low).abs() <= 1e-2 {
                                    ("Low Limit", Color32::from_rgba_unmultiplied(59, 130, 246, 36), tokens.info)
                                } else {
                                    ("Normal", Color32::TRANSPARENT, tokens.ok)
                                };
                                draw_badge(ui, lbl, bg, fg);
                            });
                        });
                    }
                    for d in 0..ctrl.master.dvs.len() {
                        body.row(24.0, |mut row| {
                            row.col(|ui| {
                                ui.checkbox(&mut state.pinned_dvs[d], "");
                            });
                            row.col(|ui| {
                                let dv = &ctrl.master.dvs[d];
                                ui.label(RichText::new(&dv.name).strong().color(tokens.accent_cases))
                                    .on_hover_text("At t=0 sets starting DV measurement; at t>0 injects a live feedforward disturbance step!");
                            });
                            row.col(|ui| {
                                ui.label(RichText::new("DV").small().strong().color(tokens.accent_cases));
                            });
                            row.col(|ui| {
                                ui.label(RichText::new("FF").small().color(tokens.text_muted));
                            });
                            row.col(|_| {}); // Windup
                            row.col(|ui| {
                                let mut val = state.display.current_dvs.get(d).copied().unwrap_or(ctrl.ss_op.dv_meas[d]);
                                if num_f64(ui, &mut val).width(70.0).decimals(2).enabled(!busy).show().changed() {
                                    if let Some(sess) = state.session.as_mut() {
                                        sess.set_dv_measurement(ctrl, d, val);
                                        state.display.sync_from(sess);
                                    }
                                    dirty = true;
                                }
                            });
                            row.col(|ui| {
                                ui.label(RichText::new(format!("{:.1}", ctrl.master.dvs[d].low)).small().color(tokens.text_muted));
                            });
                            row.col(|ui| {
                                ui.label(RichText::new(format!("{:.1}", ctrl.master.dvs[d].high)).small().color(tokens.text_muted));
                            });
                            row.col(|_| {}); // R-Wt
                            row.col(|_| {}); // MaxUp
                            row.col(|_| {}); // MaxDn
                            row.col(|ui| {
                                ui.label(RichText::new("—").small().color(tokens.text_muted));
                            });
                            row.col(|ui| {
                                let dv_now = state.display.current_dvs.get(d).copied().unwrap_or(ctrl.ss_op.dv_meas[d]);
                                ui.label(RichText::new(format!("{:.2}", dv_now)).monospace().color(tokens.text_secondary));
                            });
                            row.col(|ui| {
                                draw_badge(ui, "Disturbance", Color32::TRANSPARENT, tokens.text_muted);
                            });
                        });
                    }
                });
        });

        // --- Optional Phase-0 Interlocks & Permissive Test Strip (shown when configured) ---
        if !ctrl.master.permissive_tags.is_empty() || !ctrl.master.interlocks.is_empty() {
            ui.add_space(10.0);
            tokens.card_block(ui, |ui| {
                let il = &state.display.last_interlocks;
                ui.horizontal_wrapped(|ui| {
                    tokens.section_micro_label(
                        ui,
                        &format!(
                            "Phase-0 Interlocks ({} active / {})",
                            il.active_count,
                            ctrl.master.interlocks.len()
                        ),
                        if il.active_count > 0 { tokens.danger } else { tokens.ok },
                    );
                    if let Some(reason) = il.shed_to_off.as_ref().or(il.drop_to_open_loop.as_ref()) {
                        ui.label(
                            RichText::new(format!("CONTROLLER SHED: {}", reason))
                                .small()
                                .strong()
                                .color(tokens.danger),
                        );
                    }
                    let has_latched = il.statuses.iter().any(|s| s.latched_hold);
                    if has_latched && ui.small_button("Reset Latched").clicked() {
                        state.pending_reset_interlocks = true;
                        state.pending_step_one = true;
                    }
                });

                if !ctrl.master.permissive_tags.is_empty() {
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("Permissives:").small().strong().color(tokens.text_secondary));
                        for (pi, perm) in ctrl.master.permissive_tags.iter().enumerate() {
                            if let Some(v) = state.permissive_vals.get_mut(pi) {
                                ui.label(RichText::new(&perm.name).small().monospace().color(tokens.info));
                                num_f64(ui, v).width(54.0).decimals(2).enabled(!busy).show();
                            }
                        }
                    });
                }

                if !il.statuses.is_empty() {
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        for st in &il.statuses {
                            let col = if !st.enabled {
                                tokens.text_muted
                            } else if st.tripped {
                                tokens.danger
                            } else if st.condition_true {
                                tokens.warn
                            } else {
                                tokens.ok
                            };
                            let lbl = if st.tripped {
                                if st.latched_hold {
                                    format!("{}: LATCHED", st.name)
                                } else {
                                    format!("{}: TRIPPED", st.name)
                                }
                            } else if st.condition_true {
                                format!("{}: DELAY {:.0}/{:.0}s", st.name, st.on_elapsed_sec, st.on_delay_sec)
                            } else {
                                format!("{}: ARMED", st.name)
                            };
                            draw_badge(ui, &lbl, Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), 28), col);
                        }
                    });
                }
            });
        }

        // --- Optional User Entries & Online Calculations Strip (shown when configured) ---
        if !ctrl.master.user_entries.is_empty() || !ctrl.master.calculations.is_empty() {
            ui.add_space(10.0);
            tokens.card_block(ui, |ui| {
                let calcs = &state.display.last_calc_statuses;
                let err_cnt = calcs.iter().filter(|s| s.enabled && !s.ok).count();
                tokens.section_micro_label(
                    ui,
                    &format!(
                        "User Entries ({}) & Online Calculations ({}{})",
                        ctrl.master.user_entries.len(),
                        ctrl.master.calculations.len(),
                        if err_cnt > 0 {
                            format!(", {} err", err_cnt)
                        } else {
                            String::new()
                        }
                    ),
                    if err_cnt > 0 { tokens.danger } else { tokens.info },
                );

                if !ctrl.master.user_entries.is_empty() {
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("User Entries:").small().strong().color(tokens.text_secondary));
                        for (ui_i, ue) in ctrl.master.user_entries.iter().enumerate() {
                            if let Some(v) = state.user_entry_vals.get_mut(ui_i) {
                                ui.label(RichText::new(&ue.name).small().monospace().color(tokens.info));
                                let (lo, hi) = if ue.min_value <= ue.max_value {
                                    (ue.min_value, ue.max_value)
                                } else {
                                    (ue.max_value, ue.min_value)
                                };
                                num_f64(ui, v).width(60.0).decimals(3).range(lo..=hi).enabled(!busy).show();
                            }
                        }
                    });
                }

                if !calcs.is_empty() {
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        for st in calcs {
                            let (col, lbl) = if !st.enabled {
                                (tokens.text_muted, format!("{}: OFF", st.name))
                            } else if let Some(val) = st.value {
                                (tokens.ok, format!("{} = {:.3}", st.target, val))
                            } else {
                                (tokens.danger, format!("{}: ERR", st.name))
                            };
                            draw_badge(
                                ui,
                                &lbl,
                                Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), 28),
                                col,
                            );
                        }
                    });
                }
            });
        }

        ui.add_space(10.0);

        // --- 3. LIVE OUTPUTS TABLE (CVs) ---
        tokens.card_block(ui, |ui| {
            ui.horizontal(|ui| {
                tokens.section_micro_label(
                    ui,
                    &format!("Outputs — CVs ({})  (Dynamic Concern & Horizon Predictions)", ctrl.master.cvs.len()),
                    tokens.ok,
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    card_help_button(ui, HelpTopic::SimOutputs, tokens, tokens.ok);
                });
            });
            ui.add_space(4.0);

            TableBuilder::new(ui)
                .id_salt("sim_dyn_outputs_tbl")
                .striped(true)
                .resizable(true)
                .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                .column(Column::initial(36.0))  // Plot pin
                .column(Column::initial(126.0)) // CV
                .column(Column::initial(54.0))  // Service
                .column(Column::initial(80.0))  // Measurement
                .column(Column::initial(64.0))  // Op Low
                .column(Column::initial(64.0))  // Op High
                .column(Column::initial(114.0)) // Dyn ECE Lo/Hi
                .column(Column::initial(76.0))  // Prediction
                .column(Column::initial(72.0))  // Pred Error
                .column(Column::initial(78.0))  // SS Value
                .column(Column::remainder().at_least(100.0)) // Status
                .header(22.0, |mut h| {
                    for title in [
                        "Plot", "CV", "Service", "Measurement", "Op Low", "Op High",
                        "Dyn ECE Lo/Hi", "Prediction", "Pred Err", "SS Value", "Status",
                    ] {
                        h.col(|ui| {
                            ui.label(RichText::new(title).small().strong().color(tokens.text_muted));
                        });
                    }
                })
                .body(|mut body| {
                    for i in 0..ctrl.master.cvs.len() {
                        body.row(24.0, |mut row| {
                            row.col(|ui| {
                                ui.checkbox(&mut state.pinned_cvs[i], "");
                            });
                            row.col(|ui| {
                                let cv = &ctrl.master.cvs[i];
                                ui.label(RichText::new(&cv.name).strong().color(tokens.text_primary))
                                    .on_hover_text(&cv.description);
                            });
                            row.col(|ui| {
                                let on = &mut ctrl.ss_op.cv_on[i];
                                if ui.add_enabled(!busy, egui::Checkbox::new(on, if *on { "On" } else { "Off" })).changed() {
                                    dirty = true;
                                }
                            });
                            row.col(|ui| {
                                let mut val = state.display.current_pvs.get(i).copied().unwrap_or(ctrl.ss_op.cv_meas[i]);
                                if num_f64(ui, &mut val).width(68.0).decimals(3).enabled(!busy).show().changed() {
                                    if let Some(sess) = state.session.as_mut() {
                                        sess.set_cv_measurement(ctrl, i, val);
                                        state.display.sync_from(sess);
                                    }
                                    dirty = true;
                                }
                            });
                            row.col(|ui| {
                                if num_f64(ui, &mut ctrl.master.cvs[i].low).width(54.0).decimals(3).enabled(!busy).show().changed() {
                                    dirty = true;
                                }
                            });
                            row.col(|ui| {
                                if num_f64(ui, &mut ctrl.master.cvs[i].high).width(54.0).decimals(3).enabled(!busy).show().changed() {
                                    dirty = true;
                                }
                            });
                            row.col(|ui| {
                                ui.horizontal(|ui| {
                                    if num_ece(ui, &mut ctrl.master.cvs[i].dyn_ece_low).width(46.0).decimals(3).show().changed() {
                                        dirty = true;
                                    }
                                    ui.label(RichText::new("/").small().color(tokens.text_muted));
                                    if num_ece(ui, &mut ctrl.master.cvs[i].dyn_ece_high).width(46.0).decimals(3).show().changed() {
                                        dirty = true;
                                    }
                                });
                            });

                            let pv_now = state.display.current_pvs.get(i).copied().unwrap_or(ctrl.ss_op.cv_meas[i]);
                            let pred_now = hor_clone
                                .as_ref()
                                .and_then(|h| h.cv_prediction_now.get(i).copied())
                                .unwrap_or(pv_now);
                            let bias_now = hor_clone
                                .as_ref()
                                .and_then(|h| h.cv_bias.get(i).copied())
                                .unwrap_or(0.0);
                            let ss_val = hor_clone
                                .as_ref()
                                .and_then(|h| h.cv_ss_targets.get(i).copied())
                                .unwrap_or(pv_now);
                            let cv = &ctrl.master.cvs[i];

                            row.col(|ui| {
                                if hor_clone.is_some() {
                                    ui.label(RichText::new(format!("{:.3}", pred_now)).monospace().small().color(tokens.text_secondary));
                                } else {
                                    ui.label(RichText::new("—").small().color(tokens.text_muted));
                                }
                            });
                            row.col(|ui| {
                                if hor_clone.is_some() {
                                    let bcol = if bias_now.abs() > 1e-3 { tokens.warn } else { tokens.text_muted };
                                    ui.label(RichText::new(format!("{:+.3}", bias_now)).monospace().small().color(bcol));
                                } else {
                                    ui.label(RichText::new("—").small().color(tokens.text_muted));
                                }
                            });
                            row.col(|ui| {
                                if hor_clone.is_some() {
                                    ui.label(RichText::new(format!("{:.3}", ss_val)).monospace().strong().color(tokens.text_primary));
                                } else {
                                    ui.label(RichText::new("—").small().color(tokens.text_muted));
                                }
                            });
                            row.col(|ui| {
                                let hi_act = is_limit_active(cv.rank, cv.ece_high)
                                    || is_limit_active(cv.rank, cv.dyn_ece_high);
                                let lo_act = is_limit_active(cv.rank_low, cv.ece_low)
                                    || is_limit_active(cv.rank_low, cv.dyn_ece_low);
                                let (lbl, bg, fg) = if !ctrl.ss_op.cv_on[i] {
                                    ("Off", Color32::from_rgba_unmultiplied(128, 128, 128, 32), tokens.text_muted)
                                } else if !hi_act && !lo_act {
                                    ("Indication", Color32::from_rgba_unmultiplied(128, 128, 128, 28), tokens.text_muted)
                                } else if hor_clone.is_none() {
                                    ("Ready", Color32::TRANSPARENT, tokens.text_muted)
                                } else if cv.is_integrating {
                                    ("Ramp", Color32::from_rgba_unmultiplied(168, 85, 247, 36), tokens.accent_master)
                                } else if hi_act && ss_val > cv.high + 1e-2 {
                                    ("High Violation", Color32::from_rgba_unmultiplied(245, 158, 11, 38), tokens.warn)
                                } else if lo_act && ss_val < cv.low - 1e-2 {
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
                                draw_badge(ui, lbl, bg, fg);
                            });
                        });
                    }
                });
        });

        ui.add_space(10.0);

        // --- 4. INLINE TREND WALL (or Popped-Out Banner when Trend Wall is on Monitor 2) ---
        if state.popout_open {
            tokens.subcard_block(ui, |ui| {
                ui.horizontal(|ui| {
                    tokens.section_micro_label(
                        ui,
                        "Dynamic Trend Wall Popped Out to Separate Window (Drag to 2nd Monitor)",
                        tokens.accent_sim,
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Dock Back Inline").clicked() {
                            state.popout_open = false;
                        }
                    });
                });
            });
        } else {
            tokens.card_block(ui, |ui| {
                render_trend_wall_contents(ui, ctrl, state, tokens, false);
            });
        }
    });

    if dirty {
        state.needs_solve = true;
        if state.auto_preview && !state.is_busy() {
            state.pending_solve = true;
        }
    }
}

/// Render the native OS pop-out Trend Wall viewport (call from `ModelStudioApp::update` when `sim_state.popout_open`).
pub fn show_popout_viewport(
    ctx: &egui::Context,
    ctrl: &mut StudioController,
    state: &mut SimTabState,
    tokens: &ThemeTokens,
) {
    if !state.popout_open {
        return;
    }

    let vp_id = egui::ViewportId::from_hash_of("authrity_sim_trends_popout");
    let builder = egui::ViewportBuilder::default()
        .with_title(format!("AuTHRity — Dynamic Horizon Trends ({})", ctrl.master.name))
        .with_inner_size([1360.0, 860.0])
        .with_min_inner_size([720.0, 480.0]);

    ctx.show_viewport_immediate(vp_id, builder, |vp_ui, _class| {
        if vp_ui.ctx().input(|i| i.viewport().close_requested()) {
            state.popout_open = false;
            return;
        }

        let busy = state.is_busy();

        egui::Panel::top("sim_popout_top_bar")
            .frame(
                egui::Frame::new()
                    .fill(tokens.ribbon_bg)
                    .stroke(egui::Stroke::new(1.0_f32, tokens.border_subtle))
                    .inner_margin(egui::Margin::symmetric(12, 6)),
            )
            .show(vp_ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    tokens.section_micro_label(ui, "Dynamic Trend Wall", tokens.accent_sim);
                    let now_min = (state.display.scan_index as f64) * ctrl.master.sample_time / 60.0;
                    tokens.kpi_pill(ui, "TIME", &format!("{:.1}m (k={})", now_min, state.display.scan_index), tokens.info);
                    tokens.kpi_pill(
                        ui,
                        "HORIZON",
                        &format!("M={} · P={}", ctrl.master.control_horizon, ctrl.master.prediction_horizon),
                        tokens.warn,
                    );
                    if busy {
                        ui.spinner();
                        ui.label(RichText::new("Solving...").small().strong().color(tokens.info));
                    }
                    ui.separator();
                    if tokens.icon_accent_button(ui, Icon::Play, "Solve", tokens.ok).clicked() && !busy {
                        state.pending_solve = true;
                    }
                    if ui.add_enabled(!busy, egui::Button::new("Reset (t=0)")).clicked() {
                        state.pending_init = true;
                    }
                    if tokens.icon_accent_button(ui, Icon::Play, "Step 1", tokens.accent_sim).clicked() && !busy {
                        state.pending_step_one = true;
                    }
                    if ui.add_enabled(!busy, egui::Button::new(format!("Step +{}", state.step_n_count))).clicked() {
                        state.pending_step_n = true;
                    }
                    let play_lbl = if state.is_playing { "Pause" } else { "Play" };
                    tokens.toggle_button(ui, &mut state.is_playing, play_lbl, tokens.ok);
                    ui.separator();
                    tokens.toggle_button(ui, &mut state.unlock_zoom, "Unlock Zoom", tokens.info);

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Dock Back").clicked() {
                            state.popout_open = false;
                        }
                    });
                });
            });

        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(tokens.canvas_bg).inner_margin(egui::Margin::same(10)))
            .show(vp_ui, |ui| {
                egui::ScrollArea::vertical().id_salt("sim_popout_vscroll").show(ui, |ui| {
                    render_trend_wall_contents(ui, ctrl, state, tokens, true);
                });
            });
    });
}

fn render_trend_wall_contents(
    ui: &mut egui::Ui,
    ctrl: &StudioController,
    state: &mut SimTabState,
    tokens: &ThemeTokens,
    is_popout: bool,
) {
    state.ensure_pins_synced(ctrl);

    ui.horizontal_wrapped(|ui| {
        tokens.section_micro_label(ui, "Horizon Trend Wall", tokens.accent_sim);
        for &lay in TrendWallLayout::ALL {
            ui.selectable_value(&mut state.trend_layout, lay, lay.label());
        }
        ui.separator();
        if ui.small_button("Pin Active").on_hover_text("Pin all MVs and active/constrained CVs").clicked() {
            state.pinned_mvs.fill(true);
            state.pinned_dvs.fill(false);
            for (i, cv) in ctrl.master.cvs.iter().enumerate() {
                state.pinned_cvs[i] = is_limit_active(cv.rank, cv.ece_high)
                    || is_limit_active(cv.rank_low, cv.ece_low)
                    || is_limit_active(cv.rank, cv.dyn_ece_high)
                    || is_limit_active(cv.rank_low, cv.dyn_ece_low);
            }
        }
        if ui.small_button("Pin All").clicked() {
            state.pinned_mvs.fill(true);
            state.pinned_dvs.fill(true);
            state.pinned_cvs.fill(true);
        }
        if ui.small_button("Clear").clicked() {
            state.pinned_mvs.fill(false);
            state.pinned_dvs.fill(false);
            state.pinned_cvs.fill(false);
        }
        if !is_popout {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                card_help_button(ui, HelpTopic::SimControlsAndTrends, tokens, tokens.accent_sim);
                ui.add_space(4.0);
                if tokens.accent_button(ui, "Pop Out to 2nd Monitor", tokens.info).clicked() {
                    state.popout_open = true;
                }
            });
        }
    });

    ui.add_space(3.0);
    ui.horizontal_wrapped(|ui| {
        legend_chip(ui, "— Past Measured", tokens.text_primary);
        legend_chip(ui, "— Closed-Loop / MV Plan", tokens.ok);
        legend_chip(ui, "--- Open-Loop Pred", tokens.info);
        legend_chip(ui, "··· Stage-1 SS Target", tokens.pink);
        legend_chip(ui, "| NOW", tokens.text_muted);
        legend_chip(ui, "| Control Horizon M", tokens.warn);
        legend_chip(ui, "--- Limits", tokens.danger);
    });
    ui.add_space(6.0);

    let Some(hor) = &state.display.horizon else {
        ui.vertical_centered(|ui| {
            ui.add_space(28.0);
            ui.label(
                RichText::new("Enter starting Measurements above, then click 'Solve' to compute the Open-Loop, Closed-Loop, and MV Plan trajectories.")
                    .color(tokens.text_muted),
            );
            ui.add_space(10.0);
            if tokens.icon_accent_button(ui, Icon::Play, "Solve Horizon Now", tokens.ok).clicked() && !state.is_busy() {
                state.pending_solve = true;
            }
            ui.add_space(28.0);
        });
        return;
    };

    let pinned_mv_idx: Vec<usize> = state.pinned_mvs.iter().enumerate().filter(|(_, &p)| p).map(|(i, _)| i).collect();
    let pinned_dv_idx: Vec<usize> = state.pinned_dvs.iter().enumerate().filter(|(_, &p)| p).map(|(i, _)| i).collect();
    let pinned_cv_idx: Vec<usize> = state.pinned_cvs.iter().enumerate().filter(|(_, &p)| p).map(|(i, _)| i).collect();

    if pinned_mv_idx.is_empty() && pinned_dv_idx.is_empty() && pinned_cv_idx.is_empty() {
        ui.label(RichText::new("No variables pinned. Check the 'Plot' boxes in the table above or click 'Pin Active'.").color(tokens.text_muted));
        return;
    }

    let plot_h = if is_popout { 180.0 } else { 160.0 };
    let link_id: &'static str = if is_popout { "sim_popout_x" } else { "sim_inline_x" };

    match state.trend_layout {
        TrendWallLayout::Split => {
            ui.columns(2, |cols| {
                cols[0].vertical(|ui| {
                    tokens.section_micro_label(
                        ui,
                        &format!("Inputs — Planned Moves Across M & P ({})", pinned_mv_idx.len() + pinned_dv_idx.len()),
                        tokens.info,
                    );
                    ui.add_space(4.0);
                    for &j in &pinned_mv_idx {
                        draw_mv_horizon_plot(ui, ctrl, &state.display, hor, j, plot_h, state.unlock_zoom, link_id, tokens);
                        ui.add_space(6.0);
                    }
                    for &d in &pinned_dv_idx {
                        draw_dv_horizon_plot(ui, ctrl, &state.display, hor, d, plot_h * 0.78, state.unlock_zoom, link_id, tokens);
                        ui.add_space(6.0);
                    }
                });
                cols[1].vertical(|ui| {
                    tokens.section_micro_label(
                        ui,
                        &format!("Outputs — Open-Loop vs Closed-Loop Predictions ({})", pinned_cv_idx.len()),
                        tokens.ok,
                    );
                    ui.add_space(4.0);
                    for &i in &pinned_cv_idx {
                        draw_cv_horizon_plot(ui, ctrl, &state.display, hor, i, plot_h, state.unlock_zoom, link_id, tokens);
                        ui.add_space(6.0);
                    }
                });
            });
        }
        TrendWallLayout::MvsOnly => {
            for &j in &pinned_mv_idx {
                draw_mv_horizon_plot(ui, ctrl, &state.display, hor, j, plot_h + 25.0, state.unlock_zoom, link_id, tokens);
                ui.add_space(6.0);
            }
            for &d in &pinned_dv_idx {
                draw_dv_horizon_plot(ui, ctrl, &state.display, hor, d, plot_h, state.unlock_zoom, link_id, tokens);
                ui.add_space(6.0);
            }
        }
        TrendWallLayout::CvsOnly => {
            for &i in &pinned_cv_idx {
                draw_cv_horizon_plot(ui, ctrl, &state.display, hor, i, plot_h + 25.0, state.unlock_zoom, link_id, tokens);
                ui.add_space(6.0);
            }
        }
    }
}

fn legend_chip(ui: &mut egui::Ui, text: &str, col: Color32) {
    ui.label(RichText::new(text).size(10.5).strong().color(col));
    ui.add_space(6.0);
}

fn draw_mv_horizon_plot(
    ui: &mut egui::Ui,
    ctrl: &StudioController,
    disp: &SimDisplayCache,
    hor: &SimHorizonSnapshot,
    j: usize,
    height: f32,
    unlock_zoom: bool,
    link_id: &'static str,
    tokens: &ThemeTokens,
) {
    if j >= ctrl.master.mvs.len() || j >= hor.mv_plan.len() || j >= disp.current_mvs.len() {
        return;
    }
    let mv = &ctrl.master.mvs[j];
    let cur_u = disp.current_mvs[j];
    let du0 = hor.mv_current_move.get(j).copied().unwrap_or(0.0);
    let ss_u = hor.mv_ss_targets.get(j).copied().unwrap_or(cur_u);

    tokens.subcard_frame().show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(&mv.name).strong().color(tokens.info));
            if !mv.units.is_empty() {
                ui.label(RichText::new(format!("({})", mv.units)).small().color(tokens.text_muted));
            }
            ui.label(
                RichText::new(format!("Now {:.2} · Δu {:+.3} · SS {:.2} · R={:.2}", cur_u, du0, ss_u, mv.weight_r))
                    .small()
                    .monospace()
                    .color(tokens.text_secondary),
            );
        });

        let hist_pts: PlotPoints = disp
            .hist_time_min
            .iter()
            .zip(disp.hist_mv.get(j).map(|v| v.as_slice()).unwrap_or(&[]).iter())
            .map(|(&t, &v)| [t, v])
            .collect();
        let plan_pts: PlotPoints = hor
            .horizon_time_min
            .iter()
            .zip(hor.mv_plan[j].iter())
            .map(|(&t, &v)| [t, v])
            .collect();
        let ss_pts: PlotPoints = PlotPoints::from(vec![
            [hor.now_min, ss_u],
            [*hor.horizon_time_min.last().unwrap_or(&hor.now_min), ss_u],
        ]);

        crate::ui::configure_plot(
            Plot::new((link_id, "mv_plot", j))
                .height(height)
                .link_axis(egui::Id::unique(link_id), [true, false])
                .x_axis_label("Time (min)"),
            unlock_zoom,
        )
        .show(ui, |plot_ui| {
            plot_ui.hline(HLine::new("", mv.high).color(tokens.danger.gamma_multiply(0.75)).style(LineStyle::dashed_loose()).width(1.1_f32));
            plot_ui.hline(HLine::new("", mv.low).color(tokens.danger.gamma_multiply(0.75)).style(LineStyle::dashed_loose()).width(1.1_f32));
            plot_ui.vline(VLine::new("", hor.now_min).color(tokens.text_muted.gamma_multiply(0.7)).width(1.1_f32));
            plot_ui.vline(
                VLine::new("", hor.control_horizon_end_min)
                    .color(tokens.warn.gamma_multiply(0.75))
                    .style(LineStyle::dotted_dense())
                    .width(1.2_f32),
            );
            plot_ui.line(Line::new("SS Target", ss_pts).color(tokens.pink).style(LineStyle::dotted_dense()).width(1.6_f32));
            plot_ui.line(Line::new("MV Plan (M->P)", plan_pts).color(tokens.ok).width(2.2_f32));
            if disp.hist_time_min.len() > 1 {
                plot_ui.line(Line::new("Past MV", hist_pts).color(tokens.text_primary).width(2.0_f32));
            }
        });
    });
}

fn draw_dv_horizon_plot(
    ui: &mut egui::Ui,
    ctrl: &StudioController,
    disp: &SimDisplayCache,
    hor: &SimHorizonSnapshot,
    d: usize,
    height: f32,
    unlock_zoom: bool,
    link_id: &'static str,
    tokens: &ThemeTokens,
) {
    if d >= ctrl.master.dvs.len() || d >= disp.current_dvs.len() {
        return;
    }
    let dv = &ctrl.master.dvs[d];
    let cur_d = disp.current_dvs[d];
    let t_end = *hor.horizon_time_min.last().unwrap_or(&hor.now_min);

    tokens.subcard_frame().show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(&dv.name).strong().color(tokens.accent_cases));
            ui.label(RichText::new(format!("(DV · {}) Now {:.2}", dv.units, cur_d)).small().monospace().color(tokens.text_secondary));
        });
        let hist_pts: PlotPoints = disp
            .hist_time_min
            .iter()
            .zip(disp.hist_dv.get(d).map(|v| v.as_slice()).unwrap_or(&[]).iter())
            .map(|(&t, &v)| [t, v])
            .collect();
        let fut_pts = PlotPoints::from(vec![[hor.now_min, cur_d], [t_end, cur_d]]);

        crate::ui::configure_plot(
            Plot::new((link_id, "dv_plot", d))
                .height(height)
                .link_axis(egui::Id::unique(link_id), [true, false])
                .x_axis_label("Time (min)"),
            unlock_zoom,
        )
        .show(ui, |plot_ui| {
            plot_ui.vline(VLine::new("", hor.now_min).color(tokens.text_muted.gamma_multiply(0.7)).width(1.1_f32));
            plot_ui.line(Line::new("DV Hold", fut_pts).color(tokens.accent_cases).style(LineStyle::dashed_dense()).width(1.6_f32));
            if disp.hist_time_min.len() > 1 {
                plot_ui.line(Line::new("Past DV", hist_pts).color(tokens.text_primary).width(2.0_f32));
            }
        });
    });
}

fn draw_cv_horizon_plot(
    ui: &mut egui::Ui,
    ctrl: &StudioController,
    disp: &SimDisplayCache,
    hor: &SimHorizonSnapshot,
    i: usize,
    height: f32,
    unlock_zoom: bool,
    link_id: &'static str,
    tokens: &ThemeTokens,
) {
    if i >= ctrl.master.cvs.len() || i >= hor.cv_closed_loop.len() || i >= disp.current_pvs.len() {
        return;
    }
    let cv = &ctrl.master.cvs[i];
    let cur_y = disp.current_pvs[i];
    let ss_y = hor.cv_ss_targets.get(i).copied().unwrap_or(cur_y);
    let end_cl = hor.cv_closed_loop[i].last().copied().unwrap_or(cur_y);
    let hi_act = is_limit_active(cv.rank, cv.ece_high) || is_limit_active(cv.rank, cv.dyn_ece_high);
    let lo_act = is_limit_active(cv.rank_low, cv.ece_low) || is_limit_active(cv.rank_low, cv.dyn_ece_low);

    tokens.subcard_frame().show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(&cv.name).strong().color(tokens.ok));
            if !cv.units.is_empty() {
                ui.label(RichText::new(format!("({})", cv.units)).small().color(tokens.text_muted));
            }
            if cv.is_integrating {
                ui.label(RichText::new("RAMP").size(9.5).strong().color(tokens.accent_master));
            }
            ui.label(
                RichText::new(format!("Now {:.3} · End {:.3} · SS {:.3}", cur_y, end_cl, ss_y))
                    .small()
                    .monospace()
                    .color(tokens.text_secondary),
            );
        });

        let hist_pts: PlotPoints = disp
            .hist_time_min
            .iter()
            .zip(disp.hist_cv.get(i).map(|v| v.as_slice()).unwrap_or(&[]).iter())
            .map(|(&t, &v)| [t, v])
            .collect();
        let ol_pts: PlotPoints = hor
            .horizon_time_min
            .iter()
            .zip(hor.cv_open_loop[i].iter())
            .map(|(&t, &v)| [t, v])
            .collect();
        let cl_pts: PlotPoints = hor
            .horizon_time_min
            .iter()
            .zip(hor.cv_closed_loop[i].iter())
            .map(|(&t, &v)| [t, v])
            .collect();
        let ss_pts: PlotPoints = PlotPoints::from(vec![
            [hor.now_min, ss_y],
            [*hor.horizon_time_min.last().unwrap_or(&hor.now_min), ss_y],
        ]);

        crate::ui::configure_plot(
            Plot::new((link_id, "cv_plot", i))
                .height(height)
                .link_axis(egui::Id::unique(link_id), [true, false])
                .x_axis_label("Time (min)"),
            unlock_zoom,
        )
        .show(ui, |plot_ui| {
            if hi_act {
                plot_ui.hline(HLine::new("", cv.high).color(tokens.danger.gamma_multiply(0.8)).style(LineStyle::dashed_loose()).width(1.1_f32));
            }
            if lo_act {
                plot_ui.hline(HLine::new("", cv.low).color(tokens.danger.gamma_multiply(0.8)).style(LineStyle::dashed_loose()).width(1.1_f32));
            }
            plot_ui.vline(VLine::new("", hor.now_min).color(tokens.text_muted.gamma_multiply(0.7)).width(1.1_f32));
            plot_ui.line(Line::new("SS Target", ss_pts).color(tokens.pink).style(LineStyle::dotted_dense()).width(1.5_f32));
            plot_ui.line(Line::new("Open-Loop Pred", ol_pts).color(tokens.info.gamma_multiply(0.85)).style(LineStyle::dashed_dense()).width(1.7_f32));
            plot_ui.line(Line::new("Closed-Loop Pred", cl_pts).color(tokens.ok).width(2.3_f32));
            if disp.hist_time_min.len() > 1 {
                plot_ui.line(Line::new("Past PV", hist_pts).color(tokens.text_primary).width(2.0_f32));
            }
        });
    });
}

fn draw_move_cell(ui: &mut egui::Ui, delta: f64, tokens: &ThemeTokens) {
    if delta > 1e-4 {
        ui.label(RichText::new(format!("+{:.4}", delta)).monospace().small().color(tokens.ok));
    } else if delta < -1e-4 {
        ui.label(RichText::new(format!("{:.4}", delta)).monospace().small().color(tokens.danger));
    } else {
        ui.label(RichText::new("0.0000").monospace().small().color(tokens.text_muted));
    }
}

fn draw_badge(ui: &mut egui::Ui, text: &str, bg: Color32, fg: Color32) {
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
