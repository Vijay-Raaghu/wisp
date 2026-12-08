; Wisp installer hooks (Tauri NSIS). The uninstaller removes the
; "Start with Windows" entry so nothing is left pointing at a deleted exe.
!macro NSIS_HOOK_PREUNINSTALL
  ; Put the Windows taskbar back to its normal look (dock style off).
  ExecWait '"$INSTDIR\wisp.exe" --restore-taskbar'
  DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "Wisp"
  DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run" "Wisp"
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  ; The taskbar add-on (tap\wisp_tap-*.dll) stays loaded in Explorer until
  ; Explorer restarts, so anything still in use is removed at the next restart.
  RMDir /r /REBOOTOK "$INSTDIR\tap"
  RMDir /REBOOTOK "$INSTDIR"
!macroend
