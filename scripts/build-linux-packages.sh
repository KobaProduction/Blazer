#!/usr/bin/env bash
set -euo pipefail
export LC_ALL=C
umask 022

if [[ $# != 8 ]]; then
    echo 'Usage: build-linux-packages.sh CHANNEL VERSION SEQUENCE CLIENT BLAZECORE CORE_LICENSE_DIR DEB RPM' >&2
    exit 2
fi

channel=$1
version=$2
sequence=$3
client=$(realpath -e -- "$4")
core=$(realpath -e -- "$5")
core_licenses=$(realpath -e -- "$6")
deb=$(realpath -m -- "$7")
rpm=$(realpath -m -- "$8")
repo=$(cd -- "$(dirname -- "$0")/.." && pwd)
maintainer='KobaProduction <ArthurKoba@users.noreply.github.com>'

case "$channel" in
    nightly) package=blazer-nightly; title='Blazer Nightly'; deb_version=$version~nightly.$sequence; rpm_release=0.nightly.$sequence ;;
    stable) package=blazer; title=Blazer; deb_version=$version; rpm_release=1 ;;
    *) echo 'Expected nightly or stable.' >&2; exit 2 ;;
esac
if [[ ! $version =~ ^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$ || ! $sequence =~ ^[1-9][0-9]*$ ]]; then
    echo 'Expected a version X.Y and a positive build number.' >&2
    exit 2
fi
if [[ $(dpkg --print-architecture) != amd64 || $deb != *.deb || $rpm != *.rpm ]]; then
    echo 'Expected an amd64 build host and .deb and .rpm outputs.' >&2
    exit 2
fi
for binary in "$client" "$core"; do
    if ! readelf -h "$binary" | grep -Eq '^[[:space:]]*Machine:[[:space:]]+Advanced Micro Devices X86-64$'; then
        echo "Expected an x86-64 ELF executable at $binary." >&2
        exit 2
    fi
done

SOURCE_DATE_EPOCH=$(git -C "$repo" show -s --format=%ct HEAD)
export SOURCE_DATE_EPOCH

stage=$(mktemp -d)
deb_pending=''
rpm_pending=''
cleanup() {
    rm -rf -- "$stage"
    if [[ -n "$deb_pending" ]]; then rm -f -- "$deb_pending"; fi
    if [[ -n "$rpm_pending" ]]; then rm -f -- "$rpm_pending"; fi
}
trap cleanup EXIT
root=$stage/package
lib=$root/usr/lib/$package
doc=$root/usr/share/doc/$package
desktop=$root/usr/share/applications
icons=$root/usr/share/icons/hicolor/scalable/apps

stage_files() {
    install -d "$root/usr/bin" "$lib" "$doc" "$desktop" "$icons"
    install -m 0755 "$client" "$lib/blazer-linux"
    install -m 0755 "$core" "$lib/blazecore"
    ln -s "../lib/$package/blazer-linux" "$root/usr/bin/$package"
    install -m 0644 "$repo/src/presentation/client-ui/assets/blazer.svg" "$icons/$package.svg"
    {
        printf 'Blazer\n\n'
        cat "$repo/LICENSE"
        printf '\nBlazeCore\n\n'
        cat "$core_licenses/LICENSE"
    } > "$doc/copyright"
    install -m 0644 "$core_licenses/THIRD_PARTY_NOTICES.md" "$doc/BLAZECORE-THIRD-PARTY-NOTICES.md"
    install -m 0644 "$repo/src/presentation/client-ui/assets/LICENSE-NOTO-EMOJI.txt" "$doc/LICENSE-NOTO-EMOJI.txt"
    cp -R -- "$core_licenses/licenses" "$doc/blazecore-licenses"
    cat > "$desktop/$package.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=$title
Comment=VPN client
Comment[ru]=VPN-клиент
Exec=$package %u
Icon=$package
Terminal=false
Categories=Network;
MimeType=x-scheme-handler/blazer;
EOF
}

