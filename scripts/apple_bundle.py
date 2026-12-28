"""Validate and stage the release build before touching any signing material."""

from __future__ import annotations

import hashlib
import plistlib
import re
import shutil
import struct
import tarfile
from pathlib import Path, PurePosixPath
from typing import TYPE_CHECKING

from apple_package import APP_ID, PackageError

if TYPE_CHECKING:
    import argparse


MAC_EXTENSION = APP_ID + ".packet-tunnel"
MAC_TUNNEL = f"Contents/Library/SystemExtensions/{MAC_EXTENSION}.systemextension"
IOS_TUNNEL = "PlugIns/BlazerTunnel.appex"
IOS_OBSERVER = "Frameworks/BlazerObserver.framework"
MAC_OBSERVER = MAC_TUNNEL + "/Contents/Frameworks/libobserver_bridge.dylib"
MAC_HELPER = "Contents/MacOS/blazecore"


def check_digest(path: Path, expected: str) -> None:
    if not expected or not re.fullmatch("[0-9a-f]{64}", expected):
        raise PackageError("Expected the full lowercase SHA-256 from the producer job.")
    digest = hashlib.sha256()
    with path.open("rb") as file:
        while chunk := file.read(1024 * 1024):
            digest.update(chunk)
    if digest.hexdigest() != expected:
        raise PackageError("Artifact digest differs from the producer job.")


def check_binary(path: Path, library: bool = False) -> None:
    # Thin Mach-O for Apple Silicon / iPhone, executable or dynamically linked library.
    with path.open("rb") as file:
        header = file.read(32)
    if len(header) != 32:
        raise PackageError("Truncated Apple executable.")
    magic, cpu, _, kind = struct.unpack_from("<4I", header)
    if (magic, cpu, kind) != (0xFEEDFACF, 0x0100000C, 6 if library else 2):
        raise PackageError("Unexpected Mach-O architecture or file type.")


def bundle_layout(ios: bool) -> tuple[set[str], set[str], str]:
    if ios:
        files = {
            "Info.plist", IOS_TUNNEL + "/Info.plist", IOS_OBSERVER + "/Info.plist",
            "AppIcon60x60@2x.png", "AppIcon60x60@3x.png",
            "AppIcon76x76@2x~ipad.png", "AppIcon83.5x83.5@2x~ipad.png",
        }
        code = {"blazer", IOS_TUNNEL + "/BlazerTunnel", IOS_OBSERVER + "/BlazerObserver"}
        notices = "BlazeCoreLicenses/"
    else:
        files = {
            "Contents/Info.plist", MAC_TUNNEL + "/Contents/Info.plist", "Contents/Resources/Blazer.icns",
        }
        code = {"Contents/MacOS/blazer", MAC_TUNNEL + "/Contents/MacOS/" + MAC_EXTENSION,
                MAC_OBSERVER, MAC_HELPER}
        notices = "Contents/Resources/BlazeCoreLicenses/"
    files.update({notices + "LICENSE", notices + "THIRD_PARTY_NOTICES.md"})
    return files | code, code, notices + "licenses/"


def extract_app(archive: Path, app: Path, ios: bool) -> None:
    required, code, licenses = bundle_layout(ios)
    seen = set()
    budget = 1024 * 1024 * 1024
    with tarfile.open(archive, "r:gz") as source:
        for index, member in enumerate(source):
            path = PurePosixPath(member.name)
            if (
                index >= 2048 or not path.parts or path.parts[0] != "Blazer.app"
                or ".." in path.parts or "\\" in member.name or ":" in member.name
                or str(path) != member.name or member.name.casefold() in seen
            ):
                raise PackageError("Unsafe or duplicate Apple archive path.")
            seen.add(member.name.casefold())
            if member.isdir():
                continue
            name = path.relative_to("Blazer.app").as_posix()
            license_file = name.startswith(licenses)
            budget -= member.size
            if (
                not member.isfile() or member.issparse() or member.size <= 0 or budget < 0
                or not (name in required or license_file)
                or (name not in code and member.size > 16 * 1024 * 1024)
            ):
                raise PackageError("Unexpected Apple archive member.")
            # Create only regular files in our new private directory. Ignore all tar
            # metadata including owner, mode and any extended attributes.
            target = app / name
            target.parent.mkdir(parents=True, exist_ok=True)
            with source.extractfile(member) as data, target.open("xb") as file:
                shutil.copyfileobj(data, file)
            if name in code:
                check_binary(target, name in (MAC_OBSERVER, IOS_OBSERVER + "/BlazerObserver"))
                target.chmod(0o755)
            elif license_file:
                if "\0" in target.read_text(encoding="utf-8"):
                    raise PackageError("Unexpected binary license file.")
            required.discard(name)
    if required:
        raise PackageError("Incomplete Apple bundle.")


def check_metadata(app: Path, args: argparse.Namespace, commit: str) -> None:
    ios = args.lane == "ios-device"
    bundles = [(app if ios else app / "Contents", APP_ID, "blazer", "APPL")]
    if ios:
        bundles.extend([
            (app / IOS_TUNNEL, APP_ID + ".tunnel", "BlazerTunnel", "XPC!"),
            (app / IOS_OBSERVER, APP_ID + ".observer", "BlazerObserver", "FMWK"),
        ])
    else:
        bundles.append((app / MAC_TUNNEL / "Contents", MAC_EXTENSION, MAC_EXTENSION, "SYSX"))
        check_digest(app / MAC_HELPER, args.helper_sha256)
    for root, identifier, binary, kind in bundles:
        info = plistlib.loads((root / "Info.plist").read_bytes())
        expected = {
            "CFBundleIdentifier": identifier, "CFBundleExecutable": binary,
            "CFBundlePackageType": kind, "CFBundleVersion": args.build_number,
            "CFBundleShortVersionString": args.version + ".0",
        }
        if identifier == APP_ID:
            expected.update(BlazerCommit=commit, BlazeCoreCommit=args.core_commit, BlazerChannel=args.channel)
        if ios:
            expected["CFBundleSupportedPlatforms"] = ["iPhoneOS"]
        if not isinstance(info, dict):
            raise PackageError(f"{identifier} Info.plist must be a dictionary.")
        for key, value in expected.items():
            if info.get(key) != value:
                raise PackageError(f"{identifier} {key} does not match the release.")


def prepare_input(args: argparse.Namespace, stage: Path, commit: str) -> Path:
    source = args.bundle
    if (
        not source.is_absolute() or source.is_symlink() or not source.is_file()
        or not source.resolve().is_relative_to(stage.parent) or source.stat().st_nlink != 1
        or source.stat().st_size > 1024 * 1024 * 1024
    ):
        raise PackageError("Expected a regular release input in RUNNER_TEMP.")
    # Hash the private copy we actually consume, never reopen the downloaded path.
    payload = stage / "payload"
    shutil.copyfile(source, payload)
    check_digest(payload, args.sha256)
    if args.lane == "macos-helper":
        check_binary(payload)
        payload.chmod(0o755)
        return payload
    app = stage / "signed/Blazer.app"
    extract_app(payload, app, args.lane == "ios-device")
    check_metadata(app, args, commit)
    return app
