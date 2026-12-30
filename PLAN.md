# Wisp — my own Windows notch / taskbar / launcher / live wallpaper

Goal: a lightweight replacement for Fenn on a slow laptop. Notch at the top of the screen, Spotlight/Raycast-style Alt+Space launcher, custom taskbar and Start, live wallpaper, voice commands later. No license checks, no paywalls.

## Hard requirements

1. **CPU/RAM friendly.** Laptop is slow. No Electron. No polling loops. Idle should be near zero.
2. **100% my own code, written from scratch.** No forking, no copying from Fenn, NotchPixel (proprietary), Nectar (GPL-3.0) or Coucou (name, mascot, icon and sounds are copyrighted). Other apps are only references for ideas and for how Windows APIs behave. Own design, own name, own assets.
3. **Always reversible.** Every taskbar/wallpaper change must have a one-click restore of the native Windows behavior.
4. **Local only.** Clipboard, files, screen contents never leave the PC. Network only for features the user turns on.

## Stack

- **Tauri v2 + Rust** backend, **React + TypeScript + Vite** UI, **Bun** as package manager. Windows build required.
- Fresh project from the official Tauri template (`bun create tauri-app`), not a fork. License is my choice (my own code).
- Installed and verified: Rust 1.100.1, Bun 1.4.5, VS 2022 C++ Build Tools, WebView2 158.
- Dev commands: `bun install` then `bun run tauri dev`.
- Native work in Rust (Win32 via the `windows` crate): hotkeys, window styles, taskbar, clipboard events, keep-awake, wallpaper layer.

## References (ideas only, no copying)

