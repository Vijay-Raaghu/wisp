//! Wi-Fi and Bluetooth lists for the notch's System tab, so networks and
//! devices are picked right there instead of in a flyout at the far corner.
//! Read only while the list is open; nothing runs in the background.

use serde::Serialize;
use windows::core::{GUID, HSTRING, PCWSTR};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::NetworkManagement::WiFi::*;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Network {
    ssid: String,
    /// 0..100
    signal: u32,
    secure: bool,
    connected: bool,
    /// Windows already has a profile (password) for it.
    saved: bool,
}

/// An open WLAN client handle and the first Wi-Fi adapter, closed on drop.
struct Wlan {
    handle: HANDLE,
    iface: GUID,
}

impl Wlan {
    fn open() -> Result<Self, String> {
        unsafe {
            let (mut ver, mut handle) = (0u32, HANDLE::default());
            if WlanOpenHandle(2, None, &mut ver, &mut handle) != 0 {
                return Err("Wi-Fi isn't available".into());
            }
            let mut list: *mut WLAN_INTERFACE_INFO_LIST = std::ptr::null_mut();
            let iface = if WlanEnumInterfaces(handle, None, &mut list) == 0 && !list.is_null() && (*list).dwNumberOfItems > 0 {
                Some((*list).InterfaceInfo[0].InterfaceGuid)
            } else {
                None
            };
            if !list.is_null() {
                WlanFreeMemory(list as *const _);
            }
            match iface {
                Some(iface) => Ok(Self { handle, iface }),
                None => {
                    WlanCloseHandle(handle, None);
                    Err("no Wi-Fi adapter".into())
                }
            }
        }
    }
}

impl Drop for Wlan {
    fn drop(&mut self) {
        unsafe {
            WlanCloseHandle(self.handle, None);
        }
    }
}

fn ssid_text(s: &DOT11_SSID) -> String {
    String::from_utf8_lossy(&s.ucSSID[..(s.uSSIDLength as usize).min(32)]).into_owned()
}

fn wide(buf: &[u16]) -> String {
    String::from_utf16_lossy(&buf[..buf.iter().position(|&c| c == 0).unwrap_or(buf.len())])
}

/// Networks in range, strongest first; the connected one on top. `scan` asks
/// the adapter to look again (results arrive a few seconds later).
#[tauri::command]
pub async fn wifi_networks(scan: bool) -> Result<Vec<Network>, String> {
    let w = Wlan::open()?;
    unsafe {
        if scan {
            WlanScan(w.handle, &w.iface, None, None, None);
        }
        let mut list: *mut WLAN_AVAILABLE_NETWORK_LIST = std::ptr::null_mut();
        if WlanGetAvailableNetworkList(w.handle, &w.iface, 0, None, &mut list) != 0 || list.is_null() {
            return Err("couldn't read the Wi-Fi networks".into());
        }
        let n = (*list).dwNumberOfItems as usize;
        let items = std::slice::from_raw_parts((*list).Network.as_ptr(), n);
        let mut out: Vec<Network> = Vec::new();
        for it in items {
            let ssid = ssid_text(&it.dot11Ssid);
            if ssid.is_empty() {
                continue; // hidden network
            }
            let connected = it.dwFlags & WLAN_AVAILABLE_NETWORK_CONNECTED != 0;
            let saved = it.dwFlags & WLAN_AVAILABLE_NETWORK_HAS_PROFILE != 0;
            match out.iter_mut().find(|x| x.ssid == ssid) {
                // One entry per name: keep the strongest, and remember "connected"/"saved".
                Some(x) => {
                    x.signal = x.signal.max(it.wlanSignalQuality);
                    x.connected |= connected;
                    x.saved |= saved;
                }
                None => out.push(Network { ssid, signal: it.wlanSignalQuality, secure: it.bSecurityEnabled.as_bool(), connected, saved }),
            }
        }
        WlanFreeMemory(list as *const _);
        out.sort_by(|a, b| b.connected.cmp(&a.connected).then(b.signal.cmp(&a.signal)));
        Ok(out)
    }
}

/// The profile name Windows saved for this network, if any.
fn saved_profile(w: &Wlan, ssid: &str) -> Option<String> {
    unsafe {
        let mut list: *mut WLAN_AVAILABLE_NETWORK_LIST = std::ptr::null_mut();
        if WlanGetAvailableNetworkList(w.handle, &w.iface, 0, None, &mut list) != 0 || list.is_null() {
            return None;
        }
        let items = std::slice::from_raw_parts((*list).Network.as_ptr(), (*list).dwNumberOfItems as usize);
        let name = items
            .iter()
            .find(|it| ssid_text(&it.dot11Ssid) == ssid && it.dwFlags & WLAN_AVAILABLE_NETWORK_HAS_PROFILE != 0)
            .map(|it| wide(&it.strProfileName));
        WlanFreeMemory(list as *const _);
        name.filter(|n| !n.is_empty())
    }
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;")
}

