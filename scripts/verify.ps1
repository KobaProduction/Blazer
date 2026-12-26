param(
    [ValidateSet('All', 'Architecture', 'Format', 'Lint', 'Check', 'Test', 'Build')]
    [string]$Stage = 'All'
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
. (Join-Path $PSScriptRoot 'cargo-cache.ps1')
$repoRoot = Split-Path $PSScriptRoot -Parent
$buildTarget = 'x86_64-pc-windows-msvc'
$workspaceChecks = @('--workspace', '--features', 'blazer/demo', '--locked', '--target', $buildTarget)

function Invoke-CargoGate {
    param([string[]]$CargoArguments)
    & cargo @CargoArguments
    if ($LASTEXITCODE -ne 0) { throw "Cargo gate failed: $($CargoArguments -join ' ')" }
}

$previousTarget = $env:CARGO_TARGET_DIR
Push-Location $repoRoot
try {
    if ($Stage -in @('All', 'Lint', 'Check', 'Test', 'Build')) {
        $env:CARGO_TARGET_DIR = Get-BlazerCargoTargetDirectory $repoRoot
        Assert-RustCacheHeadroom $env:CARGO_TARGET_DIR
    }
    if ($Stage -in @('All', 'Architecture')) {
        & "$PSScriptRoot/check-architecture.ps1"
    }
    if ($Stage -in @('All', 'Format')) {
        Invoke-CargoGate @('fmt', '--all', '--check')
    }
    if ($Stage -in @('All', 'Lint')) {
        Invoke-CargoGate @('run', '--locked', '--target', $buildTarget, '-p', 'blazer-metrics')
        Invoke-CargoGate (@('clippy', '--all-targets') + $workspaceChecks + @('--', '-D', 'warnings', '-F', 'clippy::cognitive_complexity'))
    }
    if ($Stage -in @('All', 'Check')) {
        Invoke-CargoGate (@('check', '--all-targets') + $workspaceChecks)
    }
    if ($Stage -in @('All', 'Test')) {
        & pwsh -NoLogo -NoProfile -File "$PSScriptRoot/test-blazecore-release-input.ps1"
        if ($LASTEXITCODE -ne 0) { throw 'The BlazeCore release input fixture failed.' }
        & pwsh -NoLogo -NoProfile -File "$PSScriptRoot/test-android-runtime-jni.ps1"
        if ($LASTEXITCODE -ne 0) { throw 'The Android JNI contract fixture failed.' }
        & pwsh -NoLogo -NoProfile -File "$PSScriptRoot/test-release-github.ps1"
        if ($LASTEXITCODE -ne 0) { throw 'The release publisher fixture failed.' }
        $windowsPowerShell = Join-Path $env:SystemRoot 'System32/WindowsPowerShell/v1.0/powershell.exe'
        & $windowsPowerShell -NoLogo -NoProfile -NonInteractive -ExecutionPolicy RemoteSigned -File "$PSScriptRoot/installer/test-installer.ps1" -Isolated
        if ($LASTEXITCODE -ne 0) { throw 'The Windows installer fixture failed.' }
        Invoke-CargoGate (@('test') + $workspaceChecks)
    }
    if ($Stage -in @('All', 'Build')) {
        Invoke-CargoGate @('build', '--release', '--locked', '--target', $buildTarget, '-p', 'blazer')
    }
}
finally {
    $env:CARGO_TARGET_DIR = $previousTarget
    Pop-Location
}
