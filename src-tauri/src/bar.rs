//! Island taskbar: a floating rounded bar at the bottom center of the primary
//! monitor. By default it sits above the Windows taskbar; with "replace" on,
//! the Windows taskbar is hidden (see taskbar.rs) and the bar takes its place.
//!
//! - Off by default; the window only exists while it's on.
//! - "Reserve space" registers a bottom appbar strip so maximized windows stop
//!   above the island. Removed when turned off or on quit.
//! - Window list, volume and battery update from events (WinEvent hooks,
//!   Core Audio callback, WM_POWERBROADCAST). No polling.
//! - Like the notch, a window region keeps everything but the island (and an
//!   open popup) click-through.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, LogicalSize, Manager, PhysicalPosition, WebviewUrl, WebviewWindow, WebviewWindowBuilder};
use windows::core::implement;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CombineRgn, CreateRectRgn, DeleteObject, GetMonitorInfoW, MonitorFromPoint, SetWindowRgn, MONITORINFO,
    MONITOR_DEFAULTTOPRIMARY, RGN_OR,
};
use windows::Win32::Media::Audio::Endpoints::{
    IAudioEndpointVolume, IAudioEndpointVolumeCallback, IAudioEndpointVolumeCallback_Impl,
};
use windows::Win32::Media::Audio::{eConsole, eRender, IMMDeviceEnumerator, MMDeviceEnumerator, AUDIO_VOLUME_NOTIFICATION_DATA};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::UI::Shell::{SHAppBarMessage, ABE_BOTTOM, ABM_QUERYPOS, ABM_SETPOS};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::settings;

pub const LABEL: &str = "bar";
const WIN_W: f64 = 1200.0;
const WIN_H: f64 = 360.0; // room above the island for small popups
const STRIP_H: f64 = 60.0; // island 48 + gaps

#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Options {
    enabled: bool,
    reserve: bool,
    /// Hide the Windows taskbar while the bar is on.
    replace: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options { enabled: false, reserve: true, replace: false }
    }
}

/// The bar is on and set to replace the Windows taskbar.
pub fn replacing() -> bool {
    let o = opts().lock().unwrap();
    o.enabled && o.replace
}

/// Hide or bring back the Windows taskbar to match the options.
fn apply_replace() {
    let want = replacing();
    if want || crate::taskbar::is_hidden() {
        crate::taskbar::request(want);
    }
}

static OPTS: OnceLock<Mutex<Options>> = OnceLock::new();
static APP: OnceLock<AppHandle> = OnceLock::new();
static RESERVED: AtomicBool = AtomicBool::new(false);
static VOL_STOP: AtomicBool = AtomicBool::new(false);
static VOL_THREAD: Mutex<Option<std::thread::Thread>> = Mutex::new(None);

fn opts() -> &'static Mutex<Options> {
    OPTS.get_or_init(|| {
        let v = settings::load();
        Mutex::new(v.get("bar").and_then(|b| serde_json::from_value(b.clone()).ok()).unwrap_or_default())
    })
}

pub fn init(app: &AppHandle) {
    let _ = APP.set(app.clone());
    if opts().lock().unwrap().enabled {
        let _ = start(app);
    }
}

fn monitor() -> (RECT, RECT) {
    unsafe {
        let mon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(mon, &mut mi);
        (mi.rcMonitor, mi.rcWork)
    }
}

// ---------- window + reserved strip ----------

/// Reserve a strip at the bottom (stacks above the Windows taskbar).
fn reserve_strip(height: i32) -> Option<RECT> {
    let hwnd = crate::watcher::hwnd()?;
    let (m, _) = monitor();
    let mut abd = crate::watcher::appbar_data(hwnd);
    abd.uEdge = ABE_BOTTOM;
    abd.rc = RECT { left: m.left, right: m.right, top: m.bottom - height, bottom: m.bottom };
    unsafe {
        SHAppBarMessage(ABM_QUERYPOS, &mut abd);
        abd.rc.top = abd.rc.bottom - height;
        SHAppBarMessage(ABM_SETPOS, &mut abd);
    }
    RESERVED.store(true, Ordering::SeqCst);
    Some(abd.rc)
}

