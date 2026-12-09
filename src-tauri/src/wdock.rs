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
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CombineRgn, CreateRectRgn, CreateRoundRectRgn, DeleteObject, GetMonitorInfoW, MonitorFromPoint, SetWindowRgn, MONITORINFO,
    MONITOR_DEFAULTTOPRIMARY, RGN_OR,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{SHAppBarMessage, ABE_BOTTOM, ABM_QUERYPOS, ABM_SETPOS};
use windows::Win32::UI::WindowsAndMessaging::*;

pub const LABEL: &str = "wdock";
const WIN_H: f64 = 210.0; // the dock plus room above it for magnified icons, menus and previews
const STRIP_H: f64 = 74.0; // reserved at the bottom: maximized windows stop above the dock

static APP: OnceLock<AppHandle> = OnceLock::new();
static RESERVED: AtomicBool = AtomicBool::new(false);
static GLASS: AtomicIsize = AtomicIsize::new(0);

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
}

fn unreserve() {
    if RESERVED.swap(false, Ordering::SeqCst) {
        crate::watcher::reset_appbar();
    }
}

fn place(win: &WebviewWindow) {
    let scale = win.scale_factor().unwrap_or(1.0);
    let (m, _) = monitor();
    reserve_strip((STRIP_H * scale).round() as i32);
    let width = (m.right - m.left) as f64 / scale;
    let h = (WIN_H * scale).round() as i32;
    let _ = win.set_size(LogicalSize::new(width, WIN_H));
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
                let g = GLASS.load(Ordering::SeqCst);
                if g != 0 {
                    let _ = ShowWindow(HWND(g as _), if visible { SW_SHOWNOACTIVATE } else { SW_HIDE });
                }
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
    set_region_px(&win, &[]);
    place(&win);
    glass_start();
    set_visible(true);
    crate::watcher::dock_hooks(true);
    Ok(())
}

fn stop(app: &AppHandle) {
    crate::watcher::dock_hooks(false);
    unreserve();
    glass_stop();
    if let Some(w) = app.get_webview_window(LABEL) {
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

// ---------- glass behind the dock ----------

/// Windows 11's own acrylic ("transient window" backdrop, the one menus
/// and flyouts use) on the glass window, light or dark to match the theme.
fn set_backdrop(hwnd: HWND, dark: bool) {
    use windows::Win32::Graphics::Dwm::{
        DwmExtendFrameIntoClientArea, DwmSetWindowAttribute, DWMSBT_TRANSIENTWINDOW, DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE,
    };
    use windows::Win32::UI::Controls::MARGINS;
    unsafe {
        let dark: i32 = dark as i32;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark as *const _ as *const _, 4);
        let kind = DWMSBT_TRANSIENTWINDOW;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_SYSTEMBACKDROP_TYPE, &kind as *const _ as *const _, 4);
        let _ = DwmExtendFrameIntoClientArea(hwnd, &MARGINS { cxLeftWidth: -1, cxRightWidth: -1, cyTopHeight: -1, cyBottomHeight: -1 });
    }
}

/// Dark glass unless the theme's tint is a light colour.
fn glass_dark() -> bool {
    let t = crate::dock::options().theme;
    let n = u32::from_str_radix(t.tint.trim_start_matches('#'), 16).unwrap_or(0x1c1c1e);
    let luma = 0.2126 * ((n >> 16) & 255) as f64 + 0.7152 * ((n >> 8) & 255) as f64 + 0.0722 * (n & 255) as f64;
    luma <= 150.0 || t.alpha < 0.25
}

unsafe extern "system" fn glass_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            // Black = see-through here: the backdrop shows.
            use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, FillRect, GetStockObject, BLACK_BRUSH, HBRUSH, PAINTSTRUCT};
            unsafe {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut ps);
                FillRect(dc, &ps.rcPaint, HBRUSH(GetStockObject(BLACK_BRUSH).0));
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

fn glass_start() {
    if GLASS.load(Ordering::SeqCst) != 0 {
        return;
    }
    std::thread::spawn(|| unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let class = w!("WispDockGlass");
        let wc = WNDCLASSW { lpfnWndProc: Some(glass_proc), hInstance: hinst.into(), lpszClassName: class, ..Default::default() };
        RegisterClassW(&wc);
        let Ok(hwnd) = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST,
            class,
            w!("Wisp dock glass"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinst.into()),
            None,
        ) else {
            return;
        };
        set_backdrop(hwnd, glass_dark());
        GLASS.store(hwnd.0 as isize, Ordering::SeqCst);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            DispatchMessageW(&msg);
        }
    });
}

fn glass_stop() {
    let g = GLASS.swap(0, Ordering::SeqCst);
    if g != 0 {
        unsafe {
            let _ = PostMessageW(Some(HWND(g as _)), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }
}

/// Put the glass behind the dock's pill: `rect` in logical px inside the dock
/// window, `radius` its corner radius. An empty rect hides it.
#[tauri::command]
pub fn wdock_set_glass(window: WebviewWindow, rect: [f64; 4], radius: f64) {
    let g = GLASS.load(Ordering::SeqCst);
    if g == 0 {
        return;
    }
    let glass = HWND(g as _);
    let s = window.scale_factor().unwrap_or(1.0);
    let Ok(origin) = window.outer_position() else { return };
    let [x, y, w, h] = rect.map(|v| (v * s).round() as i32);
    unsafe {
        if w <= 0 || h <= 0 {
            let _ = ShowWindow(glass, SW_HIDE);
            return;
        }
        let r = (radius * s * 2.0).round() as i32;
        let rgn = CreateRoundRectRgn(0, 0, w + 1, h + 1, r, r);
        SetWindowRgn(glass, Some(rgn), false);
        // Just below the dock window, so the dock draws on top of it.
        let after = window.hwnd().ok();
        let _ = SetWindowPos(glass, after, origin.x + x, origin.y + y, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
    }
}

/// Theme changed in Settings: retint the glass.
pub fn retint() {
    let g = GLASS.load(Ordering::SeqCst);
    if g != 0 {
        set_backdrop(HWND(g as _), glass_dark());
    }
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
    DockWindows { windows: crate::launcher::launcher_windows(), active: crate::watcher::prev_foreground() as i64 }
}

/// Click on an app: focus its window, or minimize it if it already had focus.
#[tauri::command]
pub fn wdock_activate(hwnd: i64) {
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

