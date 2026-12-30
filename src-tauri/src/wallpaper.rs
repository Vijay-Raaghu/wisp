//! Live wallpaper: a borderless WebView window placed behind the desktop
//! icons, playing a video or GIF from the Wisp Wallpapers folder.
//!
//! - Your real wallpaper setting is never changed. "Off" destroys the window
//!   and redraws the desktop, so the normal wallpaper shows again.
//! - The window only exists while the live wallpaper is on.
//! - Pauses (event-driven, no polling) when a maximized/fullscreen window
//!   covers the screen, on battery, when locked, or when the display is off.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};
use windows::core::{w, BOOL};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, MonitorFromWindow, RedrawWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    MONITOR_DEFAULTTOPRIMARY, RDW_ALLCHILDREN, RDW_ERASE, RDW_INVALIDATE, RDW_UPDATENOW,
};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::settings;

pub const LABEL: &str = "wallpaper";
const EXTS: &[&str] = &["mp4", "webm", "m4v", "gif"];

#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Options {
    enabled: bool,
    file: Option<String>, // file name inside the library folder
    fps: u32,             // 0 = the video's own frame rate
    pause_on_battery: bool,
    pause_on_maximized: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options { enabled: false, file: None, fps: 20, pause_on_battery: true, pause_on_maximized: true }
    }
}

#[derive(Default)]
struct Pause {
    covered: bool,
    battery: bool,
    locked: bool,
    display_off: bool,
    paused: Option<bool>, // last value sent to the player
}

static OPTS: OnceLock<Mutex<Options>> = OnceLock::new();
static PAUSE: Mutex<Pause> = Mutex::new(Pause { covered: false, battery: false, locked: false, display_off: false, paused: None });
static APP: OnceLock<AppHandle> = OnceLock::new();

fn opts() -> &'static Mutex<Options> {
    OPTS.get_or_init(|| {
        let v = settings::load();
        Mutex::new(v.get("wallpaper").and_then(|w| serde_json::from_value(w.clone()).ok()).unwrap_or_default())
    })
}

/// Wisp's live wallpaper is playing (its colour then comes from the player).
pub fn live_on() -> bool {
    opts().lock().unwrap().enabled && APP.get().is_some_and(|a| a.get_webview_window(LABEL).is_some())
}

pub fn library() -> Option<PathBuf> {
    let dir = APP.get()?.path().video_dir().ok()?.join("Wisp Wallpapers");
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir)
}

fn current_file() -> Option<PathBuf> {
    let name = opts().lock().unwrap().file.clone()?;
    let p = library()?.join(name);
    p.is_file().then_some(p)
}

/// Startup: resume the live wallpaper if it was left on.
pub fn init(app: &AppHandle) {
    let _ = APP.set(app.clone());
    if opts().lock().unwrap().enabled && current_file().is_some() {
        let _ = start(app);
    }
}

// ---------- attach behind the icons ----------

fn primary_rect() -> RECT {
    unsafe {
        let mon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(mon, &mut mi);
        mi.rcMonitor
    }
}

unsafe extern "system" fn find_defview_host(hwnd: HWND, lp: LPARAM) -> BOOL {
    unsafe {
        let out = &mut *(lp.0 as *mut HWND);
        if FindWindowExW(Some(hwnd), None, w!("SHELLDLL_DefView"), None).is_ok_and(|h| !h.is_invalid()) {
            *out = hwnd;
            return BOOL(0);
        }
        BOOL(1)
    }
}