fn unreserve() {
    if RESERVED.swap(false, Ordering::SeqCst) {
        crate::watcher::reset_appbar();
    }
}

fn place(win: &WebviewWindow) {
    let scale = win.scale_factor().unwrap_or(1.0);
    let (m, work) = monitor();
    let reserve = opts().lock().unwrap().reserve;
    let strip = (STRIP_H * scale).round() as i32;
    let bottom = if reserve {
        reserve_strip(strip).map(|r| r.bottom).unwrap_or(work.bottom)
    } else {
        unreserve();
        work.bottom
    };
    let w = (WIN_W * scale).round() as i32;
    let h = (WIN_H * scale).round() as i32;
    let _ = win.set_size(LogicalSize::new(WIN_W, WIN_H));
    let _ = win.set_position(PhysicalPosition::new(m.left + (m.right - m.left - w) / 2, bottom - h));
}

/// Called when the shell moves appbars or the display changes.
pub fn reposition() {
    if let Some(w) = APP.get().and_then(|a| a.get_webview_window(LABEL)) {
        place(&w);
    }
}

pub fn set_visible(visible: bool) {
    if let Some(w) = APP.get().and_then(|a| a.get_webview_window(LABEL)) {
        if let Ok(h) = w.hwnd() {
            unsafe {
                let _ = ShowWindow(h, if visible { SW_SHOWNOACTIVATE } else { SW_HIDE });
            }
        }
    }
}

fn start(app: &AppHandle) -> Result<(), String> {
    if let Some(w) = app.get_webview_window(LABEL) {
        place(&w);
        return Ok(());
    }
    let win = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::default())
        .title("Wisp bar")
        .inner_size(WIN_W, WIN_H)
        .decorations(false)
        .transparent(true)
        .shadow(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .resizable(false)
        .maximizable(false)
        .minimizable(false)
        .focused(false)
        .visible(false)
        .build()
        .map_err(|e| e.to_string())?;
    set_region_px(&win, &[]);
    place(&win);
    set_visible(true);
    crate::watcher::bar_hooks(true);
    start_volume_watch();
    Ok(())
}

pub fn stop(app: &AppHandle) {
    crate::watcher::bar_hooks(false);
    stop_volume_watch();
    unreserve();
    if let Some(w) = app.get_webview_window(LABEL) {
        let _ = w.destroy();
    }
}

/// Union of rectangles (logical px, relative to the window) as the clickable
/// and drawn area. Empty = nothing (hidden until the page reports its size).
fn set_region_px(win: &WebviewWindow, rects: &[[f64; 4]]) {
    let Ok(hwnd) = win.hwnd() else { return };
    let s = win.scale_factor().unwrap_or(1.0);
    unsafe {
        let rgn = CreateRectRgn(0, 0, 0, 0);
        for r in rects {
            let part = CreateRectRgn(
                (r[0] * s).round() as i32,
                (r[1] * s).round() as i32,
                ((r[0] + r[2]) * s).round() as i32,
                ((r[1] + r[3]) * s).round() as i32,
            );
            CombineRgn(Some(rgn), Some(rgn), Some(part), RGN_OR);
            let _ = DeleteObject(part.into());
        }
        SetWindowRgn(hwnd, Some(rgn), true);
    }
}

#[tauri::command]
pub fn bar_set_region(window: WebviewWindow, rects: Vec<[f64; 4]>) {
    set_region_px(&window, &rects);
}

// ---------- options ----------

#[tauri::command]
pub fn bar_options() -> Options {
    opts().lock().unwrap().clone()
}

