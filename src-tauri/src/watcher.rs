//! A hidden message window on its own thread. It blocks in GetMessage, so it
//! costs nothing while idle, and reacts to two system events:
//! - ABN_FULLSCREENAPP: registered as an appbar (ABM_NEW only, no ABM_SETPOS,
//!   so it reserves no screen space and never touches the real taskbar).
//! - WM_DISPLAYCHANGE: monitors or resolution changed, so re-center the notch.
//! - WM_CLIPBOARDUPDATE: something was copied (clipboard history).
//! - WM_HOTKEY: Alt+Space opens the launcher.
//! - EVENT_SYSTEM_FOREGROUND (WinEvent hook): remembers the last other app
//!   with focus. WebView2 activates the notch on click, so collapsing hands
//!   focus back and Ctrl+V after a clipboard click lands in your app.

use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::OnceLock;

use tauri::{AppHandle, Manager};
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{SHAppBarMessage, ABM_NEW, ABM_REMOVE, ABN_FULLSCREENAPP, APPBARDATA};
use windows::Win32::System::DataExchange::{AddClipboardFormatListener, RemoveClipboardFormatListener};
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::notch;

static APP: OnceLock<AppHandle> = OnceLock::new();
static WATCHER: AtomicIsize = AtomicIsize::new(0);
static PREV_FOREGROUND: AtomicIsize = AtomicIsize::new(0);
const WM_APPBAR: u32 = WM_APP + 1;
const CLIP_TIMER: usize = 1;
const CLIP_SETTLE_MS: u32 = 150;

pub fn start(app: AppHandle) {
    let _ = APP.set(app);
    std::thread::spawn(|| unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let class = w!("WispWatcher");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: hinst.into(),
            lpszClassName: class,
            ..Default::default()
        };
        RegisterClassW(&wc);
        let Ok(hwnd) = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            class,
            w!("Wisp watcher"),
            WS_POPUP,
            0, 0, 0, 0,
            None,
            None,
            Some(hinst.into()),
            None,
        ) else {
            return;
        };
        WATCHER.store(hwnd.0 as isize, Ordering::SeqCst);

        let mut abd = appbar(hwnd);
        SHAppBarMessage(ABM_NEW, &mut abd);
        let _ = AddClipboardFormatListener(hwnd);
        crate::launcher::register_hotkey(hwnd);
        // Remember the last app (not us) that had focus, to hand focus back.
        let hook = SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            None,
            Some(on_foreground),
            0,
            0,
            WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
        );
        PREV_FOREGROUND.store(GetForegroundWindow().0 as isize, Ordering::SeqCst);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            DispatchMessageW(&msg);
        }
        if !hook.is_invalid() {
            let _ = UnhookWinEvent(hook);
        }
    });
}

unsafe extern "system" fn on_foreground(
    _hook: HWINEVENTHOOK,
    _event: u32,
    hwnd: HWND,
    _id_object: i32,
    _id_child: i32,
    _thread: u32,
    _time: u32,
) {
    if hwnd.is_invalid() {
        return;
    }
    // Never hand focus back to the taskbar.
    let mut buf = [0u16; 32];
    let n = unsafe { GetClassNameW(hwnd, &mut buf) } as usize;
    let class = String::from_utf16_lossy(&buf[..n]);
    if class != "Shell_TrayWnd" && class != "Shell_SecondaryTrayWnd" {
        PREV_FOREGROUND.store(hwnd.0 as isize, Ordering::SeqCst);
    }
}

/// If the notch has focus, give it back to the app that had it before.
pub fn restore_foreground(notch: HWND) {
    let prev = PREV_FOREGROUND.load(Ordering::SeqCst);
    unsafe {
        if prev != 0 && GetForegroundWindow() == notch {
            let _ = SetForegroundWindow(HWND(prev as _));
        }
    }
}

/// Unregister the appbar before the process exits.
pub fn stop() {
    let h = WATCHER.swap(0, Ordering::SeqCst);
    if h != 0 {
        unsafe {
            SendMessageW(HWND(h as _), WM_CLOSE, None, None);
        }
    }
}

/// Foreground window covers its whole monitor and isn't the desktop/taskbar.
unsafe fn really_fullscreen() -> bool {
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
    unsafe {
        let fg = GetForegroundWindow();
        if fg.is_invalid() {
            return false;
        }
        let mut buf = [0u16; 64];
        let n = GetClassNameW(fg, &mut buf) as usize;
        let class = String::from_utf16_lossy(&buf[..n]);
        if matches!(class.as_str(), "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd") {
            return false;
        }
        let mut r = windows::Win32::Foundation::RECT::default();
        if GetWindowRect(fg, &mut r).is_err() {
            return false;
        }
        let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        if !GetMonitorInfoW(MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST), &mut mi).as_bool() {
            return false;
        }
        let m = mi.rcMonitor;
        r.left <= m.left && r.top <= m.top && r.right >= m.right && r.bottom >= m.bottom
    }
}

pub fn hwnd() -> Option<HWND> {
    match WATCHER.load(Ordering::SeqCst) {
        0 => None,
        h => Some(HWND(h as _)),
    }
}

fn appbar(hwnd: HWND) -> APPBARDATA {
    APPBARDATA {
        cbSize: size_of::<APPBARDATA>() as u32,
        hWnd: hwnd,
        uCallbackMessage: WM_APPBAR,
        ..Default::default()
    }
}

fn notch_window() -> Option<tauri::WebviewWindow> {
    APP.get()?.get_webview_window(notch::LABEL)
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_APPBAR if wp.0 as u32 == ABN_FULLSCREENAPP => {
            // The shell also reports the desktop/taskbar as "fullscreen" on
            // some PCs, so only hide for a real fullscreen window.
            let full = lp.0 != 0 && unsafe { really_fullscreen() };
            if let Some(win) = notch_window() {
                notch::show(&win, !full);
            }
            LRESULT(0)
        }
        WM_DISPLAYCHANGE => {
            if let Some(win) = notch_window() {
                notch::place(&win);
            }
            LRESULT(0)
        }
        crate::launcher::WM_SET_HOTKEY => {
            LRESULT(crate::launcher::swap_hotkey(hwnd, wp.0 as u32, lp.0 as u32) as isize)
        }
        WM_HOTKEY if wp.0 as i32 == crate::launcher::HOTKEY_ID => {
            if let Some(app) = APP.get() {
                crate::launcher::toggle(app);
            }
            LRESULT(0)
        }
        WM_CLIPBOARDUPDATE => {
            // Don't read right away: apps using the OLE clipboard write in two
            // steps, and opening it in between makes their second step fail.
            // A one-shot timer (restarted on each change) waits for them.
            unsafe { SetTimer(Some(hwnd), CLIP_TIMER, CLIP_SETTLE_MS, None) };
            LRESULT(0)
        }
        WM_TIMER if wp.0 == CLIP_TIMER => {
            let _ = unsafe { KillTimer(Some(hwnd), CLIP_TIMER) };
            crate::clipboard::on_update(hwnd);
            LRESULT(0)
        }
        WM_CLOSE => {
            let mut abd = appbar(hwnd);
            unsafe {
                let _ = RemoveClipboardFormatListener(hwnd);
                SHAppBarMessage(ABM_REMOVE, &mut abd);
                let _ = DestroyWindow(hwnd);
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
