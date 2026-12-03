; Handmade NSIS installer for SyncBoard (the tauri bundler download is blocked here).
Unicode true
SetCompressor /SOLID lzma
Name "YSync"
OutFile "E:\Vibe Coding\clipbridge\desktop\dist\YSync-Setup-0.6.14.exe"
InstallDir "$LOCALAPPDATA\Programs\SyncBoard"
InstallDirRegKey HKCU "Software\SyncBoard" "InstallDir"
RequestExecutionLevel user
Icon "E:\Vibe Coding\clipbridge\desktop\app\icons\icon.ico"
UninstallIcon "E:\Vibe Coding\clipbridge\desktop\app\icons\icon.ico"

VIProductVersion "0.6.14.0"
VIAddVersionKey "ProductName" "YSync"
VIAddVersionKey "FileDescription" "YSync 剪贴板同步"
VIAddVersionKey "FileVersion" "0.6.14"
VIAddVersionKey "ProductVersion" "0.6.14"
VIAddVersionKey "LegalCopyright" ""

!include "MUI2.nsh"
!define MUI_ABORTWARNING
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "SimpChinese"

Section "Install"
  SetOutPath "$INSTDIR"
  File "E:\Vibe Coding\clipbridge\desktop\target\release\syncboard.exe"
  WriteUninstaller "$INSTDIR\uninstall.exe"
  ; Keep the old install path and registry keys so existing installations upgrade in place.
  CreateDirectory "$SMPROGRAMS\YSync"
  CreateShortcut "$SMPROGRAMS\YSync\YSync.lnk" "$INSTDIR\syncboard.exe"
  CreateShortcut "$SMPROGRAMS\YSync\卸载 YSync.lnk" "$INSTDIR\uninstall.exe"
  CreateShortcut "$DESKTOP\YSync.lnk" "$INSTDIR\syncboard.exe"
  Delete "$SMPROGRAMS\SyncBoard\SyncBoard.lnk"
  Delete "$SMPROGRAMS\SyncBoard\卸载 SyncBoard.lnk"
  RMDir "$SMPROGRAMS\SyncBoard"
  Delete "$SMPROGRAMS\SyncBoard.lnk"
  Delete "$DESKTOP\SyncBoard.lnk"
  WriteRegStr HKCU "Software\SyncBoard" "InstallDir" "$INSTDIR"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\SyncBoard" "DisplayName" "YSync"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\SyncBoard" "DisplayVersion" "0.6.14"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\SyncBoard" "DisplayIcon" "$INSTDIR\syncboard.exe"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\SyncBoard" "Publisher" "YSync"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\SyncBoard" "UninstallString" "$INSTDIR\uninstall.exe"
  WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\SyncBoard" "NoModify" 1
  WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\SyncBoard" "NoRepair" 1
SectionEnd

Section "Uninstall"
  Delete "$INSTDIR\syncboard.exe"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\YSync\YSync.lnk"
  Delete "$SMPROGRAMS\YSync\卸载 YSync.lnk"
  RMDir "$SMPROGRAMS\YSync"
  Delete "$SMPROGRAMS\SyncBoard\SyncBoard.lnk"
  Delete "$SMPROGRAMS\SyncBoard\卸载 SyncBoard.lnk"
  RMDir "$SMPROGRAMS\SyncBoard"
  Delete "$DESKTOP\YSync.lnk"
  Delete "$DESKTOP\SyncBoard.lnk"
  DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\SyncBoard"
  DeleteRegKey HKCU "Software\SyncBoard"
SectionEnd