/// Async: it may create the bar window (sync commands can deadlock doing that).
#[tauri::command]
pub async fn bar_set_options(app: AppHandle, options: Options) -> Result<(), String> {
    *opts().lock().unwrap() = options.clone();
    settings::set("bar", serde_json::to_value(&options).unwrap_or_default());
    if options.enabled {
        start(&app)?;
        reposition();
    } else {
        stop(&app);
    }
    apply_replace();
    Ok(())
}

/// Right-click menu on the bar: hide or bring back the Windows taskbar.
#[tauri::command]
pub fn bar_set_replace(on: bool) -> Options {
    let next = {
        let mut o = opts().lock().unwrap();
        o.replace = on;
        o.clone()
    };
    settings::set("bar", serde_json::to_value(&next).unwrap_or_default());
    apply_replace();
    next
}

/// Island geometry for placing the Start panel above it (physical px).
pub fn island_top_center() -> Option<(i32, i32)> {
    let w = APP.get()?.get_webview_window(LABEL)?;
    let pos = w.outer_position().ok()?;
    let size = w.outer_size().ok()?;
    let s = w.scale_factor().ok()?;
    Some((pos.x + size.width as i32 / 2, pos.y + size.height as i32 - (STRIP_H * s) as i32))
}

#[tauri::command]
pub fn bar_start(app: AppHandle) {
    crate::launcher::show_start(&app);
}

/// Open the normal Windows Start menu (exactly like tapping the Win key).
#[tauri::command]
pub fn bar_windows_start() {
    // Clicking this while Start is open already closes it (it lost focus);
    // don't open it again.
    if crate::watcher::start_was_just_open() {
        return;
    }
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, VK_LWIN,
    };
    let key = |up: bool| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT { wVk: VK_LWIN, dwFlags: if up { KEYEVENTF_KEYUP } else { Default::default() }, ..Default::default() },
        },
    };
    unsafe {
        SendInput(&[key(false), key(true)], size_of::<INPUT>() as i32);
    }
}

// ---------- windows ----------

#[derive(Serialize)]
pub struct BarWindows {
    windows: Vec<crate::launcher::Win>,
    active: i64,
}

#[tauri::command]
pub fn bar_windows() -> BarWindows {
    BarWindows { windows: crate::launcher::launcher_windows(), active: crate::watcher::prev_foreground() as i64 }
}

/// Click on a window button: focus it, or minimize it if it already had focus.
#[tauri::command]
pub fn bar_activate(hwnd: i64) {
    let t = HWND(hwnd as *mut _);
    unsafe {
        if crate::watcher::prev_foreground() == hwnd as isize && !IsIconic(t).as_bool() {
            let _ = ShowWindow(t, SW_MINIMIZE);
        } else {
            if IsIconic(t).as_bool() {
                let _ = ShowWindow(t, SW_RESTORE);
            }
            let _ = SetForegroundWindow(t);
        }
    }
}

/// Asks the window to close (same as its X button; it can still ask to save).
#[tauri::command]
pub fn bar_close(hwnd: i64) {
    unsafe {
        let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WM_CLOSE, WPARAM(0), LPARAM(0));
    }
}

/// Tray icons were added, changed or removed (tray.rs).
pub fn tray_changed() {
    if let Some(app) = APP.get() {
        let _ = app.emit_to(LABEL, "bar-tray", ());
    }
}

pub fn windows_changed() {
    if let Some(app) = APP.get() {
        let _ = app.emit_to(LABEL, "bar-windows", ());
    }
}

// ---------- status: battery + volume ----------

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    has_battery: bool,
    battery: u8,
    charging: bool,
    volume: Option<f32>,
    muted: bool,
}

unsafe fn endpoint() -> Option<IAudioEndpointVolume> {
    unsafe {
        let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        let dev = en.GetDefaultAudioEndpoint(eRender, eConsole).ok()?;
        dev.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None).ok()
    }
}

