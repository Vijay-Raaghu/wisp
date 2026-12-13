//! Controls panel in the notch: Wi-Fi, Bluetooth, brightness, volume, mic and
//! power mode. Everything is read when the panel opens and written when you
//! touch a control; nothing runs in the background.

use serde::Serialize;
use windows::core::{BSTR, GUID, HSTRING};
use windows::Devices::Radios::{Radio, RadioKind, RadioState};
use windows::Networking::Connectivity::NetworkInformation;
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{eCapture, eConsole, eRender, EDataFlow, IMMDeviceEnumerator, MMDeviceEnumerator};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoSetProxyBlanket, CoUninitialize, CLSCTX_ALL, CLSCTX_INPROC_SERVER,
    COINIT_MULTITHREADED, EOAC_NONE, RPC_C_AUTHN_LEVEL_CALL, RPC_C_IMP_LEVEL_IMPERSONATE,
};
use windows::Win32::System::Rpc::{RPC_C_AUTHN_WINNT, RPC_C_AUTHZ_NONE};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::System::Wmi::*;

/// Run on a short-lived MTA thread (WinRT waits, WMI and Core Audio are happy there).
fn mta<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    std::thread::spawn(move || unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let r = f();
        CoUninitialize();
        r
    })
    .join()
    .expect("controls thread panicked")
}

#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ControlsState {
    wifi: Option<bool>,
    bluetooth: Option<bool>,
    network: Option<String>,
    brightness: Option<u8>,
    volume: Option<f32>,
    muted: bool,
    mic_muted: Option<bool>,
    /// "efficiency" | "balanced" | "performance"
    power_mode: Option<String>,
}

// ---------- radios ----------

fn radio(kind: RadioKind) -> Option<Radio> {
    let radios = Radio::GetRadiosAsync().ok()?.join().ok()?;
    (0..radios.Size().ok()?).filter_map(|i| radios.GetAt(i).ok()).find(|r| r.Kind().ok() == Some(kind))
}

fn radio_on(kind: RadioKind) -> Option<bool> {
    radio(kind).and_then(|r| r.State().ok()).map(|s| s == RadioState::On)
}

fn network_name() -> Option<String> {
    let p = NetworkInformation::GetInternetConnectionProfile().ok()?;
    let n = p.ProfileName().ok()?.to_string();
    (!n.is_empty()).then_some(n)
}

// ---------- brightness (WMI root\WMI, laptop panels) ----------

unsafe fn wmi() -> Option<IWbemServices> {
    unsafe { wmi_at("ROOT\\WMI") }
}

/// A WMI namespace (COM must be initialised on this thread).
pub(crate) unsafe fn wmi_at(namespace: &str) -> Option<IWbemServices> {
    unsafe {
        let loc: IWbemLocator = CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER).ok()?;
        let svc = loc
            .ConnectServer(&BSTR::from(namespace), &BSTR::new(), &BSTR::new(), &BSTR::new(), 0, &BSTR::new(), None)
            .ok()?;
        CoSetProxyBlanket(&svc, RPC_C_AUTHN_WINNT, RPC_C_AUTHZ_NONE, None, RPC_C_AUTHN_LEVEL_CALL, RPC_C_IMP_LEVEL_IMPERSONATE, None, EOAC_NONE)
            .ok()?;
        Some(svc)
    }
}

pub(crate) unsafe fn first(svc: &IWbemServices, query: &str) -> Option<IWbemClassObject> {
    unsafe {
        let en = svc
            .ExecQuery(&BSTR::from("WQL"), &BSTR::from(query), WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY, None)
            .ok()?;
        let mut objs = [None];
        let mut got = 0u32;
        let _ = en.Next(WBEM_INFINITE, &mut objs, &mut got);
        objs[0].take()
    }
}

unsafe fn get_brightness() -> Option<u8> {
    unsafe {
        let svc = wmi()?;
        let obj = first(&svc, "SELECT CurrentBrightness FROM WmiMonitorBrightness")?;
        let mut v = VARIANT::default();
        obj.Get(&HSTRING::from("CurrentBrightness"), 0, &mut v, None, None).ok()?;
        i32::try_from(&v).ok().map(|b| b.clamp(0, 100) as u8)
    }
}

