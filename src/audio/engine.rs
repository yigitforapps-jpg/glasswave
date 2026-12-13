use crate::audio::devices::enumerate_devices;
use crate::audio::dsp::{DspProcessor, INTERNAL_SAMPLE_RATE, SPECTRUM_BANDS, TestSignalGenerator};
use crate::config::{AppConfig, OutputDeviceConfig, SourceMode};
use ringbuf::{HeapCons, HeapProd, HeapRb, traits::*};
use serde::Serialize;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use wasapi::{
    AudioClient, DeviceEnumerator, Direction, SampleType, StreamMode, WaveFormat, initialize_mta,
};

const RING_BUFFER_FRAMES: usize = 9_600; // 200 ms max stereo @ 48 kHz
const MAX_DELAY_FRAMES: usize = 12_000; // 250 ms @ 48 kHz

#[derive(Debug, Clone, Serialize, Default)]
pub struct OutputRuntimeStatus {
    pub active: bool,
    pub state: String,
    pub message: String,
    pub rms: f32,
    pub buffer_ms: f32,
}

#[derive(Debug, Clone, Serialize)]
pub struct EngineTelemetry {
    pub running: bool,
    pub source_status: String,
    pub source_error: Option<String>,
    pub rms_l: f32,
    pub rms_r: f32,
    pub bass_energy: f32,
    pub spectrum: [f32; SPECTRUM_BANDS],
    pub output_statuses: HashMap<String, OutputRuntimeStatus>,
}

impl Default for EngineTelemetry {
    fn default() -> Self {
        Self {
            running: false,
            source_status: "Hazır".to_string(),
            source_error: None,
            rms_l: 0.0,
            rms_r: 0.0,
            bass_energy: 0.0,
            spectrum: [0.0; SPECTRUM_BANDS],
            output_statuses: HashMap::new(),
        }
    }
}

struct OutputSlot {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

struct SharedState {
    inner: Mutex<InnerShared>,
    producers: Mutex<HashMap<String, HeapProd<f32>>>,
}

struct InnerShared {
    config: AppConfig,
    default_render_id: Option<String>,
    telemetry: EngineTelemetry,
}

pub struct AudioEngine {
    shared: Arc<SharedState>,
    capture_stop: Arc<AtomicBool>,
    capture_handle: Option<JoinHandle<()>>,
    output_slots: HashMap<String, OutputSlot>,
}

impl Drop for AudioEngine {
    fn drop(&mut self) {
        self.stop_capture();
        self.stop_all_outputs();
    }
}

impl AudioEngine {
    pub fn new(initial_config: AppConfig) -> Self {
        let (_, _, default_render_id) = enumerate_devices();
        let shared = Arc::new(SharedState {
            inner: Mutex::new(InnerShared {
                config: initial_config,
                default_render_id,
                telemetry: EngineTelemetry::default(),
            }),
            producers: Mutex::new(HashMap::new()),
        });

        let mut engine = Self {
            shared,
            capture_stop: Arc::new(AtomicBool::new(false)),
            capture_handle: None,
            output_slots: HashMap::new(),
        };
        engine.reconcile();
        engine
    }

    pub fn update_config(&mut self, config: AppConfig) {
        let needs_capture_restart;
        {
            let mut guard = self.shared.inner.lock().unwrap();
            let old = &guard.config;
            needs_capture_restart = old.routing_active != config.routing_active
                || old.source_mode != config.source_mode
                || old.source_device_id != config.source_device_id;
            guard.config = config;
        }
        if needs_capture_restart {
            self.stop_capture();
        }
        self.reconcile();
    }

    pub fn refresh_default_device(&mut self) {
        let (_, _, default_render_id) = enumerate_devices();
        {
            let mut guard = self.shared.inner.lock().unwrap();
            guard.default_render_id = default_render_id;
        }
        self.reconcile();
    }

    pub fn telemetry(&self) -> EngineTelemetry {
        self.shared.inner.lock().unwrap().telemetry.clone()
    }

