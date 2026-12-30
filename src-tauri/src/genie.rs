//! Genie minimize for the Wisp dock: a minimized window flows into its dock
//! icon like liquid through a funnel, and back out when restored from the dock.
//! The approach, the curves and the compositor expressions follow Muelle
//! (MIT, github.com/crafter-station/Muelle, `apps/dock/src/flight.rs` and
//! `crates/muelle-core/src/genie.rs`; see NOTICE.md):
//!
//! 1. Windows' own minimize animation is off for the dock's windows, so the
//!    window vanishes at once. A live DWM thumbnail (the "stand-in") shows it
//!    exactly where it was for a moment;
//! 2. that rectangle is copied from the screen once (GDI);
//! 3. the copy becomes one composition surface shared by thin horizontal
//!    strips (3 rows each). Every strip's position and size is an expression
//!    of two shared values, `bend` and `shift`, and those are keyframe
//!    animations: Windows' compositor runs the whole flight on its own
//!    thread at the display's refresh rate. Wisp does no work per frame.
//! 4. Restoring plays the same flight backwards from a half-size copy kept
//!    while the window is minimized, then shows the real window.
//!
//! One thread owns the composition objects; it sleeps in GetMessage between
//! flights. Windows' own animation comes back when the genie or the dock is
//! turned off, and when Wisp quits.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{Mutex, OnceLock};

use windows::core::{h, w, Interface, BOOL, HSTRING};
use windows::Foundation::{Size, TimeSpan};
use windows::Graphics::DirectX::{DirectXAlphaMode, DirectXPixelFormat};
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{
    CompositionGraphicsDevice, CompositionPropertySet, CompositionStretch, Compositor, ContainerVisual, SpriteVisual,
};
use windows::Win32::Foundation::{HMODULE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_RECT_F, D2D_SIZE_U};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateDevice, ID2D1DeviceContext, D2D1_BITMAP_OPTIONS_NONE, D2D1_BITMAP_PROPERTIES1, D2D1_INTERPOLATION_MODE_LINEAR,
};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_WARP;
use windows::Win32::Graphics::Direct3D11::{D3D11CreateDevice, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION};
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleDC, CreateDIBSection, CreateRectRgn, DeleteDC, DeleteObject, GetDC, GetMonitorInfoW, MonitorFromWindow,
    ReleaseDC, SelectObject, SetWindowRgn, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CAPTUREBLT, DIB_RGB_COLORS, MONITORINFO,
    MONITOR_DEFAULTTONEAREST, SRCCOPY,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::WinRT::Composition::{ICompositionDrawingSurfaceInterop, ICompositorDesktopInterop, ICompositorInterop};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_numerics::{Matrix3x2, Vector2};

const MINIMIZE_S: f32 = 0.46;
const RESTORE_S: f32 = 0.38;
/// Source rows per strip, and the most strips.
const STRIP_ROWS: u32 = 3;
const MAX_STRIPS: u32 = 400;
/// Keyframes for `bend` and `shift` (the compositor interpolates between).
const KEYFRAMES: u32 = 30;
/// Each strip overlaps the next by a row, so no seam shows between them.
const OVERLAP_ROWS: f32 = 1.0;
const BEND_END: f32 = 0.5;
const SLIDE_START: f32 = 0.15;

const WM_FLY: u32 = WM_APP + 1;
const TIMER_HANDOVER: usize = 1;
const TIMER_LANDED: usize = 2;
const TIMER_CLEANUP: usize = 3;

/// Windows whose own minimize animation is off.
static CALMED: Mutex<Vec<isize>> = Mutex::new(Vec::new());
/// Dock icon of each window, screen px (from the dock page).
static SLOTS: Mutex<Option<HashMap<isize, RECT>>> = Mutex::new(None);
/// The genie thread's message window (the overlay).
static OVERLAY: AtomicIsize = AtomicIsize::new(0);
static STARTED: OnceLock<()> = OnceLock::new();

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
    start_thread();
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
}

pub fn set_slots(slots: HashMap<isize, RECT>) {
    *SLOTS.lock().unwrap() = Some(slots);
}

fn slot_of(h: isize) -> Option<RECT> {
    SLOTS.lock().unwrap().as_ref()?.get(&h).copied()
}

