package com.kobaproduction.blazer;

import java.util.concurrent.CountDownLatch;
import java.util.concurrent.Executors;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicReference;

public final class VpnTunnelLeaseFixture {
    public static void main(String[] args) throws Exception {
        establishedTunnelDoesNotBindAnEarlierRequest();
        invalidationDuringOwnershipReadRejectsTheRequest();
        blockedUpdateCannotAcknowledgeAReplacement();
        System.out.println("Android service tunnel lease fixtures passed.");
    }

    private static void establishedTunnelDoesNotBindAnEarlierRequest() {
        var lease = new VpnTunnelLease();
        var descriptor = new Object();
        var notStarted = lease.capture(() -> descriptor);
        lease.publish(descriptor, 0);
        require(lease.capture(() -> descriptor).getAsLong() == 0, "failed start published");
        lease.publish(descriptor, 7);
        require(notStarted.getAsLong() == 0, "pre-start request retargeted");
        require(lease.capture(() -> descriptor).getAsLong() == 7, "owned tunnel not available");
        require(lease.capture(Object::new).getAsLong() == 0, "replacement descriptor accepted");
        require(lease.capture(() -> null).getAsLong() == 0, "non-owner accepted");
    }

    private static void invalidationDuringOwnershipReadRejectsTheRequest() {
        var lease = new VpnTunnelLease();
        var descriptor = new Object();
        lease.publish(descriptor, 7);
        var claimed = lease.capture(() -> {
            lease.invalidate();
            return descriptor;
        });
        require(claimed.getAsLong() == 0, "received handle after the stop started");
    }

    private static void blockedUpdateCannotAcknowledgeAReplacement() throws Exception {
        var lease = new VpnTunnelLease();
        var initial = new Object();
        var replacement = new Object();
        var descriptor = new AtomicReference<>(initial);
        lease.publish(initial, 7);
        var captured = lease.capture(descriptor::get);
        var dispatched = new CountDownLatch(1);
        var returned = new CountDownLatch(1);
        var worker = Executors.newSingleThreadExecutor();
        try {
            var acknowledgement = worker.submit(() -> {
                require(captured.getAsLong() == 7, "old owner missing before dispatch");
                dispatched.countDown();
                require(returned.await(5, TimeUnit.SECONDS), "fake JNI did not return");
                return captured.getAsLong();
            });
            require(dispatched.await(5, TimeUnit.SECONDS), "fake JNI did not start");
            lease.invalidate();
            require(captured.getAsLong() == 0, "closed owner still visible");
            descriptor.set(replacement);
            lease.publish(replacement, 7);
            returned.countDown();
            require(acknowledgement.get(5, TimeUnit.SECONDS) == 0, "late acknowledgement accepted");
            require(lease.capture(descriptor::get).getAsLong() == 7, "replacement lost ownership");
        } finally {
            returned.countDown();
            worker.shutdownNow();
        }
    }

    private static void require(boolean passed, String message) {
        if (!passed) throw new AssertionError(message);
    }
}
