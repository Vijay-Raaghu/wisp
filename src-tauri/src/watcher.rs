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
//! - "TaskbarCreated": Explorer restarted, so the dock style goes back on.

use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::OnceLock;

use tauri::{AppHandle, Manager};
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{SHAppBarMessage, ABM_NEW, ABM_REMOVE, ABN_FULLSCREENAPP, ABN_POSCHANGED, APPBARDATA};
use windows::Win32::System::DataExchange::{AddClipboardFormatListener, RemoveClipboardFormatListener};
use std::ffi::c_void;
use std::sync::Mutex;

use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Power::{RegisterPowerSettingNotification, POWERBROADCAST_SETTING};
use windows::Win32::System::RemoteDesktop::{WTSRegisterSessionNotification, NOTIFY_FOR_THIS_SESSION};
use windows::Win32::System::SystemServices::{GUID_ACDC_POWER_SOURCE, GUID_CONSOLE_DISPLAY_STATE};
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::notch;

static APP: OnceLock<AppHandle> = OnceLock::new();
static WATCHER: AtomicIsize = AtomicIsize::new(0);
static PREV_FOREGROUND: AtomicIsize = AtomicIsize::new(0);
/// The Explorer that owns the taskbar (its process id).
static EXPLORER: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Wisp's Settings or Welcome window while it's in front, else 0.
static OUR_FRONT: AtomicIsize = AtomicIsize::new(0);
static BEFORE_US: AtomicIsize = AtomicIsize::new(0);
static US_AT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
const WM_APPBAR: u32 = WM_APP + 1;
const CLIP_TIMER: usize = 1;
const CLIP_SETTLE_MS: u32 = 150;
const WM_WALL_HOOKS: u32 = WM_APP + 3;
const WALL_TIMER: usize = 2;
const WALL_SETTLE_MS: u32 = 250;
static WALL_HOOKS: Mutex<Vec<isize>> = Mutex::new(Vec::new());
const WM_SET_VOICE_MSG: u32 = crate::voice::WM_SET_VOICE;
const TRAY_TIMER: usize = 6;
/// Fullscreen re-check after the front window changed or moved.
const FS_TIMER: usize = 7;
const FS_SETTLE_MS: u32 = 150;
/// Location hook on the front app's process (F11 / video fullscreen inside
/// the same window doesn't change the foreground, only its size).
static FS_HOOK: AtomicIsize = AtomicIsize::new(0);
static FS_PID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static FULL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
const TRAY_SETTLE_MS: u32 = 150;
/// After waking, unlocking or a display change: put everything in place once
/// Windows is done moving things (soon, and again for a slow wake).
const WAKE_TIMER: usize = 8;
const WAKE_MS: [u32; 2] = [700, 4000];
static WAKE_STAGE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static DISPLAY_OFF: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// How often in a row nothing had focus when checking for fullscreen.
static NO_FRONT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
const WM_DOCK_HOOKS: u32 = WM_APP + 4;
const DOCK_TIMER: usize = 3;
const DOCK_SETTLE_MS: u32 = 120;
static DOCK_HOOKS: Mutex<Vec<isize>> = Mutex::new(Vec::new());
const WM_TASKBAR_MSG: u32 = crate::taskbar::WM_TASKBAR;
const WM_AUTOHIDE_MSG: u32 = crate::taskbar::WM_AUTOHIDE;
/// GUID_VIDEO_CURRENT_MONITOR_BRIGHTNESS: the screen brightness in % (laptops).
const GUID_VIDEO_BRIGHTNESS: windows::core::GUID = windows::core::GUID::from_u128(0x8ffee2c6_2d01_46be_adb9_398addc5b4ff);
/// GUID_BATTERY_PERCENTAGE_REMAINING: sent for every percent, unlike
/// PBT_APMPOWERSTATUSCHANGE (which many laptops only send at big steps).
const GUID_BATTERY_PERCENT: windows::core::GUID = windows::core::GUID::from_u128(0xa7ad8041_b45a_4cae_87a3_eecbb468a9e1);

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
        crate::voice::apply(hwnd);
        // Power / lock events for pausing the live wallpaper (Windows sends
        // the current values right after registering).
        let _ = RegisterPowerSettingNotification(HANDLE(hwnd.0), &GUID_ACDC_POWER_SOURCE, DEVICE_NOTIFY_WINDOW_HANDLE);
        let _ = RegisterPowerSettingNotification(HANDLE(hwnd.0), &GUID_CONSOLE_DISPLAY_STATE, DEVICE_NOTIFY_WINDOW_HANDLE);
        // Screen brightness changes (the lively notch's HUD; only acted on when it's on).
        let _ = RegisterPowerSettingNotification(HANDLE(hwnd.0), &GUID_VIDEO_BRIGHTNESS, DEVICE_NOTIFY_WINDOW_HANDLE);
        let _ = RegisterPowerSettingNotification(HANDLE(hwnd.0), &GUID_BATTERY_PERCENT, DEVICE_NOTIFY_WINDOW_HANDLE);
        let _ = WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION);
        // Hide the Windows taskbar if the Wisp dock replaces it, or put it back
        // if a previous run didn't get to (crash). Then the restyled taskbar /
        // tray relay add-on (off the thread: it waits on Explorer).
        EXPLORER.store(crate::dock::explorer_pid().unwrap_or(0), Ordering::SeqCst);
        let own = crate::wdock::enabled();
        crate::taskbar::recover_if_needed(own);
        crate::taskbar::apply_autohide(crate::taskbar::autohide_wanted());
        crate::theme::refresh_from_windows();
        if own {
            crate::wdock::reposition();
            set_dock_hooks(true);
        }
        std::thread::spawn(|| {
            if let Err(e) = crate::dock::apply() {
                toast(&e);
            }
        });
        // Remember the last app (not us) that had focus, to hand focus back.
        let hook = SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            None,
            Some(on_foreground),
            0,
            0,
            WINEVENT_OUTOFCONTEXT,
        );
        PREV_FOREGROUND.store(GetForegroundWindow().0 as isize, Ordering::SeqCst);
        recheck_fullscreen(); // started over a maximized or fullscreen window?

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
    // Wisp's own windows don't count, but remember what was in front just
    // before one came up (the dock's Start button uses it as a toggle).
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    if pid == std::process::id() {
        BEFORE_US.store(PREV_FOREGROUND.load(Ordering::SeqCst), Ordering::SeqCst);
        US_AT.store(now_ms(), Ordering::SeqCst);
        if crate::launcher::normal_window(hwnd) {
            OUR_FRONT.store(hwnd.0 as isize, Ordering::SeqCst);
        }
        return;
    }
    // Never hand focus back to the taskbar.
    let mut buf = [0u16; 32];
    let n = unsafe { GetClassNameW(hwnd, &mut buf) } as usize;
    let class = String::from_utf16_lossy(&buf[..n]);
    if class != "Shell_TrayWnd" && class != "Shell_SecondaryTrayWnd" {
        PREV_FOREGROUND.store(hwnd.0 as isize, Ordering::SeqCst);
        OUR_FRONT.store(0, Ordering::SeqCst);
    }
    watch_fullscreen(pid);
}

