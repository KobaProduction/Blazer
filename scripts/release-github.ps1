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

function Find-EngineInstaller {
    if ($env:BLAZER_WINDOWS_CORE_SETUP_URL) { return Get-ConfiguredDownload 'BLAZER_WINDOWS_CORE_SETUP_URL' }
    $response = Invoke-WebRequest -Uri "$api/releases/tags/nightly" -Headers $readHeaders -SkipHttpErrorCheck -TimeoutSec 15
    if ($response.StatusCode -notin @(200, 404)) {
        throw "Nightly release lookup returned HTTP $($response.StatusCode)."
    }
    if ($response.StatusCode -eq 200) {
        $release = $response.Content | ConvertFrom-Json
        $manifestAsset = Get-AssetFromList $release.assets $manifestName
        if ($manifestAsset) { return Get-EngineInstallerUrl $release.assets $manifestAsset }
    }
    throw 'Set BLAZER_WINDOWS_CORE_SETUP_URL to an approved installer to initialize the first release.'
}

function Get-EngineInstallerUrl {
    param($Assets, $ManifestAsset)

    $manifest = Read-ReleaseManifest $ManifestAsset 'nightly'
    $setup = $manifest['packages']['windows-x86_64']
    if (-not $setup -or $setup['name'] -cnotmatch '^Blazer-nightly-[a-z0-9.-]+-windows-x86_64-setup\.exe$' -or
        $setup['sha256'] -cnotmatch '^[a-f0-9]{64}$') {
        throw 'The published manifest does not describe a Windows installer.'
    }
    $asset = Get-AssetFromList $Assets $setup['name']
    Assert-AssetMatch $asset @{ name = $setup['name']; size = $setup['size']; digest = "sha256:$($setup['sha256'])" }
    $url = "$githubUrl/releases/download/nightly/$($asset.name)"
    if ($asset.browser_download_url -cne $url) { throw 'Unexpected Windows core source URL.' }
    $url
}

function Expand-EngineFiles {
    param([string]$Installer, [string]$Destination)

    $sevenZip = Join-Path $env:ProgramFiles '7-Zip/7z.exe'
    if (-not (Test-Path -LiteralPath $sevenZip -PathType Leaf)) {
        throw '7-Zip is required to extract BlazeCore from the previous installer.'
    }
    & $sevenZip x -y "-o$Destination" $Installer '-ir!blazecore.exe' '-ir!LICENSE-BLAZECORE' '-ir!THIRD_PARTY_NOTICES.md' '-ir!*/licenses/*' | Out-Host
    if ($LASTEXITCODE -ne 0) { throw 'Windows core extraction failed.' }
    $engines = @(Get-ChildItem -LiteralPath $Destination -Recurse -File -Filter 'blazecore.exe')
    if ($engines.Count -ne 1) { throw 'The core installer must contain exactly one blazecore.exe.' }
    $engines[0].Directory.FullName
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
        Save-PublicAsset "$url`?asset_id=$($Asset.id)" $received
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
    $stemTarget = if ($Target -ceq 'linux-x86_64-rpm') { 'linux-x86_64' } else { $Target }
    (Get-PlatformStem $stemTarget $Prefix) + $targets[$Target]
}

function Get-AssetFromList {
    param($Assets, [string]$Name)
    $matches = @($Assets | Where-Object name -CEQ $Name)
    if ($matches.Count -gt 1) { throw "Duplicate release asset: $Name" }
    if ($matches.Count -eq 1 -and $matches[0].state -ceq 'uploaded' -and $matches[0].size -gt 0) { $matches[0] }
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
        [pscustomobject]@{ key = $target; package = $package }
    }
}

function New-ReleaseManifest {
    param($Packages)

    $entries = [ordered]@{}
    foreach ($entry in $Packages) {
        $file = $entry.package
        $metadata = [ordered]@{ name = $file.name; size = $file.size; sha256 = $file.digest.Substring(7) }
        if ($entry.key -ceq 'android') { $metadata.version_code = Get-AndroidVersionCode }
        $entries[$entry.key] = $metadata
    }
    $data = [ordered]@{
        schema = 3
        version = $version
        channel = $channel
        sequence = $sequence
        commit = $head
        packages = $entries
    }
    $path = Join-Path $output $manifestName
    [IO.File]::WriteAllText($path, ($data | ConvertTo-Json -Depth 4 -Compress))
    Get-LocalAsset $path
}

