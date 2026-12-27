; Per-user v0.1.0 installation. Program files stay beside bundled ConPTY.
Unicode true
ManifestDPIAware true
!include "MUI2.nsh"

!ifndef VERSION
  !error "pass /DVERSION"
!endif
!ifndef STAGE
  !error "pass /DSTAGE"
!endif
!ifndef OUTFILE
  !error "pass /DOUTFILE"
!endif
!ifndef ICON
  !error "pass /DICON"
!endif
!define UNINSTALL "Software\Microsoft\Windows\CurrentVersion\Uninstall\Loomterm"
!define CLSID "Software\Classes\CLSID\{96ED36ED-CCAF-4317-965C-AD34641676E4}"
!define OWNER "Software\Loomterm\InstallOwnership\{96ED36ED-CCAF-4317-965C-AD34641676E4}"
!define ROOTKEY "Software\Loomterm\Installations"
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

LangString DirectoryDenied ${LANG_ENGLISH} "The install directory cannot be written. Check your account permissions and try again."
LangString DirectoryDenied ${LANG_SIMPCHINESE} "无法写入安装目录。请检查当前账户的目录权限后重试。"
LangString AccessDenied ${LANG_ENGLISH} "Access to an installed file was denied. Close elevated or protected processes and retry."
LangString AccessDenied ${LANG_SIMPCHINESE} "访问安装文件被拒绝。请关闭提升权限或受保护的进程后重试。"
LangString SharingViolation ${LANG_ENGLISH} "An installed file is held open by a process. Close that application and retry."
LangString SharingViolation ${LANG_SIMPCHINESE} "安装文件正被进程占用。请关闭相关应用后重试。"
LangString Running ${LANG_ENGLISH} "A Loomterm process from this exact install directory is active. Close its windows and let its terminals finish before retrying."
LangString Running ${LANG_SIMPCHINESE} "此安装目录中的 Loomterm 进程仍在运行。请关闭窗口并等待终端工作结束后重试。"
LangString LegacyInstall ${LANG_ENGLISH} "A legacy Loomterm install is present at this location. Remove it with its own uninstaller before installing v0.1.0. Its data will be left untouched."
LangString LegacyInstall ${LANG_SIMPCHINESE} "此位置存在旧版 Loomterm。请先使用旧版卸载程序移除程序，再安装 v0.1.0。旧版数据不会被更改。"
LangString Unwritten ${LANG_ENGLISH} "Setup stopped because it could not write"
LangString Unwritten ${LANG_SIMPCHINESE} "安装已停止，无法写入"
LangString Unremoved ${LANG_ENGLISH} "Uninstall stopped and can be run again because it could not remove"
LangString Unremoved ${LANG_SIMPCHINESE} "卸载已停止，可再次运行，无法删除"

!macro ElyDone WHY WHAT
  IfErrors 0 +3
    MessageBox MB_ICONSTOP "$(${WHY}) ${WHAT}" /SD IDOK
    Abort
!macroend

!macro ElyFile FILE
  ClearErrors
  File "${STAGE}\${FILE}"
  !insertmacro ElyDone Unwritten "$INSTDIR\${FILE}"
!macroend

!macro ElyDelete FILE
  ClearErrors
  Delete "$INSTDIR\${FILE}"
  !insertmacro ElyDone Unremoved "$INSTDIR\${FILE}"
!macroend

Function CheckInstall
  InitPluginsDir
  File /oname=$PLUGINSDIR\windows-install-check.ps1 "${__FILEDIR__}\..\..\scripts\windows-install-check.ps1"
  nsExec::ExecToStack '"$SYSDIR\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$PLUGINSDIR\windows-install-check.ps1" -Root "$INSTDIR"'
  Pop $0
  Pop $1
  StrCmp $0 0 CheckInstallDone
  StrCmp $0 10 CheckDirectoryDenied
  StrCmp $0 11 CheckAccessDenied
  StrCmp $0 12 CheckSharingViolation
  StrCmp $0 13 CheckRunning
  StrCmp $0 14 CheckLegacyInstall
  MessageBox MB_ICONSTOP "Install check failed with code $0: $1" /SD IDOK
  Abort
  CheckDirectoryDenied:
    MessageBox MB_ICONSTOP "$(DirectoryDenied)" /SD IDOK
    Abort
  CheckAccessDenied:
    MessageBox MB_ICONSTOP "$(AccessDenied)" /SD IDOK
    Abort
  CheckSharingViolation:
    MessageBox MB_ICONSTOP "$(SharingViolation)" /SD IDOK
    Abort
  CheckRunning:
    MessageBox MB_ICONSTOP "$(Running)" /SD IDOK
    Abort
  CheckLegacyInstall:
    MessageBox MB_ICONSTOP "$(LegacyInstall)" /SD IDOK
    Abort
  CheckInstallDone:
