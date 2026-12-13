//! Genie minimize for the Wisp dock: a minimized window flows into its dock
//! icon like liquid through a funnel, and back out when restored from the dock.
//! Idea and curve maths from Muelle (MIT, github.com/crafter-station/Muelle,
//! see NOTICE.md); the drawing here is Wisp's own, simpler approach:
//!
//! - Windows can't bend another app's window, so the window is shown as 16
//!   horizontal strips, each a live DWM thumbnail of one slice of it, on a
//!   click-through overlay. Each frame moves and narrows the strips along the
//!   genie curves; DwmFlush paces it to the display. ~0.4 s, then everything
//!   is torn down: nothing runs while idle.
//! - Windows' own minimize animation would play first, so it's switched off
//!   (DWMWA_TRANSITIONS_FORCEDISABLED) for the windows in the dock while the
//!   genie is on, and switched back on when it's off, the dock is off or Wisp
//!   quits.

use std::collections::HashMap;
use std::f32::consts::PI;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows::core::{w, BOOL};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;

const STRIPS: usize = 16;
const DURATION: Duration = Duration::from_millis(430);
/// The edges finish bending at this fraction; the image starts sliding at this one.
const BEND_END: f32 = 0.5;
const SLIDE_START: f32 = 0.15;

/// Windows whose own minimize animation is off.
static CALMED: Mutex<Vec<isize>> = Mutex::new(Vec::new());
/// Dock icon of each window, screen px (from the dock page).
static SLOTS: Mutex<Option<HashMap<isize, RECT>>> = Mutex::new(None);
/// Windows that flew in (only those fly back out).
static FLOWN: Mutex<Vec<isize>> = Mutex::new(Vec::new());

pub fn enabled() -> bool {
    let o = crate::dock::options();
    o.own && o.genie
}

fn set_transitions(h: isize, on: bool) {
    let off: BOOL = (!on).into();
    unsafe {
        let _ = DwmSetWindowAttribute(HWND(h as _), DWMWA_TRANSITIONS_FORCEDISABLED, &off as *const _ as *const _, size_of::<BOOL>() as u32);
    }
}

/// The dock's window list changed: switch Windows' animation off for new
/// windows (or back on for all, when the genie is off).
pub fn calm(hwnds: &[isize]) {
    if !enabled() {
        return uncalm_all();
    }
    let mut c = CALMED.lock().unwrap();
    c.retain(|h| hwnds.contains(h));
    for &h in hwnds {
        if !c.contains(&h) {
            set_transitions(h, false);
            c.push(h);
        }
    }
}

/// Every window gets Windows' own animation back.
pub fn uncalm_all() {
    for h in CALMED.lock().unwrap().drain(..) {
        set_transitions(h, true);
    }
    FLOWN.lock().unwrap().clear();
}

pub fn set_slots(slots: HashMap<isize, RECT>) {
    *SLOTS.lock().unwrap() = Some(slots);
}

fn slot_of(h: isize) -> Option<RECT> {
    SLOTS.lock().unwrap().as_ref()?.get(&h).copied()
}

#[derive(Clone, Copy)]
struct Edges {
    l: f32,
    t: f32,
    r: f32,
    b: f32,
}

fn smoothstep(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// Strip i of `STRIPS` at time t (0 = the window, 1 = inside the slot), or None
/// once it has gone into the slot.
fn strip(win: Edges, slot: Edges, t: f32, i: usize) -> Option<Edges> {
    let bend = smoothstep(t / BEND_END);
    let x = ((t - SLIDE_START) / (1.0 - SLIDE_START)).clamp(0.0, 1.0);
    let shift = x * x * (slot.b - win.t).max(0.0);
    let height = win.b - win.t;
    let top = win.t + (i as f32 / STRIPS as f32) * height + shift;
    let bottom = (win.t + ((i + 1) as f32 / STRIPS as f32) * height + shift).min(slot.b);
    if top >= slot.b {
        return None;
    }
    let span = slot.t - win.t;
    let along = if span > 0.0 { (((top + bottom) / 2.0 - win.t) / span).clamp(0.0, 1.0) } else { 1.0 };
    let curve = (1.0 - (PI * along).cos()) / 2.0 * bend;
    Some(Edges { l: win.l + (slot.l - win.l) * curve, t: top, r: win.r + (slot.r - win.r) * curve, b: bottom })
}

/// Where the window sits when it's not minimized, in screen px.
fn restored_rect(h: HWND) -> Option<RECT> {
    unsafe {
        let mut wp = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
        GetWindowPlacement(h, &mut wp).ok()?;
        let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST), &mut mi);
        if wp.flags.0 & WPF_RESTORETOMAXIMIZED.0 != 0 || IsZoomed(h).as_bool() {
            return Some(mi.rcWork);
        }
        // rcNormalPosition is in work-area coordinates.
        let r = wp.rcNormalPosition;
        let (dx, dy) = (mi.rcWork.left - mi.rcMonitor.left, mi.rcWork.top - mi.rcMonitor.top);
        Some(RECT { left: r.left + dx, top: r.top + dy, right: r.right + dx, bottom: r.bottom + dy })
    }
}

