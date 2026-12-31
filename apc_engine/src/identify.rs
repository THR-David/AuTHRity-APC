// src/identify.rs
//! AuTHRity Identify (`OperatingMode = 3`):
//! MV-Bounded & Optional Seed-Model Constrained Multivariable Excitation Engine.
//!
//! Designed around two core industrial commissioning principles:
//! 1. **Per-MV Safe Test Envelopes (`[test_low, test_high]`)**: Every MV is strictly bounded
//!    inside its engineer-defined test box intersected with the live operator `[Low, High]`.
//! 2. **Opt-In CV Protection (`protect` + `[guard_low, guard_high]`)**: Normal production CV
//!    limits (especially tight Setpoints `Low == High`) are NEVER blindly enforced during a
//!    step test, avoiding MV collinearity and invalid combinations from rough seed models.
//!    - **Open-Loop Bounded (Default)**: Steps selected MVs cleanly within `[test_low, test_high]`
//!      with zero seed-model counter-moves; only explicitly protected CVs trigger the PV guard.
//!    - **Constrained (Seed Model)**: Routes seeded MVs through Stage-1/Stage-2 DMC enforcing
//!      ONLY explicitly protected CVs at their wide `[guard_low, guard_high]` bounds, with
//!      automatic early polarity reversal if a protected CV clips a step.

