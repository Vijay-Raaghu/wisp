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
- [ ] Plugin folder: one folder per extra command (later)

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
- [ ] Play MP4/WebM/GIF behind desktop icons (WorkerW technique)
- [ ] Hardware video decoding, capped at 15–24 fps by default
- [ ] Auto-pause: any maximized/fullscreen window, games, battery power, screen lock
- [ ] Wallpaper library folder + simple picker in settings
- [ ] One-click "back to static wallpaper"
- [ ] Measure CPU/GPU while playing and note it here

### Phase 4 — Start menu + taskbar polish
- [ ] Custom Start menu with app groups the user defines
- [ ] Taskbar/dock: own always-on-top bar, running-window icons, live previews, quick settings
- [ ] Auto-hide in fullscreen, always-available restore of native taskbar

### Phase 5 — Voice commands
- [ ] Offline, on-demand only (hold a key to talk; no always-listening mic)
- [ ] Commands: open app, set timer, play/pause, coffee on/off
- [ ] Windows built-in speech recognition first; offline model later if needed

## Performance rules

- Event-driven over polling. Timers only run while a feature is visible or active.
- Hidden windows must not render or animate.
- Heavy features (live wallpaper, file indexing, voice) are off by default and individually switchable.
- Record idle CPU/RAM after every phase; if a phase makes idle noticeably worse, fix before moving on.

## Risks

- Windows has no official way to replace the taskbar; hiding it is a workaround.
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
