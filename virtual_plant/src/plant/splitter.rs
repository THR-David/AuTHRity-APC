// src/plant/splitter.rs
//
// First-Principles Nonlinear C3/C4 Hydrocarbon Splitter Simulator (`VP_Splitter`)
//
// Combines a genuine 31-stage binary distillation ODE core (Skogestad Column A style
// tray-by-tray mass/component balances + Francis-weir tray hydraulics) with an industrial
// refinery instrumentation & hydraulics layer:
//   - Floating pressure (`PC_TOP_SP`) with pressure-dependent relative volatility alpha(P)
//   - Condenser pressure valve (`PC_TOP_OP`) driven by boilup load & condenser dT
//   - Column flooding differential pressure (`DP_COL_PV`) scaling with V^2 / rho_V(P) + L
//   - Integrating reflux drum level (`LI_DRUM_PV`) managed by distillate draw (`FC_DIST_SP`)
//   - Regulatory flow/steam valves (`FC_REBOIL_OP`, `FC_REFLUX_OP`)
//   - Overhead & bottoms GC analyzers (`AI_TOP_C4`, `AI_BTM_C3`) with chromatograph deadtime
//   - Sensitive rectifying & stripping tray temperatures (`TI_TOP_PV`, `TI_STRIP_PV`)
//   - Measured feed rate DV (`FI_FEED_PV`) + unmeasured feed composition (`z_F`) disturbance
//
// Includes deterministic offline step-test CSV generation (`generate_steptest_csv`) and
// nominal step-response model extraction (`extract_model_json_and_yaml`).

use anyhow::{Context, Result};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::fs;
use std::path::Path;

/// Number of equilibrium stages:
/// - Stage 0: Reboiler / Sump
/// - Stages 1..=29: Trays (Feed enters Stage 15 as saturated liquid, q_F = 1)
/// - Stage 30: Total Condenser / Reflux Drum
pub const NUM_STAGES: usize = 31;
pub const FEED_STAGE: usize = 15;
pub const RECT_TEMP_STAGE: usize = 25;
pub const STRIP_TEMP_STAGE: usize = 5;

// Nominal operating point (C3 / n-C4 Splitter)
pub const NOM_FEED: f64 = 100.0; // t/h
pub const NOM_FEED_TEMP: f64 = 68.0; // degC (near-saturated liquid, q_F = 1.0)
pub const NOM_FEED_COMP: f64 = 0.50; // light-key (C3) mass/mole fraction
pub const NOM_REFLUX: f64 = 125.0; // t/h (L)
pub const NOM_BOILUP: f64 = 175.0; // t/h (V)
pub const NOM_PRESSURE: f64 = 14.0; // barg (P)
pub const NOM_DISTILLATE: f64 = 50.0; // t/h (D)

// Physical column sizing (tonnes & minutes)
const ALPHA_NOM: f64 = 1.85; // C3/C4 relative volatility at 14.0 barg
const ALPHA_PRESSURE_EXP: f64 = 0.22; // alpha(P) = alpha_nom * ((P_nom+1.013)/(P+1.013))^0.22
const CP_OVER_HVAP: f64 = 0.0076; // 1/K: dq_F/dT_feed for C3/C4 mixture (cp ~ 2.6, dHvap ~ 340 kJ/kg)
const TRAY_HOLDUP_NOM: f64 = 0.55; // tonnes per tray
const REBOILER_HOLDUP_NOM: f64 = 4.0; // tonnes in sump
const DRUM_HOLDUP_NOM: f64 = 6.0; // tonnes at 50% level
const DRUM_TONNES_PER_PCT: f64 = 0.06; // 6 tonnes span across 0..100% (100% span = 6 t)
const TAU_TRAY_HYD_MIN: f64 = 0.06; // Francis weir hydraulic time constant (min)
const TAU_BTM_LEVEL_MIN: f64 = 1.0; // Local regulatory bottoms level controller lag (min)

// Regulatory slave loop time constants (min)
const TAU_REFLUX_MIN: f64 = 1.0;
const TAU_BOILUP_MIN: f64 = 1.5;
const TAU_PRESSURE_MIN: f64 = 2.0;
const TAU_DISTILLATE_MIN: f64 = 0.8;
const TAU_FEED_MIN: f64 = 0.8;
const TAU_FEED_TEMP_MIN: f64 = 2.5;
const TAU_VALVE_OP_MIN: f64 = 1.2;

// GC analyzer deadtimes (in integer minutes at 1-min ring buffer resolution)
const GC_TOP_DEADTIME_MIN: usize = 6;
const GC_BTM_DEADTIME_MIN: usize = 8;

// Cooling water inlet temp for condenser dT calculation
const T_CW_C: f64 = 24.0;

#[derive(Debug, Clone, Copy)]
pub struct SplitterInputs {
    pub reflux_sp: f64,     // FC_REFLUX_SP (t/h)
    pub reboil_sp: f64,     // FC_REBOIL_SP (t/h vapor boilup)
    pub pressure_sp: f64,   // PC_TOP_SP (barg)
    pub distillate_sp: f64, // FC_DIST_SP (t/h)
    pub feed_sp: f64,       // FC_FEED_SP (t/h) — MV in RCAS or DV when Mode != 3
    pub feed_temp_pv: f64,  // TI_FEED_PV (degC) — measured thermal quality DV
    pub feed_comp: f64,     // z_F (0..1 light key) — unmeasured disturbance
}

