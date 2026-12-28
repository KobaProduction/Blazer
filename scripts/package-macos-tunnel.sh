#!/usr/bin/env bash

check_macos_tunnel_inputs() {
    : "${BLAZER_MACOS_TUNNEL_CORE_LIBRARY:?Set the BlazeCore macOS static library with feature ffi.}"
    : "${BLAZER_MACOS_TUNNEL_CORE_HEADER:?Set the matching BlazeCore C header.}"
    : "${BLAZER_MACOS_TUNNEL_CORE_SHA256:?Set the verified static library SHA-256.}"
    local digest
    read -r digest _ < <(shasum -a 256 "$BLAZER_MACOS_TUNNEL_CORE_LIBRARY")
    if [[ "$digest" != "$BLAZER_MACOS_TUNNEL_CORE_SHA256" ]]; then
        printf 'The macOS BlazeCore static library does not match the verified digest.\n' >&2
        return 1
    fi
}

sign_macos_tunnel_bundle() {
    install -m 0644 "$stage/$2.profile" "$1/Contents/embedded.provisionprofile"
    codesign --force --sign "$BLAZER_MACOS_SIGN_IDENTITY" --options runtime --timestamp \
        --entitlements "$stage/$2.plist" "$1"
}

package_macos_tunnel() (
    local app="$1" version="$2" build="$3" architecture="$4"
    local app_id=com.kobaproduction.blazer tunnel_id=com.kobaproduction.blazer.packet-tunnel
    local tunnel="$app/Contents/Library/SystemExtensions/$tunnel_id.systemextension"
    local contents="$tunnel/Contents" team
    mkdir -p -- "$contents/MacOS"
    source scripts/build-apple-observer.sh
    local observer_arch="$architecture"
    if [[ "$observer_arch" == arm64 ]]; then observer_arch=aarch64; fi
    build_apple_observer "$observer_arch-apple-darwin" "$BLAZER_MACOS_TUNNEL_CORE_HEADER" "$contents"
    xcrun --sdk macosx swiftc -swift-version 5 -parse-as-library -emit-executable -O \
        -target "$architecture-apple-macosx$MACOSX_DEPLOYMENT_TARGET" -sdk "$SDKROOT" \
        -import-objc-header "$BLAZER_OBSERVER_HEADER" \
        src/platform/apple/tunnel/*.swift src/platform/macos/tunnel/SystemExtension.swift \
        "$BLAZER_MACOS_TUNNEL_CORE_LIBRARY" "$contents/Frameworks/libobserver_bridge.dylib" \
        -Xlinker -rpath -Xlinker @executable_path/../Frameworks -Xlinker -dead_strip \
        -Xlinker -u -Xlinker _blazecore_get_capabilities \
        -Xlinker -u -Xlinker _blazecore_select_outbound \
        -framework Foundation -framework Network -framework NetworkExtension \
        -framework CoreFoundation -framework Security -framework SystemConfiguration \
        -lresolv -liconv -lc++ -lz \
        -o "$contents/MacOS/$tunnel_id"
    verify_observer_link "$contents/MacOS/$tunnel_id" @executable_path/../Frameworks
    install -m 0644 src/platform/macos/tunnel/Info.plist "$contents/Info.plist"
    plutil -insert CFBundleShortVersionString -string "$version" "$contents/Info.plist"
    plutil -insert CFBundleVersion -string "$build" "$contents/Info.plist"
    plutil -insert LSMinimumSystemVersion -string "$MACOSX_DEPLOYMENT_TARGET" "$contents/Info.plist"
    if [[ "$unsigned_check" == false ]]; then
        read -r team < "$stage/TEAM"
        plutil -insert NetworkExtension.NEMachServiceName -string "$team.$app_id.packet-tunnel" "$contents/Info.plist"
    fi
    plutil -insert NSSystemExtensionUsageDescription -string 'Blazer manages its VPN connections through this extension.' "$app/Contents/Info.plist"
    plutil -lint "$contents/Info.plist" "$app/Contents/Info.plist" >/dev/null
    if [[ "$unsigned_check" == true ]]; then return 0; fi
    sign_macos_tunnel_bundle "$tunnel" TUNNEL
    sign_macos_tunnel_bundle "$app" APP
)
