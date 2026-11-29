//! Notes are plain Markdown files in Documents\Wisp Notes, so they open in any
//! editor and survive uninstalling Wisp. Deleting moves a note to the Recycle Bin.

use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;
use tauri::{AppHandle, Manager};
use tauri_plugin_opener::OpenerExt;
use windows::core::PCWSTR;
use windows::Win32::UI::Shell::{
    SHFileOperationW, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FO_DELETE,
    SHFILEOPSTRUCTW,
};

#[derive(Serialize)]
pub struct NoteMeta {
    id: String,
    title: String,
    modified: u64,
}

fn dir(app: &AppHandle) -> Result<PathBuf, String> {
    let d = app.path().document_dir().map_err(|e| e.to_string())?.join("Wisp Notes");
    fs::create_dir_all(&d).map_err(|e| e.to_string())?;
    Ok(d)
}

/// Ids are file names without `.md`; only allow safe characters (no paths).
fn path(app: &AppHandle, id: &str) -> Result<PathBuf, String> {
    let ok = !id.is_empty()
        && id.len() <= 100
        && id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ' '));
    if !ok {
        return Err("bad note id".into());
    }
    Ok(dir(app)?.join(format!("{id}.md")))
}

fn title_of(text: &str) -> String {
    let line = text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    let t: String = line.trim_start_matches('#').trim().chars().take(60).collect();
    if t.is_empty() { "Untitled".into() } else { t }
}

#[tauri::command]
pub fn notes_list(app: AppHandle) -> Result<Vec<NoteMeta>, String> {
    let mut out = Vec::new();
    for e in fs::read_dir(dir(&app)?).map_err(|e| e.to_string())?.flatten() {
        let p = e.path();
        if p.extension().and_then(|x| x.to_str()) != Some("md") {
            continue;
        }
        let Some(id) = p.file_stem().and_then(|s| s.to_str()).map(String::from) else { continue };
        let modified = e
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let title = title_of(&fs::read_to_string(&p).unwrap_or_default());
        out.push(NoteMeta { id, title, modified });
    }
    out.sort_by(|a, b| b.modified.cmp(&a.modified));
    Ok(out)
}

#[tauri::command]
pub fn notes_read(app: AppHandle, id: String) -> Result<String, String> {
    fs::read_to_string(path(&app, &id)?).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn notes_write(app: AppHandle, id: String, content: String) -> Result<(), String> {
    let p = path(&app, &id)?;
    let tmp = p.with_extension("md.tmp");
    fs::write(&tmp, content).map_err(|e| e.to_string())?;
    fs::rename(tmp, p).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn notes_create(app: AppHandle) -> Result<String, String> {
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let mut n = 0;
    loop {
        let id = if n == 0 { format!("note-{secs}") } else { format!("note-{secs}-{n}") };
        let p = path(&app, &id)?;
        if !p.exists() {
            fs::write(&p, "").map_err(|e| e.to_string())?;
            return Ok(id);
        }
        n += 1;
    }
}

/// Move to the Recycle Bin (undoable), never a hard delete.
#[tauri::command]
pub fn notes_delete(app: AppHandle, id: String) -> Result<(), String> {
    let p = path(&app, &id)?;
    let mut from: Vec<u16> = p.as_os_str().encode_wide_vec();
    from.extend([0, 0]); // double-null terminated list
    let mut op = SHFILEOPSTRUCTW {
        wFunc: FO_DELETE,
        pFrom: PCWSTR(from.as_ptr()),
        fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI).0 as u16,
        ..Default::default()
    };
    let r = unsafe { SHFileOperationW(&mut op) };
    if r != 0 { Err(format!("could not move note to Recycle Bin ({r})")) } else { Ok(()) }
}

#[tauri::command]
pub fn notes_open_folder(app: AppHandle) -> Result<(), String> {
    let d = dir(&app)?;
    app.opener().open_path(d.to_string_lossy(), None::<&str>).map_err(|e| e.to_string())
}

trait WideVec {
    fn encode_wide_vec(&self) -> Vec<u16>;
}
impl WideVec for std::ffi::OsStr {
    fn encode_wide_vec(&self) -> Vec<u16> {
        use std::os::windows::ffi::OsStrExt;
        self.encode_wide().collect()
    }
}
