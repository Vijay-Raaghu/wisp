//! Tray icons in the notch.
//!
//! The taskbar add-on (tap/wisp_tap.cpp) watches the Shell_NotifyIcon
//! messages apps send to the taskbar and relays each one to the watcher
//! window (WM_COPYDATA 'WTRY'). Wisp keeps its own list from them; clicks in
//! the notch go straight to the app the way the Windows tray sends them (the
//! app's callback message with mouse events, NIN_SELECT / WM_CONTEXTMENU), so
//! its real window or menu opens.

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::Mutex;

use base64::{engine::general_purpose::STANDARD, Engine};
use serde::Serialize;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Gdi::{
    DeleteObject, GetDC, GetDIBits, GetObjectW, ReleaseDC, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, HBITMAP,
};
use windows::Win32::UI::WindowsAndMessaging::*;

/// COPYDATASTRUCT.dwData of a relayed tray message.
pub const COPY_TRAY: usize = 0x5754_5259; // 'WTRY'
const NIM_ADD: u32 = 0;
const NIM_MODIFY: u32 = 1;
const NIM_DELETE: u32 = 2;
const NIM_SETVERSION: u32 = 4;
const NIF_MESSAGE: u32 = 0x1;
const NIF_ICON: u32 = 0x2;
const NIF_TIP: u32 = 0x4;
const NIF_STATE: u32 = 0x8;
const NIF_GUID: u32 = 0x20;
const NIS_HIDDEN: u32 = 0x1;
const NIN_SELECT: u32 = WM_USER;

static ICONS: Mutex<Vec<Icon>> = Mutex::new(Vec::new());
/// Converted pictures, by icon handle (animated icons reuse a few handles).
static PICS: Mutex<Option<HashMap<u32, Option<String>>>> = Mutex::new(None);

#[derive(Clone)]
struct Icon {
    key: String,
    hwnd: u32,
    uid: u32,
    callback: u32,
    version: u32,
    tip: String,
    hidden: bool,
    hicon: u32,
}

#[derive(Serialize)]
pub struct TrayIcon {
    key: String,
    tip: String,
    icon: Option<String>,
}

