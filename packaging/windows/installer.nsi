; Loomterm for one user: its files, a Start menu entry and an uninstaller.
Unicode true
ManifestDPIAware true
!include "MUI2.nsh"
!include "WinMessages.nsh"

!ifndef VERSION
  !error "pass /DVERSION"
!endif
!ifndef STAGE
  !error "pass /DSTAGE, the folder holding loomterm.exe, loomterm-daemon.exe and the ConPTY files"
!endif
!ifndef OUTFILE
  !error "pass /DOUTFILE"
!endif
!ifndef ICON
  !error "pass /DICON"
!endif
!define UNINSTALL "Software\Microsoft\Windows\CurrentVersion\Uninstall\Loomterm"
!define CLASSES "Software\Classes\Directory"

!define MUI_ICON "${ICON}"
!define MUI_UNICON "${ICON}"
Name "Loomterm"
OutFile "${OUTFILE}"
RequestExecutionLevel user
InstallDir "$LOCALAPPDATA\Programs\Loomterm"
InstallDirRegKey HKCU "${UNINSTALL}" "InstallLocation"
SetCompressor /SOLID lzma
AllowSkipFiles off

!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"
!insertmacro MUI_LANGUAGE "SimpChinese"

LangString Busy ${LANG_ENGLISH} "Loomterm is running. Close its windows, then run loomterm-daemon.exe stop to stop the background process and its terminals before retrying."
LangString Busy ${LANG_SIMPCHINESE} "Loomterm 正在运行。请关闭窗口，再运行 loomterm-daemon.exe stop 停止后台进程和其中的终端，然后重试。"
LangString Unwritten ${LANG_ENGLISH} "Setup stopped: it could not write"
LangString Unwritten ${LANG_SIMPCHINESE} "安装已停止：无法写入"
LangString Unremoved ${LANG_ENGLISH} "Uninstall stopped, and can be run again: it could not remove"
LangString Unremoved ${LANG_SIMPCHINESE} "卸载已停止，可再次运行：无法删除"

; Stops, naming WHAT, when the step before it failed.
!macro ElyDone WHY WHAT
  IfErrors 0 +3
    MessageBox MB_ICONSTOP "$(${WHY}) ${WHAT}" /SD IDOK
    Abort
!macroend

; Deletes one of the program's files, or stops with the uninstaller kept.
!macro ElyGone FILE
  ClearErrors
  Delete "$INSTDIR\${FILE}"
  !insertmacro ElyDone Unremoved "$INSTDIR\${FILE}"
!macroend

; Stops while a running copy holds one of the executables.
!macro ElyFree FILE
  IfFileExists "$INSTDIR\${FILE}" 0 +7
  ClearErrors
  FileOpen $0 "$INSTDIR\${FILE}" a
  IfErrors 0 +3
    MessageBox MB_ICONSTOP "$(Busy)" /SD IDOK
    Abort
  FileClose $0
!macroend

; Removes an Explorer entry whose command is this copy's.
!macro ElyMenu KEY
  ReadRegStr $0 HKCU "${KEY}\command" ""
  StrCmp $0 '"$INSTDIR\loomterm.exe" "%V"' 0 +2
    DeleteRegKey HKCU "${KEY}"
!macroend

