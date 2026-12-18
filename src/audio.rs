use crate::config::{AppConfig, OutputDeviceConfig, SourceMode};
use crate::dsp::{DspProcessor, INTERNAL_SAMPLE_RATE, SPECTRUM_BANDS, TestSignalGenerator};
use crate::isolation::{ISOLATION_RAW_CEILING, ISOLATION_RECOVERY, SessionIsolator};
use std::cell::UnsafeCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::mem::size_of;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Media::Audio::*;
use windows::Win32::Media::KernelStreaming::WAVE_FORMAT_EXTENSIBLE;
use windows::Win32::Media::Multimedia::{KSDATAFORMAT_SUBTYPE_IEEE_FLOAT, WAVE_FORMAT_IEEE_FLOAT};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    IAgileObject, IAgileObject_Impl, STGM_READ,
};
use windows::Win32::System::Threading::{CreateEventW, SetEvent, WaitForSingleObject};
use windows::Win32::System::Variant::VT_BLOB;
use windows::Win32::UI::Shell::PropertiesSystem::PROPERTYKEY;
use windows::core::{HSTRING, Interface, PCWSTR, PROPVARIANT, PWSTR, implement};

const RING_CAP: usize = 16_384; // 8192 stereo frames (~170 ms @ 48 kHz)
const RING_MASK: usize = RING_CAP - 1;
const MAX_DELAY_FRAMES: usize = 12_000; // 250 ms @ 48 kHz

// ---------------- Lock-Free SPSC Ring Buffer ----------------

struct RingInner {
    buf: UnsafeCell<Box<[f32]>>,
    head: AtomicUsize,
    tail: AtomicUsize,
}
unsafe impl Sync for RingInner {}

struct RingProd(Arc<RingInner>);
struct RingCons(Arc<RingInner>);

fn ring_pair() -> (RingProd, RingCons) {
    let inner = Arc::new(RingInner {
        buf: UnsafeCell::new(vec![0.0f32; RING_CAP].into_boxed_slice()),
        head: AtomicUsize::new(0),
        tail: AtomicUsize::new(0),
    });
    (RingProd(inner.clone()), RingCons(inner))
}

impl RingProd {
    fn push_slice(&mut self, src: &[f32]) {
        let head = self.0.head.load(Ordering::Acquire);
        let tail = self.0.tail.load(Ordering::Relaxed);
        let aligned = ((RING_CAP - tail.wrapping_sub(head)) / 2) * 2;
        if aligned == 0 { return; }
        let slice = if src.len() <= aligned { src } else { &src[src.len() - aligned..] };
        let buf = unsafe { &mut *self.0.buf.get() };
        let start = tail & RING_MASK;
        let first = slice.len().min(RING_CAP - start);
        buf[start..start + first].copy_from_slice(&slice[..first]);
        if slice.len() > first { buf[..slice.len() - first].copy_from_slice(&slice[first..]); }
        self.0.tail.store(tail.wrapping_add(slice.len()), Ordering::Release);
    }
}

impl RingCons {
    fn pop_into(&mut self, dst: &mut [f32]) -> usize {
        let tail = self.0.tail.load(Ordering::Acquire);
        let head = self.0.head.load(Ordering::Relaxed);
        let avail = tail.wrapping_sub(head).min(dst.len());
        if avail == 0 { return 0; }
        let buf = unsafe { &*self.0.buf.get() };
        let start = head & RING_MASK;
        let first = avail.min(RING_CAP - start);
        dst[..first].copy_from_slice(&buf[start..start + first]);
        if avail > first { dst[first..avail].copy_from_slice(&buf[..avail - first]); }
        self.0.head.store(head.wrapping_add(avail), Ordering::Release);
        avail
    }
    fn clear(&mut self) {
        self.0.head.store(self.0.tail.load(Ordering::Acquire), Ordering::Release);
    }
}

// ---------------- Device Enumeration & Hot-Plug ----------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceKind { Virtual, Bluetooth, Usb, Aux, Tv, Laptop, Speaker }

impl DeviceKind {
    pub fn tag(self) -> &'static str {
        match self {
            Self::Virtual => "SNL", Self::Bluetooth => "BT", Self::Usb => "USB",
            Self::Aux => "AUX", Self::Tv => "TV", Self::Laptop => "PC", Self::Speaker => "HOP",
        }
    }
}

#[derive(Debug, Clone)]
pub struct AudioDeviceInfo {
    pub id: String,
    pub name: String,
    pub kind: DeviceKind,
    pub is_default: bool,
    pub is_virtual: bool,
    pub sample_rate: u32,
    pub channels: u16,
}

fn classify_device(name: &str) -> (DeviceKind, bool) {
    let l = name.to_lowercase();
    let has = |keys: &[&str]| keys.iter().any(|k| l.contains(k));
    if has(&["steam streaming", "vb-audio", "cable ", "voicemeeter", "virtual", "nahimic mirroring"]) {
        return (DeviceKind::Virtual, true);
    }
    // Check Bluetooth before TV so Sony/JBL/Bose BT headphones aren't misclassified as TV
    if has(&["bluetooth", "hands-free", "airpods", "buds", "jbl", "bose", "wh-1000", "wf-1000", "bt "]) {
        return (DeviceKind::Bluetooth, false);
    }
    if has(&["usb", "dac", "rampage", "hyperx", "logitech", "razer", "steelseries", "headset"]) {
        return (DeviceKind::Usb, false);
    }
    if has(&["hdmi", "displayport", "nvidia high definition", "amd high definition", "intel(r) display", "tv", "lg ", "samsung", "philips", "monitor"]) {
        return (DeviceKind::Tv, false);
    }
    if has(&["headphone", "kulakl", "aux", "line out"]) {
        return (DeviceKind::Aux, false);
    }
    if has(&["realtek", "conexant", "high definition audio", "smart sound"]) {
        return (DeviceKind::Laptop, false);
    }
    (DeviceKind::Speaker, false)
}

fn pwstr_free(p: PWSTR) -> String {
    if p.is_null() { return String::new(); }
    unsafe {
        let s = p.to_string().unwrap_or_default();
        CoTaskMemFree(Some(p.0 as *const _));
        s
    }
}