fn u32_at(d: &[u8], off: usize) -> Option<u32> {
    d.get(off..off + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn wstr_at(d: &[u8], off: usize, chars: usize) -> String {
    let Some(b) = d.get(off..(off + chars * 2).min(d.len())) else { return String::new() };
    let w: Vec<u16> = b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|&c| c != 0).collect();
    String::from_utf16_lossy(&w)
}

/// One relayed message: a signature and NIM_* command, then NOTIFYICONDATAW
/// with 32-bit window/icon handles. Returns whether the list changed.
pub fn on_message(d: &[u8]) -> bool {
    const N: usize = 8; // NOTIFYICONDATA starts here
    let (Some(cmd), Some(hwnd), Some(uid), Some(flags)) = (u32_at(d, 4), u32_at(d, N + 4), u32_at(d, N + 8), u32_at(d, N + 12))
    else {
        return false;
    };
    let guid = if flags & NIF_GUID != 0 { d.get(N + 936..N + 952).filter(|g| g.iter().any(|&b| b != 0)) } else { None };
    let key = match guid {
        Some(g) => g.iter().map(|b| format!("{b:02x}")).collect::<String>(),
        None => format!("{hwnd:x}:{uid}"),
    };
    let mut icons = ICONS.lock().unwrap();
    let pos = icons.iter().position(|i| i.key == key);
    match cmd {
        // NIM_ADD for an icon we know = the app re-adding it after "TaskbarCreated".
        NIM_ADD | NIM_MODIFY => {
            let idx = match (pos, cmd) {
                (Some(i), _) => i,
                (None, _) => {
                    icons.push(Icon { key, hwnd, uid, callback: 0, version: 0, tip: String::new(), hidden: false, hicon: 0 });
                    icons.len() - 1
                }
            };
            let icon = &mut icons[idx];
            // Icons known by GUID (WhatsApp...) send later updates without
            // their window; keep the one from NIM_ADD.
            if hwnd != 0 {
                icon.hwnd = hwnd;
                icon.uid = uid;
            }
            if flags & NIF_MESSAGE != 0 {
                icon.callback = u32_at(d, N + 16).unwrap_or(0);
            }
            if flags & NIF_ICON != 0 {
                icon.hicon = u32_at(d, N + 20).unwrap_or(0);
                let mut pics = PICS.lock().unwrap();
                let pics = pics.get_or_insert_with(HashMap::new);
                if pics.len() > 200 {
                    pics.clear(); // keep the cache small
                }
                // Convert now: the app may free the handle later.
                pics.insert(icon.hicon, icon_png(icon.hicon));
            }
            if flags & NIF_TIP != 0 {
                icon.tip = wstr_at(d, N + 24, 128);
            }
            if flags & NIF_STATE != 0 {
                let (state, mask) = (u32_at(d, N + 280).unwrap_or(0), u32_at(d, N + 284).unwrap_or(0));
                if mask & NIS_HIDDEN != 0 {
                    icon.hidden = state & NIS_HIDDEN != 0;
                }
            }
            true
        }
        NIM_DELETE => match pos {
            Some(i) => {
                icons.remove(i);
                true
            }
            None => false,
        },
        NIM_SETVERSION => match pos {
            Some(i) => {
                icons[i].version = u32_at(d, N + 800).unwrap_or(0);
                true
            }
            None => false,
        },
        _ => false, // NIM_SETFOCUS
    }
}

/// An app's HICON as a PNG data URL (straight alpha; old icons use the mask).
fn icon_png(hicon: u32) -> Option<String> {
    unsafe {
        let mut info = ICONINFO::default();
        GetIconInfo(HICON(hicon as usize as *mut c_void), &mut info).ok()?;
        let read = |bmp: HBITMAP| -> Option<(i32, i32, Vec<u8>)> {
            if bmp.is_invalid() {
                return None;
            }
            let mut bm = BITMAP::default();
            if GetObjectW(bmp.into(), size_of::<BITMAP>() as i32, Some(&mut bm as *mut _ as *mut c_void)) == 0 {
                return None;
            }
            let (w, h) = (bm.bmWidth, bm.bmHeight);
            let mut bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h,
                    biPlanes: 1,
                    biBitCount: 32,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut px = vec![0u8; (w * h * 4) as usize];
            let dc = GetDC(None);
            let lines = GetDIBits(dc, bmp, 0, h as u32, Some(px.as_mut_ptr() as *mut c_void), &mut bmi, DIB_RGB_COLORS);
            ReleaseDC(None, dc);
            (lines != 0).then_some((w, h, px))
        };
        let color = read(info.hbmColor);
        let mask = read(info.hbmMask);
        let _ = DeleteObject(info.hbmColor.into());
        let _ = DeleteObject(info.hbmMask.into());
        let (w, h, mut px) = color?;
        let has_alpha = px.chunks_exact(4).any(|p| p[3] != 0);
        for (i, p) in px.chunks_exact_mut(4).enumerate() {
            p.swap(0, 2); // BGRA -> RGBA
            if !has_alpha {
                // No alpha channel: the mask says which pixels are see-through.
                let clear = mask.as_ref().is_some_and(|(_, _, m)| m.get(i * 4).is_some_and(|&v| v != 0));
                p[3] = if clear { 0 } else { 255 };
            }
        }
        let png = crate::clipboard::encode_png(w as u32, h as u32, &px)?;
        Some(format!("data:image/png;base64,{}", STANDARD.encode(png)))
    }
}

/// Visible icons, oldest first. Icons of apps that quit without saying so are dropped.
#[tauri::command]
pub fn notch_tray() -> Vec<TrayIcon> {
    let mut icons = ICONS.lock().unwrap();
    icons.retain(|i| unsafe { IsWindow(Some(HWND(i.hwnd as usize as *mut c_void))) }.as_bool());
    let pics = PICS.lock().unwrap();
    icons
        .iter()
        .filter(|i| !i.hidden)
        .map(|i| TrayIcon {
            key: i.key.clone(),
            tip: i.tip.clone(),
            icon: pics.as_ref().and_then(|p| p.get(&i.hicon).cloned().flatten()),
        })
        .collect()
}

/// Click on a tray icon in the notch. `x`,`y` are screen pixels (where the app
/// should show its menu). button: "left", "right" or "double".
#[tauri::command]
pub fn notch_tray_click(key: String, button: String, x: i32, y: i32) {
    let Some(icon) = ICONS.lock().unwrap().iter().find(|i| i.key == key).cloned() else { return };
    if icon.callback == 0 {
        return;
    }
    let hwnd = HWND(icon.hwnd as usize as *mut c_void);
    unsafe {
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        // Let the app bring its menu or window to the front.
        let _ = AllowSetForegroundWindow(pid);
    }
    let v4 = icon.version >= 4;
    let send = |m: u32| {
        let (wp, lp) = if v4 {
            let xy = ((y as u32 & 0xFFFF) << 16) | (x as u32 & 0xFFFF);
            (WPARAM(xy as usize), LPARAM((((icon.uid & 0xFFFF) << 16) | (m & 0xFFFF)) as isize))
        } else {
            (WPARAM(icon.uid as usize), LPARAM(m as isize))
        };
        unsafe {
            let _ = SendNotifyMessageW(hwnd, icon.callback, wp, lp);
        }
    };
    match button.as_str() {
        "right" => {
            send(WM_RBUTTONDOWN);
            send(WM_RBUTTONUP);
            if v4 {
                send(WM_CONTEXTMENU);
            }
        }
        "double" => {
            send(WM_LBUTTONDBLCLK);
            send(WM_LBUTTONUP);
        }
        _ => {
            send(WM_LBUTTONDOWN);
            send(WM_LBUTTONUP);
            if v4 {
                send(NIN_SELECT);
            }
        }
    }
}
