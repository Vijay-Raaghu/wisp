//! Push-to-talk voice commands, fully offline.
//!
//! Hold the voice hotkey (default Alt+`, the key under Esc), say a command, let go.
//! Speech is recognised by Windows' own offline engine (WinRT
//! SpeechRecognizer) against a small grammar built from the Start-menu apps,
//! so nothing leaves the PC and only these phrases can match:
//!   "open <app>", "close <app>", "close this window",
//!   "set a timer for ten minutes", "play" / "pause" / "next song",
//!   "coffee on" / "coffee off".
//!
//! Off by default. The mic is only open while the key is held; a 40 ms timer
//! watches for the key release only during that time. The recogniser is
//! built on first use and freed again after two quiet minutes.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::json;
use tauri::{AppHandle, Emitter, Manager};
use windows::core::{Interface, HSTRING};
use windows::Foundation::{TimeSpan, TypedEventHandler};
use windows_future::{AsyncActionCompletedHandler, AsyncStatus, IAsyncAction};
use windows::Media::SpeechRecognition::{
    ISpeechRecognitionConstraint, SpeechContinuousRecognitionResultGeneratedEventArgs, SpeechContinuousRecognitionSession, SpeechRecognitionConfidence,
    SpeechRecognitionGrammarFileConstraint, SpeechRecognitionResultStatus, SpeechRecognizer,
};
use windows::Storage::StorageFile;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};
use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
use windows::Win32::UI::WindowsAndMessaging::{
    GetClassNameW, GetForegroundWindow, KillTimer, PostMessageW, SendMessageW, SetTimer, WM_APP, WM_CLOSE,
};

pub const HOTKEY_ID: i32 = 2;
/// Sent to the watcher window to (re)apply the voice options.
pub const WM_SET_VOICE: u32 = WM_APP + 5;
/// Watcher timers: key-release check (only while held), and unloading.
pub const HOLD_TIMER: usize = 4;
pub const IDLE_TIMER: usize = 5;
const HOLD_POLL_MS: u32 = 40;
const IDLE_MS: u32 = 120_000;
const MAX_HOLD: Duration = Duration::from_secs(15);
const DEFAULT_HOTKEY: &str = "Alt+`";

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Options {
    pub enabled: bool,
    pub hotkey: String,
    /// Speech language tag ("en-IN"); empty = Windows' speech language.
    #[serde(default)]
    pub language: String,
}

impl Default for Options {
    fn default() -> Self {
        Self { enabled: false, hotkey: DEFAULT_HOTKEY.into(), language: String::new() }
    }
}

struct Engine {
    rec: SpeechRecognizer,
    session: SpeechContinuousRecognitionSession,
    /// spoken app name -> (AppsFolder id, display name)
    apps: HashMap<String, (String, String)>,
}

// SpeechRecognizer and its session are agile WinRT objects.
unsafe impl Send for Engine {}

static APP: OnceLock<AppHandle> = OnceLock::new();
static OPTS: Mutex<Option<Options>> = Mutex::new(None);
/// (virtual key of the registered hotkey, registered?)
static KEY: Mutex<(u32, bool)> = Mutex::new((0, false));
static ENGINE: Mutex<Option<Engine>> = Mutex::new(None);
/// Best phrase heard during the current hold; HEARD_CV wakes `finish`.
static HEARD: Mutex<Option<String>> = Mutex::new(None);
static HEARD_CV: Condvar = Condvar::new();
/// Speech has started but the engine hasn't settled on a phrase yet.
static PENDING: AtomicBool = AtomicBool::new(false);
/// After the key is let go, how long to wait for a phrase still being decoded.
const SETTLE: Duration = Duration::from_millis(2000);
static PRESSED_AT: Mutex<Option<Instant>> = Mutex::new(None);
static HELD: AtomicBool = AtomicBool::new(false);
/// 0 idle, 1 getting ready, 2 listening, 3 finishing.
static PHASE: AtomicU8 = AtomicU8::new(0);

pub fn init(app: &AppHandle) {
    let _ = APP.set(app.clone());
}

fn options() -> Options {
    let mut o = OPTS.lock().unwrap();
    if o.is_none() {
        *o = Some(
            serde_json::from_value(crate::settings::load()["voice"].clone()).unwrap_or_default(),
        );
    }
    o.clone().unwrap()
}