FunctionEnd

Function AddPath
  InitPluginsDir
  File /oname=$PLUGINSDIR\windows-user-path.ps1 "${__FILEDIR__}\..\..\scripts\windows-user-path.ps1"
  nsExec::ExecToStack '"$SYSDIR\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$PLUGINSDIR\windows-user-path.ps1" -Action Add -InstallRoot "$INSTDIR\bin"'
  Pop $0
  Pop $1
  StrCmp $0 0 0 PathExisting
    WriteRegStr HKCU "${UNINSTALL}" "PathAdded" "$INSTDIR\bin"
  PathExisting:
FunctionEnd

Function un.CheckInstall
  InitPluginsDir
  File /oname=$PLUGINSDIR\windows-install-check.ps1 "${__FILEDIR__}\..\..\scripts\windows-install-check.ps1"
  nsExec::ExecToStack '"$SYSDIR\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$PLUGINSDIR\windows-install-check.ps1" -Root "$INSTDIR"'
  Pop $0
  Pop $1
  StrCmp $0 0 unCheckInstallDone
  StrCmp $0 10 unCheckDirectoryDenied
  StrCmp $0 11 unCheckAccessDenied
  StrCmp $0 12 unCheckSharingViolation
  StrCmp $0 13 unCheckRunning
  MessageBox MB_ICONSTOP "Uninstall check failed with code $0: $1" /SD IDOK
  Abort
  unCheckDirectoryDenied:
    MessageBox MB_ICONSTOP "$(DirectoryDenied)" /SD IDOK
    Abort
  unCheckAccessDenied:
    MessageBox MB_ICONSTOP "$(AccessDenied)" /SD IDOK
    Abort
  unCheckSharingViolation:
    MessageBox MB_ICONSTOP "$(SharingViolation)" /SD IDOK
    Abort
  unCheckRunning:
    MessageBox MB_ICONSTOP "$(Running)" /SD IDOK
    Abort
  unCheckInstallDone:
FunctionEnd

Function un.RemovePath
  ReadRegStr $0 HKCU "${UNINSTALL}" "PathAdded"
  StrCmp $0 "$INSTDIR\bin" 0 PathDone
  InitPluginsDir
  File /oname=$PLUGINSDIR\windows-user-path.ps1 "${__FILEDIR__}\..\..\scripts\windows-user-path.ps1"
  nsExec::ExecToStack '"$SYSDIR\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$PLUGINSDIR\windows-user-path.ps1" -Action Remove -InstallRoot "$INSTDIR\bin"'
  Pop $0
  Pop $1
  StrCmp $0 0 0 PathError
  DeleteRegValue HKCU "${UNINSTALL}" "PathAdded"
  Goto PathDone
  PathError:
    MessageBox MB_ICONSTOP "$(Unremoved) the user PATH entry" /SD IDOK
    Abort
  PathDone:
FunctionEnd

