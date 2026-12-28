"""Validate Apple signing inputs and archive a verified iPhone app bundle."""

from __future__ import annotations

import hashlib
import os
import plistlib
import re
import shutil
import subprocess
import sys
import zipfile
from datetime import datetime, timezone
from pathlib import Path

APP_ID = "com.kobaproduction.blazer"
NETWORK_KEY = "com.apple.developer.networking.networkextension"
TEAM_KEY = "com.apple.developer.team-identifier"
INSTALL_KEY = "com.apple.developer.system-extension.install"


class PackageError(ValueError):
    pass


def identity_hash(requested: str, identities: str, ios: bool, distribution: bool = False) -> str:
    available = re.findall(r'^\s*\d+\)\s+([A-Fa-f0-9]{40})\s+"([^"]+)"', identities, re.M)
    matches = [
        digest.upper() for digest, name in available
        if (digest.upper() == requested.upper() or name == requested)
        and (ios or name.startswith("Developer ID Application:"))
        and (not ios or not distribution or name.startswith("Apple Distribution:"))
    ]
    if len(matches) != 1:
        raise PackageError("Choose one valid signing identity by full name or fingerprint.")
    return matches[0]


def verify_profile(profile: dict, digest: str, identifier: str, ios: bool) -> str:
    team = profile["TeamIdentifier"][0]
    entitlements = profile["Entitlements"]
    key = "application-identifier" if ios else "com.apple.application-identifier"
    capability = "packet-tunnel-provider" if ios else "packet-tunnel-provider-systemextension"
    if not re.fullmatch(r"[A-Z0-9]{10}", team) or entitlements.get(TEAM_KEY) != team:
        raise PackageError(f"Invalid developer team for {identifier}.")
    if entitlements.get(key) != f"{team}.{identifier}":
        raise PackageError(f"Profile does not match {identifier}.")
    if capability not in entitlements.get(NETWORK_KEY, []):
        raise PackageError(f"Profile for {identifier} lacks {capability}.")
    if profile["ExpirationDate"].replace(tzinfo=timezone.utc) <= datetime.now(timezone.utc):
        raise PackageError(f"Expired provisioning profile for {identifier}.")
    # security find-identity uses SHA-1 fingerprints as certificate identifiers.
    if not any(hashlib.sha1(cert).hexdigest().upper() == digest
               for cert in profile["DeveloperCertificates"]):
        raise PackageError(f"Signing certificate is missing from the profile for {identifier}.")
    if ios:
        groups = entitlements.get("keychain-access-groups", [])
        if not {team + ".*", team + "." + identifier}.intersection(groups):
            raise PackageError(f"Missing keychain access for {identifier}.")
    elif identifier == APP_ID and entitlements.get(INSTALL_KEY) is not True:
        raise PackageError("The macOS app profile must allow system extension installation.")
    return team


def verify_pair(
    app: dict, tunnel: dict, digest: str, ios: bool, distribution: bool = False
) -> None:
    extension = APP_ID + (".tunnel" if ios else ".packet-tunnel")
    team = verify_profile(app, digest, APP_ID, ios)
    if team != verify_profile(tunnel, digest, extension, ios):
        raise PackageError("The application and Packet Tunnel must share one team.")
    if distribution:
        for profile in (app, tunnel):
            if profile["Entitlements"].get("get-task-allow") or profile["Entitlements"].get(
                "com.apple.security.get-task-allow"
            ):
                raise PackageError("Distribution profiles must disable debugging.")
            if ios and profile.get("ProvisionsAllDevices"):
                raise PackageError("iOS requires Ad Hoc profiles for registered devices.")
            if not ios and profile.get("ProvisionedDevices"):
                raise PackageError("Refusing to publish a macOS profile with device identifiers.")
    if ios and not set(app.get("ProvisionedDevices", [])).intersection(
        tunnel.get("ProvisionedDevices", [])
    ):
        raise PackageError("Local installation requires a shared registered device in both profiles.")