fn say(state: &str, text: Option<&str>) {
    if let Some(app) = APP.get() {
        let _ = app.emit_to(crate::notch::LABEL, "voice", json!({ "state": state, "text": text }));
    }
}

// ---------- hotkey (watcher thread) ----------

/// Register or drop the hotkey to match the options. Returns false if the
/// combo is taken by another app.
pub fn apply(hwnd: HWND) -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::{RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_NOREPEAT};
    let o = options();
    unsafe {
        let _ = UnregisterHotKey(Some(hwnd), HOTKEY_ID);
    }
    if !o.enabled {
        *KEY.lock().unwrap() = (0, false);
        unload();
        return true;
    }
    let Some((mods, vk, _)) = crate::launcher::parse_hotkey(&o.hotkey) else { return false };
    let ok = unsafe { RegisterHotKey(Some(hwnd), HOTKEY_ID, HOT_KEY_MODIFIERS(mods) | MOD_NOREPEAT, vk) }.is_ok();
    *KEY.lock().unwrap() = (vk, ok);
    ok
}

/// The window that was in front when the key went down ("close this").
static FRONT: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

/// Hotkey went down: open the mic until the key comes back up.
pub fn press(hwnd: HWND) {
    if PHASE.compare_exchange(0, 1, Ordering::SeqCst, Ordering::SeqCst).is_err() {
        return; // still finishing the last command
    }
    HELD.store(true, Ordering::SeqCst);
    FRONT.store(unsafe { GetForegroundWindow() }.0 as isize, Ordering::SeqCst);
    *PRESSED_AT.lock().unwrap() = Some(Instant::now());
    *HEARD.lock().unwrap() = None;
    PENDING.store(false, Ordering::SeqCst);
    unsafe {
        let _ = KillTimer(Some(hwnd), IDLE_TIMER);
        SetTimer(Some(hwnd), HOLD_TIMER, HOLD_POLL_MS, None);
    }
    let ready = ENGINE.lock().unwrap().is_some();
    say(if ready { "listening" } else { "loading" }, None);
    std::thread::spawn(|| {
        unsafe {
            let _ = RoInitialize(RO_INIT_MULTITHREADED);
        }
        if let Err(e) = start_listening() {
            PHASE.store(0, Ordering::SeqCst);
            say("error", Some(&e));
            return;
        }
        PHASE.store(2, Ordering::SeqCst);
        if HELD.load(Ordering::SeqCst) {
            say("listening", None);
        } else {
            finish(); // let go while it was getting ready
        }
    });
}

/// HOLD_TIMER tick: has the key been released (or held too long)?
pub fn check_hold(hwnd: HWND) {
    let vk = KEY.lock().unwrap().0;
    let down = unsafe { GetAsyncKeyState(vk as i32) } as u16 & 0x8000 != 0;
    let too_long = PRESSED_AT.lock().unwrap().is_some_and(|t| t.elapsed() > MAX_HOLD);
    if down && !too_long {
        return;
    }
    unsafe {
        let _ = KillTimer(Some(hwnd), HOLD_TIMER);
        SetTimer(Some(hwnd), IDLE_TIMER, IDLE_MS, None);
    }
    HELD.store(false, Ordering::SeqCst);
    if PHASE.load(Ordering::SeqCst) == 2 {
        std::thread::spawn(|| {
            unsafe {
                let _ = RoInitialize(RO_INIT_MULTITHREADED);
            }
            finish();
        });
    }
}

/// IDLE_TIMER: nobody talked for a while, free the recogniser (~30 MB).
pub fn idle(hwnd: HWND) {
    unsafe {
        let _ = KillTimer(Some(hwnd), IDLE_TIMER);
    }
    if PHASE.load(Ordering::SeqCst) == 0 {
        unload();
    }
}

fn unload() {
    if let Some(e) = ENGINE.lock().unwrap().take() {
        let _ = e.rec.Close();
    }
}

// ---------- recognition ----------

fn start_listening() -> Result<(), String> {
    let mut slot = ENGINE.lock().unwrap();
    if slot.is_none() {
        *slot = Some(build().map_err(|e| format!("Voice isn't available: {e}"))?);
    }
    let session = slot.as_ref().unwrap().session.clone();
    drop(slot);
    let start = session.StartAsync().map_err(|e| format!("Couldn't open the mic: {}", e.message()))?;
    if !wait(&start, STEP_TIMEOUT) {
        reset_engine();
        return Err("The mic didn't open. Try again.".into());
    }
    Ok(())
}

