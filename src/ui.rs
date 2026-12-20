use crate::audio::{AudioDeviceInfo, AudioEngine, DeviceWatcher, EngineTelemetry};
use crate::config::{AppConfig, PRESETS, SourceMode, TestSignalKind};
use std::collections::HashMap;
use std::f32::consts::PI;
use std::mem::size_of;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, w};

const WM_APP_DEVICES: u32 = WM_APP + 1;
const TIMER_TICK: usize = 1;
const TIMER_DEV: usize = 2;
const INIT_W: i32 = 1120;
const INIT_H: i32 = 740;
const MIN_W: i32 = 880;
const MIN_H: i32 = 580;

#[derive(Clone, Copy)]
struct Rect { x: f32, y: f32, w: f32, h: f32 }
impl Rect {
    const fn new(x: f32, y: f32, w: f32, h: f32) -> Self { Self { x, y, w, h } }
    fn contains(self, px: f32, py: f32) -> bool { px >= self.x && px <= self.x + self.w && py >= self.y && py <= self.y + self.h }
    fn d2d(self) -> D2D_RECT_F { D2D_RECT_F { left: self.x, top: self.y, right: self.x + self.w, bottom: self.y + self.h } }
    fn rr(self, r: f32) -> D2D1_ROUNDED_RECT { D2D1_ROUNDED_RECT { rect: self.d2d(), radiusX: r, radiusY: r } }
}

const fn rgba(r: u8, g: u8, b: u8, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r: r as f32 / 255.0, g: g as f32 / 255.0, b: b as f32 / 255.0, a }
}
fn color_key(c: D2D1_COLOR_F) -> u32 {
    let u = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
    (u(c.r) << 24) | (u(c.g) << 16) | (u(c.b) << 8) | u(c.a)
}

const C_TEXT: D2D1_COLOR_F = rgba(244, 247, 255, 1.0);
const C_MUTED: D2D1_COLOR_F = rgba(210, 224, 255, 0.65);
const C_CYAN: D2D1_COLOR_F = rgba(94, 234, 212, 1.0);
const C_AMBER: D2D1_COLOR_F = rgba(251, 191, 36, 1.0);
const C_DANGER: D2D1_COLOR_F = rgba(251, 113, 133, 1.0);
const C_CARD: D2D1_COLOR_F = rgba(22, 31, 56, 0.72);
const C_BORDER: D2D1_COLOR_F = rgba(255, 255, 255, 0.16);
const C_HILITE: D2D1_COLOR_F = rgba(255, 255, 255, 0.28);

#[derive(Clone)]
enum HitAction {
    WinMin, WinMax, WinClose, TogglePower, RefreshDevices, OpenSoundSettings, SelectAllOutputs,
    SetSourceMode(SourceMode), CycleSourceDevice(i32), SetTestSignal(TestSignalKind), ApplyPreset(usize),
    ToggleMasterMute, ToggleLimiter, ToggleMono, ToggleOutput(String), ToggleOutputMute(String),
    Slider(SliderKind, Rect),
}

#[derive(Clone)]
enum SliderKind { BassBoost, BassFreq, StereoWidth, EqBand(usize), MasterVol, BufferMs, OutVol(String), OutDelay(String) }

struct HitZone { rect: Rect, action: HitAction }

struct Gfx {
    factory: ID2D1Factory,
    rt: Option<ID2D1HwndRenderTarget>,
    brushes: HashMap<u32, ID2D1SolidColorBrush>,
    stroke_round: ID2D1StrokeStyle,
    f_title: IDWriteTextFormat,
    f_h2: IDWriteTextFormat,
    f_body: IDWriteTextFormat,
    f_bold: IDWriteTextFormat,
    f_small: IDWriteTextFormat,
    f_center_val: IDWriteTextFormat,
    f_center_sm: IDWriteTextFormat,
    f_right_sm: IDWriteTextFormat,
}

impl Gfx {
    fn new() -> windows::core::Result<Self> {
        unsafe {
            let factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let stroke_round = factory.CreateStrokeStyle(
                &D2D1_STROKE_STYLE_PROPERTIES { startCap: D2D1_CAP_STYLE_ROUND, endCap: D2D1_CAP_STYLE_ROUND, ..Default::default() },
                None,
            )?;
            let fmt = |sz: f32, wgt, align| -> windows::core::Result<IDWriteTextFormat> {
                let f = dwrite.CreateTextFormat(w!("Segoe UI"), None, wgt, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, sz, w!("tr-TR"))?;
                f.SetTextAlignment(align)?;
                f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
                f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                let _ = f.SetTrimming(&DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, ..Default::default() }, None);
                Ok(f)
            };
            Ok(Self {
                factory,
                rt: None,
                brushes: HashMap::with_capacity(32),
                stroke_round,
                f_title: fmt(15.0, DWRITE_FONT_WEIGHT_BOLD, DWRITE_TEXT_ALIGNMENT_LEADING)?,
                f_h2: fmt(14.5, DWRITE_FONT_WEIGHT_BOLD, DWRITE_TEXT_ALIGNMENT_LEADING)?,
                f_body: fmt(12.0, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_LEADING)?,
                f_bold: fmt(12.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_LEADING)?,
                f_small: fmt(10.5, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_LEADING)?,
                f_center_val: fmt(21.0, DWRITE_FONT_WEIGHT_BOLD, DWRITE_TEXT_ALIGNMENT_CENTER)?,
                f_center_sm: fmt(11.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_CENTER)?,
                f_right_sm: fmt(11.5, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_TRAILING)?,
            })
        }
    }

    fn ensure_rt(&mut self, hwnd: HWND) -> Option<ID2D1HwndRenderTarget> {
        if self.rt.is_none() {
            unsafe {
                let mut rc = RECT::default();
                let _ = GetClientRect(hwnd, &mut rc);
                let dpi = GetDpiForWindow(hwnd).max(96) as f32;
                let props = D2D1_RENDER_TARGET_PROPERTIES {
                    dpiX: dpi, dpiY: dpi,
                    ..Default::default()
                };
                let hprops = D2D1_HWND_RENDER_TARGET_PROPERTIES {
                    hwnd,
                    pixelSize: D2D_SIZE_U { width: (rc.right - rc.left).max(1) as u32, height: (rc.bottom - rc.top).max(1) as u32 },
                    presentOptions: D2D1_PRESENT_OPTIONS_NONE,
                };
                self.brushes.clear();
                self.rt = self.factory.CreateHwndRenderTarget(&props, &hprops).ok();
            }
        }
        self.rt.clone()
    }

    fn drop_rt(&mut self) {
        self.brushes.clear();
        self.rt = None;
    }

    fn brush(&mut self, rt: &ID2D1HwndRenderTarget, c: D2D1_COLOR_F) -> ID2D1SolidColorBrush {
        let k = color_key(c);
        self.brushes.entry(k).or_insert_with(|| unsafe { rt.CreateSolidColorBrush(&c, None).unwrap() }).clone()
    }

    fn fill_rr(&mut self, rt: &ID2D1HwndRenderTarget, r: Rect, rad: f32, c: D2D1_COLOR_F) {
        let b = self.brush(rt, c);
        unsafe { rt.FillRoundedRectangle(&r.rr(rad), &b); }
    }

    fn stroke_rr(&mut self, rt: &ID2D1HwndRenderTarget, r: Rect, rad: f32, c: D2D1_COLOR_F, w: f32) {
        let b = self.brush(rt, c);
        unsafe { rt.DrawRoundedRectangle(&r.rr(rad), &b, w, None); }
    }

    fn line(&mut self, rt: &ID2D1HwndRenderTarget, x1: f32, y1: f32, x2: f32, y2: f32, c: D2D1_COLOR_F) {
        let b = self.brush(rt, c);
        unsafe { rt.DrawLine(D2D_POINT_2F { x: x1, y: y1 }, D2D_POINT_2F { x: x2, y: y2 }, &b, 1.0, None); }
    }

    fn text(&mut self, rt: &ID2D1HwndRenderTarget, fmt: &IDWriteTextFormat, s: &str, r: Rect, c: D2D1_COLOR_F) {
        let b = self.brush(rt, c);
        let wide: Vec<u16> = s.encode_utf16().collect();
        unsafe { rt.DrawText(&wide, fmt, &r.d2d(), &b, Default::default(), Default::default()); }
    }

    fn card(&mut self, rt: &ID2D1HwndRenderTarget, r: Rect, rad: f32, bg: D2D1_COLOR_F) {
        self.fill_rr(rt, r, rad, bg);
        self.stroke_rr(rt, r, rad, C_BORDER, 1.0);
        self.line(rt, r.x + rad, r.y + 0.8, r.x + r.w - rad, r.y + 0.8, C_HILITE);
    }
}

