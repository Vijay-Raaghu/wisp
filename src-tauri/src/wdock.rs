//! Wisp dock: Wisp's own macOS-style dock in place of the Windows taskbar
//! (Settings -> Taskbar -> Wisp dock). The other choices (the Windows taskbar,
//! or the restyled one in dock.rs) stay available.
//!
//! - The Windows taskbar is hidden while it's on (taskbar.rs: reversible with
//!   the setting, on quit, and by the uninstaller).
//! - One transparent window across the bottom of the primary monitor; a
//!   window region keeps everything but the dock (and an open menu or preview)
//!   click-through. It's taller than the dock so icons can grow above it.
//! - Real glass: a separate small window behind the dock blurs the wallpaper
//!   (DWM acrylic), shaped to the dock's pill, so the blur never covers the
//!   room above it.
//! - A bottom strip is reserved so maximized windows stop above the dock.
//! - Window list updates from WinEvent hooks (watcher.rs). No polling.
//! Ideas from Muelle (MIT, see NOTICE.md).

use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::OnceLock;

use serde::Serialize;
use tauri::{AppHandle, Emitter, LogicalSize, Manager, PhysicalPosition, WebviewUrl, WebviewWindow, WebviewWindowBuilder};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CombineRgn, CreateRectRgn, DeleteObject, GetMonitorInfoW, MonitorFromPoint, SetWindowRgn, MONITORINFO,
    MONITOR_DEFAULTTOPRIMARY, RGN_OR,
};
use windows::Win32::UI::Shell::{SHAppBarMessage, ABE_BOTTOM, ABM_QUERYPOS, ABM_SETPOS};
use windows::Win32::UI::WindowsAndMessaging::*;

pub const LABEL: &str = "wdock";
const WIN_H: f64 = 300.0; // the dock plus room above it for magnified icons, menus and previews
const STRIP_H: f64 = 74.0; // reserved at the bottom: maximized windows stop above the dock

static APP: OnceLock<AppHandle> = OnceLock::new();
static RESERVED: AtomicBool = AtomicBool::new(false);
static GLASS: AtomicIsize = AtomicIsize::new(0);

/// The dock window (the genie flies just below it).
pub fn hwnd() -> Option<HWND> {
    APP.get()?.get_webview_window(LABEL)?.hwnd().ok()
}

pub fn enabled() -> bool {
    crate::dock::options().own
}