def entitlements(profile: dict, ios: bool, app: bool) -> dict:
    key = "application-identifier" if ios else "com.apple.application-identifier"
    assigned = profile["Entitlements"][key]
    team = profile["TeamIdentifier"][0]
    values = {key: assigned, TEAM_KEY: team}
    if ios:
        values[NETWORK_KEY] = ["packet-tunnel-provider"]
        values["keychain-access-groups"] = [assigned]
    else:
        values[NETWORK_KEY] = ["packet-tunnel-provider-systemextension"]
        if app:
            values[INSTALL_KEY] = True
        else:
            values["com.apple.security.application-groups"] = [team + "." + APP_ID]
    return values


def signing_identity(platform: str, stage: Path) -> str:
    prefix = "BLAZER_" + platform.upper() + "_"
    ios = platform == "ios"
    identities = subprocess.check_output(
        ["security", "find-identity", "-v", "-p", "codesigning"], text=True
    )
    digest = identity_hash(os.environ[prefix + "SIGN_IDENTITY"], identities, ios)

    def decode(role: str) -> dict:
        profile = stage / f"{role}.profile"
        shutil.copyfile(os.environ[prefix + role + "_PROFILE"], profile)
        return plistlib.loads(subprocess.check_output(["security", "cms", "-D", "-i", profile]))

    app, tunnel = decode("APP"), decode("TUNNEL")
    verify_pair(app, tunnel, digest, ios)
    (stage / "TEAM").write_text(app["TeamIdentifier"][0] + "\n", encoding="ascii")
    for role, profile in [("APP", app), ("TUNNEL", tunnel)]:
        values = entitlements(profile, ios, role == "APP")
        (stage / f"{role}.plist").write_bytes(plistlib.dumps(values))
    return digest


def verify_bundle(root: Path, identifier: str, executable: str, kind: str) -> tuple[str, str]:
    info = plistlib.loads((root / "Info.plist").read_bytes())
    if (info["CFBundleIdentifier"], info["CFBundleExecutable"], info["CFBundlePackageType"]) != (
        identifier, executable, kind
    ) or info["CFBundleSupportedPlatforms"] != ["iPhoneOS"]:
        raise PackageError(f"Invalid iPhone bundle metadata for {identifier}.")
    required = [executable, "_CodeSignature/CodeResources"]
    if kind != "FMWK":
        required.append("embedded.mobileprovision")
    for item in required:
        path = root / item
        if not path.is_file() or not path.stat().st_size:
            raise PackageError(f"Missing {item} for {identifier}.")
    return info["CFBundleShortVersionString"], info["CFBundleVersion"]


def archive_iphone(app: Path) -> Path:
    version = verify_bundle(app, APP_ID, "blazer", "APPL")
    tunnel = app / "PlugIns/BlazerTunnel.appex"
    observer = app / "Frameworks/BlazerObserver.framework"
    for root, suffix, binary, kind in [
        (tunnel, ".tunnel", "BlazerTunnel", "XPC!"),
        (observer, ".observer", "BlazerObserver", "FMWK"),
    ]:
        if verify_bundle(root, APP_ID + suffix, binary, kind) != version:
            raise PackageError(f"Version mismatch in {binary}.")

    return write_iphone_archive(app)


def write_iphone_archive(app: Path) -> Path:
    output = app.parent / "Blazer.ipa"
    with zipfile.ZipFile(output, "x", zipfile.ZIP_DEFLATED) as archive:
        for path in sorted(app.rglob("*")):
            if path.is_symlink():
                raise PackageError("Refusing to archive symbolic links in an iPhone bundle.")
            if path.is_file():
                archive.write(path, "Payload/Blazer.app/" + path.relative_to(app).as_posix())
    with zipfile.ZipFile(output) as archive:
        if archive.testzip() is not None:
            raise PackageError("Corrupt IPA payload.")
    return output


if __name__ == "__main__":
    try:
        if sys.argv[1] == "identity":
            print(signing_identity(sys.argv[2], Path(sys.argv[3])))
        elif sys.argv[1] == "ipa":
            archive_iphone(Path(sys.argv[2]))
        else:
            raise PackageError("Unknown packaging operation.")
    except (PackageError, KeyError, OSError, subprocess.CalledProcessError) as error:
        sys.exit(f"Apple packaging failed ({error}).")