struct AppUi {
    hwnd: HWND,
    gfx: Gfx,
    config: AppConfig,
    engine: AudioEngine,
    _watcher: DeviceWatcher,
    render_devs: Vec<AudioDeviceInfo>,
    capture_devs: Vec<AudioDeviceInfo>,
    telemetry: EngineTelemetry,
    hits: Vec<HitZone>,
    scroll_y: f32,
    max_scroll: f32,
    hover: Option<(f32, f32)>,
    drag: Option<(SliderKind, Rect)>,
    titlebar_h: f32,
    icon: HICON,
    closed: bool,
}

impl AppUi {
    fn dpi(&self) -> f32 { unsafe { GetDpiForWindow(self.hwnd).max(96) as f32 / 96.0 } }

    fn client_dips(&self) -> (f32, f32) {
        let mut rc = RECT::default();
        unsafe { let _ = GetClientRect(self.hwnd, &mut rc); }
        let s = self.dpi();
        ((rc.right - rc.left) as f32 / s, (rc.bottom - rc.top) as f32 / s)
    }

    fn to_dips(&self, lp: LPARAM) -> (f32, f32) {
        let s = self.dpi();
        (((lp.0 & 0xFFFF) as i16) as f32 / s, (((lp.0 >> 16) & 0xFFFF) as i16) as f32 / s)
    }

    fn refresh_devices(&mut self) {
        let (r, c, _) = self.engine.refresh_devices();
        self.render_devs = r;
        self.capture_devs = c;
        self.ensure_valid_source_dev();
    }

    fn ensure_valid_source_dev(&mut self) {
        let list = match self.config.source_mode {
            SourceMode::DeviceLoopback => &self.render_devs,
            SourceMode::InputDevice => &self.capture_devs,
            _ => return,
        };
        if !self.config.source_device_id.as_deref().map(|id| list.iter().any(|d| d.id == id)).unwrap_or(false) {
            self.config.source_device_id = list.first().map(|d| d.id.clone());
        }
    }

    fn push_config(&mut self, save: bool) {
        self.engine.update_config(self.config.clone());
        if save { self.config.save(); }
    }

    fn shutdown(&mut self) {
        if !self.closed {
            self.closed = true;
            self.config.save();
            self.engine.shutdown();
            if !self.icon.is_invalid() { unsafe { let _ = DestroyIcon(self.icon); } self.icon = HICON::default(); }
        }
    }

    fn apply_slider(&mut self, kind: &SliderKind, r: Rect, px: f32, py: f32) {
        match kind {
            SliderKind::EqBand(b) => {
                let t = (1.0 - (py - r.y) / r.h.max(1.0)).clamp(0.0, 1.0);
                self.config.dsp.eq_bands_db[*b] = ((t * 24.0 - 12.0) * 2.0).round() * 0.5;
                self.config.dsp.preset_idx = None;
            }
            _ => {
                let t = ((px - r.x) / r.w.max(1.0)).clamp(0.0, 1.0);
                match kind {
                    SliderKind::BassBoost => { self.config.dsp.bass_boost_db = ((t * 15.0) * 2.0).round() * 0.5; self.config.dsp.preset_idx = None; }
                    SliderKind::BassFreq => self.config.dsp.bass_freq_hz = (55.0 + (t * 95.0 / 5.0).round() * 5.0).clamp(55.0, 150.0),
                    SliderKind::StereoWidth => self.config.dsp.stereo_width = ((t * 2.0) * 50.0).round() / 50.0,
                    SliderKind::MasterVol => self.config.dsp.master_volume = (t * 1.5 * 100.0).round() / 100.0,
                    SliderKind::BufferMs => self.config.buffer_ms = (8.0 + (t * 92.0 / 2.0).round() * 2.0).clamp(8.0, 100.0),
                    SliderKind::OutVol(id) => self.config.outputs.entry(id.clone()).or_default().volume = (t * 1.5 * 100.0).round() / 100.0,
                    SliderKind::OutDelay(id) => self.config.outputs.entry(id.clone()).or_default().delay_ms = (t * 240.0).round(),
                    SliderKind::EqBand(_) => {}
                }
            }
        }
        self.push_config(false);
        unsafe { let _ = InvalidateRect(self.hwnd, None, false); }
    }

    fn on_click(&mut self, px: f32, py: f32) {
        let Some(action) = self.hits.iter().rev().find(|h| h.rect.contains(px, py)).map(|h| h.action.clone()) else { return };
        match action {
            HitAction::WinMin => unsafe { let _ = ShowWindow(self.hwnd, SW_MINIMIZE); },
            HitAction::WinMax => unsafe { let _ = ShowWindow(self.hwnd, if IsZoomed(self.hwnd).as_bool() { SW_RESTORE } else { SW_MAXIMIZE }); },
            HitAction::WinClose => unsafe { let _ = PostMessageW(self.hwnd, WM_CLOSE, WPARAM(0), LPARAM(0)); },
            HitAction::TogglePower => { self.config.routing_active = !self.config.routing_active; self.push_config(true); }
            HitAction::RefreshDevices => self.refresh_devices(),
            HitAction::OpenSoundSettings => unsafe {
                let _ = ShellExecuteW(
                    self.hwnd,
                    w!("open"),
                    w!("ms-settings:sound"),
                    PCWSTR::null(),
                    PCWSTR::null(),
                    SW_SHOWNORMAL,
                );
            },
            HitAction::SelectAllOutputs => {
                let phys: Vec<String> = self.render_devs.iter().filter(|d| !d.is_virtual).map(|d| d.id.clone()).collect();
                let all_on = !phys.is_empty() && phys.iter().all(|id| self.config.outputs.get(id).map(|c| c.enabled).unwrap_or(false));
                for id in phys { self.config.outputs.entry(id).or_default().enabled = !all_on; }
                self.push_config(true);
            }
            HitAction::SetSourceMode(m) => { self.config.source_mode = m; self.ensure_valid_source_dev(); self.push_config(true); }
            HitAction::CycleSourceDevice(dir) => {
                let list = if self.config.source_mode == SourceMode::DeviceLoopback { &self.render_devs } else { &self.capture_devs };
                if !list.is_empty() {
                    let cur = self.config.source_device_id.as_deref().and_then(|id| list.iter().position(|d| d.id == id)).unwrap_or(0) as isize;
                    self.config.source_device_id = Some(list[(cur + dir as isize).rem_euclid(list.len() as isize) as usize].id.clone());
                    self.push_config(true);
                }
            }
            HitAction::SetTestSignal(k) => { self.config.test_signal_kind = k; self.push_config(true); }
            HitAction::ApplyPreset(i) => { self.config.dsp.apply_preset(i); self.push_config(true); }
            HitAction::ToggleMasterMute => { self.config.dsp.master_muted = !self.config.dsp.master_muted; self.push_config(true); }
            HitAction::ToggleLimiter => { self.config.dsp.limiter_enabled = !self.config.dsp.limiter_enabled; self.push_config(true); }
            HitAction::ToggleMono => { self.config.dsp.mono = !self.config.dsp.mono; self.push_config(true); }
            HitAction::ToggleOutput(id) => { let e = self.config.outputs.entry(id).or_default(); e.enabled = !e.enabled; self.push_config(true); }
            HitAction::ToggleOutputMute(id) => { let e = self.config.outputs.entry(id).or_default(); e.muted = !e.muted; self.push_config(true); }
            HitAction::Slider(k, r) => { self.apply_slider(&k, r, px, py); self.drag = Some((k, r)); unsafe { SetCapture(self.hwnd); } }
        }
        unsafe { let _ = InvalidateRect(self.hwnd, None, false); }
    }