fn inspect_device(dev: &IMMDevice, default_id: Option<&str>) -> Option<AudioDeviceInfo> {
    unsafe {
        let id = pwstr_free(dev.GetId().ok()?);
        let name = dev.OpenPropertyStore(STGM_READ).ok()
            .and_then(|ps| ps.GetValue(&PKEY_Device_FriendlyName).ok())
            .map(|pv| pv.to_string()).filter(|s| !s.is_empty())
            .unwrap_or_else(|| "Ses Aygıtı".into());
        let (sample_rate, channels) = dev.Activate::<IAudioClient>(CLSCTX_ALL, None).ok()
            .and_then(|c| c.GetMixFormat().ok())
            .map(|ptr| { let wf = *ptr; CoTaskMemFree(Some(ptr as *const _)); (wf.nSamplesPerSec, wf.nChannels) })
            .unwrap_or((48_000, 2));
        let (kind, is_virtual) = classify_device(&name);
        Some(AudioDeviceInfo { is_default: default_id == Some(id.as_str()), id, name, kind, is_virtual, sample_rate, channels })
    }
}

pub fn enumerate_devices() -> (Vec<AudioDeviceInfo>, Vec<AudioDeviceInfo>, Option<String>) {
    unsafe {
        let Ok(en) = CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL) else {
            return (Vec::new(), Vec::new(), None);
        };
        let def_render = en.GetDefaultAudioEndpoint(eRender, eConsole)
            .or_else(|_| en.GetDefaultAudioEndpoint(eRender, eMultimedia)).ok()
            .and_then(|d| d.GetId().ok()).map(pwstr_free);
        let def_capture = en.GetDefaultAudioEndpoint(eCapture, eConsole).ok()
            .and_then(|d| d.GetId().ok()).map(pwstr_free);

        let collect = |flow, def: Option<&str>| -> Vec<AudioDeviceInfo> {
            let mut list = Vec::new();
            if let Ok(col) = en.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE) {
                for i in 0..col.GetCount().unwrap_or(0) {
                    if let Ok(dev) = col.Item(i) {
                        if let Some(info) = inspect_device(&dev, def) { list.push(info); }
                    }
                }
            }
            list.sort_by(|a, b| a.is_virtual.cmp(&b.is_virtual).then_with(|| b.is_default.cmp(&a.is_default)).then_with(|| a.name.cmp(&b.name)));
            list
        };
        (collect(eRender, def_render.as_deref()), collect(eCapture, def_capture.as_deref()), def_render)
    }
}

#[implement(IMMNotificationClient)]
struct DeviceNotifier { on_change: Box<dyn Fn() + Send + Sync> }

impl IMMNotificationClient_Impl for DeviceNotifier_Impl {
    fn OnDeviceStateChanged(&self, _: &PCWSTR, _: DEVICE_STATE) -> windows::core::Result<()> { (self.on_change)(); Ok(()) }
    fn OnDeviceAdded(&self, _: &PCWSTR) -> windows::core::Result<()> { (self.on_change)(); Ok(()) }
    fn OnDeviceRemoved(&self, _: &PCWSTR) -> windows::core::Result<()> { (self.on_change)(); Ok(()) }
    fn OnDefaultDeviceChanged(&self, _: EDataFlow, _: ERole, _: &PCWSTR) -> windows::core::Result<()> { (self.on_change)(); Ok(()) }
    fn OnPropertyValueChanged(&self, _: &PCWSTR, _: &PROPERTYKEY) -> windows::core::Result<()> { Ok(()) }
}

pub struct DeviceWatcher { stop: Arc<AtomicBool>, handle: Option<JoinHandle<()>> }

impl DeviceWatcher {
    pub fn start<F: Fn() + Send + Sync + 'static>(cb: F) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let sc = stop.clone();
        let handle = thread::Builder::new().name("gw-dev".into()).spawn(move || unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let Ok(en) = CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL) else { return };
            let client: IMMNotificationClient = DeviceNotifier { on_change: Box::new(cb) }.into();
            let _ = en.RegisterEndpointNotificationCallback(&client);
            while !sc.load(Ordering::Relaxed) { thread::sleep(Duration::from_millis(80)); }
            let _ = en.UnregisterEndpointNotificationCallback(&client);
        }).ok();
        Self { stop, handle }
    }
}

impl Drop for DeviceWatcher {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(h) = self.handle.take() { let _ = h.join(); }
    }
}

// ---------------- Audio Engine ----------------

#[derive(Debug, Clone, Default)]
pub struct OutputStatus {
    pub active: bool,
    pub message: String,
    pub rms: f32,
}

#[derive(Debug, Clone)]
pub struct EngineTelemetry {
    pub running: bool,
    pub isolated_default: bool,
    pub source_status: String,
    pub source_error: Option<String>,
    pub rms_l: f32,
    pub rms_r: f32,
    pub bass_energy: f32,
    pub spectrum: [f32; SPECTRUM_BANDS],
    pub output_statuses: HashMap<String, OutputStatus>,
}

impl Default for EngineTelemetry {
    fn default() -> Self {
        Self {
            running: false, isolated_default: false, source_status: "Hazır".into(), source_error: None,
            rms_l: 0.0, rms_r: 0.0, bass_energy: 0.0, spectrum: [0.0; SPECTRUM_BANDS], output_statuses: HashMap::new(),
        }
    }
}

struct SharedState {
    inner: Mutex<InnerShared>,
    producers: Mutex<HashMap<String, RingProd>>,
    cfg_ver: AtomicU64,
    isolator: SessionIsolator,
    process_loopback_ok: AtomicBool,
}

struct InnerShared {
    config: AppConfig,
    default_render_id: Option<String>,
    default_is_virtual: bool,
    telemetry: EngineTelemetry,
}

struct OutputSlot { stop: Arc<AtomicBool>, handle: Option<JoinHandle<()>> }

pub struct AudioEngine {
    shared: Arc<SharedState>,
    capture_stop: Arc<AtomicBool>,
    capture_handle: Option<JoinHandle<()>>,
    output_slots: HashMap<String, OutputSlot>,
}

