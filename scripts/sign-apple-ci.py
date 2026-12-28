"""Sign Blazer in a disposable GitHub-hosted macOS runner keychain."""

from __future__ import annotations

import argparse
import base64
import binascii
import json
import os
import plistlib
import re
import secrets
import shlex
import shutil
import signal
import subprocess
import sys
import tarfile
import tempfile
from contextlib import contextmanager
from pathlib import Path
from typing import TYPE_CHECKING

import apple_bundle as bundle
from apple_package import (
    PackageError, archive_iphone, entitlements, identity_hash, verify_pair, write_iphone_archive,
)

if TYPE_CHECKING:
    from collections.abc import Iterator


ROOT = Path(__file__).resolve().parents[1]
SECURITY = "/usr/bin/security"


def run(label: str, *command: str | Path) -> str:
    # security arguments and diagnostics may contain credentials. Never echo either.
    result = subprocess.run(
        command, cwd=ROOT, stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, check=False,
    )
    if result.returncode:
        raise PackageError(f"{label} failed (exit {result.returncode}).")
    return result.stdout.decode("utf-8", errors="replace").strip()


def check_checkout(path: Path, expected: str) -> None:
    def git(*args: str) -> str:
        return run("Checking source revision", "git", "-C", path, *args)

    if not re.fullmatch("[0-9a-f]{40}", expected) or git("rev-parse", "HEAD") != expected:
        raise PackageError(f"Unexpected {path.name} revision.")
    if git("status", "--porcelain", "--untracked-files=normal"):
        raise PackageError(f"Expected a clean {path.name} checkout.")


def validate_release(args: argparse.Namespace, runner: Path) -> None:
    if sys.platform != "darwin" or os.environ.get("GITHUB_ACTIONS") != "true":
        raise PackageError("This command requires a macOS GitHub Actions runner.")
    if os.environ.get("GITHUB_REPOSITORY") != "KobaProduction/Blazer":
        raise PackageError("Unexpected signing repository.")
    if not re.fullmatch("[0-9a-f]{40}", args.core_commit):
        raise PackageError("Expected the pinned BlazeCore commit.")
    if args.self_signed and args.channel != "nightly":
        raise PackageError("Internal signing is restricted to Nightly.")
    ref = os.environ["GITHUB_REF"]
    stable = re.fullmatch(r"refs/tags/v((?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*))", ref)
    if args.channel == "stable":
        if not stable or (args.lane != "macos-helper" and stable[1] != args.version):
            raise PackageError("Stable requires the matching release tag.")
    elif ref != "refs/heads/main":
        raise PackageError("Nightly signing requires main.")
    if args.lane != "macos-helper":
        if not re.fullmatch(r"(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)", args.version):
            raise PackageError("Expected release version X.Y.")
        if not re.fullmatch("[1-9][0-9]{0,3}", args.build_number):
            raise PackageError("Expected a positive build number up to 9999.")
    suffix = {"ios-device": ".ipa", "macos-tunnel": ".zip", "macos-helper": ""}[args.lane]
    if (
        not args.output.is_absolute() or args.output.parent.resolve() != runner
        or args.output.suffix != suffix or args.output.exists() or args.output.is_symlink()
    ):
        raise PackageError("Choose a new release output directly under RUNNER_TEMP.")
    check_checkout(ROOT, os.environ["GITHUB_SHA"])


def signing_inputs(lane: str, *, self_signed: bool) -> dict[str, str]:
    keys = ["BLAZER_APPLE_" + key for key in (
        "P12_BASE64", "P12_PASSWORD", "SIGN_IDENTITY",
    )]
    if not self_signed and lane != "macos-helper":
        keys.extend(["BLAZER_APPLE_APP_PROFILE_BASE64", "BLAZER_APPLE_TUNNEL_PROFILE_BASE64"])
    if not self_signed and lane == "macos-tunnel":
        keys.extend(["BLAZER_NOTARY_KEY_BASE64", "BLAZER_NOTARY_KEY_ID", "BLAZER_NOTARY_ISSUER_ID"])
    # Do this before starting even Git, so child processes never inherit the secrets.
    values = {key: os.environ.pop(key) for key in tuple(os.environ)
              if key.startswith(("BLAZER_APPLE_", "BLAZER_NOTARY_"))}
    if self_signed and any(values[key] for key in values.keys() - set(keys)):
        raise PackageError("Unexpected additional Apple inputs for internal signing.")
    for key in keys:
        if not values.get(key):
            raise PackageError(f"Missing signing input {key}.")
    if not re.fullmatch("[0-9a-fA-F]{40}", values["BLAZER_APPLE_SIGN_IDENTITY"]):
        raise PackageError("Expected the complete signing certificate fingerprint.")
    return values


def materialize(path: Path, encoded: str) -> Path:
    try:
        data = base64.b64decode("".join(encoded.split()), validate=True)
    except (ValueError, binascii.Error):
        raise PackageError(f"Invalid Base64 for {path.name}.") from None
    if not data:
        raise PackageError(f"Empty {path.name}.")
    with path.open("xb") as file:
        path.chmod(0o600)
        file.write(data)
    return path