unsafe fn set_brightness(level: u8) -> Result<(), String> {
    unsafe {
        let svc = wmi().ok_or("WMI unavailable")?;
        let inst = first(&svc, "SELECT * FROM WmiMonitorBrightnessMethods").ok_or("this screen has no brightness control")?;
        let mut path = VARIANT::default();
        inst.Get(&HSTRING::from("__RELPATH"), 0, &mut path, None, None).map_err(|e| format!("path: {e}"))?;
        let path = BSTR::try_from(&path).map_err(|e| format!("path: {e}"))?;
        let mut class = None;
        svc.GetObject(&BSTR::from("WmiMonitorBrightnessMethods"), Default::default(), None, Some(&mut class), None)
            .map_err(|e| format!("class: {e}"))?;
        let mut sig = None;
        class
            .ok_or("class missing")?
            .GetMethod(&HSTRING::from("WmiSetBrightness"), 0, &mut sig, std::ptr::null_mut())
            .map_err(|e| format!("method: {e}"))?;
        let args = sig.ok_or("no method signature")?.SpawnInstance(0).map_err(|e| format!("args: {e}"))?;
        // WMI takes uint32 as VT_I4 and uint8 as VT_UI1.
        args.Put(&HSTRING::from("Timeout"), 0, &VARIANT::from(1i32), 0).map_err(|e| format!("timeout: {e}"))?;
        args.Put(&HSTRING::from("Brightness"), 0, &VARIANT::from(level), 0).map_err(|e| format!("level: {e}"))?;
        svc.ExecMethod(&path, &BSTR::from("WmiSetBrightness"), Default::default(), None, &args, None, None)
            .map_err(|e| format!("set: {e}"))?;
        Ok(())
    }
}

// ---------- speakers and mic (Core Audio) ----------

unsafe fn endpoint(flow: EDataFlow) -> Option<IAudioEndpointVolume> {
    unsafe {
        let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        let dev = en.GetDefaultAudioEndpoint(flow, eConsole).ok()?;
        dev.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None).ok()
    }
}

// ---------- power mode (the Settings > Power "Power mode" overlay) ----------

const EFFICIENCY: GUID = GUID::from_u128(0x961cc777_2547_4f9d_8174_7d86181b8a7a);
const BALANCED: GUID = GUID::zeroed();
const PERFORMANCE: GUID = GUID::from_u128(0xded574b5_45a0_4f42_8737_46345c09c238);

type GetOverlay = unsafe extern "system" fn(*mut GUID) -> u32;
type SetOverlay = unsafe extern "system" fn(GUID) -> u32;

