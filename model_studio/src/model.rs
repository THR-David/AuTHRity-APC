// src/model.rs
//
// Editable in-memory model representation for AuTHRity Model Studio.
// Converts cleanly to/from `authrity_apc_engine::config::UnifiedModel`,
// generates OPC UA YAML (pure RCAS, no ModeTarget), imports legacy DMC .mdl/.txt files,
// and computes steady-state gain matrix & Relative Gain Array (RGA).

use anyhow::{anyhow, Context, Result};
use authrity_apc_engine::config::{
    CvConfig, CvLimits, CvNodes, DvConfig, DvLimitNodes, DvLimits, DvNodes, LimitNodes, Metadata,
    MvConfig, MvLimits, MvNodes, MvOptimizationMode, OptimizationMode, Physics, Tuning,
    UnifiedModel, Variables,
};
pub use authrity_apc_engine::config::{DisturbanceModel, VariableTransform, WatchdogConfig};
use nalgebra::DMatrix;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{BTreeMap, HashMap};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ModelKind {
    Parametric,
    StepResponse,
}

impl ModelKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            ModelKind::Parametric => "parametric",
            ModelKind::StepResponse => "step_response",
        }
    }
}

fn default_typical_move() -> f64 {
    1.0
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

fn default_true() -> bool {
    true
}

/// Non-destructive Master Model Curve Operation (stored in `MasterCellMeta.ops` & replayed deterministically).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum CurveOp {
    /// Positive = delay (add deadtime), negative = advance (remove deadtime).
    TimeShift { delta_sec: f64 },
    /// Multiply entire curve by `factor` (e.g. 0.8 or 1.2 for RGA / collinearity de-tuning).
    GainScale { factor: f64 },
    /// Scale curve proportionally so final steady-state gain equals `target_k`.
    TargetGain { target_k: f64 },
    /// Replace curve with clean analytical FOPDT (K, tau, deadtime).
    FitFopdt { k: f64, tau_sec: f64, theta_sec: f64 },
    /// Zero-phase smoothing preserving S(0)=0 and endpoint steady-state gain.
    Smooth { half_window: usize, passes: usize },
    /// Smoothly blend the final `tail_fraction` (e.g. 0.20) to a rock-flat steady state.
    FlattenTail { tail_fraction: f64 },
    /// Replace curve with analytical integrating ramp-plus-lag (IFOPDT): rate in EU/min per unit MV.
    PureRamp {
        rate_per_min: f64,
        dead_time_sec: f64,
        response_time_sec: f64,
    },
}

