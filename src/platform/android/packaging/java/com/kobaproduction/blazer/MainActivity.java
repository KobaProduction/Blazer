package com.kobaproduction.blazer;

import android.app.Activity;
import android.app.SearchManager;
import android.Manifest;
import android.content.ActivityNotFoundException;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.content.res.Configuration;
import android.graphics.Insets;
import android.net.Uri;
import android.net.VpnService;
import android.os.Build;
import android.os.Bundle;
import android.os.PersistableBundle;
import android.view.Gravity;
import android.view.View;
import android.view.Window;
import android.view.WindowInsets;
import android.widget.FrameLayout;
import android.widget.TextView;
import android.widget.Toast;

/** Android Activity that hosts the shared interface. */
public final class MainActivity extends Activity {
    private static final int VPN_CONSENT = 201;
    private static final int QR_FILE = 202;
    private static final int QR_CAMERA = 203;
    private static final int MAX_TEXT_UNITS = 1024 * 1024;
    private static final long DISCARDED_QR_PICKER = -1;

    private FrameLayout root;
    private EguiSurface surface;
    private boolean consentPending;
    private long pickingQr;
    private final QrImageReader qrImageReader = new QrImageReader();
    private long cameraOperation;
    private String[] cameraRequest;
    private QrCameraScanner cameraScanner;
    private AndroidUpdates updates;

    @Override protected void onCreate(Bundle state) {
        super.onCreate(state);
        if (state != null) {
            consentPending = state.getBoolean("vpnConsent");
            if (state.getBoolean("qrPicker")) pickingQr = DISCARDED_QR_PICKER;
        }
        updates = new AndroidUpdates(this);
        root = new FrameLayout(this);
        root.setBackgroundResource(R.color.background);
        configureInsets(getWindow(), root);
        setContentView(root);
    }

    static void configureInsets(Window window, View root) {
        if (Build.VERSION.SDK_INT < 30) {
            root.setFitsSystemWindows(true);
            return;
        }
        window.setDecorFitsSystemWindows(false);
        root.setOnApplyWindowInsetsListener((view, insets) -> {
            Insets safe = insets.getInsets(WindowInsets.Type.systemBars()
                | WindowInsets.Type.displayCutout() | WindowInsets.Type.ime());
            view.setPadding(safe.left, safe.top, safe.right, safe.bottom);
            return WindowInsets.CONSUMED;
        });
    }

    @Override protected void onStart() {
        super.onStart();
        NativeSession.observe(this);
        if (!NativeSession.openSession(this, true)) {
            showFailure("Blazer session could not be opened");
            return;
        }
        if (surface == null) {
            UpdateChannel build = updates.build();
            int revision = build == null ? -1 : build.revision();
            long handle = EguiNative.create(revision, build != null && build.github());
            if (handle == 0) {
                showFailure("Blazer renderer could not be opened");
                return;
            }
            surface = new EguiSurface(this, handle);
            EguiNative.attach(surface);
            root.removeAllViews();
            root.addView(surface, new FrameLayout.LayoutParams(-1, -1));
        }
        surface.resumeDrawing();
    }

    @Override protected void onStop() {
        if (cameraScanner != null) {
            cameraScanner.cancel();
            cameraScanner = null;
        }
        if (surface != null) surface.pauseDrawing();
        NativeSession.detach(this);
        super.onStop();
    }

    @Override protected void onResume() {
        super.onResume();
        updates.foreground(true);
    }

    @Override protected void onPause() {
        updates.foreground(false);
        super.onPause();
    }

    @Override protected void onDestroy() {
        qrImageReader.cancel();
        updates.close();
        if (surface != null) surface.dispose();
        super.onDestroy();
    }

    @Override protected void onSaveInstanceState(Bundle state) {
        state.putBoolean("vpnConsent", consentPending);
        state.putBoolean("qrPicker", pickingQr != 0);
        super.onSaveInstanceState(state);
    }

    @Override public void onConfigurationChanged(Configuration configuration) {
        super.onConfigurationChanged(configuration);
        root.requestApplyInsets();
        if (surface != null) surface.scheduleRender(0);
    }

    void showFailure(String message) {
        TextView label = new TextView(this);
        label.setText(message);
        label.setGravity(Gravity.CENTER);
        label.setTextColor(getColor(R.color.foreground));
        root.removeAllViews();
        root.addView(label, new FrameLayout.LayoutParams(-1, -1));
    }

    void requestVpnConsent() {
        if (consentPending) return;
        Intent consent = VpnService.prepare(this);
        if (consent == null) {
            ClientVpnService.request(this);
        } else {
            consentPending = true;
            startActivityForResult(consent, VPN_CONSENT);
        }
    }

    void pickQrImage(long operation, String title) {
        qrImageReader.cancel();
        if (pickingQr != 0) {
            pickingQr = DISCARDED_QR_PICKER;
            deliverQr(operation, EguiNative.QR_FAILED, null);
            return;
        }
        Intent picker = new Intent(Intent.ACTION_OPEN_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE)
            .setType("image/*").putExtra(Intent.EXTRA_TITLE, title);
        try {
            startActivityForResult(picker, QR_FILE);
            pickingQr = operation;
        } catch (RuntimeException failure) {
            deliverQr(operation, EguiNative.QR_FAILED, null);
        }
    }

