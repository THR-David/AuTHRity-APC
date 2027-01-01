// src/config.rs
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::BufReader;
use anyhow::{Context, Result};

/// Optional explicit OPC UA system/diagnostic node IDs (falls back to `<name>:<Node>` when omitted).
#[derive(Debug, Deserialize, Serialize, Clone, Default)]
pub struct SystemNodes {
    #[serde(default)]
    pub namespace: Option<String>,
    #[serde(default)]
    pub operating_mode: Option<String>,
    #[serde(default)]
    pub heartbeat: Option<String>,
    #[serde(default)]
    pub controller_status: Option<String>,
    #[serde(default)]
    pub why_off: Option<String>,
    #[serde(default)]
    pub last_run_time: Option<String>,
    #[serde(default)]
    pub execution_time_ms: Option<String>,
    #[serde(default)]
    pub next_run: Option<String>,
    #[serde(default)]
    pub solver_status: Option<String>,
    #[serde(default)]
    pub feasible: Option<String>,
    #[serde(default)]
    pub active_constraints: Option<String>,
    #[serde(default)]
    pub robustness: Option<String>,
    #[serde(default)]
    pub objective_function: Option<String>,
    #[serde(default)]
    pub save_configuration: Option<String>,
    #[serde(default)]
    pub configuration_status: Option<String>,
    #[serde(default)]
    pub prediction_horizon: Option<String>,
    #[serde(default)]
    pub control_horizon: Option<String>,
    #[serde(default)]
    pub sample_time: Option<String>,
    #[serde(default)]
    pub active_interlocks: Option<String>,
    #[serde(default)]
    pub interlock_status: Option<String>,
    #[serde(default)]
    pub reset_interlocks: Option<String>,
    #[serde(default)]
    pub identify_status: Option<String>,
    #[serde(default)]
    pub identify_config: Option<String>,
    #[serde(default)]
    pub calc_status: Option<String>,
    #[serde(default)]
    pub calc_config: Option<String>,
}

// --- PHASE-0 INTERLOCKS & EXTERNAL PERMISSIVE TAGS ---

fn default_permissive_initial() -> f64 {
    1.0
}

/// Optional read-only external OPC UA tag (outside CV/MV/DV) used by Phase-0 Interlocks
/// (e.g. `UNIT_APC_PERM`, `GC_CAL_ACTIVE`, `UNIT_MODE`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PermissiveTag {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub node_id: String,
    #[serde(default = "default_permissive_initial")]
    pub initial_value: f64,
}