// ---------- requests (any thread) ----------

#[derive(Clone, Copy)]
enum Kind {
    Minimize,
    Restore,
}

struct Request {
    kind: Kind,
    hwnd: isize,
    /// The whole window (invisible borders included) and the part of the
    /// screen it showed in, screen px.
    window: RECT,
    frame: RECT,
    slot: RECT,
    monitor: RECT,
}

fn send(req: Request) -> bool {
    let o = OVERLAY.load(Ordering::SeqCst);
    if o == 0 {
        return false;
    }
    let ptr = Box::into_raw(Box::new(req));
    unsafe {
        if PostMessageW(Some(HWND(o as _)), WM_FLY, WPARAM(0), LPARAM(ptr as isize)).is_err() {
            drop(Box::from_raw(ptr));
            return false;
        }
    }
    true
}

/// Where the window sits when it's not minimized, its frame (what of it is on
/// screen: the work area for a maximized one), and its monitor, screen px.
fn geometry(h: HWND) -> Option<(RECT, RECT, RECT)> {
    unsafe {
        let mut wp = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
        GetWindowPlacement(h, &mut wp).ok()?;
        let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST), &mut mi);
        if wp.flags.0 & WPF_RESTORETOMAXIMIZED.0 != 0 {
            return Some((mi.rcWork, mi.rcWork, mi.rcMonitor));
        }
        // rcNormalPosition is in work-area coordinates.
        let r = wp.rcNormalPosition;
        let (dx, dy) = (mi.rcWork.left - mi.rcMonitor.left, mi.rcWork.top - mi.rcMonitor.top);
        let window = RECT { left: r.left + dx, top: r.top + dy, right: r.right + dx, bottom: r.bottom + dy };
        Some((window, intersect(window, mi.rcMonitor), mi.rcMonitor))
    }
}

/// Watcher: a window started minimizing.
pub fn on_minimize(h: HWND) {
    let id = h.0 as isize;
    if !enabled() || !CALMED.lock().unwrap().contains(&id) {
        return;
    }
    let (Some((window, frame, monitor)), Some(slot)) = (geometry(h), slot_of(id)) else { return };
    send(Request { kind: Kind::Minimize, hwnd: id, window, frame, slot, monitor });
}

/// The dock restores a minimized window: fly it out first (true), or false if
/// there's no copy of it (the caller restores it the normal way).
pub fn restore(h: HWND) -> bool {
    let id = h.0 as isize;
    if !enabled() || !SNAPSHOTS.lock().unwrap().contains_key(&id) {
        return false;
    }
    let (Some((window, frame, monitor)), Some(slot)) = (geometry(h), slot_of(id)) else { return false };
    send(Request { kind: Kind::Restore, hwnd: id, window, frame, slot, monitor })
}

// ---------- images ----------

struct Image {
    width: u32,
    height: u32,
    bgra: Vec<u8>,
}

/// Half-size copies of minimized windows, for flying them back out.
static SNAPSHOTS: Mutex<Option<HashMap<isize, Image>>> = Mutex::new(None);

trait SnapMap {
    fn contains_key(&self, k: &isize) -> bool;
}
impl SnapMap for Option<HashMap<isize, Image>> {
    fn contains_key(&self, k: &isize) -> bool {
        self.as_ref().is_some_and(|m| m.contains_key(k))
    }
}

/// Copy a rectangle from the screen (what DWM composed, our stand-in included).
fn capture(rect: RECT) -> Option<Image> {
    let (width, height) = (rect.right - rect.left, rect.bottom - rect.top);
    if width <= 0 || height <= 0 {
        return None;
    }
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height, // top-down rows
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    unsafe {
        let screen = GetDC(None);
        let memory = CreateCompatibleDC(Some(screen));
        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let image = match CreateDIBSection(Some(screen), &info, DIB_RGB_COLORS, &mut bits, None, 0) {
            Ok(bitmap) if !bits.is_null() => {
                let previous = SelectObject(memory, bitmap.into());
                let ok = BitBlt(memory, 0, 0, width, height, Some(screen), rect.left, rect.top, SRCCOPY | CAPTUREBLT).is_ok();
                let image = ok.then(|| {
                    let len = (width * height * 4) as usize;
                    let mut bgra = std::slice::from_raw_parts(bits.cast::<u8>(), len).to_vec();
                    for px in bgra.chunks_exact_mut(4) {
                        px[3] = 255; // GDI leaves alpha undefined
                    }
                    Image { width: width as u32, height: height as u32, bgra }
                });
                SelectObject(memory, previous);
                let _ = DeleteObject(bitmap.into());
                image
            }
            _ => None,
        };
        let _ = DeleteDC(memory);
        ReleaseDC(None, screen);
        image
    }
}