impl Default for SplitterInputs {
    fn default() -> Self {
        Self {
            reflux_sp: NOM_REFLUX,
            reboil_sp: NOM_BOILUP,
            pressure_sp: NOM_PRESSURE,
            distillate_sp: NOM_DISTILLATE,
            feed_sp: NOM_FEED,
            feed_temp_pv: NOM_FEED_TEMP,
            feed_comp: NOM_FEED_COMP,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct SplitterOutputs {
    // 9 Controlled Variables (CVs)
    pub ai_top_c4: f64,    // mol% C4 in overhead propane (GC delayed)
    pub ai_btm_c3: f64,    // mol% C3 in bottoms butane (GC delayed)
    pub ti_top_pv: f64,    // degC rectifying sensitive tray (Stage 25)
    pub ti_strip_pv: f64,  // degC stripping sensitive tray (Stage 5)
    pub li_drum_pv: f64,   // % reflux drum level (Integrating / Ramp CV)
    pub dp_col_pv: f64,    // kPa column differential pressure (flooding)
    pub pc_top_op: f64,    // % condenser pressure valve OP
    pub fc_reboil_op: f64, // % reboiler steam valve OP
    pub fc_reflux_op: f64, // % reflux flow valve OP

    // Regulatory loop feedback PVs & auxiliary OPs
    pub fc_reflux_pv: f64,
    pub fc_reboil_pv: f64,
    pub pc_top_pv: f64,
    pub fc_dist_pv: f64,
    pub fc_feed_pv: f64,
    pub fc_feed_op: f64,
    pub ti_feed_pv: f64,
    #[allow(dead_code)]
    pub fi_btm_pv: f64,
}

impl SplitterOutputs {
    pub fn cv_array(&self) -> [f64; 9] {
        [
            self.ai_top_c4,
            self.ai_btm_c3,
            self.ti_top_pv,
            self.ti_strip_pv,
            self.li_drum_pv,
            self.dp_col_pv,
            self.pc_top_op,
            self.fc_reboil_op,
            self.fc_reflux_op,
        ]
    }
}

/// Simple deterministic xorshift64 PRNG for reproducible sensor noise (no extra crates needed).
#[derive(Debug, Clone)]
struct Rng64 {
    state: u64,
}

impl Rng64 {
    fn new(seed: u64) -> Self {
        Self {
            state: seed.max(1),
        }
    }

    fn next_u64(&mut self) -> u64 {
        let mut x = self.state;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.state = x;
        x
    }

    /// Approximate zero-mean unit-variance Gaussian via sum of 6 uniforms (Irwin-Hall).
    fn next_normal(&mut self) -> f64 {
        let mut sum = 0.0;
        for _ in 0..6 {
            let u = (self.next_u64() as f64) / (u64::MAX as f64);
            sum += u;
        }
        (sum - 3.0) * 1.41421356237 // var(sum of 6 U[0,1]) = 6/12 = 0.5 -> std = 1/sqrt(2)
    }
}

#[derive(Debug, Clone)]
pub struct SplitterPlant {
    // Stage liquid compositions (light-key C3 fraction, 0..1)
    x: [f64; NUM_STAGES],
    // Stage liquid holdups (tonnes)
    m: [f64; NUM_STAGES],
    // Nominal liquid outflows per stage (t/min)
    l_nom: [f64; NUM_STAGES],

    // Regulatory slave loop PVs
    reflux_pv: f64,    // t/h
    boilup_pv: f64,    // t/h
    pressure_pv: f64,  // barg
    dist_pv: f64,      // t/h
    feed_pv: f64,      // t/h
    feed_temp_pv: f64, // degC
    btm_pv: f64,       // t/h

    // Smoothed valve OPs (%)
    pc_top_op: f64,
    fc_reboil_op: f64,
    fc_reflux_op: f64,
    fc_feed_op: f64,

    // GC analyzer deadtime ring buffers (sampled every 1.0 min)
    gc_top_buf: VecDeque<f64>,
    gc_btm_buf: VecDeque<f64>,
    gc_accum_min: f64,
    gc_top_held: f64,
    gc_btm_held: f64,

    // Optional measurement noise scale (0.0 = noise-free, 1.0 = realistic industrial noise)
    noise_scale: f64,
    rng: Rng64,

    // Whether to pin reflux drum level (used only during initial steady-state convergence)
    pin_drum_level: bool,
}

impl SplitterPlant {
    /// Construct a new `VP_Splitter` converged cleanly to exact nominal steady state.
    pub fn new(noise_scale: f64, seed: u64) -> Self {
        let mut l_nom = [0.0; NUM_STAGES];
        for i in 1..NUM_STAGES {
            // Below feed stage (1..=15): L + F; above feed stage (16..=29): L
            let flow_tph = if i <= FEED_STAGE {
                NOM_REFLUX + NOM_FEED
            } else {
                NOM_REFLUX
            };
            l_nom[i] = flow_tph / 60.0;
        }
        l_nom[0] = NOM_DISTILLATE / 60.0; // B_nom = 50 t/h

        let mut x = [0.5; NUM_STAGES];
        for i in 0..NUM_STAGES {
            let frac = (i as f64) / ((NUM_STAGES - 1) as f64);
            x[i] = 0.02 + 0.96 * frac;
        }

        let mut m = [TRAY_HOLDUP_NOM; NUM_STAGES];
        m[0] = REBOILER_HOLDUP_NOM;
        m[NUM_STAGES - 1] = DRUM_HOLDUP_NOM;

        let mut plant = Self {
            x,
            m,
            l_nom,
            reflux_pv: NOM_REFLUX,
            boilup_pv: NOM_BOILUP,
            pressure_pv: NOM_PRESSURE,
            dist_pv: NOM_DISTILLATE,
            feed_pv: NOM_FEED,
            feed_temp_pv: NOM_FEED_TEMP,
            btm_pv: NOM_FEED - NOM_DISTILLATE,
            pc_top_op: 52.0,
            fc_reboil_op: 55.0,
            fc_reflux_op: 52.0,
            fc_feed_op: 50.0,
            gc_top_buf: VecDeque::new(),
            gc_btm_buf: VecDeque::new(),
            gc_accum_min: 0.0,
            gc_top_held: 2.0,
            gc_btm_held: 2.0,
            noise_scale: 0.0,
            rng: Rng64::new(seed),
            pin_drum_level: true,
        };

        // Converge to exact steady state at nominal inputs (600 simulated minutes)
        let nom = SplitterInputs::default();
        for _ in 0..600 {
            plant.step_minutes(nom, 1.0);
        }

        // Fill GC deadtime buffers with exact converged steady-state compositions
        let top_c4 = 100.0 * (1.0 - plant.x[NUM_STAGES - 1]);
        let btm_c3 = 100.0 * plant.x[0];
        plant.gc_top_buf = VecDeque::from(vec![top_c4; GC_TOP_DEADTIME_MIN]);
        plant.gc_btm_buf = VecDeque::from(vec![btm_c3; GC_BTM_DEADTIME_MIN]);
        plant.gc_top_held = top_c4;
        plant.gc_btm_held = btm_c3;
        plant.gc_accum_min = 0.0;
        plant.m[NUM_STAGES - 1] = DRUM_HOLDUP_NOM;
        plant.pin_drum_level = false;
        plant.noise_scale = noise_scale;

        plant
    }

    /// Relative volatility alpha(P): higher at lower pressure (floating pressure physics).
    #[inline]
    pub fn relative_volatility(pressure_barg: f64) -> f64 {
        let p_abs = (pressure_barg + 1.013).max(2.0);
        let p_nom_abs = NOM_PRESSURE + 1.013;
        ALPHA_NOM * (p_nom_abs / p_abs).powf(ALPHA_PRESSURE_EXP)
    }

    /// Pure propane & n-butane bubble-point temperatures (degC) as a function of column pressure.
    #[inline]
    fn bubble_temps_c(pressure_barg: f64) -> (f64, f64) {
        let dp = pressure_barg - NOM_PRESSURE;
        let t_c3 = 44.0 + 2.8 * dp;
        let t_c4 = 99.0 + 3.6 * dp;
        (t_c3, t_c4)
    }

    #[inline]
    fn stage_temp_c(&self, stage: usize) -> f64 {
        let (t_c3, t_c4) = Self::bubble_temps_c(self.pressure_pv);
        let xi = self.x[stage].clamp(0.0, 1.0);
        xi * t_c3 + (1.0 - xi) * t_c4
    }

    /// Instantaneous equilibrium vapor composition y_i from liquid x_i.
    #[inline]
    fn vle_y(x_i: f64, alpha: f64) -> f64 {
        let x = x_i.clamp(0.0, 1.0);
        (alpha * x) / (1.0 + (alpha - 1.0) * x)
    }

    /// Feed thermal quality q_F (1.0 = saturated liquid at NOM_FEED_TEMP; < 1 = partial flash vapor; > 1 = subcooled).
    #[inline]
    pub fn feed_quality(&self) -> f64 {
        (1.0 - CP_OVER_HVAP * (self.feed_temp_pv - NOM_FEED_TEMP)).clamp(0.70, 1.25)
    }

    /// Compute target valve OPs (%) from current flows, feed thermal quality & pressure.
    fn target_valve_ops(&self) -> (f64, f64, f64, f64) {
        let (t_c3, t_c4) = Self::bubble_temps_c(self.pressure_pv);
        let x_d = self.x[NUM_STAGES - 1].clamp(0.0, 1.0);
        // Condenser bubble-point temp is dominated by overhead saturation pressure P
        // (mild 0.15 composition weighting prevents impurity shifts from overpowering vapor duty)
        let t_cond = t_c3 + 0.15 * (1.0 - x_d) * (t_c4 - t_c3);
        let (t_c3_nom, t_c4_nom) = Self::bubble_temps_c(NOM_PRESSURE);
        let t_cond_nom = t_c3_nom + 0.15 * 0.025 * (t_c4_nom - t_c3_nom);

        let dt_nom = (t_cond_nom - T_CW_C).max(5.0);
        let dt_now = (t_cond - T_CW_C).max(4.0);

        let q_f = self.feed_quality();
        let v_rect = (self.boilup_pv + (1.0 - q_f) * self.feed_pv).max(10.0);

        // Condenser pressure valve opens when overhead vapor rate rises OR when pressure drops (smaller dT)
        let pc_op = (52.0 * (v_rect / NOM_BOILUP).powf(1.2) * (dt_nom / dt_now)).clamp(0.0, 100.0);

        // Reboiler steam valve scales mildly super-linearly with boilup duty (equal-percentage trim)
        let v_ratio = (self.boilup_pv / NOM_BOILUP).max(0.0);
        let reboil_op = (55.0 * v_ratio.powf(1.25)).clamp(0.0, 100.0);

        // Reflux flow valve
        let l_ratio = (self.reflux_pv / NOM_REFLUX).max(0.0);
        let reflux_op = (52.0 * l_ratio.powf(1.15)).clamp(0.0, 100.0);

        // Feed flow control valve
        let f_ratio = (self.feed_pv / NOM_FEED).max(0.0);
        let feed_op = (50.0 * f_ratio.powf(1.15)).clamp(0.0, 100.0);

        (pc_op, reboil_op, reflux_op, feed_op)
    }

    /// Compute column differential pressure (kPa) — scales with V^2 / rho_V(P) + liquid load.
    fn column_dp_kpa(&self) -> f64 {
        let p_abs = (self.pressure_pv + 1.013).max(2.0);
        let p_nom_abs = NOM_PRESSURE + 1.013;
        let q_f = self.feed_quality();
        let v_rect = (self.boilup_pv + (1.0 - q_f) * self.feed_pv).max(10.0);
        let v_eff = 0.5 * (self.boilup_pv + v_rect);
        let v_ratio = (v_eff / NOM_BOILUP).max(0.0);
        let l_ratio = (self.reflux_pv / NOM_REFLUX).max(0.0);
        let f_liq_ratio = ((q_f * self.feed_pv) / NOM_FEED).max(0.0);
        let dp_dry = 18.0 * v_ratio * v_ratio * (p_nom_abs / p_abs);
        let dp_liq = 4.5 * l_ratio + 1.5 * f_liq_ratio;
        (dp_dry + dp_liq).max(1.0)
    }

    /// Compute time derivatives `(dx, dm)` at given `(x, m)` state (rates per minute).
    fn derivatives(
        &self,
        x: &[f64; NUM_STAGES],
        m: &[f64; NUM_STAGES],
        l_reflux_tpm: f64,
        v_boilup_tpm: f64,
        d_dist_tpm: f64,
        f_feed_tpm: f64,
        q_f: f64,
        z_f: f64,
        alpha: f64,
    ) -> ([f64; NUM_STAGES], [f64; NUM_STAGES], f64) {
        let mut dx = [0.0; NUM_STAGES];
        let mut dm = [0.0; NUM_STAGES];
        let mut y = [0.0; NUM_STAGES];
        let mut l_out = [0.0; NUM_STAGES];

        for i in 0..NUM_STAGES {
            y[i] = Self::vle_y(x[i], alpha);
        }

        // Vapor rate below feed stage = v_strip; above feed stage = v_rect = v_strip + (1 - q_F)*F
        let v_strip = v_boilup_tpm;
        let v_rect = (v_boilup_tpm + (1.0 - q_f) * f_feed_tpm).max(0.1);

        // Liquid outflow from each tray via linearized Francis weir equation
        for i in 1..(NUM_STAGES - 1) {
            let l_i = self.l_nom[i] + (m[i] - TRAY_HOLDUP_NOM) / TAU_TRAY_HYD_MIN;
            l_out[i] = l_i.max(0.05);
        }

        // Local regulatory bottoms level controller closes sump mass balance
        let b_out = (l_out[1] - v_strip + (m[0] - REBOILER_HOLDUP_NOM) / TAU_BTM_LEVEL_MIN)
            .clamp(0.05, 5.0);
        l_out[0] = b_out;
        l_out[NUM_STAGES - 1] = l_reflux_tpm;

        // Stage 0: Reboiler / Sump
        let dm0 = l_out[1] - v_strip - b_out;
        let dmx0 = l_out[1] * x[1] - v_strip * y[0] - b_out * x[0];
        dm[0] = dm0;
        dx[0] = (dmx0 - x[0] * dm0) / m[0].max(0.5);

        // Stages 1..=29: Trays (feed enters Stage FEED_STAGE with thermal quality q_F)
        for i in 1..(NUM_STAGES - 1) {
            let l_in = if i == NUM_STAGES - 2 {
                l_reflux_tpm
            } else {
                l_out[i + 1]
            };
            let x_in = x[i + 1];
            let v_in = if i <= FEED_STAGE { v_strip } else { v_rect };
            let v_out = if i < FEED_STAGE { v_strip } else { v_rect };
            let f_in = if i == FEED_STAGE { f_feed_tpm } else { 0.0 };
            let fz_in = if i == FEED_STAGE {
                f_feed_tpm * z_f
            } else {
                0.0
            };

            let dmi = l_in + v_in + f_in - l_out[i] - v_out;
            let dmxi = l_in * x_in + v_in * y[i - 1] + fz_in
                - l_out[i] * x[i]
                - v_out * y[i];
            dm[i] = dmi;
            dx[i] = (dmxi - x[i] * dmi) / m[i].max(0.1);
        }

        // Stage 30: Total Condenser / Reflux Drum
        let top = NUM_STAGES - 1;
        let dm_top = if self.pin_drum_level {
            0.0
        } else {
            v_rect - l_reflux_tpm - d_dist_tpm
        };
        // Exact component balance: M_D * dx_D/dt = V_rect * (y_{top-1} - x_D)
        dm[top] = dm_top;
        dx[top] = v_rect * (y[top - 1] - x[top]) / m[top].max(0.5);

        (dx, dm, b_out)
    }

    /// Advance the nonlinear splitter physics by `dt_sec` seconds (convenience wrapper).
    pub fn step_seconds(&mut self, inputs: SplitterInputs, dt_sec: f64) -> SplitterOutputs {
        self.step_minutes(inputs, dt_sec / 60.0)
    }

    /// Advance the nonlinear splitter physics by `dt_min` minutes using RK2 sub-stepping.
    pub fn step_minutes(&mut self, inputs: SplitterInputs, dt_min: f64) -> SplitterOutputs {
        let total_min = dt_min.max(0.0);
        let max_sub = 0.01; // 0.6s max substep for unconditional hydraulic/VLE stability
        let n_sub = ((total_min / max_sub).ceil() as usize).max(1);
        let h = total_min / (n_sub as f64);

        let r_sp = inputs.reflux_sp.clamp(50.0, 220.0);
        let v_sp = inputs.reboil_sp.clamp(90.0, 260.0);
        let p_sp = inputs.pressure_sp.clamp(9.0, 20.0);
        let d_sp = inputs.distillate_sp.clamp(10.0, 100.0);
        let f_sp = inputs.feed_sp.clamp(40.0, 160.0);
        let tf_sp = inputs.feed_temp_pv.clamp(40.0, 100.0);
        let z_f = inputs.feed_comp.clamp(0.20, 0.80);

        let top = NUM_STAGES - 1;
        let mut last_b_tpm = self.btm_pv / 60.0;

        for _ in 0..n_sub {
            // 1. Regulatory slave flow/pressure loops (first-order lag)
            self.reflux_pv += (r_sp - self.reflux_pv) * (h / TAU_REFLUX_MIN).min(1.0);
            self.boilup_pv += (v_sp - self.boilup_pv) * (h / TAU_BOILUP_MIN).min(1.0);
            self.pressure_pv += (p_sp - self.pressure_pv) * (h / TAU_PRESSURE_MIN).min(1.0);
            self.dist_pv += (d_sp - self.dist_pv) * (h / TAU_DISTILLATE_MIN).min(1.0);
            self.feed_pv += (f_sp - self.feed_pv) * (h / TAU_FEED_MIN).min(1.0);
            self.feed_temp_pv += (tf_sp - self.feed_temp_pv) * (h / TAU_FEED_TEMP_MIN).min(1.0);

            // Valve OP actuators
            let (pc_t, reb_t, ref_t, feed_t) = self.target_valve_ops();
            let a_op = (h / TAU_VALVE_OP_MIN).min(1.0);
            self.pc_top_op += (pc_t - self.pc_top_op) * a_op;
            self.fc_reboil_op += (reb_t - self.fc_reboil_op) * a_op;
            self.fc_reflux_op += (ref_t - self.fc_reflux_op) * a_op;
            self.fc_feed_op += (feed_t - self.fc_feed_op) * a_op;

            // 2. Tray-by-tray column ODE via RK2 (midpoint method)
            let l_tpm = self.reflux_pv / 60.0;
            let v_tpm = self.boilup_pv / 60.0;
            let d_tpm = self.dist_pv / 60.0;
            let f_tpm = self.feed_pv / 60.0;
            let q_f = self.feed_quality();
            let alpha = Self::relative_volatility(self.pressure_pv);

            let (dx1, dm1, _) =
                self.derivatives(&self.x, &self.m, l_tpm, v_tpm, d_tpm, f_tpm, q_f, z_f, alpha);

            let mut x_mid = [0.0; NUM_STAGES];
            let mut m_mid = [0.0; NUM_STAGES];
            for i in 0..NUM_STAGES {
                x_mid[i] = (self.x[i] + 0.5 * h * dx1[i]).clamp(0.0, 1.0);
                m_mid[i] = (self.m[i] + 0.5 * h * dm1[i]).max(0.05);
            }

            let (dx2, dm2, b_tpm) =
                self.derivatives(&x_mid, &m_mid, l_tpm, v_tpm, d_tpm, f_tpm, q_f, z_f, alpha);
            last_b_tpm = b_tpm;

            for i in 0..NUM_STAGES {
                self.x[i] = (self.x[i] + h * dx2[i]).clamp(0.0, 1.0);
                self.m[i] = (self.m[i] + h * dm2[i]).max(0.05);
            }

            // Soft physical safety bounds on drum holdup (5%..95%) so open-loop runs never NaN
            let m_drum_min = DRUM_HOLDUP_NOM - 45.0 * DRUM_TONNES_PER_PCT;
            let m_drum_max = DRUM_HOLDUP_NOM + 45.0 * DRUM_TONNES_PER_PCT;
            self.m[top] = self.m[top].clamp(m_drum_min, m_drum_max);
        }

        self.btm_pv = last_b_tpm * 60.0;

        // 3. Advance GC analyzer deadtime ring buffers at 1-minute cadence
        if !self.pin_drum_level && !self.gc_top_buf.is_empty() {
            self.gc_accum_min += total_min;
            while self.gc_accum_min >= 1.0 - 1e-9 {
                self.gc_accum_min = (self.gc_accum_min - 1.0).max(0.0);
                let raw_top_c4 = 100.0 * (1.0 - self.x[top]);
                let raw_btm_c3 = 100.0 * self.x[0];
                if let Some(delayed_top) = self.gc_top_buf.pop_front() {
                    self.gc_top_held = delayed_top;
                }
                self.gc_top_buf.push_back(raw_top_c4);

                if let Some(delayed_btm) = self.gc_btm_buf.pop_front() {
                    self.gc_btm_held = delayed_btm;
                }
                self.gc_btm_buf.push_back(raw_btm_c3);
            }
        }

        self.read_outputs()
    }

    /// Read current outputs with optional realistic industrial measurement noise.
    pub fn read_outputs(&mut self) -> SplitterOutputs {
        let top = NUM_STAGES - 1;
        let raw_li = 50.0 + (self.m[top] - DRUM_HOLDUP_NOM) / DRUM_TONNES_PER_PCT;
        let raw_ti_top = self.stage_temp_c(RECT_TEMP_STAGE);
        let raw_ti_strip = self.stage_temp_c(STRIP_TEMP_STAGE);
        let raw_dp = self.column_dp_kpa();

        let ns = self.noise_scale;
        let mut n = |sigma: f64| -> f64 {
            if ns <= 0.0 {
                0.0
            } else {
                ns * sigma * self.rng.next_normal()
            }
        };

        SplitterOutputs {
            ai_top_c4: (self.gc_top_held + n(0.025)).max(0.0),
            ai_btm_c3: (self.gc_btm_held + n(0.025)).max(0.0),
            ti_top_pv: raw_ti_top + n(0.05),
            ti_strip_pv: raw_ti_strip + n(0.06),
            li_drum_pv: (raw_li + n(0.08)).clamp(0.0, 100.0),
            dp_col_pv: (raw_dp + n(0.08)).max(0.5),
            pc_top_op: (self.pc_top_op + n(0.10)).clamp(0.0, 100.0),
            fc_reboil_op: (self.fc_reboil_op + n(0.10)).clamp(0.0, 100.0),
            fc_reflux_op: (self.fc_reflux_op + n(0.10)).clamp(0.0, 100.0),
            fc_reflux_pv: self.reflux_pv + n(0.12),
            fc_reboil_pv: self.boilup_pv + n(0.15),
            pc_top_pv: self.pressure_pv + n(0.015),
            fc_dist_pv: self.dist_pv + n(0.08),
            fc_feed_pv: self.feed_pv + n(0.15),
            fc_feed_op: (self.fc_feed_op + n(0.10)).clamp(0.0, 100.0),
            ti_feed_pv: self.feed_temp_pv + n(0.08),
            fi_btm_pv: self.btm_pv + n(0.12),
        }
    }

    pub fn drum_level_pct(&self) -> f64 {
        50.0 + (self.m[NUM_STAGES - 1] - DRUM_HOLDUP_NOM) / DRUM_TONNES_PER_PCT
    }

    /// Generate an authentic multi-day nonlinear step-test CSV ready for direct import into `model_studio`.
    ///
    /// Two-phase industrial step-test design (default 120 hours @ 15 s cadence = 28,800 rows):
    /// - **Phase A (Hours 0–36)**: Clean one-at-a-time (OAT) step blocks on every MV & DV (6h each)
    ///   so engineers can visually inspect gain signs, GC deadtime, and TTSS on the Datasets plot.
    /// - **Phase B (Hours 36–120)**: Asynchronous multi-variable PRBS/multi-level steps across all
    ///   6 inputs with coprime random hold times for low pairwise collinearity (`|r| < 0.25`).
    /// - **Asynchronous drum-level babysitting**: `FC_DIST_SP` uses delayed discrete operator steps
    ///   triggered by `LI_DRUM_PV` bounds (`38% / 62%`) instead of algebraic tracking of `V - L`,
    ///   eliminating artificial collinearity with `FC_REBOIL_SP` and `FC_REFLUX_SP`.
    pub fn generate_steptest_csv(
        hours: usize,
        sample_sec: usize,
        out_path: &Path,
    ) -> Result<usize> {
        let dt_sec = sample_sec.clamp(5, 300);
        let dt_min = (dt_sec as f64) / 60.0;
        let total_samples = (hours.max(6) * 3600) / dt_sec;

        let mut plant = SplitterPlant::new(1.0, 2026_05_01);
        let mut sched_rng = Rng64::new(2026_06_15);
        let mut dist_rng = Rng64::new(9876_5432);

        let mut inputs = SplitterInputs::default();
        let mut out = String::with_capacity(total_samples * 135);
        out.push_str(
            "Timestamp,FC_REFLUX_SP,FC_REBOIL_SP,PC_TOP_SP,FC_DIST_SP,FC_FEED_SP,TI_FEED_PV,\
             AI_TOP_C4,AI_BTM_C3,TI_TOP_PV,TI_STRIP_PV,LI_DRUM_PV,DP_COL_PV,\
             PC_TOP_OP,FC_REBOIL_OP,FC_REFLUX_OP\n",
        );

        let mut reflux_delta = 0.0_f64;
        let mut reboil_delta = 0.0_f64;
        let mut press_delta = 0.0_f64;
        let mut feed_delta = 0.0_f64;
        let mut feed_temp_delta = 0.0_f64;
        let mut dist_sp = NOM_DISTILLATE;

        // Next asynchronous step timestamps (in minutes) for Phase B (starts at t = 36h = 2160 min)
        let phase_b_start_min = (hours.min(36) * 60) as f64;
        let mut next_reflux_min = phase_b_start_min + 20.0;
        let mut next_reboil_min = phase_b_start_min + 65.0;
        let mut next_press_min = phase_b_start_min + 110.0;
        let mut next_feed_min = phase_b_start_min + 150.0;
        let mut next_temp_min = phase_b_start_min + 85.0;
        let mut next_dist_free_min = phase_b_start_min + 40.0;
        let mut last_dist_move_min = -100.0_f64;

        let reflux_levels = [-2.5, -1.5, 0.0, 1.5, 2.5];
        let reboil_levels = [-2.5, -1.5, 0.0, 1.5, 2.5];
        let press_levels = [-1.4, -0.8, 0.0, 0.8, 1.3];
        let feed_levels = [-6.0, -3.5, 0.0, 3.5, 6.0];
        let temp_levels = [-4.0, -2.0, 0.0, 2.0, 4.0];

        let pick_diff = |rng: &mut Rng64, choices: &[f64], cur: f64| -> f64 {
            let mut val = cur;
            for _ in 0..8 {
                let idx = (rng.next_u64() as usize) % choices.len();
                if (choices[idx] - cur).abs() > 0.25 {
                    val = choices[idx];
                    break;
                }
            }
            val
        };

        let mut z_f = NOM_FEED_COMP;
        let mut prev_li = 50.0_f64;

        for step_idx in 0..total_samples {
            let t_sec = step_idx * dt_sec;
            let t_min = (t_sec as f64) / 60.0;
            let li_now = plant.drum_level_pct();
            let dli_per_min = if step_idx > 0 {
                (li_now - prev_li) / dt_min
            } else {
                0.0
            };
            prev_li = li_now;

            if t_min < phase_b_start_min {
                // --- PHASE A: Clean One-at-a-Time (OAT) 6-hour step blocks (0..36h) ---
                let block = (t_min / 360.0).floor() as usize; // 0..5
                let in_block_min = t_min - (block as f64) * 360.0;
                reflux_delta = 0.0;
                reboil_delta = 0.0;
                press_delta = 0.0;
                feed_delta = 0.0;
                feed_temp_delta = 0.0;

                let oat_level = |pos: f64, neg: f64| -> f64 {
                    if in_block_min < 45.0 {
                        0.0
                    } else if in_block_min < 165.0 {
                        pos
                    } else if in_block_min < 285.0 {
                        neg
                    } else {
                        0.0
                    }
                };

                match block {
                    0 => reflux_delta = oat_level(2.5, -2.5),
                    1 => reboil_delta = oat_level(2.5, -2.5),
                    2 => press_delta = oat_level(-1.2, 1.2),
                    3 => {
                        // Standalone integrating drum-level steps on FC_DIST_SP
                        dist_sp = if in_block_min < 30.0 {
                            NOM_DISTILLATE
                        } else if in_block_min < 70.0 {
                            NOM_DISTILLATE + 4.0
                        } else if in_block_min < 130.0 {
                            NOM_DISTILLATE - 4.5
                        } else if in_block_min < 190.0 {
                            NOM_DISTILLATE + 4.5
                        } else if in_block_min < 245.0 {
                            NOM_DISTILLATE - 4.0
                        } else if in_block_min < 300.0 {
                            NOM_DISTILLATE + 3.0
                        } else {
                            NOM_DISTILLATE
                        };
                    }
                    4 => feed_delta = oat_level(6.0, -5.0),
                    _ => feed_temp_delta = oat_level(4.0, -4.0),
                }

                // Asynchronous discrete operator drum babysitting during non-distillate OAT blocks
                if block != 3 && (t_min - last_dist_move_min) >= 8.0 {
                    if li_now > 62.0 && dli_per_min > -0.05 {
                        dist_sp = (dist_sp + 4.5).clamp(30.0, 70.0);
                        last_dist_move_min = t_min;
                    } else if li_now < 38.0 && dli_per_min < 0.05 {
                        dist_sp = (dist_sp - 4.5).clamp(30.0, 70.0);
                        last_dist_move_min = t_min;
                    } else if (li_now - 50.0).abs() < 4.0 && (dist_sp - NOM_DISTILLATE).abs() > 2.5 {
                        let nudge = (NOM_DISTILLATE - dist_sp).clamp(-2.5, 2.5);
                        dist_sp = (dist_sp + nudge).clamp(30.0, 70.0);
                        last_dist_move_min = t_min;
                    }
                }
            } else {
                // --- PHASE B: Asynchronous Multi-Variable Steps (36..120h) ---
                // Purely independent levels -> zero artificial MV-to-MV collinearity!
                if t_min >= next_reflux_min {
                    reflux_delta = pick_diff(&mut sched_rng, &reflux_levels, reflux_delta);
                    let hold = 90.0 + ((sched_rng.next_u64() % 90) as f64);
                    next_reflux_min = t_min + hold;
                }
                if t_min >= next_reboil_min {
                    reboil_delta = pick_diff(&mut sched_rng, &reboil_levels, reboil_delta);
                    let hold = 95.0 + ((sched_rng.next_u64() % 95) as f64);
                    next_reboil_min = t_min + hold;
                }
                if t_min >= next_press_min {
                    press_delta = pick_diff(&mut sched_rng, &press_levels, press_delta);
                    let hold = 100.0 + ((sched_rng.next_u64() % 100) as f64);
                    next_press_min = t_min + hold;
                }
                if t_min >= next_feed_min {
                    feed_delta = pick_diff(&mut sched_rng, &feed_levels, feed_delta);
                    let hold = 110.0 + ((sched_rng.next_u64() % 105) as f64);
                    next_feed_min = t_min + hold;
                }
                if t_min >= next_temp_min {
                    feed_temp_delta = pick_diff(&mut sched_rng, &temp_levels, feed_temp_delta);
                    let hold = 105.0 + ((sched_rng.next_u64() % 95) as f64);
                    next_temp_min = t_min + hold;
                }

                // Asynchronous discrete operator steps on FC_DIST_SP (keeps LI_DRUM_PV cleanly inside 25..75%)
                if (t_min - last_dist_move_min) >= 6.0 && li_now > 63.0 && dli_per_min > -0.05 {
                    dist_sp = (dist_sp + 5.5).clamp(26.0, 74.0);
                    last_dist_move_min = t_min;
                    next_dist_free_min = t_min + 28.0;
                } else if (t_min - last_dist_move_min) >= 6.0 && li_now < 37.0 && dli_per_min < 0.05 {
                    dist_sp = (dist_sp - 5.5).clamp(26.0, 74.0);
                    last_dist_move_min = t_min;
                    next_dist_free_min = t_min + 28.0;
                } else if t_min >= next_dist_free_min {
                    let bias = ((li_now - 50.0) * 0.25).clamp(-4.5, 4.5);
                    let rand_step = if (sched_rng.next_u64() & 1) == 0 { 3.5 } else { -3.5 };
                    dist_sp = (NOM_DISTILLATE + bias + rand_step).clamp(26.0, 74.0);
                    last_dist_move_min = t_min;
                    let hold = 35.0 + ((sched_rng.next_u64() % 35) as f64);
                    next_dist_free_min = t_min + hold;
                }
            }

            // Realistic slow unmeasured feed composition wander (OU process scaled by sqrt(dt_min))
            z_f += -0.003 * dt_min * (z_f - NOM_FEED_COMP)
                + 0.00040 * dt_min.sqrt() * dist_rng.next_normal();
            z_f = z_f.clamp(0.485, 0.515);

            inputs.reflux_sp = NOM_REFLUX + reflux_delta;
            inputs.reboil_sp = NOM_BOILUP + reboil_delta;
            inputs.pressure_sp = NOM_PRESSURE + press_delta;
            inputs.distillate_sp = dist_sp;
            inputs.feed_sp = NOM_FEED + feed_delta;
            inputs.feed_temp_pv = NOM_FEED_TEMP + feed_temp_delta;
            inputs.feed_comp = z_f;

            let y = plant.step_minutes(inputs, dt_min);
            let day = 1 + (t_sec / 86400);
            let hour = (t_sec % 86400) / 3600;
            let minute = (t_sec % 3600) / 60;
            let second = t_sec % 60;

            out.push_str(&format!(
                "2026-06-{:02} {:02}:{:02}:{:02},{:.3},{:.3},{:.3},{:.3},{:.3},{:.3},{:.4},{:.4},{:.3},{:.3},{:.3},{:.3},{:.3},{:.3},{:.3}\n",
                day,
                hour,
                minute,
                second,
                inputs.reflux_sp,
                inputs.reboil_sp,
                inputs.pressure_sp,
                inputs.distillate_sp,
                inputs.feed_sp,
                y.ti_feed_pv,
                y.ai_top_c4,
                y.ai_btm_c3,
                y.ti_top_pv,
                y.ti_strip_pv,
                y.li_drum_pv,
                y.dp_col_pv,
                y.pc_top_op,
                y.fc_reboil_op,
                y.fc_reflux_op,
            ));
        }

        if let Some(parent) = out_path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).with_context(|| {
                    format!("Failed to create directory {}", parent.display())
                })?;
            }
        }
        fs::write(out_path, out)
            .with_context(|| format!("Failed to write step-test CSV to {}", out_path.display()))?;
        Ok(total_samples)
    }