impl PermissiveTag {
    pub fn effective_node_id(&self) -> String {
        if self.node_id.trim().is_empty() {
            format!("{}:PV", self.name.trim())
        } else {
            self.node_id.trim().to_string()
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum InterlockField {
    #[default]
    Pv,
    Sp,
    Op,
    Mode,
    Value,
}

impl InterlockField {
    #[allow(dead_code)]
    pub const ALL: &'static [InterlockField] = &[
        InterlockField::Pv,
        InterlockField::Sp,
        InterlockField::Op,
        InterlockField::Mode,
        InterlockField::Value,
    ];

    #[allow(dead_code)]
    pub fn label(self) -> &'static str {
        match self {
            InterlockField::Pv => "PV",
            InterlockField::Sp => "SP",
            InterlockField::Op => "OP",
            InterlockField::Mode => "Mode",
            InterlockField::Value => "Value",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum InterlockOperator {
    #[default]
    Lt,
    Le,
    Gt,
    Ge,
    Eq,
    Ne,
    IsBadQuality,
}

impl InterlockOperator {
    #[allow(dead_code)]
    pub const ALL: &'static [InterlockOperator] = &[
        InterlockOperator::Lt,
        InterlockOperator::Le,
        InterlockOperator::Gt,
        InterlockOperator::Ge,
        InterlockOperator::Eq,
        InterlockOperator::Ne,
        InterlockOperator::IsBadQuality,
    ];

    #[allow(dead_code)]
    pub fn label(self) -> &'static str {
        match self {
            InterlockOperator::Lt => "<",
            InterlockOperator::Le => "<=",
            InterlockOperator::Gt => ">",
            InterlockOperator::Ge => ">=",
            InterlockOperator::Eq => "==",
            InterlockOperator::Ne => "!=",
            InterlockOperator::IsBadQuality => "Is Bad Quality",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ClauseCombinator {
    #[default]
    And,
    Or,
}

impl ClauseCombinator {
    #[allow(dead_code)]
    pub fn label(self) -> &'static str {
        match self {
            ClauseCombinator::And => "AND",
            ClauseCombinator::Or => "OR",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InterlockClause {
    pub tag: String,
    #[serde(default)]
    pub field: InterlockField,
    #[serde(default)]
    pub operator: InterlockOperator,
    #[serde(default)]
    pub threshold: f64,
}

impl Default for InterlockClause {
    fn default() -> Self {
        Self {
            tag: String::new(),
            field: InterlockField::Pv,
            operator: InterlockOperator::Lt,
            threshold: 0.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum InterlockScope {
    #[default]
    Controller,
    Mv,
    Cv,
}

impl InterlockScope {
    #[allow(dead_code)]
    pub const ALL: &'static [InterlockScope] = &[
        InterlockScope::Controller,
        InterlockScope::Mv,
        InterlockScope::Cv,
    ];

    #[allow(dead_code)]
    pub fn label(self) -> &'static str {
        match self {
            InterlockScope::Controller => "Controller",
            InterlockScope::Mv => "MV",
            InterlockScope::Cv => "CV",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum InterlockAction {
    #[default]
    ShedToOff,
    DropToOpenLoop,
    FreezeMv,
    ClampMvHigh,
    ClampMvLow,
    DisableCv,
    FreezeCvBias,
}

impl InterlockAction {
    #[allow(dead_code)]
    pub fn for_scope(scope: InterlockScope) -> &'static [InterlockAction] {
        match scope {
            InterlockScope::Controller => &[
                InterlockAction::ShedToOff,
                InterlockAction::DropToOpenLoop,
            ],
            InterlockScope::Mv => &[
                InterlockAction::FreezeMv,
                InterlockAction::ClampMvHigh,
                InterlockAction::ClampMvLow,
            ],
            InterlockScope::Cv => &[
                InterlockAction::DisableCv,
                InterlockAction::FreezeCvBias,
            ],
        }
    }

    #[allow(dead_code)]
    pub fn label(self) -> &'static str {
        match self {
            InterlockAction::ShedToOff => "Shed to OFF",
            InterlockAction::DropToOpenLoop => "Drop to OPEN LOOP",
            InterlockAction::FreezeMv => "Freeze MV",
            InterlockAction::ClampMvHigh => "Clamp MV High",
            InterlockAction::ClampMvLow => "Clamp MV Low",
            InterlockAction::DisableCv => "Disable CV",
            InterlockAction::FreezeCvBias => "Freeze CV Bias",
        }
    }

    #[allow(dead_code)]
    pub fn default_for_scope(scope: InterlockScope) -> Self {
        Self::for_scope(scope)[0]
    }
}

/// MOC-auditable Phase-0 operational permissive / interlock rule.
/// Safety/equipment trips remain in the DCS/SIS; these govern model validity,
/// analyzer calibration bias freezes, and graceful per-MV/controller shedding.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InterlockRule {
    pub name: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub condition: InterlockClause,
    #[serde(default)]
    pub secondary_combinator: Option<ClauseCombinator>,
    #[serde(default)]
    pub secondary_condition: Option<InterlockClause>,
    #[serde(default)]
    pub scope: InterlockScope,
    #[serde(default)]
    pub target: String,
    #[serde(default)]
    pub action: InterlockAction,
    #[serde(default)]
    pub on_delay_sec: f64,
    #[serde(default)]
    pub clear_delay_sec: f64,
    #[serde(default)]
    pub latched: bool,
    #[serde(default)]
    pub why_off_message: String,
}

impl Default for InterlockRule {
    fn default() -> Self {
        Self {
            name: "New Interlock".to_string(),
            enabled: true,
            condition: InterlockClause::default(),
            secondary_combinator: None,
            secondary_condition: None,
            scope: InterlockScope::Controller,
            target: String::new(),
            action: InterlockAction::DropToOpenLoop,
            on_delay_sec: 0.0,
            clear_delay_sec: 0.0,
            latched: false,
            why_off_message: String::new(),
        }
    }
}

impl InterlockRule {
    pub fn effective_why_off(&self) -> String {
        if !self.why_off_message.trim().is_empty() {
            self.why_off_message.trim().to_string()
        } else {
            format!("Interlock '{}': {}", self.name, self.action.label())
        }
    }
}

// --- AUTHRTY IDENTIFY (MODEL-BASED CONSTRAINED MULTIVARIABLE EXCITATION) ---

fn default_identify_duration_min() -> f64 {
    240.0
}

fn default_identify_group() -> u32 {
    1
}

fn default_identify_min_stagger() -> u32 {
    2
}

fn default_identify_excitation_weight() -> f64 {
    10.0
}

fn default_identify_blocked_reversal_scans() -> u32 {
    3
}

fn default_identify_min_hold_min() -> f64 {
    15.0
}

fn default_identify_max_hold_min() -> f64 {
    60.0
}

fn default_identify_switch_prob() -> f64 {
    0.35
}

/// Execution strategy for AuTHRity Identify (`OperatingMode = 3`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum IdentifyStrategy {
    /// Steps enabled MVs cleanly inside `[test_low, test_high]` with zero seed-model
    /// counter-moves (guarantees uncorrelated excitation). Only explicitly protected CVs
    /// trigger the safety PV guard (`Hold` or `RevertToBase`).
    #[default]
    OpenLoopBounded,
    /// Uses Stage-1/Stage-2 DMC ONLY for explicitly checked `protect` CVs (with their wide
    /// `[guard_low, guard_high]` bounds) while keeping every MV inside `[test_low, test_high]`
    /// and reversing early when a protected CV clips a step.
    ConstrainedSeedModel,
}

impl IdentifyStrategy {
    #[allow(dead_code)]
    #[allow(dead_code)]
    pub fn label(self) -> &'static str {
        match self {
            IdentifyStrategy::OpenLoopBounded => "Open-Loop Bounded",
            IdentifyStrategy::ConstrainedSeedModel => "Constrained (Seed Model)",
        }
    }
}

/// Fallback safety action when a protected CV PV crosses `[guard_low, guard_high]`
/// during Open-Loop Bounded stepping (or for cold-start unmodeled MVs).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum IdentifyCvGuardAction {
    #[default]
    Hold,
    RevertToBase,
}

impl IdentifyCvGuardAction {
    #[allow(dead_code)]
    #[allow(dead_code)]
    pub fn label(self) -> &'static str {
        match self {
            IdentifyCvGuardAction::Hold => "Hold MV",
            IdentifyCvGuardAction::RevertToBase => "Revert to Base",
        }
    }
}

/// Per-MV test envelope and step configuration for AuTHRity Identify (`OperatingMode = 3`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MvIdentifyConfig {
    pub mv_name: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_identify_group")]
    pub group: u32,
    /// Explicit minimum MV setpoint allowed during Identify (always clamped inside live operator `[Low, High]`).
    #[serde(default)]
    pub test_low: Option<f64>,
    /// Explicit maximum MV setpoint allowed during Identify (always clamped inside live operator `[Low, High]`).
    #[serde(default)]
    pub test_high: Option<f64>,
    /// Step size (`±Δu`) applied around base within `[test_low, test_high]`.
    #[serde(default)]
    pub amplitude: f64,
    #[serde(default = "default_identify_min_hold_min")]
    pub min_hold_min: f64,
    #[serde(default = "default_identify_max_hold_min")]
    pub max_hold_min: f64,
    #[serde(default = "default_identify_switch_prob")]
    pub switch_prob: f64,
}

impl MvIdentifyConfig {
    pub fn default_for_mv(name: &str, low: f64, high: f64, max_move: f64) -> Self {
        let (lo, hi) = if low <= high { (low, high) } else { (high, low) };
        let span = (hi - lo).abs();
        let amp = if span > 1e-6 && max_move > 1e-6 {
            (0.05 * span).min(2.0 * max_move)
        } else if span > 1e-6 {
            0.05 * span
        } else {
            max_move.abs().max(0.5)
        };
        let amp_rounded = (amp * 100.0).round() / 100.0;
        Self {
            mv_name: name.to_string(),
            enabled: true,
            group: 1,
            test_low: Some(lo),
            test_high: Some(hi),
            amplitude: amp_rounded.max(0.01),
            min_hold_min: default_identify_min_hold_min(),
            max_hold_min: default_identify_max_hold_min(),
            switch_prob: default_identify_switch_prob(),
        }
    }
}

/// Opt-in per-CV protection & wide guard envelope for AuTHRity Identify.
/// Unchecked (`protect == false`) CVs are left unconstrained during step tests so
/// tight production limits or setpoints (`Low == High`) never induce MV collinearity.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CvIdentifyGuard {
    pub cv_name: String,
    #[serde(default)]
    pub protect: bool,
    #[serde(default)]
    pub guard_low: f64,
    #[serde(default)]
    pub guard_high: f64,
}

impl CvIdentifyGuard {
    pub fn default_for_cv(name: &str, low: f64, high: f64, low_low: f64, high_high: f64) -> Self {
        let (lo, hi) = if (high - low).abs() <= 1e-6 && high_high > low_low + 1e-6 {
            // Setpoint CV (Low == High): default its test guard to the wider [LL, HH] envelope!
            (low_low, high_high)
        } else if low <= high {
            (low, high)
        } else {
            (high, low)
        };
        Self {
            cv_name: name.to_string(),
            protect: false,
            guard_low: lo,
            guard_high: hi,
        }
    }
}

/// Controller-level configuration for AuTHRity Identify (`OperatingMode = 3`):
/// MV-bounded excitation with explicit per-MV `[test_low, test_high]` envelopes,
/// test groups, staggered multi-level steps, and opt-in CV protection guards.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IdentifyConfig {
    #[serde(default)]
    pub strategy: IdentifyStrategy,
    #[serde(default = "default_identify_duration_min")]
    pub duration_min: f64,
    /// `0` = All Test Groups; `1..=N` = execute only MVs belonging to that Test Group.
    #[serde(default)]
    pub active_group: u32,
    /// Minimum scan spacing between step transitions of different MVs to avoid simultaneous jumps.
    #[serde(default = "default_identify_min_stagger")]
    pub min_stagger_scans: u32,
    /// When true, cycles multi-level excitation (`±1.0*A` and `±0.5*A`) for richer gain/dynamic excitation.
    #[serde(default = "default_true")]
    pub multi_level: bool,
    /// Safety guard action when a protected CV PV crosses `[guard_low, guard_high]` in Open-Loop mode.
    #[serde(default)]
    pub cv_guard_action: IdentifyCvGuardAction,
    /// Stage-1 target tracking weight for excited MVs in Constrained mode (strictly below CV ranks).
    #[serde(default = "default_identify_excitation_weight")]
    pub excitation_weight: f64,
    /// Consecutive scans a requested excitation direction is clipped by a protected CV before reversing early.
    #[serde(default = "default_identify_blocked_reversal_scans")]
    pub blocked_reversal_scans: u32,
    #[serde(default)]
    pub mvs: Vec<MvIdentifyConfig>,
    #[serde(default)]
    pub cvs: Vec<CvIdentifyGuard>,
}

impl Default for IdentifyConfig {
    fn default() -> Self {
        Self {
            strategy: IdentifyStrategy::OpenLoopBounded,
            duration_min: default_identify_duration_min(),
            active_group: 0,
            min_stagger_scans: default_identify_min_stagger(),
            multi_level: true,
            cv_guard_action: IdentifyCvGuardAction::Hold,
            excitation_weight: default_identify_excitation_weight(),
            blocked_reversal_scans: default_identify_blocked_reversal_scans(),
            mvs: Vec::new(),
            cvs: Vec::new(),
        }
    }
}

impl IdentifyConfig {
    /// Ensure every MV and CV has a valid normalized entry (preserving user edits and adding safe defaults).
    pub fn normalized_for_vars(
        &self,
        mv_specs: &[(String, f64, f64, f64)],
        cv_specs: &[(String, f64, f64, f64, f64)],
    ) -> Self {
        let mut out = self.clone();
        out.duration_min = if out.duration_min.is_finite() {
            out.duration_min.clamp(1.0, 10080.0)
        } else {
            default_identify_duration_min()
        };
        out.excitation_weight = if out.excitation_weight.is_finite() && out.excitation_weight > 0.0 {
            out.excitation_weight.clamp(0.1, 1000.0)
        } else {
            default_identify_excitation_weight()
        };
        out.blocked_reversal_scans = out.blocked_reversal_scans.clamp(1, 120);

        let mut new_mvs = Vec::with_capacity(mv_specs.len());
        for (name, lo, hi, max_move) in mv_specs {
            let (op_lo, op_hi) = if lo <= hi { (*lo, *hi) } else { (*hi, *lo) };
            if let Some(existing) = self.mvs.iter().find(|m| m.mv_name == *name) {
                let mut m = existing.clone();
                m.group = m.group.max(1);
                let mut t_lo = m.test_low.filter(|v| v.is_finite()).unwrap_or(op_lo);
                let mut t_hi = m.test_high.filter(|v| v.is_finite()).unwrap_or(op_hi);
                if t_lo > t_hi {
                    std::mem::swap(&mut t_lo, &mut t_hi);
                }
                m.test_low = Some(t_lo);
                m.test_high = Some(t_hi);
                m.amplitude = if m.amplitude.is_finite() { m.amplitude.abs() } else { 0.0 };
                m.min_hold_min = if m.min_hold_min.is_finite() {
                    m.min_hold_min.clamp(0.1, 1440.0)
                } else {
                    default_identify_min_hold_min()
                };
                m.max_hold_min = if m.max_hold_min.is_finite() {
                    m.max_hold_min.max(m.min_hold_min).min(1440.0)
                } else {
                    m.min_hold_min.max(default_identify_max_hold_min())
                };
                m.switch_prob = if m.switch_prob.is_finite() {
                    m.switch_prob.clamp(0.05, 1.0)
                } else {
                    default_identify_switch_prob()
                };
                new_mvs.push(m);
            } else {
                new_mvs.push(MvIdentifyConfig::default_for_mv(name, op_lo, op_hi, *max_move));
            }
        }
        out.mvs = new_mvs;

        let mut new_cvs = Vec::with_capacity(cv_specs.len());
        for (name, lo, hi, ll, hh) in cv_specs {
            if let Some(existing) = self.cvs.iter().find(|c| c.cv_name == *name) {
                let mut c = existing.clone();
                let mut g_lo = if c.guard_low.is_finite() { c.guard_low } else { *lo };
                let mut g_hi = if c.guard_high.is_finite() { c.guard_high } else { *hi };
                if g_lo > g_hi {
                    std::mem::swap(&mut g_lo, &mut g_hi);
                }
                c.guard_low = g_lo;
                c.guard_high = g_hi;
                new_cvs.push(c);
            } else {
                new_cvs.push(CvIdentifyGuard::default_for_cv(name, *lo, *hi, *ll, *hh));
            }
        }
        out.cvs = new_cvs;
        out
    }
}

// --- ONLINE PRE/POST-SOLVE CALCULATIONS & USER ENTRIES ---

fn default_ue_min() -> f64 {
    -1e9
}

fn default_ue_max() -> f64 {
    1e9
}

/// Operator/Engineer-writable numeric parameter exposed over OPC UA (`<Ctrl>:UE:<Name>` or
/// `<Ctrl>:UE_ENG:<Name>` when engineer-only) and readable inside Pre/Post-Solve calculations
/// as `UE:<Name>`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UserEntryConfig {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub units: String,
    #[serde(default)]
    pub default_value: f64,
    #[serde(default = "default_ue_min")]
    pub min_value: f64,
    #[serde(default = "default_ue_max")]
    pub max_value: f64,
    /// When true, Operators (and Engineers/Admins) can write this entry (`<Ctrl>:UE:<Name>`).
    /// When false, only Engineers/Admins can write it (`<Ctrl>:UE_ENG:<Name>`).
    #[serde(default = "default_true")]
    pub operator_editable: bool,
}