impl AudioEngine {
    pub fn new(initial: AppConfig) -> Self {
        let (render, _, def_id) = enumerate_devices();
        let def_virt = def_id.as_deref().and_then(|id| render.iter().find(|d| d.id == id)).map(|d| d.is_virtual).unwrap_or(false);
        let shared = Arc::new(SharedState {
            inner: Mutex::new(InnerShared { config: initial, default_render_id: def_id, default_is_virtual: def_virt, telemetry: EngineTelemetry::default() }),
            producers: Mutex::new(HashMap::new()),
            cfg_ver: AtomicU64::new(1),
            isolator: SessionIsolator::new(),
            process_loopback_ok: AtomicBool::new(true),
        });
        let mut eng = Self { shared, capture_stop: Arc::new(AtomicBool::new(false)), capture_handle: None, output_slots: HashMap::new() };
        eng.reconcile();
        eng
    }

    pub fn update_config(&mut self, cfg: AppConfig) {
        let restart = {
            let mut g = self.shared.inner.lock().unwrap_or_else(|e| e.into_inner());
            let r = g.config.routing_active != cfg.routing_active || g.config.source_mode != cfg.source_mode || g.config.source_device_id != cfg.source_device_id;
            g.config = cfg;
            r
        };
        self.shared.cfg_ver.fetch_add(1, Ordering::Release);
        if restart { self.stop_capture(); }
        self.reconcile();
    }

    pub fn refresh_devices(&mut self) -> (Vec<AudioDeviceInfo>, Vec<AudioDeviceInfo>, Option<String>) {
        let (render, capture, def_id) = enumerate_devices();
        let def_virt = def_id.as_deref().and_then(|id| render.iter().find(|d| d.id == id)).map(|d| d.is_virtual).unwrap_or(false);
        let restart = {
            let mut g = self.shared.inner.lock().unwrap_or_else(|e| e.into_inner());
            let changed = g.default_render_id != def_id;
            g.default_render_id = def_id.clone();
            g.default_is_virtual = def_virt;
            changed && g.config.source_mode == SourceMode::DeviceLoopback && g.config.source_device_id.is_none()
        };
        self.shared.cfg_ver.fetch_add(1, Ordering::Release);
        if restart { self.stop_capture(); }
        self.reconcile();
        (render, capture, def_id)
    }

    pub fn telemetry(&self) -> EngineTelemetry {
        let mut t = self.shared.inner.lock().unwrap_or_else(|e| e.into_inner()).telemetry.clone();
        t.isolated_default = self.shared.isolator.is_active();
        t
    }

    pub fn shutdown(&mut self) {
        self.stop_capture();
        self.stop_all_outputs();
        self.shared.isolator.shutdown();
    }

    fn reconcile(&mut self) {
        let (active, mode, src_dev, def_id, def_virt, outputs_cfg) = {
            let g = self.shared.inner.lock().unwrap_or_else(|e| e.into_inner());
            (g.config.routing_active, g.config.source_mode, g.config.source_device_id.clone(), g.default_render_id.clone(), g.default_is_virtual, g.config.outputs.clone())
        };

        if !active {
            self.stop_capture();
            self.stop_all_outputs();
            self.shared.isolator.set_target(None);
            let mut g = self.shared.inner.lock().unwrap_or_else(|e| e.into_inner());
            g.telemetry = EngineTelemetry { source_status: "Duraklatıldı".into(), ..Default::default() };
            return;
        }

        let pl_ok = self.shared.process_loopback_ok.load(Ordering::Relaxed);
        let def_enabled = def_id.as_deref().and_then(|id| outputs_cfg.get(id)).map(|c| c.enabled).unwrap_or(false);
        // Zero-echo isolation: attenuate dry sessions (-120 dB) before starting output on default device
        let need_iso = mode == SourceMode::SystemLoopback && def_enabled && !def_virt && pl_ok;
        if need_iso { self.shared.isolator.set_target(def_id.clone()); }

        let lb_src = (mode == SourceMode::DeviceLoopback).then(|| src_dev.as_deref().or(def_id.as_deref())).flatten();
        let mut desired = HashSet::new();
        let mut blocked = Vec::new();
        for (id, cfg) in &outputs_cfg {
            if !cfg.enabled { continue; }
            if lb_src == Some(id.as_str()) {
                blocked.push((id.clone(), "Kaynak cihaz (yankı koruması)"));
            } else if mode == SourceMode::SystemLoopback && !pl_ok && def_id.as_deref() == Some(id.as_str()) {
                blocked.push((id.clone(), "Eski Windows (yankı koruması)"));
            } else {
                desired.insert(id.clone());
            }
        }

        {
            let mut g = self.shared.inner.lock().unwrap_or_else(|e| e.into_inner());
            g.telemetry.running = true;
            for (id, msg) in &blocked {
                g.telemetry.output_statuses.insert(id.clone(), OutputStatus { active: false, message: (*msg).into(), rms: 0.0 });
            }
            let bset: HashSet<&str> = blocked.iter().map(|(k, _)| k.as_str()).collect();
            g.telemetry.output_statuses.retain(|k, _| desired.contains(k) || bset.contains(k.as_str()));
        }

        // Stop removed outputs first, then release isolation if no longer needed
        let old_ids: Vec<String> = self.output_slots.keys().filter(|k| !desired.contains(*k)).cloned().collect();
        for id in old_ids {
            self.shared.producers.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
            if let Some(mut slot) = self.output_slots.remove(&id) {
                slot.stop.store(true, Ordering::SeqCst);
                if let Some(h) = slot.handle.take() { let _ = h.join(); }
            }
        }
        if !need_iso { self.shared.isolator.set_target(None); }

        for id in desired {
            if !self.output_slots.contains_key(&id) {
                let (prod, cons) = ring_pair();
                self.shared.producers.lock().unwrap_or_else(|e| e.into_inner()).insert(id.clone(), prod);
                let stop = Arc::new(AtomicBool::new(false));
                let (sc, sh, idc) = (stop.clone(), self.shared.clone(), id.clone());
                let handle = thread::Builder::new().name("gw-out".into()).spawn(move || output_worker(idc, cons, sc, sh)).ok();
                self.output_slots.insert(id, OutputSlot { stop, handle });
            }
        }

        if self.capture_handle.is_none() {
            self.capture_stop.store(false, Ordering::SeqCst);
            let (stop, sh) = (self.capture_stop.clone(), self.shared.clone());
            self.capture_handle = thread::Builder::new().name("gw-cap".into()).spawn(move || capture_worker(stop, sh)).ok();
        }
    }

