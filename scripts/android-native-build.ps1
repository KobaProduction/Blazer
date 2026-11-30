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
    param([string]$Repository, [string]$Work, [string[]]$Targets, [hashtable]$NativeEnvironment)

    $toolchain = '1.99.1-x86_64-pc-windows-msvc'
    $source = Get-BlazeCoreSource $Repository $Work
    $toolchains = & rustup toolchain list
    if ($LASTEXITCODE -ne 0) { throw 'Could not list Rust toolchains for BlazeCore.' }
    if (-not ($toolchains -match "^$([regex]::Escape($toolchain))(\s|$)")) {
        Invoke-Step rustup @('toolchain', 'install', $toolchain, '--profile', 'minimal')
    }
    Invoke-Step rustup (@('target', 'add', '--toolchain', $toolchain) + $Targets)

    $buildEnv = $NativeEnvironment.Clone()
    $output = Join-Path $Work 'blazecore-build'
    $buildEnv['CARGO_TARGET_DIR'] = $output
    $arguments = @("+$toolchain", 'build', '--locked', '--release', '--lib')
    foreach ($target in $Targets) { $arguments += @('--target', $target) }
    Push-Location -LiteralPath $source
    try { Invoke-Step cargo $arguments $buildEnv } finally { Pop-Location }
    $output
}