#[tauri::command]
pub fn bar_status() -> Status {
    let mut ps = SYSTEM_POWER_STATUS::default();
    let _ = unsafe { GetSystemPowerStatus(&mut ps) };
    let has_battery = ps.BatteryFlag != 128 && ps.BatteryFlag != 255 && ps.BatteryLifePercent != 255;
    let (volume, muted) = unsafe {
        match endpoint() {
            Some(ep) => (ep.GetMasterVolumeLevelScalar().ok(), ep.GetMute().map(|m| m.as_bool()).unwrap_or(false)),
            None => (None, false),
        }
    };
    Status { has_battery, battery: ps.BatteryLifePercent.min(100), charging: ps.ACLineStatus == 1, volume, muted }
}

/// "up" / "down" (2% steps) or "mute" (toggle).
#[tauri::command]
pub fn bar_volume(action: String) {
    unsafe {
        let Some(ep) = endpoint() else { return };
        match action.as_str() {
            "mute" => {
                let m = ep.GetMute().map(|m| m.as_bool()).unwrap_or(false);
                let _ = ep.SetMute(!m, std::ptr::null());
            }
            "up" | "down" => {
                let v = ep.GetMasterVolumeLevelScalar().unwrap_or(0.0);
                let next = if action == "up" { v + 0.02 } else { v - 0.02 }.clamp(0.0, 1.0);
                let _ = ep.SetMasterVolumeLevelScalar(next, std::ptr::null());
            }
            _ => {}
        }
    }
}

/// Windows' own quick settings flyout (Wi-Fi, Bluetooth, brightness…).
#[tauri::command]
pub fn bar_quick_settings(app: AppHandle) {
    use tauri_plugin_opener::OpenerExt;
    let _ = app.opener().open_url("ms-actioncenter:controlcenter/&showFooter=true", None::<&str>);
}

pub fn status_changed() {
    if let Some(app) = APP.get() {
        let _ = app.emit_to(LABEL, "bar-status", ());
    }
}

#[implement(IAudioEndpointVolumeCallback)]
struct VolumeWatch;

impl IAudioEndpointVolumeCallback_Impl for VolumeWatch_Impl {
    fn OnNotify(&self, _data: *mut AUDIO_VOLUME_NOTIFICATION_DATA) -> windows::core::Result<()> {
        status_changed();
        Ok(())
    }
}

/// A parked thread holds the Core Audio callback registration (no polling).
fn start_volume_watch() {
    if VOL_THREAD.lock().unwrap().is_some() {
        return;
    }
    VOL_STOP.store(false, Ordering::SeqCst);
    let t = std::thread::spawn(|| unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        if let Some(ep) = endpoint() {
            let cb: IAudioEndpointVolumeCallback = VolumeWatch.into();
            if ep.RegisterControlChangeNotify(&cb).is_ok() {
                while !VOL_STOP.load(Ordering::SeqCst) {
                    std::thread::park();
                }
                let _ = ep.UnregisterControlChangeNotify(&cb);
            }
        }
        CoUninitialize();
    });
    *VOL_THREAD.lock().unwrap() = Some(t.thread().clone());
}

fn stop_volume_watch() {
    VOL_STOP.store(true, Ordering::SeqCst);
    if let Some(t) = VOL_THREAD.lock().unwrap().take() {
        t.unpark();
    }
}

/// Volume slider in the quick settings panel (0..1).
#[tauri::command]
pub fn bar_set_volume(level: f32) {
    unsafe {
        if let Some(ep) = endpoint() {
            let _ = ep.SetMasterVolumeLevelScalar(level.clamp(0.0, 1.0), std::ptr::null());
            if level > 0.0 {
                let _ = ep.SetMute(false, std::ptr::null());
            }
        }
    }
}

// ---------- live previews (DWM thumbnails) ----------

static THUMBS: Mutex<Vec<isize>> = Mutex::new(Vec::new());

#[derive(Deserialize)]
pub struct PreviewSlot {
    hwnd: i64,
    rect: [f64; 4], // logical px inside the bar window
}

