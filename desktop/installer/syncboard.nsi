; Handmade NSIS installer for SyncBoard (the tauri bundler download is blocked here).
Unicode true
SetCompressor /SOLID lzma
Name "SyncBoard"
OutFile "E:\Vibe Coding\clipbridge\desktop\dist\SyncBoard-Setup-0.6.11.exe"
InstallDir "$LOCALAPPDATA\Programs\SyncBoard"
InstallDirRegKey HKCU "Software\SyncBoard" "InstallDir"
RequestExecutionLevel user
Icon "E:\Vibe Coding\clipbridge\desktop\app\icons\icon.ico"
UninstallIcon "E:\Vibe Coding\clipbridge\desktop\app\icons\icon.ico"

VIProductVersion "0.6.11.0"
VIAddVersionKey "ProductName" "SyncBoard"
VIAddVersionKey "FileDescription" "SyncBoard 剪贴板同步"
VIAddVersionKey "FileVersion" "0.6.11"
VIAddVersionKey "ProductVersion" "0.6.11"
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
  CreateDirectory "$SMPROGRAMS\SyncBoard"
  CreateShortcut "$SMPROGRAMS\SyncBoard\SyncBoard.lnk" "$INSTDIR\syncboard.exe"
  CreateShortcut "$SMPROGRAMS\SyncBoard\卸载 SyncBoard.lnk" "$INSTDIR\uninstall.exe"
  CreateShortcut "$DESKTOP\SyncBoard.lnk" "$INSTDIR\syncboard.exe"
  WriteRegStr HKCU "Software\SyncBoard" "InstallDir" "$INSTDIR"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\SyncBoard" "DisplayName" "SyncBoard"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\SyncBoard" "DisplayVersion" "0.6.11"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\SyncBoard" "DisplayIcon" "$INSTDIR\syncboard.exe"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\SyncBoard" "Publisher" "SyncBoard"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\SyncBoard" "UninstallString" "$INSTDIR\uninstall.exe"
  WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\SyncBoard" "NoModify" 1
  WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\SyncBoard" "NoRepair" 1
SectionEnd

Section "Uninstall"
  Delete "$INSTDIR\syncboard.exe"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\SyncBoard\SyncBoard.lnk"
  Delete "$SMPROGRAMS\SyncBoard\卸载 SyncBoard.lnk"
  RMDir "$SMPROGRAMS\SyncBoard"
  Delete "$DESKTOP\SyncBoard.lnk"
  DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\SyncBoard"
  DeleteRegKey HKCU "Software\SyncBoard"
SectionEnd
