; Kalam installer. For the current user only, so Windows never asks for an administrator password.
; Build: makensis -DVERSION=2.0.0 -DEXE=..\target\release\Kalam.exe installer\kalam.nsi
Unicode true
ManifestDPIAware true
SetCompressor /SOLID lzma
RequestExecutionLevel user

!ifndef VERSION
  !error "pass -DVERSION=x.y.z"
!endif
!ifndef EXE
  !define EXE "..\target\release\Kalam.exe"
!endif
!ifndef OUT
  !define OUT "Kalam-Setup.exe"
!endif

!include MUI2.nsh
!include FileFunc.nsh
!include LogicLib.nsh
!include WinVer.nsh
!include x64.nsh

!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\Kalam"
!define RUN_KEY "Software\Microsoft\Windows\CurrentVersion\Run"

Name "Kalam"
OutFile "${OUT}"
InstallDir "$LOCALAPPDATA\Programs\Kalam"
InstallDirRegKey HKCU "${UNINSTALL_KEY}" "InstallLocation"
BrandingText "Kalam ${VERSION}"
VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "Kalam"
VIAddVersionKey "FileDescription" "Kalam installer"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "LegalCopyright" "Kalam"

!define MUI_ICON "..\assets\kalam.ico"
!define MUI_UNICON "..\assets\kalam.ico"
!define MUI_ABORTWARNING
!define MUI_FINISHPAGE_RUN "$INSTDIR\Kalam.exe"
!define MUI_FINISHPAGE_RUN_TEXT "$(OPEN_NOW)"

!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"
!insertmacro MUI_LANGUAGE "Arabic"

LangString OPEN_NOW ${LANG_ENGLISH} "Open Kalam"
LangString OPEN_NOW ${LANG_ARABIC} "افتح كلام"
LangString OLD_WINDOWS ${LANG_ENGLISH} "Kalam needs 64-bit Windows 10 (version 1809) or newer."
LangString OLD_WINDOWS ${LANG_ARABIC} "كلام محتاج ويندوز 10 (إصدار 1809) 64-بت أو أحدث."
LangString STILL_OPEN ${LANG_ENGLISH} "Kalam is still open. Close it from the icon next to the clock, then try again."
LangString STILL_OPEN ${LANG_ARABIC} "كلام لسه مفتوح. اقفله من الأيقونة اللي جنب الساعة وجرّب تاني."
LangString DELETE_DATA ${LANG_ENGLISH} "Also delete your history, dictionary, recordings and saved keys?$\n$\nChoose No to keep them for the next time you install Kalam."
LangString DELETE_DATA ${LANG_ARABIC} "تمسح كمان السجل والقاموس والتسجيلات والمفاتيح المحفوظة؟$\n$\nاختار (لا) لو عايز تلاقيهم لما تثبّت كلام تاني."

; Asks a running Kalam to quit, and waits until its file can be replaced.
!macro CLOSE_KALAM
  ${If} ${FileExists} "$INSTDIR\Kalam.exe"
    ExecWait '"$INSTDIR\Kalam.exe" --quit'
    StrCpy $0 0
    ${Do}
      ClearErrors
      FileOpen $1 "$INSTDIR\Kalam.exe" a
      ${IfNot} ${Errors}
        FileClose $1
        ${ExitDo}
      ${EndIf}
      IntOp $0 $0 + 1
      ${If} $0 > 40
        MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "$(STILL_OPEN)" /SD IDCANCEL IDRETRY +2
        Abort
        StrCpy $0 0
      ${EndIf}
      Sleep 250
    ${Loop}
  ${EndIf}
!macroend

; Kalam 1 ran from a folder of scripts and may have been started at sign-in. Two of them would type everything twice.
; Its history and settings stay; Kalam takes them over at its first start.
!macro RETIRE_KALAM_1
  Delete "$SMSTARTUP\Kalam.lnk"
  ${If} ${FileExists} "$APPDATA\Kalam\settings.json"
    nsExec::Exec `powershell -NoProfile -NonInteractive -Command "Get-CimInstance Win32_Process | Where-Object { $$_.Name -eq 'pythonw.exe' -and $$_.CommandLine -match '\x22([^\x22]+)\\app\.py' -and (Test-Path (Join-Path $$Matches[1] 'Kalam.vbs')) } | ForEach-Object { Stop-Process -Id $$_.ProcessId -Force }"`
    Pop $0
  ${EndIf}
!macroend

Function .onInit
  ${IfNot} ${RunningX64}
  ${OrIfNot} ${AtLeastWin10}
  ${OrIfNot} ${AtLeastBuild} 17763
    MessageBox MB_OK|MB_ICONSTOP "$(OLD_WINDOWS)" /SD IDOK
    Abort
  ${EndIf}
FunctionEnd

Section
  !insertmacro CLOSE_KALAM
  !insertmacro RETIRE_KALAM_1
  SetOutPath "$INSTDIR"
  File "/oname=Kalam.exe" "${EXE}"
  WriteUninstaller "$INSTDIR\Uninstall.exe"
  CreateShortcut "$SMPROGRAMS\Kalam.lnk" "$INSTDIR\Kalam.exe"
  CreateShortcut "$DESKTOP\Kalam.lnk" "$INSTDIR\Kalam.exe"

  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayName" "Kalam"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayIcon" "$INSTDIR\Kalam.exe"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "Publisher" "Kalam"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegStr HKCU "${UNINSTALL_KEY}" "QuietUninstallString" '"$INSTDIR\Uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoRepair" 1
  ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
  IntFmt $0 "0x%08X" $0
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "EstimatedSize" $0
SectionEnd

Section "Uninstall"
  !insertmacro CLOSE_KALAM
  Delete "$INSTDIR\Kalam.exe"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\Kalam.lnk"
  Delete "$DESKTOP\Kalam.lnk"
  DeleteRegValue HKCU "${RUN_KEY}" "Kalam"
  nsExec::Exec 'schtasks /Delete /F /TN "Kalam keep-alive"'
  Pop $0
  DeleteRegKey HKCU "${UNINSTALL_KEY}"
  ; The web view's cache and the offline model can always be rebuilt.
  RMDir /r "$LOCALAPPDATA\Kalam"
  MessageBox MB_YESNO|MB_ICONQUESTION|MB_DEFBUTTON2 "$(DELETE_DATA)" /SD IDNO IDNO keep
    RMDir /r "$APPDATA\Kalam"
  keep:
SectionEnd
