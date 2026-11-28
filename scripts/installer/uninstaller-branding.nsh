!define BLAZER_UNINSTALLER_BASENAME "Blazer Uninstall.exe"

Var BrandedUninstaller
Var BrandedReference
Var BrandedDirectoryLock
Var BrandedFileLock

Function un.RunBrandedBootstrap
  InitPluginsDir
  StrCpy $BrandedUninstaller "$PLUGINSDIR\${BLAZER_UNINSTALLER_BASENAME}"
  StrCpy $BrandedReference "$EXEPATH"

  ; Open the private directory itself without following a reparse point, and
  ; keep it and the exact executable locked until the branded process exits.
  System::Call 'kernel32::CreateFileW(w "$PLUGINSDIR", i 0x80, i 3, p 0, i 3, i 0x02200000, p 0)p.r0'
  StrCpy $BrandedDirectoryLock $0
  ${If} $BrandedDirectoryLock == -1
    Goto brand_failed
  ${EndIf}
  System::Call 'kernel32::GetFileAttributesW(w "$PLUGINSDIR")i.r0'
  IntOp $0 $0 & 0x410
  ${If} $0 != 16
    Goto brand_close_directory
  ${EndIf}
  System::Call 'kernel32::CopyFileW(w "$EXEPATH", w "$BrandedUninstaller", i 1)i.r0'
  ${If} $0 == 0
    Goto brand_close_directory
  ${EndIf}
  Call un.LockBrandedExecutable
  ${If} $0 != 0
    Goto brand_close_directory
  ${EndIf}
  Call un.VerifyBrandedCopy
  ${If} $0 != 0
    Goto brand_close_file
  ${EndIf}

  StrCpy $0 ""
  ${If} ${Silent}
    StrCpy $0 "/S"
  ${EndIf}
  ClearErrors
  ExecWait '"$BrandedUninstaller" $0 _?=$INSTDIR' $1
  ${If} ${Errors}
    Goto brand_close_file
  ${EndIf}
  System::Call 'kernel32::CloseHandle(p $BrandedFileLock)'
  System::Call 'kernel32::CloseHandle(p $BrandedDirectoryLock)'
  SetErrorLevel $1
  Return

brand_close_file:
  System::Call 'kernel32::CloseHandle(p $BrandedFileLock)'
brand_close_directory:
  System::Call 'kernel32::CloseHandle(p $BrandedDirectoryLock)'
brand_failed:
  MessageBox MB_OK|MB_ICONSTOP "$(UninstallerBrandFailure)" /SD IDOK
  SetErrorLevel 2
FunctionEnd

Function un.RequireInstalledBrandedImage
  ; A renamed or directly started image must independently match the installed
  ; uninstaller. Keep the share-read handle through UAC and the child lifetime.
  StrCpy $BrandedUninstaller "$EXEPATH"
  StrCpy $BrandedReference "$INSTDIR\uninstall.exe"
  Call un.LockBrandedExecutable
  ${If} $0 == 0
    Call un.VerifyBrandedCopy
    ${If} $0 == 0
      Return
    ${EndIf}
  ${EndIf}
  MessageBox MB_OK|MB_ICONSTOP "$(UninstallerBrandFailure)" /SD IDOK
  SetErrorLevel 2
  Quit
FunctionEnd

Function un.LockBrandedExecutable
  System::Call 'kernel32::CreateFileW(w "$BrandedUninstaller", i 0x80000000, i 1, p 0, i 3, i 0x00200000, p 0)p.r0'
  StrCpy $BrandedFileLock $0
  ${If} $BrandedFileLock == -1
    StrCpy $0 1
    Return
  ${EndIf}
  System::Call 'kernel32::GetFileAttributesW(w "$BrandedUninstaller")i.r0'
  IntOp $0 $0 & 0x410
  ${If} $0 != 0
    System::Call 'kernel32::CloseHandle(p $BrandedFileLock)'
  ${EndIf}
FunctionEnd

Function un.VerifyBrandedCopy
  ; Keep paths out of PowerShell source. Both variables are private to this
  ; process and its child, and are cleared after the comparison.
  System::Call 'kernel32::SetEnvironmentVariableW(w "BLAZER_UNINSTALL_SOURCE", w "$BrandedReference")i.r0'
  System::Call 'kernel32::SetEnvironmentVariableW(w "BLAZER_UNINSTALL_COPY", w "$BrandedUninstaller")i.r1'
  ${If} $0 == 1
  ${AndIf} $1 == 1
    nsExec::ExecToStack `"$PowerShell" -NoLogo -NoProfile -NonInteractive -Command "$$env:PSModulePath=$$PSHOME+'\Modules';$$ErrorActionPreference='Stop';$$source=Get-Item -LiteralPath $$env:BLAZER_UNINSTALL_SOURCE -Force;if (($$source.Attributes -band 0x410) -or ($$source.Directory.Attributes -band 0x400) -or ((Get-FileHash -LiteralPath $$source.FullName).Hash -cne (Get-FileHash -LiteralPath $$env:BLAZER_UNINSTALL_COPY).Hash)) {exit 1}"`
    Pop $0
    Pop $1
  ${Else}
    StrCpy $0 1
  ${EndIf}
  System::Call 'kernel32::SetEnvironmentVariableW(w "BLAZER_UNINSTALL_SOURCE", p 0)'
  System::Call 'kernel32::SetEnvironmentVariableW(w "BLAZER_UNINSTALL_COPY", p 0)'
FunctionEnd
