// src/config.rs
use anyhow::{Context, Result};
use serde::Deserialize;

#[derive(Debug, Deserialize, Clone)]
pub struct AppSettings {
    pub opcua: OpcuaConfig,
    pub identity: IdentityConfig,
    pub auth: AuthConfig,
    pub runtime: RuntimeConfig,
    #[serde(default)]
    pub plants: PlantsConfig,
    #[serde(default)]
    pub generic_plant: GenericPlantConfig,
    pub paths: PathConfig,
}

fn default_true() -> bool {
    true
}

fn default_splitter_noise() -> f64 {
    0.25
}

fn default_hof_noise() -> f64 {
    0.25
}

#[derive(Debug, Deserialize, Clone)]
pub struct PlantsConfig {
    #[serde(default = "default_true")]
    pub pass_balancing: bool,
    #[serde(default = "default_true")]
    pub splitter: bool,
    /// Measurement noise scale for live VP_Splitter OPC UA plant (0.0 = noise-free, 1.0 = full industrial noise)
    #[serde(default = "default_splitter_noise")]
    pub splitter_noise_scale: f64,
    #[serde(default = "default_true")]
    pub heavy_oil_fractionator: bool,
    /// Measurement noise scale for live VP_HeavyOilFractionator OPC UA plant (0.0 = noise-free, 1.0 = full)
    #[serde(default = "default_hof_noise")]
    pub hof_noise_scale: f64,
}

impl Default for PlantsConfig {
    fn default() -> Self {
        Self {
            pass_balancing: true,
            splitter: true,
            splitter_noise_scale: default_splitter_noise(),
            heavy_oil_fractionator: true,
            hof_noise_scale: default_hof_noise(),
        }
    }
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

fn default_watchdog_timeout_sec() -> u64 {
    30
}

#[derive(Debug, Deserialize, Clone)]
pub struct RuntimeConfig {
    pub speed_multiplier: usize,
    pub reconnect_delay_sec: u64,
    pub cycle_time_ms: u64,
    /// If `<Ctrl>:Heartbeat` stops incrementing for this many seconds after being seen alive,
    /// the simulated DCS automatically drops MV loops from RCAS (Mode 3) back to AUTO (Mode 1).
    #[serde(default = "default_watchdog_timeout_sec")]
    pub watchdog_timeout_sec: u64,
}

fn default_gain_mismatch() -> f64 {
    1.0
}

/// Optional Generic Model-Driven Plant runner:
/// Point `model_path` at ANY local AuTHRity `step_response` JSON to simulate that unit live
/// over OPC UA with native DCS RCAS (`SP` / `SP_Target` / `Mode` / `Heartbeat` watchdog).
#[derive(Debug, Deserialize, Clone)]
pub struct GenericPlantConfig {
    #[serde(default)]
    pub model_path: String,
    /// Optional gain scale factor (1.0 = exact match; e.g. 1.15 = +15% plant-model mismatch).
    #[serde(default = "default_gain_mismatch")]
    pub gain_mismatch: f64,
    /// Optional measurement noise amplitude in EU (0.0 = noise-free).
    #[serde(default)]
    pub noise_amplitude: f64,
}

impl Default for GenericPlantConfig {
    fn default() -> Self {
        Self {
            model_path: String::new(),
            gain_mismatch: 1.0,
            noise_amplitude: 0.0,
        }
    }
}

#[derive(Debug, Deserialize, Clone)]
pub struct PathConfig {
    pub pki_dir: String,
    pub cert_path: String,
    pub key_path: String,
}

impl AppSettings {
    pub fn load(path: &str) -> Result<Self> {
        let content = std::fs::read_to_string(path).context("Failed to read settings.toml")?;
        toml::from_str(&content).context("Failed to parse TOML")
    }
}
