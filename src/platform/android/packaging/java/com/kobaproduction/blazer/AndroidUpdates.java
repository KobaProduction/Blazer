package com.kobaproduction.blazer;

import android.content.Intent;
import android.content.pm.PackageInstaller;
import android.content.pm.PackageManager;
import android.net.Uri;
import android.os.SystemClock;
import android.provider.Settings;
import java.io.File;
import java.io.IOException;
import java.lang.ref.WeakReference;
import org.json.JSONException;
import org.json.JSONObject;

/** Runs update jobs away from the UI thread and exposes their state to the shared About screen. */
final class AndroidUpdates {
    private static WeakReference<AndroidUpdates> active = new WeakReference<>(null);
    private final MainActivity activity;
    private final UpdateChannel build;
    private volatile String status = "{\"status\":\"idle\"}";
    private UpdateFeed.Release release;
    private File staged;
    private Thread worker;
    private Intent confirmation;
    private int sessionId = -1;
    private boolean foreground;
    private boolean closed;

    AndroidUpdates(MainActivity activity) {
        this.activity = activity;
        this.build = installed(activity);
        active = new WeakReference<>(this);
    }

    UpdateChannel build() { return build; }
    String status() { return status; }
    void foreground(boolean visible) { foreground = visible; }

    private static UpdateChannel installed(MainActivity activity) {
        try {
            return UpdateChannel.installed(activity);
        } catch (PackageManager.NameNotFoundException | IllegalArgumentException | SecurityException invalid) {
            return null;
        }
    }

    void action(int action) {
        if (build == null || closed || worker != null) return;
        switch (action) {
            case 0 -> check();
            case 1 -> download();
            case 2 -> install();
        }
    }

    private void check() {
        if (sessionId >= 0) return;
        if (!build.github()) {
            if (!UpdateChannel.openPlay(activity)) publish("failed", "GooglePlay: could not open the store");
            else publish("idle");
            return;
        }
        discard();
        publish("checking");
        run(() -> {
            UpdateFeed.Check result = UpdateFeed.check(build);
            complete(() -> {
                release = result.update();
                publish(release != null ? "available" : result.unpublished() ? "unpublished" : "current");
            });
        });
    }

    private void download() {
        if (!build.github() || release == null || staged != null || sessionId >= 0) return;
        UpdateFeed.Release candidate = release;
        publish("downloading", 0);
        run(() -> {
            File file = File.createTempFile("blazer-update-", ".apk", activity.getCacheDir());
            boolean keep = false;
            try {
                long[] last = {0};
                UpdateFeed.download(candidate.apk(), file, received -> progress(received, candidate, last));
                UpdateInstaller.validate(activity, file, candidate);
                complete(() -> {
                    if (closed) file.delete();
                    else {
                        staged = file;
                        publish("ready");
                    }
                });
                keep = true;
            } finally {
                if (!keep) file.delete();
            }
        });
    }

    private void progress(long received, UpdateFeed.Release candidate, long[] last) {
        long now = SystemClock.elapsedRealtime();
        if (now - last[0] < 150 && received < candidate.apk().size()) return;
        last[0] = now;
        activity.runOnUiThread(() -> publish("downloading", (double) received / candidate.apk().size()));
    }

    private void install() {
        if (!build.github() || staged == null || !foreground) return;
        if (confirmation != null) {
            confirm();
            return;
        }
        if (sessionId >= 0 || !installerPermission()) return;
        File file = staged;
        UpdateFeed.Release candidate = release;
        publish("installing");
        run(() -> {
            int session = UpdateInstaller.stage(activity, file, candidate);
            complete(() -> commit(session));
        });
    }

    private boolean installerPermission() {
        try {
            if (activity.getPackageManager().canRequestPackageInstalls()) return true;
            Intent settings = new Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
                Uri.fromParts("package", activity.getPackageName(), null));
            activity.startActivity(settings);
        } catch (RuntimeException unavailable) {
            fail("UpdateInstall: Android installation settings unavailable");
        }
        return false;
    }

    private void commit(int session) {
        if (closed) {
            UpdateInstaller.abandon(activity, session);
            return;
        }
        sessionId = session;
        try {
            UpdateInstaller.commit(activity, session);
        } catch (IOException | RuntimeException failure) {
            UpdateInstaller.abandon(activity, session);
            fail("UpdateInstall: could not submit the verified APK");
        }
    }

    static boolean result(int session, int code, Intent confirmation) {
        AndroidUpdates updates = active.get();
        if (updates == null || updates.closed || updates.sessionId != session) return false;
        updates.onResult(code, confirmation);
        return true;
    }

    private void onResult(int code, Intent action) {
        switch (code) {
            case PackageInstaller.STATUS_PENDING_USER_ACTION -> {
                if (action == null) {
                    UpdateInstaller.abandon(activity, sessionId);
                    fail("UpdateInstall: missing Android confirmation");
                } else {
                    confirmation = action;
                    if (foreground) confirm();
                    else publish("ready");
                }
            }
            case PackageInstaller.STATUS_SUCCESS -> finish("current", null);
            case PackageInstaller.STATUS_FAILURE_ABORTED -> finish("cancelled", code);
            default -> fail("UpdateInstall: Android PackageInstaller status " + code);
        }
    }

    private void confirm() {
        Intent action = confirmation;
        confirmation = null;
        try {
            publish("installing");
            activity.startActivity(action);
        } catch (RuntimeException unavailable) {
            UpdateInstaller.abandon(activity, sessionId);
            fail("UpdateInstall: could not open Android confirmation");
        }
    }

    void close() {
        closed = true;
        if (active.get() == this) active.clear();
        if (worker != null) worker.interrupt();
        if (confirmation != null && sessionId >= 0) UpdateInstaller.abandon(activity, sessionId);
        discard();
    }

    private void finish(String state, Object details) {
        sessionId = -1;
        confirmation = null;
        discard();
        publish(state, details);
    }

    private void fail(String details) {
        finish("failed", details);
    }

    private void discard() {
        if (staged != null) staged.delete();
        staged = null;
        release = null;
    }

    private interface Job {
        void run() throws Exception;
    }

    private void run(Job job) {
        worker = new Thread(() -> {
            try {
                job.run();
            } catch (Exception failure) {
                String message = failure.getMessage();
                // Transport exceptions can include a short-lived CDN URL.
                String details = message != null && message.matches("(?s)^Update[A-Za-z]+: [^/]*")
                    ? message : "Update: " + failure.getClass().getSimpleName();
                complete(() -> fail(details));
            }
        }, "blazer-android-update");
        worker.start();
    }

    private void complete(Runnable result) {
        activity.runOnUiThread(() -> {
            worker = null;
            result.run();
        });
    }

    private void publish(String state) { publish(state, null); }

    private void publish(String state, Object details) {
        if (closed) return;
        try {
            JSONObject json = new JSONObject().put("status", state);
            if (release != null) json.put("version", release.display()).put("url", release.url());
            if (details != null) json.put("details", details);
            status = json.toString();
            activity.requestUpdateRender();
        } catch (JSONException impossible) {
            throw new IllegalStateException(impossible);
        }
    }
}
