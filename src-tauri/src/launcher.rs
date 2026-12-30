//! Alt+Space launcher: the window, the hotkey toggle, and the native search
//! sources (installed apps, open windows, icons) plus the actions they need.
//!
//! The window is created hidden at startup and kept warm. Nothing is indexed
//! in the background: the app list is read when the launcher opens (cached for
//! 10 minutes) and icons only for the results on screen (cached).

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use base64::{engine::general_purpose::STANDARD, Engine};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, WebviewUrl, WebviewWindow, WebviewWindowBuilder};
use windows::core::{w, BOOL, GUID, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Power::SetSuspendState;
use windows::Win32::System::Shutdown::LockWorkStation;
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const LABEL: &str = "launcher";
const WIN_W: f64 = 680.0;
const WIN_H: f64 = 480.0;
const APPS_TTL: Duration = Duration::from_secs(600);
const ICON_PX: i32 = 48;
/// Focus juggling right after opening (e.g. from the tray menu) is ignored.
const OPEN_GRACE: Duration = Duration::from_millis(400);
static SHOWN_AT: Mutex<Option<Instant>> = Mutex::new(None);

// ---------- window ----------

pub fn create(app: &AppHandle) -> tauri::Result<()> {
    let _ = APP.set(app.clone());
    let win = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::default())
        .on_page_load(|w, p| {
            // Asleep from the start: it only wakes on Alt+Space.
            if matches!(p.event(), tauri::webview::PageLoadEvent::Finished) && !w.is_visible().unwrap_or(false) {
                set_dormant(&w, true);
            }
        })
        .title("Wisp launcher")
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
    crate::notch::no_caption(&win);
    let w = win.clone();
    win.on_window_event(move |e| match e {
        // Clicking anywhere else closes it, but focus moving into the web view
        // (same window) also reports "unfocused", so check the foreground.
        tauri::WindowEvent::Focused(false) => {
            let just_opened = SHOWN_AT.lock().unwrap().is_some_and(|t| t.elapsed() < OPEN_GRACE);
            let fg = unsafe { GetForegroundWindow() };
            if !just_opened && w.hwnd().map(|h| h != fg).unwrap_or(true) {
                hide(&w);
            }
        }
        // Alt+F4 only hides it; the window stays warm.
        tauri::WindowEvent::CloseRequested { api, .. } => {
            api.prevent_close();
            hide(&w);
        }
        _ => {}
    });
    Ok(())
}

/// Hotkey handler: open on the monitor with the cursor, or close if open.
pub fn toggle(app: &AppHandle) {
    open(app);
}

fn open(app: &AppHandle) {
    let Some(win) = app.get_webview_window(LABEL) else { return };
    if win.is_visible().unwrap_or(false) {
        hide(&win);
        return;
    }
    let mut cur = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut cur);
    }
    if let Ok(Some(m)) = win.monitor_from_point(cur.x as f64, cur.y as f64) {
        let ms = m.scale_factor();
        let x = m.position().x + (m.size().width as i32 - (WIN_W * ms) as i32) / 2;
        let y = m.position().y + (m.size().height as f64 * 0.2) as i32;
        let _ = win.set_position(PhysicalPosition::new(x, y));
    }
    *SHOWN_AT.lock().unwrap() = Some(Instant::now());
    set_dormant(&win, false);
    let _ = win.show();
    let _ = win.set_focus();
    focus_page(&win);
    let _ = win.emit("launcher-show", ());
}

// ---------- hotkey ----------

pub const HOTKEY_ID: i32 = 1;
/// Sent to the watcher window: wParam = modifiers, lParam = virtual key.
pub const WM_SET_HOTKEY: u32 = WM_APP + 2;
const DEFAULT_HOTKEY: &str = "Alt+Space";

static APP: OnceLock<AppHandle> = OnceLock::new();
/// (modifiers, virtual key, label, registered?)
static HOTKEY: Mutex<(u32, u32, String, bool)> = Mutex::new((0, 0, String::new(), false));

fn settings_file() -> Option<std::path::PathBuf> {
    APP.get()?.path().app_local_data_dir().ok().map(|d| d.join("settings.json"))
}

fn saved_hotkey() -> String {
    settings_file()
        .and_then(|f| std::fs::read_to_string(f).ok())
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .and_then(|v| v.get("hotkey").and_then(|h| h.as_str()).map(String::from))
        .unwrap_or_else(|| DEFAULT_HOTKEY.into())
}

