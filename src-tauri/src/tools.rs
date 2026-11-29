//! Color picker and screen snip, sharing one native overlay.
//!
//! The screen is captured once (GDI) and shown frozen in a borderless topmost
//! window covering every monitor, so what you pick or snip is exactly what was
//! on screen. Picker: a magnifier loupe follows the cursor, click copies the
//! hex. Snip: the screen dims, drag a box (or just click for the whole
//! monitor); the PNG is saved and copied. Esc / right-click cancels, and the
//! overlay closes itself after 60 s as a safety net. Nothing runs when idle.

use std::cell::RefCell;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, SetFocus, VK_ESCAPE};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::{clipboard, notch};

const ZOOM: i32 = 8; // loupe magnification
const CELLS: i32 = 15; // loupe shows CELLS x CELLS pixels
const LOUPE: i32 = ZOOM * CELLS;
const LABEL_H: i32 = 26;
const AUTO_CANCEL_MS: u32 = 60_000;
const MIN_SNIP: i32 = 4;

static BUSY: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Pick,
    Snip,
}

enum Outcome {
    Cancel,
    Color(u8, u8, u8),
    Region(RECT),
}

/// Frozen screen plus the drawing surfaces built from it.
struct Cap {
    w: i32,
    h: i32,
    bits: *mut u8, // top-down BGRA of the capture
    base: (HDC, HBITMAP, HGDIOBJ),
    dark: Option<(HDC, HBITMAP, HGDIOBJ)>,
    back: (HDC, HBITMAP, HGDIOBJ),
    font: HFONT,
}

impl Drop for Cap {
    fn drop(&mut self) {
        unsafe {
            for (dc, bmp, old) in [Some(self.base), self.dark, Some(self.back)].into_iter().flatten() {
                SelectObject(dc, old);
                let _ = DeleteObject(bmp.into());
                let _ = DeleteDC(dc);
            }
            let _ = DeleteObject(self.font.into());
        }
    }
}

struct State {
    cap: Cap,
    mode: Mode,
    cursor: POINT,
    drag: Option<POINT>,
    prev_dirty: RECT,
    monitor: RECT, // monitor the overlay started on, in capture coords
    outcome: Outcome,
}

thread_local! {
    static ST: RefCell<Option<State>> = const { RefCell::new(None) };
}

// ---------- capture ----------

unsafe fn dib(screen: HDC, w: i32, h: i32) -> Option<(HDC, HBITMAP, HGDIOBJ, *mut u8)> {
    unsafe {
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h, // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: 0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut c_void = std::ptr::null_mut();
        let bmp = CreateDIBSection(Some(screen), &bmi, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
        let dc = CreateCompatibleDC(Some(screen));
        let old = SelectObject(dc, bmp.into());
        Some((dc, bmp, old, bits as *mut u8))
    }
}

unsafe fn capture(vx: i32, vy: i32, w: i32, h: i32, mode: Mode) -> Option<Cap> {
    unsafe {
        let screen = GetDC(None);
        let base = dib(screen, w, h);
        let back_bmp = CreateCompatibleBitmap(screen, w, h);
        let back_dc = CreateCompatibleDC(Some(screen));
        let back_old = SelectObject(back_dc, back_bmp.into());
        let ok = base.as_ref().is_some_and(|b| {
            BitBlt(b.0, 0, 0, w, h, Some(screen), vx, vy, ROP_CODE(SRCCOPY.0 | CAPTUREBLT.0)).is_ok()
        });

        // Snip mode paints a dimmed copy everywhere outside the selection.
        let dark = if ok && mode == Mode::Snip {
            dib(screen, w, h).map(|(dc, bmp, old, bits)| {
                let n = (w * h * 4) as usize;
                let src = std::slice::from_raw_parts(base.as_ref().unwrap().3, n);
                let dst = std::slice::from_raw_parts_mut(bits, n);
                for (d, s) in dst.iter_mut().zip(src) {
                    *d = ((*s as u16 * 115) / 255) as u8;
                }
                (dc, bmp, old)
            })
        } else {
            None
        };
        ReleaseDC(None, screen);

        let mut lf = LOGFONTW {
            lfHeight: -15,
            lfWeight: 600,
            lfQuality: CLEARTYPE_QUALITY,
            ..Default::default()
        };
        for (i, c) in "Segoe UI".encode_utf16().enumerate() {
            lf.lfFaceName[i] = c;
        }
        let font = CreateFontIndirectW(&lf);

        let (bdc, bbmp, bold, bits) = base?;
        let cap = Cap { w, h, bits, base: (bdc, bbmp, bold), dark, back: (back_dc, back_bmp, back_old), font };
        ok.then_some(cap)
    }
}

impl Cap {
    fn pixel(&self, x: i32, y: i32) -> (u8, u8, u8) {
        let x = x.clamp(0, self.w - 1);
        let y = y.clamp(0, self.h - 1);
        let i = ((y * self.w + x) * 4) as usize;
        unsafe { (*self.bits.add(i + 2), *self.bits.add(i + 1), *self.bits.add(i)) }
    }

    /// RGBA copy of a region, for saving as PNG.
    fn crop(&self, r: RECT) -> (u32, u32, Vec<u8>) {
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        let mut out = Vec::with_capacity((w * h * 4) as usize);
        for y in r.top..r.bottom {
            for x in r.left..r.right {
                let (red, g, b) = self.pixel(x, y);
                out.extend_from_slice(&[red, g, b, 255]);
            }
        }
        (w as u32, h as u32, out)
    }
}

// ---------- drawing ----------

fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF(r as u32 | (g as u32) << 8 | (b as u32) << 16)
}

