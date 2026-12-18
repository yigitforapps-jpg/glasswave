use crate::config::{DspSettings, TestSignalKind};
use std::f64::consts::PI;

pub const INTERNAL_SAMPLE_RATE: u32 = 48_000;
pub const SPECTRUM_BANDS: usize = 16;

const EQ_FREQS: [f64; 5] = [60.0, 230.0, 910.0, 3600.0, 14000.0];
const SPECTRUM_CENTERS: [f64; SPECTRUM_BANDS] = [
    45.0, 68.0, 100.0, 145.0, 210.0, 310.0, 450.0, 660.0,
    960.0, 1400.0, 2100.0, 3100.0, 4600.0, 6800.0, 10000.0, 14500.0,
];

#[derive(Clone, Copy)]
struct BiquadCoeffs {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
}

impl Default for BiquadCoeffs {
    fn default() -> Self {
        Self { b0: 1.0, b1: 0.0, b2: 0.0, a1: 0.0, a2: 0.0 }
    }
}

#[derive(Clone, Default)]
struct StereoBiquad {
    c: BiquadCoeffs,
    z1_l: f64,
    z2_l: f64,
    z1_r: f64,
    z2_r: f64,
}

impl StereoBiquad {
    #[inline]
    fn process(&mut self, l: f64, r: f64) -> (f64, f64) {
        let ol = self.c.b0 * l + self.z1_l;
        self.z1_l = self.c.b1 * l - self.c.a1 * ol + self.z2_l;
        self.z2_l = self.c.b2 * l - self.c.a2 * ol;

        let or = self.c.b0 * r + self.z1_r;
        self.z1_r = self.c.b1 * r - self.c.a1 * or + self.z2_r;
        self.z2_r = self.c.b2 * r - self.c.a2 * or;

        if self.z1_l.abs() < 1e-20 { self.z1_l = 0.0; }
        if self.z2_l.abs() < 1e-20 { self.z2_l = 0.0; }
        if self.z1_r.abs() < 1e-20 { self.z1_r = 0.0; }
        if self.z2_r.abs() < 1e-20 { self.z2_r = 0.0; }
        (ol, or)
    }

    fn set_shelf(&mut self, sr: f64, freq: f64, gain_db: f64, slope: f64, high: bool) {
        if gain_db.abs() < 0.01 {
            self.c = BiquadCoeffs::default();
            return;
        }
        let a = 10f64.powf(gain_db / 40.0);
        let w0 = 2.0 * PI * freq.clamp(20.0, sr * 0.45) / sr;
        let cos = w0.cos();
        let alpha = w0.sin() * 0.5 * ((a + 1.0 / a) * (1.0 / slope - 1.0) + 2.0).max(0.001).sqrt();
        let two_sa = 2.0 * a.sqrt() * alpha;
        let s = if high { 1.0 } else { -1.0 };

        let b0 = a * ((a + 1.0) + s * (a - 1.0) * cos + two_sa);
        let b1 = -2.0 * s * a * ((a - 1.0) + s * (a + 1.0) * cos);
        let b2 = a * ((a + 1.0) + s * (a - 1.0) * cos - two_sa);
        let a0 = (a + 1.0) - s * (a - 1.0) * cos + two_sa;
        let a1 = 2.0 * s * ((a - 1.0) - s * (a + 1.0) * cos);
        let a2 = (a + 1.0) - s * (a - 1.0) * cos - two_sa;
        self.c = BiquadCoeffs { b0: b0 / a0, b1: b1 / a0, b2: b2 / a0, a1: a1 / a0, a2: a2 / a0 };
    }

    fn set_peaking(&mut self, sr: f64, freq: f64, gain_db: f64, q: f64) {
        if gain_db.abs() < 0.01 {
            self.c = BiquadCoeffs::default();
            return;
        }
        let a = 10f64.powf(gain_db / 40.0);
        let w0 = 2.0 * PI * freq.clamp(20.0, sr * 0.45) / sr;
        let cos = w0.cos();
        let alpha = w0.sin() / (2.0 * q);
        let a0 = 1.0 + alpha / a;
        self.c = BiquadCoeffs {
            b0: (1.0 + alpha * a) / a0,
            b1: (-2.0 * cos) / a0,
            b2: (1.0 - alpha * a) / a0,
            a1: (-2.0 * cos) / a0,
            a2: (1.0 - alpha / a) / a0,
        };
    }
}

