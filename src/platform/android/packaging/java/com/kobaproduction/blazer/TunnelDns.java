package com.kobaproduction.blazer;

import android.net.LinkProperties;

final class TunnelDns {
    static final String ADDRESS = "10.233.0.2";

    private TunnelDns() {}

    static boolean assigned(LinkProperties links) {
        return links.getDnsServers().size() == 1
            && ADDRESS.equals(links.getDnsServers().get(0).getHostAddress());
    }
}
