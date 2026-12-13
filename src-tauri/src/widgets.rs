//! Widgets panel: CPU, memory and network counters. Nothing is sampled in the
//! background; the panel asks once a second only while it's open and works
//! out the rates from two readings.

use serde::Serialize;
use windows::Win32::Foundation::FILETIME;
use windows::Win32::NetworkManagement::IpHelper::{FreeMibTable, GetIfTable2, MIB_IF_TABLE2};
use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::GetSystemTimes;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Stats {
    /// 100 ns ticks since boot: idle, and idle + busy.
    cpu_idle: u64,
    cpu_total: u64,
    mem_used: u64,
    mem_total: u64,
    /// Bytes received / sent by the physical network adapters since they came up.
    net_in: u64,
    net_out: u64,
}

fn ticks(f: FILETIME) -> u64 {
    (u64::from(f.dwHighDateTime) << 32) | u64::from(f.dwLowDateTime)
}

fn network() -> (u64, u64) {
    let (mut rx, mut tx) = (0u64, 0u64);
    unsafe {
        let mut table: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
        if GetIfTable2(&mut table).is_err() || table.is_null() {
            return (0, 0);
        }
        let t = &*table;
        let rows = std::slice::from_raw_parts(t.Table.as_ptr(), t.NumEntries as usize);
        for r in rows {
            // Real adapters only (bit 0 = HardwareInterface), so filter/virtual layers aren't counted twice.
            let hardware = r.InterfaceAndOperStatusFlags._bitfield & 1 != 0;
            if hardware && r.OperStatus == IfOperStatusUp {
                rx += r.InOctets;
                tx += r.OutOctets;
            }
        }
        FreeMibTable(table as *const _);
    }
    (rx, tx)
}

#[tauri::command]
pub fn widgets_stats() -> Stats {
    let (mut idle, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
    let _ = unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)) };
    let mut mem = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    let _ = unsafe { GlobalMemoryStatusEx(&mut mem) };
    let (net_in, net_out) = network();
    Stats {
        cpu_idle: ticks(idle),
        cpu_total: ticks(kernel) + ticks(user), // kernel time includes idle
        mem_used: mem.ullTotalPhys - mem.ullAvailPhys,
        mem_total: mem.ullTotalPhys,
        net_in,
        net_out,
    }
}

// ---------- storage, battery, temperature (read when the tab opens, then every few seconds while open) ----------

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Drive {
    letter: String,
    label: String,
    free: u64,
    total: u64,
}

#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct BatteryInfo {
    percent: Option<u32>,
    charging: bool,
    /// Minutes left on battery, or to full while charging (estimates).
    minutes_left: Option<u32>,
    minutes_to_full: Option<u32>,
    /// Full charge capacity / design capacity, in %.
    health: Option<u32>,
    cycles: Option<u32>,
    full_mwh: Option<i32>,
    design_mwh: Option<i32>,
}

#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Temps {
    /// GPU (NVIDIA driver's NVML), degrees C.
    gpu: Option<u32>,
    gpu_name: Option<String>,
    /// The laptop's thermal zone, if it reports one, degrees C.
    cpu: Option<f32>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Extra {
    drives: Vec<Drive>,
    battery: BatteryInfo,
    temps: Temps,
}

fn drives() -> Vec<Drive> {
    use windows::core::HSTRING;
    use windows::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW};
    let mut out = Vec::new();
    let mask = unsafe { GetLogicalDrives() };
    for i in 0..26u32 {
        if mask & (1 << i) == 0 {
            continue;
        }
        let letter = format!("{}:", (b'A' + i as u8) as char);
        let root = HSTRING::from(format!("{letter}\\"));
        // 3 = fixed disk, 2 = removable (USB sticks); skip network, CD, RAM disks.
        let kind = unsafe { GetDriveTypeW(&root) };
        if kind != 3 && kind != 2 {
            continue;
        }
        let (mut free, mut total) = (0u64, 0u64);
        if unsafe { GetDiskFreeSpaceExW(&root, Some(&mut free), Some(&mut total), None) }.is_err() || total == 0 {
            continue;
        }
        let mut name = [0u16; 64];
        let _ = unsafe { GetVolumeInformationW(&root, Some(&mut name), None, None, None, None) };
        let n = name.iter().position(|&c| c == 0).unwrap_or(0);
        let label = String::from_utf16_lossy(&name[..n]);
        out.push(Drive { letter, label: if label.is_empty() { "Local Disk".into() } else { label }, free, total });
    }
    out
}

fn wmi_u32(obj: &windows::Win32::System::Wmi::IWbemClassObject, prop: &str) -> Option<u32> {
    use windows::core::HSTRING;
    use windows::Win32::System::Variant::VARIANT;
    let mut v = VARIANT::default();
    unsafe { obj.Get(&HSTRING::from(prop), 0, &mut v, None, None).ok()? };
    if let Ok(x) = i32::try_from(&v) {
        return u32::try_from(x).ok();
    }
    if let Ok(x) = u32::try_from(&v) {
        return Some(x);
    }
    windows::core::BSTR::try_from(&v).ok()?.to_string().trim().parse().ok()
}

