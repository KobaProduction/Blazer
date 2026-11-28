package com.kobaproduction.blazer;

import android.util.JsonReader;
import android.util.JsonToken;
import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.io.StringReader;
import java.net.HttpURLConnection;
import java.net.URI;
import java.nio.ByteBuffer;
import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import java.security.NoSuchAlgorithmException;
import java.util.ArrayList;
import java.util.Comparator;
import java.util.Locale;
import java.util.function.LongConsumer;
import java.util.regex.Pattern;
import javax.net.ssl.HttpsURLConnection;
import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

/** The GitHub release adapter. Asset records and downloaded bytes are both checked. */
final class UpdateFeed {
    private static final String REPOSITORY = "https://github.com/KobaProduction/Blazer";
    private static final String API = "https://api.github.com/repos/KobaProduction/Blazer/releases/";
    private static final long MAX_FEED = 512 * 1024;
    private static final long MAX_MANIFEST = 16 * 1024;
    private static final long MAX_APK = 256L * 1024 * 1024;
    private static final Pattern DIGEST = Pattern.compile("[a-f0-9]{64}");
    private static final Pattern NIGHTLY_MANIFEST = Pattern.compile(
        "Blazer-nightly-[a-f0-9]{12}-([1-9][0-9]{0,9})-android-update\\.json");
    private static final OpenConnection GITHUB = url -> (HttpsURLConnection) url.toURL().openConnection();

    @FunctionalInterface
    interface OpenConnection {
        HttpURLConnection open(URI url) throws IOException;
    }

    record Asset(String name, URI url, long size, String sha256) {}
    record Release(String version, String channel, int sequence, String commit,
                   int versionCode, Asset apk, String url) {
        String display() {
            return version + ("nightly".equals(channel) ? " · Nightly " + sequence : " · Stable");
        }

        boolean newerThan(UpdateChannel installed) {
            if (!channel.equals(installed.name()) || versionCode <= installed.versionCode()) return false;
            int order = UpdateChannel.compareVersion(version, installed.version());
            if ("stable".equals(channel)) return order > 0;
            return order >= 0 && sequence > installed.sequence() && !commit.equals(installed.commit());
        }
    }
    record Check(Release update, boolean unpublished) {}
    private record NamedManifest(JSONObject entry, int sequence) {}
    record Pair(Asset manifest, Asset apk) {}

    static Check check(UpdateChannel installed) throws IOException, JSONException, InterruptedException {
        return check(installed, GITHUB);
    }