fn save_hotkey(label: &str) {
    let Some(f) = settings_file() else { return };
    let mut v: serde_json::Value = std::fs::read_to_string(&f)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_else(|| serde_json::json!({}));
    v["hotkey"] = serde_json::Value::String(label.into());
    if let Some(d) = f.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::write(f, v.to_string());
}

/// "ctrl + shift + k" -> (modifiers, virtual key, "Ctrl+Shift+K"). Needs a modifier.
pub fn parse_hotkey(s: &str) -> Option<(u32, u32, String)> {
    let mut mods = 0u32;
    let mut key: Option<(u32, String)> = None;
    for part in s.split('+').map(|p| p.trim().to_lowercase()).filter(|p| !p.is_empty()) {
        match part.as_str() {
            "alt" => mods |= 0x1,
            "ctrl" | "control" => mods |= 0x2,
            "shift" => mods |= 0x4,
            "win" | "windows" => mods |= 0x8,
            "space" => key = Some((0x20, "Space".into())),
            "`" | "backquote" => key = Some((0xC0, "`".into())),
            k if k.len() == 1 && k.as_bytes()[0].is_ascii_alphanumeric() => {
                let c = k.to_ascii_uppercase();
                key = Some((c.as_bytes()[0] as u32, c));
            }
            k if k.starts_with('f') && k[1..].parse::<u32>().is_ok_and(|n| (1..=12).contains(&n)) => {
                let n: u32 = k[1..].parse().ok()?;
                key = Some((0x6F + n, format!("F{n}")));
            }
            _ => return None,
        }
    }
    let (vk, name) = key?;
    if mods == 0 {
        return None;
    }
    let mut label = String::new();
    for (bit, n) in [(0x8, "Win"), (0x2, "Ctrl"), (0x1, "Alt"), (0x4, "Shift")] {
        if mods & bit != 0 {
            label.push_str(n);
            label.push('+');
        }
    }
    label.push_str(&name);
    Some((mods, vk, label))
}

/// Called on the watcher thread (it owns the message loop that gets WM_HOTKEY).
pub fn register_hotkey(hwnd: HWND) {
    use windows::Win32::UI::Input::KeyboardAndMouse::{RegisterHotKey, HOT_KEY_MODIFIERS, MOD_NOREPEAT};
    let (mods, vk, label) = parse_hotkey(&saved_hotkey())
        .or_else(|| parse_hotkey(DEFAULT_HOTKEY))
        .expect("default hotkey parses");
    let ok = unsafe { RegisterHotKey(Some(hwnd), HOTKEY_ID, HOT_KEY_MODIFIERS(mods) | MOD_NOREPEAT, vk) }.is_ok();
    *HOTKEY.lock().unwrap() = (mods, vk, label, ok);
}

/// Watcher thread: swap to a new hotkey; put the old one back if it's taken.
pub fn swap_hotkey(hwnd: HWND, mods: u32, vk: u32) -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::{RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_NOREPEAT};
    unsafe {
        let _ = UnregisterHotKey(Some(hwnd), HOTKEY_ID);
        if RegisterHotKey(Some(hwnd), HOTKEY_ID, HOT_KEY_MODIFIERS(mods) | MOD_NOREPEAT, vk).is_ok() {
            let mut h = HOTKEY.lock().unwrap();
            h.0 = mods;
            h.1 = vk;
            h.3 = true;
            return true;
        }
        let h = HOTKEY.lock().unwrap();
        let back = RegisterHotKey(Some(hwnd), HOTKEY_ID, HOT_KEY_MODIFIERS(h.0) | MOD_NOREPEAT, h.1).is_ok();
        drop(h);
        HOTKEY.lock().unwrap().3 = back;
        false
    }
}

#[derive(Serialize)]
pub struct HotkeyInfo {
    label: String,
    ok: bool,
}

pub(crate) fn current_hotkey_label() -> String {
    HOTKEY.lock().unwrap().2.clone()
}

/// Current hotkey, and false if another app already owns it.
#[tauri::command]
pub fn launcher_hotkey() -> HotkeyInfo {
    let h = HOTKEY.lock().unwrap();
    HotkeyInfo { label: h.2.clone(), ok: h.3 }
}

#[tauri::command]
pub fn launcher_set_hotkey(combo: String) -> Result<String, String> {
    let (mods, vk, label) = parse_hotkey(&combo).ok_or("Use a modifier plus a key, e.g. Ctrl+Space or Alt+K")?;
    let hwnd = crate::watcher::hwnd().ok_or("not ready")?;
    let ok = unsafe { SendMessageW(hwnd, WM_SET_HOTKEY, Some(WPARAM(mods as usize)), Some(LPARAM(vk as isize))) };
    if ok.0 == 1 {
        HOTKEY.lock().unwrap().2 = label.clone();
        save_hotkey(&label);
        Ok(label)
    } else {
        Err(format!("{label} is already used by another app"))
    }
}

