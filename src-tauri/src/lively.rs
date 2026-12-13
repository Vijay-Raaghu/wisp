//! "Lively notch" (Settings -> Notch, off by default): the island reacts to
//! what happens on the PC. Everything here is event-driven; with the switch
//! off nothing is registered.
//! - Volume HUD: Windows' audio endpoint callback on the default speakers.
//! - Audio device changed (headphones / Bluetooth earbuds): a short activity.
//! - Brightness HUD and the unlock greeting come from the watcher
//!   (power-setting and session notifications it already receives).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Mutex, OnceLock};

use tauri::{AppHandle, Emitter};
use windows::core::{implement, PCWSTR};
use windows::Win32::Media::Audio::Endpoints::{IAudioEndpointVolume, IAudioEndpointVolumeCallback, IAudioEndpointVolumeCallback_Impl};
use windows::Win32::Media::Audio::{
    eConsole, eRender, EDataFlow, ERole, IMMDeviceEnumerator, IMMNotificationClient, IMMNotificationClient_Impl, MMDeviceEnumerator,
    AUDIO_VOLUME_NOTIFICATION_DATA, DEVICE_STATE,
};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED};

const KEY: &str = "lively";

static APP: OnceLock<AppHandle> = OnceLock::new();
static ON: AtomicBool = AtomicBool::new(false);
static WORKER: Mutex<Option<Sender<Msg>>> = Mutex::new(None);

enum Msg {
    Rebind,
    Stop,
}

pub fn enabled() -> bool {
    ON.load(Ordering::SeqCst)
}

pub fn init(app: &AppHandle) {
    let _ = APP.set(app.clone());
    let on = crate::settings::load().get(KEY).and_then(|v| v.as_bool()).unwrap_or(false);
    set(on);
}

fn emit(cmd: serde_json::Value) {
    if ON.load(Ordering::SeqCst) {
        if let Some(app) = APP.get() {
            let _ = app.emit_to(crate::notch::LABEL, "notch-command", cmd);
        }
    }
}

/// Watcher: the screen brightness changed (laptops report it as a power setting).
pub fn brightness(percent: u32) {
    emit(serde_json::json!({ "type": "hud", "kind": "brightness", "value": percent.min(100) }));
}

/// Watcher: the PC was unlocked.
pub fn unlocked() {
    emit(serde_json::json!({ "type": "greet" }));
}

fn set(on: bool) {
    ON.store(on, Ordering::SeqCst);
    let mut w = WORKER.lock().unwrap();
    if let Some(tx) = w.take() {
        let _ = tx.send(Msg::Stop);
    }
    if on {
        let (tx, rx) = channel();
        let again = tx.clone();
        std::thread::spawn(move || audio_worker(rx, again));
        *w = Some(tx);
    }
}

#[implement(IAudioEndpointVolumeCallback)]
struct VolumeHud;

impl IAudioEndpointVolumeCallback_Impl for VolumeHud_Impl {
    fn OnNotify(&self, data: *mut AUDIO_VOLUME_NOTIFICATION_DATA) -> windows::core::Result<()> {
        if let Some(d) = unsafe { data.as_ref() } {
            let v = (d.fMasterVolume * 100.0).round() as u32;
            emit(serde_json::json!({ "type": "hud", "kind": "volume", "value": v, "muted": d.bMuted.as_bool() }));
        }
        Ok(())
    }
}

#[implement(IMMNotificationClient)]
struct DeviceWatch {
    tx: Sender<Msg>,
}

impl IMMNotificationClient_Impl for DeviceWatch_Impl {
    fn OnDeviceStateChanged(&self, _id: &PCWSTR, _state: DEVICE_STATE) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnDeviceAdded(&self, _id: &PCWSTR) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnDeviceRemoved(&self, _id: &PCWSTR) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnDefaultDeviceChanged(&self, flow: EDataFlow, role: ERole, _id: &PCWSTR) -> windows::core::Result<()> {
        if flow == eRender && role == eConsole {
            let _ = self.tx.send(Msg::Rebind);
        }
        Ok(())
    }
    fn OnPropertyValueChanged(&self, _id: &PCWSTR, _key: &windows::Win32::Foundation::PROPERTYKEY) -> windows::core::Result<()> {
        Ok(())
    }
}

/// Friendly name of the default speakers ("Headphones (Galaxy Buds)").
unsafe fn device_name(en: &IMMDeviceEnumerator) -> Option<String> {
    use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
    use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
    use windows::Win32::System::Com::STGM_READ;
    unsafe {
        let dev = en.GetDefaultAudioEndpoint(eRender, eConsole).ok()?;
        let store = dev.OpenPropertyStore(STGM_READ).ok()?;
        let v = store.GetValue(&PKEY_Device_FriendlyName).ok()?;
        let p = PropVariantToStringAlloc(&v).ok()?;
        let s = p.to_string().ok();
        windows::Win32::System::Com::CoTaskMemFree(Some(p.0 as *const _));
        s
    }
}

/// The audio thread: volume callback on the current speakers, moved when the
/// default device changes. Blocks on its channel between events.
fn audio_worker(rx: std::sync::mpsc::Receiver<Msg>, tx: Sender<Msg>) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let Ok(en) = CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL) else { return };
        let watch: IMMNotificationClient = DeviceWatch { tx }.into();
        let _ = en.RegisterEndpointNotificationCallback(&watch);
        let hud: IAudioEndpointVolumeCallback = VolumeHud.into();
        let bind = || -> Option<IAudioEndpointVolume> {
            let dev = en.GetDefaultAudioEndpoint(eRender, eConsole).ok()?;
            let vol: IAudioEndpointVolume = dev.Activate(CLSCTX_ALL, None).ok()?;
            vol.RegisterControlChangeNotify(&hud).ok()?;
            Some(vol)
        };
        let mut vol = bind();
        while let Ok(m) = rx.recv() {
            match m {
                Msg::Stop => break,
                Msg::Rebind => {
                    if let Some(v) = vol.take() {
                        let _ = v.UnregisterControlChangeNotify(&hud);
                    }
                    vol = bind();
                    if let Some(name) = device_name(&en) {
                        emit(serde_json::json!({ "type": "activity", "kind": "audio", "text": name }));
                    }
                }
            }
        }
        if let Some(v) = vol {
            let _ = v.UnregisterControlChangeNotify(&hud);
        }
        let _ = en.UnregisterEndpointNotificationCallback(&watch);
    }
}

#[tauri::command]
pub fn lively_get() -> bool {
    enabled()
}

#[tauri::command]
pub fn lively_set(app: AppHandle, on: bool) {
    crate::settings::set(KEY, serde_json::Value::Bool(on));
    set(on);
    let _ = app.emit("lively-changed", on);
}
