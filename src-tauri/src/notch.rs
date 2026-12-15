//! The notch window: frameless, transparent, always on top, top-center of the
//! primary monitor. The window keeps one fixed size; a Win32 window region
//! limits drawing and hit-testing to the visible pill, so everything else is
//! click-through. The frontend widens the region before it expands and shrinks
//! it after it collapses.

use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, LogicalSize, Manager, PhysicalPosition, WebviewUrl, WebviewWindow, WebviewWindowBuilder};
use windows::Win32::Graphics::Gdi::{CreateRectRgn, SetWindowRgn};
use windows::Win32::UI::WindowsAndMessaging::{SetForegroundWindow, ShowWindow, SW_HIDE, SW_SHOWNOACTIVATE};

pub const LABEL: &str = "notch";
/// Full window size in logical px (the largest the notch can grow).
const WIN_W: f64 = 500.0;
const WIN_H: f64 = 300.0;
/// Collapsed pill, must match `COLLAPSED` in src/notch.ts.
const PILL_W: f64 = 210.0; // the floating island
const PILL_H: f64 = 38.0; // 32 px island + the 6 px gap above it

static APP: OnceLock<AppHandle> = OnceLock::new();
/// Glass behind the notch (glass.rs), only while a glass theme is picked.
static GLASS: AtomicIsize = AtomicIsize::new(0);
static OPEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn create(app: &AppHandle) -> tauri::Result<()> {
    let win = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::default())
        .title("Wisp")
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
        .build()?;

    let _ = APP.set(app.clone());
    no_caption(&win);
    // Layered (fully opaque) so the collapsed island can let clicks through.
    if let Ok(h) = win.hwnd() {
        unsafe {
            use windows::Win32::UI::WindowsAndMessaging::*;
            let ex = GetWindowLongW(h, GWL_EXSTYLE) as u32;
            SetWindowLongW(h, GWL_EXSTYLE, (ex | WS_EX_LAYERED.0) as i32);
            let _ = SetLayeredWindowAttributes(h, windows::Win32::Foundation::COLORREF(0), 255, LWA_ALPHA);
        }
    }
    hot_start();
    place(&win);
    set_region(&win, PILL_W, PILL_H)?;
    show(&win, true);
    retheme();

    let w = win.clone();
    let handle = app.clone();
    win.on_window_event(move |e| match e {
        tauri::WindowEvent::ScaleFactorChanged { .. } => place(&w),
        // Closing the notch (e.g. WM_CLOSE) quits Wisp cleanly.
        tauri::WindowEvent::CloseRequested { .. } => handle.exit(0),
        _ => {}
    });
    Ok(())
}

/// Center at the top of the primary monitor.
pub fn place(win: &WebviewWindow) {
    let Ok(Some(m)) = win.primary_monitor() else { return };
    let scale = m.scale_factor();
    let w = (WIN_W * scale).round() as i32;
    let x = m.position().x + (m.size().width as i32 - w) / 2;
    let _ = win.set_size(LogicalSize::new(WIN_W, WIN_H));
    let _ = win.set_position(PhysicalPosition::new(x, m.position().y));
    place_glass(win);
    place_hot(m.position().x + m.size().width as i32 / 2, m.position().y, scale);
}

/// Show or hide without stealing focus from whatever app is active.
pub fn show(win: &WebviewWindow, visible: bool) {
    if let Ok(hwnd) = win.hwnd() {
        unsafe {
            let _ = ShowWindow(hwnd, if visible { SW_SHOWNOACTIVATE } else { SW_HIDE });
        }
    }
    crate::glass::show(GLASS.load(Ordering::SeqCst), visible);
    hot_show(visible && COLLAPSED.load(Ordering::SeqCst));
    let _ = win.emit("notch-visible", visible);
}