@contextmanager
def temporary_keychain(stage: Path, values: dict[str, str]) -> Iterator[None]:
    path = stage / "signing.keychain-db"
    password = secrets.token_hex(32)
    previous = shlex.split(run("Reading keychain list", SECURITY, "list-keychains", "-d", "user"))
    try:
        run("Creating keychain", SECURITY, "create-keychain", "-p", password, path)
        run("Configuring keychain", SECURITY, "set-keychain-settings", "-lut", "10800", path)
        run("Unlocking keychain", SECURITY, "unlock-keychain", "-p", password, path)
        run("Selecting keychain", SECURITY, "list-keychains", "-d", "user", "-s", path)
        certificate = materialize(stage / "identity.p12", values["BLAZER_APPLE_P12_BASE64"])
        run("Importing certificate", SECURITY, "import", certificate, "-k", path,
            "-P", values["BLAZER_APPLE_P12_PASSWORD"], "-x", "-T", "/usr/bin/codesign")
        certificate.unlink()
        run("Authorizing codesign", SECURITY, "set-key-partition-list",
            "-S", "apple-tool:,apple:,codesign:", "-s", "-k", password, path)
        yield
    finally:
        try:
            if path.exists():
                run("Deleting signing keychain", SECURITY, "delete-keychain", path)
        finally:
            run("Restoring keychain list", SECURITY, "list-keychains", "-d", "user", "-s", *previous)


def prepare_profiles(app: Path, stage: Path, values: dict[str, str], ios: bool) -> None:
    def decode(role: str) -> dict:
        profile = materialize(stage / f"{role}.profile", values[f"BLAZER_APPLE_{role}_PROFILE_BASE64"])
        xml = run("Decoding provisioning profile", SECURITY, "cms", "-D", "-i", profile)
        return plistlib.loads(xml.encode("utf-8"))

    host, tunnel = decode("APP"), decode("TUNNEL")
    verify_pair(host, tunnel, values["BLAZER_APPLE_SIGN_IDENTITY"].upper(), ios, distribution=True)
    extension = app / (bundle.IOS_TUNNEL if ios else bundle.MAC_TUNNEL)
    for root, role, profile in [(app, "APP", host), (extension, "TUNNEL", tunnel)]:
        permissions = entitlements(profile, ios, role == "APP")
        (stage / f"{role}.plist").write_bytes(plistlib.dumps(permissions))
        embedded = "embedded.mobileprovision" if ios else "Contents/embedded.provisionprofile"
        shutil.copyfile(stage / f"{role}.profile", root / embedded)
    if not ios:
        team = host["TeamIdentifier"][0]
        run("Setting system extension service", "/usr/bin/plutil", "-insert",
            "NetworkExtension.NEMachServiceName", "-string", f"{team}.{bundle.MAC_EXTENSION}",
            extension / "Contents/Info.plist")


def sign_payload(payload: Path, lane: str, stage: Path, values: dict[str, str]) -> None:
    ios = lane == "ios-device"
    if lane == "macos-tunnel":
        run("Verifying signed helper", "/usr/bin/codesign", "--verify", "--strict",
            payload / bundle.MAC_HELPER)
    if lane != "macos-helper":
        prepare_profiles(payload, stage, values, ios)
    with temporary_keychain(stage, values):
        listing = run("Checking identity", SECURITY, "find-identity", "-v", "-p", "codesigning",
                      stage / "signing.keychain-db")
        fingerprint = identity_hash(values["BLAZER_APPLE_SIGN_IDENTITY"], listing, ios, distribution=True)
        command = ["/usr/bin/codesign", "--force", "--sign", fingerprint]
        if not ios:
            command.extend(["--options", "runtime", "--timestamp"])
        if lane == "macos-helper":
            run("Signing BlazeCore", *command, "--identifier", "blazecore", payload)
        else:
            observer = payload / (bundle.IOS_OBSERVER if ios else bundle.MAC_OBSERVER)
            extension = payload / (bundle.IOS_TUNNEL if ios else bundle.MAC_TUNNEL)
            run("Signing observer", *command, observer)
            if ios:
                command.append("--generate-entitlement-der")
            for root, role in [(extension, "TUNNEL"), (payload, "APP")]:
                run(f"Signing {role}", *command, "--entitlements", stage / f"{role}.plist", root)
    run("Verifying signed code", "/usr/bin/codesign", "--verify", "--deep", "--strict", payload)


def notarize(stage: Path, values: dict[str, str]) -> Path:
    app = stage / "signed/Blazer.app"
    submission = stage / "submission.zip"
    key = materialize(stage / "AuthKey.p8", values["BLAZER_NOTARY_KEY_BASE64"])

    def archive(destination: Path) -> None:
        run("Archiving Blazer", "ditto", "-c", "-k", "--keepParent", app, destination)

    archive(submission)
    status = run(
        "Notarization", "xcrun", "notarytool", "submit", submission,
        "--key", key, "--key-id", values["BLAZER_NOTARY_KEY_ID"],
        "--issuer", values["BLAZER_NOTARY_ISSUER_ID"], "--wait",
        "--timeout", "30m", "--output-format", "json",
    )
    key.unlink()
    response = json.loads(status)
    if not isinstance(response, dict) or response.get("status") != "Accepted":
        raise PackageError("Apple did not accept the macOS notarization submission.")
    run("Stapling ticket", "xcrun", "stapler", "staple", app)
    run("Validating ticket", "xcrun", "stapler", "validate", app)
    run("Checking signature", "codesign", "--verify", "--deep", "--strict", app)
    run("Checking Gatekeeper", "spctl", "--assess", "--type", "execute", app)
    result = stage / "Blazer.zip"
    archive(result)
    return result


