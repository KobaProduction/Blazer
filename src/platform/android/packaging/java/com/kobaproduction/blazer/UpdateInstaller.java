package com.kobaproduction.blazer;

import android.app.PendingIntent;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageInfo;
import android.content.pm.PackageInstaller;
import android.content.pm.PackageManager;
import android.content.pm.Signature;
import android.os.Build;
import java.io.File;
import java.io.FileInputStream;
import java.io.IOException;
import java.util.Arrays;
import java.util.HashSet;

final class UpdateInstaller {
    static void validate(Context context, File file, UpdateFeed.Release release)
        throws IOException, PackageManager.NameNotFoundException {
        PackageManager manager = context.getPackageManager();
        int flags = PackageManager.GET_META_DATA | PackageManager.GET_SIGNATURES;
        if (Build.VERSION.SDK_INT >= 28) flags |= PackageManager.GET_SIGNING_CERTIFICATES;
        String packageName = context.getPackageName();
        PackageInfo current = manager.getPackageInfo(packageName, flags);
        PackageInfo archive = manager.getPackageArchiveInfo(file.getAbsolutePath(), flags);
        if (archive == null) throw new IOException("UpdateApk: invalid package archive");
        if (!packageName.equals(archive.packageName)) {
            throw new IOException("UpdateApk: package differs from installed Blazer");
        }
        UpdateChannel installed = UpdateChannel.installed(context);
        UpdateChannel candidate = UpdateChannel.read(archive);
        if (installed == null || !installed.github() || !release.newerThan(installed)
            || !matchesRelease(candidate, release)) {
            throw new IOException("UpdateApk: package identity, version or channel mismatch");
        }
        if (!sameSigners(signers(current), signers(archive))) {
            throw new IOException("UpdateApk: signing certificate differs from installed Blazer");
        }
    }

    private static boolean matchesRelease(UpdateChannel build, UpdateFeed.Release release) {
        return build != null && build.github() && build.name().equals(release.channel())
            && build.sequence() == release.sequence() && build.revision() == release.revision()
            && build.commit().equals(release.commit())
            && build.version().equals(release.version()) && build.versionCode() == release.versionCode();
    }

    private static Signature[] signers(PackageInfo info) {
        if (Build.VERSION.SDK_INT < 28) return info.signatures;
        return info.signingInfo == null ? null : info.signingInfo.getApkContentsSigners();
    }

    static boolean sameSigners(Signature[] installed, Signature[] candidate) {
        return installed != null && candidate != null && installed.length > 0
            && installed.length == candidate.length
            && new HashSet<>(Arrays.asList(installed)).equals(new HashSet<>(Arrays.asList(candidate)));
    }

    static int stage(Context context, File apk, UpdateFeed.Release release)
        throws IOException, PackageManager.NameNotFoundException {
        validate(context, apk, release);
        PackageInstaller installer = context.getPackageManager().getPackageInstaller();
        var params = new PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL);
        params.setAppPackageName(context.getPackageName());
        params.setSize(release.apk().size());
        if (Build.VERSION.SDK_INT >= 31) {
            params.setRequireUserAction(PackageInstaller.SessionParams.USER_ACTION_REQUIRED);
        }
        int sessionId = installer.createSession(params);
        try (var session = installer.openSession(sessionId);
             var input = new FileInputStream(apk);
             var output = session.openWrite("base.apk", 0, release.apk().size())) {
            UpdateFeed.verifyCopy(input, output, release.apk());
            session.fsync(output);
        } catch (IOException | RuntimeException failure) {
            abandon(context, sessionId);
            throw failure;
        }
        return sessionId;
    }

    static void commit(Context context, int sessionId) throws IOException {
        var installer = context.getPackageManager().getPackageInstaller();
        Intent listener = new Intent(context, UpdateInstallReceiver.class);
        int flags = PendingIntent.FLAG_UPDATE_CURRENT;
        if (Build.VERSION.SDK_INT >= 31) flags |= PendingIntent.FLAG_MUTABLE;
        PendingIntent callback = PendingIntent.getBroadcast(context, sessionId, listener, flags);
        try (var session = installer.openSession(sessionId)) {
            session.commit(callback.getIntentSender());
        } catch (IOException | RuntimeException failure) {
            callback.cancel();
            throw failure;
        }
    }

    static void abandon(Context context, int sessionId) {
        try {
            context.getPackageManager().getPackageInstaller().abandonSession(sessionId);
        } catch (RuntimeException alreadyFinished) {
            // The system may have completed the session already.
        }
    }

    private UpdateInstaller() {}
}