fn union(a: RECT, b: RECT) -> RECT {
    if a.right <= a.left {
        return b;
    }
    if b.right <= b.left {
        return a;
    }
    RECT { left: a.left.min(b.left), top: a.top.min(b.top), right: a.right.max(b.right), bottom: a.bottom.max(b.bottom) }
}

unsafe fn fill(dc: HDC, r: RECT, color: COLORREF) {
    unsafe {
        let br = CreateSolidBrush(color);
        FillRect(dc, &r, br);
        let _ = DeleteObject(br.into());
    }
}

unsafe fn frame(dc: HDC, r: RECT, color: COLORREF) {
    unsafe {
        let br = CreateSolidBrush(color);
        FrameRect(dc, &r, br);
        let _ = DeleteObject(br.into());
    }
}

unsafe fn text(dc: HDC, s: &str, mut r: RECT, flags: DRAW_TEXT_FORMAT) {
    unsafe {
        let mut wide: Vec<u16> = s.encode_utf16().collect();
        DrawTextW(dc, &mut wide, &mut r, flags | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX);
    }
}

fn loupe_rect(st: &State) -> RECT {
    let (cx, cy, w, h) = (st.cursor.x, st.cursor.y, st.cap.w, st.cap.h);
    let mut x = cx + 20;
    if x + LOUPE + 2 > w {
        x = cx - 20 - LOUPE;
    }
    let mut y = cy + 20;
    if y + LOUPE + LABEL_H + 2 > h {
        y = cy - 20 - LOUPE - LABEL_H;
    }
    RECT { left: x - 1, top: y - 1, right: x + LOUPE + 1, bottom: y + LOUPE + LABEL_H + 1 }
}

fn selection(st: &State) -> Option<RECT> {
    let a = st.drag?;
    let b = st.cursor;
    Some(RECT { left: a.x.min(b.x), top: a.y.min(b.y), right: a.x.max(b.x) + 1, bottom: a.y.max(b.y) + 1 })
}

fn size_label_rect(sel: RECT, h: i32) -> RECT {
    let top = if sel.bottom + 30 < h { sel.bottom + 6 } else { (sel.top - 30).max(0) };
    RECT { left: sel.left, top, right: sel.left + 110, bottom: top + 24 }
}

/// Everything drawn on top of the frozen screen right now (for invalidation).
fn overlay_bounds(st: &State) -> RECT {
    match st.mode {
        Mode::Pick => loupe_rect(st),
        Mode::Snip => match selection(st) {
            Some(sel) => {
                let grown = RECT { left: sel.left - 2, top: sel.top - 2, right: sel.right + 2, bottom: sel.bottom + 2 };
                union(grown, size_label_rect(sel, st.cap.h))
            }
            None => RECT::default(),
        },
    }
}