use crate::config::{
    CvIdentifyGuard, IdentifyConfig, IdentifyCvGuardAction, IdentifyStrategy, MvIdentifyConfig,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IdentifyMvStatus {
    pub mv_name: String,
    pub group: u32,
    pub enabled: bool,
    pub seeded: bool,
    pub state: String,
    pub base: f64,
    pub target: f64,
    pub test_low: f64,
    pub test_high: f64,
    pub amplitude: f64,
    pub steps_completed: u32,
    pub reversals_from_constraint: u32,
    pub next_switch_min: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IdentifyCvStatus {
    pub cv_name: String,
    pub protect: bool,
    pub guard_low: f64,
    pub guard_high: f64,
    pub tripped: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IdentifyStatusSnapshot {
    pub active: bool,
    pub completed: bool,
    pub strategy: IdentifyStrategy,
    pub elapsed_min: f64,
    pub duration_min: f64,
    pub remaining_min: f64,
    pub active_group: u32,
    pub cv_guard_active: bool,
    pub guard_reason: String,
    pub summary: String,
    pub mvs: Vec<IdentifyMvStatus>,
    pub cvs: Vec<IdentifyCvStatus>,
}

impl IdentifyStatusSnapshot {
    pub fn inactive(
        cfg: &IdentifyConfig,
        mv_names: &[String],
        cv_names: &[String],
        has_seed: &[bool],
    ) -> Self {
        let mvs = mv_names
            .iter()
            .enumerate()
            .map(|(i, name)| {
                let m = cfg.mvs.iter().find(|x| x.mv_name == *name);
                IdentifyMvStatus {
                    mv_name: name.clone(),
                    group: m.map(|x| x.group).unwrap_or(1),
                    enabled: m.map(|x| x.enabled).unwrap_or(true),
                    seeded: has_seed.get(i).copied().unwrap_or(false),
                    state: "Idle".to_string(),
                    base: 0.0,
                    target: 0.0,
                    test_low: m.and_then(|x| x.test_low).unwrap_or(0.0),
                    test_high: m.and_then(|x| x.test_high).unwrap_or(0.0),
                    amplitude: m.map(|x| x.amplitude).unwrap_or(0.0),
                    steps_completed: 0,
                    reversals_from_constraint: 0,
                    next_switch_min: 0.0,
                }
            })
            .collect();
        let cvs = cv_names
            .iter()
            .map(|name| {
                let c = cfg.cvs.iter().find(|x| x.cv_name == *name);
                IdentifyCvStatus {
                    cv_name: name.clone(),
                    protect: c.map(|x| x.protect).unwrap_or(false),
                    guard_low: c.map(|x| x.guard_low).unwrap_or(0.0),
                    guard_high: c.map(|x| x.guard_high).unwrap_or(0.0),
                    tripped: false,
                }
            })
            .collect();
        Self {
            active: false,
            completed: false,
            strategy: cfg.strategy,
            elapsed_min: 0.0,
            duration_min: cfg.duration_min,
            remaining_min: cfg.duration_min,
            active_group: cfg.active_group,
            cv_guard_active: false,
            guard_reason: String::new(),
            summary: "Idle".to_string(),
            mvs,
            cvs,
        }
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| "{\"active\":false}".to_string())
    }
}

/// Output of one `IdentifyEngine::prepare_scan(...)` tick before solving DMC.
#[derive(Debug, Clone)]
pub struct IdentifyScanPlan {
    pub strategy: IdentifyStrategy,
    /// Per-MV effective bounds intersected with operator `[Low, High]` and `[test_low, test_high]`.
    pub eff_mv_low: Vec<f64>,
    pub eff_mv_high: Vec<f64>,
    /// Per-CV protection mask (`true` ONLY for explicitly protected CVs).
    pub protected_cv_mask: Vec<bool>,
    /// Per-CV wide guard bounds (`[guard_low, guard_high]`) used in Constrained mode.
    pub eff_cv_low: Vec<f64>,
    pub eff_cv_high: Vec<f64>,
    /// Per-MV Stage-1 excitation target overrides for seeded MVs in Constrained mode.
    pub dmc_target_overrides: Vec<Option<f64>>,
    /// Stage-1 tracking weight for excited MVs in Constrained mode.
    pub excitation_weight: f64,
    /// Direct rate-limited MV target for Open-Loop Bounded mode (or cold-start unmodeled MVs).
    pub direct_targets: Vec<Option<f64>>,
    /// True when `duration_min` has elapsed and the controller should drop to `OPEN LOOP (1)`.
    pub completed: bool,
    /// True when any explicitly protected CV PV is outside `[guard_low, guard_high]`.
    #[allow(dead_code)]
    pub cv_guard_active: bool,
}

#[derive(Debug, Clone)]
struct MvIdentifyRuntime {
    /// Signed excitation level: typically `+1.0`, `-1.0`, `+0.5`, `-0.5`, or `0.0` (idle/base).
    level: f64,
    /// Last non-zero sign (+1.0 or -1.0) so we alternate cleanly.
    last_sign: f64,
    /// Seconds elapsed since last level transition.
    hold_elapsed_sec: f64,
    /// Consecutive scans where Stage-1 clipped away from the requested excitation target.
    blocked_scans: u32,
    steps_completed: u32,
    reversals_from_constraint: u32,
    /// Deterministic splitmix64 PRNG state (seeded uniquely per MV index).
    rng_state: u64,
    last_state_label: String,
    last_requested_target: f64,
    last_eff_low: f64,
    last_eff_high: f64,
}

impl MvIdentifyRuntime {
    fn new(mv_idx: usize) -> Self {
        let seed = 0x9E37_79B9_7F4A_7C15_u64
            ^ ((mv_idx as u64).wrapping_add(1).wrapping_mul(0xBF58_476D_1CE4_E5B9));
        Self {
            level: 0.0,
            last_sign: if mv_idx % 2 == 0 { -1.0 } else { 1.0 },
            hold_elapsed_sec: 0.0,
            blocked_scans: 0,
            steps_completed: 0,
            reversals_from_constraint: 0,
            rng_state: seed,
            last_state_label: "Idle".to_string(),
            last_requested_target: 0.0,
            last_eff_low: 0.0,
            last_eff_high: 0.0,
        }
    }

    /// Uniform pseudo-random value in `[0.0, 1.0)` (zero external RNG crate dependency).
    fn next_u01(&mut self) -> f64 {
        self.rng_state = self.rng_state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.rng_state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        ((z >> 11) as f64) * (1.0 / ((1_u64 << 53) as f64))
    }
}

pub struct IdentifyEngine {
    config: IdentifyConfig,
    mv_names: Vec<String>,
    cv_names: Vec<String>,
    has_seed_model: Vec<bool>,
    active: bool,
    completed: bool,
    elapsed_sec: f64,
    scan_index: u64,
    last_global_switch_scan: Option<u64>,
    base_mvs: Vec<f64>,
    runtimes: Vec<MvIdentifyRuntime>,
    cv_guard_active: bool,
    cv_tripped_flags: Vec<bool>,
    guard_reason: String,
}

impl IdentifyEngine {
    /// Detect which MVs have a non-zero seed step-response model across any CV.
    pub fn detect_seed_models(step_coefficients: &[Vec<Vec<f64>>], num_mv: usize) -> Vec<bool> {
        let mut has_seed = vec![false; num_mv];
        for cv_curves in step_coefficients {
            for (mv_i, curve) in cv_curves.iter().enumerate().take(num_mv) {
                if curve.iter().any(|&v| v.is_finite() && v.abs() > 1e-9) {
                    has_seed[mv_i] = true;
                }
            }
        }
        has_seed
    }

    pub fn new(
        config: IdentifyConfig,
        mv_specs: &[(String, f64, f64, f64)],
        cv_specs: &[(String, f64, f64, f64, f64)],
        has_seed_model: Vec<bool>,
    ) -> Self {
        let normalized = config.normalized_for_vars(mv_specs, cv_specs);
        let mv_names: Vec<String> = mv_specs.iter().map(|(n, _, _, _)| n.clone()).collect();
        let cv_names: Vec<String> = cv_specs.iter().map(|(n, _, _, _, _)| n.clone()).collect();
        let num_mv = mv_names.len();
        let num_cv = cv_names.len();
        let mut seed_flags = has_seed_model;
        seed_flags.resize(num_mv, false);
        let runtimes = (0..num_mv).map(MvIdentifyRuntime::new).collect();
        Self {
            config: normalized,
            mv_names,
            cv_names,
            has_seed_model: seed_flags,
            active: false,
            completed: false,
            elapsed_sec: 0.0,
            scan_index: 0,
            last_global_switch_scan: None,
            base_mvs: vec![0.0; num_mv],
            runtimes,
            cv_guard_active: false,
            cv_tripped_flags: vec![false; num_cv],
            guard_reason: String::new(),
        }
    }

    pub fn config(&self) -> &IdentifyConfig {
        &self.config
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    /// Update configuration live (e.g. from OPC UA `<Ctrl>:IdentifyConfig` JSON written by HMI).
    pub fn update_config(
        &mut self,
        new_cfg: IdentifyConfig,
        mv_specs: &[(String, f64, f64, f64)],
        cv_specs: &[(String, f64, f64, f64, f64)],
    ) {
        self.config = new_cfg.normalized_for_vars(mv_specs, cv_specs);
    }

    /// Start a fresh Identify session anchored around the current live MV setpoints.
    pub fn start(&mut self, current_mvs: &[f64]) {
        self.active = true;
        self.completed = false;
        self.elapsed_sec = 0.0;
        self.scan_index = 0;
        self.last_global_switch_scan = None;
        self.cv_guard_active = false;
        self.cv_tripped_flags.fill(false);
        self.guard_reason.clear();
        self.base_mvs = current_mvs.to_vec();
        self.base_mvs.resize(self.mv_names.len(), 0.0);
        for (i, rt) in self.runtimes.iter_mut().enumerate() {
            *rt = MvIdentifyRuntime::new(i);
            rt.last_requested_target = self.base_mvs[i];
            rt.last_state_label = "Armed".to_string();
        }
    }

    /// Stop Identify session (called when exiting Mode 3 or on interlock/watchdog shed).
    pub fn stop(&mut self) {
        self.active = false;
        self.cv_guard_active = false;
        self.cv_tripped_flags.fill(false);
        self.guard_reason.clear();
        for rt in &mut self.runtimes {
            rt.level = 0.0;
            rt.blocked_scans = 0;
            rt.last_state_label = "Idle".to_string();
        }
    }

    fn mv_cfg(&self, mv_i: usize) -> Option<&MvIdentifyConfig> {
        let name = self.mv_names.get(mv_i)?;
        self.config.mvs.iter().find(|m| m.mv_name == *name)
    }

    fn cv_cfg(&self, cv_i: usize) -> Option<&CvIdentifyGuard> {
        let name = self.cv_names.get(cv_i)?;
        self.config.cvs.iter().find(|c| c.cv_name == *name)
    }

    fn mv_selected_for_group(&self, cfg: &MvIdentifyConfig) -> bool {
        cfg.enabled
            && cfg.amplitude > 1e-9
            && (self.config.active_group == 0 || cfg.group == self.config.active_group)
    }

    fn effective_mv_bounds(&self, mv_i: usize, op_low: f64, op_high: f64) -> (f64, f64) {
        let (lo_op, hi_op) = if op_low <= op_high {
            (op_low, op_high)
        } else {
            (op_high, op_low)
        };
        if let Some(mcfg) = self.mv_cfg(mv_i) {
            let t_lo = mcfg.test_low.filter(|v| v.is_finite()).unwrap_or(lo_op);
            let t_hi = mcfg.test_high.filter(|v| v.is_finite()).unwrap_or(hi_op);
            let (t_lo, t_hi) = if t_lo <= t_hi { (t_lo, t_hi) } else { (t_hi, t_lo) };
            let eff_lo = lo_op.max(t_lo).min(hi_op);
            let eff_hi = hi_op.min(t_hi).max(eff_lo);
            (eff_lo, eff_hi)
        } else {
            (lo_op, hi_op)
        }
    }

    fn pick_next_level(&mut self, mv_i: usize, force_flip: bool) -> f64 {
        let multi = self.config.multi_level;
        let rt = &mut self.runtimes[mv_i];
        let next_sign = if force_flip || rt.level.abs() < 1e-9 {
            -rt.last_sign
        } else {
            -rt.level.signum()
        };
        rt.last_sign = next_sign;
        let mag = if multi {
            if rt.next_u01() < 0.70 { 1.0 } else { 0.5 }
        } else {
            1.0
        };
        next_sign * mag
    }

    /// Advance the Identify state machine by one scan (`sample_time_sec`) and compute
    /// effective per-MV `[eff_low, eff_high]`, opt-in protected CV guard bounds, and
    /// either direct rate-limited targets (`OpenLoopBounded` / cold-start MVs) or Stage-1
    /// constrained excitation targets (`ConstrainedSeedModel`).
    #[allow(clippy::too_many_arguments)]
    pub fn prepare_scan(
        &mut self,
        sample_time_sec: f64,
        current_mvs: &[f64],
        mv_low: &[f64],
        mv_high: &[f64],
        mv_available: &[bool],
        cv_pvs: &[f64],
        cv_low: &[f64],
        cv_high: &[f64],
    ) -> IdentifyScanPlan {
        let num_mv = self.mv_names.len();
        let num_cv = self.cv_names.len();
        if !self.active {
            self.start(current_mvs);
        }

        let dt = sample_time_sec.max(0.1);
        let duration_sec = (self.config.duration_min * 60.0).max(dt);

        // Compute per-MV effective test bounds intersected with live operator [Low, High]
        let mut eff_mv_low = Vec::with_capacity(num_mv);
        let mut eff_mv_high = Vec::with_capacity(num_mv);
        for mv_i in 0..num_mv {
            let op_lo = mv_low.get(mv_i).copied().unwrap_or(f64::NEG_INFINITY);
            let op_hi = mv_high.get(mv_i).copied().unwrap_or(f64::INFINITY);
            let (elo, ehi) = self.effective_mv_bounds(mv_i, op_lo, op_hi);
            eff_mv_low.push(elo);
            eff_mv_high.push(ehi);
            self.runtimes[mv_i].last_eff_low = elo;
            self.runtimes[mv_i].last_eff_high = ehi;
        }

        // Compute opt-in CV protection mask & wide guard bounds (unchecked CVs are NEVER enforced!)
        let mut protected_cv_mask = Vec::with_capacity(num_cv);
        let mut eff_cv_low = Vec::with_capacity(num_cv);
        let mut eff_cv_high = Vec::with_capacity(num_cv);
        let mut tripped_reasons: Vec<String> = Vec::new();
        self.cv_tripped_flags.resize(num_cv, false);

        for cv_i in 0..num_cv {
            let op_lo = cv_low.get(cv_i).copied().unwrap_or(f64::NEG_INFINITY);
            let op_hi = cv_high.get(cv_i).copied().unwrap_or(f64::INFINITY);
            if let Some(ccfg) = self.cv_cfg(cv_i) {
                let (glo, ghi) = if ccfg.guard_low <= ccfg.guard_high {
                    (ccfg.guard_low, ccfg.guard_high)
                } else {
                    (ccfg.guard_high, ccfg.guard_low)
                };
                protected_cv_mask.push(ccfg.protect);
                eff_cv_low.push(glo);
                eff_cv_high.push(ghi);
                if ccfg.protect {
                    let pv = cv_pvs.get(cv_i).copied().unwrap_or(0.5 * (glo + ghi));
                    if pv < glo {
                        self.cv_tripped_flags[cv_i] = true;
                        tripped_reasons.push(format!("{} < {:.2}", self.cv_names[cv_i], glo));
                    } else if pv > ghi {
                        self.cv_tripped_flags[cv_i] = true;
                        tripped_reasons.push(format!("{} > {:.2}", self.cv_names[cv_i], ghi));
                    } else {
                        self.cv_tripped_flags[cv_i] = false;
                    }
                } else {
                    self.cv_tripped_flags[cv_i] = false;
                }
            } else {
                protected_cv_mask.push(false);
                eff_cv_low.push(op_lo);
                eff_cv_high.push(op_hi);
                self.cv_tripped_flags[cv_i] = false;
            }
        }

        let any_protected_cv_tripped = !tripped_reasons.is_empty();
        self.cv_guard_active = any_protected_cv_tripped;
        self.guard_reason = tripped_reasons.join(", ");

        // Check session completion
        if self.elapsed_sec >= duration_sec {
            self.completed = true;
            self.stop();
            return IdentifyScanPlan {
                strategy: self.config.strategy,
                eff_mv_low,
                eff_mv_high,
                protected_cv_mask,
                eff_cv_low,
                eff_cv_high,
                dmc_target_overrides: vec![None; num_mv],
                excitation_weight: self.config.excitation_weight,
                direct_targets: vec![None; num_mv],
                completed: true,
                cv_guard_active: false,
            };
        }

        self.scan_index += 1;
        self.elapsed_sec += dt;

        let min_stagger = self.config.min_stagger_scans as u64;
        let can_global_switch = |last_sw: Option<u64>, cur_scan: u64| -> bool {
            match last_sw {
                None => true,
                Some(prev) => cur_scan.saturating_sub(prev) >= min_stagger,
            }
        };

        let mut dmc_target_overrides = vec![None; num_mv];
        let mut direct_targets = vec![None; num_mv];

        for mv_i in 0..num_mv {
            let avail = mv_available.get(mv_i).copied().unwrap_or(false);
            let mv_cfg = self.mv_cfg(mv_i).cloned();
            let Some(mcfg) = mv_cfg else {
                self.runtimes[mv_i].last_state_label = "No Config".to_string();
                continue;
            };

            let lo = eff_mv_low[mv_i];
            let hi = eff_mv_high[mv_i];
            let u_cur = current_mvs.get(mv_i).copied().unwrap_or(self.base_mvs[mv_i]);

            if !self.mv_selected_for_group(&mcfg) {
                self.runtimes[mv_i].level = 0.0;
                self.runtimes[mv_i].blocked_scans = 0;
                self.runtimes[mv_i].last_requested_target = u_cur.clamp(lo, hi);
                self.runtimes[mv_i].last_state_label = if !mcfg.enabled || mcfg.amplitude <= 1e-9 {
                    "Excluded".to_string()
                } else {
                    format!("Group {} (Wait)", mcfg.group)
                };
                continue;
            }

            if !avail {
                self.runtimes[mv_i].blocked_scans = 0;
                self.runtimes[mv_i].last_state_label = "Unavailable".to_string();
                continue;
            }

            let seeded = self.has_seed_model.get(mv_i).copied().unwrap_or(false);
            let use_dmc = self.config.strategy == IdentifyStrategy::ConstrainedSeedModel && seeded;
            let base = self.base_mvs[mv_i].clamp(lo, hi);

            // Safety PV guard for Open-Loop Bounded mode (or unmodeled MVs in Constrained mode)
            if !use_dmc && any_protected_cv_tripped {
                match self.config.cv_guard_action {
                    IdentifyCvGuardAction::Hold => {
                        let hold_val = u_cur.clamp(lo, hi);
                        direct_targets[mv_i] = Some(hold_val);
                        self.runtimes[mv_i].last_requested_target = hold_val;
                        self.runtimes[mv_i].last_state_label = "CV Guard Hold".to_string();
                    }
                    IdentifyCvGuardAction::RevertToBase => {
                        direct_targets[mv_i] = Some(base);
                        self.runtimes[mv_i].level = 0.0;
                        self.runtimes[mv_i].last_requested_target = base;
                        self.runtimes[mv_i].last_state_label = "CV Guard Revert".to_string();
                    }
                }
                continue;
            }

            let min_hold_sec = (mcfg.min_hold_min * 60.0).max(dt);
            let max_hold_sec = (mcfg.max_hold_min * 60.0).max(min_hold_sec);

            let needs_initial_step = self.runtimes[mv_i].level.abs() < 1e-9;
            let force_max_hold = self.runtimes[mv_i].hold_elapsed_sec >= max_hold_sec;
            let eligible_random = self.runtimes[mv_i].hold_elapsed_sec >= min_hold_sec;

            let mut should_switch = false;
            if can_global_switch(self.last_global_switch_scan, self.scan_index) {
                if needs_initial_step || force_max_hold {
                    should_switch = true;
                } else if eligible_random {
                    let window_scans = ((max_hold_sec - min_hold_sec) / dt).max(1.0);
                    let p_scan = (mcfg.switch_prob / window_scans.sqrt()).clamp(0.02, mcfg.switch_prob);
                    if self.runtimes[mv_i].next_u01() < p_scan {
                        should_switch = true;
                    }
                }
            }

            if should_switch {
                let mut new_level = self.pick_next_level(mv_i, false);
                // If target would be pinned immediately at [test_low, test_high] with minimal travel, flip polarity!
                let cand = (base + new_level * mcfg.amplitude).clamp(lo, hi);
                if (cand - u_cur).abs() < 0.1 * mcfg.amplitude {
                    let alt_level = -new_level;
                    let alt_cand = (base + alt_level * mcfg.amplitude).clamp(lo, hi);
                    if (alt_cand - u_cur).abs() > (cand - u_cur).abs() {
                        new_level = alt_level;
                        self.runtimes[mv_i].last_sign = new_level.signum();
                    }
                }
                self.runtimes[mv_i].level = new_level;
                self.runtimes[mv_i].hold_elapsed_sec = 0.0;
                self.runtimes[mv_i].blocked_scans = 0;
                self.runtimes[mv_i].steps_completed += 1;
                self.last_global_switch_scan = Some(self.scan_index);
            } else if self.runtimes[mv_i].level.abs() > 1e-9 {
                self.runtimes[mv_i].hold_elapsed_sec += dt;
            }

            let level = self.runtimes[mv_i].level;
            let req_target = (base + level * mcfg.amplitude).clamp(lo, hi);
            self.runtimes[mv_i].last_requested_target = req_target;

            if level.abs() < 1e-9 {
                self.runtimes[mv_i].last_state_label = "Stagger Wait".to_string();
                if use_dmc {
                    dmc_target_overrides[mv_i] = Some(base);
                } else {
                    direct_targets[mv_i] = Some(base);
                }
            } else {
                let label = if level > 0.75 {
                    "+A".to_string()
                } else if level > 0.0 {
                    "+0.5A".to_string()
                } else if level < -0.75 {
                    "-A".to_string()
                } else {
                    "-0.5A".to_string()
                };
                self.runtimes[mv_i].last_state_label = if use_dmc {
                    label
                } else if self.config.strategy == IdentifyStrategy::OpenLoopBounded {
                    format!("{} (OL)", label)
                } else {
                    format!("{} (Cold)", label)
                };
                if use_dmc {
                    dmc_target_overrides[mv_i] = Some(req_target);
                } else {
                    direct_targets[mv_i] = Some(req_target);
                }
            }
        }

        IdentifyScanPlan {
            strategy: self.config.strategy,
            eff_mv_low,
            eff_mv_high,
            protected_cv_mask,
            eff_cv_low,
            eff_cv_high,
            dmc_target_overrides,
            excitation_weight: self.config.excitation_weight,
            direct_targets,
            completed: false,
            cv_guard_active: any_protected_cv_tripped,
        }
    }

    /// Inspect Stage-1 steady-state MV targets after DMC solves (Constrained mode only):
    /// if an excited MV's requested direction was clipped by a protected CV for
    /// `blocked_reversal_scans` consecutive scans, automatically flip polarity early!
    pub fn post_solve_feedback(
        &mut self,
        mv_ss_targets: &[f64],
        current_mvs: &[f64],
        eff_mv_low: &[f64],
        eff_mv_high: &[f64],
    ) {
        if !self.active || self.config.strategy != IdentifyStrategy::ConstrainedSeedModel {
            return;
        }
        let threshold_scans = self.config.blocked_reversal_scans.max(1);
        let num_mv = self.mv_names.len();

        for mv_i in 0..num_mv {
            if !self.has_seed_model.get(mv_i).copied().unwrap_or(false) {
                continue;
            }
            let level = self.runtimes[mv_i].level;
            if level.abs() < 1e-9 {
                continue;
            }
            let Some(mcfg) = self.mv_cfg(mv_i).cloned() else {
                continue;
            };
            if !self.mv_selected_for_group(&mcfg) {
                continue;
            }

            let lo = eff_mv_low.get(mv_i).copied().unwrap_or(f64::NEG_INFINITY);
            let hi = eff_mv_high.get(mv_i).copied().unwrap_or(f64::INFINITY);
            let base = self.base_mvs[mv_i].clamp(lo, hi);
            let req_target = self.runtimes[mv_i].last_requested_target;
            let ss_target = mv_ss_targets
                .get(mv_i)
                .copied()
                .unwrap_or_else(|| current_mvs.get(mv_i).copied().unwrap_or(base));

            let req_offset = req_target - base;
            let achieved_offset = ss_target - base;
            let is_blocked = req_offset.abs() > 1e-6
                && ((achieved_offset * req_offset.signum()) < 0.35 * req_offset.abs());

            if is_blocked {
                self.runtimes[mv_i].blocked_scans += 1;
                if self.runtimes[mv_i].blocked_scans >= threshold_scans {
                    let flipped_level = -level;
                    self.runtimes[mv_i].level = flipped_level;
                    self.runtimes[mv_i].last_sign = flipped_level.signum();
                    self.runtimes[mv_i].hold_elapsed_sec = 0.0;
                    self.runtimes[mv_i].blocked_scans = 0;
                    self.runtimes[mv_i].reversals_from_constraint += 1;
                    self.runtimes[mv_i].steps_completed += 1;
                    self.runtimes[mv_i].last_state_label = "Reversed (CV Limit)".to_string();
                } else {
                    self.runtimes[mv_i].last_state_label = "CV Clipped".to_string();
                }
            } else {
                self.runtimes[mv_i].blocked_scans = 0;
            }
        }
    }

    /// Build a live status snapshot for publishing to OPC UA `<Ctrl>:IdentifyStatus`.
    pub fn status_snapshot(&self) -> IdentifyStatusSnapshot {
        if !self.active && !self.completed {
            return IdentifyStatusSnapshot::inactive(
                &self.config,
                &self.mv_names,
                &self.cv_names,
                &self.has_seed_model,
            );
        }
        let elapsed_min = self.elapsed_sec / 60.0;
        let duration_min = self.config.duration_min;
        let remaining_min = (duration_min - elapsed_min).max(0.0);

        let mut active_mvs = 0usize;
        let mut total_steps = 0u32;
        let mut total_reversals = 0u32;
        let mvs: Vec<IdentifyMvStatus> = self
            .mv_names
            .iter()
            .enumerate()
            .map(|(i, name)| {
                let mcfg = self.mv_cfg(i);
                let rt = &self.runtimes[i];
                let enabled = mcfg.map(|m| m.enabled).unwrap_or(false);
                let group = mcfg.map(|m| m.group).unwrap_or(1);
                let amp = mcfg.map(|m| m.amplitude).unwrap_or(0.0);
                let min_hold = mcfg.map(|m| m.min_hold_min).unwrap_or(15.0);
                if mcfg.is_some_and(|m| self.mv_selected_for_group(m)) {
                    active_mvs += 1;
                }
                total_steps += rt.steps_completed;
                total_reversals += rt.reversals_from_constraint;
                let next_switch_min = (min_hold - rt.hold_elapsed_sec / 60.0).max(0.0);
                IdentifyMvStatus {
                    mv_name: name.clone(),
                    group,
                    enabled,
                    seeded: self.has_seed_model.get(i).copied().unwrap_or(false),
                    state: rt.last_state_label.clone(),
                    base: self.base_mvs.get(i).copied().unwrap_or(0.0),
                    target: rt.last_requested_target,
                    test_low: rt.last_eff_low,
                    test_high: rt.last_eff_high,
                    amplitude: amp,
                    steps_completed: rt.steps_completed,
                    reversals_from_constraint: rt.reversals_from_constraint,
                    next_switch_min,
                }
            })
            .collect();

        let cvs: Vec<IdentifyCvStatus> = self
            .cv_names
            .iter()
            .enumerate()
            .map(|(i, name)| {
                let ccfg = self.cv_cfg(i);
                IdentifyCvStatus {
                    cv_name: name.clone(),
                    protect: ccfg.map(|c| c.protect).unwrap_or(false),
                    guard_low: ccfg.map(|c| c.guard_low).unwrap_or(0.0),
                    guard_high: ccfg.map(|c| c.guard_high).unwrap_or(0.0),
                    tripped: self.cv_tripped_flags.get(i).copied().unwrap_or(false),
                }
            })
            .collect();

        let grp_str = if self.config.active_group == 0 {
            "All Groups".to_string()
        } else {
            format!("Group {}", self.config.active_group)
        };
        let strat_str = match self.config.strategy {
            IdentifyStrategy::OpenLoopBounded => "Open-Loop",
            IdentifyStrategy::ConstrainedSeedModel => "Constrained",
        };
        let summary = if self.completed {
            format!("Completed ({} steps, {} CV reversals)", total_steps, total_reversals)
        } else if self.cv_guard_active {
            format!("Identify Guard Active ({})", self.guard_reason)
        } else {
            format!(
                "Identify {} ({}, {} MVs, {} steps, {:.1}/{:.0} min)",
                strat_str, grp_str, active_mvs, total_steps, elapsed_min, duration_min
            )
        };

        IdentifyStatusSnapshot {
            active: self.active,
            completed: self.completed,
            strategy: self.config.strategy,
            elapsed_min,
            duration_min,
            remaining_min,
            active_group: self.config.active_group,
            cv_guard_active: self.cv_guard_active,
            guard_reason: self.guard_reason.clone(),
            summary,
            mvs,
            cvs,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_mv_specs() -> Vec<(String, f64, f64, f64)> {
        vec![
            ("MV1".to_string(), 0.0, 100.0, 5.0),
            ("MV2".to_string(), 0.0, 100.0, 5.0),
        ]
    }

    fn test_cv_specs() -> Vec<(String, f64, f64, f64, f64)> {
        vec![
            ("CV1".to_string(), 50.0, 50.0, 0.0, 100.0), // Setpoint CV!
            ("CV2".to_string(), 20.0, 80.0, 0.0, 100.0),
        ]
    }

    #[test]
    fn per_mv_test_bounds_strictly_clamp_excitation_and_flip_at_ceiling() {
        let mut cfg = IdentifyConfig::default();
        cfg.strategy = IdentifyStrategy::OpenLoopBounded;
        cfg.multi_level = false;
        cfg.mvs = vec![MvIdentifyConfig {
            mv_name: "MV1".into(),
            enabled: true,
            group: 1,
            test_low: Some(42.0),
            test_high: Some(50.0), // Already at test_high ceiling!
            amplitude: 5.0,
            min_hold_min: 10.0,
            max_hold_min: 30.0,
            switch_prob: 0.5,
        }];

        let specs = vec![("MV1".to_string(), 0.0, 100.0, 5.0)];
        let mut eng = IdentifyEngine::new(cfg, &specs, &test_cv_specs(), vec![true]);
        eng.start(&[50.0]);

        let p1 = eng.prepare_scan(
            60.0,
            &[50.0],
            &[0.0],
            &[100.0],
            &[true],
            &[50.0, 50.0],
            &[50.0, 20.0],
            &[50.0, 80.0],
        );
        assert_eq!(p1.eff_mv_low[0], 42.0);
        assert_eq!(p1.eff_mv_high[0], 50.0);
        // Because current SP == test_high (50.0), +5 has zero headroom so Identify flips downward to 45.0!
        let target = p1.direct_targets[0].unwrap();
        assert!(
            target >= 42.0 && target <= 46.0,
            "Expected downward step inside [42, 50], got {}",
            target
        );
    }

    #[test]
    fn open_loop_bounded_ignores_unchecked_cvs_and_guards_checked_cvs() {
        let mut cfg = IdentifyConfig::default();
        cfg.strategy = IdentifyStrategy::OpenLoopBounded;
        cfg.cv_guard_action = IdentifyCvGuardAction::RevertToBase;
        cfg.cvs = vec![
            CvIdentifyGuard {
                cv_name: "CV1".into(),
                protect: false, // Unchecked setpoint CV — must NOT block stepping even if PV != 50!
                guard_low: 48.0,
                guard_high: 52.0,
            },
            CvIdentifyGuard {
                cv_name: "CV2".into(),
                protect: true, // Protected critical CV (e.g. Drum Level)
                guard_low: 25.0,
                guard_high: 75.0,
            },
        ];

        let specs = vec![("MV1".to_string(), 0.0, 100.0, 5.0)];
        let mut eng = IdentifyEngine::new(cfg, &specs, &test_cv_specs(), vec![true]);
        eng.start(&[50.0]);

        // CV1 is way outside its normal [50, 50] and [48, 52], but protect=false -> stepping proceeds!
        let p1 = eng.prepare_scan(
            60.0,
            &[50.0],
            &[0.0],
            &[100.0],
            &[true],
            &[65.0, 50.0],
            &[50.0, 20.0],
            &[50.0, 80.0],
        );
        assert!(!p1.cv_guard_active);
        assert!(!p1.protected_cv_mask[0]);
        assert!(p1.protected_cv_mask[1]);
        assert!((p1.direct_targets[0].unwrap() - 50.0).abs() > 0.1);

        // Now protected CV2 crosses guard_high (78.0 > 75.0) -> RevertToBase commands 50.0!
        let p2 = eng.prepare_scan(
            60.0,
            &[53.0],
            &[0.0],
            &[100.0],
            &[true],
            &[65.0, 78.0],
            &[50.0, 20.0],
            &[50.0, 80.0],
        );
        assert!(p2.cv_guard_active);
        assert!((p2.direct_targets[0].unwrap() - 50.0).abs() < 1e-9);
    }

    #[test]
    fn constrained_mode_staggers_and_reverses_when_clipped() {
        let mut cfg = IdentifyConfig::default();
        cfg.strategy = IdentifyStrategy::ConstrainedSeedModel;
        cfg.min_stagger_scans = 3;
        cfg.blocked_reversal_scans = 2;
        cfg.multi_level = false;
        cfg.mvs = vec![
            MvIdentifyConfig {
                mv_name: "MV1".into(),
                enabled: true,
                group: 1,
                test_low: Some(30.0),
                test_high: Some(70.0),
                amplitude: 5.0,
                min_hold_min: 30.0,
                max_hold_min: 60.0,
                switch_prob: 0.5,
            },
            MvIdentifyConfig {
                mv_name: "MV2".into(),
                enabled: true,
                group: 1,
                test_low: Some(30.0),
                test_high: Some(70.0),
                amplitude: 4.0,
                min_hold_min: 30.0,
                max_hold_min: 60.0,
                switch_prob: 0.5,
            },
        ];

        let mut eng = IdentifyEngine::new(cfg, &test_mv_specs(), &test_cv_specs(), vec![true, true]);
        eng.start(&[50.0, 50.0]);

        // Scan 1: MV1 steps, MV2 stagger-waits at base
        let p1 = eng.prepare_scan(
            60.0,
            &[50.0, 50.0],
            &[0.0, 0.0],
            &[100.0, 100.0],
            &[true, true],
            &[50.0, 50.0],
            &[50.0, 20.0],
            &[50.0, 80.0],
        );
        let init_dir = (p1.dmc_target_overrides[0].unwrap() - 50.0).signum();
        assert!((p1.dmc_target_overrides[1].unwrap() - 50.0).abs() < 1e-9);

        // Simulate Stage-1 clipping MV1 to 50.0 for 2 scans -> early reversal!
        eng.post_solve_feedback(&[50.0, 50.0], &[50.0, 50.0], &p1.eff_mv_low, &p1.eff_mv_high);
        let p2 = eng.prepare_scan(
            60.0,
            &[50.0, 50.0],
            &[0.0, 0.0],
            &[100.0, 100.0],
            &[true, true],
            &[50.0, 50.0],
            &[50.0, 20.0],
            &[50.0, 80.0],
        );
        eng.post_solve_feedback(&[50.0, 50.0], &[50.0, 50.0], &p2.eff_mv_low, &p2.eff_mv_high);
        assert_eq!(eng.status_snapshot().mvs[0].reversals_from_constraint, 1);

        let p3 = eng.prepare_scan(
            60.0,
            &[50.0, 50.0],
            &[0.0, 0.0],
            &[100.0, 100.0],
            &[true, true],
            &[50.0, 50.0],
            &[50.0, 20.0],
            &[50.0, 80.0],
        );
        let new_dir = (p3.dmc_target_overrides[0].unwrap() - 50.0).signum();
        assert_eq!(new_dir, -init_dir);
    }

    #[test]
    fn duration_expiry_auto_completes_session() {
        let mut cfg = IdentifyConfig::default();
        cfg.duration_min = 2.0;
        let specs = vec![("MV1".to_string(), 0.0, 100.0, 5.0)];
        let mut eng = IdentifyEngine::new(cfg, &specs, &test_cv_specs(), vec![true]);
        eng.start(&[50.0]);

        let p1 = eng.prepare_scan(60.0, &[50.0], &[0.0], &[100.0], &[true], &[50.0, 50.0], &[50.0, 20.0], &[50.0, 80.0]);
        assert!(!p1.completed);
        let p2 = eng.prepare_scan(60.0, &[50.0], &[0.0], &[100.0], &[true], &[50.0, 50.0], &[50.0, 20.0], &[50.0, 80.0]);
        assert!(!p2.completed);
        let p3 = eng.prepare_scan(60.0, &[50.0], &[0.0], &[100.0], &[true], &[50.0, 50.0], &[50.0, 20.0], &[50.0, 80.0]);
        assert!(p3.completed);
        assert!(!eng.is_active());
    }
}