/// Averages each 2x2 block into one pixel.
fn halved(img: &Image) -> Image {
    let (w, h) = ((img.width / 2).max(1), (img.height / 2).max(1));
    let mut out = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        for x in 0..w {
            for c in 0..4 {
                let mut sum = 0u32;
                let mut n = 0u32;
                for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    let (sx, sy) = ((x * 2 + dx).min(img.width - 1), (y * 2 + dy).min(img.height - 1));
                    sum += img.bgra[((sy * img.width + sx) * 4 + c) as usize] as u32;
                    n += 1;
                }
                out[((y * w + x) * 4 + c) as usize] = (sum / n) as u8;
            }
        }
    }
    Image { width: w, height: h, bgra: out }
}

fn intersect(a: RECT, b: RECT) -> RECT {
    RECT { left: a.left.max(b.left), top: a.top.max(b.top), right: a.right.min(b.right), bottom: a.bottom.min(b.bottom) }
}

/// The part of `whole` (invisible resize borders included) its DWM thumbnail
/// shows (`source` is the thumbnail's size): the borders are on the sides and
/// the bottom, all the same width. (From Muelle.)
fn thumbnail_rect(whole: RECT, source: (i32, i32)) -> RECT {
    let (width, height) = (whole.right - whole.left, whole.bottom - whole.top);
    let (sw, sh) = source;
    if sw <= 0 || sh <= 0 || sw > width || sh > height {
        return whole;
    }
    let side = (width - sw) / 2;
    let top = (height - sh - side).max(0);
    RECT { left: whole.left + side, top: whole.top + top, right: whole.left + side + sw, bottom: whole.top + top + sh }
}

// ---------- the genie thread ----------

#[derive(Clone, Copy)]
struct Edges {
    l: f32,
    t: f32,
    r: f32,
    b: f32,
}

fn local(r: RECT, m: RECT) -> Edges {
    Edges { l: (r.left - m.left) as f32, t: (r.top - m.top) as f32, r: (r.right - m.left) as f32, b: (r.bottom - m.top) as f32 }
}

fn smoothstep(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}
fn bend(t: f32) -> f32 {
    smoothstep(t / BEND_END)
}
fn slide(t: f32) -> f32 {
    let x = ((t - SLIDE_START) / (1.0 - SLIDE_START)).clamp(0.0, 1.0);
    x * x
}

struct Gfx {
    compositor: Compositor,
    graphics: CompositionGraphicsDevice,
    _target: DesktopWindowTarget,
    root: ContainerVisual,
}

struct Flight {
    kind: Kind,
    hwnd: isize,
    thumbnail: Option<isize>,
    _strips: Vec<SpriteVisual>,
    _drive: Option<CompositionPropertySet>,
}