    void scanQrCamera(long operation, String title, String hint, String cancel) {
        qrImageReader.cancel();
        if (pickingQr != 0) pickingQr = DISCARDED_QR_PICKER;
        if (cameraRequest != null) {
            deliverQr(operation, EguiNative.QR_FAILED, null);
            return;
        }
        String[] labels = {title, hint, cancel};
        if (checkSelfPermission(Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED) {
            openQrCamera(operation, labels);
        } else {
            cameraOperation = operation;
            cameraRequest = labels;
            try {
                requestPermissions(new String[] {Manifest.permission.CAMERA}, QR_CAMERA);
            } catch (RuntimeException failure) {
                cameraRequest = null;
                deliverQr(operation, EguiNative.QR_FAILED, null);
            }
        }
    }

    @Override public void onRequestPermissionsResult(int request, String[] permissions, int[] results) {
        super.onRequestPermissionsResult(request, permissions, results);
        if (request != QR_CAMERA || cameraRequest == null) return;
        String[] labels = cameraRequest;
        long operation = cameraOperation;
        cameraRequest = null;
        if (isFinishing() || isDestroyed()) return;
        if (results.length == 0) {
            deliverQr(operation, EguiNative.QR_CANCELLED, null);
        } else if (results[0] == PackageManager.PERMISSION_GRANTED) {
            openQrCamera(operation, labels);
        } else {
            deliverQr(operation, EguiNative.QR_FAILED, null);
        }
    }

    private void openQrCamera(long operation, String[] labels) {
        if (cameraScanner != null) cameraScanner.cancel();
        cameraScanner = null;
        try {
            cameraScanner = new QrCameraScanner(this, labels[0], labels[1], labels[2],
                text -> finishQrCamera(operation, EguiNative.QR_READ, text),
                () -> finishQrCamera(operation, EguiNative.QR_FAILED, null),
                () -> finishQrCamera(operation, EguiNative.QR_CANCELLED, null));
        } catch (RuntimeException failure) {
            deliverQr(operation, EguiNative.QR_FAILED, null);
            return;
        }
        cameraOperation = operation;
        cameraScanner.open();
    }

    private void finishQrCamera(long operation, int status, String text) {
        if (operation != cameraOperation || cameraScanner == null) return;
        cameraScanner = null;
        deliverQr(operation, status, text);
    }

    void updateAction(int action) {
        updates.action(action);
    }

    String updateStatus() {
        return updates.status();
    }

    void requestUpdateRender() {
        if (surface != null) surface.scheduleRender(0);
    }

    @Override protected void onActivityResult(int request, int result, Intent data) {
        super.onActivityResult(request, result, data);
        if (request == VPN_CONSENT) {
            consentPending = false;
            if (result == RESULT_OK) ClientVpnService.request(this);
        }
        if (request == QR_FILE && pickingQr != 0) {
            long operation = pickingQr;
            pickingQr = 0;
            if (operation == DISCARDED_QR_PICKER) return;
            Uri uri = data == null ? null : data.getData();
            if (result == RESULT_CANCELED) {
                deliverQr(operation, EguiNative.QR_CANCELLED, null);
            } else if (result != RESULT_OK || uri == null) {
                deliverQr(operation, EguiNative.QR_FAILED, null);
            } else {
                qrImageReader.read(getApplicationContext().getContentResolver(), uri, text ->
                    deliverQr(operation, text == null ? EguiNative.QR_FAILED : EguiNative.QR_READ, text));
            }
        }
    }

    private void deliverQr(long operation, int status, String text) {
        if (surface != null && !isDestroyed() && !isFinishing()) {
            EguiSurface view = surface;
            view.submitInput(() -> EguiNative.importedQr(view.handle(), operation, status, text));
        }
    }

    void readClipboard() {
        EguiSurface view = surface;
        if (view == null) return;
        ClipboardManager clipboard = getSystemService(ClipboardManager.class);
        ClipData clip = clipboard == null ? null : clipboard.getPrimaryClip();
        CharSequence text = clip == null || clip.getItemCount() == 0 ? null : clip.getItemAt(0).getText();
        String value = text != null && text.length() <= MAX_TEXT_UNITS ? text.toString() : "";
        view.submitInput(() -> EguiNative.paste(view.handle(), value));
    }

    void copyToClipboard(String text) {
        ClipboardManager clipboard = getSystemService(ClipboardManager.class);
        if (clipboard == null) return;
        ClipData clip = ClipData.newPlainText("Blazer", text);
        PersistableBundle extras = new PersistableBundle();
        extras.putBoolean("android.content.extra.IS_SENSITIVE", true);
        clip.getDescription().setExtras(extras);
        clipboard.setPrimaryClip(clip);
    }

    void openUrl(String text) {
        Uri url = Uri.parse(text);
        String scheme = url.getScheme();
        if (url.getHost() == null || !("http".equalsIgnoreCase(scheme)
            || "https".equalsIgnoreCase(scheme))) return;
        try {
            startActivity(new Intent(Intent.ACTION_VIEW, url).addCategory(Intent.CATEGORY_BROWSABLE));
        } catch (ActivityNotFoundException ignored) {
            // No browser is installed.
        }
    }

    void searchSelectedText(String text) {
        Intent search = new Intent(Intent.ACTION_WEB_SEARCH).putExtra(SearchManager.QUERY, text);
        try {
            startActivity(search);
        } catch (ActivityNotFoundException ignored) {
            Toast.makeText(this, R.string.web_search_unavailable, Toast.LENGTH_SHORT).show();
        }
    }
}
