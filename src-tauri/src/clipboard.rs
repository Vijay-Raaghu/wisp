//! Clipboard history, event-driven: the watcher window is registered with
//! AddClipboardFormatListener and calls `on_update` on WM_CLIPBOARDUPDATE.
//!
//! - Unpinned items live in memory only; their images are PNG files in a cache
//!   folder that is wiped on start. Pinned items are saved to `pinned.json`.
//! - Content that password managers mark as private is skipped.
//! - Nothing leaves the PC.

use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::fs;
use std::hash::{Hash, Hasher};
use std::io::BufReader;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager};
use windows::core::w;
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND};
use windows::Win32::Graphics::Gdi::BITMAPINFOHEADER;
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::Memory::*;
use windows::Win32::System::Ole::{CF_DIB, CF_UNICODETEXT};

const MAX_ITEMS: usize = 60;
const MAX_IMAGES: usize = 15;
const MAX_TEXT_CHARS: usize = 200_000;
const MAX_PIXELS: u64 = 40_000_000;
const PREVIEW_CHARS: usize = 400;
const THUMB_W: u32 = 240;
const THUMB_H: u32 = 96;

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Text,
    Image,
}

#[derive(Clone, Serialize, Deserialize)]
struct Item {
    id: u64,
    kind: Kind,
    text: Option<String>,
    image: Option<String>, // file name in the store folder
    width: u32,
    height: u32,
    pinned: bool,
    hash: u64,
    at: u64,
}

/// What the UI gets: short preview text, small thumbnail.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ItemView {
    id: u64,
    kind: Kind,
    preview: Option<String>,
    chars: usize,
    thumb: Option<String>,
    width: u32,
    height: u32,
    pinned: bool,
}

struct Store {
    items: Vec<Item>, // most recent first
    thumbs: HashMap<u64, String>,
    next_id: u64,
    dir: PathBuf,
}

enum Capture {
    Text(String),
    Image { w: u32, h: u32, rgba: Vec<u8> },
}

static STORE: OnceLock<Mutex<Store>> = OnceLock::new();
static APP: OnceLock<AppHandle> = OnceLock::new();

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn hash_of(c: &Capture) -> u64 {
    let mut h = DefaultHasher::new();
    match c {
        Capture::Text(t) => (0u8, t).hash(&mut h),
        Capture::Image { w, h: ht, rgba } => (1u8, w, ht, rgba).hash(&mut h),
    }
    h.finish()
}

// ---------- setup and persistence ----------

pub fn init(app: &AppHandle) {
    let _ = APP.set(app.clone());
    let Ok(base) = app.path().app_local_data_dir() else { return };
    let dir = base.join("clipboard");
    let _ = fs::create_dir_all(&dir);

    let mut items: Vec<Item> = fs::read_to_string(dir.join("pinned.json"))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    items.retain(|i| i.image.as_ref().is_none_or(|f| dir.join(f).exists()));

    // Wipe images that belonged to unpinned items from the last run.
    let keep: Vec<&String> = items.iter().filter_map(|i| i.image.as_ref()).collect();
    if let Ok(rd) = fs::read_dir(&dir) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if name.ends_with(".png") && !keep.contains(&&name) {
                let _ = fs::remove_file(e.path());
            }
        }
    }

    let mut thumbs = HashMap::new();
    for i in &items {
        if let Some(f) = &i.image {
            if let Some((w, h, rgba)) = decode_png(&dir.join(f)) {
                if let Some(t) = thumb(w, h, &rgba) {
                    thumbs.insert(i.id, t);
                }
            }
        }
    }
    let next_id = items.iter().map(|i| i.id).max().unwrap_or(0) + 1;
    let _ = STORE.set(Mutex::new(Store { items, thumbs, next_id, dir }));
}

fn save_pinned(s: &Store) {
    let pinned: Vec<&Item> = s.items.iter().filter(|i| i.pinned).collect();
    if let Ok(json) = serde_json::to_string(&pinned) {
        let tmp = s.dir.join("pinned.json.tmp");
        if fs::write(&tmp, json).is_ok() {
            let _ = fs::rename(tmp, s.dir.join("pinned.json"));
        }
    }
}

fn remove_at(s: &mut Store, idx: usize) {
    let it = s.items.remove(idx);
    s.thumbs.remove(&it.id);
    if let Some(f) = it.image {
        let _ = fs::remove_file(s.dir.join(f));
    }
}

/// Drop the oldest unpinned items beyond the limits.
fn trim(s: &mut Store) {
    let mut count = 0;
    let mut images = 0;
    let mut i = 0;
    while i < s.items.len() {
        let it = &s.items[i];
        if it.pinned {
            i += 1;
            continue;
        }
        count += 1;
        if it.kind == Kind::Image {
            images += 1;
        }
        if count > MAX_ITEMS || (it.kind == Kind::Image && images > MAX_IMAGES) {
            remove_at(s, i);
        } else {
            i += 1;
        }
    }
}