/// The longest a start/stop may take before the recogniser is thrown away
/// (it occasionally wedges; a fresh one fixes it).
const STEP_TIMEOUT: Duration = Duration::from_secs(4);

/// Wait for a WinRT action without hanging forever. True if it completed.
fn wait(action: &IAsyncAction, timeout: Duration) -> bool {
    let (tx, rx) = std::sync::mpsc::channel();
    let done = action.SetCompleted(&AsyncActionCompletedHandler::new(move |_, status| {
        let _ = tx.send(status == AsyncStatus::Completed);
        Ok(())
    }));
    if done.is_err() {
        return false;
    }
    match rx.recv_timeout(timeout) {
        Ok(ok) => ok,
        Err(_) => {
            let _ = action.Cancel();
            false
        }
    }
}

/// Drop a wedged recogniser; closing it can block, so do that on the side.
fn reset_engine() {
    if let Some(e) = ENGINE.lock().unwrap().take() {
        std::thread::spawn(move || {
            unsafe {
                let _ = RoInitialize(RO_INIT_MULTITHREADED);
            }
            let _ = e.rec.Close();
        });
    }
}

/// Stop listening, take what was heard and run it.
fn finish() {
    if PHASE.compare_exchange(2, 3, Ordering::SeqCst, Ordering::SeqCst).is_err() {
        return;
    }
    // Mid-phrase when the key came up: give the engine a moment to settle
    // (it finishes on the short silence after the last word).
    let deadline = Instant::now() + SETTLE;
    let mut heard = HEARD.lock().unwrap();
    while heard.is_none() && PENDING.load(Ordering::SeqCst) {
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        heard = HEARD_CV.wait_timeout(heard, deadline - now).unwrap().0;
    }
    drop(heard);
    let session = ENGINE.lock().unwrap().as_ref().map(|e| e.session.clone());
    if let Some(s) = session {
        // StopAsync hands any phrase still being decoded to ResultGenerated.
        let stopped = s.StopAsync().map(|a| wait(&a, STEP_TIMEOUT)).unwrap_or(false);
        if !stopped {
            reset_engine();
        }
    }
    let heard = HEARD.lock().unwrap().take();
    let msg = match heard {
        Some(text) if text.starts_with('?') && CLOSE_VERBS.iter().any(|v| text[1..].starts_with(v)) => {
            Some(format!("Not sure: \"{}\"? Say it again", &text[1..]))
        }
        Some(text) => run(text.trim_start_matches('?')),
        None => Some("Didn't catch that".to_string()),
    };
    PHASE.store(0, Ordering::SeqCst);
    say("done", msg.as_deref());
}

