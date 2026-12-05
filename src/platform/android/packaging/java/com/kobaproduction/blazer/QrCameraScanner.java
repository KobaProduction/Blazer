package com.kobaproduction.blazer;

import android.app.Activity;
import android.app.Dialog;
import android.graphics.ImageFormat;
import android.hardware.Camera;
import android.os.Handler;
import android.os.HandlerThread;
import android.view.Surface;
import android.view.SurfaceHolder;
import android.view.SurfaceView;
import android.view.WindowManager;
import java.io.IOException;
import java.util.Collections;
import java.util.List;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.function.Consumer;

/** A bounded, in-memory scanner. The camera and the decoder both run off the UI thread. */
@SuppressWarnings("deprecation")
final class QrCameraScanner implements SurfaceHolder.Callback {
    private static final int MAX_PREVIEW_PIXELS = 1280 * 720;
    private static final long SCAN_PERIOD_MS = 240;

    private final Activity activity;
    private final Consumer<String> found;
    private final Runnable failed;
    private final Runnable cancelled;
    private final HandlerThread thread = new HandlerThread("qr-camera");
    private final AtomicBoolean closed = new AtomicBoolean();
    private Handler worker;
    private final Dialog dialog;
    private final QrCameraView page;
    private Camera camera;
    private Camera.Size cameraSize;
    private int cameraIndex;
    private int displayAngle;

    QrCameraScanner(Activity activity, String title, String hint, String cancel,
            Consumer<String> found, Runnable failed, Runnable cancelled) {
        this.activity = activity;
        this.found = found;
        this.failed = failed;
        this.cancelled = cancelled;
        dialog = new Dialog(activity, R.style.BlazerTheme);
        page = new QrCameraView(activity, title, hint, cancel, this::cancel);
    }

    void open() {
        try {
            thread.start();
            worker = new Handler(thread.getLooper());
            showPreview();
        } catch (RuntimeException failure) {
            finish(failed);
        }
    }

