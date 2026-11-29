; Wisp installer hooks (Tauri NSIS). The uninstaller removes the
; "Start with Windows" entry so nothing is left pointing at a deleted exe.
!macro NSIS_HOOK_PREUNINSTALL
  ; Bring the Windows taskbar back if Wisp was replacing it.
  ExecWait '"$INSTDIR\wisp.exe" --restore-taskbar'
  DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "Wisp"
  DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run" "Wisp"
!macroend