fn build() -> windows::core::Result<Engine> {
    let tag = options().language;
    let rec = if tag.is_empty() {
        SpeechRecognizer::new()?
    } else {
        SpeechRecognizer::Create(&windows::Globalization::Language::CreateLanguage(&HSTRING::from(tag))?)?
    };
    let lang = rec.CurrentLanguage()?.LanguageTag()?.to_string();

    let mut apps = HashMap::new();
    for a in crate::launcher::apps() {
        for spoken in speakable(&a.name) {
            apps.entry(spoken).or_insert_with(|| (a.id.clone(), a.name.clone()));
        }
    }
    let xml = grammar(&lang, apps.keys());
    let dir = APP
        .get()
        .and_then(|a| a.path().app_local_data_dir().ok())
        .ok_or_else(|| windows::core::Error::from_hresult(windows::core::HRESULT(0x80004005u32 as i32)))?;
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("voice-grammar.xml");
    std::fs::write(&path, xml).map_err(|_| windows::core::Error::from_hresult(windows::core::HRESULT(0x80004005u32 as i32)))?;

    let file = StorageFile::GetFileFromPathAsync(&HSTRING::from(path.to_string_lossy().as_ref()))?.join()?;
    let c = SpeechRecognitionGrammarFileConstraint::Create(&file)?;
    rec.Constraints()?.Append(&c.cast::<ISpeechRecognitionConstraint>()?)?;
    let compiled = rec.CompileConstraintsAsync()?.join()?;
    let status = compiled.Status()?;
    if status != SpeechRecognitionResultStatus::Success {
        let msg = if status == SpeechRecognitionResultStatus::GrammarCompilationFailure {
            "the command list didn't compile"
        } else {
            "speech recognition is turned off or missing"
        };
        return Err(windows::core::Error::new(windows::core::HRESULT(0x80004005u32 as i32), msg));
    }

    let _ = rec.HypothesisGenerated(&TypedEventHandler::new(|_, a: windows::core::Ref<windows::Media::SpeechRecognition::SpeechRecognitionHypothesisGeneratedEventArgs>| {
        if let Ok(a) = a.ok() {
            let text = a.Hypothesis()?.Text()?.to_string();
            PENDING.store(true, Ordering::SeqCst);
            if PHASE.load(Ordering::SeqCst) == 2 {
                say("listening", Some(&text)); // show the words as they come
            }
        }
        Ok(())
    }));
    let session = rec.ContinuousRecognitionSession()?;
    session.SetAutoStopSilenceTimeout(TimeSpan { Duration: 30 * 10_000_000 })?;
    session.ResultGenerated(&TypedEventHandler::new(|_, args: windows::core::Ref<SpeechContinuousRecognitionResultGeneratedEventArgs>| {
        if let Ok(args) = args.ok() {
            let r = args.Result()?;
            let conf = r.Confidence()?;
            if r.Status()? == SpeechRecognitionResultStatus::Success && conf != SpeechRecognitionConfidence::Rejected {
                let text = r.Text()?.to_string();
                if !text.is_empty() {
                    // Low confidence is marked with "?": fine for opening or
                    // timers (the pill says what it did), not for closing.
                    let sure = conf != SpeechRecognitionConfidence::Low;
                    *HEARD.lock().unwrap() = Some(if sure { text } else { format!("?{text}") });
                }
            }
            PENDING.store(false, Ordering::SeqCst);
            HEARD_CV.notify_all();
        }
        Ok(())
    }))?;
    Ok(Engine { rec, session, apps })
}

// ---------- grammar ----------

const VENDORS: [&str; 5] = ["microsoft", "google", "adobe", "mozilla", "windows"];

/// The ways an app name can be said: "Google Chrome" -> ["google chrome", "chrome"].
fn speakable(name: &str) -> Vec<String> {
    let lower = name.to_lowercase();
    if lower.starts_with("uninstall") {
        return vec![];
    }
    // Drop "(64-bit)" and the like.
    let mut plain = String::new();
    let mut depth = 0;
    for ch in lower.chars() {
        match ch {
            '(' => depth += 1,
            ')' => depth = (depth - 1i32).max(0),
            _ if depth == 0 => plain.push(ch),
            _ => {}
        }
    }
    let plain = plain.replace('&', " and ").replace('+', " plus ");
    let words: Vec<String> = plain
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '\''))
        .filter(|w| !w.is_empty() && *w != "'")
        .map(String::from)
        .collect();
    // Names with numbers ("Python 3.12") don't say well; skip them unless
    // the number is a whole word like "2077".
    if words.is_empty() || words.len() > 5 || words.iter().any(|w| w.chars().any(|c| c.is_ascii_digit()) && w.len() < 3) {
        return vec![];
    }
    let mut out = vec![words.join(" ")];
    if words.len() > 1 && VENDORS.contains(&words[0].as_str()) {
        out.push(words[1..].join(" "));
    }
    out
}

const ONES: [&str; 19] = [
    "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "eleven", "twelve", "thirteen",
    "fourteen", "fifteen", "sixteen", "seventeen", "eighteen", "nineteen",
];
const TENS: [&str; 8] = ["twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety"];

fn number_words(n: u32) -> String {
    match n {
        1..=19 => ONES[n as usize - 1].to_string(),
        _ if n % 10 == 0 => TENS[(n / 10 - 2) as usize].to_string(),
        _ => format!("{} {}", TENS[(n / 10 - 2) as usize], ONES[(n % 10) as usize - 1]),
    }
}