function Read-ReleaseManifest {
    param($Asset, [string]$Tag)

    if ($Asset.size -gt 16KB) { throw 'Published release manifest exceeds its size limit.' }
    $data = Read-PublicAsset $Asset $Tag -Json
    if ($data['schema'] -ne 3 -or $data['commit'] -cnotmatch '^[a-f0-9]{40}$' -or
        $data['version'] -cnotmatch '^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$' -or
        $data['sequence'] -isnot [long] -or $data['sequence'] -lt 1 -or $data['sequence'] -gt [int]::MaxValue) {
        throw 'Published release manifest has an invalid build identity.'
    }
    $expectedChannel = if ($Tag -ceq 'nightly') { 'nightly' } else { 'stable' }
    if ($data['channel'] -cne $expectedChannel -or $data['packages'] -isnot [System.Collections.IDictionary]) {
        throw 'Published release manifest has an invalid channel or package list.'
    }
    $android = $data['packages']['android']
    if ($android -isnot [System.Collections.IDictionary] -or $android['version_code'] -isnot [long] -or
        $android['version_code'] -lt 1 -or $android['version_code'] -gt 2100000000) {
        throw 'Published release manifest has an invalid Android version code.'
    }
    $data
}
function Test-MainHead {
    $current = Invoke-Gh @('api', "repos/$repository/git/ref/heads/main", '--jq', '.object.sha')
    if ($current -ceq $head) { return $true }
    Write-Host 'The Nightly candidate is no longer the head of main.'
    $false
}