fn set_region(win: &WebviewWindow, w: f64, h: f64) -> tauri::Result<()> {
    // Collapsed: the island lets clicks through to whatever is under it (a
    // browser tab, a window's close button); the top-edge strip opens it.
    let collapsed = w <= PILL_W + 0.5 && h <= PILL_H + 0.5;
    COLLAPSED.store(collapsed, Ordering::SeqCst);
    set_clickthrough(win, collapsed);
    hot_show(collapsed && win.is_visible().unwrap_or(true));
    let scale = win.scale_factor()?;
    let total = (WIN_W * scale).round() as i32;
    let pw = (w.clamp(1.0, WIN_W) * scale).round() as i32;
    let ph = (h.clamp(1.0, WIN_H) * scale).round() as i32;
    let x = (total - pw) / 2;
    let hwnd = win.hwnd()?;
    unsafe {
        // The system owns the region after SetWindowRgn succeeds.
        let rgn = CreateRectRgn(x, 0, x + pw, ph);
        SetWindowRgn(hwnd, Some(rgn), true);
    }
    Ok(())
}

/// Take keyboard focus (typing a note), or give it back to the app you were
/// in when the notch collapses. WebView2 activates the window on any click,
/// so giving focus back is what keeps Ctrl+V working after a clipboard click.
#[tauri::command]
pub fn notch_focus(window: WebviewWindow, take: bool) {
    let Ok(hwnd) = window.hwnd() else { return };
    if take {
        unsafe {
            let _ = SetForegroundWindow(hwnd);
        }
    } else {
        crate::watcher::restore_foreground(hwnd);
    }
}

/// Make the notch vanish instantly (empty region, no hide animation) so the
/// picker / snip capture doesn't include it; `false` restores the pill.
pub fn vanish(win: &WebviewWindow, gone: bool) {
    crate::glass::show(GLASS.load(Ordering::SeqCst), !gone);
    if !gone {
        let _ = set_region(win, PILL_W, PILL_H);
        return;
    }
    if let Ok(hwnd) = win.hwnd() {
        unsafe {
            let rgn = CreateRectRgn(0, 0, 0, 0);
            SetWindowRgn(hwnd, Some(rgn), true);
        }
    }
}

/// Called by the frontend with the logical size of the visible shape.
#[tauri::command]
pub fn notch_set_region(window: WebviewWindow, w: f64, h: f64) -> Result<(), String> {
    set_region(&window, w, h).map_err(|e| e.to_string())
}

// ---------- theme ----------

const THEME_KEY: &str = "notchTheme";

/// The notch's look (Settings -> Notch), separate from the taskbar's.
#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase", default)]
pub struct NotchTheme {
    /// "black", the taskbar's presets, "wallpaper" or "custom".
    pub preset: String,
    pub glass: bool,
    pub tint: String,
    pub alpha: f64,
    /// Extra blur on the glass, 0..1.
    pub blur: f64,
}

impl Default for NotchTheme {
    fn default() -> Self {
        NotchTheme { preset: "black".into(), glass: false, tint: "#000000".into(), alpha: 1.0, blur: 0.0 }
    }
}

fn theme() -> NotchTheme {
    crate::settings::load().get(THEME_KEY).and_then(|v| serde_json::from_value(v.clone()).ok()).unwrap_or_default()
}

/// With "Match wallpaper" the colour comes from the wallpaper. Glass gets a
/// stronger tint than the dock: the notch is full of text.
fn effective(t: &NotchTheme) -> NotchTheme {
    if t.preset != "wallpaper" {
        return t.clone();
    }
    // The wallpaper gives the colour; the strength and blur stay the user's.
    let l = crate::theme::wallpaper_look();
    NotchTheme { glass: true, tint: format!("#{:06x}", l.tint), ..t.clone() }
}

fn is_light(t: &NotchTheme) -> bool {
    let n = crate::glass::hex(&t.tint);
    let luma = 0.2126 * ((n >> 16) & 255) as f64 + 0.7152 * ((n >> 8) & 255) as f64 + 0.0722 * (n & 255) as f64;
    luma > 150.0 && t.alpha >= 0.25
}

