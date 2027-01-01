; Build with /DVERSION, /DPAYLOAD (the ZIP contents) and /DOUTPUT (the setup exe).
Unicode true
RequestExecutionLevel user
ManifestDPIAware true
SetCompressor /SOLID lzma
AllowSkipFiles off

!include "MUI2.nsh"
!include "Win\COM.nsh"
!include "Win\WinNT.nsh"
!include "WinVer.nsh"
!include "x64.nsh"

!define Shortcut "$SMPROGRAMS\honeyamp.lnk"
!define DesktopShortcut "$DESKTOP\honeyamp.lnk"
!define Uninstall "Software\Microsoft\Windows\CurrentVersion\Uninstall\archhaze24.honeyamp"
!define Startup "Software\Microsoft\Windows\CurrentVersion"
!define Home "https://github.com/archhaze24/honeyamp"

Var ExistingDir
Var CreateDesktop
Var ShortcutTarget
Var NewPlayer
Var NewLicense
Var NewReadme
Var NewNotices
Var NewUninstaller

Name "honeyamp"
InstallDir "$LOCALAPPDATA\Programs\honeyamp"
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
!define MUI_DIRECTORYPAGE_TEXT_TOP "Choose a folder you can write to. To move honeyamp later, uninstall it and run setup again. Your music and settings will stay in place."
!define MUI_PAGE_CUSTOMFUNCTION_PRE SkipDirectoryOnUpdate
!define MUI_PAGE_CUSTOMFUNCTION_LEAVE CheckDirectory
!insertmacro MUI_PAGE_DIRECTORY
Page custom ConfirmInstall CheckShortcuts
!insertmacro MUI_PAGE_INSTFILES
!define MUI_UNCONFIRMPAGE_TEXT_TOP "Remove honeyamp, its shortcuts and its login item? Your music, settings and library will stay on this computer."
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

Function SkipDirectoryOnUpdate
    ${If} $ExistingDir != ""
        Abort
    ${EndIf}
FunctionEnd

Function ToggleDesktop
    Pop $0
    ${NSD_GetState} $0 $CreateDesktop
FunctionEnd

Function ConfirmInstall
    ${If} $ExistingDir == ""
        !insertmacro MUI_HEADER_TEXT "Install honeyamp ${VERSION}" "Only for this Windows account"
    ${Else}
        !insertmacro MUI_HEADER_TEXT "Update honeyamp to ${VERSION}" "Only for this Windows account"
    ${EndIf}
    nsDialogs::Create 1018
    Pop $0
    ${If} $0 == error
        Abort
    ${EndIf}
    ${NSD_CreateLabel} 0 6u 100% 16u "If honeyamp is running, right-click its tray icon and choose Quit."
    Pop $0
    ${NSD_CreateLabel} 0 26u 100% 14u "Open honeyamp from the Start menu after installation."
    Pop $0
    ${NSD_CreateText} 0 44u 100% 14u "$INSTDIR"
    Pop $0
    ${NSD_Edit_SetReadOnly} $0 1
    ${If} $ExistingDir == ""
        ${NSD_CreateCheckbox} 0 68u 100% 16u "Create a &desktop shortcut"
        Pop $0
        ${NSD_SetState} $0 $CreateDesktop
        ${NSD_OnClick} $0 ToggleDesktop
    ${Else}
        EnableWindow $mui.Button.Back 0
        ${NSD_SetText} $mui.Button.Next "&Update"
        ${NSD_CreateLabel} 0 68u 100% 24u "To move honeyamp, uninstall it first and run setup again."
        Pop $0
    ${EndIf}
    ${If} ${FileExists} "$SMPROGRAMS\Scoop Apps\honeyamp.lnk"
        ${NSD_CreateLabel} 0 98u 100% 32u "Already installed with Scoop? Cancel and run scoop update honeyamp to update that copy."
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

; Use a full path even for a directory that doesn't exist yet. Leave room for
; the complete command in the Windows Run key.
!macro CheckPath
    StrCpy $3 $INSTDIR
    System::Call 'kernel32::GetFullPathNameW(w r3, i ${NSIS_MAX_STRLEN}, w .r0, p 0) i .r4'
    StrCpy $1 $INSTDIR 2 1
    StrLen $2 '"$INSTDIR\honeyamp.exe" --background'
    ${If} $4 <= 3
    ${OrIf} $INSTDIR != $0
    ${OrIf} $1 != ":\"
    ${OrIf} $2 >= 260
        MessageBox MB_OK|MB_ICONSTOP "Choose a folder on a drive, such as C:\Apps\honeyamp. Try a shorter path if the name is too long." /SD IDOK
        SetErrorLevel 183
        Abort
    ${EndIf}
!macroend

