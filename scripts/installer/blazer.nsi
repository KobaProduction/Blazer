Unicode true
RequestExecutionLevel user
ManifestDPIAware true
SetCompressor /SOLID zlib
!include "MUI2.nsh"
!include "FileFunc.nsh"
!include "LogicLib.nsh"
!include "x64.nsh"
!include "WinVer.nsh"
!include "nsDialogs.nsh"
!include "security.nsh"

!define PRODUCT_KEY "Software\KobaProduction\Blazer"
!define PRODUCT_ID "KobaProduction.Blazer.Windows"
Name "${APP_SETUP_TITLE}"
OutFile "${SETUP_OUTPUT}"
InstallDir "$PROGRAMFILES64\Blazer"
Icon "${APP_ICON}"
UninstallIcon "${APP_ICON}"
VIProductVersion "${APP_VERSION}.0.0"
VIAddVersionKey /LANG=0 "ProductName" "Blazer"
VIAddVersionKey /LANG=0 "ProductVersion" "${APP_VERSION}"
VIAddVersionKey /LANG=0 "FileVersion" "${APP_VERSION}.0.0"
VIAddVersionKey /LANG=0 "CompanyName" "KobaProduction"
VIAddVersionKey /LANG=0 "FileDescription" "Blazer Setup and Uninstall"
VIAddVersionKey /LANG=0 "LegalCopyright" "KobaProduction"

Var Elevated
Var OperatorSid
Var BootstrapPid
Var Transaction
Var Arguments
Var UpdateMode
Var StageRoot
Var StageDirectory
Var PowerShell
Var MaintenanceCode
Var MaintenanceOutput
Var UserDataCheckbox
Var RemoveLocalUserData
Var ElevatedExit

!define MUI_ABORTWARNING
!define MUI_CUSTOMFUNCTION_ABORT OnSetupAbort
!define MUI_CUSTOMFUNCTION_UNABORT un.OnSetupAbort
!define MUI_FINISHPAGE_RUN
!define MUI_FINISHPAGE_RUN_FUNCTION RequestAppLaunch
!define MUI_FINISHPAGE_RUN_TEXT "Blazer"
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_LICENSE "${APP_LICENSE}"
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
UninstPage custom un.UserDataPage un.SaveUserDataChoice
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_UNPAGE_FINISH
!insertmacro MUI_LANGUAGE "English"
!insertmacro MUI_LANGUAGE "Russian"
LangString Failed ${LANG_ENGLISH} "Blazer maintenance failed (exit $MaintenanceCode).$\r$\n$MaintenanceOutput$\r$\nDetails and recovery state: $StageRoot. No unrelated service is removed."
LangString Failed ${LANG_RUSSIAN} "Обслуживание Blazer завершилось ошибкой (код $MaintenanceCode).$\r$\n$MaintenanceOutput$\r$\nДиагностика и состояние восстановления: $StageRoot. Посторонние службы не удаляются."
LangString Cancelled ${LANG_ENGLISH} "Administrator permission was cancelled. Blazer was not closed."
LangString Cancelled ${LANG_RUSSIAN} "Разрешение администратора отменено. Blazer не закрывался."
LangString WrongPlatform ${LANG_ENGLISH} "Blazer requires 64-bit Windows 10 or newer."
LangString WrongPlatform ${LANG_RUSSIAN} "Для Blazer требуется 64-разрядная Windows 10 или новее."
LangString StartNormally ${LANG_ENGLISH} "Start this installer normally, without 'Run as administrator'. It requests administrator permission immediately at startup."
LangString StartNormally ${LANG_RUSSIAN} "Запустите установщик обычным способом, без «Запуск от имени администратора». Права запрашиваются сразу при запуске."
LangString UninstallerBrandFailure ${LANG_ENGLISH} "Could not prepare Blazer Uninstall.exe."
LangString UninstallerBrandFailure ${LANG_RUSSIAN} "Не удалось подготовить Blazer Uninstall.exe."
LangString UserDataTitle ${LANG_ENGLISH} "Local Blazer data"
LangString UserDataTitle ${LANG_RUSSIAN} "Локальные данные Blazer"
LangString UserDataDescription ${LANG_ENGLISH} "Choose whether to keep your profiles, subscriptions and settings."
LangString UserDataDescription ${LANG_RUSSIAN} "Выберите, сохранить ли ваши профили, подписки и настройки."
LangString UserDataRemove ${LANG_ENGLISH} "Delete my local Blazer data"
LangString UserDataRemove ${LANG_RUSSIAN} "Удалить мои локальные данные Blazer"
LangString UserDataFailure ${LANG_ENGLISH} "Blazer was uninstalled, but its local data could not be completely deleted."
LangString UserDataFailure ${LANG_RUSSIAN} "Blazer удалён, но полностью удалить его локальные данные не удалось."

