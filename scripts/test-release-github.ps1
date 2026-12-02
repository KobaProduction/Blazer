#Requires -Version 7.0
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

function Assert-True {
    param([bool]$Condition, [string]$Message)
    if (-not $Condition) { throw $Message }
}

function Add-MockAsset {
    param([string]$Name, [byte[]]$Bytes, [string]$State = 'uploaded', [int]$AgeHours = 3, [int]$ReleaseId = 1)
    $id = $fixture.nextId++
    $content = Join-Path $env:RUNNER_TEMP "asset-$id"
    [IO.File]::WriteAllBytes($content, $Bytes)
    $tag = $fixture.releases[$ReleaseId].tag_name
    $asset = [pscustomobject]@{
        id = $id
        name = $Name
        size = $Bytes.Length
        digest = if ($State -ceq 'uploaded') { 'sha256:' + (Get-FileHash $content).Hash.ToLowerInvariant() }
        state = $State
        browser_download_url = "https://github.com/KobaProduction/Blazer/releases/download/$tag/$Name"
        created_at = [datetimeoffset]::UtcNow.AddHours(-$AgeHours).ToString('o')
        updated_at = [datetimeoffset]::UtcNow.AddHours(-$AgeHours).ToString('o')
    }
    $fixture.assets[$id] = $asset
    $fixture.owners[$id] = $ReleaseId
    $asset
}

function Find-MockAsset {
    param([string]$Name, [int]$ReleaseId = 1)
    $fixture.assets.Values | Where-Object { $_.name -ceq $Name -and $fixture.owners[$_.id] -eq $ReleaseId } |
        Select-Object -First 1
}

function Set-MockBuild {
    param([int]$Sequence, [string]$Commit, [switch]$Published)
    $fixture.sequence = $Sequence
    $fixture.revision = $Sequence - 10
    $fixture.head = $Commit
    $fixture.main = $Commit
    $nightly = $env:GITHUB_REF -ceq 'refs/heads/main'
    $prefix = if ($nightly) { "Blazer-nightly-0.2.$($fixture.revision)" } else { 'Blazer-0.2' }
    $channel = if ($nightly) { 'nightly' } else { 'stable' }
    $index = [ordered]@{
        schema = 3; channel = $channel; version = '0.2'; sequence = $Sequence; commit = $Commit; packages = [ordered]@{}
    }
    $targets = [ordered]@{
        'windows-x86_64' = 'windows-x86_64-setup.exe'
        'linux-x86_64' = 'linux-x86_64.deb'
        'linux-x86_64-rpm' = 'linux-x86_64.rpm'
        'android' = 'android.apk'
    }
    foreach ($target in $targets.Keys) {
        $packagePath = Join-Path $localOutput "$prefix-$($targets[$target])"
        [IO.File]::WriteAllText($packagePath, "$target-$Commit")
        $package = @{
            name = Split-Path -Leaf $packagePath
            size = (Get-Item $packagePath).Length
            sha256 = (Get-FileHash $packagePath).Hash.ToLowerInvariant()
        }
        $metadata = [ordered]@{
            schema = 2; version = '0.2'; channel = $channel; sequence = $Sequence
            commit = $Commit; platform = $target; package = $package
        }
        $index.packages[$target] = $package.Clone()
        if ($target -ceq 'android') {
            $metadata.version_code = 1000 + 2 * $Sequence + [int](-not $nightly)
            $index.packages[$target].version_code = $metadata.version_code
        }
        $metadataFile = Join-Path $localOutput "$prefix-$target-update.json"
        [IO.File]::WriteAllText($metadataFile, ($metadata | ConvertTo-Json -Depth 3 -Compress))
        if ($Published) { Add-MockAsset $package.name ([IO.File]::ReadAllBytes($packagePath)) | Out-Null }
    }
    if ($Published) {
        $bytes = [Text.Encoding]::UTF8.GetBytes(($index | ConvertTo-Json -Depth 4 -Compress))
        Add-MockAsset 'release-manifest.json' $bytes | Out-Null
    }
    $prefix
}
function git {
    $global:LASTEXITCODE = 0
    switch ($args[2]) {
        'rev-parse' { $fixture.head }
        'rev-list' {
            if ($args[-1] -like '*..HEAD') { [string]($fixture.revision - 1) }
            else { [string]$fixture.sequence }
        }
        'status' { }
        'tag' { 'v0.2' }
        'log' {
            if ($args[-1] -ceq "Cargo.toml") { "a" * 40 }
            else { "- fixture change $($args[-1])" }
        }
        default { throw "Unexpected git command: $args" }
    }
}