/// Follow the front app: re-check fullscreen now and whenever its windows
/// change size (one hook on that process only, moved on each focus change).
fn watch_fullscreen(pid: u32) {
    if FS_PID.swap(pid, Ordering::SeqCst) != pid {
        let old = FS_HOOK.swap(0, Ordering::SeqCst);
        if old != 0 {
            unsafe {
                let _ = UnhookWinEvent(HWINEVENTHOOK(old as *mut c_void));
            }
        }
        let h = unsafe {
            SetWinEventHook(EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_LOCATIONCHANGE, None, Some(on_front_moved), pid, 0, WINEVENT_OUTOFCONTEXT)
        };
        if !h.is_invalid() {
            FS_HOOK.store(h.0 as isize, Ordering::SeqCst);
        }
    }
    if let Some(h) = hwnd() {
        unsafe { SetTimer(Some(h), FS_TIMER, FS_SETTLE_MS, None) };
    }
}

unsafe extern "system" fn on_front_moved(
    _hook: HWINEVENTHOOK,
    _event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _thread: u32,
    _time: u32,
) {
    if id_object != OBJID_WINDOW.0 || id_child != 0 || hwnd != unsafe { GetForegroundWindow() } {
        return; // cursor, controls, or a window that isn't in front
    }
    if let Some(h) = self::hwnd() {
        unsafe { SetTimer(Some(h), FS_TIMER, FS_SETTLE_MS, None) };
    }
}

