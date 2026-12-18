function Get-BlazeCorePin {
    param(
        [ValidateSet('stable', 'nightly')][string]$Channel,
        [ValidateSet('windows-x86_64', 'linux-x86_64', 'android-arm64')][string]$Platform = 'windows-x86_64'
    )

    $path = Join-Path $PSScriptRoot 'blazecore-release-pins.json'
    $catalog = Get-Content -Raw -LiteralPath $path | ConvertFrom-Json -AsHashtable
    $platforms = @('windows-x86_64', 'linux-x86_64', 'android-arm64')
    if (-not (Test-BlazeCorePinFields $catalog @('schema','channels','releases')) -or
        $catalog.schema -isnot [long] -or $catalog.schema -ne 2 -or
        -not (Test-BlazeCorePinFields $catalog.channels @('stable','nightly'))) {
        throw 'Unsupported BlazeCore release pin schema.'
    }
    $tag = $catalog.channels[$Channel]
    if ($tag -isnot [string] -or $tag -cnotmatch '^v(0|[1-9][0-9]{0,9})\.[1-9][0-9]{0,9}$') {
        throw "Invalid BlazeCore tag for $Channel."
    }
    $release = $catalog.releases[$tag]
    if (-not (Test-BlazeCorePinFields $release ($platforms + @('commit','proxy_contract'))) -or
        $release.commit -isnot [string] -or $release.commit -cnotmatch '^[a-f0-9]{40}$' -or
        $release.proxy_contract -isnot [long] -or $release.proxy_contract -ne 1) {
        throw "Invalid BlazeCore release $tag."
    }
    foreach ($key in $platforms) {
        Assert-BlazeCorePin $release[$key] $key
    }
    @{
        tag = $tag
        version = $tag.Substring(1)
        commit = $release.commit
        proxy_contract = $release.proxy_contract
        archive_sha256 = $release[$Platform].archive_sha256
        executable_sha256 = $release[$Platform].executable_sha256
    }
}

function Test-BlazeCorePinFields {
    param($Object, [string[]]$Names)

    $Object -is [Collections.IDictionary] -and $Object.Count -eq $Names.Count -and
        -not @($Object.Keys | Where-Object { $_ -cnotin $Names }).Count
}

function Assert-BlazeCorePin {
    param($Pin, [string]$Channel)

    $fields = @('archive_sha256', 'executable_sha256')
    if (-not (Test-BlazeCorePinFields $Pin $fields)) { throw "Missing $Channel digests." }
    foreach ($field in $fields) {
        if ($Pin[$field] -isnot [string] -or $Pin[$field] -cnotmatch '^[a-f0-9]{64}$') {
            throw "Invalid $Channel $field."
        }
    }
}

function Export-BlazeCoreNotices {
    param([string]$Engine, [string]$Stage)

    $start = [Diagnostics.ProcessStartInfo]::new($Engine, '--licenses')
    $start.UseShellExecute = $false
    $start.RedirectStandardOutput = $true
    $start.StandardOutputEncoding = [Text.UTF8Encoding]::new($false, $true)
    $process = [Diagnostics.Process]::Start($start)
    try {
        $text = $process.StandardOutput.ReadToEnd()
        $process.WaitForExit()
        if ($process.ExitCode) { throw 'BlazeCore --licenses failed.' }
    } finally { $process.Dispose() }
    $headers = [regex]::Matches($text, '\n=== (LICENSE|THIRD_PARTY_NOTICES\.md|licenses/[a-zA-Z0-9_.-]+) ===\n')
    [void][IO.Directory]::CreateDirectory((Join-Path $Stage 'licenses'))
    for ($i = 0; $i -lt $headers.Count; $i++) {
        $header = $headers[$i]
        $begin = $header.Index + $header.Length
        $end = if ($i + 1 -lt $headers.Count) { $headers[$i+1].Index } else { $text.Length }
        $file = Join-Path $Stage $header.Groups[1].Value
        if (Test-Path -LiteralPath $file) { throw "Duplicate notice $file" }
        [IO.File]::WriteAllText($file, $text.Substring($begin, $end - $begin))
    }
}

function Get-BlazeCoreBundle {
    param(
        [Collections.IDictionary]$Pin, [string]$CacheDirectory,
        [ValidateSet('windows-x86_64', 'linux-x86_64', 'android-arm64')][string]$Platform = 'windows-x86_64'
    )

    $asset = switch ($Platform) {
        'windows-x86_64' { 'blazecore-windows-amd64.zip' }
        'linux-x86_64' { 'blazecore-linux-amd64.tar.gz' }
        'android-arm64' { 'blazecore-android-arm64.zip' }
    }
    $binary = switch ($Platform) {
        'windows-x86_64' { 'blazecore.exe' }
        'linux-x86_64' { 'blazecore' }
        'android-arm64' { 'libblazecore.so' }
    }

    $digest = $Pin['archive_sha256']
    $root = Join-Path $CacheDirectory $digest
    [IO.Directory]::CreateDirectory($root) | Out-Null
    $archive = Join-Path $root $asset
    $url = "https://github.com/KobaProduction/BlazeCore/releases/download/$($Pin['tag'])/$asset"
    Get-VerifiedArchive $url $digest $archive

    $stage = Join-Path $root ([guid]::NewGuid().ToString('N'))
    [IO.Directory]::CreateDirectory($stage) | Out-Null
    try {
        if ($asset.EndsWith('.zip')) {
            [IO.Compression.ZipFile]::ExtractToDirectory($archive, $stage)
        } else {
            & tar -xzf $archive -C $stage -- $binary
            if ($LASTEXITCODE -ne 0) { throw 'Could not extract the verified BlazeCore release.' }
        }
        $engine = Join-Path $stage $binary
        $item = Get-Item -LiteralPath $engine
        if ($item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
            @(Get-ChildItem -LiteralPath $stage -Force).Count -ne 1 -or
            (Get-FileHash -LiteralPath $engine -Algorithm SHA256).Hash -ine $Pin['executable_sha256']) {
            throw "Unexpected BlazeCore payload for $Platform."
        }
        if ($Platform -eq 'android-arm64') { return @{ Engine = $engine; Directory = $stage } }
        $identity = & $engine -V
        if ($LASTEXITCODE -ne 0 -or $identity -cne "BlazeCore $($Pin.version)") {
            throw "Unexpected BlazeCore version for $Platform."
        }
        Export-BlazeCoreNotices $engine $stage
        $license = Join-Path $stage 'LICENSE'
        $notices = Join-Path $stage 'THIRD_PARTY_NOTICES.md'
        $dependencyNotices = Join-Path $stage 'licenses/dependencies.txt'
        foreach ($file in $engine, $license, $notices, $dependencyNotices) {
            $item = Get-Item -LiteralPath $file
            if ($item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) -or $item.Length -eq 0) {
                throw "Invalid BlazeCore release entry: $($item.Name)."
            }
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
