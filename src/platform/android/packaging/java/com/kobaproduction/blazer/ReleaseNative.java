package com.kobaproduction.blazer;

import java.io.IOException;

/** Stateless bridge to the shared release policy. */
final class ReleaseNative {
    static {
        System.loadLibrary("blazer_android");
    }

    record Verified(String version, String channel, int sequence, int revision, String commit,
                    int versionCode, String display, String url, String name, String downloadUrl,
                    long size, String sha256) {}

    static native String manifestUrl(byte[] listing, boolean nightly) throws IOException;
    static native Verified verifyRelease(byte[] listing, byte[] manifest, boolean nightly) throws IOException;
    static native boolean isNewer(UpdateChannel candidate, UpdateChannel installed);

    private ReleaseNative() {}
}
