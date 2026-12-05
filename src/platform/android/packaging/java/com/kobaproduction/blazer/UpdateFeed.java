package com.kobaproduction.blazer;

import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.HttpURLConnection;
import java.net.URI;
import java.security.MessageDigest;
import java.security.NoSuchAlgorithmException;
import java.util.Locale;
import java.util.function.LongConsumer;
import javax.net.ssl.HttpsURLConnection;

/** The GitHub release adapter. Asset records and downloaded bytes are both checked. */
final class UpdateFeed {
    private static final String API = "https://api.github.com/repos/KobaProduction/Blazer/releases/";
    private static final long MAX_FEED = 512 * 1024;
    private static final long MAX_MANIFEST = 16 * 1024;
    private static final long MAX_APK = 256L * 1024 * 1024;
    private static final OpenConnection GITHUB = url -> (HttpsURLConnection) url.toURL().openConnection();

    @FunctionalInterface
    interface OpenConnection {
        HttpURLConnection open(URI url) throws IOException;
    }

    record Asset(String name, URI url, long size, String sha256) {}
    record Release(String version, String channel, int sequence, int revision, String commit,
                   int versionCode, Asset apk, String url, String display) {
        boolean newerThan(UpdateChannel installed) {
            var candidate = new UpdateChannel(channel, "github", sequence, revision, commit, version, versionCode);
            return versionCode > installed.versionCode() && ReleaseNative.isNewer(candidate, installed);
        }

        static Release from(ReleaseNative.Verified checked) {
            var apk = new Asset(checked.name(), URI.create(checked.downloadUrl()), checked.size(), checked.sha256());
            return new Release(checked.version(), checked.channel(), checked.sequence(), checked.revision(),
                checked.commit(), checked.versionCode(), apk, checked.url(), checked.display());
        }
    }

    record Check(Release update, boolean unpublished) {}
    static Check check(UpdateChannel installed) throws IOException, InterruptedException {
        return check(installed, GITHUB);
    }

    static Check check(UpdateChannel installed, OpenConnection connection)
        throws IOException, InterruptedException {
        long deadline = deadline(30);
        try {
            return checkOnce(installed, deadline, connection);
        } catch (AssetNotFound missing) {
            if (!installed.nightly()) throw missing;
            Thread.sleep(300);
            return checkOnce(installed, deadline, connection);
        }
    }

    private static Check checkOnce(UpdateChannel installed, long deadline, OpenConnection connection)
        throws IOException {
        boolean nightly = installed.nightly();
        String endpoint = nightly ? "tags/nightly" : "latest";
        byte[] listing;
        try {
            listing = readBytes(URI.create(API + endpoint), false, MAX_FEED, deadline, connection);
        } catch (AssetNotFound unpublished) {
            return new Check(null, true);
        }
        String manifestUrl = ReleaseNative.manifestUrl(listing, nightly);
        if (manifestUrl == null) return new Check(null, true);
        byte[] manifest = readBytes(URI.create(manifestUrl), true, MAX_MANIFEST, deadline, connection);
        ReleaseNative.Verified verified = ReleaseNative.verifyRelease(listing, manifest, nightly);
        if (verified == null) return new Check(null, true);
        Release release = Release.from(verified);
        return new Check(release.newerThan(installed) ? release : null, false);
    }

    private static byte[] readBytes(URI url, boolean asset, long maximum, long deadline, OpenConnection connection)
        throws IOException {
        var response = open(url, asset, deadline, connection);
        try (InputStream stream = response.getInputStream(); var output = new ByteArrayOutputStream()) {
            transfer(stream, output, null, maximum, deadline, ignored -> {});
            return output.toByteArray();
        } finally {
            response.disconnect();
        }
    }

    static void download(Asset asset, File file, LongConsumer progress) throws IOException, InterruptedException {
        download(asset, file, progress, GITHUB);
    }

    static void download(Asset asset, File file, LongConsumer progress, OpenConnection connection)
        throws IOException, InterruptedException {
        long deadline = deadline(180);
        HttpURLConnection response;
        try {
            response = open(asset.url, true, deadline, connection);
        } catch (AssetNotFound missing) {
            Thread.sleep(300);
            response = open(asset.url, true, deadline, connection);
        }
        try (InputStream stream = response.getInputStream(); var output = new FileOutputStream(file)) {
            transfer(stream, output, asset, MAX_APK, deadline, progress);
            output.getFD().sync();
        } finally {
            response.disconnect();
        }
    }