/// Hide and put the page to sleep (only if it was actually showing).
fn hide(win: &WebviewWindow) {
    if !win.is_visible().unwrap_or(false) {
        return;
    }
    let _ = win.hide();
    set_dormant(win, true);
}

/// While hidden, WebView2 is asked to keep its memory low (it trims caches);
/// showing sets it back to normal. The page isn't suspended: TrySuspend left
/// it frozen after Resume, and with no timers running it idles at 0 % anyway.
fn set_dormant(win: &WebviewWindow, dormant: bool) {
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        ICoreWebView2_19, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL,
    };
    use windows::core::Interface;
    let _ = win.with_webview(move |wv| unsafe {
        let Ok(core) = wv.controller().CoreWebView2() else { return };
        if let Ok(c19) = core.cast::<ICoreWebView2_19>() {
            let level = if dormant {
                COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW
            } else {
                COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL
            };
            let _ = c19.SetMemoryUsageTargetLevel(level);
        }
    });
}

/// Put keyboard focus inside the page so typing reaches the search box.
fn focus_page(win: &WebviewWindow) {
    use webview2_com::Microsoft::Web::WebView2::Win32::COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC;
    let _ = win.with_webview(|wv| unsafe {
        let _ = wv.controller().MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC);
    });
}

#[tauri::command]
pub fn launcher_hide(window: WebviewWindow) {
    hide(&window);
}

// ---------- COM helper ----------

/// Shell APIs want an STA thread; run `f` on a short-lived one.
pub(crate) fn sta<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    std::thread::spawn(move || unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let r = f();
        CoUninitialize();
        r
    })
    .join()
    .expect("shell thread panicked")
}

// ---------- apps ----------

#[derive(Clone, Serialize)]
pub struct App {
    pub(crate) id: String, // parsing name inside shell:AppsFolder (AUMID or path)
    pub(crate) name: String,
}

static APPS: OnceLock<Mutex<Option<(Instant, Vec<App>)>>> = OnceLock::new();

unsafe fn enumerate_apps() -> Vec<App> {
    unsafe {
        let mut out = Vec::new();
        let Ok(folder) = SHGetKnownFolderItem::<IShellItem>(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None) else {
            return out;
        };
        let Ok(items) = folder.BindToHandler::<_, IEnumShellItems>(None, &BHID_EnumItems) else { return out };
        loop {
            let mut batch: [Option<IShellItem>; 64] = std::array::from_fn(|_| None);
            let mut got = 0u32;
            if items.Next(&mut batch, Some(&mut got)).is_err() || got == 0 {
                break;
            }
            for it in batch.iter().take(got as usize).flatten() {
                let name = it.GetDisplayName(SIGDN_NORMALDISPLAY).ok().map(|p| take_pwstr(p));
                let id = it.GetDisplayName(SIGDN_PARENTRELATIVEPARSING).ok().map(|p| take_pwstr(p));
                if let (Some(name), Some(id)) = (name, id) {
                    if !name.is_empty() && !id.is_empty() {
                        out.push(App { id, name });
                    }
                }
            }
        }
        out
    }
}

unsafe fn take_pwstr(p: PWSTR) -> String {
    unsafe {
        let s = p.to_string().unwrap_or_default();
        CoTaskMemFree(Some(p.0 as *const c_void));
        s
    }
}

#[tauri::command]
pub async fn launcher_apps() -> Vec<App> {
    apps()
}

/// Start-menu apps, cached for APPS_TTL.
pub(crate) fn apps() -> Vec<App> {
    let cache = APPS.get_or_init(|| Mutex::new(None));
    if let Some((at, list)) = cache.lock().unwrap().as_ref() {
        if at.elapsed() < APPS_TTL {
            return list.clone();
        }
    }
    let list = sta(|| unsafe { enumerate_apps() });
    *cache.lock().unwrap() = Some((Instant::now(), list.clone()));
    list
}

fn apps_item_pidl(id: &str) -> Option<*mut ITEMIDLIST> {
    unsafe {
        let mut pidl: *mut ITEMIDLIST = std::ptr::null_mut();
        let name = HSTRING::from(format!("shell:AppsFolder\\{id}"));
        SHParseDisplayName(&name, None, &mut pidl, 0, None).ok()?;
        (!pidl.is_null()).then_some(pidl)
    }
}