struct State {
    gfx: Gfx,
    overlay: HWND,
    stand: HWND,
    flight: Option<Flight>,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

fn start_thread() {
    if STARTED.set(()).is_err() {
        return;
    }
    std::thread::spawn(|| unsafe {
        use windows::Win32::System::WinRT::{
            CreateDispatcherQueueController, DispatcherQueueOptions, RoInitialize, DQTAT_COM_NONE, DQTYPE_THREAD_CURRENT, RO_INIT_SINGLETHREADED,
        };
        let _ = RoInitialize(RO_INIT_SINGLETHREADED);
        let opts = DispatcherQueueOptions {
            dwSize: size_of::<DispatcherQueueOptions>() as u32,
            threadType: DQTYPE_THREAD_CURRENT,
            apartmentType: DQTAT_COM_NONE,
        };
        let Ok(_queue) = CreateDispatcherQueueController(opts) else { return };
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        for (class, proc) in [(w!("WispGenie"), Some(overlay_proc as unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT)), (w!("WispGenieStand"), Some(stand_proc as unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT))] {
            let wc = WNDCLASSW { lpfnWndProc: proc, hInstance: hinst.into(), lpszClassName: class, ..Default::default() };
            RegisterClassW(&wc);
        }
        // The flight: composition only, click-through.
        let Ok(overlay) = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_NOREDIRECTIONBITMAP | WS_EX_LAYERED | WS_EX_TRANSPARENT,
            w!("WispGenie"),
            w!("Wisp genie"),
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            Some(hinst.into()),
            None,
        ) else {
            return;
        };
        let _ = SetLayeredWindowAttributes(overlay, windows::Win32::Foundation::COLORREF(0), 255, LWA_ALPHA);
        // The stand-in's window: DWM draws a thumbnail over everything else in
        // its window, so it can't share the overlay.
        let Ok(stand) = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST,
            w!("WispGenieStand"),
            w!("Wisp genie stand-in"),
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            Some(hinst.into()),
            None,
        ) else {
            return;
        };
        let Ok(gfx) = make_gfx(overlay) else { return };
        STATE.with_borrow_mut(|s| *s = Some(State { gfx, overlay, stand, flight: None }));
        OVERLAY.store(overlay.0 as isize, Ordering::SeqCst);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            DispatchMessageW(&msg);
        }
    });
}

unsafe fn make_gfx(overlay: HWND) -> windows::core::Result<Gfx> {
    unsafe {
        let compositor = Compositor::new()?;
        let mut d3d = None;
        // WARP (software): one bitmap per flight, and no GPU device to lose.
        D3D11CreateDevice(None, D3D_DRIVER_TYPE_WARP, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT, None, D3D11_SDK_VERSION, Some(&mut d3d), None, None)?;
        let d3d = d3d.ok_or_else(|| windows::core::Error::from_hresult(windows::core::HRESULT(-1)))?;
        let dxgi: IDXGIDevice = d3d.cast()?;
        let d2d = D2D1CreateDevice(&dxgi, None)?;
        let graphics = compositor.cast::<ICompositorInterop>()?.CreateGraphicsDevice(&d2d)?;
        let target = compositor.cast::<ICompositorDesktopInterop>()?.CreateDesktopWindowTarget(overlay, true)?;
        let root = compositor.CreateContainerVisual()?;
        root.SetRelativeSizeAdjustment(Vector2 { X: 1.0, Y: 1.0 })?;
        target.SetRoot(&root)?;
        Ok(Gfx { compositor, graphics, _target: target, root })
    }
}

unsafe extern "system" fn stand_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

unsafe extern "system" fn overlay_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_FLY => {
            let req = unsafe { Box::from_raw(lp.0 as *mut Request) };
            STATE.with_borrow_mut(|s| {
                if let Some(s) = s {
                    if let Err(e) = fly(s, *req) {
                        // Never leave the picture on screen or the window minimized.
                        crate::log::add(&format!("minimize animation failed: {e}"));
                        end_flight(s);
                    }
                }
            });
            LRESULT(0)
        }
        WM_TIMER => {
            let _ = unsafe { KillTimer(Some(hwnd), wp.0) };
            STATE.with_borrow_mut(|s| {
                if let Some(s) = s {
                    on_timer(s, wp.0);
                }
            });
            LRESULT(0)
        }
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

/// Put both windows over the monitor, just below the Wisp dock.
fn cover(s: &State, m: RECT, show_overlay: bool) {
    let dock = crate::wdock::hwnd();
    unsafe {
        let (w, h) = (m.right - m.left, m.bottom - m.top);
        let flags = SWP_NOACTIVATE | if show_overlay { SWP_SHOWWINDOW } else { SWP_NOREDRAW };
        let _ = SetWindowPos(s.overlay, dock.or(Some(HWND_TOPMOST)), m.left, m.top, w, h, flags);
        let _ = SetWindowPos(s.stand, Some(s.overlay), m.left, m.top, w, h, SWP_NOACTIVATE);
    }
}