    fn stop_capture(&mut self) {
        self.capture_stop.store(true, Ordering::SeqCst);
        if let Some(h) = self.capture_handle.take() { let _ = h.join(); }
    }

    fn stop_all_outputs(&mut self) {
        self.shared.producers.lock().unwrap_or_else(|e| e.into_inner()).clear();
        for (_, mut slot) in self.output_slots.drain() {
            slot.stop.store(true, Ordering::SeqCst);
            if let Some(h) = slot.handle.take() { let _ = h.join(); }
        }
    }
}

impl Drop for AudioEngine {
    fn drop(&mut self) { self.shutdown(); }
}

// ---------------- WASAPI Helpers ----------------

#[derive(Clone, Copy)]
struct StreamFormat { rate: u32, channels: usize, bits: u16, is_float: bool, block_align: usize }

fn parse_waveformat(ptr: *const WAVEFORMATEX) -> StreamFormat {
    unsafe {
        let wf = *ptr;
        let is_float = wf.wFormatTag as u32 == WAVE_FORMAT_IEEE_FLOAT
            || (wf.wFormatTag as u32 == WAVE_FORMAT_EXTENSIBLE
                && std::ptr::addr_of!((*(ptr as *const WAVEFORMATEXTENSIBLE)).SubFormat).read_unaligned() == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT);
        StreamFormat { rate: wf.nSamplesPerSec.max(8000), channels: wf.nChannels.max(1) as usize, bits: wf.wBitsPerSample, is_float, block_align: wf.nBlockAlign.max(1) as usize }
    }
}

fn desired_f32_48k() -> WAVEFORMATEX {
    WAVEFORMATEX { wFormatTag: WAVE_FORMAT_IEEE_FLOAT as u16, nChannels: 2, nSamplesPerSec: INTERNAL_SAMPLE_RATE, nAvgBytesPerSec: INTERNAL_SAMPLE_RATE * 8, nBlockAlign: 8, wBitsPerSample: 32, cbSize: 0 }
}

fn bind_event(client: &IAudioClient, enabled: bool) -> Option<HANDLE> {
    if !enabled { return None; }
    unsafe {
        let ev = CreateEventW(None, false, false, PCWSTR::null()).ok()?;
        if client.SetEventHandle(ev).is_ok() { Some(ev) } else { let _ = CloseHandle(ev); None }
    }
}

#[implement(IActivateAudioInterfaceCompletionHandler, IAgileObject)]
struct LoopbackHandler { ev: HANDLE, res: Mutex<Option<windows::core::Result<IAudioClient>>> }
impl IAgileObject_Impl for LoopbackHandler_Impl {}

impl IActivateAudioInterfaceCompletionHandler_Impl for LoopbackHandler_Impl {
    fn ActivateCompleted(&self, op: Option<&IActivateAudioInterfaceAsyncOperation>) -> windows::core::Result<()> {
        let out = unsafe {
            let Some(op) = op else { return Ok(()) };
            let (mut hr, mut unk) = (windows::core::HRESULT(0), None);
            op.GetActivateResult(&mut hr, &mut unk)?;
            hr.ok()?;
            unk.ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_FAIL))?.cast::<IAudioClient>()
        };
        *self.res.lock().unwrap_or_else(|e| e.into_inner()) = Some(out);
        unsafe { let _ = SetEvent(self.ev); }
        Ok(())
    }
}

fn open_process_loopback() -> Result<(IAudioClient, StreamFormat), String> {
    unsafe {
        let ev = CreateEventW(None, false, false, PCWSTR::null()).map_err(|e| e.to_string())?;
        let handler: IActivateAudioInterfaceCompletionHandler = LoopbackHandler { ev, res: Mutex::new(None) }.into();
        let mut params = AUDIOCLIENT_ACTIVATION_PARAMS {
            ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
            Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
                ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                    TargetProcessId: std::process::id(),
                    ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE,
                },
            },
        };
        #[repr(C)]
        struct PvBlob { vt: u16, _r: [u16; 3], cb: u32, ptr: *mut u8 }
        let pv = PvBlob { vt: VT_BLOB.0, _r: [0; 3], cb: size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32, ptr: (&mut params as *mut _ as *mut u8) };
        let op = ActivateAudioInterfaceAsync(VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK, &IAudioClient::IID, Some(&pv as *const PvBlob as *const PROPVARIANT), &handler);
        if let Err(e) = op { let _ = CloseHandle(ev); return Err(format!("Loopback: {e}")); }
        let _keep = op.unwrap();
        let waited = WaitForSingleObject(ev, 2500);
        let _ = CloseHandle(ev);
        if waited != WAIT_OBJECT_0 { return Err("Loopback zaman aşımı".into()); }

        let client = windows::core::AsImpl::as_impl(&handler).res.lock().unwrap_or_else(|e| e.into_inner()).take()
            .ok_or_else(|| "Loopback yanıt vermedi".to_string())?.map_err(|e| format!("Loopback: {e}"))?;
        let wf = desired_f32_48k();
        let flags = AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_EVENTCALLBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 100_000, 0, &wf, None).map_err(|e| format!("Initialize: {e}"))?;
        Ok((client, parse_waveformat(&wf)))
    }
}

/// Shared 3-tier WASAPI initializer used by both capture and render endpoints.
fn init_audio_client(dev: &IMMDevice, base_flags: u32) -> Result<(IAudioClient, StreamFormat, bool), String> {
    unsafe {
        let desired = desired_f32_48k();
        // 1. 48kHz stereo f32 event-driven + autoconvert
        if let Ok(c) = dev.Activate::<IAudioClient>(CLSCTX_ALL, None) {
            let (mut def_t, mut min_t) = (100_000i64, 100_000i64);
            let _ = c.GetDevicePeriod(Some(&mut def_t), Some(&mut min_t));
            let flags = base_flags | AUDCLNT_STREAMFLAGS_EVENTCALLBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
            if c.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, min_t.max(100_000), 0, &desired, None).is_ok() {
                return Ok((c, parse_waveformat(&desired), true));
            }
        }
        // 2. Native mix format event-driven
        if let Ok(c) = dev.Activate::<IAudioClient>(CLSCTX_ALL, None) {
            if let Ok(mix) = c.GetMixFormat() {
                let fmt = parse_waveformat(mix);
                let ok = c.Initialize(AUDCLNT_SHAREMODE_SHARED, base_flags | AUDCLNT_STREAMFLAGS_EVENTCALLBACK, 100_000, 0, mix, None).is_ok();
                CoTaskMemFree(Some(mix as *const _));
                if ok { return Ok((c, fmt, true)); }
            }
        }
        // 3. Native mix format polling
        let c = dev.Activate::<IAudioClient>(CLSCTX_ALL, None).map_err(|e| e.to_string())?;
        let mix = c.GetMixFormat().map_err(|e| e.to_string())?;
        let fmt = parse_waveformat(mix);
        let res = c.Initialize(AUDCLNT_SHAREMODE_SHARED, base_flags, 200_000, 0, mix, None);
        CoTaskMemFree(Some(mix as *const _));
        res.map_err(|e| format!("Aygıt açılamadı: {e}"))?;
        Ok((c, fmt, false))
    }
}

