//! Dock style for the real Windows taskbar.
//!
//! Wisp loads its add-on (tap/wisp_tap.cpp, built by build.rs and embedded
//! here) into Explorer through the public XAML Diagnostics API. The add-on
//! restyles the taskbar in place: clear background, app icons in a floating
//! rounded dock, tray / clock / widgets hidden, icons zoom on hover.
//!
//! Always reversible, without restarting anything:
//! - switching it off in Settings, or quitting Wisp, tells the add-on to clear
//!   every change it made (the taskbar is back to normal right away);
//! - `wisp.exe --restore-taskbar` (run by the uninstaller) does the same;
//! - "Restart Explorer" in Settings is the last resort: a fresh Explorer has
//!   no add-on in it.
//! Nothing here runs while idle: it acts on start, on Settings changes and
//! when Explorer restarts (TaskbarCreated).

use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};
use windows::core::{w, GUID, HRESULT, HSTRING, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, FILETIME, HWND, LPARAM, WPARAM};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};
use windows::Win32::System::RestartManager::{
    RmEndSession, RmForceShutdown, RmRegisterResources, RmRestart, RmShutdown, RmStartSession, CCH_RM_SESSION_KEY,
    RM_UNIQUE_PROCESS,
};
use windows::Win32::System::Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, FindWindowW, GetWindowThreadProcessId, SendMessageTimeoutW, HWND_MESSAGE, SMTO_ABORTIFHUNG, WM_APP,
};

use crate::settings;

const DLL: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/wisp_tap.dll"));
const CLSID: GUID = GUID::from_u128(0x6e2a4c7b_1d3e_4b6f_8a9e_47b90e1f5c2d);
const WM_TAP_SET: u32 = WM_APP + 1;
const WM_TAP_VERSION: u32 = WM_APP + 5;
const WM_TAP_SHOW_TRAY: u32 = WM_APP + 8;
const WM_TAP_TRAY_RESYNC: u32 = WM_APP + 10;

/// Once per Wisp run: have apps send their tray icons again (tray.rs needs
/// the ones added before Wisp started).
fn tray_resync(h: HWND) {
    use std::sync::atomic::{AtomicBool, Ordering};
    static DONE: AtomicBool = AtomicBool::new(false);
    if !DONE.swap(true, Ordering::SeqCst) {
        send(h, WM_TAP_TRAY_RESYNC, 0);
    }
}
const COPY_THEME: usize = 0x5754_484D; // 'WTHM'

const KEY: &str = "dock";
const TIMEOUT_MS: u32 = 3000;

#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase", default)]
pub struct Options {
    /// Restyled Windows taskbar.
    pub enabled: bool,
    /// Wisp's own dock instead of the taskbar (wdock.rs). Wins over `enabled`.
    pub own: bool,
    /// Hide automatically: Windows' own auto-hide for the taskbar (both
    /// Windows and restyled), or the Wisp dock slides away.
    pub autohide: bool,
    /// Wisp dock: minimized windows flow into their icon (genie.rs).
    pub genie: bool,
    /// Wisp dock: live pictures of an app's windows when resting on its icon.
    pub previews: bool,
    pub zoom: bool,
    pub theme: Theme,
}

impl Default for Options {
    fn default() -> Self {
        Self { enabled: false, own: false, autohide: false, genie: true, previews: true, zoom: true, theme: Theme::default() }
    }
}

/// The dock's look. Settings has presets that fill these in; every field can
/// also be changed by hand.
#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase", default)]
pub struct Theme {
    /// Name of the preset it came from, or "custom".
    pub preset: String,
    /// Acrylic glass (blurs the desktop behind) or a plain colour.
    pub glass: bool,
    /// "#rrggbb".
    pub tint: String,
    /// Tint strength 0..1.
    pub alpha: f64,
    pub radius: f64,
    pub icon: f64,
    pub dots: bool,
    pub search: bool,
    pub tray: bool,
    /// Tray and clock inside one long bar instead of sliding in at the corner.
    pub tray_dock: bool,
    /// Tray icons and clock always there, each in its own glass section.
    pub sections: bool,
    pub bounce: bool,
    /// Extra blur on the Wisp dock's glass, 0..1.
    pub blur: f64,
}

impl Default for Theme {
    fn default() -> Self {
        Self {
            preset: "dark".into(),
            glass: true,
            tint: "#1c1c1e".into(),
            alpha: 0.45,
            radius: 15.0,
            icon: 28.0,
            dots: true,
            search: true,
            tray: true,
            tray_dock: false,
            sections: true,
            bounce: true,
            blur: 0.0,
        }
    }
}