/// Put `win` between the desktop icons and the static wallpaper.
/// Windows 11 24H2+ keeps the icons (SHELLDLL_DefView) and a WorkerW inside
/// Progman; older builds use a separate top-level WorkerW behind the icons.
fn attach(win: &WebviewWindow) -> Result<(), String> {
    unsafe {
        let hwnd = win.hwnd().map_err(|e| e.to_string())?;
        let progman = FindWindowW(w!("Progman"), None).map_err(|_| "desktop not found")?;
        // Ask the shell to create the WorkerW layer behind the icons.
        let mut res = 0usize;
        let _ = SendMessageTimeoutW(progman, 0x052C, WPARAM(0xD), LPARAM(0x1), SMTO_NORMAL, 1000, Some(&mut res));
        let _ = SendMessageTimeoutW(progman, 0x052C, WPARAM(0), LPARAM(0), SMTO_NORMAL, 1000, Some(&mut res));

        // Child window styles, so it can live inside the shell's window tree.
        SetWindowLongPtrW(hwnd, GWL_STYLE, (WS_CHILD | WS_VISIBLE | WS_CLIPSIBLINGS | WS_CLIPCHILDREN).0 as isize);
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, (WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW).0 as isize);

        let m = primary_rect();
        let inner_worker = FindWindowExW(Some(progman), None, w!("WorkerW"), None).ok().filter(|h| !h.is_invalid());
        let (parent, after) = if let Some(_worker) = inner_worker {
            // 24H2+: inside Progman, directly below the icon layer.
            let defview = FindWindowExW(Some(progman), None, w!("SHELLDLL_DefView"), None).map_err(|_| "icons not found")?;
            (progman, Some(defview))
        } else {
            // Older: the top-level WorkerW right after the one hosting the icons.
            let mut host = HWND::default();
            let _ = EnumWindows(Some(find_defview_host), LPARAM(&mut host as *mut _ as isize));
            if host.is_invalid() {
                return Err("icon host not found".into());
            }
            let worker = FindWindowExW(None, Some(host), w!("WorkerW"), None).map_err(|_| "WorkerW not found")?;
            (worker, None)
        };
        SetParent(hwnd, Some(parent)).map_err(|e| e.to_string())?;
        // Parent client (0,0) is the top-left of the virtual screen.
        let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
        SetWindowPos(
            hwnd,
            after,
            m.left - vx,
            m.top - vy,
            m.right - m.left,
            m.bottom - m.top,
            SWP_NOACTIVATE | SWP_SHOWWINDOW | if after.is_none() { SWP_NOZORDER } else { SET_WINDOW_POS_FLAGS(0) },
        )
        .map_err(|e| e.to_string())?;
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        Ok(())
    }
}

/// Make the shell repaint the normal wallpaper (after our window is gone).
fn refresh_desktop() {
    unsafe {
        let flags = RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN | RDW_UPDATENOW;
        if let Ok(p) = FindWindowW(w!("Progman"), None) {
            let _ = RedrawWindow(Some(p), None, None, flags);
        }
        let mut wk = FindWindowExW(None, None, w!("WorkerW"), None).ok();
        while let Some(h) = wk.filter(|h| !h.is_invalid()) {
            let _ = RedrawWindow(Some(h), None, None, flags);
            wk = FindWindowExW(None, Some(h), w!("WorkerW"), None).ok();
        }
    }
}

fn start(app: &AppHandle) -> Result<(), String> {
    if current_file().is_none() {
        return Err("Pick a video or GIF first".into());
    }
    if let Some(w) = app.get_webview_window(LABEL) {
        let _ = w.emit("wall-config", ());
        return Ok(());
    }
    let win = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::default())
        .title("Wisp wallpaper")
        .decorations(false)
        .skip_taskbar(true)
        .resizable(false)
        .focused(false)
        .visible(false)
        .shadow(false)
        .build()
        .map_err(|e| e.to_string())?;
    if let Err(e) = attach(&win) {
        let _ = win.destroy();
        refresh_desktop();
        return Err(e);
    }
    {
        let mut p = PAUSE.lock().unwrap();
        p.paused = None;
    }
    crate::watcher::wallpaper_hooks(true);
    check_covered();
    Ok(())
}