    fn hovered(&self, r: Rect) -> bool { self.hover.map(|(x, y)| r.contains(x, y)).unwrap_or(false) }

    fn draw_btn(&mut self, rt: &ID2D1HwndRenderTarget, r: Rect, txt: &str, active: bool, danger: bool, action: HitAction) {
        let hov = self.hovered(r);
        let (bg, bd) = if danger && (active || hov) { (rgba(251, 113, 133, 0.36), rgba(251, 113, 133, 0.72)) }
            else if active { (rgba(45, 212, 191, 0.28), rgba(94, 234, 212, 0.62)) }
            else if hov { (rgba(255, 255, 255, 0.16), rgba(255, 255, 255, 0.28)) }
            else { (rgba(255, 255, 255, 0.08), rgba(255, 255, 255, 0.18)) };
        let f = self.gfx.f_center_sm.clone();
        self.gfx.fill_rr(rt, r, r.h * 0.45, bg);
        self.gfx.stroke_rr(rt, r, r.h * 0.45, bd, 1.0);
        self.gfx.text(rt, &f, txt, r, C_TEXT);
        self.hits.push(HitZone { rect: r, action });
    }

    fn draw_switch(&mut self, rt: &ID2D1HwndRenderTarget, r: Rect, on: bool, action: HitAction) {
        let (bg, bd) = if on { (rgba(45, 212, 191, 0.72), rgba(94, 234, 212, 0.85)) } else { (rgba(255, 255, 255, 0.15), rgba(255, 255, 255, 0.22)) };
        self.gfx.fill_rr(rt, r, r.h * 0.5, bg);
        self.gfx.stroke_rr(rt, r, r.h * 0.5, bd, 1.0);
        let kx = if on { r.x + r.w - r.h * 0.5 } else { r.x + r.h * 0.5 };
        let b = self.gfx.brush(rt, C_TEXT);
        unsafe { rt.FillEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { x: kx, y: r.y + r.h * 0.5 }, radiusX: r.h * 0.36, radiusY: r.h * 0.36 }, &b); }
        self.hits.push(HitZone { rect: r, action });
    }

    fn draw_h_slider(&mut self, rt: &ID2D1HwndRenderTarget, r: Rect, norm: f32, kind: SliderKind) {
        let t = norm.clamp(0.0, 1.0);
        let cy = r.y + r.h * 0.5;
        let tr = Rect::new(r.x, cy - 3.0, r.w, 6.0);
        self.gfx.fill_rr(rt, tr, 3.0, rgba(255, 255, 255, 0.14));
        let fw = t * tr.w;
        if fw > 1.0 { self.gfx.fill_rr(rt, Rect::new(tr.x, tr.y, fw, 6.0), 3.0, rgba(94, 234, 212, 0.84)); }
        let e = D2D1_ELLIPSE { point: D2D_POINT_2F { x: tr.x + fw, y: cy }, radiusX: 7.0, radiusY: 7.0 };
        let (bt, bc) = (self.gfx.brush(rt, C_TEXT), self.gfx.brush(rt, C_CYAN));
        unsafe { rt.FillEllipse(&e, &bt); rt.DrawEllipse(&e, &bc, 1.5, None); }
        self.hits.push(HitZone { rect: r, action: HitAction::Slider(kind, r) });
    }

    fn draw_v_slider(&mut self, rt: &ID2D1HwndRenderTarget, r: Rect, norm: f32, kind: SliderKind) {
        let t = norm.clamp(0.0, 1.0);
        let (cx, mid_y, ky) = (r.x + r.w * 0.5, r.y + r.h * 0.5, r.y + (1.0 - t) * r.h);
        self.gfx.fill_rr(rt, Rect::new(cx - 3.0, r.y, 6.0, r.h), 3.0, rgba(255, 255, 255, 0.14));
        self.gfx.line(rt, cx - 8.0, mid_y, cx + 8.0, mid_y, rgba(255, 255, 255, 0.22));
        let (fy, fh) = if ky < mid_y { (ky, mid_y - ky) } else { (mid_y, ky - mid_y) };
        if fh > 1.0 { self.gfx.fill_rr(rt, Rect::new(cx - 3.0, fy, 6.0, fh), 3.0, rgba(94, 234, 212, 0.85)); }
        let e = D2D1_ELLIPSE { point: D2D_POINT_2F { x: cx, y: ky }, radiusX: 7.0, radiusY: 7.0 };
        let (bt, bc) = (self.gfx.brush(rt, C_TEXT), self.gfx.brush(rt, C_CYAN));
        unsafe { rt.FillEllipse(&e, &bt); rt.DrawEllipse(&e, &bc, 1.5, None); }
        self.hits.push(HitZone { rect: r, action: HitAction::Slider(kind, r) });
    }

    fn paint(&mut self) {
        let (w, h) = self.client_dips();
        if w < 10.0 || h < 10.0 { return; }
        self.telemetry = self.engine.telemetry();
        self.hits.clear();
        let Some(rt) = self.gfx.ensure_rt(self.hwnd) else { return };

        let (ft, fh2, fbody, fbold, fsm, fcval, fcsm, frsm) = (
            self.gfx.f_title.clone(), self.gfx.f_h2.clone(), self.gfx.f_body.clone(), self.gfx.f_bold.clone(),
            self.gfx.f_small.clone(), self.gfx.f_center_val.clone(), self.gfx.f_center_sm.clone(), self.gfx.f_right_sm.clone(),
        );

        unsafe {
            rt.BeginDraw();
            // Deep midnight gradient background
            let stops = [D2D1_GRADIENT_STOP { position: 0.0, color: rgba(15, 24, 48, 1.0) }, D2D1_GRADIENT_STOP { position: 1.0, color: rgba(7, 10, 20, 1.0) }];
            if let Ok(sc) = rt.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP) {
                if let Ok(gb) = rt.CreateLinearGradientBrush(&D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: D2D_POINT_2F { x: 0.0, y: 0.0 }, endPoint: D2D_POINT_2F { x: w, y: h } }, None, &sc) {
                    rt.FillRectangle(&Rect::new(0.0, 0.0, w, h).d2d(), &gb);
                }
            }

            // 3 Bass-reactive ambient liquid orbs
            let bass = (self.telemetry.bass_energy * 1.4).clamp(0.0, 1.0);
            draw_orb(&rt, 120.0 + bass * 20.0, 110.0 + bass * 12.0, 280.0 + bass * 65.0, rgba(94, 234, 212, 0.22 + bass * 0.14));
            draw_orb(&rt, w - 140.0 - bass * 18.0, 220.0 + bass * 16.0, 310.0 + bass * 55.0, rgba(167, 139, 250, 0.20 + bass * 0.14));
            draw_orb(&rt, w * 0.45, h - 40.0, 270.0 + bass * 60.0, rgba(96, 165, 250, 0.17 + bass * 0.10));

            let (pad, gap) = (14.0, 12.0);
            let tb = Rect::new(pad, pad, w - pad * 2.0, 52.0);
            self.titlebar_h = tb.y + tb.h;
            self.gfx.card(&rt, tb, 16.0, rgba(25, 35, 62, 0.78));

            // Brand emblem + title
            let gem = Rect::new(tb.x + 12.0, tb.y + 9.0, 34.0, 34.0);
            self.gfx.fill_rr(&rt, gem, 10.0, rgba(94, 234, 212, 0.55));
            self.gfx.stroke_rr(&rt, gem, 10.0, rgba(255, 255, 255, 0.45), 1.0);
            for (i, bh) in [10.0f32, 18.0, 13.0].iter().enumerate() {
                self.gfx.fill_rr(&rt, Rect::new(gem.x + 9.0 + i as f32 * 6.5, gem.y + (34.0 - bh) * 0.5, 3.2, *bh), 1.6, C_TEXT);
            }
            let pill_w = (w * 0.31).clamp(210.0, 330.0);
            let pill = Rect::new((w - pill_w) * 0.5, tb.y + 11.0, pill_w, 30.0);
            let brand_w = (pill.x - (gem.x + 44.0) - 10.0).max(120.0);
            self.gfx.text(&rt, &ft, "GlassWave", Rect::new(gem.x + 44.0, tb.y + 6.0, brand_w, 22.0), C_TEXT);
            self.gfx.text(&rt, &fsm, "Saf Rust • Yankısız Çoklu Ses & Bass", Rect::new(gem.x + 44.0, tb.y + 26.0, brand_w, 18.0), C_MUTED);

            // Center Status Pill
            self.gfx.fill_rr(&rt, pill, 15.0, rgba(255, 255, 255, 0.08));
            self.gfx.stroke_rr(&rt, pill, 15.0, rgba(255, 255, 255, 0.16), 1.0);
            let (dot_col, status_txt) = if !self.telemetry.running { (C_AMBER, "Yönlendirme Duraklatıldı".into()) }
                else if let Some(ref e) = self.telemetry.source_error { (C_DANGER, format!("{}: {e}", self.telemetry.source_status)) }
                else if self.telemetry.isolated_default { (C_CYAN, "Sistem Sesi • Yankısız İzole Mod".into()) }
                else { (C_CYAN, self.telemetry.source_status.clone()) };
            let db = self.gfx.brush(&rt, dot_col);
            rt.FillEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { x: pill.x + 16.0, y: pill.y + 15.0 }, radiusX: 4.5, radiusY: 4.5 }, &db);
            self.gfx.text(&rt, &fbody, &status_txt, Rect::new(pill.x + 28.0, pill.y, pill.w - 36.0, pill.h), C_TEXT);

            // Power & Window Controls
            let close_r = Rect::new(tb.x + tb.w - 40.0, tb.y + 11.0, 30.0, 30.0);
            let max_r = Rect::new(close_r.x - 36.0, tb.y + 11.0, 30.0, 30.0);
            let min_r = Rect::new(max_r.x - 36.0, tb.y + 11.0, 30.0, 30.0);
            let pwr_r = Rect::new(min_r.x - 98.0, tb.y + 11.0, 88.0, 30.0);
            self.draw_btn(&rt, pwr_r, if self.config.routing_active { "● Aktif" } else { "○ Durdu" }, self.config.routing_active, false, HitAction::TogglePower);
            self.draw_btn(&rt, min_r, "–", false, false, HitAction::WinMin);
            self.draw_btn(&rt, max_r, "□", false, false, HitAction::WinMax);
            self.draw_btn(&rt, close_r, "×", false, true, HitAction::WinClose);

            // 2-Column Layout
            let top_y = tb.y + tb.h + gap;
            let main_h = (h - top_y - pad).max(200.0);
            let left_w = ((w - pad * 2.0 - gap) * 0.54).floor();
            let right_x = pad + left_w + gap;
            let right_w = w - pad - right_x;

            // ---- LEFT TOP: Source + Spectrum ----
            let src_h = 256.0;
            let scard = Rect::new(pad, top_y, left_w, src_h);
            self.gfx.card(&rt, scard, 18.0, C_CARD);
            self.gfx.text(&rt, &fh2, "Ses Kaynağı", Rect::new(scard.x + 16.0, scard.y + 12.0, 180.0, 20.0), C_TEXT);
            self.gfx.text(&rt, &fsm, "Tüm çıkışlara dağıtılacak ana ses akışı", Rect::new(scard.x + 16.0, scard.y + 32.0, 250.0, 16.0), C_MUTED);
            let btn_snd = Rect::new(scard.x + scard.w - 108.0, scard.y + 14.0, 92.0, 26.0);
            self.draw_btn(&rt, Rect::new(btn_snd.x - 78.0, scard.y + 14.0, 72.0, 26.0), "↻ Yenile", false, false, HitAction::RefreshDevices);
            self.draw_btn(&rt, btn_snd, "Windows Ses", false, false, HitAction::OpenSoundSettings);

            let seg = Rect::new(scard.x + 16.0, scard.y + 54.0, scard.w - 32.0, 32.0);
            self.gfx.fill_rr(&rt, seg, 11.0, rgba(0, 0, 0, 0.28));
            self.gfx.stroke_rr(&rt, seg, 11.0, rgba(255, 255, 255, 0.10), 1.0);
            let tw = (seg.w - 8.0) / 4.0;
            for (i, mode) in SourceMode::ALL.iter().enumerate() {
                let tr = Rect::new(seg.x + 4.0 + i as f32 * tw, seg.y + 3.0, tw - 2.0, seg.h - 6.0);
                let act = self.config.source_mode == *mode;
                let hov = self.hovered(tr);
                if act { self.gfx.fill_rr(&rt, tr, 8.0, rgba(255, 255, 255, 0.18)); self.gfx.stroke_rr(&rt, tr, 8.0, rgba(255, 255, 255, 0.28), 1.0); }
                else if hov { self.gfx.fill_rr(&rt, tr, 8.0, rgba(255, 255, 255, 0.07)); }
                self.gfx.text(&rt, &fcsm, mode.label(), tr, if act || hov { C_TEXT } else { C_MUTED });
                self.hits.push(HitZone { rect: tr, action: HitAction::SetSourceMode(*mode) });
            }

            let ext = Rect::new(scard.x + 16.0, seg.y + seg.h + 8.0, scard.w - 32.0, 32.0);
            match self.config.source_mode {
                SourceMode::SystemLoopback => {
                    let (bg, bd, msg) = if self.telemetry.isolated_default {
                        (rgba(94, 234, 212, 0.14), rgba(94, 234, 212, 0.38), "Yankısız İzole Mod Aktif: Varsayılan cihazda çift ses önlendi — tek temiz Bass/EQ akışı.")
                    } else {
                        (rgba(96, 165, 250, 0.13), rgba(96, 165, 250, 0.32), "Varsayılan cihazı açtığında otomatik yankısız izolasyon devreye girer (sanal kablo gerekmez).")
                    };
                    self.gfx.fill_rr(&rt, ext, 10.0, bg);
                    self.gfx.stroke_rr(&rt, ext, 10.0, bd, 1.0);
                    self.gfx.text(&rt, &fsm, msg, Rect::new(ext.x + 10.0, ext.y, ext.w - 20.0, ext.h), C_TEXT);
                }
                SourceMode::DeviceLoopback | SourceMode::InputDevice => {
                    let list = if self.config.source_mode == SourceMode::DeviceLoopback { &self.render_devs } else { &self.capture_devs };
                    let name = self.config.source_device_id.as_deref().and_then(|id| list.iter().find(|d| d.id == id)).or_else(|| list.first()).map(|d| d.name.clone()).unwrap_or_else(|| "Aygıt bulunamadı".into());
                    self.gfx.fill_rr(&rt, ext, 10.0, rgba(10, 15, 28, 0.65));
                    self.gfx.stroke_rr(&rt, ext, 10.0, rgba(255, 255, 255, 0.18), 1.0);
                    self.draw_btn(&rt, Rect::new(ext.x + 3.0, ext.y + 3.0, 28.0, ext.h - 6.0), "‹", false, false, HitAction::CycleSourceDevice(-1));
                    self.draw_btn(&rt, Rect::new(ext.x + ext.w - 31.0, ext.y + 3.0, 28.0, ext.h - 6.0), "›", false, false, HitAction::CycleSourceDevice(1));
                    self.gfx.text(&rt, &fbody, &name, Rect::new(ext.x + 38.0, ext.y, ext.w - 76.0, ext.h), C_TEXT);
                }
                SourceMode::TestSignal => {
                    let bw = (ext.w - 18.0) / 4.0;
                    for (i, k) in TestSignalKind::ALL.iter().enumerate() {
                        self.draw_btn(&rt, Rect::new(ext.x + i as f32 * (bw + 6.0), ext.y + 2.0, bw, ext.h - 4.0), k.label(), self.config.test_signal_kind == *k, false, HitAction::SetTestSignal(*k));
                    }
                }
            }

            // Spectrum + L/R VU
            let viz = Rect::new(scard.x + 16.0, ext.y + ext.h + 10.0, scard.w - 32.0, scard.y + scard.h - (ext.y + ext.h + 24.0));
            self.gfx.fill_rr(&rt, viz, 12.0, rgba(6, 10, 20, 0.52));
            self.gfx.stroke_rr(&rt, viz, 12.0, rgba(255, 255, 255, 0.10), 1.0);
            let spec_h = (viz.h - 32.0).max(28.0);
            let bar_w = (viz.w - 20.0 - 75.0) / 16.0;
            for i in 0..16 {
                let bh = self.telemetry.spectrum[i].clamp(0.04, 1.0) * (spec_h - 4.0);
                let col = if i < 5 { rgba(94, 234, 212, 0.92) } else if i < 11 { rgba(96, 165, 250, 0.88) } else { rgba(167, 139, 250, 0.86) };
                self.gfx.fill_rr(&rt, Rect::new(viz.x + 10.0 + i as f32 * (bar_w + 5.0), viz.y + 6.0 + spec_h - bh, bar_w, bh), 3.5, col);
            }
            let vu_y = viz.y + spec_h + 7.0;
            for (row, (lbl, val)) in [("L", self.telemetry.rms_l), ("R", self.telemetry.rms_r)].iter().enumerate() {
                let ry = vu_y + row as f32 * 10.0;
                self.gfx.text(&rt, &fsm, lbl, Rect::new(viz.x + 10.0, ry - 1.5, 14.0, 10.0), C_MUTED);
                let tr = Rect::new(viz.x + 26.0, ry + 1.0, viz.w - 36.0, 5.0);
                self.gfx.fill_rr(&rt, tr, 2.5, rgba(255, 255, 255, 0.09));
                let fw = (val * 1.65).clamp(0.0, 1.0) * tr.w;
                if fw > 1.0 { self.gfx.fill_rr(&rt, Rect::new(tr.x, tr.y, fw, tr.h), 2.5, rgba(94, 234, 212, 0.92)); }
            }

            // ---- LEFT BOTTOM: Scrollable Outputs List ----
            let ocard = Rect::new(pad, scard.y + scard.h + gap, left_w, main_h - src_h - gap);
            self.gfx.card(&rt, ocard, 18.0, C_CARD);
            let active_cnt = self.render_devs.iter().filter(|d| self.config.outputs.get(&d.id).map(|c| c.enabled).unwrap_or(false)).count();
            self.gfx.text(&rt, &fh2, "Ses Çıkışları", Rect::new(ocard.x + 16.0, ocard.y + 12.0, 110.0, 20.0), C_TEXT);
            let cbadge = Rect::new(ocard.x + 124.0, ocard.y + 13.0, 62.0, 19.0);
            self.gfx.fill_rr(&rt, cbadge, 9.5, rgba(94, 234, 212, 0.20));
            self.gfx.stroke_rr(&rt, cbadge, 9.5, rgba(94, 234, 212, 0.45), 1.0);
            self.gfx.text(&rt, &fcsm, &format!("{active_cnt} Aktif"), cbadge, C_CYAN);
            self.gfx.text(&rt, &fsm, "Varsayılan cihaz, TV, AUX ve USB çıkışları aynı anda yönet", Rect::new(ocard.x + 16.0, ocard.y + 33.0, (ocard.w - 130.0).max(180.0), 16.0), C_MUTED);
            self.draw_btn(&rt, Rect::new(ocard.x + ocard.w - 102.0, ocard.y + 14.0, 86.0, 26.0), "Hepsini Aç", false, false, HitAction::SelectAllOutputs);

            let list_r = Rect::new(ocard.x + 14.0, ocard.y + 56.0, ocard.w - 28.0, (ocard.h - 68.0).max(40.0));
            let hits_before = self.hits.len();
            rt.PushAxisAlignedClip(&list_r.d2d(), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            let (mut y, mut content_h) = (list_r.y - self.scroll_y, 0.0f32);
            let devs = self.render_devs.clone();
            for dev in &devs {
                let oc = self.config.outputs.get(&dev.id).copied().unwrap_or_default();
                let ih = if oc.enabled { 98.0 } else { 54.0 };
                let ir = Rect::new(list_r.x, y, list_r.w, ih);
                if ir.y + ir.h >= list_r.y && ir.y <= list_r.y + list_r.h {
                    let (bg, bd) = if oc.enabled { (rgba(42, 84, 96, 0.34), rgba(94, 234, 212, 0.42)) } else { (rgba(255, 255, 255, 0.05), rgba(255, 255, 255, 0.12)) };
                    self.gfx.fill_rr(&rt, ir, 13.0, bg);
                    self.gfx.stroke_rr(&rt, ir, 13.0, bd, 1.0);
                    let kb = Rect::new(ir.x + 10.0, ir.y + 11.0, 34.0, 32.0);
                    self.gfx.fill_rr(&rt, kb, 9.0, rgba(255, 255, 255, 0.10));
                    self.gfx.text(&rt, &fcsm, dev.kind.tag(), kb, C_CYAN);
                    self.gfx.text(&rt, &fbold, &dev.name, Rect::new(ir.x + 52.0, ir.y + 8.0, ir.w - 114.0, 19.0), C_TEXT);

                    let st = self.telemetry.output_statuses.get(&dev.id);
                    let (st_msg, st_act, st_rms) = (st.map(|s| s.message.as_str()).unwrap_or("Hazır"), st.map(|s| s.active).unwrap_or(false), st.map(|s| s.rms).unwrap_or(0.0));
                    let mut meta = String::new();
                    if dev.is_default { meta.push_str("★ Varsayılan • "); }
                    if dev.is_virtual { meta.push_str("Sanal • "); }
                    if st_msg.contains("kHz") {
                        meta.push_str(st_msg);
                    } else {
                        meta.push_str(&format!("{:.1} kHz • {}ch • {st_msg}", dev.sample_rate as f32 / 1000.0, dev.channels));
                    }
                    let mcol = if oc.enabled && st_act && dev.is_default && self.telemetry.isolated_default { C_CYAN } else { C_MUTED };
                    self.gfx.text(&rt, &fsm, &meta, Rect::new(ir.x + 52.0, ir.y + 28.0, ir.w - 114.0, 16.0), mcol);
                    if oc.enabled && st_act && st_rms > 0.005 {
                        self.gfx.fill_rr(&rt, Rect::new(ir.x + 12.0, ir.y + 2.0, (st_rms * 1.6).clamp(0.0, 1.0) * (ir.w - 24.0), 2.5), 1.2, rgba(94, 234, 212, 0.75));
                    }
                    self.draw_switch(&rt, Rect::new(ir.x + ir.w - 50.0, ir.y + 16.0, 38.0, 21.0), oc.enabled, HitAction::ToggleOutput(dev.id.clone()));

                    if oc.enabled {
                        self.gfx.line(&rt, ir.x + 10.0, ir.y + 52.0, ir.x + ir.w - 10.0, ir.y + 52.0, rgba(255, 255, 255, 0.10));
                        let cw = (ir.w - 106.0) * 0.5;
                        let vr = Rect::new(ir.x + 14.0, ir.y + 73.0, cw, 16.0);
                        self.gfx.text(&rt, &fsm, "Ses", Rect::new(vr.x, ir.y + 56.0, 60.0, 15.0), C_MUTED);
                        self.gfx.text(&rt, &frsm, &format!("{}%", (oc.volume * 100.0).round() as i32), Rect::new(vr.x, ir.y + 56.0, vr.w, 15.0), C_CYAN);
                        self.draw_h_slider(&rt, vr, oc.volume / 1.5, SliderKind::OutVol(dev.id.clone()));

                        let dr = Rect::new(vr.x + cw + 18.0, ir.y + 73.0, cw, 16.0);
                        self.gfx.text(&rt, &fsm, "Gecikme", Rect::new(dr.x, ir.y + 56.0, 70.0, 15.0), C_MUTED);
                        self.gfx.text(&rt, &frsm, &format!("{} ms", oc.delay_ms.round() as i32), Rect::new(dr.x, ir.y + 56.0, dr.w, 15.0), C_CYAN);
                        self.draw_h_slider(&rt, dr, oc.delay_ms / 240.0, SliderKind::OutDelay(dev.id.clone()));

                        self.draw_btn(&rt, Rect::new(ir.x + ir.w - 70.0, ir.y + 62.0, 58.0, 26.0), if oc.muted { "Aç" } else { "Sustur" }, oc.muted, oc.muted, HitAction::ToggleOutputMute(dev.id.clone()));
                    }
                }
                y += ih + 8.0;
                content_h += ih + 8.0;
            }
            rt.PopAxisAlignedClip();
            let mut idx = hits_before;
            while idx < self.hits.len() {
                let r = &mut self.hits[idx].rect;
                let (t, b) = (r.y.max(list_r.y), (r.y + r.h).min(list_r.y + list_r.h));
                if b <= t { self.hits.remove(idx); } else { r.y = t; r.h = b - t; idx += 1; }
            }
            self.max_scroll = (content_h - list_r.h).max(0.0);
            self.scroll_y = self.scroll_y.clamp(0.0, self.max_scroll);

            // ---- RIGHT COLUMN: Bass + 5-Band EQ + Master ----
            let (bass_h, master_h) = (192.0, 122.0);
            let eq_h = (main_h - bass_h - master_h - gap * 2.0).max(180.0);

            let bcard = Rect::new(right_x, top_y, right_w, bass_h);
            self.gfx.card(&rt, bcard, 18.0, C_CARD);
            self.gfx.text(&rt, &fh2, "Bass & Derinlik", Rect::new(bcard.x + 16.0, bcard.y + 12.0, 180.0, 20.0), C_TEXT);
            self.gfx.text(&rt, &fsm, "Distorsiyonsuz alt frekans güçlendirme", Rect::new(bcard.x + 16.0, bcard.y + 32.0, 230.0, 16.0), C_MUTED);
            let db_str = format!("+{:.1} dB", self.config.dsp.bass_boost_db);
            let dbp = Rect::new(bcard.x + bcard.w - 86.0, bcard.y + 13.0, 70.0, 24.0);
            self.gfx.fill_rr(&rt, dbp, 12.0, rgba(94, 234, 212, 0.16));
            self.gfx.stroke_rr(&rt, dbp, 12.0, rgba(94, 234, 212, 0.42), 1.0);
            self.gfx.text(&rt, &fcsm, &db_str, dbp, C_CYAN);

            // Circular Bass Arc
            let (cx, cy, rad) = (bcard.x + 76.0, bcard.y + 118.0, 48.0);
            if bass > 0.02 { draw_orb(&rt, cx, cy, rad + 26.0 + bass * 18.0, rgba(94, 234, 212, 0.16 + bass * 0.22)); }
            let ring_bg = self.gfx.brush(&rt, rgba(255, 255, 255, 0.11));
            rt.DrawEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { x: cx, y: cy }, radiusX: rad, radiusY: rad }, &ring_bg, 9.0, None);
            let pct = (self.config.dsp.bass_boost_db / 15.0).clamp(0.0, 1.0);
            if pct > 0.005 {
                let bc = self.gfx.brush(&rt, C_CYAN);
                draw_arc(&self.gfx.factory, &rt, &bc, &self.gfx.stroke_round, cx, cy, rad, pct, 9.0);
            }
            self.gfx.text(&rt, &fcval, &format!("+{:.1}", self.config.dsp.bass_boost_db), Rect::new(cx - 40.0, cy - 18.0, 80.0, 24.0), C_TEXT);
            self.gfx.text(&rt, &fcsm, "dB BASS", Rect::new(cx - 40.0, cy + 7.0, 80.0, 16.0), C_MUTED);

            let (sx, sw) = (bcard.x + 146.0, bcard.w - 164.0);
            for (i, (lbl, val, norm, kind)) in [
                ("Bass Gücü", db_str, self.config.dsp.bass_boost_db / 15.0, SliderKind::BassBoost),
                ("Frekans Eşiği", format!("{} Hz", self.config.dsp.bass_freq_hz.round() as i32), (self.config.dsp.bass_freq_hz - 55.0) / 95.0, SliderKind::BassFreq),
                ("Stereo Genişlik", format!("{}%", (self.config.dsp.stereo_width * 100.0).round() as i32), self.config.dsp.stereo_width / 2.0, SliderKind::StereoWidth),
            ].into_iter().enumerate() {
                let sy = bcard.y + 58.0 + i as f32 * 43.0;
                self.gfx.text(&rt, &fbold, lbl, Rect::new(sx, sy, sw * 0.65, 16.0), C_TEXT);
                self.gfx.text(&rt, &frsm, &val, Rect::new(sx, sy, sw, 16.0), C_CYAN);
                self.draw_h_slider(&rt, Rect::new(sx, sy + 20.0, sw, 16.0), norm, kind);
            }

            // 5-Band EQ Card
            let ecard = Rect::new(right_x, bcard.y + bcard.h + gap, right_w, eq_h);
            self.gfx.card(&rt, ecard, 18.0, C_CARD);
            self.gfx.text(&rt, &fh2, "5-Bant Ekolayzır", Rect::new(ecard.x + 16.0, ecard.y + 12.0, 180.0, 20.0), C_TEXT);
            self.gfx.text(&rt, &fsm, "TV, kulaklık ve hoparlör karakterine göre ince ayar", Rect::new(ecard.x + 16.0, ecard.y + 31.0, 290.0, 16.0), C_MUTED);
            let pw = (ecard.w - 56.0) / 5.0;
            let py_p = ecard.y + 52.0;
            for (i, p) in PRESETS.iter().enumerate() {
                self.draw_btn(&rt, Rect::new(ecard.x + 16.0 + i as f32 * (pw + 6.0), py_p, pw, 25.0), p.name, self.config.dsp.preset_idx == Some(i), false, HitAction::ApplyPreset(i));
            }
            let ebox = Rect::new(ecard.x + 16.0, py_p + 34.0, ecard.w - 32.0, (ecard.y + ecard.h - (py_p + 48.0)).max(90.0));
            self.gfx.fill_rr(&rt, ebox, 14.0, rgba(6, 10, 20, 0.40));
            self.gfx.stroke_rr(&rt, ebox, 14.0, rgba(255, 255, 255, 0.10), 1.0);
            let cw = ebox.w / 5.0;
            for (i, freq) in ["60 Hz", "230 Hz", "910 Hz", "3.6 kHz", "14 kHz"].iter().enumerate() {
                let cx = ebox.x + (i as f32 + 0.5) * cw;
                let db = self.config.dsp.eq_bands_db[i];
                let txt = if db >= 0.0 { format!("+{db:.1}") } else { format!("{db:.1}") };
                self.gfx.text(&rt, &fcsm, &txt, Rect::new(cx - 28.0, ebox.y + 6.0, 56.0, 16.0), C_CYAN);
                self.draw_v_slider(&rt, Rect::new(cx - 14.0, ebox.y + 28.0, 28.0, (ebox.h - 54.0).max(40.0)), (db + 12.0) / 24.0, SliderKind::EqBand(i));
                self.gfx.text(&rt, &fcsm, freq, Rect::new(cx - 28.0, ebox.y + ebox.h - 22.0, 56.0, 16.0), C_MUTED);
            }

            // Master Card
            let mc = Rect::new(right_x, ecard.y + ecard.h + gap, right_w, master_h);
            self.gfx.card(&rt, mc, 18.0, C_CARD);
            let mw = mc.w - 110.0;
            self.gfx.text(&rt, &fbold, "Ana Ses Seviyesi (Master)", Rect::new(mc.x + 16.0, mc.y + 14.0, 190.0, 17.0), C_TEXT);
            self.gfx.text(&rt, &frsm, &format!("{}%", (self.config.dsp.master_volume * 100.0).round() as i32), Rect::new(mc.x + 16.0, mc.y + 14.0, mw, 17.0), C_CYAN);
            self.draw_h_slider(&rt, Rect::new(mc.x + 16.0, mc.y + 35.0, mw, 16.0), self.config.dsp.master_volume / 1.5, SliderKind::MasterVol);
            self.draw_btn(&rt, Rect::new(mc.x + mc.w - 82.0, mc.y + 24.0, 66.0, 28.0), if self.config.dsp.master_muted { "Sesi Aç" } else { "Sustur" }, self.config.dsp.master_muted, self.config.dsp.master_muted, HitAction::ToggleMasterMute);
            self.gfx.line(&rt, mc.x + 16.0, mc.y + 66.0, mc.x + mc.w - 16.0, mc.y + 66.0, rgba(255, 255, 255, 0.10));

            let r2 = mc.y + 78.0;
            self.gfx.text(&rt, &fsm, "Limiter", Rect::new(mc.x + 16.0, r2 + 2.0, 48.0, 18.0), C_TEXT);
            self.draw_switch(&rt, Rect::new(mc.x + 64.0, r2, 38.0, 21.0), self.config.dsp.limiter_enabled, HitAction::ToggleLimiter);
            self.gfx.text(&rt, &fsm, "Mono", Rect::new(mc.x + 116.0, r2 + 2.0, 38.0, 18.0), C_TEXT);
            self.draw_switch(&rt, Rect::new(mc.x + 154.0, r2, 38.0, 21.0), self.config.dsp.mono, HitAction::ToggleMono);
            let (bx, bw) = (mc.x + 210.0, (mc.w - 226.0).max(60.0));
            self.gfx.text(&rt, &fsm, &format!("Tampon: {} ms", self.config.buffer_ms.round() as i32), Rect::new(bx, r2 - 7.0, bw, 15.0), C_MUTED);
            self.draw_h_slider(&rt, Rect::new(bx, r2 + 11.0, bw, 16.0), (self.config.buffer_ms - 8.0) / 92.0, SliderKind::BufferMs);

            self.gfx.stroke_rr(&rt, Rect::new(0.5, 0.5, w - 1.0, h - 1.0), 12.0, rgba(255, 255, 255, 0.14), 1.0);
            if rt.EndDraw(None, None).is_err() { self.gfx.drop_rt(); }
        }
    }
}