/// Launch an app (optionally elevated, which shows the normal UAC prompt).
#[tauri::command]
pub async fn launcher_open_app(id: String, admin: bool) -> Result<(), String> {
    open_app(id, admin)
}

pub(crate) fn open_app(id: String, admin: bool) -> Result<(), String> {
    sta(move || unsafe {
        let pidl = apps_item_pidl(&id).ok_or("app not found")?;
        let mut info = SHELLEXECUTEINFOW {
            cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_INVOKEIDLIST,
            lpIDList: pidl as *mut c_void,
            lpVerb: if admin { w!("runas") } else { PCWSTR::null() },
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        let r = ShellExecuteExW(&mut info);
        ILFree(Some(pidl));
        r.map_err(|e| e.to_string())
    })
}

/// Desktop apps' parsing names are paths, sometimes starting with a known
/// folder GUID ("{6D80...}\App\app.exe"). Store apps (AUMIDs) have none.
pub(crate) fn app_path(id: &str) -> Option<String> {
    if id.len() > 2 && id.as_bytes()[1] == b':' {
        return Some(id.to_string());
    }
    let rest = id.strip_prefix('{')?;
    let (guid, tail) = rest.split_once("}\\")?;
    let guid = GUID::try_from(guid).ok()?;
    unsafe {
        let p = SHGetKnownFolderPath(&guid, KF_FLAG_DEFAULT, None).ok()?;
        let base = take_pwstr(p);
        Some(format!("{base}\\{tail}"))
    }
}

#[tauri::command]
pub fn launcher_app_folder(app: AppHandle, id: String) -> Result<(), String> {
    use tauri_plugin_opener::OpenerExt;
    let path = app_path(&id).ok_or("This app has no folder to open (Store app)")?;
    app.opener().reveal_item_in_dir(path).map_err(|e| e.to_string())
}

// ---------- icons ----------

static ICONS: OnceLock<Mutex<HashMap<String, Option<String>>>> = OnceLock::new();

/// HBITMAP (32bpp, premultiplied) to a PNG data URL.
unsafe fn bitmap_to_png(bmp: HBITMAP) -> Option<String> {
    unsafe {
        let mut bm = BITMAP::default();
        if GetObjectW(bmp.into(), size_of::<BITMAP>() as i32, Some(&mut bm as *mut _ as *mut c_void)) == 0 {
            return None;
        }
        let (w, h) = (bm.bmWidth, bm.bmHeight);
        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: 0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut px = vec![0u8; (w * h * 4) as usize];
        let dc = GetDC(None);
        let lines = GetDIBits(dc, bmp, 0, h as u32, Some(px.as_mut_ptr() as *mut c_void), &mut bmi, DIB_RGB_COLORS);
        ReleaseDC(None, dc);
        if lines == 0 {
            return None;
        }
        for p in px.chunks_exact_mut(4) {
            let (b, g, r, a) = (p[0], p[1], p[2], p[3]);
            let un = |c: u8| if a == 0 { 0 } else { ((c as u32 * 255 + a as u32 / 2) / a as u32).min(255) as u8 };
            p[0] = un(r);
            p[1] = un(g);
            p[2] = un(b);
            p[3] = a;
        }
        let png = crate::clipboard::encode_png(w as u32, h as u32, &px)?;
        Some(format!("data:image/png;base64,{}", STANDARD.encode(png)))
    }
}

/// A file's Windows thumbnail (pictures and videos show their content), as a
/// PNG data URL, fitted in `px` x `px`. Call on an STA thread (`sta`).
pub(crate) unsafe fn thumbnail(path: &str, px: i32) -> Option<String> {
    unsafe {
        let item: IShellItemImageFactory = SHCreateItemFromParsingName(&HSTRING::from(path), None).ok()?;
        let bmp = item.GetImage(SIZE { cx: px, cy: px }, SIIGBF_RESIZETOFIT | SIIGBF_BIGGERSIZEOK).ok()?;
        let out = bitmap_to_png(bmp);
        let _ = DeleteObject(bmp.into());
        out
    }
}

/// `big:<key>` asks for a sharper icon (the Wisp dock magnifies them).
unsafe fn icon_for(key: &str) -> Option<String> {
    unsafe {
        let (key, px) = match key.strip_prefix("big:") {
            Some(k) => (k, ICON_PX * 2),
            None => (key, ICON_PX),
        };
        let parsing = if let Some(id) = key.strip_prefix("app:") {
            format!("shell:AppsFolder\\{id}")
        } else {
            key.strip_prefix("path:")?.to_string()
        };
        let item: IShellItemImageFactory = SHCreateItemFromParsingName(&HSTRING::from(parsing), None).ok()?;
        let bmp = item
            .GetImage(SIZE { cx: px, cy: px }, SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK)
            .ok()?;
        let out = bitmap_to_png(bmp);
        let _ = DeleteObject(bmp.into());
        out
    }
}

/// Icons for `app:<id>` / `path:<file>` keys; cached for the session.
#[tauri::command]
pub async fn launcher_icons(keys: Vec<String>) -> HashMap<String, String> {
    let cache = ICONS.get_or_init(|| Mutex::new(HashMap::new()));
    let missing: Vec<String> = {
        let c = cache.lock().unwrap();
        keys.iter().filter(|k| !c.contains_key(*k)).cloned().collect()
    };
    if !missing.is_empty() {
        let found = sta(move || {
            missing.into_iter().map(|k| { let v = unsafe { icon_for(&k) }; (k, v) }).collect::<Vec<_>>()
        });
        cache.lock().unwrap().extend(found);
    }
    let c = cache.lock().unwrap();
    keys.into_iter().filter_map(|k| c.get(&k).cloned().flatten().map(|v| (k, v))).collect()
}

// ---------- open windows ----------

#[derive(Serialize)]
pub struct Win {
    pub hwnd: i64,
    pub title: String,
    pub exe: String,
    pub minimized: bool,
    /// Store apps: their AppUserModelID (their windows all belong to
    /// ApplicationFrameHost, so the exe alone can't tell them apart).
    pub aumid: Option<String>,
}

/// AppUserModelID of a packaged app's process (e.g. WhatsApp), asked from
/// the process itself, for apps whose window doesn't carry the property.
fn process_aumid(hwnd: HWND) -> Option<String> {
    use windows::Win32::Storage::Packaging::Appx::GetApplicationUserModelId;
    unsafe {
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 256];
        let mut len = buf.len() as u32;
        let r = GetApplicationUserModelId(h, &mut len, Some(PWSTR(buf.as_mut_ptr())));
        let _ = CloseHandle(h);
        if r.0 != 0 {
            return None;
        }
        let n = buf.iter().position(|&c| c == 0).unwrap_or(0);
        (n > 0).then(|| String::from_utf16_lossy(&buf[..n]))
    }
}