impl Default for UserEntryConfig {
    fn default() -> Self {
        Self {
            name: "New_Entry".to_string(),
            description: String::new(),
            units: String::new(),
            default_value: 0.0,
            min_value: -1000.0,
            max_value: 1000.0,
            operator_editable: true,
        }
    }
}

impl UserEntryConfig {
    pub fn clean_name(&self) -> String {
        let s: String = self
            .name
            .trim()
            .chars()
            .map(|c| if c.is_alphanumeric() || c == '_' || c == '-' { c } else { '_' })
            .collect();
        if s.is_empty() {
            "Entry".to_string()
        } else {
            s
        }
    }

    pub fn opc_node_id(&self, ctrl_name: &str) -> String {
        let prefix = if self.operator_editable { "UE" } else { "UE_ENG" };
        format!("{}:{}:{}", ctrl_name, prefix, self.clean_name())
    }

    pub fn clamp_value(&self, v: f64) -> f64 {
        let (lo, hi) = if self.min_value <= self.max_value {
            (self.min_value, self.max_value)
        } else {
            (self.max_value, self.min_value)
        };
        if v.is_finite() {
            v.clamp(lo, hi)
        } else {
            self.default_value.clamp(lo, hi)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum CalcPhase {
    #[default]
    PreSolve,
    PostSolve,
}

impl CalcPhase {
    #[allow(dead_code)]
    pub const ALL: &'static [CalcPhase] = &[CalcPhase::PreSolve, CalcPhase::PostSolve];

    #[allow(dead_code)]
    #[allow(dead_code)]
    pub fn label(self) -> &'static str {
        match self {
            CalcPhase::PreSolve => "Pre-Solve",
            CalcPhase::PostSolve => "Post-Solve",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum CalcTargetKind {
    /// Intermediate or KPI output (`Calc:<target_tag>`, published as `<Ctrl>:Calc:<target_tag>`).
    #[default]
    Scratch,
    /// Online derived CV measurement (`<CV>:PV`) computed before DMC solves.
    CvPv,
    /// Dynamic CV lower operational limit (clamped inside `[LL, HH]`).
    CvLowLimit,
    /// Dynamic CV upper operational limit (clamped inside `[LL, HH]`).
    CvHighLimit,
    /// Dynamic CV high constraint rank (`1..=9999`).
    CvRankHigh,
    /// Dynamic CV low constraint rank (`1..=9999`).
    CvRankLow,
    /// Dynamic MV lower operational limit (clamped inside `[LL, HH]`).
    MvLowLimit,
    /// Dynamic MV upper operational limit (clamped inside `[LL, HH]`).
    MvHighLimit,
    /// Dynamic MV linear LP cost.
    MvLpCost,
    /// Dynamic MV target (Ideal Resting Value).
    MvTarget,
    /// Dynamic MV move suppression weight (`R`).
    MvWeight,
    /// Dynamic MV max upward move per scan.
    MvMaxUp,
    /// Dynamic MV max downward move per scan.
    MvMaxDn,
    /// Dynamic MV commissioning enable flag (`result > 0.5`).
    MvEnabled,
}

impl CalcTargetKind {
    #[allow(dead_code)]
    pub const PRE_SOLVE_KINDS: &'static [CalcTargetKind] = &[
        CalcTargetKind::Scratch,
        CalcTargetKind::CvPv,
        CalcTargetKind::CvLowLimit,
        CalcTargetKind::CvHighLimit,
        CalcTargetKind::CvRankHigh,
        CalcTargetKind::CvRankLow,
        CalcTargetKind::MvLowLimit,
        CalcTargetKind::MvHighLimit,
        CalcTargetKind::MvLpCost,
        CalcTargetKind::MvTarget,
        CalcTargetKind::MvWeight,
        CalcTargetKind::MvMaxUp,
        CalcTargetKind::MvMaxDn,
        CalcTargetKind::MvEnabled,
    ];

    #[allow(dead_code)]
    pub const POST_SOLVE_KINDS: &'static [CalcTargetKind] = &[CalcTargetKind::Scratch];

    #[allow(dead_code)]
    pub fn for_phase(phase: CalcPhase) -> &'static [CalcTargetKind] {
        match phase {
            CalcPhase::PreSolve => Self::PRE_SOLVE_KINDS,
            CalcPhase::PostSolve => Self::POST_SOLVE_KINDS,
        }
    }

    #[allow(dead_code)]
    pub fn label(self) -> &'static str {
        match self {
            CalcTargetKind::Scratch => "Calc Variable",
            CalcTargetKind::CvPv => "CV:PV (Derived)",
            CalcTargetKind::CvLowLimit => "CV:LowLimit",
            CalcTargetKind::CvHighLimit => "CV:HighLimit",
            CalcTargetKind::CvRankHigh => "CV:RankHigh",
            CalcTargetKind::CvRankLow => "CV:RankLow",
            CalcTargetKind::MvLowLimit => "MV:LowLimit",
            CalcTargetKind::MvHighLimit => "MV:HighLimit",
            CalcTargetKind::MvLpCost => "MV:LpCost",
            CalcTargetKind::MvTarget => "MV:Target",
            CalcTargetKind::MvWeight => "MV:Weight",
            CalcTargetKind::MvMaxUp => "MV:MaxUp",
            CalcTargetKind::MvMaxDn => "MV:MaxDn",
            CalcTargetKind::MvEnabled => "MV:Enabled",
        }
    }

    #[allow(dead_code)]
    pub fn is_cv_target(self) -> bool {
        matches!(
            self,
            CalcTargetKind::CvPv
                | CalcTargetKind::CvLowLimit
                | CalcTargetKind::CvHighLimit
                | CalcTargetKind::CvRankHigh
                | CalcTargetKind::CvRankLow
        )
    }

    #[allow(dead_code)]
    pub fn is_mv_target(self) -> bool {
        matches!(
            self,
            CalcTargetKind::MvLowLimit
                | CalcTargetKind::MvHighLimit
                | CalcTargetKind::MvLpCost
                | CalcTargetKind::MvTarget
                | CalcTargetKind::MvWeight
                | CalcTargetKind::MvMaxUp
                | CalcTargetKind::MvMaxDn
                | CalcTargetKind::MvEnabled
        )
    }
}

fn default_calc_seq() -> u32 {
    10
}

/// Ordered declarative Pre-Solve or Post-Solve online calculation rule.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CalcRule {
    #[serde(default = "default_calc_seq")]
    pub seq: u32,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub phase: CalcPhase,
    #[serde(default)]
    pub target_kind: CalcTargetKind,
    #[serde(default)]
    pub target_tag: String,
    #[serde(default)]
    pub expression: String,
    #[serde(default)]
    pub description: String,
}

impl Default for CalcRule {
    fn default() -> Self {
        Self {
            seq: 10,
            enabled: true,
            name: "New_Calc".to_string(),
            phase: CalcPhase::PreSolve,
            target_kind: CalcTargetKind::Scratch,
            target_tag: "Calc_1".to_string(),
            expression: "0.0".to_string(),
            description: String::new(),
        }
    }
}

impl CalcRule {
    pub fn clean_target_tag(&self) -> String {
        self.target_tag.trim().to_string()
    }