!include "uninstaller-branding.nsh"

; SHELLEXECUTEINFOW has 60 bytes on x86 and 112 on x64.
!if ${NSIS_PTR_SIZE} = 4
!define BLAZER_SHELLEXECUTEINFO_SIZE 60
!else
!define BLAZER_SHELLEXECUTEINFO_SIZE 112
!endif

!macro RunElevated Prefix
Function ${Prefix}RunElevated
  ; Keep the handle from this exact runas launch. No writable IPC is used.
  StrCpy $ElevatedExit 2
  System::Call '*(&i${BLAZER_SHELLEXECUTEINFO_SIZE})p.r0'
  ${If} $0 == 0
    Return
  ${EndIf}
  ; NOCLOSEPROCESS | NOASYNC | FLAG_NO_UI
  System::Call '*$0(i ${BLAZER_SHELLEXECUTEINFO_SIZE}, i 0x540, p $HWNDPARENT, w "runas", w "$EXEPATH", w r9, p 0, p ${SW_SHOWNORMAL})'
  System::Call 'shell32::ShellExecuteExW(p r0)i.r1 ?e'
  Pop $2
  ${If} $1 == 0
    System::Free $0
    ${If} $2 == 1223
      StrCpy $ElevatedExit 1223
      MessageBox MB_OK|MB_ICONINFORMATION "$(Cancelled)" /SD IDOK
    ${EndIf}
    Return
  ${EndIf}
  System::Call '*$0(i, i, p, p, p, p, p, p, p, p, p, p, p, p, p.r3)'
  System::Free $0
  ${If} $3 != 0
    System::Call 'kernel32::WaitForSingleObject(p r3, i -1)i.r1'
    ${If} $1 == 0
      System::Call 'kernel32::GetExitCodeProcess(p r3, *i .r4)i.r1'
      ${If} $1 != 0
        StrCpy $ElevatedExit $4
      ${EndIf}
    ${EndIf}
    System::Call 'kernel32::CloseHandle(p r3)'
  ${EndIf}
FunctionEnd
!macroend
!insertmacro RunElevated ""
!insertmacro RunElevated "un."

!macro InitBootstrap Prefix
Function ${Prefix}Initialize
!ifdef DEVELOPMENT_BUILD
  ${GetParameters} $Arguments
  ClearErrors
  ${GetOptions} $Arguments "/EXTRACTCHECK" $0
  ${IfNot} ${Errors}
    System::Call 'shell32::IsUserAnAdmin()i.r0'
    ${If} $0 != 0
      SetErrorLevel 2
      Quit
    ${EndIf}
    System::Call 'kernel32::GetFileAttributesW(w "$TEMP")i.r0'
    IntOp $0 $0 & 0x400
    ${If} $0 != 0
      SetErrorLevel 2
      Quit
    ${EndIf}
    System::Call 'kernel32::GetCurrentProcessId()i.r0'
    StrCpy $StageDirectory "$TEMP\Blazer.InstallerInspect.$0"
    System::Call 'kernel32::GetFileAttributesW(w "$StageDirectory")i.r0'
    ${If} $0 != -1
      SetErrorLevel 2
      Quit
    ${EndIf}
    ClearErrors
    CreateDirectory "$StageDirectory"
    ${If} ${Errors}
      SetErrorLevel 2
      Quit
    ${EndIf}
    System::Call 'kernel32::GetFileAttributesW(w "$StageDirectory")i.r0'
    IntOp $0 $0 & 0x400
    ${If} $0 != 0
      SetErrorLevel 2
      Quit
    ${EndIf}
    SetOutPath "$StageDirectory"
    File /r "${PAYLOAD_DIRECTORY}\*.*"
    SetErrorLevel 0
    Quit
  ${EndIf}
  MessageBox MB_OK|MB_ICONINFORMATION "Development compile-check only. This artifact cannot install, elevate or change Windows services." /SD IDOK
  SetErrorLevel 2
  Quit
