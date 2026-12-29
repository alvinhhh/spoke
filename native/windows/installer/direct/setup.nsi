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
VIAddVersionKey "LegalCopyright" "Spoke contributors"

!include LogicLib.nsh
!include WinVer.nsh
!include x64.nsh
!include WordFunc.nsh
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

!macro Stop TEXT
  MessageBox MB_OK|MB_ICONSTOP "${TEXT}" /SD IDOK
  SetErrorLevel 2
  Abort
!macroend

!macro CheckDirectory PATH
  System::Call 'kernel32::GetFileAttributesW(w "${PATH}") i.r0'
  ${If} $0 <> -1
    IntOp $0 $0 & 0x410 ; directory, but not a reparse point
    ${If} $0 != 0x10
      !insertmacro Stop "Expected an ordinary folder at ${PATH}."
    ${EndIf}
  ${EndIf}
!macroend

!macro CheckOwned PATH
  !insertmacro CheckDirectory "${PATH}"
  ${If} $0 <> -1
    ReadINIStr $1 "${PATH}\payload.ini" "Spoke.x64.v1" "Managed"
    ${If} $1 != "1"
      !insertmacro Stop "Setup cannot replace an unrecognized folder at ${PATH}."
    ${EndIf}
  ${EndIf}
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

; Use real directory entries for deletion. Never expand a wildcard or take
; a delete path from the inventory. Do not descend into links or junctions.
Function ${PREFIX}RemoveFiles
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
          Call ${PREFIX}RemoveFiles
          Pop $Relative
          Pop $1
          Pop $0
          RMDir "$Tree\$Relative$1"
        ${EndIf}
      ${ElseIf} $2 = 0
        ReadINIStr $3 "$Tree\payload.ini" "Files" "$Relative$1"
        ${If} $3 == "1"
          Delete "$Tree\$Relative$1"
        ${EndIf}
      ${EndIf}
    ${EndIf}
    FindNext $0 $1
  ${EndWhile}
  FindClose $0
FunctionEnd

Function ${PREFIX}CleanTree
  IfFileExists "$Tree\payload.ini" 0 done
  StrCpy $Relative ""
  Call ${PREFIX}RemoveFiles
  ; Keep the inventory and uninstaller available if a file was locked.
  FindFirst $0 $1 "$Tree\*"
  ${While} $1 != ""
    ${If} $1 != "."
    ${AndIf} $1 != ".."
    ${AndIf} $1 != "payload.ini"
    ${AndIf} $1 != "Uninstall.exe"
      FindClose $0
      !insertmacro Stop "Close Spoke, move any extra files out of $Tree and try again."
    ${EndIf}
    FindNext $0 $1
  ${EndWhile}
  FindClose $0
  ClearErrors
  Delete "$Tree\Uninstall.exe"
  IfErrors failed
  Delete "$Tree\payload.ini"
  RMDir "$Tree"
  IfErrors failed done
  failed:
    !insertmacro Stop "Cannot remove $Tree. Close Spoke and try again."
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
  ${IfNot} ${FileExists} "${APP}\*.*"
  ${AndIf} ${FileExists} "$INSTDIR\Previous\*.*"
    ClearErrors
    Rename "$INSTDIR\Previous" "${APP}"
    ${If} ${Errors}
      !insertmacro Stop "Cannot restore the previous installation. Close Spoke and try again."
    ${EndIf}
  ${EndIf}
  !insertmacro CheckClosed "SpokeMail.exe"
  !insertmacro CheckClosed "spoke-handoff.exe"
  StrCpy $Tree "$INSTDIR\Incoming"
  Call ${PREFIX}CleanTree
  StrCpy $Tree "$INSTDIR\Previous"
  Call ${PREFIX}CleanTree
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

  ClearErrors
  SetOutPath "$INSTDIR\Incoming"
  File "payload.ini"
  File /r "payload\*"
  WriteUninstaller "$INSTDIR\Incoming\Uninstall.exe"
  SetOutPath "$INSTDIR"
  IfErrors failed
  ${If} ${FileExists} "${APP}\*.*"
    Rename "${APP}" "$INSTDIR\Previous"
    IfErrors failed
  ${EndIf}
  Rename "$INSTDIR\Incoming" "${APP}"
  IfErrors restore

  SetOutPath "${APP}"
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
  Call CleanTree
  Goto done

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
    Rename "${APP}" "$INSTDIR\Incoming"
    IfErrors failed
  restore:
    ${If} ${FileExists} "$INSTDIR\Previous\*.*"
      Rename "$INSTDIR\Previous" "${APP}"
    ${EndIf}
  failed:
    SetOutPath "$TEMP"
    StrCpy $Tree "$INSTDIR\Incoming"
    Call CleanTree
    !insertmacro Stop "Spoke could not be installed. Close Spoke and check available disk space and folder permissions."
  done:
SectionEnd

Section "Uninstall"
  !insertmacro Prepare "un."
  !insertmacro DeleteLink "$SMPROGRAMS\Spoke.lnk"
  !insertmacro DeleteLink "$DESKTOP\Spoke.lnk"
  StrCpy $Tree "${APP}"
  Call un.CleanTree
  RMDir "$INSTDIR"
  ClearErrors
  DeleteRegKey HKCU "${KEY}"
  ${If} ${Errors}
    !insertmacro Stop "Windows could not remove the Spoke entry from Installed apps."
  ${EndIf}
SectionEnd
