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
}

#[derive(Default)]
struct State {
    manager: Option<Manager>,
    session: Option<(Session, i64, i64)>,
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
    if let Some((s, a, b)) = st.session.take() {
        let _ = s.RemoveMediaPropertiesChanged(a);
        let _ = s.RemovePlaybackInfoChanged(b);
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
        st.session = Some((s, a, b));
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
    Some(Media { title, artist, app, playing, can_prev, can_next, art })
}

fn read_art(props: &Props) -> Option<String> {
    let stream = props.Thumbnail().ok()?.OpenReadAsync().ok()?.join().ok()?;
    let size = stream.Size().ok()? as u32;
    if size == 0 || size > MAX_ART_BYTES {
        return None;
    }
    let ct = stream.ContentType().map(|c| c.to_string()).unwrap_or_default();
    let reader = DataReader::CreateDataReader(&stream).ok()?;
    reader.LoadAsync(size).ok()?.join().ok()?;
    let mut buf = vec![0u8; size as usize];
    reader.ReadBytes(&mut buf).ok()?;
    let ct = if ct.starts_with("image/") { ct } else { "image/png".into() };
    Some(format!("data:{ct};base64,{}", STANDARD.encode(buf)))
}

#[tauri::command]
pub fn media_get() -> Option<Media> {
    state().lock().unwrap().last.clone()
}

/// True when some app (browser, Spotify...) has a media session.
pub fn has_session() -> bool {
    state().lock().unwrap().session.is_some()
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
