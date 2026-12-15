# Wisp

A floating notch, an Alt+Space launcher, live wallpapers and a Mac-style dock for Windows 11. Small and quiet: it uses about 0.06 % CPU when idle.

Built from scratch with Tauri v2 (Rust) and React.

## What you get

- **Notch island** at the top of the screen: clock, battery and the song that's playing. Push the mouse to the very top edge to open it. Inside:
  - **Home:** music player with album art and a seek bar, a Pomodoro timer, and "Coffee" to keep the PC awake.
  - **System:** Wi-Fi and Bluetooth lists, brightness, volume, hotspot, airplane mode, power mode and your tray apps.
  - **Widgets:** calendar, weather, CPU/RAM/network graphs, storage, battery health, CPU and GPU temperature.
  - **Walls:** a wallpaper changer for pictures and live (video/GIF) wallpapers.
  - **Clips, Notes, Shelf, Tools:** clipboard history, quick notes, a file shelf, color picker and snipping.
- **Alt+Space launcher:** apps, files, calculator, and plugins (`yt`, `g`, `wiki`, `ip`, `dark`, `lock` and more).
- **Taskbar, your pick:** the normal Windows taskbar, the real taskbar restyled as a glass dock, or Wisp's own dock with Mac-style zoom and a genie minimize animation. Each one can hide automatically.
- **Themes:** glass, solid or "Match wallpaper", picked separately for the notch and the taskbar.

## Install

**Needs:** Windows 11, 64-bit. (Windows 10 runs the notch and launcher; the taskbar styles need Windows 11.)

1. Go to the [**Releases**](https://github.com/Vijay-Raaghu/wisp/releases/latest) page and download `Wisp_0.1.0_x64-setup.exe`.
2. Run it. It installs for your user only, so no admin rights are needed.
3. **"Windows protected your PC"** shows up because the installer isn't code-signed (signing costs money). Click **More info**, then **Run anyway**.
4. Wisp starts with the notch at the top of the screen. Right-click its tray icon and choose **Settings…** to pick a taskbar style, themes, and whether Wisp starts with Windows.

**Antivirus note:** the restyled taskbar works by loading a small add-on into Windows Explorer. Some antivirus tools, including Microsoft Defender, may flag that add-on as suspicious even though it's harmless. If Wisp's taskbar options don't work, check your antivirus history. If you trust this build, you can allow the `%LOCALAPPDATA%\Wisp` folder. The notch, launcher and Wisp's own dock don't need the add-on.

**Check the download (optional):** SHA-256 of `Wisp_0.1.0_x64-setup.exe`:

```
82f8064f95af93717c965108356b3e746c1ce2b119008ccbb041ddb5a32cc8eb
```

In PowerShell: `Get-FileHash .\Wisp_0.1.0_x64-setup.exe`

## Uninstall

Windows Settings → Apps → Installed apps → **Wisp** → Uninstall. The uninstaller puts the normal taskbar back. Quitting Wisp (tray icon → Quit Wisp) also restores the taskbar right away.

## Privacy

Everything stays on your PC. Wisp has no accounts, ads or telemetry. The only internet request is the weather widget, and only after you type a city (just the city name goes to [Open-Meteo](https://open-meteo.com)). Launcher plugins that open websites use your normal browser.

## Build from source

You need [Bun](https://bun.sh), [Rust](https://rustup.rs) and the Visual Studio C++ build tools (the taskbar add-on is C++).

```
bun install
bun run tauri dev          # run it while developing
bun run tauri build        # installer in src-tauri/target/release/bundle/nsis
```

`PLAN.md` has the full design notes and what was tested.

## Credits

Some ideas and code come from [Muelle](https://github.com/crafter-station/Muelle) (MIT): the notch shape and the genie animation. See `NOTICE.md`.

## License

[MIT](LICENSE) © 2026 Vijay-Raaghu
