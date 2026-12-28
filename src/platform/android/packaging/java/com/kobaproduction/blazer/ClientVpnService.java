package com.kobaproduction.blazer;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.content.Context;
import android.content.Intent;
import android.net.ConnectivityManager;
import android.net.LinkProperties;
import android.net.Network;
import android.net.NetworkCapabilities;
import android.net.NetworkRequest;
import android.net.VpnService;
import android.os.Handler;
import android.os.Looper;
import android.os.ParcelFileDescriptor;
import android.os.SystemClock;
import com.blazecore.BlazeCoreNative;
import java.io.IOException;
import java.net.Inet4Address;
import java.net.Inet6Address;
import java.util.HashSet;
import java.util.Set;
import java.util.concurrent.atomic.AtomicReference;
import java.util.function.LongSupplier;

public final class ClientVpnService extends VpnService {
    private static final String CHANNEL = "vpn";
    private static final String TUN_ADDRESS = "10.233.0.1";
    private static final Handler MAIN = new Handler(Looper.getMainLooper());
    private static final AtomicReference<ClientVpnService> active = new AtomicReference<>();
    private final VpnTunnelLease tunnelLease = new VpnTunnelLease();
    private volatile boolean revoked;
    private volatile ParcelFileDescriptor descriptor;
    private volatile long engineHandle;
    private long startRequest;
    private volatile RouteObserver routeObserver;
    private volatile DnsNetworks underlying;

    static void request(Context context) {
        context.startForegroundService(new Intent(context, ClientVpnService.class));
    }

    @Override public int onStartCommand(Intent intent, int flags, int startId) {
        startForeground(1, notification());
        if (!active.compareAndSet(null, this)) return START_NOT_STICKY;
        startRequest = NativeSession.requestTunnelStart();
        if (startRequest == 0) releaseService();
        return START_NOT_STICKY;
    }

    static void onNativeUpdate() {
        ClientVpnService service = active.get();
        if (service == null || service.startRequest == 0) return;
        int outcome = NativeSession.tunnelStartOutcome(service.startRequest);
        if (outcome == 0) return;
        service.startRequest = 0;
        if (outcome < 0) service.releaseService();
    }

    private void releaseService() {
        if (!active.compareAndSet(this, null)) return;
        MAIN.post(() -> {
            if (active.get() != this) stopSelf();
        });
    }

    @Override public void onRevoke() {
        disconnect();
    }

    @Override public void onDestroy() {
        if (active.get() == this) disconnect();
        super.onDestroy();
    }

    private synchronized void disconnect() {
        if (revoked) return;
        revoked = true;
        tunnelLease.invalidate();
        // A replacement may start before this callback runs; service startup also runs on main.
        MAIN.post(() -> {
            if (active.get() == this) NativeSession.disconnect();
        });
    }

    static int openTunnel() {
        ClientVpnService service = active.get();
        return service == null ? -1 : service.establishTunnel();
    }

    private int establishTunnel() {
        if (revoked || active.get() != this || descriptor != null) return -1;
        try {
            RouteObserver observer = new RouteObserver(SystemClock::elapsedRealtime);
            NetworkRequest vpn = new NetworkRequest.Builder()
                .addTransportType(NetworkCapabilities.TRANSPORT_VPN)
                .removeCapability(NetworkCapabilities.NET_CAPABILITY_NOT_VPN)
                .build();
            ConnectivityManager manager = getSystemService(ConnectivityManager.class);
            underlying = DnsNetworks.observe(manager, MAIN, this::networkChanged);
            manager.registerNetworkCallback(vpn, observer);
            routeObserver = observer;
            String sessionName = getApplicationInfo().loadLabel(getPackageManager()).toString();
            descriptor = new Builder().setSession(sessionName).setMtu(1500)
                .addAddress(TUN_ADDRESS, 30).addAddress("fd73:686f:6573::1", 126)
                .addRoute("0.0.0.0", 0).addRoute("::", 0)
                .addDnsServer(TunnelDns.ADDRESS).establish();
            return descriptor == null ? -1 : descriptor.getFd();
        } catch (IllegalArgumentException | IllegalStateException | SecurityException failure) {
            return -1;
        }
    }

    static boolean startTunnel(String config) {
        ClientVpnService service = active.get();
        return service != null && service.startOwnedTunnel(config);
    }

    private boolean startOwnedTunnel(String config) {
        ParcelFileDescriptor tunnel = ownedInterface();
        if (tunnel == null || engineHandle > 0 || !BlazeCoreNative.validConfig(config)
                || ownedInterface() != tunnel) return false;
        engineHandle = BlazeCoreNative.start(config, this);
        if (engineHandle <= 0 || ownedInterface() != tunnel) return false;
        tunnelLease.publish(tunnel, engineHandle);
        return tunnelLease.capture(this::ownedInterface).getAsLong() == engineHandle;
    }

    private ParcelFileDescriptor ownedInterface() {
        return !revoked && active.get() == this ? descriptor : null;
    }

    static boolean tunnelRunning() {
        ClientVpnService service = active.get();
        return service != null && !service.revoked && service.engineHandle > 0 && BlazeCoreNative.isRunning();
    }

    static long tunnelHandle() {
        return ownedTunnel().getAsLong();
    }

    static String runtimeConfig(long expectedHandle, String request) {
        return BlazeCoreNative.runtimeConfigForSession(expectedHandle, request, ownedTunnel());
    }

