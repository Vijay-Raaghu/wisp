//! File index for launcher file search (`f:`).
//!
//! - Off until the first `f:` search. Then the user's own folders are scanned
//!   once on a low-priority thread and the index is saved to disk.
//! - Kept current by one ReadDirectoryChangesW watcher per folder: each is a
//!   thread blocked in the kernel, so idle cost is zero. No polling.
//! - On later starts the saved index is loaded and one low-priority rescan
//!   runs after a delay, to catch changes made while Wisp was closed.
//! - Skips junk (node_modules, .git, hidden/system items) and folder links
//!   (symlinks/junctions). OneDrive cloud files are kept: they are reparse
//!   points too, but not links.

use std::fs;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use windows::core::HSTRING;
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::Storage::FileSystem::{
    CreateFileW, ReadDirectoryChangesW, FILE_FLAG_BACKUP_SEMANTICS, FILE_LIST_DIRECTORY,
    FILE_NOTIFY_CHANGE_DIR_NAME, FILE_NOTIFY_CHANGE_FILE_NAME, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN};

const MAX_ENTRIES: usize = 300_000;
const STARTUP_RESCAN_DELAY: Duration = Duration::from_secs(120);
const SKIP: &[&str] = &[
    "node_modules", "$recycle.bin", "__pycache__", "appdata", "target", "venv", "site-packages",
    "bower_components", ".git", ".svn", ".cache",
];
const HIDDEN: u32 = 0x2;
const SYSTEM: u32 = 0x4;

// state: 0 = off, 1 = building, 2 = ready
static STATE: AtomicU8 = AtomicU8::new(0);
static INDEX: Mutex<Vec<Entry>> = Mutex::new(Vec::new());
static APP: OnceLock<AppHandle> = OnceLock::new();
static DIRTY: AtomicU8 = AtomicU8::new(0);

struct Entry {
    path: String,
    name_lc: String,
    dir: bool,
}

impl Entry {
    fn new(path: String, dir: bool) -> Self {
        let name_lc = path.rsplit('\\').next().unwrap_or("").to_lowercase();
        Entry { path, name_lc, dir }
    }
}

fn roots() -> Vec<PathBuf> {
    let Some(app) = APP.get() else { return vec![] };
    let p = app.path();
    [p.desktop_dir(), p.document_dir(), p.download_dir(), p.picture_dir(), p.audio_dir(), p.video_dir()]
        .into_iter()
        .flatten()
        .filter(|d| d.is_dir())
        .collect()
}

fn index_file() -> Option<PathBuf> {
    APP.get()?.path().app_local_data_dir().ok().map(|d| d.join("file-index.txt"))
}

fn skip_name(name: &str) -> bool {
    name.starts_with('.') || SKIP.contains(&name.to_lowercase().as_str())
}

/// Walk one folder tree (no symlinks / junctions, no hidden or system items).
fn scan(root: &Path, out: &mut Vec<Entry>) {
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            if out.len() >= MAX_ENTRIES {
                return;
            }
            let name = e.file_name().to_string_lossy().to_string();
            if skip_name(&name) {
                continue;
            }
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_symlink() {
                continue; // symlinks and junctions (loops, duplicates)
            }
            let Ok(meta) = e.metadata() else { continue };
            if meta.file_attributes() & (HIDDEN | SYSTEM) != 0 {
                continue;
            }
            let path = e.path();
            if meta.is_dir() {
                stack.push(path.clone());
            }
            out.push(Entry::new(path.to_string_lossy().to_string(), meta.is_dir()));
        }
    }
}

fn low_priority() {
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN);
    }
}

fn rebuild() {
    let mut fresh = Vec::new();
    for r in roots() {
        scan(&r, &mut fresh);
    }
    *INDEX.lock().unwrap() = fresh;
    save();
    STATE.store(2, Ordering::SeqCst);
    if let Some(app) = APP.get() {
        let _ = app.emit("files-ready", ());
    }
}