function cargo {
    $global:LASTEXITCODE = 0
    '{"packages":[{"name":"blazer","version":"' + $fixture.workspaceVersion + '.0"}]}'
}

function gh {
    $global:LASTEXITCODE = 0
    $command = $args -join ' '
    switch -Regex ($command) {
        '^api repos/.*/git/ref/heads/main ' { $fixture.main; return }
        '^api repos/.*/releases/tags/nightly$' {
            $fixture.releases[1] | ConvertTo-Json -Compress; return
        }
        '^api --paginate --slurp repos/.*/releases/(\d+)/assets\?per_page=100$' {
            $id = [int]$Matches[1]
            $rows = @($fixture.assets.Values | Where-Object { $fixture.owners[$_.id] -eq $id })
            ConvertTo-Json -InputObject (,$rows) -Depth 5 -Compress
            return
        }
        '^api --paginate --slurp repos/.*/releases\?per_page=100$' {
            ConvertTo-Json -InputObject (,@($fixture.releases.Values)) -Depth 5 -Compress
            return
        }
        '^api --method DELETE repos/.*/releases/assets/(\d+)$' {
            $id = [int]$Matches[1]
            $fixture.events.Add("delete $($fixture.assets[$id].name)")
            $fixture.assets.Remove($id)
            return
        }
        '^api --method PATCH repos/.*/releases/assets/(\d+) -f name=(.+)$' {
            $id = [int]$Matches[1]
            $name = $Matches[2]
            $asset = $fixture.assets[$id]
            Assert-True (-not (Find-MockAsset $name)) 'Tried to replace already committed bytes.'
            if ($name -ceq 'release-manifest.json' -and $asset.name.EndsWith('.pending')) {
                Assert-True ($fixture.events.Contains("get $($asset.name)")) 'Committed an unverified manifest.'
                $prefix = $asset.name -creplace '^release-manifest-|\.json\.pending$', ''
                foreach ($suffix in '-windows-x86_64-setup.exe', '-linux-x86_64.deb', '-linux-x86_64.rpm', '-android.apk') {
                    Assert-True ($fixture.events.Contains("get $prefix$suffix")) "Committed before public GET of $suffix."
                }
                if ($fixture.failRename -ceq $name) { throw 'Simulated interrupted manifest promotion.' }
            }
            $asset.browser_download_url = $asset.browser_download_url.Replace($asset.name, $name)
            $asset.name = $name
            $asset.updated_at = [datetimeoffset]::UtcNow.ToString('o')
            $fixture.events.Add("commit $name")
            $asset | ConvertTo-Json -Compress
            return
        }
        '^api --method PATCH repos/.*/git/refs/tags/nightly -f sha=([a-f0-9]{40}) ' {
            $fixture.tagHead = $Matches[1]
            $fixture.events.Add("tag $($fixture.tagHead)")
            return
        }
        '^release edit nightly ' {
            if ($fixture.failNotes) { throw 'Simulated interrupted notes update.' }
            $fixture.notes = $args[[array]::IndexOf($args, '--notes') + 1]
            $fixture.releases[1].name = $args[[array]::IndexOf($args, '--title') + 1]
            return
        }
        '^release create nightly ' {
            Assert-True ($command.Contains('--prerelease --latest=false')) 'Nightly initialization would change Latest.'
            $fixture.releases[1] = [pscustomobject]@{ id = 1; tag_name = 'nightly'; name = 'Blazer Nightly'; draft = $false; prerelease = $true }
            return
        }
        '^api repos/.*/git/ref/tags/v0\.2$' {
            @{ object = @{ type = 'tag'; sha = ('e' * 40) } } | ConvertTo-Json -Compress
            return
        }
        '^api repos/.*/git/tags/e{40}$' {
            @{ object = @{ type = 'commit'; sha = $fixture.head } } | ConvertTo-Json -Compress
            return
        }
        '^release create v0\.2 ' {
            Assert-True ($command.Contains('--draft --verify-tag')) 'Stable was created as a public release.'
            Assert-True ($command.Contains('--notes-start-tag v0.1')) 'Stable release notes skipped the previous Stable.'
            $fixture.releases[3] = [pscustomobject]@{ id = 3; tag_name = 'v0.2'; draft = $true; prerelease = $false }
            return
        }
        '^api repos/.*/releases/3$' {
            if ($fixture.corruptDraft) {
                $archive = $fixture.assets.Values | Where-Object { $fixture.owners[$_.id] -eq 3 -and $_.name.EndsWith('.rpm') }
                $archive.digest = 'sha256:' + ('0' * 64)
            }
            $fixture.releases[3] | ConvertTo-Json -Compress
            return
        }
        '^api --method PATCH repos/.*/releases/3 -F draft=false ' {
            $stableAssets = @($fixture.assets.Values | Where-Object { $fixture.owners[$_.id] -eq 3 })
            Assert-True ($stableAssets.Count -eq 5) 'Incomplete Stable draft became visible.'
            $fixture.releases[3].draft = $false
            $fixture.events.Add('publish stable')
            $fixture.releases[3] | ConvertTo-Json -Compress
            return
        }
        default { throw "Unexpected GitHub CLI command: $command" }
    }
}