    pub fn target_display(&self) -> String {
        let t = self.clean_target_tag();
        match self.target_kind {
            CalcTargetKind::Scratch => format!("Calc:{}", t),
            CalcTargetKind::CvPv => format!("{}:PV", t),
            CalcTargetKind::CvLowLimit => format!("{}:LowLimit", t),
            CalcTargetKind::CvHighLimit => format!("{}:HighLimit", t),
            CalcTargetKind::CvRankHigh => format!("{}:RankHigh", t),
            CalcTargetKind::CvRankLow => format!("{}:RankLow", t),
            CalcTargetKind::MvLowLimit => format!("{}:LowLimit", t),
            CalcTargetKind::MvHighLimit => format!("{}:HighLimit", t),
            CalcTargetKind::MvLpCost => format!("{}:LpCost", t),
            CalcTargetKind::MvTarget => format!("{}:Target", t),
            CalcTargetKind::MvWeight => format!("{}:Weight", t),
            CalcTargetKind::MvMaxUp => format!("{}:MaxUp", t),
            CalcTargetKind::MvMaxDn => format!("{}:MaxDn", t),
            CalcTargetKind::MvEnabled => format!("{}:Enabled", t),
        }
    }
}

// --- ROOT STRUCTURE ---
#[derive(Debug, Deserialize, Clone)]
pub struct UnifiedModel {
    pub metadata: Metadata,
    #[serde(default)]
    pub system_nodes: Option<SystemNodes>,
    pub tuning: Tuning,
    pub variables: Variables,
    pub physics: Physics,
    #[serde(default)]
    pub permissive_tags: Vec<PermissiveTag>,
    #[serde(default)]
    pub interlocks: Vec<InterlockRule>,
    #[serde(default)]
    pub identify: IdentifyConfig,
    #[serde(default)]
    pub user_entries: Vec<UserEntryConfig>,
    #[serde(default)]
    pub calculations: Vec<CalcRule>,
}

impl UnifiedModel {
    pub fn load(path: &str) -> Result<Self> {
        let file = File::open(path)
            .with_context(|| format!("Failed to open config file: {}", path))?;
        let reader = BufReader::new(file);
        let config = serde_json::from_reader(reader)
            .context("Failed to parse JSON config")?;
        Ok(config)
    }
}

// --- SUB-STRUCTURES ---

#[derive(Debug, Deserialize, Clone)]
pub struct Metadata {
    pub name: String,
    pub description: String,
    pub version: String,
    #[serde(default = "default_model_type")]
    pub model_type: String, // "parametric" or "step_response"
}

fn default_model_type() -> String {
    "step_response".to_string()
}

fn default_watchdog_heartbeat() -> f64 {
    10.0
}

fn default_watchdog_failures() -> u32 {
    3
}

fn default_watchdog_min_good() -> u32 {
    1
}

/// Controller Watchdog & Health limits (enforced by `apc_engine` runtime & OPC UA heartbeat).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WatchdogConfig {
    /// OPC UA watchdog heartbeat period (seconds). DCS drops MVs out of RCAS if heartbeat stalls.
    #[serde(default = "default_watchdog_heartbeat")]
    pub heartbeat_sec: f64,
    /// Consecutive QP/LP solver failures allowed before controller auto-sheds to OFF.
    #[serde(default = "default_watchdog_failures")]
    pub max_solver_failures: u32,
    /// Consecutive missed scan cycles allowed before controller auto-sheds to OFF.
    #[serde(default = "default_watchdog_failures")]
    pub max_missed_cycles: u32,
    /// Minimum good-quality CVs required to stay ON.
    #[serde(default = "default_watchdog_min_good")]
    pub min_good_cvs: u32,
    /// Minimum active RCAS MVs required to stay ON.
    #[serde(default = "default_watchdog_min_good")]
    pub min_good_mvs: u32,
}

