"""Portable packaging tests. No signing certificates or Apple SDK required."""

import hashlib
import plistlib
import tempfile
import unittest
import zipfile
from datetime import datetime, timedelta, timezone
from pathlib import Path

import apple_package as package


TEAM = "ABCDEFG123"
CERT = b"fixture-certificate"
FINGERPRINT = hashlib.sha1(CERT).hexdigest().upper()


def profile(suffix: str, ios: bool = True, team: str = TEAM) -> dict:
    key = "application-identifier" if ios else "com.apple.application-identifier"
    entitlement = "packet-tunnel-provider" if ios else "packet-tunnel-provider-systemextension"
    return {
        "TeamIdentifier": [team],
        "Entitlements": {
            package.TEAM_KEY: team,
            key: f"{team}.{package.APP_ID}{suffix}",
            package.NETWORK_KEY: [entitlement],
            package.INSTALL_KEY: True,
            "keychain-access-groups": [team + ".*"],
        },
        "DeveloperCertificates": [CERT],
        "ExpirationDate": datetime.now(timezone.utc) + timedelta(days=1),
        "ProvisionedDevices": ["test-device"],
    }


class SigningTests(unittest.TestCase):
    def test_select_unambiguous_identity(self):
        listing = f'  1) {FINGERPRINT} "Apple Development: Test"\n'
        self.assertEqual(package.identity_hash("Apple Development: Test", listing, True), FINGERPRINT)
        with self.assertRaises(package.PackageError):
            package.identity_hash("Apple Development: Test", listing * 2, True)
        with self.assertRaises(package.PackageError):
            package.identity_hash(FINGERPRINT, listing, False)

    def test_distribution_rejects_development_and_device_lists_on_mac(self):
        listing = f'  1) {FINGERPRINT} "Apple Development: Test"\n'
        with self.assertRaises(package.PackageError):
            package.identity_hash(FINGERPRINT, listing, True, distribution=True)
        distribution = listing.replace("Development", "Distribution")
        self.assertEqual(package.identity_hash(FINGERPRINT, distribution, True, True), FINGERPRINT)
        app, tunnel = profile(""), profile(".tunnel")
        package.verify_pair(app, tunnel, FINGERPRINT, True, distribution=True)
        app["Entitlements"]["get-task-allow"] = True
        with self.assertRaises(package.PackageError):
            package.verify_pair(app, tunnel, FINGERPRINT, True, distribution=True)
        app, tunnel = profile("", False), profile(".packet-tunnel", False)
        with self.assertRaises(package.PackageError):
            package.verify_pair(app, tunnel, FINGERPRINT, False, distribution=True)
        del app["ProvisionedDevices"], tunnel["ProvisionedDevices"]
        package.verify_pair(app, tunnel, FINGERPRINT, False, distribution=True)

    def test_ios_pair_authorizes_only_bundle_specific_keys(self):
        app, tunnel = profile(""), profile(".tunnel")
        package.verify_pair(app, tunnel, FINGERPRINT, True)
        entitlements = package.entitlements(app, True, True)
        self.assertEqual(entitlements["keychain-access-groups"], [TEAM + "." + package.APP_ID])
        self.assertNotIn(package.INSTALL_KEY, entitlements)

    def test_reject_incompatible_profiles(self):
        for change in [
            {"ProvisionedDevices": ["different-device"]},
            {"ProvisionedDevices": []},
            {"DeveloperCertificates": [b"different-certificate"]},
            {"ExpirationDate": datetime(2000, 1, 1)},
            {"Entitlements": profile("")["Entitlements"]},
            profile(".tunnel", team="XXXXXXXXXX"),
            profile(".tunnel", ios=False),
        ]:
            with self.subTest(fields=list(change)), self.assertRaises(package.PackageError):
                package.verify_pair(profile(""), {**profile(".tunnel"), **change}, FINGERPRINT, True)
        for key in [package.NETWORK_KEY, "keychain-access-groups"]:
            invalid = profile("")
            del invalid["Entitlements"][key]
            with self.subTest(key=key), self.assertRaises(package.PackageError):
                package.verify_pair(invalid, profile(".tunnel"), FINGERPRINT, True)

    def test_mac_install_permission_only_in_host(self):
        app, tunnel = profile("", False), profile(".packet-tunnel", False)
        package.verify_pair(app, tunnel, FINGERPRINT, False)
        self.assertNotIn(package.INSTALL_KEY, package.entitlements(tunnel, False, False))
        del app["Entitlements"][package.INSTALL_KEY]
        with self.assertRaises(package.PackageError):
            package.verify_pair(app, tunnel, FINGERPRINT, False)


class IpaTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.app = Path(directory.name) / "Blazer.app"
        self.tunnel = self.app / "PlugIns/BlazerTunnel.appex"
        self.observer = self.app / "Frameworks/BlazerObserver.framework"
        for root, suffix, binary, kind in [
            (self.app, "", "blazer", "APPL"),
            (self.tunnel, ".tunnel", "BlazerTunnel", "XPC!"),
            (self.observer, ".observer", "BlazerObserver", "FMWK"),
        ]:
            info = {
                "CFBundleIdentifier": package.APP_ID + suffix,
                "CFBundleExecutable": binary,
                "CFBundlePackageType": kind,
                "CFBundleShortVersionString": "0.2.0",
                "CFBundleVersion": "7",
                "CFBundleSupportedPlatforms": ["iPhoneOS"],
            }
            (root / "_CodeSignature").mkdir(parents=True)
            (root / "_CodeSignature/CodeResources").write_bytes(b"fixture")
            (root / "Info.plist").write_bytes(plistlib.dumps(info))
            (root / binary).write_bytes(b"fixture")
            (root / binary).chmod(0o755)
            if kind != "FMWK":
                (root / "embedded.mobileprovision").write_bytes(b"fixture")

    def test_ipa_contains_only_the_app_tree(self):
        (self.app.parent / "APP.plist").write_bytes(b"staging")
        with zipfile.ZipFile(package.archive_iphone(self.app)) as archive:
            root = "Payload/Blazer.app/"
            self.assertTrue(all(name.startswith(root) for name in archive.namelist()))
            self.assertIn(root + "Frameworks/BlazerObserver.framework/BlazerObserver", archive.namelist())
            self.assertIn(root + "PlugIns/BlazerTunnel.appex/BlazerTunnel", archive.namelist())
            self.assertNotIn(root + "APP.plist", archive.namelist())

    def test_reject_wrong_build_number_or_simulator(self):
        path = self.tunnel / "Info.plist"
        info = plistlib.loads(path.read_bytes())
        for change in [{"CFBundleVersion": "8"}, {"CFBundleSupportedPlatforms": ["iPhoneSimulator"]}]:
            path.write_bytes(plistlib.dumps({**info, **change}))
            with self.assertRaises(package.PackageError):
                package.archive_iphone(self.app)

    def test_reject_missing_nested_profile(self):
        (self.tunnel / "embedded.mobileprovision").unlink()
        with self.assertRaises(package.PackageError):
            package.archive_iphone(self.app)


if __name__ == "__main__":
    unittest.main()
