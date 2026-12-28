; Build with /DVERSION, /DPAYLOAD (the ZIP contents) and /DOUTPUT (the setup exe).
Unicode true
RequestExecutionLevel user
ManifestDPIAware true
SetCompressor /SOLID lzma

!include "MUI2.nsh"
!include "WinVer.nsh"
!include "x64.nsh"

!define Path "$LOCALAPPDATA\Programs\honeyamp"
!define Shortcut "$SMPROGRAMS\honeyamp.lnk"
!define Uninstall "Software\Microsoft\Windows\CurrentVersion\Uninstall\archhaze24.honeyamp"
!define Startup "Software\Microsoft\Windows\CurrentVersion"
!define Home "https://github.com/archhaze24/honeyamp"

Name "honeyamp"
OutFile "${OUTPUT}"
BrandingText "honeyamp ${VERSION}"
!searchparse /noerrors "${VERSION}" "" Numbers "-"
VIProductVersion "${Numbers}.0"
VIAddVersionKey "ProductName" "honeyamp"
VIAddVersionKey "FileDescription" "honeyamp Setup"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "CompanyName" "archhaze24"
VIAddVersionKey "LegalCopyright" "honeyamp contributors"

!define MUI_ICON "honeyamp.ico"
!define MUI_UNICON "honeyamp.ico"
Page custom ConfirmInstall
!insertmacro MUI_PAGE_INSTFILES
!define MUI_UNCONFIRMPAGE_TEXT_TOP "Remove honeyamp and its Start menu shortcut? Your music, settings and library will stay on this computer."
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

Function ConfirmInstall
    !insertmacro MUI_HEADER_TEXT "Install honeyamp ${VERSION}" "Only for this Windows account"
    nsDialogs::Create 1018
    Pop $0
    ${If} $0 == error
        Abort
    ${EndIf}
    ${NSD_CreateLabel} 0 6u 100% 16u "If honeyamp is running, right-click its tray icon and choose Quit."
    Pop $0
    ${NSD_CreateLabel} 0 30u 100% 46u "Open honeyamp from the Start menu after installation.$\r$\n$\r$\n$INSTDIR"
    Pop $0
    ${If} ${FileExists} "$SMPROGRAMS\Scoop Apps\honeyamp.lnk"
        ${NSD_CreateLabel} 0 84u 100% 34u "Already installed with Scoop? Cancel and run scoop update honeyamp to update that copy."
        Pop $0
    ${EndIf}
    nsDialogs::Show
FunctionEnd

; Hold the handle until exit. Installation and removal share one lock.
!macro SetupLock
    System::Call 'kernel32::CreateMutexW(p 0, i 0, w "Local\archhaze24.honeyamp.Setup") p .r0 ?e'
    Pop $1
    ${If} $0 == 0
    ${OrIf} $1 == 183
        MessageBox MB_OK|MB_ICONSTOP "Another honeyamp installer is open. Close it and try again." /SD IDOK
        SetErrorLevel 1618
        Abort
    ${EndIf}
!macroend

; A fixed per-user folder keeps upgrades and the login item on the same path.
; Never take over a portable copy or uninstall from a caller-supplied folder.
Function .onInit
    ${IfNot} ${RunningX64}
    ${OrIfNot} ${AtLeastBuild} 15063
        MessageBox MB_OK|MB_ICONSTOP "honeyamp needs 64-bit Windows 10 version 1703 or later." /SD IDOK
        SetErrorLevel 1633
        Abort
    ${EndIf}
    !insertmacro SetupLock
    SetRegView 64
    StrCpy $INSTDIR "${Path}"
    ReadRegStr $0 HKCU "${Uninstall}" "InstallLocation"
    ${If} $0 == ""
        ${If} ${FileExists} "${Shortcut}"
            MessageBox MB_OK|MB_ICONSTOP "Rename this existing shortcut, then try again:$\r$\n${Shortcut}" /SD IDOK
            SetErrorLevel 183
            Abort
        ${EndIf}
        IfFileExists "$INSTDIR\honeyamp.exe" conflict
        IfFileExists "$INSTDIR\Uninstall.exe" conflict
        IfFileExists "$INSTDIR\LICENSE" conflict
        IfFileExists "$INSTDIR\README.md" conflict
        IfFileExists "$INSTDIR\THIRD-PARTY.txt" conflict
        Return
        conflict:
        MessageBox MB_OK|MB_ICONSTOP "Move the existing files out of this folder, then try again:$\r$\n$INSTDIR" /SD IDOK
        SetErrorLevel 183
        Abort
    ${ElseIf} $0 != $INSTDIR
        MessageBox MB_OK|MB_ICONSTOP "Another copy is installed in $0. Uninstall it from Windows Settings first." /SD IDOK
        SetErrorLevel 183
        Abort
    ${EndIf}
