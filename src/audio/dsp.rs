use crate::config::{DspSettings, TestSignalKind};
use std::f64::consts::PI;

pub const INTERNAL_SAMPLE_RATE: u32 = 48_000;
pub const SPECTRUM_BANDS: usize = 16;

const EQ_FREQS: [f64; 5] = [60.0, 230.0, 910.0, 3600.0, 14000.0];
const SPECTRUM_CENTERS: [f64; SPECTRUM_BANDS] = [
    45.0, 68.0, 100.0, 145.0, 210.0, 310.0, 450.0, 660.0,
    960.0, 1400.0, 2100.0, 3100.0, 4600.0, 6800.0, 10000.0, 14500.0,
];

#[derive(Debug, Clone, Copy)]
struct BiquadCoeffs {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
}

impl Default for BiquadCoeffs {
    fn default() -> Self {
        Self {
            b0: 1.0,
            b1: 0.0,
            b2: 0.0,
            a1: 0.0,
            a2: 0.0,
        }
    }
}

#[derive(Debug, Clone, Default)]
struct StereoBiquad {
    coeffs: BiquadCoeffs,
    z1_l: f64,
    z2_l: f64,
    z1_r: f64,
    z2_r: f64,
}

impl StereoBiquad {
    #[inline]
    fn process(&mut self, l: f64, r: f64) -> (f64, f64) {
        let out_l = self.coeffs.b0 * l + self.z1_l;
        self.z1_l = self.coeffs.b1 * l - self.coeffs.a1 * out_l + self.z2_l;
        self.z2_l = self.coeffs.b2 * l - self.coeffs.a2 * out_l;

        let out_r = self.coeffs.b0 * r + self.z1_r;
        self.z1_r = self.coeffs.b1 * r - self.coeffs.a1 * out_r + self.z2_r;
        self.z2_r = self.coeffs.b2 * r - self.coeffs.a2 * out_r;

        // Flush tiny subnormals
        if self.z1_l.abs() < 1e-20 { self.z1_l = 0.0; }
        if self.z2_l.abs() < 1e-20 { self.z2_l = 0.0; }
        if self.z1_r.abs() < 1e-20 { self.z1_r = 0.0; }
        if self.z2_r.abs() < 1e-20 { self.z2_r = 0.0; }

        (out_l, out_r)
    }

    fn set_low_shelf(&mut self, sr: f64, freq: f64, gain_db: f64, slope: f64) {
        if gain_db.abs() < 0.01 {
            self.coeffs = BiquadCoeffs::default();
            return;
        }
        let a = 10f64.powf(gain_db / 40.0);
        let w0 = 2.0 * PI * (freq.clamp(20.0, sr * 0.45)) / sr;
        let cos_w0 = w0.cos();
        let sin_w0 = w0.sin();
        let alpha = sin_w0 / 2.0 * ((a + 1.0 / a) * (1.0 / slope - 1.0) + 2.0).max(0.001).sqrt();
        let two_sqrt_a_alpha = 2.0 * a.sqrt() * alpha;

        let b0 = a * ((a + 1.0) - (a - 1.0) * cos_w0 + two_sqrt_a_alpha);
        let b1 = 2.0 * a * ((a - 1.0) - (a + 1.0) * cos_w0);
        let b2 = a * ((a + 1.0) - (a - 1.0) * cos_w0 - two_sqrt_a_alpha);
        let a0 = (a + 1.0) + (a - 1.0) * cos_w0 + two_sqrt_a_alpha;
        let a1 = -2.0 * ((a - 1.0) + (a + 1.0) * cos_w0);
        let a2 = (a + 1.0) + (a - 1.0) * cos_w0 - two_sqrt_a_alpha;

        self.coeffs = BiquadCoeffs {
            b0: b0 / a0,
            b1: b1 / a0,
            b2: b2 / a0,
            a1: a1 / a0,
            a2: a2 / a0,
        };
    }

