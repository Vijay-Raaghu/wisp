# CLAUDE.md

App name: Wisp.

Project: personal Windows notch + taskbar + Alt+Space launcher + live wallpaper app (Fenn replacement). Full spec and phases are in `PLAN.md`; follow it.

- Stack: Tauri v2 (Rust) + React/TypeScript/Vite, Bun. Windows only. Built from scratch from the official Tauri template; the user wants it 100% their own, not a fork.
- The user's laptop is slow: no Electron, no polling, idle must stay near zero. Measure and record idle CPU/RAM per phase.
- Do not copy code or assets from Fenn, NotchPixel, Nectar (GPL) or Coucou (name/mascot/sounds). Other apps are idea references only.
- Anything touching the real taskbar, wallpaper or startup must be reversible with one click and confirmed with the user first.
- Everything stays local; no telemetry or network calls unless a feature the user enabled needs it.
- The user is a student and writes casually; keep explanations short.
