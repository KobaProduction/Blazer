package com.kobaproduction.blazer;

import java.lang.ref.WeakReference;

/** JNI boundary for the rendering surface. NativeSession owns the process-wide client. */
final class EguiNative {
    private static volatile WeakReference<EguiSurface> surface = new WeakReference<>(null);

    static native long create(int updateRevision, boolean githubUpdates);
    static native void destroy(long handle);
    static native void surfaceReset(long handle);
    private static native byte[] renderFrame(long handle, Viewport viewport, long nowNanos);
    private static native void pointerEvent(long handle, int action, Pointer pointer);
    static native void text(long handle, String text);
    private static native void keyEvent(long handle, KeyStroke key);
    static native void paste(long handle, String text);
    static native void ime(long handle, int phase, String text);
    static native void deleteSurrounding(long handle, int before, int after);
    static final int QR_CANCELLED = 0;
    static final int QR_READ = 1;
    static final int QR_FAILED = 2;
    private static native void qrResult(QrRequest request, int status, String text);

    static byte[] render(long handle, int width, int height, float density, long nowNanos) {
        return renderFrame(handle, new Viewport(width, height, density), nowNanos);
    }

    static void touch(long handle, int action, int pointerId, float x, float y) {
        pointerEvent(handle, action, new Pointer(pointerId, x, y));
    }

    static void key(long handle, int code, boolean down, int modifiers) {
        keyEvent(handle, new KeyStroke(code, down, modifiers));
    }

    static void importedQr(long handle, long operation, int status, String text) {
        qrResult(new QrRequest(handle, operation), status, text);
    }

    private static final class Viewport {
        private final int width;
        private final int height;
        private final float density;

        Viewport(int width, int height, float density) {
            this.width = width;
            this.height = height;
            this.density = density;
        }

        int width() { return width; }
        int height() { return height; }
        float density() { return density; }
    }

    private static final class Pointer {
        private final int id;
        private final float x;
        private final float y;

        Pointer(int id, float x, float y) {
            this.id = id;
            this.x = x;
            this.y = y;
        }

        int id() { return id; }
        float x() { return x; }
        float y() { return y; }
    }

    private static final class KeyStroke {
        private final int code;
        private final boolean down;
        private final int modifiers;

        KeyStroke(int code, boolean down, int modifiers) {
            this.code = code;
            this.down = down;
            this.modifiers = modifiers;
        }

        int code() { return code; }
        boolean down() { return down; }
        int modifiers() { return modifiers; }
    }

    private static final class QrRequest {
        private final long handle;
        private final long operation;

        QrRequest(long handle, long operation) {
            this.handle = handle;
            this.operation = operation;
        }

        long handle() { return handle; }
        long operation() { return operation; }
    }

    static void attach(EguiSurface view) {
        surface = new WeakReference<>(view);
    }

    static void detach(EguiSurface view) {
        if (surface.get() == view) surface = new WeakReference<>(null);
    }

    static void requestRender(long handle, long delayMillis) {
        EguiSurface view = find(handle);
        if (view != null) view.scheduleRender(delayMillis);
    }

    static boolean requestVpnConsent(long handle) {
        EguiSurface view = find(handle);
        return view != null && view.postToActivity(MainActivity::requestVpnConsent);
    }

    static boolean pickQrImage(long handle, long operation, String title) {
        EguiSurface view = find(handle);
        return view != null && view.postToActivity(
            activity -> activity.pickQrImage(operation, title),
            () -> view.submitInput(() -> importedQr(handle, operation, QR_FAILED, null)));
    }

    static boolean scanQrCamera(long handle, long operation, String title, String hint, String cancel) {
        EguiSurface view = find(handle);
        return view != null && view.postToActivity(
            activity -> activity.scanQrCamera(operation, title, hint, cancel),
            () -> view.submitInput(() -> importedQr(handle, operation, QR_FAILED, null)));
    }

    static void updateAction(long handle, int action) {
        EguiSurface view = find(handle);
        if (view != null) view.postToActivity(activity -> activity.updateAction(action));
    }

    static String updateStatus(long handle) {
        EguiSurface view = find(handle);
        return view == null ? "" : view.updateStatus();
    }

    private static EguiSurface find(long handle) {
        EguiSurface view = surface.get();
        return view != null && view.handle() == handle ? view : null;
    }

    private EguiNative() {}
}