    static Check check(UpdateChannel installed, OpenConnection connection)
        throws IOException, JSONException, InterruptedException {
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
        throws IOException, JSONException {
        String endpoint = installed.nightly() ? "tags/nightly" : "latest";
        JSONObject listing;
        try {
            listing = readJson(URI.create(API + endpoint), null, deadline, connection);
        } catch (AssetNotFound unpublished) {
            return new Check(null, true);
        }
        String tag = string(listing, "tag_name");
        validateRelease(listing, tag, installed.nightly());
        Pair pair = select(listing.getJSONArray("assets"), tag, installed.nightly());
        if (pair == null) return new Check(null, true);
        JSONObject manifest = readJson(pair.manifest.url, pair.manifest, deadline, connection);
        Release release = readManifest(manifest, pair, tag, installed.name());
        return new Check(release.newerThan(installed) ? release : null, false);
    }

    private static void validateRelease(JSONObject release, String tag, boolean nightly)
        throws IOException, JSONException {
        String stable = tag.startsWith("v") ? tag.substring(1) : "";
        boolean correctTag = nightly ? "nightly".equals(tag) : UpdateChannel.validVersion(stable);
        if (release.getBoolean("draft") || release.getBoolean("prerelease") != nightly || !correctTag) {
            throw new IOException("UpdateFeed: release channel mismatch");
        }
    }

    static Pair select(JSONArray assets, String tag, boolean nightly) throws IOException, JSONException {
        var candidates = candidates(assets, tag, nightly);
        for (int i = 0; i < candidates.size(); i++) {
            NamedManifest current = candidates.get(i);
            if (i + 1 < candidates.size() && current.sequence == candidates.get(i + 1).sequence) {
                throw new IOException("UpdateFeed: ambiguous manifest sequence");
            }
            Asset manifest = asset(current.entry, tag, MAX_MANIFEST);
            String apkName = manifest.name.substring(0, manifest.name.length() - "-update.json".length()) + ".apk";
            Asset apk = findApk(assets, tag, apkName);
            if (apk != null) return new Pair(manifest, apk);
            if (!nightly) throw new IOException("UpdateFeed: matching APK is absent");
        }
        return null;
    }

    private static ArrayList<NamedManifest> candidates(JSONArray assets, String tag, boolean nightly)
        throws IOException, JSONException {
        var result = new ArrayList<NamedManifest>();
        for (int i = 0; i < assets.length(); i++) {
            JSONObject entry = assets.getJSONObject(i);
            if ("starter".equals(entry.optString("state"))) continue;
            int sequence = manifestSequence(string(entry, "name"), tag, nightly);
            if (sequence > 0) result.add(new NamedManifest(entry, sequence));
        }
        result.sort(Comparator.comparingInt(NamedManifest::sequence).reversed());
        return result;
    }

    private static int manifestSequence(String name, String tag, boolean nightly) {
        if (!nightly) return name.equals("Blazer-" + tag.substring(1) + "-android-update.json") ? 1 : 0;
        var match = NIGHTLY_MANIFEST.matcher(name);
        if (!match.matches()) return 0;
        long sequence = Long.parseLong(match.group(1));
        return sequence <= Integer.MAX_VALUE ? (int) sequence : 0;
    }

    private static Asset findApk(JSONArray assets, String tag, String apkName) throws IOException, JSONException {
        Asset apk = null;
        for (int i = 0; i < assets.length(); i++) {
            JSONObject entry = assets.getJSONObject(i);
            if (!apkName.equals(entry.optString("name")) || "starter".equals(entry.optString("state"))) continue;
            if (apk != null) throw new IOException("UpdateFeed: duplicate APK");
            apk = asset(entry, tag, MAX_APK);
        }
        return apk;
    }

    private static Asset asset(JSONObject entry, String tag, long maximum) throws IOException, JSONException {
        String name = string(entry, "name");
        String url = string(entry, "browser_download_url");
        String digest = string(entry, "digest");
        long size = number(entry, "size");
        if (!"uploaded".equals(entry.optString("state"))
            || !url.equals(REPOSITORY + "/releases/download/" + tag + "/" + name)
            || !digest.startsWith("sha256:") || !validDigest(digest.substring(7))
            || size <= 0 || size > maximum) {
            throw new IOException("UpdateFeed: invalid uploaded asset");
        }
        return new Asset(name, URI.create(url), size, digest.substring(7));
    }

    static Release readManifest(JSONObject data, Pair pair, String tag, String channel)
        throws IOException, JSONException {
        if (data.length() != 8 || number(data, "schema") != 2
            || !"android".equals(string(data, "platform")) || !channel.equals(string(data, "channel"))) {
            throw new IOException("UpdateManifest: schema, platform or channel mismatch");
        }
        String version = string(data, "version");
        String commit = string(data, "commit");
        long sequence = number(data, "sequence");
        long code = number(data, "version_code");
        validateIdentity(version, commit, sequence, code);
        String stem = channel.equals("nightly")
            ? "Blazer-nightly-" + commit.substring(0, 12) + "-" + sequence + "-android"
            : "Blazer-" + version + "-android";
        if (!pair.manifest.name.equals(stem + "-update.json") || !pair.apk.name.equals(stem + ".apk")
            || (channel.equals("stable") && !tag.equals("v" + version))) {
            throw new IOException("UpdateManifest: build identity differs from release");
        }
        validatePackage(data.getJSONObject("package"), pair.apk);
        return new Release(version, channel, (int) sequence, commit, (int) code, pair.apk,
            REPOSITORY + "/releases/tag/" + tag);
    }

    private static void validateIdentity(String version, String commit, long sequence, long code) throws IOException {
        if (!UpdateChannel.validVersion(version) || !commit.matches("[a-f0-9]{40}")
            || sequence <= 0 || sequence > Integer.MAX_VALUE || code <= 0 || code > UpdateChannel.MAX_VERSION_CODE) {
            throw new IOException("UpdateManifest: invalid build identity");
        }
    }

    private static void validatePackage(JSONObject metadata, Asset apk) throws IOException, JSONException {
        if (metadata.length() != 3 || !apk.name.equals(string(metadata, "name"))
            || apk.size != number(metadata, "size") || !apk.sha256.equals(string(metadata, "sha256"))) {
            throw new IOException("UpdateManifest: APK identity, size or digest differs from GitHub");
        }
    }

    private static String string(JSONObject object, String key) throws JSONException, IOException {
        Object value = object.get(key);
        if (value instanceof String text) return text;
        throw new IOException("UpdateManifest: expected string in " + key);
    }

    private static long number(JSONObject object, String key) throws JSONException, IOException {
        Object value = object.get(key);
        if (value instanceof Integer || value instanceof Long) return ((Number) value).longValue();
        throw new IOException("UpdateManifest: expected integer in " + key);
    }

    private static boolean validDigest(String value) {
        return DIGEST.matcher(value).matches();
    }

    private static JSONObject readJson(URI url, Asset metadata, long deadline, OpenConnection connection)
        throws IOException, JSONException {
        var response = open(url, metadata != null, deadline, connection);
        try (InputStream stream = response.getInputStream(); var output = new ByteArrayOutputStream()) {
            transfer(stream, output, metadata, metadata == null ? MAX_FEED : MAX_MANIFEST, deadline, ignored -> {});
            String text = StandardCharsets.UTF_8.newDecoder().decode(ByteBuffer.wrap(output.toByteArray())).toString();
            return metadata == null ? new JSONObject(text) : parseManifest(text);
        } finally {
            response.disconnect();
        }
    }

    static JSONObject parseManifest(String text) throws IOException, JSONException {
        try (var reader = new JsonReader(new StringReader(text))) {
            JSONObject result = readManifestObject(reader, true);
            if (reader.peek() != JsonToken.END_DOCUMENT) throw new IOException("UpdateManifest: extra JSON");
            return result;
        }
    }

    private static JSONObject readManifestObject(JsonReader reader, boolean root) throws IOException, JSONException {
        var data = new JSONObject();
        reader.beginObject();
        while (reader.hasNext()) {
            String name = reader.nextName();
            if (data.has(name)) throw new IOException("UpdateManifest: duplicate JSON key");
            Object value = switch (reader.peek()) {
                case BEGIN_OBJECT -> {
                    if (!root || !"package".equals(name)) throw new IOException("UpdateManifest: unexpected JSON object");
                    yield readManifestObject(reader, false);
                }
                case STRING -> reader.nextString();
                case NUMBER -> Long.parseLong(reader.nextString());
                default -> throw new IOException("UpdateManifest: unexpected JSON value");
            };
            data.put(name, value);
        }
        reader.endObject();
        return data;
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