impl Default for WatchdogConfig {
    fn default() -> Self {
        Self {
            heartbeat_sec: 10.0,
            max_solver_failures: 3,
            max_missed_cycles: 3,
            min_good_cvs: 1,
            min_good_mvs: 1,
        }
    }
}

/// Strictly monotonic, auto-invertible nonlinear variable transform (applied EU -> Xf before linear DMC,
/// and inverted Xf -> EU for predictions & display).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum VariableTransform {
    /// Identity (no nonlinear transform).
    None,
    /// Monotonic Piecewise Linear lookup table of `(raw_eu, transformed_xf)` breakpoints.
    PiecewiseLinear { points: Vec<(f64, f64)> },
    /// Logarithmic transform `xf = ln((eu + offset).max(1e-9))` (ideal for trace distillation impurities).
    Log {
        #[serde(default)]
        offset: f64,
    },
}

impl Default for VariableTransform {
    fn default() -> Self {
        VariableTransform::None
    }
}

impl VariableTransform {
    pub fn is_active(&self) -> bool {
        match self {
            VariableTransform::None => false,
            VariableTransform::PiecewiseLinear { points } => points.len() >= 2,
            VariableTransform::Log { .. } => true,
        }
    }

    #[allow(dead_code)]
    pub fn short_label(&self) -> String {
        match self {
            VariableTransform::None => "None".to_string(),
            VariableTransform::PiecewiseLinear { points } => format!("PWL ({}pt)", points.len()),
            VariableTransform::Log { offset } => {
                if offset.abs() < 1e-9 {
                    "Log(y)".to_string()
                } else {
                    format!("Log(y+{:.2})", offset)
                }
            }
        }
    }

