//! Launcher plugins: one folder per extra command in Documents\Wisp Plugins.
//!
//! Each folder has a `plugin.json`:
//!   name         what the launcher shows (required)
//!   keyword      optional; "yt cats" runs it with {query} = "cats"
//!   description  optional second line
//!   icon         optional image file in the folder (png, jpg, svg, ico)
//!   open         a link, file or folder to open, or
//!   run + args   a program to start (relative paths = this folder)
//!   window       true shows the program's console window (default hidden)
//!   output       "notch" shows the first line it prints, "copy" copies it
//!   confirm      true asks for a second Enter first
//! {query} is replaced by what you typed after the keyword, %VARS% are expanded.
//!
//! Nothing is loaded in the background: the list is read when the launcher
//! opens, and a plugin only runs when you pick it.

use std::fs;
use std::io::Read;
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_opener::OpenerExt;
use windows::core::HSTRING;
use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
use windows::Win32::System::Environment::ExpandEnvironmentStringsW;
use windows::Win32::System::Threading::WaitForSingleObject;

const FOLDER: &str = "Wisp Plugins";
const MANIFEST: &str = "plugin.json";
const MAX_ICON: u64 = 256 * 1024;
const MAX_PLUGINS: usize = 200;
/// A command whose output we wait for is stopped after this long.
const OUTPUT_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_OUTPUT: usize = 200;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct Manifest {
    name: String,
    keyword: Option<String>,
    description: Option<String>,
    icon: Option<String>,
    open: Option<String>,
    run: Option<String>,
    args: Vec<String>,
    window: bool,
    output: Option<String>,
    confirm: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginInfo {
    id: String,
    name: String,
    keyword: Option<String>,
    description: Option<String>,
    icon: Option<String>,
    takes_query: bool,
    confirm: bool,
    /// Set when plugin.json can't be used; the launcher shows it so it can be fixed.
    error: Option<String>,
}

fn root(app: &AppHandle) -> Result<PathBuf, String> {
    Ok(app.path().document_dir().map_err(|e| e.to_string())?.join(FOLDER))
}

/// Folder names only: no slashes, no "..".
fn plugin_dir(app: &AppHandle, id: &str) -> Result<PathBuf, String> {
    if id.is_empty() || id.contains(['\\', '/', ':']) || id.contains("..") {
        return Err("bad plugin id".into());
    }
    Ok(root(app)?.join(id))
}

fn read_manifest(dir: &Path) -> Result<Manifest, String> {
    let text = fs::read_to_string(dir.join(MANIFEST)).map_err(|_| format!("no {MANIFEST}"))?;
    let m: Manifest = serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| format!("{MANIFEST}: {e}"))?;
    if m.name.trim().is_empty() {
        return Err("\"name\" is missing".into());
    }
    match (&m.open, &m.run) {
        (None, None) => return Err("needs \"open\" or \"run\"".into()),
        (Some(_), Some(_)) => return Err("use \"open\" or \"run\", not both".into()),
        _ => {}
    }
    if let Some(o) = &m.output {
        if o != "notch" && o != "copy" {
            return Err("\"output\" must be \"notch\" or \"copy\"".into());
        }
        if m.run.is_none() {
            return Err("\"output\" only works with \"run\"".into());
        }
    }
    if m.keyword.as_deref().is_some_and(|k| k.trim().is_empty() || k.contains(char::is_whitespace)) {
        return Err("\"keyword\" must be one word".into());
    }
    Ok(m)
}

fn icon_data(dir: &Path, file: &str) -> Option<String> {
    let p = dir.join(file);
    // Must stay inside the plugin's folder.
    if !p.canonicalize().ok()?.starts_with(dir.canonicalize().ok()?) {
        return None;
    }
    if fs::metadata(&p).ok()?.len() > MAX_ICON {
        return None;
    }
    let mime = match p.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "svg" => "image/svg+xml",
        "ico" => "image/x-icon",
        "webp" => "image/webp",
        _ => return None,
    };
    Some(format!("data:{mime};base64,{}", STANDARD.encode(fs::read(&p).ok()?)))
}

