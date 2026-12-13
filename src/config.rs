use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum SourceMode {
    SystemLoopback,
    DeviceLoopback,
    InputDevice,
    TestSignal,
}

impl Default for SourceMode {
    fn default() -> Self {
        Self::SystemLoopback
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum TestSignalKind {
    BassGroove,
    Sine60,
    StereoCheck,
    PinkNoise,
}

impl Default for TestSignalKind {
    fn default() -> Self {
        Self::BassGroove
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct OutputDeviceConfig {
    pub enabled: bool,
    pub volume: f32,
    pub muted: bool,
    pub delay_ms: f32,
    pub balance: f32,
    pub allow_default_mirror: bool,
}

impl Default for OutputDeviceConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            volume: 1.0,
            muted: false,
            delay_ms: 0.0,
            balance: 0.0,
            allow_default_mirror: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct DspSettings {
    pub master_volume: f32,
    pub master_muted: bool,
    pub bass_boost_db: f32,
    pub bass_freq_hz: f32,
    pub eq_bands_db: [f32; 5],
    pub stereo_width: f32,
    pub limiter_enabled: bool,
    pub mono: bool,
    pub preset_name: String,
}

impl Default for DspSettings {
    fn default() -> Self {
        Self {
            master_volume: 1.0,
            master_muted: false,
            bass_boost_db: 4.5,
            bass_freq_hz: 85.0,
            eq_bands_db: [2.0, 0.5, 0.0, 1.0, 1.5],
            stereo_width: 1.08,
            limiter_enabled: true,
            mono: false,
            preset_name: "Derin Bass".to_string(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub routing_active: bool,
    pub source_mode: SourceMode,
    pub source_device_id: Option<String>,
    pub test_signal_kind: TestSignalKind,
    pub buffer_ms: f32,
    pub dsp: DspSettings,
    pub outputs: HashMap<String, OutputDeviceConfig>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            routing_active: true,
            source_mode: SourceMode::SystemLoopback,
            source_device_id: None,
            test_signal_kind: TestSignalKind::BassGroove,
            buffer_ms: 30.0,
            dsp: DspSettings::default(),
            outputs: HashMap::new(),
        }
    }
}

impl AppConfig {
    fn config_path() -> Option<PathBuf> {
        dirs::config_dir().map(|d| d.join("GlassWave").join("config.json"))
    }

    pub fn load() -> Self {
        if let Some(path) = Self::config_path() {
            if let Ok(raw) = fs::read_to_string(&path) {
                if let Ok(cfg) = serde_json::from_str::<Self>(&raw) {
                    return cfg;
                }
            }
        }
        Self::default()
    }

    pub fn save(&self) {
        if let Some(path) = Self::config_path() {
            if let Some(parent) = path.parent() {
                let _ = fs::create_dir_all(parent);
            }
            if let Ok(json) = serde_json::to_string_pretty(self) {
                let _ = fs::write(path, json);
            }
        }
    }
}
