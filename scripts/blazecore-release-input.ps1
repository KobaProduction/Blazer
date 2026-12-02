function Get-BlazeCorePin {
    param(
        [ValidateSet('stable', 'nightly')][string]$Channel,
        [ValidateSet('windows-x86_64', 'linux-x86_64')][string]$Platform = 'windows-x86_64'
    )

    $path = Join-Path $PSScriptRoot 'blazecore-release-pins.json'
    $catalog = Get-Content -Raw -LiteralPath $path | ConvertFrom-Json -AsHashtable
    $platforms = @('windows-x86_64', 'linux-x86_64')
    if (-not (Test-BlazeCorePinFields $catalog (@('schema') + $platforms)) -or
        $catalog['schema'] -isnot [long] -or $catalog['schema'] -ne 1) {
        throw 'Unsupported BlazeCore release pin schema.'
    }
    foreach ($key in $platforms) {
        if (-not (Test-BlazeCorePinFields $catalog[$key] @('stable', 'nightly'))) {
            throw "BlazeCore release pins must define both $key channels."
        }
        foreach ($mode in @('stable', 'nightly')) {
            if ($null -ne $catalog[$key][$mode]) { Assert-BlazeCorePin $catalog[$key][$mode] $mode }
        }
    }
    foreach ($mode in @('stable', 'nightly')) {
        Assert-BlazeCorePinPair $catalog['windows-x86_64'][$mode] $catalog['linux-x86_64'][$mode]
    }
    $pin = $catalog[$Platform][$Channel]
    if ($null -eq $pin) { throw "Configure a verified BlazeCore $Platform $Channel release in $path." }
    $pin
}

function Assert-BlazeCorePinPair {
    param($Windows, $Linux)

    if ($Windows -and $Linux) {
        foreach ($field in @('tag', 'commit', 'version')) {
            if ($Windows[$field] -cne $Linux[$field]) {
                throw "BlazeCore desktop pins for the same channel must agree on $field."
            }
        }
    }
}

function Test-BlazeCorePinFields {
    param($Object, [string[]]$Names)

    $Object -is [Collections.IDictionary] -and $Object.Count -eq $Names.Count -and
        -not @($Object.Keys | Where-Object { $_ -cnotin $Names }).Count
}

function Assert-BlazeCorePin {
    param($Pin, [string]$Channel)

    $text = @('tag', 'commit', 'archive_sha256', 'executable_sha256', 'version')
    if (-not (Test-BlazeCorePinFields $Pin ($text + 'proxy_contract')) -or
        @($text | Where-Object { $Pin[$_] -isnot [string] -or $Pin[$_].Length -gt 64 }).Count -or
        $Pin['proxy_contract'] -isnot [long] -or $Pin['proxy_contract'] -ne 1) {
        throw "Invalid BlazeCore $Channel release pin."
    }
    $prefix = if ($Channel -ceq 'stable') { 'stable-' } else { 'nightly-' }
    $firstStable = $Channel -ceq 'stable' -and $Pin['tag'] -ceq 'v0.1' -and $Pin['version'] -ceq '0.1'
    $numbered = $Pin['version'] -cmatch '^(0|[1-9][0-9]{0,9})\.(0|[1-9][0-9]{0,9})\.[1-9][0-9]{0,9}$' -and
        $Pin['tag'] -ceq ($prefix + $Pin['version'])
    if ((-not $firstStable -and -not $numbered) -or $Pin['commit'] -cnotmatch '^[a-f0-9]{40}$' -or
        $Pin['archive_sha256'] -cnotmatch '^[a-f0-9]{64}$' -or
        $Pin['executable_sha256'] -cnotmatch '^[a-f0-9]{64}$') {
        throw "Invalid BlazeCore $Channel release pin."
    }
}

function Get-BlazeCoreBundle {
    param(
        [Collections.IDictionary]$Pin, [string]$CacheDirectory,
        [ValidateSet('windows-x86_64', 'linux-x86_64')][string]$Platform = 'windows-x86_64'
    )

    $target = if ($Platform -ceq 'windows-x86_64') { 'x86_64-pc-windows-msvc' } else { 'x86_64-unknown-linux-gnu' }
    $binary = if ($Platform -ceq 'windows-x86_64') { 'blazecore.exe' } else { 'blazecore' }
    $asset = "blazecore-$target.tar.gz"
    $tar = if ($IsWindows) { 'tar.exe' } else { 'tar' }

    $digest = $Pin['archive_sha256']
    $root = Join-Path $CacheDirectory $digest
    [IO.Directory]::CreateDirectory($root) | Out-Null
    $archive = Join-Path $root $asset
    $url = "https://github.com/ArthurKoba/BlazeCore/releases/download/$($Pin['tag'])/$asset"
    Get-VerifiedArchive $url $digest $archive

    $stage = Join-Path $root ([guid]::NewGuid().ToString('N'))
    [IO.Directory]::CreateDirectory($stage) | Out-Null
    try {
        & $tar -xf $archive -C $stage
        if ($LASTEXITCODE -ne 0) { throw 'Could not extract the verified BlazeCore release.' }
        $engine = Join-Path $stage $binary
        $license = Join-Path $stage 'LICENSE'
        $notices = Join-Path $stage 'THIRD_PARTY_NOTICES.md'
        $dependencyNotices = Join-Path $stage 'licenses/dependencies.txt'
        foreach ($file in $engine, $license, $notices, $dependencyNotices) {
            $item = Get-Item -LiteralPath $file
            if ($item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) -or $item.Length -eq 0) {
                throw "Invalid BlazeCore release entry: $($item.Name)."
            }
        }
        if ((Get-FileHash -LiteralPath $engine -Algorithm SHA256).Hash -ine $Pin['executable_sha256']) {
            throw "The verified BlazeCore archive contains an unexpected $Platform binary."
        }
        @{ Engine = $engine; License = $license; Directory = $stage }
    } catch {
        $resolved = (Resolve-Path -LiteralPath $stage).ProviderPath
        if ($resolved -ceq $stage -and (Split-Path -Parent $resolved) -ceq $root) {
            [IO.Directory]::Delete($resolved, $true)
        }
        throw
    }
}