    pub fn reconcile(&mut self) {
        let (routing_active, source_mode, default_render_id, outputs_cfg) = {
            let guard = self.shared.inner.lock().unwrap();
            (
                guard.config.routing_active,
                guard.config.source_mode.clone(),
                guard.default_render_id.clone(),
                guard.config.outputs.clone(),
            )
        };

        if !routing_active {
            self.stop_capture();
            self.stop_all_outputs();
            let mut guard = self.shared.inner.lock().unwrap();
            guard.telemetry.running = false;
            guard.telemetry.source_status = "Duraklatıldı".to_string();
            guard.telemetry.source_error = None;
            guard.telemetry.rms_l = 0.0;
            guard.telemetry.rms_r = 0.0;
            guard.telemetry.bass_energy = 0.0;
            guard.telemetry.spectrum = [0.0; SPECTRUM_BANDS];
            guard.telemetry.output_statuses.clear();
            return;
        }

        let mut desired_ids: HashSet<String> = HashSet::new();
        let mut skipped_default_ids: Vec<String> = Vec::new();

        for (id, cfg) in &outputs_cfg {
            if !cfg.enabled {
                continue;
            }
            let is_default_in_sys_loopback = source_mode == SourceMode::SystemLoopback
                && default_render_id.as_deref() == Some(id.as_str())
                && !cfg.allow_default_mirror;

            if is_default_in_sys_loopback {
                skipped_default_ids.push(id.clone());
            } else {
                desired_ids.insert(id.clone());
            }
        }

        {
            let mut guard = self.shared.inner.lock().unwrap();
            guard.telemetry.running = true;
            for id in &skipped_default_ids {
                guard.telemetry.output_statuses.insert(
                    id.clone(),
                    OutputRuntimeStatus {
                        active: false,
                        state: "skipped_default".to_string(),
                        message: "Varsayılan çıkış (yankı koruması)".to_string(),
                        rms: 0.0,
                        buffer_ms: 0.0,
                    },
                );
            }
            let to_remove: Vec<String> = guard
                .telemetry
                .output_statuses
                .keys()
                .filter(|k| !desired_ids.contains(*k) && !skipped_default_ids.contains(*k))
                .cloned()
                .collect();
            for k in to_remove {
                guard.telemetry.output_statuses.remove(&k);
            }
        }

        // Remove outputs no longer desired
        let existing_ids: Vec<String> = self.output_slots.keys().cloned().collect();
        for id in existing_ids {
            if !desired_ids.contains(&id) {
                self.shared.producers.lock().unwrap().remove(&id);
                if let Some(mut slot) = self.output_slots.remove(&id) {
                    slot.stop.store(true, Ordering::SeqCst);
                    if let Some(h) = slot.handle.take() {
                        let _ = h.join();
                    }
                }
            }
        }

        // Spawn newly enabled outputs
        for id in desired_ids {
            if !self.output_slots.contains_key(&id) {
                let rb = HeapRb::<f32>::new(RING_BUFFER_FRAMES * 2);
                let (prod, cons) = rb.split();
                self.shared.producers.lock().unwrap().insert(id.clone(), prod);

                let stop = Arc::new(AtomicBool::new(false));
                let shared_clone = self.shared.clone();
                let id_clone = id.clone();
                let stop_clone = stop.clone();

                let handle = thread::Builder::new()
                    .name(format!(
                        "glasswave-out-{}",
                        id.chars().take(8).collect::<String>()
                    ))
                    .spawn(move || {
                        output_worker(id_clone, cons, stop_clone, shared_clone);
                    })
                    .ok();

                self.output_slots.insert(id, OutputSlot { stop, handle });
            }
        }

        if self.capture_handle.is_none() {
            self.start_capture();
        }
    }

    fn start_capture(&mut self) {
        self.capture_stop.store(false, Ordering::SeqCst);
        let stop = self.capture_stop.clone();
        let shared = self.shared.clone();
        self.capture_handle = thread::Builder::new()
            .name("glasswave-capture".to_string())
            .spawn(move || capture_worker(stop, shared))
            .ok();
    }

    fn stop_capture(&mut self) {
        self.capture_stop.store(true, Ordering::SeqCst);
        if let Some(h) = self.capture_handle.take() {
            let _ = h.join();
        }
    }

