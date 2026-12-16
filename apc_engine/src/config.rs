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
    "parametric".to_string()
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
    #[allow(dead_code)]
    pub heartbeat_sec: f64,
    /// Consecutive QP/LP solver failures allowed before controller auto-sheds to OFF.
    #[serde(default = "default_watchdog_failures")]
    pub max_solver_failures: u32,
    /// Consecutive missed scan cycles allowed before controller auto-sheds to OFF.
    #[serde(default = "default_watchdog_failures")]
    #[allow(dead_code)]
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

/// Optimization mode for CVs
#[derive(Debug, Deserialize, Clone)]
#[serde(tag = "type")]
pub enum OptimizationMode {
    /// Traditional target tracking: minimize (CV - target)^2
    Target { 
        #[allow(dead_code)] // Used in pattern matching in DMC logic
        value: f64 
    },
    /// Zone control: no cost if within [low, high], penalize violations
    Zone,
    /// Maximize CV within limits (linear cost pushing toward high limit)
    Maximize,
    /// Minimize CV within limits (linear cost pushing toward low limit)
    Minimize,
}

impl Default for OptimizationMode {
    fn default() -> Self {
        OptimizationMode::Target { value: 0.0 }
    }
}

/// Per-CV unmeasured disturbance observer model (Kalman State Observer / Yokogawa PACE & DMC3 style).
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
    #[serde(default)]
    pub lp_cost: f64, // Steady-state LP linear cost ($/unit: negative = maximize, positive = minimize)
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
    #[serde(default)] // Default to Target mode with value from limits.target
    pub optimization_mode: OptimizationMode,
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
    pub target: f64,
    pub high: f64,
    pub high_high: f64,
}

#[derive(Debug, Deserialize, Clone)]
pub struct CvNodes {
    pub pv: String,
    pub target: String,
    pub prediction: String,
    #[serde(default)]
    pub status: Option<String>,
    // Included to match model.json structure
    #[allow(dead_code)] // Reserved for future HMI/DCS integration
    pub limits: LimitNodes, 
}

// --- MV DEFINITIONS ---
#[derive(Debug, Deserialize, Clone)]
#[serde(tag = "type")]
pub enum MvOptimizationMode {
    /// Traditional MV target tracking
    Target {
        #[allow(dead_code)]
        value: f64,
    },
    /// Push MV toward upper operating limit
    Maximize,
    /// Push MV toward lower operating limit
    Minimize,
}

impl Default for MvOptimizationMode {
    fn default() -> Self {
        MvOptimizationMode::Target { value: 0.0 }
    }
}

/// Directional MV Anti-Windup / Saturation Status (DMC3 / RMPCT / PACE standard).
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
    pub pv: String,          // Actual process measurement (used for mv_pv_tol anti-windup check)
    pub sp: String,          // Setpoint (where MPC writes in RCAS)
    #[allow(dead_code)] // Reserved for valve saturation / windup monitoring
    pub op: String,          // PID output to valve
    pub mode: String,        // Actual PID mode (Generic: 0=Operator, 1=Auto, 2=Cascade, 3=RemoteCascade)
    #[serde(default)]
    pub why_off: Option<String>, // Per-MV availability diagnostic node
    #[serde(default)]
    pub target: Option<String>, // Optional economic target node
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

// --- PHYSICS (MATRICES) ---
#[derive(Debug, Deserialize, Clone)]
pub struct Physics {
    // Parametric model (FOPDT)
    #[serde(default)]
    pub gain: Vec<Vec<f64>>,
    #[serde(default)]
    pub tau: Vec<Vec<f64>>,
    #[serde(default)]
    pub dead_time: Vec<Vec<f64>>,
    
    // DV (Disturbance Variable) FOPDT parameters
    #[serde(default)]
    pub gain_dv: Vec<Vec<f64>>,
    #[serde(default)]
    pub tau_dv: Vec<Vec<f64>>,
    #[serde(default)]
    pub dead_time_dv: Vec<Vec<f64>>,
    
    // Non-parametric model (Step Response Coefficients)
    // step_coefficients[cv_idx][mv_idx][time_step]
    #[serde(default)]
    pub step_coefficients: Vec<Vec<Vec<f64>>>,
    
    // dv_coefficients[cv_idx][dv_idx][time_step]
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