    #[allow(dead_code)]
    pub fn preset_equal_pct_valve(lo: f64, hi: f64) -> Self {
        let (a, b) = if hi > lo + 1e-6 { (lo, hi) } else { (0.0, 100.0) };
        let rangeability = 25.0_f64;
        let ln_r = rangeability.ln();
        let mut pts = Vec::with_capacity(9);
        for i in 0..=8 {
            let u = (i as f64) / 8.0;
            let eu = a + u * (b - a);
            let f = ((u * ln_r).exp() - 1.0) / (rangeability - 1.0);
            let xf = a + f * (b - a);
            pts.push((eu, xf));
        }
        VariableTransform::PiecewiseLinear { points: pts }
    }

    #[allow(dead_code)]
    pub fn preset_quick_opening_valve(lo: f64, hi: f64) -> Self {
        let (a, b) = if hi > lo + 1e-6 { (lo, hi) } else { (0.0, 100.0) };
        let mut pts = Vec::with_capacity(9);
        for i in 0..=8 {
            let u = (i as f64) / 8.0;
            let eu = a + u * (b - a);
            let xf = a + u.sqrt() * (b - a);
            pts.push((eu, xf));
        }
        VariableTransform::PiecewiseLinear { points: pts }
    }

    pub fn forward(&self, eu: f64) -> f64 {
        match self {
            VariableTransform::None => eu,
            VariableTransform::Log { offset } => (eu + offset).max(1e-9).ln(),
            VariableTransform::PiecewiseLinear { points } => pwl_eval(points, eu, false),
        }
    }

    pub fn inverse(&self, xf: f64) -> f64 {
        match self {
            VariableTransform::None => xf,
            VariableTransform::Log { offset } => xf.clamp(-40.0, 40.0).exp() - offset,
            VariableTransform::PiecewiseLinear { points } => pwl_eval(points, xf, true),
        }
    }

    pub fn local_slope(&self, eu: f64) -> f64 {
        let eps = (eu.abs() * 1e-4).max(1e-4);
        let d = (self.forward(eu + eps) - self.forward(eu - eps)) / (2.0 * eps);
        if d.is_finite() && d.abs() > 1e-9 { d.abs() } else { 1.0 }
    }
}

fn pwl_eval(points: &[(f64, f64)], x: f64, invert: bool) -> f64 {
    if points.len() < 2 {
        return x;
    }
    let mut pairs: Vec<(f64, f64)> = if invert {
        points.iter().map(|&(a, b)| (b, a)).collect()
    } else {
        points.to_vec()
    };
    pairs.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    let n = pairs.len();
    if x <= pairs[0].0 {
        let dx = pairs[1].0 - pairs[0].0;
        let slope = if dx.abs() > 1e-12 { (pairs[1].1 - pairs[0].1) / dx } else { 1.0 };
        return pairs[0].1 + slope * (x - pairs[0].0);
    }
    if x >= pairs[n - 1].0 {
        let dx = pairs[n - 1].0 - pairs[n - 2].0;
        let slope = if dx.abs() > 1e-12 { (pairs[n - 1].1 - pairs[n - 2].1) / dx } else { 1.0 };
        return pairs[n - 1].1 + slope * (x - pairs[n - 1].0);
    }
    for i in 0..(n - 1) {
        let (x0, y0) = pairs[i];
        let (x1, y1) = pairs[i + 1];
        if x >= x0 && x <= x1 {
            let dx = x1 - x0;
            if dx.abs() < 1e-12 {
                return y0;
            }
            return y0 + ((x - x0) / dx) * (y1 - y0);
        }
    }
    x
}

#[derive(Debug, Deserialize, Clone)]
pub struct Tuning {
    pub prediction_horizon: usize,
    pub control_horizon: usize,
    pub sample_time: f64,
    pub solver_tolerance: f64,
    pub max_iterations: usize,
    /// Master dynamic detuning / robustness factor (0.0 = nominal, 10.0 = ultra-conservative).
    /// Scales MV move suppression R and damps prediction-error feedback without altering Stage-1 SS targets.
    #[serde(default)]
    pub robustness: f64,
    /// Non-uniform increasing-spacing move blocking across ~75% of the prediction horizon (default: true).
    /// Uses `control_horizon` (`M`) as the exact number of move blocks spanning toward steady state.
    #[serde(default = "default_true")]
    pub move_blocking: bool,
    #[serde(default)]
    pub watchdog: WatchdogConfig,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Deserialize, Clone)]
pub struct Variables {
    pub cvs: Vec<CvConfig>,
    pub mvs: Vec<MvConfig>,
    #[serde(default)]
    pub dvs: Vec<DvConfig>,
}

// --- CV DEFINITIONS ---

/// Per-CV unmeasured disturbance observer model (Output Step / Kalman State Observer).
#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Default)]
pub enum DisturbanceModel {
    /// Classic DMC constant output-step bias (`y_free(k+j) += Kf * e(k)`). Best for fast loops & sensor offsets.
    #[default]
    OutputStep,
    /// 2-state Kalman input-load observer (`d(k+1)=d(k)+w`, `x(k+1)=α·x(k)+(1-α)·d(k)`).
    /// Anticipates slow upstream process disturbances (feed composition, heat load) before they finish propagating through lag τ_d.
    InputDisturbance,
    /// 2-state damped-ramp Kalman observer (`p(k+1)=p(k)+v(k)`, `v(k+1)=γ·v(k)+w`).
    /// Rejects persistent unmeasured drifts (fouling, ambient shift) while keeping Stage-1 steady-state projections bounded.
    OutputRamp,
}

impl DisturbanceModel {
    #[allow(dead_code)]
    pub const ALL: &'static [DisturbanceModel] = &[
        DisturbanceModel::OutputStep,
        DisturbanceModel::InputDisturbance,
        DisturbanceModel::OutputRamp,
    ];

    #[allow(dead_code)]
    #[allow(dead_code)]
    pub fn label(self) -> &'static str {
        match self {
            DisturbanceModel::OutputStep => "Output Step",
            DisturbanceModel::InputDisturbance => "Input Dist (Kalman)",
            DisturbanceModel::OutputRamp => "Output Ramp (Kalman)",
        }
    }

    #[allow(dead_code)]
    pub fn short_label(self) -> &'static str {
        match self {
            DisturbanceModel::OutputStep => "Output Step",
            DisturbanceModel::InputDisturbance => "Input Kalman",
            DisturbanceModel::OutputRamp => "Ramp Kalman",
        }
    }
}