fn one_of<'a>(items: impl IntoIterator<Item = &'a str>) -> String {
    let mut s = String::from("<one-of>");
    for i in items {
        s.push_str("<item>");
        s.push_str(i);
        s.push_str("</item>");
    }
    s.push_str("</one-of>");
    s
}

const MEDIA: [&str; 18] = [
    "play", "resume", "pause", "stop", "play music", "resume music", "pause music", "stop music", "next", "next song",
    "next track", "skip", "skip song", "previous", "previous song", "previous track", "last song", "go back",
];
/// "close chrome", "quit spotify"; "close this" / "close window" = the window you're on.
const CLOSE_VERBS: [&str; 3] = ["close", "quit", "exit"];
const THIS: [&str; 5] = ["this", "this window", "the window", "window", "it"];

const COFFEE: [&str; 7] =
    ["coffee on", "coffee off", "turn coffee on", "turn coffee off", "turn on coffee", "turn off coffee", "keep awake"];

fn grammar<'a>(lang: &str, apps: impl Iterator<Item = &'a String>) -> String {
    let numbers: Vec<String> = (2..=99).map(number_words).collect();
    let hours: Vec<String> = (2..=12).map(number_words).collect();
    let hour_items = one_of(hours.iter().map(|s| s.as_str()));
    let app_items = one_of(apps.map(|s| s.as_str()));
    let number_items = one_of(numbers.iter().map(|s| s.as_str()));
    let set = r#"<item repeat="0-1"><one-of><item>set a</item><item>start a</item><item>set</item><item>start</item></one-of></item>"#;
    format!(
        r##"<?xml version="1.0" encoding="utf-8"?>
<grammar version="1.0" xml:lang="{lang}" root="command" xmlns="http://www.w3.org/2001/06/grammar" tag-format="semantics/1.0">
<rule id="command" scope="public"><one-of>
<item><ruleref uri="#open"/></item>
<item><ruleref uri="#close"/></item>
<item><ruleref uri="#timer"/></item>
<item>{media}</item>
<item>{coffee}</item>
</one-of></rule>
<rule id="open">{verbs}<ruleref uri="#app"/></rule>
<rule id="close">{close_verbs}<one-of><item><ruleref uri="#app"/></item>{this_items}</one-of></rule>
<rule id="app">{app_items}</rule>
<rule id="timer"><one-of>
<item>{set}timer<item repeat="0-1">for</item><ruleref uri="#duration"/></item>
<item>{set}<ruleref uri="#duration"/>timer</item>
</one-of></rule>
<rule id="duration"><one-of>
<item>one {singular}</item>
<item><ruleref uri="#number"/>{plural}</item>
<item><ruleref uri="#hours"/>hours</item>
<item>half an hour</item><item>an hour</item><item>a minute</item>
</one-of></rule>
<rule id="number">{number_items}</rule>
<rule id="hours">{hour_items}</rule>
</grammar>"##,
        media = one_of(MEDIA),
        coffee = one_of(COFFEE),
        verbs = one_of(["open", "launch", "start", "run"]),
        close_verbs = one_of(CLOSE_VERBS),
        this_items = THIS.iter().map(|t| format!("<item>{t}</item>")).collect::<String>(),
        singular = one_of(["minute", "second", "hour"]),
        plural = one_of(["minutes", "seconds"]),
    )
}

// ---------- running a command ----------

