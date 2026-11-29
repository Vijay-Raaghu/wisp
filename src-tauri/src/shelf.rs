//! File shelf: drop files on the notch to park them, drag them out later.
//! Only paths are stored (in shelf.json); files are never copied or moved.
//! Dragging out offers copy or link only, so the original can't be moved.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_opener::OpenerExt;
use std::ffi::c_void;

use windows::core::{implement, BOOL, HRESULT, HSTRING, PCWSTR};
use windows::Win32::Foundation::{DRAGDROP_S_CANCEL, DRAGDROP_S_DROP, DRAGDROP_S_USEDEFAULTCURSORS, S_OK};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IDataObject, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::Ole::{
    DoDragDrop, IDropSource, IDropSource_Impl, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK,
};
use windows::Win32::System::SystemServices::{MK_LBUTTON, MODIFIERKEYS_FLAGS};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    Common::COMDLG_FILTERSPEC, BHID_DataObject, FileOpenDialog, IFileOpenDialog, ILCreateFromPathW, ILFree, IShellItemArray,
    SHCreateShellItemArrayFromIDLists, FOS_ALLOWMULTISELECT, FOS_FORCEFILESYSTEM, SIGDN_FILESYSPATH,
};

const MAX_ITEMS: usize = 40;

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    path: String,
    name: String,
    is_dir: bool,
    size: u64,
}

static SHELF: OnceLock<Mutex<(Vec<Item>, PathBuf)>> = OnceLock::new();
static APP: OnceLock<AppHandle> = OnceLock::new();

pub fn init(app: &AppHandle) {
    let _ = APP.set(app.clone());
    let file = app
        .path()
        .app_local_data_dir()
        .map(|d| d.join("shelf.json"))
        .unwrap_or_else(|_| PathBuf::from("shelf.json"));
    let items: Vec<Item> = fs::read_to_string(&file)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    let _ = SHELF.set(Mutex::new((items, file)));
}

fn shelf() -> Result<&'static Mutex<(Vec<Item>, PathBuf)>, String> {
    SHELF.get().ok_or_else(|| "shelf not ready".into())
}

fn save(items: &[Item], file: &Path) {
    if let Ok(json) = serde_json::to_string(items) {
        if let Some(dir) = file.parent() {
            let _ = fs::create_dir_all(dir);
        }
        let _ = fs::write(file, json);
    }
}

fn changed() {
    if let Some(app) = APP.get() {
        let _ = app.emit("shelf-changed", ());
    }
}

fn item_for(path: &str) -> Option<Item> {
    let p = Path::new(path);
    let meta = fs::metadata(p).ok()?;
    Some(Item {
        path: path.to_string(),
        name: p.file_name()?.to_string_lossy().to_string(),
        is_dir: meta.is_dir(),
        size: if meta.is_dir() { 0 } else { meta.len() },
    })
}

/// Items whose files still exist (anything moved or deleted is dropped).
#[tauri::command]
pub fn shelf_list() -> Result<Vec<Item>, String> {
    let mut g = shelf()?.lock().unwrap();
    let before = g.0.len();
    g.0.retain(|i| Path::new(&i.path).exists());
    if g.0.len() != before {
        save(&g.0, &g.1);
    }
    Ok(g.0.clone())
}

#[tauri::command]
pub fn shelf_add(paths: Vec<String>) -> Result<(), String> {
    let mut g = shelf()?.lock().unwrap();
    for p in paths {
        if g.0.iter().any(|i| i.path.eq_ignore_ascii_case(&p)) {
            continue;
        }
        if let Some(it) = item_for(&p) {
            g.0.push(it);
        }
    }
    let n = g.0.len();
    if n > MAX_ITEMS {
        g.0.drain(..n - MAX_ITEMS);
    }
    save(&g.0, &g.1);
    drop(g);
    changed();
    Ok(())
}

#[tauri::command]
pub fn shelf_remove(path: String) -> Result<(), String> {
    let mut g = shelf()?.lock().unwrap();
    g.0.retain(|i| i.path != path);
    save(&g.0, &g.1);
    drop(g);
    changed();
    Ok(())
}

#[tauri::command]
pub fn shelf_clear() -> Result<(), String> {
    let mut g = shelf()?.lock().unwrap();
    g.0.clear();
    save(&g.0, &g.1);
    drop(g);
    changed();
    Ok(())
}

