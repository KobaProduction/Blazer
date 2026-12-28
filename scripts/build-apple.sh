#!/usr/bin/env bash
set -euo pipefail

if [[ "$(uname -s)" != Darwin ]]; then
    printf '%s\n' 'Use a Mac with Xcode to build Blazer for Apple platforms.' >&2
    exit 1
fi

case "$(uname -m)" in
    arm64) architecture=aarch64 ;;
    x86_64) architecture=x86_64 ;;
    *) printf '%s\n' 'Unsupported Mac architecture.' >&2; exit 1 ;;
esac

lane="${1:-}"
case "$lane" in
    macos|macos-tunnel)
        sdk=macosx
        package=blazer-macos
        executable=blazer-macos
        target="${architecture}-apple-darwin"
        ;;
    ios-simulator)
        sdk=iphonesimulator
        package=blazer-ios
        executable=blazer-ios
        target="${architecture}-apple-ios"
        if [[ "$architecture" == aarch64 ]]; then target+=-sim; fi
        ;;
    ios-device)
        sdk=iphoneos
        package=blazer-ios
        executable=blazer-ios
        target=aarch64-apple-ios
        ;;
    *) printf '%s\n' 'Usage: build-apple.sh macos|macos-tunnel|ios-simulator|ios-device [--tagged-version|--workspace-core|--unsigned-check]' >&2; exit 2 ;;
esac

release_version() {
    local tags status candidate stable=''
    tags="$(git tag --points-at HEAD --list 'v*')" || return 1
    status="$(git status --porcelain --untracked-files=normal)" || return 1
    local pattern='^v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$'
    while IFS= read -r candidate; do
        if [[ "$candidate" =~ $pattern ]]; then
            [[ -z "$stable" ]] || return 1
            stable="$candidate"
        fi
    done <<< "$tags"
    [[ -n "$stable" && -z "$status" ]] || return 1
    printf '%s\n' "${stable#v}"
}

cd -- "$(dirname -- "$0")/.."
unset BLAZER_RELEASE_VERSION BLAZER_RELEASE_USER_AGENT
if (( $# > 2 )); then echo 'Too many build arguments.' >&2; exit 2; fi
unsigned_check=false
if [[ "${2:-}" == --unsigned-check ]]; then
    if [[ "$lane" != macos-tunnel && "$lane" != ios-device ]]; then
        echo 'Unsigned checks require macos-tunnel or ios-device.' >&2
        exit 2
    fi
    unsigned_check=true
fi
version_source="${2:-}"
presigned_proxy=false
if [[ -n "${BLAZER_APPLE_UNSIGNED_NIGHTLY:-}" ]]; then
    if [[ "$BLAZER_APPLE_UNSIGNED_NIGHTLY" != 1 || "${CHANNEL:-}" != nightly || -z "${BLAZER_APPLE_CI_VERSION:-}" ]]; then
        echo 'Unsigned Nightly requires the Nightly release metadata.' >&2
        exit 1
    fi
elif [[ "$sdk" == macosx && -n "${BLAZER_APPLE_CI_VERSION:-}" ]]; then
    presigned_proxy=true
fi
if [[ -n "${BLAZER_APPLE_CI_VERSION:-}" ]]; then
    [[ "$unsigned_check" == true ]] || { echo 'CI compilation must be unsigned.' >&2; exit 1; }
    [[ "$(git rev-parse HEAD)" == "${GITHUB_SHA:?}" && "$(git -C ../BlazeCore rev-parse HEAD)" == "${CORE_COMMIT:?}" ]] ||
        { echo 'Unexpected Blazer or BlazeCore revision.' >&2; exit 1; }
    export BLAZER_RELEASE_COMMIT="$GITHUB_SHA"
    case "${CHANNEL:?}" in
        nightly)
            [[ "${BLAZER_NIGHTLY_REVISION:-}" =~ ^[1-9][0-9]*$ ]] || { echo 'Missing Nightly revision.' >&2; exit 1; }
            export BLAZER_NIGHTLY_BUILD=1
            ;;
        stable) version_source=--tagged-version; unset BLAZER_NIGHTLY_BUILD BLAZER_NIGHTLY_REVISION ;;
        *) echo 'Unknown release channel.' >&2; exit 1 ;;
    esac
