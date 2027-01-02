# The 3.13 cross-platform bundle reports its build date as the version.
!if "${NSIS_VERSION}" != "v3.13"
  !if "${NSIS_VERSION}" != "v28-Oct-2026.cvs"
    !error "Use the NSIS 3.13 bundle from docs/windows-installation.md."
  !endif
!endif

Unicode true
RequestExecutionLevel user
ManifestSupportedOS all
SetCompressor zlib
CRCCheck force
AllowSkipFiles off
Name "Spoke"
OutFile "output\Spoke-Setup.exe"
Icon "payload\Spoke.ico"
UninstallIcon "payload\Spoke.ico"
VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "Spoke"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "FileVersion" "${VERSION}.0"
VIAddVersionKey "FileDescription" "Spoke Setup"
VIAddVersionKey "LegalCopyright" "Copyright © 2026 Spoke contributors"

!include LogicLib.nsh
!include WinVer.nsh
!include x64.nsh
!include WordFunc.nsh
!include FileFunc.nsh
!include Win\COM.nsh
!define KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\Spoke"
!define APP "$INSTDIR\App"
!define TARGET "${APP}\SpokeMail.exe"

Page instfiles
UninstPage uninstConfirm
UninstPage instfiles
UninstallText "Remove Spoke and its shortcuts? Accounts and local mail will be kept."
ShowInstDetails nevershow
ShowUninstDetails nevershow

Var Tree
Var Relative
Var Link
Var TargetPath
Var PriorVersion
Var CreatedStart
Var CreatedDesktop
Var InspectOnly
Var Extra
Var Retries
Var SessionGuard
Var ProfileGuard

!macro Stop TEXT
  MessageBox MB_OK|MB_ICONSTOP "${TEXT}" /SD IDOK
  SetErrorLevel 2
  Abort
!macroend

!macro CheckDirectory PATH
  System::Call 'kernel32::GetFileAttributesW(w "${PATH}") i.r0'
  ${If} $0 <> -1
    IntOp $0 $0 & 0x410 ; directory, but not a reparse point
    ${If} $0 <> 0x10
      !insertmacro Stop "Expected an ordinary folder at ${PATH}."
    ${EndIf}
  ${EndIf}
!macroend

!macro CheckOwned PATH
  !insertmacro CheckDirectory "${PATH}"
  ${If} $0 <> -1
    ReadINIStr $1 "${PATH}\payload.ini" "Spoke.x64.v1" "Managed"
    ${If} $1 != "1"
      ; An interrupted extraction or a held working directory can leave an empty folder.
      FindFirst $2 $3 "${PATH}\*"
      ${While} $3 != ""
        ${If} $3 != "."
        ${AndIf} $3 != ".."
          FindClose $2
          !insertmacro Stop "Setup cannot replace an unrecognized folder at ${PATH}."
        ${EndIf}
        FindNext $2 $3
      ${EndWhile}
      FindClose $2
    ${EndIf}
  ${EndIf}
!macroend

!macro MoveTree FROM TO
  StrCpy $Retries 20
  ${Do}
    ClearErrors
    ; No replacement or copy fallback. In particular, a TEMP on another
    ; volume must never leave a partially copied inventory in Incoming.
    StrCpy $0 0
    System::Call 'kernel32::MoveFileExW(w "${FROM}", w "${TO}", i 0) i.r0'
    ${IfNot} ${Errors}
    ${AndIf} $0 <> 0
      ${ExitDo}
    ${EndIf}
    IntOp $Retries $Retries - 1
    ${If} $Retries = 0
      SetErrors
      ${ExitDo}
    ${EndIf}
    Sleep 250
  ${Loop}
!macroend

!macro ReserveInstance NAME HANDLE
  System::Call 'kernel32::CreateMutexW(p 0, i 0, w "${NAME}") p.r0 ?e'
  Pop $1
  ${If} $0 P= 0
    !insertmacro Stop "Windows could not check whether Spoke is running."
  ${ElseIf} $1 = 183
    !insertmacro Stop "Close Spoke and try again."
  ${EndIf}
  StrCpy ${HANDLE} $0