fn sleep_interruptible(stop: &AtomicBool, mut ms: u64) {
    while ms > 0 && !stop.load(Ordering::Relaxed) {
        let step = ms.min(20);
        thread::sleep(Duration::from_millis(step));
        ms -= step;
    }
}

// ---------------- Capture Worker ----------------

fn push_to_outputs(shared: &SharedState, stereo: &[f32]) {
    if stereo.is_empty() { return; }
    let mut map = shared.producers.lock().unwrap_or_else(|e| e.into_inner());
    for prod in map.values_mut() { prod.push_slice(stereo); }
}

fn set_source_status(shared: &SharedState, status: &str, err: Option<String>) {
    let mut g = shared.inner.lock().unwrap_or_else(|e| e.into_inner());
    g.telemetry.source_status = status.into();
    g.telemetry.source_error = err;
}

fn update_capture_telemetry(shared: &SharedState, dsp: &DspProcessor) {
    let mut g = shared.inner.lock().unwrap_or_else(|e| e.into_inner());
    g.telemetry.rms_l = dsp.rms_l;
    g.telemetry.rms_r = dsp.rms_r;
    g.telemetry.bass_energy = dsp.bass_energy;
    g.telemetry.spectrum = dsp.spectrum;
}

fn capture_worker(stop: Arc<AtomicBool>, shared: Arc<SharedState>) {
    unsafe { let _ = CoInitializeEx(None, COINIT_MULTITHREADED); }
    let mut ver = shared.cfg_ver.load(Ordering::Acquire);
    let mut cfg = shared.inner.lock().unwrap_or_else(|e| e.into_inner()).config.clone();
    let mut dsp = DspProcessor::new(INTERNAL_SAMPLE_RATE, &cfg.dsp);

    while !stop.load(Ordering::Relaxed) {
        let cv = shared.cfg_ver.load(Ordering::Acquire);
        if cv != ver { cfg = shared.inner.lock().unwrap_or_else(|e| e.into_inner()).config.clone(); ver = cv; }
        if !cfg.routing_active { break; }

        if cfg.source_mode == SourceMode::TestSignal {
            set_source_status(&shared, "Dahili Ses / Bass Testi Aktif", None);
            let mut sig_gen = TestSignalGenerator::new(INTERNAL_SAMPLE_RATE);
            let mut buf = vec![0.0f32; 480 * 2];
            let mut next = Instant::now();
            while !stop.load(Ordering::Relaxed) {
                let v = shared.cfg_ver.load(Ordering::Acquire);
                if v != ver {
                    cfg = shared.inner.lock().unwrap_or_else(|e| e.into_inner()).config.clone();
                    ver = v;
                    if !cfg.routing_active || cfg.source_mode != SourceMode::TestSignal { break; }
                    dsp.update_settings(&cfg.dsp);
                }
                sig_gen.fill(cfg.test_signal_kind, &mut buf);
                dsp.process_interleaved(&mut buf);
                update_capture_telemetry(&shared, &dsp);
                push_to_outputs(&shared, &buf);
                next += Duration::from_millis(10);
                let now = Instant::now();
                if next > now { thread::sleep(next - now); } else { next = now; }
            }
        } else {
            let mode = cfg.source_mode;
            run_wasapi_capture(&stop, &shared, &mut dsp, &mut cfg, &mut ver, mode);
        }
        sleep_interruptible(&stop, 300);
    }
}

fn open_capture_for_mode(shared: &SharedState, mode: SourceMode, src_id: Option<&str>) -> Result<(IAudioClient, StreamFormat, bool, &'static str, bool), String> {
    let get_dev = |flow, id_opt: Option<&str>| -> Result<IMMDevice, String> {
        unsafe {
            let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(|e| e.to_string())?;
            match id_opt {
                Some(id) => { let w = HSTRING::from(id); en.GetDevice(PCWSTR(w.as_ptr())).map_err(|e| format!("Aygıt açılamadı: {e}")) }
                None => en.GetDefaultAudioEndpoint(flow, eConsole).map_err(|e| format!("Varsayılan aygıt yok: {e}")),
            }
        }
    };
    match mode {
        SourceMode::SystemLoopback => match open_process_loopback() {
            Ok((c, fmt)) => { shared.process_loopback_ok.store(true, Ordering::Relaxed); Ok((c, fmt, true, "Sistem Sesi (Yankısız Process Loopback)", true)) }
            Err(_) => {
                shared.process_loopback_ok.store(false, Ordering::Relaxed);
                let (c, fmt, ev) = init_audio_client(&get_dev(eRender, None)?, AUDCLNT_STREAMFLAGS_LOOPBACK)?;
                Ok((c, fmt, ev, "Sistem Sesi (Standart Loopback)", false))
            }
        },
        SourceMode::DeviceLoopback => {
            let (c, fmt, ev) = init_audio_client(&get_dev(eRender, src_id)?, AUDCLNT_STREAMFLAGS_LOOPBACK)?;
            Ok((c, fmt, ev, "Cihaz Loopback Aktif", false))
        }
        SourceMode::InputDevice => {
            let (c, fmt, ev) = init_audio_client(&get_dev(eCapture, src_id)?, 0)?;
            Ok((c, fmt, ev, "Mikrofon / Hat Girişi Aktif", false))
        }
        SourceMode::TestSignal => unreachable!(),
    }
}

