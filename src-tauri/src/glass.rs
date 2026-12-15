//! Real glass behind Wisp's transparent windows (the Wisp dock, the notch).
//!
//! A WebView can't blur what's behind its window, so each glass is a small
//! native window just below the WebView window. Windows' composition engine
//! draws it: the blurred desktop behind it (host backdrop, what acrylic uses)
//! plus a tint, clipped to an anti-aliased rounded rectangle. The clip can
//! animate on the compositor's own thread (the notch's open/close morph), so
//! it costs Wisp nothing per frame. Nothing runs while idle.
//!
//! Each glass has its own thread (composition objects belong to the thread
//! that made them); other threads talk to it with window messages.

use std::sync::mpsc::channel;
use std::time::Duration;

use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_numerics::Vector2;

const WM_GLASS_CLIP: u32 = WM_APP + 1;
const WM_GLASS_TINT: u32 = WM_APP + 2;
const WM_GLASS_BLUR: u32 = WM_APP + 3;
/// Settings' blur slider (0..1) -> extra Gaussian blur, px of standard deviation.
const MAX_EXTRA_BLUR: f32 = 24.0;

/// The visible part of the glass, in physical px inside its window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Clip {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub r: f32,
    /// 0 = jump there; otherwise animate over this many ms with `ease`.
    pub ms: u32,
    /// Cubic bezier control points (x1, y1, x2, y2), like CSS.
    pub ease: [f32; 4],
}

/// AARRGGBB.
pub fn argb(a: f64, rgb: u32) -> u32 {
    (((a.clamp(0.0, 1.0) * 255.0) as u32) << 24) | (rgb & 0xff_ffff)
}

/// "#rrggbb" -> 0xrrggbb.
pub fn hex(s: &str) -> u32 {
    u32::from_str_radix(s.trim_start_matches('#'), 16).unwrap_or(0x1c1c1e)
}

struct Glass {
    compositor: windows::UI::Composition::Compositor,
    _target: windows::UI::Composition::Desktop::DesktopWindowTarget,
    tint: windows::UI::Composition::CompositionColorBrush,
    shape: windows::UI::Composition::CompositionRoundedRectangleGeometry,
    /// The backdrop with extra blur on top (None if effects aren't available).
    blurred: Option<windows::UI::Composition::CompositionEffectBrush>,
}

// ---------- extra blur: Direct2D's Gaussian blur over the host backdrop ----------

/// CLSID_D2D1GaussianBlur
const GAUSSIAN_BLUR: windows::core::GUID = windows::core::GUID::from_u128(0x1feb6d69_2fe6_4ac9_8c58_1d7f93e7a6a5);

/// The effect description the compositor asks for (what Win2D's
/// GaussianBlurEffect provides in C#): Direct2D's blur on one source, with
/// its amount exposed as the animatable property "Blur.BlurAmount".
#[windows::core::implement(
    windows::Graphics::Effects::IGraphicsEffect,
    windows::Graphics::Effects::IGraphicsEffectSource,
    windows::Win32::System::WinRT::Graphics::Direct2D::IGraphicsEffectD2D1Interop
)]
struct BlurEffect {
    amount: f32,
    source: windows::Graphics::Effects::IGraphicsEffectSource,
}

impl windows::Graphics::Effects::IGraphicsEffect_Impl for BlurEffect_Impl {
    fn Name(&self) -> windows::core::Result<windows::core::HSTRING> {
        Ok("Blur".into())
    }
    fn SetName(&self, _name: &windows::core::HSTRING) -> windows::core::Result<()> {
        Ok(())
    }
}

impl windows::Graphics::Effects::IGraphicsEffectSource_Impl for BlurEffect_Impl {}

impl windows::Win32::System::WinRT::Graphics::Direct2D::IGraphicsEffectD2D1Interop_Impl for BlurEffect_Impl {
    fn GetEffectId(&self) -> windows::core::Result<windows::core::GUID> {
        Ok(GAUSSIAN_BLUR)
    }
    fn GetNamedPropertyMapping(
        &self,
        name: &windows::core::PCWSTR,
        index: *mut u32,
        mapping: *mut windows::Win32::System::WinRT::Graphics::Direct2D::GRAPHICS_EFFECT_PROPERTY_MAPPING,
    ) -> windows::core::Result<()> {
        if unsafe { name.to_string() }.unwrap_or_default() != "BlurAmount" {
            return Err(windows::Win32::Foundation::E_INVALIDARG.into());
        }
        unsafe {
            *index = 0; // D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION
            *mapping = windows::Win32::System::WinRT::Graphics::Direct2D::GRAPHICS_EFFECT_PROPERTY_MAPPING_DIRECT;
        }
        Ok(())
    }
    fn GetPropertyCount(&self) -> windows::core::Result<u32> {
        Ok(3)
    }
    fn GetProperty(&self, index: u32) -> windows::core::Result<windows::Foundation::IPropertyValue> {
        use windows::core::Interface;
        use windows::Foundation::PropertyValue;
        match index {
            0 => PropertyValue::CreateSingle(self.amount)?.cast(),
            1 => PropertyValue::CreateUInt32(1)?.cast(), // optimization: balanced
            _ => PropertyValue::CreateUInt32(1)?.cast(), // border: hard (no dark edges)
        }
    }
    fn GetSource(&self, _index: u32) -> windows::core::Result<windows::Graphics::Effects::IGraphicsEffectSource> {
        Ok(self.source.clone())
    }
    fn GetSourceCount(&self) -> windows::core::Result<u32> {
        Ok(1)
    }
}

