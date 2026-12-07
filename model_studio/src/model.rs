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
use nalgebra::DMatrix;
use serde::{Deserialize, Serialize};
use serde_json::json;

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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CvModeChoice {
    Target,
    Zone,
    Maximize,
    Minimize,
}

impl CvModeChoice {
    pub fn label(&self) -> &'static str {
        match self {
            CvModeChoice::Target => "Target",
            CvModeChoice::Zone => "Zone",
            CvModeChoice::Maximize => "Maximize",
            CvModeChoice::Minimize => "Minimize",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MvModeChoice {
    Target,
    Maximize,
    Minimize,
}

impl MvModeChoice {
    pub fn label(&self) -> &'static str {
        match self {
            MvModeChoice::Target => "Target",
            MvModeChoice::Maximize => "Maximize",
            MvModeChoice::Minimize => "Minimize",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StudioCv {
    pub name: String,
    pub description: String,
    pub units: String,
    pub weight: f64,
    pub alpha: f64,
    pub rank: u32,
    pub ece_high: f64,
    pub ece_low: f64,
    pub lp_cost: f64,
    pub bias_filter: f64,
    pub slack_weight: f64,
    pub is_integrating: bool,
    pub mode: CvModeChoice,
    pub low_low: f64,
    pub low: f64,
    pub target: f64,
    pub high: f64,
    pub high_high: f64,
}

impl StudioCv {
    pub fn new(index: usize) -> Self {
        Self {
            name: format!("CV{}", index),
            description: String::new(),
            units: "degC".to_string(),
            weight: 1.0,
            alpha: 0.7,
            rank: 1,
            ece_high: 2.0,
            ece_low: 2.0,
            lp_cost: 0.0,
            bias_filter: 0.5,
            slack_weight: 1000.0,
            is_integrating: false,
            mode: CvModeChoice::Target,
            low_low: 0.0,
            low: 10.0,
            target: 50.0,
            high: 90.0,
            high_high: 100.0,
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
    pub lp_cost: f64,
    pub lp_quad_cost: f64,
    pub mode: MvModeChoice,
    pub target: Option<f64>,
    pub target_weight: f64,
    pub low_low: f64,
    pub low: f64,
    pub high: f64,
    pub high_high: f64,
}

impl StudioMv {
    pub fn new(index: usize) -> Self {
        Self {
            name: format!("MV{}", index),
            description: String::new(),
            units: "%".to_string(),
            weight_r: 1.0,
            max_move: 5.0,
            lp_cost: 0.0,
            lp_quad_cost: 1e-4,
            mode: MvModeChoice::Target,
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
    pub low: f64,
    pub high: f64,
}

impl StudioDv {
    pub fn new(index: usize) -> Self {
        Self {
            name: format!("DV{}", index),
            description: String::new(),
            units: "m3/h".to_string(),
            low: 0.0,
            high: 100.0,
        }
    }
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
    pub terminal_weight_factor: f64,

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
            terminal_weight_factor: 1.0,
            cvs: vec![
                StudioCv {
                    name: "Top_Comp".to_string(),
                    description: "Top Product Composition".to_string(),
                    units: "mol%".to_string(),
                    weight: 1.0,
                    alpha: 0.7,
                    rank: 1,
                    ece_high: 0.5,
                    ece_low: 1.0,
                    lp_cost: 0.0,
                    bias_filter: 0.5,
                    slack_weight: 1000.0,
                    is_integrating: false,
                    mode: CvModeChoice::Zone,
                    low_low: 90.0,
                    low: 94.0,
                    target: 96.0,
                    high: 98.0,
                    high_high: 100.0,
                },
                StudioCv {
                    name: "Btm_Temp".to_string(),
                    description: "Bottom Tray Temperature".to_string(),
                    units: "degC".to_string(),
                    weight: 1.0,
                    alpha: 0.7,
                    rank: 2,
                    ece_high: 1.5,
                    ece_low: 2.0,
                    lp_cost: 0.0,
                    bias_filter: 0.5,
                    slack_weight: 1000.0,
                    is_integrating: false,
                    mode: CvModeChoice::Target,
                    low_low: 100.0,
                    low: 115.0,
                    target: 125.0,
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
                    lp_cost: 0.5,
                    lp_quad_cost: 1e-4,
                    mode: MvModeChoice::Target,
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
                    lp_cost: 2.0,
                    lp_quad_cost: 1e-4,
                    mode: MvModeChoice::Target,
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
        };
        m.sync_dimensions();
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

        resize_3d(&mut self.step_coefficients, n_cv, n_mv, p);
        resize_3d(&mut self.dv_coefficients, n_cv, n_dv, p);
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

    /// Compute steady-state gain matrix G (num_cv × num_mv) and Relative Gain Array (RGA) if square & invertible.
    pub fn steady_state_gain_and_rga(&self) -> (DMatrix<f64>, Option<DMatrix<f64>>, Option<f64>) {
        let n_cv = self.cvs.len();
        let n_mv = self.mvs.len();
        let curves = self.active_mv_curves();
        let mut g = DMatrix::zeros(n_cv, n_mv);
        for i in 0..n_cv {
            for j in 0..n_mv {
                g[(i, j)] = curves[i][j].last().copied().unwrap_or(0.0);
            }
        }
        let cond = if n_cv > 0 && n_mv > 0 {
            let svd = g.clone().svd(false, false);
            let smin = svd.singular_values.min();
            let smax = svd.singular_values.max();
            if smin > 1e-12 {
                Some(smax / smin)
            } else {
                Some(f64::INFINITY)
            }
        } else {
            None
        };
        let rga = if n_cv > 0 && n_cv == n_mv {
            g.clone().try_inverse().map(|g_inv| {
                let g_inv_t = g_inv.transpose();
                g.component_mul(&g_inv_t)
            })
        } else {
            None
        };
        (g, rga, cond)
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
                weight: cv.weight,
                alpha: cv.alpha,
                ece_factor: cv.ece_high,
                ece_high: Some(cv.ece_high),
                ece_low: Some(cv.ece_low),
                rank: cv.rank.max(1),
                lp_cost: cv.lp_cost,
                bias_filter: cv.bias_filter.clamp(0.01, 1.0),
                optimization_mode: match cv.mode {
                    CvModeChoice::Target => OptimizationMode::Target { value: cv.target },
                    CvModeChoice::Zone => OptimizationMode::Zone,
                    CvModeChoice::Maximize => OptimizationMode::Maximize,
                    CvModeChoice::Minimize => OptimizationMode::Minimize,
                },
                slack_weight: cv.slack_weight,
                is_integrating: cv.is_integrating,
                limits: CvLimits {
                    low_low: cv.low_low,
                    low: cv.low,
                    target: cv.target,
                    high: cv.high,
                    high_high: cv.high_high,
                },
                node_ids: CvNodes {
                    pv: format!("{}:PV", cv.name),
                    target: format!("{}:Target", cv.name),
                    prediction: format!("{}:Prediction", cv.name),
                    limits: LimitNodes {
                        high: format!("{}:HighLimit", cv.name),
                        low: format!("{}:LowLimit", cv.name),
                        hh: format!("{}:HighHighLimit", cv.name),
                        ll: format!("{}:LowLowLimit", cv.name),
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
                optimization_mode: match mv.mode {
                    MvModeChoice::Target => MvOptimizationMode::Target {
                        value: mv.target.unwrap_or(0.0),
                    },
                    MvModeChoice::Maximize => MvOptimizationMode::Maximize,
                    MvModeChoice::Minimize => MvOptimizationMode::Minimize,
                },
                target: mv.target,
                target_weight: mv.target_weight,
                lp_cost: mv.lp_cost,
                lp_quad_cost: mv.lp_quad_cost,
                limits: MvLimits {
                    low_low: mv.low_low,
                    low: mv.low,
                    high: mv.high,
                    high_high: mv.high_high,
                },
                node_ids: MvNodes {
                    pv: format!("{}:PV", mv.name),
                    sp: format!("{}:SP", mv.name),
                    op: format!("{}:OP", mv.name),
                    mode: format!("{}:Mode", mv.name),
                    target: mv
                        .target
                        .filter(|_| mv.target_weight > 0.0)
                        .map(|_| format!("{}:Target", mv.name)),
                    future_plan: format!("{}:FuturePlan", mv.name),
                    limits: LimitNodes {
                        high: format!("{}:HighLimit", mv.name),
                        low: format!("{}:LowLimit", mv.name),
                        hh: format!("{}:HighHighLimit", mv.name),
                        ll: format!("{}:LowLowLimit", mv.name),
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
                limits: DvLimits {
                    low: dv.low,
                    high: dv.high,
                },
                node_ids: DvNodes {
                    pv: format!("{}:PV", dv.name),
                    limits: DvLimitNodes {
                        high: format!("{}:HighLimit", dv.name),
                        low: format!("{}:LowLimit", dv.name),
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

        UnifiedModel {
            metadata: Metadata {
                name: clean,
                description: self.description.clone(),
                version: self.version.clone(),
                model_type: self.kind.as_str().to_string(),
            },
            tuning: Tuning {
                prediction_horizon: self.prediction_horizon,
                control_horizon: self.control_horizon,
                sample_time: self.sample_time,
                solver_tolerance: self.solver_tolerance,
                max_iterations: self.max_iterations,
                terminal_weight_factor: self.terminal_weight_factor,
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
                weight: cv.weight,
                alpha: cv.alpha,
                rank: cv.rank.max(1),
                ece_high: cv.effective_ece_high(),
                ece_low: cv.effective_ece_low(),
                lp_cost: cv.lp_cost,
                bias_filter: cv.bias_filter,
                slack_weight: cv.slack_weight,
                is_integrating: cv.is_integrating,
                mode: match cv.optimization_mode {
                    OptimizationMode::Target { .. } => CvModeChoice::Target,
                    OptimizationMode::Zone => CvModeChoice::Zone,
                    OptimizationMode::Maximize => CvModeChoice::Maximize,
                    OptimizationMode::Minimize => CvModeChoice::Minimize,
                },
                low_low: cv.limits.low_low,
                low: cv.limits.low,
                target: cv.limits.target,
                high: cv.limits.high,
                high_high: cv.limits.high_high,
            })
            .collect();

        let mvs = u
            .variables
            .mvs
            .iter()
            .map(|mv| StudioMv {
                name: mv.name.clone(),
                description: mv.description.clone(),
                units: mv.units.clone(),
                weight_r: mv.weight_r,
                max_move: mv.max_move,
                lp_cost: mv.lp_cost,
                lp_quad_cost: mv.lp_quad_cost,
                mode: match mv.optimization_mode {
                    MvOptimizationMode::Target { .. } => MvModeChoice::Target,
                    MvOptimizationMode::Maximize => MvModeChoice::Maximize,
                    MvOptimizationMode::Minimize => MvModeChoice::Minimize,
                },
                target: mv.target,
                target_weight: mv.target_weight,
                low_low: mv.limits.low_low,
                low: mv.limits.low,
                high: mv.limits.high,
                high_high: mv.limits.high_high,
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
            terminal_weight_factor: u.tuning.terminal_weight_factor,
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
        };
        model.sync_dimensions();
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
                    "weight": cv.weight,
                    "alpha": cv.alpha,
                    "ece_factor": cv.ece_factor,
                    "ece_high": cv.effective_ece_high(),
                    "ece_low": cv.effective_ece_low(),
                    "rank": cv.rank,
                    "lp_cost": cv.lp_cost,
                    "bias_filter": cv.bias_filter,
                    "slack_weight": cv.slack_weight,
                    "is_integrating": cv.is_integrating,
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

        let root = json!({
            "metadata": {
                "name": u.metadata.name,
                "description": u.metadata.description,
                "version": u.metadata.version,
                "model_type": u.metadata.model_type
            },
            "tuning": {
                "prediction_horizon": u.tuning.prediction_horizon,
                "control_horizon": u.tuning.control_horizon,
                "sample_time": u.tuning.sample_time,
                "solver_tolerance": u.tuning.solver_tolerance,
                "max_iterations": u.tuning.max_iterations,
                "terminal_weight_factor": u.tuning.terminal_weight_factor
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

    /// Generate OPC UA node map YAML (pure RCAS — no ModeTarget node).
    pub fn to_opcua_yaml(&self) -> String {
        let sys_node = self.clean_name();
        let pred_zeros = vec!["0.0"; self.prediction_horizon.max(1)].join(",");
        let plan_zeros = vec!["0.0"; self.control_horizon.max(1)].join(",");

        let mut y = format!(
            "namespace: \"urn:authrity:plant:{}\"\nnodes:\n  # System Control\n  - nodeId: \"{}\"\n    nodeClass: \"Object\"\n",
            sys_node, sys_node
        );
        for (name, dtype, init) in [
            ("OperatingMode", "Int32", "0"),
            ("ExecutionTimeMs", "Double", "0.0"),
            ("NextRun", "Double", "0.0"),
            ("SolverStatus", "Int32", "0"),
            ("Heartbeat", "Int32", "0"),
            ("ObjectiveFunction", "Double", "0.0"),
            ("SaveConfiguration", "Boolean", "false"),
            ("ConfigurationStatus", "String", "\"Ready\""),
        ] {
            y.push_str(&format!(
                "  - nodeId: \"{}:{}\"\n    nodeClass: \"Variable\"\n    dataType: \"{}\"\n    initialValue: {}\n",
                sys_node, name, dtype, init
            ));
        }
        y.push('\n');

        for cv in &self.cvs {
            y.push_str(&format!(
                "  # CV: {}\n  - nodeId: \"{}\"\n    nodeClass: \"Object\"\n",
                cv.name, cv.name
            ));
            if !cv.description.trim().is_empty() {
                y.push_str(&format!(
                    "    description: \"{}\"\n",
                    cv.description.replace('"', "\\\"")
                ));
            }
            for (suffix, val) in [
                ("PV", 0.0),
                ("Target", cv.target),
                ("LowLimit", cv.low),
                ("HighLimit", cv.high),
                ("LowLowLimit", cv.low_low),
                ("HighHighLimit", cv.high_high),
                ("Weight", cv.weight),
                ("Alpha", cv.alpha),
                ("Bias", 0.0),
                ("SteadyState", 0.0),
            ] {
                y.push_str(&format!(
                    "  - nodeId: \"{}:{}\"\n    nodeClass: \"Variable\"\n    dataType: \"Double\"\n    initialValue: {}\n",
                    cv.name, suffix, val
                ));
            }
            y.push_str(&format!(
                "  - nodeId: \"{}:Prediction\"\n    nodeClass: \"Variable\"\n    dataType: \"DoubleArray\"\n    initialValue: [{}]\n\n",
                cv.name, pred_zeros
            ));
        }

        for mv in &self.mvs {
            y.push_str(&format!(
                "  # MV: {}\n  - nodeId: \"{}\"\n    nodeClass: \"Object\"\n",
                mv.name, mv.name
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
                y.push_str(&format!(
                    "  - nodeId: \"{}:{}\"\n    nodeClass: \"Variable\"\n    dataType: \"Double\"\n    initialValue: {}\n",
                    mv.name, suffix, val
                ));
            }
            if let Some(t) = mv.target {
                if mv.target_weight > 0.0 {
                    y.push_str(&format!(
                        "  - nodeId: \"{}:Target\"\n    nodeClass: \"Variable\"\n    dataType: \"Double\"\n    initialValue: {}\n",
                        mv.name, t
                    ));
                }
            }
            y.push_str(&format!(
                "  - nodeId: \"{}:Mode\"\n    nodeClass: \"Variable\"\n    dataType: \"Int32\"\n    initialValue: 0\n    comment: \"0=Operator, 1=Auto, 2=Cascade, 3=RemoteCascade\"\n",
                mv.name
            ));
            y.push_str(&format!(
                "  - nodeId: \"{}:FuturePlan\"\n    nodeClass: \"Variable\"\n    dataType: \"DoubleArray\"\n    initialValue: [{}]\n\n",
                mv.name, plan_zeros
            ));
        }

        for dv in &self.dvs {
            y.push_str(&format!(
                "  # DV: {}\n  - nodeId: \"{}\"\n    nodeClass: \"Object\"\n",
                dv.name, dv.name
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
                y.push_str(&format!(
                    "  - nodeId: \"{}:{}\"\n    nodeClass: \"Variable\"\n    dataType: \"Double\"\n    initialValue: {}\n",
                    dv.name, suffix, val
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
            terminal_weight_factor: 1.0,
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
        };
        model.sync_dimensions();
        Ok(model)
    }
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
