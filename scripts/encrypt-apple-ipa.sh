#!/usr/bin/env bash
# The embedded Ad Hoc profiles contain device IDs. Only the encrypted IPA may leave this runner.
set -euo pipefail
umask 077
password="${BLAZER_IOS_ARCHIVE_PASSWORD:-}"
unset BLAZER_IOS_ARCHIVE_PASSWORD
ipa="${RUNNER_TEMP:?}/Blazer-ios-arm64.ipa"
[[ -f "$ipa" && ! -L "$ipa" && -s "$ipa" ]] || { echo 'Missing signed iOS archive.' >&2; exit 1; }
home=''
cleanup() {
    rm -f -- "$ipa"
    if [[ -n "$home" ]]; then
        gpgconf --kill gpg-agent || true
        rm -rf -- "$home"
    fi
}
trap cleanup EXIT
export LC_ALL=C
if [[ ! "$password" =~ ^[[:graph:]]{24,}$ ]]; then
    echo 'BLAZER_IOS_ARCHIVE_PASSWORD requires at least 24 printable ASCII characters without spaces.' >&2
    exit 1
fi
home="$(mktemp -d "$RUNNER_TEMP/blazer-gnupg.XXXXXXXX")"
export GNUPGHOME="$home"
run_gpg() {
    printf '%s\n' "$password" | gpg --no-options --batch --no-tty --no-symkey-cache \
        --pinentry-mode loopback --passphrase-fd 0 "$@"
}
run_gpg --symmetric --cipher-algo AES256 --output "$ipa.gpg" "$ipa"
run_gpg --decrypt "$ipa.gpg" | cmp - "$ipa"
