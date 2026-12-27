; Windows installer for the current user (no administrator needed).
; Usage: makensis -DVERSION=0.1.0 -DEXE=path\pane-viewer.exe data/windows.nsi
; With -DX64 the installer itself is 64-bit (Debian's NSIS; the official one lacks it).
!ifdef X64
  Target amd64-unicode
!else
  Unicode true
!endif
!include MUI2.nsh
!include FileFunc.nsh

!define NAME "Pane Viewer"
!define PROGID "PaneViewer.Image"
!define UNINST "Software\Microsoft\Windows\CurrentVersion\Uninstall\PaneViewer"
!ifndef OUT
  !define OUT "pane-viewer-${VERSION}-setup.exe"
!endif

Name "${NAME}"
OutFile "${OUT}"
InstallDir "$LOCALAPPDATA\Programs\${NAME}"
RequestExecutionLevel user
SetCompressor /SOLID lzma
ManifestDPIAware true
VIProductVersion "${VERSION}.0"
VIAddVersionKey ProductName "${NAME}"
VIAddVersionKey FileDescription "${NAME}"
VIAddVersionKey FileVersion "${VERSION}"
VIAddVersionKey LegalCopyright "GPL-3.0-or-later"

!define MUI_ICON "..\assets\icon.ico"
!define MUI_UNICON "..\assets\icon.ico"
!define MUI_FINISHPAGE_RUN "$INSTDIR\pane-viewer.exe"
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"
!insertmacro MUI_LANGUAGE "Spanish"

; Same list as `EXTENSIONS` in src/decode.rs (checked by a test).
!macro EACH_EXTENSION DO
  !insertmacro ${DO} jpg
  !insertmacro ${DO} jpeg
  !insertmacro ${DO} jpe
  !insertmacro ${DO} jfif
  !insertmacro ${DO} png
  !insertmacro ${DO} apng
  !insertmacro ${DO} gif
  !insertmacro ${DO} webp
  !insertmacro ${DO} tif
  !insertmacro ${DO} tiff
  !insertmacro ${DO} tga
  !insertmacro ${DO} dds
  !insertmacro ${DO} bmp
  !insertmacro ${DO} ico
  !insertmacro ${DO} hdr
  !insertmacro ${DO} exr
  !insertmacro ${DO} pbm
  !insertmacro ${DO} pgm
  !insertmacro ${DO} ppm
  !insertmacro ${DO} pnm
  !insertmacro ${DO} pam
  !insertmacro ${DO} qoi
  !insertmacro ${DO} ff
  !insertmacro ${DO} svg
  !insertmacro ${DO} svgz
  !insertmacro ${DO} avif
  !insertmacro ${DO} heic
  !insertmacro ${DO} heif
  !insertmacro ${DO} hif
  !insertmacro ${DO} jxl
!macroend

; Offered in "Open with" and Default apps, without changing the user's choices.
!macro REGISTER EXT
  WriteRegStr HKCU "Software\Classes\.${EXT}\OpenWithProgids" "${PROGID}" ""
  WriteRegStr HKCU "Software\PaneViewer\Capabilities\FileAssociations" ".${EXT}" "${PROGID}"
!macroend
!macro UNREGISTER EXT
  DeleteRegValue HKCU "Software\Classes\.${EXT}\OpenWithProgids" "${PROGID}"
!macroend

Section
  SetOutPath "$INSTDIR"
  File "/oname=pane-viewer.exe" "${EXE}"
  WriteUninstaller "$INSTDIR\uninstall.exe"
  CreateShortcut "$SMPROGRAMS\${NAME}.lnk" "$INSTDIR\pane-viewer.exe"

  WriteRegStr HKCU "Software\Classes\${PROGID}" "" "$(IMAGE)"
  WriteRegStr HKCU "Software\Classes\${PROGID}\Application" "ApplicationName" "${NAME}"
  WriteRegStr HKCU "Software\Classes\${PROGID}\DefaultIcon" "" "$INSTDIR\pane-viewer.exe,0"
  WriteRegStr HKCU "Software\Classes\${PROGID}\shell\open\command" "" '"$INSTDIR\pane-viewer.exe" "%1"'
  WriteRegStr HKCU "Software\PaneViewer\Capabilities" "ApplicationName" "${NAME}"
  WriteRegStr HKCU "Software\PaneViewer\Capabilities" "ApplicationDescription" "${NAME}"
  WriteRegStr HKCU "Software\RegisteredApplications" "${NAME}" "Software\PaneViewer\Capabilities"
  !insertmacro EACH_EXTENSION REGISTER

  WriteRegStr HKCU "${UNINST}" "DisplayName" "${NAME}"
  WriteRegStr HKCU "${UNINST}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINST}" "DisplayIcon" "$INSTDIR\pane-viewer.exe"
  WriteRegStr HKCU "${UNINST}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINST}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "${UNINST}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINST}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINST}" "NoRepair" 1
  ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
  WriteRegDWORD HKCU "${UNINST}" "EstimatedSize" $0
  ; Tell Explorer about the new associations.
  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
SectionEnd

; Keeps the preferences in %APPDATA%\Pane Viewer.
Section Uninstall
  Delete "$INSTDIR\pane-viewer.exe"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\${NAME}.lnk"
  !insertmacro EACH_EXTENSION UNREGISTER
  DeleteRegKey HKCU "Software\Classes\${PROGID}"
  DeleteRegKey HKCU "Software\PaneViewer"
  DeleteRegValue HKCU "Software\RegisteredApplications" "${NAME}"
  DeleteRegKey HKCU "${UNINST}"
  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
SectionEnd

LangString IMAGE ${LANG_ENGLISH} "Image"
LangString IMAGE ${LANG_SPANISH} "Imagen"
