//! Auto-hidden taskbar (Windows' own or restyled) that won't go away.
//!
//! When an app flashes for attention (a new message), Windows slides an
//! auto-hidden taskbar out and keeps it out until the mouse has been over it.
//! Wisp lets it show for a few seconds, then tucks it back: the flash is
//! stopped and the app's button is taken off and put straight back
//! (ITaskbarList), which makes the taskbar look again at whether it should
//! hide. Only while "Hide automatically" is on; nothing is saved or changed
//! in Windows, and nothing runs until an app flashes.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use windows::core::w;
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::Shell::{ITaskbarList, TaskbarList};
use windows::Win32::UI::WindowsAndMessaging::*;

pub const TIMER: usize = 8;
/// Long enough to see which app wants something.
const SHOW_MS: u32 = 4000;
/// Between taking the button off and putting it back. Without it Explorer
/// often saw no change and left the taskbar out (3 of 9 tries; 0 of 13 with it).
const GAP: Duration = Duration::from_millis(200);
/// The slide away, plus a little; then look, and try again if it's still out.
const SETTLE: Duration = Duration::from_millis(1300);
const TRIES: usize = 3;
const HSHELL_FLASH: usize = 0x8006;

static ON: AtomicBool = AtomicBool::new(false);
/// Windows that flashed since the timer started.
static FLASHED: Mutex<Vec<isize>> = Mutex::new(Vec::new());

pub fn shell_msg() -> u32 {
    static MSG: OnceLock<u32> = OnceLock::new();
    *MSG.get_or_init(|| unsafe { RegisterWindowMessageW(w!("SHELLHOOK")) })
}

/// Listen for flashing apps (watcher window) while the taskbar auto-hides.
pub fn watch(on: bool) {
    let Some(hwnd) = crate::watcher::hwnd() else { return };
    if ON.swap(on, Ordering::SeqCst) == on {
        return;
    }
    unsafe {
        if on {
            let _ = RegisterShellHookWindow(hwnd);
        } else {
            let _ = DeregisterShellHookWindow(hwnd);
            let _ = KillTimer(Some(hwnd), TIMER);
            FLASHED.lock().unwrap().clear();
        }
    }
}

/// A shell message on the watcher window.
pub fn on_shell(watcher: HWND, code: usize, window: isize) {
    if code != HSHELL_FLASH || !ON.load(Ordering::SeqCst) {
        return;
    }
    let mut f = FLASHED.lock().unwrap();
    // Each flash is reported: only the first starts the wait, or an app that
    // keeps flashing would keep the taskbar out.
    if f.is_empty() {
        unsafe { SetTimer(Some(watcher), TIMER, SHOW_MS, None) };
    }
    if !f.contains(&window) {
        f.push(window);
    }
}

/// The wait is over: tuck the taskbar back, unless the mouse is on it
/// (Windows hides it by itself once the mouse leaves).
pub fn on_timer(watcher: HWND) {
    let _ = unsafe { KillTimer(Some(watcher), TIMER) };
    let windows = std::mem::take(&mut *FLASHED.lock().unwrap());
    if !ON.load(Ordering::SeqCst) || !any_stuck() {
        return;
    }
    std::thread::spawn(move || tuck(windows)); // off the watcher thread: it waits for Explorer
}

fn tuck(windows: Vec<isize>) {
    unsafe {
        let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        if let Ok(list) = CoCreateInstance::<_, ITaskbarList>(&TaskbarList, None, CLSCTX_INPROC_SERVER) {
            if list.HrInit().is_ok() {
                for _ in 0..TRIES {
                    for h in windows.iter().map(|&h| HWND(h as *mut _)).filter(|&h| has_button(h)) {
                        let stop = FLASHWINFO { cbSize: size_of::<FLASHWINFO>() as u32, hwnd: h, dwFlags: FLASHW_STOP, uCount: 0, dwTimeout: 0 };
                        let _ = FlashWindowEx(&stop);
                        if list.DeleteTab(h).is_ok() {
                            std::thread::sleep(GAP);
                            let _ = list.AddTab(h);
                        }
                    }
                    std::thread::sleep(SETTLE);
                    if !any_stuck() {
                        break;
                    }
                }
            }
        }
        if com {
            CoUninitialize();
        }
    }
}

fn any_stuck() -> bool {
    crate::taskbar::tray_windows().iter().any(|&t| stuck_out(t))
}

/// This taskbar is out and the mouse isn't on it.
fn stuck_out(tray: HWND) -> bool {
    let (mut r, mut p) = (RECT::default(), POINT::default());
    let mut m = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    unsafe {
        if GetWindowRect(tray, &mut r).is_err()
            || GetCursorPos(&mut p).is_err()
            || !GetMonitorInfoW(MonitorFromWindow(tray, MONITOR_DEFAULTTONEAREST), &mut m).as_bool()
        {
            return false;
        }
    }
    let s = m.rcMonitor;
    // Tucked away, only a 2 px edge of it is still on the screen.
    let seen = (r.right.min(s.right) - r.left.max(s.left)).min(r.bottom.min(s.bottom) - r.top.max(s.top));
    let over = p.x >= r.left && p.x < r.right && p.y >= r.top && p.y < r.bottom;
    seen > 8 && !over
}

/// Windows gives this window a taskbar button (never add one it didn't have).
fn has_button(h: HWND) -> bool {
    unsafe {
        if !IsWindow(Some(h)).as_bool() || !IsWindowVisible(h).as_bool() {
            return false;
        }
        let ex = GetWindowLongPtrW(h, GWL_EXSTYLE) as u32;
        let owned = GetWindow(h, GW_OWNER).is_ok_and(|o| !o.is_invalid());
        ex & WS_EX_APPWINDOW.0 != 0 || (ex & (WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0) == 0 && !owned)
    }
}
