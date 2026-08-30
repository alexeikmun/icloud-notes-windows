; icloud-notes:// protocol registration (parity with Electron installer.nsh)

!macro NSIS_HOOK_POSTINSTALL
  WriteRegStr HKCU "Software\Classes\icloud-notes" "" "URL:iCloud Notes"
  WriteRegStr HKCU "Software\Classes\icloud-notes" "URL Protocol" ""
  WriteRegStr HKCU "Software\Classes\icloud-notes\shell\open\command" "" '"$INSTDIR\iCloud Notes.exe" "%1"'
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  DeleteRegKey HKCU "Software\Classes\icloud-notes"
!macroend
