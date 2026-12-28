package com.kobaproduction.blazer;

import android.net.LinkProperties;
import android.net.Network;
import android.os.Build;
import java.net.Inet6Address;
import java.net.InetAddress;
import java.net.UnknownHostException;
import java.util.Arrays;
import java.util.List;
import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

// Immutable link snapshot with lazy resolution of strict Private DNS.
final class UnderlyingDns {
    private final Network network;
    private final LinkProperties links;
    private String snapshot;

    UnderlyingDns(Network network, LinkProperties links) {
        this.network = network;
        this.links = links;
    }

    synchronized String servers() {
        if (snapshot != null) return snapshot;
        try {
            String name = Build.VERSION.SDK_INT >= 28 ? links.getPrivateDnsServerName() : null;
            boolean tls = name != null || (Build.VERSION.SDK_INT >= 28 && links.isPrivateDnsActive());
            List<InetAddress> addresses = name == null ? links.getDnsServers()
                : Arrays.asList(network.getAllByName(name));
            snapshot = endpoints(addresses, tls, name);
            return snapshot;
        } catch (UnknownHostException | JSONException | SecurityException failure) {
            return null;
        }
    }

    static String endpoints(List<InetAddress> addresses, boolean tls, String name) throws JSONException {
        JSONArray servers = new JSONArray();
        for (InetAddress address : addresses) {
            String ip = address.getHostAddress();
            if (address.isAnyLocalAddress() || address.isLoopbackAddress() || address.isLinkLocalAddress()
                    || address.isMulticastAddress() || TunnelDns.ADDRESS.equals(ip)) continue;
            if (address instanceof Inet6Address) ip = "[" + ip + "]";
            JSONObject server = new JSONObject().put("url", tls ? "tls://" + ip + ":853" : "udp://" + ip + ":53");
            if (name != null) server.put("server_name", name);
            servers.put(server);
        }
        return servers.length() == 0 ? null : servers.toString();
    }
}