    fn set_high_shelf(&mut self, sr: f64, freq: f64, gain_db: f64, slope: f64) {
        if gain_db.abs() < 0.01 {
            self.coeffs = BiquadCoeffs::default();
            return;
        }
        let a = 10f64.powf(gain_db / 40.0);
        let w0 = 2.0 * PI * (freq.clamp(20.0, sr * 0.45)) / sr;
        let cos_w0 = w0.cos();
        let sin_w0 = w0.sin();
        let alpha = sin_w0 / 2.0 * ((a + 1.0 / a) * (1.0 / slope - 1.0) + 2.0).max(0.001).sqrt();
        let two_sqrt_a_alpha = 2.0 * a.sqrt() * alpha;

        let b0 = a * ((a + 1.0) + (a - 1.0) * cos_w0 + two_sqrt_a_alpha);
        let b1 = -2.0 * a * ((a - 1.0) + (a + 1.0) * cos_w0);
        let b2 = a * ((a + 1.0) + (a - 1.0) * cos_w0 - two_sqrt_a_alpha);
        let a0 = (a + 1.0) - (a - 1.0) * cos_w0 + two_sqrt_a_alpha;
        let a1 = 2.0 * ((a - 1.0) - (a + 1.0) * cos_w0);
        let a2 = (a + 1.0) - (a - 1.0) * cos_w0 - two_sqrt_a_alpha;

        self.coeffs = BiquadCoeffs {
            b0: b0 / a0,
            b1: b1 / a0,
            b2: b2 / a0,
            a1: a1 / a0,
            a2: a2 / a0,
        };
    }

    fn set_peaking(&mut self, sr: f64, freq: f64, gain_db: f64, q: f64) {
        if gain_db.abs() < 0.01 {
            self.coeffs = BiquadCoeffs::default();
            return;
        }
        let a = 10f64.powf(gain_db / 40.0);
        let w0 = 2.0 * PI * (freq.clamp(20.0, sr * 0.45)) / sr;
        let cos_w0 = w0.cos();
        let alpha = w0.sin() / (2.0 * q);

        let b0 = 1.0 + alpha * a;
        let b1 = -2.0 * cos_w0;
        let b2 = 1.0 - alpha * a;
        let a0 = 1.0 + alpha / a;
        let a1 = -2.0 * cos_w0;
        let a2 = 1.0 - alpha / a;

        self.coeffs = BiquadCoeffs {
            b0: b0 / a0,
            b1: b1 / a0,
            b2: b2 / a0,
            a1: a1 / a0,
            a2: a2 / a0,
        };
    }
}

/// Real-time 16-band spectrum analyzer using tuned resonant bandpass resonators
/// (constant-Q envelope followers, zero allocations on audio thread).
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
    fn feed(&mut self, x: f64) -> f64 {
        let y = self.b0 * x + self.z1;
        self.z1 = -self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        let mag = y.abs();
        if mag > self.env {
            self.env = self.env * 0.85 + mag * 0.15;
        } else {
            self.env *= 0.9992;
        }
        self.env
    }
}

pub struct DspProcessor {
    sample_rate: f64,
    bass_shelf: StereoBiquad,
    eq_filters: [StereoBiquad; 5],
    limiter_env: f64,
    current_master_gain: f64,
    analyzers: Vec<BandAnalyzer>,
    pub spectrum: [f32; SPECTRUM_BANDS],
    pub rms_l: f32,
    pub rms_r: f32,
    pub bass_energy: f32,
    last_settings: DspSettings,
}

impl DspProcessor {
    pub fn new(sample_rate: u32, initial: &DspSettings) -> Self {
        let sr = sample_rate as f64;
        let analyzers = SPECTRUM_CENTERS
            .iter()
            .map(|&f| BandAnalyzer::new(sr, f, 3.2))
            .collect();

        let mut proc = Self {
            sample_rate: sr,
            bass_shelf: StereoBiquad::default(),
            eq_filters: Default::default(),
            limiter_env: 1.0,
            current_master_gain: if initial.master_muted { 0.0 } else { initial.master_volume as f64 },
            analyzers,
            spectrum: [0.0; SPECTRUM_BANDS],
            rms_l: 0.0,
            rms_r: 0.0,
            bass_energy: 0.0,
            last_settings: initial.clone(),
        };
        proc.recompute_filters(initial);
        proc
    }

    pub fn update_settings(&mut self, settings: &DspSettings) {
        let changed_filters = (self.last_settings.bass_boost_db - settings.bass_boost_db).abs() > 0.01
            || (self.last_settings.bass_freq_hz - settings.bass_freq_hz).abs() > 0.5
            || self.last_settings.eq_bands_db != settings.eq_bands_db;

        if changed_filters {
            self.recompute_filters(settings);
        }
        self.last_settings = settings.clone();
    }