/// The player window is still there, inside the desktop, directly under the
/// icons and the size of the screen.
fn in_place(win: &WebviewWindow) -> bool {
    unsafe {
        let Ok(hwnd) = win.hwnd() else { return false };
        if !IsWindow(Some(hwnd)).as_bool() || !IsWindowVisible(hwnd).as_bool() {
            return false;
        }
        let Ok(parent) = GetParent(hwnd) else { return false };
        let mut buf = [0u16; 32];
        let n = GetClassNameW(parent, &mut buf) as usize;
        if !matches!(String::from_utf16_lossy(&buf[..n]).as_str(), "Progman" | "WorkerW") {
            return false;
        }
        // Another visible layer above ours (the shell adds one when it fades
        // its own wallpaper) would cover it. The icon layer is expected there.
        let mut above = GetWindow(hwnd, GW_HWNDPREV).ok();
        while let Some(h) = above.filter(|h| !h.is_invalid()) {
            let n = GetClassNameW(h, &mut buf) as usize;
            if String::from_utf16_lossy(&buf[..n]) == "WorkerW" && IsWindowVisible(h).as_bool() {
                return false;
            }
            above = GetWindow(h, GW_HWNDPREV).ok();
        }
        let (m, mut r) = (primary_rect(), RECT::default());
        GetWindowRect(hwnd, &mut r).is_ok() && r == m
    }
}

/// Put the live wallpaper back if the desktop lost it: Explorer restarted
/// (which destroys everything inside the desktop, our player included), the
/// shell rebuilt its layers, or the screen size changed. Cheap when all is
/// well; called on those events only, never on a timer.
pub fn ensure() {
    static BUSY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    use std::sync::atomic::Ordering::SeqCst;
    let Some(app) = APP.get() else { return };
    if !opts().lock().unwrap().enabled {
        return;
    }
    // Asleep or locked: the desktop is still being taken apart and put back.
    // The watcher asks again once it has settled (settle in watcher.rs).
    if asleep() || app.get_webview_window(LABEL).is_some_and(|w| in_place(&w)) || crate::watcher::locked_now() || BUSY.swap(true, SeqCst) {
        return;
    }
    crate::log::add("live wallpaper lost its place, putting it back");
    // Off this thread: a fresh Explorer needs a few seconds to build its desktop.
    let app = app.clone();
    std::thread::spawn(move || {
        for _ in 0..15 {
            if !opts().lock().unwrap().enabled || current_file().is_none() || asleep() || crate::watcher::locked_now() {
                break;
            }
            let ok = match app.get_webview_window(LABEL) {
                Some(w) if in_place(&w) => true,
                Some(w) if w.hwnd().is_ok_and(|h| unsafe { IsWindow(Some(h)).as_bool() }) => attach(&w).is_ok() && in_place(&w),
                Some(w) => {
                    let _ = w.destroy(); // died with the old desktop
                    false
                }
                None => start(&app).is_ok(),
            };
            if ok {
                break;
            }
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
        BUSY.store(false, SeqCst);
        let _ = app.emit("wall-status", ());
    });
}

fn asleep() -> bool {
    let p = PAUSE.lock().unwrap();
    p.display_off || p.locked
}

/// One click back to the normal wallpaper.
pub fn stop(app: &AppHandle) {
    crate::watcher::wallpaper_hooks(false);
    if let Some(w) = app.get_webview_window(LABEL) {
        let _ = w.destroy();
    }
    refresh_desktop();
}

// ---------- pausing ----------

fn reason(p: &Pause, o: &Options) -> Option<&'static str> {
    if p.locked {
        Some("PC is locked")
    } else if p.display_off {
        Some("display is off")
    } else if p.battery && o.pause_on_battery {
        Some("on battery")
    } else if p.covered && o.pause_on_maximized {
        Some("a window covers the screen")
    } else {
        None
    }
}

fn apply_pause() {
    let o = opts().lock().unwrap().clone();
    let mut p = PAUSE.lock().unwrap();
    let paused = reason(&p, &o).is_some();
    if p.paused != Some(paused) {
        p.paused = Some(paused);
        drop(p);
        if let Some(app) = APP.get() {
            let _ = app.emit_to(LABEL, "wall-pause", paused);
            let _ = app.emit("wall-status", ());
        }
    }
}