pub fn init(app: &AppHandle) {
    let _ = APP.set(app.clone());
    if enabled() {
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

fn reserve_strip(height: i32) {
    let Some(hwnd) = crate::watcher::hwnd() else { return };
    let (m, work) = monitor();
    if RESERVED.load(Ordering::SeqCst) && work.bottom == m.bottom - height {
        return; // already ours: asking again has Explorer lay out every window again
    }
    let mut abd = crate::watcher::appbar_data(hwnd);
    abd.uEdge = ABE_BOTTOM;
    abd.rc = RECT { left: m.left, right: m.right, top: m.bottom - height, bottom: m.bottom };
    unsafe {
        SHAppBarMessage(ABM_QUERYPOS, &mut abd);
        abd.rc.top = abd.rc.bottom - height;
        SHAppBarMessage(ABM_SETPOS, &mut abd);
    }
    RESERVED.store(true, Ordering::SeqCst);
}

fn unreserve() {
    if RESERVED.swap(false, Ordering::SeqCst) {
        crate::watcher::reset_appbar();
    }
}

fn place(win: &WebviewWindow) {
    let scale = win.scale_factor().unwrap_or(1.0);
    let (m, _) = monitor();
    if crate::dock::options().autohide {
        unreserve(); // it slides away, so windows can use the whole screen
    } else {
        reserve_strip((STRIP_H * scale).round() as i32);
    }
    let width = (m.right - m.left) as f64 / scale;
    let h = (WIN_H * scale).round() as i32;
    let _ = win.set_size(LogicalSize::new(width, WIN_H));
    if let Ok(hwnd) = win.hwnd() {
        crate::pin::set(hwnd, m.left, m.bottom - h);
    }
    let _ = win.set_position(PhysicalPosition::new(m.left, m.bottom - h));
}

/// The shell moved appbars or the display changed.
pub fn reposition() {
    if let Some(w) = APP.get().and_then(|a| a.get_webview_window(LABEL)) {
        place(&w);
        let _ = w.emit("wdock-placed", ());
    }
}

/// Hidden over fullscreen apps (watcher.rs).
pub fn set_visible(visible: bool) {
    if let Some(w) = APP.get().and_then(|a| a.get_webview_window(LABEL)) {
        if let Ok(h) = w.hwnd() {
            unsafe {
                let _ = ShowWindow(h, if visible { SW_SHOWNOACTIVATE } else { SW_HIDE });
                if !visible {
                    crate::glass::show(GLASS.load(Ordering::SeqCst), false);
                }
            }
            if visible {
                // The page puts the glass where the dock is now (it may be
                // tucked away, so just showing the old spot would be wrong).
                let _ = w.emit("wdock-placed", ());
            }
        }
    }
}

fn start(app: &AppHandle) -> Result<(), String> {
    crate::taskbar::request(true);
    if let Some(w) = app.get_webview_window(LABEL) {
        place(&w);
        return Ok(());
    }
    let win = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::default())
        .title("Wisp dock")
        .inner_size(1200.0, WIN_H)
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
    crate::notch::no_caption(&win);
    set_region_px(&win, &[]);
    place(&win);
    glass_start();
    set_visible(true);
    crate::watcher::dock_hooks(true);
    Ok(())
}

fn stop(app: &AppHandle) {
    crate::genie::uncalm_all();
    crate::watcher::dock_hooks(false);
    unreserve();
    glass_stop();
    if let Some(w) = app.get_webview_window(LABEL) {
        if let Ok(h) = w.hwnd() {
            crate::pin::clear(h);
        }
        let _ = w.destroy();
    }
    if crate::taskbar::is_hidden() {
        crate::taskbar::request(false);
    }
}

/// Turn the Wisp dock on or off to match the saved options.
pub fn apply(app: &AppHandle) -> Result<(), String> {
    if enabled() {
        start(app)
    } else {
        stop(app);
        Ok(())
    }
}

/// On quit: give the reserved strip back (taskbar.rs restores the taskbar).
pub fn shutdown() {
    crate::genie::uncalm_all();
    unreserve();
    glass_stop();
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
pub fn wdock_set_region(window: WebviewWindow, rects: Vec<[f64; 4]>) {
    set_region_px(&window, &rects);
}

// ---------- glass behind the dock (glass.rs) ----------

/// The dock theme's tint over the blur.
fn glass_argb() -> u32 {
    let t = crate::dock::options().theme.effective();
    let a = if t.glass { t.alpha.clamp(0.0, 1.0) * 0.55 + 0.1 } else { t.alpha };
    crate::glass::argb(a, crate::glass::hex(&t.tint))
}

fn glass_start() {
    if GLASS.load(Ordering::SeqCst) == 0 {
        if let Some(h) = crate::glass::create(glass_argb(), crate::dock::options().theme.blur) {
            GLASS.store(h, Ordering::SeqCst);
        }
    }
}

fn glass_stop() {
    crate::glass::destroy(GLASS.swap(0, Ordering::SeqCst));
}

/// Put the glass behind the dock's pill: `rect` in logical px inside the dock
/// window, `radius` its corner radius. An empty rect hides it.
#[tauri::command]
pub fn wdock_set_glass(window: WebviewWindow, rect: [f64; 4], radius: f64) {
    let g = GLASS.load(Ordering::SeqCst);
    if g == 0 {
        return;
    }
    let s = window.scale_factor().unwrap_or(1.0);
    let Ok(origin) = window.outer_position() else { return };
    let [x, y, w, h] = rect.map(|v| (v * s).round() as i32);
    if w <= 0 || h <= 0 {
        crate::glass::show(g, false);
        return;
    }
    // Not while the dock itself is hidden (fullscreen app).
    if window.hwnd().is_ok_and(|h| unsafe { !IsWindowVisible(h).as_bool() }) {
        return;
    }
    let r = (radius * s) as f32;
    crate::glass::clip(g, crate::glass::Clip { x: 0.0, y: 0.0, w: w as f32, h: h as f32, r, ms: 0, ease: [0.0; 4] });
    // Just below the dock window, so the dock draws on top of it.
    crate::glass::place(g, window.hwnd().ok(), origin.x + x, origin.y + y, w, h);
}

/// Theme changed in Settings (or the wallpaper's colour): retint the glass.
pub fn retint() {
    crate::glass::tint(GLASS.load(Ordering::SeqCst), glass_argb());
    crate::glass::blur(GLASS.load(Ordering::SeqCst), crate::dock::options().theme.blur);
    if let Some(app) = APP.get() {
        let _ = app.emit_to(LABEL, "wdock-theme", ());
    }
}

// ---------- windows, pins, Start ----------

#[derive(Serialize)]
pub struct DockWindows {
    windows: Vec<crate::launcher::Win>,
    active: i64,
}

#[tauri::command]
pub fn wdock_windows() -> DockWindows {
    let windows = crate::launcher::launcher_windows();
    let ids: Vec<isize> = windows.iter().map(|w| w.hwnd as isize).collect();
    crate::genie::calm(&ids);
    crate::genie::prune(&ids);
    // With an app's dialog in front, its app is the active one.
    let front = crate::watcher::dock_front();
    let active = crate::launcher::listed_for(HWND(front as *mut _), &ids).unwrap_or(front);
    DockWindows { windows, active: active as i64 }
}

/// Where each window's dock icon is (logical px inside the dock window), so
/// the genie knows where to fly.
#[tauri::command]
pub fn wdock_slots(window: WebviewWindow, slots: Vec<(i64, [f64; 4])>) {
    let s = window.scale_factor().unwrap_or(1.0);
    let Ok(o) = window.outer_position() else { return };
    let map = slots
        .into_iter()
        .map(|(h, r)| {
            let [x, y, w, hgt] = r.map(|v| (v * s).round() as i32);
            (h as isize, RECT { left: o.x + x, top: o.y + y, right: o.x + x + w, bottom: o.y + y + hgt })
        })
        .collect();
    crate::genie::set_slots(map);
}

/// Click on an app: focus its window, or minimize it if it already had focus.
/// An app waiting on a message shows that message instead of minimizing.
/// (Off the main thread: an app that isn't answering would hold up all of Wisp.)
#[tauri::command(async)]
pub fn wdock_activate(hwnd: i64) {
    let t = HWND(hwnd as *mut _);
    unsafe {
        let front = HWND(crate::watcher::dock_front() as *mut _);
        let in_front = crate::launcher::listed_for(front, &[hwnd as isize]).is_some();
        if in_front && !IsIconic(t).as_bool() && windows::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled(t).as_bool() {
            let _ = ShowWindow(t, SW_MINIMIZE);
        } else if IsIconic(t).as_bool() && crate::genie::restore(t) {
            // flies out of the dock, then restores itself
        } else {
            if IsIconic(t).as_bool() {
                let _ = ShowWindow(t, SW_RESTORE);
            }
            crate::launcher::bring_forward(t);
        }
    }
}

/// Asks the window to close (same as its X button; it can still ask to save).
#[tauri::command]
pub fn wdock_close(hwnd: i64) {
    unsafe {
        let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WM_CLOSE, WPARAM(0), LPARAM(0));
    }
}

/// The normal Windows Start menu (like pressing the Win key).
#[tauri::command]
pub fn wdock_start() {
    // Clicking this while Start is open already closed it (it lost focus).
    if crate::watcher::start_was_just_open() {
        return;
    }
    use windows::Win32::UI::Input::KeyboardAndMouse::{SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, VK_LWIN};
    let key = |up: bool| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VK_LWIN, dwFlags: if up { KEYEVENTF_KEYUP } else { Default::default() }, ..Default::default() } },
    };
    unsafe {
        SendInput(&[key(false), key(true)], size_of::<INPUT>() as i32);
    }
}

