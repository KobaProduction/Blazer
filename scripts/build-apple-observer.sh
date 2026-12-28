#!/usr/bin/env bash

# Sourced by Apple packaging; all paths refer to the existing target directory.
build_apple_observer() {
    local target="$1" core_header="$2"
    core_header="$(cd -- "$(dirname -- "$core_header")" && printf '%s/%s' "$PWD" "$(basename -- "$core_header")")"
    local output="$PWD/target/apple/observer/$target"
    mkdir -p -- "$output"
    if ! grep -q 'blazecore_get_capabilities' "$core_header" ||
       ! grep -q 'blazecore_select_outbound' "$core_header"; then
        printf '%s\n' 'The verified BlazeCore header lacks the required selector-control ABI.' >&2
        return 1
    fi
    (
        unset SDKROOT IPHONEOS_DEPLOYMENT_TARGET
        rustup run 1.95.0 cargo run --locked --target-dir "$target_dir" -p observer-bridge \
            --features headers --bin observer-header -- "$output/BlazerObserver.h"
    )
    # Avoid linking two Rust staticlibs with different standard libraries into one image.
    rustup run 1.95.0 cargo rustc --release --locked --target-dir "$target_dir" --target "$target" \
        -p observer-bridge --lib --crate-type cdylib -- \
        -C link-arg=-Wl,-headerpad_max_install_names -C link-arg=-Wl,-application_extension
    local library="$target_dir/$target/release/libobserver_bridge.dylib"
    if [[ "$target" == aarch64-apple-ios ]]; then
        package_ios_observer "$library" "$3" "$4" "$5"
    else
        package_macos_observer "$library" "$3"
    fi
    BLAZER_OBSERVER_HEADER="$output/BlazerTunnel.h"
    printf '#include "%s"\n#include "%s"\n#include "%s"\n' \
        "$core_header" "$output/BlazerObserver.h" \
        "$PWD/src/platform/apple/tunnel/SelectorCallbacks.h" > "$BLAZER_OBSERVER_HEADER"
}

package_ios_observer() {
    local framework="$2/Frameworks/BlazerObserver.framework"
    mkdir -p "$framework"
    local binary="$framework/BlazerObserver"
    install -m 0755 "$1" "$binary"
    BLAZER_OBSERVER_LOAD_PATH='@rpath/BlazerObserver.framework/BlazerObserver'
    xcrun install_name_tool -id "$BLAZER_OBSERVER_LOAD_PATH" "$binary"
    cat > "$framework/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleIdentifier</key><string>com.kobaproduction.blazer.observer</string>
  <key>CFBundleExecutable</key><string>BlazerObserver</string>
  <key>CFBundleName</key><string>BlazerObserver</string>
  <key>CFBundlePackageType</key><string>FMWK</string>
  <key>CFBundleShortVersionString</key><string>$3</string>
  <key>CFBundleVersion</key><string>$4</string>
  <key>CFBundleSupportedPlatforms</key><array><string>iPhoneOS</string></array>
  <key>MinimumOSVersion</key><string>$IPHONEOS_DEPLOYMENT_TARGET</string>
</dict></plist>
PLIST
    if [[ "$unsigned_check" == true ]]; then return 0; fi
    codesign --force --sign "$BLAZER_IOS_SIGN_IDENTITY" "$framework"
}

package_macos_observer() {
    local binary="$2/Frameworks/libobserver_bridge.dylib"
    mkdir -p "$2/Frameworks"
    install -m 0755 "$1" "$binary"
    BLAZER_OBSERVER_LOAD_PATH='@rpath/libobserver_bridge.dylib'
    xcrun install_name_tool -id "$BLAZER_OBSERVER_LOAD_PATH" "$binary"
    if [[ "$unsigned_check" == true ]]; then return 0; fi
    codesign --force --options runtime --timestamp --sign "$BLAZER_MACOS_SIGN_IDENTITY" "$binary"
}

verify_observer_link() {
    local paths
    paths="$(xcrun otool -L "$1")"
    if [[ "$paths" != *"$BLAZER_OBSERVER_LOAD_PATH ("* ]]; then
        echo 'The tunnel executable does not reference its embedded observer.' >&2
        return 1
    fi
    paths="$(xcrun otool -l "$1")"
    if [[ "$paths" != *"path $2 (offset "* ]]; then
        echo 'Missing runtime search path for the embedded observer.' >&2
        return 1
    fi
}
