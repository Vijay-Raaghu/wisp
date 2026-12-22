//! Microphone / camera in use: the dots in the island, like a phone's.
//!
//! Windows notes every app's microphone and camera use in the registry (it's
//! what Settings -> Privacy shows): an app whose "last used" has a start and
//! no stop is using it now. One thread sleeps in RegNotifyChangeKeyValue
//! until something there changes, so it costs nothing in between. Wisp only
//! reads the app names and never touches the microphone or camera itself.

use std::sync::OnceLock;

use serde::Serialize;
use tauri::{AppHandle, Emitter};
use windows::core::{w, HSTRING, PCWSTR, PWSTR};
use windows::Win32::System::Registry::*;

const STORE: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\CapabilityAccessManager\\ConsentStore");
const KEY: &str = "privacyDots";

static APP: OnceLock<AppHandle> = OnceLock::new();

#[derive(Serialize, Clone, Default, PartialEq)]
pub struct InUse {
    mic: Vec<String>,
    camera: Vec<String>,
}

fn enabled() -> bool {
    crate::settings::load().get(KEY).and_then(|v| v.as_bool()).unwrap_or(true)
}

pub fn init(app: &AppHandle) {
    let _ = APP.set(app.clone());
    std::thread::spawn(|| unsafe {
        let mut key = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, STORE, None, KEY_READ | KEY_NOTIFY, &mut key).0 != 0 {
            return;
        }
        let mut last = InUse::default();
        loop {
            let now = if enabled() { current() } else { InUse::default() };
            if now != last {
                last = now.clone();
                if let Some(app) = APP.get() {
                    let _ = app.emit_to(crate::notch::LABEL, "privacy", now);
                }
            }
            // Blocks here until an app starts or stops using something.
            if RegNotifyChangeKeyValue(key, true, REG_NOTIFY_CHANGE_NAME | REG_NOTIFY_CHANGE_LAST_SET, None, false).0 != 0 {
                break;
            }
        }
        let _ = RegCloseKey(key);
    });
}

fn current() -> InUse {
    InUse { mic: using("microphone"), camera: using("webcam") }
}

/// Apps using this right now.
fn using(what: &str) -> Vec<String> {
    let mut out = Vec::new();
    unsafe {
        let mut root = HKEY::default();
        let path = HSTRING::from(format!("{}\\{what}", STORE.to_string().unwrap_or_default()));
        if RegOpenKeyExW(HKEY_CURRENT_USER, &path, None, KEY_READ, &mut root).0 != 0 {
            return out;
        }
        for app in subkeys(root) {
            if app == "NonPackaged" {
                let mut desktop = HKEY::default();
                if RegOpenKeyExW(root, w!("NonPackaged"), None, KEY_READ, &mut desktop).0 == 0 {
                    for exe in subkeys(desktop) {
                        // "C:#Program Files#Zoom#zoom.exe"
                        let file = exe.rsplit('#').next().unwrap_or(&exe).to_string();
                        // An app that crashed never wrote its stop: it must be running.
                        if active(desktop, &exe) && !file.eq_ignore_ascii_case("wisp.exe") && running(&file) {
                            out.push(file.trim_end_matches(".exe").to_string());
                        }
                    }
                    let _ = RegCloseKey(desktop);
                }
            } else if active(root, &app) {
                // "Microsoft.WindowsCamera_8wekyb3d8bbwe"
                let name = app.split('_').next().unwrap_or(&app);
                out.push(name.rsplit('.').next().unwrap_or(name).to_string());
            }
        }
        let _ = RegCloseKey(root);
    }
    out.dedup();
    out
}

unsafe fn subkeys(k: HKEY) -> Vec<String> {
    let mut out = Vec::new();
    let mut buf = [0u16; 512];
    for i in 0.. {
        let mut n = buf.len() as u32;
        if unsafe { RegEnumKeyExW(k, i, Some(PWSTR(buf.as_mut_ptr())), &mut n, None, None, None, None) }.0 != 0 {
            break;
        }
        out.push(String::from_utf16_lossy(&buf[..n as usize]));
    }
    out
}

unsafe fn active(k: HKEY, app: &str) -> bool {
    let read = |name: PCWSTR| {
        let (mut v, mut size) = (0u64, 8u32);
        let r = unsafe { RegGetValueW(k, &HSTRING::from(app), name, RRF_RT_REG_QWORD, None, Some(&mut v as *mut u64 as *mut _), Some(&mut size)) };
        (r.0 == 0).then_some(v)
    };
    read(w!("LastUsedTimeStart")).is_some_and(|t| t > 0) && read(w!("LastUsedTimeStop")) == Some(0)
}

fn running(exe: &str) -> bool {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::*;
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return true };
        let mut p = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut found = false;
        let mut more = Process32FirstW(snap, &mut p).is_ok();
        while more && !found {
            let n = p.szExeFile.iter().position(|&c| c == 0).unwrap_or(0);
            found = String::from_utf16_lossy(&p.szExeFile[..n]).eq_ignore_ascii_case(exe);
            more = Process32NextW(snap, &mut p).is_ok();
        }
        let _ = CloseHandle(snap);
        found
    }
}

#[tauri::command]
pub async fn privacy_get() -> InUse {
    if enabled() { current() } else { InUse::default() }
}

#[tauri::command]
pub fn privacy_enabled() -> bool {
    enabled()
}

#[tauri::command]
pub async fn privacy_set(app: AppHandle, on: bool) {
    crate::settings::set(KEY, serde_json::Value::Bool(on));
    let _ = app.emit_to(crate::notch::LABEL, "privacy", if on { current() } else { InUse::default() });
}
