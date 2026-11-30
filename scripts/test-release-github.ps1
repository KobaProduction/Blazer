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
    param([string]$Name)
    $fixture.assets.Values | Where-Object name -CEQ $Name | Select-Object -First 1
}

function Set-MockBuild {
    param([int]$Sequence, [string]$Commit, [switch]$Published)
    $fixture.sequence = $Sequence
    $fixture.head = $Commit
    $fixture.main = $Commit
    $nightly = $env:GITHUB_REF -ceq 'refs/heads/main'
    $prefix = if ($nightly) { "Blazer-nightly-$($Commit.Substring(0,12))-$Sequence" } else {
        "Blazer-$($env:GITHUB_REF.Substring(11))"
    }
    $targets = [ordered]@{ 'windows-x86_64' = '-setup.exe'; 'linux-x86_64' = '.bin'; android = '.apk' }
    foreach ($target in $targets.Keys) {
        $stem = "$prefix-$target"
        $packagePath = Join-Path $localOutput ($stem + $targets[$target])
        [IO.File]::WriteAllText($packagePath, "$target-$Commit")
        $metadata = [ordered]@{
            schema = 2
            version = '0.2'
            channel = if ($nightly) { 'nightly' } else { 'stable' }
            sequence = $Sequence
            commit = $Commit
            platform = $target
            package = @{
                name = Split-Path -Leaf $packagePath
                size = (Get-Item $packagePath).Length
                sha256 = (Get-FileHash $packagePath).Hash.ToLowerInvariant()
            }
        }
        if ($target -ceq 'android') { $metadata['version_code'] = 1000 + 2 * $Sequence + [int](-not $nightly) }
        $metadataFile = Join-Path $localOutput "$stem-update.json"
        [IO.File]::WriteAllText($metadataFile, ($metadata | ConvertTo-Json -Depth 3 -Compress))
        if ($Published) {
            Add-MockAsset (Split-Path -Leaf $packagePath) ([IO.File]::ReadAllBytes($packagePath)) | Out-Null
            Add-MockAsset "$stem-update.json" ([IO.File]::ReadAllBytes($metadataFile)) | Out-Null
        }
    }
    $archive = "$prefix-windows-x86_64.zip"
    $archiveFile = Join-Path $localOutput $archive
    [IO.File]::WriteAllText($archiveFile, "archive-$Commit")
    if ($Published) { Add-MockAsset $archive ([IO.File]::ReadAllBytes($archiveFile)) | Out-Null }
    if ($nightly) {
        $core = "$prefix-linux-x86_64-blazecore.tar.gz"
        $coreFile = Join-Path $localOutput $core
        [IO.File]::WriteAllText($coreFile, "linux-core-$Commit")
        if ($Published) { Add-MockAsset $core ([IO.File]::ReadAllBytes($coreFile)) | Out-Null }
    }
    "$prefix-windows-x86_64"
}


function git {
    $global:LASTEXITCODE = 0
    switch ($args[2]) {
        'rev-parse' { $fixture.head }
        'rev-list' { [string]$fixture.sequence }
        'status' { }
        'tag' { 'v0.2' }
        'log' { "- fixture change $($args[-1])" }
        default { throw "Unexpected git command: $args" }
    }
}