/// Hide the notch and the Wisp dock over anything fullscreen: a window
/// without a title bar covering its whole monitor (F11, video players,
/// borderless games), exclusive-fullscreen games, or presentation mode.
fn check_fullscreen() {
    use windows::Win32::UI::Shell::{SHQueryUserNotificationState, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN};
    // (Not QUNS_BUSY: it's also reported on the lock screen and other
    // non-fullscreen states; the window check below covers fullscreen apps.)
    let busy = unsafe { SHQueryUserNotificationState() }.is_ok_and(|q| q == QUNS_RUNNING_D3D_FULL_SCREEN || q == QUNS_PRESENTATION_MODE);
    if hwnd().is_none() || locked() {
        return; // quitting, or the lock screen is up
    }
    let fg = match front_app() {
        // The lock screen, Alt+Tab, Start...: they fill the screen for a
        // moment, but the app under them hasn't changed.
        Front::Shell => return,
        // Focus is moving and another event usually follows. When none does
        // (after unlocking), look again a few times, then take it as "no app"
        // instead of leaving the notch and the dock hidden.
        Front::Moving if NO_FRONT.fetch_add(1, Ordering::SeqCst) < 4 => {
            if let Some(h) = hwnd() {
                unsafe { SetTimer(Some(h), FS_TIMER, 500, None) };
            }
            return;
        }
        Front::Moving | Front::None => None,
        Front::App(h) => Some(h),
    };
    NO_FRONT.store(0, Ordering::SeqCst);
    let full = busy || fg.is_some_and(|h| unsafe { really_fullscreen(h) });
    // The island also steps aside for a maximized window (Settings -> Notch),
    // or one whose close button it would cover, so everything along the top
    // edge is the app's. Like an auto-hidden taskbar, it comes back when the
    // mouse rests on the top edge (not in exclusive-fullscreen games).
    let aside = notch::hide_over_maximized() && fg.is_some_and(|h| unsafe { front_maximized(h) || caption_under_island(h) });
    if FULL.swap(full, Ordering::SeqCst) != full {
        crate::log::add(&if full {
            format!("fullscreen: {}, hiding the notch and dock", fg.map(describe).unwrap_or_else(|| "a game or presentation".into()))
        } else {
            "fullscreen ended".into()
        });
        crate::wdock::set_visible(!full);
    }
    if let Some(win) = notch_window() {
        if !full && notch::notch_away() != aside {
            crate::log::add(&match fg {
                Some(h) if aside => format!("notch steps aside for {} ({})", describe(h), if unsafe { front_maximized(h) } { "maximized" } else { "its buttons" }),
                _ => "notch is back".into(),
            });
        }
        notch::set_hidden(&win, full || aside, !busy);
    }
}

