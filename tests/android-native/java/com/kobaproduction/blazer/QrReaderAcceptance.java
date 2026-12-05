package com.kobaproduction.blazer;

import android.app.Instrumentation;
import java.io.IOException;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.concurrent.atomic.AtomicReference;

final class QrReaderAcceptance {
    static void run(Instrumentation instrumentation) throws Exception {
        exercise(instrumentation, false);
        exercise(instrumentation, true);
    }

    private static void exercise(Instrumentation instrumentation, boolean retire) throws Exception {
        QrImageReader reader = new QrImageReader();
        CountDownLatch opened = new CountDownLatch(1);
        CountDownLatch cancelled = new CountDownLatch(1);
        CountDownLatch release = new CountDownLatch(1);
        CountDownLatch failed = new CountDownLatch(1);
        AtomicInteger results = new AtomicInteger();
        AtomicReference<Thread> worker = new AtomicReference<>();
        AtomicReference<Thread> canceller = new AtomicReference<>();

        try {
            instrumentation.runOnMainSync(() -> reader.read(signal -> {
                worker.set(Thread.currentThread());
                signal.setOnCancelListener(() -> {
                    canceller.set(Thread.currentThread());
                    cancelled.countDown();
                });
                opened.countDown();
                try {
                    if (!release.await(10, TimeUnit.SECONDS)) throw new IOException("fixture stalled");
                } catch (InterruptedException failure) {
                    Thread.currentThread().interrupt();
                    throw new IOException(failure);
                }
                return null;
            }, retire ? 10_000 : 1_000, text -> {
                results.incrementAndGet();
                if (text == null) failed.countDown();
            }));
            await(opened, "provider was not opened");
            if (retire) instrumentation.runOnMainSync(reader::cancel);
            else await(failed, "timeout was not delivered while provider was still open");
            await(cancelled, "provider did not receive cancellation");
            require(worker.get().isAlive(), "provider must still hold the shared slot");

            CountDownLatch rejected = new CountDownLatch(1);
            instrumentation.runOnMainSync(() -> new QrImageReader().read(signal -> {
                throw new AssertionError("a second worker opened a provider");
            }, 1_000, text -> {
                if (text == null) rejected.countDown();
            }));
            require(rejected.getCount() == 0, "second reader was not rejected immediately");
        } finally {
            release.countDown();
            join(worker.get(), "fixture provider did not return");
            join(canceller.get(), "fixture cancellation did not return");
        }

        instrumentation.waitForIdleSync();
        require(results.get() == (retire ? 0 : 1), "late completion escaped the retired read");
    }

    private static void await(CountDownLatch latch, String message) throws InterruptedException {
        require(latch.await(5, TimeUnit.SECONDS), message);
    }

    private static void join(Thread thread, String message) throws InterruptedException {
        if (thread == null) return;
        thread.join(5_000);
        require(!thread.isAlive(), message);
    }

    private static void require(boolean condition, String message) {
        if (!condition) throw new AssertionError(message);
    }

    private QrReaderAcceptance() {}
}
