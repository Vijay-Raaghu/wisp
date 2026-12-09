//! The notch window: frameless, transparent, always on top, top-center of the
//! primary monitor. The window keeps one fixed size; a Win32 window region
//! limits drawing and hit-testing to the visible pill, so everything else is
//! click-through. The frontend widens the region before it expands and shrinks
//! it after it collapses.

use tauri::{AppHandle, Emitter, LogicalSize, PhysicalPosition, WebviewUrl, WebviewWindow, WebviewWindowBuilder};
use windows::Win32::Graphics::Gdi::{CreateRectRgn, SetWindowRgn};
use windows::Win32::UI::WindowsAndMessaging::{SetForegroundWindow, ShowWindow, SW_HIDE, SW_SHOWNOACTIVATE};

pub const LABEL: &str = "notch";
/// Full window size in logical px (the largest the notch can grow).
const WIN_W: f64 = 500.0;
const WIN_H: f64 = 300.0;
/// Collapsed pill, must match `COLLAPSED` in src/notch.ts.
const PILL_W: f64 = 256.0; // 240 px pill + the 8 px curved shoulders
const PILL_H: f64 = 32.0;

pub fn create(app: &AppHandle) -> tauri::Result<()> {
    let win = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::default())
        .title("Wisp")
        .inner_size(WIN_W, WIN_H)
        .decorations(false)
        .transparent(true)
        .shadow(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .resizable(false)
        .maximizable(false)
        .minimizable(false)
        .focused(false)
        .visible(false)
        .build()?;

    place(&win);
    set_region(&win, PILL_W, PILL_H)?;
    show(&win, true);

    let w = win.clone();
    let handle = app.clone();
    win.on_window_event(move |e| match e {
        tauri::WindowEvent::ScaleFactorChanged { .. } => place(&w),
        // Closing the notch (e.g. WM_CLOSE) quits Wisp cleanly.
        tauri::WindowEvent::CloseRequested { .. } => handle.exit(0),
        _ => {}
    });
    Ok(())
}

/// Center at the top of the primary monitor.
pub fn place(win: &WebviewWindow) {
    let Ok(Some(m)) = win.primary_monitor() else { return };
    let scale = m.scale_factor();
    let w = (WIN_W * scale).round() as i32;
    let x = m.position().x + (m.size().width as i32 - w) / 2;
    let _ = win.set_size(LogicalSize::new(WIN_W, WIN_H));
    let _ = win.set_position(PhysicalPosition::new(x, m.position().y));
}

/// Show or hide without stealing focus from whatever app is active.
pub fn show(win: &WebviewWindow, visible: bool) {
    if let Ok(hwnd) = win.hwnd() {
        unsafe {
            let _ = ShowWindow(hwnd, if visible { SW_SHOWNOACTIVATE } else { SW_HIDE });
        }
    }
    let _ = win.emit("notch-visible", visible);
}

fn set_region(win: &WebviewWindow, w: f64, h: f64) -> tauri::Result<()> {
    let scale = win.scale_factor()?;
    let total = (WIN_W * scale).round() as i32;
    let pw = (w.clamp(1.0, WIN_W) * scale).round() as i32;
    let ph = (h.clamp(1.0, WIN_H) * scale).round() as i32;
    let x = (total - pw) / 2;
    let hwnd = win.hwnd()?;
    unsafe {
        // The system owns the region after SetWindowRgn succeeds.
        let rgn = CreateRectRgn(x, 0, x + pw, ph);
        SetWindowRgn(hwnd, Some(rgn), true);
    }
    Ok(())
}

/// Take keyboard focus (typing a note), or give it back to the app you were
/// in when the notch collapses. WebView2 activates the window on any click,
/// so giving focus back is what keeps Ctrl+V working after a clipboard click.
#[tauri::command]
pub fn notch_focus(window: WebviewWindow, take: bool) {
    let Ok(hwnd) = window.hwnd() else { return };
    if take {
        unsafe {
            let _ = SetForegroundWindow(hwnd);
        }
    } else {
        crate::watcher::restore_foreground(hwnd);
    }
}

/// Make the notch vanish instantly (empty region, no hide animation) so the
/// picker / snip capture doesn't include it; `false` restores the pill.
pub fn vanish(win: &WebviewWindow, gone: bool) {
    if !gone {
        let _ = set_region(win, PILL_W, PILL_H);
        return;
    }
    if let Ok(hwnd) = win.hwnd() {
        unsafe {
            let rgn = CreateRectRgn(0, 0, 0, 0);
            SetWindowRgn(hwnd, Some(rgn), true);
        }
    }
}

/// Called by the frontend with the logical size of the visible shape.
#[tauri::command]
pub fn notch_set_region(window: WebviewWindow, w: f64, h: f64) -> Result<(), String> {
    set_region(&window, w, h).map_err(|e| e.to_string())
}