    /// Perform clean noise-free step tests around the nominal steady state (P = 120 min, Ts = 60s)
    /// and return `(step_coefficients[9][5][horizon], dv_coefficients[9][1][horizon], nominal_outputs)`.
    ///
    /// Inputs order:
    /// - MVs (5): `[FC_REFLUX_SP, FC_REBOIL_SP, PC_TOP_SP, FC_DIST_SP, FC_FEED_SP]`
    /// - DVs (1): `[TI_FEED_PV]`
    pub fn extract_step_coefficients(
        horizon: usize,
        sample_time_sec: f64,
    ) -> (Vec<Vec<Vec<f64>>>, Vec<Vec<Vec<f64>>>, SplitterOutputs) {
        let dt_min = sample_time_sec / 60.0;
        let mut base = SplitterPlant::new(0.0, 1);
        let y0 = base.read_outputs();

        // Small centered finite-difference steps so linear gains are exact at nominal operating point
        let mv_deltas: [(usize, f64); 5] = [
            (0, 1.0), // FC_REFLUX_SP ±1.0 t/h
            (1, 1.0), // FC_REBOIL_SP ±1.0 t/h
            (2, 0.5), // PC_TOP_SP ±0.5 barg
            (3, 1.0), // FC_DIST_SP ±1.0 t/h
            (4, 2.0), // FC_FEED_SP ±2.0 t/h
        ];

        let n_cv = 9;
        let n_mv = 5;
        let mut step_coeffs = vec![vec![vec![0.0; horizon]; n_mv]; n_cv];

        for &(mv_idx, delta) in &mv_deltas {
            let mut p_plus = base.clone();
            let mut p_minus = base.clone();

            let mut u_plus = SplitterInputs::default();
            let mut u_minus = SplitterInputs::default();
            match mv_idx {
                0 => {
                    u_plus.reflux_sp += delta;
                    u_minus.reflux_sp -= delta;
                }
                1 => {
                    u_plus.reboil_sp += delta;
                    u_minus.reboil_sp -= delta;
                }
                2 => {
                    u_plus.pressure_sp += delta;
                    u_minus.pressure_sp -= delta;
                }
                3 => {
                    u_plus.distillate_sp += delta;
                    u_minus.distillate_sp -= delta;
                }
                4 => {
                    u_plus.feed_sp += delta;
                    u_minus.feed_sp -= delta;
                }
                _ => unreachable!(),
            }

            for k in 0..horizon {
                let yp = p_plus.step_minutes(u_plus, dt_min).cv_array();
                let ym = p_minus.step_minutes(u_minus, dt_min).cv_array();
                for cv_idx in 0..n_cv {
                    let s = (yp[cv_idx] - ym[cv_idx]) / (2.0 * delta);
                    step_coeffs[cv_idx][mv_idx][k] = if s.abs() < 1e-6 { 0.0 } else { s };
                }
            }
        }

        // DV step test: TI_FEED_PV ±3.0 degC (changes feed thermal quality q_F)
        let dv_delta = 3.0;
        let mut dv_coeffs = vec![vec![vec![0.0; horizon]; 1]; n_cv];
        let mut p_plus = base.clone();
        let mut p_minus = base.clone();
        let mut u_plus = SplitterInputs::default();
        let mut u_minus = SplitterInputs::default();
        u_plus.feed_temp_pv += dv_delta;
        u_minus.feed_temp_pv -= dv_delta;

        for k in 0..horizon {
            let yp = p_plus.step_minutes(u_plus, dt_min).cv_array();
            let ym = p_minus.step_minutes(u_minus, dt_min).cv_array();
            for cv_idx in 0..n_cv {
                let s = (yp[cv_idx] - ym[cv_idx]) / (2.0 * dv_delta);
                dv_coeffs[cv_idx][0][k] = if s.abs() < 1e-6 { 0.0 } else { s };
            }
        }

        (step_coeffs, dv_coeffs, y0)
    }