fn glass_argb(t: &NotchTheme) -> u32 {
    crate::glass::argb(t.alpha.clamp(0.0, 1.0) * 0.6 + 0.3, crate::glass::hex(&t.tint))
}

/// The island or the open panel, in physical px inside the notch window
/// (matches the CSS clip-path in App.css, with the same curves).
fn glass_clip(win: &WebviewWindow, open: bool, animate: bool) -> crate::glass::Clip {
    let s = win.scale_factor().unwrap_or(1.0) as f32;
    let (x, y, w, h, r) = if open { (10.0, 6.0, 480.0, 280.0, 24.0) } else { (145.0, 6.0, 210.0, 32.0, 16.0) };
    let (ms, ease) = match (animate, open) {
        (false, _) => (0, [0.0; 4]),
        (true, true) if crate::lively::enabled() => (420, [0.34, 1.32, 0.64, 1.0]),
        (true, true) => (380, [0.18, 0.95, 0.28, 1.04]),
        (true, false) => (240, [0.2, 0.0, 0.0, 1.0]),
    };
    crate::glass::Clip { x: x * s, y: y * s, w: w * s, h: h * s, r: r * s, ms, ease }
}

fn place_glass(win: &WebviewWindow) {
    let g = GLASS.load(Ordering::SeqCst);
    if g == 0 {
        return;
    }
    let (Ok(pos), Ok(size)) = (win.outer_position(), win.outer_size()) else { return };
    crate::glass::clip(g, glass_clip(win, OPEN.load(Ordering::SeqCst), false));
    crate::glass::place(g, win.hwnd().ok(), pos.x, pos.y, size.width as i32, size.height as i32);
}