/// AppUserModelID set on a window (what the taskbar groups by).
fn window_aumid(hwnd: HWND) -> Option<String> {
    use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
    use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow};
    use windows::Win32::Storage::EnhancedStorage::PKEY_AppUserModel_ID;
    unsafe {
        let store: IPropertyStore = SHGetPropertyStoreForWindow(hwnd).ok()?;
        let v = store.GetValue(&PKEY_AppUserModel_ID).ok()?;
        let s = PropVariantToStringAlloc(&v).ok()?;
        let id = take_pwstr(s);
        (!id.is_empty()).then_some(id)
    }
}

pub(crate) fn exe_of(hwnd: HWND) -> String {
    unsafe {
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return String::new() };
        let mut buf = [0u16; 512];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).is_ok();
        let _ = CloseHandle(h);
        if ok { String::from_utf16_lossy(&buf[..len as usize]) } else { String::new() }
    }
}

/// On screen (not hidden, not on another desktop) and not a tool window.
fn on_taskbar(hwnd: HWND) -> bool {
    unsafe {
        let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        if !IsWindowVisible(hwnd).as_bool() || ex & (WS_EX_TOOLWINDOW.0 | WS_EX_APPWINDOW.0) == WS_EX_TOOLWINDOW.0 {
            return false;
        }
        let mut cloaked = 0u32;
        let _ = DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, &mut cloaked as *mut _ as *mut c_void, 4);
        cloaked == 0
    }
}

/// A window you can resize and minimize: of Wisp's own, Settings and Welcome.
pub(crate) fn normal_window(hwnd: HWND) -> bool {
    let want = WS_THICKFRAME.0 | WS_MINIMIZEBOX.0;
    unsafe { GetWindowLongW(hwnd, GWL_STYLE) as u32 & want == want }
}

/// The window this one belongs to (a dialog's app window), if any.
fn owner(hwnd: HWND) -> Option<HWND> {
    unsafe { GetWindow(hwnd, GW_OWNER) }.ok().filter(|o| !o.is_invalid())
}

