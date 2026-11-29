mod clipboard;
mod media;
mod notch;
mod notes;
mod power;
mod shelf;
mod tools;
mod watcher;

/// Tray icon with a Quit item: the only way to close Wisp for now.
fn tray(app: &tauri::AppHandle) -> tauri::Result<()> {
    use tauri::menu::{Menu, MenuItem};
    use tauri::tray::TrayIconBuilder;

    let quit = MenuItem::with_id(app, "quit", "Quit Wisp", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&quit])?;
    let mut tray = TrayIconBuilder::with_id("wisp")
        .tooltip("Wisp")
        .menu(&menu)
        .on_menu_event(|app, e| {
            if e.id() == "quit" {
                app.exit(0);
            }
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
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
            tools::tool_copy_text
        ])
        .setup(|app| {
            clipboard::init(app.handle());
            shelf::init(app.handle());
            media::init(app.handle());
            notch::create(app.handle())?;
            watcher::start(app.handle().clone());
            tray(app.handle())?;
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building Wisp")
        .run(|_app, event| {
            if let tauri::RunEvent::Exit = event {
                watcher::stop();
            }
        });
}