function cargo {
    $global:LASTEXITCODE = 0
    '{"packages":[{"name":"blazer","version":"0.2.0"}]}'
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
            Assert-True ($asset.name -ceq "$name.pending") 'Renamed bytes from an unexpected source.'
            Assert-True (-not (Find-MockAsset $name)) 'Tried to replace already committed bytes.'
            Assert-True ($fixture.events.Contains("get $($asset.name)")) 'Committed an unverified manifest.'
            $prefix = $name -creplace '-(windows-x86_64|linux-x86_64|android)-update\.json$', ''
            foreach ($suffix in '-windows-x86_64-setup.exe', '-windows-x86_64.zip', '-linux-x86_64.bin', '-android.apk',
                '-linux-x86_64-blazecore.tar.gz', '-windows-x86_64-update.json.pending',
                '-linux-x86_64-update.json.pending', '-android-update.json.pending') {
                Assert-True ($fixture.events.Contains("get $prefix$suffix")) "Committed before public GET of $suffix."
            }
            if ($fixture.failRename -ceq $name) { throw 'Simulated interrupted manifest rename.' }
            $asset.name = $name
            $asset.updated_at = [datetimeoffset]::UtcNow.ToString('o')
            $asset.browser_download_url = $asset.browser_download_url.Replace('.pending', '')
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
            return
        }
        '^release create nightly ' {
            Assert-True ($command.Contains('--prerelease --latest=false')) 'Nightly initialization would change Latest.'
            $fixture.releases[1] = [pscustomobject]@{ id = 1; tag_name = 'nightly'; draft = $false; prerelease = $true }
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
                $archive = $fixture.assets.Values | Where-Object { $fixture.owners[$_.id] -eq 3 -and $_.name.EndsWith('.zip') }
                $archive.digest = 'sha256:' + ('0' * 64)
            }
            $fixture.releases[3] | ConvertTo-Json -Compress
            return
        }
        '^api --method PATCH repos/.*/releases/3 -F draft=false ' {
            $stableAssets = @($fixture.assets.Values | Where-Object { $fixture.owners[$_.id] -eq 3 })
            Assert-True ($stableAssets.Count -eq 7) 'Incomplete Stable draft became visible.'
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
        Assert-True (-not (Find-MockAsset $name)) 'Asset upload would overwrite an existing name.'
        $releaseId = [int]$Uri.Segments[-2].TrimEnd('/')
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
    $asset = Find-MockAsset $name
    Assert-True ($asset -and $asset.state -ceq 'uploaded') "Public asset unavailable: $name"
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
            1 = [pscustomobject]@{ id = 1; draft = $false; prerelease = $true; immutable = $false; tag_name = 'nightly' }
            2 = [pscustomobject]@{ id = 2; draft = $false; prerelease = $false; tag_name = 'v0.1' }
        }
        assets = @{}
        owners = @{}
        events = [Collections.Generic.List[string]]::new()
        failUploads = 0
        failName = ''
        failNotes = $false
        failRename = ''
        advanceMain = $false
        corruptDraft = $false
        oldManifest = ''
        tagHead = ''
        notes = ''
    }

    $retired = Set-MockBuild 10 ('a' * 40) -Published
    $older = Set-MockBuild 11 ('b' * 40) -Published
    $fixture.oldManifest = "$older-update.json"
    $candidate = Set-MockBuild 12 ('c' * 40)
    $candidatePrefix = $candidate -creplace '-windows-x86_64$', ''
    $fixture.failName = "$candidatePrefix-android.apk"
    $fixture.failUploads = 2
    Expect-PublishFailure 'HTTP 502'
    Assert-True ([bool](Find-MockAsset "$older-setup.exe")) 'Failed candidate removed the active setup.'
    Assert-True (-not (Find-MockAsset "$candidate-update.json")) 'Failed candidate became visible.'
    $setupId = (Find-MockAsset "$candidate-setup.exe").id

    $fixture.failRename = "$candidatePrefix-linux-x86_64-update.json"
    Expect-PublishFailure 'Simulated interrupted manifest rename'
    Assert-True ([bool](Find-MockAsset "$candidate-update.json")) 'Expected the first platform handoff to commit.'
    Assert-True (-not (Find-MockAsset "$candidatePrefix-android-update.json")) 'Interrupted handoff committed the remaining manifest.'
    Assert-True ([bool](Find-MockAsset "$older-setup.exe")) 'Interrupted handoff removed the previous setup.'
    Assert-True (-not $fixture.tagHead) 'Interrupted handoff moved the Nightly tag.'
    $fixture.failRename = ''
    $fixture.failNotes = $true
    Expect-PublishFailure 'Simulated interrupted notes update'
    Assert-True ((Find-MockAsset "$candidate-setup.exe").id -eq $setupId) 'The identical retry replaced a verified asset.'
    $manifestId = (Find-MockAsset "$candidate-update.json").id

    [IO.File]::WriteAllText((Join-Path $localOutput "$candidate-setup.exe"), 'independently rebuilt bytes')
    [IO.File]::WriteAllText((Join-Path $localOutput "$candidate.zip"), 'independently rebuilt ZIP')
    $fixture.failNotes = $false
    $fixture.main = 'f' * 40
    & $publishScript -Stage Publish
    Assert-True ((Find-MockAsset "$candidate-update.json").id -eq $manifestId) 'Repair replaced the committed manifest.'
    Assert-True ($fixture.notes.Contains(('/compare/' + ('b' * 40) + '...' + ('c' * 40)))) 'Notes lost the previous Nightly baseline.'
    foreach ($suffix in '-setup.exe', '-update.json', '.zip') {
        Assert-True ([bool](Find-MockAsset "$older$suffix")) "The predecessor lost $suffix."
        Assert-True (-not (Find-MockAsset "$retired$suffix")) "The expired package still has $suffix."
    }
    $olderPrefix = $older -creplace '-windows-x86_64$', ''
    $retiredPrefix = $retired -creplace '-windows-x86_64$', ''
    foreach ($suffix in '-linux-x86_64.bin', '-linux-x86_64-update.json', '-android.apk', '-android-update.json') {
        Assert-True ([bool](Find-MockAsset "$olderPrefix$suffix")) "The predecessor lost $suffix."
        Assert-True (-not (Find-MockAsset "$retiredPrefix$suffix")) "The expired package still has $suffix."
    }

    $fixture.events.Clear()
    Set-MockBuild 11 ('b' * 40) | Out-Null
    & $publishScript -Stage Publish
    Assert-True ($fixture.events.Count -eq 0) 'An older run modified the release.'

    $next = Set-MockBuild 13 ('d' * 40)
    $fixture.advanceMain = $true
    & $publishScript -Stage Publish
    Assert-True (-not (Find-MockAsset "$next-update.json")) 'A run published after main advanced.'
    Assert-True ([bool](Find-MockAsset "$next-update.json.pending")) 'Expected the staged manifest to remain resumable.'
    $pendingId = (Find-MockAsset "$next-update.json.pending").id
    $nextSetup = (Find-MockAsset "$next-setup.exe").id
    $fixture.advanceMain = $false
    $fixture.main = 'd' * 40
    $nextSetupPath = Join-Path $localOutput "$next-setup.exe"
    $nextManifestPath = Join-Path $localOutput "$next-update.json"
    $originalSetup = [IO.File]::ReadAllBytes($nextSetupPath)
    $originalManifest = [IO.File]::ReadAllBytes($nextManifestPath)
    [IO.File]::WriteAllText($nextSetupPath, 'conflicting setup bytes')
    $newMetadata = Get-Content -LiteralPath $nextManifestPath -Raw | ConvertFrom-Json -AsHashtable
    $newMetadata.package.size = (Get-Item -LiteralPath $nextSetupPath).Length
    $newMetadata.package.sha256 = (Get-FileHash -LiteralPath $nextSetupPath).Hash.ToLowerInvariant()
    [IO.File]::WriteAllText($nextManifestPath, ($newMetadata | ConvertTo-Json -Depth 3 -Compress))
    Expect-PublishFailure 'does not match the verified bytes'
    Assert-True ((Find-MockAsset "$next-setup.exe").id -eq $nextSetup) 'Conflicting bytes replaced a staged setup.'
    [IO.File]::WriteAllBytes($nextSetupPath, $originalSetup)
    [IO.File]::WriteAllBytes($nextManifestPath, $originalManifest)
    & $publishScript -Stage Publish
    Assert-True ((Find-MockAsset "$next-update.json").id -eq $pendingId) 'An exact staged retry did not reuse the pending manifest.'

    $env:GITHUB_REF = 'refs/tags/v0.2'
    $stable = Set-MockBuild 14 ('e' * 40)
    [IO.File]::WriteAllText((Join-Path $localOutput "$stable-setup.exe"), 'setup does not match its manifest')
    Expect-PublishFailure 'manifest does not describe the verified package bytes'
    Assert-True (-not $fixture.releases.ContainsKey(3)) 'An inconsistent local package created a Stable draft.'
    Set-MockBuild 14 ('e' * 40) | Out-Null
    $fixture.corruptDraft = $true
    Expect-PublishFailure 'does not match the verified bytes'
    Assert-True $fixture.releases[3].draft 'A Stable draft with an incorrect digest was published.'
    $fixture.corruptDraft = $false
    $archive = Find-MockAsset "$stable.zip"
    $archive.digest = 'sha256:' + (Get-FileHash (Join-Path $localOutput "$stable.zip")).Hash.ToLowerInvariant()
    & $publishScript -Stage Publish
    Assert-True (-not $fixture.releases[3].draft) 'The verified Stable draft stayed private.'
    & $publishScript -Stage Publish
    Assert-True (@($fixture.events | Where-Object { $_ -ceq 'publish stable' }).Count -eq 1) 'Exact Stable retry republished the release.'

    foreach ($id in @($fixture.assets.Keys)) {
        if ($fixture.owners[$id] -eq 1) { $fixture.assets.Remove($id) }
    }
    $fixture.releases.Remove(1)
    $env:GITHUB_REF = 'refs/heads/main'
    $first = Set-MockBuild 15 ('f' * 40)
    $firstLinux = Join-Path $localOutput (($first -creplace '-windows-x86_64$', '') + '-linux-x86_64.bin')
    $linuxBytes = [IO.File]::ReadAllBytes($firstLinux)
    [IO.File]::Delete($firstLinux)
    Expect-PublishFailure 'Cannot find path'
    Assert-True (-not $fixture.releases.ContainsKey(1)) 'A Windows-only build initialized Nightly.'
    [IO.File]::WriteAllBytes($firstLinux, $linuxBytes)
    $androidManifest = Join-Path $localOutput (($first -creplace '-windows-x86_64$', '') + '-android-update.json')
    $valid = Get-Content -LiteralPath $androidManifest -Raw
    [IO.File]::WriteAllText($androidManifest, ($valid -creplace '"version_code":(\d+)', '"version_code":"$1"'))
    Expect-PublishFailure 'Invalid Android versionCode'
    Assert-True (-not $fixture.releases.ContainsKey(1)) 'An invalid manifest initialized Nightly.'
    [IO.File]::WriteAllText($androidManifest, $valid)
    & $publishScript -Stage Publish
    Assert-True ($fixture.releases[1].prerelease -and $fixture.tagHead -ceq ('f' * 40)) 'Initial rolling Nightly was not initialized.'
    Assert-True (@($fixture.assets.Values | Where-Object { $fixture.owners[$_.id] -eq 1 }).Count -eq 8) 'Initial Nightly did not contain all three targets and both core assets.'
    Write-Host 'Release fixture passed.'
} finally {
    foreach ($name in $environmentNames) { [Environment]::SetEnvironmentVariable($name, $oldEnvironment[$name], 'Process') }
    if ([IO.Directory]::Exists($temp)) {
        $resolved = (Resolve-Path -LiteralPath $temp).ProviderPath
        if ($resolved -ceq $temp) { Remove-Item -LiteralPath $resolved -Recurse }
    }
}