!endif
  SetRegView 64
  SetShellVarContext all
  StrCpy $INSTDIR "$PROGRAMFILES64\Blazer"
  StrCpy $StageRoot "$APPDATA\KobaProduction\Blazer"
  StrCpy $PowerShell "$WINDIR\Sysnative\WindowsPowerShell\v1.0\powershell.exe"
  ${IfNot} ${RunningX64}
    MessageBox MB_OK|MB_ICONSTOP "$(WrongPlatform)" /SD IDOK
    SetErrorLevel 2
    Quit
  ${EndIf}
  ${IfNot} ${AtLeastWin10}
    MessageBox MB_OK|MB_ICONSTOP "$(WrongPlatform)" /SD IDOK
    SetErrorLevel 2
    Quit
  ${EndIf}
  ${GetParameters} $Arguments
!if "${Prefix}" S== ""
  StrCpy $UpdateMode ""
  ${GetOptions} $Arguments "/UPDATE" $0
  ${IfNot} ${Errors}
    ${If} $0 != ""
      SetErrorLevel 2
      Quit
    ${EndIf}
    StrCpy $UpdateMode "/UPDATE"
  ${EndIf}
!endif
  ClearErrors
  ${GetOptions} $Arguments "/ELEVATED=" $Elevated
  ${If} $Elevated == "1"
    System::Call 'shell32::IsUserAnAdmin()i.r0'
    ${If} $0 == 0
      SetErrorLevel 2
      Quit
    ${EndIf}
    ${GetOptions} $Arguments "/OPERATORSID=" $OperatorSid
    ${GetOptions} $Arguments "/BOOTSTRAPPID=" $BootstrapPid
    ${GetOptions} $Arguments "/TRANSACTION=" $Transaction
    StrLen $0 $Transaction
    ${If} $0 != 32
      SetErrorLevel 2
      Quit
    ${EndIf}
    ; Reject argument metacharacters before constructing any external command.
    StrCpy $0 0
    ${DoWhile} $0 < 32
      StrCpy $1 $Transaction 1 $0
      StrCpy $2 0
      validate_hex_${Prefix}:
        StrCpy $3 "0123456789abcdef" 1 $2
        StrCmp $1 $3 valid_hex_${Prefix}
        IntOp $2 $2 + 1
        IntCmp $2 16 invalid_${Prefix} validate_hex_${Prefix} invalid_${Prefix}
      valid_hex_${Prefix}:
      IntOp $0 $0 + 1
    ${Loop}
    StrLen $4 $OperatorSid
    ${If} $4 > 184
      Goto invalid_${Prefix}
    ${EndIf}
    StrCpy $0 0
    ${DoWhile} $0 < $4
      StrCpy $1 $OperatorSid 1 $0
      StrCpy $2 0
      validate_sid_${Prefix}:
        StrCpy $3 "S-0123456789" 1 $2
        StrCmp $1 $3 valid_sid_${Prefix}
        IntOp $2 $2 + 1
        IntCmp $2 12 invalid_${Prefix} validate_sid_${Prefix} invalid_${Prefix}
      valid_sid_${Prefix}:
      IntOp $0 $0 + 1
    ${Loop}
    StrLen $4 $BootstrapPid
    ${If} $4 > 10
      Goto invalid_${Prefix}
    ${EndIf}
    StrCpy $0 0
    ${DoWhile} $0 < $4
      StrCpy $1 $BootstrapPid 1 $0
      StrCpy $2 0
      validate_pid_${Prefix}:
        StrCpy $3 "0123456789" 1 $2
        StrCmp $1 $3 valid_pid_${Prefix}
        IntOp $2 $2 + 1
        IntCmp $2 10 invalid_${Prefix} validate_pid_${Prefix} invalid_${Prefix}
      valid_pid_${Prefix}:
      IntOp $0 $0 + 1
    ${Loop}
    Return
    invalid_${Prefix}:
      SetErrorLevel 2
      Quit
  ${EndIf}
  StrCpy $Elevated "0"
  System::Call 'shell32::IsUserAnAdmin()i.r0'
  ${If} $0 != 0
    MessageBox MB_OK|MB_ICONSTOP "$(StartNormally)" /SD IDOK
    SetErrorLevel 2
    Quit
  ${EndIf}
!if "${Prefix}" S== "un."
  ${If} $EXEFILE != "${BLAZER_UNINSTALLER_BASENAME}"
    Call un.RunBrandedBootstrap
    Quit
  ${EndIf}
  Call un.RequireInstalledBrandedImage