fn end_flight(s: &mut State) {
    if let Some(f) = s.flight.take() {
        if let Some(t) = f.thumbnail {
            unsafe {
                let _ = DwmUnregisterThumbnail(t);
            }
        }
        if let Kind::Restore = f.kind {
            finish_restore(HWND(f.hwnd as _));
        }
    }
    let _ = s.gfx.root.Children().and_then(|c| c.RemoveAll());
    let _ = s.gfx.root.SetClip(None);
    unsafe {
        let _ = ShowWindow(s.overlay, SW_HIDE);
        let _ = ShowWindow(s.stand, SW_HIDE);
    }
}

fn fly(s: &mut State, req: Request) -> windows::core::Result<()> {
    end_flight(s); // a new flight replaces one still running
    let m = req.monitor;
    let image;
    let mut thumbnail = None;
    let shown;
    match req.kind {
        Kind::Minimize => {
            // The stand-in: the window exactly where it showed, until the copy is made.
            cover(s, m, false);
            let t = unsafe { DwmRegisterThumbnail(s.stand, HWND(req.hwnd as _))? };
            let src = unsafe { DwmQueryThumbnailSourceSize(t) }.map(|z| (z.cx, z.cy)).unwrap_or((0, 0));
            let r = thumbnail_rect(req.window, src);
            let props = DWM_THUMBNAIL_PROPERTIES {
                dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_VISIBLE | DWM_TNP_OPACITY | DWM_TNP_SOURCECLIENTAREAONLY,
                rcDestination: RECT { left: r.left - m.left, top: r.top - m.top, right: r.right - m.left, bottom: r.bottom - m.top },
                opacity: 255,
                fVisible: true.into(),
                fSourceClientAreaOnly: false.into(),
                ..Default::default()
            };
            unsafe {
                let _ = DwmUpdateThumbnailProperties(t, &props);
                // Only the stand-in takes clicks, for these few frames.
                let rgn = CreateRectRgn(props.rcDestination.left, props.rcDestination.top, props.rcDestination.right, props.rcDestination.bottom);
                SetWindowRgn(s.stand, Some(rgn), false);
                let _ = ShowWindow(s.stand, SW_SHOWNOACTIVATE);
                let _ = DwmFlush(); // on screen before copying it
            }
            thumbnail = Some(t);
            shown = intersect(intersect(r, req.frame), m);
            let Some(img) = capture(shown) else {
                unsafe {
                    let _ = DwmUnregisterThumbnail(t);
                    let _ = ShowWindow(s.stand, SW_HIDE);
                }
                return Ok(());
            };
            SNAPSHOTS.lock().unwrap().get_or_insert_with(HashMap::new).insert(req.hwnd, halved(&img));
            image = img;
        }
        Kind::Restore => {
            let Some(img) = SNAPSHOTS.lock().unwrap().as_mut().and_then(|m| m.remove(&req.hwnd)) else {
                finish_restore(HWND(req.hwnd as _));
                return Ok(());
            };
            image = img;
            shown = intersect(req.frame, m);
        }
    }
    // Known from here on, so end_flight() can finish the job if a step below fails.
    s.flight = Some(Flight { kind: req.kind, hwnd: req.hwnd, thumbnail, _strips: Vec::new(), _drive: None });
    let reverse = matches!(req.kind, Kind::Restore);
    let window = local(shown, m);
    let slot = local(req.slot, m);
    let seconds = if reverse { RESTORE_S } else { MINIMIZE_S };

    let gfx = &s.gfx;
    let (strips, drive) = build(gfx, &image, window, slot, reverse)?;
    // Nothing is drawn below the slot: strips vanish as they enter it.
    let below = ((m.bottom - m.top) as f32 - slot.b).max(0.0);
    gfx.root.SetClip(&gfx.compositor.CreateInsetClipWithInsets(0.0, 0.0, 0.0, below)?)?;
    cover(s, m, true);
    launch(gfx, &drive, window, slot, reverse, seconds)?;
    s.flight = Some(Flight { kind: req.kind, hwnd: req.hwnd, thumbnail, _strips: strips, _drive: Some(drive) });
    unsafe {
        // The stand-in leaves once the strips are surely on screen (two frames).
        if thumbnail.is_some() {
            SetTimer(Some(s.overlay), TIMER_HANDOVER, 40, None);
        }
        SetTimer(Some(s.overlay), TIMER_LANDED, (seconds * 1000.0) as u32, None);
    }
    Ok(())
}