struct BandAnalyzer {
    b0: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    z1: f64,
    z2: f64,
    env: f64,
}

impl BandAnalyzer {
    fn new(sr: f64, freq: f64, q: f64) -> Self {
        let w0 = 2.0 * PI * freq / sr;
        let alpha = w0.sin() / (2.0 * q);
        let a0 = 1.0 + alpha;
        Self {
            b0: alpha / a0,
            b2: -alpha / a0,
            a1: (-2.0 * w0.cos()) / a0,
            a2: (1.0 - alpha) / a0,
            z1: 0.0,
            z2: 0.0,
            env: 0.0,
        }
    }

    #[inline]
    fn feed(&mut self, x: f64) {
        let y = self.b0 * x + self.z1;
        self.z1 = -self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        let mag = y.abs();
        if mag > self.env {
            self.env = self.env * 0.85 + mag * 0.15;
        } else {
            self.env *= 0.9992;
        }
    }
}

pub struct DspProcessor {
    sr: f64,
    bass_shelf: StereoBiquad,
    eq_filters: [StereoBiquad; 5],
    limiter_env: f64,
    cur_gain: f64,
    analyzers: [BandAnalyzer; SPECTRUM_BANDS],
    pub spectrum: [f32; SPECTRUM_BANDS],
    pub rms_l: f32,
    pub rms_r: f32,
    pub bass_energy: f32,
    settings: DspSettings,
}

impl DspProcessor {
    pub fn new(sample_rate: u32, initial: &DspSettings) -> Self {
        let sr = sample_rate as f64;
        let analyzers = std::array::from_fn(|i| BandAnalyzer::new(sr, SPECTRUM_CENTERS[i], 3.2));
        let mut p = Self {
            sr,
            bass_shelf: StereoBiquad::default(),
            eq_filters: Default::default(),
            limiter_env: 1.0,
            cur_gain: if initial.master_muted { 0.0 } else { initial.master_volume as f64 },
            analyzers,
            spectrum: [0.0; SPECTRUM_BANDS],
            rms_l: 0.0,
            rms_r: 0.0,
            bass_energy: 0.0,
            settings: initial.clone(),
        };
        p.recompute(initial);
        p
    }

    pub fn update_settings(&mut self, s: &DspSettings) {
        if (self.settings.bass_boost_db - s.bass_boost_db).abs() > 0.01
            || (self.settings.bass_freq_hz - s.bass_freq_hz).abs() > 0.5
            || self.settings.eq_bands_db != s.eq_bands_db
        {
            self.recompute(s);
        }
        self.settings = s.clone();
    }

    fn recompute(&mut self, s: &DspSettings) {
        self.bass_shelf.set_shelf(self.sr, s.bass_freq_hz as f64, s.bass_boost_db as f64, 0.75, false);
        for (i, &freq) in EQ_FREQS.iter().enumerate() {
            let g = s.eq_bands_db[i] as f64;
            match i {
                0 => self.eq_filters[i].set_shelf(self.sr, freq, g, 0.8, false),
                4 => self.eq_filters[i].set_shelf(self.sr, freq, g, 0.8, true),
                _ => self.eq_filters[i].set_peaking(self.sr, freq, g, 1.15),
            }
        }
    }