!endif
  System::Call 'kernel32::GetCurrentProcessId()i.r0'
  StrCpy $BootstrapPid $0
  nsExec::ExecToStack '"$PowerShell" -NoLogo -NoProfile -NonInteractive -Command "[Console]::Write([Security.Principal.WindowsIdentity]::GetCurrent().User.Value)"'
  Pop $0
  Pop $OperatorSid
  ${If} $0 != "0"
    SetErrorLevel 2
    Quit
  ${EndIf}
  nsExec::ExecToStack '"$PowerShell" -NoLogo -NoProfile -NonInteractive -Command "[Console]::Write([Guid]::NewGuid().ToString().Replace([string][char]45,[string]::Empty))"'
  Pop $0
  Pop $Transaction
  ${If} $0 != "0"
    SetErrorLevel 2
    Quit
  ${EndIf}
  ; The original medium-token process remains alive, preserving its SID even
  ; when UAC uses another administrator's credentials. It never shows a wizard.
  StrCpy $0 ""
  ${If} ${Silent}
    StrCpy $0 "/S"
  ${EndIf}
!if "${Prefix}" S== "un."
  StrCpy $9 '/ELEVATED=1 /OPERATORSID=$OperatorSid /BOOTSTRAPPID=$BootstrapPid /TRANSACTION=$Transaction $0 _?=$INSTDIR'
!else
  StrCpy $9 '/ELEVATED=1 /OPERATORSID=$OperatorSid /BOOTSTRAPPID=$BootstrapPid /TRANSACTION=$Transaction $0 $UpdateMode'
!endif
  Call ${Prefix}RunElevated
  ${If} $ElevatedExit == 1602
  ${OrIf} $ElevatedExit == 1223
    SetErrorLevel $ElevatedExit
    Quit
  ${EndIf}
!if "${Prefix}" S== "un."
  ClearErrors
  ReadRegStr $0 HKLM "${PRODUCT_KEY}" "ProductId"
  ${If} ${Errors}
  ${AndIf} $ElevatedExit == 0
    ${IfNot} ${Silent}
      Call un.RemoveRequestedUserData
    ${EndIf}
    SetErrorLevel 0
    Quit
  ${EndIf}
!else
  ReadRegStr $0 HKLM "${PRODUCT_KEY}" "LastSetupTransaction"
  ${If} $0 == $Transaction
    Call LaunchRequestedApp
    SetErrorLevel 0
    Quit
  ${EndIf}
!endif
  Call ${Prefix}RelaunchRestored
  ; Successful installation still requires its protected transaction marker.
  SetErrorLevel 2
  Quit
FunctionEnd
!macroend
!insertmacro InitBootstrap ""
!insertmacro InitBootstrap "un."

Function .onInit
  Call Initialize
FunctionEnd
Function un.onInit
  StrCpy $RemoveLocalUserData ${BST_UNCHECKED}
  Call un.Initialize
FunctionEnd
Function OnSetupAbort
  SetErrorLevel 1602
FunctionEnd
Function un.OnSetupAbort
  SetErrorLevel 1602
FunctionEnd

Function un.UserDataPage
  nsExec::ExecToStack '"$PowerShell" -NoLogo -NoProfile -NonInteractive -Command "[Console]::Write([Security.Principal.WindowsIdentity]::GetCurrent().User.Value)"'
  Pop $0
  Pop $1
  ${If} $0 != "0"
  ${OrIf} $1 != $OperatorSid
    Abort
  ${EndIf}
  !insertmacro MUI_HEADER_TEXT "$(UserDataTitle)" "$(UserDataDescription)"
  nsDialogs::Create 1018
  Pop $0
  ${If} $0 == "error"
    Abort
  ${EndIf}
  ${NSD_CreateCheckbox} 0 5u 100% 14u "$(UserDataRemove)"
  Pop $UserDataCheckbox
  ${NSD_SetState} $UserDataCheckbox $RemoveLocalUserData
  nsDialogs::Show
FunctionEnd

Function un.SaveUserDataChoice
  ${NSD_GetState} $UserDataCheckbox $RemoveLocalUserData
FunctionEnd

Function un.RemoveRequestedUserData
  InitPluginsDir
  SetOutPath "$PLUGINSDIR"
  File "uninstall-user-data.ps1"
  File "paths.ps1"
  nsExec::ExecToStack '"$PowerShell" -NoLogo -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$PLUGINSDIR\uninstall-user-data.ps1" -OperatorSid "$OperatorSid" -Transaction "$Transaction"'
  Pop $0
  Pop $1
  ${If} $0 != "0"
    MessageBox MB_OK|MB_ICONEXCLAMATION "$(UserDataFailure)" /SD IDOK
  ${EndIf}
FunctionEnd