function Invoke-WebRequest {
    param([uri]$Uri, [string]$Method, [hashtable]$Headers, [string]$InFile, [string]$OutFile,
        [string]$ContentType, [int]$MaximumRedirection, [switch]$SkipHttpErrorCheck, [int]$TimeoutSec)

    $name = if ($Method -ceq 'Post') { [uri]::UnescapeDataString($Uri.Query.Substring(6)) } else {
        $Uri.Segments[-1]
    }
    if ($Method -ceq 'Post') {
        Assert-True ($Uri.Host -ceq 'uploads.github.com' -and $Headers.Authorization -ceq 'Bearer fixture') 'Invalid upload request.'
        $releaseId = [int]$Uri.Segments[-2].TrimEnd('/')
        Assert-True (-not (Find-MockAsset $name $releaseId)) 'Asset upload would overwrite an existing name.'
        $fixture.events.Add("post $name")
        if ($fixture.failUploads -gt 0 -and $name -ceq $fixture.failName) {
            Assert-True ($fixture.oldManifest -and (Find-MockAsset $fixture.oldManifest)) 'The active Nightly disappeared during upload.'
            $starter = Add-MockAsset $name @() -State starter -AgeHours 0 -ReleaseId $releaseId
            $starter.PSObject.Properties.Remove('digest')
            $fixture.failUploads--
            return @{ StatusCode = 502 }
        }
        Add-MockAsset $name ([IO.File]::ReadAllBytes($InFile)) -AgeHours 0 -ReleaseId $releaseId | Out-Null
        return @{ StatusCode = 201 }
    }
    Assert-True ($Method -ceq 'Get' -and $Uri.Host -ceq 'github.com' -and -not $Headers.ContainsKey('Authorization')) 'Public GET used credentials.'
    $fixture.events.Add("get $name")
    $tag = $Uri.Segments[-2].TrimEnd('/')
    $publication = $fixture.releases.Values | Where-Object tag_name -CEQ $tag | Select-Object -First 1
    $asset = Find-MockAsset $name $publication.id
    Assert-True ($asset -and $asset.state -ceq 'uploaded') "Public asset unavailable: $name"
    if ($name -ceq 'release-manifest.json' -and $asset.id -eq $fixture.failPublishedManifestId) {
        throw 'Simulated failure reading the promoted manifest.'
    }
    if ($fixture.advanceMain -and $name.EndsWith('.pending')) { $fixture.main = 'f' * 40 }
    [IO.File]::Copy((Join-Path $env:RUNNER_TEMP "asset-$($asset.id)"), $OutFile, $true)
}

