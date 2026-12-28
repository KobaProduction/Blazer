#!/usr/bin/env bash

sign_ios_bundle() {
    install -m 0644 "$stage/$2.profile" "$1/embedded.mobileprovision"
    codesign --force --sign "$BLAZER_IOS_SIGN_IDENTITY" --generate-entitlement-der \
        --entitlements "$stage/$2.plist" "$1"
}

package_ios_tunnel() (
    local app="$1" version="$2" build="$3"
    local tunnel="$app/PlugIns/BlazerTunnel.appex"

    mkdir -p -- "$tunnel"
    source scripts/build-apple-observer.sh
    build_apple_observer aarch64-apple-ios "$BLAZER_IOS_CORE_HEADER" "$app" "$version" "$build"
    xcrun --sdk iphoneos swiftc -swift-version 5 -parse-as-library -emit-executable -O \
        -target "arm64-apple-ios$IPHONEOS_DEPLOYMENT_TARGET" -sdk "$SDKROOT" \
        -import-objc-header "$BLAZER_OBSERVER_HEADER" \
        -application-extension -Xlinker -e -Xlinker _NSExtensionMain \
        src/platform/apple/tunnel/*.swift "$BLAZER_IOS_CORE_LIBRARY" \
        -F "$app/Frameworks" -framework BlazerObserver \
        -Xlinker -rpath -Xlinker @executable_path/../../Frameworks -Xlinker -dead_strip \
        -Xlinker -u -Xlinker _blazecore_get_capabilities \
        -Xlinker -u -Xlinker _blazecore_select_outbound \
        -framework Foundation -framework Network -framework NetworkExtension \
        -framework UIKit -framework CoreFoundation -framework Security -framework SystemConfiguration \
        -lresolv -liconv -lc++ -lz \
        -o "$tunnel/BlazerTunnel"
    verify_observer_link "$tunnel/BlazerTunnel" @executable_path/../../Frameworks
    install -m 0644 src/platform/ios/tunnel/Info.plist "$tunnel/Info.plist"
    plutil -insert CFBundleShortVersionString -string "$version" "$tunnel/Info.plist"
    plutil -insert CFBundleVersion -string "$build" "$tunnel/Info.plist"
    plutil -insert MinimumOSVersion -string "$IPHONEOS_DEPLOYMENT_TARGET" "$tunnel/Info.plist"
    plutil -lint "$tunnel/Info.plist" >/dev/null
    if [[ "$unsigned_check" == true ]]; then return 0; fi
    sign_ios_bundle "$tunnel" TUNNEL
    sign_ios_bundle "$app" APP
    codesign --verify --deep --strict "$app"
)
