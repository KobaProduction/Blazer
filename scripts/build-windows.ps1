#Requires -Version 7.0
param(
    [ValidateSet('Debug', 'Release')]
    [string]$Configuration = 'Debug',
    [string]$OutputDirectory,
    [switch]$WorkspaceCore,
    [string]$BlazeCorePath,
    [string]$BlazeCoreLicensePath,
    [switch]$StableInstaller,
    [switch]$Installer,
    [switch]$DevelopmentInstaller,
    [string]$NsisCompiler,
    [string]$WintunPath
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
. (Join-Path $PSScriptRoot 'release-version.ps1')
. (Join-Path $PSScriptRoot 'installer/toolchain.ps1')
. (Join-Path $PSScriptRoot 'blazecore-release-input.ps1')
. (Join-Path $PSScriptRoot 'cargo-cache.ps1')
. (Join-Path $PSScriptRoot 'blazecore-source.ps1')
$buildInstaller = $Installer -or $StableInstaller -or $DevelopmentInstaller
if ($WorkspaceCore -and ($Configuration -ne 'Debug' -or $buildInstaller -or $BlazeCorePath -or $BlazeCoreLicensePath)) {
    throw 'WorkspaceCore requires a debug client without an installer or external engine paths.'
}
$installerChannel = if ($StableInstaller) { 'stable' } else { 'nightly' }
if ($buildInstaller -and $Configuration -ne 'Release') { throw 'Installer/release packaging requires -Configuration Release.' }
if ($DevelopmentInstaller -and ($Installer -or $StableInstaller)) {
    throw 'DevelopmentInstaller is a separate compile-check mode and cannot publish release artifacts.'
}

function Assert-PackageDirectory {
    param([string]$Directory)

    if (Test-Path -LiteralPath $Directory) {
        $item = Get-Item -LiteralPath $Directory -Force
        if (-not $item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw "The package path must be a regular directory: '$Directory'."
        }
    }
}

function Assert-PackageFileReplaceable {
    param([string]$Path)

    if (-not (Test-Path -LiteralPath $Path)) { return }
    $item = Get-Item -LiteralPath $Path -Force
    if ($item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw "The package file must be a regular file: '$Path'."
    }
    try {
        [IO.File]::Open($Path, [IO.FileMode]::Open, [IO.FileAccess]::ReadWrite, [IO.FileShare]::None).Dispose()
    } catch {
        throw "Cannot replace '$Path'. Close Blazer or any process using the package, then retry. $($_.Exception.Message)"
    }
}

function Publish-Package {
    param([string]$Name, [string]$Directory, [hashtable[]]$Files)

    Assert-PackageDirectory $Directory
    [IO.Directory]::CreateDirectory($output) | Out-Null
    $artifacts = foreach ($file in $Files) {
        $destination = Join-Path $Directory $file.Name
        $parent = Split-Path -Parent $destination
        Assert-PackageDirectory $parent
        $temporaryName = $file['TemporaryName'] ?? $file.Name
        [pscustomobject]@{
            Source = $file.Source
            ExpectedSha256 = $file['ExpectedSha256']
            Parent = $parent
            Destination = $destination
            Temporary = Join-Path $output ".blazer-$Name-$temporaryName.tmp"
        }
    }
    try {
        $staged = foreach ($artifact in $artifacts) {
            [IO.File]::Delete($artifact.Temporary)
            if ($artifact.ExpectedSha256 -and
                (Test-Path -LiteralPath $artifact.Destination -PathType Leaf) -and
                -not ((Get-Item -LiteralPath $artifact.Destination -Force).Attributes -band [IO.FileAttributes]::ReparsePoint) -and
                (Get-FileHash -Algorithm SHA256 -LiteralPath $artifact.Destination).Hash -eq $artifact.ExpectedSha256) {
                continue
            }
            Assert-PackageFileReplaceable $artifact.Destination
            [IO.File]::Copy($artifact.Source, $artifact.Temporary)
            if ($artifact.ExpectedSha256 -and
                (Get-FileHash -Algorithm SHA256 -LiteralPath $artifact.Temporary).Hash -ne $artifact.ExpectedSha256) {
                throw "SHA-256 does not match the approved digest for '$($artifact.Destination)'."
            }
            $artifact
        }
        foreach ($artifact in $staged) {
            [IO.Directory]::CreateDirectory($artifact.Parent) | Out-Null
            [IO.File]::Move($artifact.Temporary, $artifact.Destination, $true)
        }
    } finally {
        foreach ($artifact in $artifacts) {
            [IO.File]::Delete($artifact.Temporary)
        }
    }
}

function Get-EngineNoticeFiles {
    param([string]$EngineLicense)

    $source = Split-Path -Parent $EngineLicense
    $notice = Join-Path $source 'THIRD_PARTY_NOTICES.md'
    if (Test-Path -LiteralPath $notice -PathType Leaf) {
        @{ Name = 'THIRD_PARTY_NOTICES.md'; Source = $notice }
    }

    $licenses = Join-Path $source 'licenses'
    if (-not (Test-Path -LiteralPath $licenses -PathType Container)) { return }
    Assert-PackageDirectory $licenses
    $index = 0
    foreach ($license in (Get-ChildItem -LiteralPath $licenses -Force | Sort-Object Name)) {
        if ($license.PSIsContainer -or ($license.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw "Expected a regular file in the BlazeCore license bundle: '$($license.FullName)'."
        }
        $index++
        @{
            Name = "licenses/$($license.Name)"
            Source = $license.FullName
            TemporaryName = "license-bundle-$index"
        }
    }
}

function Get-ApprovedSha256 {
    param([string]$Source, [string]$Constant)

    $content = Get-Content -Raw -LiteralPath $Source
    $digest = [regex]::Match($content, ('pub const ' + $Constant + ':\s*&str\s*=\s*"([A-Fa-f0-9]{64})"'))
    if (-not $digest.Success) { throw "Could not read $Constant from '$Source'." }
    $digest.Groups[1].Value
}

function Update-BlazerShellIcon {
    param([string]$Executable)

    if (-not ('BlazerPackageShell' -as [type])) {
        Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;

public static class BlazerPackageShell {
    [DllImport("shell32.dll", CharSet = CharSet.Unicode, ExactSpelling = true)]
    private static extern void SHChangeNotify(int eventId, uint flags, string path, IntPtr unused);

    public static void NotifyExecutableUpdated(string path) {
        const int SHCNE_UPDATEITEM = 0x2000;
        const uint SHCNF_PATHW = 0x0005;
        const uint SHCNF_FLUSH = 0x1000;
        SHChangeNotify(SHCNE_UPDATEITEM, SHCNF_PATHW | SHCNF_FLUSH, path, IntPtr.Zero);
    }
}
'@
    }
    [BlazerPackageShell]::NotifyExecutableUpdated($Executable)
}

function Build-Package {
    $previousVersion = $env:BLAZER_RELEASE_VERSION
    $previousUserAgent = $env:BLAZER_RELEASE_USER_AGENT
    $previousNightly = $env:BLAZER_NIGHTLY_BUILD
    $previousCommit = $env:BLAZER_RELEASE_COMMIT
    $previousSequence = $env:BLAZER_RELEASE_SEQUENCE
    $previousRevision = $env:BLAZER_NIGHTLY_REVISION
    $previousEngineHash = $env:BLAZER_WINDOWS_CORE_SHA256
    $previousEngineVersion = $env:BLAZER_WINDOWS_CORE_VERSION
    try {
        $env:BLAZER_RELEASE_VERSION = $releaseVersion
        $env:BLAZER_RELEASE_USER_AGENT = if ($releaseVersion) { "Blazer/$releaseVersion" } else { $null }
        $env:BLAZER_NIGHTLY_BUILD = if ($buildInstaller -and $installerChannel -eq 'nightly') { '1' } else { $null }
        $env:BLAZER_RELEASE_COMMIT = $releaseCommit
        $env:BLAZER_RELEASE_SEQUENCE = if ($releaseSequence) { $releaseSequence.ToString([Globalization.CultureInfo]::InvariantCulture) } else { $null }
        $env:BLAZER_NIGHTLY_REVISION = if ($releaseRevision) { [string]$releaseRevision } else { $null }
        $env:BLAZER_WINDOWS_CORE_SHA256 = if ($enginePin) { $enginePin['executable_sha256'] } else { $null }
        $env:BLAZER_WINDOWS_CORE_VERSION = if ($enginePin) { $enginePin['version'] } else { $null }
        & cargo build --locked --target $target --target-dir $targetDirectory -p blazer --bin blazer @profileArguments
        if ($LASTEXITCODE -ne 0) { throw "Cargo build failed for Blazer (exit $LASTEXITCODE)." }
    } finally {
        $env:BLAZER_RELEASE_VERSION = $previousVersion
        $env:BLAZER_RELEASE_USER_AGENT = $previousUserAgent
        $env:BLAZER_NIGHTLY_BUILD = $previousNightly
        $env:BLAZER_RELEASE_COMMIT = $previousCommit
        $env:BLAZER_RELEASE_SEQUENCE = $previousSequence
        $env:BLAZER_NIGHTLY_REVISION = $previousRevision
        $env:BLAZER_WINDOWS_CORE_SHA256 = $previousEngineHash
        $env:BLAZER_WINDOWS_CORE_VERSION = $previousEngineVersion
    }

    $directory = Join-Path $output 'client'
    $files = @(
        @{ Name = 'LICENSE'; Source = Join-Path $repo 'LICENSE' }
        @{ Name = 'LICENSE-NOTO-EMOJI'; Source = Join-Path $repo 'src/presentation/client-ui/assets/LICENSE-NOTO-EMOJI.txt' }
        @{ Name = 'LICENSE-BLAZECORE'; Source = $BlazeCoreLicensePath }
        @{ Name = 'blazecore.exe'; Source = $BlazeCorePath; ExpectedSha256 = $engineSha256 }
    )
    $files += @(Get-EngineNoticeFiles $BlazeCoreLicensePath)
    if ($buildInstaller) {
        $driverDigest = (Get-BlazerInstallerInputs).wintun.sha256
        $driver = Resolve-PackageWintun $driverDigest
        $files += @{ Name = 'wintun.dll'; Source = $driver; ExpectedSha256 = $driverDigest }
    }
    $executable = Join-Path $directory 'blazer.exe'
    Assert-PackageDirectory $directory
    Assert-PackageFileReplaceable $executable
    $appSource = Join-Path $buildDirectory 'blazer.exe'
    $app = @{
        Name = 'blazer.exe'
        Source = $appSource
        ExpectedSha256 = (Get-FileHash -Algorithm SHA256 -LiteralPath $appSource).Hash
    }
    # For an existing package, replace the executable first so a late launch blocks publication.
    # A fresh package becomes launchable only after its companion files are installed.
    $files = if ([IO.File]::Exists($executable)) { @($app) + $files } else { $files + @($app) }
    if ($buildInstaller) {
        $versionInfo = (Get-Item -LiteralPath $app.Source).VersionInfo.ProductVersion
        if ($versionInfo -cne $releaseVersion) { throw 'The Windows executable version does not match the installer version.' }
    }
    Publish-Package 'client' $directory $files
    if ($Configuration -eq 'Debug') { Update-BlazerShellIcon $executable }
    Write-Output $executable
    if ($buildInstaller) {
        $installerOptions = @{
            PackageDirectory = $directory; OutputDirectory = $output
            Version = $releaseVersion; Channel = $installerChannel
            Commit = $releaseCommit; Sequence = $releaseSequence; Files = $files
        }
        if ($NsisCompiler) { $installerOptions.NsisCompiler = $NsisCompiler }
        if ($releaseRevision) { $installerOptions.Revision = $releaseRevision }
        if ($DevelopmentInstaller) { $installerOptions.Development = $true }
        & (Join-Path $PSScriptRoot 'installer/build-setup.ps1') @installerOptions
    }
}

function Resolve-PackageWintun {
    param([string]$Digest)
    $driver = $WintunPath
    if (-not $driver) {
        $candidate = Join-Path $output 'client/wintun.dll'
        if ((Test-Path -LiteralPath $candidate -PathType Leaf) -and
            (Get-FileHash -LiteralPath $candidate -Algorithm SHA256).Hash -ieq $Digest) {
            $driver = $candidate
        }
    }
    Get-BlazerWintunDriver -Driver $driver -CacheDirectory (Join-Path $repo 'target/windows-inputs')
}

function Get-PackageBuildIdentity {
    $commit = git -C $repo rev-parse HEAD
    $count = git -C $repo rev-list --first-parent --count HEAD
    if ($LASTEXITCODE -ne 0 -or $commit -cnotmatch '^[a-f0-9]{40}$' -or
        $count -cnotmatch '^[1-9][0-9]*$' -or [long]$count -gt [int]::MaxValue) {
        throw 'Could not resolve the immutable Git build identity.'
    }
    if (($env:BLAZER_RELEASE_COMMIT -and $env:BLAZER_RELEASE_COMMIT -cne $commit) -or
        ($env:BLAZER_RELEASE_SEQUENCE -and $env:BLAZER_RELEASE_SEQUENCE -cne $count)) {
        throw 'Configured build identity differs from the checked-out source.'
    }
    if (-not $DevelopmentInstaller) {
        $changes = git -C $repo status --porcelain --untracked-files=normal
        if ($LASTEXITCODE -ne 0 -or $changes) {
            throw 'An immutable installer requires a clean checkout. Use DevelopmentInstaller only for a non-installable compile check.'
        }
    }
    @{ Commit = $commit; Sequence = [int]$count }
}

$repo = Split-Path -Parent $PSScriptRoot
$releaseVersion = if ($StableInstaller) { Get-ReleaseVersion $repo }
    elseif ($Installer -or $DevelopmentInstaller) { Get-WorkspaceAppVersion $repo 'blazer' }
    else { $null }
$identity = if ($buildInstaller) { Get-PackageBuildIdentity } else { $null }
$releaseCommit = if ($identity) { $identity.Commit } else { $null }
$releaseSequence = if ($identity) { $identity.Sequence } else { $null }
$releaseRevision = if ($Installer) { Get-NightlyRevision $repo $releaseVersion }
$target = 'x86_64-pc-windows-msvc'
$targetDirectory = Get-BlazerCargoTargetDirectory $repo
Assert-RustCacheHeadroom $targetDirectory
$targetPlatformDirectory = Join-Path $targetDirectory $target
$buildDirectory = Join-Path $targetPlatformDirectory $Configuration.ToLowerInvariant()
$profileArguments = @('--features', 'demo')
if ($Configuration -eq 'Release') { $profileArguments = @('--release') }
$workingDirectory = (Get-Location).ProviderPath
if (-not $OutputDirectory) { $OutputDirectory = Join-Path $repo 'dist/windows' }
$output = [IO.Path]::GetFullPath($OutputDirectory, $workingDirectory)

function Resolve-EnginePackage {
    $neighbor = Split-Path -Parent $repo
    $engineSource = Join-Path $repo 'src/infrastructure/client_engine'
    $engineSha256 = if ($enginePin) { $enginePin['executable_sha256'] }
        else { Get-ApprovedSha256 (Join-Path $engineSource 'mod.rs') 'APPROVED_ENGINE_SHA256' }
    if (-not $BlazeCorePath) {
        $candidates = @(
            (Join-Path $neighbor "BlazeCore/downstream/artifacts/$target/release/blazecore.exe")
            (Join-Path $neighbor "BlazeCore/target/$target/debug/blazecore.exe")
            (Join-Path $targetPlatformDirectory 'release/blazecore.exe')
            (Join-Path $repo "target/$target/release/blazecore.exe")
        )
        $BlazeCorePath = $candidates | Where-Object {
            (Test-Path -LiteralPath $_ -PathType Leaf) -and
                (Get-FileHash -Algorithm SHA256 -LiteralPath $_).Hash -eq $engineSha256
        } | Select-Object -First 1
        if (-not $BlazeCorePath) {
            throw 'No SHA-256-pinned BlazeCore executable was found. Supply it with -BlazeCorePath.'
        }
    }
    $BlazeCorePath = [IO.Path]::GetFullPath($BlazeCorePath, $workingDirectory)
    if (-not (Test-Path -LiteralPath $BlazeCorePath -PathType Leaf)) {
        throw "Approved BlazeCore executable is missing at '$BlazeCorePath'. Supply it with -BlazeCorePath."
    }
    if ((Get-FileHash -Algorithm SHA256 -LiteralPath $BlazeCorePath).Hash -ne $engineSha256) {
        throw "BlazeCore SHA-256 does not match APPROVED_ENGINE_SHA256: '$BlazeCorePath'."
    }

    if (-not $BlazeCoreLicensePath) {
        $candidates = @(
            (Join-Path (Split-Path -Parent $BlazeCorePath) 'LICENSE')
            (Join-Path $neighbor 'BlazeCore/LICENSE')
            (Join-Path $repo 'dist/windows/client/LICENSE-BLAZECORE')
        )
        $BlazeCoreLicensePath = $candidates | Where-Object {
            Test-Path -LiteralPath $_ -PathType Leaf
        } | Select-Object -First 1
        if (-not $BlazeCoreLicensePath) {
            throw 'BlazeCore LICENSE is missing. Supply it with -BlazeCoreLicensePath.'
        }
    }
    $BlazeCoreLicensePath = [IO.Path]::GetFullPath($BlazeCoreLicensePath, $workingDirectory)
    if (-not (Test-Path -LiteralPath $BlazeCoreLicensePath -PathType Leaf)) {
        throw "BlazeCore LICENSE is missing at '$BlazeCoreLicensePath'. Supply it with -BlazeCoreLicensePath."
    }
    @{ Engine = $BlazeCorePath; License = $BlazeCoreLicensePath; EngineHash = $engineSha256 }
}

$enginePin = if ($WorkspaceCore) {
    $core = Build-WorkspaceBlazeCore $repo @($target)
    $BlazeCorePath = Join-Path $core.OutputDirectory "$target/debug/blazecore.exe"
    $BlazeCoreLicensePath = Join-Path $core.SourceDirectory 'LICENSE'
    @{ version = $core.Version; executable_sha256 = (Get-FileHash -LiteralPath $BlazeCorePath -Algorithm SHA256).Hash.ToLowerInvariant() }
} elseif ($Installer -or $StableInstaller -or (-not $BlazeCorePath -and -not $BlazeCoreLicensePath)) {
    Get-BlazeCorePin $installerChannel
}
$releaseBundle = $null
$mutex = [Threading.Mutex]::new($false, 'Local\Blazer.WindowsPackage')
$locked = $false
try {
    try {
        $locked = $mutex.WaitOne(0)
    } catch [Threading.AbandonedMutexException] {
        $locked = $true
    }
    if (-not $locked) { throw 'Another Blazer Windows package build is running. Retry after it finishes.' }

    if ($enginePin -and -not $WorkspaceCore) {
        if ($BlazeCorePath -or $BlazeCoreLicensePath) {
            throw 'Public Windows builds use only the pinned BlazeCore release and its bundled notices.'
        }
        $releaseBundle = Get-BlazeCoreBundle $enginePin (Join-Path $repo 'target/blazecore-releases')
        $BlazeCorePath = $releaseBundle.Engine
        $BlazeCoreLicensePath = $releaseBundle.License
    }
    $enginePackage = Resolve-EnginePackage
    $BlazeCorePath = $enginePackage.Engine
    $BlazeCoreLicensePath = $enginePackage.License
    $engineSha256 = $enginePackage.EngineHash

    $directory = Join-Path $output 'client'
    Assert-PackageDirectory $directory
    Assert-PackageFileReplaceable (Join-Path $directory 'blazer.exe')

    Push-Location -LiteralPath $repo
    try {
        Build-Package
    } finally {
        Pop-Location
    }
} finally {
    if ($locked) { $mutex.ReleaseMutex() }
    $mutex.Dispose()
    if ($releaseBundle) {
        $resolved = (Resolve-Path -LiteralPath $releaseBundle.Directory).ProviderPath
        $cache = [IO.Path]::GetFullPath((Join-Path $repo 'target/blazecore-releases'))
        if ($resolved -ceq $releaseBundle.Directory -and
            (Split-Path -Parent (Split-Path -Parent $resolved)) -ceq $cache) {
            [IO.Directory]::Delete($resolved, $true)
        }
    }
}