unsafe fn paint(st: &State, hdc: HDC, r: RECT) {
    unsafe {
        let c = &st.cap;
        let back = c.back.0;
        let (rw, rh) = (r.right - r.left, r.bottom - r.top);
        let src = c.dark.map(|d| d.0).unwrap_or(c.base.0);
        let _ = BitBlt(back, r.left, r.top, rw, rh, Some(src), r.left, r.top, SRCCOPY);

        SelectObject(back, c.font.into());
        SetBkMode(back, TRANSPARENT);
        SetTextColor(back, rgb(245, 245, 245));
        let panel = rgb(20, 20, 20);

        match st.mode {
            Mode::Pick => {
                let lr = loupe_rect(st);
                let (lx, ly) = (lr.left + 1, lr.top + 1);
                SetStretchBltMode(back, COLORONCOLOR);
                let _ = StretchBlt(
                    back, lx, ly, LOUPE, LOUPE,
                    Some(c.base.0), st.cursor.x - CELLS / 2, st.cursor.y - CELLS / 2, CELLS, CELLS,
                    SRCCOPY,
                );
                frame(back, RECT { left: lx - 1, top: ly - 1, right: lx + LOUPE + 1, bottom: ly + LOUPE + 1 }, rgb(255, 255, 255));
                let m = lx + (CELLS / 2) * ZOOM;
                let n = ly + (CELLS / 2) * ZOOM;
                frame(back, RECT { left: m - 1, top: n - 1, right: m + ZOOM + 1, bottom: n + ZOOM + 1 }, rgb(0, 0, 0));
                frame(back, RECT { left: m, top: n, right: m + ZOOM, bottom: n + ZOOM }, rgb(255, 255, 255));
                let label = RECT { left: lx - 1, top: ly + LOUPE + 1, right: lx + LOUPE + 1, bottom: ly + LOUPE + LABEL_H + 1 };
                fill(back, label, panel);
                let (red, g, b) = c.pixel(st.cursor.x, st.cursor.y);
                fill(back, RECT { left: lx + 6, top: label.top + 6, right: lx + 20, bottom: label.top + 20 }, rgb(red, g, b));
                text(
                    back,
                    &format!("#{red:02X}{g:02X}{b:02X}"),
                    RECT { left: lx + 26, top: label.top, right: label.right - 4, bottom: label.bottom },
                    DT_LEFT,
                );
            }
            Mode::Snip => {
                if let Some(sel) = selection(st) {
                    let _ = BitBlt(back, sel.left, sel.top, sel.right - sel.left, sel.bottom - sel.top, Some(c.base.0), sel.left, sel.top, SRCCOPY);
                    frame(back, RECT { left: sel.left - 1, top: sel.top - 1, right: sel.right + 1, bottom: sel.bottom + 1 }, rgb(255, 255, 255));
                    let lr = size_label_rect(sel, c.h);
                    fill(back, lr, panel);
                    text(back, &format!("{} × {}", sel.right - sel.left, sel.bottom - sel.top), lr, DT_CENTER);
                }
            }
        }

        // Hint at the top of the monitor the overlay started on.
        let hint = match st.mode {
            Mode::Pick => "Click to copy a color  ·  Esc to cancel",
            Mode::Snip => "Drag to snip  ·  Click for the whole screen  ·  Esc to cancel",
        };
        let mut wide: Vec<u16> = hint.encode_utf16().collect();
        let mut m = RECT::default();
        DrawTextW(back, &mut wide, &mut m, DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX);
        let tw = m.right - m.left + 32;
        let cx = (st.monitor.left + st.monitor.right) / 2;
        let hr = RECT { left: cx - tw / 2, top: st.monitor.top + 24, right: cx + tw / 2, bottom: st.monitor.top + 58 };
        fill(back, hr, panel);
        frame(back, hr, rgb(60, 60, 60));
        text(back, hint, hr, DT_CENTER);

        let _ = BitBlt(hdc, r.left, r.top, rw, rh, Some(back), r.left, r.top, SRCCOPY);
    }
}

// ---------- window ----------