/// Do what was said. Returns the message for the notch (None when the notch
/// shows its own, like "Timer 10 min").
fn run(text: &str) -> Option<String> {
    let t: String = text
        .to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '\'' { c } else { ' ' })
        .collect();
    let t = t.split_whitespace().collect::<Vec<_>>().join(" ");
    let app = APP.get()?;

    if MEDIA.contains(&t.as_str()) {
        if !crate::media::has_session() {
            return Some("Nothing is playing".into());
        }
        let (action, msg) = if t.starts_with("next") || t.starts_with("skip") {
            ("next", "Next track")
        } else if t.starts_with("previous") || t == "last song" || t == "go back" {
            ("prev", "Previous track")
        } else if t.starts_with("pause") || t.starts_with("stop") {
            ("pause", "Paused")
        } else {
            ("play", "Playing")
        };
        crate::media::media_control(action.into());
        return Some(msg.into());
    }
    if COFFEE.contains(&t.as_str()) {
        let on = !t.contains("off");
        let _ = app.emit_to(crate::notch::LABEL, "notch-command", json!({ "type": "coffee", "on": on }));
        return None;
    }
    if t.contains("timer") || t.ends_with("hour") || t.ends_with("hours") {
        return match duration_minutes(&t) {
            Some(minutes) => {
                let _ = app.emit_to(crate::notch::LABEL, "notch-command", json!({ "type": "timer", "minutes": minutes }));
                None
            }
            None => Some(format!("Heard \"{t}\" but no time")),
        };
    }
    for verb in CLOSE_VERBS {
        if let Some(target) = t.strip_prefix(verb).map(str::trim) {
            return Some(if THIS.contains(&target) { close_front() } else { close_app(target) });
        }
    }
    for verb in ["open ", "launch ", "start ", "run "] {
        if let Some(name) = t.strip_prefix(verb) {
            let found = ENGINE.lock().unwrap().as_ref().and_then(|e| e.apps.get(name).cloned());
            return Some(match found {
                Some((id, display)) => match crate::launcher::open_app(id, false) {
                    Ok(()) => format!("Opening {display}"),
                    Err(_) => format!("Couldn't open {display}"),
                },
                None => format!("No app called {name}"),
            });
        }
    }
    Some(format!("Heard \"{t}\""))
}

/// Close the window that was in front when the talk key went down.
fn close_front() -> String {
    let h = HWND(FRONT.load(Ordering::SeqCst) as *mut _);
    if h.is_invalid() {
        return "No window to close".into();
    }
    let exe = crate::launcher::exe_of(h).to_lowercase();
    let mut class = [0u16; 64];
    let n = unsafe { GetClassNameW(h, &mut class) } as usize;
    let class = String::from_utf16_lossy(&class[..n]);
    // Never the desktop, the taskbar or Wisp itself.
    if exe.ends_with("\\wisp.exe") || ["Progman", "WorkerW", "Shell_TrayWnd", "Shell_SecondaryTrayWnd"].contains(&class.as_str()) {
        return "No window to close".into();
    }
    unsafe {
        let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0));
    }
    format!("Closing {}", exe_name(&exe))
}