fi
case "$version_source" in
    ''|--workspace-core|--unsigned-check)
        identity="$(rustup run 1.95.0 cargo pkgid --locked -p "$package")"
        version="${identity##*#}"
        version="${version##*@}"
        version="${version%.*}"
        ;;
    --tagged-version)
        version="$(release_version)" || { printf '%s\n' 'A tagged build needs a clean checkout and one stable vX.Y tag at HEAD.' >&2; exit 1; }
        ;;
    *) printf '%s\n' 'Unknown version option.' >&2; exit 2 ;;
esac
version_pattern='^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$'
build_pattern='^[1-9][0-9]{0,3}(\.(0|[1-9][0-9]?)){0,2}$'
build_number="${BLAZER_APPLE_BUILD_NUMBER:-1}"
if [[ ! "$version" =~ $version_pattern || ! "$build_number" =~ $build_pattern ]]; then
    printf '%s\n' 'Invalid Apple marketing version or build number.' >&2
    exit 1
fi

if [[ -n "${BLAZER_APPLE_CI_VERSION:-}" || "${2:-}" == --tagged-version ]]; then
    export BLAZER_RELEASE_VERSION="$version" BLAZER_RELEASE_USER_AGENT="Blazer/$version"
fi
target_dir="$PWD/target"
output="$target_dir/apple/$target"
if [[ -n "${BLAZER_APPLE_CI_VERSION:-}" ]]; then
    if [[ "$version" != "${BLAZER_APPLE_CI_VERSION:?Missing release version}" ]]; then
        echo 'The Apple release version does not match the checkout.' >&2
        exit 1
    fi
fi
if [[ "$unsigned_check" == true ]]; then
    output+="/unsigned"
elif [[ "$lane" == macos-tunnel ]]; then
    output+="/tunnel"
fi
mkdir -p "$output"
stage="$(mktemp -d "$output/.packaging.XXXXXXXX")"
trap 'rm -rf -- "$stage"' EXIT
bundle="$stage/Blazer.app"
source scripts/apple-build-inputs.sh
unset SDKROOT CARGO_BUILD_TARGET
if [[ "$sdk" == macosx ]]; then
    export MACOSX_DEPLOYMENT_TARGET=13.0
else
    export IPHONEOS_DEPLOYMENT_TARGET=16.0
fi
if [[ "$unsigned_check" == true ]]; then
    unset BLAZER_IOS_SIGN_IDENTITY BLAZER_MACOS_SIGN_IDENTITY
elif [[ "$sdk" == iphoneos ]]; then
    BLAZER_IOS_SIGN_IDENTITY="$(python3 scripts/apple_package.py identity ios "$stage")"
elif [[ "$lane" == macos-tunnel ]]; then
    BLAZER_MACOS_SIGN_IDENTITY="$(python3 scripts/apple_package.py identity macos "$stage")"
fi
workspace_core=false
if [[ "${2:-}" == --workspace-core || "$unsigned_check" == true ]]; then
    workspace_core=true
    build_workspace_core
fi
SDKROOT="$(xcrun --sdk "$sdk" --show-sdk-path)"
export SDKROOT
features=()
if [[ "$sdk" == iphoneos ]]; then
    : "${BLAZER_IOS_CORE_LIBRARY:?Set the verified iOS ARM64 BlazeCore static library path.}"
    : "${BLAZER_IOS_CORE_HEADER:?Set the matching BlazeCore C header path.}"
    : "${BLAZER_IOS_CORE_SHA256:?Set the verified lowercase SHA-256 of the library.}"
    read -r digest _ < <(shasum -a 256 "$BLAZER_IOS_CORE_LIBRARY")
    if [[ "$digest" != "$BLAZER_IOS_CORE_SHA256" ]]; then
        printf '%s\n' 'The iOS BlazeCore library does not match the verified digest.' >&2
        exit 1
    fi
    features=(--features packet-tunnel)
elif [[ "$lane" == macos-tunnel ]]; then
    source scripts/package-macos-tunnel.sh
    check_macos_tunnel_inputs
    features=(--features packet-tunnel)
fi
if [[ "$sdk" == macosx ]]; then prepare_macos_proxy; fi
rustup run 1.95.0 cargo build --release --locked --target-dir "$target_dir" --target "$target" -p "$package" ${features[@]+"${features[@]}"}
binary="$target_dir/$target/release/$executable"

if [[ "$sdk" == macosx ]]; then
    contents="$bundle/Contents"
    mkdir -p -- "$contents/MacOS"
    install -m 0755 "$binary" "$contents/MacOS/blazer"
    macos_icon "$contents"
    cat > "$contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key>
  <string>com.kobaproduction.blazer</string>
  <key>CFBundleExecutable</key>
  <string>blazer</string>
  <key>CFBundleName</key>
  <string>Blazer</string>
  <key>CFBundleDisplayName</key>
  <string>Blazer</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