build_deb() {
    local linked installed_size
    install -d "$root/DEBIAN" "$stage/debian"
    cat > "$stage/debian/control" <<EOF
Source: blazer
Section: net
Priority: optional
Maintainer: $maintainer

Package: $package
Architecture: amd64
Description: $title VPN client
EOF
    linked=$(cd -- "$stage" && dpkg-shlibdeps -O -e"$lib/blazer-linux" -e"$lib/blazecore")
    if [[ $linked != shlibs:Depends=* || $linked == *$'\n'* || $linked == 'shlibs:Depends=' ]]; then
        echo 'Could not determine the Ubuntu runtime dependencies.' >&2
        return 1
    fi
    # Debian Installed-Size counts file bytes and a baseline per directory.
    installed_size=$(find "$root/usr" -printf '%y %s\n' | awk '
        $1 == "f" || $1 == "l" { size += int(($2 + 1023) / 1024); next }
        { size++ }
        END { print size }
    ')
    cat > "$root/DEBIAN/control" <<EOF
Package: $package
Version: $deb_version
Section: net
Priority: optional
Architecture: amd64
Maintainer: $maintainer
Installed-Size: $installed_size
Depends: ${linked#shlibs:Depends=}, libegl1, libgl1, libwayland-client0, libx11-6, libxcursor1, libxi6, libxkbcommon0, libxkbcommon-x11-0, libxrandr2
Recommends: gnome-keyring, iproute2, nftables
Homepage: https://github.com/KobaProduction/Blazer
Description: $title VPN client
 Native Rust desktop client with the matching BlazeCore runtime.
EOF
    find "$root" -exec touch -h -d "@$SOURCE_DATE_EPOCH" {} +
    dpkg-deb --root-owner-group -Zxz -z6 --threads-max=1 --build "$root" "$deb_pending"
}

build_rpm() {
    local rpm_work=$stage/rpmbuild
    install -d "$rpm_work"
    cat > "$stage/blazer.spec" <<EOF
%global debug_package %{nil}
%global _buildhost blazer-release
%global _binary_payload w9.gzdio
%global source_date_epoch_from_changelog 0
%global use_source_date_epoch_as_buildtime 1
# Nightly and Stable can ship identical BlazeCore ELFs in different directories.
%global _build_id_links none
# Keep the exact BlazeCore bytes used to compile the client's engine identity.
%global __os_install_post %{nil}
Name: $package
Version: $version
Release: $rpm_release
Summary: $title VPN client
License: MIT AND OFL-1.1
URL: https://github.com/KobaProduction/Blazer
Requires: libEGL.so.1()(64bit), libGL.so.1()(64bit), libwayland-client.so.0()(64bit)
Requires: libX11.so.6()(64bit), libXcursor.so.1()(64bit), libXi.so.6()(64bit)
Requires: libxkbcommon.so.0()(64bit), libxkbcommon-x11.so.0()(64bit), libXrandr.so.2()(64bit)
Recommends: gnome-keyring, iproute, nftables

%description
Native Rust desktop client with the matching BlazeCore runtime.

%install
mkdir -p "%{buildroot}"
cp -a "\$BLAZER_PACKAGE_ROOT/usr" "%{buildroot}/"

%files
%defattr(-,root,root,-)
/usr/bin/$package
/usr/lib/$package
%license /usr/share/doc/$package/copyright
%dir /usr/share/doc/$package
/usr/share/doc/$package/BLAZECORE-THIRD-PARTY-NOTICES.md
/usr/share/doc/$package/LICENSE-NOTO-EMOJI.txt
/usr/share/doc/$package/blazecore-licenses
/usr/share/applications/$package.desktop
/usr/share/icons/hicolor/scalable/apps/$package.svg
EOF
    BLAZER_PACKAGE_ROOT=$root rpmbuild -bb --target x86_64 \
        --define "_topdir $rpm_work" --define '_build_name_fmt %{NAME}.rpm' "$stage/blazer.spec"
    cp -- "$rpm_work/RPMS/$package.rpm" "$rpm_pending"
}

stage_files
mkdir -p -- "$(dirname -- "$deb")" "$(dirname -- "$rpm")"
deb_pending=$(mktemp --tmpdir="$(dirname -- "$deb")" '.blazer-XXXXXX.deb')
rpm_pending=$(mktemp --tmpdir="$(dirname -- "$rpm")" '.blazer-XXXXXX.rpm')
build_deb
build_rpm
chmod 0644 "$deb_pending" "$rpm_pending"
mv -f -- "$deb_pending" "$deb"
mv -f -- "$rpm_pending" "$rpm"