/// Windows appeared, closed, changed title or focus (watcher hooks, debounced).
pub fn windows_changed() {
    if let Some(app) = APP.get() {
        let _ = app.emit_to(LABEL, "wdock-windows", ());
    }
}

#[derive(Serialize)]
pub struct TaskbarPin {
    name: String,
    lnk: String,
    target: String,
}

/// The apps pinned on the Windows taskbar, so the dock starts with the same
/// pins. Read-only; Store-app pins aren't shortcuts and are skipped.
#[tauri::command]
pub async fn wdock_taskbar_pins() -> Vec<TaskbarPin> {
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
    use windows::Win32::System::Com::{CoCreateInstance, IPersistFile, CLSCTX_INPROC_SERVER, STGM_READ};
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        link.cast::<IPersistFile>().ok()?.Load(&HSTRING::from(lnk.as_os_str()), STGM_READ).ok()?;
        let mut buf = [0u16; 520];
        link.GetPath(&mut buf, std::ptr::null_mut(), 0).ok()?;
        let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        let s = String::from_utf16_lossy(&buf[..n]);
        (!s.is_empty()).then_some(s)
    }
}

// ---------- live window previews (DWM thumbnails) ----------

static THUMBS: std::sync::Mutex<Vec<isize>> = std::sync::Mutex::new(Vec::new());

