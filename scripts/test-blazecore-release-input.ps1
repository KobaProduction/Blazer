$ErrorActionPreference = 'Stop'
. "$PSScriptRoot/installer/toolchain.ps1"
. "$PSScriptRoot/blazecore-release-input.ps1"

foreach ($channel in 'stable', 'nightly') {
    $windows = Get-BlazeCorePin $channel 'windows-x86_64'
    foreach ($platform in 'linux-x86_64', 'android-arm64') {
        $pin = Get-BlazeCorePin $channel $platform
        if ($pin.commit -cne $windows.commit -or $pin.tag -cne "v$($windows.version)") {
            throw "Inconsistent BlazeCore release for $channel."
        }
    }
}

function Assert-RejectedBundle {
    param([string]$Expected)
    try {
        Get-BlazeCoreBundle $pin $cache 'android-arm64' | Out-Null
    } catch {
        if ($_.Exception.Message -like $Expected) { return }
        throw
    }
    throw "Accepted an invalid bundle ($Expected)."
}

$cache = [IO.Directory]::CreateTempSubdirectory('blazer-core-').FullName
try {
    $source = [IO.Directory]::CreateDirectory((Join-Path $cache 'source')).FullName
    $binary = Join-Path $source 'libblazecore.so'
    [IO.File]::WriteAllText($binary, 'fixture')
    $pin.executable_sha256 = (Get-FileHash $binary).Hash.ToLowerInvariant()
    $zip = Join-Path $cache 'fixture.zip'
    [IO.Compression.ZipFile]::CreateFromDirectory($source, $zip)
    $pin.archive_sha256 = (Get-FileHash $zip).Hash.ToLowerInvariant()
    $root = [IO.Directory]::CreateDirectory((Join-Path $cache $pin.archive_sha256)).FullName
    $archive = Join-Path $root 'blazecore-android-arm64.zip'
    Move-Item -LiteralPath $zip -Destination $archive
    $bundle = Get-BlazeCoreBundle $pin $cache 'android-arm64'
    if ([IO.File]::ReadAllText($bundle.Engine) -cne 'fixture') { throw 'Incorrect Android payload.' }

    $pin.executable_sha256 = '0' * 64
    Assert-RejectedBundle 'Unexpected BlazeCore payload*'
    [IO.File]::AppendAllText($archive, 'corrupted')
    Assert-RejectedBundle 'Untrusted existing build input*'
} finally {
    [IO.Directory]::Delete($cache, $true)
}
Write-Host 'BlazeCore release input fixture passed.'