fn run_wasapi_capture(stop: &AtomicBool, shared: &SharedState, dsp: &mut DspProcessor, cfg: &mut AppConfig, ver: &mut u64, expected: SourceMode) {
    let (client, fmt, ev_mode, label, is_pl) = match open_capture_for_mode(shared, expected, cfg.source_device_id.as_deref()) {
        Ok(v) => v,
        Err(e) => { set_source_status(shared, "Kaynak Hatası", Some(e)); return; }
    };
    let h_event = bind_event(&client, ev_mode);
    let cap: IAudioCaptureClient = match unsafe { client.GetService() } {
        Ok(c) => c,
        Err(e) => { if let Some(ev) = h_event { unsafe { let _ = CloseHandle(ev); } } set_source_status(shared, "Yakalama Hatası", Some(e.to_string())); return; }
    };
    if let Err(e) = unsafe { client.Start() } {
        if let Some(ev) = h_event { unsafe { let _ = CloseHandle(ev); } }
        set_source_status(shared, "Akış Başlatılamadı", Some(e.to_string()));
        return;
    }
    set_source_status(shared, label, None);

    let (mut decoded, mut resampled, mut silence) = (Vec::with_capacity(8192), Vec::with_capacity(8192), vec![0.0f32; 960]);
    let (mut r_pos, mut prev_l, mut prev_r) = (0.0f64, 0.0f32, 0.0f32);
    let (mut last_push, mut iso_gain, mut iso_hold) = (Instant::now(), 1.0f32, 0usize);

    while !stop.load(Ordering::Relaxed) {
        let v = shared.cfg_ver.load(Ordering::Acquire);
        if v != *ver {
            *cfg = shared.inner.lock().unwrap_or_else(|e| e.into_inner()).config.clone();
            *ver = v;
            if !cfg.routing_active || cfg.source_mode != expected { break; }
            dsp.update_settings(&cfg.dsp);
        }

        let isolated = is_pl && shared.isolator.is_active();
        let mut got_audio = false;
        loop {
            let next_frames = match unsafe { cap.GetNextPacketSize() } {
                Ok(n) => n as usize,
                Err(e) => {
                    set_source_status(shared, "Kaynak Kesildi", Some(e.to_string()));
                    unsafe { let _ = client.Stop(); }
                    if let Some(ev) = h_event { unsafe { let _ = CloseHandle(ev); } }
                    return;
                }
            };
            if next_frames == 0 { break; }

            let (mut ptr, mut frames, mut flags) = (std::ptr::null_mut::<u8>(), 0u32, 0u32);
            if unsafe { cap.GetBuffer(&mut ptr, &mut frames, &mut flags, None, None) }.is_err() { break; }

            if frames > 0 {
                got_audio = true;
                let n = frames as usize;
                decoded.clear();
                if (flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32) != 0 || ptr.is_null() {
                    decoded.resize(n * 2, 0.0);
                } else {
                    decode_to_stereo_f32(unsafe { std::slice::from_raw_parts(ptr, n * fmt.block_align) }, n, fmt, &mut decoded);
                }

                // Zero-echo recovery gain + momentary un-attenuated session pop guard
                if isolated {
                    let raw_peak = decoded.iter().fold(0.0f32, |a, &x| a.max(x.abs()));
                    if raw_peak > ISOLATION_RAW_CEILING {
                        iso_gain = 0.0;
                        iso_hold = 1200; // hold ~25 ms while Windows finishes volume ramp
                        decoded.fill(0.0);
                        shared.isolator.trigger_rescan();
                    } else if iso_hold > 0 {
                        iso_hold = iso_hold.saturating_sub(n);
                        decoded.fill(0.0);
                    } else {
                        for fr in decoded.chunks_exact_mut(2) {
                            iso_gain += (ISOLATION_RECOVERY - iso_gain) * 0.03;
                            fr[0] *= iso_gain;
                            fr[1] *= iso_gain;
                        }
                    }
                } else {
                    iso_gain = 1.0;
                    iso_hold = 0;
                }

                let buf = if fmt.rate == INTERNAL_SAMPLE_RATE {
                    &mut decoded
                } else {
                    resample_stereo(&decoded, fmt.rate, INTERNAL_SAMPLE_RATE, &mut r_pos, &mut prev_l, &mut prev_r, &mut resampled);
                    &mut resampled
                };
                if !buf.is_empty() {
                    dsp.process_interleaved(buf);
                    update_capture_telemetry(shared, dsp);
                    push_to_outputs(shared, buf);
                }
                last_push = Instant::now();
            }
            let _ = unsafe { cap.ReleaseBuffer(frames) };
        }

        if !got_audio && last_push.elapsed() >= Duration::from_millis(40) {
            silence.fill(0.0);
            dsp.process_interleaved(&mut silence);
            update_capture_telemetry(shared, dsp);
            push_to_outputs(shared, &silence);
            last_push = Instant::now();
        }
        if let Some(ev) = h_event { unsafe { let _ = WaitForSingleObject(ev, 20); } } else { thread::sleep(Duration::from_millis(5)); }
    }
    unsafe { let _ = client.Stop(); }
    if let Some(ev) = h_event { unsafe { let _ = CloseHandle(ev); } }
}

// ---------------- Output Worker ----------------

fn set_output_status(shared: &SharedState, id: &str, active: bool, message: String, rms: f32) {
    shared.inner.lock().unwrap_or_else(|e| e.into_inner()).telemetry.output_statuses.insert(id.to_string(), OutputStatus { active, message, rms });
}