/// The front app's window. While one of Wisp's own windows has focus (the
/// notch slid in over a fullscreen app, Settings) it's the app behind it.
fn front_app() -> Front {
    unsafe {
        let fg = GetForegroundWindow();
        if fg.is_invalid() {
            return Front::Moving;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(fg, Some(&mut pid));
        if pid != std::process::id() {
            return if shell_surface(fg) { Front::Shell } else { Front::App(fg) };
        }
        let prev = HWND(PREV_FOREGROUND.load(Ordering::SeqCst) as _);
        if IsWindow(Some(prev)).as_bool() && IsWindowVisible(prev).as_bool() && !IsIconic(prev).as_bool() && !shell_surface(prev) {
            Front::App(prev)
        } else {
            Front::None
        }
    }
}

enum Front {
    App(HWND),
    /// Windows' own screen-sized layer, in front for a moment.
    Shell,
    /// Nothing has focus right now.
    Moving,
    /// One of Wisp's windows, with no app behind it.
    None,
}

/// Alt+Tab, Task View, Start, Search, the notification center and the lock
/// screen: screen-sized windows without a title bar, just like a fullscreen
/// app, but they're Windows itself.
fn shell_surface(h: HWND) -> bool {
    let mut buf = [0u16; 64];
    let n = unsafe { GetClassNameW(h, &mut buf) } as usize;
    is_shell_surface(&String::from_utf16_lossy(&buf[..n]), &crate::launcher::exe_of(h))
}

fn is_shell_surface(class: &str, exe: &str) -> bool {
    let file = exe.rsplit('\\').next().unwrap_or("").to_ascii_lowercase();
    match class {
        "XamlExplorerHostIslandWindow" | "MultitaskingViewFrame" | "TaskSwitcherWnd" | "ForegroundStaging" => file == "explorer.exe",
        _ => matches!(
            file.as_str(),
            "lockapp.exe" | "logonui.exe" | "startmenuexperiencehost.exe" | "searchhost.exe" | "searchapp.exe" | "shellexperiencehost.exe" | "textinputhost.exe"
        ),
    }
}

/// For the log: which app, never its title.
fn describe(h: HWND) -> String {
    let mut buf = [0u16; 64];
    let n = unsafe { GetClassNameW(h, &mut buf) } as usize;
    let exe = crate::launcher::exe_of(h);
    format!("{} [{}]", exe.rsplit('\\').next().unwrap_or("?"), String::from_utf16_lossy(&buf[..n]))
}

/// When the PC was locked (GetTickCount64), 0 while it's unlocked.
static LOCKED_AT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static UNLOCKED_AT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// While the lock screen is up Wisp keeps its hands off: it moves, shows and
/// focuses nothing, and catches up after unlocking.
pub fn locked() -> bool {
    let at = LOCKED_AT.load(Ordering::SeqCst);
    if at == 0 {
        return false;
    }
    // In case the "unlocked" message never came: ask Windows, but not in the
    // first seconds, when its answer can still be the old one.
    let now = unsafe { windows::Win32::System::SystemInformation::GetTickCount64() };
    if now.saturating_sub(at) > 5000 && session_locked() == Some(false) {
        crate::log::add("unlocked (without a message)");
        unlocked();
        return false;
    }
    true
}

/// locked(), but also asks Windows: after waking, the "locked" message can be
/// late or missing. For the few places about to touch the desktop.
pub fn locked_now() -> bool {
    if locked() {
        return true;
    }
    let now = unsafe { windows::Win32::System::SystemInformation::GetTickCount64() };
    // Just unlocked: that message is newer than what Windows may still answer.
    if now.saturating_sub(UNLOCKED_AT.load(Ordering::SeqCst)) < 10_000 || session_locked() != Some(true) {
        return false;
    }
    crate::log::add("locked (without a message)");
    LOCKED_AT.store(now.max(1), Ordering::SeqCst);
    crate::wallpaper::set_locked(true);
    true
}

fn unlocked() {
    LOCKED_AT.store(0, Ordering::SeqCst);
    UNLOCKED_AT.store(unsafe { windows::Win32::System::SystemInformation::GetTickCount64() }, Ordering::SeqCst);
    crate::wallpaper::set_locked(false);
    settle_soon();
}

fn session_locked() -> Option<bool> {
    use windows::Win32::System::RemoteDesktop::{WTSFreeMemory, WTSQuerySessionInformationW, WTSSessionInfoEx, WTSINFOEXW, WTS_CURRENT_SESSION, WTS_SESSIONSTATE_LOCK, WTS_SESSIONSTATE_UNLOCK};
    unsafe {
        let mut buf = windows::core::PWSTR::null();
        let mut len = 0u32;
        WTSQuerySessionInformationW(None, WTS_CURRENT_SESSION, WTSSessionInfoEx, &mut buf, &mut len).ok()?;
        let flags = (len as usize >= size_of::<WTSINFOEXW>()).then(|| {
            let info = std::ptr::read_unaligned(buf.0 as *const WTSINFOEXW);
            info.Data.WTSInfoExLevel1.SessionFlags as u32
        });
        WTSFreeMemory(buf.0 as *mut c_void);
        match flags? {
            f if f == WTS_SESSIONSTATE_LOCK as u32 => Some(true),
            f if f == WTS_SESSIONSTATE_UNLOCK as u32 => Some(false),
            _ => None,
        }
    }
}

/// The PC woke up, was unlocked or the display changed.
fn settle_soon() {
    if locked() {
        return; // unlocking asks again
    }
    WAKE_STAGE.store(0, Ordering::SeqCst);
    if let Some(h) = hwnd() {
        unsafe { SetTimer(Some(h), WAKE_TIMER, WAKE_MS[0], None) };
    }
}

/// Everything back in its place. Cheap when it already is.
fn settle(stage: usize) {
    if let Some(win) = notch_window() {
        notch::place(&win);
    }
    crate::wdock::reposition();
    crate::wdock::windows_changed();
    crate::wallpaper::ensure();
    crate::wallpaper::recheck_pause();
    NO_FRONT.store(0, Ordering::SeqCst);
    check_fullscreen();
    crate::log::add(&format!("settled after waking or a display change ({})", stage + 1));
}

/// The island would sit on this window's minimize / maximize / close buttons
/// (a window snapped to the left half ends right under it).
unsafe fn caption_under_island(fg: HWND) -> bool {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS};
    unsafe {
        let style = GetWindowLongW(fg, GWL_STYLE) as u32;
        if style & WS_CAPTION.0 != WS_CAPTION.0 || style & WS_SYSMENU.0 == 0 {
            return false;
        }
        let mut r = RECT::default();
        if DwmGetWindowAttribute(fg, DWMWA_EXTENDED_FRAME_BOUNDS, &mut r as *mut _ as *mut _, size_of::<RECT>() as u32).is_err() {
            return false;
        }
        let Some((l, t, right, b)) = notch::island_rect() else { return false };
        let s = (b - t) as f64 / 38.0;
        let (bl, bb) = (r.right - (150.0 * s) as i32, r.top + (40.0 * s) as i32);
        r.top < b && bb > t && bl < right && r.right > l
    }
}