    /// Build a complete, ready-to-run AuTHRity `step_response` UnifiedModel JSON for `VP_Splitter`.
    ///
    /// - `feed_as_mv = true` *(default)*: 5 MVs (including `FC_FEED_SP` with negative LP cost to maximize
    ///   throughput against flooding/valve/quality limits) + 1 DV (`TI_FEED_PV`).
    /// - `feed_as_mv = false`: 4 MVs + 2 DVs (`FC_FEED_SP` as feedforward-only DV + `TI_FEED_PV`).
    pub fn build_unified_model_json(feed_as_mv: bool) -> Value {
        let sample_time_sec = 20.0; // True 1:1 real-time 20-second DMC execution
        let horizon = 360; // 360 scans @ Ts = 20s = 120 minutes (2h TTSS)
        let control_horizon = 20;
        let (all_mv_coeffs, ti_dv_coeffs, _y0) =
            Self::extract_step_coefficients(horizon, sample_time_sec);

        let (step_coeffs, dv_coeffs) = if feed_as_mv {
            (all_mv_coeffs, ti_dv_coeffs)
        } else {
            // Move column 4 (FC_FEED_SP) from MVs into DVs alongside TI_FEED_PV
            let n_cv = all_mv_coeffs.len();
            let mut mv4 = Vec::with_capacity(n_cv);
            let mut dv2 = Vec::with_capacity(n_cv);
            for c in 0..n_cv {
                mv4.push(all_mv_coeffs[c][0..4].to_vec());
                dv2.push(vec![all_mv_coeffs[c][4].clone(), ti_dv_coeffs[c][0].clone()]);
            }
            (mv4, dv2)
        };

        let mk_cv = |name: &str,
                     desc: &str,
                     units: &str,
                     rank_hi: u32,
                     rank_lo: u32,
                     ece_hi: f64,
                     ece_lo: f64,
                     dyn_hi: f64,
                     dyn_lo: f64,
                     ll: f64,
                     low: f64,
                     high: f64,
                     hh: f64,
                     is_integrating: bool,
                     deadtime_min: f64,
                     bias_filter: f64| {
            json!({
                "name": name,
                "description": desc,
                "units": units,
                "ece_high": ece_hi,
                "ece_low": ece_lo,
                "dyn_ece_high": dyn_hi,
                "dyn_ece_low": dyn_lo,
                "rank": rank_hi,
                "rank_low": rank_lo,
                "bias_filter": bias_filter,
                "disturbance_model": "OutputStep",
                "analyzer_delay_min": deadtime_min,
                "is_integrating": is_integrating,
                "limits": {
                    "low_low": ll,
                    "low": low,
                    "high": high,
                    "high_high": hh
                },
                "node_ids": {
                    "pv": format!("{}:PV", name),
                    "prediction": format!("{}:Prediction", name),
                    "limits": {
                        "high": format!("{}:HighLimit", name),
                        "low": format!("{}:LowLimit", name),
                        "hh": format!("{}:HighHighLimit", name),
                        "ll": format!("{}:LowLowLimit", name)
                    },
                    "steady_state": format!("{}:SteadyState", name),
                    "bias": format!("{}:Bias", name),
                    "status": format!("{}:Status", name)
                }
            })
        };

        let mk_mv = |name: &str,
                     desc: &str,
                     units: &str,
                     weight_r: f64,
                     max_move: f64,
                     max_ss_move: f64,
                     lp_cost: f64,
                     ll: f64,
                     low: f64,
                     high: f64,
                     hh: f64| {
            json!({
                "name": name,
                "description": desc,
                "units": units,
                "weight_r": weight_r,
                "max_move": max_move,
                "max_move_down": max_move,
                "max_ss_move": max_ss_move,
                "lp_cost": lp_cost,
                "optimization_mode": { "type": "MinCost" },
                "limits": {
                    "low_low": ll,
                    "low": low,
                    "high": high,
                    "high_high": hh
                },
                "node_ids": {
                    "pv": format!("{}:PV", name),
                    "sp": format!("{}:SP", name),
                    "sp_target": format!("{}:SP_Target", name),
                    "op": format!("{}:OP", name),
                    "mode": format!("{}:Mode", name),
                    "why_off": format!("{}:WhyOff", name),
                    "future_plan": format!("{}:FuturePlan", name),
                    "limits": {
                        "high": format!("{}:HighLimit", name),
                        "low": format!("{}:LowLimit", name),
                        "hh": format!("{}:HighHighLimit", name),
                        "ll": format!("{}:LowLowLimit", name)
                    },
                    "weight": format!("{}:Weight", name),
                    "max_up": format!("{}:MaxUp", name),
                    "max_dn": format!("{}:MaxDn", name),
                    "steady_state": format!("{}:SteadyState", name),
                    "last_move": format!("{}:LastMove", name),
                    "target": format!("{}:Target", name)
                }
            })
        };

        // Note: GC deadtime (8 min) is ALREADY baked into `step_coefficients`, so `analyzer_delay_min` MUST be 0.0!
        // (`analyzer_delay_min` is only for unshifted/undelayed models where PV arrives D minutes behind S[k].)
        // Bias filters Kf are scaled for Ts = 20s (3 scans/min) so per-minute observer bandwidth stays smooth (~0.5/min).
        let cvs = vec![
            mk_cv("AI_TOP_C4", "Overhead C4 Impurity (GC)", "mol%", 30, 9999, 0.25, 1e6, 0.20, 1e6, 0.0, 0.0, 3.2, 5.0, false, 0.0, 0.20),
            mk_cv("AI_BTM_C3", "Bottoms C3 Impurity (GC)", "mol%", 30, 9999, 0.25, 1e6, 0.20, 1e6, 0.0, 0.0, 3.2, 5.0, false, 0.0, 0.20),
            mk_cv("TI_TOP_PV", "Rectifying Sensitive Tray Temp", "degC", 50, 50, 2.0, 2.0, 3.0, 3.0, 30.0, 35.0, 62.0, 70.0, false, 0.0, 0.35),
            mk_cv("TI_STRIP_PV", "Stripping Sensitive Tray Temp", "degC", 50, 50, 2.0, 2.0, 3.0, 3.0, 70.0, 75.0, 108.0, 115.0, false, 0.0, 0.35),
            mk_cv("LI_DRUM_PV", "Reflux Drum Level (Integrating)", "%", 5, 5, 2.0, 2.0, 3.0, 3.0, 15.0, 30.0, 70.0, 85.0, true, 0.0, 0.40),
            mk_cv("DP_COL_PV", "Column Differential Pressure (Flooding)", "kPa", 15, 9999, 1.0, 1e6, 1.5, 1e6, 2.0, 5.0, 32.0, 36.0, false, 0.0, 0.35),
            mk_cv("PC_TOP_OP", "Condenser Pressure Valve OP", "%", 10, 10, 5.0, 5.0, 8.0, 8.0, 5.0, 15.0, 85.0, 95.0, false, 0.0, 0.45),
            mk_cv("FC_REBOIL_OP", "Reboiler Steam Valve OP", "%", 10, 10, 5.0, 5.0, 8.0, 8.0, 5.0, 15.0, 90.0, 95.0, false, 0.0, 0.45),
            mk_cv("FC_REFLUX_OP", "Reflux Flow Valve OP", "%", 10, 10, 5.0, 5.0, 8.0, 8.0, 5.0, 15.0, 90.0, 95.0, false, 0.0, 0.45),
        ];

        // Move suppression R scaled for P = 360 (Ts = 20s) and smooth per-20s-scan rate limits
        let mut mvs = vec![
            mk_mv("FC_REFLUX_SP", "Column Reflux Flow SP", "t/h", 5.0, 0.80, 35.0, 0.0, 70.0, 80.0, 175.0, 190.0),
            mk_mv("FC_REBOIL_SP", "Reboiler Boilup Duty SP", "t/h", 6.0, 0.80, 40.0, 10.0, 110.0, 125.0, 225.0, 240.0),
            mk_mv("PC_TOP_SP", "Column Overhead Pressure SP", "barg", 7.0, 0.08, 4.0, 0.0, 9.5, 10.5, 17.5, 19.0),
            mk_mv("FC_DIST_SP", "Overhead Distillate Draw SP", "t/h", 3.0, 0.70, 30.0, -2.0, 15.0, 25.0, 80.0, 90.0),
        ];

        let mut dvs = Vec::new();
        if feed_as_mv {
            mvs.push(mk_mv(
                "FC_FEED_SP",
                "Splitter Hydrocarbon Feed Flow SP (MV/DV-switchable)",
                "t/h",
                6.0,
                0.45,
                35.0,
                -25.0,
                55.0,
                65.0,
                135.0,
                145.0,
            ));
        } else {
            dvs.push(json!({
                "name": "FC_FEED_SP",
                "description": "Splitter Hydrocarbon Feed Rate (Feedforward DV)",
                "units": "t/h",
                "limits": { "low": 55.0, "high": 145.0 },
                "node_ids": {
                    "pv": "FC_FEED_SP:PV",
                    "limits": {
                        "high": "FC_FEED_SP:HighLimit",
                        "low": "FC_FEED_SP:LowLimit"
                    }
                }
            }));
        }

        dvs.push(json!({
            "name": "TI_FEED_PV",
            "description": "Splitter Feed Preheat Temperature (Thermal Quality DV)",
            "units": "degC",
            "limits": { "low": 45.0, "high": 95.0 },
            "node_ids": {
                "pv": "TI_FEED_PV:PV",
                "limits": {
                    "high": "TI_FEED_PV:HighLimit",
                    "low": "TI_FEED_PV:LowLimit"
                }
            }
        }));

        json!({
            "metadata": {
                "name": "VP_Splitter",
                "description": "Nonlinear 31-Stage C3/C4 Splitter (Feed Maximization, Floating Pressure, Flooding DP, Integrating Drum Level & GC Analyzers)",
                "version": "2.0.0",
                "model_type": "step_response"
            },
            "tuning": {
                "prediction_horizon": horizon,
                "control_horizon": control_horizon,
                "sample_time": sample_time_sec,
                "solver_tolerance": 1e-6,
                "max_iterations": 200,
                "move_blocking": true,
                "robustness": 0.0,
                "watchdog": {
                    "heartbeat_sec": 5.0,
                    "max_missed_cycles": 3,
                    "max_solver_failures": 3,
                    "min_good_cvs": 1,
                    "min_good_mvs": 1
                }
            },
            "variables": {
                "cvs": cvs,
                "mvs": mvs,
                "dvs": dvs
            },
            "system_nodes": {
                "operating_mode": "VP_Splitter:OperatingMode",
                "heartbeat": "VP_Splitter:Heartbeat",
                "solver_status": "VP_Splitter:SolverStatus",
                "execution_time_ms": "VP_Splitter:ExecutionTimeMs",
                "next_run": "VP_Splitter:NextRun",
                "control_horizon": "VP_Splitter:ControlHorizon",
                "prediction_horizon": "VP_Splitter:PredictionHorizon",
                "sample_time": "VP_Splitter:SampleTime",
                "objective_function": "VP_Splitter:ObjectiveFunction",
                "save_configuration": "VP_Splitter:SaveConfiguration",
                "configuration_status": "VP_Splitter:ConfigurationStatus",
                "robustness": "VP_Splitter:Robustness",
                "controller_status": "VP_Splitter:ControllerStatus",
                "why_off": "VP_Splitter:WhyOff",
                "last_run_time": "VP_Splitter:LastRunTime",
                "feasible": "VP_Splitter:Feasible",
                "active_constraints": "VP_Splitter:ActiveConstraints"
            },
            "physics": {
                "step_coefficients": step_coeffs,
                "dv_coefficients": dv_coeffs
            }
        })
    }

