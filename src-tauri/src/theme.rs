//! "Match wallpaper": a theme preset (for the taskbar and the notch) whose
//! colour comes from the current wallpaper.
//!
//! - Normal wallpaper: Windows keeps a copy of the current image
//!   (%APPDATA%\Microsoft\Windows\Themes\TranscodedWallpaper); it's decoded
//!   once to 24 x 24 (WIC) when the wallpaper changes (WM_SETTINGCHANGE).
//! - Wisp's live wallpaper: its player samples one frame and reports it.
//! The colour leans toward the most colourful pixels; a bright wallpaper
//! gives light glass, a dark one dark glass. Nothing runs while idle.

use std::sync::Mutex;

use serde::Serialize;

use crate::settings;

const KEY: &str = "wallpaperLook";

#[derive(Clone, Copy, Serialize, serde::Deserialize, PartialEq, Debug)]
pub struct Look {
    /// 0xrrggbb
    pub tint: u32,
    pub alpha: f64,
    pub light: bool,
}

impl Default for Look {
    fn default() -> Self {
        Look { tint: 0x1c1c1e, alpha: 0.45, light: false }
    }
}

static LOOK: Mutex<Option<Look>> = Mutex::new(None);

/// The look taken from the current wallpaper (last known one at startup).
pub fn wallpaper_look() -> Look {
    let mut l = LOOK.lock().unwrap();
    if l.is_none() {
        *l = settings::load().get(KEY).and_then(|v| serde_json::from_value(v.clone()).ok());
    }
    l.unwrap_or_default()
}

/// RGB pixels -> a look.
pub fn pick(rgb: &[u8]) -> Look {
    let (mut sr, mut sg, mut sb, mut sw, mut lum, mut n) = (0f64, 0f64, 0f64, 0f64, 0f64, 0f64);
    for p in rgb.chunks_exact(3) {
        let (r, g, b) = (p[0] as f64 / 255.0, p[1] as f64 / 255.0, p[2] as f64 / 255.0);
        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        let sat = if max > 0.0 { (max - min) / max } else { 0.0 };
        // Colourful, not-too-dark pixels count most: that's the colour people see.
        let w = 0.15 + sat * sat * 2.0 * (0.3 + max);
        sr += r * w;
        sg += g * w;
        sb += b * w;
        sw += w;
        lum += 0.2126 * r + 0.7152 * g + 0.0722 * b;
        n += 1.0;
    }
    if n == 0.0 {
        return Look::default();
    }
    let (r, g, b) = (sr / sw, sg / sw, sb / sw);
    let light = lum / n > 0.6;
    // Light glass: the colour washed toward white; dark glass: toward black.
    let (toward, k, alpha) = if light { (1.0, 0.55, 0.35) } else { (0.0, 0.5, 0.45) };
    let mix = |c: f64| ((c + (toward - c) * k) * 255.0).round().clamp(0.0, 255.0) as u32;
    Look { tint: (mix(r) << 16) | (mix(g) << 8) | mix(b), alpha, light }
}

/// A new look: remember it and retheme whatever uses "Match wallpaper".
fn set(look: Look) {
    {
        let mut l = LOOK.lock().unwrap();
        if *l == Some(look) {
            return;
        }
        *l = Some(look);
    }
    settings::set(KEY, serde_json::to_value(look).unwrap_or_default());
    if crate::dock::options().theme.preset == "wallpaper" {
        let _ = crate::dock::apply();
        crate::wdock::retint();
    }
    crate::notch::retheme();
}

/// The normal wallpaper changed (or at startup): read Windows' copy of it.
/// Skipped while Wisp's live wallpaper is on (its player reports instead).
pub fn refresh_from_windows() {
    if crate::wallpaper::live_on() {
        return;
    }
    std::thread::spawn(|| {
        if let Some(px) = read_transcoded() {
            set(pick(&px));
        }
    });
}

fn read_transcoded() -> Option<Vec<u8>> {
    use windows::core::HSTRING;
    use windows::Win32::Foundation::GENERIC_READ;
    use windows::Win32::Graphics::Imaging::*;
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};
    const SIDE: u32 = 24;
    let path = std::path::PathBuf::from(std::env::var_os("APPDATA")?).join(r"Microsoft\Windows\Themes\TranscodedWallpaper");
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let f: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let dec = f
            .CreateDecoderFromFilename(&HSTRING::from(path.as_os_str()), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)
            .ok()?;
        let frame = dec.GetFrame(0).ok()?;
        let scaler = f.CreateBitmapScaler().ok()?;
        scaler.Initialize(&frame, SIDE, SIDE, WICBitmapInterpolationModeFant).ok()?;
        let conv = f.CreateFormatConverter().ok()?;
        conv.Initialize(&scaler, &GUID_WICPixelFormat24bppRGB, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)
            .ok()?;
        let mut buf = vec![0u8; (SIDE * SIDE * 3) as usize];
        conv.CopyPixels(std::ptr::null(), SIDE * 3, &mut buf).ok()?;
        Some(buf)
    }
}

/// Wisp's live wallpaper player: RGB pixels of one small frame.
#[tauri::command]
pub fn theme_wall_pixels(rgb: Vec<u8>) {
    if rgb.len() >= 3 {
        set(pick(&rgb));
    }
}

/// The look itself (Settings previews "Match wallpaper" with it).
#[tauri::command]
pub fn theme_wallpaper_look() -> Look {
    wallpaper_look()
}