</dict>
</plist>
PLIST
    plutil -insert CFBundleIconFile -string Blazer.icns "$contents/Info.plist"
    plutil -insert LSMinimumSystemVersion -string "$MACOSX_DEPLOYMENT_TARGET" "$contents/Info.plist"
    plutil -insert CFBundleShortVersionString -string "$version.0" "$contents/Info.plist"
    plutil -insert CFBundleVersion -string "$build_number" "$contents/Info.plist"
    stamp_ci_release "$contents/Info.plist"
    plutil -lint "$contents/Info.plist" >/dev/null
    if [[ "$lane" == macos-tunnel ]]; then
        package_macos_tunnel "$bundle" "$version.0" "$build_number" "$(uname -m)"
    else
        codesign --force --sign "${BLAZER_MACOS_SIGN_IDENTITY:--}" "$bundle"
    fi
    if [[ "$unsigned_check" == false ]]; then codesign --verify --deep --strict "$bundle"; fi
    publish_bundle
    exit 0
fi

mkdir -p -- "$bundle"
install -m 0755 "$binary" "$bundle/blazer"
ios_icons "$bundle"
cat > "$bundle/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key>
  <string>com.kobaproduction.blazer</string>
  <key>CFBundleExecutable</key>
  <string>blazer</string>
  <key>CFBundleName</key>
  <string>Blazer</string>
  <key>CFBundleDisplayName</key>
  <string>Blazer</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>CFBundleSupportedPlatforms</key>
  <array><string>iPhoneSimulator</string></array>
  <key>LSRequiresIPhoneOS</key>
  <true/>
  <key>UIApplicationSceneManifest</key>
  <dict>
    <key>UIApplicationSupportsMultipleScenes</key><false/>
    <key>UISceneConfigurations</key>
    <dict>
      <key>UIWindowSceneSessionRoleApplication</key>
      <array><dict>
        <key>UISceneConfigurationName</key><string>Blazer</string>
        <key>UISceneDelegateClassName</key><string>BlazerSceneDelegate</string>
      </dict></array>
    </dict>
  </dict>
  <key>CFBundleURLTypes</key>
  <array><dict>
    <key>CFBundleURLName</key><string>com.kobaproduction.blazer.import</string>
    <key>CFBundleURLSchemes</key><array><string>blazer</string></array>
  </dict></array>
  <key>NSCameraUsageDescription</key>
  <string>Scan a QR code to import a VPN configuration.</string>
  <key>CFBundleIcons</key>
  <dict><key>CFBundlePrimaryIcon</key><dict>
    <key>CFBundleIconFiles</key><array><string>AppIcon60x60</string></array>
  </dict></dict>
  <key>CFBundleIcons~ipad</key>
  <dict><key>CFBundlePrimaryIcon</key><dict>
    <key>CFBundleIconFiles</key><array><string>AppIcon76x76</string><string>AppIcon83.5x83.5</string></array>
  </dict></dict>
  <key>UILaunchScreen</key>
  <dict/>
  <key>UISupportedInterfaceOrientations</key>
  <array>
    <string>UIInterfaceOrientationPortrait</string>
    <string>UIInterfaceOrientationLandscapeLeft</string>
    <string>UIInterfaceOrientationLandscapeRight</string>
  </array>
  <key>UIDeviceFamily</key>
  <array><integer>1</integer><integer>2</integer></array>
</dict>
</plist>
PLIST
plutil -insert CFBundleShortVersionString -string "$version.0" "$bundle/Info.plist"
plutil -insert CFBundleVersion -string "$build_number" "$bundle/Info.plist"
plutil -insert MinimumOSVersion -string "$IPHONEOS_DEPLOYMENT_TARGET" "$bundle/Info.plist"
if [[ "$sdk" == iphoneos ]]; then
    plutil -replace CFBundleSupportedPlatforms.0 -string iPhoneOS "$bundle/Info.plist"
    source scripts/package-ios-tunnel.sh
    package_ios_tunnel "$bundle" "$version.0" "$build_number"
else
    codesign --force --sign - "$bundle"
fi
stamp_ci_release "$bundle/Info.plist"
plutil -lint "$bundle/Info.plist" >/dev/null
if [[ "$sdk" == iphoneos && "$unsigned_check" == false ]]; then
    python3 scripts/apple_package.py ipa "$bundle"
fi
publish_bundle