!macroend

!macro AllowLaunch
  ; The completion page may stay open after all files are in place.
  System::Call 'kernel32::CloseHandle(p $ProfileGuard)'
  System::Call 'kernel32::CloseHandle(p $SessionGuard)'
!macroend

!macro Shared PREFIX INIT
Function ${INIT}
  SetShellVarContext current
  SetRegView 64
  ; Override /D and the uninstaller's _?= argument before any file operation.
  StrCpy $INSTDIR "$LOCALAPPDATA\Programs\Spoke"
  ${If} $LOCALAPPDATA == ""
  ${OrIfNot} ${IsNativeAMD64}
  ${OrIfNot} ${AtLeastBuild} 19041
    !insertmacro Stop "Spoke requires x64 Windows 10 build 19041 or later."
  ${EndIf}
  System::Call 'kernel32::CreateMutexW(p 0, i 0, w "Local\Spoke.X64.Setup") p.r0 ?e'
  Pop $1
  ${If} $0 P= 0
  ${OrIf} $1 = 183
    !insertmacro Stop "Another Spoke setup is running. Wait for it to finish."
  ${EndIf}
  ; Keep the session lock for earlier builds. A second lock covers this
  ; account across sessions without blocking another user's installation.
  !insertmacro ReserveInstance "Local\SpokeMail.Desktop" $SessionGuard
  System::Call 'advapi32::OpenProcessToken(p -1, i 8, *p .r2) i.r0'
  ${If} $0 = 0
    !insertmacro Stop "Windows could not identify the current account."
  ${EndIf}
  ; TokenUser starts with a SID pointer. 128 bytes covers TOKEN_USER and a full SID.
  System::Alloc 128
  Pop $3
  System::Call 'advapi32::GetTokenInformation(p r2, i 1, p r3, i 128, *i .r4) i.r0'
  System::Call 'kernel32::CloseHandle(p r2)'
  ${If} $0 <> 0
    System::Call '*$3(p.r4)'
    System::Call 'advapi32::ConvertSidToStringSidW(p r4, *p .r5) i.r0'
  ${EndIf}
  System::Free $3
  ${If} $0 = 0
    !insertmacro Stop "Windows could not identify the current account."
  ${EndIf}
  System::Call 'kernel32::lstrcpynW(w .r4, p r5, i 256)'
  System::Call 'kernel32::LocalFree(p r5)'
  !insertmacro ReserveInstance "Global\SpokeMail.Desktop.$4" $ProfileGuard
  !insertmacro CheckDirectory "$LOCALAPPDATA\Programs"
  !insertmacro CheckDirectory "$INSTDIR"
  !insertmacro CheckOwned "${APP}"
  !insertmacro CheckOwned "$INSTDIR\Incoming"
  !insertmacro CheckOwned "$INSTDIR\Previous"
  ReadRegStr $0 HKCU "${KEY}" "InstallLocation"
  ${If} $0 != ""
  ${AndIf} $0 != "${APP}"
    !insertmacro Stop "Another Spoke installation is registered at $0."
  ${EndIf}
FunctionEnd

