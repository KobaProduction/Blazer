function Get-ReleaseVersion {
    param([string]$Repository)

    $tags = @(git -C $Repository tag --points-at HEAD --list 'v*')
    if ($LASTEXITCODE -ne 0) { throw 'Could not find the Git release tag.' }
    $stableTags = @($tags | Where-Object { $_ -cmatch '^v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$' })
    if ($stableTags.Count -ne 1) { throw 'Release packaging needs exactly one stable vX.Y Git tag at HEAD.' }
    $changes = git -C $Repository status --porcelain --untracked-files=normal
    if ($LASTEXITCODE -ne 0 -or $changes) { throw 'Release packaging needs an unmodified checkout of the tagged commit.' }
    $stableTags[0].Substring(1)
}

function Get-WorkspaceAppVersion {
    param([string]$Repository, [string]$Package)

    Push-Location -LiteralPath $Repository
    try {
        $metadata = & cargo metadata --locked --no-deps --format-version 1
        if ($LASTEXITCODE -ne 0) { throw 'Could not read the workspace version from Cargo.' }
        $cargoVersion = (($metadata | ConvertFrom-Json).packages | Where-Object name -CEQ $Package).version
        if ($cargoVersion -cnotmatch '^(?<version>[0-9]+\.[0-9]+)\.[0-9]+$') { throw 'Unexpected Cargo workspace version.' }
        $Matches.version
    } finally {
        Pop-Location
    }
}

function Get-AndroidPackageVersionCode {
    param([long]$Sequence, [bool]$Nightly)

    $base = if ($env:BLAZER_ANDROID_VERSION_CODE_BASE) { $env:BLAZER_ANDROID_VERSION_CODE_BASE } else { '1000' }
    if ($base -cnotmatch '^[0-9]{1,10}$') { throw 'BLAZER_ANDROID_VERSION_CODE_BASE must be a nonnegative integer.' }
    $code = [long]$base + 2 * $Sequence + [int](-not $Nightly)
    if ($code -lt 1 -or $code -gt 2100000000) { throw 'Android versionCode exceeds the supported bound.' }
    [int]$code
}

function Get-NightlyRevision {
    param([string]$Repository, [string]$Version)

    $pattern = '^version[[:space:]]*=[[:space:]]*"' + [regex]::Escape($Version) + '\.[0-9]+"[[:space:]]*$'
    $start = git -C $Repository log --first-parent -1 --format=%H --pickaxe-regex "-S$pattern" HEAD -- Cargo.toml
    if ($LASTEXITCODE -ne 0 -or $start -cnotmatch '^[a-f0-9]{40}$') {
        throw "Could not locate the first Git commit for Nightly $Version."
    }
    $commits = git -C $Repository rev-list --first-parent --count "$start..HEAD"
    if ($LASTEXITCODE -ne 0 -or $commits -cnotmatch '^(0|[1-9][0-9]{0,9})$' -or [long]$commits -ge [int]::MaxValue) {
        throw "Could not count Nightly builds for $Version."
    }
    [int]$commits + 1
}

function Get-NightlyPackagePrefix {
    param([string]$Version, [ValidateRange(1,2147483647)][int]$Revision)

    "Blazer-nightly-$Version.$Revision"
}
