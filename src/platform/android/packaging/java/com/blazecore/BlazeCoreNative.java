package com.blazecore;

import android.net.VpnService;
import java.util.function.LongSupplier;

public final class BlazeCoreNative {
    private static final boolean AVAILABLE = load();

    private static boolean load() {
        try {
            System.loadLibrary("blazecore");
            return CoreBuild.VERSION.equals(getVersion()) && init("off") == 0;
        } catch (UnsatisfiedLinkError failure) {
            return false;
        }
    }

    public static boolean available() { return AVAILABLE; }
    private static native int init(String logLevel);
    private static native String getVersion();
    private static native int validateConfig(String config);
    public static boolean validConfig(String config) {
        if (!AVAILABLE) return false;
        try {
            // Earlier releases validate as part of start().
            return (getCapabilities() & 8L) == 0 || validateConfig(config) == 0;
        } catch (UnsatisfiedLinkError unavailableAbi) {
            return false;
        }
    }
    public static native long start(String config, VpnService protector);
    public static native void stop(long handle);
    public static native boolean isRunning();
    public static native boolean notifyNetworkChanged(long handle);

    // Bit 0 is the reviewed core ABI's named-selector control capability.
    public static native long getCapabilities();
    public static native String offlineProbe(String profile);
    private static native String runtimeConfig(long handle, String request);
    public static native int selectOutbound(long handle, String group, String member);

    public static boolean selectorControlAvailable() {
        if (!AVAILABLE) return false;
        try {
            return (getCapabilities() & 1L) != 0;
        } catch (UnsatisfiedLinkError unavailableAbi) {
            return false;
        }
    }

    public static boolean runtimeConfigAvailable() {
        if (!AVAILABLE) return false;
        try {
            return (getCapabilities() & 16L) != 0;
        } catch (UnsatisfiedLinkError unavailableAbi) {
            return false;
        }
    }

    public static boolean icmpProbeAvailable() {
        if (!AVAILABLE) return false;
        try {
            return (getCapabilities() & 4L) != 0;
        } catch (UnsatisfiedLinkError unavailableAbi) {
            return false;
        }
    }

    public static String runtimeConfigForSession(long expectedHandle, String request, LongSupplier handle) {
        if (!AVAILABLE) return null;
        return RuntimeConfigGate.call(expectedHandle, request, handle,
                BlazeCoreNative::getCapabilities, BlazeCoreNative::runtimeConfig);
    }

    static final class RuntimeConfigGate {
        private static final long CAPABILITY = 1L << 4;

        @FunctionalInterface
        interface NativeRequest {
            String submit(long handle, String request);
        }

        static String call(long expected, String request, LongSupplier handle,
                LongSupplier capabilities, NativeRequest invoke) {
            if (expected <= 0 || handle.getAsLong() != expected) return null;
            try {
                if ((capabilities.getAsLong() & CAPABILITY) == 0 || handle.getAsLong() != expected) return null;
                String response = invoke.submit(expected, request);
                return handle.getAsLong() == expected ? response : null;
            } catch (UnsatisfiedLinkError unavailableAbi) {
                return null;
            }
        }

        private RuntimeConfigGate() {}
    }

    private BlazeCoreNative() {}
}