function Write-NightlyNotes {
    param([string]$PreviousCommit)
    $notes = @("Установщик Blazer $nightlyTitle из ветки main. Коммит $head, последовательность $sequence.",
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
    param($Release, $Packages)

    $keep = @($manifestName) + @($Packages.package.name)
    foreach ($asset in @(Get-ReleaseAssets $Release)) {
        if ($asset.name -cin $keep) { continue }
        if ($asset.name -cmatch $nightlyManagedPattern -or $asset.name -cin @($manifestBackupName, 'updates.json')) {
            Remove-ReleaseAsset $asset
        }
    }
}

function Complete-Nightly {
    param($Release, $Packages, [string]$PreviousCommit)

    $notes = Write-NightlyNotes $PreviousCommit
    Invoke-Gh @('api', '--method', 'PATCH', "repos/$repository/git/refs/tags/nightly", '-f', "sha=$head", '-F', 'force=true') | Out-Null
    Invoke-Gh @('release', 'edit', 'nightly', '--title', $nightlyTitle, '--notes', $notes,
        '--prerelease', '--latest=false', '--repo', $repository)
    try { Clear-OldNightlyAssets $Release $Packages }
    catch { Write-Warning "Nightly published. Asset cleanup can be retried: $_" }
}
function Open-NightlyRelease {
    Invoke-Gh @('release', 'create', 'nightly', '--target', $head, '--prerelease', '--latest=false',
        '--title', 'Nightly', '--notes', 'Сборки появятся после проверки.', '--repo', $repository) | Out-Null
    $release = Get-NightlyRelease
    if (-not $release) { throw 'Could not initialize the rolling Nightly prerelease.' }
    $release
}

function Rename-ReleaseAsset {
    param($Asset, [string]$Name)
    Invoke-Gh @('api', '--method', 'PATCH', "repos/$repository/releases/assets/$($Asset.id)", '-f', "name=$Name") |
        Out-Null
}

function Promote-NightlyManifest {
    param($Release, $Pending, $Current)

    if ($Current) {
        $backup = Get-NamedAsset $Release $manifestBackupName
        if ($backup) { Remove-ReleaseAsset $backup }
        Rename-ReleaseAsset $Current $manifestBackupName
    }
    try { Rename-ReleaseAsset $Pending $manifestName }
    catch {
        if ($Current -and -not (Get-NamedAsset $Release $manifestName)) {
            Rename-ReleaseAsset $Current $manifestName
        }
        throw
    }
}

function Get-ActiveNightlyManifest {
    param($Release)
    if (-not $Release) { return }
    $active = Get-NamedAsset $Release $manifestName
    if ($active) { return $active }
    $backup = Get-NamedAsset $Release $manifestBackupName
    if ($backup) {
        Rename-ReleaseAsset $backup $manifestName
        Get-NamedAsset $Release $manifestName
    }
}

function Read-CommittedNightlyPackages {
    param($Release, $Manifest)

    if ($Manifest['commit'] -cne $head -or $Manifest['version'] -cne $version -or
        $Manifest['packages'].Count -ne $targets.Count) {
        throw 'Published Nightly manifest does not match the candidate identity.'
    }
    foreach ($target in $targets.Keys) {
        $package = $Manifest['packages'][$target]
        $name = Get-PackageName $target
        if (-not $package -or $package['name'] -cne $name) { throw "Invalid published Nightly package for $target." }
        $asset = Get-NamedAsset $Release $name
        Assert-AssetMatch $asset @{ name = $name; size = $package['size']; digest = "sha256:$($package['sha256'])" }
        Read-PublicAsset $asset 'nightly'
        [pscustomobject]@{ key = $target; package = $asset }
    }
}

function Publish-Nightly {
    $release = Get-NightlyRelease
    $active = Get-ActiveNightlyManifest $release
    $previous = if ($active) { Read-ReleaseManifest $active 'nightly' }
    if ($previous -and $previous['sequence'] -gt $sequence) {
        Write-Host 'A newer Nightly has already been published.'
        return
    }

    if ($previous -and $previous['sequence'] -eq $sequence) {
        $packages = @(Read-CommittedNightlyPackages $release $previous)
        $backup = Get-NamedAsset $release $manifestBackupName
        $previousCommit = if ($backup) { (Read-ReleaseManifest $backup 'nightly')['commit'] } else { '' }
        if ($backup -or $release.name -cne $nightlyTitle) {
            Complete-Nightly $release $packages $previousCommit
        } else {
            Clear-OldNightlyAssets $release $packages
        }
        return
    }
    if (-not (Test-MainHead)) { return }
    if ($previous -and $previous['packages']['android']['version_code'] -ge (Get-AndroidVersionCode)) {
        throw 'Nightly Android versionCode must increase.'
    }
    $packages = @(Get-CandidatePackages)
    $manifest = New-ReleaseManifest $packages
    if (-not $release) { $release = Open-NightlyRelease }
    foreach ($file in $packages.package) {
        Read-PublicAsset (Send-ReleaseAsset $release $file) 'nightly'
    }
    $staged = $manifest.Clone()
    $staged.name = "$manifestStem-$releasePrefix.json.pending"
    $pending = Send-ReleaseAsset $release $staged
    Read-PublicAsset $pending 'nightly'
    if (-not (Test-MainHead)) { return }
    Promote-NightlyManifest $release $pending $active
    $published = Get-NamedAsset $release $manifestName
    Assert-AssetMatch $published $manifest
    Read-PublicAsset $published 'nightly'
    $previousCommit = if ($previous) { $previous['commit'] } else { '' }
    Complete-Nightly $release $packages $previousCommit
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
    $files = @($packages.package) + @(New-ReleaseManifest $packages)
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
    $asset = Get-AssetFromList @(Get-ReleaseAssets $published) $manifestName
    if ($asset) {
        if ($asset.size -gt 16KB) { throw 'The previous Stable Android manifest exceeds its size limit.' }
        $previous = Read-ReleaseManifest $asset $published.tag_name
        if ($previous['packages']['android']['version_code'] -ge (Get-AndroidVersionCode)) {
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
    $installer = Join-Path $cache 'core-source-setup.exe'
    Save-PublicAsset (Find-EngineInstaller) $installer
    $engine = Expand-EngineFiles $installer (Join-Path $cache 'engine')
    $options = @{
        Configuration = 'Release'
        OutputDirectory = $output
        BlazeCorePath = Join-Path $engine 'blazecore.exe'
        BlazeCoreLicensePath = Join-Path $engine 'LICENSE-BLAZECORE'
    }
    if ($nightly) { $options.Installer = $true } else { $options.StableInstaller = $true }
    & "$PSScriptRoot/build-windows.ps1" @options
    Write-PackageMetadata 'windows-x86_64'
}
function Build-LinuxCore {
    param([string]$Target)

    $work = Join-Path $env:RUNNER_TEMP 'blazer-linux-core'
    $source = Get-BlazeCoreSource $repo $work
    $outputDirectory = Join-Path $work 'build'
    rustup toolchain install 1.99.1 --profile minimal | Out-Host
    if ($LASTEXITCODE -ne 0) { throw 'Could not install the Linux BlazeCore toolchain.' }
    Push-Location -LiteralPath $source
    try {
        cargo +1.99.1 build --locked --release --target $Target --target-dir $outputDirectory --bin blazecore | Out-Host
        if ($LASTEXITCODE -ne 0) { throw 'The Linux BlazeCore build failed.' }
    } finally { Pop-Location }

    $core = Join-Path $outputDirectory "$Target/release/blazecore"
    $identity = & $core -V
    if ($LASTEXITCODE -ne 0 -or $identity -cnotmatch '^BlazeCore (?<version>[0-9]+\.[0-9]+\.[0-9]+)(\+[a-zA-Z0-9.-]+)?$') {
        throw 'Unexpected Linux BlazeCore version.'
    }
    $env:BLAZER_LINUX_CORE_VERSION = $Matches.version
    $env:BLAZER_LINUX_CORE_SHA256 = (Get-FileHash -LiteralPath $core -Algorithm SHA256).Hash.ToLowerInvariant()
    [pscustomobject]@{ Binary = $core; LicenseDirectory = $source }
}

function Build-LinuxRelease {
    if (-not $IsLinux) { throw 'The Linux release must build on a Linux runner.' }
    $rustTarget = 'x86_64-unknown-linux-gnu'
    $core = Build-LinuxCore $rustTarget

    $env:BLAZER_RELEASE_VERSION = $version
    $env:BLAZER_RELEASE_USER_AGENT = "Blazer/$version"
    $env:BLAZER_RELEASE_COMMIT = $head
    $env:BLAZER_RELEASE_SEQUENCE = [string]$sequence
    $env:BLAZER_NIGHTLY_REVISION = if ($nightly) { [string]$revision } else { $null }
    $env:BLAZER_NIGHTLY_BUILD = if ($nightly) { '1' } else { $null }
    $cargoOutput = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { 'target' }
    $targetRoot = [IO.Path]::GetFullPath($cargoOutput, $repo)
    cargo build --locked --release --target $rustTarget --target-dir $targetRoot -p blazer-linux
    if ($LASTEXITCODE -ne 0) { throw 'The Linux release build failed.' }
    $binary = Join-Path $targetRoot "$rustTarget/release/blazer-linux"
    $deb = Join-Path $output (Get-PackageName 'linux-x86_64')
    $rpm = Join-Path $output (Get-PackageName 'linux-x86_64-rpm')
    bash "$PSScriptRoot/build-linux-packages.sh" $channel $version $sequence $binary $core.Binary $core.LicenseDirectory $deb $rpm
    if ($LASTEXITCODE -ne 0) { throw 'Linux package build failed.' }
    Write-PackageMetadata 'linux-x86_64'
    Write-PackageMetadata 'linux-x86_64-rpm'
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
$sequenceText = git -C $repo rev-list --first-parent --count HEAD
if ($LASTEXITCODE -ne 0 -or $sequenceText -notmatch '^[1-9][0-9]*$' -or [long]$sequenceText -gt [int]::MaxValue) {
    throw 'Could not read the bounded Git first-parent build sequence.'
}
$sequence = [int]$sequenceText
$changes = git -C $repo status --porcelain --untracked-files=normal
if ($LASTEXITCODE -ne 0 -or $changes) { throw 'Release automation requires a clean source checkout.' }
$nightly = $env:GITHUB_REF -ceq 'refs/heads/main'
$version = if ($nightly) { Get-WorkspaceAppVersion $repo 'blazer' } else { Get-ReleaseVersion $repo }
$revision = if ($nightly) { Get-NightlyRevision $repo $version }
$nightlyTitle = "Nightly $version.$revision"
if (-not $nightly -and $env:GITHUB_REF -cne "refs/tags/v$version") { throw 'The stable release must run on its vX.Y tag.' }
$channel = if ($nightly) { 'nightly' } else { 'stable' }
$api = "https://api.github.com/repos/$repository"
$githubUrl = "https://github.com/$repository"
$readHeaders = @{ Accept = 'application/vnd.github+json'; 'User-Agent' = 'Blazer-release-build' }
$manifestName = 'release-manifest.json'
$manifestBackupName = "$manifestName.previous"
$manifestStem = [IO.Path]::GetFileNameWithoutExtension($manifestName)
$nightlyAssetIdentity = '(?:[0-9]+\.[0-9]+\.[1-9][0-9]{0,9}|[a-f0-9]{12}-[1-9][0-9]{0,9})'
$nightlyManagedPattern = "^(Blazer-nightly-$nightlyAssetIdentity-((windows-x86_64|linux-x86_64(-rpm)?|android)-update\.json(\.pending)?|windows-x86_64(-setup\.exe|\.zip)|linux-x86_64(\.bin|\.deb|\.rpm|-blazecore\.tar\.gz)|android\.apk)|$([regex]::Escape($manifestStem))-Blazer-nightly-$nightlyAssetIdentity\.json\.pending)$"
$targets = [ordered]@{
    'windows-x86_64' = '-setup.exe'
    'linux-x86_64' = '.deb'
    'linux-x86_64-rpm' = '.rpm'
    'android' = '.apk'
}
$output = Join-Path $env:RUNNER_TEMP 'blazer-release-output'
$releasePrefix = if ($nightly) { Get-NightlyPackagePrefix $version $revision } else { "Blazer-$version" }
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
