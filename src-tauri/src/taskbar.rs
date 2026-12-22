//! Wisp dock mode: hide the Windows taskbar while Wisp's own dock (wdock.rs)
//! stands in for it. (Restored from the old island bar, without its tray
//! stand-in: tray icons now live in the notch, relayed by the taskbar add-on.)
//!
//! Hiding = taskbar set to auto-hide (so it stops reserving screen space)
//! plus its windows hidden. A WinEvent hook on Explorer re-hides them if
//! Explorer shows them again, and "TaskbarCreated" (Explorer restarted)
//! hides the new one. All of it runs on the watcher thread.
//!
//! Always reversible:
//! - turning the option off, the bar's right-click menu or quitting Wisp
//!   shows the taskbar and puts its auto-hide setting back;
//! - the original auto-hide setting is saved before the first change, so if
//!   Wisp crashes, the next start (or `wisp.exe --restore-taskbar`, run by the
//!   uninstaller) restores it.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::Shell::{SHAppBarMessage, ABM_GETSTATE, ABM_SETSTATE, ABS_AUTOHIDE, APPBARDATA};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GetClassNameW, GetWindowThreadProcessId, IsWindowVisible, PostMessageW,
    RegisterWindowMessageW, SetWindowPos, ShowWindow, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, EVENT_OBJECT_SHOW, OBJID_WINDOW, SW_HIDE, SW_SHOWNA, WINEVENT_OUTOFCONTEXT, WM_APP,
};

use crate::settings;

/// Watcher message: wParam 1 = hide the taskbar, 0 = show it again.
pub const WM_TASKBAR: u32 = WM_APP + 6;
/// Settings key holding the taskbar's own auto-hide setting while Wisp has it hidden.
const SAVED: &str = "taskbarRestore";
/// The user's own auto-hide value while Settings -> "Hide automatically" has it on.
const SAVED_AUTOHIDE: &str = "autohideRestore";
/// Watcher message: bring Windows' auto-hide in line with the option.
pub const WM_AUTOHIDE: u32 = WM_APP + 7;

static HIDDEN: AtomicBool = AtomicBool::new(false);
static HOOK: AtomicIsize = AtomicIsize::new(0);

/// Explorer broadcasts this after it (re)creates the taskbar.
pub fn taskbar_created_msg() -> u32 {
    static MSG: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *MSG.get_or_init(|| unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) })
}

/// Explorer's main taskbar plus the ones on other monitors (never Wisp's
/// own stand-in "Shell_TrayWnd" from tray.rs).
pub(crate) fn tray_windows() -> Vec<HWND> {
    let mut out = Vec::new();
    let me = unsafe { windows::Win32::System::Threading::GetCurrentProcessId() };
    unsafe {
        let mut prev: Option<HWND> = None;
        while let Ok(h) = FindWindowExW(None, prev, w!("Shell_TrayWnd"), PCWSTR::null()) {
            let mut pid = 0u32;
            GetWindowThreadProcessId(h, Some(&mut pid));
            if pid != me {
                out.push(h);
                break;
            }
            prev = Some(h);
        }
        let mut prev: Option<HWND> = None;
        while let Ok(h) = FindWindowExW(None, prev, w!("Shell_SecondaryTrayWnd"), PCWSTR::null()) {
            out.push(h);
            prev = Some(h);
        }
    }
    out
}

fn appbar(tray: HWND) -> APPBARDATA {
    APPBARDATA { cbSize: size_of::<APPBARDATA>() as u32, hWnd: tray, ..Default::default() }
}

fn autohide() -> bool {
    let Some(&tray) = tray_windows().first() else { return false };
    let mut abd = appbar(tray);
    unsafe { SHAppBarMessage(ABM_GETSTATE, &mut abd) as u32 & ABS_AUTOHIDE != 0 }
}

fn set_autohide(on: bool) {
    let Some(&tray) = tray_windows().first() else { return };
    let mut abd = appbar(tray);
    abd.lParam = LPARAM(if on { ABS_AUTOHIDE as isize } else { 0 });
    unsafe {
        SHAppBarMessage(ABM_SETSTATE, &mut abd);
    }
}

fn saved_autohide() -> Option<bool> {
    settings::load().get(SAVED)?.get("autohide")?.as_bool()
}

/// Ask the watcher thread to hide or show the taskbar.
pub fn request(hide: bool) {
    if let Some(h) = crate::watcher::hwnd() {
        unsafe {
            let _ = PostMessageW(Some(h), WM_TASKBAR, WPARAM(hide as usize), LPARAM(0));
        }
    }
}