impl CurveOp {
    pub fn short_label(&self) -> String {
        match self {
            CurveOp::TimeShift { delta_sec } => format!("Shift {:+.0}s", delta_sec),
            CurveOp::GainScale { factor } => format!("Scale ×{:.3}", factor),
            CurveOp::TargetGain { target_k } => format!("Set K={:+.4}", target_k),
            CurveOp::FitFopdt { k, tau_sec, theta_sec } => {
                format!("FOPDT K={:+.3} τ={:.0}s θ={:.0}s", k, tau_sec, theta_sec)
            }
            CurveOp::Smooth { half_window, passes } => format!("Smooth w={} ×{}", half_window, passes),
            CurveOp::FlattenTail { tail_fraction } => format!("Flatten last {:.0}%", tail_fraction * 100.0),
            CurveOp::PureRamp { rate_per_min, dead_time_sec, response_time_sec } => {
                format!("Ramp {:+.4}/m θ={:.0}s τ={:.0}s", rate_per_min, dead_time_sec, response_time_sec)
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CurveOpStep {
    pub enabled: bool,
    pub op: CurveOp,
}

/// Non-destructive per-cell metadata in the Master Model Matrix (Lock + Base Curve + Curve Operations Stack).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MasterCellMeta {
    #[serde(default)]
    pub locked: bool,
    #[serde(default)]
    pub base_curve: Vec<f64>,
    #[serde(default)]
    pub ops: Vec<CurveOpStep>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StudioCv {
    pub name: String,
    pub description: String,
    pub units: String,
    /// High-limit priority rank (1 = highest priority; preserved as `rank` for backward compatibility).
    pub rank: u32,
    /// Low-limit priority rank (1 = highest priority; 0 on legacy load syncs to `rank`).
    #[serde(default)]
    pub rank_low: u32,
    /// Steady-State Equal Concern Error — High limit (engineering units).
    pub ece_high: f64,
    /// Steady-State Equal Concern Error — Low limit (engineering units).
    pub ece_low: f64,
    /// Dynamic Equal Concern Error — High limit (0.0 on legacy load syncs to `ece_high`).
    #[serde(default)]
    pub dyn_ece_high: f64,
    /// Dynamic Equal Concern Error — Low limit (0.0 on legacy load syncs to `ece_low`).
    #[serde(default)]
    pub dyn_ece_low: f64,
    pub lp_cost: f64,
    pub bias_filter: f64,
    /// Unmeasured disturbance observer model (OutputStep / InputDisturbance Kalman / OutputRamp Kalman).
    #[serde(default)]
    pub disturbance_model: DisturbanceModel,
    /// Disturbance lag/drift time constant in minutes (0.0 = Auto from step-response lag).
    #[serde(default)]
    pub disturbance_tau_min: f64,
    /// Deadtime-compensated measurement transport delay in minutes (0.0 = none; prevents GC/lab analyzer hunting).
    #[serde(default)]
    pub analyzer_delay_min: f64,
    /// Stage-2 coincidence start window P_start in minutes (0.0 = Auto skip initial MV deadtime).
    #[serde(default)]
    pub prediction_start_min: f64,
    pub is_integrating: bool,
    /// Intermittent / lab analyzer mode (only update bias when PV changes; hold between updates).
    #[serde(default)]
    pub is_intermittent: bool,
    /// Max minutes before a stale intermittent analyzer freezes bias updates.
    #[serde(default = "default_intermittent_timeout")]
    pub intermittent_timeout_min: f64,
    /// Ramp horizon (minutes) for integrating CVs (e.g. drum levels).
    #[serde(default = "default_ramp_horizon")]
    pub ramp_horizon_min: f64,
    /// Max allowable ramp imbalance (0 = auto / unconstrained).
    #[serde(default)]
    pub ramp_max_imbalance: f64,
    /// Ramp rotation / gain scale factor (default 1.0).
    #[serde(default = "default_one")]
    pub ramp_rotation: f64,
    /// Optional bad-value instrument range clamps.
    #[serde(default)]
    pub validity_low: Option<f64>,
    #[serde(default)]
    pub validity_high: Option<f64>,
    /// Optional nonlinear transform (Piecewise Linear valve/composition linearization or Log).
    #[serde(default)]
    pub transform: VariableTransform,
    pub low_low: f64,
    pub low: f64,
    pub high: f64,
    pub high_high: f64,
}

impl StudioCv {
    pub fn new(index: usize) -> Self {
        Self {
            name: format!("CV{}", index),
            description: String::new(),
            units: "degC".to_string(),
            rank: 1,
            rank_low: 1,
            ece_high: 2.0,
            ece_low: 2.0,
            dyn_ece_high: 2.0,
            dyn_ece_low: 2.0,
            lp_cost: 0.0,
            bias_filter: 0.5,
            disturbance_model: DisturbanceModel::OutputStep,
            disturbance_tau_min: 0.0,
            analyzer_delay_min: 0.0,
            prediction_start_min: 0.0,
            is_integrating: false,
            is_intermittent: false,
            intermittent_timeout_min: 60.0,
            ramp_horizon_min: 60.0,
            ramp_max_imbalance: 0.0,
            ramp_rotation: 1.0,
            validity_low: None,
            validity_high: None,
            transform: VariableTransform::None,
            low_low: 0.0,
            low: 10.0,
            high: 90.0,
            high_high: 100.0,
        }
    }

    pub fn sync_defaults(&mut self) {
        if self.rank == 0 {
            self.rank = 1;
        }
        if self.rank_low == 0 {
            self.rank_low = self.rank;
        }
        if !self.dyn_ece_high.is_finite() || self.dyn_ece_high <= 0.0 {
            self.dyn_ece_high = self.ece_high.max(1e-4);
        }
        if !self.dyn_ece_low.is_finite() || self.dyn_ece_low <= 0.0 {
            self.dyn_ece_low = self.ece_low.max(1e-4);
        }
        if !self.intermittent_timeout_min.is_finite() || self.intermittent_timeout_min <= 0.0 {
            self.intermittent_timeout_min = 60.0;
        }
        if !self.ramp_horizon_min.is_finite() || self.ramp_horizon_min <= 0.0 {
            self.ramp_horizon_min = 60.0;
        }
        if !self.ramp_rotation.is_finite() || self.ramp_rotation <= 0.0 {
            self.ramp_rotation = 1.0;
        }
    }
}

/// Steady-state MV optimization objective type (DMC3-style `Min Cost` vs `Min Movement` vs `Target`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum MvOptType {
    /// Minimize linear economic LP cost (`lp_cost * u_ss`) inside the feasible constraint region.
    #[default]
    MinCost,
    /// Minimize steady-state movement (`Δu_ss²`) — MV only moves to keep CVs inside limits.
    MinMove,
    /// Track an explicit ideal resting value (`target` with `target_weight`).
    Target,
}

impl MvOptType {
    pub const ALL: &'static [MvOptType] = &[MvOptType::MinCost, MvOptType::MinMove, MvOptType::Target];

    pub fn label(self) -> &'static str {
        match self {
            MvOptType::MinCost => "Min Cost",
            MvOptType::MinMove => "Min Move",
            MvOptType::Target => "Target",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StudioMv {
    pub name: String,
    pub description: String,
    pub units: String,
    pub weight_r: f64,
    pub max_move: f64,
    /// Optional asymmetric downward rate limit per scan (0.0 = symmetric = `max_move`).
    #[serde(default)]
    pub max_move_down: f64,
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
    #[serde(default = "default_typical_move")]
    pub typical_move: f64,
    #[serde(default)]
    pub opt_type: MvOptType,
    pub lp_cost: f64,
    pub lp_quad_cost: f64,
    pub target: Option<f64>,
    pub target_weight: f64,
    pub low_low: f64,
    pub low: f64,
    pub high: f64,
    pub high_high: f64,
}

impl StudioMv {
    pub fn effective_lp_cost(&self) -> f64 {
        match self.opt_type {
            MvOptType::MinCost => self.lp_cost,
            MvOptType::MinMove | MvOptType::Target => 0.0,
        }
    }

    pub fn effective_quad_cost(&self) -> f64 {
        match self.opt_type {
            MvOptType::MinCost => self.lp_quad_cost.max(1e-6),
            MvOptType::MinMove => self.lp_quad_cost.max(1.0),
            MvOptType::Target => self.lp_quad_cost.max(1e-6),
        }
    }

    pub fn effective_target_weight(&self) -> f64 {
        match self.opt_type {
            MvOptType::Target => self.target_weight.max(1.0),
            MvOptType::MinCost | MvOptType::MinMove => 0.0,
        }
    }

    pub fn effective_max_move_down(&self) -> f64 {
        if self.max_move_down.is_finite() && self.max_move_down > 0.0 {
            self.max_move_down
        } else {
            self.max_move.max(0.0)
        }
    }

    pub fn new(index: usize) -> Self {
        Self {
            name: format!("MV{}", index),
            description: String::new(),
            units: "%".to_string(),
            weight_r: 1.0,
            max_move: 5.0,
            max_move_down: 0.0,
            max_ss_move: 0.0,
            min_move: 0.0,
            mv_pv_tol: 0.0,
            validity_low: None,
            validity_high: None,
            typical_move: 5.0,
            opt_type: MvOptType::MinCost,
            lp_cost: 0.0,
            lp_quad_cost: 1e-4,
            target: None,
            target_weight: 0.0,
            low_low: 0.0,
            low: 10.0,
            high: 90.0,
            high_high: 100.0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StudioDv {
    pub name: String,
    pub description: String,
    pub units: String,
    #[serde(default = "default_typical_move")]
    pub typical_move: f64,
    #[serde(default)]
    pub validity_low: Option<f64>,
    #[serde(default)]
    pub validity_high: Option<f64>,
    pub low: f64,
    pub high: f64,
}

impl StudioDv {
    pub fn new(index: usize) -> Self {
        Self {
            name: format!("DV{}", index),
            description: String::new(),
            units: "m3/h".to_string(),
            typical_move: 10.0,
            validity_low: None,
            validity_high: None,
            low: 0.0,
            high: 100.0,
        }
    }
}

fn default_separator() -> String {
    ":".to_string()
}

/// Persisted OPC UA server naming & per-node override settings for Deployment.
/// AuTHRity acts as the OPC UA Server; the plant DCS connects as an OPC UA Client (Pure RCAS).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DeployConfig {
    /// Optional custom OPC UA namespace URI (blank = `urn:authrity:plant:<clean_name>`).
    #[serde(default)]
    pub namespace_uri: String,
    /// Optional global NodeId prefix (e.g. `"DC4."` or `"Unit2/"`). Blank = variable name directly.
    #[serde(default)]
    pub node_prefix: String,
    /// Separator between variable name and parameter suffix (default `":"`, e.g. `TC_REBOIL_SP:PV`).
    #[serde(default = "default_separator")]
    pub separator: String,
    /// Optional per-node NodeId overrides keyed by logical key (e.g. `"SYS:WhyOff"`, `"MV:TC_REBOIL_SP:SP"`).
    #[serde(default)]
    pub io_overrides: BTreeMap<String, String>,
}

impl Default for DeployConfig {
    fn default() -> Self {
        Self {
            namespace_uri: String::new(),
            node_prefix: String::new(),
            separator: ":".to_string(),
            io_overrides: BTreeMap::new(),
        }
    }
}

impl DeployConfig {
    pub fn effective_namespace(&self, clean_name: &str) -> String {
        let trimmed = self.namespace_uri.trim();
        if trimmed.is_empty() {
            format!("urn:authrity:plant:{}", clean_name)
        } else {
            trimmed.to_string()
        }
    }

    pub fn effective_separator(&self) -> &str {
        if self.separator.is_empty() {
            ":"
        } else {
            self.separator.as_str()
        }
    }

    pub fn default_object_id(&self, base: &str) -> String {
        format!("{}{}", self.node_prefix.trim(), base)
    }

    pub fn default_node_id(&self, base: &str, suffix: &str) -> String {
        format!(
            "{}{}{}{}",
            self.node_prefix.trim(),
            base,
            self.effective_separator(),
            suffix
        )
    }

    pub fn resolve(&self, logical_key: &str, base: &str, suffix: &str) -> String {
        if let Some(custom) = self.io_overrides.get(logical_key) {
            let trimmed = custom.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
        self.default_node_id(base, suffix)
    }

    pub fn is_overridden(&self, logical_key: &str) -> bool {
        self.io_overrides
            .get(logical_key)
            .map(|v| !v.trim().is_empty())
            .unwrap_or(false)
    }

    pub fn set_override(&mut self, logical_key: &str, raw_value: &str, default_id: &str) {
        let trimmed = raw_value.trim();
        if trimmed.is_empty() || trimmed == default_id {
            self.io_overrides.remove(logical_key);
        } else {
            self.io_overrides
                .insert(logical_key.to_string(), trimmed.to_string());
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IoCategory {
    System,
    Mv,
    Dv,
    Cv,
}

impl IoCategory {
    pub fn label(self) -> &'static str {
        match self {
            IoCategory::System => "System",
            IoCategory::Mv => "MV",
            IoCategory::Dv => "DV",
            IoCategory::Cv => "CV",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IoDirection {
    /// DCS Client writes measurement / mode into AuTHRity OPC UA Server.
    DcsToApc,
    /// AuTHRity APC Engine publishes target / diagnostic / status for DCS or HMI to read.
    ApcToDcs,
    /// Shared setpoint / operator limit / mode request tag.
    Bidirectional,
}

impl IoDirection {
    pub fn label(self) -> &'static str {
        match self {
            IoDirection::DcsToApc => "DCS -> APC",
            IoDirection::ApcToDcs => "APC -> DCS",
            IoDirection::Bidirectional => "DCS <-> APC",
        }
    }
}

#[derive(Debug, Clone)]
pub struct IoRow {
    pub variable: String,
    pub category: IoCategory,
    pub parameter: String,
    pub direction: IoDirection,
    pub is_dcs_interface: bool,
    pub data_type: &'static str,
    pub logical_key: String,
    pub default_node_id: String,
    pub effective_node_id: String,
    pub is_overridden: bool,
    pub initial_value: String,
    pub description: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeployCheckSeverity {
    Ok,
    Warn,
    Error,
}

#[derive(Debug, Clone)]
pub struct DeployCheck {
    pub severity: DeployCheckSeverity,
    pub title: String,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StudioModel {
    pub name: String,
    pub description: String,
    pub version: String,
    pub kind: ModelKind,

    // Tuning
    pub sample_time: f64,
    pub prediction_horizon: usize,
    pub control_horizon: usize,
    pub solver_tolerance: f64,
    pub max_iterations: usize,
    #[serde(default)]
    pub robustness: f64,
    #[serde(default = "default_true")]
    pub move_blocking: bool,
    #[serde(default)]
    pub watchdog: WatchdogConfig,
    #[serde(default)]
    pub deploy: DeployConfig,

    // Variables
    pub cvs: Vec<StudioCv>,
    pub mvs: Vec<StudioMv>,
    pub dvs: Vec<StudioDv>,

    // Parametric FOPDT physics [cv][mv] and [cv][dv]
    pub gain: Vec<Vec<f64>>,
    pub tau: Vec<Vec<f64>>,
    pub dead_time: Vec<Vec<f64>>,
    pub gain_dv: Vec<Vec<f64>>,
    pub tau_dv: Vec<Vec<f64>>,
    pub dead_time_dv: Vec<Vec<f64>>,

    // Explicit step-response curves [cv][mv][t] and [cv][dv][t]
    pub step_coefficients: Vec<Vec<Vec<f64>>>,
    pub dv_coefficients: Vec<Vec<Vec<f64>>>,

    // Non-destructive Master Curve Operations & Lock metadata [cv][mv] and [cv][dv]
    #[serde(default)]
    pub mv_cell_meta: Vec<Vec<MasterCellMeta>>,
    #[serde(default)]
    pub dv_cell_meta: Vec<Vec<MasterCellMeta>>,
}

impl Default for StudioModel {
    fn default() -> Self {
        // Starter 2x2 Debutanizer-like example so plots and simulator work out of the box
        let mut m = Self {
            name: "New_DMC_Controller".to_string(),
            description: "Created in AuTHRity Model Studio".to_string(),
            version: "1.3".to_string(),
            kind: ModelKind::Parametric,
            sample_time: 10.0,
            prediction_horizon: 30,
            control_horizon: 10,
            solver_tolerance: 1e-5,
            max_iterations: 100,
            robustness: 0.0,
            move_blocking: true,
            watchdog: WatchdogConfig::default(),
            deploy: DeployConfig::default(),
            cvs: vec![
                StudioCv {
                    name: "Top_Comp".to_string(),
                    description: "Top Product Composition".to_string(),
                    units: "mol%".to_string(),
                    rank: 1,
                    rank_low: 1,
                    ece_high: 0.5,
                    ece_low: 1.0,
                    dyn_ece_high: 0.5,
                    dyn_ece_low: 1.0,
                    lp_cost: 0.0,
                    bias_filter: 0.5,
                    disturbance_model: DisturbanceModel::OutputStep,
                    disturbance_tau_min: 0.0,
                    analyzer_delay_min: 0.0,
                    prediction_start_min: 0.0,
                    is_integrating: false,
                    is_intermittent: false,
                    intermittent_timeout_min: 60.0,
                    ramp_horizon_min: 60.0,
                    ramp_max_imbalance: 0.0,
                    ramp_rotation: 1.0,
                    validity_low: None,
                    validity_high: None,
                    transform: VariableTransform::None,
                    low_low: 90.0,
                    low: 94.0,
                    high: 98.0,
                    high_high: 100.0,
                },
                StudioCv {
                    name: "Btm_Temp".to_string(),
                    description: "Bottom Tray Temperature".to_string(),
                    units: "degC".to_string(),
                    rank: 2,
                    rank_low: 2,
                    ece_high: 1.5,
                    ece_low: 2.0,
                    dyn_ece_high: 1.5,
                    dyn_ece_low: 2.0,
                    lp_cost: 0.0,
                    bias_filter: 0.5,
                    disturbance_model: DisturbanceModel::OutputStep,
                    disturbance_tau_min: 0.0,
                    analyzer_delay_min: 0.0,
                    prediction_start_min: 0.0,
                    is_integrating: false,
                    is_intermittent: false,
                    intermittent_timeout_min: 60.0,
                    ramp_horizon_min: 60.0,
                    ramp_max_imbalance: 0.0,
                    ramp_rotation: 1.0,
                    validity_low: None,
                    validity_high: None,
                    transform: VariableTransform::None,
                    low_low: 100.0,
                    low: 115.0,
                    high: 140.0,
                    high_high: 150.0,
                },
            ],
            mvs: vec![
                StudioMv {
                    name: "Reflux".to_string(),
                    description: "Reflux Flow".to_string(),
                    units: "m3/h".to_string(),
                    weight_r: 0.5,
                    max_move: 3.0,
                    max_move_down: 0.0,
                    max_ss_move: 0.0,
                    min_move: 0.0,
                    mv_pv_tol: 0.0,
                    validity_low: None,
                    validity_high: None,
                    typical_move: 10.0,
                    opt_type: MvOptType::MinCost,
                    lp_cost: 0.5,
                    lp_quad_cost: 1e-4,
                    target: None,
                    target_weight: 0.0,
                    low_low: 20.0,
                    low: 40.0,
                    high: 120.0,
                    high_high: 140.0,
                },
                StudioMv {
                    name: "Steam".to_string(),
                    description: "Reboiler Steam".to_string(),
                    units: "t/h".to_string(),
                    weight_r: 0.5,
                    max_move: 2.0,
                    max_move_down: 0.0,
                    max_ss_move: 0.0,
                    min_move: 0.0,
                    mv_pv_tol: 0.0,
                    validity_low: None,
                    validity_high: None,
                    typical_move: 5.0,
                    opt_type: MvOptType::MinCost,
                    lp_cost: 2.0,
                    lp_quad_cost: 1e-4,
                    target: None,
                    target_weight: 0.0,
                    low_low: 10.0,
                    low: 20.0,
                    high: 80.0,
                    high_high: 95.0,
                },
            ],
            dvs: vec![StudioDv {
                name: "Feed_Flow".to_string(),
                description: "Column Feed Rate".to_string(),
                units: "m3/h".to_string(),
                typical_move: 10.0,
                validity_low: None,
                validity_high: None,
                low: 80.0,
                high: 200.0,
            }],
            gain: vec![vec![0.18, -0.25], vec![-0.35, 0.90]],
            tau: vec![vec![70.0, 50.0], vec![60.0, 40.0]],
            dead_time: vec![vec![20.0, 10.0], vec![10.0, 10.0]],
            gain_dv: vec![vec![-0.08], vec![-0.12]],
            tau_dv: vec![vec![60.0], vec![50.0]],
            dead_time_dv: vec![vec![20.0], vec![10.0]],
            step_coefficients: Vec::new(),
            dv_coefficients: Vec::new(),
            mv_cell_meta: Vec::new(),
            dv_cell_meta: Vec::new(),
        };
        m.materialize_fopdt_to_step_coefficients();
        m.kind = ModelKind::StepResponse;
        m
    }
}

impl StudioModel {
    pub fn tss_minutes(&self) -> f64 {
        (self.prediction_horizon as f64 * self.sample_time) / 60.0
    }

    /// Resize all physics matrices and step-response arrays to match CV/MV/DV counts and horizon.
    pub fn sync_dimensions(&mut self) {
        let n_cv = self.cvs.len();
        let n_mv = self.mvs.len();
        let n_dv = self.dvs.len();
        let p = self.prediction_horizon.max(2);
        self.prediction_horizon = p;
        self.control_horizon = self.control_horizon.clamp(1, p);

        resize_2d(&mut self.gain, n_cv, n_mv, 0.0);
        resize_2d(&mut self.tau, n_cv, n_mv, 60.0);
        resize_2d(&mut self.dead_time, n_cv, n_mv, 0.0);

        resize_2d(&mut self.gain_dv, n_cv, n_dv, 0.0);
        resize_2d(&mut self.tau_dv, n_cv, n_dv, 60.0);
        resize_2d(&mut self.dead_time_dv, n_cv, n_dv, 0.0);

        for cv in &mut self.cvs {
            cv.sync_defaults();
        }
        resize_3d(&mut self.step_coefficients, n_cv, n_mv, p);
        resize_3d(&mut self.dv_coefficients, n_cv, n_dv, p);

        self.mv_cell_meta.resize(n_cv, vec![MasterCellMeta::default(); n_mv]);
        for row in &mut self.mv_cell_meta {
            row.resize(n_mv, MasterCellMeta::default());
        }
        self.dv_cell_meta.resize(n_cv, vec![MasterCellMeta::default(); n_dv]);
        for row in &mut self.dv_cell_meta {
            row.resize(n_dv, MasterCellMeta::default());
        }
    }

    pub fn remove_cv_row(&mut self, idx: usize) {
        if idx >= self.cvs.len() {
            return;
        }
        self.cvs.remove(idx);
        if idx < self.gain.len() { self.gain.remove(idx); }
        if idx < self.tau.len() { self.tau.remove(idx); }
        if idx < self.dead_time.len() { self.dead_time.remove(idx); }
        if idx < self.gain_dv.len() { self.gain_dv.remove(idx); }
        if idx < self.tau_dv.len() { self.tau_dv.remove(idx); }
        if idx < self.dead_time_dv.len() { self.dead_time_dv.remove(idx); }
        if idx < self.step_coefficients.len() { self.step_coefficients.remove(idx); }
        if idx < self.dv_coefficients.len() { self.dv_coefficients.remove(idx); }
        if idx < self.mv_cell_meta.len() { self.mv_cell_meta.remove(idx); }
        if idx < self.dv_cell_meta.len() { self.dv_cell_meta.remove(idx); }
        self.sync_dimensions();
    }

    pub fn remove_mv_col(&mut self, idx: usize) {
        if idx >= self.mvs.len() {
            return;
        }
        self.mvs.remove(idx);
        for r in &mut self.gain { if idx < r.len() { r.remove(idx); } }
        for r in &mut self.tau { if idx < r.len() { r.remove(idx); } }
        for r in &mut self.dead_time { if idx < r.len() { r.remove(idx); } }
        for r in &mut self.step_coefficients { if idx < r.len() { r.remove(idx); } }
        for r in &mut self.mv_cell_meta { if idx < r.len() { r.remove(idx); } }
        self.sync_dimensions();
    }

    pub fn remove_dv_col(&mut self, idx: usize) {
        if idx >= self.dvs.len() {
            return;
        }
        self.dvs.remove(idx);
        for r in &mut self.gain_dv { if idx < r.len() { r.remove(idx); } }
        for r in &mut self.tau_dv { if idx < r.len() { r.remove(idx); } }
        for r in &mut self.dead_time_dv { if idx < r.len() { r.remove(idx); } }
        for r in &mut self.dv_coefficients { if idx < r.len() { r.remove(idx); } }
        for r in &mut self.dv_cell_meta { if idx < r.len() { r.remove(idx); } }
        self.sync_dimensions();
    }

    /// Reorder a CV row (`from -> to`) keeping all gain, parametric, step-response, and cell-meta arrays in lockstep.
    pub fn move_cv_row(&mut self, from: usize, to: usize) {
        self.sync_dimensions();
        let n = self.cvs.len();
        if from >= n || to >= n || from == to {
            return;
        }
        fn mv_item<T>(v: &mut Vec<T>, from: usize, to: usize) {
            if from < v.len() && to < v.len() {
                let item = v.remove(from);
                v.insert(to, item);
            }
        }
        mv_item(&mut self.cvs, from, to);
        mv_item(&mut self.gain, from, to);
        mv_item(&mut self.tau, from, to);
        mv_item(&mut self.dead_time, from, to);
        mv_item(&mut self.gain_dv, from, to);
        mv_item(&mut self.tau_dv, from, to);
        mv_item(&mut self.dead_time_dv, from, to);
        mv_item(&mut self.step_coefficients, from, to);
        mv_item(&mut self.dv_coefficients, from, to);
        mv_item(&mut self.mv_cell_meta, from, to);
        mv_item(&mut self.dv_cell_meta, from, to);
    }

    /// Reorder an MV column (`from -> to`) keeping all gain, parametric, step-response, and cell-meta arrays in lockstep.
    pub fn move_mv_col(&mut self, from: usize, to: usize) {
        self.sync_dimensions();
        let n = self.mvs.len();
        if from >= n || to >= n || from == to {
            return;
        }
        fn mv_item<T>(v: &mut Vec<T>, from: usize, to: usize) {
            if from < v.len() && to < v.len() {
                let item = v.remove(from);
                v.insert(to, item);
            }
        }
        mv_item(&mut self.mvs, from, to);
        for r in &mut self.gain { mv_item(r, from, to); }
        for r in &mut self.tau { mv_item(r, from, to); }
        for r in &mut self.dead_time { mv_item(r, from, to); }
        for r in &mut self.step_coefficients { mv_item(r, from, to); }
        for r in &mut self.mv_cell_meta { mv_item(r, from, to); }
    }

    /// Reorder a DV column (`from -> to`) keeping all DV gain, parametric, step-response, and cell-meta arrays in lockstep.
    pub fn move_dv_col(&mut self, from: usize, to: usize) {
        self.sync_dimensions();
        let n = self.dvs.len();
        if from >= n || to >= n || from == to {
            return;
        }
        fn mv_item<T>(v: &mut Vec<T>, from: usize, to: usize) {
            if from < v.len() && to < v.len() {
                let item = v.remove(from);
                v.insert(to, item);
            }
        }
        mv_item(&mut self.dvs, from, to);
        for r in &mut self.gain_dv { mv_item(r, from, to); }
        for r in &mut self.tau_dv { mv_item(r, from, to); }
        for r in &mut self.dead_time_dv { mv_item(r, from, to); }
        for r in &mut self.dv_coefficients { mv_item(r, from, to); }
        for r in &mut self.dv_cell_meta { mv_item(r, from, to); }
    }

    /// Ensure `base_curve` is captured for `(cv_i, in_j, is_dv)` before applying non-destructive CurveOps.
    pub fn ensure_cell_base_curve(&mut self, cv_i: usize, in_j: usize, is_dv: bool) {
        self.sync_dimensions();
        if self.kind == ModelKind::Parametric {
            self.materialize_fopdt_to_step_coefficients();
            self.kind = ModelKind::StepResponse;
        }
        let current = if is_dv {
            self.dv_coefficients[cv_i][in_j].clone()
        } else {
            self.step_coefficients[cv_i][in_j].clone()
        };
        let meta = if is_dv {
            &mut self.dv_cell_meta[cv_i][in_j]
        } else {
            &mut self.mv_cell_meta[cv_i][in_j]
        };
        if meta.base_curve.is_empty() {
            meta.base_curve = current;
        }
    }

    /// Deterministically replay `base_curve` + enabled `ops` into `step_coefficients` / `dv_coefficients`.
    pub fn recompute_cell_curve(&mut self, cv_i: usize, in_j: usize, is_dv: bool) {
        self.sync_dimensions();
        if self.kind == ModelKind::Parametric {
            self.materialize_fopdt_to_step_coefficients();
            self.kind = ModelKind::StepResponse;
        }
        let ts = self.sample_time.max(0.1);
        let p = self.prediction_horizon.max(2);
        let is_int = self.cvs[cv_i].is_integrating;
        let (base, ops) = if is_dv {
            let m = &mut self.dv_cell_meta[cv_i][in_j];
            if m.base_curve.is_empty() {
                m.base_curve = self.dv_coefficients[cv_i][in_j].clone();
            }
            (m.base_curve.clone(), m.ops.clone())
        } else {
            let m = &mut self.mv_cell_meta[cv_i][in_j];
            if m.base_curve.is_empty() {
                m.base_curve = self.step_coefficients[cv_i][in_j].clone();
            }
            (m.base_curve.clone(), m.ops.clone())
        };
        let effective = apply_curve_ops(&base, &ops, ts, p, is_int);
        let ss = effective.last().copied().unwrap_or(0.0);
        if is_dv {
            self.dv_coefficients[cv_i][in_j] = effective;
            self.gain_dv[cv_i][in_j] = ss;
        } else {
            self.step_coefficients[cv_i][in_j] = effective;
            self.gain[cv_i][in_j] = ss;
        }
    }

    /// Discard all CurveOps on a cell and restore its exact pre-edit base curve.
    pub fn reset_cell_to_base(&mut self, cv_i: usize, in_j: usize, is_dv: bool) {
        self.sync_dimensions();
        let base_opt = if is_dv {
            let m = &mut self.dv_cell_meta[cv_i][in_j];
            m.ops.clear();
            (!m.base_curve.is_empty()).then(|| m.base_curve.clone())
        } else {
            let m = &mut self.mv_cell_meta[cv_i][in_j];
            m.ops.clear();
            (!m.base_curve.is_empty()).then(|| m.base_curve.clone())
        };
        if let Some(mut base) = base_opt {
            let last = base.last().copied().unwrap_or(0.0);
            base.resize(self.prediction_horizon, last);
            if is_dv {
                self.dv_coefficients[cv_i][in_j] = base;
                self.gain_dv[cv_i][in_j] = last;
            } else {
                self.step_coefficients[cv_i][in_j] = base;
                self.gain[cv_i][in_j] = last;
            }
        }
    }

    /// Zero out a cell cleanly (preserving lock state, clearing ops & base curve).
    pub fn zero_cell(&mut self, cv_i: usize, in_j: usize, is_dv: bool) {
        self.sync_dimensions();
        if self.kind == ModelKind::Parametric {
            self.materialize_fopdt_to_step_coefficients();
            self.kind = ModelKind::StepResponse;
        }
        let zeros = vec![0.0; self.prediction_horizon];
        if is_dv {
            self.gain_dv[cv_i][in_j] = 0.0;
            self.dv_coefficients[cv_i][in_j] = zeros.clone();
            self.dv_cell_meta[cv_i][in_j].base_curve = zeros;
            self.dv_cell_meta[cv_i][in_j].ops.clear();
        } else {
            self.gain[cv_i][in_j] = 0.0;
            self.step_coefficients[cv_i][in_j] = zeros.clone();
            self.mv_cell_meta[cv_i][in_j].base_curve = zeros;
            self.mv_cell_meta[cv_i][in_j].ops.clear();
        }
    }

    /// Update Master Model `sample_time` (seconds) and `TTSS` (minutes) together,
    /// cleanly time-resampling all existing StepResponse curves onto the new `(Ts, P)` grid!
    pub fn set_timing(&mut self, new_sample_time_sec: f64, new_ttss_min: f64) {
        let old_ts = self.sample_time.max(0.1);
        let new_ts = new_sample_time_sec.clamp(0.5, 600.0);
        let new_p = ((new_ttss_min.max(0.5) * 60.0) / new_ts)
            .round()
            .clamp(5.0, 600.0) as usize;

        if self.kind == ModelKind::StepResponse {
            self.sync_dimensions();
            for i in 0..self.cvs.len() {
                let is_int = self.cvs[i].is_integrating;
                for j in 0..self.mvs.len() {
                    if !self.mv_cell_meta[i][j].base_curve.is_empty() {
                        let resampled_base = resample_step_curve(
                            &self.mv_cell_meta[i][j].base_curve,
                            old_ts,
                            new_ts,
                            new_p,
                            is_int,
                        );
                        self.mv_cell_meta[i][j].base_curve = resampled_base.clone();
                        self.step_coefficients[i][j] = apply_curve_ops(
                            &resampled_base,
                            &self.mv_cell_meta[i][j].ops,
                            new_ts,
                            new_p,
                            is_int,
                        );
                    } else {
                        self.step_coefficients[i][j] = resample_step_curve(
                            &self.step_coefficients[i][j],
                            old_ts,
                            new_ts,
                            new_p,
                            is_int,
                        );
                    }
                }
                for d in 0..self.dvs.len() {
                    if !self.dv_cell_meta[i][d].base_curve.is_empty() {
                        let resampled_base = resample_step_curve(
                            &self.dv_cell_meta[i][d].base_curve,
                            old_ts,
                            new_ts,
                            new_p,
                            is_int,
                        );
                        self.dv_cell_meta[i][d].base_curve = resampled_base.clone();
                        self.dv_coefficients[i][d] = apply_curve_ops(
                            &resampled_base,
                            &self.dv_cell_meta[i][d].ops,
                            new_ts,
                            new_p,
                            is_int,
                        );
                    } else {
                        self.dv_coefficients[i][d] = resample_step_curve(
                            &self.dv_coefficients[i][d],
                            old_ts,
                            new_ts,
                            new_p,
                            is_int,
                        );
                    }
                }
            }
        }

        self.sample_time = new_ts;
        self.prediction_horizon = new_p;
        self.control_horizon = self.control_horizon.clamp(1, new_p);
        self.sync_dimensions();
    }

    /// Populate explicit `step_coefficients` and `dv_coefficients` from current FOPDT parameters.
    pub fn materialize_fopdt_to_step_coefficients(&mut self) {
        self.sync_dimensions();
        let p = self.prediction_horizon;
        let ts = self.sample_time.max(0.1);
        for i in 0..self.cvs.len() {
            for j in 0..self.mvs.len() {
                self.step_coefficients[i][j] =
                    fopdt_curve(self.gain[i][j], self.tau[i][j], self.dead_time[i][j], ts, p);
            }
            for d in 0..self.dvs.len() {
                self.dv_coefficients[i][d] = fopdt_curve(
                    self.gain_dv[i][d],
                    self.tau_dv[i][d],
                    self.dead_time_dv[i][d],
                    ts,
                    p,
                );
            }
        }
    }

    /// Return the active MV step response curves `[cv][mv][t]` for plotting / simulation.
    pub fn active_mv_curves(&self) -> Vec<Vec<Vec<f64>>> {
        let p = self.prediction_horizon.max(2);
        let ts = self.sample_time.max(0.1);
        match self.kind {
            ModelKind::Parametric => (0..self.cvs.len())
                .map(|i| {
                    (0..self.mvs.len())
                        .map(|j| {
                            let k = self.gain.get(i).and_then(|r| r.get(j)).copied().unwrap_or(0.0);
                            let tau = self.tau.get(i).and_then(|r| r.get(j)).copied().unwrap_or(60.0);
                            let theta = self
                                .dead_time
                                .get(i)
                                .and_then(|r| r.get(j))
                                .copied()
                                .unwrap_or(0.0);
                            fopdt_curve(k, tau, theta, ts, p)
                        })
                        .collect()
                })
                .collect(),
            ModelKind::StepResponse => (0..self.cvs.len())
                .map(|i| {
                    (0..self.mvs.len())
                        .map(|j| {
                            let mut c = self
                                .step_coefficients
                                .get(i)
                                .and_then(|r| r.get(j))
                                .cloned()
                                .unwrap_or_else(|| vec![0.0; p]);
                            let last = c.last().copied().unwrap_or(0.0);
                            c.resize(p, last);
                            c
                        })
                        .collect()
                })
                .collect(),
        }
    }

    /// Return the active DV step response curves `[cv][dv][t]`.
    pub fn active_dv_curves(&self) -> Vec<Vec<Vec<f64>>> {
        if self.dvs.is_empty() {
            return Vec::new();
        }
        let p = self.prediction_horizon.max(2);
        let ts = self.sample_time.max(0.1);
        match self.kind {
            ModelKind::Parametric => (0..self.cvs.len())
                .map(|i| {
                    (0..self.dvs.len())
                        .map(|d| {
                            let k = self.gain_dv.get(i).and_then(|r| r.get(d)).copied().unwrap_or(0.0);
                            let tau = self.tau_dv.get(i).and_then(|r| r.get(d)).copied().unwrap_or(60.0);
                            let theta = self
                                .dead_time_dv
                                .get(i)
                                .and_then(|r| r.get(d))
                                .copied()
                                .unwrap_or(0.0);
                            fopdt_curve(k, tau, theta, ts, p)
                        })
                        .collect()
                })
                .collect(),
            ModelKind::StepResponse => (0..self.cvs.len())
                .map(|i| {
                    (0..self.dvs.len())
                        .map(|d| {
                            let mut c = self
                                .dv_coefficients
                                .get(i)
                                .and_then(|r| r.get(d))
                                .cloned()
                                .unwrap_or_else(|| vec![0.0; p]);
                            let last = c.last().copied().unwrap_or(0.0);
                            c.resize(p, last);
                            c
                        })
                        .collect()
                })
                .collect(),
        }
    }
}

/// Scaled Non-Square RGA & SVD conditioning analysis for either the full CV × MV matrix
/// or a user-selected sub-matrix (e.g. a 2×2 product-quality block).
#[derive(Debug, Clone)]
pub struct RgaAnalysis {
    pub cv_indices: Vec<usize>,
    pub mv_indices: Vec<usize>,
    pub g_raw: DMatrix<f64>,
    pub g_scaled: DMatrix<f64>,
    pub rga: DMatrix<f64>,
    pub singular_values: Vec<f64>,
    pub cond_scaled: f64,
    pub cond_raw: f64,
    pub max_abs_rga: f64,
    pub rga_number: f64,
    pub is_square: bool,
}

#[derive(Debug, Clone)]
pub struct GainDiffRow {
    pub cv_name: String,
    pub input_name: String,
    pub is_dv: bool,
    pub active_k: f64,
    pub ref_k: f64,
    pub delta_k: f64,
}

#[derive(Debug, Clone)]
pub struct TuningDiffRow {
    pub variable: String,
    pub role: &'static str,
    pub parameter: String,
    pub active_val: String,
    pub ref_val: String,
}

#[derive(Debug, Clone, Default)]
pub struct ControllerDiffSummary {
    pub added_cvs: Vec<String>,
    pub removed_cvs: Vec<String>,
    pub added_mvs: Vec<String>,
    pub removed_mvs: Vec<String>,
    pub added_dvs: Vec<String>,
    pub removed_dvs: Vec<String>,
    pub gain_diffs: Vec<GainDiffRow>,
    pub tuning_diffs: Vec<TuningDiffRow>,
}

impl ControllerDiffSummary {
    pub fn total_changes(&self) -> usize {
        self.added_cvs.len()
            + self.removed_cvs.len()
            + self.added_mvs.len()
            + self.removed_mvs.len()
            + self.added_dvs.len()
            + self.removed_dvs.len()
            + self.gain_diffs.len()
            + self.tuning_diffs.len()
    }
}

impl StudioModel {
    fn cv_scaling_span(cv: &StudioCv) -> f64 {
        let op_span = (cv.high - cv.low).abs();
        if op_span > 1e-6 {
            return op_span;
        }
        let eng_span = (cv.high_high - cv.low_low).abs();
        if eng_span > 1e-6 {
            return eng_span;
        }
        1.0
    }

    /// Steady-state gain (or tail ramp rate EU/min for integrating CVs) for a step curve.
    pub fn steady_or_ramp_gain(curve: &[f64], ts_sec: f64, is_integrating: bool) -> f64 {
        if curve.is_empty() {
            return 0.0;
        }
        if is_integrating && curve.len() >= 3 && ts_sec > 0.0 {
            let n = curve.len();
            let tail_span = (n / 5).clamp(2, 12).min(n - 1);
            let dy = curve[n - 1] - curve[n - 1 - tail_span];
            let dt_min = (tail_span as f64 * ts_sec) / 60.0;
            if dt_min > 1e-9 {
                dy / dt_min
            } else {
                0.0
            }
        } else {
            *curve.last().unwrap_or(&0.0)
        }
    }

    /// Scaled Non-Square RGA via Moore-Penrose pseudoinverse `Lambda = Gs ∘ (Gs+)^T`
    /// and SVD conditioning for an arbitrary subset of CVs and MVs.
    pub fn analyze_rga_submatrix(
        &self,
        cv_indices: &[usize],
        mv_indices: &[usize],
    ) -> Option<RgaAnalysis> {
        let cv_idx: Vec<usize> = cv_indices
            .iter()
            .copied()
            .filter(|&i| i < self.cvs.len())
            .collect();
        let mv_idx: Vec<usize> = mv_indices
            .iter()
            .copied()
            .filter(|&j| j < self.mvs.len())
            .collect();
        let m = cv_idx.len();
        let n = mv_idx.len();
        if m == 0 || n == 0 {
            return None;
        }

        let curves = self.active_mv_curves();
        let ts = self.sample_time.max(0.1);
        let mut g_raw = DMatrix::zeros(m, n);
        let mut g_scaled = DMatrix::zeros(m, n);

        for (ri, &ci) in cv_idx.iter().enumerate() {
            let cv = &self.cvs[ci];
            let cv_span = Self::cv_scaling_span(cv);
            for (cj, &mj) in mv_idx.iter().enumerate() {
                let mv = &self.mvs[mj];
                let mv_move = mv.typical_move.abs().max(1e-6);
                let raw_k = Self::steady_or_ramp_gain(&curves[ci][mj], ts, cv.is_integrating);
                g_raw[(ri, cj)] = raw_k;
                g_scaled[(ri, cj)] = raw_k * (mv_move / cv_span);
            }
        }

        let svd_scaled = g_scaled.clone().svd(true, true);
        let singular_values: Vec<f64> = svd_scaled.singular_values.iter().copied().collect();
        let smax = singular_values.first().copied().unwrap_or(0.0);
        let smin = singular_values.last().copied().unwrap_or(0.0);
        let cond_scaled = if smax <= 1e-12 || smin <= 1e-12 {
            f64::INFINITY
        } else {
            smax / smin
        };

        let svd_raw = g_raw.clone().svd(false, false);
        let rmax = svd_raw.singular_values.max();
        let rmin = svd_raw.singular_values.min();
        let cond_raw = if rmax <= 1e-12 || rmin <= 1e-12 {
            f64::INFINITY
        } else {
            rmax / rmin
        };

        let tol = (smax * 1e-10).max(1e-12);
        let rga = match svd_scaled.pseudo_inverse(tol) {
            Ok(pinv) => g_scaled.component_mul(&pinv.transpose()),
            Err(_) => DMatrix::zeros(m, n),
        };

        let mut max_abs_rga = 0.0_f64;
        for v in rga.iter() {
            if v.is_finite() {
                max_abs_rga = max_abs_rga.max(v.abs());
            }
        }

        let rga_number = if m == n {
            let mut sum = 0.0;
            for i in 0..m {
                for j in 0..n {
                    let target = if i == j { 1.0 } else { 0.0 };
                    sum += (rga[(i, j)] - target).abs();
                }
            }
            sum
        } else {
            rga.iter().map(|v| v.abs()).sum()
        };

        Some(RgaAnalysis {
            cv_indices: cv_idx,
            mv_indices: mv_idx,
            g_raw,
            g_scaled,
            rga,
            singular_values,
            cond_scaled,
            cond_raw,
            max_abs_rga,
            rga_number,
            is_square: m == n,
        })
    }

    /// Analyze the full CV × MV matrix using scaled non-square RGA & SVD.
    pub fn analyze_full_rga(&self) -> Option<RgaAnalysis> {
        let cvs: Vec<usize> = (0..self.cvs.len()).collect();
        let mvs: Vec<usize> = (0..self.mvs.len()).collect();
        self.analyze_rga_submatrix(&cvs, &mvs)
    }

    /// Scan all connected 2×2 sub-matrices and return the highest-collinearity blocks
    /// as `(cv1, cv2, mv1, mv2, cond_scaled, max_abs_rga)`, sorted worst-first.
    pub fn worst_collinear_2x2_blocks(&self, limit: usize) -> Vec<(usize, usize, usize, usize, f64, f64)> {
        let n_cv = self.cvs.len();
        let n_mv = self.mvs.len();
        if n_cv < 2 || n_mv < 2 {
            return Vec::new();
        }
        let curves = self.active_mv_curves();
        let ts = self.sample_time.max(0.1);
        let mut gs = DMatrix::zeros(n_cv, n_mv);
        for i in 0..n_cv {
            let span = Self::cv_scaling_span(&self.cvs[i]);
            for j in 0..n_mv {
                let raw = Self::steady_or_ramp_gain(&curves[i][j], ts, self.cvs[i].is_integrating);
                gs[(i, j)] = raw * (self.mvs[j].typical_move.abs().max(1e-6) / span);
            }
        }

        let mut results: Vec<(usize, usize, usize, usize, f64, f64)> = Vec::new();
        for c1 in 0..n_cv {
            for c2 in (c1 + 1)..n_cv {
                for m1 in 0..n_mv {
                    for m2 in (m1 + 1)..n_mv {
                        let a = gs[(c1, m1)];
                        let b = gs[(c1, m2)];
                        let c = gs[(c2, m1)];
                        let d = gs[(c2, m2)];
                        // Require all 4 entries non-negligible so we only flag genuinely coupled 2x2 loops
                        let row1_norm = (a * a + b * b).sqrt();
                        let row2_norm = (c * c + d * d).sqrt();
                        let col1_norm = (a * a + c * c).sqrt();
                        let col2_norm = (b * b + d * d).sqrt();
                        if row1_norm < 1e-5 || row2_norm < 1e-5 || col1_norm < 1e-5 || col2_norm < 1e-5 {
                            continue;
                        }
                        if a.abs() < 1e-6 || b.abs() < 1e-6 || c.abs() < 1e-6 || d.abs() < 1e-6 {
                            continue;
                        }
                        let det = a * d - b * c;
                        let frob_sq = a * a + b * b + c * c + d * d;
                        let disc = (frob_sq * frob_sq - 4.0 * det * det).max(0.0).sqrt();
                        let s1 = ((frob_sq + disc) * 0.5).max(0.0).sqrt();
                        let s2 = ((frob_sq - disc) * 0.5).max(0.0).sqrt();
                        let cond = if s2 > 1e-12 { s1 / s2 } else { 9999.0 };
                        let lam11 = if det.abs() > 1e-12 {
                            (a * d) / det
                        } else {
                            9999.0
                        };
                        let lam12 = 1.0 - lam11;
                        let max_rga = lam11.abs().max(lam12.abs()).min(9999.0);
                        if max_rga >= 1.5 || cond >= 8.0 {
                            results.push((c1, c2, m1, m2, cond.min(9999.0), max_rga));
                        }
                    }
                }
            }
        }
        results.sort_by(|x, y| {
            y.5.partial_cmp(&x.5)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| y.4.partial_cmp(&x.4).unwrap_or(std::cmp::Ordering::Equal))
        });
        results.truncate(limit);
        results
    }

    /// Compare this controller (`self`) against a reference sibling controller (`other`).
    pub fn diff_against(&self, other: &StudioModel) -> ControllerDiffSummary {
        let mut diff = ControllerDiffSummary::default();

        let self_cv_map: HashMap<&str, usize> = self
            .cvs
            .iter()
            .enumerate()
            .map(|(i, c)| (c.name.as_str(), i))
            .collect();
        let ref_cv_map: HashMap<&str, usize> = other
            .cvs
            .iter()
            .enumerate()
            .map(|(i, c)| (c.name.as_str(), i))
            .collect();

        let self_mv_map: HashMap<&str, usize> = self
            .mvs
            .iter()
            .enumerate()
            .map(|(j, m)| (m.name.as_str(), j))
            .collect();
        let ref_mv_map: HashMap<&str, usize> = other
            .mvs
            .iter()
            .enumerate()
            .map(|(j, m)| (m.name.as_str(), j))
            .collect();

        let self_dv_map: HashMap<&str, usize> = self
            .dvs
            .iter()
            .enumerate()
            .map(|(j, d)| (d.name.as_str(), j))
            .collect();
        let ref_dv_map: HashMap<&str, usize> = other
            .dvs
            .iter()
            .enumerate()
            .map(|(j, d)| (d.name.as_str(), j))
            .collect();

        for c in &self.cvs {
            if !ref_cv_map.contains_key(c.name.as_str()) {
                diff.added_cvs.push(c.name.clone());
            }
        }
        for c in &other.cvs {
            if !self_cv_map.contains_key(c.name.as_str()) {
                diff.removed_cvs.push(c.name.clone());
            }
        }
        for m in &self.mvs {
            if !ref_mv_map.contains_key(m.name.as_str()) {
                diff.added_mvs.push(m.name.clone());
            }
        }
        for m in &other.mvs {
            if !self_mv_map.contains_key(m.name.as_str()) {
                diff.removed_mvs.push(m.name.clone());
            }
        }
        for d in &self.dvs {
            if !ref_dv_map.contains_key(d.name.as_str()) {
                diff.added_dvs.push(d.name.clone());
            }
        }
        for d in &other.dvs {
            if !self_dv_map.contains_key(d.name.as_str()) {
                diff.removed_dvs.push(d.name.clone());
            }
        }

        // Controller-level horizon / timing diffs
        let mut push_t = |var: &str, role: &'static str, param: &str, a: String, b: String| {
            if a != b {
                diff.tuning_diffs.push(TuningDiffRow {
                    variable: var.to_string(),
                    role,
                    parameter: param.to_string(),
                    active_val: a,
                    ref_val: b,
                });
            }
        };
        if (self.sample_time - other.sample_time).abs() > 1e-6 {
            push_t(
                "Controller",
                "Global",
                "Sample Time (s)",
                format!("{:.1}", self.sample_time),
                format!("{:.1}", other.sample_time),
            );
        }
        if self.prediction_horizon != other.prediction_horizon {
            push_t(
                "Controller",
                "Global",
                "Prediction Horizon P",
                self.prediction_horizon.to_string(),
                other.prediction_horizon.to_string(),
            );
        }
        if self.control_horizon != other.control_horizon {
            push_t(
                "Controller",
                "Global",
                "Control Horizon M",
                self.control_horizon.to_string(),
                other.control_horizon.to_string(),
            );
        }

        // Per-CV tuning diffs
        for cv in &self.cvs {
            if let Some(&ri) = ref_cv_map.get(cv.name.as_str()) {
                let rcv = &other.cvs[ri];
                if cv.rank != rcv.rank {
                    push_t(&cv.name, "CV", "Rank High", cv.rank.to_string(), rcv.rank.to_string());
                }
                if cv.rank_low != rcv.rank_low {
                    push_t(&cv.name, "CV", "Rank Low", cv.rank_low.to_string(), rcv.rank_low.to_string());
                }
                if (cv.ece_high - rcv.ece_high).abs() > 1e-6 {
                    push_t(&cv.name, "CV", "SS ECE High", format!("{:.4}", cv.ece_high), format!("{:.4}", rcv.ece_high));
                }
                if (cv.ece_low - rcv.ece_low).abs() > 1e-6 {
                    push_t(&cv.name, "CV", "SS ECE Low", format!("{:.4}", cv.ece_low), format!("{:.4}", rcv.ece_low));
                }
                if (cv.dyn_ece_high - rcv.dyn_ece_high).abs() > 1e-6 {
                    push_t(&cv.name, "CV", "Dyn ECE High", format!("{:.4}", cv.dyn_ece_high), format!("{:.4}", rcv.dyn_ece_high));
                }
                if (cv.dyn_ece_low - rcv.dyn_ece_low).abs() > 1e-6 {
                    push_t(&cv.name, "CV", "Dyn ECE Low", format!("{:.4}", cv.dyn_ece_low), format!("{:.4}", rcv.dyn_ece_low));
                }
                if (cv.low - rcv.low).abs() > 1e-6 {
                    push_t(&cv.name, "CV", "Op Low", format!("{:.3}", cv.low), format!("{:.3}", rcv.low));
                }
                if (cv.high - rcv.high).abs() > 1e-6 {
                    push_t(&cv.name, "CV", "Op High", format!("{:.3}", cv.high), format!("{:.3}", rcv.high));
                }
                if (cv.lp_cost - rcv.lp_cost).abs() > 1e-6 {
                    push_t(&cv.name, "CV", "LP Cost", format!("{:.4}", cv.lp_cost), format!("{:.4}", rcv.lp_cost));
                }
                if cv.is_integrating != rcv.is_integrating {
                    push_t(
                        &cv.name,
                        "CV",
                        "Integrating",
                        cv.is_integrating.to_string(),
                        rcv.is_integrating.to_string(),
                    );
                }
                if cv.disturbance_model != rcv.disturbance_model {
                    push_t(
                        &cv.name,
                        "CV",
                        "Observer",
                        cv.disturbance_model.short_label().to_string(),
                        rcv.disturbance_model.short_label().to_string(),
                    );
                }
                if (cv.analyzer_delay_min - rcv.analyzer_delay_min).abs() > 1e-6 {
                    push_t(
                        &cv.name,
                        "CV",
                        "Analyzer Delay (m)",
                        format!("{:.1}", cv.analyzer_delay_min),
                        format!("{:.1}", rcv.analyzer_delay_min),
                    );
                }
                if (cv.prediction_start_min - rcv.prediction_start_min).abs() > 1e-6 {
                    push_t(
                        &cv.name,
                        "CV",
                        "P_start (m)",
                        format!("{:.1}", cv.prediction_start_min),
                        format!("{:.1}", rcv.prediction_start_min),
                    );
                }
            }
        }

        // Per-MV tuning diffs
        for mv in &self.mvs {
            if let Some(&rj) = ref_mv_map.get(mv.name.as_str()) {
                let rmv = &other.mvs[rj];
                if mv.opt_type != rmv.opt_type {
                    push_t(
                        &mv.name,
                        "MV",
                        "Opt Type",
                        mv.opt_type.label().to_string(),
                        rmv.opt_type.label().to_string(),
                    );
                }
                if (mv.lp_cost - rmv.lp_cost).abs() > 1e-6 {
                    push_t(&mv.name, "MV", "LP Cost", format!("{:.4}", mv.lp_cost), format!("{:.4}", rmv.lp_cost));
                }
                if (mv.weight_r - rmv.weight_r).abs() > 1e-6 {
                    push_t(&mv.name, "MV", "Move Weight R", format!("{:.4}", mv.weight_r), format!("{:.4}", rmv.weight_r));
                }
                if (mv.max_move - rmv.max_move).abs() > 1e-6 {
                    push_t(&mv.name, "MV", "Max Move Up", format!("{:.4}", mv.max_move), format!("{:.4}", rmv.max_move));
                }
                if (mv.effective_max_move_down() - rmv.effective_max_move_down()).abs() > 1e-6 {
                    push_t(&mv.name, "MV", "Max Move Down", format!("{:.4}", mv.effective_max_move_down()), format!("{:.4}", rmv.effective_max_move_down()));
                }
                if (mv.max_ss_move - rmv.max_ss_move).abs() > 1e-6 {
                    push_t(&mv.name, "MV", "SS Move Limit", format!("{:.4}", mv.max_ss_move), format!("{:.4}", rmv.max_ss_move));
                }
                if (mv.low - rmv.low).abs() > 1e-6 {
                    push_t(&mv.name, "MV", "Op Low", format!("{:.3}", mv.low), format!("{:.3}", rmv.low));
                }
                if (mv.high - rmv.high).abs() > 1e-6 {
                    push_t(&mv.name, "MV", "Op High", format!("{:.3}", mv.high), format!("{:.3}", rmv.high));
                }
            }
        }

        // Gain diffs across shared (CV, MV) and (CV, DV) pairs
        let a_mv = self.active_mv_curves();
        let r_mv = other.active_mv_curves();
        let a_dv = self.active_dv_curves();
        let r_dv = other.active_dv_curves();
        let ts_a = self.sample_time.max(0.1);
        let ts_r = other.sample_time.max(0.1);

        for (ci, cv) in self.cvs.iter().enumerate() {
            if let Some(&rci) = ref_cv_map.get(cv.name.as_str()) {
                for (mj, mv) in self.mvs.iter().enumerate() {
                    if let Some(&rmj) = ref_mv_map.get(mv.name.as_str()) {
                        let ak = Self::steady_or_ramp_gain(&a_mv[ci][mj], ts_a, cv.is_integrating);
                        let rk = Self::steady_or_ramp_gain(&r_mv[rci][rmj], ts_r, other.cvs[rci].is_integrating);
                        if (ak - rk).abs() > 1e-5 {
                            diff.gain_diffs.push(GainDiffRow {
                                cv_name: cv.name.clone(),
                                input_name: mv.name.clone(),
                                is_dv: false,
                                active_k: ak,
                                ref_k: rk,
                                delta_k: ak - rk,
                            });
                        }
                    }
                }
                for (dj, dv) in self.dvs.iter().enumerate() {
                    if let Some(&rdj) = ref_dv_map.get(dv.name.as_str()) {
                        let ak = Self::steady_or_ramp_gain(&a_dv[ci][dj], ts_a, cv.is_integrating);
                        let rk = Self::steady_or_ramp_gain(&r_dv[rci][rdj], ts_r, other.cvs[rci].is_integrating);
                        if (ak - rk).abs() > 1e-5 {
                            diff.gain_diffs.push(GainDiffRow {
                                cv_name: cv.name.clone(),
                                input_name: dv.name.clone(),
                                is_dv: true,
                                active_k: ak,
                                ref_k: rk,
                                delta_k: ak - rk,
                            });
                        }
                    }
                }
            }
        }

        diff
    }

    /// Lookup a matching step curve from a reference controller by `(cv_name, input_name, is_dv)`,
    /// resampled onto `(target_ts, target_p)` for direct visual overlay.
    pub fn lookup_resampled_curve_by_name(
        &self,
        cv_name: &str,
        input_name: &str,
        is_dv: bool,
        target_ts: f64,
        target_p: usize,
    ) -> Option<(Vec<f64>, bool)> {
        let ci = self.cvs.iter().position(|c| c.name == cv_name)?;
        let is_int = self.cvs[ci].is_integrating;
        let src_ts = self.sample_time.max(0.1);
        let raw_curve = if is_dv {
            let dj = self.dvs.iter().position(|d| d.name == input_name)?;
            self.active_dv_curves().get(ci)?.get(dj)?.clone()
        } else {
            let mj = self.mvs.iter().position(|m| m.name == input_name)?;
            self.active_mv_curves().get(ci)?.get(mj)?.clone()
        };
        if raw_curve.is_empty() {
            return None;
        }
        let adapted = resample_step_curve(&raw_curve, src_ts, target_ts.max(0.1), target_p.max(1), is_int);
        Some((adapted, is_int))
    }

    /// Compute steady-state gain matrix G (num_cv × num_mv) and Relative Gain Array (RGA) via scaled pseudoinverse.
    #[allow(dead_code)]
    pub fn steady_state_gain_and_rga(&self) -> (DMatrix<f64>, Option<DMatrix<f64>>, Option<f64>) {
        if let Some(a) = self.analyze_full_rga() {
            (a.g_raw, Some(a.rga), Some(a.cond_scaled))
        } else {
            (DMatrix::zeros(self.cvs.len(), self.mvs.len()), None, None)
        }
    }

    /// Sanitized system node prefix matching AuTHRity OPC UA conventions.
    pub fn clean_name(&self) -> String {
        let cleaned: String = self
            .name
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect();
        if cleaned.is_empty() {
            "Controller".to_string()
        } else {
            cleaned
        }
    }

    /// Convert to `UnifiedModel` directly usable by `authrity_apc_engine::dmc::DmcController`.
    pub fn to_unified_model(&self) -> UnifiedModel {
        let clean = self.clean_name();
        let cvs = self
            .cvs
            .iter()
            .map(|cv| CvConfig {
                name: cv.name.clone(),
                description: cv.description.clone(),
                units: cv.units.clone(),
                ece_high: Some(cv.ece_high),
                ece_low: Some(cv.ece_low),
                dyn_ece_high: Some(cv.dyn_ece_high),
                dyn_ece_low: Some(cv.dyn_ece_low),
                rank: cv.rank.max(1),
                rank_low: Some(cv.rank_low.max(1)),
                lp_cost: cv.lp_cost,
                bias_filter: cv.bias_filter.clamp(0.01, 1.0),
                disturbance_model: cv.disturbance_model,
                disturbance_tau_min: cv.disturbance_tau_min.max(0.0),
                analyzer_delay_min: cv.analyzer_delay_min.max(0.0),
                prediction_start_min: cv.prediction_start_min.max(0.0),
                optimization_mode: if (cv.high - cv.low).abs() < 1e-6 {
                    OptimizationMode::Target { value: cv.low }
                } else {
                    OptimizationMode::Zone
                },
                is_integrating: cv.is_integrating,
                is_intermittent: cv.is_intermittent,
                intermittent_timeout_min: cv.intermittent_timeout_min,
                ramp_horizon_min: cv.ramp_horizon_min,
                ramp_max_imbalance: cv.ramp_max_imbalance,
                ramp_rotation: cv.ramp_rotation,
                validity_low: cv.validity_low,
                validity_high: cv.validity_high,
                transform: cv.transform.clone(),
                limits: CvLimits {
                    low_low: cv.low_low,
                    low: cv.low,
                    target: 0.5 * (cv.low + cv.high),
                    high: cv.high,
                    high_high: cv.high_high,
                },
                node_ids: CvNodes {
                    pv: self.deploy.resolve(&format!("CV:{}:PV", cv.name), &cv.name, "PV"),
                    target: self.deploy.resolve(&format!("CV:{}:Target", cv.name), &cv.name, "Target"),
                    prediction: self.deploy.resolve(
                        &format!("CV:{}:Prediction", cv.name),
                        &cv.name,
                        "Prediction",
                    ),
                    status: Some(self.deploy.resolve(
                        &format!("CV:{}:Status", cv.name),
                        &cv.name,
                        "Status",
                    )),
                    limits: LimitNodes {
                        high: self.deploy.resolve(
                            &format!("CV:{}:HighLimit", cv.name),
                            &cv.name,
                            "HighLimit",
                        ),
                        low: self.deploy.resolve(
                            &format!("CV:{}:LowLimit", cv.name),
                            &cv.name,
                            "LowLimit",
                        ),
                        hh: self.deploy.resolve(
                            &format!("CV:{}:HighHighLimit", cv.name),
                            &cv.name,
                            "HighHighLimit",
                        ),
                        ll: self.deploy.resolve(
                            &format!("CV:{}:LowLowLimit", cv.name),
                            &cv.name,
                            "LowLowLimit",
                        ),
                    },
                },
            })
            .collect();

        let mvs = self
            .mvs
            .iter()
            .map(|mv| MvConfig {
                name: mv.name.clone(),
                description: mv.description.clone(),
                units: mv.units.clone(),
                weight_r: mv.weight_r,
                max_move: mv.max_move,
                max_move_down: (mv.max_move_down.is_finite()
                    && mv.max_move_down > 0.0
                    && (mv.max_move_down - mv.max_move).abs() > 1e-9)
                    .then_some(mv.max_move_down),
                max_ss_move: mv.max_ss_move,
                min_move: mv.min_move,
                mv_pv_tol: mv.mv_pv_tol,
                validity_low: mv.validity_low,
                validity_high: mv.validity_high,
                optimization_mode: match mv.opt_type {
                    MvOptType::MinCost => {
                        if mv.lp_cost < -1e-12 {
                            MvOptimizationMode::Maximize
                        } else if mv.lp_cost > 1e-12 {
                            MvOptimizationMode::Minimize
                        } else {
                            MvOptimizationMode::Target { value: 0.0 }
                        }
                    }
                    MvOptType::MinMove => MvOptimizationMode::Target { value: 0.0 },
                    MvOptType::Target => MvOptimizationMode::Target {
                        value: mv.target.unwrap_or(0.0),
                    },
                },
                target: mv.target,
                target_weight: mv.effective_target_weight(),
                lp_cost: mv.effective_lp_cost(),
                lp_quad_cost: mv.effective_quad_cost(),
                limits: MvLimits {
                    low_low: mv.low_low,
                    low: mv.low,
                    high: mv.high,
                    high_high: mv.high_high,
                },
                node_ids: MvNodes {
                    pv: self.deploy.resolve(&format!("MV:{}:PV", mv.name), &mv.name, "PV"),
                    sp: self.deploy.resolve(&format!("MV:{}:SP", mv.name), &mv.name, "SP"),
                    op: self.deploy.resolve(&format!("MV:{}:OP", mv.name), &mv.name, "OP"),
                    mode: self.deploy.resolve(&format!("MV:{}:Mode", mv.name), &mv.name, "Mode"),
                    why_off: Some(self.deploy.resolve(
                        &format!("MV:{}:WhyOff", mv.name),
                        &mv.name,
                        "WhyOff",
                    )),
                    target: mv
                        .target
                        .filter(|_| mv.target_weight > 0.0)
                        .map(|_| {
                            self.deploy.resolve(
                                &format!("MV:{}:Target", mv.name),
                                &mv.name,
                                "Target",
                            )
                        }),
                    future_plan: self.deploy.resolve(
                        &format!("MV:{}:FuturePlan", mv.name),
                        &mv.name,
                        "FuturePlan",
                    ),
                    limits: LimitNodes {
                        high: self.deploy.resolve(
                            &format!("MV:{}:HighLimit", mv.name),
                            &mv.name,
                            "HighLimit",
                        ),
                        low: self.deploy.resolve(
                            &format!("MV:{}:LowLimit", mv.name),
                            &mv.name,
                            "LowLimit",
                        ),
                        hh: self.deploy.resolve(
                            &format!("MV:{}:HighHighLimit", mv.name),
                            &mv.name,
                            "HighHighLimit",
                        ),
                        ll: self.deploy.resolve(
                            &format!("MV:{}:LowLowLimit", mv.name),
                            &mv.name,
                            "LowLowLimit",
                        ),
                    },
                },
            })
            .collect();

        let dvs = self
            .dvs
            .iter()
            .map(|dv| DvConfig {
                name: dv.name.clone(),
                description: dv.description.clone(),
                units: dv.units.clone(),
                validity_low: dv.validity_low,
                validity_high: dv.validity_high,
                limits: DvLimits {
                    low: dv.low,
                    high: dv.high,
                },
                node_ids: DvNodes {
                    pv: self.deploy.resolve(&format!("DV:{}:PV", dv.name), &dv.name, "PV"),
                    limits: DvLimitNodes {
                        high: self.deploy.resolve(
                            &format!("DV:{}:HighLimit", dv.name),
                            &dv.name,
                            "HighLimit",
                        ),
                        low: self.deploy.resolve(
                            &format!("DV:{}:LowLimit", dv.name),
                            &dv.name,
                            "LowLimit",
                        ),
                    },
                },
            })
            .collect();

        let physics = match self.kind {
            ModelKind::Parametric => Physics {
                gain: self.gain.clone(),
                tau: self.tau.clone(),
                dead_time: self.dead_time.clone(),
                gain_dv: self.gain_dv.clone(),
                tau_dv: self.tau_dv.clone(),
                dead_time_dv: self.dead_time_dv.clone(),
                step_coefficients: Vec::new(),
                dv_coefficients: Vec::new(),
            },
            ModelKind::StepResponse => Physics {
                gain: Vec::new(),
                tau: Vec::new(),
                dead_time: Vec::new(),
                gain_dv: Vec::new(),
                tau_dv: Vec::new(),
                dead_time_dv: Vec::new(),
                step_coefficients: self.active_mv_curves(),
                dv_coefficients: self.active_dv_curves(),
            },
        };

        let sys_n = |param: &str| {
            Some(self.deploy.resolve(&format!("SYS:{}", param), &clean, param))
        };
        let system_nodes = Some(authrity_apc_engine::config::SystemNodes {
            namespace: Some(self.deploy.effective_namespace(&clean)),
            operating_mode: sys_n("OperatingMode"),
            heartbeat: sys_n("Heartbeat"),
            controller_status: sys_n("ControllerStatus"),
            why_off: sys_n("WhyOff"),
            last_run_time: sys_n("LastRunTime"),
            execution_time_ms: sys_n("ExecutionTimeMs"),
            next_run: sys_n("NextRun"),
            solver_status: sys_n("SolverStatus"),
            feasible: sys_n("Feasible"),
            active_constraints: sys_n("ActiveConstraints"),
            robustness: sys_n("Robustness"),
            objective_function: sys_n("ObjectiveFunction"),
            save_configuration: sys_n("SaveConfiguration"),
            configuration_status: sys_n("ConfigurationStatus"),
        });

        UnifiedModel {
            metadata: Metadata {
                name: clean,
                description: self.description.clone(),
                version: self.version.clone(),
                model_type: self.kind.as_str().to_string(),
            },
            system_nodes,
            tuning: Tuning {
                prediction_horizon: self.prediction_horizon,
                control_horizon: self.control_horizon,
                sample_time: self.sample_time,
                solver_tolerance: self.solver_tolerance,
                max_iterations: self.max_iterations,
                robustness: self.robustness.clamp(0.0, 10.0),
                move_blocking: self.move_blocking,
                watchdog: self.watchdog.clone(),
            },
            variables: Variables { cvs, mvs, dvs },
            physics,
        }
    }

    /// Load from an existing AuTHRity JSON model file.
    pub fn from_unified_model(u: UnifiedModel) -> Self {
        let kind = if u.metadata.model_type == "step_response" {
            ModelKind::StepResponse
        } else {
            ModelKind::Parametric
        };

        let cvs = u
            .variables
            .cvs
            .iter()
            .map(|cv| StudioCv {
                name: cv.name.clone(),
                description: cv.description.clone(),
                units: cv.units.clone(),
                rank: cv.effective_rank_high(),
                rank_low: cv.effective_rank_low(),
                ece_high: cv.effective_ece_high(),
                ece_low: cv.effective_ece_low(),
                dyn_ece_high: cv.effective_dyn_ece_high(),
                dyn_ece_low: cv.effective_dyn_ece_low(),
                lp_cost: if cv.lp_cost.abs() > 1e-12 {
                    cv.lp_cost
                } else {
                    match cv.optimization_mode {
                        OptimizationMode::Maximize => -1.0,
                        OptimizationMode::Minimize => 1.0,
                        _ => 0.0,
                    }
                },
                bias_filter: cv.bias_filter,
                disturbance_model: cv.disturbance_model,
                disturbance_tau_min: cv.disturbance_tau_min,
                analyzer_delay_min: cv.analyzer_delay_min,
                prediction_start_min: cv.prediction_start_min,
                is_integrating: cv.is_integrating,
                is_intermittent: cv.is_intermittent,
                intermittent_timeout_min: cv.intermittent_timeout_min,
                ramp_horizon_min: cv.ramp_horizon_min,
                ramp_max_imbalance: cv.ramp_max_imbalance,
                ramp_rotation: cv.ramp_rotation,
                validity_low: cv.validity_low,
                validity_high: cv.validity_high,
                transform: cv.transform.clone(),
                low_low: cv.limits.low_low,
                low: match cv.optimization_mode {
                    OptimizationMode::Target { value } => value,
                    _ => cv.limits.low,
                },
                high: match cv.optimization_mode {
                    OptimizationMode::Target { value } => value,
                    _ => cv.limits.high,
                },
                high_high: cv.limits.high_high,
            })
            .collect();

        let mvs = u
            .variables
            .mvs
            .iter()
            .map(|mv| {
                let eff_lp = if mv.lp_cost.abs() > 1e-12 {
                    mv.lp_cost
                } else {
                    match mv.optimization_mode {
                        MvOptimizationMode::Maximize => -1.0,
                        MvOptimizationMode::Minimize => 1.0,
                        MvOptimizationMode::Target { .. } => 0.0,
                    }
                };
                StudioMv {
                    name: mv.name.clone(),
                    description: mv.description.clone(),
                    units: mv.units.clone(),
                    weight_r: mv.weight_r,
                    max_move: mv.max_move,
                    max_move_down: mv.max_move_down.unwrap_or(0.0),
                    max_ss_move: mv.max_ss_move,
                    min_move: mv.min_move,
                    mv_pv_tol: mv.mv_pv_tol,
                    validity_low: mv.validity_low,
                    validity_high: mv.validity_high,
                    typical_move: (mv.max_move * 2.0).max(1.0),
                    opt_type: if mv.target.is_some() && mv.target_weight > 0.0 {
                        MvOptType::Target
                    } else if eff_lp.abs() < 1e-12 && mv.lp_quad_cost >= 0.5 {
                        MvOptType::MinMove
                    } else {
                        MvOptType::MinCost
                    },
                    lp_cost: eff_lp,
                    lp_quad_cost: mv.lp_quad_cost,
                    target: mv.target,
                    target_weight: mv.target_weight,
                    low_low: mv.limits.low_low,
                    low: mv.limits.low,
                    high: mv.limits.high,
                    high_high: mv.limits.high_high,
                }
            })
            .collect();

        let dvs = u
            .variables
            .dvs
            .iter()
            .map(|dv| StudioDv {
                name: dv.name.clone(),
                description: dv.description.clone(),
                units: dv.units.clone(),
                typical_move: ((dv.limits.high - dv.limits.low) * 0.1).max(1.0),
                validity_low: dv.validity_low,
                validity_high: dv.validity_high,
                low: dv.limits.low,
                high: dv.limits.high,
            })
            .collect();

        let mut model = Self {
            name: u.metadata.name,
            description: u.metadata.description,
            version: u.metadata.version,
            kind,
            sample_time: u.tuning.sample_time,
            prediction_horizon: u.tuning.prediction_horizon,
            control_horizon: u.tuning.control_horizon,
            solver_tolerance: u.tuning.solver_tolerance,
            max_iterations: u.tuning.max_iterations,
            robustness: u.tuning.robustness.clamp(0.0, 10.0),
            move_blocking: u.tuning.move_blocking,
            watchdog: u.tuning.watchdog,
            deploy: DeployConfig::default(),
            cvs,
            mvs,
            dvs,
            gain: u.physics.gain,
            tau: u.physics.tau,
            dead_time: u.physics.dead_time,
            gain_dv: u.physics.gain_dv,
            tau_dv: u.physics.tau_dv,
            dead_time_dv: u.physics.dead_time_dv,
            step_coefficients: u.physics.step_coefficients,
            dv_coefficients: u.physics.dv_coefficients,
            mv_cell_meta: Vec::new(),
            dv_cell_meta: Vec::new(),
        };
        model.sync_dimensions();
        // Always normalize to uniform StepResponse inside Model Studio (legacy parametric JSONs are materialized cleanly!)
        if model.kind == ModelKind::Parametric {
            model.materialize_fopdt_to_step_coefficients();
            model.kind = ModelKind::StepResponse;
        }
        model
    }

    /// Export exact `UnifiedModel` JSON compatible with `apc_engine` and `controller_host`.
    pub fn to_json_pretty(&self) -> Result<String> {
        let u = self.to_unified_model();
        let cvs_json: Vec<_> = u
            .variables
            .cvs
            .iter()
            .map(|cv| {
                json!({
                    "name": cv.name,
                    "description": cv.description,
                    "units": cv.units,
                    "ece_high": cv.effective_ece_high(),
                    "ece_low": cv.effective_ece_low(),
                    "dyn_ece_high": cv.effective_dyn_ece_high(),
                    "dyn_ece_low": cv.effective_dyn_ece_low(),
                    "rank": cv.effective_rank_high(),
                    "rank_low": cv.effective_rank_low(),
                    "lp_cost": cv.lp_cost,
                    "bias_filter": cv.bias_filter,
                    "disturbance_model": cv.disturbance_model,
                    "disturbance_tau_min": cv.disturbance_tau_min,
                    "analyzer_delay_min": cv.analyzer_delay_min,
                    "prediction_start_min": cv.prediction_start_min,
                    "is_integrating": cv.is_integrating,
                    "is_intermittent": cv.is_intermittent,
                    "intermittent_timeout_min": cv.intermittent_timeout_min,
                    "ramp_horizon_min": cv.ramp_horizon_min,
                    "ramp_max_imbalance": cv.ramp_max_imbalance,
                    "ramp_rotation": cv.ramp_rotation,
                    "validity_low": cv.validity_low,
                    "validity_high": cv.validity_high,
                    "transform": cv.transform,
                    "optimization_mode": match &cv.optimization_mode {
                        OptimizationMode::Target { value } => json!({ "type": "Target", "value": value }),
                        OptimizationMode::Zone => json!({ "type": "Zone" }),
                        OptimizationMode::Maximize => json!({ "type": "Maximize" }),
                        OptimizationMode::Minimize => json!({ "type": "Minimize" }),
                    },
                    "limits": {
                        "low_low": cv.limits.low_low,
                        "low": cv.limits.low,
                        "target": cv.limits.target,
                        "high": cv.limits.high,
                        "high_high": cv.limits.high_high
                    },
                    "node_ids": {
                        "pv": cv.node_ids.pv,
                        "target": cv.node_ids.target,
                        "prediction": cv.node_ids.prediction,
                        "status": self.deploy.resolve(&format!("CV:{}:Status", cv.name), &cv.name, "Status"),
                        "limits": {
                            "high": cv.node_ids.limits.high,
                            "low": cv.node_ids.limits.low,
                            "hh": cv.node_ids.limits.hh,
                            "ll": cv.node_ids.limits.ll
                        }
                    }
                })
            })
            .collect();

        let mvs_json: Vec<_> = u
            .variables
            .mvs
            .iter()
            .map(|mv| {
                let mut obj = json!({
                    "name": mv.name,
                    "description": mv.description,
                    "units": mv.units,
                    "weight_r": mv.weight_r,
                    "max_move": mv.max_move,
                    "max_move_down": mv.max_move_down,
                    "max_ss_move": mv.max_ss_move,
                    "min_move": mv.min_move,
                    "mv_pv_tol": mv.mv_pv_tol,
                    "validity_low": mv.validity_low,
                    "validity_high": mv.validity_high,
                    "lp_cost": mv.lp_cost,
                    "lp_quad_cost": mv.lp_quad_cost,
                    "target_weight": mv.target_weight,
                    "optimization_mode": match &mv.optimization_mode {
                        MvOptimizationMode::Target { value } => json!({ "type": "Target", "value": value }),
                        MvOptimizationMode::Maximize => json!({ "type": "Maximize" }),
                        MvOptimizationMode::Minimize => json!({ "type": "Minimize" }),
                    },
                    "limits": {
                        "low_low": mv.limits.low_low,
                        "low": mv.limits.low,
                        "high": mv.limits.high,
                        "high_high": mv.limits.high_high
                    },
                    "node_ids": {
                        "pv": mv.node_ids.pv,
                        "sp": mv.node_ids.sp,
                        "op": mv.node_ids.op,
                        "mode": mv.node_ids.mode,
                        "why_off": self.deploy.resolve(&format!("MV:{}:WhyOff", mv.name), &mv.name, "WhyOff"),
                        "future_plan": mv.node_ids.future_plan,
                        "limits": {
                            "high": mv.node_ids.limits.high,
                            "low": mv.node_ids.limits.low,
                            "hh": mv.node_ids.limits.hh,
                            "ll": mv.node_ids.limits.ll
                        }
                    }
                });
                if let Some(t) = mv.target {
                    obj["target"] = json!(t);
                }
                if let Some(tn) = &mv.node_ids.target {
                    obj["node_ids"]["target"] = json!(tn);
                }
                obj
            })
            .collect();

        let dvs_json: Vec<_> = u
            .variables
            .dvs
            .iter()
            .map(|dv| {
                json!({
                    "name": dv.name,
                    "description": dv.description,
                    "units": dv.units,
                    "validity_low": dv.validity_low,
                    "validity_high": dv.validity_high,
                    "limits": { "low": dv.limits.low, "high": dv.limits.high },
                    "node_ids": {
                        "pv": dv.node_ids.pv,
                        "limits": {
                            "high": dv.node_ids.limits.high,
                            "low": dv.node_ids.limits.low
                        }
                    }
                })
            })
            .collect();

        let sys = self.clean_name();
        let sys_node = |param: &str| {
            self.deploy
                .resolve(&format!("SYS:{}", param), &sys, param)
        };

        let root = json!({
            "metadata": {
                "name": u.metadata.name,
                "description": u.metadata.description,
                "version": u.metadata.version,
                "model_type": u.metadata.model_type
            },
            "system_nodes": {
                "namespace": self.deploy.effective_namespace(&sys),
                "operating_mode": sys_node("OperatingMode"),
                "heartbeat": sys_node("Heartbeat"),
                "controller_status": sys_node("ControllerStatus"),
                "why_off": sys_node("WhyOff"),
                "last_run_time": sys_node("LastRunTime"),
                "execution_time_ms": sys_node("ExecutionTimeMs"),
                "next_run": sys_node("NextRun"),
                "solver_status": sys_node("SolverStatus"),
                "feasible": sys_node("Feasible"),
                "active_constraints": sys_node("ActiveConstraints"),
                "robustness": sys_node("Robustness"),
                "objective_function": sys_node("ObjectiveFunction"),
                "save_configuration": sys_node("SaveConfiguration"),
                "configuration_status": sys_node("ConfigurationStatus")
            },
            "tuning": {
                "prediction_horizon": u.tuning.prediction_horizon,
                "control_horizon": u.tuning.control_horizon,
                "sample_time": u.tuning.sample_time,
                "solver_tolerance": u.tuning.solver_tolerance,
                "max_iterations": u.tuning.max_iterations,
                "robustness": u.tuning.robustness,
                "move_blocking": u.tuning.move_blocking,
                "watchdog": u.tuning.watchdog
            },
            "variables": {
                "cvs": cvs_json,
                "mvs": mvs_json,
                "dvs": dvs_json
            },
            "physics": {
                "gain": u.physics.gain,
                "tau": u.physics.tau,
                "dead_time": u.physics.dead_time,
                "gain_dv": u.physics.gain_dv,
                "tau_dv": u.physics.tau_dv,
                "dead_time_dv": u.physics.dead_time_dv,
                "step_coefficients": u.physics.step_coefficients,
                "dv_coefficients": u.physics.dv_coefficients
            }
        });

        serde_json::to_string_pretty(&root).context("Failed to serialize model JSON")
    }

    /// Build the complete OPC UA IO contract table (System + MVs + DVs + CVs).
    /// Pure native DCS RCAS — never emits `ModeTarget`.
    pub fn build_io_rows(&self) -> Vec<IoRow> {
        let mut rows = Vec::new();
        let sys = self.clean_name();

        let mut push_row = |variable: &str,
                            category: IoCategory,
                            parameter: &str,
                            direction: IoDirection,
                            is_dcs_interface: bool,
                            data_type: &'static str,
                            logical_key: String,
                            initial_value: String,
                            description: &str| {
            let default_node_id = self.deploy.default_node_id(variable, parameter);
            let effective_node_id = self.deploy.resolve(&logical_key, variable, parameter);
            let is_overridden = self.deploy.is_overridden(&logical_key);
            rows.push(IoRow {
                variable: variable.to_string(),
                category,
                parameter: parameter.to_string(),
                direction,
                is_dcs_interface,
                data_type,
                logical_key,
                default_node_id,
                effective_node_id,
                is_overridden,
                initial_value,
                description: description.to_string(),
            });
        };

        // 1. Controller System & Watchdog Diagnostics
        for (param, dir, dcs, dtype, init, desc) in [
            (
                "OperatingMode",
                IoDirection::Bidirectional,
                true,
                "Int32",
                "0",
                "Controller master mode (0=Off, 1=Monitor, 2=Active Control)",
            ),
            (
                "Heartbeat",
                IoDirection::ApcToDcs,
                true,
                "Int32",
                "0",
                "Rolling watchdog counter incremented every scan (DCS monitors timeout)",
            ),
            (
                "ControllerStatus",
                IoDirection::ApcToDcs,
                true,
                "String",
                "Off",
                "Human-readable controller state (Off / Monitor / Active / Shed / Fault)",
            ),
            (
                "WhyOff",
                IoDirection::ApcToDcs,
                true,
                "String",
                "OK",
                "Diagnostic reason when controller drops from Active or sheds MVs",
            ),
            (
                "LastRunTime",
                IoDirection::ApcToDcs,
                true,
                "String",
                "",
                "ISO-8601 UTC timestamp of last completed APC execution cycle",
            ),
            (
                "SolverStatus",
                IoDirection::ApcToDcs,
                true,
                "Int32",
                "0",
                "Clarabel LP/QP solver status code (0=Optimal)",
            ),
            (
                "Feasible",
                IoDirection::ApcToDcs,
                true,
                "Boolean",
                "true",
                "True when Stage-1 SS & Stage-2 Dynamic QP converged feasibly",
            ),
            (
                "ActiveConstraints",
                IoDirection::ApcToDcs,
                true,
                "Int32",
                "0",
                "Number of active or binding CV/MV constraints on current scan",
            ),
            (
                "Robustness",
                IoDirection::Bidirectional,
                false,
                "Double",
                "0.0",
                "Master dynamic detuning factor (0=Nominal .. 10=Conservative; scales R and damps bias feedback)",
            ),
            (
                "ExecutionTimeMs",
                IoDirection::ApcToDcs,
                false,
                "Double",
                "0.0",
                "Total scan solve + IO turnaround time (ms)",
            ),
            (
                "NextRun",
                IoDirection::ApcToDcs,
                false,
                "Double",
                "0.0",
                "Countdown seconds until next scheduled control scan",
            ),
            (
                "ObjectiveFunction",
                IoDirection::ApcToDcs,
                false,
                "Double",
                "0.0",
                "Current Stage-1 steady-state economic objective value",
            ),
            (
                "SaveConfiguration",
                IoDirection::Bidirectional,
                false,
                "Boolean",
                "false",
                "Trigger flag to snapshot live OPC UA tuning back to disk",
            ),
            (
                "ConfigurationStatus",
                IoDirection::ApcToDcs,
                false,
                "String",
                "Ready",
                "Result of last live configuration save or reload",
            ),
        ] {
            push_row(
                &sys,
                IoCategory::System,
                param,
                dir,
                dcs,
                dtype,
                format!("SYS:{}", param),
                init.to_string(),
                desc,
            );
        }

        // 2. Manipulated Variables (MVs — Pure Native DCS RCAS, zero ModeTarget)
        for mv in &self.mvs {
            let desc_tag = if mv.description.trim().is_empty() {
                mv.name.as_str()
            } else {
                mv.description.as_str()
            };
            let pv_desc = format!("{} — MV process value ({})", desc_tag, mv.units);
            let sp_desc = format!(
                "{} — MV setpoint (APC writes only when DCS Mode == 3 RCAS)",
                desc_tag
            );
            let op_desc = format!(
                "{} — DCS valve/output feedback for windup & saturation checks",
                desc_tag
            );
            let mode_desc = "Native DCS Mode (0=Operator, 1=Auto, 2=Cascade, 3=RemoteCascade)";
            let why_desc = "Per-MV availability diagnostic (OK / Not RCAS / Bad Quality / Windup)";

            push_row(
                &mv.name,
                IoCategory::Mv,
                "PV",
                IoDirection::DcsToApc,
                true,
                "Double",
                format!("MV:{}:PV", mv.name),
                "0.0".to_string(),
                &pv_desc,
            );
            push_row(
                &mv.name,
                IoCategory::Mv,
                "SP",
                IoDirection::Bidirectional,
                true,
                "Double",
                format!("MV:{}:SP", mv.name),
                "0.0".to_string(),
                &sp_desc,
            );
            push_row(
                &mv.name,
                IoCategory::Mv,
                "OP",
                IoDirection::DcsToApc,
                true,
                "Double",
                format!("MV:{}:OP", mv.name),
                "0.0".to_string(),
                &op_desc,
            );
            push_row(
                &mv.name,
                IoCategory::Mv,
                "Mode",
                IoDirection::DcsToApc,
                true,
                "Int32",
                format!("MV:{}:Mode", mv.name),
                "0".to_string(),
                mode_desc,
            );
            push_row(
                &mv.name,
                IoCategory::Mv,
                "WhyOff",
                IoDirection::ApcToDcs,
                true,
                "String",
                format!("MV:{}:WhyOff", mv.name),
                "OK".to_string(),
                why_desc,
            );
            for (param, val, desc) in [
                ("LowLimit", mv.low, "Operator low limit"),
                ("HighLimit", mv.high, "Operator high limit"),
                ("LowLowLimit", mv.low_low, "Engineering low-low limit"),
                ("HighHighLimit", mv.high_high, "Engineering high-high limit"),
                ("Weight", mv.weight_r, "Move suppression weight (R)"),
            ] {
                push_row(
                    &mv.name,
                    IoCategory::Mv,
                    param,
                    IoDirection::Bidirectional,
                    false,
                    "Double",
                    format!("MV:{}:{}", mv.name, param),
                    format!("{}", val),
                    desc,
                );
            }
            if let Some(t) = mv.target {
                if mv.target_weight > 0.0 {
                    push_row(
                        &mv.name,
                        IoCategory::Mv,
                        "Target",
                        IoDirection::Bidirectional,
                        false,
                        "Double",
                        format!("MV:{}:Target", mv.name),
                        format!("{}", t),
                        "MV resting target setpoint",
                    );
                }
            }
            push_row(
                &mv.name,
                IoCategory::Mv,
                "LastMove",
                IoDirection::ApcToDcs,
                false,
                "Double",
                format!("MV:{}:LastMove", mv.name),
                "0.0".to_string(),
                "Most recent calculated MV move (dU)",
            );
            push_row(
                &mv.name,
                IoCategory::Mv,
                "SteadyState",
                IoDirection::ApcToDcs,
                false,
                "Double",
                format!("MV:{}:SteadyState", mv.name),
                "0.0".to_string(),
                "Stage-1 optimal steady-state MV target",
            );
            push_row(
                &mv.name,
                IoCategory::Mv,
                "FuturePlan",
                IoDirection::ApcToDcs,
                false,
                "DoubleArray",
                format!("MV:{}:FuturePlan", mv.name),
                format!("[{} pts]", self.control_horizon.max(1)),
                "Planned MV trajectory across control horizon M",
            );
        }

        // 3. Disturbance Variables (DVs)
        for dv in &self.dvs {
            let desc_tag = if dv.description.trim().is_empty() {
                dv.name.as_str()
            } else {
                dv.description.as_str()
            };
            let pv_desc = format!("{} — DV feedforward measurement ({})", desc_tag, dv.units);
            push_row(
                &dv.name,
                IoCategory::Dv,
                "PV",
                IoDirection::DcsToApc,
                true,
                "Double",
                format!("DV:{}:PV", dv.name),
                "0.0".to_string(),
                &pv_desc,
            );
            push_row(
                &dv.name,
                IoCategory::Dv,
                "LowLimit",
                IoDirection::Bidirectional,
                false,
                "Double",
                format!("DV:{}:LowLimit", dv.name),
                format!("{}", dv.low),
                "DV expected low operating range",
            );
            push_row(
                &dv.name,
                IoCategory::Dv,
                "HighLimit",
                IoDirection::Bidirectional,
                false,
                "Double",
                format!("DV:{}:HighLimit", dv.name),
                format!("{}", dv.high),
                "DV expected high operating range",
            );
            push_row(
                &dv.name,
                IoCategory::Dv,
                "SteadyState",
                IoDirection::ApcToDcs,
                false,
                "Double",
                format!("DV:{}:SteadyState", dv.name),
                "0.0".to_string(),
                "Current DV steady-state value",
            );
        }

        // 4. Controlled Variables (CVs)
        for cv in &self.cvs {
            let desc_tag = if cv.description.trim().is_empty() {
                cv.name.as_str()
            } else {
                cv.description.as_str()
            };
            let pv_desc = format!("{} — CV measurement ({})", desc_tag, cv.units);
            push_row(
                &cv.name,
                IoCategory::Cv,
                "PV",
                IoDirection::DcsToApc,
                true,
                "Double",
                format!("CV:{}:PV", cv.name),
                "0.0".to_string(),
                &pv_desc,
            );
            push_row(
                &cv.name,
                IoCategory::Cv,
                "Status",
                IoDirection::ApcToDcs,
                true,
                "String",
                format!("CV:{}:Status", cv.name),
                "Normal".to_string(),
                "CV constraint/quality status (Normal / HighLimit / LowLimit / Violation / BadQuality)",
            );
            for (param, val, desc) in [
                ("Target", 0.5 * (cv.low + cv.high), "CV setpoint (used when Low == High)"),
                ("LowLimit", cv.low, "Operator low limit"),
                ("HighLimit", cv.high, "Operator high limit"),
                ("LowLowLimit", cv.low_low, "Engineering low-low limit"),
                ("HighHighLimit", cv.high_high, "Engineering high-high limit"),
            ] {
                push_row(
                    &cv.name,
                    IoCategory::Cv,
                    param,
                    IoDirection::Bidirectional,
                    false,
                    "Double",
                    format!("CV:{}:{}", cv.name, param),
                    format!("{}", val),
                    desc,
                );
            }
            push_row(
                &cv.name,
                IoCategory::Cv,
                "Bias",
                IoDirection::ApcToDcs,
                false,
                "Double",
                format!("CV:{}:Bias", cv.name),
                "0.0".to_string(),
                "Filtered model-plant mismatch bias",
            );
            push_row(
                &cv.name,
                IoCategory::Cv,
                "SteadyState",
                IoDirection::ApcToDcs,
                false,
                "Double",
                format!("CV:{}:SteadyState", cv.name),
                "0.0".to_string(),
                "Stage-1 optimal steady-state CV prediction",
            );
            push_row(
                &cv.name,
                IoCategory::Cv,
                "Prediction",
                IoDirection::ApcToDcs,
                false,
                "DoubleArray",
                format!("CV:{}:Prediction", cv.name),
                format!("[{} pts]", self.prediction_horizon.max(1)),
                "Closed-loop CV prediction trajectory across horizon P",
            );
        }

        rows
    }

    /// Generate a clean RFC-4180 DCS handoff CSV of all OPC UA server tags.
    pub fn to_dcs_io_csv(&self) -> String {
        fn csv_escape(s: &str) -> String {
            if s.contains(',') || s.contains('"') || s.contains('\n') || s.contains('\r') {
                format!("\"{}\"", s.replace('"', "\"\""))
            } else {
                s.to_string()
            }
        }
        let mut out = String::from(
            "Variable,Category,Parameter,Direction,DCS_Interface,DataType,NodeId,InitialValue,Description\n",
        );
        for row in self.build_io_rows() {
            out.push_str(&format!(
                "{},{},{},{},{},{},{},{},{}\n",
                csv_escape(&row.variable),
                row.category.label(),
                csv_escape(&row.parameter),
                row.direction.label(),
                if row.is_dcs_interface { "Yes" } else { "No" },
                row.data_type,
                csv_escape(&row.effective_node_id),
                csv_escape(&row.initial_value),
                csv_escape(&row.description),
            ));
        }
        out
    }

    /// Run engineering & OPC UA pre-deploy readiness checks before pushing to Supervisor / OPC Server.
    pub fn pre_deploy_checks(&self) -> Vec<DeployCheck> {
        let mut checks = Vec::new();

        // 1. Dimensions
        if self.cvs.is_empty() || self.mvs.is_empty() {
            checks.push(DeployCheck {
                severity: DeployCheckSeverity::Error,
                title: "Controller Dimensions".to_string(),
                detail: format!(
                    "Need at least 1 CV and 1 MV (currently {} CV, {} MV).",
                    self.cvs.len(),
                    self.mvs.len()
                ),
            });
        } else {
            checks.push(DeployCheck {
                severity: DeployCheckSeverity::Ok,
                title: "Controller Dimensions".to_string(),
                detail: format!(
                    "{} CVs × {} MVs + {} DVs configured.",
                    self.cvs.len(),
                    self.mvs.len(),
                    self.dvs.len()
                ),
            });
        }

        // 2. Horizons & sample time
        if !self.sample_time.is_finite()
            || self.sample_time <= 0.0
            || self.prediction_horizon == 0
            || self.control_horizon == 0
            || self.control_horizon > self.prediction_horizon
        {
            checks.push(DeployCheck {
                severity: DeployCheckSeverity::Error,
                title: "Horizons & Sample Time".to_string(),
                detail: format!(
                    "Invalid timing: Ts={}s, P={}, M={} (require Ts > 0 and 1 <= M <= P).",
                    self.sample_time, self.prediction_horizon, self.control_horizon
                ),
            });
        } else {
            let ttss_min = (self.prediction_horizon as f64 * self.sample_time) / 60.0;
            checks.push(DeployCheck {
                severity: DeployCheckSeverity::Ok,
                title: "Horizons & Sample Time".to_string(),
                detail: format!(
                    "Ts = {}s, P = {} ({:.1} min TTSS), M = {}.",
                    self.sample_time, self.prediction_horizon, ttss_min, self.control_horizon
                ),
            });
        }

        // 3. Step response curves finite & valid
        let mv_curves = self.active_mv_curves();
        let dv_curves = self.active_dv_curves();
        let mut bad_curves = 0usize;
        for row in &mv_curves {
            for curve in row {
                if curve.len() != self.prediction_horizon
                    || curve.iter().any(|v| !v.is_finite())
                {
                    bad_curves += 1;
                }
            }
        }
        for row in &dv_curves {
            for curve in row {
                if curve.len() != self.prediction_horizon
                    || curve.iter().any(|v| !v.is_finite())
                {
                    bad_curves += 1;
                }
            }
        }
        if bad_curves > 0 {
            checks.push(DeployCheck {
                severity: DeployCheckSeverity::Error,
                title: "Step-Response Curves".to_string(),
                detail: format!(
                    "{} step-response curve(s) contain NaN/Inf or mismatched horizon length.",
                    bad_curves
                ),
            });
        } else {
            checks.push(DeployCheck {
                severity: DeployCheckSeverity::Ok,
                title: "Step-Response Curves".to_string(),
                detail: "All MV and DV step curves are finite and aligned to horizon P.".to_string(),
            });
        }

        // 4. Duplicate OPC UA NodeId check
        let io_rows = self.build_io_rows();
        let mut seen: HashMap<String, Vec<String>> = HashMap::new();
        for r in &io_rows {
            seen.entry(r.effective_node_id.clone())
                .or_default()
                .push(format!("{}.{}", r.variable, r.parameter));
        }
        let dups: Vec<(String, Vec<String>)> = seen
            .into_iter()
            .filter(|(_, refs)| refs.len() > 1)
            .collect();
        if !dups.is_empty() {
            let preview: Vec<String> = dups
                .iter()
                .take(3)
                .map(|(id, refs)| format!("'{}' ({})", id, refs.join(", ")))
                .collect();
            checks.push(DeployCheck {
                severity: DeployCheckSeverity::Error,
                title: "OPC UA NodeId Uniqueness".to_string(),
                detail: format!(
                    "{} duplicate NodeId collision(s): {}.",
                    dups.len(),
                    preview.join("; ")
                ),
            });
        } else {
            checks.push(DeployCheck {
                severity: DeployCheckSeverity::Ok,
                title: "OPC UA NodeId Uniqueness".to_string(),
                detail: format!(
                    "All {} OPC UA Variable nodes have unique NodeIds.",
                    io_rows.len()
                ),
            });
        }

        // 5. Limit ordering
        let mut inverted_limits = Vec::new();
        let mut eng_bounds_warn = Vec::new();
        for cv in &self.cvs {
            if cv.low > cv.high + 1e-9 || cv.low_low > cv.high_high + 1e-9 {
                inverted_limits.push(cv.name.clone());
            } else if cv.low_low > cv.low + 1e-9 || cv.high > cv.high_high + 1e-9 {
                eng_bounds_warn.push(cv.name.clone());
            }
        }
        for mv in &self.mvs {
            if mv.low > mv.high + 1e-9 || mv.low_low > mv.high_high + 1e-9 {
                inverted_limits.push(mv.name.clone());
            } else if mv.low_low > mv.low + 1e-9 || mv.high > mv.high_high + 1e-9 {
                eng_bounds_warn.push(mv.name.clone());
            }
        }
        if !inverted_limits.is_empty() {
            checks.push(DeployCheck {
                severity: DeployCheckSeverity::Error,
                title: "Operator & Engineering Limits".to_string(),
                detail: format!(
                    "Inverted Low > High limit on: {}.",
                    inverted_limits.join(", ")
                ),
            });
        } else if !eng_bounds_warn.is_empty() {
            checks.push(DeployCheck {
                severity: DeployCheckSeverity::Warn,
                title: "Operator & Engineering Limits".to_string(),
                detail: format!(
                    "Operator limits exceed LL/HH clamp on: {}.",
                    eng_bounds_warn.join(", ")
                ),
            });
        } else {
            checks.push(DeployCheck {
                severity: DeployCheckSeverity::Ok,
                title: "Operator & Engineering Limits".to_string(),
                detail: "All CV and MV limit bounds are consistently ordered.".to_string(),
            });
        }

        // 6. Unconnected CVs / MVs (all-zero MV gain rows or columns)
        let mut dead_cvs = Vec::new();
        for (i, cv) in self.cvs.iter().enumerate() {
            let has_link = mv_curves
                .get(i)
                .map(|row| {
                    row.iter()
                        .any(|c| c.iter().any(|v| v.abs() > 1e-9))
                })
                .unwrap_or(false);
            if !has_link {
                dead_cvs.push(cv.name.clone());
            }
        }
        let mut dead_mvs = Vec::new();
        for (j, mv) in self.mvs.iter().enumerate() {
            let has_link = (0..self.cvs.len()).any(|i| {
                mv_curves
                    .get(i)
                    .and_then(|r| r.get(j))
                    .map(|c| c.iter().any(|v| v.abs() > 1e-9))
                    .unwrap_or(false)
            });
            if !has_link {
                dead_mvs.push(mv.name.clone());
            }
        }
        if !dead_cvs.is_empty() || !dead_mvs.is_empty() {
            let mut parts = Vec::new();
            if !dead_cvs.is_empty() {
                parts.push(format!("Uncontrolled CVs: {}", dead_cvs.join(", ")));
            }
            if !dead_mvs.is_empty() {
                parts.push(format!("Unconnected MVs: {}", dead_mvs.join(", ")));
            }
            checks.push(DeployCheck {
                severity: DeployCheckSeverity::Warn,
                title: "Model Connectivity".to_string(),
                detail: parts.join(" | "),
            });
        } else if !self.cvs.is_empty() && !self.mvs.is_empty() {
            checks.push(DeployCheck {
                severity: DeployCheckSeverity::Ok,
                title: "Model Connectivity".to_string(),
                detail: "Every CV and MV has at least one non-zero dynamic model curve.".to_string(),
            });
        }

        // 7. Active CV constraint ranks
        let active_cv_count = self
            .cvs
            .iter()
            .filter(|cv| cv.rank < 9999 || cv.rank_low < 9999)
            .count();
        if !self.cvs.is_empty() && active_cv_count == 0 {
            checks.push(DeployCheck {
                severity: DeployCheckSeverity::Warn,
                title: "CV Constraint Ranks".to_string(),
                detail: "All CVs have High & Low ranks disabled (9999 / off) — controller has no active CV constraints.".to_string(),
            });
        } else {
            checks.push(DeployCheck {
                severity: DeployCheckSeverity::Ok,
                title: "CV Constraint Ranks".to_string(),
                detail: format!(
                    "{}/{} CVs have active constraint priority ranks.",
                    active_cv_count,
                    self.cvs.len()
                ),
            });
        }

        // 8. Watchdog health settings
        if self.watchdog.heartbeat_sec <= 0.0 || self.watchdog.max_solver_failures == 0 {
            checks.push(DeployCheck {
                severity: DeployCheckSeverity::Warn,
                title: "Watchdog & Heartbeat".to_string(),
                detail: format!(
                    "Watchdog weakened (heartbeat={}s, max_solver_failures={}). Recommend > 0.",
                    self.watchdog.heartbeat_sec, self.watchdog.max_solver_failures
                ),
            });
        } else {
            checks.push(DeployCheck {
                severity: DeployCheckSeverity::Ok,
                title: "Watchdog & Heartbeat".to_string(),
                detail: format!(
                    "Heartbeat {}s, max solver fails {}, max missed cycles {}, min {} CV / {} MV.",
                    self.watchdog.heartbeat_sec,
                    self.watchdog.max_solver_failures,
                    self.watchdog.max_missed_cycles,
                    self.watchdog.min_good_cvs,
                    self.watchdog.min_good_mvs
                ),
            });
        }

        // 9. Pure Native DCS RCAS guarantee
        checks.push(DeployCheck {
            severity: DeployCheckSeverity::Ok,
            title: "Pure Native DCS RCAS".to_string(),
            detail: "DCS acts as OPC UA Client; zero ModeTarget nodes emitted (MV engagement gated on DCS Mode == 3).".to_string(),
        });

        checks
    }

    /// Re-key persisted `deploy.io_overrides` whenever a CV, MV, or DV is renamed in Configuration.
    /// `role_prefix` is `"CV"`, `"MV"`, or `"DV"`.
    pub fn propagate_variable_rename(&mut self, role_prefix: &str, old_name: &str, new_name: &str) {
        if old_name == new_name || old_name.is_empty() || new_name.is_empty() {
            return;
        }
        let old_prefix = format!("{}:{}:", role_prefix, old_name);
        let new_prefix = format!("{}:{}:", role_prefix, new_name);
        let matching_keys: Vec<String> = self
            .deploy
            .io_overrides
            .keys()
            .filter(|k| k.starts_with(&old_prefix))
            .cloned()
            .collect();
        for old_key in matching_keys {
            if let Some(val) = self.deploy.io_overrides.remove(&old_key) {
                let suffix = &old_key[old_prefix.len()..];
                let new_key = format!("{}{}", new_prefix, suffix);
                self.deploy.io_overrides.insert(new_key, val);
            }
        }
    }

    /// Return any duplicate non-empty variable names across CVs, MVs, and DVs.
    pub fn duplicate_variable_names(&self) -> Vec<String> {
        let mut counts: HashMap<String, usize> = HashMap::new();
        for name in self
            .cvs
            .iter()
            .map(|c| c.name.trim())
            .chain(self.mvs.iter().map(|m| m.name.trim()))
            .chain(self.dvs.iter().map(|d| d.name.trim()))
        {
            if !name.is_empty() {
                *counts.entry(name.to_string()).or_insert(0) += 1;
            }
        }
        let mut dups: Vec<String> = counts
            .into_iter()
            .filter(|(_, c)| *c > 1)
            .map(|(k, _)| k)
            .collect();
        dups.sort();
        dups
    }

    /// Generate OPC UA node map YAML (pure RCAS — no ModeTarget node).
    pub fn to_opcua_yaml(&self) -> String {
        let sys_name = self.clean_name();
        let sys_obj = self.deploy.default_object_id(&sys_name);
        let ns_uri = self.deploy.effective_namespace(&sys_name);
        let pred_zeros = vec!["0.0"; self.prediction_horizon.max(1)].join(",");
        let plan_zeros = vec!["0.0"; self.control_horizon.max(1)].join(",");

        let mut y = format!(
            "namespace: \"{}\"\nnodes:\n  # System Control & Watchdog Diagnostics\n  - nodeId: \"{}\"\n    nodeClass: \"Object\"\n",
            ns_uri.replace('"', "\\\""),
            sys_obj.replace('"', "\\\"")
        );
        for (name, dtype, init) in [
            ("OperatingMode", "Int32", "0"),
            ("Heartbeat", "Int32", "0"),
            ("ControllerStatus", "String", "\"Off\""),
            ("WhyOff", "String", "\"OK\""),
            ("LastRunTime", "String", "\"\""),
            ("ExecutionTimeMs", "Double", "0.0"),
            ("NextRun", "Double", "0.0"),
            ("SolverStatus", "Int32", "0"),
            ("Feasible", "Boolean", "true"),
            ("ActiveConstraints", "Int32", "0"),
            ("Robustness", "Double", "0.0"),
            ("ObjectiveFunction", "Double", "0.0"),
            ("SaveConfiguration", "Boolean", "false"),
            ("ConfigurationStatus", "String", "\"Ready\""),
        ] {
            let nid = self
                .deploy
                .resolve(&format!("SYS:{}", name), &sys_name, name);
            y.push_str(&format!(
                "  - nodeId: \"{}\"\n    nodeClass: \"Variable\"\n    dataType: \"{}\"\n    initialValue: {}\n",
                nid.replace('"', "\\\""),
                dtype,
                init
            ));
        }
        y.push('\n');

        for cv in &self.cvs {
            let obj_id = self.deploy.default_object_id(&cv.name);
            y.push_str(&format!(
                "  # CV: {}\n  - nodeId: \"{}\"\n    nodeClass: \"Object\"\n",
                cv.name,
                obj_id.replace('"', "\\\"")
            ));
            if !cv.description.trim().is_empty() {
                y.push_str(&format!(
                    "    description: \"{}\"\n",
                    cv.description.replace('"', "\\\"")
                ));
            }
            for (suffix, val) in [
                ("PV", 0.0),
                ("Target", 0.5 * (cv.low + cv.high)),
                ("LowLimit", cv.low),
                ("HighLimit", cv.high),
                ("LowLowLimit", cv.low_low),
                ("HighHighLimit", cv.high_high),
                ("Bias", 0.0),
                ("SteadyState", 0.0),
            ] {
                let nid = self
                    .deploy
                    .resolve(&format!("CV:{}:{}", cv.name, suffix), &cv.name, suffix);
                y.push_str(&format!(
                    "  - nodeId: \"{}\"\n    nodeClass: \"Variable\"\n    dataType: \"Double\"\n    initialValue: {}\n",
                    nid.replace('"', "\\\""),
                    val
                ));
            }
            let status_nid = self
                .deploy
                .resolve(&format!("CV:{}:Status", cv.name), &cv.name, "Status");
            y.push_str(&format!(
                "  - nodeId: \"{}\"\n    nodeClass: \"Variable\"\n    dataType: \"String\"\n    initialValue: \"Normal\"\n",
                status_nid.replace('"', "\\\"")
            ));
            let pred_nid = self.deploy.resolve(
                &format!("CV:{}:Prediction", cv.name),
                &cv.name,
                "Prediction",
            );
            y.push_str(&format!(
                "  - nodeId: \"{}\"\n    nodeClass: \"Variable\"\n    dataType: \"DoubleArray\"\n    initialValue: [{}]\n\n",
                pred_nid.replace('"', "\\\""),
                pred_zeros
            ));
        }

        for mv in &self.mvs {
            let obj_id = self.deploy.default_object_id(&mv.name);
            y.push_str(&format!(
                "  # MV: {}\n  - nodeId: \"{}\"\n    nodeClass: \"Object\"\n",
                mv.name,
                obj_id.replace('"', "\\\"")
            ));
            if !mv.description.trim().is_empty() {
                y.push_str(&format!(
                    "    description: \"{}\"\n",
                    mv.description.replace('"', "\\\"")
                ));
            }
            for (suffix, val) in [
                ("PV", 0.0),
                ("SP", 0.0),
                ("OP", 0.0),
                ("LowLimit", mv.low),
                ("HighLimit", mv.high),
                ("LowLowLimit", mv.low_low),
                ("HighHighLimit", mv.high_high),
                ("Weight", mv.weight_r),
                ("LastMove", 0.0),
                ("SteadyState", 0.0),
            ] {
                let nid = self
                    .deploy
                    .resolve(&format!("MV:{}:{}", mv.name, suffix), &mv.name, suffix);
                y.push_str(&format!(
                    "  - nodeId: \"{}\"\n    nodeClass: \"Variable\"\n    dataType: \"Double\"\n    initialValue: {}\n",
                    nid.replace('"', "\\\""),
                    val
                ));
            }
            if let Some(t) = mv.target {
                if mv.target_weight > 0.0 {
                    let target_nid = self.deploy.resolve(
                        &format!("MV:{}:Target", mv.name),
                        &mv.name,
                        "Target",
                    );
                    y.push_str(&format!(
                        "  - nodeId: \"{}\"\n    nodeClass: \"Variable\"\n    dataType: \"Double\"\n    initialValue: {}\n",
                        target_nid.replace('"', "\\\""),
                        t
                    ));
                }
            }
            let mode_nid = self
                .deploy
                .resolve(&format!("MV:{}:Mode", mv.name), &mv.name, "Mode");
            y.push_str(&format!(
                "  - nodeId: \"{}\"\n    nodeClass: \"Variable\"\n    dataType: \"Int32\"\n    initialValue: 0\n    comment: \"0=Operator, 1=Auto, 2=Cascade, 3=RemoteCascade\"\n",
                mode_nid.replace('"', "\\\"")
            ));
            let why_nid = self
                .deploy
                .resolve(&format!("MV:{}:WhyOff", mv.name), &mv.name, "WhyOff");
            y.push_str(&format!(
                "  - nodeId: \"{}\"\n    nodeClass: \"Variable\"\n    dataType: \"String\"\n    initialValue: \"OK\"\n",
                why_nid.replace('"', "\\\"")
            ));
            let plan_nid = self.deploy.resolve(
                &format!("MV:{}:FuturePlan", mv.name),
                &mv.name,
                "FuturePlan",
            );
            y.push_str(&format!(
                "  - nodeId: \"{}\"\n    nodeClass: \"Variable\"\n    dataType: \"DoubleArray\"\n    initialValue: [{}]\n\n",
                plan_nid.replace('"', "\\\""),
                plan_zeros
            ));
        }

        for dv in &self.dvs {
            let obj_id = self.deploy.default_object_id(&dv.name);
            y.push_str(&format!(
                "  # DV: {}\n  - nodeId: \"{}\"\n    nodeClass: \"Object\"\n",
                dv.name,
                obj_id.replace('"', "\\\"")
            ));
            if !dv.description.trim().is_empty() {
                y.push_str(&format!(
                    "    description: \"{}\"\n",
                    dv.description.replace('"', "\\\"")
                ));
            }
            for (suffix, val) in [
                ("PV", 0.0),
                ("LowLimit", dv.low),
                ("HighLimit", dv.high),
                ("SteadyState", 0.0),
            ] {
                let nid = self
                    .deploy
                    .resolve(&format!("DV:{}:{}", dv.name, suffix), &dv.name, suffix);
                y.push_str(&format!(
                    "  - nodeId: \"{}\"\n    nodeClass: \"Variable\"\n    dataType: \"Double\"\n    initialValue: {}\n",
                    nid.replace('"', "\\\""),
                    val
                ));
            }
            y.push('\n');
        }

        y
    }

    /// Import a legacy DMC step-response file (`.mdl` / `.txt`).
    pub fn import_legacy_dmc_text(content: &str, file_stem: &str) -> Result<Self> {
        let lines: Vec<&str> = content.lines().collect();
        if lines.len() < 4 {
            return Err(anyhow!("File is too short to be a legacy DMC model"));
        }

        // Find header line: 0  num_mvs  horizon  tss_min
        let mut header_idx = None;
        let mut num_mvs = 0usize;
        let mut horizon = 0usize;
        let mut tss_min = 20.0f64;

        for (i, line) in lines.iter().enumerate().take(10) {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() >= 4 {
                if let (Ok(m), Ok(h), Ok(tss)) = (
                    parts[1].parse::<usize>(),
                    parts[2].parse::<usize>(),
                    parts[3].parse::<f64>(),
                ) {
                    if m > 0 && h > 0 && tss > 0.0 {
                        header_idx = Some(i);
                        num_mvs = m;
                        horizon = h;
                        tss_min = tss;
                        break;
                    }
                }
            }
        }

        let start = header_idx.ok_or_else(|| {
            anyhow!("Could not locate legacy DMC header line (expected: 0 <num_mvs> <horizon> <tss_min>)")
        })?;

        let sample_time = ((tss_min * 60.0) / (horizon as f64)).max(1.0);

        let mut cv_names: Vec<String> = Vec::new();
        let mut cv_units: Vec<String> = Vec::new();
        let mut mv_names: Vec<String> = Vec::new();
        let mut mv_units: Vec<String> = Vec::new();
        let mut curves: Vec<Vec<Vec<f64>>> = Vec::new();

        let mut idx = start + 1;
        while idx < lines.len() {
            let raw = lines[idx];
            let trimmed = raw.trim();
            idx += 1;
            if trimmed.is_empty() {
                continue;
            }

            let parts: Vec<&str> = trimmed.split_whitespace().collect();
            // Detect CV block header: "<CV_NAME> <UNITS> <flag> <num>" (does not start with numeric)
            let first_is_num = parts[0].parse::<f64>().is_ok();
            if !first_is_num && parts.len() >= 2 {
                // Check if this starts a new CV or an MV curve inside the current CV
                let looks_like_cv = parts.len() >= 4
                    && parts[2].parse::<i32>().is_ok()
                    && parts[3].parse::<f64>().is_ok();

                if looks_like_cv {
                    cv_names.push(parts[0].to_string());
                    cv_units.push(parts[1].to_string());
                    curves.push(vec![vec![0.0; horizon]; num_mvs]);
                    continue;
                }

                // Otherwise treat as MV entry within the current CV
                if let Some(cv_row) = curves.last_mut() {
                    let mv_name = parts[0].to_string();
                    let mv_unit = parts.get(1).copied().unwrap_or("").to_string();
                    let mv_pos = if let Some(pos) = mv_names.iter().position(|n| n == &mv_name) {
                        pos
                    } else {
                        mv_names.push(mv_name);
                        mv_units.push(mv_unit);
                        mv_names.len() - 1
                    };

                    // Read numeric step coefficients across subsequent lines until we have `horizon` values
                    let mut vals = Vec::with_capacity(horizon);
                    while vals.len() < horizon && idx < lines.len() {
                        let next_trim = lines[idx].trim();
                        if next_trim.is_empty() {
                            idx += 1;
                            continue;
                        }
                        let nums: Result<Vec<f64>, _> = next_trim
                            .split_whitespace()
                            .map(|tok| tok.parse::<f64>())
                            .collect();
                        match nums {
                            Ok(v) if !v.is_empty() => {
                                vals.extend(v);
                                idx += 1;
                            }
                            _ => break,
                        }
                    }

                    if !vals.is_empty() {
                        vals.truncate(horizon);
                        let last = *vals.last().unwrap_or(&0.0);
                        vals.resize(horizon, last);
                        if mv_pos < cv_row.len() {
                            cv_row[mv_pos] = vals;
                        }
                    }
                }
            }
        }

        if cv_names.is_empty() || mv_names.is_empty() {
            return Err(anyhow!("No CV/MV curves found in legacy DMC file"));
        }

        // Normalize mv_names count to match parsed MVs
        let final_mvs = mv_names.len();
        for row in &mut curves {
            row.truncate(final_mvs);
            while row.len() < final_mvs {
                row.push(vec![0.0; horizon]);
            }
        }

        let cvs: Vec<StudioCv> = cv_names
            .iter()
            .enumerate()
            .map(|(i, name)| {
                let mut cv = StudioCv::new(i + 1);
                cv.name = name.clone();
                cv.units = cv_units.get(i).cloned().unwrap_or_default();
                cv.ece_high = 1.0;
                cv.ece_low = 1.0;
                cv
            })
            .collect();

        let mvs: Vec<StudioMv> = mv_names
            .iter()
            .enumerate()
            .map(|(i, name)| {
                let mut mv = StudioMv::new(i + 1);
                mv.name = name.clone();
                mv.units = mv_units.get(i).cloned().unwrap_or_default();
                mv.max_move = 1.0;
                mv
            })
            .collect();

        let mut model = Self {
            name: file_stem.to_string(),
            description: format!("Imported legacy DMC model ({})", file_stem),
            version: "1.3".to_string(),
            kind: ModelKind::StepResponse,
            sample_time,
            prediction_horizon: horizon,
            control_horizon: (horizon / 3).clamp(1, horizon),
            solver_tolerance: 1e-5,
            max_iterations: 100,
            robustness: 0.0,
            move_blocking: true,
            watchdog: WatchdogConfig::default(),
            deploy: DeployConfig::default(),
            cvs,
            mvs,
            dvs: Vec::new(),
            gain: Vec::new(),
            tau: Vec::new(),
            dead_time: Vec::new(),
            gain_dv: Vec::new(),
            tau_dv: Vec::new(),
            dead_time_dv: Vec::new(),
            step_coefficients: curves,
            dv_coefficients: Vec::new(),
            mv_cell_meta: Vec::new(),
            dv_cell_meta: Vec::new(),
        };
        model.sync_dimensions();
        Ok(model)
    }
}

/// Analytical integrating ramp-plus-lag (IFOPDT) curve sampled at t = (step + 1) * sample_time.
/// `rate_per_min` is steady-state ramp rate in EU/min per unit MV step.
pub fn ramp_curve(
    rate_per_min: f64,
    tau_sec: f64,
    theta_sec: f64,
    sample_time: f64,
    horizon: usize,
) -> Vec<f64> {
    let r = rate_per_min / 60.0; // EU/sec per unit MV
    let tau = tau_sec.max(0.0);
    let theta = theta_sec.max(0.0);
    let mut out = Vec::with_capacity(horizon);
    for step in 0..horizon {
        let t = ((step + 1) as f64) * sample_time;
        if t <= theta {
            out.push(0.0);
        } else {
            let dt = t - theta;
            if tau < 1e-6 {
                out.push(r * dt);
            } else {
                out.push(r * (dt - tau * (1.0 - (-dt / tau).exp())));
            }
        }
    }
    out
}

/// Deterministically replay a non-destructive stack of `CurveOpStep`s onto `base_curve`.
pub fn apply_curve_ops(
    base_curve: &[f64],
    ops: &[CurveOpStep],
    ts: f64,
    horizon: usize,
    is_integrating: bool,
) -> Vec<f64> {
    let ts = ts.max(0.1);
    let mut cur = if base_curve.len() == horizon {
        base_curve.to_vec()
    } else if base_curve.is_empty() {
        vec![0.0; horizon]
    } else {
        let mut c = base_curve.to_vec();
        let last = c.last().copied().unwrap_or(0.0);
        let slope = if is_integrating && c.len() >= 2 {
            c[c.len() - 1] - c[c.len() - 2]
        } else {
            0.0
        };
        while c.len() < horizon {
            let next = c.last().copied().unwrap_or(last) + slope;
            c.push(next);
        }
        c.truncate(horizon);
        c
    };

    for step in ops {
        if !step.enabled {
            continue;
        }
        match step.op {
            CurveOp::TimeShift { delta_sec } => {
                let n = cur.len();
                let tail = cur.last().copied().unwrap_or(0.0);
                let tail_slope = if is_integrating && n >= 2 {
                    cur[n - 1] - cur[n - 2]
                } else {
                    0.0
                };
                let mut shifted = Vec::with_capacity(n);
                for k in 0..n {
                    let t_src = ((k + 1) as f64) * ts - delta_sec;
                    let pos = t_src / ts; // 0 -> S(0)=0, 1 -> cur[0], n -> cur[n-1]
                    let v = if pos <= 0.0 {
                        0.0
                    } else if pos <= n as f64 {
                        let lo = pos.floor() as usize;
                        let hi = pos.ceil() as usize;
                        let frac = pos - (lo as f64);
                        let y0 = if lo == 0 { 0.0 } else { cur[(lo - 1).min(n - 1)] };
                        let y1 = if hi == 0 { 0.0 } else { cur[(hi - 1).min(n - 1)] };
                        y0 + frac * (y1 - y0)
                    } else if is_integrating {
                        tail + (pos - n as f64) * tail_slope
                    } else {
                        tail
                    };
                    shifted.push(v);
                }
                cur = shifted;
            }
            CurveOp::GainScale { factor } => {
                for v in &mut cur {
                    *v *= factor;
                }
            }
            CurveOp::TargetGain { target_k } => {
                if let Some(&last) = cur.last() {
                    if last.abs() > 1e-12 {
                        let f = target_k / last;
                        for v in &mut cur {
                            *v *= f;
                        }
                    }
                }
            }
            CurveOp::FitFopdt { k, tau_sec, theta_sec } => {
                cur = fopdt_curve(k, tau_sec, theta_sec, ts, horizon);
            }
            CurveOp::Smooth { half_window, passes } => {
                let hw = half_window.clamp(1, 25);
                let n = cur.len();
                if n >= 3 {
                    let orig_end = cur[n - 1];
                    for _ in 0..passes.clamp(1, 10) {
                        let prev = cur.clone();
                        for k in 0..n {
                            let mut num = 0.0;
                            let mut den = 0.0;
                            let lo = k as isize - hw as isize;
                            let hi = k as isize + hw as isize;
                            for j in lo..=hi {
                                let dist = (j - k as isize).unsigned_abs();
                                let w = (hw + 1 - dist) as f64;
                                let val = if j < 0 {
                                    0.0 // S(t <= 0) = 0 preserves sharp initial onset
                                } else if (j as usize) >= n {
                                    prev[n - 1]
                                } else {
                                    prev[j as usize]
                                };
                                num += w * val;
                                den += w;
                            }
                            cur[k] = num / den.max(1e-12);
                        }
                    }
                    // Preserve exact steady-state endpoint for self-regulating curves
                    if !is_integrating && cur[n - 1].abs() > 1e-12 && orig_end.abs() > 1e-12 {
                        let ratio = orig_end / cur[n - 1];
                        if ratio.is_finite() && (ratio - 1.0).abs() < 0.35 {
                            for v in &mut cur {
                                *v *= ratio;
                            }
                        }
                    }
                }
            }
            CurveOp::FlattenTail { tail_fraction } => {
                let n = cur.len();
                if n >= 4 && !is_integrating {
                    let frac = tail_fraction.clamp(0.05, 0.50);
                    let start = ((n as f64) * (1.0 - frac)).floor() as usize;
                    let start = start.min(n - 2);
                    let count = (n - start).max(1);
                    let target_ss: f64 = cur[start..n].iter().sum::<f64>() / (count as f64);
                    for k in start..n {
                        let u = (k - start + 1) as f64 / (count as f64);
                        // Smooth cosine blend 0 -> 1 over the tail region
                        let blend = 0.5 * (1.0 - (std::f64::consts::PI * u).cos());
                        cur[k] = cur[k] * (1.0 - blend) + target_ss * blend;
                    }
                }
            }
            CurveOp::PureRamp {
                rate_per_min,
                dead_time_sec,
                response_time_sec,
            } => {
                cur = ramp_curve(rate_per_min, response_time_sec, dead_time_sec, ts, horizon);
            }
        }
    }
    cur
}

/// FOPDT curve sampled at t = (step + 1) * sample_time (matches `apc_engine/src/modelloader.rs`).
pub fn fopdt_curve(k: f64, tau: f64, theta: f64, sample_time: f64, horizon: usize) -> Vec<f64> {
    let mut curve = Vec::with_capacity(horizon);
    for step in 0..horizon {
        let t = ((step + 1) as f64) * sample_time;
        if t < theta {
            curve.push(0.0);
        } else if tau.abs() < 1e-6 {
            curve.push(k);
        } else if t <= theta {
            curve.push(0.0);
        } else {
            let exponent = -(t - theta) / tau;
            curve.push(k * (1.0 - exponent.exp()));
        }
    }
    curve
}

/// Time-accurate linear resampling of a step-response curve from `(old_dt, curve.len())`
/// onto `(new_dt, new_p)` with `S(0) = 0`. Beyond the source horizon, holds flat at steady state
/// for self-regulating CVs or continues linearly along the tail slope for integrating CVs.
pub fn resample_step_curve(
    curve: &[f64],
    old_dt: f64,
    new_dt: f64,
    new_p: usize,
    is_integrating: bool,
) -> Vec<f64> {
    if new_p == 0 {
        return Vec::new();
    }
    if curve.is_empty() || old_dt <= 0.0 || new_dt <= 0.0 {
        return vec![0.0; new_p];
    }
    let n = curve.len();
    let tail = curve[n - 1];
    let tail_slope_per_old_step = if is_integrating && n >= 2 {
        curve[n - 1] - curve[n - 2]
    } else {
        0.0
    };

    let mut out = Vec::with_capacity(new_p);
    for step in 0..new_p {
        let t = ((step + 1) as f64) * new_dt;
        let pos = t / old_dt; // 0.0 -> S(0)=0, 1.0 -> curve[0], n -> curve[n-1]
        let val = if pos <= 0.0 {
            0.0
        } else if pos <= n as f64 {
            let lo = pos.floor() as usize;
            let hi = pos.ceil() as usize;
            let frac = pos - (lo as f64);
            let y0 = if lo == 0 { 0.0 } else { curve[(lo - 1).min(n - 1)] };
            let y1 = if hi == 0 { 0.0 } else { curve[(hi - 1).min(n - 1)] };
            y0 + frac * (y1 - y0)
        } else if is_integrating {
            tail + (pos - n as f64) * tail_slope_per_old_step
        } else {
            tail
        };
        out.push(val);
    }
    out
}

fn resize_2d(mat: &mut Vec<Vec<f64>>, rows: usize, cols: usize, default_val: f64) {
    mat.resize(rows, vec![default_val; cols]);
    for r in mat.iter_mut() {
        r.resize(cols, default_val);
    }
}

fn resize_3d(cube: &mut Vec<Vec<Vec<f64>>>, d0: usize, d1: usize, d2: usize) {
    cube.resize(d0, vec![vec![0.0; d2]; d1]);
    for row in cube.iter_mut() {
        row.resize(d1, vec![0.0; d2]);
        for curve in row.iter_mut() {
            let last = curve.last().copied().unwrap_or(0.0);
            curve.resize(d2, last);
        }
    }
}
