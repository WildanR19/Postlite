; Postlite installer for Windows.
;
; Built by the release workflow with the version and paths supplied as defines:
;   makensis -DPRODUCT_VERSION=0.2.11 -DSOURCE_EXE=<abs postlite.exe> -DOUTFILE=<abs setup.exe> postlite.nsi
;
; The identity matches the Tauri build it replaces: the same install directory, the same
; uninstall key, and the same binary name, so upgrading installs over the previous version
; instead of leaving two copies side by side.

Unicode true
!include "MUI2.nsh"

!ifndef PRODUCT_VERSION
  !define PRODUCT_VERSION "0.0.0"
!endif
!ifndef SOURCE_EXE
  !define SOURCE_EXE "..\target\release\postlite.exe"
!endif
!ifndef OUTFILE
  !define OUTFILE "postlite_${PRODUCT_VERSION}_x64-setup.exe"
!endif
!ifndef APP_ICON
  !define APP_ICON "..\..\src-tauri\icons\icon.ico"
!endif

!define PRODUCT_NAME "postlite"
!define PRODUCT_DISPLAY "Postlite"
!define BUNDLEID "app.postlite.desktop"
!define UNINST_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${BUNDLEID}"

Name "${PRODUCT_DISPLAY}"
OutFile "${OUTFILE}"
InstallDir "$LOCALAPPDATA\${PRODUCT_NAME}"
InstallDirRegKey HKCU "${UNINST_KEY}" "InstallLocation"
RequestExecutionLevel user
SetCompressor /SOLID lzma
SetShellVarContext current

VIProductVersion "${PRODUCT_VERSION}.0"
VIAddVersionKey "ProductName" "${PRODUCT_DISPLAY}"
VIAddVersionKey "FileDescription" "${PRODUCT_DISPLAY} installer"
VIAddVersionKey "FileVersion" "${PRODUCT_VERSION}"
VIAddVersionKey "ProductVersion" "${PRODUCT_VERSION}"
VIAddVersionKey "LegalCopyright" "MIT License"

!define MUI_ICON "${APP_ICON}"
!define MUI_UNICON "${APP_ICON}"
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

Section "Install"
  ; A previous build in the same directory is uninstalled first, silently, so the upgrade
  ; replaces it rather than stacking a second copy.
  ReadRegStr $R0 HKCU "${UNINST_KEY}" "UninstallString"
  StrCmp $R0 "" no_previous
  ReadRegStr $R1 HKCU "${UNINST_KEY}" "InstallLocation"
  StrCmp $R1 $INSTDIR 0 no_previous
  ExecWait '$R0 /S _?=$INSTDIR'
  no_previous:

  SetOutPath "$INSTDIR"
  File "${SOURCE_EXE}"
  WriteUninstaller "$INSTDIR\uninstall.exe"

  CreateDirectory "$SMPROGRAMS\Postlite"
  CreateShortcut "$SMPROGRAMS\Postlite\Postlite.lnk" "$INSTDIR\${PRODUCT_NAME}.exe"
  CreateShortcut "$DESKTOP\Postlite.lnk" "$INSTDIR\${PRODUCT_NAME}.exe"

  WriteRegStr HKCU "${UNINST_KEY}" "DisplayName" "${PRODUCT_DISPLAY}"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayVersion" "${PRODUCT_VERSION}"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayIcon" "$INSTDIR\${PRODUCT_NAME}.exe"
  WriteRegStr HKCU "${UNINST_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINST_KEY}" "Publisher" "Postlite"
  WriteRegStr HKCU "${UNINST_KEY}" "UninstallString" "$INSTDIR\uninstall.exe"
  WriteRegDWORD HKCU "${UNINST_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINST_KEY}" "NoRepair" 1
SectionEnd

Section "Uninstall"
  Delete "$INSTDIR\${PRODUCT_NAME}.exe"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\Postlite\Postlite.lnk"
  RMDir "$SMPROGRAMS\Postlite"
  Delete "$DESKTOP\Postlite.lnk"
  DeleteRegKey HKCU "${UNINST_KEY}"
SectionEnd
