//! Keeps Wisp's dock and notch exactly where Wisp put them.
//!
//! When the screen comes back after sleep, Windows moves windows that reach
//! outside the work area back into it. The dock sits in the strip it reserves
//! itself, outside the work area by design, so it was pushed up by exactly
//! that strip (74 px) and stayed there. Every move of a window goes through
//! WM_WINDOWPOSCHANGING first, so that's where a move that isn't Wisp's own
//! is turned back. Nothing runs in between.

use std::sync::Mutex;

use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::UI::WindowsAndMessaging::{SWP_NOMOVE, WINDOWPOS};

/// Window -> the top left corner it belongs at, screen px.
static PINS: Mutex<Vec<(isize, i32, i32)>> = Mutex::new(Vec::new());

/// `hwnd` belongs at (x, y) from now on. Call before moving it there.
pub fn set(hwnd: HWND, x: i32, y: i32) {
    let mut pins = PINS.lock().unwrap_or_else(|e| e.into_inner());
    pins.retain(|p| p.0 != hwnd.0 as isize);
    pins.push((hwnd.0 as isize, x, y));
}

pub fn clear(hwnd: HWND) {
    PINS.lock().unwrap_or_else(|e| e.into_inner()).retain(|p| p.0 != hwnd.0 as isize);
}

/// WM_WINDOWPOSCHANGING, from the window's own procedure.
pub unsafe fn hold(hwnd: HWND, lp: LPARAM) {
    let pin = PINS.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|p| p.0 == hwnd.0 as isize).copied();
    let (Some((_, x, y)), Some(pos)) = (pin, unsafe { (lp.0 as *mut WINDOWPOS).as_mut() }) else { return };
    if pos.flags.contains(SWP_NOMOVE) || (pos.x == x && pos.y == y) {
        return;
    }
    crate::log::add(&format!("kept a window at {x},{y} (something moved it to {},{})", pos.x, pos.y));
    (pos.x, pos.y) = (x, y);
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::core::w;
    use windows::Win32::Foundation::{LRESULT, RECT, WPARAM};
    use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
    use windows::Win32::UI::WindowsAndMessaging::*;

    unsafe extern "system" fn proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _: usize, _: usize) -> LRESULT {
        unsafe {
            if msg == WM_WINDOWPOSCHANGING {
                hold(h, lp);
            }
            DefSubclassProc(h, msg, wp, lp)
        }
    }

    /// Waking up: Windows moves the dock up by its own strip. It stays put,
    /// can still change size, and follows when Wisp itself moves it.
    #[test]
    fn stays_put() {
        unsafe {
            let h = CreateWindowExW(WS_EX_TOOLWINDOW, w!("Static"), w!("pin test"), WS_POPUP, 0, 780, 300, 300, None, None, None, None).unwrap();
            assert!(SetWindowSubclass(h, Some(proc), 1, 0).as_bool());
            let at = || {
                let mut r = RECT::default();
                GetWindowRect(h, &mut r).unwrap();
                (r.left, r.top, r.right - r.left, r.bottom - r.top)
            };
            let go = |x, y, w, h2, f| SetWindowPos(h, None, x, y, w, h2, SWP_NOZORDER | SWP_NOACTIVATE | f).unwrap();
            go(0, 706, 0, 0, SWP_NOSIZE);
            assert_eq!(at(), (0, 706, 300, 300), "not held before it's pinned");
            set(h, 0, 780);
            go(0, 780, 0, 0, SWP_NOSIZE);
            go(0, 706, 0, 0, SWP_NOSIZE);
            assert_eq!(at(), (0, 780, 300, 300), "pushed up by the strip");
            go(5, 5, 400, 250, SET_WINDOW_POS_FLAGS(0));
            assert_eq!(at(), (0, 780, 400, 250), "size may change");
            set(h, 0, 600);
            go(0, 600, 0, 0, SWP_NOSIZE);
            assert_eq!(at(), (0, 600, 400, 250), "Wisp's own move");
            clear(h);
            go(9, 9, 0, 0, SWP_NOSIZE);
            assert_eq!(at().0, 9);
            let _ = DestroyWindow(h);
        }
    }
}