    fn recompute_filters(&mut self, settings: &DspSettings) {
        self.bass_shelf.set_low_shelf(
            self.sample_rate,
            settings.bass_freq_hz as f64,
            settings.bass_boost_db as f64,
            0.75,
        );

        for (i, &freq) in EQ_FREQS.iter().enumerate() {
            let gain = settings.eq_bands_db[i] as f64;
            match i {
                0 => self.eq_filters[i].set_low_shelf(self.sample_rate, freq, gain, 0.8),
                4 => self.eq_filters[i].set_high_shelf(self.sample_rate, freq, gain, 0.8),
                _ => self.eq_filters[i].set_peaking(self.sample_rate, freq, gain, 1.15),
            }
        }
    }

    /// Processes interleaved stereo f32 samples in-place.
    pub fn process_interleaved(&mut self, samples: &mut [f32]) {
        let target_gain = if self.last_settings.master_muted {
            0.0
        } else {
            self.last_settings.master_volume.clamp(0.0, 1.5) as f64
        };
        let width = self.last_settings.stereo_width.clamp(0.0, 2.0) as f64;
        let mono = self.last_settings.mono;
        let limiter_on = self.last_settings.limiter_enabled;

        let mut sum_sq_l = 0.0f64;
        let mut sum_sq_r = 0.0f64;
        let frames = samples.len() / 2;
        if frames == 0 {
            return;
        }

        for frame in samples.chunks_exact_mut(2) {
            // Smooth master volume to avoid zipper noise
            self.current_master_gain += (target_gain - self.current_master_gain) * 0.004;

            let mut l = frame[0] as f64;
            let mut r = frame[1] as f64;

            // Bass boost low-shelf
            (l, r) = self.bass_shelf.process(l, r);

            // 5-band EQ
            for filt in &mut self.eq_filters {
                (l, r) = filt.process(l, r);
            }

            // Mono or Stereo Width (Mid-Side)
            if mono {
                let m = 0.5 * (l + r);
                l = m;
                r = m;
            } else if (width - 1.0).abs() > 0.005 {
                let mid = 0.5 * (l + r);
                let side = 0.5 * (l - r) * width;
                l = mid + side;
                r = mid - side;
            }

            // Master gain
            l *= self.current_master_gain;
            r *= self.current_master_gain;

            // Soft limiter + ceiling protection
            if limiter_on {
                let peak = l.abs().max(r.abs());
                let threshold = 0.92;
                let desired_att = if peak > threshold {
                    threshold / peak
                } else {
                    1.0
                };
                if desired_att < self.limiter_env {
                    self.limiter_env = self.limiter_env * 0.25 + desired_att * 0.75;
                } else {
                    self.limiter_env = self.limiter_env * 0.9994 + desired_att * 0.0006;
                }
                l *= self.limiter_env;
                r *= self.limiter_env;

                // Smooth soft saturation at +/- 0.98
                l = (l * 1.02).tanh() * 0.98;
                r = (r * 1.02).tanh() * 0.98;
            } else {
                l = l.clamp(-1.0, 1.0);
                r = r.clamp(-1.0, 1.0);
            }

            frame[0] = l as f32;
            frame[1] = r as f32;

            sum_sq_l += l * l;
            sum_sq_r += r * r;

            let mono_mix = 0.5 * (l + r);
            for (idx, band) in self.analyzers.iter_mut().enumerate() {
                let env = band.feed(mono_mix);
                // Convert to pleasant 0..1 perceptual log scale
                let db = 20.0 * (env + 1e-6).log10();
                let norm = ((db + 52.0) / 50.0).clamp(0.0, 1.0);
                self.spectrum[idx] = self.spectrum[idx] * 0.85 + (norm as f32) * 0.15;
            }
        }

        let inv_n = 1.0 / (frames as f64);
        let inst_l = (sum_sq_l * inv_n).sqrt() as f32;
        let inst_r = (sum_sq_r * inv_n).sqrt() as f32;
        self.rms_l = self.rms_l * 0.45 + inst_l.clamp(0.0, 1.0) * 0.55;
        self.rms_r = self.rms_r * 0.45 + inst_r.clamp(0.0, 1.0) * 0.55;

        let bass_avg = (self.spectrum[0] + self.spectrum[1] + self.spectrum[2]) / 3.0;
        self.bass_energy = self.bass_energy * 0.5 + bass_avg * 0.5;
    }
}