fn on_timer(s: &mut State, id: usize) {
    match id {
        TIMER_HANDOVER => {
            if let Some(f) = s.flight.as_mut() {
                if let Some(t) = f.thumbnail.take() {
                    unsafe {
                        let _ = DwmUnregisterThumbnail(t);
                        let _ = ShowWindow(s.stand, SW_HIDE);
                    }
                }
            }
        }
        TIMER_LANDED => {
            let restoring = matches!(s.flight.as_ref().map(|f| f.kind), Some(Kind::Restore));
            if restoring {
                // The real window comes back under the full-size strips first,
                // then the strips go (no frame with neither).
                if let Some(f) = s.flight.as_ref() {
                    finish_restore(HWND(f.hwnd as _));
                }
                if let Some(f) = s.flight.as_mut() {
                    f.kind = Kind::Minimize; // restored already
                }
                unsafe { SetTimer(Some(s.overlay), TIMER_CLEANUP, 60, None) };
            } else {
                end_flight(s);
            }
        }
        TIMER_CLEANUP => end_flight(s),
        _ => {}
    }
}

fn finish_restore(h: HWND) {
    unsafe {
        if IsHungAppWindow(h).as_bool() {
            let _ = ShowWindowAsync(h, SW_RESTORE); // when it answers again; don't wait for it here
            return;
        }
        let _ = ShowWindow(h, SW_RESTORE);
        crate::launcher::bring_forward(h);
    }
}