/// The host backdrop through the extra blur.
fn blurred_backdrop(c: &windows::UI::Composition::Compositor, amount: f32) -> windows::core::Result<windows::UI::Composition::CompositionEffectBrush> {
    use windows::core::Interface;
    use windows_collections::IIterable;
    use windows::UI::Composition::CompositionEffectSourceParameter;
    let source: windows::Graphics::Effects::IGraphicsEffectSource = CompositionEffectSourceParameter::Create(&"backdrop".into())?.cast()?;
    let effect: windows::Graphics::Effects::IGraphicsEffect = BlurEffect { amount, source }.into();
    let animatable: IIterable<windows::core::HSTRING> = vec![windows::core::HSTRING::from("Blur.BlurAmount")].into();
    let brush = c.CreateEffectFactoryWithProperties(&effect, &animatable)?.CreateBrush()?;
    brush.SetSourceParameter(&"backdrop".into(), &c.CreateHostBackdropBrush()?)?;
    Ok(brush)
}

thread_local! {
    static GLASS: std::cell::RefCell<Option<Glass>> = const { std::cell::RefCell::new(None) };
}

fn color(c: u32) -> windows::UI::Color {
    windows::UI::Color { A: (c >> 24) as u8, R: (c >> 16) as u8, G: (c >> 8) as u8, B: c as u8 }
}

unsafe fn build(hwnd: HWND, tint: u32, blur: f32) -> windows::core::Result<Glass> {
    use windows::core::Interface;
    use windows::UI::Composition::Compositor;
    use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_USE_HOSTBACKDROPBRUSH, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND};
    use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
    unsafe {
        let on: i32 = 1;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_HOSTBACKDROPBRUSH, &on as *const _ as *const _, 4);
        let pref = DWMWCP_DONOTROUND;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &pref as *const _ as *const _, 4);
        let compositor = Compositor::new()?;
        let target = compositor.cast::<ICompositorDesktopInterop>()?.CreateDesktopWindowTarget(hwnd, true)?;
        let root = compositor.CreateContainerVisual()?;
        root.SetRelativeSizeAdjustment(Vector2 { X: 1.0, Y: 1.0 })?;
        let backdrop = compositor.CreateSpriteVisual()?;
        let blurred = blurred_backdrop(&compositor, blur.clamp(0.0, 1.0) * MAX_EXTRA_BLUR).ok();
        match &blurred {
            Some(b) => backdrop.SetBrush(b)?,
            None => backdrop.SetBrush(&compositor.CreateHostBackdropBrush()?)?,
        }
        backdrop.SetRelativeSizeAdjustment(Vector2 { X: 1.0, Y: 1.0 })?;
        let tint = compositor.CreateColorBrushWithColor(color(tint))?;
        let veil = compositor.CreateSpriteVisual()?;
        veil.SetBrush(&tint)?;
        veil.SetRelativeSizeAdjustment(Vector2 { X: 1.0, Y: 1.0 })?;
        root.Children()?.InsertAtTop(&backdrop)?;
        root.Children()?.InsertAtTop(&veil)?;
        let shape = compositor.CreateRoundedRectangleGeometry()?;
        root.SetClip(&compositor.CreateGeometricClipWithGeometry(&shape)?)?;
        target.SetRoot(&root)?;
        Ok(Glass { compositor, _target: target, tint, shape, blurred })
    }
}