fn save() {
    let Some(file) = index_file() else { return };
    let idx = INDEX.lock().unwrap();
    let mut s = String::with_capacity(idx.len() * 80);
    for e in idx.iter() {
        s.push(if e.dir { 'd' } else { 'f' });
        s.push('|');
        s.push_str(&e.path);
        s.push('\n');
    }
    drop(idx);
    if let Some(d) = file.parent() {
        let _ = fs::create_dir_all(d);
    }
    let tmp = file.with_extension("tmp");
    if fs::write(&tmp, s).is_ok() {
        let _ = fs::rename(tmp, file);
    }
    DIRTY.store(0, Ordering::SeqCst);
}

/// Save on exit if watchers changed anything since the last save.
pub fn save_if_dirty() {
    if DIRTY.load(Ordering::SeqCst) != 0 {
        save();
    }
}

/// At startup: if file search was used before, load the saved index, start
/// the watchers, and schedule one low-priority rescan.
pub fn init(app: &AppHandle) {
    let _ = APP.set(app.clone());
    let Some(file) = index_file() else { return };
    let Ok(text) = fs::read_to_string(&file) else { return };
    let loaded: Vec<Entry> = text
        .lines()
        .filter_map(|l| l.split_once('|').map(|(k, p)| Entry::new(p.to_string(), k == "d")))
        .collect();
    *INDEX.lock().unwrap() = loaded;
    STATE.store(2, Ordering::SeqCst);
    start_watchers();
    std::thread::spawn(|| {
        std::thread::sleep(STARTUP_RESCAN_DELAY);
        low_priority();
        rebuild();
    });
}

fn enable() {
    if STATE.compare_exchange(0, 1, Ordering::SeqCst, Ordering::SeqCst).is_err() {
        return;
    }
    std::thread::spawn(|| {
        low_priority();
        rebuild();
        start_watchers();
    });
}

// ---------- watchers ----------

fn start_watchers() {
    for root in roots() {
        std::thread::spawn(move || watch(root));
    }
}

fn add_path(path: &str) {
    let p = Path::new(path);
    let Ok(meta) = fs::symlink_metadata(p) else { return };
    if meta.file_type().is_symlink() || meta.file_attributes() & (HIDDEN | SYSTEM) != 0 {
        return;
    }
    let mut new = vec![Entry::new(path.to_string(), meta.is_dir())];
    if meta.is_dir() {
        scan(p, &mut new); // a folder moved in brings its contents
    }
    let mut idx = INDEX.lock().unwrap();
    idx.retain(|e| !e.path.eq_ignore_ascii_case(path));
    if idx.len() + new.len() <= MAX_ENTRIES {
        idx.extend(new);
    }
}

fn remove_path(path: &str) {
    let lc = path.to_lowercase();
    let child = format!("{lc}\\");
    INDEX.lock().unwrap().retain(|e| {
        let p = e.path.to_lowercase();
        p != lc && !p.starts_with(&child)
    });
}

fn watch(root: PathBuf) {
    unsafe {
        let Ok(h) = CreateFileW(
            &HSTRING::from(root.as_os_str()),
            FILE_LIST_DIRECTORY.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS,
            None,
        ) else {
            return;
        };
        let mut buf = vec![0u32; 16 * 1024]; // 64 KB, DWORD aligned
        loop {
            let mut got = 0u32;
            let ok = ReadDirectoryChangesW(
                h,
                buf.as_mut_ptr() as *mut _,
                (buf.len() * 4) as u32,
                true,
                FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_DIR_NAME,
                Some(&mut got),
                None,
                None,
            );
            if ok.is_err() {
                break;
            }
            if got == 0 {
                // Too many changes at once: rescan this folder.
                let mut fresh = Vec::new();
                scan(&root, &mut fresh);
                let prefix = format!("{}\\", root.to_string_lossy().to_lowercase());
                let mut idx = INDEX.lock().unwrap();
                idx.retain(|e| !e.path.to_lowercase().starts_with(&prefix));
                idx.extend(fresh);
            } else {
                apply_changes(&root, &buf, got as usize);
            }
            DIRTY.store(1, Ordering::SeqCst);
        }
        let _ = CloseHandle(h);
    }
}

