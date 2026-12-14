//! Now-playing from the Windows media session (the same source as the volume
//! flyout). Event-driven: we subscribe to "current session changed",
//! "media properties changed" and "playback info changed", and push a
//! snapshot to the UI only when something actually changed.

use std::sync::{Mutex, OnceLock};

use base64::{engine::general_purpose::STANDARD, Engine};
use serde::Serialize;
use tauri::{AppHandle, Emitter};
use windows::Foundation::TypedEventHandler;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session,
    GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionMediaProperties as Props,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
};
use windows::Storage::Streams::DataReader;
use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};

const MAX_ART_BYTES: u32 = 3_000_000;

#[derive(Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Media {
    title: String,
    artist: String,
    app: String,
    playing: bool,
    can_prev: bool,
    can_next: bool,
    art: Option<String>,
    /// Track length and where it was at `at_ms` (Unix ms), when the app reports them;
    /// the notch moves the progress bar on from there while playing.
    duration_ms: Option<u64>,
    position_ms: Option<u64>,
    at_ms: u64,
    can_seek: bool,
}

#[derive(Default)]
struct State {
    manager: Option<Manager>,
    session: Option<(Session, i64, i64, i64)>,
    last: Option<Media>,
}

static STATE: OnceLock<Mutex<State>> = OnceLock::new();
static APP: OnceLock<AppHandle> = OnceLock::new();

fn state() -> &'static Mutex<State> {
    STATE.get_or_init(|| Mutex::new(State::default()))
}

pub fn init(app: &AppHandle) {
    let _ = APP.set(app.clone());
    std::thread::spawn(|| {
        unsafe {
            let _ = RoInitialize(RO_INIT_MULTITHREADED);
        }
        let Ok(mgr) = Manager::RequestAsync().and_then(|op| op.join()) else { return };
        let _ = mgr.CurrentSessionChanged(&TypedEventHandler::new(|_, _| {
            rebind();
            Ok(())
        }));
        state().lock().unwrap().manager = Some(mgr);
        rebind();
    });
}

/// Follow whichever app Windows considers the current media session.
fn rebind() {
    let mut st = state().lock().unwrap();
    if let Some((s, a, b, c)) = st.session.take() {
        let _ = s.RemoveMediaPropertiesChanged(a);
        let _ = s.RemovePlaybackInfoChanged(b);
        let _ = s.RemoveTimelinePropertiesChanged(c);
    }
    if let Some(s) = st.manager.as_ref().and_then(|m| m.GetCurrentSession().ok()) {
        let a = s
            .MediaPropertiesChanged(&TypedEventHandler::new(|_, _| {
                refresh(true);
                Ok(())
            }))
            .unwrap_or_default();
        let b = s
            .PlaybackInfoChanged(&TypedEventHandler::new(|_, _| {
                refresh(false);
                Ok(())
            }))
            .unwrap_or_default();
        // Apps report the position when it jumps (seek, new track) and now and then.
        let c = s
            .TimelinePropertiesChanged(&TypedEventHandler::new(|_, _| {
                refresh(false);
                Ok(())
            }))
            .unwrap_or_default();
        st.session = Some((s, a, b, c));
    }
    drop(st);
    refresh(true);
}

/// Rebuild the snapshot; album art is only re-read when the track changes.
fn refresh(with_art: bool) {
    let (session, prev) = {
        let st = state().lock().unwrap();
        (st.session.as_ref().map(|x| x.0.clone()), st.last.clone())
    };
    let media = session.and_then(|s| build(&s, with_art, prev.as_ref()));
    let mut st = state().lock().unwrap();
    if st.last != media {
        st.last = media.clone();
        drop(st);
        if let Some(app) = APP.get() {
            let _ = app.emit("media-changed", media);
        }
    }
}

fn build(s: &Session, with_art: bool, prev: Option<&Media>) -> Option<Media> {
    let props = s.TryGetMediaPropertiesAsync().ok()?.join().ok()?;
    let title = props.Title().ok()?.to_string();
    if title.trim().is_empty() {
        return None;
    }
    let artist = props.Artist().map(|a| a.to_string()).unwrap_or_default();
    let info = s.GetPlaybackInfo().ok()?;
    let playing = info.PlaybackStatus().ok() == Some(Status::Playing);
    let controls = info.Controls().ok();
    let can_prev = controls.as_ref().and_then(|c| c.IsPreviousEnabled().ok()).unwrap_or(false);
    let can_next = controls.as_ref().and_then(|c| c.IsNextEnabled().ok()).unwrap_or(false);
    let app = s.SourceAppUserModelId().map(|a| a.to_string()).unwrap_or_default();
    let same_track = prev.is_some_and(|p| p.title == title && p.artist == artist);
    let art = if with_art || !same_track {
        read_art(&props)
    } else {
        prev.and_then(|p| p.art.clone())
    };
    let can_seek = controls.as_ref().and_then(|c| c.IsPlaybackPositionEnabled().ok()).unwrap_or(false);
    let (duration_ms, position_ms, at_ms) = timeline(s);
    Some(Media { title, artist, app, playing, can_prev, can_next, art, duration_ms, position_ms, at_ms, can_seek })
}