impl Theme {
    /// With "Match wallpaper" the colour comes from the wallpaper (theme.rs).
    pub fn effective(&self) -> Theme {
        if self.preset != "wallpaper" {
            return self.clone();
        }
        // The wallpaper gives the colour; the strength stays the user's.
        let l = crate::theme::wallpaper_look();
        Theme { glass: true, tint: format!("#{:06x}", l.tint), ..self.clone() }
    }

    /// The add-on's format: "glass=1;tint=1c1c1e;alpha=0.45;...".
    fn encode(&self) -> String {
        let hex: String = self.tint.trim_start_matches('#').chars().filter(|c| c.is_ascii_hexdigit()).take(6).collect();
        let b = |v: bool| if v { 1 } else { 0 };
        format!(
            "glass={};tint={};alpha={:.2};radius={:.0};icon={:.0};dots={};search={};tray={};traydock={};sections={};bounce={}",
            b(self.glass),
            if hex.len() == 6 { hex.as_str() } else { "1c1c1e" },
            self.alpha.clamp(0.0, 1.0),
            self.radius.clamp(0.0, 24.0),
            self.icon.clamp(20.0, 34.0),
            b(self.dots),
            b(self.search),
            b(self.tray),
            b(self.tray_dock),
            b(self.sections),
            b(self.bounce)
        )
    }
}

pub fn options() -> Options {
    let s = settings::load();
    if let Some(v) = s.get(KEY) {
        let mut o: Options = serde_json::from_value(v.clone()).unwrap_or_default();
        // "Match wallpaper" is always glass (see notch.rs, theme()).
        if o.theme.preset == "wallpaper" && !o.theme.glass {
            o.theme.glass = true;
            o.theme.alpha = o.theme.alpha.min(0.6);
        }
        return o;
    }
    // First run after the old island bar was removed: if it was in use, the
    // dock takes its place.
    let used_bar = s.get("bar").is_some_and(|b| b["enabled"] == true || b["replace"] == true);
    Options { enabled: used_bar, ..Default::default() }
}

fn flags(o: &Options) -> usize {
    if o.enabled && !o.own { 1 | if o.zoom { 2 } else { 0 } } else { 0 }
}

/// FNV-1a of the embedded DLL: names the file and tells versions apart.
fn build_id() -> u32 {
    static ID: OnceLock<u32> = OnceLock::new();
    *ID.get_or_init(|| DLL.iter().fold(0x811c_9dc5u32, |h, &b| (h ^ b as u32).wrapping_mul(0x0100_0193)))
}

/// The add-on file next to wisp.exe (tap\wisp_tap-<id>.dll). Explorer keeps it
/// open, so each build gets its own name and old ones are removed once free.
fn dll_path() -> Result<PathBuf, String> {
    let dir = std::env::current_exe().map_err(|e| e.to_string())?.parent().ok_or("no exe folder")?.join("tap");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let name = format!("wisp_tap-{:08x}.dll", build_id());
    let path = dir.join(&name);
    if std::fs::metadata(&path).map(|m| m.len()).ok() != Some(DLL.len() as u64) {
        std::fs::write(&path, DLL).map_err(|e| format!("can't write the taskbar add-on: {e}"))?;
    }
    for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
        if e.file_name() != name.as_str() {
            let _ = std::fs::remove_file(e.path()); // fails while Explorer still uses it
        }
    }
    Ok(path)
}

pub(crate) fn explorer_pid() -> Option<u32> {
    let tray = unsafe { FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()) }.ok()?;
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(tray, Some(&mut pid)) };
    (pid != 0).then_some(pid)
}

/// The add-on's message window inside the taskbar's Explorer, if it's loaded.
fn tap_window() -> Option<HWND> {
    let pid = explorer_pid()?;
    let mut prev: Option<HWND> = None;
    while let Ok(h) = unsafe { FindWindowExW(Some(HWND_MESSAGE), prev, w!("WispTapWindow"), PCWSTR::null()) } {
        let mut p = 0u32;
        unsafe { GetWindowThreadProcessId(h, Some(&mut p)) };
        if p == pid {
            return Some(h);
        }
        prev = Some(h);
    }
    None
}

fn send(h: HWND, msg: u32, wp: usize) -> Option<usize> {
    let mut result = 0usize;
    let ok = unsafe { SendMessageTimeoutW(h, msg, WPARAM(wp), LPARAM(0), SMTO_ABORTIFHUNG, TIMEOUT_MS, Some(&mut result)) };
    (ok.0 != 0).then_some(result)
}

type InitDiag = unsafe extern "system" fn(PCWSTR, u32, PCWSTR, PCWSTR, GUID, PCWSTR) -> HRESULT;