    pub fn process_interleaved(&mut self, samples: &mut [f32]) {
        let frames = samples.len() / 2;
        if frames == 0 {
            return;
        }
        let target_gain = if self.settings.master_muted {
            0.0
        } else {
            self.settings.master_volume.clamp(0.0, 1.5) as f64
        };
        let width = self.settings.stereo_width.clamp(0.0, 2.0) as f64;
        let mono = self.settings.mono;
        let limiter_on = self.settings.limiter_enabled;

        let mut sum_l = 0.0f64;
        let mut sum_r = 0.0f64;

        for frame in samples.chunks_exact_mut(2) {
            self.cur_gain += (target_gain - self.cur_gain) * 0.004;
            let (mut l, mut r) = (frame[0] as f64, frame[1] as f64);

            (l, r) = self.bass_shelf.process(l, r);
            for f in &mut self.eq_filters {
                (l, r) = f.process(l, r);
            }

            if mono {
                let m = 0.5 * (l + r);
                l = m;
                r = m;
            } else if (width - 1.0).abs() > 0.005 {
                let m = 0.5 * (l + r);
                let s = 0.5 * (l - r) * width;
                l = m + s;
                r = m - s;
            }

            l *= self.cur_gain;
            r *= self.cur_gain;

            if limiter_on {
                let peak = l.abs().max(r.abs());
                let att = if peak > 0.92 { 0.92 / peak } else { 1.0 };
                if att < self.limiter_env {
                    self.limiter_env = self.limiter_env * 0.25 + att * 0.75;
                } else {
                    self.limiter_env = self.limiter_env * 0.9994 + att * 0.0006;
                }
                l = (l * self.limiter_env * 1.02).tanh() * 0.98;
                r = (r * self.limiter_env * 1.02).tanh() * 0.98;
            } else {
                l = l.clamp(-1.0, 1.0);
                r = r.clamp(-1.0, 1.0);
            }

            frame[0] = l as f32;
            frame[1] = r as f32;
            sum_l += l * l;
            sum_r += r * r;

            let m = 0.5 * (l + r);
            for band in &mut self.analyzers {
                band.feed(m);
            }
        }

        // Compute log10 once per block instead of 768k/s per sample
        for (i, band) in self.analyzers.iter().enumerate() {
            let db = 20.0 * (band.env + 1e-6).log10();
            let norm = ((db + 52.0) / 50.0).clamp(0.0, 1.0) as f32;
            self.spectrum[i] = self.spectrum[i] * 0.65 + norm * 0.35;
        }

        let inv_n = 1.0 / frames as f64;
        self.rms_l = self.rms_l * 0.45 + ((sum_l * inv_n).sqrt() as f32).clamp(0.0, 1.0) * 0.55;
        self.rms_r = self.rms_r * 0.45 + ((sum_r * inv_n).sqrt() as f32).clamp(0.0, 1.0) * 0.55;
        let bass_avg = (self.spectrum[0] + self.spectrum[1] + self.spectrum[2]) / 3.0;
        self.bass_energy = self.bass_energy * 0.5 + bass_avg * 0.5;
    }
}

pub struct TestSignalGenerator {
    sr: f64,
    sample_idx: u64,
    kick_phase: f64,
    lfsr: u32,
    pink_b: [f64; 3],
}

impl TestSignalGenerator {
    pub fn new(sample_rate: u32) -> Self {
        Self { sr: sample_rate as f64, sample_idx: 0, kick_phase: 0.0, lfsr: 0x1357_9BDF, pink_b: [0.0; 3] }
    }