/// Read every plugin folder (called each time the launcher opens).
#[tauri::command]
pub fn plugins_list(app: AppHandle) -> Vec<PluginInfo> {
    let Ok(root) = root(&app) else { return Vec::new() };
    let Ok(entries) = fs::read_dir(&root) else { return Vec::new() };
    let mut out = Vec::new();
    for e in entries.flatten().take(MAX_PLUGINS) {
        let dir = e.path();
        if !dir.is_dir() || !dir.join(MANIFEST).exists() {
            continue;
        }
        let Some(id) = dir.file_name().and_then(|n| n.to_str()).map(String::from) else { continue };
        out.push(match read_manifest(&dir) {
            Ok(m) => PluginInfo {
                takes_query: m.open.iter().chain(m.args.iter()).chain(m.run.iter()).any(|s| s.contains("{query}")),
                icon: m.icon.as_deref().and_then(|f| icon_data(&dir, f)),
                id,
                name: m.name.trim().to_string(),
                keyword: m.keyword.map(|k| k.to_lowercase()),
                description: m.description,
                confirm: m.confirm,
                error: None,
            },
            Err(err) => PluginInfo {
                name: id.clone(),
                id,
                keyword: None,
                description: None,
                icon: None,
                takes_query: false,
                confirm: false,
                error: Some(err),
            },
        });
    }
    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    out
}

fn expand_env(s: &str) -> String {
    if !s.contains('%') {
        return s.to_string();
    }
    let src = HSTRING::from(s);
    let mut buf = vec![0u16; 2048];
    let n = unsafe { ExpandEnvironmentStringsW(&src, Some(&mut buf)) } as usize;
    if n == 0 || n > buf.len() {
        return s.to_string();
    }
    String::from_utf16_lossy(&buf[..n - 1])
}

/// Percent-encode for a URL query value.
fn url_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn is_url(s: &str) -> bool {
    // "scheme:" with at least two letters (so "C:\..." stays a path).
    s.split_once(':').is_some_and(|(scheme, _)| {
        scheme.len() > 1 && scheme.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
    })
}

/// Relative paths point into the plugin's own folder.
fn resolve(dir: &Path, p: &str) -> String {
    let path = Path::new(p);
    if path.is_relative() && dir.join(path).exists() {
        dir.join(path).to_string_lossy().into_owned()
    } else {
        p.to_string()
    }
}

fn first_line(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let line = text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    line.chars().take(MAX_OUTPUT).collect()
}

fn toast(app: &AppHandle, text: &str) {
    let _ = app.emit_to(crate::notch::LABEL, "notch-command", serde_json::json!({ "type": "toast", "text": text }));
}