pub fn set_battery(on_battery: bool) {
    PAUSE.lock().unwrap().battery = on_battery;
    apply_pause();
}
pub fn set_locked(locked: bool) {
    PAUSE.lock().unwrap().locked = locked;
    apply_pause();
}
pub fn set_display_off(off: bool) {
    PAUSE.lock().unwrap().display_off = off;
    apply_pause();
}

unsafe extern "system" fn covering(hwnd: HWND, lp: LPARAM) -> BOOL {
    unsafe {
        let found = &mut *(lp.0 as *mut bool);
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return BOOL(1);
        }
        let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        // Tool windows and click-through overlays (Game Bar, GPU overlays,
        // screen-capture frames) don't really hide the wallpaper.
        if ex & (WS_EX_TOOLWINDOW.0 | WS_EX_TRANSPARENT.0) != 0 {
            return BOOL(1);
        }
        let mut cloaked = 0u32;
        let _ = DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, &mut cloaked as *mut _ as *mut _, 4);
        if cloaked != 0 {
            return BOOL(1);
        }
        let mut buf = [0u16; 64];
        let n = GetClassNameW(hwnd, &mut buf) as usize;
        let class = String::from_utf16_lossy(&buf[..n]);
        if matches!(class.as_str(), "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd") {
            return BOOL(1);
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == std::process::id() {
            return BOOL(1);
        }
        let primary = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        if MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) != primary {
            return BOOL(1);
        }
        let m = primary_rect();
        let mut r = RECT::default();
        let _ = GetWindowRect(hwnd, &mut r);
        if IsZoomed(hwnd).as_bool() || (r.left <= m.left && r.top <= m.top && r.right >= m.right && r.bottom >= m.bottom) {
            *found = true;
            return BOOL(0);
        }
        BOOL(1)
    }
}

/// Called (debounced) by the watcher when windows move, maximize, minimize,
/// show/hide or the foreground changes.
pub fn check_covered() {
    let mut found = false;
    unsafe {
        let _ = EnumWindows(Some(covering), LPARAM(&mut found as *mut _ as isize));
    }
    PAUSE.lock().unwrap().covered = found;
    apply_pause();
}

/// After waking or unlocking: look again, and tell the player even if nothing
/// seems to have changed, in case it missed the last message.
pub fn recheck_pause() {
    PAUSE.lock().unwrap().paused = None;
    check_covered();
}

// ---------- commands ----------

/// The player asks this once it's listening: a "pause" sent while its page was
/// still loading went nowhere, and the video played on behind every window.
#[tauri::command]
pub fn wall_paused() -> bool {
    let o = opts().lock().unwrap().clone();
    let p = PAUSE.lock().unwrap();
    reason(&p, &o).is_some()
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LibFile {
    name: String,
    path: String,
    gif: bool,
    size: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct State {
    options: Options,
    files: Vec<LibFile>,
    folder: String,
    running: bool,
    paused_because: Option<&'static str>,
}

fn list() -> Vec<LibFile> {
    let Some(dir) = library() else { return vec![] };
    let mut out: Vec<LibFile> = std::fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            let ext = p.extension()?.to_str()?.to_lowercase();
            if !EXTS.contains(&ext.as_str()) {
                return None;
            }
            Some(LibFile {
                name: e.file_name().to_string_lossy().to_string(),
                path: p.to_string_lossy().to_string(),
                gif: ext == "gif",
                size: e.metadata().map(|m| m.len()).unwrap_or(0),
            })
        })
        .collect();
    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    out
}

#[tauri::command]
pub fn wall_state(app: AppHandle) -> State {
    let o = opts().lock().unwrap().clone();
    let running = app.get_webview_window(LABEL).is_some();
    let paused_because = if running { reason(&PAUSE.lock().unwrap(), &o) } else { None };
    State {
        options: o,
        files: list(),
        folder: library().map(|d| d.to_string_lossy().to_string()).unwrap_or_default(),
        running,
        paused_because,
    }
}

