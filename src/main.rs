#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod config;
mod dsp;
mod isolation;
mod ui;

use audio::AudioEngine;
use config::AppConfig;
use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, SW_RESTORE, SetForegroundWindow, ShowWindow,
};
use windows::core::{PCWSTR, w};

fn main() {
    // Zero-CPU crash/Task-Manager recovery guard mode:
    // glasswave.exe --restore-guard <parent_pid>
    let mut args = std::env::args().skip(1);
    if args.next().as_deref() == Some("--restore-guard") {
        if let Some(pid) = args.next().and_then(|s| s.parse::<u32>().ok()) {
            isolation::run_restore_guard(pid);
        }
        return;
    }

    // Prevent duplicate instances from conflicting on session isolation
    let _single_mutex = unsafe { CreateMutexW(None, true, w!("Local\\GlassWaveSingleInstance")) };
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        unsafe {
            if let Ok(hwnd) = FindWindowW(w!("GlassWavePureRustWnd"), PCWSTR::null()) {
                let _ = ShowWindow(hwnd, SW_RESTORE);
                let _ = SetForegroundWindow(hwnd);
            }
        }
        return;
    }

    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }

    // Recover any sessions left attenuated if a prior run lost power/BSOD
    isolation::restore_orphaned_sessions();

    // Ensure panic restores sessions immediately
    let prev_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        isolation::restore_orphaned_sessions();
        prev_hook(info);
    }));

    let config = AppConfig::load();
    let engine = AudioEngine::new(config.clone());
    ui::run_app(config, engine);
}