    private static LongSupplier ownedTunnel() {
        ClientVpnService service = active.get();
        return service == null ? () -> 0 : service.tunnelLease.capture(service::ownedInterface);
    }

    static boolean selectorControlReady(long expectedHandle) {
        LongSupplier lease = ownedTunnel();
        return expectedHandle > 0 && lease.getAsLong() == expectedHandle
            && BlazeCoreNative.selectorControlAvailable() && BlazeCoreNative.isRunning()
            && lease.getAsLong() == expectedHandle;
    }

    static boolean selectOutbound(long expectedHandle, String group, String member) {
        LongSupplier lease = ownedTunnel();
        if (expectedHandle <= 0 || lease.getAsLong() != expectedHandle
                || !BlazeCoreNative.selectorControlAvailable() || lease.getAsLong() != expectedHandle) return false;
        try {
            return BlazeCoreNative.selectOutbound(expectedHandle, group, member) == 0
                && lease.getAsLong() == expectedHandle;
        } catch (UnsatisfiedLinkError unavailableAbi) {
            return false;
        }
    }

    static String underlyingDns(ConnectivityManager manager) {
        ClientVpnService service = active.get();
        if (service == null) {
            String servers = DnsNetworks.offlineServers(manager);
            return active.get() == null ? servers : null;
        }
        DnsNetworks dns = service.underlying;
        if (dns == null || service.ownedInterface() == null) return null;
        String servers = dns.servers();
        return service.underlying == dns && service.ownedInterface() != null ? servers : null;
    }

    private void networkChanged(DnsNetworks source) {
        LongSupplier lease = tunnelLease.capture(this::ownedInterface);
        long handle = lease.getAsLong();
        if (handle > 0 && underlying == source && lease.getAsLong() == handle) {
            BlazeCoreNative.notifyNetworkChanged(handle);
        }
    }

    static long tunnelRouteLossMillis() {
        ClientVpnService service = active.get();
        if (service == null || service.revoked) return Long.MAX_VALUE;
        RouteObserver observer = service.routeObserver;
        return observer == null ? Long.MAX_VALUE : observer.lossMillis();
    }

    static boolean stopTunnel() {
        ClientVpnService service = active.get();
        if (service == null) return true;
        service.tunnelLease.invalidate();
        if (service.engineHandle > 0) {
            BlazeCoreNative.stop(service.engineHandle);
            if (BlazeCoreNative.isRunning()) return false;
            service.engineHandle = 0;
        }
        service.closeTunnel();
        service.releaseService();
        return true;
    }

    private void closeTunnel() {
        if (underlying != null) {
            getSystemService(ConnectivityManager.class).unregisterNetworkCallback(underlying);
            underlying = null;
        }
        if (routeObserver != null) {
            getSystemService(ConnectivityManager.class).unregisterNetworkCallback(routeObserver);
            routeObserver = null;
        }
        if (descriptor == null) return;
        try {
            descriptor.close();
        } catch (IOException failure) {
            // ParcelFileDescriptor closes its handle even if the close reports an error.
        } finally {
            descriptor = null;
        }
    }

    static final class RouteObserver extends ConnectivityManager.NetworkCallback {
        private final Set<Long> routedNetworks = new HashSet<>();
        private final LongSupplier elapsedRealtime;
        private long missingSince;

        RouteObserver(LongSupplier elapsedRealtime) {
            this.elapsedRealtime = elapsedRealtime;
            missingSince = elapsedRealtime.getAsLong();
        }

        @Override public void onLinkPropertiesChanged(Network network, LinkProperties links) {
            boolean assigned = links.getLinkAddresses().stream()
                .anyMatch(link -> TUN_ADDRESS.equals(link.getAddress().getHostAddress()));
            boolean ipv4 = links.getRoutes().stream().anyMatch(route ->
                route.isDefaultRoute() && route.getDestination().getAddress() instanceof Inet4Address);
            boolean ipv6 = links.getRoutes().stream().anyMatch(route ->
                route.isDefaultRoute() && route.getDestination().getAddress() instanceof Inet6Address);
            update(network.getNetworkHandle(), assigned && ipv4 && ipv6 && TunnelDns.assigned(links));
        }

        @Override public void onLost(Network network) {
            update(network.getNetworkHandle(), false);
        }

        synchronized void update(long network, boolean routed) {
            if (routed) {
                routedNetworks.add(network);
            } else if (routedNetworks.remove(network) && routedNetworks.isEmpty()) {
                missingSince = elapsedRealtime.getAsLong();
            }
        }

        synchronized long lossMillis() {
            return routedNetworks.isEmpty() ? elapsedRealtime.getAsLong() - missingSince : -1;
        }
    }

    private Notification notification() {
        NotificationManager manager = getSystemService(NotificationManager.class);
        CharSequence title = getApplicationInfo().loadLabel(getPackageManager());
        manager.createNotificationChannel(new NotificationChannel(CHANNEL, title, NotificationManager.IMPORTANCE_LOW));
        Notification.Builder builder = new Notification.Builder(this, CHANNEL).setContentTitle(title)
            .setSmallIcon(android.R.drawable.ic_lock_lock).setOngoing(true);
        Intent launcher = getPackageManager().getLaunchIntentForPackage(getPackageName());
        if (launcher != null) {
            builder.setContentIntent(PendingIntent.getActivity(this, 0, launcher,
                PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT));
        }
        return builder.build();
    }
}