    private void showPreview() {
        SurfaceView preview = page.preview();
        preview.getHolder().addCallback(this);
        page.addOnLayoutChangeListener((view, left, top, right, bottom, oldLeft, oldTop,
                oldRight, oldBottom) -> {
            int angle = displayAngle(activity);
            worker.post(() -> updateDisplayAngle(angle));
        });
        MainActivity.configureInsets(dialog.getWindow(), page);
        dialog.getWindow().setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_STATE_ALWAYS_HIDDEN);
        dialog.setContentView(page);
        dialog.setCanceledOnTouchOutside(false);
        dialog.setOnCancelListener(ignored -> cancel());
        dialog.setOnDismissListener(ignored -> release());
        dialog.show();
        dialog.getWindow().setLayout(WindowManager.LayoutParams.MATCH_PARENT,
            WindowManager.LayoutParams.MATCH_PARENT);
    }

    @Override public void surfaceCreated(SurfaceHolder holder) {
        int angle = displayAngle(activity);
        worker.post(() -> start(holder, angle));
    }

    @Override public void surfaceChanged(SurfaceHolder holder, int format, int width, int height) {}

    @Override public void surfaceDestroyed(SurfaceHolder holder) {
        worker.post(this::stopPreview);
    }

    void cancel() {
        finish(cancelled);
    }

    private void finish(Runnable outcome) {
        if (!release()) return;
        try {
            dialog.dismiss();
        } finally {
            outcome.run();
        }
    }

    private boolean release() {
        if (!closed.compareAndSet(false, true)) return false;
        if (worker == null || !worker.post(() -> {
            try {
                stopPreview();
            } finally {
                thread.quitSafely();
            }
        })) thread.quitSafely();
        return true;
    }

    private void stopPreview() {
        if (camera == null) return;
        camera.release();
        camera = null;
        cameraSize = null;
    }

    private void start(SurfaceHolder holder, int rotation) {
        if (closed.get()) return;
        try {
            cameraIndex = cameraIndex();
            camera = Camera.open(cameraIndex);
            camera.setErrorCallback((error, active) -> {
                if (active == camera) reportFailure();
            });
            Camera.Parameters settings = camera.getParameters();
            Camera.Size size = previewSize(settings);
            settings.setPreviewFormat(ImageFormat.NV21);
            settings.setPreviewSize(size.width, size.height);
            List<String> focusModes = settings.getSupportedFocusModes();
            if (focusModes != null && focusModes.contains(Camera.Parameters.FOCUS_MODE_CONTINUOUS_PICTURE)) {
                settings.setFocusMode(Camera.Parameters.FOCUS_MODE_CONTINUOUS_PICTURE);
            }
            camera.setParameters(settings);
            cameraSize = size;
            applyDisplayAngle(rotation);
            camera.setPreviewDisplay(holder);
            camera.setPreviewCallbackWithBuffer((frame, active) -> scan(frame, size, active));
            camera.addCallbackBuffer(new byte[size.width * size.height * 3 / 2]);
            camera.startPreview();
        } catch (IOException | RuntimeException failure) {
            reportFailure();
        }
    }

    private void updateDisplayAngle(int rotation) {
        if (closed.get() || camera == null || displayAngle == rotation) return;
        try {
            applyDisplayAngle(rotation);
        } catch (RuntimeException failure) {
            reportFailure();
        }
    }

    private void applyDisplayAngle(int rotation) {
        int angle = orientation(cameraIndex, rotation);
        camera.setDisplayOrientation(angle);
        displayAngle = rotation;
        boolean rotated = angle % 180 != 0;
        int width = rotated ? cameraSize.height : cameraSize.width;
        int height = rotated ? cameraSize.width : cameraSize.height;
        activity.runOnUiThread(() -> {
            if (!closed.get()) page.setPreviewSize(width, height);
        });
    }

    private void reportFailure() {
        activity.runOnUiThread(() -> finish(failed));
    }

    private void scan(byte[] frame, Camera.Size size, Camera active) {
        if (closed.get() || frame == null) return;
        String result = NativeSession.decodeQrFrame(frame, size.width, size.height);
        if (result.isEmpty()) {
            worker.postDelayed(() -> {
                if (!closed.get() && camera == active) active.addCallbackBuffer(frame);
            }, SCAN_PERIOD_MS);
            return;
        }
        activity.runOnUiThread(() -> finish(() -> found.accept(result)));
    }

    private static int cameraIndex() {
        int count = Camera.getNumberOfCameras();
        Camera.CameraInfo info = new Camera.CameraInfo();
        for (int index = 0; index < count; index++) {
            Camera.getCameraInfo(index, info);
            if (info.facing == Camera.CameraInfo.CAMERA_FACING_BACK) return index;
        }
        return 0;
    }

    private static Camera.Size previewSize(Camera.Parameters settings) {
        Camera.Size chosen = null;
        List<Camera.Size> sizes = settings.getSupportedPreviewSizes();
        if (sizes == null) sizes = Collections.singletonList(settings.getPreviewSize());
        for (Camera.Size size : sizes) {
            int pixels = size.width * size.height;
            if (pixels <= MAX_PREVIEW_PIXELS && (chosen == null || pixels > chosen.width * chosen.height)) {
                chosen = size;
            }
        }
        if (chosen == null) throw new IllegalStateException("No bounded preview size");
        return chosen;
    }

    private static int orientation(int index, int rotation) {
        Camera.CameraInfo info = new Camera.CameraInfo();
        Camera.getCameraInfo(index, info);
        if (info.facing == Camera.CameraInfo.CAMERA_FACING_FRONT) {
            return (720 - info.orientation - rotation) % 360;
        }
        return (360 + info.orientation - rotation) % 360;
    }

    private static int displayAngle(Activity activity) {
        return switch (activity.getWindowManager().getDefaultDisplay().getRotation()) {
            case Surface.ROTATION_90 -> 90;
            case Surface.ROTATION_180 -> 180;
            case Surface.ROTATION_270 -> 270;
            default -> 0;
        };
    }
}