    /// Generate the matching pure-RCAS OPC UA YAML for `VP_Splitter` (including virtual_plant
    /// disturbance control tags `VP_Splitter:FeedComp` and `VP_Splitter:DisturbanceEnable`).
    pub fn build_opcua_yaml() -> String {
        let mut plant = SplitterPlant::new(0.0, 1);
        let y0 = plant.read_outputs();
        let horizon = 360usize;
        let control_horizon = 20usize;

        let mut lines: Vec<String> = Vec::new();
        lines.push("# Auto-generated AuTHRity Pure-RCAS OPC UA Node Map for VP_Splitter".to_string());
        lines.push("nodes:".to_string());

        let push_obj = |out: &mut Vec<String>, id: &str, name: &str, desc: &str| {
            out.push(format!("  - nodeId: \"{}\"", id));
            out.push("    nodeClass: Object".to_string());
            out.push(format!("    browseName: \"{}\"", name));
            out.push(format!("    displayName: \"{}\"", name));
            out.push(format!("    description: \"{}\"", desc));
            out.push(String::new());
        };
        let push_var = |out: &mut Vec<String>,
                        id: &str,
                        _parent: &str,
                        name: &str,
                        dtype: &str,
                        val: &str| {
            out.push(format!("  - nodeId: \"{}\"", id));
            out.push("    nodeClass: Variable".to_string());
            out.push(format!("    browseName: \"{}\"", name));
            out.push(format!("    displayName: \"{}\"", name));
            out.push(format!("    dataType: {}", dtype));
            out.push(format!("    initialValue: {}", val));
            out.push(String::new());
        };

        // Controller System Object
        let sys_obj = "VP_Splitter:ControlNodes";
        push_obj(&mut lines, sys_obj, "VP_Splitter System", "VP_Splitter Controller System & Diagnostics");
        push_var(&mut lines, "VP_Splitter:OperatingMode", sys_obj, "OperatingMode", "Int32", "0");
        push_var(&mut lines, "VP_Splitter:Heartbeat", sys_obj, "Heartbeat", "Int32", "0");
        push_var(&mut lines, "VP_Splitter:SolverStatus", sys_obj, "SolverStatus", "Int32", "0");
        push_var(&mut lines, "VP_Splitter:ExecutionTimeMs", sys_obj, "ExecutionTimeMs", "Double", "0.0");
        push_var(&mut lines, "VP_Splitter:NextRun", sys_obj, "NextRun", "Double", "20.0");
        push_var(&mut lines, "VP_Splitter:PredictionHorizon", sys_obj, "PredictionHorizon", "Int32", &horizon.to_string());
        push_var(&mut lines, "VP_Splitter:ControlHorizon", sys_obj, "ControlHorizon", "Int32", &control_horizon.to_string());
        push_var(&mut lines, "VP_Splitter:SampleTime", sys_obj, "SampleTime", "Double", "20.0");
        push_var(&mut lines, "VP_Splitter:ObjectiveFunction", sys_obj, "ObjectiveFunction", "Double", "0.0");
        push_var(&mut lines, "VP_Splitter:SaveConfiguration", sys_obj, "SaveConfiguration", "Boolean", "false");
        push_var(&mut lines, "VP_Splitter:ConfigurationStatus", sys_obj, "ConfigurationStatus", "String", "\"Ready\"");
        push_var(&mut lines, "VP_Splitter:Robustness", sys_obj, "Robustness", "Double", "0.0");
        push_var(&mut lines, "VP_Splitter:ControllerStatus", sys_obj, "ControllerStatus", "String", "\"Off\"");
        push_var(&mut lines, "VP_Splitter:WhyOff", sys_obj, "WhyOff", "String", "\"OK\"");
        push_var(&mut lines, "VP_Splitter:LastRunTime", sys_obj, "LastRunTime", "String", "\"\"");
        push_var(&mut lines, "VP_Splitter:Feasible", sys_obj, "Feasible", "Boolean", "true");
        push_var(&mut lines, "VP_Splitter:ActiveConstraints", sys_obj, "ActiveConstraints", "Int32", "0");
        push_var(&mut lines, "VP_Splitter:ActiveInterlocks", sys_obj, "ActiveInterlocks", "Int32", "0");
        push_var(&mut lines, "VP_Splitter:InterlockStatus", sys_obj, "InterlockStatus", "String", "\"[]\"");
        push_var(&mut lines, "VP_Splitter:ResetInterlocks", sys_obj, "ResetInterlocks", "Boolean", "false");
        push_var(&mut lines, "VP_Splitter:IdentifyStatus", sys_obj, "IdentifyStatus", "String", "\"{\\\"active\\\":false}\"");
        push_var(&mut lines, "VP_Splitter:IdentifyConfig", sys_obj, "IdentifyConfig", "String", "\"{}\"");
        push_var(&mut lines, "VP_Splitter:CalcStatus", sys_obj, "CalcStatus", "String", "\"[]\"");
        push_var(&mut lines, "VP_Splitter:CalcConfig", sys_obj, "CalcConfig", "String", "\"[]\"");
        // Virtual plant disturbance controls
        push_var(&mut lines, "VP_Splitter:FeedComp", sys_obj, "FeedComp", "Double", &format!("{:.4}", NOM_FEED_COMP));
        push_var(&mut lines, "VP_Splitter:DisturbanceEnable", sys_obj, "DisturbanceEnable", "Boolean", "false");

        // CVs
        let zero_p = format!("[{}]", vec!["0.0"; horizon].join(", "));
        // (tag, desc, pv, ll, low, high, hh, rk_hi, rk_lo, ss_hi, ss_lo, dyn_hi, dyn_lo, kf)
        let cv_specs: [(&str, &str, f64, f64, f64, f64, f64, i32, i32, f64, f64, f64, f64, f64); 9] = [
            ("AI_TOP_C4", "Overhead C4 Impurity (mol%)", y0.ai_top_c4, 0.0, 0.0, 3.2, 5.0, 30, 9999, 0.25, 1e6, 0.20, 1e6, 0.20),
            ("AI_BTM_C3", "Bottoms C3 Impurity (mol%)", y0.ai_btm_c3, 0.0, 0.0, 3.2, 5.0, 30, 9999, 0.25, 1e6, 0.20, 1e6, 0.20),
            ("TI_TOP_PV", "Rectifying Sensitive Tray Temp (degC)", y0.ti_top_pv, 30.0, 35.0, 62.0, 70.0, 50, 50, 2.0, 2.0, 3.0, 3.0, 0.35),
            ("TI_STRIP_PV", "Stripping Sensitive Tray Temp (degC)", y0.ti_strip_pv, 70.0, 75.0, 108.0, 115.0, 50, 50, 2.0, 2.0, 3.0, 3.0, 0.35),
            ("LI_DRUM_PV", "Reflux Drum Level (%)", y0.li_drum_pv, 15.0, 30.0, 70.0, 85.0, 5, 5, 2.0, 2.0, 3.0, 3.0, 0.40),
            ("DP_COL_PV", "Column Differential Pressure (kPa)", y0.dp_col_pv, 2.0, 5.0, 32.0, 36.0, 15, 9999, 1.0, 1e6, 1.5, 1e6, 0.35),
            ("PC_TOP_OP", "Condenser Pressure Valve OP (%)", y0.pc_top_op, 5.0, 15.0, 85.0, 95.0, 10, 10, 5.0, 5.0, 8.0, 8.0, 0.45),
            ("FC_REBOIL_OP", "Reboiler Steam Valve OP (%)", y0.fc_reboil_op, 5.0, 15.0, 90.0, 95.0, 10, 10, 5.0, 5.0, 8.0, 8.0, 0.45),
            ("FC_REFLUX_OP", "Reflux Flow Valve OP (%)", y0.fc_reflux_op, 5.0, 15.0, 90.0, 95.0, 10, 10, 5.0, 5.0, 8.0, 8.0, 0.45),
        ];

        for (tag, desc, pv, ll, low, high, hh, rk_hi, rk_lo, ss_hi, ss_lo, dyn_hi, dyn_lo, kf) in cv_specs {
            push_obj(&mut lines, tag, tag, desc);
            push_var(&mut lines, &format!("{}:PV", tag), tag, "PV", "Double", &format!("{:.3}", pv));
            push_var(&mut lines, &format!("{}:Prediction", tag), tag, "Prediction", "DoubleArray", &zero_p);
            push_var(&mut lines, &format!("{}:SteadyState", tag), tag, "SteadyState", "Double", &format!("{:.3}", pv));
            push_var(&mut lines, &format!("{}:Bias", tag), tag, "Bias", "Double", "0.0");
            push_var(&mut lines, &format!("{}:Status", tag), tag, "Status", "String", "\"Normal\"");
            push_var(&mut lines, &format!("{}:LowLowLimit", tag), tag, "LowLowLimit", "Double", &format!("{:.2}", ll));
            push_var(&mut lines, &format!("{}:LowLimit", tag), tag, "LowLimit", "Double", &format!("{:.2}", low));
            push_var(&mut lines, &format!("{}:HighLimit", tag), tag, "HighLimit", "Double", &format!("{:.2}", high));
            push_var(&mut lines, &format!("{}:HighHighLimit", tag), tag, "HighHighLimit", "Double", &format!("{:.2}", hh));
            push_var(&mut lines, &format!("{}:RankHigh", tag), tag, "RankHigh", "Int32", &rk_hi.to_string());
            push_var(&mut lines, &format!("{}:RankLow", tag), tag, "RankLow", "Int32", &rk_lo.to_string());
            push_var(&mut lines, &format!("{}:EceHigh", tag), tag, "EceHigh", "Double", &format!("{:.3}", ss_hi));
            push_var(&mut lines, &format!("{}:EceLow", tag), tag, "EceLow", "Double", &format!("{:.3}", ss_lo));
            push_var(&mut lines, &format!("{}:DynEceHigh", tag), tag, "DynEceHigh", "Double", &format!("{:.3}", dyn_hi));
            push_var(&mut lines, &format!("{}:DynEceLow", tag), tag, "DynEceLow", "Double", &format!("{:.3}", dyn_lo));
            push_var(&mut lines, &format!("{}:BiasFilter", tag), tag, "BiasFilter", "Double", &format!("{:.2}", kf));
        }

        // MVs (Pure Native DCS RCAS: Mode + SP + SP_Target, zero ModeTarget)
        // Note: FC_FEED_SP has full RCAS tags so it can run as an MV (Mode == 3) OR as a DV (Mode != 3 / reading FC_FEED_SP:PV).
        // (tag, desc, nom, r_wt, lp_cost, max_mv, ll, low, high, hh)
        let mv_specs: [(&str, &str, f64, f64, f64, f64, f64, f64, f64, f64); 5] = [
            ("FC_REFLUX_SP", "Column Reflux Flow SP (t/h)", NOM_REFLUX, 5.0, 0.0, 0.80, 70.0, 80.0, 175.0, 190.0),
            ("FC_REBOIL_SP", "Reboiler Boilup Duty SP (t/h)", NOM_BOILUP, 6.0, 10.0, 0.80, 110.0, 125.0, 225.0, 240.0),
            ("PC_TOP_SP", "Column Overhead Pressure SP (barg)", NOM_PRESSURE, 7.0, 0.0, 0.08, 9.5, 10.5, 17.5, 19.0),
            ("FC_DIST_SP", "Overhead Distillate Draw SP (t/h)", NOM_DISTILLATE, 3.0, -2.0, 0.70, 15.0, 25.0, 80.0, 90.0),
            ("FC_FEED_SP", "Splitter Hydrocarbon Feed Flow SP (t/h)", NOM_FEED, 6.0, -25.0, 0.45, 55.0, 65.0, 135.0, 145.0),
        ];

        for (tag, desc, nom, r_wt, lp_cost, max_mv, ll, low, high, hh) in mv_specs {
            push_obj(&mut lines, tag, tag, desc);
            push_var(&mut lines, &format!("{}:PV", tag), tag, "PV", "Double", &format!("{:.3}", nom));
            push_var(&mut lines, &format!("{}:SP", tag), tag, "SP", "Double", &format!("{:.3}", nom));
            push_var(&mut lines, &format!("{}:SP_Target", tag), tag, "SP_Target", "Double", &format!("{:.3}", nom));
            push_var(&mut lines, &format!("{}:OP", tag), tag, "OP", "Double", "50.0");
            push_var(&mut lines, &format!("{}:Mode", tag), tag, "Mode", "Int32", "3");
            push_var(&mut lines, &format!("{}:Enabled", tag), tag, "Enabled", "Boolean", "true");
            push_var(&mut lines, &format!("{}:WhyOff", tag), tag, "WhyOff", "String", "\"OK\"");
            push_var(&mut lines, &format!("{}:FuturePlan", tag), tag, "FuturePlan", "DoubleArray", &zero_p);
            push_var(&mut lines, &format!("{}:SteadyState", tag), tag, "SteadyState", "Double", &format!("{:.3}", nom));
            push_var(&mut lines, &format!("{}:LastMove", tag), tag, "LastMove", "Double", "0.0");
            push_var(&mut lines, &format!("{}:Target", tag), tag, "Target", "Double", &format!("{:.3}", nom));
            push_var(&mut lines, &format!("{}:Weight", tag), tag, "Weight", "Double", &format!("{:.3}", r_wt));
            push_var(&mut lines, &format!("{}:LpCost", tag), tag, "LpCost", "Double", &format!("{:.3}", lp_cost));
            push_var(&mut lines, &format!("{}:MaxUp", tag), tag, "MaxUp", "Double", &format!("{:.3}", max_mv));
            push_var(&mut lines, &format!("{}:MaxDn", tag), tag, "MaxDn", "Double", &format!("{:.3}", max_mv));
            push_var(&mut lines, &format!("{}:MaxSsMove", tag), tag, "MaxSsMove", "Double", "0.0");
            push_var(&mut lines, &format!("{}:MinMove", tag), tag, "MinMove", "Double", "0.0");
            push_var(&mut lines, &format!("{}:PvSpTol", tag), tag, "PvSpTol", "Double", "0.0");
            push_var(&mut lines, &format!("{}:LowLowLimit", tag), tag, "LowLowLimit", "Double", &format!("{:.2}", ll));
            push_var(&mut lines, &format!("{}:LowLimit", tag), tag, "LowLimit", "Double", &format!("{:.2}", low));
            push_var(&mut lines, &format!("{}:HighLimit", tag), tag, "HighLimit", "Double", &format!("{:.2}", high));
            push_var(&mut lines, &format!("{}:HighHighLimit", tag), tag, "HighHighLimit", "Double", &format!("{:.2}", hh));
        }

        // Pure Physical DV (Feed Preheat Temperature -> Thermal Quality q_F)
        push_obj(&mut lines, "TI_FEED_PV", "TI_FEED_PV", "Splitter Feed Preheat Temperature (degC)");
        push_var(&mut lines, "TI_FEED_PV:PV", "TI_FEED_PV", "PV", "Double", &format!("{:.2}", NOM_FEED_TEMP));
        push_var(&mut lines, "TI_FEED_PV:LowLimit", "TI_FEED_PV", "LowLimit", "Double", "45.0");
        push_var(&mut lines, "TI_FEED_PV:HighLimit", "TI_FEED_PV", "HighLimit", "Double", "95.0");

        lines.join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splitter_converges_to_physical_steady_state_and_conserves_mass() {
        let mut p = SplitterPlant::new(0.0, 1);
        let y0 = p.read_outputs();
        // Verify reasonable commercial C3/C4 splitter impurities (~0.5..5.0 mol%)
        assert!(
            y0.ai_top_c4 > 0.3 && y0.ai_top_c4 < 6.0,
            "Unexpected nominal AI_TOP_C4: {}",
            y0.ai_top_c4
        );
        assert!(
            y0.ai_btm_c3 > 0.3 && y0.ai_btm_c3 < 6.0,
            "Unexpected nominal AI_BTM_C3: {}",
            y0.ai_btm_c3
        );
        // Verify overall mass & component balance conservation
        let total_out = y0.fc_dist_pv + y0.fi_btm_pv;
        assert!(
            (total_out - NOM_FEED).abs() < 1e-2,
            "Mass balance mismatch: F={} vs D+B={}",
            NOM_FEED,
            total_out
        );
        let x_d = 1.0 - y0.ai_top_c4 / 100.0;
        let x_b = y0.ai_btm_c3 / 100.0;
        let c3_out = y0.fc_dist_pv * x_d + y0.fi_btm_pv * x_b;
        let c3_in = NOM_FEED * NOM_FEED_COMP;
        assert!(
            (c3_out - c3_in).abs() < 0.05,
            "Component balance mismatch: in={} vs out={}",
            c3_in,
            c3_out
        );

        // Verify zero drift over 30 additional minutes at nominal inputs
        let y30 = p.step_minutes(SplitterInputs::default(), 30.0);
        assert!((y30.ai_top_c4 - y0.ai_top_c4).abs() < 1e-3);
        assert!((y30.li_drum_pv - 50.0).abs() < 1e-3);
    }

    #[test]
    fn splitter_step_response_signs_match_distillation_physics() {
        let (s, dv, _) = SplitterPlant::extract_step_coefficients(120, 60.0);
        let last = 119;

        // MV 0: FC_REFLUX_SP (+1 t/h) -> AI_TOP_C4 down, AI_BTM_C3 up, LI_DRUM ramps down, FC_REFLUX_OP up
        assert!(s[0][0][last] < -0.01, "Reflux should reduce AI_TOP_C4: {}", s[0][0][last]);
        assert!(s[1][0][last] > 0.01, "Reflux should increase AI_BTM_C3: {}", s[1][0][last]);
        assert!(s[4][0][last] < -5.0, "Reflux should ramp drum level down: {}", s[4][0][last]);
        assert!(s[8][0][last] > 0.1, "Reflux should open FC_REFLUX_OP: {}", s[8][0][last]);

        // MV 1: FC_REBOIL_SP (+1 t/h) -> AI_TOP_C4 up, AI_BTM_C3 down, LI_DRUM ramps up, DP up, PC_TOP_OP up, FC_REBOIL_OP up
        assert!(s[0][1][last] > 0.01, "Boilup should increase AI_TOP_C4: {}", s[0][1][last]);
        assert!(s[1][1][last] < -0.01, "Boilup should reduce AI_BTM_C3: {}", s[1][1][last]);
        assert!(s[4][1][last] > 5.0, "Boilup should ramp drum level up: {}", s[4][1][last]);
        assert!(s[5][1][last] > 0.05, "Boilup should increase DP_COL_PV: {}", s[5][1][last]);
        assert!(s[6][1][last] > 0.1, "Boilup should open PC_TOP_OP: {}", s[6][1][last]);
        assert!(s[7][1][last] > 0.1, "Boilup should open FC_REBOIL_OP: {}", s[7][1][last]);

        // MV 2: PC_TOP_SP (+1 barg) -> worse volatility hurts both impurities, raises tray temps, lowers DP & PC_TOP_OP
        assert!(s[0][2][last] > 0.02, "Higher pressure should worsen AI_TOP_C4: {}", s[0][2][last]);
        assert!(s[1][2][last] > 0.02, "Higher pressure should worsen AI_BTM_C3: {}", s[1][2][last]);
        assert!(s[2][2][last] > 1.0, "Higher pressure should raise TI_TOP_PV: {}", s[2][2][last]);
        assert!(s[5][2][last] < -0.5, "Higher pressure should reduce DP_COL_PV: {}", s[5][2][last]);
        assert!(s[6][2][last] < -2.0, "Higher pressure should close PC_TOP_OP: {}", s[6][2][last]);

        // MV 3: FC_DIST_SP (+1 t/h) -> ramps drum level down, decoupled from column compositions & DP
        assert!(s[4][3][last] < -5.0, "Distillate draw should ramp drum down: {}", s[4][3][last]);
        assert!(s[0][3][last].abs() < 1e-4, "Distillate draw decoupled from AI_TOP_C4: {}", s[0][3][last]);
        assert!(s[5][3][last].abs() < 1e-4, "Distillate draw decoupled from DP: {}", s[5][3][last]);

        // MV 4: FC_FEED_SP (+1 t/h) -> raises bottoms C3 impurity & DP
        assert!(s[1][4][last] > 0.01, "Higher feed should raise AI_BTM_C3: {}", s[1][4][last]);
        assert!(s[5][4][last] > 0.005, "Higher feed should raise DP_COL_PV: {}", s[5][4][last]);

        // DV 0: TI_FEED_PV (+1 degC, lower q_F = more flash vapor) -> lowers AI_BTM_C3, raises DP, PC_TOP_OP & drum level
        assert!(dv[1][0][last] < -0.01, "Hotter feed should reduce AI_BTM_C3: {}", dv[1][0][last]);
        assert!(dv[4][0][last] > 0.5, "Hotter feed flash vapor should ramp LI_DRUM_PV up: {}", dv[4][0][last]);
        assert!(dv[5][0][last] > 0.02, "Hotter feed flash vapor should increase DP_COL_PV: {}", dv[5][0][last]);
        assert!(dv[6][0][last] > 0.05, "Hotter feed flash vapor should open PC_TOP_OP: {}", dv[6][0][last]);
    }

    #[test]
    fn splitter_exhibits_authentic_high_purity_nonlinearity() {
        // Raising reflux +10 t/h (higher purity) vs -10 t/h (lower purity) must show asymmetric gain on AI_TOP_C4
        let mut p_hi = SplitterPlant::new(0.0, 1);
        let mut p_lo = SplitterPlant::new(0.0, 1);
        let mut u_hi = SplitterInputs::default();
        let mut u_lo = SplitterInputs::default();
        u_hi.reflux_sp += 10.0;
        u_hi.distillate_sp -= 10.0; // keep drum level balanced
        u_lo.reflux_sp -= 10.0;
        u_lo.distillate_sp += 10.0;

        let y0 = p_hi.read_outputs().ai_top_c4;
        let y_hi = p_hi.step_minutes(u_hi, 120.0).ai_top_c4;
        let y_lo = p_lo.step_minutes(u_lo, 120.0).ai_top_c4;

        let drop_on_plus = y0 - y_hi;
        let rise_on_minus = y_lo - y0;
        assert!(
            rise_on_minus > drop_on_plus * 1.15,
            "Expected strong logarithmic purity nonlinearity (rise={} vs drop={})",
            rise_on_minus,
            drop_on_plus
        );
    }

    #[test]
    fn splitter_closed_loop_with_apc_engine_remains_stable() {
        use authrity_apc_engine::config::UnifiedModel;
        use authrity_apc_engine::dmc::DmcController;
        use authrity_apc_engine::modelloader::load_stepresponse_model;

        let model_val = SplitterPlant::build_unified_model_json(true);
        let model: UnifiedModel = serde_json::from_value(model_val).expect("parse VP_Splitter model");
        let (step_coeffs, dv_coeffs) = load_stepresponse_model(&model).expect("load step coeffs");
        let mut dmc = DmcController::new_from_coefficients(step_coeffs, dv_coeffs, &model);

        let mut plant = SplitterPlant::new(0.25, 42);
        let mut mv_sp = [NOM_REFLUX, NOM_BOILUP, NOM_PRESSURE, NOM_DISTILLATE, NOM_FEED];
        let mv_lo: Vec<f64> = model.variables.mvs.iter().map(|m| m.limits.low).collect();
        let mv_hi: Vec<f64> = model.variables.mvs.iter().map(|m| m.limits.high).collect();
        let mv_w: Vec<f64> = model.variables.mvs.iter().map(|m| m.weight_r).collect();
        let mv_tgt = mv_sp.to_vec();
        let cv_lo: Vec<f64> = model.variables.cvs.iter().map(|c| c.limits.low).collect();
        let cv_hi: Vec<f64> = model.variables.cvs.iter().map(|c| c.limits.high).collect();

        let mut max_c4 = 0.0_f64;
        let mut max_c3 = 0.0_f64;
        let mut min_li = 100.0_f64;
        let mut max_li = 0.0_f64;
        let mut max_dp = 0.0_f64;

        let dt_min = model.tuning.sample_time / 60.0;
        let mut total_solve_ms = 0.0_f64;
        let total_scans = 240usize; // 80 minutes @ Ts = 20s

        for scan in 0..total_scans {
            let out = plant.read_outputs();
            let pvs = out.cv_array();
            let dvs = [out.ti_feed_pv];

            let t0 = std::time::Instant::now();
            let res = dmc.next_move(
                &pvs,
                &mv_sp,
                &dvs,
                &mv_tgt,
                &mv_lo,
                &mv_hi,
                &cv_lo,
                &cv_hi,
                &mv_w,
                true,
            );
            total_solve_ms += t0.elapsed().as_secs_f64() * 1000.0;
            for j in 0..5 {
                mv_sp[j] = (mv_sp[j] + res.next_move[j]).clamp(mv_lo[j], mv_hi[j]);
            }

            let y = plant.step_minutes(
                SplitterInputs {
                    reflux_sp: mv_sp[0],
                    reboil_sp: mv_sp[1],
                    pressure_sp: mv_sp[2],
                    distillate_sp: mv_sp[3],
                    feed_sp: mv_sp[4],
                    feed_temp_pv: NOM_FEED_TEMP,
                    feed_comp: NOM_FEED_COMP,
                },
                dt_min,
            );

            if scan % 45 == 0 || scan + 1 == total_scans {
                println!(
                    "scan {:3} ({:5.1}m): F={:6.2} R={:6.2} V={:6.2} P={:5.2} D={:5.2} | C4={:5.2} C3={:5.2} LI={:5.1} DP={:5.2} PCop={:5.1}",
                    scan, (scan as f64) * dt_min, mv_sp[4], mv_sp[0], mv_sp[1], mv_sp[2], mv_sp[3],
                    y.ai_top_c4, y.ai_btm_c3, y.li_drum_pv, y.dp_col_pv, y.pc_top_op
                );
            }
            max_c4 = max_c4.max(y.ai_top_c4);
            max_c3 = max_c3.max(y.ai_btm_c3);
            min_li = min_li.min(y.li_drum_pv);
            max_li = max_li.max(y.li_drum_pv);
            max_dp = max_dp.max(y.dp_col_pv);
        }

        let yf = plant.read_outputs();
        println!(
            "SUMMARY (avg solve {:.1}ms/scan): max_C4={:.2} max_C3={:.2} LI=[{:.1}, {:.1}] max_DP={:.2} | final F={:.2} C4={:.2} C3={:.2} LI={:.1} DP={:.2}",
            total_solve_ms / (total_scans as f64), max_c4, max_c3, min_li, max_li, max_dp, mv_sp[4], yf.ai_top_c4, yf.ai_btm_c3, yf.li_drum_pv, yf.dp_col_pv
        );
        assert!(yf.li_drum_pv > 28.0 && yf.li_drum_pv < 72.0, "LI_DRUM_PV lost control: {:.1}", yf.li_drum_pv);
        assert!(max_c4 < 3.8 && yf.ai_top_c4 < 3.5, "AI_TOP_C4 oscillating/out of spec: max={:.2}, final={:.2}", max_c4, yf.ai_top_c4);
        assert!(max_c3 < 3.8 && yf.ai_btm_c3 < 3.5, "AI_BTM_C3 oscillating/out of spec: max={:.2}, final={:.2}", max_c3, yf.ai_btm_c3);
        assert!(yf.dp_col_pv < 33.0, "DP_COL_PV lost control: {:.2}", yf.dp_col_pv);
        assert!(mv_sp[4] > 115.0, "Expected feed maximization > 115 t/h, got {:.2}", mv_sp[4]);
    }
}