/// Load the add-on into Explorer with the given flags.
fn inject(flags: usize, theme: &Theme) -> Result<(), String> {
    let pid = explorer_pid().ok_or("the Windows taskbar isn't running")?;
    let dll = HSTRING::from(dll_path()?.as_os_str());
    let init = HSTRING::from(format!("{flags} {} {}", build_id(), theme.encode()));
    unsafe {
        let xaml = LoadLibraryExW(w!("Windows.UI.Xaml.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).map_err(|e| e.to_string())?;
        let f = GetProcAddress(xaml, windows::core::s!("InitializeXamlDiagnosticsEx")).ok_or("XAML diagnostics not available")?;
        let f: InitDiag = std::mem::transmute(f);
        let mut last = HRESULT(0);
        // The endpoint name must be new each time within one Explorer.
        for i in 1..=10 {
            let name = HSTRING::from(format!("VisualDiagConnection{i}"));
            last = f(PCWSTR(name.as_ptr()), pid, w!(""), PCWSTR(dll.as_ptr()), CLSID, PCWSTR(init.as_ptr()));
            if last.is_ok() {
                return Ok(());
            }
        }
        Err(format!("couldn't load the taskbar add-on ({last})"))
    }
}

/// Bring the taskbar in line with the saved options (any thread; blocks a little).
pub fn apply() -> Result<(), String> {
    let o = options();
    let f = flags(&o);
    if let Some(h) = tap_window() {
        if send(h, WM_TAP_VERSION, 0) == Some(build_id() as usize) {
            send_theme(h, &o.theme.effective());
            send(h, WM_TAP_SET, f);
            tray_resync(h);
            return Ok(());
        }
        // An older add-on from before a Wisp update. This Explorer already
        // refused the new one: don't make the taskbar flicker trying again.
        if REFUSED.load(Ordering::SeqCst) == explorer_pid().unwrap_or(0) {
            carry_on(h, f, &o.theme.effective());
            return Ok(());
        }
        // Switch it off; a new one (if wanted) takes over below.
        send(h, WM_TAP_SET, 0);
    }
    // With the Wisp dock the add-on still goes in, unstyled: it relays tray
    // icons to the notch while the taskbar is hidden.
    if f == 0 && !o.own {
        return Ok(());
    }
    inject(f, &o.theme.effective())?;
    // Explorer sometimes won't let a new copy in (seen after many loads in one
    // long-running Explorer). Wait a moment for this version to answer.
    for _ in 0..30 {
        std::thread::sleep(std::time::Duration::from_millis(200));
        if let Some(h) = tap_window() {
            if send(h, WM_TAP_VERSION, 0) == Some(build_id() as usize) {
                tray_resync(h);
                return Ok(());
            }
        }
    }
    // The copy from before an update is still in there and Explorer won't swap
    // it until it restarts. Let it carry on, and say so once.
    REFUSED.store(explorer_pid().unwrap_or(0), Ordering::SeqCst);
    if let Some(h) = tap_window() {
        carry_on(h, f, &o.theme.effective());
    }
    Err("Restart Explorer to update the taskbar".into())
}

/// Explorer (process id) that wouldn't take this version's add-on.
static REFUSED: AtomicU32 = AtomicU32::new(0);

/// An older add-on speaks the same language: give it the look and have apps
/// send their tray icons to it, or the notch has almost none after an update.
fn carry_on(h: HWND, flags: usize, theme: &Theme) {
    send_theme(h, theme);
    send(h, WM_TAP_SET, flags);
    tray_resync(h);
}

/// Live theme change: the add-on rebuilds the dock with it.
fn send_theme(h: HWND, theme: &Theme) {
    use windows::Win32::System::DataExchange::COPYDATASTRUCT;
    use windows::Win32::UI::WindowsAndMessaging::WM_COPYDATA;
    let text: Vec<u16> = theme.encode().encode_utf16().collect();
    let cd = COPYDATASTRUCT { dwData: COPY_THEME, cbData: (text.len() * 2) as u32, lpData: text.as_ptr() as *mut _ };
    let mut result = 0usize;
    unsafe {
        SendMessageTimeoutW(h, WM_COPYDATA, WPARAM(0), LPARAM(&cd as *const _ as isize), SMTO_ABORTIFHUNG, TIMEOUT_MS, Some(&mut result));
    }
}

/// Put the taskbar back to normal now (quitting, uninstalling).
pub fn clear() {
    if let Some(h) = tap_window() {
        send(h, WM_TAP_SET, 0); // also puts the search box setting back
    }
    // If the add-on wasn't loaded (Explorer restarted, uninstall), undo its
    // search-icon setting from the copy it saved.
    restore_search_setting();
}

/// The add-on switches Windows' "Search icon only" taskbar setting while the
/// dock is on, after saving the user's value under HKCU\Software\Wisp\Taskbar.
fn restore_search_setting() {
    use windows::Win32::System::Registry::{RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_DWORD, RRF_RT_REG_DWORD};
    use windows::Win32::UI::WindowsAndMessaging::{HWND_BROADCAST, WM_SETTINGCHANGE};
    const SEARCH: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Search");
    const SAVED: PCWSTR = w!("Software\\Wisp\\Taskbar");
    const VALUE: PCWSTR = w!("SearchboxTaskbarMode");
    const NO_VALUE: u32 = 0xFFFF_FFFF; // the user had no value at all
    unsafe {
        let mut saved = 0u32;
        let mut size = 4u32;
        let ok = RegGetValueW(HKEY_CURRENT_USER, SAVED, VALUE, RRF_RT_REG_DWORD, None, Some(&mut saved as *mut u32 as *mut _), Some(&mut size));
        if ok.0 != 0 {
            return;
        }
        if saved == NO_VALUE {
            let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, SEARCH, VALUE);
        } else {
            let _ = RegSetKeyValueW(HKEY_CURRENT_USER, SEARCH, VALUE, REG_DWORD.0, Some(&saved as *const u32 as *const _), 4);
        }
        let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, SAVED, VALUE);
        let mut result = 0usize;
        let _ = SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            WPARAM(0),
            LPARAM(w!("TraySettings").as_ptr() as isize),
            SMTO_ABORTIFHUNG,
            1000,
            Some(&mut result),
        );
    }
}