fn battery() -> BatteryInfo {
    use windows::Devices::Power::Battery;
    use windows::System::Power::BatteryStatus;
    use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    let mut b = BatteryInfo::default();
    let mut ps = SYSTEM_POWER_STATUS::default();
    if unsafe { GetSystemPowerStatus(&mut ps) }.is_ok() && ps.BatteryFlag & 128 == 0 {
        if ps.BatteryLifePercent <= 100 {
            b.percent = Some(ps.BatteryLifePercent as u32);
        }
        if ps.BatteryLifeTime != u32::MAX && ps.ACLineStatus != 1 {
            b.minutes_left = Some(ps.BatteryLifeTime / 60);
        }
    }
    if let Ok(r) = Battery::AggregateBattery().and_then(|a| a.GetReport()) {
        let get = |x: windows::core::Result<windows::Foundation::IReference<i32>>| x.ok().and_then(|v| v.Value().ok());
        let remaining = get(r.RemainingCapacityInMilliwattHours());
        let full = get(r.FullChargeCapacityInMilliwattHours());
        let design = get(r.DesignCapacityInMilliwattHours());
        let rate = get(r.ChargeRateInMilliwatts());
        b.charging = r.Status().is_ok_and(|s| s == BatteryStatus::Charging);
        b.full_mwh = full;
        b.design_mwh = design;
        if let (Some(f), Some(d)) = (full, design) {
            if d > 0 {
                b.health = Some(((f as f64 / d as f64) * 100.0).round().min(100.0) as u32);
            }
        }
        if let (true, Some(rem), Some(f), Some(rt)) = (b.charging, remaining, full, rate) {
            if rt > 0 && f > rem {
                b.minutes_to_full = Some(((f - rem) as f64 / rt as f64 * 60.0).round() as u32);
            }
        }
        if b.charging {
            b.minutes_left = None;
        }
    }
    b.cycles = unsafe {
        crate::controls::wmi_at("ROOT\\WMI")
            .and_then(|svc| crate::controls::first(&svc, "SELECT CycleCount FROM BatteryCycleCount"))
            .and_then(|o| wmi_u32(&o, "CycleCount"))
            .filter(|&c| c > 0)
    };
    b
}

/// NVIDIA GPU temperature through the driver's own library (no install needed
/// beyond the driver). Other GPUs: None.
fn gpu_temp() -> (Option<u32>, Option<String>) {
    use windows::core::{s, w};
    use windows::Win32::Foundation::FreeLibrary;
    use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};
    type Init = unsafe extern "C" fn() -> i32;
    type Handle = unsafe extern "C" fn(u32, *mut *mut std::ffi::c_void) -> i32;
    type Temp = unsafe extern "C" fn(*mut std::ffi::c_void, u32, *mut u32) -> i32;
    type Name = unsafe extern "C" fn(*mut std::ffi::c_void, *mut u8, u32) -> i32;
    unsafe {
        let Ok(lib) = LoadLibraryExW(w!("nvml.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32) else { return (None, None) };
        let result = (|| {
            let init: Init = std::mem::transmute(GetProcAddress(lib, s!("nvmlInit_v2"))?);
            let handle: Handle = std::mem::transmute(GetProcAddress(lib, s!("nvmlDeviceGetHandleByIndex_v2"))?);
            let temp: Temp = std::mem::transmute(GetProcAddress(lib, s!("nvmlDeviceGetTemperature"))?);
            let shutdown: Init = std::mem::transmute(GetProcAddress(lib, s!("nvmlShutdown"))?);
            if init() != 0 {
                return None;
            }
            let mut dev = std::ptr::null_mut();
            let mut t = 0u32;
            let mut name = None;
            if handle(0, &mut dev) == 0 && temp(dev, 0, &mut t) == 0 {
                if let Some(f) = GetProcAddress(lib, s!("nvmlDeviceGetName")) {
                    let f: Name = std::mem::transmute(f);
                    let mut buf = [0u8; 96];
                    if f(dev, buf.as_mut_ptr(), buf.len() as u32) == 0 {
                        let n = buf.iter().position(|&c| c == 0).unwrap_or(0);
                        name = Some(String::from_utf8_lossy(&buf[..n]).replace("NVIDIA GeForce ", ""));
                    }
                }
                shutdown();
                return Some((t, name));
            }
            shutdown();
            None
        })();
        let _ = FreeLibrary(lib);
        match result {
            Some((t, n)) => (Some(t), n),
            None => (None, None),
        }
    }
}

/// The laptop's own thermal zone (readable without admin on most PCs).
/// Some laptops report a fixed placeholder; anything outside 20-110 C is ignored.
fn cpu_temp() -> Option<f32> {
    unsafe {
        let svc = crate::controls::wmi_at("ROOT\\CIMV2")?;
        let obj = crate::controls::first(&svc, "SELECT HighPrecisionTemperature FROM Win32_PerfFormattedData_Counters_ThermalZoneInformation")?;
        let tenths_k = wmi_u32(&obj, "HighPrecisionTemperature")?;
        let c = tenths_k as f32 / 10.0 - 273.15;
        (20.0..=110.0).contains(&c).then_some((c * 10.0).round() / 10.0)
    }
}

#[tauri::command]
pub async fn widgets_extra() -> Extra {
    crate::launcher::sta(|| {
        let (gpu, gpu_name) = gpu_temp();
        Extra { drives: drives(), battery: battery(), temps: Temps { gpu, gpu_name, cpu: cpu_temp() } }
    })
}