function Expect-PublishFailure {
    param([string]$ExpectedMessage)
    try {
        & $publishScript -Stage Publish
    } catch {
        Assert-True ($_.Exception.Message.Contains($ExpectedMessage)) "Unexpected error: $_"
        return
    }
    throw "Expected release failure: $ExpectedMessage"
}

$publishScript = Join-Path $PSScriptRoot 'release-github.ps1'
$environmentNames = @('GH_TOKEN', 'GITHUB_REF', 'GITHUB_REPOSITORY', 'RUNNER_TEMP', 'BLAZER_ANDROID_VERSION_CODE_BASE')
$oldEnvironment = @{}
foreach ($name in $environmentNames) { $oldEnvironment[$name] = [Environment]::GetEnvironmentVariable($name, 'Process') }

$temp = Join-Path ([IO.Path]::GetTempPath()) ("blazer-release-test-" + [guid]::NewGuid())
try {
    $env:RUNNER_TEMP = $temp
    $localOutput = Join-Path $temp 'blazer-release-output'
    [IO.Directory]::CreateDirectory($localOutput) | Out-Null
    $env:GH_TOKEN = 'fixture'
    $env:GITHUB_REF = 'refs/heads/main'
    $env:GITHUB_REPOSITORY = 'KobaProduction/Blazer'
    $env:BLAZER_ANDROID_VERSION_CODE_BASE = $null

    $fixture = @{
        nextId = 1
        releases = @{
            1 = [pscustomobject]@{ id = 1; draft = $false; prerelease = $true; immutable = $false; tag_name = 'nightly'; name = 'Blazer Nightly' }
            2 = [pscustomobject]@{ id = 2; draft = $false; prerelease = $false; tag_name = 'v0.1' }
        }
        assets = @{}
        owners = @{}
        events = [Collections.Generic.List[string]]::new()
        failUploads = 0
        failName = ''
        failNotes = $false
        failRename = ''
        failPublishedManifestId = 0
        advanceMain = $false
        corruptDraft = $false
        oldManifest = ''
        tagHead = ''
        notes = ''
        workspaceVersion = '0.2'
    }

    $older = Set-MockBuild 11 ('b' * 40) -Published
    $oldId = (Find-MockAsset 'release-manifest.json').id
    Add-MockAsset "$older-linux-x86_64-blazecore.tar.gz" ([byte[]](1,2,3)) | Out-Null
    Add-MockAsset "$older-windows-x86_64.zip" ([byte[]](1,2,3)) | Out-Null
    Add-MockAsset "$older-linux-x86_64.bin" ([byte[]](1,2,3)) | Out-Null
    Add-MockAsset 'updates.json' ([byte[]](1,2,3)) | Out-Null
    Add-MockAsset 'Blazer-nightly-bbbbbbbbbbbb-11-android.apk' ([byte[]](1,2,3)) | Out-Null
    $fixture.oldManifest = 'release-manifest.json'
    $candidate = Set-MockBuild 12 ('c' * 40)
    $fixture.failName = "$candidate-android.apk"
    $fixture.failUploads = 2
    Expect-PublishFailure 'HTTP 502'
    Assert-True ((Find-MockAsset 'release-manifest.json').id -eq $oldId) 'Upload failure replaced the active manifest.'
    Assert-True ([bool](Find-MockAsset 'updates.json')) 'Upload failure removed an older public manifest.'
    $setupId = (Find-MockAsset "$candidate-windows-x86_64-setup.exe").id

    $fixture.failRename = 'release-manifest.json'
    Expect-PublishFailure 'Simulated interrupted manifest promotion'
    Assert-True ((Find-MockAsset 'release-manifest.json').id -eq $oldId) 'The previous manifest was not restored.'
    Assert-True (-not $fixture.tagHead) 'Interrupted handoff moved the Nightly tag.'
    $pending = (Find-MockAsset "release-manifest-$candidate.json.pending").id

    $fixture.failRename = ''
    gh api --method PATCH "repos/KobaProduction/Blazer/releases/assets/$oldId" -f 'name=release-manifest.json.previous' | Out-Null
    Assert-True (-not (Find-MockAsset 'release-manifest.json')) 'Fixture did not leave the interrupted manifest state.'
    $fixture.main = 'f' * 40
    & $publishScript -Stage Publish
    Assert-True ((Find-MockAsset 'release-manifest.json').id -eq $oldId) 'Retry did not recover the canonical manifest.'
    $fixture.main = 'c' * 40

    $fixture.failPublishedManifestId = $pending
    Expect-PublishFailure 'Simulated failure reading the promoted manifest'
    Assert-True ((Find-MockAsset 'release-manifest.json').id -eq $oldId) 'A failed public read did not restore the manifest.'
    Assert-True ((Find-MockAsset "release-manifest-$candidate.json.pending").id -eq $pending) 'A failed public read lost the staged manifest.'
    $fixture.failPublishedManifestId = 0

    $fixture.failNotes = $true
    Expect-PublishFailure 'Simulated interrupted notes update'
    Assert-True ((Find-MockAsset "$candidate-windows-x86_64-setup.exe").id -eq $setupId) 'An exact retry replaced a verified package.'
    Assert-True ((Find-MockAsset 'release-manifest.json').id -eq $pending) 'The retry did not reuse the staged manifest.'

    [IO.File]::WriteAllText((Join-Path $localOutput "$candidate-windows-x86_64-setup.exe"), 'independently rebuilt bytes')
    $fixture.failNotes = $false
    $fixture.main = 'f' * 40
    & $publishScript -Stage Publish
    Assert-True ((Find-MockAsset 'release-manifest.json').id -eq $pending) 'Repair replaced the published manifest.'
    Assert-True ($fixture.releases[1].name -ceq 'Nightly 0.2.2') 'Nightly title did not use the three-component display version.'
    Assert-True ($fixture.notes.StartsWith('Установщик Blazer Nightly 0.2.2 из ветки main.')) 'Nightly notes did not use the same display version.'
    Assert-True ($fixture.notes.Contains(('/compare/' + ('b' * 40) + '...' + ('c' * 40)))) 'Notes lost the previous Nightly baseline.'
    Assert-True (-not (Find-MockAsset 'updates.json')) 'Nightly retained the obsolete public manifest filename.'
    Assert-True ($fixture.assets.Count -eq 10) 'Expected the active and immediately previous package sets.'
    Assert-True ([bool](Find-MockAsset "$older-linux-x86_64.rpm")) 'A client cannot finish downloading its previous package.'

    (Find-MockAsset 'release-manifest.json.previous').updated_at = [datetimeoffset]::UtcNow.AddHours(-2).ToString('o')
    & $publishScript -Stage Publish
    Assert-True ($fixture.assets.Count -eq 5) 'Expired previous Nightly files were not pruned.'

    $fixture.events.Clear()
    Set-MockBuild 13 ('d' * 40) | Out-Null
    $fixture.workspaceVersion = '0.1'
    Expect-PublishFailure 'Nightly version must not decrease'
    Assert-True (-not ($fixture.events | Where-Object { $_ -notlike 'get *' })) 'A Nightly downgrade modified the release.'
    $fixture.workspaceVersion = '0.2'

    $fixture.events.Clear()
    Set-MockBuild 11 ('b' * 40) | Out-Null
    & $publishScript -Stage Publish
    Assert-True (-not ($fixture.events | Where-Object { $_ -notlike 'get *' })) 'An older run modified the release.'

    $next = Set-MockBuild 13 ('d' * 40)
    $fixture.advanceMain = $true
    & $publishScript -Stage Publish
    Assert-True ((Find-MockAsset 'release-manifest.json').id -eq $pending) 'A run published after main advanced.'
    $nextPending = (Find-MockAsset "release-manifest-$next.json.pending").id
    $fixture.advanceMain = $false
    $fixture.main = 'd' * 40
    & $publishScript -Stage Publish
    Assert-True ((Find-MockAsset 'release-manifest.json').id -eq $nextPending) 'An exact retry did not reuse the pending manifest.'

    $env:GITHUB_REF = 'refs/tags/v0.2'
    $stable = Set-MockBuild 14 ('e' * 40)
    [IO.File]::WriteAllText((Join-Path $localOutput "$stable-windows-x86_64-setup.exe"), 'setup does not match its manifest')
    Expect-PublishFailure 'manifest does not describe the verified package bytes'
    Assert-True (-not $fixture.releases.ContainsKey(3)) 'An inconsistent local package created a Stable draft.'
    Set-MockBuild 14 ('e' * 40) | Out-Null
    $fixture.releases[4] = [pscustomobject]@{ id = 4; draft = $false; prerelease = $false; tag_name = 'v0.3' }
    Expect-PublishFailure 'Stable version must increase'
    Assert-True (-not $fixture.releases.ContainsKey(3)) 'A Stable downgrade created a draft.'
    $fixture.releases.Remove(4)
    Expect-PublishFailure 'has no verified manifest'
    $baseline = @{
        schema = 3; channel = 'stable'; version = '0.1'; sequence = 8; commit = 'a' * 40
        packages = @{ android = @{ version_code = 1031 } }
    }
    $invalidBaseline = Add-MockAsset 'release-manifest.json' ([Text.Encoding]::UTF8.GetBytes(($baseline | ConvertTo-Json -Depth 4))) -ReleaseId 2
    Expect-PublishFailure 'Stable Android versionCode must increase'
    Assert-True (-not $fixture.releases.ContainsKey(3)) 'An invalid versionCode created a Stable draft.'
    $fixture.assets.Remove($invalidBaseline.id)
    $baseline.packages.android.version_code = 1017
    Add-MockAsset 'release-manifest.json' ([Text.Encoding]::UTF8.GetBytes(($baseline | ConvertTo-Json -Depth 4))) -ReleaseId 2 | Out-Null
    $fixture.corruptDraft = $true
    Expect-PublishFailure 'does not match the verified bytes'
    Assert-True $fixture.releases[3].draft 'A Stable draft with an incorrect digest was published.'
    $fixture.corruptDraft = $false
    $rpm = Find-MockAsset "$stable-linux-x86_64.rpm" 3
    $rpm.digest = 'sha256:' + (Get-FileHash (Join-Path $localOutput "$stable-linux-x86_64.rpm")).Hash.ToLowerInvariant()
    & $publishScript -Stage Publish
    Assert-True (-not $fixture.releases[3].draft -and [bool](Find-MockAsset 'release-manifest.json' 3)) 'Stable is missing the unified manifest.'
    & $publishScript -Stage Publish
    Assert-True (@($fixture.events | Where-Object { $_ -ceq 'publish stable' }).Count -eq 1) 'Exact Stable retry republished the release.'

    foreach ($id in @($fixture.assets.Keys)) {
        if ($fixture.owners[$id] -eq 1) { $fixture.assets.Remove($id) }
    }
    $fixture.releases.Remove(1)
    $env:GITHUB_REF = 'refs/heads/main'
    $first = Set-MockBuild 15 ('f' * 40)
    $firstRpm = Join-Path $localOutput "$first-linux-x86_64.rpm"
    $rpmBytes = [IO.File]::ReadAllBytes($firstRpm)
    [IO.File]::Delete($firstRpm)
    Expect-PublishFailure 'Cannot find path'
    Assert-True (-not $fixture.releases.ContainsKey(1)) 'An incomplete installer set initialized Nightly.'
    [IO.File]::WriteAllBytes($firstRpm, $rpmBytes)
    & $publishScript -Stage Publish
    Assert-True ($fixture.releases[1].prerelease -and $fixture.tagHead -ceq ('f' * 40)) 'Initial Nightly was not initialized.'
    Assert-True ($fixture.releases[1].name -ceq 'Nightly 0.2.5') 'Initial Nightly title used the wrong display version.'
    Assert-True (@($fixture.assets.Values | Where-Object { $fixture.owners[$_.id] -eq 1 }).Count -eq 5) 'The Nightly release did not contain exactly five assets.'
    Write-Host 'Release fixture passed.'
} finally {
    foreach ($name in $environmentNames) { [Environment]::SetEnvironmentVariable($name, $oldEnvironment[$name], 'Process') }
    if ([IO.Directory]::Exists($temp)) {
        $resolved = (Resolve-Path -LiteralPath $temp).ProviderPath
        if ($resolved -ceq $temp) { Remove-Item -LiteralPath $resolved -Recurse }
    }
}
