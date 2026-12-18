use std::collections::HashMap;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Media::Audio::{
    DEVICE_STATE_ACTIVE, IAudioSessionControl, IAudioSessionControl2, IAudioSessionManager2,
    IAudioSessionNotification, IAudioSessionNotification_Impl, IChannelAudioVolume,
    IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, eRender,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
};
use windows::Win32::System::Threading::{
    CreateEventW, OpenEventW, OpenProcess, PROCESS_SYNCHRONIZE, SetEvent,
    SYNCHRONIZATION_SYNCHRONIZE, WaitForMultipleObjects, WaitForSingleObject, INFINITE,
};
use windows::core::{GUID, HSTRING, Interface, PCWSTR, PWSTR, implement};

/// Dry-path attenuation factor (-120 dB: completely inaudible on physical speakers/headphones,
/// while Process Loopback captures full 32-bit float waveform at ~150 dB SNR).
pub const ISOLATION_ATTEN: f32 = 1e-6;
pub const ISOLATION_RECOVERY: f32 = 1.0 / ISOLATION_ATTEN;
/// Any raw captured sample above this while isolated indicates a momentary un-attenuated
/// session (e.g. brand-new tab ramping down) and is safely ducked to prevent loud pops.
/// Even 15 simultaneous full-scale isolated apps stay below 1.5e-5.
pub const ISOLATION_RAW_CEILING: f32 = 1.5e-5;

const GLASSWAVE_VOL_CTX: GUID = GUID::from_u128(0x61a5_5a0e_8f21_4c90_9b41_22a9_e7d1_0c42);
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn pwstr_to_string(p: PWSTR) -> String {
    if p.is_null() {
        return String::new();
    }
    unsafe {
        let s = p.to_string().unwrap_or_default();
        CoTaskMemFree(Some(p.0 as *const _));
        s
    }
}

fn clean_event_name(pid: u32) -> HSTRING {
    HSTRING::from(format!("Local\\GlassWaveCleanExit_{pid}"))
}

/// Scans all active render endpoints and restores any session whose `IChannelAudioVolume`
/// was left in GlassWave's micro-attenuated range `(0.0, 1e-4]` back to `1.0`.
pub fn restore_orphaned_sessions() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let Ok(en): windows::core::Result<IMMDeviceEnumerator> =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
        else {
            return;
        };
        let Ok(col) = en.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) else {
            return;
        };
        let count = col.GetCount().unwrap_or(0);
        for i in 0..count {
            if let Ok(dev) = col.Item(i) {
                restore_device_sessions(&dev, None);
            }
        }
    }
}

fn restore_device_sessions(dev: &IMMDevice, saved: Option<&HashMap<String, Vec<f32>>>) {
    unsafe {
        let Ok(mgr): windows::core::Result<IAudioSessionManager2> =
            dev.Activate(CLSCTX_ALL, None)
        else {
            return;
        };
        let Ok(s_enum) = mgr.GetSessionEnumerator() else {
            return;
        };
        let count = s_enum.GetCount().unwrap_or(0);
        for i in 0..count {
            let Ok(ctl) = s_enum.GetSession(i) else { continue };
            let Ok(ctl2): windows::core::Result<IAudioSessionControl2> = ctl.cast() else {
                continue;
            };
            let inst_id = ctl2.GetSessionInstanceIdentifier().map(pwstr_to_string).unwrap_or_default();
            let Ok(cav): windows::core::Result<IChannelAudioVolume> = ctl.cast() else {
                continue;
            };
            let ch = cav.GetChannelCount().unwrap_or(0) as usize;
            if ch == 0 || ch > 32 {
                continue;
            }
            let mut cur = vec![1.0f32; ch];
            if cav.GetAllVolumes(&mut cur).is_err() {
                continue;
            }
            if let Some(orig) = saved.and_then(|m| m.get(&inst_id)) {
                if orig.len() == ch {
                    let _ = cav.SetAllVolumes(orig, &GLASSWAVE_VOL_CTX);
                    continue;
                }
            }
            // Fallback: restore any channel stuck in our micro-attenuated band
            if cur.iter().any(|&v| v > 0.0 && v <= 1e-4) {
                let restored: Vec<f32> = cur
                    .iter()
                    .map(|&v| if v > 0.0 && v <= 1e-4 { (v / ISOLATION_ATTEN).clamp(0.0, 1.0) } else { v })
                    .collect();
                let _ = cav.SetAllVolumes(&restored, &GLASSWAVE_VOL_CTX);
            }
        }
    }
}