/// Ask the watcher thread to apply the "Hide automatically" option.
pub fn request_autohide() {
    if let Some(h) = crate::watcher::hwnd() {
        unsafe {
            let _ = PostMessageW(Some(h), WM_AUTOHIDE, WPARAM(0), LPARAM(0));
        }
    }
}

/// Settings -> Taskbar -> "Hide automatically" for the Windows and restyled
/// taskbar: Windows' own auto-hide, with the user's value saved first and put
/// back when it's off (or Wisp quits: `on` = false). The Wisp dock hides the
/// taskbar itself and slides on its own, so it's left alone then.
pub fn apply_autohide(on: bool) {
    crate::attention::watch(on);
    if is_hidden() {
        return;
    }
    let saved = settings::load().get(SAVED_AUTOHIDE).and_then(|v| v.get("autohide")).and_then(|v| v.as_bool());
    if on {
        if saved.is_none() {
            settings::set(SAVED_AUTOHIDE, serde_json::json!({ "autohide": autohide() }));
        }
        set_autohide(true);
    } else if let Some(was) = saved {
        set_autohide(was);
        settings::set(SAVED_AUTOHIDE, serde_json::Value::Null);
    }
}

/// The option as it applies now (off while the Wisp dock replaces the taskbar).
pub fn autohide_wanted() -> bool {
    let o = crate::dock::options();
    o.autohide && !o.own
}

/// Watcher thread: hide the taskbar (safe to call again, e.g. after Explorer restarts).
pub fn hide() {
    // Put the user's own auto-hide back first, so that's what gets saved.
    if !is_hidden() {
        apply_autohide(false);
    }
    if saved_autohide().is_none() {
        // Remember the user's own setting before the first change.
        settings::set(SAVED, serde_json::json!({ "autohide": autohide() }));
    }
    set_autohide(true);
    let trays = tray_windows();
    for &t in &trays {
        unsafe {
            let _ = ShowWindow(t, SW_HIDE);
        }
    }
    HIDDEN.store(true, Ordering::SeqCst);
    // Re-hook on Explorer's current process (it changes if Explorer restarts).
    unhook();
    if let Some(&tray) = trays.first() {
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(tray, Some(&mut pid)) };
        let h = unsafe { SetWinEventHook(EVENT_OBJECT_SHOW, EVENT_OBJECT_SHOW, None, Some(on_show), pid, 0, WINEVENT_OUTOFCONTEXT) };
        if !h.is_invalid() {
            HOOK.store(h.0 as isize, Ordering::SeqCst);
        }
    }
}

/// Show the taskbar again and put its auto-hide setting back.
pub fn restore() {
    HIDDEN.store(false, Ordering::SeqCst);
    unhook();
    for t in tray_windows() {
        unsafe {
            let _ = SetWindowPos(t, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            let _ = ShowWindow(t, SW_SHOWNA);
        }
    }
    if let Some(was) = saved_autohide() {
        set_autohide(was);
        settings::set(SAVED, serde_json::Value::Null);
    }
}

pub fn is_hidden() -> bool {
    HIDDEN.load(Ordering::SeqCst)
}

/// At startup: a saved setting with replace mode off means Wisp didn't get
/// to put the taskbar back last time (crash, power loss), so do it now.
pub fn recover_if_needed(replace_on: bool) {
    if replace_on {
        hide();
    } else if saved_autohide().is_some() || tray_windows().iter().any(|&t| unsafe { !IsWindowVisible(t).as_bool() }) {
        restore();
    }
}

fn unhook() {
    let h = HOOK.swap(0, Ordering::SeqCst);
    if h != 0 {
        unsafe {
            let _ = UnhookWinEvent(HWINEVENTHOOK(h as *mut c_void));
        }
    }
}

/// Explorer showed one of its windows: if it's a taskbar, hide it again.
unsafe extern "system" fn on_show(
    _hook: HWINEVENTHOOK,
    _event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _thread: u32,
    _time: u32,
) {
    if id_object != OBJID_WINDOW.0 || id_child != 0 || !HIDDEN.load(Ordering::SeqCst) {
        return;
    }
    let mut buf = [0u16; 32];
    let n = unsafe { GetClassNameW(hwnd, &mut buf) } as usize;
    let class = String::from_utf16_lossy(&buf[..n]);
    if class == "Shell_TrayWnd" || class == "Shell_SecondaryTrayWnd" {
        unsafe {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
    }
}