#[derive(Debug, Deserialize, Clone)]
pub struct CvConfig {
    pub name: String,
    pub description: String,
    pub units: String,
    #[serde(default)]
    pub ece_high: Option<f64>, // Steady-State Equal Concern Error Upper (engineering units; defaults to 1.0)
    #[serde(default)]
    pub ece_low: Option<f64>, // Steady-State Equal Concern Error Lower (engineering units; defaults to 1.0)
    #[serde(default)]
    pub dyn_ece_high: Option<f64>, // Dynamic Equal Concern Error Upper (defaults to ece_high)
    #[serde(default)]
    pub dyn_ece_low: Option<f64>, // Dynamic Equal Concern Error Lower (defaults to ece_low)
    #[serde(default = "default_cv_rank")]
    pub rank: u32, // CV High-limit priority rank (1 = highest priority, higher number = lower priority)
    #[serde(default)]
    pub rank_low: Option<u32>, // CV Low-limit priority rank (defaults to `rank`)
    #[serde(default = "default_bias_filter")]
    pub bias_filter: f64, // Observer innovation gain in (0, 1] (1.0 = deadbeat, 0.2-0.5 = filtered)
    #[serde(default)]
    pub disturbance_model: DisturbanceModel, // Unmeasured disturbance observer type (OutputStep / InputDisturbance / OutputRamp)
    #[serde(default)]
    pub disturbance_tau_min: f64, // Disturbance lag/drift time constant in minutes (0.0 = Auto from step-response lag)
    #[serde(default)]
    pub analyzer_delay_min: f64, // Deadtime-compensated measurement transport lag in minutes (0.0 = none)
    #[serde(default)]
    pub prediction_start_min: f64, // Stage-2 coincidence start window P_start in minutes (0.0 = Auto skip initial MV deadtime)
    #[serde(default)] // Feature 2: Integrating variable flag
    pub is_integrating: bool, // If true, use dual-integrator disturbance observer & Stage-1 zero-slope balance
    #[serde(default)]
    pub is_intermittent: bool, // Lab/GC analyzer: only update bias on fresh PV change; hold constant in between
    #[serde(default = "default_intermittent_timeout")]
    pub intermittent_timeout_min: f64,
    #[serde(default = "default_ramp_horizon")]
    #[allow(dead_code)]
    pub ramp_horizon_min: f64,
    #[serde(default)]
    pub ramp_max_imbalance: f64,
    #[serde(default = "default_one")]
    pub ramp_rotation: f64,
    #[serde(default)]
    pub validity_low: Option<f64>,
    #[serde(default)]
    pub validity_high: Option<f64>,
    #[serde(default)]
    pub transform: VariableTransform,
    pub limits: CvLimits,
    pub node_ids: CvNodes,
}

fn default_intermittent_timeout() -> f64 {
    60.0
}

fn default_ramp_horizon() -> f64 {
    60.0
}

fn default_one() -> f64 {
    1.0
}

impl CvConfig {
    /// Effective Steady-State Equal Concern Error for upper-limit violations (engineering units).
    pub fn effective_ece_high(&self) -> f64 {
        let v = self.ece_high.unwrap_or(1.0);
        if v.is_finite() && v > 1e-9 { v } else { 1.0 }
    }

    /// Effective Steady-State Equal Concern Error for lower-limit violations (engineering units).
    pub fn effective_ece_low(&self) -> f64 {
        let v = self.ece_low.unwrap_or(1.0);
        if v.is_finite() && v > 1e-9 { v } else { 1.0 }
    }

    /// Effective Dynamic Equal Concern Error for upper-limit violations (defaults to SS ECE high).
    pub fn effective_dyn_ece_high(&self) -> f64 {
        let v = self.dyn_ece_high.unwrap_or_else(|| self.effective_ece_high());
        if v.is_finite() && v > 1e-9 { v } else { self.effective_ece_high() }
    }

    /// Effective Dynamic Equal Concern Error for lower-limit violations (defaults to SS ECE low).
    pub fn effective_dyn_ece_low(&self) -> f64 {
        let v = self.dyn_ece_low.unwrap_or_else(|| self.effective_ece_low());
        if v.is_finite() && v > 1e-9 { v } else { self.effective_ece_low() }
    }

    /// Effective High-limit priority rank (1 = highest).
    pub fn effective_rank_high(&self) -> u32 {
        self.rank.max(1)
    }

    /// Effective Low-limit priority rank (defaults to High-limit rank).
    pub fn effective_rank_low(&self) -> u32 {
        self.rank_low.unwrap_or(self.rank).max(1)
    }
}

fn default_cv_rank() -> u32 {
    1
}

fn default_bias_filter() -> f64 {
    1.0
}

#[derive(Debug, Deserialize, Clone)]
pub struct CvLimits {
    pub low_low: f64,
    pub low: f64,
    pub high: f64,
    pub high_high: f64,
}

#[derive(Debug, Deserialize, Clone)]
pub struct CvNodes {
    pub pv: String,
    pub prediction: String,
    #[serde(default)]
    pub status: Option<String>,
    pub limits: LimitNodes, 
}

// --- MV DEFINITIONS ---
/// Steady-state MV optimization objective type (`MinCost` / `MinMove` / `Target`).
#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Default)]
#[serde(tag = "type")]
pub enum MvOptimizationMode {
    /// Minimize linear steady-state economic cost (`lp_cost * u_ss`; `< 0` maximizes, `> 0` minimizes).
    #[default]
    MinCost,
    /// Keep MV near current value unless needed to satisfy CV constraints (zero linear LP cost).
    MinMove,
    /// Track an explicit Ideal Resting Value (`target`, weighted by `target_weight`).
    Target,
}

/// Directional MV Anti-Windup / Saturation Status.
/// Allows clamping only the saturated direction while still permitting recovery moves in the opposite direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum MvWindupStatus {
    /// MV is free to move both Up and Down (subject to `max_move` / `max_move_down`).
    #[default]
    Free,
    /// Saturated High (e.g. valve OP >= 99.5% or SP > PV + tol): block upward moves (`Δu <= 0`), allow moving Down.
    High,
    /// Saturated Low (e.g. valve OP <= 0.5% or SP < PV - tol): block downward moves (`Δu >= 0`), allow moving Up.
    Low,
    /// Saturated / Clamped Both directions (`Δu == 0`).
    Both,
}

impl MvWindupStatus {
    #[allow(dead_code)]
    pub const ALL: &'static [MvWindupStatus] = &[
        MvWindupStatus::Free,
        MvWindupStatus::High,
        MvWindupStatus::Low,
        MvWindupStatus::Both,
    ];

    #[allow(dead_code)]
    #[allow(dead_code)]
    pub fn label(self) -> &'static str {
        match self {
            MvWindupStatus::Free => "Free",
            MvWindupStatus::High => "Hi Clamp",
            MvWindupStatus::Low => "Lo Clamp",
            MvWindupStatus::Both => "Frozen",
        }
    }

    pub fn blocks_up(self) -> bool {
        matches!(self, MvWindupStatus::High | MvWindupStatus::Both)
    }

    pub fn blocks_down(self) -> bool {
        matches!(self, MvWindupStatus::Low | MvWindupStatus::Both)
    }
}

