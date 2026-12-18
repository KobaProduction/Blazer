package com.kobaproduction.blazer;

import java.util.function.LongSupplier;
import java.util.function.Supplier;

/** A control request is valid only for the published TUN instance, not a recycled handle. */
final class VpnTunnelLease {
    private volatile Binding live;

    void publish(Object tunnel, long handle) {
        live = tunnel != null && handle > 0 ? new Binding(tunnel, handle) : null;
    }

    void invalidate() {
        live = null;
    }

    LongSupplier capture(Supplier<?> ownedTunnel) {
        Binding captured = live;
        return () -> current(captured, ownedTunnel);
    }

    private long current(Binding captured, Supplier<?> ownedTunnel) {
        return captured != null && ownedTunnel.get() == captured.tunnel() && live == captured
            ? captured.handle() : 0;
    }

    private record Binding(Object tunnel, long handle) {}
}