    pub fn fill(&mut self, kind: TestSignalKind, out: &mut [f32]) {
        for frame in out.chunks_exact_mut(2) {
            let t = self.sample_idx as f64 / self.sr;
            self.sample_idx = self.sample_idx.wrapping_add(1);
            let (l, r) = match kind {
                TestSignalKind::BassGroove => {
                    let beat = (t * 2.0).fract();
                    if beat < 2.0 / self.sr {
                        self.kick_phase = 0.0;
                    }
                    let kick_freq = 48.0 + 70.0 * (-beat * 28.0).exp();
                    self.kick_phase += 2.0 * PI * kick_freq / self.sr;
                    let sub = self.kick_phase.sin() * (-beat * 7.5).exp() * 0.48;
                    let bass = (2.0 * PI * 55.0 * t).sin() * 0.22 + (2.0 * PI * 110.0 * t).sin() * 0.08;
                    let env = 0.55 + 0.45 * (PI * t).sin();
                    let pl = ((2.0 * PI * 220.0 * t).sin() * 0.09 + (2.0 * PI * 261.63 * t).sin() * 0.07) * env;
                    let pr = ((2.0 * PI * 220.7 * t).sin() * 0.09 + (2.0 * PI * 329.63 * t).sin() * 0.07) * env;
                    (sub + bass + pl, sub + bass + pr)
                }
                TestSignalKind::Sine60 => {
                    let s = (2.0 * PI * 60.0 * t).sin() * 0.42;
                    (s, s)
                }
                TestSignalKind::StereoCheck => {
                    let cyc = t % 4.5;
                    let tone = (2.0 * PI * 330.0 * t).sin() * 0.22 + (2.0 * PI * 65.0 * t).sin() * 0.20;
                    let pulse = 0.4 + 0.6 * (4.0 * PI * t).sin().abs();
                    if cyc < 1.5 { (tone * pulse, 0.0) }
                    else if cyc < 3.0 { (0.0, tone * pulse) }
                    else { (tone * pulse * 0.75, tone * pulse * 0.75) }
                }
                TestSignalKind::PinkNoise => {
                    self.lfsr ^= self.lfsr << 13;
                    self.lfsr ^= self.lfsr >> 17;
                    self.lfsr ^= self.lfsr << 5;
                    let w = (self.lfsr as i32 as f64 / i32::MAX as f64) * 0.28;
                    self.pink_b[0] = 0.99765 * self.pink_b[0] + w * 0.0990460;
                    self.pink_b[1] = 0.96300 * self.pink_b[1] + w * 0.2965164;
                    self.pink_b[2] = 0.57000 * self.pink_b[2] + w * 1.0526913;
                    let p = (self.pink_b[0] + self.pink_b[1] + self.pink_b[2] + w * 0.1848) * 0.25;
                    (p, p)
                }
            };
            frame[0] = l as f32;
            frame[1] = r as f32;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rms(s: &[f32]) -> f64 {
        (s.iter().map(|&x| (x as f64) * (x as f64)).sum::<f64>() / s.len() as f64).sqrt()
    }

    fn sine(freq: f64, amp: f64, frames: usize) -> Vec<f32> {
        (0..frames)
            .flat_map(|i| {
                let v = ((2.0 * PI * freq * i as f64 / INTERNAL_SAMPLE_RATE as f64).sin() * amp) as f32;
                [v, v]
            })
            .collect()
    }

    #[test]
    fn bass_boost_and_flat_mid() {
        let mut flat = DspSettings::default();
        flat.bass_boost_db = 0.0;
        flat.eq_bands_db = [0.0; 5];
        flat.stereo_width = 1.0;

        let mut boosted = flat.clone();
        boosted.bass_boost_db = 12.0;
        boosted.bass_freq_hz = 100.0;

        let mut d0 = DspProcessor::new(INTERNAL_SAMPLE_RATE, &flat);
        let mut d1 = DspProcessor::new(INTERNAL_SAMPLE_RATE, &boosted);

        let mut a0 = sine(40.0, 0.1, 4800);
        let mut a1 = a0.clone();
        d0.process_interleaved(&mut a0);
        d1.process_interleaved(&mut a1);
        let db = 20.0 * (rms(&a1[4800..]) / rms(&a0[4800..])).log10();
        assert!(db > 10.5 && db <= 12.5, "got {db:.2} dB");

        let mut m0 = sine(1000.0, 0.1, 4800);
        let mut m1 = m0.clone();
        d0.process_interleaved(&mut m0);
        d1.process_interleaved(&mut m1);
        let mdb = 20.0 * (rms(&m1[4800..]) / rms(&m0[4800..])).log10();
        assert!(mdb.abs() < 0.6, "got {mdb:.2} dB");
    }

    #[test]
    fn limiter_ceiling_safe() {
        let mut s = DspSettings::default();
        s.bass_boost_db = 15.0;
        s.eq_bands_db = [12.0, 0.0, 0.0, 0.0, 0.0];
        let mut dsp = DspProcessor::new(INTERNAL_SAMPLE_RATE, &s);
        let mut buf = sine(60.0, 0.85, 4800);
        dsp.process_interleaved(&mut buf);
        let peak = buf.iter().map(|x| x.abs()).fold(0.0f32, f32::max);
        assert!(peak <= 0.99 && buf.iter().all(|x| x.is_finite()));
    }

    #[test]
    fn test_signal_drives_spectrum() {
        let mut dsp = DspProcessor::new(INTERNAL_SAMPLE_RATE, &DspSettings::default());
        let mut sig_gen = TestSignalGenerator::new(INTERNAL_SAMPLE_RATE);
        let mut buf = vec![0.0f32; 4800 * 2];
        sig_gen.fill(TestSignalKind::BassGroove, &mut buf);
        dsp.process_interleaved(&mut buf);
        assert!(dsp.bass_energy > 0.05 && dsp.rms_l > 0.01 && dsp.rms_r > 0.01);
    }
}