/// Explorer restarted: its new taskbar has no add-on yet.
pub fn on_taskbar_created() {
    let o = options();
    if o.enabled || o.own {
        std::thread::spawn(|| {
            // Give the new taskbar a moment to build its XAML.
            std::thread::sleep(std::time::Duration::from_secs(2));
            let _ = apply();
        });
    }
}

/// Last resort: restart Explorer through the Restart Manager (like installers
/// do). The new Explorer starts clean; the dock is re-applied if it's on.
fn restart_explorer() -> Result<(), String> {
    let pid = explorer_pid().ok_or("the Windows taskbar isn't running")?;
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).map_err(|e| e.to_string())?;
        let (mut created, mut a, mut b, mut c) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
        let times = GetProcessTimes(h, &mut created, &mut a, &mut b, &mut c);
        let _ = CloseHandle(h);
        times.map_err(|e| e.to_string())?;
        let mut session = 0u32;
        let mut key = [0u16; CCH_RM_SESSION_KEY as usize + 1];
        let err = RmStartSession(&mut session, None, windows::core::PWSTR(key.as_mut_ptr()));
        if err.0 != 0 {
            return Err(format!("restart manager error {}", err.0));
        }
        let procs = [RM_UNIQUE_PROCESS { dwProcessId: pid, ProcessStartTime: created }];
        let mut result = RmRegisterResources(session, None, Some(&procs), None);
        if result.0 == 0 {
            result = RmShutdown(session, RmForceShutdown.0 as u32, None);
        }
        if result.0 == 0 {
            result = RmRestart(session, None, None);
        }
        let _ = RmEndSession(session);
        if result.0 != 0 {
            return Err(format!("restart manager error {}", result.0));
        }
    }
    Ok(())
}

// ---------- commands ----------

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DockState {
    #[serde(flatten)]
    options: Options,
    loaded: bool,
}

#[tauri::command]
pub async fn dock_options() -> DockState {
    let mut options = options();
    options.theme = options.theme.effective();
    DockState { options, loaded: tap_window().is_some() }
}

#[tauri::command]
pub async fn dock_set_options(app: tauri::AppHandle, options: Options) -> Result<(), String> {
    settings::set(KEY, serde_json::to_value(options).map_err(|e| e.to_string())?);
    crate::wdock::apply(&app)?;
    crate::wdock::retint();
    if !crate::genie::enabled() {
        crate::genie::uncalm_all(); // Windows' own minimize animation back
    }
    crate::taskbar::request_autohide();
    apply()
}

/// The notch's "Tray icons" button: slide the real tray out at the bottom-right.
#[tauri::command]
pub async fn dock_show_tray() -> Result<(), String> {
    let h = tap_window().ok_or("the dock style is off, so the tray is already on the taskbar")?;
    match send(h, WM_TAP_SHOW_TRAY, 0) {
        Some(1) => Ok(()),
        _ => Err("turn on \"Tray and clock slide in\" in Wisp settings".into()),
    }
}

#[tauri::command]
pub async fn dock_restart_explorer() -> Result<(), String> {
    restart_explorer()
}
