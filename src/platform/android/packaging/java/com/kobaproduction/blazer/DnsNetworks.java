package com.kobaproduction.blazer;

import android.net.ConnectivityManager;
import android.net.LinkProperties;
import android.net.Network;
import android.net.NetworkCapabilities;
import android.net.NetworkRequest;
import android.os.Build;
import android.os.Handler;
import java.util.HashMap;
import java.util.Map;
import java.util.function.Consumer;

// Observe physical networks, even while the default network for this app is the VPN.
final class DnsNetworks extends ConnectivityManager.NetworkCallback {
    private final Map<Network, Integer> ranks = new HashMap<>();
    private final Map<Network, UnderlyingDns> resolvers = new HashMap<>();
    private final Consumer<DnsNetworks> changed;
    private Network best;
    private Network published;

    DnsNetworks(Consumer<DnsNetworks> changed) {
        this.changed = changed;
    }

    static String offlineServers(ConnectivityManager manager) {
        if (manager == null) return null;
        Network initial = manager.getActiveNetwork();
        if (initial == null) return null;
        DnsNetworks snapshot = new DnsNetworks(ignored -> {});
        snapshot.seed(manager, initial);
        String servers = snapshot.servers();
        return initial.equals(manager.getActiveNetwork()) ? servers : null;
    }

    static DnsNetworks observe(ConnectivityManager manager, Handler handler, Consumer<DnsNetworks> changed) {
        DnsNetworks observer = new DnsNetworks(changed);
        Network initial = manager.getActiveNetwork();
        if (initial != null) observer.seed(manager, initial);
        NetworkRequest request = new NetworkRequest.Builder()
            .addCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)
            .addCapability(NetworkCapabilities.NET_CAPABILITY_NOT_VPN).build();
        if (Build.VERSION.SDK_INT >= 31) {
            manager.registerBestMatchingNetworkCallback(request, observer, handler);
        } else {
            manager.registerNetworkCallback(request, observer, handler);
        }
        return observer;
    }

    private void seed(ConnectivityManager manager, Network network) {
        NetworkCapabilities caps = manager.getNetworkCapabilities(network);
        if (caps == null || !caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_VPN)
                || !caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)) return;
        LinkProperties links = manager.getLinkProperties(network);
        if (links == null) return;
        onCapabilitiesChanged(network, caps);
        onLinkPropertiesChanged(network, links);
    }

    @Override public synchronized void onAvailable(Network network) {
        if (Build.VERSION.SDK_INT >= 31 && !network.equals(best)) {
            ranks.clear();
            resolvers.clear();
            best = network;
        }
    }

    @Override public synchronized void onCapabilitiesChanged(Network network, NetworkCapabilities caps) {
        if (!caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_VPN)
                || !caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)) {
            onLost(network);
            return;
        }
        int rank = caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_VALIDATED) ? 4 : 0;
        if (!caps.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR)) rank += 2;
        if (caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_METERED)) rank++;
        ranks.put(network, rank);
        choose();
    }

    @Override public synchronized void onLinkPropertiesChanged(Network network, LinkProperties links) {
        if (!ranks.containsKey(network)) return;
        resolvers.put(network, new UnderlyingDns(network, links));
        choose();
    }

    @Override public synchronized void onLost(Network network) {
        ranks.remove(network);
        resolvers.remove(network);
        if (network.equals(best)) best = null;
        choose();
    }

    private void choose() {
        for (Network candidate : resolvers.keySet()) {
            if (ranks.getOrDefault(candidate, -1) > ranks.getOrDefault(best, -1)) best = candidate;
        }
        if (best == null) {
            published = null;
        } else if (resolvers.containsKey(best) && !best.equals(published)) {
            published = best;
            changed.accept(this);
        }
    }

    String servers() {
        UnderlyingDns selected;
        synchronized (this) { selected = resolvers.get(best); }
        if (selected == null) return null;
        // A strict Private DNS lookup can outlive the network that supplied it.
        String servers = selected.servers();
        synchronized (this) {
            if (resolvers.get(best) != selected) return null;
            // An attached network with no usable resolver must invalidate the old profile at once.
            return servers == null ? "[]" : servers;
        }
    }
}