; A registration must identify this uninstaller in this folder. Never trust a
; caller's directory override or an outdated InstallLocation on its own.
!macro CheckRegistration
    !insertmacro CheckPath
    ReadRegStr $0 HKCU "${Uninstall}" "UninstallString"
    ReadRegStr $3 HKCU "${Uninstall}" "DisplayIcon"
    StrCpy $1 "$INSTDIR\Uninstall.exe"
    System::Call 'kernel32::GetFileAttributesW(w r1) i .r2'
    ${If} $ExistingDir != $INSTDIR
    ${OrIf} $0 != '"$1"'
    ${OrIf} $3 != "$INSTDIR\honeyamp.exe"
    ${OrIf} $2 == -1
    ${OrIf} $2 & ${FILE_ATTRIBUTE_DIRECTORY}
        MessageBox MB_OK|MB_ICONSTOP "Setup could not verify your installation. If you moved honeyamp, restore it to this folder and try again:$\r$\n$ExistingDir$\r$\nOtherwise, report the problem at github.com/archhaze24/honeyamp/issues." /SD IDOK
        SetErrorLevel 183
        Abort
    ${EndIf}
!macroend

Function .onInit
    ${IfNot} ${RunningX64}
    ${OrIfNot} ${AtLeastBuild} 15063
        MessageBox MB_OK|MB_ICONSTOP "honeyamp needs 64-bit Windows 10 version 1703 or later." /SD IDOK
        SetErrorLevel 1633
        Abort
    ${EndIf}
    !insertmacro SetupLock
    SetRegView 64
    StrCpy $CreateDesktop ${BST_UNCHECKED}
    ReadRegStr $ExistingDir HKCU "${Uninstall}" "InstallLocation"
    ${If} $ExistingDir != ""
        ; Keep the login item and any desktop shortcut pointing at the same file.
        StrCpy $INSTDIR $ExistingDir
        !insertmacro CheckRegistration
    ${EndIf}
FunctionEnd

; Run on leaving the directory page and again just before writing, including /S.
Function CheckDirectory
    ${If} $ExistingDir == ""
        !insertmacro CheckPath
        IfFileExists "$INSTDIR\honeyamp.exe" conflict
        IfFileExists "$INSTDIR\Uninstall.exe" conflict
        IfFileExists "$INSTDIR\LICENSE" conflict
        IfFileExists "$INSTDIR\README.md" conflict
        IfFileExists "$INSTDIR\THIRD-PARTY.txt" conflict
        Return
        conflict:
        MessageBox MB_OK|MB_ICONSTOP "Setup would replace existing files in $INSTDIR. Choose a different folder." /SD IDOK
        SetErrorLevel 183
        Abort
    ${EndIf}
FunctionEnd

; A link with the same name can belong to a different copy of the player.
!macro ReadShortcutTarget path
    StrCpy $ShortcutTarget ""
    !insertmacro ComHlpr_CreateInProcInstance ${CLSID_ShellLink} ${IID_IShellLink} r0 ".r2"
    ${If} $2 == 0
        ${IUnknown::QueryInterface} $0 '("${IID_IPersistFile}",.r1).r2'
        ${If} $2 == 0
            StrCpy $3 "${path}"
            ${IPersistFile::Load} $1 '(r3,${STGM_READ}).r2'
            ${IUnknown::Release} $1 ""
        ${EndIf}
        ; The ID list keeps Unicode names even if the link's legacy path
        ; uses a code page that cannot represent them.
        ${If} $2 == 0
            ${IShellLink::GetIDList} $0 '(.r4).r2'
        ${EndIf}
        ${IUnknown::Release} $0 ""
    ${EndIf}
    ${If} $2 == 0
        System::Call 'shell32::SHGetPathFromIDListW(p r4, w .r3) i .r2'
        System::Call 'ole32::CoTaskMemFree(p r4)'
        ${If} $2 != 0
            StrCpy $ShortcutTarget $3
        ${EndIf}
    ${EndIf}
!macroend

Function CheckShortcuts
    ${If} ${FileExists} "${Shortcut}"
        !insertmacro ReadShortcutTarget "${Shortcut}"
        ${If} $ExistingDir == ""
        ${OrIf} $ShortcutTarget != "$INSTDIR\honeyamp.exe"
            StrCpy $0 "${Shortcut}"
            Goto conflict
        ${EndIf}
    ${EndIf}
    ${If} $CreateDesktop == ${BST_CHECKED}
    ${AndIf} ${FileExists} "${DesktopShortcut}"
        StrCpy $0 "${DesktopShortcut}"
        Goto conflict
    ${EndIf}
    Return
    conflict:
    MessageBox MB_OK|MB_ICONSTOP "Rename this existing shortcut, then try again:$\r$\n$0" /SD IDOK
    SetErrorLevel 183
    Abort
FunctionEnd

