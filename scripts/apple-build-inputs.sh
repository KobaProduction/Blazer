#!/usr/bin/env bash
# Sourced by build-apple.sh. Keep Cargo artifacts separate from signed copies.

build_workspace_core() {
    local core="$PWD/../BlazeCore" artifacts manifest_hash
    if [[ "$lane" == ios-simulator ]]; then
        echo 'The simulator runs the UI only. Use ios-device for Packet Tunnel.' >&2
        return 2
    fi
    if [[ "$presigned_proxy" == true ]]; then
        artifacts="${BLAZER_APPLE_CORE_DIR:?Missing macOS core artifacts}"
    else
        (
            cd "$core"
            unset CARGO_TARGET_DIR BLAZECORE_DISTRIBUTION_VERSION BLAZECORE_RELEASE_TAG BLAZECORE_BUILD_REVISION
            pwsh -NoProfile -File downstream/scripts/build.ps1 -Target "$target" -Release
        )
        artifacts="$core/downstream/artifacts/$target/release"
    fi
    (cd "$artifacts" && shasum -a 256 -c SHA256SUMS >/dev/null)
    manifest_hash="$(awk '$2 == "libblazecore.a" {print $1}' "$artifacts/SHA256SUMS")"
    if [[ "$sdk" == iphoneos ]]; then
        BLAZER_IOS_CORE_LIBRARY="$artifacts/libblazecore.a"
        BLAZER_IOS_CORE_HEADER="$artifacts/blazecore.h"
        BLAZER_IOS_CORE_SHA256="$manifest_hash"
    else
        BLAZER_MACOS_TUNNEL_CORE_LIBRARY="$artifacts/libblazecore.a"
        BLAZER_MACOS_TUNNEL_CORE_HEADER="$artifacts/blazecore.h"
        BLAZER_MACOS_TUNNEL_CORE_SHA256="$manifest_hash"
        BLAZER_MACOS_CORE_BIN="$artifacts/blazecore"
        BLAZER_MACOS_CORE_SHA256="$(awk '$2 == "blazecore" {print $1}' "$artifacts/SHA256SUMS")"
        if [[ "$presigned_proxy" == true ]]; then
            BLAZER_MACOS_CORE_BIN="${BLAZER_APPLE_SIGNED_HELPER:?Missing signed BlazeCore executable}"
            BLAZER_MACOS_CORE_SHA256="${BLAZER_APPLE_HELPER_SHA256:?Missing signed BlazeCore digest}"
        fi
        BLAZER_MACOS_CORE_VERSION=''
    fi
    local notices="$bundle/BlazeCoreLicenses"
    if [[ "$sdk" == macosx ]]; then notices="$bundle/Contents/Resources/BlazeCoreLicenses"; fi
    mkdir -p "$notices"
    cp -R "$artifacts/LICENSE" "$artifacts/THIRD_PARTY_NOTICES.md" "$artifacts/licenses" "$notices/"
}

prepare_macos_proxy() {
    local proxy="$bundle/Contents/MacOS/blazecore" digest version
    if [[ -z "${BLAZER_MACOS_CORE_BIN:-}" ]]; then
        unset BLAZER_MACOS_CORE_SHA256 BLAZER_MACOS_CORE_VERSION
        return
    fi
    mkdir -p "$bundle/Contents/MacOS"
    install -m 0755 "$BLAZER_MACOS_CORE_BIN" "$proxy"
    read -r digest _ < <(shasum -a 256 "$proxy")
    if [[ "$digest" != "${BLAZER_MACOS_CORE_SHA256:-}" ]]; then
        echo 'The macOS BlazeCore executable does not match the verified digest.' >&2
        return 1
    fi
    # Signing changes the bytes. Compile the digest of the signed helper into Blazer.
    if [[ -n "${BLAZER_MACOS_SIGN_IDENTITY:-}" ]]; then
        codesign --force --options runtime --timestamp --sign "$BLAZER_MACOS_SIGN_IDENTITY" "$proxy"
    elif [[ "$unsigned_check" == false ]]; then
        codesign --force --sign - "$proxy"
    fi
    if [[ "$presigned_proxy" == true ]]; then
        codesign --verify --strict "$proxy"
    fi
    version="$("$proxy" -V)"
    if [[ "$version" != "BlazeCore "?* ]]; then echo 'Invalid BlazeCore CLI version.' >&2; return 1; fi
    if [[ "$workspace_core" == true ]]; then BLAZER_MACOS_CORE_VERSION="${version#BlazeCore }"; fi
    : "${BLAZER_MACOS_CORE_VERSION:?Set the exact version of the macOS BlazeCore executable.}"
    if [[ "${version#BlazeCore }" != "$BLAZER_MACOS_CORE_VERSION" ]]; then
        echo 'Unexpected macOS BlazeCore version.' >&2
        return 1
    fi
    read -r BLAZER_MACOS_CORE_SHA256 _ < <(shasum -a 256 "$proxy")
    export BLAZER_MACOS_CORE_VERSION BLAZER_MACOS_CORE_SHA256
}

stamp_ci_release() {
    if [[ -n "${BLAZER_APPLE_CI_VERSION:-}" ]]; then
        plutil -insert BlazerCommit -string "$GITHUB_SHA" "$1"
        plutil -insert BlazeCoreCommit -string "$CORE_COMMIT" "$1"
        plutil -insert BlazerChannel -string "$CHANNEL" "$1"
        if [[ "$CHANNEL" == nightly ]]; then
            plutil -insert BlazerNightlyRevision -string "$BLAZER_NIGHTLY_REVISION" "$1"
        fi
    fi
}

resize_icon() {
    sips -z "$1" "$1" src/presentation/client-ui/assets/blazer.png --out "$2" >/dev/null
}

ios_icons() {
    resize_icon 120 "$1/AppIcon60x60@2x.png"
    resize_icon 180 "$1/AppIcon60x60@3x.png"
    resize_icon 152 "$1/AppIcon76x76@2x~ipad.png"
    resize_icon 167 "$1/AppIcon83.5x83.5@2x~ipad.png"
}

macos_icon() {
    local icons="$stage/Blazer.iconset" size
    mkdir -p "$icons" "$1/Resources"
    for size in 16 32 128 256 512; do
        resize_icon "$size" "$icons/icon_${size}x$size.png"
        resize_icon "$((size * 2))" "$icons/icon_${size}x$size@2x.png"
    done
    iconutil -c icns -o "$1/Resources/Blazer.icns" "$icons"
}

publish_bundle() {
    local destination="$output/Blazer.app"
    if [[ -e "$destination" ]]; then
        local plist="$destination/Info.plist"
        if [[ "$sdk" == macosx ]]; then plist="$destination/Contents/Info.plist"; fi
        if [[ -L "$destination" || "$(plutil -extract CFBundleIdentifier raw -o - "$plist")" != com.kobaproduction.blazer ]]; then
            echo "Unexpected bundle at $destination" >&2
            return 1
        fi
        mv "$destination" "$stage/previous.app"
    fi
    if ! mv "$bundle" "$destination"; then
        if [[ -d "$stage/previous.app" ]]; then mv "$stage/previous.app" "$destination"; fi
        return 1
    fi
    printf '%s\n' "$destination"
    if [[ "$sdk" == iphoneos && "$unsigned_check" == false ]]; then
        mv -f "$stage/Blazer.ipa" "$output/Blazer.ipa"
        printf '%s\n' "$output/Blazer.ipa"
    fi
}
