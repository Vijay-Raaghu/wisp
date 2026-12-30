//! A short diary of rare events (waking up, hiding for a fullscreen app, a
//! window pushed out of place), for finding problems that only happen now and
//! then. It stays on this PC, next to the settings, and holds no window titles.

use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;

use windows::Win32::System::SystemInformation::GetLocalTime;

const MAX: u64 = 64 * 1024;
/// The last line written, and how often it came again.
static LAST: Mutex<Option<(String, u32)>> = Mutex::new(None);

fn file() -> Option<PathBuf> {
    crate::settings::folder().map(|d| d.join("wisp.log"))
}

pub fn add(text: &str) {
    if cfg!(test) {
        return;
    }
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    // The same thing over and over is written three times, not a thousand.
    let n = match last.as_mut() {
        Some((t, n)) if t == text => {
            *n += 1;
            *n
        }
        _ => {
            *last = Some((text.to_string(), 1));
            1
        }
    };
    if n > 3 {
        return;
    }
    let Some(f) = file() else { return };
    if std::fs::metadata(&f).is_ok_and(|m| m.len() > MAX) {
        let _ = std::fs::rename(&f, f.with_extension("old.log"));
    }
    let t = unsafe { GetLocalTime() };
    if let Ok(mut out) = std::fs::OpenOptions::new().create(true).append(true).open(&f) {
        let _ = writeln!(out, "{}-{:02}-{:02} {:02}:{:02}:{:02}.{:03}  {text}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond, t.wMilliseconds);
        let _ = out.sync_data(); // still there after a forced shutdown
    }
}