Function RequestAppLaunch
  ; The elevated Finish checkbox records intent; it never starts the GUI.
  StrCmp $Elevated "1" 0 request_launch_done
  ReadRegStr $0 HKLM "${PRODUCT_KEY}" "LastSetupTransaction"
  StrCmp $0 $Transaction 0 request_launch_done
  ReadRegStr $0 HKLM "${PRODUCT_KEY}" "ProductId"
  StrCmp $0 "${PRODUCT_ID}" 0 request_launch_done
  ReadRegStr $0 HKLM "${PRODUCT_KEY}" "InstallDirectory"
  StrCmp $0 $INSTDIR 0 request_launch_done
  WriteRegStr HKLM "${PRODUCT_KEY}" "LastLaunchTransaction" "$Transaction"
  request_launch_done:
FunctionEnd

Function LaunchRequestedApp
  StrCmp $Elevated "0" 0 launch_requested_done
  ReadRegStr $0 HKLM "${PRODUCT_KEY}" "LastLaunchTransaction"
  StrCmp $0 $Transaction 0 launch_requested_done
  ReadRegStr $0 HKLM "${PRODUCT_KEY}" "ProductId"
  StrCmp $0 "${PRODUCT_ID}" 0 launch_requested_done
  ReadRegStr $0 HKLM "${PRODUCT_KEY}" "InstallDirectory"
  StrCmp $0 $INSTDIR 0 launch_requested_done
  Exec '"$INSTDIR\blazer.exe"'
  launch_requested_done:
FunctionEnd

!macro RelaunchFunction Prefix
Function ${Prefix}RelaunchRestored
  ${If} $Elevated == "1"
    Return
  ${EndIf}
  ReadRegStr $0 HKLM "${PRODUCT_KEY}" "LastRollbackTransaction"
  StrCmp $0 $Transaction 0 relaunch_done_${Prefix}
  ReadRegStr $0 HKLM "${PRODUCT_KEY}" "LastClosedTransaction"
  StrCmp $0 $Transaction 0 relaunch_done_${Prefix}
  ReadRegStr $0 HKLM "${PRODUCT_KEY}" "ProductId"
  StrCmp $0 "${PRODUCT_ID}" 0 relaunch_done_${Prefix}
  nsExec::ExecToStack `"$PowerShell" -NoLogo -NoProfile -NonInteractive -Command "$$env:PSModulePath=$$PSHOME+'\Modules';$$p=Join-Path ([Environment]::GetFolderPath('ProgramFiles')) 'Blazer\blazer.exe';$$open=@(Get-Process blazer -ErrorAction SilentlyContinue|Where-Object {$$_.Path-ieq $$p-and $$_.MainWindowHandle-ne 0});if(-not $$open.Count-and(Test-Path -LiteralPath $$p)){Start-Process -FilePath $$p}"`
  Pop $0
  Pop $1
  relaunch_done_${Prefix}:
FunctionEnd
!macroend
!insertmacro RelaunchFunction ""
!insertmacro RelaunchFunction "un."

!macro CleanupStage
  SetOutPath "$TEMP"
  RMDir /r "$StageDirectory"
  RMDir "$StageRoot\staging"
!macroend

!macro CleanupUninstalledState
  RMDir "$INSTDIR"
!macroend