FunctionEnd

; Windows holds the executable open while the player is running, even in the tray.
!macro CheckPlayer
    IfFileExists "$INSTDIR\honeyamp.exe" 0 ready
    retry:
    System::Call 'kernel32::CreateFileW(w "$INSTDIR\honeyamp.exe", i 0x40000000, i 0, p 0, i 3, i 0, p 0) p .r0'
    ${If} $0 == -1
        MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "honeyamp.exe is in use. Right-click the tray icon, choose Quit and try again." /SD IDCANCEL IDRETRY retry
        SetErrorLevel 32
        Abort
    ${EndIf}
    System::Call 'kernel32::CloseHandle(p r0)'
    ready:
!macroend

Section
    !insertmacro CheckPlayer
    SetOutPath "$INSTDIR"

    ; Extract beside the old executable. A cancelled write must leave it runnable.
    ClearErrors
    GetTempFileName $1 "$INSTDIR"
    IfErrors failed
    File /oname=$1 "${PAYLOAD}\honeyamp.exe"
    System::Call 'kernel32::MoveFileExW(w r1, w "$INSTDIR\honeyamp.exe", i 1) i .r0'
    ${If} $0 == 0
        Delete "$1"
        Goto failed
    ${EndIf}

    File "${PAYLOAD}\LICENSE"
    File "${PAYLOAD}\README.md"
    File "${PAYLOAD}\THIRD-PARTY.txt"
    WriteUninstaller "$INSTDIR\Uninstall.exe"
    CreateShortcut "${Shortcut}" "$INSTDIR\honeyamp.exe"
    WriteRegStr HKCU "${Uninstall}" "DisplayName" "honeyamp"
    WriteRegStr HKCU "${Uninstall}" "Publisher" "archhaze24"
    WriteRegStr HKCU "${Uninstall}" "DisplayVersion" "${VERSION}"
    WriteRegStr HKCU "${Uninstall}" "InstallLocation" "$INSTDIR"
    WriteRegStr HKCU "${Uninstall}" "DisplayIcon" "$INSTDIR\honeyamp.exe"
    WriteRegStr HKCU "${Uninstall}" "URLInfoAbout" "${Home}"
    WriteRegStr HKCU "${Uninstall}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
    WriteRegStr HKCU "${Uninstall}" "QuietUninstallString" '"$INSTDIR\Uninstall.exe" /S'
    SectionGetSize 0 $0
    WriteRegDWORD HKCU "${Uninstall}" "EstimatedSize" $0
    WriteRegDWORD HKCU "${Uninstall}" "NoModify" 1
    WriteRegDWORD HKCU "${Uninstall}" "NoRepair" 1
    IfErrors failed installed
    failed:
    MessageBox MB_OK|MB_ICONSTOP "Could not install honeyamp in $INSTDIR. Check that you can write to this folder and try again." /SD IDOK
    SetErrorLevel 1
    Abort
    installed:
SectionEnd

Function un.onInit
    !insertmacro SetupLock
    SetRegView 64
    ReadRegStr $0 HKCU "${Uninstall}" "InstallLocation"
    ${If} $INSTDIR != "${Path}"
    ${OrIf} $0 != $INSTDIR
        MessageBox MB_OK|MB_ICONSTOP "Remove the installed copy from Windows Settings under Apps." /SD IDOK
        SetErrorLevel 1
        Abort
    ${EndIf}
FunctionEnd

Section "Uninstall"
    !insertmacro CheckPlayer
    ClearErrors
    Delete "$INSTDIR\honeyamp.exe"
    Delete "$INSTDIR\LICENSE"
    Delete "$INSTDIR\README.md"
    Delete "$INSTDIR\THIRD-PARTY.txt"
    Delete "${Shortcut}"
    ${If} ${Errors}
        SetErrorLevel 1
        Abort "Could not remove honeyamp. Close any open files and try again."
    ${EndIf}

    ReadRegStr $0 HKCU "${Startup}\Run" "honeyamp"
    ${If} $0 == '"$INSTDIR\honeyamp.exe" --background'
        DeleteRegValue HKCU "${Startup}\Run" "honeyamp"
        DeleteRegValue HKCU "${Startup}\Explorer\StartupApproved\Run" "honeyamp"
    ${EndIf}
    DeleteRegKey HKCU "${Uninstall}"
    Delete "$INSTDIR\Uninstall.exe"
    RMDir "$INSTDIR"
SectionEnd