fn changed() {
    if let Some(app) = APP.get() {
        let _ = app.emit("clipboard-changed", ());
    }
}

// ---------- capture (watcher thread) ----------

pub fn on_update(hwnd: HWND) {
    let Some(store) = STORE.get() else { return };
    let Some(cap) = (unsafe { read_clipboard(hwnd) }) else { return };
    let hash = hash_of(&cap);

    let mut s = store.lock().unwrap();
    if let Some(pos) = s.items.iter().position(|i| i.hash == hash) {
        let it = s.items.remove(pos);
        s.items.insert(0, it);
    } else {
        let id = s.next_id;
        s.next_id += 1;
        let mut item = Item {
            id,
            kind: Kind::Text,
            text: None,
            image: None,
            width: 0,
            height: 0,
            pinned: false,
            hash,
            at: now_ms(),
        };
        match cap {
            Capture::Text(t) => item.text = Some(t),
            Capture::Image { w, h, rgba } => {
                let Some(png) = encode_png(w, h, &rgba) else { return };
                let name = format!("{id}.png");
                if fs::write(s.dir.join(&name), png).is_err() {
                    return;
                }
                if let Some(t) = thumb(w, h, &rgba) {
                    s.thumbs.insert(id, t);
                }
                item.kind = Kind::Image;
                item.image = Some(name);
                item.width = w;
                item.height = h;
            }
        }
        s.items.insert(0, item);
        trim(&mut s);
    }
    drop(s);
    changed();
}