!macro ExtractMaintenance Suffix
  ; Machine setup state is private before a helper or payload is extracted.
  !insertmacro ValidateStagingRoot ${Suffix}
  IfFileExists "$StageRoot\." stage_exists_${Suffix} stage_create_${Suffix}
  stage_exists_${Suffix}:
  IfFileExists "$StageRoot\owner.txt" 0 stage_failed_${Suffix}
  FileOpen $0 "$StageRoot\owner.txt" r
  FileRead $0 $1
  FileClose $0
  StrCmp $1 "${PRODUCT_ID}/1" stage_owned_${Suffix} stage_failed_${Suffix}
  stage_create_${Suffix}:
  CreateDirectory "$StageRoot"
  stage_owned_${Suffix}:
  nsExec::ExecToStack '"$SYSDIR\icacls.exe" "$StageRoot" /inheritance:r /grant:r "*S-1-5-18:(OI)(CI)F" "*S-1-5-32-544:(OI)(CI)F" "*S-1-5-32-545:(OI)(CI)RX"'
  Pop $0
  Pop $1
  StrCmp $0 "0" +2
  Goto stage_failed_${Suffix}
  nsExec::ExecToStack '"$SYSDIR\icacls.exe" "$StageRoot" /setowner "*S-1-5-32-544"'
  Pop $0
  Pop $1
  StrCmp $0 "0" +2
  Goto stage_failed_${Suffix}
  FileOpen $0 "$StageRoot\owner.txt" w
  FileWrite $0 "${PRODUCT_ID}/1"
  FileClose $0
  nsExec::ExecToStack '"$SYSDIR\icacls.exe" "$StageRoot\owner.txt" /setowner "*S-1-5-32-544"'
  Pop $0
  Pop $1
  StrCmp $0 "0" +2
  Goto stage_failed_${Suffix}
  CreateDirectory "$StageRoot\staging"
  StrCpy $StageDirectory "$StageRoot\staging\$Transaction"
  IfFileExists "$StageDirectory\." stage_failed_${Suffix}
  CreateDirectory "$StageDirectory"
  SetOutPath "$StageDirectory\maintenance"
  File "maintenance.ps1"
  File "transaction.ps1"
  File "paths.ps1"
  File "service.ps1"
  File "provider.ps1"
  nsExec::ExecToStack '"$SYSDIR\icacls.exe" "$StageDirectory" /setowner "*S-1-5-32-544" /T /L'
  Pop $0
  Pop $1
  StrCmp $0 "0" +2
  Goto stage_failed_${Suffix}
  Goto stage_ready_${Suffix}
  stage_failed_${Suffix}:
    DetailPrint "Staging initialization failed: $1"
    MessageBox MB_OK|MB_ICONSTOP "Cannot prepare $StageRoot.$\r$\n$1" /SD IDOK
    SetErrorLevel 2
    Abort
  stage_ready_${Suffix}:
!macroend

Section "Blazer"
  ${If} $Elevated == "1"
    !insertmacro ExtractMaintenance install
    SetOutPath "$StageDirectory\payload"
    File /r "${PAYLOAD_DIRECTORY}\*.*"
    WriteUninstaller "$StageDirectory\payload\uninstall.exe"
    nsExec::ExecToStack '"$SYSDIR\icacls.exe" "$StageDirectory" /setowner "*S-1-5-32-544" /T /L'
    Pop $0
    Pop $1
    ${If} $0 != "0"
      DetailPrint "Payload protection failed: $1"
      MessageBox MB_OK|MB_ICONSTOP "Payload protection failed.$\r$\n$1" /SD IDOK
      SetErrorLevel 2
      Abort
    ${EndIf}
    StrCpy $1 ""
    ${If} $UpdateMode == "/UPDATE"
      StrCpy $1 "-Update"
    ${EndIf}
    nsExec::ExecToStack '"$PowerShell" -NoLogo -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$StageDirectory\maintenance\maintenance.ps1" -Operation Install -PayloadDirectory "$StageDirectory\payload" -OperatorSid "$OperatorSid" -BootstrapPid $BootstrapPid -SetupPath "$EXEPATH" -Transaction "$Transaction" $1'
    Pop $MaintenanceCode
    Pop $MaintenanceOutput
    DetailPrint "$MaintenanceOutput"
    !insertmacro CleanupStage
    ${If} $MaintenanceCode != "0"
      MessageBox MB_OK|MB_ICONSTOP "$(Failed)" /SD IDOK
      SetErrorLevel 2
      Abort
    ${EndIf}
    SetErrorLevel 0
  ${EndIf}
  SetErrorLevel 0
SectionEnd

Section "Uninstall"
  ${If} $Elevated == "1"
    !insertmacro ExtractMaintenance uninstall
    StrCpy $1 ""
    ${If} $RemoveLocalUserData == ${BST_CHECKED}
      StrCpy $1 "-RemoveLocalUserData"
    ${EndIf}
    nsExec::ExecToStack '"$PowerShell" -NoLogo -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$StageDirectory\maintenance\maintenance.ps1" -Operation Uninstall -OperatorSid "$OperatorSid" -BootstrapPid $BootstrapPid -SetupPath "$EXEPATH" -Transaction "$Transaction" $1'
    Pop $MaintenanceCode
    Pop $MaintenanceOutput
    DetailPrint "$MaintenanceOutput"
    !insertmacro CleanupStage
    ${If} $MaintenanceCode != "0"
      MessageBox MB_OK|MB_ICONSTOP "$(Failed)" /SD IDOK
      SetErrorLevel 2
      Abort
    ${EndIf}
    !insertmacro CleanupUninstalledState
    SetErrorLevel 0
  ${EndIf}
  SetErrorLevel 0
SectionEnd
