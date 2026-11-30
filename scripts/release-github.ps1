#Requires -Version 7.0
param(
    [Parameter(Mandatory)][ValidateSet('Build', 'Publish')][string]$Stage,
    [ValidateSet('windows-x86_64', 'linux-x86_64', 'android')][string]$Platform = 'windows-x86_64'
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
. (Join-Path $PSScriptRoot 'release-version.ps1')
. (Join-Path $PSScriptRoot 'blazecore-source.ps1')

function Invoke-Gh {
    param([string[]]$Arguments)
    $result = & gh @Arguments
    if ($LASTEXITCODE -ne 0) { throw "GitHub CLI failed: $($Arguments[0]) $($Arguments[1])" }
    $result
}

function Get-ConfiguredDownload {
    param([string]$Variable)
    $value = [Environment]::GetEnvironmentVariable($Variable, 'Process')
    $configured = $null
    if (-not [uri]::TryCreate($value, [UriKind]::Absolute, [ref]$configured) -or
        $configured.Scheme -cne 'https' -or $configured.UserInfo) {
        throw "$Variable must be a configured HTTPS URL without credentials."
    }
    $configured.AbsoluteUri
}

function Find-EngineArchive {
    if ($env:BLAZER_WINDOWS_ENGINE_ARCHIVE_URL) { return Get-ConfiguredDownload 'BLAZER_WINDOWS_ENGINE_ARCHIVE_URL' }
    $response = Invoke-WebRequest -Uri "$api/releases/tags/nightly" -Headers $readHeaders -SkipHttpErrorCheck -TimeoutSec 15
    if ($response.StatusCode -notin @(200, 404)) { throw "GitHub release lookup returned HTTP $($response.StatusCode)." }
    if ($response.StatusCode -eq 200) {
        $release = $response.Content | ConvertFrom-Json
        $build = Get-NightlyBuilds $release.assets | Where-Object complete | Sort-Object sequence -Descending | Select-Object -First 1
        if ($build) {
            $asset = Get-NightlySeed $release.assets $build.prefix
            if ($asset) { return $asset.browser_download_url }
        }
    }
    throw 'The approved BlazeCore seed is missing. Set BLAZER_WINDOWS_ENGINE_ARCHIVE_URL to provision the first Nightly.'
}

function Expand-EngineFiles {
    param([string]$Archive, [string]$Destination)

    [IO.Directory]::CreateDirectory($Destination) | Out-Null
    $zip = [IO.Compression.ZipFile]::OpenRead($Archive)
    try {
        foreach ($name in 'blazecore.exe', 'LICENSE-BLAZECORE', 'THIRD_PARTY_NOTICES.md') {
            $entry = $zip.GetEntry($name)
            if ($entry) {
                [IO.Compression.ZipFileExtensions]::ExtractToFile($entry, (Join-Path $Destination $name), $true)
            } elseif ($name -ne 'THIRD_PARTY_NOTICES.md') {
                throw "The BlazeCore archive is missing $name."
            }
        }
        foreach ($entry in $zip.Entries) {
            if ($entry.FullName -cmatch '^licenses/[A-Za-z0-9][A-Za-z0-9._-]*$') {
                [IO.Directory]::CreateDirectory((Join-Path $Destination 'licenses')) | Out-Null
                [IO.Compression.ZipFileExtensions]::ExtractToFile($entry, (Join-Path $Destination $entry.FullName), $true)
            }
        }
    } finally {
        $zip.Dispose()
    }
}

function Get-NightlyRelease {
    $matching = @(Get-Releases | Where-Object tag_name -CEQ 'nightly')
    if ($matching.Count -eq 0) { return }
    if ($matching.Count -ne 1) { throw 'Multiple releases claim the nightly tag.' }
    $release = $matching[0]
    $immutable = $release.PSObject.Properties['immutable']
    if (-not $release.prerelease -or $release.draft -or ($immutable -and $immutable.Value)) {
        throw 'Expected a mutable published prerelease at nightly.'
    }
    $release
}

function Get-ReleaseAssets {
    param($Release)
    $pages = Invoke-Gh @('api', '--paginate', '--slurp', "repos/$repository/releases/$($Release.id)/assets?per_page=100") |
        ConvertFrom-Json -NoEnumerate
    foreach ($page in $pages) { $page }
}

function Get-NamedAsset {
    param($Release, [string]$Name)
    $found = @(Get-ReleaseAssets $Release | Where-Object name -CEQ $Name)
    if ($found.Count -gt 1) { throw "Duplicate release asset: $Name" }
    if ($found.Count) { $found[0] }
}

function Get-LocalAsset {
    param([string]$Path, [string]$Name = (Split-Path -Leaf $Path))
    $file = Get-Item -LiteralPath $Path
    if ($file.PSIsContainer -or $file.Length -le 0) { throw "Release asset is empty or missing: $Path" }
    @{
        name = $Name
        path = $file.FullName
        size = $file.Length
        digest = 'sha256:' + (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()
    }
}

function Assert-AssetMatch {
    param($Actual, $Expected)
    if (-not $Actual -or $Actual.name -cne $Expected.name -or $Actual.state -cne 'uploaded' -or
        $Actual.size -ne $Expected.size -or $Actual.digest -cne $Expected.digest) {
        throw "Release asset does not match the verified bytes: $($Expected.name)"
    }
}

function Test-EmptyStarter {
    param($Asset)
    $Asset -and $Asset.state -ceq 'starter' -and $Asset.size -eq 0 -and
        -not ($Asset.PSObject.Properties['digest'] -and $Asset.digest)
}

function Remove-ReleaseAsset {
    param($Asset)
    Invoke-Gh @('api', '--method', 'DELETE', "repos/$repository/releases/assets/$($Asset.id)") | Out-Null
}

function Send-ReleaseAsset {
    param($Release, $Expected)

    $existing = Get-NamedAsset $Release $Expected.name
    if (Test-EmptyStarter $existing) {
        # The workflow serializes publishers. GitHub leaves this empty asset after an upstream 502.
        Remove-ReleaseAsset $existing
        $existing = $null
    }
    if ($existing) {
        Assert-AssetMatch $existing $Expected
        return $existing
    }

    $upload = @{
        Uri = "https://uploads.github.com/repos/$repository/releases/$($Release.id)/assets?name=$([uri]::EscapeDataString($Expected.name))"
        Method = 'Post'
        Headers = @{ Accept = 'application/vnd.github+json'; Authorization = "Bearer $env:GH_TOKEN" }
        InFile = $Expected.path
        ContentType = 'application/octet-stream'
        MaximumRedirection = 0
        SkipHttpErrorCheck = $true
        TimeoutSec = 300
    }
    for ($attempt = 0; $attempt -lt 2; $attempt++) {
        $response = Invoke-WebRequest @upload
        $existing = Get-NamedAsset $Release $Expected.name
        if ($response.StatusCode -eq 502 -and (Test-EmptyStarter $existing)) {
            Remove-ReleaseAsset $existing
            continue
        }
        if ($existing) {
            Assert-AssetMatch $existing $Expected
            return $existing
        }
        if ($response.StatusCode -ne 502) { break }
    }
    throw "Upload of $($Expected.name) did not leave a verified asset (HTTP $($response.StatusCode))."
}

function Save-PublicAsset {
    param([string]$Url, [string]$Path)
    for ($attempt = 1; $attempt -le 3; $attempt++) {
        try {
            Invoke-WebRequest -Uri $Url -Method Get -Headers @{ 'Cache-Control' = 'no-cache' } -OutFile $Path -TimeoutSec 180
            return
        } catch [Microsoft.PowerShell.Commands.HttpResponseException] {
            if ($attempt -eq 3 -or [int]$_.Exception.Response.StatusCode -notin @(404, 502, 503, 504)) { throw }
            Start-Sleep -Seconds $attempt
        }
    }
}

function Read-PublicAsset {
    param($Asset, [string]$Tag, [switch]$Json)
    if ($Asset.state -cne 'uploaded' -or $Asset.size -le 0 -or $Asset.digest -cnotmatch '^sha256:[a-f0-9]{64}$') {
        throw "Missing upload digest or size: $($Asset.name)"
    }
    $url = "$githubUrl/releases/download/$Tag/$($Asset.name)"
    if ($Asset.browser_download_url -cne $url) { throw "Unexpected public asset URL: $($Asset.name)" }
    $received = [IO.Path]::GetTempFileName()
    try {
        Save-PublicAsset $url $received
        $bytes = Get-LocalAsset $received $Asset.name
        Assert-AssetMatch $Asset $bytes
        if ($Json) { Get-Content -LiteralPath $received -Raw | ConvertFrom-Json -AsHashtable }
    } finally {
        [IO.File]::Delete($received)
    }
}

function Get-PlatformStem {
    param([string]$Target, [string]$Prefix = $releasePrefix)
    "$Prefix-$Target"
}

function Get-PackageName {
    param([string]$Target, [string]$Prefix = $releasePrefix)
    (Get-PlatformStem $Target $Prefix) + $targets[$Target]
}

function Get-AssetFromList {
    param($Assets, [string]$Name)
    $matches = @($Assets | Where-Object name -CEQ $Name)
    if ($matches.Count -gt 1) { throw "Duplicate release asset: $Name" }
    if ($matches.Count -eq 1 -and $matches[0].state -ceq 'uploaded' -and $matches[0].size -gt 0) { $matches[0] }
}

function Get-NightlyBuilds {
    param($Assets)
    if (-not $Assets) { return }
    $published = $Assets | Where-Object { $_.state -ceq 'uploaded' -and $_.name -cmatch $nightlyManifestPattern }
    if (-not $published) { return }
    $byName = [Collections.Generic.Dictionary[string,object]]::new([StringComparer]::Ordinal)
    foreach ($asset in $Assets) { $byName.Add($asset.name, $asset) }
    $prefixes = $published | ForEach-Object { [regex]::Match($_.name, $nightlyManifestPattern).Groups['prefix'].Value } |
        Sort-Object -Unique
    foreach ($prefix in $prefixes) {
        $identity = [regex]::Match($prefix, $nightlyIdentityPattern)
        $coreName = "$prefix-linux-x86_64-blazecore.tar.gz"
        $complete = $byName.ContainsKey($coreName) -and $byName[$coreName].state -ceq 'uploaded' -and $byName[$coreName].size -gt 0
        $publicationTime = [datetimeoffset]::MinValue
        foreach ($target in $targets.Keys) {
            $manifestName = "$(Get-PlatformStem $target $prefix)-update.json"
            $packageName = Get-PackageName $target $prefix
            if (-not ($byName.ContainsKey($manifestName) -and $byName[$manifestName].state -ceq 'uploaded' -and
                $byName.ContainsKey($packageName) -and $byName[$packageName].state -ceq 'uploaded')) {
                $complete = $false
                continue
            }
            $updated = [datetimeoffset]$byName[$manifestName].updated_at
            if ($updated -gt $publicationTime) { $publicationTime = $updated }
        }
        [pscustomobject]@{
            prefix = $prefix
            short = $identity.Groups['commit'].Value
            sequence = [long]$identity.Groups['sequence'].Value
            complete = $complete
            published_at = $publicationTime
        }
    }
}

function Get-NightlySeed {
    param($Assets, [string]$Prefix)
    Get-AssetFromList $Assets "$Prefix-windows-x86_64.zip"
}

function Get-AndroidVersionCode {
    Get-AndroidPackageVersionCode $sequence $nightly
}

function Assert-ManifestPackage {
    param($Data, $Package, [string]$Target)
    $requiredFields = @('schema', 'version', 'channel', 'sequence', 'commit', 'platform', 'package')
    if ($Target -ceq 'android') { $requiredFields += 'version_code' }
    if ($Data -isnot [Collections.IDictionary] -or $Data.Count -ne $requiredFields.Count -or
        @($Data.Keys | Where-Object { $_ -cnotin $requiredFields }).Count) {
        throw "Unexpected manifest fields for $Target."
    }
    if ($Data['schema'] -isnot [long] -or $Data['schema'] -ne 2 -or $Data['platform'] -isnot [string] -or
        $Data['platform'] -cne $Target -or $Data['channel'] -isnot [string] -or
        $Data['version'] -isnot [string] -or $Data['version'] -cnotmatch '^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$' -or
        $Data['commit'] -isnot [string] -or $Data['commit'] -cnotmatch '^[a-f0-9]{40}$' -or
        $Data['sequence'] -isnot [long] -or $Data['sequence'] -lt 1 -or $Data['sequence'] -gt [int]::MaxValue) {
        throw "Invalid manifest identity for $Target."
    }
    if ($Target -ceq 'android' -and ($Data['version_code'] -isnot [long] -or
        $Data['version_code'] -lt 1 -or $Data['version_code'] -gt 2100000000)) {
        throw 'Invalid Android versionCode.'
    }
    $payload = $Data['package']
    if ($payload -isnot [Collections.IDictionary] -or $payload.Count -ne 3 -or -not $Package -or
        $payload['name'] -isnot [string] -or $payload['name'] -cne $Package.name -or $payload['size'] -isnot [long] -or
        $Package.size -le 0 -or $Package.size -gt 256MB -or $payload['size'] -ne $Package.size -or
        $payload['sha256'] -isnot [string] -or $payload['sha256'] -cnotmatch '^[a-f0-9]{64}$' -or
        "sha256:$($payload['sha256'])" -cne $Package.digest) {
        throw "The manifest does not describe the verified package bytes for $Target."
    }
}

function Get-CandidatePackages {
    foreach ($target in $targets.Keys) {
        $name = Get-PackageName $target
        $package = Get-LocalAsset (Join-Path $output $name)
        $manifest = Get-LocalAsset (Join-Path $output "$(Get-PlatformStem $target)-update.json")
        if ($manifest.size -gt 16KB) { throw "Manifest exceeds its size limit for $target." }
        $data = Get-Content -LiteralPath $manifest.path -Raw | ConvertFrom-Json -AsHashtable
        Assert-ManifestPackage $data $package $target
        if ($data['version'] -cne $version -or $data['commit'] -cne $head -or $data['sequence'] -ne $sequence -or
            $data['channel'] -cne $channel -or ($target -ceq 'android' -and $data['version_code'] -ne (Get-AndroidVersionCode))) {
            throw "Manifest build identity differs for $target."
        }
        [pscustomobject]@{ package = $package; manifest = $manifest }
    }
}

function Read-NightlyBuild {
    param($Assets, $Build, [switch]$VerifyPayload)
    $commit = $null
    $buildVersion = $null
    $versionCode = $null
    foreach ($target in $targets.Keys) {
        $manifest = Get-AssetFromList $Assets "$(Get-PlatformStem $target $Build.prefix)-update.json"
        if (-not $manifest -or $manifest.size -gt 16KB) { throw "Missing or oversized Nightly manifest for $target." }
        $data = Read-PublicAsset $manifest 'nightly' -Json
        $package = Get-AssetFromList $Assets (Get-PackageName $target $Build.prefix)
        Assert-ManifestPackage $data $package $target
        if ($data['channel'] -cne 'nightly' -or -not $data['commit'].StartsWith($Build.short) -or
            $data['sequence'] -ne $Build.sequence -or ($commit -and $data['commit'] -cne $commit) -or
            ($buildVersion -and $data['version'] -cne $buildVersion)) {
            throw "Nightly manifests disagree for $($Build.prefix)."
        }
        $commit = $data['commit']
        $buildVersion = $data['version']
        if ($target -ceq 'android') { $versionCode = $data['version_code'] }
        if ($VerifyPayload) { Read-PublicAsset $package 'nightly' }
    }
    $seed = Get-NightlySeed $Assets $Build.prefix
    if (-not $seed) { throw "Missing Windows core seed for $($Build.prefix)." }
    $linuxCore = Get-AssetFromList $Assets "$($Build.prefix)-linux-x86_64-blazecore.tar.gz"
    if (-not $linuxCore) { throw "Missing Linux BlazeCore for $($Build.prefix)." }
    if ($VerifyPayload) {
        Read-PublicAsset $seed 'nightly'
        Read-PublicAsset $linuxCore 'nightly'
    }
    [pscustomobject]@{ commit = $commit; version = $buildVersion; version_code = $versionCode }
}

function Test-MainHead {
    $current = Invoke-Gh @('api', "repos/$repository/git/ref/heads/main", '--jq', '.object.sha')
    if ($current -ceq $head) { return $true }
    Write-Host 'The Nightly candidate is no longer the head of main.'
    $false
}

function Test-NightlyOrder {
    param($Builds)
    if (@($Builds | Where-Object { $_.sequence -gt $sequence }).Count) {
        Write-Host 'A newer Nightly has already published update metadata.'
        return $false
    }
    if (@($Builds | Where-Object { $_.sequence -eq $sequence -and $_.prefix -cne $releasePrefix }).Count) {
        throw 'Published and candidate Nightlies have the same sequence with different commits.'
    }
    $true
}

function Set-NightlyManifest {
    param($Release, $Pending, [string]$Name)
    $latestRelease = Get-NightlyRelease
    if (-not $latestRelease -or $Release.id -ne $latestRelease.id) { throw 'The nightly release changed during publication.' }
    $builds = @(Get-NightlyBuilds (Get-ReleaseAssets $latestRelease))
    if (-not (Test-NightlyOrder $builds) -or -not (Test-MainHead)) { return $false }

    $committed = Invoke-Gh @('api', '--method', 'PATCH', "repos/$repository/releases/assets/$($Pending.id)",
        '-f', "name=$Name") | ConvertFrom-Json
    Assert-AssetMatch $committed @{ name = $Name; size = $Pending.size; digest = $Pending.digest }
    Read-PublicAsset $committed 'nightly'
    $true
}

function Write-NightlyNotes {
    param([string]$PreviousCommit)
    $notes = @("Установщик Blazer $version Nightly $sequence из ветки main. Коммит $head, последовательность $sequence.",
        '', "[Исходный коммит]($githubUrl/commit/$head).",
        'Windows Setup, Linux x86_64 и подписанный Android APK.')
    if ($PreviousCommit) {
        $notes += @('', "[Изменения с предыдущего Nightly]($githubUrl/compare/$PreviousCommit...$head)")
        $commits = git -C $repo log --first-parent --no-decorate --max-count=20 "--format=- [%h]($githubUrl/commit/%H) %s" "$PreviousCommit..$head"
        if ($LASTEXITCODE -ne 0) { throw 'Could not read changes since the previous Nightly.' }
        $notes += @('') + @($commits)
    }
    $notes -join [Environment]::NewLine
}

function Clear-OldNightlyAssets {
    param($Assets, $CompleteBuilds)
    $keep = @()
    $cutoff = [datetimeoffset]::UtcNow.AddHours(-1)
    for ($index = 0; $index -lt $CompleteBuilds.Count; $index++) {
        if ($index -ge 2 -and $CompleteBuilds[$index - 1].published_at -lt $cutoff) { break }
        $keep += $CompleteBuilds[$index].prefix
    }
    $old = $Assets | Where-Object {
        $entry = [regex]::Match($_.name, $nightlyManagedPattern)
        $_.state -ceq 'uploaded' -and $entry.Success -and $entry.Groups['prefix'].Value -cnotin $keep -and
            [datetimeoffset]$_.updated_at -lt $cutoff
    }
    foreach ($asset in ($old | Sort-Object { -not ($_.name -cmatch $nightlyManifestPattern) })) {
        Remove-ReleaseAsset $asset
    }
}

function Complete-Nightly {
    param($Release)
    $assets = @(Get-ReleaseAssets $Release)
    $builds = @(Get-NightlyBuilds $assets | Sort-Object sequence -Descending)
    if (-not $builds.Count -or $builds[0].prefix -cne $releasePrefix -or -not $builds[0].complete) { return }
    $published = Read-NightlyBuild $assets $builds[0]
    if ($published.commit -cne $head -or $published.version -cne $version) { throw 'The published Nightly build identity changed.' }

    $complete = @($builds | Where-Object complete)
    $previous = if ($complete.Count -gt 1) { Read-NightlyBuild $assets $complete[1] }
    $notes = Write-NightlyNotes $(if ($previous) { $previous.commit })
    Invoke-Gh @('api', '--method', 'PATCH', "repos/$repository/git/refs/tags/nightly", '-f', "sha=$head", '-F', 'force=true') | Out-Null
    Invoke-Gh @('release', 'edit', 'nightly', '--title', "Blazer $version Nightly $sequence", '--notes', $notes,
        '--prerelease', '--latest=false', '--repo', $repository)
    if ($complete.Count -gt 1) {
        try { Clear-OldNightlyAssets $assets $complete }
        catch { Write-Warning "Nightly published. Asset cleanup can be retried: $_" }
    }
}

function Open-NightlyRelease {
    Invoke-Gh @('release', 'create', 'nightly', '--target', $head, '--prerelease', '--latest=false',
        '--title', 'Blazer Nightly', '--notes', 'Сборки появятся после проверки.', '--repo', $repository) | Out-Null
    $release = Get-NightlyRelease
    if (-not $release) { throw 'Could not initialize the rolling Nightly prerelease.' }
    $release
}

function Stage-NightlyManifests {
    param($Release, $Packages)
    foreach ($entry in $Packages) {
        $expected = $entry.manifest
        $final = Get-NamedAsset $Release $expected.name
        if ($final) {
            Assert-AssetMatch $final $expected
            Read-PublicAsset $final 'nightly'
            continue
        }
        $pendingFile = $expected.Clone()
        $pendingFile.name += '.pending'
        $pending = Send-ReleaseAsset $Release $pendingFile
        Read-PublicAsset $pending 'nightly'
        [pscustomobject]@{ pending = $pending; name = $expected.name }
    }
}

function Publish-Nightly {
    $release = Get-NightlyRelease
    $assets = if ($release) { @(Get-ReleaseAssets $release) } else { @() }
    $builds = @(Get-NightlyBuilds $assets | Sort-Object sequence -Descending)
    if (-not (Test-NightlyOrder $builds)) { return }
    if ($builds.Count -and $builds[0].prefix -ceq $releasePrefix -and $builds[0].complete) {
        Read-NightlyBuild $assets $builds[0] -VerifyPayload | Out-Null
        Complete-Nightly $release
        return
    }
    if (-not (Test-MainHead)) { return }
    $packages = @(Get-CandidatePackages)
    $seedFile = Get-LocalAsset $archivePath
    $linuxCore = Get-LocalAsset $linuxCoreArchivePath
    $previous = $builds | Where-Object complete | Select-Object -First 1
    if ($previous -and (Read-NightlyBuild $assets $previous).version_code -ge (Get-AndroidVersionCode)) {
        throw 'Nightly Android versionCode must increase.'
    }
    if (-not $release) { $release = Open-NightlyRelease }
    foreach ($file in (@($packages.package) + $seedFile + $linuxCore)) {
        $uploaded = Send-ReleaseAsset $release $file
        Read-PublicAsset $uploaded 'nightly'
    }
    # All three packages and manifest bytes are checked before the first public handoff.
    $staged = @(Stage-NightlyManifests $release $packages)
    foreach ($entry in $staged) {
        if (-not (Set-NightlyManifest $release $entry.pending $entry.name)) { return }
    }
    Complete-Nightly $release
}

function Get-Releases {
    $pages = Invoke-Gh @('api', '--paginate', '--slurp', "repos/$repository/releases?per_page=100") |
        ConvertFrom-Json -NoEnumerate
    foreach ($page in $pages) { $page }
}

function Get-StableReleases {
    Get-Releases | Where-Object { $_.tag_name -cmatch '^v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$' }
}

function Assert-StableTag {
    param([string]$Tag)
    $ref = Invoke-Gh @('api', "repos/$repository/git/ref/tags/$Tag") | ConvertFrom-Json
    $target = $ref.object
    for ($depth = 0; $depth -lt 8 -and $target.type -ceq 'tag'; $depth++) {
        $annotation = Invoke-Gh @('api', "repos/$repository/git/tags/$($target.sha)") | ConvertFrom-Json
        $target = $annotation.object
    }
    if ($target.type -cne 'commit' -or $target.sha -cne $head) { throw "The remote tag $Tag does not point to the built commit." }
}

function Assert-StableAssets {
    param($Release, $Expected)
    $assets = @(Get-ReleaseAssets $Release)
    if ($assets.Count -ne $Expected.Count) { throw 'Unexpected asset set on the Stable release.' }
    foreach ($file in $Expected) {
        $matching = @($assets | Where-Object name -CEQ $file.name)
        if ($matching.Count -ne 1) { throw "Missing or duplicate Stable asset: $($file.name)" }
        Assert-AssetMatch $matching[0] $file
    }
}

function Publish-Stable {
    $tag = "v$version"
    Assert-StableTag $tag
    $packages = @(Get-CandidatePackages)
    $files = @($packages.package) + @(Get-LocalAsset $archivePath) + @($packages.manifest)
    $releases = @(Get-StableReleases)
    $matching = @($releases | Where-Object tag_name -CEQ $tag)
    if ($matching.Count -gt 1) { throw "Multiple releases already use $tag." }
    if (-not $matching.Count) {
        $previous = $releases | Where-Object {
            -not $_.draft -and -not $_.prerelease -and [version]$_.tag_name.Substring(1) -lt [version]$version
        } | Sort-Object { [version]$_.tag_name.Substring(1) } -Descending | Select-Object -First 1
        $arguments = @('release', 'create', $tag, '--draft', '--verify-tag', '--title', "Blazer $version Stable",
            '--generate-notes', '--repo', $repository)
        if ($previous) { $arguments += @('--notes-start-tag', $previous.tag_name) }
        Invoke-Gh $arguments | Out-Null
        $matching = @(Get-StableReleases | Where-Object tag_name -CEQ $tag)
        if ($matching.Count -ne 1) { throw "Could not identify the verified-tag draft for $tag." }
    }

    $release = $matching[0]
    if ($release.prerelease) { throw "Release $tag must not be a prerelease." }
    if (-not $release.draft) {
        Assert-StableAssets $release $files
        return
    }

    foreach ($file in $files) { Send-ReleaseAsset $release $file | Out-Null }
    $draft = Invoke-Gh @('api', "repos/$repository/releases/$($release.id)") | ConvertFrom-Json
    if (-not $draft.draft -or $draft.prerelease -or $draft.tag_name -cne $tag) {
        throw "The expected Stable draft for $tag changed."
    }
    Assert-StableAssets $draft $files
    $latest = Get-NextStableLatest
    Assert-StableTag $tag
    $published = Invoke-Gh @('api', '--method', 'PATCH', "repos/$repository/releases/$($draft.id)",
        '-F', 'draft=false', '-f', "make_latest=$latest") | ConvertFrom-Json
    if ($published.id -ne $draft.id -or $published.draft -or $published.prerelease -or $published.tag_name -cne $tag) {
        throw "Could not confirm publication of the verified Stable draft for $tag."
    }
}

function Get-NextStableLatest {
    $published = Get-StableReleases | Where-Object { -not $_.draft -and -not $_.prerelease } |
        Sort-Object { [version]$_.tag_name.Substring(1) } -Descending | Select-Object -First 1
    if (-not $published) { return 'true' }
    $publishedVersion = $published.tag_name.Substring(1)
    if ([version]$publishedVersion -gt [version]$version) { return 'false' }
    $asset = Get-AssetFromList @(Get-ReleaseAssets $published) "Blazer-$publishedVersion-android-update.json"
    if ($asset) {
        if ($asset.size -gt 16KB) { throw 'The previous Stable Android manifest exceeds its size limit.' }
        $previous = Read-PublicAsset $asset $published.tag_name -Json
        if ($previous['version_code'] -isnot [long] -or $previous['version_code'] -ge (Get-AndroidVersionCode)) {
            throw 'Latest Stable Android versionCode must increase.'
        }
    }
    'true'
}

function Write-PackageMetadata {
    param([string]$Target)
    $name = Get-PackageName $Target
    $package = Get-LocalAsset (Join-Path $output $name)
    if ($package.size -gt 256MB) { throw "The package exceeds the update size limit for $Target." }
    $metadata = [ordered]@{
        schema = 2
        version = $version
        channel = $channel
        sequence = $sequence
        commit = $head
        platform = $Target
        package = [ordered]@{
            name = $name
            size = $package.size
            sha256 = $package.digest.Substring(7)
        }
    }
    $metadataPath = Join-Path $output "$(Get-PlatformStem $Target)-update.json"
    [IO.File]::WriteAllText($metadataPath, ($metadata | ConvertTo-Json -Depth 3 -Compress))
}

function Build-WindowsRelease {
    $cache = Join-Path $env:RUNNER_TEMP 'blazer-engine-windows'
    [IO.Directory]::CreateDirectory($cache) | Out-Null
    $engineArchive = Join-Path $cache 'engine.zip'
    Save-PublicAsset (Find-EngineArchive) $engineArchive
    $engine = Join-Path $cache 'engine'
    Expand-EngineFiles $engineArchive $engine
    $options = @{
        Configuration = 'Release'
        OutputDirectory = $output
        BlazeCorePath = Join-Path $engine 'blazecore.exe'
        BlazeCoreLicensePath = Join-Path $engine 'LICENSE-BLAZECORE'
    }
    if ($nightly) { $options.NightlyArchive = $true } else { $options.ReleaseArchive = $true }
    & "$PSScriptRoot/build-windows.ps1" @options
    Get-LocalAsset $archivePath | Out-Null
    Write-PackageMetadata 'windows-x86_64'
}

function Set-StableLinuxCoreIdentity {
    if ($env:BLAZER_LINUX_CORE_SHA256 -cnotmatch '^[a-f0-9]{64}$' -or
        $env:BLAZER_LINUX_CORE_VERSION -cnotmatch '^[0-9]+\.[0-9]+\.[0-9]+$') {
        throw 'Set the pinned Linux BlazeCore SHA-256 and exact version before building a release.'
    }
    $core = Join-Path $env:RUNNER_TEMP 'blazer-engine-linux'
    Save-PublicAsset (Get-ConfiguredDownload 'BLAZER_LINUX_CORE_URL') $core
    if ((Get-FileHash -LiteralPath $core -Algorithm SHA256).Hash.ToLowerInvariant() -cne $env:BLAZER_LINUX_CORE_SHA256) {
        throw 'The Linux BlazeCore binary does not match its approved SHA-256.'
    }
}

function Build-NightlyLinuxCore {
    param([string]$Target)

    $work = Join-Path $env:RUNNER_TEMP 'blazer-linux-core'
    $source = Get-BlazeCoreSource $repo $work
    $outputDirectory = Join-Path $work 'build'
    rustup toolchain install 1.99.1 --profile minimal
    if ($LASTEXITCODE -ne 0) { throw 'Could not install the Linux BlazeCore toolchain.' }
    Push-Location -LiteralPath $source
    try {
        cargo +1.99.1 build --locked --release --target $Target --target-dir $outputDirectory --bin blazecore
        if ($LASTEXITCODE -ne 0) { throw 'The Linux BlazeCore build failed.' }
    } finally { Pop-Location }

    $core = Join-Path $outputDirectory "$Target/release/blazecore"
    $identity = & $core -V
    if ($LASTEXITCODE -ne 0 -or $identity -cnotmatch '^BlazeCore (?<version>[0-9]+\.[0-9]+\.[0-9]+)(\+[a-zA-Z0-9.-]+)?$') {
        throw 'Unexpected Linux BlazeCore version.'
    }
    $env:BLAZER_LINUX_CORE_VERSION = $Matches.version
    $env:BLAZER_LINUX_CORE_SHA256 = (Get-FileHash -LiteralPath $core -Algorithm SHA256).Hash.ToLowerInvariant()
    tar -czf $linuxCoreArchivePath -C (Split-Path -Parent $core) blazecore -C $source LICENSE THIRD_PARTY_NOTICES.md licenses
    if ($LASTEXITCODE -ne 0) { throw 'Could not package the Linux BlazeCore binary and licenses.' }
}

function Build-LinuxRelease {
    if (-not $IsLinux) { throw 'The Linux release must build on a Linux runner.' }
    $rustTarget = 'x86_64-unknown-linux-gnu'
    if ($nightly) { Build-NightlyLinuxCore $rustTarget } else { Set-StableLinuxCoreIdentity }

    $env:BLAZER_RELEASE_VERSION = $version
    $env:BLAZER_RELEASE_USER_AGENT = "Blazer/$version"
    $env:BLAZER_RELEASE_COMMIT = $head
    $env:BLAZER_RELEASE_SEQUENCE = [string]$sequence
    $env:BLAZER_NIGHTLY_BUILD = if ($nightly) { '1' } else { $null }
    $cargoOutput = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { 'target' }
    $targetRoot = [IO.Path]::GetFullPath($cargoOutput, $repo)
    cargo build --locked --release --target $rustTarget --target-dir $targetRoot -p blazer-linux
    if ($LASTEXITCODE -ne 0) { throw 'The Linux release build failed.' }
    $binary = Join-Path $targetRoot "$rustTarget/release/blazer-linux"
    Copy-Item -LiteralPath $binary -Destination (Join-Path $output (Get-PackageName 'linux-x86_64'))
    Write-PackageMetadata 'linux-x86_64'
}

function Build-AndroidRelease {
    if (-not $IsWindows) { throw 'The Android packaging script requires a Windows runner.' }
    $signingPrefix = if ($nightly) { 'BLAZER_ANDROID_NIGHTLY' } else { 'BLAZER_ANDROID_STABLE' }
    $keyVariable = "${signingPrefix}_SIGNING_KEY"
    $passwordVariable = "${signingPrefix}_STORE_PASSWORD"
    $signingKey = [Environment]::GetEnvironmentVariable($keyVariable, 'Process')
    if (-not $signingKey -or -not [Environment]::GetEnvironmentVariable($passwordVariable, 'Process')) {
        throw "Configure $keyVariable and $passwordVariable for GitHub distribution."
    }
    $keyStore = Join-Path $env:RUNNER_TEMP "blazer-release-$([guid]::NewGuid().ToString('N')).keystore"
    try {
        [IO.File]::WriteAllBytes($keyStore, [Convert]::FromBase64String($signingKey))
        [Environment]::SetEnvironmentVariable($keyVariable, $null, 'Process')
        $signingKey = $null
        $options = @{
            Release = $nightly
            Stable = -not $nightly
            UpdateDelivery = 'github'
            VersionCode = Get-AndroidVersionCode
            SigningKeyStore = $keyStore
            OutputPath = Join-Path $output (Get-PackageName 'android')
        }
        & "$PSScriptRoot/build-android.ps1" @options
    } finally {
        [Environment]::SetEnvironmentVariable($keyVariable, $null, 'Process')
        [Environment]::SetEnvironmentVariable($passwordVariable, $null, 'Process')
        [IO.File]::Delete($keyStore)
    }
}


$repo = Split-Path $PSScriptRoot -Parent
$repository = $env:GITHUB_REPOSITORY
if ($repository -cne 'KobaProduction/Blazer' -or -not $env:RUNNER_TEMP) { throw 'Run this script in the Blazer release workflow.' }
if ($Stage -eq 'Publish' -and -not $env:GH_TOKEN) { throw 'Publish requires the release workflow token.' }
$head = git -C $repo rev-parse HEAD
if ($LASTEXITCODE -ne 0 -or $head -notmatch '^[a-f0-9]{40}$') { throw 'Could not read the build commit.' }
$short = $head.Substring(0, 12)
$sequenceText = git -C $repo rev-list --first-parent --count HEAD
if ($LASTEXITCODE -ne 0 -or $sequenceText -notmatch '^[1-9][0-9]*$' -or [long]$sequenceText -gt [int]::MaxValue) {
    throw 'Could not read the bounded Git first-parent build sequence.'
}
$sequence = [int]$sequenceText
$changes = git -C $repo status --porcelain --untracked-files=normal
if ($LASTEXITCODE -ne 0 -or $changes) { throw 'Release automation requires a clean source checkout.' }
$nightly = $env:GITHUB_REF -ceq 'refs/heads/main'
$version = if ($nightly) { Get-WorkspaceAppVersion $repo 'blazer' } else { Get-ReleaseVersion $repo }
if (-not $nightly -and $env:GITHUB_REF -cne "refs/tags/v$version") { throw 'The stable release must run on its vX.Y tag.' }
$channel = if ($nightly) { 'nightly' } else { 'stable' }
$api = "https://api.github.com/repos/$repository"
$githubUrl = "https://github.com/$repository"
$readHeaders = @{ Accept = 'application/vnd.github+json'; 'User-Agent' = 'Blazer-release-build' }
$nightlyIdentity = '(?<prefix>Blazer-nightly-(?<commit>[a-f0-9]{12})-(?<sequence>[1-9][0-9]{0,9}))'
$nightlyIdentityPattern = "^$nightlyIdentity$"
$nightlyManifestPattern = "^$nightlyIdentity-(windows-x86_64|linux-x86_64|android)-update\.json$"
$nightlyManagedPattern = "^$nightlyIdentity-((windows-x86_64|linux-x86_64|android)-update\.json(\.pending)?|windows-x86_64(-setup\.exe|\.zip)|linux-x86_64(\.bin|-blazecore\.tar\.gz)|android\.apk)$"
$targets = [ordered]@{
    'windows-x86_64' = '-setup.exe'
    'linux-x86_64' = '.bin'
    'android' = '.apk'
}
$output = Join-Path $env:RUNNER_TEMP 'blazer-release-output'
$releasePrefix = if ($nightly) { "Blazer-nightly-$short-$sequence" } else { "Blazer-$version" }
$archivePath = Join-Path $output "$releasePrefix-windows-x86_64.zip"
$linuxCoreArchivePath = Join-Path $output "$releasePrefix-linux-x86_64-blazecore.tar.gz"

if ($Stage -eq 'Build') {
    [IO.Directory]::CreateDirectory($output) | Out-Null
    switch ($Platform) {
        'windows-x86_64' { Build-WindowsRelease }
        'linux-x86_64' { Build-LinuxRelease }
        'android' { Build-AndroidRelease }
    }
} elseif ($nightly) {
    Publish-Nightly
} else {
    Publish-Stable
}