Section "Install"
  Call CheckInstall
  SetOutPath "$INSTDIR"
  !insertmacro ElyFile "loomterm-desktop.exe"
  !insertmacro ElyFile "loomterm-service.exe"
  !insertmacro ElyFile "loomterm-handoff.exe"
  !insertmacro ElyFile "loomterm-updater.exe"
  !insertmacro ElyFile "conpty.dll"
  !insertmacro ElyFile "OpenConsole.exe"
  !insertmacro ElyFile "OpenConsoleProxy.dll"
  !insertmacro ElyFile "loom-install.json"
  !insertmacro ElyFile "loom-install.sha256"
  !insertmacro ElyFile "loom-install.sig"
  !insertmacro ElyFile "loom-release.pub"
  !insertmacro ElyFile "LICENSE"
  !insertmacro ElyFile "LICENSE-conpty"
  !insertmacro ElyFile "THIRD-PARTY-LICENSES.txt"
  SetOutPath "$INSTDIR\bin"
  !insertmacro ElyFile "bin\loomterm.exe"

  SetOutPath "$INSTDIR"
  ClearErrors
  WriteUninstaller "$INSTDIR\uninstall.exe"
  !insertmacro ElyDone Unwritten "$INSTDIR\uninstall.exe"
  CreateDirectory "$SMPROGRAMS\Loomterm"
  CreateShortcut "$SMPROGRAMS\Loomterm\Loomterm.lnk" "$INSTDIR\loomterm-desktop.exe"
  !insertmacro ElyDone Unwritten "$SMPROGRAMS\Loomterm\Loomterm.lnk"

  WriteRegStr HKCU "${CLSID}\LocalServer32" "" '"$INSTDIR\loomterm-handoff.exe" -Embedding'
  WriteRegStr HKCU "${CLSID}" "AppID" "{96ED36ED-CCAF-4317-965C-AD34641676E4}"
  WriteRegStr HKCU "${OWNER}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${ROOTKEY}" "Owner" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL}" "DisplayName" "Loomterm"
  WriteRegStr HKCU "${UNINSTALL}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTALL}" "Publisher" "Loomterm contributors"
  WriteRegStr HKCU "${UNINSTALL}" "URLInfoAbout" "https://github.com/Mahjong404/Loomterm"
  WriteRegStr HKCU "${UNINSTALL}" "DisplayIcon" "$INSTDIR\loomterm-desktop.exe"
  WriteRegStr HKCU "${UNINSTALL}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "${UNINSTALL}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINSTALL}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL}" "NoRepair" 1
  Call AddPath

  WriteRegStr HKCU "${CLASSES}\shell\Loomterm\command" "" '"$INSTDIR\loomterm-desktop.exe" "%1"'
  WriteRegStr HKCU "${CLASSES}\Background\shell\Loomterm\command" "" '"$INSTDIR\loomterm-desktop.exe" "%V"'
SectionEnd

Section "Uninstall"
  Call un.CheckInstall
  Call un.RemovePath

  ; COM cleanup is conditional on the exact LocalServer command written here.
  ReadRegStr $0 HKCU "${CLSID}\LocalServer32" ""
  StrCmp $0 '"$INSTDIR\loomterm-handoff.exe" -Embedding' 0 +2
    DeleteRegKey HKCU "${CLSID}"
  ReadRegStr $0 HKCU "${OWNER}" "InstallLocation"
  StrCmp $0 "$INSTDIR" 0 +2
    DeleteRegKey HKCU "${OWNER}"
  ReadRegStr $0 HKCU "${ROOTKEY}" "Owner"
  StrCmp $0 "$INSTDIR" 0 +2
    DeleteRegValue HKCU "${ROOTKEY}" "Owner"

  !insertmacro ElyDelete "bin\loomterm.exe"
  RMDir "$INSTDIR\bin"
  !insertmacro ElyDelete "loomterm-desktop.exe"
  !insertmacro ElyDelete "loomterm-service.exe"
  !insertmacro ElyDelete "loomterm-handoff.exe"
  !insertmacro ElyDelete "loomterm-updater.exe"
  !insertmacro ElyDelete "conpty.dll"
  !insertmacro ElyDelete "OpenConsole.exe"
  !insertmacro ElyDelete "OpenConsoleProxy.dll"
  !insertmacro ElyDelete "loom-install.json"
  !insertmacro ElyDelete "loom-install.sha256"
  !insertmacro ElyDelete "loom-install.sig"
  !insertmacro ElyDelete "loom-release.pub"
  !insertmacro ElyDelete "LICENSE"
  !insertmacro ElyDelete "LICENSE-conpty"
  !insertmacro ElyDelete "THIRD-PARTY-LICENSES.txt"
  ; Ownership is the exact uninstall record, not merely the path string.
  ReadRegStr $0 HKCU "${UNINSTALL}" "InstallLocation"
  StrCmp $0 "$INSTDIR" 0 +4
    Delete "$SMPROGRAMS\Loomterm\Loomterm.lnk"
    RMDir "$SMPROGRAMS\Loomterm"
    DeleteRegKey HKCU "${UNINSTALL}"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  ReadRegStr $0 HKCU "${CLASSES}\shell\Loomterm\command" ""
  StrCmp $0 '"$INSTDIR\loomterm-desktop.exe" "%1"' 0 +2
    DeleteRegKey HKCU "${CLASSES}\shell\Loomterm"
  ReadRegStr $0 HKCU "${CLASSES}\Background\shell\Loomterm\command" ""
  StrCmp $0 '"$INSTDIR\loomterm-desktop.exe" "%V"' 0 +2
    DeleteRegKey HKCU "${CLASSES}\Background\shell\Loomterm"
SectionEnd