/// What the player window needs.
#[tauri::command]
pub fn wall_current() -> Option<(String, u32)> {
    let f = current_file()?;
    Some((f.to_string_lossy().to_string(), opts().lock().unwrap().fps))
}

/// Async: it may create the player window (sync commands can deadlock doing that).
#[tauri::command]
pub async fn wall_set_options(app: AppHandle, options: Options) -> Result<(), String> {
    let old = opts().lock().unwrap().clone();
    *opts().lock().unwrap() = options.clone();
    settings::set("wallpaper", serde_json::to_value(&options).unwrap_or_default());
    let result = if options.enabled && !old.enabled {
        start(&app)
    } else if !options.enabled && old.enabled {
        stop(&app);
        crate::theme::refresh_from_windows(); // back to the normal wallpaper's colour
        Ok(())
    } else {
        if options.enabled && (options.file != old.file || options.fps != old.fps) {
            let _ = app.emit_to(LABEL, "wall-config", ());
        }
        Ok(())
    };
    if result.is_err() {
        // Couldn't start: remember it as off.
        let mut o = opts().lock().unwrap();
        o.enabled = false;
        settings::set("wallpaper", serde_json::to_value(&*o).unwrap_or_default());
    }
    apply_pause();
    let _ = app.emit("wall-status", ());
    result
}

/// Copy picked videos/GIFs into the library (the player only reads from there).
#[tauri::command]
pub async fn wall_add(app: AppHandle) -> Result<usize, String> {
    let dir = library().ok_or("no Videos folder")?;
    let picked = crate::shelf::pick(
        "Add to Wisp wallpapers",
        &[("Videos and GIFs", "*.mp4;*.webm;*.m4v;*.gif")],
    );
    let mut n = 0;
    for src in picked {
        let src = Path::new(&src);
        if let Some(name) = src.file_name() {
            let dest = dir.join(name);
            if dest != src && std::fs::copy(src, &dest).is_ok() {
                n += 1;
            }
        }
    }
    let _ = app.emit("wall-status", ());
    Ok(n)
}

#[tauri::command]
pub fn wall_open_folder(app: AppHandle) -> Result<(), String> {
    use tauri_plugin_opener::OpenerExt;
    let dir = library().ok_or("no Videos folder")?;
    app.opener().open_path(dir.to_string_lossy(), None::<&str>).map_err(|e| e.to_string())
}

// ---------- wallpaper changer (the notch's Walls tab) ----------