; Check every existing file before replacing or removing any of them.
!macro CheckFile name
    StrCpy $2 "$INSTDIR\${name}"
    ${If} ${FileExists} "$2"
        ; Require write and delete access without changing the existing file.
        System::Call 'kernel32::CreateFileW(w r2, i 0x40010000, i 0, p 0, i 3, i 0, p 0) p .r0'
        ${If} $0 == -1
            !if "${name}" == "honeyamp.exe"
                MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "Right-click the honeyamp tray icon, choose Quit and try again." /SD IDCANCEL IDRETRY check_all
            !else
                MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "Close any app using this file and try again:$\r$\n$2" /SD IDCANCEL IDRETRY check_all
            !endif
            SetErrorLevel 32
            Abort
        ${EndIf}
        System::Call 'kernel32::CloseHandle(p r0)'
    ${EndIf}
!macroend

!macro CheckFiles
    ; A different file may have opened while the Retry dialog was visible.
    check_all:
    !insertmacro CheckFile "honeyamp.exe"
    !insertmacro CheckFile "LICENSE"
    !insertmacro CheckFile "README.md"
    !insertmacro CheckFile "THIRD-PARTY.txt"
    !insertmacro CheckFile "Uninstall.exe"
!macroend

Function CheckInstall
    Call CheckDirectory
    ${If} $ExistingDir != ""
        !insertmacro CheckFiles
    ${EndIf}
    Call CheckShortcuts
FunctionEnd

; Extract on the destination drive so each rename can replace the old file in one operation.
!macro Extract path name
    GetTempFileName ${path} "$INSTDIR"
    IfErrors failed
    File /oname=${path} "${PAYLOAD}\${name}"
    IfErrors failed
!macroend

!macro Replace path name
    StrCpy $1 "${path}"
    StrCpy $2 "$INSTDIR\${name}"
    System::Call 'kernel32::MoveFileExW(w r1, w r2, i r3) i .r0'
    ${If} $0 == 0
        Goto failed
    ${EndIf}
    StrCpy ${path} ""
!macroend

!macro RemoveTemp path
    ${If} ${path} != ""
        Delete "${path}"
    ${EndIf}
!macroend

Function .onInstFailed
    !insertmacro RemoveTemp $NewPlayer
    !insertmacro RemoveTemp $NewLicense
    !insertmacro RemoveTemp $NewReadme
    !insertmacro RemoveTemp $NewNotices
    !insertmacro RemoveTemp $NewUninstaller
FunctionEnd

Section
    Call CheckInstall
    ClearErrors
    SetOutPath "$INSTDIR"
    IfErrors failed
    !insertmacro Extract $NewPlayer "honeyamp.exe"
    !insertmacro Extract $NewLicense "LICENSE"
    !insertmacro Extract $NewReadme "README.md"
    !insertmacro Extract $NewNotices "THIRD-PARTY.txt"
    GetTempFileName $NewUninstaller "$INSTDIR"
    IfErrors failed
    WriteUninstaller "$NewUninstaller"
    IfErrors failed

    ; Check for new conflicts after extraction. Only updates may replace existing files.
    Call CheckInstall
    StrCpy $3 0
    ${If} $ExistingDir != ""
        StrCpy $3 1 ; MOVEFILE_REPLACE_EXISTING
    ${EndIf}
    ClearErrors
    !insertmacro Replace $NewLicense "LICENSE"
    !insertmacro Replace $NewReadme "README.md"
    !insertmacro Replace $NewNotices "THIRD-PARTY.txt"
    !insertmacro Replace $NewUninstaller "Uninstall.exe"
    !insertmacro Replace $NewPlayer "honeyamp.exe"
    ${IfNot} ${FileExists} "${Shortcut}"
        CreateShortcut "${Shortcut}" "$INSTDIR\honeyamp.exe"
    ${EndIf}
    ${If} $CreateDesktop == ${BST_CHECKED}
        CreateShortcut "${DesktopShortcut}" "$INSTDIR\honeyamp.exe"
    ${EndIf}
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
    SetErrorLevel 0
SectionEnd

Function un.onInit
    !insertmacro SetupLock
    SetRegView 64
    ReadRegStr $ExistingDir HKCU "${Uninstall}" "InstallLocation"
    !insertmacro CheckRegistration
FunctionEnd

!macro RemoveShortcut path
    ${If} ${FileExists} "${path}"
        !insertmacro ReadShortcutTarget "${path}"
        ${If} $ShortcutTarget == "$INSTDIR\honeyamp.exe"
            Delete "${path}"
        ${EndIf}
    ${EndIf}
!macroend

Section "Uninstall"
    !insertmacro CheckFiles
    ClearErrors
    !insertmacro RemoveShortcut "${Shortcut}"
    !insertmacro RemoveShortcut "${DesktopShortcut}"
    Delete "$INSTDIR\honeyamp.exe"
    Delete "$INSTDIR\LICENSE"
    Delete "$INSTDIR\README.md"
    Delete "$INSTDIR\THIRD-PARTY.txt"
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
