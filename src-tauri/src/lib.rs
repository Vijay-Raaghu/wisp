mod attention;
mod clipboard;
mod controls;
mod dock;
mod files;
mod genie;
mod glass;
mod launcher;
mod lively;
mod log;
mod media;
mod notch;
mod notes;
mod pin;
mod plugins;
mod power;
mod privacy;
mod settings;
mod shelf;
mod startup;
mod taskbar;
mod theme;
mod tools;
mod tray;
mod voice;
mod widgets;
mod wifi;
mod wallpaper;
mod watcher;
mod wdock;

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
        dock::clear();
        taskbar::restore();
        taskbar::apply_autohide(false);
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
            notch::notch_theme,
            notch::notch_set_theme,
            notch::notch_glass,
            notch::notch_away,
            notch::cursor_at,
            notch::notch_hide_maximized,
            notch::notch_set_hide_maximized,
            theme::theme_wall_pixels,
            theme::theme_wallpaper_look,
            power::set_coffee,
            power::power_status,
            widgets::widgets_stats,
            widgets::widgets_extra,
            lively::lively_get,
            lively::lively_set,
            wifi::wifi_networks,
            wifi::wifi_connect,
            wifi::wifi_disconnect,
            wifi::bt_devices,
            controls::controls_state,
            controls::controls_set_radio,
            controls::controls_set_brightness,
            controls::controls_set_volume,
            controls::controls_set_mute,
            controls::controls_set_power_mode,
            controls::controls_open_quick_settings,
            controls::system_state,
            controls::system_set_hotspot,
            controls::system_set_airplane,
            controls::system_open,
            dock::dock_options,
            dock::dock_set_options,
            dock::dock_restart_explorer,
            dock::dock_show_tray,
            wdock::wdock_set_region,
            wdock::wdock_set_glass,
            wdock::wdock_windows,
            wdock::wdock_activate,
            wdock::wdock_close,
            wdock::wdock_start,
            wdock::wdock_taskbar_pins,
            wdock::wdock_slots,
            wdock::wdock_preview_show,
            wdock::wdock_preview_hide,
            tray::notch_tray,
            tray::notch_tray_click,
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
            media::media_seek,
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
            settings::open_welcome,
            settings::close_welcome,
            privacy::privacy_get,
            privacy::privacy_enabled,
            privacy::privacy_set,
            launcher::launcher_paste,
            launcher::launcher_snap,
            wallpaper::wall_state,
            wallpaper::wall_current,
            wallpaper::wall_paused,
            wallpaper::wall_set_options,
            wallpaper::wall_add,
            wallpaper::wall_open_folder,
            wallpaper::wall_library,
            wallpaper::wall_apply,
            wallpaper::wall_restore_original,
            voice::voice_options,
            voice::voice_set_options,
            startup::startup_state,
            startup::startup_set
        ])
        .setup(|app| {
            settings::init(app.handle());
            log::add(concat!("Wisp ", env!("CARGO_PKG_VERSION"), " started, hands off while locked"));
            clipboard::init(app.handle());
            shelf::init(app.handle());
            media::init(app.handle());
            notch::create(app.handle())?;
            launcher::create(app.handle())?;
            files::init(app.handle());
            plugins::init(app.handle());
            lively::init(app.handle());
            privacy::init(app.handle());
            if settings::first_run() {
                settings::welcome(app.handle());
            }
            watcher::start(app.handle().clone());
            wdock::init(app.handle());
            wallpaper::init(app.handle());
            voice::init(app.handle());
            tray(app.handle())?;
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building Wisp")
        .run(|app, event| {
            if let tauri::RunEvent::Exit = event {
                wallpaper::stop(app); // the normal wallpaper shows again
                wdock::shutdown();
                watcher::stop();
                files::save_if_dirty();
            }
        });
}