    static void verifyCopy(InputStream input, OutputStream output, Asset asset) throws IOException {
        transfer(input, output, asset, MAX_APK, deadline(180), ignored -> {});
    }

    private static void transfer(InputStream input, OutputStream output, Asset asset, long maximum,
                                 long deadline, LongConsumer progress) throws IOException {
        MessageDigest digest = sha256();
        long limit = asset == null ? maximum : asset.size;
        long copied = 0;
        byte[] buffer = new byte[32 * 1024];
        for (int count; (count = input.read(buffer)) != -1;) {
            checkDeadline(deadline);
            copied += count;
            if (copied > limit) throw new IOException("UpdateDownload: unexpected size");
            output.write(buffer, 0, count);
            digest.update(buffer, 0, count);
            progress.accept(copied);
        }
        if (asset != null && (copied != asset.size || !asset.sha256.equals(hex(digest.digest())))) {
            throw new IOException("UpdateDownload: SHA-256 or size mismatch");
        }
    }

    private static MessageDigest sha256() {
        try {
            return MessageDigest.getInstance("SHA-256");
        } catch (NoSuchAlgorithmException impossible) {
            throw new IllegalStateException(impossible);
        }
    }

    private static String hex(byte[] bytes) {
        StringBuilder result = new StringBuilder(2 * bytes.length);
        for (byte value : bytes) result.append(String.format(Locale.ROOT, "%02x", value & 255));
        return result.toString();
    }

    private static long deadline(int seconds) {
        return System.nanoTime() + seconds * 1_000_000_000L;
    }

    private static int checkDeadline(long deadline) throws IOException {
        long remaining = deadline - System.nanoTime();
        if (remaining <= 0 || Thread.currentThread().isInterrupted()) {
            throw new IOException("UpdateNetwork: operation timed out or was cancelled");
        }
        return (int) Math.max(1, Math.min(10_000, remaining / 1_000_000));
    }

    private static HttpURLConnection open(URI url, boolean asset, long deadline, OpenConnection factory)
        throws IOException {
        for (int hops = 0; hops < 5; hops++) {
            int timeout = checkDeadline(deadline);
            HttpURLConnection connection = factory.open(url);
            connection.setRequestMethod("GET");
            connection.setInstanceFollowRedirects(false);
            connection.setConnectTimeout(timeout);
            connection.setReadTimeout(timeout);
            connection.setRequestProperty("Accept", asset ? "application/octet-stream" : "application/vnd.github+json");
            connection.setRequestProperty("Accept-Encoding", "identity");
            connection.setRequestProperty("Cache-Control", "no-cache");
            connection.setRequestProperty("User-Agent", "Blazer Android");
            url = redirectOrSuccess(connection, url, asset);
            if (url == null) return connection;
        }
        throw new IOException("UpdateNetwork: too many GitHub redirects");
    }

    private static URI redirectOrSuccess(HttpURLConnection connection, URI url, boolean asset) throws IOException {
        boolean success = false;
        try {
            int status = connection.getResponseCode();
            if (status == 200) {
                success = true;
                return null;
            }
            if (status == 404) throw new AssetNotFound();
            if (!asset || (status != 301 && status != 302 && status != 303 && status != 307 && status != 308)) {
                throw new IOException("UpdateHTTP: " + status);
            }
            return redirect(url, connection.getHeaderField("Location"));
        } finally {
            if (!success) connection.disconnect();
        }
    }

    static URI redirect(URI url, String location) throws IOException {
        if (location == null) throw new IOException("UpdateNetwork: missing redirect destination");
        URI next = url.resolve(location);
        String host = next.getHost();
        boolean allowed = "github.com".equals(host) || "release-assets.githubusercontent.com".equals(host)
            || "objects.githubusercontent.com".equals(host);
        if (!"https".equals(next.getScheme()) || !allowed || next.getUserInfo() != null
            || (next.getPort() != -1 && next.getPort() != 443) || next.getFragment() != null) {
            throw new IOException("UpdateNetwork: unexpected GitHub redirect");
        }
        return next;
    }

    private static final class AssetNotFound extends IOException {
        AssetNotFound() { super("UpdateHTTP: 404"); }
    }

    private UpdateFeed() {}
}