def verify_internal_signature(path: Path, fingerprint: str) -> None:
    requirement = f'-R=certificate leaf = H"{fingerprint}" and certificate root = H"{fingerprint}"'
    run("Verifying Nightly certificate", "/usr/bin/codesign", "--verify", "--strict", requirement, path)


def internal_identity(keychain: Path, fingerprint: str, ios: bool) -> None:
    # Self-signed identities may be absent from the trusted-only (-v) listing.
    listing = run("Checking Nightly identity", SECURITY, "find-identity", "-p", "codesigning", keychain)
    platform = "iOS" if ios else "macOS"
    name = f"Blazer Nightly Internal {platform}"
    entries = re.findall(r'^\s*\d+\)\s+([A-Fa-f0-9]{40})\s+"([^"]+)"', listing, re.M)
    if (fingerprint, name) not in {(digest.upper(), cn) for digest, cn in entries}:
        raise PackageError("Expected the configured internal Nightly certificate for this platform.")


def sign_internal(payload: Path, lane: str, stage: Path, values: dict[str, str]) -> Path:
    ios = lane == "ios-device"
    fingerprint = values["BLAZER_APPLE_SIGN_IDENTITY"].upper()
    if lane == "macos-tunnel":
        # The app already embeds this signed helper's SHA-256. Never re-sign it here.
        verify_internal_signature(payload / bundle.MAC_HELPER, fingerprint)
    keychain = stage / "signing.keychain-db"
    with temporary_keychain(stage, values):
        internal_identity(keychain, fingerprint, ios)
        command = ["/usr/bin/codesign", "--force", "--sign", fingerprint,
                   "--keychain", str(keychain), "--timestamp=none"]
        if lane == "macos-helper":
            run("Signing Nightly helper", *command, "--identifier", "blazecore", payload)
            verify_internal_signature(payload, fingerprint)
            return payload
        observer = payload / (bundle.IOS_OBSERVER if ios else bundle.MAC_OBSERVER)
        extension = payload / (bundle.IOS_TUNNEL if ios else bundle.MAC_TUNNEL)
        for component in (observer, extension, payload):
            run("Signing Nightly component", *command, component)
            verify_internal_signature(component, fingerprint)
    run("Verifying Nightly bundle", "/usr/bin/codesign", "--verify", "--deep", "--strict", payload)
    if ios:
        return write_iphone_archive(payload)
    archive = stage / "Blazer.zip"
    run("Archiving Nightly app", "ditto", "-c", "-k", "--keepParent", payload, archive)
    return archive


def sign(args: argparse.Namespace) -> None:
    values = signing_inputs(args.lane, self_signed=args.self_signed)
    runner = Path(os.environ["RUNNER_TEMP"]).resolve(strict=True)
    validate_release(args, runner)
    with tempfile.TemporaryDirectory(dir=runner, prefix="blazer-sign-") as directory:
        stage = Path(directory)
        payload = bundle.prepare_input(args, stage, os.environ["GITHUB_SHA"])
        if args.self_signed:
            artifact = sign_internal(payload, args.lane, stage, values)
        else:
            sign_payload(payload, args.lane, stage, values)
            artifact = payload
            if args.lane == "ios-device":
                artifact = archive_iphone(payload)
            elif args.lane == "macos-tunnel":
                artifact = notarize(stage, values)
        if not artifact.is_file() or artifact.is_symlink() or artifact.stat().st_size == 0:
            raise PackageError("Missing signed package.")
        artifact.chmod(0o600)
        artifact.rename(args.output)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("lane", choices=("ios-device", "macos-tunnel", "macos-helper"))
    parser.add_argument("--channel", choices=("nightly", "stable"), required=True)
    parser.add_argument("--self-signed", action="store_true", help="Internal Nightly artifacts only")
    parser.add_argument("--version", default="")
    parser.add_argument("--build-number", default="")
    parser.add_argument("--bundle", type=Path, required=True)
    parser.add_argument("--sha256", required=True)
    parser.add_argument("--helper-sha256")
    parser.add_argument("--core-commit", required=True)
    parser.add_argument("--output", type=Path, required=True)
    signal.signal(signal.SIGTERM, signal.default_int_handler)
    try:
        sign(parser.parse_args())
    except PackageError as error:
        sys.exit(str(error))
    except (OSError, KeyError, ValueError, tarfile.TarError, KeyboardInterrupt):
        sys.exit("Apple signing failed or was interrupted. Check the runner and signing inputs.")


if __name__ == "__main__":
    main()
