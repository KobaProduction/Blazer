package com.kobaproduction.blazer;

import android.app.Instrumentation;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.content.pm.Signature;
import android.os.Bundle;
import android.os.SystemClock;
import java.io.ByteArrayInputStream;
import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.IOException;
import java.lang.reflect.Field;
import java.net.URI;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.security.MessageDigest;
import java.util.Locale;
import org.json.JSONArray;
import org.json.JSONObject;

final class UpdateAcceptance {
    private static final String ROOT = "https://github.com/KobaProduction/Blazer/releases/download/";
    private static final String COMMIT = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    private static final String DIGEST = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    private static final String NIGHTLY = "Blazer-nightly-bbbbbbbbbbbb-11-android";

    static void run() throws Exception {
        checkSelection();
        checkManifest();
        checkDestinationsAndBytes();
    }

    /** An isolated AVD fixture with two APKs signed by the local debug key. */
    static void exerciseInstaller(Instrumentation instrumentation) throws Exception {
        var context = instrumentation.getTargetContext();
        var manager = context.getPackageManager();
        var apk = new File(context.getCacheDir(), "updater-fixture.apk");
        var archive = manager.getPackageArchiveInfo(apk.getAbsolutePath(), PackageManager.GET_META_DATA);
        UpdateChannel build = UpdateChannel.read(archive);
        require(build != null);
        StringBuilder digest = new StringBuilder();
        for (byte value : MessageDigest.getInstance("SHA-256").digest(Files.readAllBytes(apk.toPath()))) {
            digest.append(String.format(Locale.ROOT, "%02x", value & 255));
        }
        var asset = new UpdateFeed.Asset("updater-fixture.apk", URI.create(ROOT), apk.length(), digest.toString());
        var release = new UpdateFeed.Release(build.version(), build.name(), build.sequence(), build.commit(),
            (int) build.versionCode(), asset, ROOT);
        UpdateInstaller.validate(context, apk, release);
        var app = (MainActivity) instrumentation.startActivitySync(new Intent(Intent.ACTION_MAIN)
            .setClass(context, MainActivity.class).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
        AndroidUpdates updates = (AndroidUpdates) field(MainActivity.class, "updates").get(app);
        instrumentation.runOnMainSync(() -> ready(app, updates, apk, release));
        waitForPermission(instrumentation, app);
        instrumentation.runOnMainSync(() -> app.updateAction(2));
        report(instrumentation, "Verified APK submitted. Confirm or cancel in Android's installer.");
        long deadline = SystemClock.elapsedRealtime() + 90_000;
        while (SystemClock.elapsedRealtime() < deadline) {
            String status = updates.status();
            if (status.contains("\"cancelled\"")) return;
            if (status.contains("\"failed\"")) throw new AssertionError(status);
            Thread.sleep(100);
        }
        throw new AssertionError("Android installation was not confirmed or cancelled");
    }

    private static void ready(MainActivity app, AndroidUpdates updates, File apk, UpdateFeed.Release release) {
        try {
            field(AndroidUpdates.class, "staged").set(updates, apk);
            field(AndroidUpdates.class, "release").set(updates, release);
        } catch (ReflectiveOperationException error) {
            throw new AssertionError(error);
        }
        if (!app.getPackageManager().canRequestPackageInstalls()) app.updateAction(2);
    }

    private static void waitForPermission(Instrumentation instrumentation, MainActivity app) throws Exception {
        report(instrumentation, "Allow Blazer to install unknown apps in system settings if prompted, then return.");
        long deadline = SystemClock.elapsedRealtime() + 60_000;
        while (SystemClock.elapsedRealtime() < deadline) {
            if (app.getPackageManager().canRequestPackageInstalls() && app.hasWindowFocus()) return;
            Thread.sleep(100);
        }
        throw new AssertionError("User did not grant package installer permission");
    }

    private static Field field(Class<?> type, String name) throws NoSuchFieldException {
        Field field = type.getDeclaredField(name);
        field.setAccessible(true);
        return field;
    }

    private static void report(Instrumentation instrumentation, String text) {
        var message = new Bundle();
        message.putString("stream", text + "\n");
        instrumentation.sendStatus(0, message);
    }

    private static void checkSelection() throws Exception {
        var assets = new JSONArray()
            .put(asset(NIGHTLY + "-update.json", "uploaded"))
            .put(asset(NIGHTLY + ".apk", "uploaded"))
            .put(asset("Blazer-nightly-cccccccccccc-12-android-update.json", "uploaded"))
            .put(asset("Blazer-nightly-cccccccccccc-12-android.apk", "starter"));
        require(UpdateFeed.select(assets, "nightly", true).apk().name().equals(NIGHTLY + ".apk"));
        assets.put(asset("Blazer-nightly-dddddddddddd-12-android-update.json", "uploaded"));
        reject(() -> UpdateFeed.select(assets, "nightly", true));
    }

    private static void checkManifest() throws Exception {
        var assets = new JSONArray().put(asset(NIGHTLY + "-update.json", "uploaded"))
            .put(asset(NIGHTLY + ".apk", "uploaded"));
        UpdateFeed.Pair pair = UpdateFeed.select(assets, "nightly", true);
        String json = String.format(java.util.Locale.ROOT, """
            {"schema":2,"channel":"nightly","sequence":11,"version":"0.1","commit":"%s",
             "platform":"android","version_code":1003,
             "package":{"name":"%s.apk","size":3,"sha256":"%s"}}
            """, COMMIT, NIGHTLY, DIGEST);
        UpdateFeed.Release release = UpdateFeed.readManifest(UpdateFeed.parseManifest(json), pair, "nightly", "nightly");
        String old = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        require(release.newerThan(new UpdateChannel("nightly", "github", 10, old, "0.1", 1002)));
        require(!release.newerThan(new UpdateChannel("nightly", "github", 10, old, "0.1", 1004)));
        require(!release.newerThan(new UpdateChannel("stable", "github", 10, old, "0.1", 1002)));
        reject(() -> UpdateFeed.parseManifest(json.replace("\"schema\":2", "\"schema\":2,\"schema\":2")));
        reject(() -> UpdateFeed.readManifest(UpdateFeed.parseManifest(json.replace("\"android\"", "\"windows\"")),
            pair, "nightly", "nightly"));
    }

    private static void checkDestinationsAndBytes() throws Exception {
        URI url = URI.create(ROOT + "nightly/" + NIGHTLY + ".apk");
        require(UpdateFeed.redirect(url, "https://release-assets.githubusercontent.com/file").getScheme().equals("https"));
        reject(() -> UpdateFeed.redirect(url, "http://release-assets.githubusercontent.com/file"));
        reject(() -> UpdateFeed.redirect(url, "https://github.com.example.com/file"));
        var apk = new UpdateFeed.Asset(NIGHTLY + ".apk", url, 3, DIGEST);
        var output = new ByteArrayOutputStream();
        UpdateFeed.verifyCopy(input("abc"), output, apk);
        require(output.toString("UTF-8").equals("abc"));
        reject(() -> UpdateFeed.verifyCopy(input("abd"), new ByteArrayOutputStream(), apk));
        reject(() -> UpdateFeed.verifyCopy(input("abcd"), new ByteArrayOutputStream(), apk));
        Signature[] installed = {new Signature(new byte[] {1})};
        require(UpdateInstaller.sameSigners(installed, installed.clone()));
        require(!UpdateInstaller.sameSigners(installed, new Signature[] {new Signature(new byte[] {2})}));
    }

    private static ByteArrayInputStream input(String text) {
        return new ByteArrayInputStream(text.getBytes(StandardCharsets.UTF_8));
    }

    private static JSONObject asset(String name, String state) throws Exception {
        return new JSONObject().put("name", name).put("state", state).put("size", 3)
            .put("digest", "sha256:" + DIGEST).put("browser_download_url", ROOT + "nightly/" + name);
    }

    private interface Fixture {
        void run() throws Exception;
    }

    private static void reject(Fixture fixture) throws Exception {
        try {
            fixture.run();
        } catch (IOException expected) {
            return;
        }
        throw new AssertionError("invalid Android update accepted");
    }

    private static void require(boolean value) {
        if (!value) throw new AssertionError("Android updater fixture failed");
    }

    private UpdateAcceptance() {}
}