/// Run a plugin. Commands start in the plugin's folder; output plugins report
/// back through the notch when they finish.
#[tauri::command]
pub fn plugins_run(app: AppHandle, id: String, query: String) -> Result<(), String> {
    let dir = plugin_dir(&app, &id)?;
    let m = read_manifest(&dir)?;
    let query = query.trim();

    if let Some(open) = &m.open {
        let target = expand_env(open);
        if is_url(&target) {
            let url = target.replace("{query}", &url_encode(query));
            return app.opener().open_url(url, None::<&str>).map_err(|e| e.to_string());
        }
        let path = resolve(&dir, &target.replace("{query}", query));
        return app.opener().open_path(path, None::<&str>).map_err(|e| e.to_string());
    }

    let program = resolve(&dir, &expand_env(m.run.as_deref().unwrap_or_default()));
    let args: Vec<String> = m.args.iter().map(|a| expand_env(a).replace("{query}", query)).collect();
    let mut cmd = Command::new(&program);
    cmd.args(&args).current_dir(&dir).stdin(Stdio::null());
    if !m.window {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let Some(mode) = m.output else {
        cmd.stdout(Stdio::null()).stderr(Stdio::null());
        cmd.spawn().map_err(|e| format!("{}: {e}", m.name))?;
        return Ok(());
    };

    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| format!("{}: {e}", m.name))?;
    let name = m.name.clone();
    // Wait off the UI thread; the thread exists only while the command runs.
    std::thread::spawn(move || {
        // One reader per pipe, so a chatty stderr can't stall the program.
        fn drain(pipe: Option<impl Read + Send + 'static>) -> std::thread::JoinHandle<Vec<u8>> {
            std::thread::spawn(move || {
                let mut buf = Vec::new();
                if let Some(mut p) = pipe {
                    let _ = p.read_to_end(&mut buf);
                }
                buf
            })
        }
        let out_reader = drain(child.stdout.take());
        let err_reader = drain(child.stderr.take());
        // Blocks in the kernel until the process exits or the timeout passes.
        let handle = HANDLE(child.as_raw_handle());
        if unsafe { WaitForSingleObject(handle, OUTPUT_TIMEOUT.as_millis() as u32) } != WAIT_OBJECT_0 {
            let _ = child.kill();
            let _ = child.wait();
            toast(&app, &format!("{name}: took too long, stopped"));
            return;
        }
        let Ok(status) = child.wait() else { return };
        let out = out_reader.join().unwrap_or_default();
        let err = err_reader.join().unwrap_or_default();
        let line = first_line(&out);
        if line.is_empty() {
            let e = first_line(&err);
            toast(&app, &if !status.success() && !e.is_empty() { format!("{name}: {e}") } else { format!("{name}: no output") });
        } else if mode == "copy" {
            match crate::tools::tool_copy_text(line.clone()) {
                Ok(()) => toast(&app, &format!("Copied: {line}")),
                Err(e) => toast(&app, &format!("{name}: {e}")),
            }
        } else {
            toast(&app, &line);
        }
    });
    Ok(())
}

const README: &str = "Wisp plugins
============

Each folder here is one extra launcher command. Open the launcher (Alt+Space)
and type its name, or its keyword followed by text.

A folder needs a plugin.json, for example:

  {
    \"name\": \"Search YouTube\",
    \"keyword\": \"yt\",
    \"description\": \"yt <words> searches YouTube\",
    \"icon\": \"icon.png\",
    \"open\": \"https://www.youtube.com/results?search_query={query}\"
  }

Fields:
  name         what the launcher shows (required)
  keyword      optional one word; \"yt cats\" runs it with {query} = cats
  description  optional second line
  icon         optional image in the same folder (png, jpg, svg, ico, webp)
  open         a link, file or folder to open
  run, args    or a program to start, e.g. \"run\": \"powershell.exe\",
               \"args\": [\"-NoProfile\", \"-File\", \"script.ps1\", \"{query}\"]
               (paths are relative to the plugin's folder)
  window       true shows the program's console window (hidden by default)
  output       \"notch\" shows the first line it prints in the notch,
               \"copy\" copies that line
  confirm      true asks you to press Enter twice

{query} is replaced by what you typed after the keyword. %USERPROFILE% and
other environment variables are expanded. Changes apply the next time the
launcher opens; a broken plugin.json shows up in the launcher with the error.

Plugins run as you, with no sandbox: only add ones you wrote or trust.
";

/// Example plugins written the first time the folder is created.
const EXAMPLES: &[(&str, &str)] = &[
    (
        "youtube",
        r#"{
  "name": "Search YouTube",
  "keyword": "yt",
  "description": "yt <words> searches YouTube in your browser",
  "open": "https://www.youtube.com/results?search_query={query}"
}
"#,
    ),
    (
        "downloads",
        r#"{
  "name": "Downloads folder",
  "description": "Opens your Downloads folder",
  "open": "%USERPROFILE%\\Downloads"
}
"#,
    ),
    (
        "date",
        r#"{
  "name": "Copy today's date",
  "keyword": "date",
  "description": "Copies the date as 2026-01-31",
  "run": "powershell.exe",
  "args": ["-NoProfile", "-Command", "Get-Date -Format yyyy-MM-dd"],
  "output": "copy"
}
"#,
    ),
];