/// TimeSpan / DateTime ticks are 100 ns.
fn timeline(s: &Session) -> (Option<u64>, Option<u64>, u64) {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
    let Ok(t) = s.GetTimelineProperties() else { return (None, None, now) };
    let ms = |ticks: i64| (ticks.max(0) / 10_000) as u64;
    let start = t.StartTime().map(|d| d.Duration).unwrap_or(0);
    let end = t.EndTime().map(|d| d.Duration).unwrap_or(0);
    let pos = t.Position().map(|d| d.Duration).unwrap_or(0);
    if end <= start {
        return (None, None, now); // live streams and apps that don't say
    }
    // When the app last reported it (DateTime ticks since 1601).
    const EPOCH_1601_TO_1970_MS: i64 = 11_644_473_600_000;
    let at = t.LastUpdatedTime().map(|d| d.UniversalTime / 10_000 - EPOCH_1601_TO_1970_MS).unwrap_or(now as i64);
    (Some(ms(end - start)), Some(ms(pos - start)), at.max(0) as u64)
}

fn read_art(props: &Props) -> Option<String> {
    let stream = props.Thumbnail().ok()?.OpenReadAsync().ok()?.join().ok()?;
    let size = stream.Size().ok()? as u32;
    if size == 0 || size > MAX_ART_BYTES {
        return None;
    }
    let reader = DataReader::CreateDataReader(&stream).ok()?;
    let got = reader.LoadAsync(size).ok()?.join().ok()?;
    if got == 0 {
        return None;
    }
    let mut buf = vec![0u8; got as usize];
    reader.ReadBytes(&mut buf).ok()?;
    // Players hand over all sorts of images (some the WebView can't show, some
    // cut short): decode natively and pass on a small PNG, or nothing.
    let (w, h, rgba) = decode_art(&buf)?;
    let png = crate::clipboard::encode_png(w, h, &rgba)?;
    Some(format!("data:image/png;base64,{}", STANDARD.encode(png)))
}

/// Any image format Windows can read -> RGBA, fitted in ART_PX x ART_PX.
fn decode_art(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    use windows::Win32::Graphics::Imaging::*;
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};
    use windows::Win32::UI::Shell::SHCreateMemStream;
    const ART_PX: u32 = 160;
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let f: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let stream = SHCreateMemStream(Some(bytes))?;
        let dec = f.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand).ok()?;
        let frame = dec.GetFrame(0).ok()?;
        let (mut sw, mut sh) = (0u32, 0u32);
        frame.GetSize(&mut sw, &mut sh).ok()?;
        if sw == 0 || sh == 0 {
            return None;
        }
        let k = (ART_PX as f64 / sw.max(sh) as f64).min(1.0);
        let (w, h) = (((sw as f64 * k).round() as u32).max(1), ((sh as f64 * k).round() as u32).max(1));
        let scaler = f.CreateBitmapScaler().ok()?;
        scaler.Initialize(&frame, w, h, WICBitmapInterpolationModeFant).ok()?;
        let conv = f.CreateFormatConverter().ok()?;
        conv.Initialize(&scaler, &GUID_WICPixelFormat32bppRGBA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom).ok()?;
        let mut px = vec![0u8; (w * h * 4) as usize];
        conv.CopyPixels(std::ptr::null(), w * 4, &mut px).ok()?;
        Some((w, h, px))
    }
}

#[tauri::command]
pub fn media_get() -> Option<Media> {
    state().lock().unwrap().last.clone()
}

/// True when some app (browser, Spotify...) has a media session.
pub fn has_session() -> bool {
    state().lock().unwrap().session.is_some()
}

/// Jump to a point in the track (the notch's progress bar).
#[tauri::command]
pub fn media_seek(position_ms: u64) {
    let session = state().lock().unwrap().session.as_ref().map(|x| x.0.clone());
    let Some(s) = session else { return };
    std::thread::spawn(move || {
        let start = s.GetTimelineProperties().and_then(|t| t.StartTime()).map(|d| d.Duration).unwrap_or(0);
        let _ = s.TryChangePlaybackPositionAsync(start + position_ms as i64 * 10_000).and_then(|o| o.join());
    });
}

/// Off the main thread: the WinRT calls wait for their result.
#[tauri::command]
pub fn media_control(action: String) {
    let session = state().lock().unwrap().session.as_ref().map(|x| x.0.clone());
    let Some(s) = session else { return };
    std::thread::spawn(move || {
        let op = match action.as_str() {
            "toggle" => s.TryTogglePlayPauseAsync(),
            "play" => s.TryPlayAsync(),
            "pause" => s.TryPauseAsync(),
            "next" => s.TrySkipNextAsync(),
            "prev" => s.TrySkipPreviousAsync(),
            _ => return,
        };
        let _ = op.and_then(|o| o.join());
    });
}
