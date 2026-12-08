//! Coffee: keep the PC and display awake. The execution state belongs to the
//! calling thread, so it always runs on the main thread, which lives as long
//! as the app. Windows clears it automatically when the process exits.

use tauri::AppHandle;
use windows::Win32::System::Power::{
    SetThreadExecutionState, ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED,
};

#[tauri::command]
pub fn set_coffee(app: AppHandle, on: bool) -> Result<(), String> {
    app.run_on_main_thread(move || unsafe {
        let flags = if on {
            ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED
        } else {
            ES_CONTINUOUS
        };
        SetThreadExecutionState(flags);
    })
    .map_err(|e| e.to_string())
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    has_battery: bool,
    battery: u8,
    charging: bool,
}

/// Battery level and charger state for the notch (the watcher sends
/// "power-status" when either changes).
#[tauri::command]
pub fn power_status() -> Status {
    use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    let mut ps = SYSTEM_POWER_STATUS::default();
    let _ = unsafe { GetSystemPowerStatus(&mut ps) };
    let has_battery = ps.BatteryFlag != 128 && ps.BatteryFlag != 255 && ps.BatteryLifePercent != 255;
    Status { has_battery, battery: ps.BatteryLifePercent.min(100), charging: ps.ACLineStatus == 1 }
}
