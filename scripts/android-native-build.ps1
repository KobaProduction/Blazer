function Get-AndroidNativeEnvironment {
    param([string[]]$Targets, [string]$NdkBin)

    $environment = @{}
    foreach ($target in $Targets) {
        $clangTarget = if ($target -ceq 'armv7-linux-androideabi') { 'armv7a-linux-androideabi' } else { $target }
        $envTarget = $target.Replace('-', '_')
        $upperTarget = $envTarget.ToUpperInvariant()
        $clang = Join-Path $NdkBin 'clang.exe'
        $targetFlag = "--target=${clangTarget}26"
        $environment["CARGO_TARGET_${upperTarget}_LINKER"] = $clang
        $environment["CARGO_TARGET_${upperTarget}_RUSTFLAGS"] = "-C link-arg=$targetFlag -C link-arg=-Wl,-z,max-page-size=16384"
        $environment["CC_$envTarget"] = $clang
        $environment["CXX_$envTarget"] = Join-Path $NdkBin 'clang++.exe'
        $environment["AR_$envTarget"] = Join-Path $NdkBin 'llvm-ar.exe'
        $environment["CFLAGS_$envTarget"] = $targetFlag
        $environment["CXXFLAGS_$envTarget"] = $targetFlag
    }
    $environment
}

function Build-AndroidBlazeCore {
    param(
        [string]$Repository, [string]$Work, [string[]]$Targets, [hashtable]$NativeEnvironment,
        [Collections.IDictionary]$ReleasePin
    )

    $toolchain = '1.99.1-x86_64-pc-windows-msvc'
    $output = Get-BlazeCoreCargoTargetDirectory $toolchain ($ReleasePin['commit'])
    Assert-RustCacheHeadroom $output
    $source = Get-BlazeCoreSource $Repository $Work $ReleasePin
    $result = [pscustomobject]@{ OutputDirectory = $output; SourceDirectory = $source }
    if ($Targets -contains 'aarch64-linux-android') {
        $cache = Join-Path $Repository 'target/blazecore-releases'
        $bundle = Get-BlazeCoreBundle $ReleasePin $cache 'android-arm64'
        $destination = Join-Path $output 'aarch64-linux-android/release'
        [void][IO.Directory]::CreateDirectory($destination)
        try {
            Copy-Item -LiteralPath $bundle.Engine -Destination $destination -Force
        } finally {
            [IO.Directory]::Delete($bundle.Directory, $true)
        }
    }
    # Build x86_64 (no release asset) and ARMv7 (16 KiB alignment) from the pinned revision.
    $Targets = @($Targets | Where-Object { $_ -ne 'aarch64-linux-android' })
    if (!$Targets.Count) { return $result }

    $coreEnvironment = $NativeEnvironment.Clone()
    $coreEnvironment['CARGO_TARGET_DIR'] = $output
    $coreEnvironment['BLAZECORE_DISTRIBUTION_VERSION'] = $ReleasePin['version']
    $coreEnvironment['BLAZECORE_RELEASE_TAG'] = $ReleasePin['tag']
    $coreEnvironment['BLAZECORE_BUILD_REVISION'] = $ReleasePin['commit']
    $toolchains = & rustup toolchain list
    if ($LASTEXITCODE -ne 0) { throw 'Could not list Rust toolchains for BlazeCore.' }
    if (-not ($toolchains -match "^$([regex]::Escape($toolchain))(\s|$)")) {
        Invoke-Step rustup @('toolchain', 'install', $toolchain, '--profile', 'minimal')
    }
    Invoke-Step rustup (@('target', 'add', '--toolchain', $toolchain) + $Targets)

    $arguments = @("+$toolchain", 'build', '--locked', '--release', '--lib', '--target-dir', $output)
    foreach ($target in $Targets) { $arguments += @('--target', $target) }
    Push-Location -LiteralPath $source
    try { Invoke-Step cargo $arguments $coreEnvironment } finally { Pop-Location }
    $result
}

function Assert-BlazeCoreJni {
    param([string]$ReadElf, [string]$Library, [string]$Abi)

    $exports = Invoke-Step $ReadElf @('--dyn-syms', '--wide', $Library) -CaptureOutput
    $methods = @('init', 'getVersion', 'start', 'stop', 'isRunning', 'getCapabilities', 'selectOutbound',
        'validateConfig', 'runtimeConfig', 'offlineProbe', 'notifyNetworkChanged')
    foreach ($method in $methods) {
        $symbol = "Java_com_blazecore_BlazeCoreNative_$method"
        if ($exports -cnotmatch "(?m)\bFUNC\s+GLOBAL\s+DEFAULT\s+\d+\s+$symbol\s*$") {
            throw "BlazeCore for $Abi lacks JNI export $symbol."
        }
    }
}

function Assert-AndroidNativeLibrary {
    param([string]$ReadElf, [string]$Library, [string]$Abi)

    $header = Invoke-Step $ReadElf @('--file-header', '--program-headers', '--wide', $Library) -CaptureOutput
    $machine = switch ($Abi) {
        'x86_64' { 'Advanced Micro Devices X86-64' }
        'arm64-v8a' { 'AArch64' }
        'armeabi-v7a' { 'ARM' }
    }
    $class = if ($Abi -ceq 'armeabi-v7a') { 'ELF32' } else { 'ELF64' }
    if ($header -cnotmatch "(?m)^\s*Machine:\s+${machine}\s*$" -or
        $header -cnotmatch "(?m)^\s*Class:\s+${class}\s*$" -or
        $header -cnotmatch '(?m)^\s*Type:\s+DYN\b') {
        throw "Unexpected ELF type or architecture for $Abi library: $Library"
    }
    $segments = @($header -split '\r?\n' | Where-Object { $_ -cmatch '^\s*LOAD\s+' })
    if (-not $segments.Count) { throw "ELF has no loadable segments: $Library" }
    foreach ($segment in $segments) {
        $fields = $segment.Trim() -split '\s+'
        $offset = [Convert]::ToUInt64($fields[1], 16)
        $address = [Convert]::ToUInt64($fields[2], 16)
        $alignment = [Convert]::ToUInt64($fields[-1], 16)
        if ($alignment -lt 16384 -or $offset % 16384 -ne $address % 16384) {
            throw "ELF has a load segment incompatible with 16 KiB pages: $Library"
        }
    }
}