#[derive(Debug, Deserialize, Clone)]
pub struct MvConfig {
    pub name: String,
    pub description: String, //
    pub units: String,
    pub weight_r: f64,
    /// Maximum upward move per scan (`+Δu_max`). Also used as downward fallback when `max_move_down` is `None`.
    pub max_move: f64,
    /// Optional asymmetric downward move limit per scan (`-Δu_max`; `None` or `<= 0` inherits `max_move`).
    #[serde(default)]
    pub max_move_down: Option<f64>,
    /// Optional Steady-State move travel limit from current MV (0.0 = unlimited within [low, high]).
    #[serde(default)]
    pub max_ss_move: f64,
    /// Minimum move resolution / deadband (0.0 = off; prevents tiny valve-dither moves).
    #[serde(default)]
    pub min_move: f64,
    /// PV–SP windup / stuck-valve tracking tolerance (0.0 = off).
    #[serde(default)]
    pub mv_pv_tol: f64,
    #[serde(default)]
    pub validity_low: Option<f64>,
    #[serde(default)]
    pub validity_high: Option<f64>,
    #[serde(default)]
    pub optimization_mode: MvOptimizationMode,
    #[serde(default)]
    pub target: Option<f64>,        // Optional target for economic MVs
    #[serde(default)]
    pub target_weight: f64,         // Weight for target tracking (0.0 = no target)
    #[serde(default)]
    pub lp_cost: f64,               // Steady-state LP linear cost ($/unit: negative = maximize, positive = minimize)
    #[serde(default = "default_lp_quad_cost")]
    pub lp_quad_cost: f64,          // Small quadratic tie-breaker for unique steady-state LP solution
    pub limits: MvLimits,
    pub node_ids: MvNodes,
}

impl MvConfig {
    pub fn effective_max_move_up(&self) -> f64 {
        self.max_move.max(0.0)
    }

    pub fn effective_max_move_down(&self) -> f64 {
        match self.max_move_down {
            Some(v) if v.is_finite() && v > 0.0 => v,
            _ => self.max_move.max(0.0),
        }
    }
}

fn default_lp_quad_cost() -> f64 {
    1e-4
}

#[derive(Debug, Deserialize, Clone)]
pub struct MvLimits {
    pub low_low: f64,
    pub low: f64,
    pub high: f64,
    pub high_high: f64,
}

#[derive(Debug, Deserialize, Clone)]
pub struct MvNodes {
    pub pv: String,          // Actual process measurement (DCS -> APC; used for mv_pv_tol anti-windup check)
    pub sp: String,          // Live actual DCS setpoint feedback (DCS -> APC, e.g. PID RCAS_OUT / SP)
    #[serde(default)]
    pub sp_target: Option<String>, // APC requested setpoint target (APC -> DCS, e.g. PID RCAS_IN; falls back to `sp` if omitted)
    #[allow(dead_code)] // Reserved for valve saturation / windup monitoring
    pub op: String,          // PID output to valve (DCS -> APC)
    pub mode: String,        // Actual PID mode (DCS -> APC: 0=Operator, 1=Auto, 2=Cascade, 3=RemoteCascade)
    #[serde(default)]
    pub enabled: Option<String>, // Optional APC-side MV commissioning enable/disable toggle (default true)
    #[serde(default)]
    pub why_off: Option<String>, // Per-MV availability diagnostic node (APC -> DCS)
    #[serde(default)]
    pub target: Option<String>, // Optional economic target node (IRV)
    pub future_plan: String,
    pub limits: LimitNodes, 
}

#[derive(Debug, Deserialize, Clone)]
pub struct DvConfig {
    pub name: String,
    pub description: String,
    pub units: String,
    #[serde(default)]
    pub validity_low: Option<f64>,
    #[serde(default)]
    pub validity_high: Option<f64>,
    pub limits: DvLimits,
    pub node_ids: DvNodes,
}

#[derive(Debug, Deserialize, Clone)]
pub struct DvLimits {
    pub low: f64,
    pub high: f64,
}

#[derive(Debug, Deserialize, Clone)]
pub struct DvNodes {
    pub pv: String,
    pub limits: DvLimitNodes,
}

#[derive(Debug, Deserialize, Clone)]
pub struct DvLimitNodes {
    pub high: String,
    pub low: String,
}

// --- SHARED STRUCTS ---
#[derive(Debug, Deserialize, Clone)]
pub struct LimitNodes {
    pub high: String,
    pub low: String,
    pub hh: String,
    pub ll: String,
}

// --- PHYSICS (NON-PARAMETRIC STEP RESPONSE MATRICES) ---
#[derive(Debug, Deserialize, Clone)]
pub struct Physics {
    /// MV step-response coefficients: `step_coefficients[cv_idx][mv_idx][time_step]`
    #[serde(default)]
    pub step_coefficients: Vec<Vec<Vec<f64>>>,
    /// Optional DV step-response coefficients: `dv_coefficients[cv_idx][dv_idx][time_step]`
    #[serde(default)]
    pub dv_coefficients: Vec<Vec<Vec<f64>>>,
}

#[derive(Debug, Deserialize, Clone)]
pub struct AppSettings {
    pub opcua: OpcuaConfig,
    pub identity: IdentityConfig,
    pub auth: AuthConfig,
    pub runtime: RuntimeConfig,
    pub paths: PathConfig,
}

#[derive(Debug, Deserialize, Clone)]
pub struct OpcuaConfig {
    pub endpoint_url: String,
    pub security_policy: String,
    pub message_mode: String,
    pub namespace_index: u16,
}

#[derive(Debug, Deserialize, Clone)]
pub struct IdentityConfig {
    pub app_name: String,
    pub app_uri: String,
    pub auto_create_keys: bool,
    pub trust_server_certs: bool,
}

#[derive(Debug, Deserialize, Clone, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum AuthMode {
    Username,
    X509,
}

#[derive(Debug, Deserialize, Clone)]
pub struct AuthConfig {
    pub mode: AuthMode,
    pub username: Option<String>,
    pub password: Option<String>,
}

#[derive(Debug, Deserialize, Clone)]
pub struct RuntimeConfig {
    pub model_path: String,
    #[allow(dead_code)] // Reserved for future reconnection logic
    pub reconnect_delay_sec: u64,
}

#[derive(Debug, Deserialize, Clone)]
pub struct PathConfig {
    #[allow(dead_code)] // Reserved for alternative PKI configuration
    pub pki_dir: String,
    pub cert_path: String,
    pub key_path: String,
}

// Remove impl AppSettings::load as we will build it manually