/// Belongs to another window and is reached through that one. An error
/// message whose owner is invisible has nothing else to click, so it counts
/// as a window of its own (as does anything that asks for a taskbar button).
fn attached(hwnd: HWND) -> bool {
    let Some(first) = owner(hwnd) else { return false };
    let (ex, style) = unsafe { (GetWindowLongW(hwnd, GWL_EXSTYLE) as u32, GetWindowLongW(hwnd, GWL_STYLE) as u32) };
    if ex & WS_EX_APPWINDOW.0 != 0 {
        return false;
    }
    if style & WS_CAPTION.0 != WS_CAPTION.0 {
        return true; // a menu, tooltip or drop-down
    }
    std::iter::successors(Some(first), |&h| owner(h)).take(16).any(on_taskbar)
}

/// Which of `listed` a window belongs to: itself, or the app window behind a dialog.
pub(crate) fn listed_for(hwnd: HWND, listed: &[isize]) -> Option<isize> {
    std::iter::successors(Some(hwnd), |&h| owner(h)).take(16).map(|h| h.0 as isize).find(|h| listed.contains(h))
}

/// Focus a window, or the message it's waiting on: with an error or a
/// "save changes?" open, the window behind it takes no clicks.
pub(crate) fn bring_forward(hwnd: HWND) {
    unsafe {
        let popup = GetLastActivePopup(hwnd);
        let target = if !popup.is_invalid() && IsWindowVisible(popup).as_bool() { popup } else { hwnd };
        let _ = SetForegroundWindow(target);
    }
}

/// The app's own name from its exe ("Google Chrome"), else the file name.
fn app_name(exe: &str) -> String {
    file_description(exe)
        .or_else(|| Some(std::path::Path::new(exe).file_stem()?.to_string_lossy().into_owned()))
        .unwrap_or_default()
}

fn file_description(exe: &str) -> Option<String> {
    use windows::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
    let path = HSTRING::from(exe);
    unsafe {
        let size = GetFileVersionInfoSizeW(&path, None);
        if size == 0 {
            return None;
        }
        let mut data = vec![0u8; size as usize];
        GetFileVersionInfoW(&path, None, size, data.as_mut_ptr() as *mut c_void).ok()?;
        let (mut at, mut len) = (std::ptr::null_mut::<c_void>(), 0u32);
        // The text is stored per language; use the first one.
        if !VerQueryValueW(data.as_ptr() as *const c_void, w!("\\VarFileInfo\\Translation"), &mut at, &mut len).as_bool() || len < 4 {
            return None;
        }
        let lang = (at as *const [u16; 2]).read_unaligned();
        let key = HSTRING::from(format!("\\StringFileInfo\\{:04x}{:04x}\\FileDescription", lang[0], lang[1]));
        if !VerQueryValueW(data.as_ptr() as *const c_void, &key, &mut at, &mut len).as_bool() || len == 0 {
            return None;
        }
        let text = String::from_utf16_lossy(std::slice::from_raw_parts(at as *const u16, len as usize));
        let text = text.trim_end_matches('\0').trim();
        (!text.is_empty()).then(|| text.to_string())
    }
}

unsafe extern "system" fn collect(hwnd: HWND, lp: LPARAM) -> BOOL {
    unsafe {
        let out = &mut *(lp.0 as *mut Vec<Win>);
        if !on_taskbar(hwnd) || attached(hwnd) {
            return TRUE;
        }
        let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        let mut buf = [0u16; 256];
        let n = GetWindowTextW(hwnd, &mut buf) as usize;
        let mut title = String::from_utf16_lossy(&buf[..n]);
        if title == "Program Manager" {
            return TRUE;
        }
        let exe = exe_of(hwnd);
        if exe.to_ascii_lowercase().ends_with("\\wisp.exe") && !normal_window(hwnd) {
            return TRUE; // the notch, dock and launcher
        }
        // Some real windows have no title (installer splash screens). The
        // Windows taskbar shows them under the app's name. Helper windows
        // without one, and Explorer's own pop-ups, stay out.
        if title.trim().is_empty() {
            let mut r = RECT::default();
            let empty = GetWindowRect(hwnd, &mut r).is_err() || r.right <= r.left || r.bottom <= r.top;
            if empty || ex & (WS_EX_NOACTIVATE.0 | WS_EX_TRANSPARENT.0) != 0 || exe.to_ascii_lowercase().ends_with("\\explorer.exe") {
                return TRUE;
            }
            title = app_name(&exe);
            if title.is_empty() {
                return TRUE;
            }
        }
        // Store / packaged apps (hosted by ApplicationFrameHost, or running
        // from WindowsApps like WhatsApp): their exe has no usable icon, so
        // use the app ID for the real logo and for grouping.
        let lower = exe.to_ascii_lowercase();
        let packaged = lower.ends_with("\\applicationframehost.exe") || lower.contains("\\windowsapps\\");
        let aumid = if packaged { window_aumid(hwnd).or_else(|| process_aumid(hwnd)) } else { None };
        out.push(Win { hwnd: hwnd.0 as i64, title, exe, minimized: IsIconic(hwnd).as_bool(), aumid });
        TRUE
    }
}