#[tauri::command]
pub fn shelf_open(app: AppHandle, path: String) -> Result<(), String> {
    app.opener().open_path(path, None::<&str>).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn shelf_reveal(app: AppHandle, path: String) -> Result<(), String> {
    app.opener().reveal_item_in_dir(path).map_err(|e| e.to_string())
}

// ---------- add with a file picker ----------

/// The standard Windows "Open" dialog (multi-select).
unsafe fn pick_files(title: &str, filters: &[(&str, &str)]) -> Vec<String> {
    unsafe {
        let mut out = Vec::new();
        let Ok(dlg) = CoCreateInstance::<_, IFileOpenDialog>(&FileOpenDialog, None, CLSCTX_INPROC_SERVER) else {
            return out;
        };
        if let Ok(opts) = dlg.GetOptions() {
            let _ = dlg.SetOptions(opts | FOS_ALLOWMULTISELECT | FOS_FORCEFILESYSTEM);
        }
        let _ = dlg.SetTitle(&HSTRING::from(title));
        let names: Vec<(HSTRING, HSTRING)> = filters.iter().map(|(n, s)| (HSTRING::from(*n), HSTRING::from(*s))).collect();
        let specs: Vec<COMDLG_FILTERSPEC> = names
            .iter()
            .map(|(n, s)| COMDLG_FILTERSPEC { pszName: PCWSTR(n.as_ptr()), pszSpec: PCWSTR(s.as_ptr()) })
            .collect();
        if !specs.is_empty() {
            let _ = dlg.SetFileTypes(&specs);
        }
        if dlg.Show(None).is_err() {
            return out; // cancelled
        }
        let Ok(items) = dlg.GetResults() else { return out };
        for i in 0..items.GetCount().unwrap_or(0) {
            if let Ok(path) = items.GetItemAt(i).and_then(|it| it.GetDisplayName(SIGDN_FILESYSPATH)) {
                out.push(path.to_string().unwrap_or_default());
                CoTaskMemFree(Some(path.0 as *const c_void));
            }
        }
        out.into_iter().filter(|p| !p.is_empty()).collect()
    }
}

/// Show the picker on its own STA thread and wait for the choice.
pub fn pick(title: &str, filters: &[(&str, &str)]) -> Vec<String> {
    let title = title.to_string();
    let filters: Vec<(String, String)> = filters.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
    std::thread::spawn(move || unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let f: Vec<(&str, &str)> = filters.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
        let r = pick_files(&title, &f);
        CoUninitialize();
        r
    })
    .join()
    .unwrap_or_default()
}

#[tauri::command]
pub fn shelf_pick() {
    std::thread::spawn(|| {
        let paths = pick("Add to Wisp shelf", &[]);
        if !paths.is_empty() {
            let _ = shelf_add(paths);
        }
    });
}

// ---------- drag out ----------

#[implement(IDropSource)]
struct DropSource;

impl IDropSource_Impl for DropSource_Impl {
    fn QueryContinueDrag(&self, escape: BOOL, keys: MODIFIERKEYS_FLAGS) -> HRESULT {
        if escape.as_bool() {
            DRAGDROP_S_CANCEL
        } else if keys.0 & MK_LBUTTON.0 == 0 {
            DRAGDROP_S_DROP
        } else {
            S_OK
        }
    }
    fn GiveFeedback(&self, _effect: DROPEFFECT) -> HRESULT {
        DRAGDROP_S_USEDEFAULTCURSORS
    }
}

/// The shell's own data object for these files, so every drop target
/// (Explorer, browsers, chat apps) understands it.
unsafe fn data_object(paths: &[String]) -> windows::core::Result<IDataObject> {
    unsafe {
        let pidls: Vec<*mut ITEMIDLIST> = paths
            .iter()
            .map(|p| ILCreateFromPathW(&HSTRING::from(p.as_str())))
            .filter(|p| !p.is_null())
            .collect();
        let consts: Vec<*const ITEMIDLIST> = pidls.iter().map(|p| *p as *const _).collect();
        let arr: windows::core::Result<IShellItemArray> = SHCreateShellItemArrayFromIDLists(&consts);
        let result = arr.and_then(|a| a.BindToHandler(None, &BHID_DataObject));
        for p in pidls {
            ILFree(Some(p));
        }
        result
    }
}

/// Runs on the main thread (OLE is initialised there by the window); DoDragDrop
/// runs its own message loop until the drop or cancel.
#[tauri::command]
pub fn shelf_drag(paths: Vec<String>) -> Result<String, String> {
    let paths: Vec<String> = paths.into_iter().filter(|p| Path::new(p).exists()).collect();
    if paths.is_empty() {
        return Err("nothing to drag".into());
    }
    unsafe {
        let data = data_object(&paths).map_err(|e| e.to_string())?;
        let source: IDropSource = DropSource.into();
        let mut effect = DROPEFFECT(0);
        let hr = DoDragDrop(&data, &source, DROPEFFECT_COPY | DROPEFFECT_LINK, &mut effect);
        Ok(if hr == DRAGDROP_S_DROP { "dropped".into() } else { "cancelled".into() })
    }
}