/// Pictures in the same folder become the normal Windows wallpaper.
const PICTURES: &[&str] = &["jpg", "jpeg", "png", "bmp", "webp"];
/// The user's own Windows wallpaper, saved before the changer first sets one.
const ORIGINAL_KEY: &str = "wallpaperOriginal";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WallItem {
    name: String,
    /// "picture" or "live"
    kind: &'static str,
    thumb: Option<String>,
    current: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WallLibrary {
    items: Vec<WallItem>,
    has_original: bool,
}

fn windows_wallpaper() -> String {
    let mut buf = [0u16; 520];
    unsafe {
        let _ = SystemParametersInfoW(SPI_GETDESKWALLPAPER, buf.len() as u32, Some(buf.as_mut_ptr() as *mut _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
    }
    let n = buf.iter().position(|&c| c == 0).unwrap_or(0);
    String::from_utf16_lossy(&buf[..n])
}

fn set_windows_wallpaper(path: &str) -> Result<(), String> {
    let wide: Vec<u16> = path.encode_utf16().chain(Some(0)).collect();
    unsafe {
        SystemParametersInfoW(SPI_SETDESKWALLPAPER, 0, Some(wide.as_ptr() as *mut _), SPIF_UPDATEINIFILE | SPIF_SENDCHANGE)
            .map_err(|e| format!("couldn't set the wallpaper: {e}"))
    }
}

static THUMBS: Mutex<Vec<(String, u64, String)>> = Mutex::new(Vec::new()); // (path, size, png)

/// Everything in the folder, with thumbnails (cached by path and size).
#[tauri::command]
pub async fn wall_library() -> WallLibrary {
    let Some(dir) = library() else { return WallLibrary { items: vec![], has_original: false } };
    let live = opts().lock().unwrap().clone();
    let live_on = live_on();
    let current_pic = windows_wallpaper().to_lowercase();
    let mut files: Vec<(String, String, &'static str, u64)> = std::fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            let ext = p.extension()?.to_str()?.to_lowercase();
            let kind = if EXTS.contains(&ext.as_str()) {
                "live"
            } else if PICTURES.contains(&ext.as_str()) {
                "picture"
            } else {
                return None;
            };
            let size = e.metadata().map(|m| m.len()).unwrap_or(0);
            Some((e.file_name().to_string_lossy().to_string(), p.to_string_lossy().to_string(), kind, size))
        })
        .collect();
    files.sort_by(|a, b| a.0.to_lowercase().cmp(&b.0.to_lowercase()));
    let want: Vec<(String, u64)> = files.iter().map(|f| (f.1.clone(), f.3)).collect();
    let thumbs = crate::launcher::sta(move || {
        let cache = THUMBS.lock().unwrap().clone();
        want.into_iter()
            .map(|(path, size)| {
                let hit = cache.iter().find(|c| c.0 == path && c.1 == size).map(|c| c.2.clone());
                let png = hit.or_else(|| unsafe { crate::launcher::thumbnail(&path, 160) });
                (path, size, png)
            })
            .collect::<Vec<_>>()
    });
    *THUMBS.lock().unwrap() = thumbs.iter().filter_map(|(p, s, t)| Some((p.clone(), *s, t.clone()?))).collect();
    let items = files
        .into_iter()
        .zip(thumbs)
        .map(|((name, path, kind, _), (_, _, thumb))| WallItem {
            current: if kind == "live" { live_on && live.file.as_deref() == Some(name.as_str()) } else { !live_on && path.to_lowercase() == current_pic },
            name,
            kind,
            thumb,
        })
        .collect();
    WallLibrary { items, has_original: settings::load().get(ORIGINAL_KEY).is_some_and(|v| !v.is_null()) }
}

/// Use one: a picture becomes the Windows wallpaper (live wallpaper off), a
/// video or GIF becomes the live wallpaper. Your own wallpaper is saved first.
#[tauri::command]
pub async fn wall_apply(app: AppHandle, name: String) -> Result<(), String> {
    let dir = library().ok_or("no Videos folder")?;
    let path = dir.join(&name);
    if !path.is_file() || path.parent() != Some(dir.as_path()) {
        return Err("that file isn't in the Wisp Wallpapers folder".into());
    }
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
    let mut o = opts().lock().unwrap().clone();
    if EXTS.contains(&ext.as_str()) {
        o.enabled = true;
        o.file = Some(name);
        return wall_set_options(app, o).await;
    }
    if !PICTURES.contains(&ext.as_str()) {
        return Err("not a picture, video or GIF".into());
    }
    if settings::load().get(ORIGINAL_KEY).is_none_or(|v| v.is_null()) {
        settings::set(ORIGINAL_KEY, serde_json::json!({ "path": windows_wallpaper() }));
    }
    if o.enabled {
        o.enabled = false;
        wall_set_options(app.clone(), o).await?;
    }
    set_windows_wallpaper(&path.to_string_lossy())?;
    let _ = app.emit("wall-status", ());
    Ok(())
}

/// Back to the wallpaper you had before the changer (live wallpaper off).
#[tauri::command]
pub async fn wall_restore_original(app: AppHandle) -> Result<(), String> {
    let mut o = opts().lock().unwrap().clone();
    if o.enabled {
        o.enabled = false;
        wall_set_options(app.clone(), o).await?;
    }
    let saved = settings::load().get(ORIGINAL_KEY).and_then(|v| v.get("path")).and_then(|v| v.as_str()).map(String::from);
    if let Some(p) = saved {
        set_windows_wallpaper(&p)?;
        settings::set(ORIGINAL_KEY, serde_json::Value::Null);
    }
    let _ = app.emit("wall-status", ());
    Ok(())
}
