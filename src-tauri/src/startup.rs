//! "Start with Windows": one per-user value under
//! HKCU\Software\Microsoft\Windows\CurrentVersion\Run (no admin, shows in
//! Task Manager's Startup apps). Off by default; Settings turns it on and off,
//! and the uninstaller removes it.

use std::ffi::c_void;

use serde::Serialize;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::{
    RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_BINARY, RRF_RT_REG_SZ,
};

const RUN: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
/// Task Manager's on/off switch for startup apps lives here.
const APPROVED: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved\\Run");
const NAME: PCWSTR = w!("Wisp");

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StartupState {
    /// Wisp starts when you sign in.
    enabled: bool,
    /// The entry points at this copy of Wisp (not an old or moved one).
    current: bool,
    /// This copy is a development build (in a `target` folder), not installed.
    dev_build: bool,
    /// The program the entry starts, if any.
    path: String,
}

/// `"C:\...\wisp.exe"`, quoted for the Run key.
fn this_command() -> String {
    let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default();
    format!("\"{exe}\"")
}

fn read(key: PCWSTR, flags: windows::Win32::System::Registry::REG_ROUTINE_FLAGS) -> Option<Vec<u8>> {
    unsafe {
        let mut len = 0u32;
        if RegGetValueW(HKEY_CURRENT_USER, key, NAME, flags, None, None, Some(&mut len)) != ERROR_SUCCESS {
            return None;
        }
        let mut buf = vec![0u8; len as usize];
        if RegGetValueW(HKEY_CURRENT_USER, key, NAME, flags, None, Some(buf.as_mut_ptr() as *mut c_void), Some(&mut len))
            != ERROR_SUCCESS
        {
            return None;
        }
        buf.truncate(len as usize);
        Some(buf)
    }
}

fn state() -> StartupState {
    let path = read(RUN, RRF_RT_REG_SZ).map(|b| {
        let wide: Vec<u16> = b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|&c| c != 0).collect();
        String::from_utf16_lossy(&wide)
    });
    // Task Manager marks a disabled entry with an odd first byte (0x03).
    let disabled = read(APPROVED, RRF_RT_REG_BINARY).is_some_and(|b| b.first().is_some_and(|x| x & 1 == 1));
    let exe = this_command();
    StartupState {
        enabled: path.is_some() && !disabled,
        current: path.as_deref().is_some_and(|p| p.eq_ignore_ascii_case(&exe)),
        dev_build: exe.to_lowercase().contains("\\target\\"),
        path: path.unwrap_or_default(),
    }
}

#[tauri::command]
pub fn startup_state() -> StartupState {
    state()
}

#[tauri::command]
pub fn startup_set(on: bool) -> Result<StartupState, String> {
    unsafe {
        // Clear Task Manager's "disabled" mark either way, so on means on.
        let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, APPROVED, NAME);
        if on {
            let wide: Vec<u16> = this_command().encode_utf16().chain(Some(0)).collect();
            let r = RegSetKeyValueW(
                HKEY_CURRENT_USER,
                RUN,
                NAME,
                REG_SZ.0,
                Some(wide.as_ptr() as *const c_void),
                (wide.len() * 2) as u32,
            );
            if r != ERROR_SUCCESS {
                return Err(format!("Couldn't add Wisp to startup ({})", r.0));
            }
        } else {
            let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN, NAME);
        }
    }
    Ok(state())
}