/// Live pictures of windows in the given slots (logical px inside the dock
/// window). DWM draws them and keeps them live, so they cost Wisp nothing per
/// frame. Replaces the ones shown before.
#[tauri::command]
pub fn wdock_preview_show(window: WebviewWindow, slots: Vec<(i64, [f64; 4])>) {
    use windows::Win32::Graphics::Dwm::*;
    wdock_preview_hide();
    let Ok(dest) = window.hwnd() else { return };
    let s = window.scale_factor().unwrap_or(1.0);
    let mut thumbs = THUMBS.lock().unwrap();
    for (h, rect) in slots {
        unsafe {
            let Ok(id) = DwmRegisterThumbnail(dest, HWND(h as *mut _)) else { continue };
            thumbs.push(id);
            let [x, y, w, hgt] = rect.map(|v| (v * s).round() as i32);
            let src = DwmQueryThumbnailSourceSize(id).unwrap_or_default();
            if src.cx <= 0 || src.cy <= 0 {
                continue;
            }
            // Fitted, centered, never enlarged.
            let k = (w as f64 / src.cx as f64).min(hgt as f64 / src.cy as f64).min(1.0);
            let (tw, th) = ((src.cx as f64 * k) as i32, (src.cy as f64 * k) as i32);
            let (tx, ty) = (x + (w - tw) / 2, y + (hgt - th) / 2);
            let props = DWM_THUMBNAIL_PROPERTIES {
                dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_VISIBLE | DWM_TNP_OPACITY | DWM_TNP_SOURCECLIENTAREAONLY,
                rcDestination: RECT { left: tx, top: ty, right: tx + tw, bottom: ty + th },
                opacity: 255,
                fVisible: true.into(),
                fSourceClientAreaOnly: false.into(),
                ..Default::default()
            };
            let _ = DwmUpdateThumbnailProperties(id, &props);
        }
    }
}

#[tauri::command]
pub fn wdock_preview_hide() {
    for id in THUMBS.lock().unwrap().drain(..) {
        unsafe {
            let _ = windows::Win32::Graphics::Dwm::DwmUnregisterThumbnail(id);
        }
    }
}