/// The battery level, charger or time jumped: the notch reads them again.
fn power_changed() {
    if let Some(app) = APP.get() {
        use tauri::Emitter;
        let _ = app.emit_to(notch::LABEL, "power-status", ());
    }
}

/// Settings changed: check again now.
pub fn recheck_fullscreen() {
    if let Some(h) = hwnd() {
        unsafe { SetTimer(Some(h), FS_TIMER, 10, None) };
    }
}

/// The front window is maximized on the notch's (primary) monitor.
unsafe fn front_maximized(fg: HWND) -> bool {
    use windows::Win32::Graphics::Gdi::{MonitorFromPoint, MonitorFromWindow, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY};
    unsafe {
        if !IsZoomed(fg).as_bool() {
            return false;
        }
        let primary = MonitorFromPoint(windows::Win32::Foundation::POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST) == primary
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// True if the Windows Start menu (or its search) was in front right before
/// a Wisp window was clicked, i.e. the click just closed Start.
pub fn start_was_just_open() -> bool {
    if now_ms().saturating_sub(US_AT.load(Ordering::SeqCst)) > 1500 {
        return false;
    }
    let h = HWND(BEFORE_US.load(Ordering::SeqCst) as _);
    if h.is_invalid() {
        return false;
    }
    let exe = crate::launcher::exe_of(h).to_ascii_lowercase();
    exe.ends_with("\\startmenuexperiencehost.exe") || exe.ends_with("\\searchhost.exe")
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
        // Bounded: if the watcher is itself waiting on this thread, quitting
        // must not hang, and the taskbar still has to come back.
        let sent = unsafe { SendMessageTimeoutW(HWND(h as _), WM_CLOSE, WPARAM(0), LPARAM(0), SMTO_NORMAL, 5000, None) };
        if sent.0 == 0 {
            if crate::taskbar::is_hidden() {
                crate::taskbar::restore();
            }
            crate::taskbar::apply_autohide(false);
            crate::dock::clear();
        }
    }
}

/// Foreground window covers its whole monitor and isn't the desktop/taskbar.
unsafe fn really_fullscreen(fg: HWND) -> bool {
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
    unsafe {
        let mut buf = [0u16; 64];
        let n = GetClassNameW(fg, &mut buf) as usize;
        let class = String::from_utf16_lossy(&buf[..n]);
        if matches!(class.as_str(), "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd") {
            return false;
        }
        // A maximized window with a title bar overhangs the screen when the
        // taskbar is hidden, but it isn't fullscreen: F11, video players and
        // games drop the caption.
        let style = GetWindowLongW(fg, GWL_STYLE) as u32;
        if style & WS_CAPTION.0 == WS_CAPTION.0 {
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

/// Turn the window-change hooks for the live wallpaper on or off. They must
/// live on this thread (its message loop delivers them), so post a message.
pub fn wallpaper_hooks(on: bool) {
    if let Some(h) = hwnd() {
        unsafe {
            let _ = PostMessageW(Some(h), WM_WALL_HOOKS, WPARAM(on as usize), LPARAM(0));
        }
    }
}

fn set_wall_hooks(on: bool) {
    let mut hooks = WALL_HOOKS.lock().unwrap();
    for h in hooks.drain(..) {
        unsafe {
            let _ = UnhookWinEvent(HWINEVENTHOOK(h as *mut c_void));
        }
    }
    if !on {
        return;
    }
    // Foreground..minimize-end, show/hide, and location (maximize, move).
    for (a, b) in [
        (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_MINIMIZEEND),
        (EVENT_OBJECT_SHOW, EVENT_OBJECT_REORDER),
        (EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_LOCATIONCHANGE),
    ] {
        let h = unsafe { SetWinEventHook(a, b, None, Some(on_window_change), 0, 0, WINEVENT_OUTOFCONTEXT) };
        if !h.is_invalid() {
            hooks.push(h.0 as isize);
        }
    }
}

/// Only top-level window changes count; re-check after things settle.
unsafe extern "system" fn on_window_change(
    _hook: HWINEVENTHOOK,
    _event: u32,
    _hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _thread: u32,
    _time: u32,
) {
    if id_object != OBJID_WINDOW.0 || id_child != 0 {
        return; // cursor, caret, controls...
    }
    if let Some(h) = hwnd() {
        unsafe { SetTimer(Some(h), WALL_TIMER, WALL_SETTLE_MS, None) };
    }
}

/// Window-list hooks for the Wisp dock (installed only while it's on). They
/// must live on this thread (its message loop delivers them), so post.
pub fn dock_hooks(on: bool) {
    if let Some(h) = hwnd() {
        unsafe {
            let _ = PostMessageW(Some(h), WM_DOCK_HOOKS, WPARAM(on as usize), LPARAM(0));
        }
    }
}

fn set_dock_hooks(on: bool) {
    let mut hooks = DOCK_HOOKS.lock().unwrap();
    for h in hooks.drain(..) {
        unsafe {
            let _ = UnhookWinEvent(HWINEVENTHOOK(h as *mut c_void));
        }
    }
    if !on {
        return;
    }
    // Windows appearing/closing, title changes, focus and minimize.
    for (a, b) in [
        (EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE),
        (EVENT_OBJECT_NAMECHANGE, EVENT_OBJECT_NAMECHANGE),
        (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
        (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND),
    ] {
        let h = unsafe { SetWinEventHook(a, b, None, Some(on_dock_change), 0, 0, WINEVENT_OUTOFCONTEXT) };
        if !h.is_invalid() {
            hooks.push(h.0 as isize);
        }
    }
}

unsafe extern "system" fn on_dock_change(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _thread: u32,
    _time: u32,
) {
    if id_object != OBJID_WINDOW.0 || id_child != 0 || locked() {
        return;
    }
    if event == EVENT_SYSTEM_MINIMIZESTART {
        crate::genie::on_minimize(hwnd);
    }
    if let Some(h) = self::hwnd() {
        unsafe { SetTimer(Some(h), DOCK_TIMER, DOCK_SETTLE_MS, None) };
    }
}

/// The last app (not Wisp) that had focus.
pub fn prev_foreground() -> isize {
    PREV_FOREGROUND.load(Ordering::SeqCst)
}

/// The window in front as the dock shows it: like prev_foreground, but
/// Wisp's Settings counts too.
pub fn dock_front() -> isize {
    match OUR_FRONT.load(Ordering::SeqCst) {
        0 => prev_foreground(),
        h => h,
    }
}

pub fn appbar_data(hwnd: HWND) -> APPBARDATA {
    appbar(hwnd)
}

/// Drop any reserved strip but stay registered for fullscreen notifications.
pub fn reset_appbar() {
    if let Some(h) = hwnd() {
        let mut abd = appbar(h);
        unsafe {
            SHAppBarMessage(ABM_REMOVE, &mut abd);
            let mut abd = appbar(h);
            SHAppBarMessage(ABM_NEW, &mut abd);
        }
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

/// A short message in the notch pill.
fn toast(text: &str) {
    if let Some(app) = APP.get() {
        use tauri::Emitter;
        let _ = app.emit_to(notch::LABEL, "notch-command", serde_json::json!({ "type": "toast", "text": text }));
    }
}

fn notch_window() -> Option<tauri::WebviewWindow> {
    APP.get()?.get_webview_window(notch::LABEL)
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_APPBAR if wp.0 as u32 == ABN_FULLSCREENAPP => {
            // The shell also reports the desktop/taskbar as "fullscreen" on
            // some PCs, so check for ourselves.
            unsafe { SetTimer(Some(hwnd), FS_TIMER, FS_SETTLE_MS, None) };
            LRESULT(0)
        }
        WM_TIMER if wp.0 == FS_TIMER => {
            let _ = unsafe { KillTimer(Some(hwnd), FS_TIMER) };
            check_fullscreen();
            LRESULT(0)
        }
        WM_APPBAR if wp.0 as u32 == ABN_POSCHANGED => {
            if !locked() {
                crate::wdock::reposition();
            }
            LRESULT(0)
        }
        WM_SETTINGCHANGE if wp.0 as u32 == SPI_SETDESKWALLPAPER.0 => {
            crate::theme::refresh_from_windows(); // "Match wallpaper" themes
            LRESULT(0)
        }
        WM_DISPLAYCHANGE if locked() => LRESULT(0),
        WM_DISPLAYCHANGE => {
            if let Some(win) = notch_window() {
                notch::place(&win);
            }
            crate::wdock::reposition();
            crate::log::add("display changed");
            settle_soon(); // several come in a row: the rest once they stop
            LRESULT(0)
        }
        WM_TIMER if wp.0 == WAKE_TIMER => {
            let stage = WAKE_STAGE.fetch_add(1, Ordering::SeqCst);
            match WAKE_MS.get(stage + 1) {
                Some(&ms) => unsafe {
                    SetTimer(Some(hwnd), WAKE_TIMER, ms, None);
                },
                None => {
                    let _ = unsafe { KillTimer(Some(hwnd), WAKE_TIMER) };
                }
            }
            if !locked_now() {
                settle(stage);
            }
            LRESULT(0)
        }
        WM_TASKBAR_MSG => {
            if wp.0 == 1 {
                crate::taskbar::hide();
            } else {
                crate::taskbar::restore();
                crate::taskbar::apply_autohide(crate::taskbar::autohide_wanted());
            }
            LRESULT(0)
        }
        WM_AUTOHIDE_MSG => {
            crate::taskbar::apply_autohide(crate::taskbar::autohide_wanted());
            crate::wdock::reposition();
            LRESULT(0)
        }
        WM_DOCK_HOOKS => {
            set_dock_hooks(wp.0 != 0);
            LRESULT(0)
        }
        WM_TIMER if wp.0 == DOCK_TIMER => {
            let _ = unsafe { KillTimer(Some(hwnd), DOCK_TIMER) };
            crate::wdock::windows_changed();
            LRESULT(0)
        }
        crate::launcher::WM_SET_HOTKEY => {
            LRESULT(crate::launcher::swap_hotkey(hwnd, wp.0 as u32, lp.0 as u32) as isize)
        }
        // Never take the keyboard from the lock screen.
        WM_HOTKEY if locked() => LRESULT(0),
        WM_HOTKEY if wp.0 as i32 == crate::voice::HOTKEY_ID => {
            crate::voice::press(hwnd);
            LRESULT(0)
        }
        WM_TIMER if wp.0 == crate::voice::HOLD_TIMER => {
            crate::voice::check_hold(hwnd);
            LRESULT(0)
        }
        WM_TIMER if wp.0 == crate::voice::IDLE_TIMER => {
            crate::voice::idle(hwnd);
            LRESULT(0)
        }
        WM_SET_VOICE_MSG => LRESULT(crate::voice::apply(hwnd) as isize),
        m if m == crate::taskbar::taskbar_created_msg() => {
            // Wisp also sends this message itself, to have apps re-add their
            // tray icons. Doing all the work below then would keep this thread
            // busy just as those icons arrive, and most of them got lost: only
            // act when the taskbar belongs to a new Explorer.
            let pid = crate::dock::explorer_pid().unwrap_or(0);
            if EXPLORER.swap(pid, Ordering::SeqCst) == pid {
                return LRESULT(0);
            }
            // Explorer restarted: hide its new taskbar again (Wisp dock), and
            // the add-on goes back in (restyled taskbar, tray relay).
            reset_appbar(); // the new Explorer doesn't know our reserved strip
            if crate::taskbar::is_hidden() {
                crate::taskbar::hide();
                crate::wdock::reposition();
            } else {
                crate::taskbar::apply_autohide(crate::taskbar::autohide_wanted());
            }
            crate::dock::on_taskbar_created();
            crate::wallpaper::ensure(); // it was destroyed with the old desktop
            LRESULT(0)
        }
        m if m == crate::attention::shell_msg() => {
            crate::attention::on_shell(hwnd, wp.0, lp.0);
            LRESULT(0)
        }
        WM_TIMER if wp.0 == crate::attention::TIMER => {
            crate::attention::on_timer(hwnd);
            LRESULT(0)
        }
        WM_HOTKEY if wp.0 as i32 == crate::launcher::HOTKEY_ID => {
            if let Some(app) = APP.get() {
                crate::launcher::toggle(app);
            }
            LRESULT(0)
        }
        WM_POWERBROADCAST if matches!(wp.0 as u32, PBT_APMPOWERSTATUSCHANGE | PBT_APMRESUMEAUTOMATIC) => {
            // Charger changed, or the PC woke up (the battery and clock moved on).
            power_changed();
            if wp.0 as u32 == PBT_APMRESUMEAUTOMATIC {
                crate::log::add("woke up");
                settle_soon();
            }
            LRESULT(1)
        }
        WM_POWERBROADCAST if wp.0 as u32 == PBT_POWERSETTINGCHANGE => {
            let s = unsafe { &*(lp.0 as *const POWERBROADCAST_SETTING) };
            let value = s.Data[0];
            if s.PowerSetting == GUID_ACDC_POWER_SOURCE {
                crate::wallpaper::set_battery(value != 0);
            } else if s.PowerSetting == GUID_BATTERY_PERCENT {
                power_changed();
            } else if s.PowerSetting == GUID_CONSOLE_DISPLAY_STATE {
                crate::wallpaper::set_display_off(value == 0);
                // Modern Standby laptops "sleep" by turning the display off,
                // many times a day, often without any other wake-up event.
                if DISPLAY_OFF.swap(value == 0, Ordering::SeqCst) && value != 0 {
                    crate::log::add("display back on");
                    settle_soon();
                }
            } else if s.PowerSetting == GUID_VIDEO_BRIGHTNESS {
                // Sent once right after registering too: skip that first one.
                static SEEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
                if SEEN.swap(true, Ordering::SeqCst) {
                    crate::lively::brightness(value as u32);
                }
            }
            LRESULT(1)
        }
        WM_WTSSESSION_CHANGE => {
            match wp.0 as u32 {
                WTS_SESSION_LOCK => {
                    LOCKED_AT.store(unsafe { windows::Win32::System::SystemInformation::GetTickCount64() }.max(1), Ordering::SeqCst);
                    let _ = unsafe { KillTimer(Some(hwnd), WAKE_TIMER) };
                    crate::log::add("locked");
                    crate::wallpaper::set_locked(true);
                }
                WTS_SESSION_UNLOCK => {
                    crate::log::add("unlocked");
                    unlocked();
                    power_changed();
                    crate::lively::unlocked();
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_WALL_HOOKS => {
            set_wall_hooks(wp.0 != 0);
            LRESULT(0)
        }
        WM_TIMER if wp.0 == WALL_TIMER => {
            let _ = unsafe { KillTimer(Some(hwnd), WALL_TIMER) };
            crate::wallpaper::ensure();
            crate::wallpaper::check_covered();
            LRESULT(0)
        }
        WM_COPYDATA => {
            // Tray icon messages relayed by the taskbar add-on (see tray.rs).
            let cds = unsafe { &*(lp.0 as *const windows::Win32::System::DataExchange::COPYDATASTRUCT) };
            if cds.dwData == crate::tray::COPY_TRAY && !cds.lpData.is_null() {
                let data = unsafe { std::slice::from_raw_parts(cds.lpData as *const u8, cds.cbData as usize) };
                if crate::tray::on_message(data) {
                    unsafe { SetTimer(Some(hwnd), TRAY_TIMER, TRAY_SETTLE_MS, None) };
                }
                return LRESULT(1);
            }
            unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
        }
        WM_TIMER if wp.0 == TRAY_TIMER => {
            let _ = unsafe { KillTimer(Some(hwnd), TRAY_TIMER) };
            if let Some(app) = APP.get() {
                use tauri::Emitter;
                let _ = app.emit_to(notch::LABEL, "notch-tray", ());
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
            // Quitting: the taskbar goes back to its normal look, and comes
            // back if the Wisp dock had it hidden.
            set_dock_hooks(false);
            let fs = FS_HOOK.swap(0, Ordering::SeqCst);
            if fs != 0 {
                unsafe {
                    let _ = UnhookWinEvent(HWINEVENTHOOK(fs as *mut c_void));
                }
            }
            if crate::taskbar::is_hidden() {
                crate::taskbar::restore();
            }
            crate::taskbar::apply_autohide(false); // the user's own setting back
            crate::wdock::shutdown();
            crate::dock::clear();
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hands_off_while_locked() {
        use windows::Win32::System::SystemInformation::GetTickCount64;
        assert!(!locked());
        let now = unsafe { GetTickCount64() };
        LOCKED_AT.store(now, Ordering::SeqCst);
        assert!(locked(), "just locked");
        // Long ago: Windows' own answer decides, so a lost message can't
        // leave Wisp waiting forever.
        assert!(session_locked().is_some(), "Windows tells whether it's locked");
        LOCKED_AT.store(now.saturating_sub(60_000).max(1), Ordering::SeqCst);
        assert_eq!(locked(), session_locked().unwrap());
        LOCKED_AT.store(0, Ordering::SeqCst);
    }

    #[test]
    fn windows_own_screens_are_not_fullscreen_apps() {
        let explorer = r"C:\Windows\explorer.exe";
        assert!(is_shell_surface("XamlExplorerHostIslandWindow", explorer)); // Alt+Tab, Task View
        assert!(is_shell_surface("Windows.UI.Core.CoreWindow", r"C:\Windows\SystemApps\Microsoft.LockApp_cw5n1h2txyewy\LockApp.exe"));
        assert!(is_shell_surface("Windows.UI.Core.CoreWindow", r"C:\Windows\SystemApps\X\StartMenuExperienceHost.exe"));
        // Folders (F11 works there), browsers, games and store apps still count.
        assert!(!is_shell_surface("CabinetWClass", explorer));
        assert!(!is_shell_surface("Progman", explorer));
        assert!(!is_shell_surface("Chrome_WidgetWin_1", r"C:\Program Files\Google\Chrome\Application\chrome.exe"));
        assert!(!is_shell_surface("ApplicationFrameWindow", r"C:\Windows\System32\ApplicationFrameHost.exe"));
        assert!(!is_shell_surface("XamlExplorerHostIslandWindow", r"C:\Games\game.exe"));
    }
}