fn point(lp: LPARAM) -> POINT {
    POINT { x: (lp.0 & 0xFFFF) as i16 as i32, y: ((lp.0 >> 16) & 0xFFFF) as i16 as i32 }
}

/// Whole monitor under a capture-space point, in capture coords.
fn monitor_at(p: POINT, origin: POINT) -> RECT {
    unsafe {
        let screen = POINT { x: p.x + origin.x, y: p.y + origin.y };
        let mon = MonitorFromPoint(screen, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(mon, &mut mi);
        let r = mi.rcMonitor;
        RECT { left: r.left - origin.x, top: r.top - origin.y, right: r.right - origin.x, bottom: r.bottom - origin.y }
    }
}

thread_local! {
    static ORIGIN: RefCell<POINT> = const { RefCell::new(POINT { x: 0, y: 0 }) };
}

/// Update state with no Win32 calls inside the borrow (some of them re-enter
/// the window procedure), then act on the result.
enum After {
    Nothing,
    Invalidate(RECT),
    Finish,
    StartDrag,
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let with = |f: &mut dyn FnMut(&mut State) -> After| -> After {
        ST.with(|s| s.borrow_mut().as_mut().map(f).unwrap_or(After::Nothing))
    };
    let after = match msg {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
            ST.with(|s| {
                if let Some(st) = s.borrow().as_ref() {
                    unsafe { paint(st, hdc, ps.rcPaint) };
                }
            });
            let _ = unsafe { EndPaint(hwnd, &ps) };
            return LRESULT(0);
        }
        WM_ERASEBKGND => return LRESULT(1),
        WM_DPICHANGED => return LRESULT(0), // keep covering the same pixels
        WM_MOUSEMOVE => with(&mut |st| {
            st.cursor = point(lp);
            let now = overlay_bounds(st);
            let dirty = union(st.prev_dirty, now);
            st.prev_dirty = now;
            After::Invalidate(dirty)
        }),
        WM_LBUTTONDOWN => with(&mut |st| {
            st.cursor = point(lp);
            match st.mode {
                Mode::Pick => {
                    let (r, g, b) = st.cap.pixel(st.cursor.x, st.cursor.y);
                    st.outcome = Outcome::Color(r, g, b);
                    After::Finish
                }
                Mode::Snip => {
                    st.drag = Some(st.cursor);
                    After::StartDrag
                }
            }
        }),
        WM_LBUTTONUP => with(&mut |st| {
            if st.mode != Mode::Snip {
                return After::Nothing;
            }
            st.cursor = point(lp);
            let Some(sel) = selection(st) else { return After::Nothing };
            let small = sel.right - sel.left < MIN_SNIP || sel.bottom - sel.top < MIN_SNIP;
            let origin = ORIGIN.with(|o| *o.borrow());
            let region = if small { monitor_at(st.cursor, origin) } else { sel };
            let clamp = RECT {
                left: region.left.max(0),
                top: region.top.max(0),
                right: region.right.min(st.cap.w),
                bottom: region.bottom.min(st.cap.h),
            };
            st.outcome = Outcome::Region(clamp);
            After::Finish
        }),
        WM_RBUTTONDOWN | WM_TIMER => After::Finish,
        WM_KEYDOWN if wp.0 as u16 == VK_ESCAPE.0 => After::Finish,
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            return LRESULT(0);
        }
        _ => return unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    };
    unsafe {
        match after {
            After::Invalidate(r) => {
                let _ = InvalidateRect(Some(hwnd), Some(&r), false);
            }
            After::StartDrag => {
                SetCapture(hwnd);
            }
            After::Finish => {
                let _ = ReleaseCapture();
                let _ = DestroyWindow(hwnd);
            }
            After::Nothing => {}
        }
    }
    LRESULT(0)
}