fn attenuate_session(
    ctl: &IAudioSessionControl,
    self_pid: u32,
    saved: &mut HashMap<String, Vec<f32>>,
) {
    unsafe {
        let Ok(ctl2): windows::core::Result<IAudioSessionControl2> = ctl.cast() else {
            return;
        };
        let pid = ctl2.GetProcessId().unwrap_or(0);
        if pid == self_pid {
            return;
        }
        let Ok(cav): windows::core::Result<IChannelAudioVolume> = ctl.cast() else {
            return;
        };
        let ch = cav.GetChannelCount().unwrap_or(0) as usize;
        if ch == 0 || ch > 32 {
            return;
        }
        let mut cur = vec![1.0f32; ch];
        if cav.GetAllVolumes(&mut cur).is_err() {
            return;
        }
        // Skip if already muted (all 0) or already micro-attenuated
        let max_v = cur.iter().copied().fold(0.0f32, f32::max);
        if max_v <= 1e-4 {
            return;
        }
        let inst_id = ctl2.GetSessionInstanceIdentifier().map(pwstr_to_string).unwrap_or_default();
        if !inst_id.is_empty() {
            saved.entry(inst_id).or_insert_with(|| cur.clone());
        }
        let att: Vec<f32> = cur.iter().map(|&v| v * ISOLATION_ATTEN).collect();
        let _ = cav.SetAllVolumes(&att, &GLASSWAVE_VOL_CTX);
    }
}

fn attenuate_all_sessions(
    mgr: &IAudioSessionManager2,
    self_pid: u32,
    saved: &mut HashMap<String, Vec<f32>>,
) {
    unsafe {
        let Ok(s_enum) = mgr.GetSessionEnumerator() else {
            return;
        };
        let count = s_enum.GetCount().unwrap_or(0);
        for i in 0..count {
            if let Ok(ctl) = s_enum.GetSession(i) {
                attenuate_session(&ctl, self_pid, saved);
            }
        }
    }
}

#[implement(IAudioSessionNotification)]
struct SessionWatcher {
    self_pid: u32,
    saved: Arc<Mutex<HashMap<String, Vec<f32>>>>,
}

impl IAudioSessionNotification_Impl for SessionWatcher_Impl {
    fn OnSessionCreated(&self, newsession: Option<&IAudioSessionControl>) -> windows::core::Result<()> {
        if let Some(ctl) = newsession {
            let mut guard = self.saved.lock().unwrap_or_else(|e| e.into_inner());
            attenuate_session(ctl, self.self_pid, &mut guard);
        }
        Ok(())
    }
}

/// Entry point when invoked as `glasswave.exe --restore-guard <parent_pid>`.
/// Sleeps at 0% CPU until either the parent exits cleanly (clean event) or terminates unexpectedly.
pub fn run_restore_guard(parent_pid: u32) {
    unsafe {
        let Ok(h_parent) = OpenProcess(PROCESS_SYNCHRONIZE, false, parent_pid) else {
            return;
        };
        let ev_name = clean_event_name(parent_pid);
        let h_clean = OpenEventW(SYNCHRONIZATION_SYNCHRONIZE, false, PCWSTR(ev_name.as_ptr())).ok();

        let unexpected_exit = if let Some(hc) = h_clean {
            let handles = [hc, h_parent];
            let res = WaitForMultipleObjects(&handles, false, INFINITE);
            let _ = CloseHandle(hc);
            res != WAIT_OBJECT_0 // index 0 = clean exit event; index 1 = parent died first
        } else {
            let _ = WaitForSingleObject(h_parent, INFINITE);
            true
        };

        let _ = CloseHandle(h_parent);
        if unexpected_exit {
            restore_orphaned_sessions();
        }
    }
}

struct IsoShared {
    target_device: Option<String>,
    active: bool,
}