Section "Install"
  !insertmacro ElyFree "loomterm.exe"
  !insertmacro ElyFree "loomterm-daemon.exe"
  !insertmacro ElyFree "loomterm-handoff.exe"
  SetOutPath "$INSTDIR"
  File "${STAGE}\loomterm.exe"
  File "${STAGE}\loomterm-daemon.exe"
  File "${STAGE}\loomterm-handoff.exe"
  File "${STAGE}\conpty.dll"
  File "${STAGE}\OpenConsole.exe"
  File "${STAGE}\OpenConsoleProxy.dll"
  File "${STAGE}\LICENSE-conpty"
  ClearErrors
  WriteUninstaller "$INSTDIR\uninstall.exe"
  !insertmacro ElyDone Unwritten "$INSTDIR\uninstall.exe"
  CreateShortcut "$SMPROGRAMS\Loomterm.lnk" "$INSTDIR\loomterm.exe"
  !insertmacro ElyDone Unwritten "$SMPROGRAMS\Loomterm.lnk"
  WriteRegStr HKCU "${UNINSTALL}" "DisplayName" "Loomterm"
  WriteRegStr HKCU "${UNINSTALL}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTALL}" "Publisher" "Loomterm contributors"
  WriteRegStr HKCU "${UNINSTALL}" "URLInfoAbout" "https://github.com/Mahjong404/Loomterm"
  WriteRegStr HKCU "${UNINSTALL}" "DisplayIcon" "$INSTDIR\loomterm.exe"
  WriteRegStr HKCU "${UNINSTALL}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "${UNINSTALL}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINSTALL}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL}" "NoRepair" 1
  !insertmacro ElyDone Unwritten "HKCU\${UNINSTALL}"
SectionEnd

Section "Uninstall"
  !insertmacro ElyFree "loomterm.exe"
  !insertmacro ElyFree "loomterm-daemon.exe"
  !insertmacro ElyFree "loomterm-handoff.exe"
  IfFileExists "$INSTDIR\loomterm-handoff.exe" 0 HandoffRestored
  nsExec::ExecToLog '"$INSTDIR\loomterm-daemon.exe" restore-default-terminal'
  Pop $0
  StrCmp $0 0 HandoffRestored
    MessageBox MB_ICONSTOP "$(Unremoved) Default Terminal" /SD IDOK
    Abort
  HandoffRestored:
  !insertmacro ElyGone "loomterm.exe"
  !insertmacro ElyGone "loomterm-daemon.exe"
  !insertmacro ElyGone "loomterm-handoff.exe"
  !insertmacro ElyGone "conpty.dll"
  !insertmacro ElyGone "OpenConsole.exe"
  !insertmacro ElyGone "OpenConsoleProxy.dll"
  !insertmacro ElyGone "LICENSE-conpty"
  ; One install writes the shortcut and the key, so the key says whose both are.
  ReadRegStr $0 HKCU "${UNINSTALL}" "InstallLocation"
  StrCmp $0 "$INSTDIR" 0 +3
    Delete "$SMPROGRAMS\Loomterm.lnk"
    DeleteRegKey HKCU "${UNINSTALL}"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  ; Explorer's entries go when they name this copy; the settings stay.
  !insertmacro ElyMenu "${CLASSES}\shell\Loomterm"
  !insertmacro ElyMenu "${CLASSES}\Background\shell\Loomterm"
  ; Explorer menu's PATH entry goes, the folder passed by the environment so no quote reaches PowerShell's parser.
  System::Call 'kernel32::SetEnvironmentVariable(t "ELY_FOLDER", t "$INSTDIR")i.r0'
  StrCmp $0 0 0 +3
    MessageBox MB_ICONSTOP "$(Unremoved) PATH" /SD IDOK
    Abort
  nsExec::ExecToLog `powershell -NoProfile -ExecutionPolicy Bypass -Command "$$d = $$env:ELY_FOLDER.TrimEnd('\'); $$k = Get-Item 'HKCU:\Environment'; $$p = $$k.GetValue('Path', '', 'DoNotExpandEnvironmentNames'); if ($$p) { $$n = ($$p -split ';' | Where-Object { [Environment]::ExpandEnvironmentVariables($$_).Trim().TrimEnd('\') -ne $$d }) -join ';'; if ($$n -ne $$p) { Set-ItemProperty 'HKCU:\Environment' -Name Path -Value $$n -Type ($$k.GetValueKind('Path')) } }; exit [int]!$$?"`
  Pop $0
  StrCmp $0 0 +3
    MessageBox MB_ICONSTOP "$(Unremoved) PATH" /SD IDOK
    Abort
  SendMessage ${HWND_BROADCAST} ${WM_SETTINGCHANGE} 0 "STR:Environment" /TIMEOUT=5000
SectionEnd
