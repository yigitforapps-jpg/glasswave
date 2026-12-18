use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SourceMode {
    #[default]
    SystemLoopback,
    DeviceLoopback,
    InputDevice,
    TestSignal,
}

impl SourceMode {
    pub const ALL: [Self; 4] = [
        Self::SystemLoopback,
        Self::DeviceLoopback,
        Self::InputDevice,
        Self::TestSignal,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::SystemLoopback => "Sistem Sesi",
            Self::DeviceLoopback => "Cihaz Loopback",
            Self::InputDevice => "Mikrofon / Hat",
            Self::TestSignal => "Bass Testi",
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::SystemLoopback => "system",
            Self::DeviceLoopback => "device",
            Self::InputDevice => "input",
            Self::TestSignal => "test",
        }
    }

    fn from_str(s: &str) -> Self {
        match s {
            "device" => Self::DeviceLoopback,
            "input" => Self::InputDevice,
            "test" => Self::TestSignal,
            _ => Self::SystemLoopback,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TestSignalKind {
    #[default]
    BassGroove,
    Sine60,
    StereoCheck,
    PinkNoise,
}

impl TestSignalKind {
    pub const ALL: [Self; 4] = [
        Self::BassGroove,
        Self::Sine60,
        Self::StereoCheck,
        Self::PinkNoise,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::BassGroove => "Bass Groove",
            Self::Sine60 => "60 Hz Sub",
            Self::StereoCheck => "Stereo L/R",
            Self::PinkNoise => "Pembe Gürültü",
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::BassGroove => "groove",
            Self::Sine60 => "sine60",
            Self::StereoCheck => "stereo",
            Self::PinkNoise => "pink",
        }
    }

    fn from_str(s: &str) -> Self {
        match s {
            "sine60" => Self::Sine60,
            "stereo" => Self::StereoCheck,
            "pink" => Self::PinkNoise,
            _ => Self::BassGroove,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Preset {
    pub name: &'static str,
    pub bass_db: f32,
    pub bass_freq: f32,
    pub eq: [f32; 5],
    pub width: f32,
}

pub const PRESETS: [Preset; 5] = [
    Preset { name: "Dengeli", bass_db: 1.5, bass_freq: 80.0, eq: [0.5, 0.0, 0.0, 0.5, 1.0], width: 1.0 },
    Preset { name: "Derin Bass", bass_db: 4.5, bass_freq: 85.0, eq: [2.0, 0.5, 0.0, 1.0, 1.5], width: 1.08 },
    Preset { name: "Sinema & TV", bass_db: 5.5, bass_freq: 75.0, eq: [2.5, -1.0, 2.0, 2.5, 2.0], width: 1.24 },
    Preset { name: "Parti", bass_db: 8.5, bass_freq: 95.0, eq: [4.5, 1.5, -1.0, 2.0, 3.5], width: 1.18 },
    Preset { name: "Netlik", bass_db: 0.0, bass_freq: 70.0, eq: [-1.0, -0.5, 2.5, 3.5, 4.0], width: 1.06 },
];

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OutputDeviceConfig {
    pub enabled: bool,
    pub volume: f32,
    pub muted: bool,
    pub delay_ms: f32,
}

impl Default for OutputDeviceConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            volume: 1.0,
            muted: false,
            delay_ms: 0.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct DspSettings {
    pub master_volume: f32,
    pub master_muted: bool,
    pub bass_boost_db: f32,
    pub bass_freq_hz: f32,
    pub eq_bands_db: [f32; 5],
    pub stereo_width: f32,
    pub limiter_enabled: bool,
    pub mono: bool,
    pub preset_idx: Option<usize>,
}

impl Default for DspSettings {
    fn default() -> Self {
        let p = PRESETS[1];
        Self {
            master_volume: 1.0,
            master_muted: false,
            bass_boost_db: p.bass_db,
            bass_freq_hz: p.bass_freq,
            eq_bands_db: p.eq,
            stereo_width: p.width,
            limiter_enabled: true,
            mono: false,
            preset_idx: Some(1),
        }
    }
}

impl DspSettings {
    pub fn apply_preset(&mut self, idx: usize) {
        if let Some(p) = PRESETS.get(idx) {
            self.bass_boost_db = p.bass_db;
            self.bass_freq_hz = p.bass_freq;
            self.eq_bands_db = p.eq;
            self.stereo_width = p.width;
            self.preset_idx = Some(idx);
        }
    }
}

#[derive(Debug, Clone)]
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
            buffer_ms: 16.0,
            dsp: DspSettings::default(),
            outputs: HashMap::new(),
        }
    }
}

impl AppConfig {
    fn config_path() -> Option<PathBuf> {
        std::env::var_os("APPDATA").map(|d| PathBuf::from(d).join("GlassWave").join("config.ini"))
    }

    pub fn load() -> Self {
        Self::config_path()
            .and_then(|p| fs::read_to_string(p).ok())
            .map(|s| Self::parse(&s))
            .unwrap_or_default()
    }

    pub fn save(&self) {
        if let Some(path) = Self::config_path() {
            if let Some(parent) = path.parent() {
                let _ = fs::create_dir_all(parent);
            }
            let _ = fs::write(path, self.serialize());
        }
    }

    pub fn serialize(&self) -> String {
        use std::fmt::Write;
        let mut s = String::with_capacity(512);
        let _ = writeln!(s, "routing_active={}", self.routing_active as u8);
        let _ = writeln!(s, "source_mode={}", self.source_mode.as_str());
        if let Some(ref id) = self.source_device_id {
            let _ = writeln!(s, "source_device_id={id}");
        }
        let _ = writeln!(s, "test_signal_kind={}", self.test_signal_kind.as_str());
        let _ = writeln!(s, "buffer_ms={:.1}", self.buffer_ms);
        let _ = writeln!(s, "master_volume={:.3}", self.dsp.master_volume);
        let _ = writeln!(s, "master_muted={}", self.dsp.master_muted as u8);
        let _ = writeln!(s, "bass_boost_db={:.2}", self.dsp.bass_boost_db);
        let _ = writeln!(s, "bass_freq_hz={:.1}", self.dsp.bass_freq_hz);
        let _ = writeln!(
            s,
            "eq={:.2},{:.2},{:.2},{:.2},{:.2}",
            self.dsp.eq_bands_db[0],
            self.dsp.eq_bands_db[1],
            self.dsp.eq_bands_db[2],
            self.dsp.eq_bands_db[3],
            self.dsp.eq_bands_db[4]
        );
        let _ = writeln!(s, "stereo_width={:.3}", self.dsp.stereo_width);
        let _ = writeln!(s, "limiter={}", self.dsp.limiter_enabled as u8);
        let _ = writeln!(s, "mono={}", self.dsp.mono as u8);
        if let Some(idx) = self.dsp.preset_idx {
            let _ = writeln!(s, "preset_idx={idx}");
        }
        for (id, out) in &self.outputs {
            let _ = writeln!(
                s,
                "out={}|{}|{:.3}|{}|{:.1}",
                id, out.enabled as u8, out.volume, out.muted as u8, out.delay_ms
            );
        }
        s
    }

    pub fn parse(raw: &str) -> Self {
        let mut cfg = Self::default();
        cfg.dsp.preset_idx = None;
        for line in raw.lines() {
            let Some((k, v)) = line.split_once('=') else { continue };
            match k.trim() {
                "routing_active" => cfg.routing_active = v == "1",
                "source_mode" => cfg.source_mode = SourceMode::from_str(v),
                "source_device_id" if !v.is_empty() => cfg.source_device_id = Some(v.to_string()),
                "test_signal_kind" => cfg.test_signal_kind = TestSignalKind::from_str(v),
                "buffer_ms" => if let Ok(n) = v.parse::<f32>() { cfg.buffer_ms = n.clamp(8.0, 100.0); },
                "master_volume" => if let Ok(n) = v.parse::<f32>() { cfg.dsp.master_volume = n.clamp(0.0, 1.5); },
                "master_muted" => cfg.dsp.master_muted = v == "1",
                "bass_boost_db" => if let Ok(n) = v.parse::<f32>() { cfg.dsp.bass_boost_db = n.clamp(0.0, 15.0); },
                "bass_freq_hz" => if let Ok(n) = v.parse::<f32>() { cfg.dsp.bass_freq_hz = n.clamp(55.0, 150.0); },
                "eq" => {
                    for (i, part) in v.split(',').take(5).enumerate() {
                        if let Ok(n) = part.parse::<f32>() {
                            cfg.dsp.eq_bands_db[i] = n.clamp(-12.0, 12.0);
                        }
                    }
                }
                "stereo_width" => if let Ok(n) = v.parse::<f32>() { cfg.dsp.stereo_width = n.clamp(0.0, 2.0); },
                "limiter" => cfg.dsp.limiter_enabled = v == "1",
                "mono" => cfg.dsp.mono = v == "1",
                "preset_idx" => if let Ok(i) = v.parse::<usize>() {
                    if i < PRESETS.len() { cfg.dsp.preset_idx = Some(i); }
                },
                "out" => {
                    let parts: Vec<&str> = v.split('|').collect();
                    if parts.len() == 5 && !parts[0].is_empty() {
                        cfg.outputs.insert(
                            parts[0].to_string(),
                            OutputDeviceConfig {
                                enabled: parts[1] == "1",
                                volume: parts[2].parse::<f32>().unwrap_or(1.0).clamp(0.0, 1.5),
                                muted: parts[3] == "1",
                                delay_ms: parts[4].parse::<f32>().unwrap_or(0.0).clamp(0.0, 240.0),
                            },
                        );
                    }
                }
                _ => {}
            }
        }
        cfg
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_roundtrip() {
        let mut cfg = AppConfig::default();
        cfg.dsp.bass_boost_db = 9.5;
        cfg.dsp.eq_bands_db = [3.0, -1.5, 0.5, 2.0, -0.5];
        cfg.source_mode = SourceMode::TestSignal;
        cfg.outputs.insert(
            "{dev-1}".to_string(),
            OutputDeviceConfig { enabled: true, volume: 1.2, muted: false, delay_ms: 42.0 },
        );
        let parsed = AppConfig::parse(&cfg.serialize());
        assert_eq!(parsed.source_mode, SourceMode::TestSignal);
        assert!((parsed.dsp.bass_boost_db - 9.5).abs() < 0.05);
        assert_eq!(parsed.outputs.get("{dev-1}").unwrap().delay_ms, 42.0);
        assert!(parsed.outputs.get("{dev-1}").unwrap().enabled);
    }
}
