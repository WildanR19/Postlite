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
; Tauri's NSIS template registers under the product name, not the bundle id. Reusing that key is
; what makes this an in-place upgrade: the previous entry is replaced instead of duplicated.
!define UNINST_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${PRODUCT_NAME}"

Name "${PRODUCT_DISPLAY}"
OutFile "${OUTFILE}"
InstallDir "$LOCALAPPDATA\${PRODUCT_NAME}"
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

; Reuse the previous install directory, so an upgrade replaces the build in place even when the
; user picked somewhere other than the default. The registry value is quoted.
Function .onInit
  ReadRegStr $R0 HKCU "${UNINST_KEY}" "InstallLocation"
  StrCmp $R0 "" done
  StrCpy $R1 $R0 1
  StrCmp $R1 "$\"" 0 unquoted
  StrLen $R2 $R0
  IntOp $R2 $R2 - 2
  StrCpy $R3 $R0 $R2 1
  StrCpy $INSTDIR $R3
  Goto done
  unquoted:
  StrCpy $INSTDIR $R0
  done:
FunctionEnd

Section "Install"
  ; A previous build in the same directory is uninstalled first, silently, so the upgrade
  ; replaces it rather than stacking a second copy. Both the Tauri installer and this one leave
  ; `uninstall.exe` beside the binary, so the file itself is the reliable signal; the registry
  ; entry can be stale or point at a different directory the user chose.
  IfFileExists "$INSTDIR\uninstall.exe" 0 no_previous
  ExecWait '"$INSTDIR\uninstall.exe" /S _?=$INSTDIR'
  no_previous:

  SetOutPath "$INSTDIR"
  File "${SOURCE_EXE}"
  WriteUninstaller "$INSTDIR\uninstall.exe"

  CreateDirectory "$SMPROGRAMS\Postlite"
  CreateShortcut "$SMPROGRAMS\Postlite\Postlite.lnk" "$INSTDIR\${PRODUCT_NAME}.exe"
  CreateShortcut "$DESKTOP\Postlite.lnk" "$INSTDIR\${PRODUCT_NAME}.exe"

  WriteRegStr HKCU "${UNINST_KEY}" "DisplayName" "${PRODUCT_DISPLAY}"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayVersion" "${PRODUCT_VERSION}"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayIcon" "$\"$INSTDIR\${PRODUCT_NAME}.exe$\""
  WriteRegStr HKCU "${UNINST_KEY}" "InstallLocation" "$\"$INSTDIR$\""
  WriteRegStr HKCU "${UNINST_KEY}" "Publisher" "Postlite"
  WriteRegStr HKCU "${UNINST_KEY}" "UninstallString" "$\"$INSTDIR\uninstall.exe$\""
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