pub struct SessionIsolator {
    shared: Arc<Mutex<IsoShared>>,
    stop: Arc<AtomicBool>,
    rescan_flag: Arc<AtomicBool>,
    guard_spawned: AtomicBool,
    clean_event: Mutex<HANDLE>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

unsafe impl Send for SessionIsolator {}
unsafe impl Sync for SessionIsolator {}

impl SessionIsolator {
    pub fn new() -> Self {
        let pid = std::process::id();
        let ev_name = clean_event_name(pid);
        let clean_event = unsafe {
            CreateEventW(None, true, false, PCWSTR(ev_name.as_ptr())).unwrap_or(HANDLE::default())
        };

        let shared = Arc::new(Mutex::new(IsoShared {
            target_device: None,
            active: false,
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let rescan_flag = Arc::new(AtomicBool::new(false));

        let s_clone = shared.clone();
        let stop_clone = stop.clone();
        let rescan_clone = rescan_flag.clone();
        let worker = thread::Builder::new()
            .name("gw-isolator".into())
            .spawn(move || isolator_loop(s_clone, stop_clone, rescan_clone))
            .ok();

        Self {
            shared,
            stop,
            rescan_flag,
            guard_spawned: AtomicBool::new(false),
            clean_event: Mutex::new(clean_event),
            worker: Mutex::new(worker),
        }
    }

    pub fn set_target(&self, device_id: Option<String>) {
        if device_id.is_some() && !self.guard_spawned.swap(true, Ordering::SeqCst) {
            self.spawn_restore_guard();
        }
        let mut g = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        if g.target_device != device_id {
            g.target_device = device_id;
            self.rescan_flag.store(true, Ordering::Release);
        }
    }

    pub fn trigger_rescan(&self) {
        self.rescan_flag.store(true, Ordering::Release);
    }

    pub fn is_active(&self) -> bool {
        self.shared.lock().unwrap_or_else(|e| e.into_inner()).active
    }

    fn spawn_restore_guard(&self) {
        use std::os::windows::process::CommandExt;
        if let Ok(exe) = std::env::current_exe() {
            let _ = Command::new(exe)
                .args(["--restore-guard", &std::process::id().to_string()])
                .creation_flags(CREATE_NO_WINDOW)
                .spawn();
        }
    }

    pub fn shutdown(&self) {
        self.set_target(None);
        self.stop.store(true, Ordering::SeqCst);
        if let Some(h) = self.worker.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = h.join();
        }
        let mut ev = self.clean_event.lock().unwrap_or_else(|e| e.into_inner());
        if !ev.is_invalid() {
            unsafe {
                let _ = SetEvent(*ev);
                let _ = CloseHandle(*ev);
            }
            *ev = HANDLE::default();
        }
    }
}

impl Drop for SessionIsolator {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn isolator_loop(
    shared: Arc<Mutex<IsoShared>>,
    stop: Arc<AtomicBool>,
    rescan_flag: Arc<AtomicBool>,
) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let self_pid = std::process::id();
    let saved = Arc::new(Mutex::new(HashMap::<String, Vec<f32>>::new()));

    let mut cur_id: Option<String> = None;
    let mut cur_dev: Option<IMMDevice> = None;
    let mut cur_mgr: Option<IAudioSessionManager2> = None;
    let mut cur_notif: Option<IAudioSessionNotification> = None;
    let mut ticks: u32 = 0;

    let detach = |dev: &mut Option<IMMDevice>,
                  mgr: &mut Option<IAudioSessionManager2>,
                  notif: &mut Option<IAudioSessionNotification>,
                  saved: &Arc<Mutex<HashMap<String, Vec<f32>>>>,
                  shared: &Arc<Mutex<IsoShared>>| {
        shared.lock().unwrap_or_else(|e| e.into_inner()).active = false;
        if let (Some(m), Some(n)) = (mgr.as_ref(), notif.as_ref()) {
            unsafe { let _ = m.UnregisterSessionNotification(n); }
        }
        *notif = None;
        *mgr = None;
        if let Some(d) = dev.take() {
            let map = saved.lock().unwrap_or_else(|e| e.into_inner());
            restore_device_sessions(&d, Some(&map));
        }
        saved.lock().unwrap_or_else(|e| e.into_inner()).clear();
    };

    while !stop.load(Ordering::Relaxed) {
        let desired = shared.lock().unwrap_or_else(|e| e.into_inner()).target_device.clone();

        if desired != cur_id {
            detach(&mut cur_dev, &mut cur_mgr, &mut cur_notif, &saved, &shared);
            cur_id = desired.clone();

            if let Some(ref dev_id) = desired {
                unsafe {
                    if let Ok(en) = CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL) {
                        let wide = HSTRING::from(dev_id.as_str());
                        if let Ok(dev) = en.GetDevice(PCWSTR(wide.as_ptr())) {
                            if let Ok(mgr) = dev.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) {
                                {
                                    let mut map = saved.lock().unwrap_or_else(|e| e.into_inner());
                                    attenuate_all_sessions(&mgr, self_pid, &mut map);
                                }
                                let watcher: IAudioSessionNotification = SessionWatcher {
                                    self_pid,
                                    saved: saved.clone(),
                                }
                                .into();
                                let _ = mgr.RegisterSessionNotification(&watcher);
                                cur_dev = Some(dev);
                                cur_mgr = Some(mgr);
                                cur_notif = Some(watcher);
                                shared.lock().unwrap_or_else(|e| e.into_inner()).active = true;
                            }
                        }
                    }
                }
            }
            ticks = 0;
        }

        let need_scan = rescan_flag.swap(false, Ordering::AcqRel) || ticks % 12 == 0;
        if need_scan {
            if let Some(ref mgr) = cur_mgr {
                let mut map = saved.lock().unwrap_or_else(|e| e.into_inner());
                attenuate_all_sessions(mgr, self_pid, &mut map);
            }
        }
        ticks = ticks.wrapping_add(1);
        thread::sleep(Duration::from_millis(20));
    }

    detach(&mut cur_dev, &mut cur_mgr, &mut cur_notif, &saved, &shared);
}