unsafe fn run_overlay(mode: Mode) -> Option<(Outcome, Cap)> {
    unsafe {
        let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN);
        let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN);
        let cap = capture(vx, vy, vw, vh, mode)?;
        let origin = POINT { x: vx, y: vy };
        ORIGIN.with(|o| *o.borrow_mut() = origin);

        let mut cur = POINT::default();
        let _ = GetCursorPos(&mut cur);
        let cursor = POINT { x: cur.x - vx, y: cur.y - vy };
        let monitor = monitor_at(cursor, origin);

        let hinst = GetModuleHandleW(None).ok()?;
        let class = w!("WispOverlay");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: hinst.into(),
            lpszClassName: class,
            hCursor: LoadCursorW(None, IDC_CROSS).ok()?,
            ..Default::default()
        };
        RegisterClassW(&wc); // fails harmlessly if already registered

        ST.with(|s| {
            *s.borrow_mut() = Some(State {
                cap,
                mode,
                cursor,
                drag: None,
                prev_dirty: RECT::default(),
                monitor,
                outcome: Outcome::Cancel,
            })
        });

        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            class,
            PCWSTR(w!("Wisp overlay").as_ptr()),
            WS_POPUP,
            vx, vy, vw, vh,
            None,
            None,
            Some(hinst.into()),
            None,
        );
        if let Ok(hwnd) = hwnd {
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
            let _ = SetFocus(Some(hwnd));
            SetTimer(Some(hwnd), 1, AUTO_CANCEL_MS, None);
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        ST.with(|s| s.borrow_mut().take()).map(|st| (st.outcome, st.cap))
    }
}

// ---------- results ----------

#[derive(Clone, Serialize)]
struct Picked {
    hex: String,
    r: u8,
    g: u8,
    b: u8,
}

#[derive(Clone, Serialize)]
struct Snipped {
    path: String,
    width: u32,
    height: u32,
}

fn snip_path(app: &AppHandle) -> Option<std::path::PathBuf> {
    let dir = app.path().picture_dir().ok()?.join("Wisp Screenshots");
    std::fs::create_dir_all(&dir).ok()?;
    let t = unsafe { GetLocalTime() };
    let base = format!(
        "Wisp {:04}-{:02}-{:02} {:02}-{:02}-{:02}",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
    );
    let mut p = dir.join(format!("{base}.png"));
    let mut n = 2;
    while p.exists() {
        p = dir.join(format!("{base} ({n}).png"));
        n += 1;
    }
    Some(p)
}

fn finish(app: &AppHandle, outcome: Outcome, cap: Cap) {
    match outcome {
        Outcome::Cancel => {}
        Outcome::Color(r, g, b) => {
            let hex = format!("#{r:02X}{g:02X}{b:02X}");
            let _ = clipboard::copy_text(&hex);
            let _ = app.emit("color-picked", Picked { hex, r, g, b });
        }
        Outcome::Region(rect) => {
            if rect.right - rect.left < 1 || rect.bottom - rect.top < 1 {
                return;
            }
            let (w, h, rgba) = cap.crop(rect);
            drop(cap); // free the full-screen buffers before encoding
            let _ = clipboard::copy_image(w, h, &rgba);
            if let (Some(path), Some(png)) = (snip_path(app), clipboard::encode_png(w, h, &rgba)) {
                if std::fs::write(&path, png).is_ok() {
                    let _ = app.emit(
                        "snip-saved",
                        Snipped { path: path.to_string_lossy().into(), width: w, height: h },
                    );
                }
            }
        }
    }
}

/// Start the picker ("pick") or snip ("snip") overlay on its own thread.
#[tauri::command]
pub fn tool_start(app: AppHandle, mode: String) -> Result<(), String> {
    let mode = match mode.as_str() {
        "pick" => Mode::Pick,
        "snip" => Mode::Snip,
        _ => return Err("unknown tool".into()),
    };
    if BUSY.swap(true, Ordering::SeqCst) {
        return Err("already running".into());
    }
    std::thread::spawn(move || {
        let win = app.get_webview_window(notch::LABEL);
        if let Some(w) = &win {
            notch::vanish(w, true); // keep the notch out of the capture
        }
        std::thread::sleep(Duration::from_millis(80)); // let DWM drop the frame
        let result = unsafe { run_overlay(mode) };
        if let Some(w) = &win {
            notch::vanish(w, false);
        }
        if let Some((outcome, cap)) = result {
            finish(&app, outcome, cap);
        }
        BUSY.store(false, Ordering::SeqCst);
    });
    Ok(())
}

#[tauri::command]
pub fn tool_copy_text(text: String) -> Result<(), String> {
    clipboard::copy_text(&text)
}