unsafe fn draw_orb(rt: &ID2D1HwndRenderTarget, cx: f32, cy: f32, rad: f32, color: D2D1_COLOR_F) {
    unsafe {
        let stops = [D2D1_GRADIENT_STOP { position: 0.0, color }, D2D1_GRADIENT_STOP { position: 1.0, color: D2D1_COLOR_F { a: 0.0, ..color } }];
        if let Ok(sc) = rt.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP) {
            if let Ok(rb) = rt.CreateRadialGradientBrush(&D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES { center: D2D_POINT_2F { x: cx, y: cy }, gradientOriginOffset: D2D_POINT_2F::default(), radiusX: rad, radiusY: rad }, None, &sc) {
                rt.FillEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { x: cx, y: cy }, radiusX: rad, radiusY: rad }, &rb);
            }
        }
    }
}

unsafe fn draw_arc(factory: &ID2D1Factory, rt: &ID2D1HwndRenderTarget, b: &ID2D1SolidColorBrush, style: &ID2D1StrokeStyle, cx: f32, cy: f32, r: f32, pct: f32, width: f32) {
    unsafe {
        let (Ok(geo), angle) = (factory.CreatePathGeometry(), pct.clamp(0.001, 0.999) * 2.0 * PI - PI * 0.5) else { return };
        let Ok(sink) = geo.Open() else { return };
        sink.BeginFigure(D2D_POINT_2F { x: cx, y: cy - r }, D2D1_FIGURE_BEGIN_HOLLOW);
        sink.AddArc(&D2D1_ARC_SEGMENT {
            point: D2D_POINT_2F { x: cx + r * angle.cos(), y: cy + r * angle.sin() },
            size: D2D_SIZE_F { width: r, height: r },
            rotationAngle: 0.0,
            sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
            arcSize: if pct > 0.5 { D2D1_ARC_SIZE_LARGE } else { D2D1_ARC_SIZE_SMALL },
        });
        sink.EndFigure(D2D1_FIGURE_END_OPEN);
        let _ = sink.Close();
        rt.DrawGeometry(&geo, b, width, style);
    }
}