unsafe fn open(hwnd: HWND) -> bool {
    for _ in 0..10 {
        if unsafe { OpenClipboard(Some(hwnd)) }.is_ok() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    false
}

unsafe fn read_clipboard(hwnd: HWND) -> Option<Capture> {
    unsafe {
        if !open(hwnd) {
            return None;
        }
        let r = if excluded() {
            None
        } else if IsClipboardFormatAvailable(CF_UNICODETEXT.0 as u32).is_ok() {
            read_text().map(Capture::Text)
        } else if IsClipboardFormatAvailable(CF_DIB.0 as u32).is_ok() {
            read_dib()
        } else {
            None
        };
        let _ = CloseClipboard();
        r
    }
}

/// Formats apps (password managers etc.) use to opt out of clipboard history.
unsafe fn excluded() -> bool {
    unsafe {
        for name in [w!("ExcludeClipboardContentFromMonitorProcessing"), w!("Clipboard Viewer Ignore")] {
            let f = RegisterClipboardFormatW(name);
            if f != 0 && IsClipboardFormatAvailable(f).is_ok() {
                return true;
            }
        }
        let f = RegisterClipboardFormatW(w!("CanIncludeInClipboardHistory"));
        if f != 0 && IsClipboardFormatAvailable(f).is_ok() {
            if let Ok(h) = GetClipboardData(f) {
                let g = HGLOBAL(h.0);
                let p = GlobalLock(g) as *const u32;
                let no = !p.is_null() && GlobalSize(g) >= 4 && *p == 0;
                let _ = GlobalUnlock(g);
                return no;
            }
        }
        false
    }
}

unsafe fn read_text() -> Option<String> {
    unsafe {
        let h = GetClipboardData(CF_UNICODETEXT.0 as u32).ok()?;
        let g = HGLOBAL(h.0);
        let p = GlobalLock(g) as *const u16;
        if p.is_null() {
            return None;
        }
        let max = GlobalSize(g) / 2;
        let slice = std::slice::from_raw_parts(p, max);
        let len = slice.iter().position(|&c| c == 0).unwrap_or(max);
        let mut text = String::from_utf16_lossy(&slice[..len]);
        let _ = GlobalUnlock(g);
        if text.trim().is_empty() {
            return None;
        }
        if let Some((i, _)) = text.char_indices().nth(MAX_TEXT_CHARS) {
            text.truncate(i);
        }
        Some(text)
    }
}

/// Read CF_DIB (24 or 32 bpp, uncompressed) into top-down RGBA.
unsafe fn read_dib() -> Option<Capture> {
    unsafe {
        let h = GetClipboardData(CF_DIB.0 as u32).ok()?;
        let g = HGLOBAL(h.0);
        let p = GlobalLock(g) as *const u8;
        if p.is_null() {
            return None;
        }
        let size = GlobalSize(g);
        let out = parse_dib(std::slice::from_raw_parts(p, size));
        let _ = GlobalUnlock(g);
        out
    }
}

fn parse_dib(data: &[u8]) -> Option<Capture> {
    if data.len() < size_of::<BITMAPINFOHEADER>() {
        return None;
    }
    let hdr: BITMAPINFOHEADER = unsafe { std::ptr::read_unaligned(data.as_ptr() as *const _) };
    let bpp = hdr.biBitCount as usize;
    let comp = hdr.biCompression;
    if !(bpp == 24 || bpp == 32) || !(comp == 0 || comp == 3) || hdr.biWidth <= 0 || hdr.biHeight == 0 {
        return None;
    }
    let w = hdr.biWidth as usize;
    let h = hdr.biHeight.unsigned_abs() as usize;
    if (w as u64) * (h as u64) > MAX_PIXELS {
        return None;
    }
    let top_down = hdr.biHeight < 0;
    let masks = if comp == 3 && hdr.biSize == 40 { 12 } else { 0 };
    let offset = hdr.biSize as usize + masks + hdr.biClrUsed as usize * 4;
    let stride = (w * bpp).div_ceil(32) * 4;
    if data.len() < offset + stride * h {
        return None;
    }
    let px = &data[offset..];
    let step = bpp / 8;
    let mut rgba = vec![0u8; w * h * 4];
    let mut any_alpha = false;
    for y in 0..h {
        let src_row = if top_down { y } else { h - 1 - y };
        let row = &px[src_row * stride..src_row * stride + w * step];
        for x in 0..w {
            let s = &row[x * step..x * step + step];
            let d = &mut rgba[(y * w + x) * 4..(y * w + x) * 4 + 4];
            d[0] = s[2];
            d[1] = s[1];
            d[2] = s[0];
            d[3] = if step == 4 { s[3] } else { 255 };
            any_alpha |= step == 4 && s[3] != 0;
        }
    }
    // Many apps leave alpha at 0 in 32-bit DIBs; treat that as opaque.
    if bpp == 32 && !any_alpha {
        for a in rgba.iter_mut().skip(3).step_by(4) {
            *a = 255;
        }
    }
    Some(Capture::Image { w: w as u32, h: h as u32, rgba })
}

// ---------- images ----------

pub(crate) fn encode_png(w: u32, h: u32, rgba: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    {
        let mut e = png::Encoder::new(&mut out, w, h);
        e.set_color(png::ColorType::Rgba);
        e.set_depth(png::BitDepth::Eight);
        e.set_compression(png::Compression::Fast);
        let mut wr = e.write_header().ok()?;
        wr.write_image_data(rgba).ok()?;
    }
    Some(out)
}

fn decode_png(path: &PathBuf) -> Option<(u32, u32, Vec<u8>)> {
    let f = fs::File::open(path).ok()?;
    let mut d = png::Decoder::new(BufReader::new(f));
    d.set_transformations(png::Transformations::EXPAND | png::Transformations::ALPHA);
    let mut r = d.read_info().ok()?;
    let mut buf = vec![0; r.output_buffer_size()?];
    let info = r.next_frame(&mut buf).ok()?;
    if info.color_type != png::ColorType::Rgba || info.bit_depth != png::BitDepth::Eight {
        return None;
    }
    buf.truncate(info.buffer_size());
    Some((info.width, info.height, buf))
}

/// Small nearest-neighbour thumbnail as a data URL.
fn thumb(w: u32, h: u32, rgba: &[u8]) -> Option<String> {
    let f = (w as f64 / THUMB_W as f64).max(h as f64 / THUMB_H as f64).max(1.0);
    let tw = ((w as f64 / f).round() as u32).max(1);
    let th = ((h as f64 / f).round() as u32).max(1);
    let mut out = vec![0u8; (tw * th * 4) as usize];
    for y in 0..th {
        let sy = (((y as f64 + 0.5) * f) as u32).min(h - 1);
        for x in 0..tw {
            let sx = (((x as f64 + 0.5) * f) as u32).min(w - 1);
            let s = ((sy * w + sx) * 4) as usize;
            let d = ((y * tw + x) * 4) as usize;
            out[d..d + 4].copy_from_slice(&rgba[s..s + 4]);
        }
    }
    let png = encode_png(tw, th, &out)?;
    Some(format!("data:image/png;base64,{}", STANDARD.encode(png)))
}

// ---------- writing back ----------

unsafe fn put(hwnd: HWND, format: u32, bytes: &[u8]) -> Result<(), String> {
    unsafe {
        let g = GlobalAlloc(GMEM_MOVEABLE, bytes.len()).map_err(|e| e.to_string())?;
        let p = GlobalLock(g) as *mut u8;
        if p.is_null() {
            let _ = GlobalFree(Some(g));
            return Err("lock failed".into());
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
        let _ = GlobalUnlock(g);
        if !open(hwnd) {
            let _ = GlobalFree(Some(g));
            return Err("clipboard is busy".into());
        }
        let _ = EmptyClipboard();
        let r = SetClipboardData(format, Some(HANDLE(g.0)));
        let _ = CloseClipboard();
        if r.is_err() {
            let _ = GlobalFree(Some(g));
            return Err("could not set clipboard".into());
        }
        Ok(()) // the system owns the memory now
    }
}

fn dib_from_rgba(w: u32, h: u32, rgba: &[u8]) -> Vec<u8> {
    let hdr = BITMAPINFOHEADER {
        biSize: 40,
        biWidth: w as i32,
        biHeight: h as i32, // bottom-up, the most compatible layout
        biPlanes: 1,
        biBitCount: 32,
        biCompression: 0,
        biSizeImage: w * h * 4,
        ..Default::default()
    };
    let mut out = Vec::with_capacity(40 + (w * h * 4) as usize);
    let hb = unsafe { std::slice::from_raw_parts(&hdr as *const _ as *const u8, 40) };
    out.extend_from_slice(hb);
    for y in (0..h).rev() {
        for x in 0..w {
            let s = ((y * w + x) * 4) as usize;
            out.extend_from_slice(&[rgba[s + 2], rgba[s + 1], rgba[s], rgba[s + 3]]);
        }
    }
    out
}

/// Put text on the clipboard (history picks it up like any other copy).
pub(crate) fn copy_text(text: &str) -> Result<(), String> {
    let hwnd = crate::watcher::hwnd().ok_or("watcher not ready")?;
    let mut wide: Vec<u16> = text.encode_utf16().collect();
    wide.push(0);
    let bytes = unsafe { std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * 2) };
    unsafe { put(hwnd, CF_UNICODETEXT.0 as u32, bytes) }
}

/// Put an RGBA image on the clipboard as CF_DIB.
pub(crate) fn copy_image(w: u32, h: u32, rgba: &[u8]) -> Result<(), String> {
    let hwnd = crate::watcher::hwnd().ok_or("watcher not ready")?;
    unsafe { put(hwnd, CF_DIB.0 as u32, &dib_from_rgba(w, h, rgba)) }
}

// ---------- commands ----------

fn store() -> Result<&'static Mutex<Store>, String> {
    STORE.get().ok_or_else(|| "clipboard store not ready".to_string())
}