#[tauri::command]
pub fn launcher_windows() -> Vec<Win> {
    let mut out: Vec<Win> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(collect), LPARAM(&mut out as *mut _ as isize));
    }
    out
}

#[tauri::command(async)] // an app that isn't answering would hold up all of Wisp
pub fn launcher_focus_window(window: WebviewWindow, hwnd: i64) {
    let target = HWND(hwnd as *mut c_void);
    unsafe {
        if IsIconic(target).as_bool() {
            let _ = ShowWindow(target, SW_RESTORE);
        }
        bring_forward(target);
    }
    hide(&window);
}

// ---------- links and system actions ----------

/// Only Settings pages and web links: nothing else can be launched this way.
#[tauri::command]
pub fn launcher_open_uri(app: AppHandle, uri: String) -> Result<(), String> {
    use tauri_plugin_opener::OpenerExt;
    if !(uri.starts_with("ms-settings:") || uri.starts_with("https://")) {
        return Err("blocked link".into());
    }
    app.opener().open_url(uri, None::<&str>).map_err(|e| e.to_string())
}

/// Lock / sleep / restart / shut down / sign out. The launcher asks for a
/// second Enter before anything except lock.
#[tauri::command]
pub fn launcher_system(action: String) -> Result<(), String> {
    let run = |args: &[&str]| {
        std::process::Command::new("shutdown.exe").args(args).spawn().map(|_| ()).map_err(|e| e.to_string())
    };
    match action.as_str() {
        "lock" => unsafe { LockWorkStation().map_err(|e| e.to_string()) },
        "sleep" => unsafe {
            if SetSuspendState(false, false, false) { Ok(()) } else { Err("sleep failed".into()) }
        },
        "restart" => run(&["/r", "/t", "0"]),
        "shutdown" => run(&["/s", "/t", "0"]),
        "signout" => run(&["/l"]),
        _ => Err("unknown action".into()),
    }
}

/// Ask the notch to run something (start a timer, toggle coffee).
#[tauri::command]
pub fn launcher_notch(app: AppHandle, command: serde_json::Value) {
    let _ = app.emit_to(crate::notch::LABEL, "notch-command", command);
}

// ---------- paste text, move windows (act on the app you were in) ----------

/// Snippets: put the text on the clipboard and paste it into the app that had
/// focus before the launcher opened.
#[tauri::command]
pub async fn launcher_paste(window: WebviewWindow, text: String) -> Result<(), String> {
    use windows::Win32::UI::Input::KeyboardAndMouse::{SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, VIRTUAL_KEY, VK_CONTROL, VK_V};
    crate::clipboard::copy_text(&text)?;
    let target = crate::watcher::prev_foreground();
    hide(&window);
    if target == 0 {
        return Ok(());
    }
    unsafe {
        let _ = SetForegroundWindow(HWND(target as _));
    }
    std::thread::sleep(std::time::Duration::from_millis(120));
    // Only if focus really went back: never type into some other window.
    if unsafe { GetForegroundWindow() }.0 as isize != target {
        return Ok(()); // it's on the clipboard, ready for Ctrl+V
    }
    let key = |k: VIRTUAL_KEY, up: bool| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: k, dwFlags: if up { KEYEVENTF_KEYUP } else { Default::default() }, ..Default::default() } },
    };
    unsafe {
        SendInput(&[key(VK_CONTROL, false), key(VK_V, false), key(VK_V, true), key(VK_CONTROL, true)], size_of::<INPUT>() as i32);
    }
    Ok(())
}

