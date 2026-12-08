@echo off
rem Installs Wisp for this Windows user (no admin needed).
rem Double-click this file in File Explorer.
rem
rem While Claude built and tested Wisp, Wisp's settings were saved inside the
rem Claude app's private storage. If you don't have Wisp settings of your own
rem yet, they are copied over first so the installed Wisp starts the same way.

setlocal
set "REAL=%LOCALAPPDATA%\com.wisp.app"

if exist "%REAL%\settings.json" (
  echo Keeping your existing Wisp settings.
) else (
  for /d %%P in ("%LOCALAPPDATA%\Packages\Claude_*") do (
    if exist "%%P\LocalCache\Local\com.wisp.app\settings.json" (
      echo Copying Wisp settings saved during testing...
      robocopy "%%P\LocalCache\Local\com.wisp.app" "%REAL%" /E /NFL /NDL /NJH /NJS /NP /XD Cache "Code Cache" GPUCache component_crx_cache GrShaderCache ShaderCache >nul
    )
  )
)

set "SETUP="
for %%F in ("%~dp0..\src-tauri\target\release\bundle\nsis\Wisp_*_x64-setup.exe") do set "SETUP=%%~fF"
if not defined SETUP (
  echo Couldn't find the Wisp installer. Build it first with: bun run tauri build
  pause
  exit /b 1
)

echo Starting the installer: %SETUP%
start "" "%SETUP%"
endlocal

