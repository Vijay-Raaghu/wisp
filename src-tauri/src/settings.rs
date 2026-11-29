//! Small JSON settings file (%LOCALAPPDATA%\com.wisp.app\settings.json) and
//! the on-demand Settings window (created when opened, destroyed when closed).

use std::path::PathBuf;
use std::sync::OnceLock;

use serde_json::Value;
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindowBuilder};

pub const LABEL: &str = "settings";
static APP: OnceLock<AppHandle> = OnceLock::new();

pub fn init(app: &AppHandle) {
    let _ = APP.set(app.clone());
}

fn file() -> Option<PathBuf> {
    match APP.get() {
        Some(app) => app.path().app_local_data_dir().ok().map(|d| d.join("settings.json")),
        // Before Tauri starts (wisp.exe --restore-taskbar): same folder by hand.
        None => std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("com.wisp.app").join("settings.json")),
    }
}

pub fn load() -> Value {
    file()
        .and_then(|f| std::fs::read_to_string(f).ok())
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_else(|| serde_json::json!({}))
}

/// Read-modify-write one top-level key.
pub fn set(key: &str, value: Value) {
    let Some(f) = file() else { return };
    let mut v = load();
    v[key] = value;
    if let Some(d) = f.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::write(f, serde_json::to_string_pretty(&v).unwrap_or_default());
}

pub fn open(app: &AppHandle) {
    if let Some(w) = app.get_webview_window(LABEL) {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
        return;
    }
    let _ = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::default())
        .title("Wisp settings")
        .inner_size(600.0, 680.0)
        .min_inner_size(480.0, 480.0)
        .center()
        .build();
}

#[tauri::command]
pub async fn open_settings(app: AppHandle) {
    open(&app);
}