; Use the same inventory for preflight and removal. Never expand a wildcard or take
; a delete path from the inventory. Do not descend into links or junctions.
Function ${PREFIX}VisitFiles
  FindFirst $0 $1 "$Tree\$Relative*"
  ${While} $1 != ""
    ${If} $1 != "."
    ${AndIf} $1 != ".."
      System::Call 'kernel32::GetFileAttributesW(w "$Tree\$Relative$1") i.r2'
      IntOp $2 $2 & 0x410
      ${If} $2 = 0x10
        ReadINIStr $3 "$Tree\payload.ini" "Files" "$Relative$1\"
        ${If} $3 == "1"
          Push $0
          Push $1
          Push $Relative
          StrCpy $Relative "$Relative$1\"
          Call ${PREFIX}VisitFiles
          Pop $Relative
          Pop $1
          Pop $0
          ${If} $InspectOnly != 1
            RMDir "$Tree\$Relative$1"
          ${EndIf}
        ${Else}
          StrCpy $Extra 1
        ${EndIf}
      ${ElseIf} $2 = 0
        ReadINIStr $3 "$Tree\payload.ini" "Files" "$Relative$1"
        ${If} $3 == "1"
          ${If} $InspectOnly != 1
            Delete "$Tree\$Relative$1"
          ${EndIf}
        ${ElseIf} "$Relative$1" != "payload.ini"
        ${AndIf} "$Relative$1" != "Uninstall.exe"
          StrCpy $Extra 1
        ${EndIf}
      ${Else}
        StrCpy $Extra 1
      ${EndIf}
    ${EndIf}
    FindNext $0 $1
  ${EndWhile}
  FindClose $0
FunctionEnd

Function ${PREFIX}CleanTree
  ; CheckOwned has already rejected any nonempty unmarked directory.
  IfFileExists "$Tree\payload.ini" 0 empty
  StrCpy $InspectOnly 0
  StrCpy $Relative ""
  Call ${PREFIX}VisitFiles
  ; Keep the inventory and uninstaller available if a file was locked.
  FindFirst $0 $1 "$Tree\*"
  ${While} $1 != ""
    ${If} $1 != "."
    ${AndIf} $1 != ".."
    ${AndIf} $1 != "payload.ini"
    ${AndIf} $1 != "Uninstall.exe"
      FindClose $0
      Goto failed
    ${EndIf}
    FindNext $0 $1
  ${EndWhile}
  FindClose $0
  ClearErrors
  Delete "$Tree\Uninstall.exe"
  IfErrors failed
  Delete "$Tree\payload.ini"
  IfErrors failed
  empty:
    ; A process may still hold an empty working directory. The app is gone.
    RMDir "$Tree"
    Goto done
  failed:
    SetErrors
    Return
  done:
  ClearErrors
FunctionEnd

; Leave shortcuts pointing to other programs alone, including a replacement
; the user created after installing Spoke.
Function ${PREFIX}ReadShortcut
  StrCpy $TargetPath ""
  !insertmacro ComHlpr_CreateInProcInstance ${CLSID_ShellLink} ${IID_IShellLink} r0 ""
  ${If} $0 P<> 0
    ${IUnknown::QueryInterface} $0 '("${IID_IPersistFile}",.r1)'
    ${If} $1 P<> 0
      ${IPersistFile::Load} $1 '("$Link",0).r2'
      ${If} $2 = 0
        ${IShellLink::GetPath} $0 '(.r3,${NSIS_MAX_STRLEN},0,0).r2'
        ${If} $2 = 0
          StrCpy $TargetPath $3
        ${EndIf}
      ${EndIf}
      ${IUnknown::Release} $1 ""
    ${EndIf}
    ${IUnknown::Release} $0 ""
  ${EndIf}
FunctionEnd
!macroend
!insertmacro Shared "" .onInit
!insertmacro Shared "un." un.onInit

!macro CheckClosed EXE
  ${If} ${FileExists} "${APP}\${EXE}"
    System::Call 'kernel32::CreateFileW(w "${APP}\${EXE}", i 0x40000000, i 0, p 0, i 3, i 0, p 0) p.r0'
    ${If} $0 P= -1
      !insertmacro Stop "Close Spoke and try again."
    ${EndIf}
    System::Call 'kernel32::CloseHandle(p r0)'
  ${EndIf}
!macroend

