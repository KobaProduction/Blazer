package com.kobaproduction.blazer;

import android.app.Activity;
import android.content.ActivityNotFoundException;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageInfo;
import android.content.pm.PackageManager;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;

record UpdateChannel(String name, String delivery, int sequence, int revision, String commit,
                     String version, long versionCode) {
    private static final String PREFIX = "com.kobaproduction.blazer.";
    private static final String PLAY_PACKAGE = "com.android.vending";

    static final int MAX_VERSION_CODE = 2_100_000_000;

    static UpdateChannel installed(Context context) throws PackageManager.NameNotFoundException {
        PackageManager packages = context.getPackageManager();
        String packageName = context.getPackageName();
        PackageInfo info = packages.getPackageInfo(packageName, PackageManager.GET_META_DATA);
        UpdateChannel build = read(info);
        if (build == null) return null;
        String installer = Build.VERSION.SDK_INT >= 30
            ? packages.getInstallSourceInfo(packageName).getInstallingPackageName()
            : packages.getInstallerPackageName(packageName);
        if (!PLAY_PACKAGE.equals(installer)) return build;
        return new UpdateChannel(build.name, "google-play", build.sequence, build.revision,
            build.commit, build.version, build.versionCode);
    }

    static UpdateChannel read(PackageInfo info) {
        Bundle metadata = info.applicationInfo == null ? null : info.applicationInfo.metaData;
        if (metadata == null) return null;
        String channel = metadata.getString(PREFIX + "release_channel", "");
        if (!matchesPackage(channel, info.packageName)) return null;
        String delivery = metadata.getString(PREFIX + "update_delivery", "");
        String source = metadata.getString(PREFIX + "release_commit", "");
        String commit = source.startsWith("git:") ? source.substring(4) : "";
        int sequence = metadata.getInt(PREFIX + "release_sequence");
        int revision = metadata.getInt(PREFIX + "release_revision");
        long versionCode = Build.VERSION.SDK_INT >= 28 ? info.getLongVersionCode() : info.versionCode;
        if (!validIdentity(delivery, sequence, commit)) return null;
        if (!validVersion(info.versionName) || versionCode <= 0 || versionCode > MAX_VERSION_CODE) return null;
        if ("nightly".equals(channel) ? revision <= 0 || revision > sequence : revision != 0) return null;
        return new UpdateChannel(channel, delivery, sequence, revision, commit, info.versionName, versionCode);
    }

    private static boolean matchesPackage(String channel, String packageName) {
        return switch (channel) {
            case "stable" -> "com.kobaproduction.blazer".equals(packageName);
            case "nightly" -> "com.kobaproduction.blazer.nightly".equals(packageName);
            default -> false;
        };
    }

    private static boolean validIdentity(String delivery, int sequence, String commit) {
        return ("github".equals(delivery) || "google-play".equals(delivery))
            && sequence > 0 && commit.matches("[a-f0-9]{40}");
    }

    static boolean validVersion(String version) {
        if (version == null || !version.matches("(0|[1-9][0-9]{0,3})\\.(0|[1-9][0-9]{0,2})")) return false;
        return Integer.parseInt(version.substring(0, version.indexOf('.'))) <= 2099;
    }

    static int compareVersion(String first, String second) {
        return Integer.compare(versionNumber(first), versionNumber(second));
    }

    private static int versionNumber(String version) {
        int dot = version.indexOf('.');
        return Integer.parseInt(version.substring(0, dot)) * 1000
            + Integer.parseInt(version.substring(dot + 1));
    }

    boolean nightly() {
        return "nightly".equals(name);
    }

    boolean github() {
        return "github".equals(delivery);
    }

    static boolean openPlay(Activity activity) {
        String id = Uri.encode(activity.getPackageName());
        return launch(activity, "market://details?id=" + id, PLAY_PACKAGE)
            || launch(activity, "https://play.google.com/store/apps/details?id=" + id, null);
    }

    private static boolean launch(Activity activity, String address, String packageName) {
        Intent intent = new Intent(Intent.ACTION_VIEW, Uri.parse(address));
        if (packageName != null) intent.setPackage(packageName);
        try {
            activity.startActivity(intent);
            return true;
        } catch (ActivityNotFoundException | SecurityException ignored) {
            return false;
        }
    }
}
