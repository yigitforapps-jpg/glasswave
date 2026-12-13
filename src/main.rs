#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod config;

use audio::devices::enumerate_devices;
use audio::engine::AudioEngine;
use config::AppConfig;
use serde::{Deserialize, Serialize};
use std::process::Command;
use std::thread;
use std::time::Duration;
use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::window::{Icon, WindowBuilder};
use wasapi::{DeviceEnumerator, DeviceEventCallbacks, initialize_mta, initialize_sta};
use window_vibrancy::{apply_acrylic, apply_mica};
use wry::WebViewBuilder;

const INDEX_HTML: &str = include_str!("../ui/index.html");
const STYLES_CSS: &str = include_str!("../ui/styles.css");
const APP_JS: &str = include_str!("../ui/app.js");
const WINDOW_ICON_RGBA: &[u8] = include_bytes!("../assets/glasswave_64.rgba");

#[derive(Debug)]
enum UserEvent {
    Ipc(String),
    TelemetryTick,
    DevicesChanged,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
enum IpcRequest {
    Init,
    SetConfig { config: AppConfig },
    RefreshDevices,
    OpenSoundSettings,
    WindowMinimize,
    WindowToggleMaximize,
    WindowClose,
    WindowDrag,
}

#[derive(Serialize)]
struct FullStateSnapshot {
    config: AppConfig,
    render_devices: Vec<audio::devices::AudioDeviceInfo>,
    capture_devices: Vec<audio::devices::AudioDeviceInfo>,
    default_render_id: Option<String>,
    telemetry: audio::engine::EngineTelemetry,
}

fn build_snapshot(config: &AppConfig, engine: &AudioEngine) -> FullStateSnapshot {
    let (render_devices, capture_devices, default_render_id) = enumerate_devices();
    FullStateSnapshot {
        config: config.clone(),
        render_devices,
        capture_devices,
        default_render_id,
        telemetry: engine.telemetry(),
    }
}

fn build_full_html() -> String {
    INDEX_HTML
        .replace(
            r#"<link rel="stylesheet" href="auramix://localhost/styles.css" />"#,
            &format!("<style>\n{STYLES_CSS}\n</style>"),
        )
        .replace(
            r#"<script src="auramix://localhost/app.js"></script>"#,
            &format!("<script>\n{APP_JS}\n</script>"),
        )
}

fn main() {
    // WebView2 and tao require COM STA on the UI thread
    let _ = initialize_sta();

    let mut config = AppConfig::load();
    let mut engine = AudioEngine::new(config.clone());

    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy_ipc = event_loop.create_proxy();
    let proxy_tick = event_loop.create_proxy();
    let proxy_dev = event_loop.create_proxy();

    let app_icon = Icon::from_rgba(WINDOW_ICON_RGBA.to_vec(), 64, 64).ok();

    let window = WindowBuilder::new()
        .with_title("GlassWave • Çoklu Çıkış Ses Stüdyosu")
        .with_window_icon(app_icon)
        .with_inner_size(LogicalSize::new(1200.0, 800.0))
        .with_min_inner_size(LogicalSize::new(920.0, 620.0))
        .with_decorations(false)
        .with_transparent(true)
        .build(&event_loop)
        .expect("Pencere oluşturulamadı");

    if apply_acrylic(&window, Some((10, 14, 24, 175))).is_err() {
        let _ = apply_mica(&window, Some(true));
    }

    let full_html = build_full_html();
    let webview = WebViewBuilder::new()
        .with_transparent(true)
        .with_html(full_html)
        .with_ipc_handler(move |req| {
            let _ = proxy_ipc.send_event(UserEvent::Ipc(req.body().to_string()));
        })
        .build(&window)
        .expect("WebView2 başlatılamadı");

    // 30 fps telemetry ticker
    thread::spawn(move || {
        loop {
            thread::sleep(Duration::from_millis(33));
            if proxy_tick.send_event(UserEvent::TelemetryTick).is_err() {
                break;
            }
        }
    });

    // Hot-plug device watcher
    thread::spawn(move || {
        let _ = initialize_mta();
        let Ok(enumerator) = DeviceEnumerator::new() else {
            return;
        };
        let mut callbacks = DeviceEventCallbacks::new();
        let p1 = proxy_dev.clone();
        callbacks.set_device_added_callback(move |_| {
            let _ = p1.send_event(UserEvent::DevicesChanged);
        });
        let p2 = proxy_dev.clone();
        callbacks.set_device_removed_callback(move |_| {
            let _ = p2.send_event(UserEvent::DevicesChanged);
        });
        let p3 = proxy_dev.clone();
        callbacks.set_device_state_callback(move |_, _| {
            let _ = p3.send_event(UserEvent::DevicesChanged);
        });
        let p4 = proxy_dev;
        callbacks.set_default_device_callback(move |_, _, _| {
            let _ = p4.send_event(UserEvent::DevicesChanged);
        });

        let _reg = enumerator.register_notification_callback(callbacks);
        loop {
            thread::sleep(Duration::from_secs(60));
        }
    });

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;

        match event {
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                config.save();
                *control_flow = ControlFlow::Exit;
            }
            Event::UserEvent(UserEvent::TelemetryTick) => {
                let telem = engine.telemetry();
                if let Ok(json) = serde_json::to_string(&telem) {
                    let js = format!("window.__onTelemetry && window.__onTelemetry({json});");
                    let _ = webview.evaluate_script(&js);
                }
            }
            Event::UserEvent(UserEvent::DevicesChanged) => {
                engine.refresh_default_device();
                let snap = build_snapshot(&config, &engine);
                if let Ok(json) = serde_json::to_string(&snap) {
                    let js = format!("window.__onState && window.__onState({json});");
                    let _ = webview.evaluate_script(&js);
                }
            }
            Event::UserEvent(UserEvent::Ipc(raw)) => {
                if let Ok(req) = serde_json::from_str::<IpcRequest>(&raw) {
                    match req {
                        IpcRequest::Init | IpcRequest::RefreshDevices => {
                            engine.refresh_default_device();
                            let snap = build_snapshot(&config, &engine);
                            if let Ok(json) = serde_json::to_string(&snap) {
                                let js = format!("window.__onState && window.__onState({json});");
                                let _ = webview.evaluate_script(&js);
                            }
                        }
                        IpcRequest::SetConfig { config: new_cfg } => {
                            config = new_cfg;
                            engine.update_config(config.clone());
                            config.save();
                        }
                        IpcRequest::OpenSoundSettings => {
                            let _ = Command::new("cmd")
                                .args(["/C", "start", "ms-settings:sound"])
                                .spawn();
                        }
                        IpcRequest::WindowMinimize => {
                            window.set_minimized(true);
                        }
                        IpcRequest::WindowToggleMaximize => {
                            window.set_maximized(!window.is_maximized());
                        }
                        IpcRequest::WindowClose => {
                            config.save();
                            *control_flow = ControlFlow::Exit;
                        }
                        IpcRequest::WindowDrag => {
                            let _ = window.drag_window();
                        }
                    }
                }
            }
            _ => {}
        }
    });
}
