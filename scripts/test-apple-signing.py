"""Portable CI signing tests with fake credentials and no native tool execution."""

import argparse
import base64
import hashlib
import importlib.util
import io
import os
import plistlib
import struct
import subprocess
import tarfile
import tempfile
import unittest
import zipfile
from datetime import datetime
from pathlib import Path
from unittest.mock import patch

import apple_bundle as bundle
from apple_package import APP_ID, INSTALL_KEY, NETWORK_KEY, TEAM_KEY, PackageError

spec = importlib.util.spec_from_file_location("signing", Path(__file__).with_name("sign-apple-ci.py"))
signing = importlib.util.module_from_spec(spec)
spec.loader.exec_module(signing)

SHA = "1" * 40
CORE = "2" * 40
KEY = base64.b64encode(b"fixture signing data").decode("ascii")


CERT = b"fixture-certificate"
FINGERPRINT = hashlib.sha1(CERT).hexdigest().upper()
TEAM = "ABCDEFG123"


def binary(library=False):
    return struct.pack("<8I", 0xFEEDFACF, 0x0100000C, 0, 6 if library else 2, 0, 0, 0, 0)


def profile(ios, app):
    identifier = APP_ID if app else (APP_ID + ".tunnel" if ios else bundle.MAC_EXTENSION)
    key = "application-identifier" if ios else "com.apple.application-identifier"
    entitlement = "packet-tunnel-provider" if ios else "packet-tunnel-provider-systemextension"
    return plistlib.dumps({
        "TeamIdentifier": [TEAM], "DeveloperCertificates": [CERT], "ExpirationDate": datetime(2100, 1, 1),
        "ProvisionedDevices": ["fixture"] if ios else [],
        "Entitlements": {
            TEAM_KEY: TEAM, key: TEAM + "." + identifier, NETWORK_KEY: [entitlement],
            INSTALL_KEY: True, "keychain-access-groups": [TEAM + ".*"],
        },
    })


def metadata(name, ios, channel):
    identifier, executable, kind = APP_ID, "blazer", "APPL"
    if name.startswith(bundle.IOS_OBSERVER):
        identifier, executable, kind = APP_ID + ".observer", "BlazerObserver", "FMWK"
    if name.startswith(bundle.IOS_TUNNEL):
        identifier, executable, kind = APP_ID + ".tunnel", "BlazerTunnel", "XPC!"
    if name.startswith(bundle.MAC_TUNNEL):
        identifier, executable, kind = bundle.MAC_EXTENSION, bundle.MAC_EXTENSION, "SYSX"
    return plistlib.dumps({
        "CFBundleIdentifier": identifier, "CFBundleExecutable": executable, "CFBundlePackageType": kind,
        "CFBundleVersion": "7", "CFBundleShortVersionString": "0.2.0",
        "CFBundleSupportedPlatforms": ["iPhoneOS" if ios else "MacOSX"],
        "BlazerCommit": SHA, "BlazeCoreCommit": CORE, "BlazerChannel": channel,
    })


class SigningTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.runner = Path(directory.name).resolve()
        self.args = argparse.Namespace(
            channel="nightly", self_signed=False, lane="ios-device", version="0.2", build_number="7",
            core_commit=CORE, output=self.runner / "Blazer.ipa",
        )
        self.env = {
            "GITHUB_ACTIONS": "true", "RUNNER_TEMP": str(self.runner),
            "GITHUB_REPOSITORY": "KobaProduction/Blazer", "GITHUB_SHA": SHA,
            "GITHUB_REF": "refs/heads/main", "BLAZER_NIGHTLY_REVISION": "3",
            "BLAZER_RELEASE_SEQUENCE": "42", "BLAZER_APPLE_P12_BASE64": KEY,
            "BLAZER_APPLE_P12_PASSWORD": "fake-secret", "BLAZER_APPLE_SIGN_IDENTITY": FINGERPRINT,
            "BLAZER_APPLE_APP_PROFILE_BASE64": KEY, "BLAZER_APPLE_TUNNEL_PROFILE_BASE64": KEY,
            "BLAZER_NOTARY_KEY_BASE64": KEY, "BLAZER_NOTARY_KEY_ID": "TEST",
            "BLAZER_NOTARY_ISSUER_ID": "issuer",
        }
        self.calls = []
        self.failure = ""
        self.accept = True
        self.args.bundle = self.runner / "input.tar.gz"
        self.args.helper_sha256 = hashlib.sha256(binary()).hexdigest()
        self.make_archive()

    def make_archive(self, extra=None, app_platforms=None):
        ios = self.args.lane == "ios-device"
        files, code, _ = bundle.bundle_layout(ios)
        with tarfile.open(self.args.bundle, "w:gz") as archive:
            for name in sorted(files):
                content = b"fixture"
                if name in code:
                    content = binary(name.endswith(("BlazerObserver", ".dylib")))
                elif name.endswith(".plist"):
                    content = metadata(name, ios, self.args.channel)
                if name == "Info.plist" and app_platforms is not None:
                    info = plistlib.loads(content)
                    info["CFBundleSupportedPlatforms"] = app_platforms
                    content = plistlib.dumps(info)
                info = tarfile.TarInfo("Blazer.app/" + name)
                info.size = len(content)
                archive.addfile(info, io.BytesIO(content))
            if extra:
                archive.addfile(extra)
        self.args.sha256 = hashlib.sha256(self.args.bundle.read_bytes()).hexdigest()

    def outputs(self):
        return [path for path in self.runner.iterdir() if path != self.args.bundle]

    def fake_run(self, command, **options):
        self.calls.append(command)
        self.assertNotIn("BLAZER_APPLE_P12_PASSWORD", os.environ)
        self.assertNotIn("BLAZER_NOTARY_KEY_BASE64", os.environ)
        self.assertEqual(options["stderr"], subprocess.DEVNULL)
        self.assertIn(command[0], ("git", signing.SECURITY, "ditto", "xcrun", "/usr/bin/codesign",
                                   "codesign", "spctl", "/usr/bin/plutil"))
        ios = self.args.lane == "ios-device"
        stdout = b""
        if command[0] == "git" and "rev-parse" in command:
            stdout = SHA.encode()
        elif command[1] == "list-keychains" and "-s" not in command:
            stdout = b'"/original/login keychain-db"\n"/other"'
        elif command[1] == "create-keychain":
            command[-1].touch()
        elif command[1] == "find-identity":
            name = "Apple Distribution" if ios else "Developer ID Application"
            if "-v" not in command:
                platform = "iOS" if ios else "macOS"
                stdout = f'  1) {FINGERPRINT} "Blazer Nightly Internal {platform}"'.encode()
            else:
                stdout = f'  1) {FINGERPRINT} "{name}: Test"'.encode()
        elif command[1] == "cms":
            stdout = profile(ios, command[-1].name == "APP.profile")
        elif "--sign" in command and command[-1].is_dir():
            directory = command[-1] / "_CodeSignature"
            directory.mkdir()
            (directory / "CodeResources").write_bytes(b"fixture")
        elif command[0] == "ditto":
            command[-1].write_bytes(b"zip")
        elif command[1] == "notarytool":
            self.assertTrue(command[command.index("--key") + 1].is_file())
            stdout = b'{"status":"Accepted"}' if self.accept else b'{"status":"Invalid"}'
        if self.failure == "interrupt" and "--sign" in command:
            raise KeyboardInterrupt
        if self.failure and self.failure in command:
            return subprocess.CompletedProcess(command, 1, b"fake-secret")
        return subprocess.CompletedProcess(command, 0, stdout)

    def invoke(self):
        with patch.dict(os.environ, self.env, clear=True), patch.object(
            signing.sys, "platform", "darwin"
        ), patch.object(signing.subprocess, "run", self.fake_run):
            signing.sign(self.args)

    def macos(self):
        self.args.channel = "stable"
        self.args.lane = "macos-tunnel"
        self.args.output = self.runner / "Blazer.zip"
        self.env["GITHUB_REF"] = "refs/tags/v0.2"
        self.make_archive()

    def assert_restored(self):
        index = next(i for i, cmd in enumerate(self.calls) if cmd[1] == "delete-keychain")
        self.assertEqual(self.calls[index + 1][1:], (
            "list-keychains", "-d", "user", "-s", "/original/login keychain-db", "/other",
        ))

    def internal_nightly(self):
        self.args.self_signed = True
        self.env = {k: v for k, v in self.env.items() if "PROFILE" not in k and "NOTARY" not in k}

    def assert_internal_signatures(self, signed, verified):
        self.assert_restored()
        self.assertEqual(self.outputs(), [self.args.output])
        commands = [cmd for cmd in self.calls if "--sign" in cmd]
        self.assertEqual(len(commands), signed)
        for command in commands:
            self.assertIn("--keychain", command)
            self.assertIn("--timestamp=none", command)
            self.assertNotIn("--entitlements", command)
            self.assertEqual(command[command.index("--sign") + 1], FINGERPRINT)
        rule = f'-R=certificate leaf = H"{FINGERPRINT}" and certificate root = H"{FINGERPRINT}"'
        self.assertEqual(sum(rule in cmd for cmd in self.calls), verified)
        for command in self.calls:
            for forbidden in ("cms", "notarytool", "stapler", "spctl", "add-trusted-cert"):
                self.assertNotIn(forbidden, command)

    def test_internal_iphone_signs_without_provisioning(self):
        self.internal_nightly()
        self.invoke()
        self.assert_internal_signatures(3, 3)
        with zipfile.ZipFile(self.args.output) as ipa:
            self.assertFalse(any(name.endswith("mobileprovision") for name in ipa.namelist()))
            self.assertEqual(sum(name.endswith("_CodeSignature/CodeResources") for name in ipa.namelist()), 3)

    def test_internal_macos_helper_signed_once(self):
        self.internal_nightly()
        self.args.lane = "macos-helper"
        self.args.output = self.runner / "blazecore-signed"
        self.args.bundle.write_bytes(binary())
        self.args.sha256 = self.args.helper_sha256
        self.invoke()
        self.assert_internal_signatures(1, 1)

    def test_internal_macos_preserves_signed_helper(self):
        self.internal_nightly()
        self.args.lane = "macos-tunnel"
        self.args.output = self.runner / "Blazer.zip"
        self.make_archive()
        self.invoke()
        self.assert_internal_signatures(3, 4)
        helper = [cmd for cmd in self.calls if str(cmd[-1]).endswith("blazecore")]
        self.assertEqual(len(helper), 1)
        self.assertIn("--verify", helper[0])

    def test_internal_signing_denies_release_inputs_and_stable(self):
        self.args.self_signed = True
        with self.assertRaises(PackageError):
            self.invoke()
        self.internal_nightly()
        self.macos()
        with self.assertRaises(PackageError):
            self.invoke()
        self.assertEqual(self.calls, [])

    def test_internal_signing_denies_wrong_certificate_and_verification_failure(self):
        self.internal_nightly()
        self.env["BLAZER_APPLE_SIGN_IDENTITY"] = "D" * 40
        with self.assertRaises(PackageError):
            self.invoke()
        self.assertFalse(any("--sign" in command for command in self.calls))
        self.env["BLAZER_APPLE_SIGN_IDENTITY"] = FINGERPRINT
        self.failure = "--verify"
        with self.assertRaises(PackageError):
            self.invoke()
        self.assertEqual(self.outputs(), [])

    def test_device_rejects_simulator_metadata_before_keychain_creation(self):
        for internal in (False, True):
            if internal:
                self.internal_nightly()
            for platforms in (["iPhoneSimulator"], ["iPhoneOS", "iPhoneSimulator"]):
                with self.subTest(internal=internal, platforms=platforms):
                    self.make_archive(app_platforms=platforms)
                    with self.assertRaisesRegex(PackageError, "CFBundleSupportedPlatforms"):
                        self.invoke()
        self.assertFalse(any("create-keychain" in command for command in self.calls))
        self.assertEqual(self.outputs(), [])

    def test_nightly_ipa_and_cleanup(self):
        self.invoke()
        self.assert_restored()
        self.assertEqual(self.outputs(), [self.args.output])
        with zipfile.ZipFile(self.args.output) as ipa:
            self.assertIn("Payload/Blazer.app/embedded.mobileprovision", ipa.namelist())

    def test_stable_zip_after_notarization(self):
        self.macos()
        self.invoke()
        self.assertEqual([cmd[0] for cmd in self.calls[-7:]],
                         ["ditto", "xcrun", "xcrun", "xcrun", "codesign", "spctl", "ditto"])
        self.assertEqual(self.calls[-5][2], "staple")
        self.assertEqual(self.calls[-4][2], "validate")
        self.assertEqual(self.outputs(), [self.args.output])

    def test_failure_removes_credentials_and_restores_keychain_list(self):
        for failure in ("import", "set-key-partition-list", "--sign", "delete-keychain"):
            with self.subTest(failure=failure):
                self.failure = failure
                with self.assertRaises(PackageError) as error:
                    self.invoke()
                self.assertNotIn("fake-secret", str(error.exception))
                self.assert_restored()
                self.assertEqual(self.outputs(), [])

    def test_rejection_prevents_output(self):
        self.macos()
        self.accept = False
        with self.assertRaises(PackageError):
            self.invoke()
        self.assertEqual(self.calls[-1][1], "notarytool")
        self.assertEqual(self.outputs(), [])

    def test_macos_helper_uses_only_the_certificate(self):
        self.args.lane = "macos-helper"
        self.args.output = self.runner / "blazecore-signed"
        self.args.bundle.write_bytes(binary())
        self.args.sha256 = self.args.helper_sha256
        self.env = {k: v for k, v in self.env.items() if "PROFILE" not in k and "NOTARY" not in k}
        self.invoke()
        self.assert_restored()
        self.assertEqual(self.outputs(), [self.args.output])
        self.assertEqual(sum("--sign" in cmd for cmd in self.calls), 1)

    def test_interrupt_restores_keychain(self):
        self.failure = "interrupt"
        with self.assertRaises(KeyboardInterrupt):
            self.invoke()
        self.assert_restored()
        self.assertEqual(self.outputs(), [])

    def test_archive_rejects_traversal_links_duplicates_and_unexpected_files(self):
        for name, kind in [
            ("Blazer.app/../escape", tarfile.REGTYPE),
            ("/tmp/absolute", tarfile.REGTYPE),
            ("Blazer.app/evil", tarfile.REGTYPE),
            ("Blazer.app/Info.plist", tarfile.REGTYPE),
            ("Blazer.app/BlazeCoreLicenses/licenses/a", tarfile.SYMTYPE),
            ("Blazer.app/BlazeCoreLicenses/licenses/a", tarfile.LNKTYPE),
        ]:
            with self.subTest(name=name, kind=kind):
                extra = tarfile.TarInfo(name)
                extra.type = kind
                extra.linkname = "../outside"
                self.make_archive(extra)
                with self.assertRaises(PackageError):
                    self.invoke()
        self.assertFalse(any("create-keychain" in command for command in self.calls))

    def test_wrong_archive_or_signed_helper_digest(self):
        self.macos()
        self.args.sha256 = "0" * 64
        with self.assertRaises(PackageError):
            self.invoke()
        self.make_archive()
        self.args.helper_sha256 = "0" * 64
        with self.assertRaises(PackageError):
            self.invoke()
        self.assertFalse(any("create-keychain" in command for command in self.calls))

    def test_mismatch_refuses_signing_before_keychain_creation(self):
        for key, value in (
            ("GITHUB_REF", "refs/heads/feature"),
            ("GITHUB_SHA", CORE),
            ("BLAZER_APPLE_SIGN_IDENTITY", "short"),
            ("BLAZER_APPLE_APP_PROFILE_BASE64", "!invalid!"),
            ("BLAZER_APPLE_P12_PASSWORD", ""),
        ):
            with self.subTest(key=key), patch.dict(self.env, {key: value}):
                with self.assertRaises(PackageError):
                    self.invoke()
        self.args.core_commit = SHA
        with self.assertRaises(PackageError):
            self.invoke()
        self.assertFalse(any("create-keychain" in command for command in self.calls))
        self.assertEqual(self.outputs(), [])


if __name__ == "__main__":
    unittest.main()
