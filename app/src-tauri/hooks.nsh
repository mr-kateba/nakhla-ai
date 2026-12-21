; Nakhla AI 1.x was an Electron app with its own uninstaller, folder and "installed apps" entry.
; Before the new files are copied it is removed with its own uninstaller, the way its own updates
; did it: a copy of the uninstaller, silent, /KEEP_APP_DATA. Chats, settings and models live in
; %APPDATA% and stay; the new app imports them on its first start. If anything here fails the
; install goes on (the old app then stays beside the new one).
!define NAKHLA_OLD_ID "c49735a5-1532-5a9d-b234-dbcf447ed60b"
!define NAKHLA_OLD_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${NAKHLA_OLD_ID}"

!macro NSIS_HOOK_PREINSTALL
  Push $R6
  Push $R7
  Push $R8
  Push $R9
  ReadRegStr $R9 HKCU "Software\${NAKHLA_OLD_ID}" "InstallLocation"
  ${If} $R9 != ""
    ; "Uninstall Nakhla AI.exe" (1.1+) or "Uninstall Blazma AI.exe" (1.0)
    ClearErrors
    FindFirst $R6 $R8 "$R9\Uninstall *.exe"
    FindClose $R6
    ${If} $R8 != ""
      DetailPrint "Nakhla AI 1.x: $R9"
      InitPluginsDir
      SetOutPath "$PLUGINSDIR"
      CopyFiles /SILENT "$R9\$R8" "$PLUGINSDIR\old-uninstall.exe"
      ClearErrors
      ExecWait '"$PLUGINSDIR\old-uninstall.exe" /S /KEEP_APP_DATA /currentuser _?=$R9' $R7
      DetailPrint "Nakhla AI 1.x: $R7"
      SetOutPath "$INSTDIR"
    ${EndIf}
  ${EndIf}
  ClearErrors
  Pop $R9
  Pop $R8
  Pop $R7
  Pop $R6
!macroend
