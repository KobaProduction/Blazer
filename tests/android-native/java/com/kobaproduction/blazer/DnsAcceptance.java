package com.kobaproduction.blazer;

import android.net.ConnectivityManager;
import android.net.LinkProperties;
import android.net.Network;
import android.os.Build;
import java.net.InetAddress;
import java.util.Arrays;
import org.json.JSONArray;
import org.json.JSONObject;

final class DnsAcceptance {
    private DnsAcceptance() {}

    static void run(ConnectivityManager manager) throws Exception {
        InetAddress vpn = InetAddress.getByName(TunnelDns.ADDRESS);
        InetAddress v4 = InetAddress.getByName("192.0.2.53");
        InetAddress v6 = InetAddress.getByName("2001:db8::53");
        require(UnderlyingDns.endpoints(Arrays.asList(vpn), false, null) == null);
        JSONArray plain = new JSONArray(UnderlyingDns.endpoints(Arrays.asList(vpn, v4), false, null));
        require(plain.length() == 1 && "udp://192.0.2.53:53".equals(plain.getJSONObject(0).getString("url")));
        String strict = UnderlyingDns.endpoints(Arrays.asList(v6), true, "dns.example");
        JSONObject server = new JSONArray(strict).getJSONObject(0);
        require(("tls://[" + v6.getHostAddress() + "]:853").equals(server.getString("url")));
        require("dns.example".equals(server.getString("server_name")));
        if (Build.VERSION.SDK_INT >= 29) checkNetworkChange(manager, v4, v6);
    }

    private static void checkNetworkChange(ConnectivityManager manager, InetAddress v4, InetAddress v6)
            throws Exception {
        Network network = manager.getActiveNetwork();
        require(network != null);
        int[] changes = {0};
        DnsNetworks observer = new DnsNetworks(ignored -> changes[0]++);
        observer.onAvailable(network);
        observer.onCapabilitiesChanged(network, manager.getNetworkCapabilities(network));
        LinkProperties links = new LinkProperties();
        links.setDnsServers(Arrays.asList(InetAddress.getByName(TunnelDns.ADDRESS)));
        require(TunnelDns.assigned(links));
        observer.onLinkPropertiesChanged(network, links);
        require("[]".equals(observer.servers()));
        links.setDnsServers(Arrays.asList(v4));
        require(!TunnelDns.assigned(links));
        observer.onLinkPropertiesChanged(network, links);
        require(observer.servers().contains(v4.getHostAddress()));
        links.setDnsServers(Arrays.asList(v6));
        observer.onLinkPropertiesChanged(network, links);
        require(observer.servers().contains(v6.getHostAddress()) && !observer.servers().contains(v4.getHostAddress()));
        require(changes[0] == 1);
        observer.onLost(network);
        require(observer.servers() == null);
        observer.onAvailable(network);
        observer.onCapabilitiesChanged(network, manager.getNetworkCapabilities(network));
        observer.onLinkPropertiesChanged(network, links);
        require(changes[0] == 2);
    }

    // The SOCKS fixtures answer A with a reserved address and zero TTL.
    static void verify(Network vpn, String label) throws Exception {
        InetAddress[] answers = vpn.getAllByName(label + ".fixture.test");
        require(Arrays.asList(answers).contains(InetAddress.getByName("192.0.2.9")));
    }

    private static void require(boolean valid) {
        if (!valid) throw new AssertionError("Android DNS contract failed");
    }
}
