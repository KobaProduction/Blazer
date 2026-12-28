[CmdletBinding()]
param(
    [string]$SdkRoot = $env:ANDROID_HOME,
    [string]$JavaHome = $env:JAVA_HOME,
    [string]$NdkVersion = '27.2.12479018',
    [string]$NdkRoot,
    [string]$BuildToolsVersion = '35.0.1',
    [ValidateNotNullOrEmpty()]
    [ValidateSet('x86_64', 'arm64-v8a', 'armeabi-v7a')]
    [string[]]$Abi,
    [switch]$WithBlazeCore,
    [switch]$WorkspaceCore,
    [switch]$Acceptance,
    [ValidatePattern('^[a-z][a-z0-9]{0,20}$')]
    [string]$AcceptanceSuffix,
    [switch]$TaggedVersion,
    [switch]$DebugBuild,
    [switch]$Release,
    [switch]$Stable,
    [ValidateSet('github', 'google-play')]
    [string]$UpdateDelivery = 'github',
    [ValidateRange(1, 2100000000)]
    [int]$VersionCode,
    [string]$SigningKeyStore,
    [ValidateNotNullOrEmpty()]
    [string]$SigningKeyAlias = 'blazer',
    [string]$OutputPath = 'target/android/Blazer-nightly-local.apk'
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
if ($WorkspaceCore -and (-not ($DebugBuild -or $Acceptance) -or $TaggedVersion -or $WithBlazeCore)) {
    throw 'WorkspaceCore requires DebugBuild or Acceptance without a pinned or tagged build.'
}
$development = $DebugBuild -or $Acceptance -or $TaggedVersion
$publicRelease = $Release -or $Stable
$localNightly = -not ($publicRelease -or $development)
if ($Release -and $Stable) { throw 'Select either -Release for a distributable Nightly or -Stable.' }
if ($publicRelease -and $development) { throw 'Release packaging cannot use development options.' }
if (-not $publicRelease -and ($SigningKeyStore -or $PSBoundParameters.ContainsKey('UpdateDelivery'))) {
    throw 'SigningKeyStore and UpdateDelivery require -Release or -Stable.'
}
if ($development -and -not $PSBoundParameters.ContainsKey('OutputPath')) {
    $OutputPath = if ($Acceptance) { 'target/android/acceptance/blazer-acceptance.apk' }
        else { 'target/android/blazer-debug.apk' }
}
. (Join-Path $PSScriptRoot 'release-version.ps1')
. (Join-Path $PSScriptRoot 'installer/toolchain.ps1')
. (Join-Path $PSScriptRoot 'cargo-cache.ps1')
. (Join-Path $PSScriptRoot 'blazecore-source.ps1')
. (Join-Path $PSScriptRoot 'blazecore-release-input.ps1')
. (Join-Path $PSScriptRoot 'android-native-build.ps1')

function Invoke-Step {
    param([string]$Executable, [string[]]$Arguments, [hashtable]$Environment = @{}, [switch]$CaptureOutput)
    $start = [Diagnostics.ProcessStartInfo]::new($Executable)
    $start.WorkingDirectory = (Get-Location).Path
    $start.UseShellExecute = $false
    $start.CreateNoWindow = $true
    $start.RedirectStandardOutput = $true
    # Cargo reports compilation progress on stderr during long native builds.
    $start.RedirectStandardError = $CaptureOutput -or $Executable -ne 'cargo'
    foreach ($secret in @('BLAZER_ANDROID_NIGHTLY_STORE_PASSWORD', 'BLAZER_ANDROID_STABLE_STORE_PASSWORD')) {
        $null = $start.Environment.Remove($secret)
    }
    foreach ($variable in $Environment.GetEnumerator()) { $start.Environment[$variable.Key] = $variable.Value }
    foreach ($argument in $Arguments) { $start.ArgumentList.Add($argument) }
    $process = [Diagnostics.Process]::Start($start)
    try {
        $output = $process.StandardOutput.ReadToEndAsync()
        $errors = if ($start.RedirectStandardError) { $process.StandardError.ReadToEndAsync() }
        $process.WaitForExit()
        if (-not $CaptureOutput -and $output.Result) { Write-Host $output.Result.TrimEnd() }
        if ($errors -and $errors.Result) { Write-Host $errors.Result.TrimEnd() }
        if ($process.ExitCode -ne 0) {
            throw "Build step failed: $Executable (exit $($process.ExitCode))"
        }
        if ($CaptureOutput) { $output.Result }
    } finally {
        $process.Dispose()
    }
}

function Resolve-Tool {
    param([string]$Path)
    if (-not (Test-Path -LiteralPath $Path -PathType Leaf)) {
        throw "Required build tool is missing: $Path"
    }
    (Resolve-Path -LiteralPath $Path).Path
}

function New-BuildStage {
    param([string]$Parent, [string]$Prefix)
    $path = Join-Path $Parent ($Prefix + [Guid]::NewGuid().ToString('N'))
    (New-Item -ItemType Directory -Path $path).FullName
}

function Remove-BuildStage {
    param([string]$Path, [string]$Parent)
    if (-not $Path) { return }

    $parentDirectory = (Get-Item -LiteralPath $Parent).FullName
    $stageDirectory = Get-Item -LiteralPath $Path -Force
    if (-not $stageDirectory.PSIsContainer -or
        $stageDirectory.Parent.FullName -ne $parentDirectory -or
        $stageDirectory.Name -notmatch '^(package-|\.blazer-sign-)[0-9a-f]{32}$' -or
        ($stageDirectory.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw "Refusing to remove a directory outside the current build stage: $Path"
    }
    Remove-Item -LiteralPath $stageDirectory.FullName -Force -Recurse
}

function Move-VerifiedApk {
    param([string]$Signed, [string]$Output)

    $signature = "$Output.idsig"
    $previousSignature = "$Signed.previous.idsig"
    # Remove the previous signature from view before replacing the APK it describes.
    if (Test-Path -LiteralPath $signature) {
        [IO.File]::Move($signature, $previousSignature)
    }
    try {
        [IO.File]::Move($Signed, $Output, $true)
    } catch {
        if (Test-Path -LiteralPath $previousSignature -PathType Leaf) {
            [IO.File]::Move($previousSignature, $signature)
        }
        throw
    }
    if (Test-Path -LiteralPath "$Signed.idsig" -PathType Leaf) {
        [IO.File]::Move("$Signed.idsig", $signature)
    }
}

function Publish-VerifiedApk {
    param([string]$Signed, [string]$Output, [string]$Metadata)

    $pathBytes = [Text.Encoding]::UTF8.GetBytes($Output.ToUpperInvariant())
    $digest = [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($pathBytes))
    $publishLock = [Threading.Mutex]::new($false, "Global\Blazer.Android.Apk.$digest")
    $locked = $false
    try {
        try {
            $locked = $publishLock.WaitOne([TimeSpan]::FromSeconds(15))
        } catch [Threading.AbandonedMutexException] {
            $locked = $true
        }
        if (-not $locked) { throw 'Another build is publishing to the same APK output.' }
        Move-VerifiedApk $Signed $Output
        if ($Metadata) {
            $destination = Join-Path ([IO.Path]::GetDirectoryName($Output)) (
                [IO.Path]::GetFileNameWithoutExtension($Output) + '-update.json')
            [IO.File]::Move($Metadata, $destination, $true)
        }
    } finally {
        if ($locked) { $publishLock.ReleaseMutex() }
        $publishLock.Dispose()
    }
}

function Add-ReleaseIdentity {
    param([xml]$Manifest, [string]$Namespace)

    $identity = [ordered]@{
        release_channel = $channel
        update_delivery = $delivery
        release_commit = "git:$commit"
        release_sequence = [string]$sequence
        release_revision = [string]$revision
    }
    foreach ($field in $identity.GetEnumerator()) {
        $node = $Manifest.CreateElement('meta-data')
        $null = $node.SetAttribute('name', $Namespace, "com.kobaproduction.blazer.$($field.Key)")
        $null = $node.SetAttribute('value', $Namespace, $field.Value)
        $null = $Manifest.DocumentElement.application.AppendChild($node)
    }
}

function Write-BuildManifest {
    param([string]$Source, [string]$Destination)
    $xml = [xml](Get-Content -Raw -LiteralPath $Source)
    $namespace = 'http://schemas.android.com/apk/res/android'
    $application = $xml.DocumentElement.application
    $label = if ($Acceptance) { 'Blazer Acceptance' } elseif ($development) { 'Blazer Debug' }
        elseif ($nightly) { 'Blazer Nightly' } else { 'Blazer' }
    $null = $application.SetAttribute('label', $namespace, $label)
    if ($Acceptance) {
        foreach ($runner in 'AcceptanceInstrumentation', 'ProfileImportInstrumentation') {
            $instrumentation = $xml.CreateElement('instrumentation')
            $null = $instrumentation.SetAttribute('name', $namespace, "com.kobaproduction.blazer.$runner")
            $null = $instrumentation.SetAttribute('targetPackage', $namespace, $applicationId)
            $null = $xml.DocumentElement.AppendChild($instrumentation)
        }
    }
    if ($channel) { Add-ReleaseIdentity $xml $namespace }
    if ($delivery -eq 'github') {
        $permission = $xml.CreateElement('uses-permission')
        $null = $permission.SetAttribute('name', $namespace, 'android.permission.REQUEST_INSTALL_PACKAGES')
        $null = $xml.DocumentElement.InsertBefore($permission, $application)
        $receiver = $xml.CreateElement('receiver')
        $null = $receiver.SetAttribute('name', $namespace, '.UpdateInstallReceiver')
        $null = $receiver.SetAttribute('exported', $namespace, 'false')
        $null = $application.AppendChild($receiver)
    }
    $xml.Save($Destination)
}

function Stage-AndroidNotices {
    param([string]$Stage, [string]$Repository, [string]$CoreSource)

    $notices = [ordered]@{
        'assets/licenses/Blazer/LICENSE' = Join-Path $Repository 'LICENSE'
        'assets/licenses/Noto-Emoji/LICENSE' = Join-Path $Repository 'src/presentation/client-ui/assets/LICENSE-NOTO-EMOJI.txt'
    }
    if ($CoreSource) {
        $notices['assets/licenses/BlazeCore/LICENSE'] = Join-Path $CoreSource 'LICENSE'
        $notices['assets/licenses/BlazeCore/THIRD_PARTY_NOTICES.md'] = Join-Path $CoreSource 'THIRD_PARTY_NOTICES.md'
        $coreLicenses = Join-Path $CoreSource 'licenses'
        $notices['assets/licenses/BlazeCore/licenses/dependencies.txt'] = Join-Path $coreLicenses 'dependencies.txt'
        foreach ($license in (Get-ChildItem -LiteralPath $coreLicenses -File -Recurse | Sort-Object FullName)) {
            $relative = [IO.Path]::GetRelativePath($coreLicenses, $license.FullName).Replace('\', '/')
            $notices["assets/licenses/BlazeCore/licenses/$relative"] = $license.FullName
        }
    }
    foreach ($entry in $notices.GetEnumerator()) {
        $source = Get-Item -LiteralPath $entry.Value
        if ($source.PSIsContainer -or $source.Length -le 0 -or ($source.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw "Invalid license notice input: $($entry.Value)"
        }
        $destination = Join-Path $Stage $entry.Key
        [IO.Directory]::CreateDirectory((Split-Path -Parent $destination)) | Out-Null
        [IO.File]::Copy($source.FullName, $destination)
        $entry.Key
    }
}

function Assert-AndroidPackageEntries {
    param([string]$Apk, [string[]]$Expected)

    $archive = [IO.Compression.ZipFile]::OpenRead($Apk)
    try {
        $entries = [Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
        foreach ($entry in $archive.Entries) {
            if (-not $entries.Add($entry.FullName)) { throw "APK has a duplicate entry: $($entry.FullName)" }
        }
        foreach ($path in $Expected) {
            $entry = $archive.GetEntry($path)
            if (-not $entry -or $entry.Length -le 0) { throw "APK is missing a required entry: $path" }
        }
        foreach ($path in $entries) {
            if ($path.StartsWith('lib/', [StringComparison]::Ordinal) -and $path -cnotin $Expected) {
                throw "APK has an unexpected native library entry: $path"
            }
        }
    } finally { $archive.Dispose() }
}

function Assert-AndroidSigner {
    param([string]$SignerOutput, [string]$Expected)

    $digests = [regex]::Matches($SignerOutput, '(?m)^Signer #[0-9]+ certificate SHA-256 digest: ([0-9a-fA-F]{64})\s*$')
    if ($SignerOutput -cnotmatch '(?m)^Number of signers: 1\s*$' -or
        $digests.Count -ne 1 -or $digests[0].Groups[1].Value -ine $Expected) {
        throw 'APK signer does not match the pinned Android channel certificate.'
    }
}

function Assert-AndroidKeyStoreSigner {
    param([string]$KeyTool, [string]$KeyStore, [string]$Alias, [string]$PasswordVariable,
        [hashtable]$Environment, [string]$Expected)

    $pem = Invoke-Step $KeyTool @('-exportcert', '-rfc', '-keystore', $KeyStore, '-alias', $Alias,
        '-storepass:env', $PasswordVariable) $Environment -CaptureOutput
    $certificate = [Security.Cryptography.X509Certificates.X509Certificate2]::CreateFromPem($pem)
    try {
        $digest = $certificate.GetCertHashString([Security.Cryptography.HashAlgorithmName]::SHA256)
        if ($digest -ine $Expected) { throw 'Signing key does not match the pinned Android channel certificate.' }
    } finally { $certificate.Dispose() }
}

function Write-UpdaterMetadata {
    param([string]$Signed, [string]$Destination)
    $bytes = (Get-Item -LiteralPath $Signed).Length
    if ($bytes -le 0 -or $bytes -gt 256MB) { throw 'Android APK exceeds the update size limit.' }
    $data = [ordered]@{
        schema = 2
        version = $version
        channel = $channel
        sequence = $sequence
        commit = $commit
        platform = 'android'
        version_code = $apkVersionCode
        package = [ordered]@{
            name = $releaseApkName
            size = $bytes
            sha256 = (Get-FileHash -LiteralPath $Signed -Algorithm SHA256).Hash.ToLowerInvariant()
        }
    }
    [IO.File]::WriteAllText($Destination, ($data | ConvertTo-Json -Depth 3 -Compress))
}

function Read-LocalNightlySettings {
    param([string]$Repository)

    $file = Join-Path $Repository '.env'
    if (-not (Test-Path -LiteralPath $file -PathType Leaf)) { throw 'Local Nightly requires a .env in the repository root.' }
    $names = @('BLAZER_ANDROID_NIGHTLY_KEYSTORE', 'BLAZER_ANDROID_NIGHTLY_STORE_PASSWORD')
    $settings = @{}
    foreach ($line in [IO.File]::ReadLines($file)) {
        $pair = $line.Split('=', 2)
        if ($pair.Count -ne 2 -or $pair[0] -cnotin $names) { continue }
        if ($settings.ContainsKey($pair[0])) { throw "Duplicate local Nightly setting: $($pair[0])." }
        $settings[$pair[0]] = $pair[1]
    }
    foreach ($name in $names) {
        if ([string]::IsNullOrWhiteSpace($settings[$name])) { throw "Set $name in .env for local Nightly." }
    }
    $settings
}

if (-not $SdkRoot -or -not $JavaHome) { throw 'Set ANDROID_HOME and JAVA_HOME, or supply -SdkRoot and -JavaHome.' }
$sdk = (Resolve-Path -LiteralPath $SdkRoot).Path
$env:JAVA_HOME = (Resolve-Path -LiteralPath $JavaHome).Path
$env:PATH = (Join-Path $env:JAVA_HOME 'bin') + [IO.Path]::PathSeparator + $env:PATH
$tools = Join-Path $sdk "build-tools/$BuildToolsVersion"
if (-not $NdkRoot) { $NdkRoot = Join-Path $sdk "ndk/$NdkVersion" }
$ndk = Join-Path (Resolve-Path -LiteralPath $NdkRoot).Path 'toolchains/llvm/prebuilt/windows-x86_64/bin'
$strip = Resolve-Tool (Join-Path $ndk 'llvm-strip.exe')
$javac = Resolve-Tool (Join-Path $env:JAVA_HOME 'bin/javac.exe')
$java = Resolve-Tool (Join-Path $env:JAVA_HOME 'bin/java.exe')
$keytool = Resolve-Tool (Join-Path $env:JAVA_HOME 'bin/keytool.exe')
$androidJar = Resolve-Tool (Join-Path $sdk 'platforms/android-35/android.jar')
$aapt = Resolve-Tool (Join-Path $tools 'aapt.exe')
$aapt2 = Resolve-Tool (Join-Path $tools 'aapt2.exe')
$d8 = Resolve-Tool (Join-Path $tools 'lib/d8.jar')
$zipalign = Resolve-Tool (Join-Path $tools 'zipalign.exe')
$signer = Resolve-Tool (Join-Path $tools 'lib/apksigner.jar')
$repo = Split-Path -Parent $PSScriptRoot
$channel = if ($Stable) { 'stable' } elseif ($Release) { 'nightly' }
$delivery = if ($channel) { $UpdateDelivery.ToLowerInvariant() }
$nightly = $localNightly -or $Release
if ($AcceptanceSuffix -and -not $Acceptance) { throw 'AcceptanceSuffix requires Acceptance.' }
$applicationId = if ($AcceptanceSuffix) { "com.kobaproduction.blazer.acceptance.$AcceptanceSuffix" }
    elseif ($Acceptance) { 'com.kobaproduction.blazer.acceptance' }
    elseif ($development) { 'com.kobaproduction.blazer.debug' }
    elseif ($nightly) { 'com.kobaproduction.blazer.nightly' }
    else { 'com.kobaproduction.blazer' }
$distributionAbis = @('x86_64', 'arm64-v8a')
if ($nightly) { $distributionAbis += 'armeabi-v7a' }
if (-not $Abi) {
    $Abi = if ($development) { @('x86_64') } else { $distributionAbis }
}
$Abi = @($Abi | ForEach-Object { $_.ToLowerInvariant() } | Select-Object -Unique)
$expectedSigner = $null
if ($channel -and $delivery -eq 'github') {
    if ($Abi.Count -ne $distributionAbis.Count -or @($Abi | Where-Object { $_ -cnotin $distributionAbis }).Count) {
        throw "The $channel GitHub APK must contain these ABIs: $($distributionAbis -join ', ')."
    }
    $pinVariable = "BLAZER_ANDROID_$($channel.ToUpperInvariant())_CERT_SHA256"
    $expectedSigner = [Environment]::GetEnvironmentVariable($pinVariable)
    if ($expectedSigner -cnotmatch '^[0-9a-fA-F]{64}$') {
        throw "$pinVariable must contain the channel certificate's SHA-256 as 64 hexadecimal digits."
    }
}
$readElf = Resolve-Tool (Join-Path $ndk 'llvm-readelf.exe')
$releaseVersion = if ($nightly) { Get-WorkspaceAppVersion $repo 'vpn-android' }
    elseif ($TaggedVersion -or $Stable) { Get-ReleaseVersion $repo }
$keyAlias = 'androiddebugkey'
$signingPasswords = @('--ks-pass', 'pass:android', '--key-pass', 'pass:android')
$signerEnvironment = @{}
if ($localNightly) {
    $settings = Read-LocalNightlySettings $repo
    $SigningKeyStore = Resolve-Tool ([IO.Path]::GetFullPath($settings['BLAZER_ANDROID_NIGHTLY_KEYSTORE'], $repo))
    $storePassword = 'BLAZER_ANDROID_NIGHTLY_STORE_PASSWORD'
    $signerEnvironment[$storePassword] = $settings[$storePassword]
    Remove-Variable settings
    $keyAlias = $SigningKeyAlias
    $signingPasswords = @('--ks-pass', "env:$storePassword", '--key-pass', "env:$storePassword")
    if (-not $VersionCode) {
        $sequence = git -C $repo rev-list --first-parent --count HEAD
        if ($LASTEXITCODE -ne 0 -or $sequence -cnotmatch '^[1-9][0-9]{0,9}$') { throw 'Could not read the local Nightly build sequence.' }
        $VersionCode = Get-AndroidPackageVersionCode $sequence $true
    }
}
if ($channel) {
    $changes = git -C $repo status --porcelain --untracked-files=normal
    if ($LASTEXITCODE -ne 0 -or $changes) { throw 'Android release packaging requires a clean checkout.' }
    $commit = git -C $repo rev-parse HEAD
    if ($LASTEXITCODE -ne 0 -or $commit -cnotmatch '^[a-f0-9]{40}$') { throw 'Could not read the build commit.' }
    $sequenceText = git -C $repo rev-list --first-parent --count HEAD
    if ($LASTEXITCODE -ne 0 -or $sequenceText -cnotmatch '^[1-9][0-9]*$' -or [long]$sequenceText -gt [int]::MaxValue) {
        throw 'Could not read the bounded Git first-parent build sequence.'
    }
    $sequence = [int]$sequenceText
    $revision = if ($nightly) { Get-NightlyRevision $repo $releaseVersion } else { 0 }
    if (-not $VersionCode) { throw 'A public APK needs an explicit monotonically increasing VersionCode.' }
    $storePassword = if ($nightly) { 'BLAZER_ANDROID_NIGHTLY_STORE_PASSWORD' }
        else { 'BLAZER_ANDROID_STABLE_STORE_PASSWORD' }
    $signerEnvironment[$storePassword] = [Environment]::GetEnvironmentVariable($storePassword)
    if (-not $SigningKeyStore -or -not $signerEnvironment[$storePassword]) {
        throw "Public APK signing requires SigningKeyStore and $storePassword."
    }
    $SigningKeyStore = (Resolve-Path -LiteralPath $SigningKeyStore).Path
    $keyAlias = $SigningKeyAlias
    $signingPasswords = @('--ks-pass', "env:$storePassword", '--key-pass', "env:$storePassword")
    if ($expectedSigner) {
        Assert-AndroidKeyStoreSigner $keytool $SigningKeyStore $keyAlias $storePassword $signerEnvironment $expectedSigner
    }
    $stem = if ($nightly) { "$(Get-NightlyPackagePrefix $releaseVersion $revision)-android" }
        else { "Blazer-$releaseVersion-android" }
    $releaseApkName = "$stem.apk"
    if (-not $PSBoundParameters.ContainsKey('OutputPath')) { $OutputPath = "target/android/$releaseApkName" }
    if ([IO.Path]::GetFileName($OutputPath) -cne $releaseApkName) {
        throw "Public APK output must be named $releaseApkName."
    }
}
$package = Join-Path $repo 'src/platform/android/packaging'
$absOutput = [IO.Path]::GetFullPath($OutputPath, $repo)
if ([IO.Path]::GetExtension($absOutput) -ine '.apk') { throw 'Android output must be an .apk file.' }
$work = Join-Path $repo 'target/android'
$outputDirectory = Split-Path -Parent $absOutput
$targets = @{
    'x86_64' = 'x86_64-linux-android'
    'arm64-v8a' = 'aarch64-linux-android'
    'armeabi-v7a' = 'armv7-linux-androideabi'
}
$nativeTargets = @($Abi | ForEach-Object { $targets[$_] })
$nativeEnvironment = Get-AndroidNativeEnvironment $nativeTargets $ndk
$cargoTargetDirectory = Get-BlazerCargoTargetDirectory $repo
Assert-RustCacheHeadroom $cargoTargetDirectory
$rustProfile = if ($Acceptance -or $DebugBuild) { 'debug' } else { 'release' }
$keystore = if ($development) { Join-Path $work 'local-debug.keystore' } else { $SigningKeyStore }
if ($absOutput -eq $keystore) { throw 'The APK output cannot replace the signing keystore.' }
$coreChannel = if ($Stable) { 'stable' } else { 'nightly' }
$corePin = if (-not $WorkspaceCore) { Get-BlazeCorePin $coreChannel 'android-arm64' }
$coreProfile = if ($WorkspaceCore) { 'debug' } else { 'release' }
$blazeCore = if ($WorkspaceCore) {
    Build-WorkspaceBlazeCore $repo $nativeTargets $nativeEnvironment
} elseif (-not $development -or $Acceptance -or $WithBlazeCore) {
    Build-AndroidBlazeCore $repo $work $nativeTargets $nativeEnvironment $corePin
}

$stage = $null
$signingStage = $null
$previousVersion = $env:BLAZER_RELEASE_VERSION
$previousUserAgent = $env:BLAZER_RELEASE_USER_AGENT
$previousNightly = $env:BLAZER_NIGHTLY_BUILD
Push-Location $repo
try {
    $env:BLAZER_RELEASE_VERSION = $releaseVersion
    $env:BLAZER_RELEASE_USER_AGENT = if ($releaseVersion) { "Blazer/$releaseVersion" } else { $null }
    $env:BLAZER_NIGHTLY_BUILD = if ($nightly) { '1' } else { $null }
    $version = $releaseVersion
    if (-not $version) {
        $version = Get-WorkspaceAppVersion $repo 'vpn-android'
    }
    if ($version -cnotmatch '^(?<major>0|[1-9][0-9]{0,3})\.(?<minor>0|[1-9][0-9]{0,2})$' -or
        [int]$Matches.major -gt 2099) {
        throw "Android APK requires a numeric version X.Y (X <= 2099, Y <= 999): '$version'."
    }
    $apkVersionCode = if ($VersionCode) { $VersionCode } else { 1 + [int]$Matches.major * 1000000 + [int]$Matches.minor * 1000 }
    New-Item -ItemType Directory -Force -Path $work, $outputDirectory | Out-Null
    $stage = New-BuildStage $work 'package-'
    $manifest = Join-Path $stage 'AndroidManifest.xml'
    Write-BuildManifest (Join-Path $package 'AndroidManifest.xml') $manifest
    $linkVariant = @()
    if ($development) { $linkVariant += '--debug-mode' }
    if ($applicationId -cne 'com.kobaproduction.blazer') {
        $linkVariant += @('--rename-manifest-package', $applicationId, '--custom-package', 'com.kobaproduction.blazer')
    }
    $classes = Join-Path $stage 'classes'
    $generatedSources = Join-Path $stage 'generated'
    New-Item -ItemType Directory -Path $classes, $generatedSources | Out-Null
    $resources = Join-Path $stage 'resources.zip'
    $unsigned = Join-Path $stage 'unsigned.apk'
    $aligned = Join-Path $stage 'aligned.apk'

    $coreSource = if ($blazeCore) { $blazeCore.SourceDirectory }
    $apkEntries = @('classes.dex') + @(Stage-AndroidNotices $stage $repo $coreSource)
    foreach ($platform in $Abi) {
        $target = $targets[$platform]
        $cargoBuild = @('build', '--locked', '-p', 'vpn-android', '--target', $target, '--target-dir', $cargoTargetDirectory)
        if ($Acceptance) { $cargoBuild += @('--features', 'acceptance') }
        if ($rustProfile -ceq 'release') { $cargoBuild += '--release' }
        Invoke-Step cargo $cargoBuild $nativeEnvironment
        $entry = "lib/$platform/libblazer_android.so"
        $destination = Join-Path $stage $entry
        New-Item -ItemType Directory -Force -Path (Split-Path -Parent $destination) | Out-Null
        Copy-Item -LiteralPath (Join-Path $cargoTargetDirectory "$target/$rustProfile/libblazer_android.so") -Destination $destination
        Invoke-Step $strip @('--strip-debug', $destination)
        Assert-AndroidNativeLibrary $readElf $destination $platform
        $apkEntries += $entry
        if ($blazeCore) {
            $engineEntry = "lib/$platform/libblazecore.so"
            $engine = Resolve-Tool (Join-Path $blazeCore.OutputDirectory "$target/$coreProfile/libblazecore.so")
            $stagedEngine = Join-Path $stage $engineEntry
            Copy-Item -LiteralPath $engine -Destination $stagedEngine
            if (-not $WorkspaceCore -and $platform -eq 'arm64-v8a' -and
                (Get-FileHash -LiteralPath $stagedEngine).Hash -ine $corePin.executable_sha256) {
                throw 'Staged ARM64 library differs from the verified release.'
            }
            if ($WorkspaceCore) { Invoke-Step $strip @('--strip-debug', $stagedEngine) }
            Assert-AndroidNativeLibrary $readElf $stagedEngine $platform
            Assert-BlazeCoreJni $readElf $stagedEngine $platform
            $apkEntries += $engineEntry
        }
    }

    Invoke-Step $aapt2 @('compile', '--dir', (Join-Path $package 'res'), '-o', $resources)
    Invoke-Step $aapt2 (@('link', '-I', $androidJar, '--manifest', $manifest) + $linkVariant + @(
        '--version-name', $version, '--version-code', $apkVersionCode.ToString([Globalization.CultureInfo]::InvariantCulture),
        '--java', $generatedSources, '-o', $unsigned, $resources))
    # The source-built JNI getVersion() returns CARGO_PKG_VERSION, unlike the CLI
    # which appends the local Git revision. A release must match its exact pin.
    $versionInApk = if ($WorkspaceCore) { $blazeCore.Version.Split('+')[0] } else { $corePin.version }
    $coreVersion = 'package com.blazecore; final class CoreBuild { static final String VERSION = "' + $versionInApk + '"; }'
    [IO.File]::WriteAllText((Join-Path $generatedSources 'CoreBuild.java'), $coreVersion)
    $sources = @(Get-ChildItem -LiteralPath (Join-Path $package 'java'), $generatedSources -Recurse -Filter '*.java' -File |
        ForEach-Object { $_.FullName })
    if ($Acceptance) { $sources += @(Get-ChildItem -LiteralPath (Join-Path $repo 'tests/android-native/java') -Recurse -Filter '*.java' -File | ForEach-Object { $_.FullName }) }
    Invoke-Step $javac (@('--release', '17', '-encoding', 'UTF-8', '-classpath', $androidJar, '-d', $classes) + $sources)
    $code = Join-Path $stage 'classes.zip'
    [IO.Compression.ZipFile]::CreateFromDirectory($classes, $code)
    Invoke-Step $java @('-cp', $d8, 'com.android.tools.r8.D8', '--min-api', '26', '--lib', $androidJar, '--output', $stage, $code)

    Push-Location $stage
    try {
        Invoke-Step $aapt (@('add', $unsigned) + $apkEntries)
    } finally {
        Pop-Location
    }
    Invoke-Step $zipalign @('-P', '16', '-f', '4', $unsigned, $aligned)
    Assert-AndroidPackageEntries $aligned ($apkEntries + 'AndroidManifest.xml')
    Invoke-Step $zipalign @('-c', '-P', '16', '4', $aligned)
    if ($development -and -not (Test-Path -LiteralPath $keystore -PathType Leaf)) {
        $newKeystore = Join-Path $stage 'local-debug.keystore'
        Invoke-Step $keytool @('-genkeypair', '-keystore', $newKeystore, '-storepass', 'android',
            '-keypass', 'android', '-alias', 'androiddebugkey', '-keyalg', 'RSA', '-keysize', '2048',
            '-validity', '3650', '-dname', 'CN=Android Debug,O=Android,C=US')
        try {
            [IO.File]::Move($newKeystore, $keystore)
        } catch [IO.IOException] {
            # Another build may have published its completed key first.
            if (-not (Test-Path -LiteralPath $keystore -PathType Leaf)) { throw }
        }
    }

    # Stage next to the destination so the final move stays on the same volume.
    $signingStage = New-BuildStage $outputDirectory '.blazer-sign-'
    $signed = Join-Path $signingStage 'signed.apk'
    Invoke-Step $java (@('-jar', $signer, 'sign', '--ks', $keystore, '--ks-key-alias', $keyAlias) +
        $signingPasswords + @('--out', $signed, $aligned)) $signerEnvironment
    $verify = @('-jar', $signer, 'verify', '--verbose')
    if (Test-Path -LiteralPath "$signed.idsig" -PathType Leaf) {
        $verify += @('--v4-signature-file', "$signed.idsig")
    }
    if ($expectedSigner) {
        $signature = Invoke-Step $java ($verify + @('--print-certs', $signed)) -CaptureOutput
        Assert-AndroidSigner $signature $expectedSigner
    } else {
        Invoke-Step $java ($verify + $signed)
    }
    $metadata = if ($channel -and $delivery -eq 'github') {
        $path = Join-Path $signingStage 'update.json'
        Write-UpdaterMetadata $signed $path
        $path
    }
    Publish-VerifiedApk $signed $absOutput $metadata
    Write-Output $absOutput
} finally {
    $env:BLAZER_RELEASE_VERSION = $previousVersion
    $env:BLAZER_RELEASE_USER_AGENT = $previousUserAgent
    $env:BLAZER_NIGHTLY_BUILD = $previousNightly
    Pop-Location
    try {
        Remove-BuildStage $signingStage $outputDirectory
    } finally {
        Remove-BuildStage $stage $work
    }
}