fn create_procedural_icon() -> HICON {
    unsafe {
        let sz = 32i32;
        let mut bmi = BITMAPINFO::default();
        bmi.bmiHeader = BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: sz, biHeight: -sz, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB.0, ..Default::default() };
        let mut bits = std::ptr::null_mut();
        let Ok(cbmp) = CreateDIBSection(None, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) else { return HICON::default(); };
        if !bits.is_null() {
            let px = std::slice::from_raw_parts_mut(bits as *mut u32, (sz * sz) as usize);
            for y in 0..sz {
                for x in 0..sz {
                    let d = ((x as f32 - 15.5).abs() - 10.0).max(0.0).hypot(((y as f32 - 15.5).abs() - 10.0).max(0.0));
                    if d <= 5.5 {
                        let t = (x + y) as f32 / 62.0;
                        let bar = ((8..=10).contains(&x) && (11..=21).contains(&y)) || ((14..=17).contains(&x) && (7..=25).contains(&y)) || ((21..=23).contains(&x) && (10..=22).contains(&y));
                        px[(y * sz + x) as usize] = if bar { 0xFF_FFFFFF } else { 0xFF_000000 | (((74.0 + t * 93.0) as u32) << 16) | (((224.0 - t * 85.0) as u32) << 8) | ((212.0 + t * 38.0) as u32) };
                    }
                }
            }
        }
        let mbmp = CreateBitmap(sz, sz, 1, 1, None);
        let icon = CreateIconIndirect(&ICONINFO { fIcon: true.into(), xHotspot: 0, yHotspot: 0, hbmMask: mbmp, hbmColor: cbmp }).unwrap_or_default();
        let _ = DeleteObject(cbmp);
        let _ = DeleteObject(mbmp);
        icon
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut AppUi };
    if ptr.is_null() { return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }; }
    let ui = unsafe { &mut *ptr };

    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_NCCALCSIZE if wparam.0 != 0 => {
            if unsafe { IsZoomed(hwnd).as_bool() } {
                let p = unsafe { &mut *(lparam.0 as *mut NCCALCSIZE_PARAMS) };
                let pad = unsafe { GetSystemMetrics(SM_CXFRAME) + GetSystemMetrics(SM_CXPADDEDBORDER) };
                p.rgrc[0].left += pad; p.rgrc[0].top += pad; p.rgrc[0].right -= pad; p.rgrc[0].bottom -= pad;
            }
            LRESULT(0)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            unsafe { let _ = BeginPaint(hwnd, &mut ps); }
            ui.paint();
            unsafe { let _ = EndPaint(hwnd, &ps); }
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == TIMER_TICK && unsafe { !IsIconic(hwnd).as_bool() } {
                unsafe { let _ = InvalidateRect(hwnd, None, false); }
            } else if wparam.0 == TIMER_DEV {
                unsafe { let _ = KillTimer(hwnd, TIMER_DEV); }
                ui.refresh_devices();
                unsafe { let _ = InvalidateRect(hwnd, None, false); }
            }
            LRESULT(0)
        }
        WM_APP_DEVICES => { unsafe { let _ = SetTimer(hwnd, TIMER_DEV, 150, None); } LRESULT(0) }
        WM_SIZE => {
            if let Some(ref rt) = ui.gfx.rt {
                unsafe { let _ = rt.Resize(&D2D_SIZE_U { width: ((lparam.0 & 0xFFFF) as u32).max(1), height: (((lparam.0 >> 16) & 0xFFFF) as u32).max(1) }); }
            }
            unsafe { let _ = InvalidateRect(hwnd, None, false); }
            LRESULT(0)
        }
        WM_DPICHANGED => { ui.gfx.drop_rt(); unsafe { let _ = InvalidateRect(hwnd, None, false); } LRESULT(0) }
        WM_GETMINMAXINFO => {
            let mmi = unsafe { &mut *(lparam.0 as *mut MINMAXINFO) };
            let s = ui.dpi();
            mmi.ptMinTrackSize.x = (MIN_W as f32 * s) as i32;
            mmi.ptMinTrackSize.y = (MIN_H as f32 * s) as i32;
            LRESULT(0)
        }
        WM_NCHITTEST => {
            let (sx, sy) = ((lparam.0 & 0xFFFF) as i16 as i32, ((lparam.0 >> 16) & 0xFFFF) as i16 as i32);
            let mut wr = RECT::default();
            unsafe { let _ = GetWindowRect(hwnd, &mut wr); }
            let b = (6.0 * ui.dpi()) as i32;
            let (l, r, t, bt) = (sx - wr.left < b, wr.right - sx < b, sy - wr.top < b, wr.bottom - sy < b);
            if t && l { return LRESULT(HTTOPLEFT as isize); }
            if t && r { return LRESULT(HTTOPRIGHT as isize); }
            if bt && l { return LRESULT(HTBOTTOMLEFT as isize); }
            if bt && r { return LRESULT(HTBOTTOMRIGHT as isize); }
            if l { return LRESULT(HTLEFT as isize); }
            if r { return LRESULT(HTRIGHT as isize); }
            if t { return LRESULT(HTTOP as isize); }
            if bt { return LRESULT(HTBOTTOM as isize); }
            let (dx, dy) = ((sx - wr.left) as f32 / ui.dpi(), (sy - wr.top) as f32 / ui.dpi());
            if dy <= ui.titlebar_h && !ui.hits.iter().any(|h| h.rect.contains(dx, dy)) { return LRESULT(HTCAPTION as isize); }
            LRESULT(HTCLIENT as isize)
        }
        WM_LBUTTONDBLCLK => {
            if ui.to_dips(lparam).1 <= ui.titlebar_h {
                unsafe { let _ = ShowWindow(hwnd, if IsZoomed(hwnd).as_bool() { SW_RESTORE } else { SW_MAXIMIZE }); }
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => { let (px, py) = ui.to_dips(lparam); ui.on_click(px, py); LRESULT(0) }
        WM_MOUSEMOVE => {
            let (px, py) = ui.to_dips(lparam);
            ui.hover = Some((px, py));
            if let Some((k, r)) = ui.drag.clone() { ui.apply_slider(&k, r, px, py); }
            LRESULT(0)
        }
        WM_LBUTTONUP => { if ui.drag.take().is_some() { unsafe { let _ = ReleaseCapture(); } ui.config.save(); } LRESULT(0) }
        WM_MOUSEWHEEL => {
            ui.scroll_y = (ui.scroll_y - (((wparam.0 >> 16) as i16) as f32 / 120.0) * 36.0).clamp(0.0, ui.max_scroll);
            unsafe { let _ = InvalidateRect(hwnd, None, false); }
            LRESULT(0)
        }
        WM_CLOSE => {
            ui.shutdown();
            unsafe { let _ = DestroyWindow(hwnd); }
            LRESULT(0)
        }
        WM_QUERYENDSESSION => LRESULT(1),
        WM_ENDSESSION if wparam.0 != 0 => {
            ui.shutdown();
            LRESULT(0)
        }
        WM_DESTROY => {
            ui.shutdown();
            unsafe { let _ = KillTimer(hwnd, TIMER_TICK); PostQuitMessage(0); }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

pub fn run_app(config: AppConfig, mut engine: AudioEngine) {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let cls = w!("GlassWavePureRustWnd");
        let icon = create_procedural_icon();
        RegisterClassW(&WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW | CS_DBLCLKS, lpfnWndProc: Some(wnd_proc), hInstance: hinst.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(), hIcon: icon, lpszClassName: cls, ..Default::default()
        });

        let (sx, sy) = (((GetSystemMetrics(SM_CXSCREEN) - INIT_W) / 2).max(40), ((GetSystemMetrics(SM_CYSCREEN) - INIT_H) / 2).max(40));
        let title = HSTRING::from("GlassWave • Saf Rust Ses & Bass Stüdyosu");
        let hwnd = CreateWindowExW(
            Default::default(), cls, PCWSTR(title.as_ptr()),
            WS_POPUP | WS_THICKFRAME | WS_MINIMIZEBOX | WS_MAXIMIZEBOX,
            sx, sy, INIT_W, INIT_H, None, None, hinst, None,
        ).expect("Pencere oluşturulamadı");

        let dark: i32 = 1;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark as *const _ as _, size_of::<i32>() as u32);
        let corner: DWM_WINDOW_CORNER_PREFERENCE = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &corner as *const _ as _, size_of::<DWM_WINDOW_CORNER_PREFERENCE>() as u32);
        if !icon.is_invalid() {
            let _ = PostMessageW(hwnd, WM_SETICON, WPARAM(ICON_BIG as usize), LPARAM(icon.0 as isize));
            let _ = PostMessageW(hwnd, WM_SETICON, WPARAM(ICON_SMALL as usize), LPARAM(icon.0 as isize));
        }

        let (render_devs, capture_devs, _) = engine.refresh_devices();
        let hwnd_raw = hwnd.0 as isize;
        let watcher = DeviceWatcher::start(move || { let _ = PostMessageW(HWND(hwnd_raw as _), WM_APP_DEVICES, WPARAM(0), LPARAM(0)); });

        let mut ui = Box::new(AppUi {
            hwnd, gfx: Gfx::new().expect("Direct2D"), config, engine, _watcher: watcher, render_devs, capture_devs,
            telemetry: EngineTelemetry::default(), hits: Vec::with_capacity(64), scroll_y: 0.0, max_scroll: 0.0,
            hover: None, drag: None, titlebar_h: 66.0, icon, closed: false,
        });
        ui.ensure_valid_source_dev();

        SetWindowLongPtrW(hwnd, GWLP_USERDATA, &mut *ui as *mut AppUi as isize);
        let _ = SetWindowPos(hwnd, None, 0, 0, 0, 0, SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = UpdateWindow(hwnd);
        let _ = SetTimer(hwnd, TIMER_TICK, 33, None);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        ui.shutdown();
    }
}
