# Explicit development builds only. Capture the build script's actual version
# so a dirty workspace cannot be labelled with a distribution version.
function Build-WorkspaceBlazeCore {
    param([string]$Repository, [string[]]$Targets, [hashtable]$AndroidEnvironment)

    $source = Join-Path (Split-Path -Parent $Repository) 'BlazeCore'
    if (-not (Test-Path -LiteralPath (Join-Path $source 'Cargo.toml') -PathType Leaf)) {
        throw 'Workspace builds require the adjacent BlazeCore checkout.'
    }
    $toolchain = Get-WorkspaceBlazeCoreToolchain $source
    $output = Get-BlazeCoreCargoTargetDirectory $toolchain
    Assert-RustCacheHeadroom $output
    $start = [Diagnostics.ProcessStartInfo]::new('cargo')
    $start.WorkingDirectory = $source
    $start.UseShellExecute = $false
    $start.RedirectStandardOutput = $true
    $start.Environment['CARGO_TARGET_DIR'] = $output
    foreach ($key in 'BLAZECORE_DISTRIBUTION_VERSION','BLAZECORE_RELEASE_TAG','BLAZECORE_BUILD_REVISION',
        'BLAZER_ANDROID_NIGHTLY_STORE_PASSWORD','BLAZER_ANDROID_STABLE_STORE_PASSWORD') {
        [void]$start.Environment.Remove($key)
    }
    $arguments = @("+$toolchain",'build-local','--target-dir',$output,'--message-format=json-render-diagnostics')
    if ($AndroidEnvironment) {
        foreach ($variable in $AndroidEnvironment.GetEnumerator()) {
            $start.Environment[$variable.Key] = $variable.Value
        }
        # build-local enables incremental compilation for desktop iteration.
        # Keep the shared Android target cache, but not a second set of large
        # incremental work products for each ABI in a local APK build.
        $start.Environment['CARGO_INCREMENTAL'] = '0'
        $arguments += '--lib'
    } else {
        $arguments += @('--bin','blazecore')
    }
    foreach ($target in $Targets) { $arguments += @('--target',$target) }
    foreach ($argument in $arguments) { $start.ArgumentList.Add($argument) }
    $process = [Diagnostics.Process]::Start($start)
    $versions = [Collections.Generic.HashSet[string]]::new()
    try {
        while ($null -ne ($line = $process.StandardOutput.ReadLine())) {
            $event = ConvertFrom-Json -InputObject $line -AsHashtable
            if ($event.reason -ne 'build-script-executed') { continue }
            foreach ($pair in $event.env) {
                if ($pair[0] -ceq 'BLAZECORE_VERSION') { [void]$versions.Add($pair[1]) }
            }
        }
        $process.WaitForExit()
        if ($process.ExitCode -ne 0) { throw 'Workspace BlazeCore build failed.' }
    } finally { $process.Dispose() }
    $version = $versions | Select-Object -First 1
    if ($versions.Count -ne 1 -or $version -cnotmatch '^\d+\.\d+\.\d+\+g[0-9a-f]{12}(\.dirty)?$') {
        throw 'Expected one workspace BlazeCore version from Cargo.'
    }
    [pscustomobject]@{ OutputDirectory = $output; SourceDirectory = $source; Version = $version }
}

function Invoke-BlazeCoreGit {
    param([string[]]$Arguments)

    & git @Arguments | Write-Host
    if ($LASTEXITCODE -ne 0) { throw "BlazeCore Git step failed: $($Arguments[0])." }
}

function Get-BlazeCoreSource {
    param([string]$Repository, [string]$Work, [Collections.IDictionary]$ReleasePin)

    $revision = $ReleasePin['commit']
    $source = Join-Path $Work 'blazecore-source'
    if (-not (Test-Path -LiteralPath $source)) {
        Invoke-BlazeCoreGit @('init', '--quiet', $source)
    }
    $top = & git -C $source rev-parse --show-toplevel
    if ($LASTEXITCODE -ne 0 -or [IO.Path]::GetFullPath($top) -ine $source) {
        throw 'BlazeCore source cache must be a separate Git checkout.'
    }
    $changes = & git --no-optional-locks -C $source status --porcelain --untracked-files=all
    if ($LASTEXITCODE -ne 0 -or $changes) { throw 'BlazeCore source cache must be clean.' }

    $head = & git -C $source rev-parse --verify --quiet HEAD
    if ($LASTEXITCODE -eq 0 -and $head -ceq $revision) { return $source }

    $available = & git -C $source rev-parse --verify --quiet "${revision}^{commit}"
    if ($LASTEXITCODE -ne 0 -or $available -cne $revision) {
        $sibling = Join-Path (Split-Path -Parent $Repository) 'BlazeCore'
        $localRevision = if (Test-Path -LiteralPath (Join-Path $sibling '.git')) {
            & git -C $sibling rev-parse --verify --quiet "${revision}^{commit}"
        }
        $remote = if ($localRevision -ceq $revision) { $sibling } else { 'https://github.com/KobaProduction/BlazeCore.git' }
        Invoke-BlazeCoreGit @('-C', $source, 'fetch', '--depth=1', '--no-tags', $remote, $revision)
    }
    Invoke-BlazeCoreGit @('-C', $source, 'checkout', '--quiet', '--detach', $revision)
    $head = & git -C $source rev-parse HEAD
    if ($LASTEXITCODE -ne 0 -or $head -cne $revision) { throw 'BlazeCore checkout does not match the pinned source revision.' }
    $source
}
