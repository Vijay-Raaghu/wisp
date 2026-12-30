//! Small JSON settings file (%LOCALAPPDATA%\com.wisp.app\settings.json) and
//! the on-demand Settings window (created when opened, destroyed when closed).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

use serde_json::Value;
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

pub const LABEL: &str = "settings";
static APP: OnceLock<AppHandle> = OnceLock::new();

/// The settings, read once and kept. Everything goes through this lock: with
/// several threads each re-reading and rewriting the file, one could catch it
/// half written, take it for empty and save that over everything.
static CACHE: Mutex<Option<Value>> = Mutex::new(None);
/// No settings file yet: Wisp has never run here (shows the welcome window).
static FIRST_RUN: AtomicBool = AtomicBool::new(false);

pub fn init(app: &AppHandle) {
    let _ = APP.set(app.clone());
    if let Some(f) = file() {
        FIRST_RUN.store(!f.exists() && !backup(&f).exists(), Ordering::SeqCst);
    }
}

pub fn first_run() -> bool {
    FIRST_RUN.load(Ordering::SeqCst)
}

fn file() -> Option<PathBuf> {
    match APP.get() {
        Some(app) => app.path().app_local_data_dir().ok().map(|d| d.join("settings.json")),
        // Before Tauri starts (wisp.exe --restore-taskbar): same folder by hand.
        None => std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("com.wisp.app").join("settings.json")),
    }
}

/// Where Wisp keeps its files.
pub fn folder() -> Option<PathBuf> {
    file()?.parent().map(Path::to_path_buf)
}

/// The last good copy, kept next to the file.
fn backup(f: &Path) -> PathBuf {
    f.with_extension("json.bak")
}

fn read(f: &Path) -> Option<Value> {
    let v: Value = serde_json::from_str(&std::fs::read_to_string(f).ok()?).ok()?;
    v.is_object().then_some(v)
}

fn read_or_backup() -> Value {
    file().and_then(|f| read(&f).or_else(|| read(&backup(&f)))).unwrap_or_else(|| serde_json::json!({}))
}

pub fn load() -> Value {
    CACHE.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(read_or_backup).clone()
}

/// Read-modify-write one top-level key.
pub fn set(key: &str, value: Value) {
    let Some(f) = file() else { return };
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    let v = cache.get_or_insert_with(read_or_backup);
    if v.get(key) == Some(&value) {
        return;
    }
    v[key] = value;
    if let Some(d) = f.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    // Written aside and swapped in, so a crash or power cut never leaves half a file.
    let tmp = f.with_extension("json.tmp");
    let Ok(text) = serde_json::to_string_pretty(v) else { return };
    if std::fs::write(&tmp, text).is_ok() {
        if read(&f).is_some() {
            let _ = std::fs::copy(&f, backup(&f));
        }
        let _ = std::fs::rename(&tmp, &f);
    }
}

// ---------- welcome window (first run) ----------

pub const WELCOME: &str = "welcome";

/// Shown once on a new PC: pick a taskbar style and a look. Nothing on the PC
/// changes until something is picked.
pub fn welcome(app: &AppHandle) {
    let win = WebviewWindowBuilder::new(app, WELCOME, WebviewUrl::default())
        .title("Welcome to Wisp")
        .inner_size(640.0, 600.0)
        .min_inner_size(480.0, 480.0)
        .center()
        .build();
    if let Ok(w) = win {
        rest_when_minimized(&w);
    }
}

/// A minimized window's page still draws (a GIF in the wallpaper library
/// keeps playing): tell WebView2 it's hidden until the window is back.
fn rest_when_minimized(win: &WebviewWindow) {
    let w = win.clone();
    let resting = std::sync::atomic::AtomicBool::new(false);
    win.on_window_event(move |e| {
        if !matches!(e, tauri::WindowEvent::Resized(_)) {
            return;
        }
        let min = w.is_minimized().unwrap_or(false);
        if resting.swap(min, std::sync::atomic::Ordering::SeqCst) != min {
            let _ = w.with_webview(move |wv| unsafe {
                let _ = wv.controller().SetIsVisible(!min);
            });
        }
    });
}

#[tauri::command]
pub async fn close_welcome(app: AppHandle) {
    if let Some(w) = app.get_webview_window(WELCOME) {
        let _ = w.close();
    }
}

#[tauri::command]
pub async fn open_welcome(app: AppHandle) {
    match app.get_webview_window(WELCOME) {
        Some(w) => {
            let _ = w.set_focus();
        }
        None => welcome(&app),
    }
}

pub fn open(app: &AppHandle) {
    if let Some(w) = app.get_webview_window(LABEL) {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
        return;
    }
    let win = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::default())
        .title("Wisp settings")
        .inner_size(600.0, 680.0)
        .min_inner_size(480.0, 480.0)
        .center()
        .build();
    if let Ok(w) = win {
        rest_when_minimized(&w);
    }
}

#[tauri::command]
pub async fn open_settings(app: AppHandle) {
    open(&app);
}