fn output_worker(device_id: String, mut cons: RingCons, stop: Arc<AtomicBool>, shared: Arc<SharedState>) {
    unsafe { let _ = CoInitializeEx(None, COINIT_MULTITHREADED); }

    while !stop.load(Ordering::Relaxed) {
        set_output_status(&shared, &device_id, false, "Bağlanıyor...".into(), 0.0);
        let opened = unsafe {
            CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
                .map_err(|e| e.to_string())
                .and_then(|en| {
                    let w = HSTRING::from(device_id.as_str());
                    en.GetDevice(PCWSTR(w.as_ptr())).map_err(|e| format!("Cihaz yok: {e}"))
                })
                .and_then(|dev| init_audio_client(&dev, 0))
        };
        let (client, fmt, ev_mode) = match opened {
            Ok(v) => v,
            Err(e) => { set_output_status(&shared, &device_id, false, e, 0.0); sleep_interruptible(&stop, 600); continue; }
        };
        let h_event = bind_event(&client, ev_mode);
        let render: IAudioRenderClient = match unsafe { client.GetService() } {
            Ok(r) => r,
            Err(e) => { if let Some(ev) = h_event { unsafe { let _ = CloseHandle(ev); } } set_output_status(&shared, &device_id, false, e.to_string(), 0.0); sleep_interruptible(&stop, 600); continue; }
        };
        let buf_frames = unsafe { client.GetBufferSize().unwrap_or(480) } as usize;
        cons.clear();
        if let Err(e) = unsafe { client.Start() } {
            if let Some(ev) = h_event { unsafe { let _ = CloseHandle(ev); } }
            set_output_status(&shared, &device_id, false, e.to_string(), 0.0);
            sleep_interruptible(&stop, 600);
            continue;
        }

        let (mut ver, mut out_cfg, mut target_buf_ms, mut is_def) = (0u64, OutputDeviceConfig::default(), 16.0f32, false);
        let (mut stage, mut tmp) = (VecDeque::<f32>::with_capacity(8192), vec![0.0f32; 4096]);
        let (mut delay_ring, mut delay_w) = (vec![0.0f32; MAX_DELAY_FRAMES * 2], 0usize);
        let mut out_stereo = Vec::<f32>::with_capacity(buf_frames * 2 + 64);
        let (mut frac_pos, mut prev_l, mut prev_r, mut smooth_vol, mut smooth_delay, mut rms_s) = (0.0f64, 0.0f32, 0.0f32, 1.0f32, 0.0f32, 0.0f32);
        let mut last_telem = Instant::now();

        while !stop.load(Ordering::Relaxed) {
            let v = shared.cfg_ver.load(Ordering::Acquire);
            if v != ver {
                let g = shared.inner.lock().unwrap_or_else(|e| e.into_inner());
                out_cfg = g.config.outputs.get(&device_id).copied().unwrap_or_default();
                target_buf_ms = g.config.buffer_ms;
                is_def = g.default_render_id.as_deref() == Some(device_id.as_str());
                ver = v;
            }

            let pad = match unsafe { client.GetCurrentPadding() } {
                Ok(p) => p as usize,
                Err(e) => { set_output_status(&shared, &device_id, false, format!("Kesildi: {e}"), 0.0); break; }
            };
            let avail = buf_frames.saturating_sub(pad);

            if avail > 0 {
                loop {
                    let n = cons.pop_into(&mut tmp);
                    if n == 0 { break; }
                    stage.extend(&tmp[..n]);
                }
                let target_f = (target_buf_ms.clamp(8.0, 100.0) * 48.0) as f64;
                let max_f = ((target_f * 2.0) as usize).max(720);
                if stage.len() / 2 > max_f { stage.drain(..(stage.len() / 2 - target_f as usize) * 2); }

                let drift = 1.0 + (((stage.len() / 2) as f64 - target_f) * 0.000014).clamp(-0.0025, 0.0025);
                let step = (INTERNAL_SAMPLE_RATE as f64 / fmt.rate as f64) * drift;
                let target_gain = if out_cfg.muted { 0.0 } else { out_cfg.volume.clamp(0.0, 1.5) };
                let target_delay = (out_cfg.delay_ms.clamp(0.0, 240.0) * 48.0).min((MAX_DELAY_FRAMES - 2) as f32);

                out_stereo.clear();
                let mut sum_sq = 0.0f32;
                for _ in 0..avail {
                    smooth_delay += (target_delay - smooth_delay) * 0.004;
                    let df = smooth_delay.round() as usize;
                    while frac_pos >= 1.0 {
                        let (l, r) = if stage.len() >= 2 { (stage.pop_front().unwrap_or(0.0), stage.pop_front().unwrap_or(0.0)) } else { (prev_l * 0.92, prev_r * 0.92) };
                        delay_ring[delay_w * 2] = l;
                        delay_ring[delay_w * 2 + 1] = r;
                        delay_w = (delay_w + 1) % MAX_DELAY_FRAMES;
                        let ri = (delay_w + MAX_DELAY_FRAMES - 1 - df) % MAX_DELAY_FRAMES;
                        prev_l = delay_ring[ri * 2];
                        prev_r = delay_ring[ri * 2 + 1];
                        frac_pos -= 1.0;
                    }
                    let (nl, nr) = if df == 0 {
                        if stage.len() >= 2 { (stage[0], stage[1]) } else { (prev_l, prev_r) }
                    } else {
                        let ri = (delay_w + MAX_DELAY_FRAMES - df) % MAX_DELAY_FRAMES;
                        (delay_ring[ri * 2], delay_ring[ri * 2 + 1])
                    };
                    let t = frac_pos as f32;
                    smooth_vol += (target_gain - smooth_vol) * 0.008;
                    let sl = ((prev_l + (nl - prev_l) * t) * smooth_vol).clamp(-1.0, 1.0);
                    let sr = ((prev_r + (nr - prev_r) * t) * smooth_vol).clamp(-1.0, 1.0);
                    out_stereo.push(sl);
                    out_stereo.push(sr);
                    sum_sq += 0.5 * (sl * sl + sr * sr);
                    frac_pos += step;
                }
                rms_s = rms_s * 0.5 + (sum_sq / avail as f32).sqrt().clamp(0.0, 1.0) * 0.5;

                let ok = unsafe {
                    render.GetBuffer(avail as u32).ok().map(|ptr| {
                        encode_from_stereo_f32(&out_stereo, avail, fmt, std::slice::from_raw_parts_mut(ptr, avail * fmt.block_align));
                        render.ReleaseBuffer(avail as u32, 0).is_ok()
                    }).unwrap_or(false)
                };
                if !ok { set_output_status(&shared, &device_id, false, "Yazma hatası".into(), 0.0); break; }

                if last_telem.elapsed() >= Duration::from_millis(60) {
                    let tag = if is_def && shared.isolator.is_active() { "Yankısız İzole" } else { "Senkron" };
                    set_output_status(&shared, &device_id, true, format!("{:.1} kHz • {}ch • {tag}", fmt.rate as f32 / 1000.0, fmt.channels), rms_s);
                    last_telem = Instant::now();
                }
            }
            if let Some(ev) = h_event { unsafe { let _ = WaitForSingleObject(ev, 25); } } else { thread::sleep(Duration::from_millis(4)); }
        }
        unsafe { let _ = client.Stop(); }
        if let Some(ev) = h_event { unsafe { let _ = CloseHandle(ev); } }
        sleep_interruptible(&stop, 400);
    }
}