!macro Prepare PREFIX
  SetOutPath "$TEMP"
  RMDir "${APP}"
  RMDir "$INSTDIR\Previous"
  ${IfNot} ${FileExists} "${APP}\*.*"
  ${AndIf} ${FileExists} "$INSTDIR\Previous\*.*"
    ClearErrors
    !insertmacro MoveTree "$INSTDIR\Previous" "${APP}"
    ${If} ${Errors}
      !insertmacro Stop "Cannot restore the previous installation. Close Spoke and try again."
    ${EndIf}
  ${EndIf}
  !insertmacro CheckClosed "SpokeMail.exe"
  !insertmacro CheckClosed "spoke-handoff.exe"
  StrCpy $Tree "${APP}"
  StrCpy $InspectOnly 1
  StrCpy $Relative ""
  StrCpy $Extra 0
  Call ${PREFIX}VisitFiles
  ${If} $Extra = 1
    !insertmacro Stop "Move the extra files out of ${APP} and try again."
  ${EndIf}
  StrCpy $Tree "$INSTDIR\Incoming"
  Call ${PREFIX}CleanTree
  ${If} ${Errors}
    !insertmacro Stop "Cannot clear $Tree. Close Spoke and check the folder."
  ${EndIf}
  StrCpy $Tree "$INSTDIR\Previous"
  Call ${PREFIX}CleanTree
  ${If} ${Errors}
    !insertmacro Stop "Cannot clear $Tree. Close Spoke and check the folder."
  ${EndIf}
!macroend

!macro CheckLink PATH
  ${If} ${FileExists} "${PATH}"
    StrCpy $Link "${PATH}"
    Call ReadShortcut
    ${If} $TargetPath != "${TARGET}"
      !insertmacro Stop "Move the existing shortcut at ${PATH} and try again."
    ${EndIf}
  ${EndIf}
!macroend

!macro DeleteLink PATH
  StrCpy $Link "${PATH}"
  Call un.ReadShortcut
  ${If} $TargetPath == "${TARGET}"
    Delete "${PATH}"
  ${EndIf}
!macroend