/// "left half", "top right", "center"...: move the window you were in.
/// `area` = x, y, width, height as fractions of the screen's work area.
#[tauri::command]
pub async fn launcher_snap(window: WebviewWindow, area: [f64; 4]) -> Result<(), String> {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Dwm::DWMWA_EXTENDED_FRAME_BOUNDS;
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
    let h = HWND(crate::watcher::prev_foreground() as _);
    hide(&window);
    if area.iter().any(|v| !(0.0..=1.0).contains(v)) {
        return Err("bad size".into());
    }
    unsafe {
        if !IsWindow(Some(h)).as_bool() {
            return Err("no window to move".into());
        }
        if GetWindowLongW(h, GWL_STYLE) as u32 & WS_THICKFRAME.0 == 0 {
            return Err("that window can't be resized".into());
        }
        if IsZoomed(h).as_bool() || IsIconic(h).as_bool() {
            let _ = ShowWindow(h, SW_RESTORE);
        }
        let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        if !GetMonitorInfoW(MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST), &mut mi).as_bool() {
            return Err("no screen".into());
        }
        // Windows have invisible resize borders: line up what you can see.
        let (mut outer, mut seen) = (RECT::default(), RECT::default());
        let _ = GetWindowRect(h, &mut outer);
        if DwmGetWindowAttribute(h, DWMWA_EXTENDED_FRAME_BOUNDS, &mut seen as *mut _ as *mut c_void, size_of::<RECT>() as u32).is_err() {
            seen = outer;
        }
        let w = mi.rcWork;
        let (ww, wh) = ((w.right - w.left) as f64, (w.bottom - w.top) as f64);
        let x = w.left + (area[0] * ww).round() as i32 - (seen.left - outer.left);
        let y = w.top + (area[1] * wh).round() as i32 - (seen.top - outer.top);
        let cx = (area[2] * ww).round() as i32 + (seen.left - outer.left) + (outer.right - seen.right);
        let cy = (area[3] * wh).round() as i32 + (seen.top - outer.top) + (outer.bottom - seen.bottom);
        SetWindowPos(h, None, x, y, cx, cy, SWP_NOZORDER).map_err(|_| "Windows didn't allow moving that window")?;
        let _ = SetForegroundWindow(h);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A window without a title (an installer's splash) is listed under its
    /// app's name; one that can't be activated is a helper and isn't.
    #[test]
    fn untitled_windows() {
        let make = |ex| unsafe {
            CreateWindowExW(ex, w!("Static"), w!(""), WS_POPUP | WS_VISIBLE, 40, 40, 120, 60, None, None, None, None).unwrap()
        };
        let (splash, helper) = (make(WS_EX_TOPMOST), make(WS_EX_NOACTIVATE));
        let all = launcher_windows();
        for w in &all {
            println!("{} | {}", w.exe.rsplit('\\').next().unwrap_or(""), if w.title.is_empty() { "NO TITLE" } else { "has a name" });
        }
        let find = |h: HWND| all.iter().find(|w| w.hwnd == h.0 as i64);
        assert!(find(splash).is_some_and(|w| !w.title.is_empty()));
        assert!(find(helper).is_none());
        for h in [splash, helper] {
            let _ = unsafe { DestroyWindow(h) };
        }
        assert!(all.iter().all(|w| !w.title.trim().is_empty()));
        assert_eq!(app_name("C:\\nowhere\\Some App.exe"), "Some App");
        assert_eq!(app_name("C:\\Windows\\System32\\notepad.exe"), "Notepad");
    }

    /// An error message is on its own when its app has no window to click,
    /// and is reached through the app's window when there is one.
    #[test]
    fn error_messages() {
        let make = |title, style, owner| unsafe {
            CreateWindowExW(Default::default(), w!("Static"), title, style, 40, 40, 160, 90, owner, None, None, None).unwrap()
        };
        let dialog = WS_POPUP | WS_VISIBLE | WS_CAPTION | WS_SYSMENU;
        let hidden = make(w!("hidden app"), WS_OVERLAPPED, None);
        let lost = make(w!("Error"), dialog, Some(hidden));
        let nested = make(w!("Error 2"), dialog, Some(lost));
        let tip = make(w!("tip"), WS_POPUP | WS_VISIBLE, Some(hidden));
        let app = make(w!("app"), WS_OVERLAPPEDWINDOW | WS_VISIBLE, None);
        let error = make(w!("Error"), dialog, Some(app));
        let ids: Vec<isize> = launcher_windows().iter().map(|w| w.hwnd as isize).collect();
        let on = |h: HWND| ids.contains(&(h.0 as isize));
        assert!(on(lost), "message with a hidden owner");
        assert!(on(app));
        assert!(!on(hidden) && !on(nested) && !on(tip) && !on(error));
        assert_eq!(listed_for(error, &ids), Some(app.0 as isize));
        assert_eq!(listed_for(nested, &ids), Some(lost.0 as isize));
        // Wisp's Settings has the app's kind of frame; its notch and dock don't.
        assert!(normal_window(app) && !normal_window(tip) && !normal_window(lost));
        for h in [error, app, tip, nested, lost, hidden] {
            let _ = unsafe { DestroyWindow(h) };
        }
    }
}