- Fenn (https://fenn.click/): closed source. 21 tools, notch, taskbar, Start, Alt+Space launcher, Hey Fenn voice (locked for supporters).
- NotchPixel (https://notchpixel.com/): paid, closed source. Notch, clipboard history, file shelf, game strip, mic-mute hotkey, taskbar replacement.
- Nectar (https://github.com/kua8/Nectar): open source, GPL-3.0. Do NOT copy or fork. Its feature list (music, control center, calendar, shelf, dock, Smart/Peek visibility) is a useful checklist only.
- Coucou (https://github.com/Louis-CFM/coucou): MIT code, copyrighted assets. Look at its Tauri/Windows notch and offline voice dictation approach only.

## Phases

### Phase 0 — Scaffold
- [x] Install C++ Build Tools, confirm `bun create tauri-app` template builds and runs
- [x] Pick the app name (own name, not Fenn/Nectar/Coucou) and set up git — **Wisp**, id `com.wisp.app`
- [x] Measure idle CPU/RAM of the empty app in Task Manager and write the numbers here (baseline)

**Baseline (2026-11-29, empty template, release build, 800×600 window, 12 logical cores):**

| Metric | Value |
|---|---|
| Idle CPU (60 s, after 30 s settle) | 0.06 % total |
| RAM, private (Task Manager "Memory") | 171 MB — wisp.exe 5 MB + 6 WebView2 processes 166 MB |
| Working set | 396 MB (shared WebView2 pages counted per process) |
| wisp.exe size | 4.4 MB |
| First release build | 4 m 20 s compile (+ crate download) |

Note: WebView2 is most of the RAM. Phase 1 should check whether one shared webview / fewer windows keeps this down.

### Phase 1 — Notch (all new code)
- [x] Frameless, transparent, always-on-top window at top-center (no taskbar entry)
- [x] Hover to expand, leave to collapse, spring animation, hidden = no rendering
- [x] Hide over fullscreen apps; multi-monitor and DPI aware (notch follows the primary monitor; a monitor picker can come later)
- [x] Timer / Pomodoro
- [x] Clipboard history: text + images, pinning, event-based (no polling)
- [x] Notes saved as Markdown files
- [x] Coffee toggle (keep PC awake)
- [x] Media widget (Windows media session), file shelf (drag in/out checked by hand by the user)
- [x] Color picker, screenshot / region snip
- [x] Tray icon with Quit (added: there was no other way to close Wisp)

**How the notch works (Phase 1, part 1):**
- One fixed 480×220 window; a Win32 window region limits drawing and clicks to the visible shape, so the rest is click-through. The region grows before the expand animation and shrinks after the collapse ends.
- Expand/collapse animates `clip-path` (no layout work): 400 ms open, 250 ms close, `cubic-bezier(0.2, 0, 0, 1)`, no bounce. Reduced-motion turns it off.
- Fullscreen hide: a hidden watcher window registers as an appbar (`ABM_NEW` only, no space reserved, removed on quit) and gets `ABN_FULLSCREENAPP` from the shell. It also re-centers the notch on `WM_DISPLAYCHANGE`. No polling.
- Notch never takes focus when shown. Timer runs one timeout to the end; its 1 s display tick only runs while the timer is running and the notch is on screen.

**Idle after Phase 1 part 1 (2026-11-29, release build, collapsed, nothing running):** 0.03 % CPU, 160 MB private RAM (wisp.exe 5.6 MB + WebView2 155 MB). Better than the baseline because the window is smaller.

**Phase 1, part 2: clipboard + notes:**
- Notch is now 460×280 expanded, with Home / Clipboard / Notes tabs in the top strip (clipped away when collapsed).
- Clipboard: `AddClipboardFormatListener` on the watcher window. Reading waits 150 ms after each change (one-shot timer), because opening the clipboard mid-write made other apps' copies fail (3/20 → 0/30 after the fix). Keeps 60 items / 15 images; unpinned items are memory-only (images as PNG in `%LOCALAPPDATA%\com.wisp.app\clipboard`, wiped on start); pinned ones saved to `pinned.json`. Skips content marked private by password managers. UI only fetches while the tab is open.
- Notes: Markdown files in `Documents\Wisp Notes`, first line = title, autosave 400 ms after typing, delete goes to the Recycle Bin.
- Focus: WebView2 activates the window on any click (WS_EX_NOACTIVATE doesn't stop it), so a WinEvent hook remembers the last other app with focus, and collapsing hands focus back. Checked: Calculator → Wisp → Calculator; Ctrl+V after a clipboard click goes to your app. The notch stays open while you type in a note; Esc or clicking elsewhere closes it.

**Idle after Phase 1 part 2 (2026-11-29, release build, collapsed):** 0.01 % CPU, 162 MB private RAM. Unchanged.

**Phase 1, part 3: media + shelf:**
- Media: WinRT `GlobalSystemMediaTransportControlsSessionManager` on its own MTA thread; subscribes to current-session / media-properties / playback-info change events and pushes a snapshot only when it changes. Album art is re-read only on track change. Card on Home (art, title, artist, prev / play-pause / next); the pill shows the art while playing. Checked with Media Player: title, play → pause icon → back.
- Shelf: 4th tab. Dropping files on the pill opens the shelf (Tauri drag-drop events); only paths are stored (`shelf.json`, max 40, missing files dropped). Drag out = native OLE `DoDragDrop` with the shell's own data object, **copy or link only, never move**; the notch holds still during the drag. Double-click opens, folder button reveals, × removes from shelf (never deletes the file).
- Not verified on screen: dropping files in and dragging them out (the test tool can't drive a cross-app drag).

**Idle after Phase 1 part 3 (2026-11-29, release build, collapsed):** 0.03 % CPU, 162 MB private RAM. Unchanged.

**Phase 1, part 4: color picker + snip, shelf fixes:**
- One native overlay (`tools.rs`): the screen is captured once with GDI and shown frozen in a topmost borderless window over all monitors. Picker: loupe (15×15 px at 8×) with live hex; click copies `#RRGGBB`. Snip: screen dims, drag a box (click = whole monitor); PNG saved to `Pictures\Wisp Screenshots` and copied as an image. Esc / right-click cancels; auto-cancel after 60 s. Runs on its own thread, nothing when idle.
- The notch is removed from the capture by setting an empty window region (instant). Hiding it showed a fading ghost, and turning DWM transitions off broke WebView2's hover, so neither is used.
- After the overlay, the page can miss the mouse-enter (it never saw the leave), so a mouse-move while not hovering also opens the notch.
- Tools tab: Pick color / Snip screen, last color as HEX / RGB / HSL (click to copy), last 12 colors (localStorage), last snip with Open / Show in folder / Add to shelf. The pill flashes "Copied #…" / "Snip copied".
- Shelf: **Add** button / "Choose files…" opens the standard Windows file picker (multi-select). While files are dragged over the notch it stays open for the whole drag (user report: it closed as soon as the pointer left the pill).
- Checked on screen: picker (loupe, copy), snip (selection, size label, saved file, clipboard image), Esc cancel, re-open after cancel, Add dialog. During testing, the tool once started two extra overlay runs that I couldn't reproduce afterwards (most likely the test tool's own input); watch for it.

**Idle after Phase 1 (2026-11-29, release build, collapsed):** 0.02 % CPU, 158 MB private RAM (wisp.exe 5.6 MB + WebView2 152 MB). Phase 1 done; no idle regression from the baseline.

### Phase 2 — Alt+Space launcher (daily-use priority)
Spotlight/Raycast-style single box that does many things. Own design and code.
- [x] Global hotkey Alt+Space, fast show/hide, hidden window kept warm (configurable hotkey: part 2)
- [x] Search apps, files, open windows, Windows settings
- [x] Prefix filters: `a:` apps, `f:` files, `s:` settings, `w:` windows
- [x] Inline math and unit conversion ("15% of 80", "5 km in miles")
- [x] Quick actions: `timer 10m`, `note: ...`, `coffee on`, lock, sleep, restart (sleep / restart / shut down / sign out ask for a second Enter)
- [x] Clipboard history via `c`
- [x] Web search via `g ...`
- [x] Result actions: Open, Run as admin, Open folder, Pin
- [x] File index built once, updated by file-change events only
- [x] Pin results, configurable hotkey
- [x] Plugin folder: one folder per extra command (2026-11-29, see below)

**Phase 2, part 1 (2026-11-29):**
- Hotkey: `RegisterHotKey` on the existing watcher thread (no polling). Tray menu also has "Open launcher" in case Alt+Space is taken.
- Launcher window: created hidden at startup, opens on the monitor with the cursor, closes on Esc / click outside / after an action. Hidden → WebView2 memory target Low. (`TrySuspend` was tried but the page stayed frozen after `Resume`, so it's not used.) Focus is moved into the page after showing; the "lost focus" hide ignores the first 400 ms and focus moving inside the window.
- Sources: apps = `shell:AppsFolder` (desktop + Store apps), read when the launcher opens and cached 10 min; icons only for the top results, cached; windows = EnumWindows (visible, not cloaked, not tool windows); settings = own list of ~45 `ms-settings:` pages. Ranking: own fuzzy score + usage count (localStorage).
- Math: own parser (no `eval`), `%`, `^`, sqrt/sin/cos/log…, "x% of y". Units: length, mass, volume, time, speed, data, temperature.
- `launcher_open_uri` only allows `ms-settings:` and `https://` links.
- Wisp is now single-instance (named mutex), and closing the notch window quits it cleanly (the hidden launcher no longer keeps it alive).
- Checked on screen: open from tray, math, units, app search with icons, settings search, `timer 2m` → notch, launching Calculator, Esc clear/close, `c` prefix. Not checked: the real Alt+Space key press (the test tool may not send it), Run as admin, Open folder, web search, lock/sleep/restart.

**Idle after Phase 2 part 1 (2026-11-29, release, collapsed notch + hidden launcher):** 0.01 % CPU, 199 MB private RAM (+41 MB for the warm launcher). If RAM gets tight, the launcher can be created on first use instead.

**Phase 2, part 2 (2026-11-29):**
- File search (`f:`, plus the top 3 files in normal search once indexed). Folders: Desktop, Documents, Downloads, Pictures, Music, Videos (OneDrive-redirected ones included). Skips `node_modules`, `target`, `.git`, dot-folders, AppData, hidden/system items and symlinks/junctions (OneDrive cloud files are kept: they're reparse points but not links). Max 300k entries.
- Index is off until the first `f:`; built once on a low-priority thread, saved to `file-index.txt`. One `ReadDirectoryChangesW` watcher thread per folder (blocked in the kernel, no polling) applies adds/removes/renames; overflow → rescan that folder; saved on exit when changed. On later starts the saved index loads and one low-priority rescan runs after 2 min. Checked: create → in index, delete → gone. Current index: 552 items (the other ~14k files in Downloads are build output / node_modules).
- File actions: Enter open, Ctrl+O show in folder, Ctrl+S add to shelf, Ctrl+P pin.
- Pins (apps, settings, files) show first when the box is empty and get a ranking boost; stored in localStorage.
- Hotkey: `hotkey ctrl+space` in the launcher changes it (any modifier + letter/digit/F1–F12/Space/`); saved in `settings.json`; if the new combo is taken, the old one is restored. Checked: Alt+Space → Ctrl+Alt+K → Alt+Space.
- Fixes: the notch was hidden by a false "fullscreen app" signal (the shell reports the desktop/taskbar as fullscreen on some PCs) → now only hides when the foreground window really covers its monitor. Launcher ignores Enter/clicks in the first 300 ms after opening and auto-repeated Enter, after the launcher ran Chrome and a Steam game (Cyberpunk 2077) once each during automated testing (cause not pinned down; those usage entries were removed).

**Idle after Phase 2 (2026-11-29, release, file index loaded + 6 watchers):** 0.01 % CPU, 213 MB private RAM (WebView processes vary ±15 MB between runs; wisp.exe itself 11 MB).

### Phase 3 — Live wallpaper (heaviest, needs guardrails)
- [x] Play MP4/WebM/GIF behind desktop icons (WorkerW technique; 24H2+ layout inside Progman checked on this PC, older top-level WorkerW path untested)
- [x] Hardware video decoding, capped at 15–24 fps by default (20 fps default; 15/20/24/30/own rate)
- [x] Auto-pause: any maximized/fullscreen window, games, battery power, screen lock (+ display off)
- [x] Wallpaper library folder + simple picker in settings
- [x] One-click "back to static wallpaper"
- [x] Measure CPU/GPU while playing and note it here

**Phase 3 notes (2026-11-29):**
- Player = a WebView window made a child of the shell's desktop window, placed right below the icon layer (SHELLDLL_DefView). Created only when the live wallpaper is on, destroyed when off. Your Windows wallpaper setting is never written: "Off" (and quitting Wisp) destroys the window and redraws the desktop. Checked: registry wallpaper path/style/type identical before and after; normal wallpaper visible after Off and after quit; it resumes by itself on the next start if it was left on.
- Video decodes in Chromium (GPU where the codec allows); with a cap, frames are copied to a canvas at the cap rate and the `<video>` itself is `display:none`. GIFs use `<img>`.
- Pause signals, all events: window hooks (foreground/minimize/show/hide/location, only installed while the wallpaper is on, debounced 250 ms), `WM_POWERBROADCAST` (AC/DC, display state), `WM_WTSSESSION_CHANGE` (lock). Click-through overlays (WS_EX_TRANSPARENT, e.g. Game Bar / capture frames) don't count as covering. Checked: playing → paused at 0.01 % CPU when a window covered the screen. Battery / lock / display-off paths are wired but not tested on screen.
- Library: `Videos\Wisp Wallpapers` (asset protocol scope limited to that folder); "Add video or GIF…" copies files in. Test clips there: `Wisp test loop.webm` (VP8 720p 24 fps, made locally with WebCodecs) and `.gif`.
- New Settings window (tray → Settings…, or "settings" in the launcher): live wallpaper on/off, library, fps, pause options, launcher hotkey. Exists only while open.

**Measured while playing `Wisp test loop.webm` (720p, 24 fps, VP8) on this laptop:**

| Mode | Wisp CPU (all 12 cores) | Wisp GPU (all engines) | RAM private |
|---|---|---|---|
| 20 fps cap (canvas) | 1.9 % (GPU process 0.75, player 0.98) | — | — |
| Video's own rate (24 fps) | 1.7 % (GPU process 0.82, player 0.74) | ~8 % | ~318 MB total (+~100 MB while on) |
| Paused (window covers screen) | 0.01 % | — | — |
| Off | 0.03 % idle, 200 MB (same as Phase 2) | — | — |

The cap costs a little more than it saves on a 24 fps clip (canvas copy); it pays off on 30/60 fps wallpapers, which is why 20 fps stays the default.

### Phase 4 — Start menu + taskbar polish

> Removed 2026-12-08: the island bar, its Start panel, quick settings and previews are gone. The user wanted the real Windows taskbar restyled instead of a second bar (see "Dock style for the real taskbar" below). Notes kept for history.

- [x] Custom Start menu with app groups the user defines
- [x] Taskbar/dock: own always-on-top bar, running-window icons, live previews, quick settings
- [x] Auto-hide in fullscreen, always-available restore of native taskbar (the native taskbar is never touched, by the user's choice)

**Phase 4 part 1 (2026-11-29). Decisions: Island style; keep the Windows taskbar for now; Start opens from Wisp's button (Win key unchanged).**
- Island bar (`bar.rs`, `src/bar`): its own window, off by default, created only while on (Settings → Island taskbar). Floats centered just above the Windows taskbar; a window region keeps everything except the island (and an open right-click menu) click-through.
- "Keep maximized windows above the bar" reserves a 60 px bottom strip via the existing watcher appbar (`ABM_QUERYPOS`/`ABM_SETPOS`, so it stacks above the Windows taskbar). Released on Off and on quit. Checked: work area 1032 → 972 when on, back to 1032 after quit, re-reserved on next start.
- Pins (user report: only running apps showed): the bar has its own pin list (`wisp.bar.pins`). First run imports the Windows taskbar's pinned shortcuts (`…\Quick Launch\User Pinned\TaskBar\*.lnk`, targets resolved with IShellLink; read-only, Store-app pins aren't shortcuts so they're skipped). Right-click any app → Pin to bar / Unpin from bar; pinned apps that aren't running open on click (shortcut, exe path or Store app id). "File Explorer" (shell-location shortcut) is matched to explorer.exe. Checked: Brave, File Explorer, Chrome, Edge, VS Code imported; running Explorer merged into its pin; pin + unpin Calculator.
- Buttons: pinned apps + running windows grouped by exe; Store apps grouped by their AppUserModelID (read from the window's property store) so they get their real icon. Click = focus; click again = minimize (uses the watcher's "last other foreground window"); several windows = cycle. Right-click menu: the app's windows (focus / close), New window, Unpin.
- Window list updates from WinEvent hooks (destroy/show/hide, name change, foreground, minimize), debounced 120 ms, installed only while the bar is on. Volume via a Core Audio change callback on a parked thread; battery via `PBT_APMPOWERSTATUSCHANGE`. Clock re-renders once a minute.
- Hides over real fullscreen apps (same check as the notch). Start button opens the launcher as a Start panel above the island (pins, all apps A–Z, Lock / Sleep / Restart / Shut down with a second click to confirm).
- Checked on screen: bar appears, icons (incl. Store apps after the fix), Start panel, click Brave → front, click again → minimized, click → restored, strip reserve/release.

**Idle with the island bar on (2026-11-29):** 0.04 % CPU, 244 MB private RAM (+~44 MB for the bar's renderer). Off: unchanged from Phase 3.

**Phase 4 part 2 (2026-11-29):**
- Live previews: hover a bar button 450 ms → a card with each window's title, × close and a live thumbnail. Thumbnails are DWM thumbnails (`DwmRegisterThumbnail` into the bar window at the slot rects; DWM keeps them live, no CPU in Wisp); unregistered when the card closes. Click a slot to switch. Checked with Brave.
- Quick settings (click clock / battery / volume): Wi-Fi and Bluetooth toggles (WinRT `Windows.Devices.Radios`) with the network name, laptop brightness slider (WMI `WmiMonitorBrightness(Methods)`; uint32 args must be VT_I4), volume slider + mute, links to Windows quick settings and Settings. Read only when opened. Checked: state shown, brightness 40 → 45 → 40 confirmed by WMI; Wi-Fi/Bluetooth toggles not clicked on screen.
- Start home is now a tile grid: Pinned + the user's own groups (New group, Rename (or double-click), Delete with confirm, Add apps mode where Enter/click adds instead of opening, × to remove a tile) + All apps. Stored in localStorage (`wisp.start.groups`). Checked: create "Study", add VS Code, delete.
- Fix: one stylesheet serves all windows, so the bar's generic class names (`.start`, `.status`…) clashed with the launcher/notch; bar classes are now `bar-*`.

**Idle with the island bar on after part 2:** 0.03 % CPU, 260 MB private RAM.

### Phase 5 — Voice commands
- [x] Offline, on-demand only (hold a key to talk; no always-listening mic)
- [x] Commands: open app, set timer, play/pause, coffee on/off
- [x] Windows built-in speech recognition first; offline model later if needed

**Phase 5 (2026-11-29).**
- `voice.rs`: hold the talk key (default **Alt+`**, the key under Esc; Ctrl+Alt+Space was already taken by another app here), say a command, let go. Off by default; Settings → Voice commands has the switch and the key.
- Recognition is Windows' own offline engine (WinRT `SpeechRecognizer`, OneCore en-US/en-IN) with an SRGS grammar built from the Start-menu app names, so only these phrases can match: "open/launch/start/run <app>" (also without the vendor: "chrome", "edge"), "set a timer for ten minutes" / "thirty seconds timer" / "half an hour", "play / pause / next song / previous track", "coffee on/off". Nothing leaves the PC.
- The mic is only open while the key is held. Key release is checked by a 40 ms timer that runs only during the hold (RegisterHotKey has no key-up). After release Wisp waits up to 2 s for a phrase still being decoded. Start/stop have a 4 s timeout; a wedged recogniser is thrown away and rebuilt (it hung once in testing).
- Low-confidence matches aren't run; the pill shows "Not sure: …?" instead (in testing "coffee on" came back as "coffee off" at low confidence).
- Notch pill: "Getting ready…" (first use, ~1.7 s to build the grammar), "Listening…" with a red dot, then the words live as they're recognised, then the result ("Opening Calculator", "Timer 10 min", "Didn't catch that").
- Recogniser is built on first use and freed after 2 quiet minutes. While loaded: ~5 MB in Wisp plus Windows' SpeechRuntime (~21 MB).
- Checked on screen with Windows TTS played through the speakers while the key was held (injected key events): "open calculator" opened Calculator (high confidence), "set a timer…", "coffee on/off", "pause" ("Nothing is playing") all recognised and routed. TTS at low volume gave low confidence, so real-voice accuracy still needs the user's own test.

**Idle with voice on (not in use) and the island bar on:** 0.01 % CPU, 253 MB private RAM (unchanged).

### After Phase 5 — Daily use (2026-11-29)
- [x] App icon: the Wisp flame (source `src-tauri/icons/wisp.svg`, set generated with `bun tauri icon`), replacing the Tauri default.
- [x] Installer: `bun run tauri build` makes `src-tauri/target/release/bundle/nsis/Wisp_<version>_x64-setup.exe` (~1.8 MB, NSIS, per-user, no admin). Installs to `%LOCALAPPDATA%\Wisp`, adds Start menu + desktop shortcuts and an Installed apps entry. Settings/data stay in `%LOCALAPPDATA%\com.wisp.app`.
- [x] Start with Windows (`startup.rs`): Settings switch, off by default. On = one value `Wisp` under `HKCU\...\CurrentVersion\Run` pointing at the running exe (also clears Task Manager's "disabled" mark); off = removes it. Settings warns if the entry points at another copy or if this is a dev build. The uninstaller removes the entry (`src-tauri/windows/hooks.nsh`).
- Note: Claude Code runs inside the Claude app's MSIX sandbox, so anything it launches writes AppData/HKCU into `%LOCALAPPDATA%\Packages\Claude_*\LocalCache` instead of the real locations. The user installs with `scripts/install-wisp.cmd` (double-click in Explorer), which copies those test-time settings over if the user has none, then runs the installer.
- Checked: silent install/uninstall (in the sandbox) created and removed the files, shortcuts and Installed apps entry; installed Wisp ran from the Start menu shortcut with the new icon; the Settings switch wrote the right Run value and removed it again.
### Taskbar replacement (2026-11-29)

> Removed 2026-12-08 together with the island bar (hide mode, tray stand-in). Wisp undoes a leftover hidden taskbar from these versions on start and with `--restore-taskbar`.

User asked for Wisp's bar to replace the Windows taskbar, not sit on top of it.
- [x] `taskbar.rs`: Settings → Island taskbar → "Replace the Windows taskbar", or right-click the bar → Hide/Show Windows taskbar. Hiding = taskbar set to auto-hide (frees its screen space) + its windows hidden; a WinEvent hook on Explorer's process (show events only) re-hides it if Explorer shows it; "TaskbarCreated" (Explorer restart) re-applies. The bar then sits at the bottom edge with its own 60 px strip.
- [x] Reversible: the user's own auto-hide setting is saved first (`taskbarRestore` in settings.json). Turning it off, the bar menu, quitting Wisp, `wisp.exe --restore-taskbar` (run by the uninstaller) all show it again and restore the setting. Startup restores it if a previous run didn't.
- Checked on screen: hide → taskbar gone, work area 1020 (bar strip only), mouse at the bottom edge doesn't bring it back, Windows Start opens from the bar's button. Restore via bar menu → visible, auto-hide off, work area 972 (taskbar + bar). Quit → back (1032). Restart → hidden again. Force-kill → Explorer shows it again by itself (auto-hide left on); `--restore-taskbar` → fully back.
- [x] Tray icons (`tray.rs`): while replacing, Wisp registers a hidden "Shell_TrayWnd" window above Explorer's (Explorer's hidden taskbar is pushed to the bottom of the z-order; restore puts it back on top) and broadcasts "TaskbarCreated", so apps re-send their Shell_NotifyIcon data to Wisp. Every message is also passed on to Explorer (it keeps its own copy; app-bar and other shell messages are answered by Explorer). Icons are converted to PNG when they change; the bar shows them only behind a ^ button (user didn't want them on the bar itself). Left/right/double clicks are sent to the app like the Windows tray does (callback message, NIN_SELECT / WM_CONTEXTMENU for version-4 icons).
- Checked: 15 icons arrived (WhatsApp needed a fix: GUID icons send updates without a window handle), right-click on Wisp's own icon opened its tray menu and "Settings…" worked, left-click on WhatsApp opened its window. Switching back gave Explorer all icons. Apps that ignore "TaskbarCreated" (here NVIDIA and two HP helpers) only appear after they restart.

**Idle with the bar replacing the taskbar (tray host on):** 0.03 % CPU, 250 MB private RAM.
### Launcher plugins (2026-11-29)
- [x] `plugins.rs`: one folder per command in `Documents\Wisp Plugins`, each with a `plugin.json`: `name`, optional `keyword`, `description`, `icon` (image in the folder), and either `open` (link, file or folder) or `run` + `args` (program started in the plugin's folder, console hidden unless `window: true`). `{query}` = text typed after the keyword (URL-encoded inside links), `%VARS%` expanded. `output: "notch"` shows the first printed line in the notch, `"copy"` copies it (30 s limit, then the program is stopped). `confirm: true` asks for a second Enter.
- Launcher: plugins match by name or keyword; "yt cats" runs YouTube search with "cats"; picking a plugin that needs text fills in "yt " first. A broken plugin.json shows as a result with the error ("Can't load: …"), Enter opens the folder. "Wisp plugins folder" result and Settings → Launcher plugins → "Open plugins folder" create the folder the first time with a README and three examples (YouTube search, Downloads folder, copy today's date).
- Nothing runs in the background: the folder is read when the launcher opens; waiting for an output plugin blocks a short-lived thread in the kernel (no polling).
- Checked on screen: folder created with examples; "date" → notch "Copied: 2026-11-29"; "yt" → Enter fills "yt ", "yt lofi beats" → "Search YouTube: lofi beats"; broken JSON → error shown; "Downloads folder" opened Explorer at Downloads.

**Idle with plugins (launcher closed):** 0.05 % CPU, 251 MB private RAM (unchanged).

### Dock style for the real taskbar (2026-12-08)
User: change the design of the existing Windows taskbar (like Fenn does), don't hide it. Choices: dock only (tray/clock hidden; time and battery are in the notch), icon zoom on, remove Wisp's bar, own code only (open-source projects used as reference, no GPL code copied).
- [x] `src-tauri/tap/wisp_tap.cpp` (C++/WinRT, ~500 lines) builds `wisp_tap.dll`; `build.rs` compiles it with MSVC and `dock.rs` embeds it. Wisp writes it next to the exe as `tap\wisp_tap-<build id>.dll` and loads it into the Explorer that owns `Shell_TrayWnd` with `InitializeXamlDiagnosticsEx` (Microsoft's public XAML Diagnostics API; endpoint name must be `VisualDiagConnection<n>`, an empty diagnostics-DLL argument).
- The add-on gets the taskbar's XAML tree (Windows 11 build 26300: `Taskbar.TaskbarFrame` > `RootGrid` > `TaskbarBackground` (`BackgroundFill`, `BackgroundStroke`) + `TaskbarFrameRepeater` (a full-width `ItemsRepeater` holding Start, Search, Task View, apps) + `ScreenEdgeStroke`; `SystemTray.SystemTrayFrame` beside it) and restyles it in place: background, top line, tray and widgets button collapsed; a rounded `Border` (the system's own taskbar brush, 14 px corners, 3 px gaps) inserted behind the buttons and sized to them after each layout pass; icons (`#Icon`) scale up to 1.4x by pointer distance (cosine falloff, composition implicit animation, 110 ms) via a handled-events-too `PointerMoved` on the row.
- Every change is a local value (cleared with `ClearValue`) or an element it added, so off = exactly the normal taskbar, no restart. Errors are caught (never reach Explorer) and logged to `%TEMP%\wisp-tap.log`. `WM_TAP_DUMP` writes the tree + counters to `%TEMP%\wisp-taskbar-tree.txt` for new Windows builds.
- Control: a message-only window `WispTapWindow` on the taskbar's XAML thread (set flags, dump, version). A newer copy retires the older one in the same Explorer (Wisp updated). Explorer restart (`TaskbarCreated`) → re-load after 2 s. Quit / `--restore-taskbar` (uninstaller) → off. Settings → Taskbar style: switch, icon zoom, "Restart Explorer" (Restart Manager, two clicks) as the last resort. First run after the update turns it on if the old island bar was in use.
- Removed: `bar.rs`, `tray.rs`, `taskbar.rs`, `qs.rs`, `src/bar`, the launcher's Start panel (`StartGrid.tsx`). The notch's battery moved to `power::power_status`.
- Windows Defender flagged the first build as `Trojan:Win64/DLLHijack.MK!MTB` (machine-learning false positive, common for tools that load into Explorer). The user added folder exclusions for `src-tauri	arget` and `%LOCALAPPDATA%\Wisp`.
- Checked on screen: dock pill around Start…last app, tray/widgets gone, icons zoom with neighbours and settle back; quit → normal taskbar; restart → reuses the loaded copy; `--restore-taskbar` → normal. Counters: zero callbacks over an idle minute. Settings card: switch off → normal taskbar with tray/clock/widgets, on → dock; zoom checkbox off/on; Restart Explorer (two clicks) → fresh Explorer with only the current add-on, dock re-applied by itself. Note: Restart Manager starts the new Explorer as a child of Wisp. With the tray hidden, Wisp's settings open from the launcher ("wisp settings").

**Idle with the dock on:** Wisp 0.03 % CPU, 201 MB private RAM (−50 MB: no bar window). Explorer 31–63 ms per 45 s with the style off vs 78 ms on (under 0.02 % either way).

### Dock v2: glass, themes, tray on hover (2026-12-08)
User: "good but not better than other apps"; wants Fenn's customizable themes and macOS glassmorphism. Picked: bigger icons / real dock look, tray on hover, bounce + nicer motion, themes.
- [x] Glass: the pill is an `AcrylicBrush` (HostBackdrop, so it blurs the wallpaper behind the taskbar) with a 1 px top-lit edge. Radius 15 = hover highlight 12 + 2 px inset + 1 px border (better-ui concentric rule).
- [x] Real dock look: icons 28 px (Windows: 24), rounder hover highlights, 5 px dots under running apps instead of the dash, search box shrunk to an icon (its text and fill layer hidden; no Windows setting changed). Recycled buttons the repeater parks at x = -10044 are ignored when sizing the pill.
- [x] Tray on hover: tray + clock hidden until the mouse reaches the bottom-right 56 px; then they slide up as their own glass pill and slide away 0.7 s after the mouse leaves (a timer checks the cursor only while the tray is out, because leaving the taskbar quickly doesn't always send PointerExited).
- [x] Motion: a soft bounce (9 px, 650 ms, composition) when an app's running indicator appears (not for apps already open when the add-on loads); zoom 140 ms ease-out, capped so icons never clip at the taskbar's top edge; all of it off when Windows' "Animation effects" is off.
- [x] Themes: Settings -> Taskbar style -> Theme: Dark glass, Light glass, Clear glass, Violet glass, Midnight, Custom (colour, tint strength, corners 0-22, icon size 24-32, glass on/off, zoom, bounce, dots, search icon, tray on hover). Changes show on the taskbar right away (WM_COPYDATA theme string, saved after a 200 ms pause). Light tints switch the taskbar's own glyphs to their dark version (RequestedTheme), dark tints to light.
- Cleanup is step by step (one failure can't leave the rest applied); stopping a composition animation that never ran no longer throws.
- Checked on screen: all presets live on the real taskbar, light glass with dark glyphs, icon size 28 -> 32 -> 28, tray slides in at the corner and away after leaving, zoom, bounce counter after opening Notepad.

**Idle with dock v2:** Wisp 0.02 % CPU, 197 MB; Explorer 0.03 %; add-on counters unchanged over an idle minute.

### Dock v3: fixes from daily use (2026-12-08)
User report: after quitting Wisp the taskbar was broken (huge icons, "Search" over its icon); hovering made icons "vibrate like drums"; animation laggy/jittery.
- [x] Quit broke the taskbar: Windows' templates set many sizes (icon 24 px, search box width) as local values, and turning off used `ClearValue`, which wiped them. Now every change records `ReadLocalValue` first and puts exactly that back (bindings re-bound). Properties whose original is a template binding are never touched (it can't be restored from outside); the rounder hover highlight is now set on the button's own `CornerRadius`, which the highlight follows.
- [x] Search icon: squeezing the search box flipped its internal mode and it stayed icon-only after restore. Now the add-on switches Windows' own "Search icon only" setting (`HKCU\...\Search\SearchboxTaskbarMode` = 1) from inside Explorer, after saving the user's value under `HKCU\Software\Wisp\Taskbar`, and puts it back when the dock turns off. Wisp restores the saved value itself if the add-on isn't loaded (Explorer restarted, uninstall).
- [x] "Drums": Windows rebuilds a button's running indicator on hover, which looked like an app launch and bounced the icon. Bounce now only when a button goes from not running to running (checked against the last refresh).
- [x] Jitter: zoom restarted a short animation on every mouse move. Now each icon's scale is a composition expression of the dock's pointer X and zoom amount (a property set); the pointer only updates two numbers and the compositor recomputes every frame; only entering/leaving animates the amount (140/200 ms).
- Checked on a fresh Explorer: dock on -> hover back and forth: 0 bounces; open Calculator: 1 bounce; quit Wisp -> taskbar identical to untouched (search label at x=712 before and after, box 224 px, icons 24 px, tray/clock back), search setting 2 -> 1 -> 2, saved copy deleted, no restore errors logged.

**Idle with dock v3:** Wisp 0.02 % CPU, 199 MB. Explorer's own background use was higher during this test (~600 ms per 40 s with the style off), and dock on / glass on / zoom on made no measurable difference; add-on counters unchanged over idle minutes.

### Notch panels, music, tray in the dock (2026-12-09)
User shared a NotchPixel reel (ideas only, nothing copied) and picked: controls panel, widgets panel, music with album art, tray inside the dock, and everything that the dock hides (tray, Wi-Fi, Bluetooth, brightness, sound) reachable from the notch.
- [x] Controls tab (`controls.rs`, `ControlsTab.tsx`): Wi-Fi (network name), Bluetooth, mic mute (Core Audio capture endpoint), power mode (powrprof overlay: efficiency / balanced / performance), brightness (WMI) and volume sliders, "Tray icons" (the add-on slides the real tray out for 4 s, WM_TAP_SHOW_TRAY) and "Night light, Focus..." (opens Windows quick settings: there's no public API to switch those two). Read when the tab opens, written when touched.
- [x] Widgets tab (`widgets.rs`, `WidgetsTab.tsx`): date, week strip, ISO week; CPU / RAM / network graphs from GetSystemTimes, GlobalMemoryStatusEx and GetIfTable2 (hardware adapters only), sampled once a second only while the tab is open; weather from Open-Meteo only after the user types a city (only the city name is sent; refreshed at most every 30 min).
- [x] Music: an equalizer (3 bars, CSS transform, only while playing, still under reduced motion) next to the album art in the collapsed pill; the Home media card is tinted with the cover's colour (averaged once per song from a 24x24 canvas).
- [x] Tray inside the dock: Settings -> Tray and clock: slide in at the corner / inside the dock (one long glass bar, 8 px from the screen sides, tray at its right end) / hidden.
- [x] Open notch widened to 500 px so the 7 tabs fit (17 px tabs, 14 px icons).
- [x] Add-on updates: Explorer can refuse a second visual-tree watcher (E_UNEXPECTED, seen in a 10-hour-old Explorer after many loads). A new copy now watches alongside the old one when allowed (old hands over on the first element), otherwise asks it to step down and retries for 5 s; Wisp waits for the new version to answer and otherwise shows "Restart Explorer to update the dock" in the notch.
- Checked on screen: controls tab with real values (power mode cycled and confirmed with PowerGetEffectiveOverlayScheme, mic muted/unmuted; Wi-Fi/Bluetooth not toggled to keep the connection), widgets tab, Open-Meteo responses, Tray icons button, tray-in-dock via the Settings dropdown, handover from one build to the next in a fresh Explorer. Not checked on screen: the album-art tint and equalizer (nothing was playing).

**Idle:** Wisp 0.02 % CPU, 200 MB; Explorer 0.07 %.

### The Windows tray and quick settings in the notch (2026-12-09)
User: move the whole tray bar and Windows' quick settings panel into the notch, not just its features. Windows can't move its own tray/flyout, so it's rebuilt in the notch's System tab (the old Controls tab).
- [x] Tray icons: the add-on puts a watch-only WH_CALLWNDPROC hook on the taskbar's thread and relays every Shell_NotifyIcon WM_COPYDATA to Wisp's watcher window ('WTRY'); `tray.rs` keeps the icons (HICON -> PNG) and sends clicks straight to the app (callback message, NIN_SELECT / WM_CONTEXTMENU), so app menus open for real. On load (once per Wisp run) the add-on sends "TaskbarCreated" so apps re-add icons registered before Wisp started.
- [x] Top row like the tray: icons, keyboard language (ENG / IN from the foreground app's layout), Wi-Fi / volume / battery, time and date.
- [x] Quick settings like Windows: Wi-Fi and Bluetooth split tiles (toggle + arrow to the network list / Bluetooth settings, with the network and connected device names), Hotspot (tethering API), Airplane mode (all radios off, the ones that were on back on), Energy saver / Night light / Focus (no public switch: open Windows' page; Energy saver shows its real state), power mode; brightness and volume sliders; battery, mic and Settings in the footer.
- [x] Settings -> Tray and clock -> "Only in the notch (System tab)" hides the bottom tray.
- Add-on attach: an Explorer that has been running many hours can refuse a new watcher even after the old copy steps down (E_UNEXPECTED); the old copy is now left in place (dock keeps working) and Wisp shows "Restart Explorer to update the dock".
- Checked on screen: tray icons in the notch, right-click on an app's icon opened its real menu (Wisp's), tiles show the connected Wi-Fi network, Bluetooth device and power mode. Not working: Explorer's own Bluetooth tray icon ignores relayed clicks (the Bluetooth tile covers it). Hotspot and Airplane mode not toggled in testing (would drop the connection).

**Idle:** see the measurement in the commit (the System tab only reads when open; the hook only sees tray messages).

### Fixes round: Mac notch, music player, Wisp dock (2026-12-09)
User's list: bigger tabs, tray row redesign, Wi-Fi/Bluetooth lists inside the notch, zoom on every taskbar item, a real music player, one battery icon, Mac-style notch and a dock like Muelle (MIT, github.com/crafter-station/Muelle; ideas and notch curve maths, credited in NOTICE.md). Answers: own dock like Muelle, black MacBook notch, icons + short labels, pill + Home player; "keep this taskbar as an option".
- [x] Notch: MacBook silhouette (shoulders + smooth corners, one clip-path morph), full-width labelled tabs that fade in as the clock/battery slide away.
- [x] Music: pill shows art, title and an equalizer in place of the battery; Home player has a seek bar (SMTC timeline), big play button, art tint.
- [x] System tab: tray row, tall brightness/volume sliders, 4x2 tiles, power-mode bar; Wi-Fi network list (scan, password, connect/disconnect via WLAN API) and Bluetooth device list open inside the notch.
- [x] Restyled taskbar: zoom on every item (Start, Search, open apps), smooth pill resize.
- [x] Settings -> Taskbar: **Windows** / **Restyled taskbar** / **Wisp dock**. One click switches; the theme presets apply to both docks.
- [x] Wisp dock (`wdock.rs`, `src/dock/`): own transparent window at the bottom (click-through outside the pill via window region), Windows taskbar hidden (`taskbar.rs`: auto-hide + hidden windows, re-hidden if Explorer restarts, restored when switching off, quitting, after a crash on next start, and by `--restore-taskbar`), 74 px reserved so maximized windows stop above it. Glass = a small native window behind the pill drawn by Windows' composition engine: host backdrop blur + theme tint, clipped to an anti-aliased rounded rectangle (the older accent blur and the Windows 11 system backdrop both ignore window regions and showed a square box behind the rounded pill). Mac magnification (cos² falloff, up to 1.9x, eased per frame only while the mouse is over it), name label, running dots, launch hop, Start tile (toggles Start), pins imported once from the taskbar's pinned shortcuts, right-click: windows (+close), new window, keep/remove, close all; right-click the dock: "Use the Windows taskbar". Window list from WinEvent hooks (debounced 120 ms). The taskbar add-on still loads unstyled so tray icons keep reaching the notch.
- Checked on screen: dock shows with the taskbar hidden, zoom, labels, Start opens and a second click closes it, clicking Calculator brings it to front, tray icons in the notch with the taskbar hidden, Light/Dark glass live, all three modes switch back and forth, quitting brings the normal taskbar back, work area 1006 px (74 px kept). Not checked: right-click menus (the test tool can't right-click there), Explorer restart while the dock is on.

**Idle with the Wisp dock:** Wisp 0.02-0.06 % CPU, 258 MB (9 processes, one more WebView than before); Explorer 0.10 %.

### Round 3 list (2026-12-10)
User's list, with answers:
- [x] 1. Auto-hide switch in Settings -> Taskbar for all three modes: Windows taskbar (Windows' own auto-hide, user's value saved and put back), restyled taskbar (same), Wisp dock (slides down, comes back at the bottom edge).
- [x] 2. Notch hides in every fullscreen case (video, game, F11 browser, slideshow).
- [x] 3. Notch becomes a floating island (rounded pill with a gap below the screen top; the open panel floats too). Collapsed: "11:17 PM" (12-hour) left, green battery icon + "100%" right.
- [x] 4. Wallpaper changer in the notch: thumbnails of everything in `Videos\Wisp Wallpapers` (pictures -> normal wallpaper, videos/GIFs -> live). Only that folder. Original wallpaper saved; one click back.
- [x] 5. Starter launcher plugins (yt, g, wiki, gh, tr, map, ip, dark, lock, sleep, bin, kill), listed in Settings with what each does and an example.
- [x] 6. Notch themes (same presets as the taskbar + Custom), with its own picker.
- [x] 7. "Match wallpaper" theme choice in both pickers: colour from the wallpaper (one frame for live ones), dark/light by brightness.
- [x] 8. Genie minimize into the Wisp dock (idea and approach from Muelle, MIT): snapshot + strips on composition; Windows' own minimize animation turned off per window while on, back on when off/quit. Switch in Settings. Wisp dock only.
- [x] 9. Tray icon row in the System tab hidden behind a small button (tidy grid on tap).
- [x] 10. Widgets: Storage (free space per drive), Temperature (GPU via NVIDIA if present; CPU only if the laptop reports a real value, else "not available"), Battery (time left / to full, health %, cycles).
- [x] 11. Lively notch (one switch, all optional): live activities (timer, charging, Bluetooth connected), volume/brightness HUD in the island (hiding Windows' own popup = separate option, confirm first), music glow, charging sweep, notification peek (only if Windows grants access), hover stretch, unlock greeting.
- Notes: notification peek isn't built: Windows only gives notification access to Store-packaged apps. Hiding Windows' own volume popup isn't built (would touch system UI; ask first). The genie uses 16 live-thumbnail strips (Muelle's curves; Muelle itself uses a snapshot + composition strips).
- Fullscreen: a front window without a title bar covering its monitor, or Windows' exclusive-fullscreen / presentation state, re-checked on focus change and on the front app's resize (one hook on that process). Maximized windows overhang the screen when the taskbar is hidden but keep their caption, so they don't count.
- Checked on screen: island pill (12-hour clock, battery), open panel with "Match wallpaper" glass, Walls tab thumbnails, Storage / Battery / Temperature widgets (NVIDIA GPU temp, thermal-zone CPU temp, health and cycles). Not checked on screen (the PC was locked for part of the session): auto-hide in all three modes, genie, lively HUD/charging/greeting, starter plugins, tray button, applying a wallpaper from the Walls tab.

**Idle:** Wisp 0.07 % CPU, 248 MB (9 processes); Explorer 0.01 %.

### Fix: buttons under the island didn't work (2026-12-14)
User: a window's close button sometimes didn't work with Wisp running (a snapped window's X sat under the island).
- [x] The collapsed island is click-through (layered + WS_EX_TRANSPARENT): tabs, close buttons and anything else under it get the click. A 3 px, almost invisible strip at the very top edge (above the island) opens the notch, for the mouse and for files dragged onto it (OLE drop target); it closes again if the mouse never comes down into the panel.
- [x] Same problem elsewhere: the notch's glass window (500 x 300 at the top, glass themes) caught clicks for the whole area; glass windows are click-through now. The genie overlay covered the whole screen for 0.4 s; it now only covers what it draws.
- [x] A startup race made the edge strip's thread wait on the main thread, which also hung quitting; it positions itself directly now.
- [x] Security: a strict Content Security Policy for every Wisp page (only Wisp's own scripts; images/media from Wisp, data: and the wallpapers folder; network only to Open-Meteo for weather). File commands were checked: notes, plugins and the wallpaper changer reject paths outside their folders.
- Checked: hit-testing at the island = the window underneath, at the top edge = the strip; opens from the top edge, closes when the mouse leaves, dock and Walls tab still work, quits cleanly.

### Fix: island over maximized windows, smooth genie (2026-12-15)
User: the island stayed over a maximized browser's tabs; the genie looked like stacked copies of the window and lagged.
- [x] Settings -> Notch -> "Hide while a maximized window is in front" (on by default): the island and its top-edge strip step aside, re-checked when focus moves and when the front app's window changes size.
- [x] Genie rebuilt the way Muelle does it (MIT, credited): a live DWM thumbnail holds the window on screen for a moment, that rectangle is copied once (GDI), and the copy becomes one composition surface cut into 3-row strips whose position and size are compositor expressions of two keyframed values (bend, shift). Windows' compositor runs the whole flight; Wisp does nothing per frame. Restoring plays it back from a half-size copy, then shows the window. One thread owns it and sleeps between flights; the overlay is click-through.
- Checked on screen: Notepad minimized from the dock flows into its icon along smooth curves (frames caught mid-flight), restores back out of it; a maximized Explorer hides the island and its strip, closing it brings them back.

### Fix: stray title bar, missing album art (2026-12-15)
- [x] A plain "Wisp x" title bar appeared over the open notch after clicking into it: Tauri's frameless windows keep a hidden caption style, and a window with a region loses its DWM frame, so Windows painted a basic caption on activation. The notch, dock and launcher now never paint a frame (subclass: WM_NCACTIVATE without repaint, WM_NCPAINT ignored).
- [x] Album art showed a broken image for some players: the thumbnail is now decoded natively (WIC, any format Windows reads), fitted to 160 px and passed on as PNG, or not at all; a failed image hides instead of showing the broken icon.
- Checked on screen: clicked into the open notch (System, Home tabs): no title bar; album art shows for the playing song.

### Blur slider for glass themes (2026-12-15)
- [x] Settings -> Notch and Taskbar (Wisp dock) get a **Blur** slider: Windows' own backdrop blur is fixed, so the slider adds Direct2D's Gaussian blur on top of it (0-24 px), through a composition effect brush (Wisp describes the effect to the compositor itself, like Win2D's GaussianBlurEffect). Changing it updates live.
- [x] "Match wallpaper" keeps the wallpaper's colour but now uses your tint strength and blur; moving those sliders no longer switches the theme to Custom.
- Checked: the effect is accepted by Windows on this PC and the glass renders with it; sliders save and apply. The difference is hard to see over a plain part of the wallpaper.

### 0.2.0: reliability round and market gaps (2026-12-22)
User: the dock sticks until hovered again, the wallpaper goes back to Windows' own, the battery is wrong (36 % while Windows said 80 %), and the notch should slide in on hover in fullscreen like the taskbar. Then: add what others have so it can compete.

Causes found and fixed:
- [x] Dock stuck: any touch of the bottom edge revealed it, but only leaving the dock itself hid it. While it's out it now checks where the mouse really is (200 ms, stops once tucked). The open notch does the same.
- [x] Wallpaper gone: Explorer had restarted while Wisp ran; the player lives inside Explorer's desktop and died with it. `wallpaper::ensure()` puts it back on TaskbarCreated, wake, unlock, display changes and when the shell puts a layer over it.
- [x] Battery stale: PBT_APMPOWERSTATUSCHANGE isn't sent for every percent. Now GUID_BATTERY_PERCENTAGE_REMAINING, plus a re-read with the clock each minute and on wake.
- [x] Settings could be wiped: several threads re-read and rewrote settings.json without a lock; one catching it half written saved an almost empty file. Now one locked in-memory copy, written aside and swapped in, with a `.bak`.
- [x] Notch over maximized / fullscreen windows: slides in when the mouse rests on the top edge (220 ms; not with a button down, a hidden cursor or an exclusive-fullscreen game), slides out after. Clicks on the edge strip are handed to the app under it. It also steps aside for a window whose close button it would cover.
- [x] Tray icons missing in the notch: Wisp mistook its own "send your icons again" broadcast for an Explorer restart and lost most of them; and after an app update the older add-on still in Explorer was never asked to re-send. Both fixed, and the add-on now builds to the same bytes from the same source, so most updates don't need to swap it.
- [x] Stepped-aside notch took about a second to draw (a hidden page sleeps). It now stays shown with an empty region, and is only truly hidden in exclusive-fullscreen games.

Added (what competing apps have that Wisp didn't):
- [x] Dock: live window previews (DWM thumbnails, no cost per frame).
- [x] Synced lyrics from LRCLIB (off by default; title, artist, length only). Click a line to jump there.
- [x] Camera / microphone in-use dots (reads Windows' own usage records, wakes only when they change).
- [x] Launcher: snippets (pasted into the app you were in) and window moves (halves, quarters, thirds, center).
- [x] Welcome window on a new PC; About card with an update check (manual, or daily if turned on).
- Not done, worth doing next: calendar / next class from an ICS link, automatic updates (needs signing), code signing.
- Checked on screen: all of the above except the camera/microphone dot (not switched on in testing) and a real Explorer restart (tested by destroying the player window instead: back in 0.5 s).

**Idle:** Wisp 0.07 % CPU, 256 MB (9 processes) with the live wallpaper off, same as before this round. With a 20 fps video wallpaper playing: 1.5-1.8 % CPU, about 390 MB (10 processes), nearly all of it video playback.

### 0.2.2: the taskbar that stayed out (2026-12-22)
- [x] Windows / restyled taskbar with "Hide automatically": an app flashing for attention (a new message) makes Windows slide the taskbar out and keep it out until the mouse has been over it. The 0.2.0 fix only covered the Wisp dock. `attention.rs` now listens for flashes (shell hook, only while auto-hide is on), lets the taskbar show for 4 s, then stops the flash and takes that app's button off and back on (200 ms apart), which makes it tuck away; it checks, and tries up to 3 times. Nothing in Windows' settings is changed. Reproduced and checked with a flashing test window: it stayed out every time without the fix (9 of 9). The first build (0.2.1, not released) had no gap between off and on and failed 3 of 9 times; with it 13 of 13 worked. In the installed 0.2.2: 7 of 7, about 4.5 s after the flash.
- [x] Settings: "Match wallpaper" could show a locked "Glass off" (saved wrong by an older version); Custom did nothing from "Match wallpaper"; unticking Glass there on the dock had no effect. Fixed, and themes saved wrong are repaired when read.

### 0.2.4: glass sections on the restyled taskbar (2026-12-22)
- [x] The restyled taskbar showed one long glass bar. This Windows build (26300) moved the tray and clock into the same row as the app buttons (`Taskbar.TaskbarExtensionElement`), so the add-on didn't find the tray and stretched the apps' glass over it. It now finds the tray in either place and leaves it out of the apps' glass.
- [x] New default "In their own glass sections": apps, tray icons and clock each get their own glass. The older choices (slide in at the corner, one long bar, only in the notch) are still in Settings.
- [x] If Explorer refuses the updated add-on, Wisp says so once and leaves the old one running instead of retrying on every change.
- [x] In 0.2.3 (not released) the apps' glass ended 23 px short after an app closed: Windows slides the buttons over without a layout pass at the end, and Wisp had measured them on the way. 0.2.4 measures once more 400 ms after things go quiet (one-shot). Installed 0.2.4: the glass fit the buttons in 11 of 11 checks (test windows opened and closed 5 times), and the bar tucked away 3 of 3 times after a flash.
- An Explorer that has been running a long time refuses the new add-on until it's restarted (or signing out); a fresh one took it at once.
- Checked on the real taskbar in 0.2.3: three separate pieces, the glass grows when an app opens, the bar tucked away 3 of 3 times after a flash, idle 0.04 % CPU for all Wisp processes.

### 0.2.5: windows missing from the Wisp dock (2026-12-25)
- [x] Installers and other windows without a title were left out (seen with Wispr Flow's installer). They're now listed under their app's name, like on the Windows taskbar; invisible helper windows and Explorer's pop-ups still aren't. Unit test, and the real installer window is found.
- [x] Error messages whose app has no visible window were left out, because they're attached to an invisible one. They now get their own icon. Unit test.
- [x] Clicking an app that's waiting on a message brings that message forward instead of the blocked window behind it, and doesn't minimize it. Tested in the installed 0.2.5 with real clicks: 5 of 5 brought up the right window (app with an error twice in a row, error with a hidden owner, untitled window).
- [x] The dock redrew every frame for as long as the mouse rested on it. It now stops once the icons have settled and starts again when the mouse moves.
- Idle, all Wisp processes, installed 0.2.5 (12 s, windows open, mouse off the dock): 0.02 % CPU, 426 MB private memory (205 MB of it the WebView2 graphics process). With the mouse resting on the dock, the dock's own page went from 0.2-1.4 % to about 0.1 %; everything together from 1.1-3.1 % to 0.98 %, with the desktop and its live wallpaper showing in the second reading.

### 0.2.6: Wisp's own icon in the Wisp dock (2026-12-25)
- [x] Settings and Welcome were left out of the dock with the notch, launcher and dock windows. They now show with Wisp's icon, count as in front, and minimize like any app. A pinned Wisp opens Settings. Tested in the installed 0.2.6 with real clicks on Settings: 6 of 6 (focus, minimize, restore, over another app, open from the pin).
- [x] A minimized Settings kept playing the GIFs in the wallpaper library: 0.59 % CPU for all of Wisp. Its page now rests while minimized: 0.08 % (12 s, installed 0.2.6, Settings minimized, mouse off the dock), and it's drawn right when it comes back.

### 0.2.7: waking from sleep, wrongly hidden notch, getting stuck (2026-12-30)
Reported: laggy or stuck after sleep, dock missing for a while or sitting a little too high, notch hidden with nothing fullscreen. The laptop uses Modern Standby (display off/on many times a day).
- [x] Dock 74 px too high: exactly its own reserved strip. Windows moves windows back into the work area. The dock and notch now hold their place (pin.rs, WM_WINDOWPOSCHANGING). Unit test.
- [x] The lock screen, Alt+Tab, Task View and Start count as Windows itself, not as a fullscreen app. When nothing has focus after unlocking, the notch and dock come back instead of staying hidden. Unit test.
- [x] After waking, unlocking or a display change: one settling pass at 0.7 s and one at 4.7 s, instead of re-attaching the wallpaper at once while Explorer is still busy. The reserved strip isn't asked for again when it's already there.
- [ ] A failed minimize animation no longer leaves a picture on screen or the window minimized. Clicking an app that isn't answering no longer holds up Wisp.
- [ ] **Lock screen froze after waking (2026-12-30 16:20), forced shutdown, first 0.2.7 build.** Cause not proven. The PC itself was alive (wisp.log was still being written at 16:21:21), the settling pass ran while the lock screen was up. Rule from now on: while locked, Wisp moves, shows and focuses nothing (no settling, no wallpaper re-attach, no Alt+Space); it catches up after unlocking. Unit test. (The code 141 graphics reports in the event log are all from 18-24 Nov, before Wisp. A forced shutdown on 17 Dec also came within 2 minutes of waking.)
- [x] Live wallpaper kept decoding behind a maximized window (measured after a wake: 1.15 % CPU, video decoder 6.6 %). A pause sent while the page was loading was lost. The page now asks once it listens, and Wisp repeats the state after waking. Final build (20:40, not slept yet): video decoder 0 %; Wisp 0.16-0.63 % CPU over three 12 s samples, 311 MB private, while an Intel graphics installer was running.
- First lock test of the hands-off build (16:35): 2 locks, the second with a real hibernate and wake. Nothing touched while locked, no freeze.
- wisp.log next to the settings notes wake-ups, hides and pushed windows (app names only, 64 KB, stays on the PC).
- Real sleep on the final build (20:43 hibernated, 20:47 woke, unlocked 8 s later): no freeze, nothing touched while locked, wallpaper back in 0.3 s, notch in 0.7 s, dock at 0,780,1920,1080. After it: Wisp 0.04-0.14 % CPU, 347 MB private, video decoder 0 % (covered).
- Still open: the freeze stays unticked until a few days of normal use without one, and the failed-animation/hung-app fix hasn't been seen in real use.

## Performance rules

- Event-driven over polling. Timers only run while a feature is visible or active.
- Hidden windows must not render or animate.
- Heavy features (live wallpaper, file indexing, voice) are off by default and individually switchable.
- Record idle CPU/RAM after every phase; if a phase makes idle noticeably worse, fix before moving on.

## Risks

- Windows has no official way to restyle the taskbar; the dock relies on its internal XAML element names, which a Windows update can change (the add-on then simply finds nothing to style; the dump shows the new names).
- Global Alt+Space may clash with the system menu or Fenn. Close Fenn first or change the hotkey.
- Overlays cannot draw over exclusive-fullscreen games (borderless windowed works).
- Live wallpaper costs GPU/battery on bare desktop; keep loops short and small.
- From-scratch is a lot more work (taskbar and window previews are the hardest). Order is by daily value: notch, launcher, wallpaper, then taskbar.
- Own builds are unsigned, so SmartScreen/antivirus may warn; run from source or sign later.

## Open questions for the user

- Taskbar look: island, dock or classic bar?
- Keep Alt+Space for the launcher?
- Which Fenn features are locked besides Hey Fenn? (not found yet)

## Instructions for Claude Code

Read this file and `CLAUDE.md`, then start at Phase 0 and work phase by phase. This is a from-scratch project: never clone or copy code from Nectar, Fenn, NotchPixel or Coucou. Tick the checkboxes as items are done, commit per phase, and write measured idle numbers into this file. Ask before anything that changes the user's real taskbar, wallpaper or startup entries.
