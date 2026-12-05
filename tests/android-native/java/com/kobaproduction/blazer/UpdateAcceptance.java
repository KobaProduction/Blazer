package com.kobaproduction.blazer;

import android.app.Instrumentation;
import android.content.Context;
import android.content.Intent;
import android.content.pm.ApplicationInfo;
import android.content.pm.PackageInfo;
import android.content.pm.PackageManager;
import android.content.pm.Signature;
import android.os.Bundle;
import android.os.SystemClock;
import java.io.BufferedInputStream;
import java.io.ByteArrayInputStream;
import java.io.ByteArrayOutputStream;
import java.io.DataInputStream;
import java.io.File;
import java.io.IOException;
import java.io.InputStream;
import java.lang.reflect.Field;
import java.net.HttpURLConnection;
import java.net.InetAddress;
import java.net.InetSocketAddress;
import java.net.ServerSocket;
import java.net.Socket;
import java.net.URI;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.security.MessageDigest;
import java.util.Arrays;
import java.util.List;
import java.util.Locale;
import java.util.concurrent.atomic.AtomicReference;
import org.json.JSONArray;
import org.json.JSONObject;

final class UpdateAcceptance {
    private static final String ROOT = "https://github.com/KobaProduction/Blazer/releases/download/";
    private static final String COMMIT = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    private static final String DIGEST = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    private static final String NIGHTLY = "Blazer-nightly-0.1.2-android";
    private static final String PREVIOUS_COMMIT = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    private static final String RELEASES = "https://api.github.com/repos/KobaProduction/Blazer/releases/";
    private static final URI CDN = URI.create("https://release-assets.githubusercontent.com/fixture.apk");

    static void run(Context context) throws Exception {
        checkSelection();
        checkManifest();
        checkPackageIdentity();
        checkDestinationsAndBytes();
        File source = new File(context.getApplicationInfo().sourceDir);
        UpdateChannel installed = new UpdateChannel("nightly", "github", 10, 1, PREVIOUS_COMMIT, "0.1", 1002);
        UpdateChannel next = new UpdateChannel("nightly", "github", 11, 2, COMMIT, "0.1", 1003);
        Download result = checkDownload(context, source, installed, next);
        require(result.apk.delete());
    }