/// One surface with the image, cut into strips that each show a few rows of
/// it; their position and size follow the genie through two shared values.
fn build(gfx: &Gfx, img: &Image, window: Edges, slot: Edges, reverse: bool) -> windows::core::Result<(Vec<SpriteVisual>, CompositionPropertySet)> {
    let c = &gfx.compositor;
    let surface = gfx.graphics.CreateDrawingSurface(
        Size { Width: img.width as f32, Height: img.height as f32 },
        DirectXPixelFormat::B8G8R8A8UIntNormalized,
        DirectXAlphaMode::Premultiplied,
    )?;
    unsafe {
        let interop: ICompositionDrawingSurfaceInterop = surface.cast()?;
        let mut offset = POINT::default();
        let dc: ID2D1DeviceContext = interop.BeginDraw(None, &mut offset)?;
        dc.SetDpi(96.0, 96.0);
        dc.SetTransform(&Matrix3x2::translation(offset.x as f32, offset.y as f32));
        dc.Clear(Some(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.0 }));
        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
            dpiX: 96.0,
            dpiY: 96.0,
            bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
            ..Default::default()
        };
        let drawn = dc
            .CreateBitmap(D2D_SIZE_U { width: img.width, height: img.height }, Some(img.bgra.as_ptr().cast()), img.width * 4, &props)
            .map(|bitmap| {
                let dest = D2D_RECT_F { left: 0.0, top: 0.0, right: img.width as f32, bottom: img.height as f32 };
                dc.DrawBitmap(&bitmap, Some(&dest), 1.0, D2D1_INTERPOLATION_MODE_LINEAR, None, None);
            });
        interop.EndDraw()?;
        drawn?;
    }

    let window_h = (window.b - window.t).max(1.0);
    let count = ((window_h as u32) / STRIP_ROWS).clamp(1, MAX_STRIPS);
    let exact = img.height as f32 == window_h;
    let row = |i: u32| {
        let r = i as f32 * img.height as f32 / count as f32;
        if exact { r.floor() } else { r }
    };

    let at = |p: f32| if reverse { 1.0 - p } else { p };
    let travel = (slot.b - window.t).max(0.0);
    let drive = c.CreatePropertySet()?;
    drive.InsertScalar(h!("bend"), bend(at(0.0)))?;
    drive.InsertScalar(h!("shift"), slide(at(0.0)) * travel)?;

    // Muelle's `bind`: a strip's top is its resting row plus `shift`, its
    // bottom stops at the slot, its sides follow the cosine funnel scaled by `bend`.
    let curve = format!(
        "((1 - Cos(3.14159265 * Clamp(((y0 + Min(y1, {bottom:.3} - d.shift)) * 0.5 + d.shift - ({top:.3})) / {span:.3}, 0, 1))) * 0.5 * d.bend)",
        bottom = slot.b,
        top = window.t,
        span = (slot.t - window.t).max(1.0),
    );
    let offset = format!("Vector3(({left:.3}) + ({shrink:.3}) * {curve}, y0 + d.shift, 0)", left = window.l, shrink = slot.l - window.l);
    let scale = format!(
        "Vector3((({width:.3}) + ({narrow:.3}) * {curve}) / {source:.3}, Max(Min(y1, {bottom:.3} - d.shift) - y0, 0) / rows, 1)",
        width = window.r - window.l,
        narrow = (slot.r - slot.l) - (window.r - window.l),
        source = img.width as f32,
        bottom = slot.b,
    );
    let offset = c.CreateExpressionAnimationWithExpression(&HSTRING::from(offset))?;
    let scale = c.CreateExpressionAnimationWithExpression(&HSTRING::from(scale))?;
    offset.SetReferenceParameter(h!("d"), &drive)?;
    scale.SetReferenceParameter(h!("d"), &drive)?;

    let stretch = window_h / img.height as f32; // screen rows per image row
    let children = gfx.root.Children()?;
    let mut strips = Vec::with_capacity(count as usize);
    for i in 0..count {
        let (top, rows) = (row(i), row(i + 1) - row(i));
        let brush = c.CreateSurfaceBrushWithSurface(&surface)?;
        brush.SetStretch(CompositionStretch::None)?;
        brush.SetHorizontalAlignmentRatio(0.0)?;
        brush.SetVerticalAlignmentRatio(0.0)?;
        brush.SetTransformMatrix(Matrix3x2::translation(0.0, -top))?;
        let v = c.CreateSpriteVisual()?;
        v.SetSize(Vector2 { X: img.width as f32, Y: rows + OVERLAP_ROWS })?;
        v.SetBrush(&brush)?;
        let y0 = window.t + top * stretch;
        let y1 = y0 + rows * stretch;
        offset.SetScalarParameter(h!("y0"), y0)?;
        offset.SetScalarParameter(h!("y1"), y1)?;
        scale.SetScalarParameter(h!("y0"), y0)?;
        scale.SetScalarParameter(h!("y1"), y1)?;
        scale.SetScalarParameter(h!("rows"), rows)?;
        v.StartAnimation(h!("Offset"), &offset)?;
        v.StartAnimation(h!("Scale"), &scale)?;
        children.InsertAtTop(&v)?;
        strips.push(v);
    }
    Ok((strips, drive))
}

/// The compositor animates `bend` and `shift` over the flight.
fn launch(gfx: &Gfx, drive: &CompositionPropertySet, window: Edges, slot: Edges, reverse: bool, seconds: f32) -> windows::core::Result<()> {
    let c = &gfx.compositor;
    let travel = (slot.b - window.t).max(0.0);
    let at = |p: f32| if reverse { 1.0 - p } else { p };
    let linear = c.CreateLinearEasingFunction()?;
    let duration = TimeSpan { Duration: (seconds * 1e7) as i64 };
    let animate = |name: &HSTRING, curve: fn(f32) -> f32, amount: f32| -> windows::core::Result<()> {
        let a = c.CreateScalarKeyFrameAnimation()?;
        a.SetDuration(duration)?;
        for step in 0..=KEYFRAMES {
            let p = step as f32 / KEYFRAMES as f32;
            a.InsertKeyFrameWithEasingFunction(p, curve(at(p)) * amount, &linear)?;
        }
        drive.StartAnimation(name, &a)
    };
    animate(h!("bend"), bend, 1.0)?;
    animate(h!("shift"), slide, travel)?;
    Ok(())
}

/// Forget copies of windows that are gone (called with the dock's window list).
pub fn prune(hwnds: &[isize]) {
    if let Some(m) = SNAPSHOTS.lock().unwrap().as_mut() {
        m.retain(|h, _| hwnds.contains(h));
    }
}