/// powrprof.dll's overlay functions (what the Settings slider uses; not in the SDK headers).
fn powrprof<T>(name: &str) -> Option<T> {
    use windows::core::{PCSTR, w};
    use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};
    unsafe {
        let lib = LoadLibraryExW(w!("powrprof.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
        let cname = std::ffi::CString::new(name).ok()?;
        let f = GetProcAddress(lib, PCSTR(cname.as_ptr() as *const u8))?;
        Some(std::mem::transmute_copy(&f))
    }
}

fn power_mode() -> Option<String> {
    let get: GetOverlay = powrprof("PowerGetEffectiveOverlayScheme")?;
    let mut g = GUID::zeroed();
    if unsafe { get(&mut g) } != 0 {
        return None;
    }
    Some(
        match g {
            EFFICIENCY => "efficiency",
            PERFORMANCE => "performance",
            _ => "balanced",
        }
        .into(),
    )
}

// ---------- commands ----------

#[tauri::command]
pub async fn controls_state() -> ControlsState {
    mta(|| unsafe {
        let (volume, muted) = match endpoint(eRender) {
            Some(ep) => (ep.GetMasterVolumeLevelScalar().ok(), ep.GetMute().map(|m| m.as_bool()).unwrap_or(false)),
            None => (None, false),
        };
        ControlsState {
            wifi: radio_on(RadioKind::WiFi),
            bluetooth: radio_on(RadioKind::Bluetooth),
            network: network_name(),
            brightness: get_brightness(),
            volume,
            muted,
            mic_muted: endpoint(eCapture).and_then(|ep| ep.GetMute().ok()).map(|m| m.as_bool()),
            power_mode: power_mode(),
        }
    })
}

/// Turn Wi-Fi or Bluetooth on/off (same as the Windows toggle).
#[tauri::command]
pub async fn controls_set_radio(kind: String, on: bool) -> Result<(), String> {
    mta(move || {
        let kind = match kind.as_str() {
            "wifi" => RadioKind::WiFi,
            "bluetooth" => RadioKind::Bluetooth,
            _ => return Err("unknown radio".to_string()),
        };
        let _ = Radio::RequestAccessAsync().and_then(|op| op.join());
        let r = radio(kind).ok_or("not available on this PC")?;
        let state = if on { RadioState::On } else { RadioState::Off };
        r.SetStateAsync(state).and_then(|op| op.join()).map_err(|e| e.to_string())?;
        Ok(())
    })
}

#[tauri::command]
pub async fn controls_set_brightness(level: u8) -> Result<(), String> {
    mta(move || unsafe { set_brightness(level.min(100)) })
}

/// Speaker volume 0..1 (moving it also unmutes).
#[tauri::command]
pub async fn controls_set_volume(level: f32) -> Result<(), String> {
    mta(move || unsafe {
        let ep = endpoint(eRender).ok_or("no speakers")?;
        ep.SetMasterVolumeLevelScalar(level.clamp(0.0, 1.0), std::ptr::null()).map_err(|e| e.to_string())?;
        if level > 0.0 {
            let _ = ep.SetMute(false, std::ptr::null());
        }
        Ok(())
    })
}

/// "speakers" or "mic".
#[tauri::command]
pub async fn controls_set_mute(device: String, muted: bool) -> Result<(), String> {
    mta(move || unsafe {
        let flow = if device == "mic" { eCapture } else { eRender };
        let ep = endpoint(flow).ok_or(if device == "mic" { "no microphone" } else { "no speakers" })?;
        ep.SetMute(muted, std::ptr::null()).map_err(|e| e.to_string())
    })
}

#[tauri::command]
pub async fn controls_set_power_mode(mode: String) -> Result<(), String> {
    let g = match mode.as_str() {
        "efficiency" => EFFICIENCY,
        "performance" => PERFORMANCE,
        "balanced" => BALANCED,
        _ => return Err("unknown power mode".into()),
    };
    let set: SetOverlay = powrprof("PowerSetActiveOverlayScheme").ok_or("power modes aren't available here")?;
    match unsafe { set(g) } {
        0 => Ok(()),
        e => Err(format!("couldn't change the power mode ({e})")),
    }
}

/// Windows' own quick settings (Night light, Focus, accessibility…).
#[tauri::command]
pub fn controls_open_quick_settings(app: tauri::AppHandle) {
    use tauri_plugin_opener::OpenerExt;
    let _ = app.opener().open_url("ms-actioncenter:controlcenter/&showFooter=true", None::<&str>);
}

// ---------- system tab extras: hotspot, airplane mode, Bluetooth device, keyboard, energy saver ----------

use windows::Devices::Bluetooth::{BluetoothConnectionStatus, BluetoothDevice};
use windows::Devices::Enumeration::DeviceInformation;
use windows::Networking::NetworkOperators::{NetworkOperatorTetheringManager, TetheringOperationalState};

/// Radios that were on before airplane mode, to switch back on afterwards.
static AIRPLANE_SAVED: std::sync::Mutex<Vec<RadioKind>> = std::sync::Mutex::new(Vec::new());

#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SystemState {
    hotspot: Option<bool>,
    airplane: bool,
    bt_device: Option<String>,
    /// e.g. "ENG" and "IN"
    keyboard: Option<(String, String)>,
    energy_saver: Option<bool>,
}

fn tethering() -> Option<NetworkOperatorTetheringManager> {
    let profile = NetworkInformation::GetInternetConnectionProfile().ok()?;
    NetworkOperatorTetheringManager::CreateFromConnectionProfile(&profile).ok()
}

fn all_radios() -> Vec<Radio> {
    let Ok(Ok(list)) = Radio::GetRadiosAsync().map(|op| op.join()) else { return Vec::new() };
    (0..list.Size().unwrap_or(0)).filter_map(|i| list.GetAt(i).ok()).collect()
}

fn connected_bt_device() -> Option<String> {
    let selector = BluetoothDevice::GetDeviceSelectorFromConnectionStatus(BluetoothConnectionStatus::Connected).ok()?;
    let found = DeviceInformation::FindAllAsyncAqsFilter(&selector).ok()?.join().ok()?;
    let first = found.GetAt(0).ok()?;
    Some(first.Name().ok()?.to_string())
}

