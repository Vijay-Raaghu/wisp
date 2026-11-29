mod bar;
mod clipboard;
mod files;
mod launcher;
mod media;
mod notch;
mod notes;
mod plugins;
mod power;
mod qs;
mod settings;
mod shelf;
mod startup;
mod taskbar;
mod tray;
mod tools;
mod voice;
mod wallpaper;
mod watcher;

/// Tray icon: open the launcher (also works if Alt+Space is taken), quit.
fn tray(app: &tauri::AppHandle) -> tauri::Result<()> {
    use tauri::menu::{Menu, MenuItem};
    use tauri::tray::TrayIconBuilder;

    let open = MenuItem::with_id(app, "launcher", "Open launcher", true, None::<&str>)?;
    let prefs = MenuItem::with_id(app, "settings", "Settings…", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit Wisp", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open, &prefs, &quit])?;
    let mut tray = TrayIconBuilder::with_id("wisp")
        .tooltip("Wisp")
        .menu(&menu)
        .on_menu_event(|app, e| {
            if e.id() == "quit" {
                app.exit(0);
            } else if e.id() == "launcher" {
                launcher::toggle(app);
            } else if e.id() == "settings" {
                settings::open(app);
            }
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    Ok(())
}

/// Only one Wisp at a time: a second copy would fight over the hotkey,
/// clipboard listener and notch. The mutex lives as long as the process.
fn already_running() -> bool {
    use windows::core::w;
    use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
    use windows::Win32::System::Threading::CreateMutexW;
    unsafe {
        let _ = CreateMutexW(None, true, w!("Local\\WispSingleInstance"));
        GetLastError() == ERROR_ALREADY_EXISTS
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // Run by the uninstaller: bring the Windows taskbar back and exit.
    if std::env::args().any(|a| a == "--restore-taskbar") {
        taskbar::restore();
        return;
    }
    if already_running() {
        return;
    }
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .invoke_handler(tauri::generate_handler![
            notch::notch_set_region,
            notch::notch_focus,
            power::set_coffee,
            clipboard::clipboard_list,
            clipboard::clipboard_copy,
            clipboard::clipboard_pin,
            clipboard::clipboard_delete,
            clipboard::clipboard_clear,
            notes::notes_list,
            notes::notes_read,
            notes::notes_write,
            notes::notes_create,
            notes::notes_delete,
            notes::notes_open_folder,
            media::media_get,
            media::media_control,
            shelf::shelf_list,
            shelf::shelf_add,
            shelf::shelf_remove,
            shelf::shelf_clear,
            shelf::shelf_open,
            shelf::shelf_reveal,
            shelf::shelf_drag,
            shelf::shelf_pick,
            tools::tool_start,
            tools::tool_copy_text,
            launcher::launcher_hide,
            launcher::launcher_hotkey,
            launcher::launcher_set_hotkey,
            files::launcher_files,
            files::launcher_file_roots,
            launcher::launcher_apps,
            launcher::launcher_open_app,
            launcher::launcher_app_folder,
            launcher::launcher_icons,
            launcher::launcher_windows,
            launcher::launcher_focus_window,
            launcher::launcher_open_uri,
            launcher::launcher_system,
            launcher::launcher_notch,
            plugins::plugins_list,
            plugins::plugins_run,
            plugins::plugins_open_folder,
            settings::open_settings,
            wallpaper::wall_state,
            wallpaper::wall_current,
            wallpaper::wall_set_options,
            wallpaper::wall_add,
            wallpaper::wall_open_folder,
            bar::bar_set_region,
            bar::bar_options,
            bar::bar_set_options,
            bar::bar_set_replace,
            tray::bar_tray,
            tray::bar_tray_click,
            bar::bar_start,
            bar::bar_windows_start,
            bar::bar_windows,
            bar::bar_activate,
            bar::bar_close,
            bar::bar_status,
            bar::bar_volume,
            bar::bar_quick_settings,
            bar::bar_taskbar_pins,
            bar::bar_set_volume,
            bar::bar_preview_show,
            bar::bar_preview_hide,
            qs::qs_state,
            qs::qs_set_radio,
            qs::qs_set_brightness,
            voice::voice_options,
            voice::voice_set_options,
            startup::startup_state,
            startup::startup_set
        ])
        .setup(|app| {
            settings::init(app.handle());
            clipboard::init(app.handle());
            shelf::init(app.handle());
            media::init(app.handle());
            notch::create(app.handle())?;
            launcher::create(app.handle())?;
            files::init(app.handle());
            watcher::start(app.handle().clone());
            wallpaper::init(app.handle());
            bar::init(app.handle());
            voice::init(app.handle());
            tray(app.handle())?;
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building Wisp")
        .run(|app, event| {
            if let tauri::RunEvent::Exit = event {
                wallpaper::stop(app); // the normal wallpaper shows again
                bar::shutdown(); // give the reserved strip back
                watcher::stop();
                files::save_if_dirty();
            }
        });
}