fn apply_clip(g: &Glass, c: &Clip) -> windows::core::Result<()> {
    let offset = Vector2 { X: c.x, Y: c.y };
    let size = Vector2 { X: c.w, Y: c.h };
    let radius = Vector2 { X: c.r, Y: c.r };
    if c.ms == 0 {
        g.shape.StopAnimation(&"Offset".into()).ok();
        g.shape.StopAnimation(&"Size".into()).ok();
        g.shape.StopAnimation(&"CornerRadius".into()).ok();
        g.shape.SetOffset(offset)?;
        g.shape.SetSize(size)?;
        return g.shape.SetCornerRadius(radius);
    }
    let [x1, y1, x2, y2] = c.ease;
    let ease = g.compositor.CreateCubicBezierEasingFunction(Vector2 { X: x1, Y: y1 }, Vector2 { X: x2, Y: y2 })?;
    let duration = windows::Foundation::TimeSpan { Duration: c.ms as i64 * 10_000 };
    for (name, to) in [("Offset", offset), ("Size", size), ("CornerRadius", radius)] {
        let a = g.compositor.CreateVector2KeyFrameAnimation()?;
        a.InsertKeyFrameWithEasingFunction(1.0, to, &ease)?;
        a.SetDuration(duration)?;
        g.shape.StartAnimation(&name.into(), &a)?;
    }
    Ok(())
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize), // clicks go to the window above
        WM_GLASS_CLIP => {
            let c = unsafe { &*(lp.0 as *const Clip) };
            GLASS.with_borrow(|g| g.as_ref().map(|g| apply_clip(g, c)));
            LRESULT(0)
        }
        WM_GLASS_TINT => {
            GLASS.with_borrow(|g| g.as_ref().map(|g| g.tint.SetColor(color(wp.0 as u32))));
            LRESULT(0)
        }
        WM_GLASS_BLUR => {
            let amount = (wp.0 as f32 / 1000.0).clamp(0.0, 1.0) * MAX_EXTRA_BLUR;
            GLASS.with_borrow(|g| {
                g.as_ref()
                    .and_then(|g| g.blurred.as_ref())
                    .map(|b| b.Properties().and_then(|p| p.InsertScalar(&"Blur.BlurAmount".into(), amount)))
            });
            LRESULT(0)
        }
        WM_DESTROY => {
            GLASS.with_borrow_mut(|g| *g = None);
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

/// Make a glass window (hidden). Returns its handle, or None if composition
/// isn't available.
pub fn create(tint: u32, blur: f64) -> Option<isize> {
    let (tx, rx) = channel();
    std::thread::spawn(move || unsafe {
        use windows::Win32::System::WinRT::{
            CreateDispatcherQueueController, DispatcherQueueOptions, RoInitialize, DQTAT_COM_NONE, DQTYPE_THREAD_CURRENT, RO_INIT_SINGLETHREADED,
        };
        let _ = RoInitialize(RO_INIT_SINGLETHREADED);
        // Composition needs a dispatcher queue on this thread.
        let opts = DispatcherQueueOptions {
            dwSize: size_of::<DispatcherQueueOptions>() as u32,
            threadType: DQTYPE_THREAD_CURRENT,
            apartmentType: DQTAT_COM_NONE,
        };
        let Ok(_queue) = CreateDispatcherQueueController(opts) else {
            let _ = tx.send(None);
            return;
        };
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let class = w!("WispGlass");
        let wc = WNDCLASSW { lpfnWndProc: Some(proc), hInstance: hinst.into(), lpszClassName: class, ..Default::default() };
        RegisterClassW(&wc); // fails harmlessly when already registered
        let Ok(hwnd) = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_NOREDIRECTIONBITMAP,
            class,
            w!("Wisp glass"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinst.into()),
            None,
        ) else {
            let _ = tx.send(None);
            return;
        };
        match build(hwnd, tint, blur as f32) {
            Ok(g) => {
                GLASS.with_borrow_mut(|slot| *slot = Some(g));
                // Clicks go through to whatever is underneath (other apps' too:
                // HTTRANSPARENT alone only passes them within this thread).
                let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
                SetWindowLongW(hwnd, GWL_EXSTYLE, (ex | WS_EX_LAYERED.0 | WS_EX_TRANSPARENT.0) as i32);
                let _ = SetLayeredWindowAttributes(hwnd, windows::Win32::Foundation::COLORREF(0), 255, LWA_ALPHA);
            }
            Err(_) => {
                let _ = DestroyWindow(hwnd);
                let _ = tx.send(None);
                return;
            }
        }
        let _ = tx.send(Some(hwnd.0 as isize));
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            DispatchMessageW(&msg);
        }
    });
    rx.recv_timeout(Duration::from_secs(2)).ok().flatten()
}

pub fn destroy(h: isize) {
    if h != 0 {
        unsafe {
            let _ = PostMessageW(Some(HWND(h as _)), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }
}

/// Put the glass window at a screen rect (physical px), right below `above`
/// in the z-order, and show it.
pub fn place(h: isize, above: Option<HWND>, x: i32, y: i32, w: i32, hgt: i32) {
    unsafe {
        let _ = SetWindowPos(HWND(h as _), above, x, y, w, hgt, SWP_NOACTIVATE | SWP_SHOWWINDOW);
    }
}

pub fn show(h: isize, visible: bool) {
    if h != 0 {
        unsafe {
            let _ = ShowWindow(HWND(h as _), if visible { SW_SHOWNOACTIVATE } else { SW_HIDE });
        }
    }
}

pub fn clip(h: isize, c: Clip) {
    if h != 0 {
        unsafe {
            let _ = SendMessageW(HWND(h as _), WM_GLASS_CLIP, None, Some(LPARAM(&c as *const Clip as isize)));
        }
    }
}

pub fn tint(h: isize, argb: u32) {
    if h != 0 {
        unsafe {
            let _ = PostMessageW(Some(HWND(h as _)), WM_GLASS_TINT, WPARAM(argb as usize), LPARAM(0));
        }
    }
}

/// Extra blur, 0..1 (Settings' slider).
pub fn blur(h: isize, amount: f64) {
    if h != 0 {
        unsafe {
            let _ = PostMessageW(Some(HWND(h as _)), WM_GLASS_BLUR, WPARAM((amount.clamp(0.0, 1.0) * 1000.0) as usize), LPARAM(0));
        }
    }
}
