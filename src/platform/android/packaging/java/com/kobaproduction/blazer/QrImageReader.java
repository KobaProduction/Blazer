package com.kobaproduction.blazer;

import android.content.ContentResolver;
import android.content.res.AssetFileDescriptor;
import android.net.Uri;
import android.os.CancellationSignal;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.function.Consumer;
import org.json.JSONException;
import org.json.JSONObject;

/** Reads a selected document, with completion and cancellation owned by the main thread. */
final class QrImageReader {
    private static final int MAX_IMAGE_BYTES = 32 * 1024 * 1024;
    private static final long READ_TIMEOUT_MILLIS = 10_000;
    private static final Handler MAIN = new Handler(Looper.getMainLooper());
    // Providers can ignore cancellation. Keep one slot across Activity instances until work exits.
    private static final AtomicBoolean BUSY = new AtomicBoolean();

    interface Source {
        AssetFileDescriptor open(CancellationSignal signal) throws IOException;
    }

    private Read current;

    void read(ContentResolver resolver, Uri uri, Consumer<String> result) {
        read(signal -> resolver.openAssetFileDescriptor(uri, "r", signal), READ_TIMEOUT_MILLIS, result);
    }

    void read(Source source, long timeoutMillis, Consumer<String> result) {
        cancel();
        if (!BUSY.compareAndSet(false, true)) {
            result.accept(null);
            return;
        }
        Read read = new Read(source, SystemClock.uptimeMillis() + timeoutMillis, text -> {
            current = null;
            result.accept(text);
        });
        current = read;
        MAIN.postAtTime(read.timeout, read.deadline);
        new Thread(read::run, "blazer-qr").start();
    }

    void cancel() {
        if (current != null) current.retire();
        current = null;
    }

    private static final class Read {
        final long deadline;
        final Runnable timeout = () -> complete(null);
        private final Source source;
        private final CancellationSignal signal = new CancellationSignal();
        private Consumer<String> result;

        // The worker and cancellation thread exchange descriptor ownership under this lock.
        private volatile boolean cancelled;
        private AssetFileDescriptor descriptor;
        private boolean workerFinished;
        private boolean cancellationRunning;

        Read(Source source, long deadline, Consumer<String> result) {
            this.source = source;
            this.deadline = deadline;
            this.result = result;
        }

        void run() {
            String text = null;
            try {
                byte[] image = readImage();
                if (image != null && !cancelled) {
                    JSONObject decoded = new JSONObject(NativeSession.decodeQrImage(image));
                    text = decoded.optString("text", null);
                }
            } catch (IOException | RuntimeException | JSONException failure) {
                // A failed open, read or decode yields the same import error.
            } finally {
                workerFinished();
            }
            String decoded = text;
            MAIN.post(() -> complete(decoded));
        }

        private byte[] readImage() throws IOException {
            if (cancelled) return null;
            AssetFileDescriptor opened = source.open(signal);
            if (opened == null) return null;
            if (!register(opened)) {
                opened.close();
                return null;
            }
            try {
                return readBytes(opened.createInputStream());
            } finally {
                close(takeDescriptor());
            }
        }

        private byte[] readBytes(InputStream source) throws IOException {
            ByteArrayOutputStream image = new ByteArrayOutputStream();
            byte[] buffer = new byte[8192];
            while (!cancelled) {
                int count = source.read(buffer);
                if (count == -1) return image.toByteArray();
                if (count > MAX_IMAGE_BYTES - image.size()) return null;
                image.write(buffer, 0, count);
            }
            return null;
        }

        private synchronized boolean register(AssetFileDescriptor opened) {
            if (cancelled) return false;
            descriptor = opened;
            return true;
        }

        private synchronized AssetFileDescriptor takeDescriptor() {
            AssetFileDescriptor opened = descriptor;
            descriptor = null;
            return opened;
        }

        private void complete(String text) {
            Consumer<String> callback = result;
            if (callback == null) return;
            boolean expired = SystemClock.uptimeMillis() >= deadline;
            retire();
            callback.accept(expired ? null : text);
        }

        void retire() {
            MAIN.removeCallbacks(timeout);
            result = null;
            AssetFileDescriptor opened;
            synchronized (this) {
                if (workerFinished || cancelled) return;
                cancelled = true;
                cancellationRunning = true;
                opened = takeDescriptor();
            }
            new Thread(() -> cancelProvider(opened), "blazer-qr-cancel").start();
        }

        private void cancelProvider(AssetFileDescriptor opened) {
            try {
                // CancellationSignal covers open. Once a stream exists, close its descriptor.
                if (opened == null) signal.cancel();
                else close(opened);
            } catch (RuntimeException failure) {
                // A provider can fail or ignore cancellation.
            } finally {
                synchronized (this) {
                    cancellationRunning = false;
                    if (workerFinished) BUSY.set(false);
                }
            }
        }

        private synchronized void workerFinished() {
            workerFinished = true;
            if (!cancellationRunning) BUSY.set(false);
        }
    }

    private static void close(AssetFileDescriptor descriptor) {
        if (descriptor == null) return;
        try {
            descriptor.close();
        } catch (IOException ignored) {
            // The import result depends on the bytes read before close.
        }
    }
}