/// Apply the saved theme: glass on or off, tint, and tell the page.
pub fn retheme() {
    let Some(win) = APP.get().and_then(|a| a.get_webview_window(LABEL)) else { return };
    let t = effective(&theme());
    let g = GLASS.load(Ordering::SeqCst);
    if t.glass {
        if g == 0 {
            if let Some(h) = crate::glass::create(glass_argb(&t), t.blur) {
                GLASS.store(h, Ordering::SeqCst);
                place_glass(&win);
            }
        } else {
            crate::glass::tint(g, glass_argb(&t));
            crate::glass::blur(g, t.blur);
        }
    } else {
        crate::glass::destroy(GLASS.swap(0, Ordering::SeqCst));
    }
    let _ = win.emit("notch-theme", ());
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ThemeState {
    /// As saved (Settings edits this).
    theme: NotchTheme,
    /// As drawn (wallpaper colour filled in).
    look: NotchTheme,
    light: bool,
}

#[tauri::command]
pub fn notch_theme() -> ThemeState {
    let theme = theme();
    let look = effective(&theme);
    let light = is_light(&look);
    ThemeState { theme, look, light }
}

#[tauri::command]
pub fn notch_set_theme(theme: NotchTheme) {
    crate::settings::set(THEME_KEY, serde_json::to_value(theme).unwrap_or_default());
    retheme();
}

/// The page opens or closes the island: the glass morphs with it.
#[tauri::command]
pub fn notch_glass(window: WebviewWindow, open: bool) {
    OPEN.store(open, Ordering::SeqCst);
    let g = GLASS.load(Ordering::SeqCst);
    if g != 0 {
        crate::glass::clip(g, glass_clip(&window, open, true));
    }
}

// ---------- click-through island + top-edge hot zone ----------

static COLLAPSED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
static HOT: AtomicIsize = AtomicIsize::new(0);
const HOT_W: f64 = PILL_W + 40.0; // a bit wider than the island
const HOT_H: f64 = 3.0;

fn set_clickthrough(win: &WebviewWindow, on: bool) {
    use windows::Win32::UI::WindowsAndMessaging::{GetWindowLongW, SetWindowLongW, GWL_EXSTYLE, WS_EX_TRANSPARENT};
    let Ok(h) = win.hwnd() else { return };
    unsafe {
        let ex = GetWindowLongW(h, GWL_EXSTYLE) as u32;
        let next = if on { ex | WS_EX_TRANSPARENT.0 } else { ex & !WS_EX_TRANSPARENT.0 };
        if next != ex {
            SetWindowLongW(h, GWL_EXSTYLE, next as i32);
        }
    }
}

fn hot_show(visible: bool) {
    let h = HOT.load(Ordering::SeqCst);
    if h != 0 {
        unsafe {
            use windows::Win32::UI::WindowsAndMessaging::{SetWindowPos, HWND_TOPMOST, SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW};
            let flag = if visible { SWP_SHOWWINDOW } else { SWP_HIDEWINDOW };
            let _ = SetWindowPos(windows::Win32::Foundation::HWND(h as _), Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | flag);
        }
    }
}

fn place_hot(center_x: i32, top: i32, scale: f64) {
    let h = HOT.load(Ordering::SeqCst);
    if h != 0 {
        let w = (HOT_W * scale).round() as i32;
        let hh = (HOT_H * scale).round().max(2.0) as i32;
        unsafe {
            use windows::Win32::UI::WindowsAndMessaging::{SetWindowPos, HWND_TOPMOST, SWP_NOACTIVATE};
            let _ = SetWindowPos(windows::Win32::Foundation::HWND(h as _), Some(HWND_TOPMOST), center_x - w / 2, top, w, hh, SWP_NOACTIVATE);
        }
    }
}

/// The mouse (or a file being dragged) reached the top edge: open the notch.
fn hot_hit() {
    if COLLAPSED.load(Ordering::SeqCst) {
        if let Some(app) = APP.get() {
            let _ = app.emit_to(LABEL, "notch-hot", ());
        }
    }
}

#[windows::core::implement(windows::Win32::System::Ole::IDropTarget)]
struct HotDrop;

impl windows::Win32::System::Ole::IDropTarget_Impl for HotDrop_Impl {
    fn DragEnter(
        &self,
        _data: windows::core::Ref<windows::Win32::System::Com::IDataObject>,
        _keys: windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS,
        _pt: &windows::Win32::Foundation::POINTL,
        effect: *mut windows::Win32::System::Ole::DROPEFFECT,
    ) -> windows::core::Result<()> {
        hot_hit(); // the notch opens; the drop itself lands on the notch
        if let Some(e) = unsafe { effect.as_mut() } {
            *e = windows::Win32::System::Ole::DROPEFFECT_NONE;
        }
        Ok(())
    }
    fn DragOver(
        &self,
        _keys: windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS,
        _pt: &windows::Win32::Foundation::POINTL,
        effect: *mut windows::Win32::System::Ole::DROPEFFECT,
    ) -> windows::core::Result<()> {
        if let Some(e) = unsafe { effect.as_mut() } {
            *e = windows::Win32::System::Ole::DROPEFFECT_NONE;
        }
        Ok(())
    }
    fn DragLeave(&self) -> windows::core::Result<()> {
        Ok(())
    }
    fn Drop(
        &self,
        _data: windows::core::Ref<windows::Win32::System::Com::IDataObject>,
        _keys: windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS,
        _pt: &windows::Win32::Foundation::POINTL,
        effect: *mut windows::Win32::System::Ole::DROPEFFECT,
    ) -> windows::core::Result<()> {
        if let Some(e) = unsafe { effect.as_mut() } {
            *e = windows::Win32::System::Ole::DROPEFFECT_NONE;
        }
        Ok(())
    }
}

unsafe extern "system" fn hot_proc(
    hwnd: windows::Win32::Foundation::HWND,
    msg: u32,
    wp: windows::Win32::Foundation::WPARAM,
    lp: windows::Win32::Foundation::LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    use windows::Win32::UI::WindowsAndMessaging::*;
    match msg {
        WM_MOUSEMOVE => {
            hot_hit();
            windows::Win32::Foundation::LRESULT(0)
        }
        WM_MOUSEACTIVATE => windows::Win32::Foundation::LRESULT(MA_NOACTIVATE as isize),
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

/// A 3 px, almost invisible strip at the very top of the screen above the
/// island. Fitts: flicking the mouse up always lands there.
fn hot_start() {
    std::thread::spawn(|| unsafe {
        use windows::core::w;
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::System::Ole::{OleInitialize, RegisterDragDrop, IDropTarget};
        use windows::Win32::UI::WindowsAndMessaging::*;
        let _ = OleInitialize(None);
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let class = w!("WispNotchHot");
        let wc = WNDCLASSW { lpfnWndProc: Some(hot_proc), hInstance: hinst.into(), lpszClassName: class, ..Default::default() };
        RegisterClassW(&wc);
        let Ok(hwnd) = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_LAYERED,
            class,
            w!("Wisp notch edge"),
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            Some(hinst.into()),
            None,
        ) else {
            return;
        };
        // Alpha 1: invisible, but still under the mouse (alpha 0 isn't).
        let _ = SetLayeredWindowAttributes(hwnd, windows::Win32::Foundation::COLORREF(0), 1, LWA_ALPHA);
        let target: IDropTarget = HotDrop.into();
        let _ = RegisterDragDrop(hwnd, &target);
        HOT.store(hwnd.0 as isize, Ordering::SeqCst);
        // Top center of the primary monitor (place() keeps it there later).
        let scale = windows::Win32::UI::HiDpi::GetDpiForSystem() as f64 / 96.0;
        place_hot(GetSystemMetrics(SM_CXSCREEN) / 2, 0, scale);
        hot_show(COLLAPSED.load(Ordering::SeqCst));
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            DispatchMessageW(&msg);
        }
    });
}

// ---------- hide over maximized windows ----------

const HIDE_MAX_KEY: &str = "notchHideMaximized";

/// Settings -> Notch: step aside while a maximized window is in front (on by default).
pub fn hide_over_maximized() -> bool {
    crate::settings::load().get(HIDE_MAX_KEY).and_then(|v| v.as_bool()).unwrap_or(true)
}

#[tauri::command]
pub fn notch_hide_maximized() -> bool {
    hide_over_maximized()
}

#[tauri::command]
pub fn notch_set_hide_maximized(on: bool) {
    crate::settings::set(HIDE_MAX_KEY, serde_json::Value::Bool(on));
    crate::watcher::recheck_fullscreen();
}

// ---------- no stray title bar ----------

/// Wisp's frameless windows keep a hidden caption style (Tauri needs it), and
/// a window with a region loses its modern frame, so on activation Windows
/// painted a plain "Wisp x" title bar over the notch. Never paint one.
pub fn no_caption(win: &WebviewWindow) {
    let w = win.clone();
    let _ = win.run_on_main_thread(move || {
        if let Ok(h) = w.hwnd() {
            unsafe {
                let _ = windows::Win32::UI::Shell::SetWindowSubclass(h, Some(no_caption_proc), 0x5749_5350, 0);
            }
        }
    });
}

unsafe extern "system" fn no_caption_proc(
    hwnd: windows::Win32::Foundation::HWND,
    msg: u32,
    wp: windows::Win32::Foundation::WPARAM,
    lp: windows::Win32::Foundation::LPARAM,
    _id: usize,
    _data: usize,
) -> windows::Win32::Foundation::LRESULT {
    use windows::Win32::Foundation::{LPARAM, LRESULT};
    use windows::Win32::UI::Shell::DefSubclassProc;
    use windows::Win32::UI::WindowsAndMessaging::{WM_NCACTIVATE, WM_NCPAINT};
    match msg {
        // lParam -1: change the active state without repainting the frame.
        WM_NCACTIVATE => unsafe { DefSubclassProc(hwnd, msg, wp, LPARAM(-1)) },
        WM_NCPAINT => LRESULT(0),
        _ => unsafe { DefSubclassProc(hwnd, msg, wp, lp) },
    }
}