// ---------------- PCM Decode / Downmix / Resample / Encode ----------------

fn decode_to_stereo_f32(raw: &[u8], frames: usize, fmt: StreamFormat, out: &mut Vec<f32>) {
    let bps = (fmt.bits as usize) / 8;
    if fmt.channels == 0 || bps == 0 { return; }
    let fb = fmt.channels * bps;
    out.reserve(frames * 2);
    for f in 0..frames {
        let base = f * fb;
        if base + fb > raw.len() { break; }
        let ch_val = |ch: usize| -> f32 {
            let o = base + ch * bps;
            match (fmt.is_float, fmt.bits) {
                (true, 32) => f32::from_le_bytes(raw[o..o + 4].try_into().unwrap_or([0; 4])),
                (false, 16) => i16::from_le_bytes(raw[o..o + 2].try_into().unwrap_or([0; 2])) as f32 / 32768.0,
                (false, 32) => i32::from_le_bytes(raw[o..o + 4].try_into().unwrap_or([0; 4])) as f32 / 2147483648.0,
                (false, 24) => ((((raw[o + 2] as i8 as i32) << 16) | ((raw[o + 1] as i32) << 8) | raw[o] as i32) as f32) / 8388608.0,
                _ => 0.0,
            }
        };
        let (mut l, mut r) = (ch_val(0), if fmt.channels > 1 { ch_val(1) } else { ch_val(0) });
        if fmt.channels >= 6 {
            let (c, lfe) = (ch_val(2) * 0.707, ch_val(3) * 0.5);
            l += c + lfe + ch_val(4) * 0.707;
            r += c + lfe + ch_val(5) * 0.707;
            if fmt.channels >= 8 { l += ch_val(6) * 0.5; r += ch_val(7) * 0.5; }
        }
        out.push(l);
        out.push(r);
    }
}

fn resample_stereo(input: &[f32], in_r: u32, out_r: u32, pos: &mut f64, prev_l: &mut f32, prev_r: &mut f32, out: &mut Vec<f32>) {
    out.clear();
    let n = input.len() / 2;
    if n == 0 { return; }
    let step = in_r as f64 / out_r as f64;
    while *pos < n as f64 {
        let idx = *pos as isize;
        let frac = (*pos - idx as f64) as f32;
        let (l0, r0) = if idx <= 0 { (*prev_l, *prev_r) } else { let i = (idx - 1) as usize; (input[i * 2], input[i * 2 + 1]) };
        let i1 = (idx.max(0) as usize).min(n - 1);
        out.push(l0 + (input[i1 * 2] - l0) * frac);
        out.push(r0 + (input[i1 * 2 + 1] - r0) * frac);
        *pos += step;
    }
    *pos -= n as f64;
    *prev_l = input[(n - 1) * 2];
    *prev_r = input[(n - 1) * 2 + 1];
}

fn encode_from_stereo_f32(stereo: &[f32], frames: usize, fmt: StreamFormat, dst: &mut [u8]) {
    let bps = (fmt.bits as usize) / 8;
    let mut off = 0;
    for f in 0..frames {
        let (l, r) = (stereo[f * 2], stereo[f * 2 + 1]);
        let mono = 0.5 * (l + r);
        for ch in 0..fmt.channels {
            let s = match (fmt.channels, ch) {
                (1, _) => mono, (_, 0) => l, (_, 1) => r, (6 | 8, 2) => mono * 0.5, (6 | 8, 3) => mono * 0.45, _ => 0.0,
            }.clamp(-1.0, 1.0);
            if off + bps > dst.len() { return; }
            match (fmt.is_float, fmt.bits) {
                (true, 32) => dst[off..off + 4].copy_from_slice(&s.to_le_bytes()),
                (false, 16) => dst[off..off + 2].copy_from_slice(&((s * 32767.0).round() as i16).to_le_bytes()),
                (false, 32) => dst[off..off + 4].copy_from_slice(&((s * 2147483647.0).round() as i32).to_le_bytes()),
                (false, 24) => dst[off..off + 3].copy_from_slice(&((s * 8388607.0).round() as i32).to_le_bytes()[..3]),
                _ => dst[off..off + bps].fill(0),
            }
            off += bps;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_buffer_wraparound_preserves_order() {
        let (mut p, mut c) = ring_pair();
        let mut out = vec![0.0f32; 1000];
        for r in 0..40 {
            let data: Vec<f32> = (0..1000).map(|i| (r * 1000 + i) as f32).collect();
            p.push_slice(&data);
            assert_eq!(c.pop_into(&mut out), 1000);
            assert_eq!(out, data);
        }
    }

    #[test]
    fn surround_51_downmix_preserves_center_and_lfe() {
        let raw: Vec<u8> = [0.0f32, 0.0, 0.5, 0.4, 0.0, 0.0].iter().flat_map(|s| s.to_le_bytes()).collect();
        let fmt = StreamFormat { rate: 48_000, channels: 6, bits: 32, is_float: true, block_align: 24 };
        let mut out = Vec::new();
        decode_to_stereo_f32(&raw, 1, fmt, &mut out);
        let exp = 0.5 * 0.707 + 0.4 * 0.5;
        assert!((out[0] - exp).abs() < 1e-4 && (out[1] - exp).abs() < 1e-4);
    }

    #[test]
    fn device_classification_handles_bt_and_virtual() {
        assert_eq!(classify_device("Sony WH-1000XM5 Stereo"), (DeviceKind::Bluetooth, false));
        assert_eq!(classify_device("Steam Streaming Speakers"), (DeviceKind::Virtual, true));
        assert_eq!(classify_device("LG TV (NVIDIA High Definition Audio)"), (DeviceKind::Tv, false));
        assert_eq!(classify_device("Speakers (Realtek(R) Audio)"), (DeviceKind::Laptop, false));
    }
}