#[tauri::command]
pub fn clipboard_list() -> Result<Vec<ItemView>, String> {
    let s = store()?.lock().unwrap();
    Ok(s.items
        .iter()
        .map(|i| {
            let preview = i.text.as_ref().map(|t| {
                let cut = t.char_indices().nth(PREVIEW_CHARS).map(|(n, _)| n).unwrap_or(t.len());
                t[..cut].to_string()
            });
            ItemView {
                id: i.id,
                kind: i.kind,
                preview,
                chars: i.text.as_ref().map(|t| t.chars().count()).unwrap_or(0),
                thumb: s.thumbs.get(&i.id).cloned(),
                width: i.width,
                height: i.height,
                pinned: i.pinned,
            }
        })
        .collect())
}

#[tauri::command]
pub fn clipboard_copy(id: u64) -> Result<(), String> {
    let (text, image) = {
        let s = store()?.lock().unwrap();
        let it = s.items.iter().find(|i| i.id == id).ok_or("item not found")?;
        (it.text.clone(), it.image.as_ref().map(|f| s.dir.join(f)))
    };
    if let Some(t) = text {
        copy_text(&t)
    } else if let Some(path) = image {
        let (w, h, rgba) = decode_png(&path).ok_or("could not read image")?;
        copy_image(w, h, &rgba)
    } else {
        Err("empty item".into())
    }
}

#[tauri::command]
pub fn clipboard_pin(id: u64, pinned: bool) -> Result<(), String> {
    let mut s = store()?.lock().unwrap();
    if let Some(it) = s.items.iter_mut().find(|i| i.id == id) {
        it.pinned = pinned;
    }
    trim(&mut s);
    save_pinned(&s);
    drop(s);
    changed();
    Ok(())
}

#[tauri::command]
pub fn clipboard_delete(id: u64) -> Result<(), String> {
    let mut s = store()?.lock().unwrap();
    if let Some(pos) = s.items.iter().position(|i| i.id == id) {
        let was_pinned = s.items[pos].pinned;
        remove_at(&mut s, pos);
        if was_pinned {
            save_pinned(&s);
        }
    }
    drop(s);
    changed();
    Ok(())
}

/// Remove everything that is not pinned.
#[tauri::command]
pub fn clipboard_clear() -> Result<(), String> {
    let mut s = store()?.lock().unwrap();
    let mut i = 0;
    while i < s.items.len() {
        if s.items[i].pinned {
            i += 1;
        } else {
            remove_at(&mut s, i);
        }
    }
    drop(s);
    changed();
    Ok(())
}