/// A Windows Wi-Fi profile for a new network: open, or WPA2-Personal with the password.
fn profile_xml(ssid: &str, password: Option<&str>) -> String {
    let hex: String = ssid.bytes().map(|b| format!("{b:02X}")).collect();
    let security = match password {
        Some(key) => format!(
            "<authEncryption><authentication>WPA2PSK</authentication><encryption>AES</encryption><useOneX>false</useOneX></authEncryption>\
             <sharedKey><keyType>passPhrase</keyType><protected>false</protected><keyMaterial>{}</keyMaterial></sharedKey>",
            xml_escape(key)
        ),
        None => "<authEncryption><authentication>open</authentication><encryption>none</encryption><useOneX>false</useOneX></authEncryption>".into(),
    };
    format!(
        "<?xml version=\"1.0\"?><WLANProfile xmlns=\"http://www.microsoft.com/networking/WLAN/profile/v1\">\
         <name>{name}</name><SSIDConfig><SSID><hex>{hex}</hex><name>{name}</name></SSID></SSIDConfig>\
         <connectionType>ESS</connectionType><connectionMode>auto</connectionMode>\
         <MSM><security>{security}</security></MSM></WLANProfile>",
        name = xml_escape(ssid)
    )
}

/// Join a network: saved ones directly, new ones with the password typed in
/// the notch (saved as a normal Windows profile, like Windows does).
#[tauri::command]
pub async fn wifi_connect(ssid: String, password: Option<String>) -> Result<(), String> {
    let w = Wlan::open()?;
    let profile = match saved_profile(&w, &ssid) {
        Some(p) => p,
        None => {
            let xml = HSTRING::from(profile_xml(&ssid, password.as_deref().filter(|p| !p.is_empty())));
            let mut reason = 0u32;
            let r = unsafe { WlanSetProfile(w.handle, &w.iface, 0, &xml, PCWSTR::null(), true, None, &mut reason) };
            if r != 0 {
                return Err(format!("couldn't save the network (error {r}, reason {reason})"));
            }
            ssid.clone()
        }
    };
    let name = HSTRING::from(profile);
    let params = WLAN_CONNECTION_PARAMETERS {
        wlanConnectionMode: wlan_connection_mode_profile,
        strProfile: PCWSTR(name.as_ptr()),
        dot11BssType: windows::Win32::NetworkManagement::WiFi::dot11_BSS_type_any,
        ..Default::default()
    };
    match unsafe { WlanConnect(w.handle, &w.iface, &params, None) } {
        0 => Ok(()),
        e => Err(format!("couldn't connect (error {e})")),
    }
}

#[tauri::command]
pub async fn wifi_disconnect() -> Result<(), String> {
    let w = Wlan::open()?;
    match unsafe { WlanDisconnect(w.handle, &w.iface, None) } {
        0 => Ok(()),
        e => Err(format!("couldn't disconnect (error {e})")),
    }
}

// ---------- Bluetooth ----------

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BtDevice {
    name: String,
    connected: bool,
}

/// Paired devices and whether each is connected right now.
#[tauri::command]
pub async fn bt_devices() -> Result<Vec<BtDevice>, String> {
    use windows::Devices::Bluetooth::{BluetoothConnectionStatus, BluetoothDevice};
    use windows::Devices::Enumeration::DeviceInformation;
    std::thread::spawn(|| {
        let selector = BluetoothDevice::GetDeviceSelectorFromPairingState(true).map_err(|e| e.to_string())?;
        let found = DeviceInformation::FindAllAsyncAqsFilter(&selector).and_then(|op| op.join()).map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for i in 0..found.Size().unwrap_or(0) {
            let Ok(info) = found.GetAt(i) else { continue };
            let name = info.Name().map(|n| n.to_string()).unwrap_or_default();
            let connected = info
                .Id()
                .and_then(|id| BluetoothDevice::FromIdAsync(&id))
                .and_then(|op| op.join())
                .and_then(|d| d.ConnectionStatus())
                .is_ok_and(|s| s == BluetoothConnectionStatus::Connected);
            if name.is_empty() {
                continue;
            }
            // Dual-mode devices are listed once per Bluetooth type: show them once.
            match out.iter_mut().find(|d: &&mut BtDevice| d.name == name) {
                Some(d) => d.connected |= connected,
                None => out.push(BtDevice { name, connected }),
            }
        }
        out.sort_by(|a, b| b.connected.cmp(&a.connected).then(a.name.cmp(&b.name)));
        Ok(out)
    })
    .join()
    .map_err(|_| "Bluetooth lookup failed".to_string())?
}
