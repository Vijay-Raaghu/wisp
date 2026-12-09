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