/// Starter plugins (Settings -> Launcher plugins lists them). Written once;
/// a folder you delete or edit is left alone after that.
const STARTERS: &[(&str, &str, Option<(&str, &str)>)] = &[
    ("google", r#"{
  "name": "Search Google",
  "keyword": "g",
  "description": "g <words>: searches Google. Example: g how to tie a tie",
  "open": "https://www.google.com/search?q={query}"
}
"#, None),
    ("wikipedia", r#"{
  "name": "Wikipedia",
  "keyword": "wiki",
  "description": "wiki <topic>: opens Wikipedia. Example: wiki Nikola Tesla",
  "open": "https://en.wikipedia.org/wiki/Special:Search?search={query}"
}
"#, None),
    ("github", r#"{
  "name": "Search GitHub",
  "keyword": "gh",
  "description": "gh <words>: searches GitHub. Example: gh tauri dock",
  "open": "https://github.com/search?q={query}"
}
"#, None),
    ("translate", r#"{
  "name": "Translate",
  "keyword": "tr",
  "description": "tr <text>: Google Translate to English. Example: tr namaste",
  "open": "https://translate.google.com/?sl=auto&tl=en&text={query}"
}
"#, None),
    ("maps", r#"{
  "name": "Google Maps",
  "keyword": "map",
  "description": "map <place>: finds a place. Example: map Bangalore airport",
  "open": "https://www.google.com/maps/search/{query}"
}
"#, None),
    ("my-ip", r#"{
  "name": "My IP address",
  "keyword": "ip",
  "description": "ip: shows this PC's local network address in the notch",
  "run": "powershell.exe",
  "args": ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", "ip.ps1"],
  "output": "notch"
}
"#, Some(("ip.ps1", "$a = Get-NetIPAddress -AddressFamily IPv4 -ErrorAction SilentlyContinue | Where-Object { $_.IPAddress -notlike '127.*' -and $_.IPAddress -notlike '169.254.*' } | Select-Object -First 1\r\nif ($a) { \"IP: $($a.IPAddress) ($($a.InterfaceAlias))\" } else { 'Not connected' }\r\n"))),
    ("dark-mode", r#"{
  "name": "Dark / light mode",
  "keyword": "dark",
  "description": "dark: switches Windows between dark and light mode",
  "run": "powershell.exe",
  "args": ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", "toggle.ps1"],
  "output": "notch"
}
"#, Some(("toggle.ps1", "$k = 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize'\r\n$light = if ((Get-ItemProperty $k).AppsUseLightTheme -eq 0) { 1 } else { 0 }\r\nSet-ItemProperty $k AppsUseLightTheme $light\r\nSet-ItemProperty $k SystemUsesLightTheme $light\r\nif ($light) { 'Light mode on' } else { 'Dark mode on' }\r\n"))),
    ("lock", r#"{
  "name": "Lock PC",
  "keyword": "lock",
  "description": "lock: locks the PC (like Win+L)",
  "run": "rundll32.exe",
  "args": ["user32.dll,LockWorkStation"]
}
"#, None),
    ("sleep", r#"{
  "name": "Sleep",
  "keyword": "sleep",
  "description": "sleep: puts the PC to sleep (press Enter twice)",
  "run": "powershell.exe",
  "args": ["-NoProfile", "-Command", "Add-Type -AssemblyName System.Windows.Forms; [System.Windows.Forms.Application]::SetSuspendState('Suspend', $false, $false)"],
  "confirm": true
}
"#, None),
    ("empty-bin", r#"{
  "name": "Empty Recycle Bin",
  "keyword": "bin",
  "description": "bin: deletes everything in the Recycle Bin for good (press Enter twice)",
  "run": "powershell.exe",
  "args": ["-NoProfile", "-Command", "Clear-RecycleBin -Force -ErrorAction SilentlyContinue; 'Recycle Bin emptied'"],
  "output": "notch",
  "confirm": true
}
"#, None),
    ("kill-app", r#"{
  "name": "Force-close an app",
  "keyword": "kill",
  "description": "kill <app>: force-closes it, unsaved work is lost (press Enter twice). Example: kill chrome",
  "run": "powershell.exe",
  "args": ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", "kill.ps1", "{query}"],
  "output": "notch",
  "confirm": true
}
"#, Some(("kill.ps1", "param([string]$name)\r\n$name = $name.Trim() -replace '\\.exe$', ''\r\nif (-not $name) { 'Type the app name, e.g. kill chrome'; exit }\r\n$p = Get-Process -Name $name -ErrorAction SilentlyContinue\r\nif (-not $p) { \"No app called $name is running\"; exit }\r\n$p | Stop-Process -Force\r\n\"Closed $name\"\r\n"))),
];

