package com.kobaproduction.blazer;

import android.app.Instrumentation;
import android.os.Bundle;
import android.util.Base64;
import com.blazecore.BlazeCoreNative;
import java.io.File;
import java.lang.reflect.Method;
import java.nio.charset.StandardCharsets;
import org.json.JSONObject;

/** Import one synthetic profile, reopen the sealed catalog and check the TUN configuration offline. */
public final class ProfileImportInstrumentation extends Instrumentation {
    private String config;

    @Override public void onCreate(Bundle arguments) {
        config = arguments.getString("config");
        start();
    }

    @Override public void onStart() {
        Bundle result = new Bundle();
        File directory = new File(getTargetContext().getNoBackupFilesDir(), "import-" + System.nanoTime());
        boolean owned = false;
        boolean passed = false;
        String stage = "load JNI";
        try {
            require(BlazeCoreNative.available() && (BlazeCoreNative.getCapabilities() & 8L) != 0);
            stage = "open isolated catalog";
            owned = directory.mkdir();
            require(owned);
            Method open = NativeSession.class.getDeclaredMethod("open", String.class, boolean.class);
            open.setAccessible(true);
            require((Boolean) open.invoke(null, directory.getAbsolutePath(), true));
            stage = "import";
            importProfile(new String(Base64.decode(config, Base64.DEFAULT), StandardCharsets.UTF_8));
            stage = "shutdown";
            require(state("shutdown", "").optBoolean("stopped"));
            stage = "restore and render";
            String tunnel = AcceptanceBridge.renderStoredProfile(directory.getAbsolutePath());
            require(tunnel != null && !tunnel.isEmpty());
            stage = "validateConfig";
            require(BlazeCoreNative.validConfig(tunnel) && !BlazeCoreNative.isRunning());
            passed = true;
        } catch (Throwable failure) {
            try { state("shutdown", ""); } catch (Throwable ignored) {}
        } finally {
            if (owned && !deleteOwned(directory)) {
                passed = false;
                stage = "cleanup";
            }
        }
        result.putString("stream", passed ? "PASS profile import, sealed catalog, TUN render and JNI validation\n"
                : "FAIL profile acceptance at " + stage + "\n");
        finish(passed ? 0 : 1, result);
    }

    private static void importProfile(String profile) throws Exception {
        long request = state("import", profile).getLong("request");
        long deadline = System.nanoTime() + 15_000_000_000L;
        while (System.nanoTime() < deadline) {
            JSONObject status = state("status", "");
            if (status.optLong("completed", -1) == request) {
                require(status.isNull("error") && status.getInt("profiles") == 1);
                return;
            }
            Thread.sleep(30);
        }
        throw new AssertionError();
    }

    private static JSONObject state(String operation, String payload) throws Exception {
        return new JSONObject(AcceptanceBridge.execute(operation, payload));
    }

    private static void require(boolean passed) {
        if (!passed) throw new AssertionError();
    }

    private static boolean deleteOwned(File file) {
        File[] children = file.listFiles();
        if (children != null) for (File child : children) if (!deleteOwned(child)) return false;
        return file.delete();
    }
}