/// Show live thumbnails of windows in the given slots. DWM draws them (and
/// keeps them live) itself, so this costs Wisp nothing per frame.
#[tauri::command]
pub fn bar_preview_show(window: WebviewWindow, slots: Vec<PreviewSlot>) {
    use windows::Win32::Graphics::Dwm::*;
    bar_preview_hide();
    let Ok(dest) = window.hwnd() else { return };
    let s = window.scale_factor().unwrap_or(1.0);
    let mut thumbs = THUMBS.lock().unwrap();
    for slot in slots {
        unsafe {
            let Ok(id) = DwmRegisterThumbnail(dest, HWND(slot.hwnd as *mut _)) else { continue };
            let [x, y, w, h] = slot.rect.map(|v| (v * s).round() as i32);
            // Fit the source inside the slot, keeping its shape.
            let src = DwmQueryThumbnailSourceSize(id).unwrap_or(windows::Win32::Foundation::SIZE { cx: w, cy: h });
            let k = (w as f64 / src.cx.max(1) as f64).min(h as f64 / src.cy.max(1) as f64);
            let (tw, th) = ((src.cx as f64 * k) as i32, (src.cy as f64 * k) as i32);
            let (tx, ty) = (x + (w - tw) / 2, y + (h - th) / 2);
            let props = DWM_THUMBNAIL_PROPERTIES {
                dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_VISIBLE | DWM_TNP_SOURCECLIENTAREAONLY | DWM_TNP_OPACITY,
                rcDestination: RECT { left: tx, top: ty, right: tx + tw, bottom: ty + th },
                opacity: 255,
                fVisible: true.into(),
                fSourceClientAreaOnly: false.into(),
                ..Default::default()
            };
            let _ = DwmUpdateThumbnailProperties(id, &props);
            thumbs.push(id);
        }
    }
}

#[tauri::command]
pub fn bar_preview_hide() {
    use windows::Win32::Graphics::Dwm::DwmUnregisterThumbnail;
    for id in THUMBS.lock().unwrap().drain(..) {
        unsafe {
            let _ = DwmUnregisterThumbnail(id);
        }
    }
}

// ---------- pins ----------

#[derive(Serialize)]
pub struct TaskbarPin {
    name: String,
    lnk: String,
    target: String,
}

/// The apps pinned on the Windows taskbar (its shortcut folder), so the bar
/// can start with the same pins. Read-only; Store-app pins aren't shortcuts
/// and are skipped.
#[tauri::command]
pub async fn bar_taskbar_pins() -> Vec<TaskbarPin> {
    let Some(dir) = std::env::var_os("APPDATA")
        .map(|a| std::path::PathBuf::from(a).join(r"Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar"))
    else {
        return vec![];
    };
    let lnks: Vec<std::path::PathBuf> = std::fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk")))
        .collect();
    crate::launcher::sta(move || {
        lnks.into_iter()
            .map(|p| TaskbarPin {
                name: p.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default(),
                target: unsafe { shortcut_target(&p) }.unwrap_or_default(),
                lnk: p.to_string_lossy().to_string(),
            })
            .collect()
    })
}

/// Target path of a .lnk (IShellLink), e.g. C:\...\brave.exe.
unsafe fn shortcut_target(lnk: &std::path::Path) -> Option<String> {
    use windows::core::{Interface, HSTRING};
    use windows::Win32::System::Com::{IPersistFile, STGM_READ};
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, windows::Win32::System::Com::CLSCTX_INPROC_SERVER).ok()?;
        link.cast::<IPersistFile>().ok()?.Load(&HSTRING::from(lnk.as_os_str()), STGM_READ).ok()?;
        let mut buf = [0u16; 520];
        link.GetPath(&mut buf, std::ptr::null_mut(), 0).ok()?;
        let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        let s = String::from_utf16_lossy(&buf[..n]);
        (!s.is_empty()).then_some(s)
    }
}

/// On quit: give the reserved strip back.
pub fn shutdown() {
    unreserve();
}