/// Watcher: a window started minimizing.
pub fn on_minimize(h: HWND) {
    let id = h.0 as isize;
    if !enabled() || !CALMED.lock().unwrap().contains(&id) {
        return;
    }
    let (Some(win), Some(slot)) = (restored_rect(h), slot_of(id)) else { return };
    FLOWN.lock().unwrap().push(id);
    std::thread::spawn(move || fly(id, win, slot, false));
}

/// The dock restores a minimized window: fly it out first (true), or false
/// if it didn't fly in (the caller restores it the normal way).
pub fn restore(h: HWND) -> bool {
    let id = h.0 as isize;
    if !enabled() || !FLOWN.lock().unwrap().contains(&id) {
        return false;
    }
    let (Some(win), Some(slot)) = (restored_rect(h), slot_of(id)) else { return false };
    FLOWN.lock().unwrap().retain(|&x| x != id);
    std::thread::spawn(move || fly(id, win, slot, true));
    true
}

unsafe extern "system" fn overlay_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

/// One flight: window -> slot (or slot -> window when `out`).
fn fly(id: isize, win: RECT, slot: RECT, out: bool) {
    let src = HWND(id as _);
    unsafe {
        let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(MonitorFromWindow(src, MONITOR_DEFAULTTONEAREST), &mut mi);
        let m = mi.rcMonitor;
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let class = w!("WispGenie");
        let wc = WNDCLASSW { lpfnWndProc: Some(overlay_proc), hInstance: hinst.into(), lpszClassName: class, ..Default::default() };
        RegisterClassW(&wc);
        let Ok(overlay) = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_TRANSPARENT | WS_EX_NOREDIRECTIONBITMAP,
            class,
            w!("Wisp genie"),
            WS_POPUP,
            m.left,
            m.top,
            m.right - m.left,
            m.bottom - m.top,
            None,
            None,
            Some(hinst.into()),
            None,
        ) else {
            if out {
                finish_restore(src);
            }
            return;
        };
        let _ = ShowWindow(overlay, SW_SHOWNOACTIVATE);
        let mut thumbs = Vec::with_capacity(STRIPS);
        for _ in 0..STRIPS {
            if let Ok(t) = DwmRegisterThumbnail(overlay, src) {
                thumbs.push(t);
            }
        }
        let size = thumbs.first().and_then(|&t| DwmQueryThumbnailSourceSize(t).ok());
        if let (Some(size), true) = (size, thumbs.len() == STRIPS) {
            let (ox, oy) = (m.left as f32, m.top as f32);
            let e = |r: RECT| Edges { l: r.left as f32 - ox, t: r.top as f32 - oy, r: r.right as f32 - ox, b: r.bottom as f32 - oy };
            let (w, s) = (e(win), e(slot));
            let start = Instant::now();
            loop {
                let k = (start.elapsed().as_secs_f32() / DURATION.as_secs_f32()).min(1.0);
                let t = if out { 1.0 - k } else { k };
                // Only the area the strips cover takes clicks while it runs.
                let (mut bl, mut bt, mut br, mut bb) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
                for (i, &th) in thumbs.iter().enumerate() {
                    let src_top = size.cy * i as i32 / STRIPS as i32;
                    let src_bottom = size.cy * (i as i32 + 1) / STRIPS as i32;
                    let target = strip(w, s, t, i);
                    let mut p = DWM_THUMBNAIL_PROPERTIES {
                        dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_RECTSOURCE | DWM_TNP_VISIBLE | DWM_TNP_OPACITY | DWM_TNP_SOURCECLIENTAREAONLY,
                        rcSource: RECT { left: 0, top: src_top, right: size.cx, bottom: src_bottom },
                        opacity: 255,
                        fVisible: target.is_some().into(),
                        fSourceClientAreaOnly: false.into(),
                        ..Default::default()
                    };
                    if let Some(d) = target {
                        p.rcDestination = RECT { left: d.l.round() as i32, top: d.t.round() as i32, right: d.r.round() as i32, bottom: d.b.round().max(d.t.round() + 1.0) as i32 };
                        let r = p.rcDestination;
                        (bl, bt, br, bb) = (bl.min(r.left), bt.min(r.top), br.max(r.right), bb.max(r.bottom));
                    }
                    let _ = DwmUpdateThumbnailProperties(th, &p);
                }
                if bl < br {
                    let rgn = windows::Win32::Graphics::Gdi::CreateRectRgn(bl, bt, br, bb);
                    windows::Win32::Graphics::Gdi::SetWindowRgn(overlay, Some(rgn), false);
                }
                if out && k >= 1.0 {
                    // Full size again: the real window comes back under the strips.
                    finish_restore(src);
                    let _ = DwmFlush();
                    let _ = DwmFlush();
                    break;
                }
                let _ = DwmFlush(); // wait for the next frame
                if k >= 1.0 {
                    break;
                }
            }
        } else if out {
            finish_restore(src);
        }
        for t in thumbs {
            let _ = DwmUnregisterThumbnail(t);
        }
        let _ = DestroyWindow(overlay);
    }
}

fn finish_restore(h: HWND) {
    unsafe {
        let _ = ShowWindow(h, SW_RESTORE);
        let _ = SetForegroundWindow(h);
    }
}
