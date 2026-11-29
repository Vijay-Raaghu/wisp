//! A hidden message window on its own thread. It blocks in GetMessage, so it
//! costs nothing while idle, and reacts to two system events:
//! - ABN_FULLSCREENAPP: registered as an appbar (ABM_NEW only, no ABM_SETPOS,
//!   so it reserves no screen space and never touches the real taskbar).
//! - WM_DISPLAYCHANGE: monitors or resolution changed, so re-center the notch.

use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::OnceLock;

use tauri::{AppHandle, Manager};
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{SHAppBarMessage, ABM_NEW, ABM_REMOVE, ABN_FULLSCREENAPP, APPBARDATA};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::notch;

static APP: OnceLock<AppHandle> = OnceLock::new();
static WATCHER: AtomicIsize = AtomicIsize::new(0);
const WM_APPBAR: u32 = WM_APP + 1;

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

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            DispatchMessageW(&msg);
        }
    });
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
            if let Some(win) = notch_window() {
                notch::show(&win, lp.0 == 0);
            }
            LRESULT(0)
        }
        WM_DISPLAYCHANGE => {
            if let Some(win) = notch_window() {
                notch::place(&win);
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            let mut abd = appbar(hwnd);
            unsafe {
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