/// "close chrome": ask every window of that app to close (like clicking X,
/// so apps still ask about unsaved work).
fn close_app(spoken: &str) -> String {
    let found = ENGINE.lock().unwrap().as_ref().and_then(|e| e.apps.get(spoken).cloned());
    let (id, display) = found.unwrap_or_else(|| (String::new(), spoken.to_string()));
    let path = crate::launcher::app_path(&id).map(|p| p.to_lowercase());
    let words: Vec<String> = spoken.split(' ').map(String::from).chain(display.to_lowercase().split(' ').map(String::from)).collect();
    let title_tail = format!(" - {}", display.to_lowercase());
    let mut closed = 0;
    for w in crate::launcher::launcher_windows() {
        let exe = w.exe.to_lowercase();
        let stem = exe_name(&exe);
        let hit = (!id.is_empty() && w.aumid.as_deref() == Some(id.as_str()))
            || path.as_deref() == Some(exe.as_str())
            || (stem.len() >= 3 && (words.contains(&stem) || spoken.replace(' ', "") == stem))
            || w.title.to_lowercase().ends_with(&title_tail);
        if hit {
            unsafe {
                let _ = PostMessageW(Some(HWND(w.hwnd as *mut _)), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
            closed += 1;
        }
    }
    if closed == 0 {
        format!("{display} isn't open")
    } else {
        format!("Closing {display}")
    }
}

/// "c:\\...\\chrome.exe" -> "chrome"
fn exe_name(exe: &str) -> String {
    let file = exe.rsplit('\\').next().unwrap_or(exe);
    file.strip_suffix(".exe").unwrap_or(file).to_string()
}

/// "set a timer for twenty five minutes" -> 25.0; also takes digits.
fn duration_minutes(t: &str) -> Option<f64> {
    if t.contains("half an hour") {
        return Some(30.0);
    }
    if t.contains("an hour") {
        return Some(60.0);
    }
    if t.contains("a minute") {
        return Some(1.0);
    }
    let words: Vec<&str> = t.split(' ').collect();
    let value = |w: &str| -> Option<u32> {
        w.parse().ok().or_else(|| (1..=99).find(|&n| number_words(n) == w))
    };
    for i in 0..words.len() {
        // Two-word numbers first ("twenty five"), then one word.
        let (n, used) = match words.get(i + 1).and_then(|w2| value(&format!("{} {w2}", words[i]))) {
            Some(n) => (n, 2),
            None => match value(words[i]) {
                Some(n) => (n, 1),
                None => continue,
            },
        };
        let unit = words.get(i + used).copied().unwrap_or("minutes");
        let per = if unit.starts_with("sec") {
            1.0 / 60.0
        } else if unit.starts_with("hour") {
            60.0
        } else {
            1.0
        };
        return Some(n as f64 * per);
    }
    None
}

// ---------- settings commands ----------

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceState {
    #[serde(flatten)]
    options: Options,
    /// false if another app owns the hotkey
    ok: bool,
    /// Windows' own speech language, by name.
    system_language: String,
    /// Offline speech languages installed: (tag, name).
    languages: Vec<(String, String)>,
}

#[tauri::command]
pub async fn voice_options() -> VoiceState {
    let (system_language, languages) = std::thread::spawn(|| {
        unsafe {
            let _ = RoInitialize(RO_INIT_MULTITHREADED);
        }
        let system = SpeechRecognizer::SystemSpeechLanguage()
            .and_then(|l| l.DisplayName())
            .map(|s| s.to_string())
            .unwrap_or_default();
        let mut list = Vec::new();
        if let Ok(langs) = SpeechRecognizer::SupportedGrammarLanguages() {
            for l in langs {
                if let (Ok(tag), Ok(name)) = (l.LanguageTag(), l.DisplayName()) {
                    list.push((tag.to_string(), name.to_string()));
                }
            }
        }
        (system, list)
    })
    .join()
    .unwrap_or_default();
    let options = options();
    let ok = !options.enabled || KEY.lock().unwrap().1;
    VoiceState { options, ok, system_language, languages }
}

#[tauri::command]
pub fn voice_set_options(options: Options) -> Result<Options, String> {
    let (_, _, label) = crate::launcher::parse_hotkey(&options.hotkey)
        .ok_or("Use a modifier plus a key, e.g. Alt+` or Ctrl+Shift+Space")?;
    if crate::launcher::current_hotkey_label() == label {
        return Err(format!("{label} already opens the launcher"));
    }
    let next = Options { enabled: options.enabled, hotkey: label.clone(), language: options.language };
    let prev = std::mem::replace(&mut *OPTS.lock().unwrap(), Some(next.clone()));
    if prev.as_ref().is_some_and(|p| p.language != next.language) && PHASE.load(Ordering::SeqCst) == 0 {
        reset_engine(); // rebuilt in the new language on next use
    }
    let hwnd = crate::watcher::hwnd().ok_or("not ready")?;
    let ok = unsafe { SendMessageW(hwnd, WM_SET_VOICE, Some(WPARAM(0)), Some(LPARAM(0))) };
    if ok.0 != 1 {
        *OPTS.lock().unwrap() = prev;
        unsafe { SendMessageW(hwnd, WM_SET_VOICE, Some(WPARAM(0)), Some(LPARAM(0))) };
        return Err(format!("{label} is already used by another app"));
    }
    crate::settings::set("voice", serde_json::to_value(&next).unwrap_or_default());
    Ok(next)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations() {
        assert_eq!(duration_minutes("set a timer for twenty five minutes"), Some(25.0));
        assert_eq!(duration_minutes("timer ten minutes"), Some(10.0));
        assert_eq!(duration_minutes("thirty seconds timer"), Some(0.5));
        assert_eq!(duration_minutes("set a timer for 2 hours"), Some(120.0));
        assert_eq!(duration_minutes("timer for half an hour"), Some(30.0));
        assert_eq!(duration_minutes("timer"), None);
    }

    #[test]
    fn names() {
        assert_eq!(speakable("Google Chrome"), vec!["google chrome", "chrome"]);
        assert_eq!(speakable("Python 3.12 (64-bit)"), Vec::<String>::new());
        assert_eq!(speakable("B&O Audio Control"), vec!["b and o audio control"]);
        assert_eq!(speakable("Cyberpunk 2077"), vec!["cyberpunk 2077"]);
        assert!(speakable("Uninstall Node.js").is_empty());
    }
}