/// Settings key: starters already written (so deleted ones stay deleted).
const STARTERS_KEY: &str = "starterPlugins";

/// Startup: write the starter plugins once.
pub fn init(app: &AppHandle) {
    if crate::settings::load().get(STARTERS_KEY).is_some_and(|v| v.as_bool() == Some(true)) {
        return;
    }
    let Ok(root) = root(app) else { return };
    let fresh = !root.exists();
    if fs::create_dir_all(&root).is_err() {
        return;
    }
    if fresh {
        let _ = fs::write(root.join("README.txt"), README.replace('\n', "\r\n"));
        for (folder, json) in EXAMPLES {
            let d = root.join(folder);
            if !d.exists() && fs::create_dir_all(&d).is_ok() {
                let _ = fs::write(d.join(MANIFEST), json);
            }
        }
    }
    for (folder, json, script) in STARTERS {
        let d = root.join(folder);
        if d.exists() || fs::create_dir_all(&d).is_err() {
            continue;
        }
        let _ = fs::write(d.join(MANIFEST), json);
        if let Some((name, body)) = script {
            let _ = fs::write(d.join(name), body);
        }
    }
    crate::settings::set(STARTERS_KEY, serde_json::Value::Bool(true));
}

/// Open the plugins folder in Explorer, creating it (with a README and
/// examples) the first time.
#[tauri::command]
pub fn plugins_open_folder(app: AppHandle) -> Result<(), String> {
    let root = root(&app)?;
    if !root.exists() {
        fs::create_dir_all(&root).map_err(|e| e.to_string())?;
        let _ = fs::write(root.join("README.txt"), README.replace('\n', "\r\n"));
        for (folder, json) in EXAMPLES {
            let d = root.join(folder);
            if fs::create_dir_all(&d).is_ok() {
                let _ = fs::write(d.join(MANIFEST), json);
            }
        }
    }
    app.opener().open_path(root.to_string_lossy(), None::<&str>).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_and_paths() {
        assert!(is_url("https://x.com/?q={query}"));
        assert!(is_url("ms-settings:display"));
        assert!(!is_url("C:\\Users\\me"));
        assert!(!is_url("notes.txt"));
        assert_eq!(url_encode("a b&c"), "a+b%26c");
    }

    #[test]
    fn manifests() {
        let dir = std::env::temp_dir().join("wisp-plugin-test");
        let _ = fs::create_dir_all(&dir);
        let write = |s: &str| fs::write(dir.join(MANIFEST), s).unwrap();
        write(r#"{"name":"A","open":"https://a"}"#);
        assert!(read_manifest(&dir).is_ok());
        write(r#"{"name":"A"}"#);
        assert!(read_manifest(&dir).is_err());
        write(r#"{"name":"A","open":"x","output":"notch"}"#);
        assert!(read_manifest(&dir).is_err());
        write(r#"{"name":"A","run":"x","keyword":"two words"}"#);
        assert!(read_manifest(&dir).is_err());
        write("\u{feff}{\"name\":\"A\",\"run\":\"x\",\"output\":\"copy\"}");
        assert!(read_manifest(&dir).is_ok());
        let _ = fs::remove_dir_all(&dir);
    }
}