    fn stop_all_outputs(&mut self) {
        self.shared.producers.lock().unwrap().clear();
        let keys: Vec<String> = self.output_slots.keys().cloned().collect();
        for k in keys {
            if let Some(mut slot) = self.output_slots.remove(&k) {
                slot.stop.store(true, Ordering::SeqCst);
                if let Some(h) = slot.handle.take() {
                    let _ = h.join();
                }
            }
        }
    }
}

fn push_to_outputs(shared: &SharedState, stereo_samples: &[f32]) {
    if stereo_samples.is_empty() {
        return;
    }
    let mut map = shared.producers.lock().unwrap();
    for prod in map.values_mut() {
        let vacant = prod.vacant_len();
        if vacant >= stereo_samples.len() {
            let _ = prod.push_slice(stereo_samples);
        } else if vacant >= 2 {
            let aligned = (vacant / 2) * 2;
            let start = stereo_samples.len() - aligned;
            let _ = prod.push_slice(&stereo_samples[start..]);
        }
    }
}

fn update_capture_telemetry(shared: &SharedState, dsp: &DspProcessor) {
    let mut guard = shared.inner.lock().unwrap();
    guard.telemetry.rms_l = dsp.rms_l;
    guard.telemetry.rms_r = dsp.rms_r;
    guard.telemetry.bass_energy = dsp.bass_energy;
    guard.telemetry.spectrum = dsp.spectrum;
}

fn set_source_status(shared: &SharedState, status: &str, err: Option<String>) {
    let mut guard = shared.inner.lock().unwrap();
    guard.telemetry.source_status = status.to_string();
    guard.telemetry.source_error = err;
}

fn capture_worker(stop: Arc<AtomicBool>, shared: Arc<SharedState>) {
    let _ = initialize_mta();

    let initial_cfg = { shared.inner.lock().unwrap().config.clone() };
    let mut dsp = DspProcessor::new(INTERNAL_SAMPLE_RATE, &initial_cfg.dsp);

    while !stop.load(Ordering::Relaxed) {
        let cfg = { shared.inner.lock().unwrap().config.clone() };
        if !cfg.routing_active {
            break;
        }

        match cfg.source_mode {
            SourceMode::TestSignal => {
                set_source_status(&shared, "Dahili Ses / Bass Testi Aktif", None);
                let mut sig_gen = TestSignalGenerator::new(INTERNAL_SAMPLE_RATE);
                let mut buf = vec![0.0f32; 480 * 2]; // 10 ms frames
                let mut next_tick = Instant::now();

                while !stop.load(Ordering::Relaxed) {
                    let cur_cfg = { shared.inner.lock().unwrap().config.clone() };
                    if !cur_cfg.routing_active || cur_cfg.source_mode != SourceMode::TestSignal {
                        break;
                    }
                    dsp.update_settings(&cur_cfg.dsp);
                    sig_gen.fill(&cur_cfg.test_signal_kind, &mut buf);
                    dsp.process_interleaved(&mut buf);
                    update_capture_telemetry(&shared, &dsp);
                    push_to_outputs(&shared, &buf);

                    next_tick += Duration::from_millis(10);
                    let now = Instant::now();
                    if next_tick > now {
                        thread::sleep(next_tick - now);
                    } else {
                        next_tick = now;
                    }
                }
            }
            SourceMode::SystemLoopback => {
                run_wasapi_capture_loop(&stop, &shared, &mut dsp, CaptureKind::ProcessLoopback);
            }
            SourceMode::DeviceLoopback => {
                run_wasapi_capture_loop(
                    &stop,
                    &shared,
                    &mut dsp,
                    CaptureKind::DeviceLoopback(cfg.source_device_id.clone()),
                );
            }
            SourceMode::InputDevice => {
                run_wasapi_capture_loop(
                    &stop,
                    &shared,
                    &mut dsp,
                    CaptureKind::InputEndpoint(cfg.source_device_id.clone()),
                );
            }
        }

        if !stop.load(Ordering::Relaxed) {
            thread::sleep(Duration::from_millis(350));
        }
    }
}

enum CaptureKind {
    ProcessLoopback,
    DeviceLoopback(Option<String>),
    InputEndpoint(Option<String>),
}

fn open_capture_client(
    kind: &CaptureKind,
) -> Result<(AudioClient, WaveFormat, String, bool), String> {
    let desired = WaveFormat::new(
        32,
        32,
        SampleType::Float,
        INTERNAL_SAMPLE_RATE as usize,
        2,
        None,
    );

    match kind {
        CaptureKind::ProcessLoopback => {
            if let Ok(mut client) =
                AudioClient::new_application_loopback_client(std::process::id(), false)
            {
                let mode = StreamMode::EventsShared {
                    autoconvert: true,
                    buffer_duration_hns: 100_000,
                };
                if client
                    .initialize_client(&desired, Direction::Capture, mode, None)
                    .is_ok()
                {
                    return Ok((
                        client,
                        desired,
                        "Sistem Sesi (Geri Beslemesiz Loopback)".to_string(),
                        true,
                    ));
                }
            }
            let enumerator =
                DeviceEnumerator::new().map_err(|e| format!("Enumerator hatası: {e}"))?;
            let dev = enumerator
                .get_default_device(Direction::Render)
                .map_err(|e| format!("Varsayılan ses çıkışı bulunamadı: {e}"))?;
            let dev_name = dev
                .get_friendlyname()
                .unwrap_or_else(|_| "Varsayılan Çıkış".to_string());
            let (client, fmt) = init_standard_capture(&dev, &desired)?;
            Ok((
                client,
                fmt,
                format!("Sistem Sesi ({dev_name} Loopback)"),
                false,
            ))
        }
        CaptureKind::DeviceLoopback(id_opt) => {
            let enumerator =
                DeviceEnumerator::new().map_err(|e| format!("Enumerator hatası: {e}"))?;
            let dev = match id_opt {
                Some(id) => enumerator
                    .get_device(id)
                    .map_err(|e| format!("Kaynak cihaz açılamadı: {e}"))?,
                None => enumerator
                    .get_default_device(Direction::Render)
                    .map_err(|e| format!("Varsayılan çıkış bulunamadı: {e}"))?,
            };
            let dev_name = dev
                .get_friendlyname()
                .unwrap_or_else(|_| "Seçili Çıkış".to_string());
            let (client, fmt) = init_standard_capture(&dev, &desired)?;
            Ok((client, fmt, format!("Cihaz Loopback ({dev_name})"), false))
        }
        CaptureKind::InputEndpoint(id_opt) => {
            let enumerator =
                DeviceEnumerator::new().map_err(|e| format!("Enumerator hatası: {e}"))?;
            let dev = match id_opt {
                Some(id) => enumerator
                    .get_device(id)
                    .map_err(|e| format!("Giriş cihazı açılamadı: {e}"))?,
                None => enumerator
                    .get_default_device(Direction::Capture)
                    .map_err(|e| format!("Varsayılan mikrofon bulunamadı: {e}"))?,
            };
            let dev_name = dev
                .get_friendlyname()
                .unwrap_or_else(|_| "Ses Girişi".to_string());
            let (client, fmt) = init_standard_capture(&dev, &desired)?;
            Ok((client, fmt, format!("Harici Giriş ({dev_name})"), false))
        }
    }
}

fn init_standard_capture(
    dev: &wasapi::Device,
    desired: &WaveFormat,
) -> Result<(AudioClient, WaveFormat), String> {
    let mut client = dev.get_iaudioclient().map_err(|e| e.to_string())?;
    let (_, min_time) = client.get_device_period().unwrap_or((100_000, 100_000));
    let mode = StreamMode::EventsShared {
        autoconvert: true,
        buffer_duration_hns: min_time.max(100_000),
    };
    if client
        .initialize_client(desired, Direction::Capture, mode, None)
        .is_ok()
    {
        return Ok((client, desired.clone()));
    }

    // Fallback: re-activate and use device's native mix format
    let mut client2 = dev.get_iaudioclient().map_err(|e| e.to_string())?;
    let mix = client2.get_mixformat().map_err(|e| e.to_string())?;
    let mode2 = StreamMode::EventsShared {
        autoconvert: false,
        buffer_duration_hns: min_time.max(100_000),
    };
    if client2
        .initialize_client(&mix, Direction::Capture, mode2, None)
        .is_ok()
    {
        return Ok((client2, mix));
    }

    let mut client3 = dev.get_iaudioclient().map_err(|e| e.to_string())?;
    let mix3 = client3.get_mixformat().map_err(|e| e.to_string())?;
    let mode3 = StreamMode::PollingShared {
        autoconvert: false,
        buffer_duration_hns: min_time.max(100_000),
    };
    client3
        .initialize_client(&mix3, Direction::Capture, mode3, None)
        .map_err(|e| format!("Yakalama başlatılamadı: {e}"))?;
    Ok((client3, mix3))
}

fn run_wasapi_capture_loop(
    stop: &Arc<AtomicBool>,
    shared: &Arc<SharedState>,
    dsp: &mut DspProcessor,
    kind: CaptureKind,
) {
    let (client, fmt, status_label, is_process_loopback) = match open_capture_client(&kind) {
        Ok(res) => res,
        Err(err) => {
            set_source_status(shared, "Kaynak Hatası", Some(err));
            return;
        }
    };

    let h_event = match client.set_get_eventhandle() {
        Ok(h) => Some(h),
        Err(_) => None,
    };
    let capture_client = match client.get_audiocaptureclient() {
        Ok(c) => c,
        Err(e) => {
            set_source_status(shared, "Yakalama Hatası", Some(e.to_string()));
            return;
        }
    };

    if let Err(e) = client.start_stream() {
        set_source_status(shared, "Akış Başlatılamadı", Some(e.to_string()));
        return;
    }

    set_source_status(shared, &status_label, None);

    let in_rate = fmt.get_samplespersec();
    let in_ch = fmt.get_nchannels() as usize;
    let in_bits = fmt.get_bitspersample();
    let in_subfmt = fmt.get_subformat().unwrap_or(SampleType::Float);
    let block_align = fmt.get_blockalign() as usize;

    let mut raw_buf = vec![0u8; block_align.max(8) * 8192];
    let mut decoded_stereo = Vec::<f32>::with_capacity(8192 * 2);
    let mut resampled_stereo = Vec::<f32>::with_capacity(8192 * 2);
    let mut silence_chunk = vec![0.0f32; 480 * 2];
    let mut resample_pos: f64 = 0.0;
    let mut prev_l: f32 = 0.0;
    let mut prev_r: f32 = 0.0;
    let mut last_audio_push = Instant::now();

    let expected_mode = match &kind {
        CaptureKind::ProcessLoopback => SourceMode::SystemLoopback,
        CaptureKind::DeviceLoopback(_) => SourceMode::DeviceLoopback,
        CaptureKind::InputEndpoint(_) => SourceMode::InputDevice,
    };

    while !stop.load(Ordering::Relaxed) {
        let cur_cfg = { shared.inner.lock().unwrap().config.clone() };
        if !cur_cfg.routing_active || cur_cfg.source_mode != expected_mode {
            break;
        }
        dsp.update_settings(&cur_cfg.dsp);

        let mut got_audio = false;
        loop {
            let next_frames = match capture_client.get_next_packet_size() {
                Ok(Some(n)) => n as usize,
                Ok(None) => 0,
                Err(e) => {
                    let _ = client.stop_stream();
                    set_source_status(
                        shared,
                        "Kaynak Bağlantısı Kesildi",
                        Some(format!("Yeniden bağlanılıyor: {e}")),
                    );
                    return;
                }
            };

            if next_frames == 0 {
                break;
            }

            let needed_bytes = next_frames * block_align;
            if raw_buf.len() < needed_bytes {
                raw_buf.resize(needed_bytes, 0);
            }

            match capture_client.read_from_device(&mut raw_buf[..needed_bytes]) {
                Ok((frames_read, info)) => {
                    if frames_read > 0 {
                        got_audio = true;
                        let byte_len = frames_read as usize * block_align;
                        decoded_stereo.clear();
                        if info.flags.silent {
                            decoded_stereo.resize(frames_read as usize * 2, 0.0);
                        } else {
                            decode_to_stereo_f32(
                                &raw_buf[..byte_len],
                                frames_read as usize,
                                in_ch,
                                in_bits,
                                in_subfmt,
                                &mut decoded_stereo,
                            );
                        }

                        if in_rate == INTERNAL_SAMPLE_RATE {
                            dsp.process_interleaved(&mut decoded_stereo);
                            update_capture_telemetry(shared, dsp);
                            push_to_outputs(shared, &decoded_stereo);
                        } else {
                            resample_stereo(
                                &decoded_stereo,
                                in_rate,
                                INTERNAL_SAMPLE_RATE,
                                &mut resample_pos,
                                &mut prev_l,
                                &mut prev_r,
                                &mut resampled_stereo,
                            );
                            if !resampled_stereo.is_empty() {
                                dsp.process_interleaved(&mut resampled_stereo);
                                update_capture_telemetry(shared, dsp);
                                push_to_outputs(shared, &resampled_stereo);
                            }
                        }
                        last_audio_push = Instant::now();
                    }
                }
                Err(e) => {
                    let _ = client.stop_stream();
                    set_source_status(shared, "Yakalama Kesildi", Some(e.to_string()));
                    return;
                }
            }
        }

        // Keep outputs fed smoothly with silence if Windows loopback goes idle
        if !got_audio && last_audio_push.elapsed() >= Duration::from_millis(12) {
            silence_chunk.fill(0.0);
            dsp.process_interleaved(&mut silence_chunk);
            update_capture_telemetry(shared, dsp);
            push_to_outputs(shared, &silence_chunk);
            last_audio_push = Instant::now();
        }

        if let Some(ref ev) = h_event {
            let _ = ev.wait_for_event(if is_process_loopback { 15 } else { 20 });
        } else {
            thread::sleep(Duration::from_millis(5));
        }
    }

    let _ = client.stop_stream();
}

fn open_render_client(
    device_id: &str,
) -> Result<(AudioClient, WaveFormat, bool), String> {
    let enumerator = DeviceEnumerator::new().map_err(|e| format!("Enumerator hatası: {e}"))?;
    let dev = enumerator
        .get_device(device_id)
        .map_err(|e| format!("Cihaz bulunamadı: {e}"))?;

    let desired = WaveFormat::new(
        32,
        32,
        SampleType::Float,
        INTERNAL_SAMPLE_RATE as usize,
        2,
        None,
    );

    // 1. Try 48kHz stereo f32 event-driven with WASAPI autoconvert
    {
        let mut client = dev.get_iaudioclient().map_err(|e| e.to_string())?;
        let (_, min_time) = client.get_device_period().unwrap_or((100_000, 100_000));
        let mode = StreamMode::EventsShared {
            autoconvert: true,
            buffer_duration_hns: min_time.max(100_000),
        };
        if client
            .initialize_client(&desired, Direction::Render, mode, None)
            .is_ok()
        {
            return Ok((client, desired, true));
        }
    }

    // 2. Fallback: native mix format event-driven
    {
        let mut client = dev.get_iaudioclient().map_err(|e| e.to_string())?;
        let mix = client.get_mixformat().map_err(|e| e.to_string())?;
        let (_, min_time) = client.get_device_period().unwrap_or((100_000, 100_000));
        let mode = StreamMode::EventsShared {
            autoconvert: false,
            buffer_duration_hns: min_time.max(100_000),
        };
        if client
            .initialize_client(&mix, Direction::Render, mode, None)
            .is_ok()
        {
            return Ok((client, mix, true));
        }
    }

    // 3. Fallback: polling shared native mix format
    let mut client = dev.get_iaudioclient().map_err(|e| e.to_string())?;
    let mix = client.get_mixformat().map_err(|e| e.to_string())?;
    let (def_time, _) = client.get_device_period().unwrap_or((100_000, 100_000));
    let mode = StreamMode::PollingShared {
        autoconvert: false,
        buffer_duration_hns: def_time.max(200_000),
    };
    client
        .initialize_client(&mix, Direction::Render, mode, None)
        .map_err(|e| format!("Çıkış açılamadı: {e}"))?;
    Ok((client, mix, false))
}

fn set_output_status(
    shared: &SharedState,
    id: &str,
    active: bool,
    state: &str,
    message: String,
    rms: f32,
    buffer_ms: f32,
) {
    let mut guard = shared.inner.lock().unwrap();
    guard.telemetry.output_statuses.insert(
        id.to_string(),
        OutputRuntimeStatus {
            active,
            state: state.to_string(),
            message,
            rms,
            buffer_ms,
        },
    );
}

fn output_worker(
    device_id: String,
    mut cons: HeapCons<f32>,
    stop: Arc<AtomicBool>,
    shared: Arc<SharedState>,
) {
    let _ = initialize_mta();

    while !stop.load(Ordering::Relaxed) {
        set_output_status(
            &shared,
            &device_id,
            false,
            "connecting",
            "Bağlanıyor...".to_string(),
            0.0,
            0.0,
        );

        let (client, fmt, event_driven) = match open_render_client(&device_id) {
            Ok(v) => v,
            Err(err) => {
                set_output_status(&shared, &device_id, false, "error", err, 0.0, 0.0);
                thread::sleep(Duration::from_millis(800));
                continue;
            }
        };

        let h_event = if event_driven {
            client.set_get_eventhandle().ok()
        } else {
            None
        };

        let render_client = match client.get_audiorenderclient() {
            Ok(rc) => rc,
            Err(e) => {
                set_output_status(&shared, &device_id, false, "error", e.to_string(), 0.0, 0.0);
                thread::sleep(Duration::from_millis(800));
                continue;
            }
        };

        let buf_frames = client.get_buffer_size().unwrap_or(480) as usize;
        // Flush any stale audio queued while device was initializing so latency starts near zero
        let _ = cons.skip(cons.occupied_len());
        if let Err(e) = client.start_stream() {
            set_output_status(&shared, &device_id, false, "error", e.to_string(), 0.0, 0.0);
            thread::sleep(Duration::from_millis(800));
            continue;
        }

        let out_rate = fmt.get_samplespersec();
        let out_ch = fmt.get_nchannels() as usize;
        let out_bits = fmt.get_bitspersample();
        let out_subfmt = fmt.get_subformat().unwrap_or(SampleType::Float);
        let block_align = fmt.get_blockalign() as usize;

        let status_msg = format!("{:.1} kHz • {} kanal • Senkron", out_rate as f32 / 1000.0, out_ch);
        set_output_status(&shared, &device_id, true, "streaming", status_msg.clone(), 0.0, 0.0);

        // Pre-allocated staging, delay, and encoding buffers
        let mut stage_in = VecDeque::<f32>::with_capacity(16384);
        let mut pull_tmp = vec![0.0f32; 4096];
        let mut delay_ring = vec![0.0f32; MAX_DELAY_FRAMES * 2];
        let mut delay_write: usize = 0;
        let mut out_stereo = Vec::<f32>::with_capacity(buf_frames * 2 + 64);
        let mut out_bytes = Vec::<u8>::with_capacity(buf_frames * block_align + 64);

        let mut frac_pos: f64 = 0.0;
        let mut prev_l: f32 = 0.0;
        let mut prev_r: f32 = 0.0;
        let mut smooth_vol: f32 = 1.0;
        let mut rms_smooth: f32 = 0.0;
        let mut last_telemetry = Instant::now();

        while !stop.load(Ordering::Relaxed) {
            let (out_cfg, target_buf_ms) = {
                let guard = shared.inner.lock().unwrap();
                let cfg = guard
                    .config
                    .outputs
                    .get(&device_id)
                    .cloned()
                    .unwrap_or_else(OutputDeviceConfig::default);
                (cfg, guard.config.buffer_ms)
            };

            let avail_out_frames = match client.get_available_space_in_frames() {
                Ok(n) => n as usize,
                Err(e) => {
                    set_output_status(&shared, &device_id, false, "error", format!("Kesildi: {e}"), 0.0, 0.0);
                    break;
                }
            };

            if avail_out_frames > 0 {
                // Drain ALL available samples from lock-free ring buffer so no hidden backlog accumulates
                loop {
                    let occ = cons.occupied_len();
                    if occ == 0 {
                        break;
                    }
                    let to_read = occ.min(pull_tmp.len());
                    let read = cons.pop_slice(&mut pull_tmp[..to_read]);
                    if read == 0 {
                        break;
                    }
                    stage_in.extend(&pull_tmp[..read]);
                }

                // Target buffered frames in stage_in (48 kHz)
                let target_frames = ((target_buf_ms.clamp(10.0, 120.0)) * 48.0) as f64;
                let max_frames = ((target_frames * 2.0) as usize).max(960);
                let staged_frames = stage_in.len() / 2;

                if staged_frames > max_frames {
                    let drop_frames = staged_frames - (target_frames as usize);
                    stage_in.drain(..drop_frames * 2);
                }

                // Gentle adaptive drift correction
                let err_frames = (stage_in.len() / 2) as f64 - target_frames;
                let drift_adj = 1.0 + (err_frames * 0.000012).clamp(-0.0025, 0.0025);
                let base_step = (INTERNAL_SAMPLE_RATE as f64) / (out_rate as f64);
                let step = base_step * drift_adj;

                out_stereo.clear();
                let target_gain = if out_cfg.muted {
                    0.0
                } else {
                    out_cfg.volume.clamp(0.0, 1.5)
                };
                let bal = out_cfg.balance.clamp(-1.0, 1.0);
                let bal_l = if bal > 0.0 { 1.0 - bal } else { 1.0 };
                let bal_r = if bal < 0.0 { 1.0 + bal } else { 1.0 };
                let delay_frames = ((out_cfg.delay_ms.clamp(0.0, 240.0)) * 48.0).round() as usize;

                let mut sum_sq = 0.0f32;
                for _ in 0..avail_out_frames {
                    while frac_pos >= 1.0 {
                        if stage_in.len() >= 2 {
                            let l = stage_in.pop_front().unwrap_or(0.0);
                            let r = stage_in.pop_front().unwrap_or(0.0);
                            delay_ring[delay_write * 2] = l;
                            delay_ring[delay_write * 2 + 1] = r;
                            delay_write = (delay_write + 1) % MAX_DELAY_FRAMES;

                            let read_idx = (delay_write + MAX_DELAY_FRAMES - 1 - delay_frames) % MAX_DELAY_FRAMES;
                            prev_l = delay_ring[read_idx * 2];
                            prev_r = delay_ring[read_idx * 2 + 1];
                        } else {
                            // Underrun silence fallback
                            prev_l *= 0.92;
                            prev_r *= 0.92;
                        }
                        frac_pos -= 1.0;
                    }

                    let (next_l, next_r) = if stage_in.len() >= 2 {
                        let read_idx = (delay_write + MAX_DELAY_FRAMES - delay_frames) % MAX_DELAY_FRAMES;
                        if delay_frames == 0 {
                            (stage_in[0], stage_in[1])
                        } else {
                            (delay_ring[read_idx * 2], delay_ring[read_idx * 2 + 1])
                        }
                    } else {
                        (prev_l, prev_r)
                    };

                    let t = frac_pos as f32;
                    let mut sl = prev_l + (next_l - prev_l) * t;
                    let mut sr = prev_r + (next_r - prev_r) * t;

                    smooth_vol += (target_gain - smooth_vol) * 0.008;
                    sl = (sl * smooth_vol * bal_l).clamp(-1.0, 1.0);
                    sr = (sr * smooth_vol * bal_r).clamp(-1.0, 1.0);

                    out_stereo.push(sl);
                    out_stereo.push(sr);
                    sum_sq += 0.5 * (sl * sl + sr * sr);

                    frac_pos += step;
                }

                let inst_rms = (sum_sq / (avail_out_frames as f32)).sqrt().clamp(0.0, 1.0);
                rms_smooth = rms_smooth * 0.5 + inst_rms * 0.5;

                encode_from_stereo_f32(
                    &out_stereo,
                    avail_out_frames,
                    out_ch,
                    out_bits,
                    out_subfmt,
                    &mut out_bytes,
                );

                if let Err(e) = render_client.write_to_device(&out_bytes, None) {
                    set_output_status(&shared, &device_id, false, "error", format!("Yazma hatası: {e}"), 0.0, 0.0);
                    break;
                }

                if last_telemetry.elapsed() >= Duration::from_millis(45) {
                    let cur_buf_ms = (stage_in.len() as f32 / 2.0) / 48.0;
                    set_output_status(
                        &shared,
                        &device_id,
                        true,
                        "streaming",
                        status_msg.clone(),
                        rms_smooth,
                        cur_buf_ms,
                    );
                    last_telemetry = Instant::now();
                }
            }

            if let Some(ref ev) = h_event {
                let _ = ev.wait_for_event(50);
            } else {
                thread::sleep(Duration::from_millis(5));
            }
        }

        let _ = client.stop_stream();
        if stop.load(Ordering::Relaxed) {
            break;
        }
        thread::sleep(Duration::from_millis(500));
    }
}

fn decode_to_stereo_f32(
    raw: &[u8],
    frames: usize,
    channels: usize,
    bits: u16,
    subfmt: SampleType,
    out: &mut Vec<f32>,
) {
    if channels == 0 || frames == 0 {
        return;
    }
    let bytes_per_sample = (bits as usize) / 8;
    if bytes_per_sample == 0 {
        return;
    }
    let frame_bytes = channels * bytes_per_sample;
    out.reserve(frames * 2);

    for f in 0..frames {
        let base = f * frame_bytes;
        if base + frame_bytes > raw.len() {
            break;
        }
        let read_ch = |ch: usize| -> f32 {
            let off = base + ch * bytes_per_sample;
            match (subfmt, bits) {
                (SampleType::Float, 32) => {
                    let arr: [u8; 4] = raw[off..off + 4].try_into().unwrap_or([0; 4]);
                    f32::from_le_bytes(arr)
                }
                (SampleType::Int, 16) => {
                    let arr: [u8; 2] = raw[off..off + 2].try_into().unwrap_or([0; 2]);
                    i16::from_le_bytes(arr) as f32 / 32768.0
                }
                (SampleType::Int, 32) => {
                    let arr: [u8; 4] = raw[off..off + 4].try_into().unwrap_or([0; 4]);
                    i32::from_le_bytes(arr) as f32 / 2147483648.0
                }
                (SampleType::Int, 24) => {
                    let b0 = raw[off] as i32;
                    let b1 = raw[off + 1] as i32;
                    let b2 = (raw[off + 2] as i8) as i32;
                    let val = (b2 << 16) | (b1 << 8) | b0;
                    val as f32 / 8388608.0
                }
                _ => 0.0,
            }
        };

        let l = read_ch(0);
        let r = if channels > 1 { read_ch(1) } else { l };
        out.push(l);
        out.push(r);
    }
}

fn resample_stereo(
    input: &[f32],
    in_rate: u32,
    out_rate: u32,
    pos: &mut f64,
    prev_l: &mut f32,
    prev_r: &mut f32,
    out: &mut Vec<f32>,
) {
    out.clear();
    let in_frames = input.len() / 2;
    if in_frames == 0 {
        return;
    }
    let step = (in_rate as f64) / (out_rate as f64);
    while *pos < in_frames as f64 {
        let idx = *pos as isize;
        let frac = (*pos - idx as f64) as f32;
        let (l0, r0) = if idx <= 0 {
            (*prev_l, *prev_r)
        } else {
            let i = (idx - 1) as usize;
            (input[i * 2], input[i * 2 + 1])
        };
        let i1 = (idx.max(0) as usize).min(in_frames - 1);
        let (l1, r1) = (input[i1 * 2], input[i1 * 2 + 1]);
        out.push(l0 + (l1 - l0) * frac);
        out.push(r0 + (r1 - r0) * frac);
        *pos += step;
    }
    *pos -= in_frames as f64;
    *prev_l = input[(in_frames - 1) * 2];
    *prev_r = input[(in_frames - 1) * 2 + 1];
}

fn encode_from_stereo_f32(
    stereo: &[f32],
    frames: usize,
    channels: usize,
    bits: u16,
    subfmt: SampleType,
    out_bytes: &mut Vec<u8>,
) {
    out_bytes.clear();
    let bytes_per_sample = (bits as usize) / 8;
    out_bytes.reserve(frames * channels * bytes_per_sample);

    for f in 0..frames {
        let l = stereo[f * 2];
        let r = stereo[f * 2 + 1];
        let mono = 0.5 * (l + r);

        for ch in 0..channels {
            let sample = match (channels, ch) {
                (1, _) => mono,
                (_, 0) => l,
                (_, 1) => r,
                (6 | 8, 2) => mono * 0.5, // Front center subtle blend
                (6 | 8, 3) => mono * 0.45, // LFE subtle blend
                _ => 0.0,
            }
            .clamp(-1.0, 1.0);

            match (subfmt, bits) {
                (SampleType::Float, 32) => {
                    out_bytes.extend_from_slice(&sample.to_le_bytes());
                }
                (SampleType::Int, 16) => {
                    let v = (sample * 32767.0).round() as i16;
                    out_bytes.extend_from_slice(&v.to_le_bytes());
                }
                (SampleType::Int, 32) => {
                    let v = (sample * 2147483647.0).round() as i32;
                    out_bytes.extend_from_slice(&v.to_le_bytes());
                }
                (SampleType::Int, 24) => {
                    let v = (sample * 8388607.0).round() as i32;
                    let bytes = v.to_le_bytes();
                    out_bytes.extend_from_slice(&bytes[0..3]);
                }
                _ => {
                    out_bytes.extend_from_slice(&0u32.to_le_bytes()[..bytes_per_sample.min(4)]);
                }
            }
        }
    }
}

