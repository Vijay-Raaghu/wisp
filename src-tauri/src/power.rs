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