/// Walk the FILE_NOTIFY_INFORMATION chain.
fn apply_changes(root: &Path, buf: &[u32], len: usize) {
    let bytes = unsafe { std::slice::from_raw_parts(buf.as_ptr() as *const u8, len) };
    let mut off = 0usize;
    loop {
        if off + 12 > bytes.len() {
            break;
        }
        let rd = |o: usize| u32::from_le_bytes([bytes[o], bytes[o + 1], bytes[o + 2], bytes[o + 3]]);
        let next = rd(off) as usize;
        let action = rd(off + 4);
        let nlen = rd(off + 8) as usize;
        let start = off + 12;
        if start + nlen > bytes.len() {
            break;
        }
        let name: Vec<u16> = bytes[start..start + nlen]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        let rel = String::from_utf16_lossy(&name);
        if !rel.split('\\').any(skip_name) {
            let full = format!("{}\\{}", root.to_string_lossy(), rel);
            match action {
                1 | 5 => add_path(&full),    // added, renamed (new name)
                2 | 4 => remove_path(&full), // removed, renamed (old name)
                _ => {}
            }
        }
        if next == 0 {
            break;
        }
        off += next;
    }
}

// ---------- search ----------

#[derive(Serialize)]
pub struct Hit {
    path: String,
    name: String,
    dir: bool,
}

#[derive(Serialize)]
pub struct FilesResult {
    state: &'static str,
    count: usize,
    hits: Vec<Hit>,
}

fn score(q: &str, name: &str) -> Option<i32> {
    if name == q {
        return Some(1000);
    }
    if name.starts_with(q) {
        return Some(900 - name.len().min(100) as i32);
    }
    if name
        .split(|c: char| c == ' ' || c == '-' || c == '_' || c == '.' || c == '(')
        .any(|w| w.starts_with(q))
    {
        return Some(750 - name.len().min(100) as i32);
    }
    name.find(q).map(|i| 500 - i.min(400) as i32)
}

/// File search. The first call turns the index on (built in the background).
#[tauri::command]
pub async fn launcher_files(query: String, limit: usize) -> FilesResult {
    match STATE.load(Ordering::SeqCst) {
        0 => {
            enable();
            return FilesResult { state: "building", count: 0, hits: vec![] };
        }
        1 => return FilesResult { state: "building", count: 0, hits: vec![] },
        _ => {}
    }
    let q = query.trim().to_lowercase();
    let idx = INDEX.lock().unwrap();
    let count = idx.len();
    if q.is_empty() {
        return FilesResult { state: "ready", count, hits: vec![] };
    }
    let mut scored: Vec<(i32, usize)> = idx
        .iter()
        .enumerate()
        .filter_map(|(i, e)| score(&q, &e.name_lc).map(|s| (s - (e.path.matches('\\').count() as i32) * 3, i)))
        .collect();
    scored.sort_unstable_by(|a, b| b.0.cmp(&a.0));
    let hits = scored
        .into_iter()
        .take(limit.min(50))
        .map(|(_, i)| {
            let e = &idx[i];
            Hit {
                path: e.path.clone(),
                name: e.path.rsplit('\\').next().unwrap_or("").to_string(),
                dir: e.dir,
            }
        })
        .collect();
    FilesResult { state: "ready", count, hits }
}

/// Folders covered, for the UI.
#[tauri::command]
pub fn launcher_file_roots() -> Vec<String> {
    roots().into_iter().map(|p| p.to_string_lossy().to_string()).collect()
}