/// Language and region of the keyboard layout the foreground app uses ("ENG", "IN").
fn keyboard() -> Option<(String, String)> {
    use windows::Win32::Globalization::{GetLocaleInfoW, LOCALE_SISO3166CTRYNAME, LOCALE_SISO639LANGNAME2};
    use windows::Win32::UI::Input::KeyboardAndMouse::GetKeyboardLayout;
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    unsafe {
        let tid = GetWindowThreadProcessId(GetForegroundWindow(), None);
        let lcid = (GetKeyboardLayout(tid).0 as usize & 0xFFFF) as u32;
        let read = |what| {
            let mut buf = [0u16; 16];
            let n = GetLocaleInfoW(lcid, what, Some(&mut buf)) as usize;
            (n > 1).then(|| String::from_utf16_lossy(&buf[..n - 1]))
        };
        Some((read(LOCALE_SISO639LANGNAME2)?.chars().take(3).collect::<String>().to_uppercase(), read(LOCALE_SISO3166CTRYNAME)?))
    }
}

fn energy_saver() -> Option<bool> {
    use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    let mut ps = SYSTEM_POWER_STATUS::default();
    unsafe { GetSystemPowerStatus(&mut ps) }.ok()?;
    Some(ps.SystemStatusFlag & 1 != 0)
}

#[tauri::command]
pub async fn system_state() -> SystemState {
    mta(|| {
        let radios = all_radios();
        SystemState {
            hotspot: tethering().and_then(|t| t.TetheringOperationalState().ok()).map(|s| s == TetheringOperationalState::On),
            airplane: !radios.is_empty() && radios.iter().all(|r| r.State().ok() != Some(RadioState::On)) && !AIRPLANE_SAVED.lock().unwrap().is_empty(),
            bt_device: connected_bt_device(),
            keyboard: keyboard(),
            energy_saver: energy_saver(),
        }
    })
}

#[tauri::command]
pub async fn system_set_hotspot(on: bool) -> Result<(), String> {
    mta(move || {
        let t = tethering().ok_or("connect to the internet first to share it")?;
        let result = if on { t.StartTetheringAsync() } else { t.StopTetheringAsync() }.and_then(|op| op.join()).map_err(|e| e.to_string())?;
        match result.Status().map_err(|e| e.to_string())?.0 {
            0 => Ok(()),
            code => Err(result.AdditionalErrorMessage().map(|m| m.to_string()).ok().filter(|m| !m.is_empty()).unwrap_or(format!("hotspot error {code}"))),
        }
    })
}

/// Windows has no public airplane-mode switch: turn every radio off, and the
/// ones that were on back on afterwards.
#[tauri::command]
pub async fn system_set_airplane(on: bool) -> Result<(), String> {
    mta(move || {
        let _ = Radio::RequestAccessAsync().and_then(|op| op.join());
        let radios = all_radios();
        if on {
            let mut saved = AIRPLANE_SAVED.lock().unwrap();
            *saved = radios.iter().filter(|r| r.State().ok() == Some(RadioState::On)).filter_map(|r| r.Kind().ok()).collect();
            if saved.is_empty() {
                saved.push(RadioKind::WiFi); // nothing was on: Wi-Fi comes back on afterwards
            }
            for r in &radios {
                let _ = r.SetStateAsync(RadioState::Off).and_then(|op| op.join());
            }
        } else {
            let saved = std::mem::take(&mut *AIRPLANE_SAVED.lock().unwrap());
            for r in radios.iter().filter(|r| r.Kind().is_ok_and(|k| saved.contains(&k))) {
                let _ = r.SetStateAsync(RadioState::On).and_then(|op| op.join());
            }
        }
        Ok(())
    })
}

/// Windows Settings pages and flyouts the tiles open (Night light, Focus, Energy
/// saver have no public switch; the Wi-Fi arrow opens the network list).
#[tauri::command]
pub fn system_open(app: tauri::AppHandle, page: String) -> Result<(), String> {
    use tauri_plugin_opener::OpenerExt;
    let uri = match page.as_str() {
        "networks" => "ms-availablenetworks:",
        "wifisettings" => "ms-settings:network-wifi",
        "bluetooth" => "ms-settings:bluetooth",
        "nightlight" => "ms-settings:nightlight",
        "focus" => "ms-settings:focus",
        "energysaver" => "ms-settings:batterysaver",
        "hotspot" => "ms-settings:network-mobilehotspot",
        "settings" => "ms-settings:",
        "battery" => "ms-settings:batterysaver",
        _ => return Err("unknown page".into()),
    };
    app.opener().open_url(uri, None::<&str>).map_err(|e| e.to_string())
}