pub struct TestSignalGenerator {
    sample_rate: f64,
    sample_idx: u64,
    lfsr: u32,
    pink_b: [f64; 3],
}

impl TestSignalGenerator {
    pub fn new(sample_rate: u32) -> Self {
        Self {
            sample_rate: sample_rate as f64,
            sample_idx: 0,
            lfsr: 0x1357_9BDF,
            pink_b: [0.0; 3],
        }
    }

    pub fn fill(&mut self, kind: &TestSignalKind, out_interleaved: &mut [f32]) {
        for frame in out_interleaved.chunks_exact_mut(2) {
            let t = (self.sample_idx as f64) / self.sample_rate;
            self.sample_idx = self.sample_idx.wrapping_add(1);

            let (l, r) = match kind {
                TestSignalKind::BassGroove => {
                    // Musical 120 BPM sub-bass + warm stereo chord pad
                    let beat_phase = (t * 2.0).fract();
                    let kick_env = (-beat_phase * 7.5).exp();
                    let kick_freq = 48.0 + 70.0 * (-beat_phase * 28.0).exp();
                    let sub = (2.0 * PI * kick_freq * t).sin() * kick_env * 0.48;

                    let bass_line = (2.0 * PI * 55.0 * t).sin() * 0.22
                        + (2.0 * PI * 110.0 * t).sin() * 0.08;

                    let pad_l = (2.0 * PI * 220.0 * t).sin() * 0.09
                        + (2.0 * PI * 261.63 * t).sin() * 0.07
                        + (2.0 * PI * 329.63 * t).sin() * 0.06;
                    let pad_r = (2.0 * PI * 220.7 * t).sin() * 0.09
                        + (2.0 * PI * 262.1 * t).sin() * 0.07
                        + (2.0 * PI * 392.0 * t).sin() * 0.06;

                    let chord_env = 0.55 + 0.45 * (2.0 * PI * 0.5 * t).sin();
                    (sub + bass_line + pad_l * chord_env, sub + bass_line + pad_r * chord_env)
                }
                TestSignalKind::Sine60 => {
                    let s = (2.0 * PI * 60.0 * t).sin() * 0.42;
                    (s, s)
                }
                TestSignalKind::StereoCheck => {
                    // Alternates Left (1.5s) -> Right (1.5s) -> Both (1.5s)
                    let cycle = t % 4.5;
                    let tone = (2.0 * PI * 330.0 * t).sin() * 0.22
                        + (2.0 * PI * 65.0 * t).sin() * 0.20;
                    let pulse = 0.4 + 0.6 * (2.0 * PI * 2.0 * t).sin().abs();
                    if cycle < 1.5 {
                        (tone * pulse, 0.0)
                    } else if cycle < 3.0 {
                        (0.0, tone * pulse)
                    } else {
                        (tone * pulse * 0.75, tone * pulse * 0.75)
                    }
                }
                TestSignalKind::PinkNoise => {
                    self.lfsr ^= self.lfsr << 13;
                    self.lfsr ^= self.lfsr >> 17;
                    self.lfsr ^= self.lfsr << 5;
                    let white = ((self.lfsr as i32) as f64 / (i32::MAX as f64)) * 0.28;
                    self.pink_b[0] = 0.99765 * self.pink_b[0] + white * 0.0990460;
                    self.pink_b[1] = 0.96300 * self.pink_b[1] + white * 0.2965164;
                    self.pink_b[2] = 0.57000 * self.pink_b[2] + white * 1.0526913;
                    let pink = (self.pink_b[0] + self.pink_b[1] + self.pink_b[2] + white * 0.1848) * 0.25;
                    (pink, pink)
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

    fn rms_of_interleaved(samples: &[f32]) -> f64 {
        let sum: f64 = samples.iter().map(|&s| (s as f64) * (s as f64)).sum();
        (sum / samples.len() as f64).sqrt()
    }

    fn gen_sine(freq: f64, amp: f64, frames: usize) -> Vec<f32> {
        let mut v = Vec::with_capacity(frames * 2);
        for i in 0..frames {
            let s = (2.0 * PI * freq * (i as f64) / (INTERNAL_SAMPLE_RATE as f64)).sin() * amp;
            v.push(s as f32);
            v.push(s as f32);
        }
        v
    }

    #[test]
    fn bass_boost_amplifies_low_freq_accurately() {
        let mut flat = DspSettings::default();
        flat.bass_boost_db = 0.0;
        flat.eq_bands_db = [0.0; 5];
        flat.stereo_width = 1.0;

        let mut boosted = flat.clone();
        boosted.bass_boost_db = 12.0;
        boosted.bass_freq_hz = 100.0;

        let mut dsp_flat = DspProcessor::new(INTERNAL_SAMPLE_RATE, &flat);
        let mut dsp_bass = DspProcessor::new(INTERNAL_SAMPLE_RATE, &boosted);

        let mut s_flat = gen_sine(50.0, 0.1, 4800);
        let mut s_bass = s_flat.clone();
        dsp_flat.process_interleaved(&mut s_flat);
        dsp_bass.process_interleaved(&mut s_bass);

        // Shelf at fc=100 Hz transitions smoothly (~10.1 dB at 50 Hz, ~11.5+ dB at 30 Hz)
        let rms_flat = rms_of_interleaved(&s_flat[4800..]);
        let rms_bass = rms_of_interleaved(&s_bass[4800..]);
        let gain_db = 20.0 * (rms_bass / rms_flat).log10();
        assert!(
            gain_db > 9.5 && gain_db <= 12.5,
            "Expected ~10 dB shelf boost at 50 Hz (fc=100 Hz), got {gain_db:.2} dB"
        );

        let mut sub_flat = gen_sine(30.0, 0.1, 4800);
        let mut sub_bass = sub_flat.clone();
        dsp_flat.process_interleaved(&mut sub_flat);
        dsp_bass.process_interleaved(&mut sub_bass);
        let sub_gain_db =
            20.0 * (rms_of_interleaved(&sub_bass[4800..]) / rms_of_interleaved(&sub_flat[4800..])).log10();
        assert!(
            sub_gain_db > 11.0 && sub_gain_db <= 12.5,
            "Expected ~11.5 dB deep-bass boost at 30 Hz, got {sub_gain_db:.2} dB"
        );

        // Verify 1 kHz mid remains nearly flat
        let mut m_flat = gen_sine(1000.0, 0.1, 4800);
        let mut m_bass = m_flat.clone();
        dsp_flat.process_interleaved(&mut m_flat);
        dsp_bass.process_interleaved(&mut m_bass);
        let mid_db = 20.0 * (rms_of_interleaved(&m_bass[4800..]) / rms_of_interleaved(&m_flat[4800..])).log10();
        assert!(mid_db.abs() < 0.6, "Expected flat 1 kHz, got {mid_db:.2} dB");
    }

    #[test]
    fn limiter_prevents_clipping_at_max_bass() {
        let mut s = DspSettings::default();
        s.bass_boost_db = 15.0;
        s.eq_bands_db = [12.0, 0.0, 0.0, 0.0, 0.0];
        s.limiter_enabled = true;

        let mut dsp = DspProcessor::new(INTERNAL_SAMPLE_RATE, &s);
        let mut audio = gen_sine(60.0, 0.85, 4800);
        dsp.process_interleaved(&mut audio);

        let peak = audio.iter().map(|x| x.abs()).fold(0.0f32, f32::max);
        assert!(peak <= 0.99, "Limiter peak exceeded safe ceiling: {peak}");
        assert!(audio.iter().all(|x| x.is_finite()));
    }

    #[test]
    fn test_signal_drives_bass_spectrum() {
        let mut dsp = DspProcessor::new(INTERNAL_SAMPLE_RATE, &DspSettings::default());
        let mut sig_gen = TestSignalGenerator::new(INTERNAL_SAMPLE_RATE);
        let mut buf = vec![0.0f32; 4800 * 2];
        sig_gen.fill(&TestSignalKind::BassGroove, &mut buf);
        dsp.process_interleaved(&mut buf);

        assert!(dsp.bass_energy > 0.05, "Expected active bass energy, got {}", dsp.bass_energy);
        assert!(dsp.rms_l > 0.01 && dsp.rms_r > 0.01);
    }
}

