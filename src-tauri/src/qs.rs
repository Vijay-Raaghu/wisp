//! Quick settings for the island bar: Wi-Fi / Bluetooth radios, network
//! name, and laptop screen brightness. Only read when the panel opens and
//! written when you move a control; nothing runs in the background.

use serde::Serialize;
use windows::core::{BSTR, HSTRING};
use windows::Devices::Radios::{Radio, RadioKind, RadioState};
use windows::Networking::Connectivity::NetworkInformation;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoSetProxyBlanket, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
    EOAC_NONE, RPC_C_AUTHN_LEVEL_CALL, RPC_C_IMP_LEVEL_IMPERSONATE,
};
use windows::Win32::System::Rpc::{RPC_C_AUTHN_WINNT, RPC_C_AUTHZ_NONE};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::System::Wmi::*;

/// Run on a short-lived MTA thread (WinRT waits and WMI are happiest there).
fn mta<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    std::thread::spawn(move || unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let r = f();
        CoUninitialize();
        r
    })
    .join()
    .expect("quick settings thread panicked")
}

#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct QsState {
    wifi: Option<bool>,
    bluetooth: Option<bool>,
    network: Option<String>,
    brightness: Option<u8>,
}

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
    unsafe {
        let loc: IWbemLocator = CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER).ok()?;
        let svc = loc
            .ConnectServer(&BSTR::from("ROOT\\WMI"), &BSTR::new(), &BSTR::new(), &BSTR::new(), 0, &BSTR::new(), None)
            .ok()?;
        CoSetProxyBlanket(
            &svc,
            RPC_C_AUTHN_WINNT,
            RPC_C_AUTHZ_NONE,
            None,
            RPC_C_AUTHN_LEVEL_CALL,
            RPC_C_IMP_LEVEL_IMPERSONATE,
            None,
            EOAC_NONE,
        )
        .ok()?;
        Some(svc)
    }
}

unsafe fn first(svc: &IWbemServices, query: &str) -> Option<IWbemClassObject> {
    unsafe {
        let en = svc
            .ExecQuery(
                &BSTR::from("WQL"),
                &BSTR::from(query),
                WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
                None,
            )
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

// ---------- commands ----------

#[tauri::command]
pub async fn qs_state() -> QsState {
    mta(|| QsState {
        wifi: radio_on(RadioKind::WiFi),
        bluetooth: radio_on(RadioKind::Bluetooth),
        network: network_name(),
        brightness: unsafe { get_brightness() },
    })
}

/// Turn Wi-Fi or Bluetooth on/off (same as the Windows toggle).
#[tauri::command]
pub async fn qs_set_radio(kind: String, on: bool) -> Result<(), String> {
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
pub async fn qs_set_brightness(level: u8) -> Result<(), String> {
    mta(move || unsafe { set_brightness(level.min(100)) })
}