    /** An isolated AVD fixture with two APKs signed by the local debug key. */
    static void exerciseInstaller(Instrumentation instrumentation) throws Exception {
        var context = instrumentation.getTargetContext();
        var manager = context.getPackageManager();
        var source = new File(context.getCacheDir(), "updater-fixture.apk");
        var archive = manager.getPackageArchiveInfo(source.getAbsolutePath(), PackageManager.GET_META_DATA);
        require(archive != null);
        UpdateChannel build = UpdateChannel.read(archive);
        require(build != null);
        Download result = checkDownload(context, source, UpdateChannel.installed(context), build);
        require(source.delete());
        File apk = result.apk;
        UpdateFeed.Release release = result.release;
        UpdateInstaller.validate(context, apk, release);
        var app = (MainActivity) instrumentation.startActivitySync(new Intent(Intent.ACTION_MAIN)
            .setClass(context, MainActivity.class).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
        AndroidUpdates updates = (AndroidUpdates) field(MainActivity.class, "updates").get(app);
        instrumentation.runOnMainSync(() -> ready(app, updates, apk, release));
        waitForPermission(instrumentation, app);
        instrumentation.runOnMainSync(() -> app.updateAction(2));
        report(instrumentation, "Downloaded and verified APK submitted. Confirm or cancel in Android's installer.");
        long deadline = SystemClock.elapsedRealtime() + 90_000;
        while (SystemClock.elapsedRealtime() < deadline) {
            String status = updates.status();
            if (status.contains("\"cancelled\"")) return;
            if (status.contains("\"failed\"")) throw new AssertionError(status);
            Thread.sleep(100);
        }
        throw new AssertionError("Android installation was not confirmed or cancelled");
    }

    private record Download(File apk, UpdateFeed.Release release) {}

    private static Download checkDownload(Context context, File source, UpdateChannel installed, UpdateChannel next)
        throws Exception {
        require(installed != null && installed.name().equals(next.name()));
        byte[] bytes = Files.readAllBytes(source.toPath());
        String tag = next.nightly() ? "nightly" : "v" + next.version();
        String identity = next.nightly()
            ? "nightly-" + next.version() + "." + next.revision()
            : next.version();
        String stem = "Blazer-" + identity + "-android";
        JSONObject apk = asset(stem + ".apk", tag, bytes);
        byte[] manifest = manifest(next, apk);
        JSONObject metadata = asset("release-manifest.json", tag, manifest);
        byte[] listing = new JSONObject().put("tag_name", tag).put("draft", false).put("prerelease", next.nightly())
            .put("assets", new JSONArray().put(apk).put(metadata)).toString().getBytes(StandardCharsets.UTF_8);
        URI endpoint = URI.create(RELEASES + (next.nightly() ? "tags/nightly" : "latest"));
        List<Response> responses = Arrays.asList(
            new Response(endpoint, 200, null, listing),
            new Response(URI.create(metadata.getString("browser_download_url")), 200, null, manifest),
            new Response(URI.create(apk.getString("browser_download_url")), 302, CDN, new byte[0]),
            new Response(CDN, 200, null, bytes));
        try (var server = new ServerSocket(0, 1, InetAddress.getByName("127.0.0.1"))) {
            server.setSoTimeout(10_000);
            var failure = new AtomicReference<Exception>();
            Thread responder = new Thread(() -> serve(server, responses, failure), "blazer-update-test");
            responder.start();
            return download(context, installed, next, server.getLocalPort(), responder, failure);
        }
    }

    private static Download download(Context context, UpdateChannel installed, UpdateChannel next, int port, Thread responder,
                                     AtomicReference<Exception> failure) throws Exception {
        UpdateFeed.OpenConnection connector = url -> new LoopbackConnection(url, port);
        UpdateFeed.Release release = UpdateFeed.check(installed, connector).update();
        require(release != null && release.versionCode() == next.versionCode() && release.commit().equals(next.commit()));
        require(release.display().equals(next.nightly()
            ? "Nightly " + next.version() + "." + next.revision()
            : next.version() + " · Stable"));
        File downloaded = File.createTempFile("updater-network-", ".apk", context.getCacheDir());
        try {
            long[] progress = {0};
            UpdateFeed.download(release.apk(), downloaded, copied -> progress[0] = copied, connector);
            require(progress[0] == release.apk().size() && downloaded.length() == release.apk().size());
            require(digest(Files.readAllBytes(downloaded.toPath())).equals(release.apk().sha256()));
            responder.join(10_000);
            if (failure.get() != null) throw failure.get();
            require(!responder.isAlive());
            return new Download(downloaded, release);
        } catch (Exception | AssertionError failed) {
            downloaded.delete();
            throw failed;
        }
    }

    private static byte[] manifest(UpdateChannel build, JSONObject apk) throws Exception {
        JSONObject packageMetadata = new JSONObject().put("name", apk.getString("name"))
            .put("size", apk.getLong("size")).put("sha256", apk.getString("digest").substring(7))
            .put("version_code", build.versionCode());
        return new JSONObject().put("schema", 3).put("channel", build.name())
            .put("sequence", build.sequence()).put("version", build.version()).put("commit", build.commit())
            .put("packages", new JSONObject().put("android", packageMetadata))
            .toString().getBytes(StandardCharsets.UTF_8);
    }

    private static String digest(byte[] bytes) throws Exception {
        StringBuilder result = new StringBuilder();
        for (byte value : MessageDigest.getInstance("SHA-256").digest(bytes)) {
            result.append(String.format(Locale.ROOT, "%02x", value & 255));
        }
        return result.toString();
    }

    private record Response(URI url, int status, URI redirect, byte[] body) {
        void send(Socket socket) throws IOException {
            socket.setSoTimeout(10_000);
            var request = new DataInputStream(new BufferedInputStream(socket.getInputStream()));
            String line = request.readLine();
            if (!("GET " + url + " HTTP/1.1").equals(line)) throw new IOException("Unexpected fixture request " + line);
            while ((line = request.readLine()) != null && !line.isEmpty()) { }
            String headers = "HTTP/1.1 " + status + " Fixture\r\nContent-Length: " + body.length
                + "\r\nConnection: close\r\n" + (redirect == null ? "" : "Location: " + redirect + "\r\n") + "\r\n";
            socket.getOutputStream().write(headers.getBytes(StandardCharsets.US_ASCII));
            socket.getOutputStream().write(body);
        }
    }

    private static void serve(ServerSocket server, List<Response> responses, AtomicReference<Exception> failure) {
        try {
            for (Response response : responses) {
                try (Socket client = server.accept()) { response.send(client); }
            }
        } catch (IOException error) {
            failure.set(error);
        }
    }

    // Only instrumentation uses this connection. It preserves the updater's requested GitHub URL
    // in the HTTP request target while sending the bytes to an in-process loopback peer.
    private static final class LoopbackConnection extends HttpURLConnection {
        private final int port;
        private Socket socket;
        private DataInputStream input;
        private String location;

        LoopbackConnection(URI url, int port) throws IOException {
            super(url.toURL());
            this.port = port;
        }

        @Override public void connect() throws IOException {
            if (connected) return;
            socket = new Socket();
            socket.connect(new InetSocketAddress("127.0.0.1", port), getConnectTimeout());
            socket.setSoTimeout(getReadTimeout());
            String headers = getRequestMethod() + " " + url + " HTTP/1.1\r\nHost: " + url.getHost()
                + "\r\nAccept: " + getRequestProperty("Accept") + "\r\nConnection: close\r\n\r\n";
            socket.getOutputStream().write(headers.getBytes(StandardCharsets.US_ASCII));
            input = new DataInputStream(new BufferedInputStream(socket.getInputStream()));
            responseCode = Integer.parseInt(input.readLine().split(" ")[1]);
            for (String line; (line = input.readLine()) != null && !line.isEmpty();) {
                if (line.startsWith("Location: ")) location = line.substring(10);
            }
            connected = true;
        }

        @Override public int getResponseCode() throws IOException { connect(); return responseCode; }
        @Override public InputStream getInputStream() throws IOException { connect(); return input; }
        @Override public String getHeaderField(String name) { return "Location".equals(name) ? location : null; }
        @Override public boolean usingProxy() { return false; }

        @Override public void disconnect() {
            if (socket != null) {
                try { socket.close(); } catch (IOException ignored) { }
            }
        }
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
            .put(asset("release-manifest.json", "uploaded"))
            .put(asset("release-manifest.json.pending", "uploaded"))
            .put(asset(NIGHTLY + ".apk", "uploaded"));
        require(ReleaseNative.manifestUrl(nightlyListing(assets), true).equals(ROOT + "nightly/release-manifest.json"));
        assets.put(asset("release-manifest.json", "uploaded"));
        reject(() -> ReleaseNative.manifestUrl(nightlyListing(assets), true));
    }

    private static void checkManifest() throws Exception {
        String json = String.format(java.util.Locale.ROOT, """
            {"schema":3,"channel":"nightly","sequence":11,"version":"0.1","commit":"%s",
             "packages":{"android":{"name":"%s.apk","size":3,"sha256":"%s","version_code":1003}}}
            """, COMMIT, NIGHTLY, DIGEST);
        UpdateFeed.Release release = UpdateFeed.Release.from(verifyManifest(json));
        String old = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        require(release.newerThan(new UpdateChannel("nightly", "github", 10, 1, old, "0.1", 1002)));
        require(!release.newerThan(new UpdateChannel("nightly", "github", 10, 1, old, "0.1", 1004)));
        require(!release.newerThan(new UpdateChannel("stable", "github", 10, 0, old, "0.1", 1002)));
        reject(() -> verifyManifest(json.replace("\"schema\":3", "\"schema\":3,\"schema\":3")));
        reject(() -> verifyManifest(json.replace("\"android\"", "\"unknown\"")));
        require(verifyManifest(new JSONObject(json).put("packages", new JSONObject()).toString()) == null);
    }

    private static ReleaseNative.Verified verifyManifest(String json) throws Exception {
        byte[] manifest = json.getBytes(StandardCharsets.UTF_8);
        var assets = new JSONArray().put(asset(NIGHTLY + ".apk", "uploaded"))
            .put(asset("release-manifest.json", "nightly", manifest));
        return ReleaseNative.verifyRelease(nightlyListing(assets), manifest, true);
    }

    private static byte[] nightlyListing(JSONArray assets) throws Exception {
        return new JSONObject().put("tag_name", "nightly").put("draft", false).put("prerelease", true)
            .put("assets", assets).toString().getBytes(StandardCharsets.UTF_8);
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

    private static void checkPackageIdentity() {
        var info = new PackageInfo();
        info.applicationInfo = new ApplicationInfo();
        var metadata = new Bundle();
        info.applicationInfo.metaData = metadata;
        metadata.putString("com.kobaproduction.blazer.update_delivery", "github");
        metadata.putString("com.kobaproduction.blazer.release_commit", "git:" + COMMIT);
        metadata.putInt("com.kobaproduction.blazer.release_sequence", 11);
        info.versionName = "0.1";
        info.versionCode = 1003;
        info.packageName = "com.kobaproduction.blazer";
        metadata.putString("com.kobaproduction.blazer.release_channel", "stable");
        require(UpdateChannel.read(info) != null);
        metadata.putString("com.kobaproduction.blazer.release_channel", "nightly");
        require(UpdateChannel.read(info) == null);
        info.packageName = "com.kobaproduction.blazer.nightly";
        require(UpdateChannel.read(info) == null);
        metadata.putInt("com.kobaproduction.blazer.release_revision", 2);
        require(UpdateChannel.read(info) != null);
        metadata.putString("com.kobaproduction.blazer.release_channel", "stable");
        require(UpdateChannel.read(info) == null);
    }

    private static ByteArrayInputStream input(String text) {
        return new ByteArrayInputStream(text.getBytes(StandardCharsets.UTF_8));
    }

    private static JSONObject asset(String name, String state) throws Exception {
        return new JSONObject().put("name", name).put("state", state).put("size", 3)
            .put("digest", "sha256:" + DIGEST).put("browser_download_url", ROOT + "nightly/" + name);
    }

    private static JSONObject asset(String name, String tag, byte[] body) throws Exception {
        return new JSONObject().put("name", name).put("state", "uploaded").put("size", body.length)
            .put("digest", "sha256:" + digest(body)).put("browser_download_url", ROOT + tag + "/" + name);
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