Section "Spoke"
  !insertmacro Prepare ""
  ReadRegStr $PriorVersion HKCU "${KEY}" "DisplayVersion"
  ${VersionCompare} "$PriorVersion" "${VERSION}" $0
  ${If} $0 = 1
    !insertmacro Stop "A newer version of Spoke is installed."
  ${EndIf}
  !insertmacro CheckLink "$SMPROGRAMS\Spoke.lnk"
  !insertmacro CheckLink "$DESKTOP\Spoke.lnk"

  ; A halt during extraction must not strand an anonymous file in the
  ; install root. Use the profile's local Temp if TEMP is on another drive.
  InitPluginsDir
  StrCpy $5 "$PLUGINSDIR"
  StrCpy $0 "$PLUGINSDIR" 2
  StrCpy $1 "$INSTDIR" 2
  ${If} $0 != $1
    StrCpy $5 "$LOCALAPPDATA\Temp"
  ${EndIf}
  !insertmacro CheckDirectory "$5"
  ClearErrors
  CreateDirectory "$5"
  IfErrors failedInventory
  SetOutPath "$INSTDIR"
  IfErrors failedInventory
  GetTempFileName $4 "$5"
  IfErrors failedInventory
  File "/oname=$4" "payload.ini"
  IfErrors discardInventory
  ; Prepare removed the old staging tree. Never adopt a replacement.
  StrCpy $0 0
  System::Call 'kernel32::CreateDirectoryW(w "$INSTDIR\Incoming", p 0) i.r0'
  IfErrors discardInventory
  StrCmp $0 0 discardInventory
  !insertmacro MoveTree "$4" "$INSTDIR\Incoming\payload.ini"
  IfErrors discardInventory
  SetOutPath "$INSTDIR\Incoming"
  IfErrors failed
  File /r "payload\*"
  WriteUninstaller "$INSTDIR\Incoming\Uninstall.exe"
  SetOutPath "$INSTDIR"
  IfErrors failed
  ${If} ${FileExists} "${APP}\*.*"
    !insertmacro MoveTree "${APP}" "$INSTDIR\Previous"
    IfErrors failed
  ${EndIf}
  !insertmacro MoveTree "$INSTDIR\Incoming" "${APP}"
  IfErrors restore

  SetOutPath "$PROFILE"
  ${IfNot} ${FileExists} "$SMPROGRAMS\Spoke.lnk"
    CreateShortcut "$SMPROGRAMS\Spoke.lnk" "${TARGET}"
    IfErrors rollback
    StrCpy $CreatedStart 1
  ${EndIf}
  ${IfNot} ${FileExists} "$DESKTOP\Spoke.lnk"
    CreateShortcut "$DESKTOP\Spoke.lnk" "${TARGET}"
    IfErrors rollback
    StrCpy $CreatedDesktop 1
  ${EndIf}
  WriteRegStr HKCU "${KEY}" "DisplayName" "Spoke"
  WriteRegStr HKCU "${KEY}" "DisplayIcon" '"${TARGET}",0'
  WriteRegStr HKCU "${KEY}" "InstallLocation" "${APP}"
  WriteRegStr HKCU "${KEY}" "UninstallString" '"${APP}\Uninstall.exe"'
  WriteRegStr HKCU "${KEY}" "QuietUninstallString" '"${APP}\Uninstall.exe" /S'
  WriteRegDWORD HKCU "${KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${KEY}" "NoRepair" 1
  WriteRegDWORD HKCU "${KEY}" "EstimatedSize" ${SIZE_KB}
  IfErrors rollback
  WriteRegStr HKCU "${KEY}" "DisplayVersion" "${VERSION}"
  IfErrors rollback
  StrCpy $Tree "$INSTDIR\Previous"
  ; The replacement is active. Retry locked files on the next setup run.
  Call CleanTree
  ClearErrors
  Goto done

  discardInventory:
    Delete "$4"
  failedInventory:
    ; No inventory was published by this run. Do not clean an unverified
    ; destination. An empty Incoming can be recovered by Prepare.
    !insertmacro Stop "Could not prepare the update. Check free space and write access to the installation and temporary folders."

  rollback:
    SetOutPath "$INSTDIR"
    ${If} $CreatedStart == 1
      Delete "$SMPROGRAMS\Spoke.lnk"
    ${EndIf}
    ${If} $CreatedDesktop == 1
      Delete "$DESKTOP\Spoke.lnk"
    ${EndIf}
    ${If} $PriorVersion == ""
      DeleteRegKey HKCU "${KEY}"
    ${EndIf}
    ClearErrors
    !insertmacro MoveTree "${APP}" "$INSTDIR\Incoming"
    IfErrors failed
  restore:
    ${If} ${FileExists} "$INSTDIR\Previous\*.*"
      !insertmacro MoveTree "$INSTDIR\Previous" "${APP}"
      ${If} ${Errors}
        !insertmacro Stop "Close Spoke and run setup again to restore the previous installation."
      ${EndIf}
    ${EndIf}
  failed:
    SetOutPath "$TEMP"
    StrCpy $Tree "$INSTDIR\Incoming"
    Call CleanTree
    !insertmacro Stop "Spoke could not be installed. Close Spoke and check available disk space and folder permissions."
  done:
    !insertmacro AllowLaunch
    ${GetParameters} $0
    ${If} $0 == "/REOPEN"
      SetOutPath "${APP}"
      ExecShell "open" "${TARGET}"
      SetAutoClose true
    ${EndIf}
SectionEnd

Section "Uninstall"
  !insertmacro Prepare "un."
  StrCpy $Tree "${APP}"
  Call un.CleanTree
  ${If} ${Errors}
    !insertmacro Stop "Cannot remove $Tree. Close Spoke and try again."
  ${EndIf}
  !insertmacro DeleteLink "$SMPROGRAMS\Spoke.lnk"
  !insertmacro DeleteLink "$DESKTOP\Spoke.lnk"
  RMDir "$INSTDIR"
  ClearErrors
  DeleteRegKey HKCU "${KEY}"
  ${If} ${Errors}
    !insertmacro Stop "Windows could not remove the Spoke entry from Installed apps."
  ${EndIf}
  !insertmacro AllowLaunch
SectionEnd
