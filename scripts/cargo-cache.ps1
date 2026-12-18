# Only compiler intermediates live here. Packaging, signing and downloaded
# release inputs stay under the project/runner output paths.
function Get-AbsoluteRustCachePath {
    param([string]$Path, [string]$Name)
    if (-not [IO.Path]::IsPathFullyQualified($Path)) {
        throw "$Name must be an absolute local path."
    }
    [IO.Path]::GetFullPath($Path)
}

function Get-KobaRustTargetDirectory {
    param([string]$Project, [string]$Toolchain)
    $root = if ($env:KOBA_RUST_TARGET_ROOT) {
        Get-AbsoluteRustCachePath $env:KOBA_RUST_TARGET_ROOT 'KOBA_RUST_TARGET_ROOT'
    } elseif ($IsWindows) {
        Join-Path $env:LOCALAPPDATA 'KobaProduction/rust-target/v1'
    } else {
        $base = if ($env:XDG_CACHE_HOME) {
            Get-AbsoluteRustCachePath $env:XDG_CACHE_HOME 'XDG_CACHE_HOME'
        } else {
            Join-Path $HOME '.cache'
        }
        Join-Path $base 'kobaproduction/rust-target/v1'
    }
    Join-Path $root "$Project/$Toolchain"
}

function Get-BlazerCargoTargetDirectory {
    param([string]$Repository)
    if ($env:CARGO_TARGET_DIR) {
        return [IO.Path]::GetFullPath($env:CARGO_TARGET_DIR, $Repository)
    }
    Push-Location -LiteralPath $Repository
    try {
        $info = & rustc -vV
        if ($LASTEXITCODE -ne 0) { throw 'Could not identify the active Rust toolchain for Blazer.' }
    } finally { Pop-Location }

    $version = $info | Select-String -CaseSensitive '^release: (\d+\.\d+\.\d+(?:-[a-z0-9.]+)?)$'
    $hostTriple = $info | Select-String -CaseSensitive '^host: ([a-z0-9_-]+)$'
    if (-not $version -or -not $hostTriple) { throw 'Could not resolve the Blazer Rust toolchain cache key.' }
    Get-KobaRustTargetDirectory 'blazer' "$($version.Matches[0].Groups[1].Value)-$($hostTriple.Matches[0].Groups[1].Value)"
}

function Get-WorkspaceBlazeCoreToolchain {
    param([string]$Source)
    $manifest = Join-Path $Source 'rust-toolchain.toml'
    $entry = Select-String -LiteralPath $manifest -CaseSensitive '^channel\s*=\s*"(\d+\.\d+\.\d+)"\s*$'
    if (-not $entry -or @($entry).Count -ne 1) { throw 'Expected a pinned Rust version in the workspace BlazeCore toolchain.' }
    $version = $entry.Matches[0].Groups[1].Value
    $arch = switch ([Runtime.InteropServices.RuntimeInformation]::OSArchitecture) {
        'X64' { 'x86_64' }
        'Arm64' { 'aarch64' }
        default { throw 'Workspace BlazeCore builds require Windows x64 or ARM64.' }
    }
    "$version-$arch-pc-windows-msvc"
}

function Get-BlazeCoreCargoTargetDirectory {
    param([string]$Toolchain, [string]$PinnedCommit)
    if ($PinnedCommit) {
        if ($PinnedCommit -cnotmatch '^[a-f0-9]{40}$') { throw 'Expected an immutable BlazeCore commit for the pinned cache.' }
        $root = Get-KobaRustTargetDirectory 'blazecore' $Toolchain
        return Join-Path $root "pinned/$PinnedCommit"
    }
    if ($env:BLAZECORE_TARGET_DIR) {
        return Get-AbsoluteRustCachePath $env:BLAZECORE_TARGET_DIR 'BLAZECORE_TARGET_DIR'
    }
    Get-KobaRustTargetDirectory 'blazecore' $Toolchain
}

function Assert-RustCacheHeadroom {
    param([string]$Directory)
    if ($IsWindows) {
        $root = [IO.Path]::GetPathRoot($Directory)
        if ($root -notmatch '^[A-Z]:[\\/]$') { throw "Rust cache must be on a local drive: $Directory" }
        $drive = [IO.DriveInfo]::new($root)
        if (-not $drive.IsReady -or $drive.DriveType -ne [IO.DriveType]::Fixed) {
            throw "Rust cache must be on an available local drive: $Directory"
        }
        $available = $drive.AvailableFreeSpace
    } else {
        $existing = $Directory
        while (-not (Test-Path -LiteralPath $existing -PathType Container)) {
            $parent = Split-Path -Parent $existing
            if (-not $parent -or $parent -ceq $existing) { throw "Could not locate Rust cache volume: $Directory" }
            $existing = $parent
        }
        if ($env:WSL_DISTRO_NAME) {
            $filesystem = & stat -f -c '%T' -- $existing
            if ($LASTEXITCODE -ne 0) { throw "Could not identify WSL Rust cache filesystem: $Directory" }
            if ($filesystem -in '9p','v9fs','drvfs','smb2','cifs','fuseblk') {
                throw "WSL Rust cache must be on the native Linux filesystem: $Directory"
            }
        }
        $disk = @(& df -Pk -- $existing)
        $columns = if ($disk.Count -ge 2) { $disk[-1] -split '\s+' }
        if ($LASTEXITCODE -ne 0 -or -not $columns -or $columns.Count -lt 6 -or $columns[3] -notmatch '^\d+$') {
            throw "Could not read free space for the Rust cache: $Directory"
        }
        $available = [long]$columns[3] * 1KB
    }
    if ($available -lt 8GB) {
        $gib = [math]::Round($available / 1GB, 1)
        throw "Rust cache needs 8 GiB free before building (available: $gib GiB, cache: $Directory)."
    }
}
