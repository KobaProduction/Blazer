#requires -Version 5.1
param([string]$OperatorSid, [string]$Transaction)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

function Test-BlazerUserDataReceipt {
    param($Receipt, [string]$Sid, [string]$TransactionId)
    if (-not $Receipt -or -not $Receipt.PSObject.Properties['remove_local_user_data']) { return $false }
    $Receipt.schema -eq 1 -and $Receipt.operation -ceq 'Uninstall' -and
        $Receipt.result -ceq 'complete' -and $Receipt.transaction -ceq $TransactionId -and
        $Receipt.operator_sid -ceq $Sid -and $Receipt.remove_local_user_data -is [bool] -and
        $Receipt.remove_local_user_data
}

function Assert-BlazerRegularUserDirectory {
    param([IO.DirectoryInfo]$Leaf)
    $ancestors = [Collections.Generic.Stack[IO.DirectoryInfo]]::new()
    for ($directory = $Leaf; $directory; $directory = $directory.Parent) {
        $ancestors.Push($directory)
    }
    while ($ancestors.Count) {
        $directory = $ancestors.Pop()
        $directory.Refresh()
        if (-not $directory.Exists -or ($directory.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw 'Blazer user data must be in a regular local profile directory.'
        }
    }
}

function Remove-BlazerLocalUserData {
    param([string]$LocalAppData)
    $local = [IO.DirectoryInfo]::new($LocalAppData)
    Assert-BlazerRegularUserDirectory $local
    $target = [IO.Path]::Combine($local.FullName, 'Blazer')
    try { $attributes = [IO.File]::GetAttributes($target) }
    catch [IO.FileNotFoundException] { return }
    if (($attributes -band [IO.FileAttributes]::Directory) -eq 0 -or
        ($attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw 'Blazer user data must be a regular directory.'
    }

    $root = [IO.DirectoryInfo]::new($target)
    $pending = [Collections.Generic.Stack[IO.DirectoryInfo]]::new()
    $pending.Push($root)
    while ($pending.Count) {
        $directory = $pending.Pop()
        Assert-BlazerRegularUserDirectory $directory
        foreach ($entry in $directory.EnumerateFileSystemInfos()) {
            if ($entry.Attributes -band [IO.FileAttributes]::ReparsePoint) {
                throw 'Blazer user data contains a reparse point.'
            }
            if ($entry -is [IO.DirectoryInfo]) { $pending.Push($entry) }
        }
    }
    Assert-BlazerRegularUserDirectory $root
    [IO.Directory]::Delete($target, $true)
}

function Invoke-BlazerRequestedUserDataRemoval {
    param([string]$Sid, [string]$TransactionId)
    $identity = [Security.Principal.WindowsIdentity]::GetCurrent()
    $principal = [Security.Principal.WindowsPrincipal]::new($identity)
    if ($TransactionId -cnotmatch '^[a-f0-9]{32}$' -or
        $identity.User.Value -cne $Sid -or $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
        return
    }

    $setupRoot = Get-BlazerSetupStateDirectory
    $logs = Join-Path $setupRoot 'logs'
    $path = Join-Path $logs 'last-result.json'
    try {
        if (-not [IO.File]::Exists($path)) { return }
        [void](Assert-BlazerRegularPath $path ([Environment]::GetFolderPath('CommonApplicationData')))
        foreach ($protected in @($setupRoot, $logs, $path)) { Assert-BlazerProtectedPath $protected }
        if ([IO.FileInfo]::new($path).Length -gt 4096) { return }
        $receipt = Get-Content -Raw -LiteralPath $path | ConvertFrom-Json
        if (-not (Test-BlazerUserDataReceipt $receipt $Sid $TransactionId)) { return }
    } catch { return }

    $local = [Environment]::GetFolderPath('LocalApplicationData')
    $profile = [Environment]::GetFolderPath('UserProfile')
    if ($local -notmatch '^[A-Za-z]:\\' -or $profile -notmatch '^[A-Za-z]:\\' -or
        -not [IO.Path]::GetFullPath($local).StartsWith([IO.Path]::GetFullPath($profile).TrimEnd('\') + '\', [StringComparison]::OrdinalIgnoreCase)) {
        throw 'LocalAppData is outside the initiating Windows profile.'
    }
    Remove-BlazerLocalUserData $local
}

if ($MyInvocation.InvocationName -ne '.') {
    $env:PSModulePath = [IO.Path]::Combine($PSHOME, 'Modules')
    . (Join-Path $PSScriptRoot 'paths.ps1')
    Invoke-BlazerRequestedUserDataRemoval $OperatorSid $Transaction
}
