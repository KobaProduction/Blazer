package com.kobaproduction.blazer;

import android.app.Instrumentation;
import android.content.Context;
import android.net.ConnectivityManager;
import android.net.Network;
import android.net.NetworkCapabilities;
import android.net.VpnService;
import android.os.Bundle;
import com.blazecore.BlazeCoreNative;
import java.io.File;
import java.io.InputStream;
import java.lang.reflect.Method;
import java.net.InetSocketAddress;
import java.net.Socket;
import java.nio.charset.StandardCharsets;
import java.util.concurrent.atomic.AtomicLong;
import org.json.JSONObject;

/** Real ClientVpnService/JNI acceptance, packaged exclusively in local debug APKs. */
public final class AcceptanceInstrumentation extends Instrumentation {
    private Bundle arguments;

    @Override public void onCreate(Bundle values) {
        arguments = values;
        start();
    }

    @Override public void onStart() {
        Bundle result = new Bundle();
        File directory = null;
        try {
            Context context = getTargetContext();
            if ("true".equals(arguments.getString("qrReader"))) {
                QrReaderAcceptance.run(this);
                result.putString("stream", "PASS Android QR document timeout and cancellation\n");
                finish(0, result);
                return;
            }
            if ("true".equals(arguments.getString("routeLoss"))) {
                exerciseRouteLoss();
                result.putString("stream", "PASS brief Android TUN recovery between polls\n");
                finish(0, result);
                return;
            }
            if ("true".equals(arguments.getString("updater"))) {
                UpdateAcceptance.run(context);
                result.putString("stream", "PASS Android updater fixtures\n");
                finish(0, result);
                return;
            }
            if ("true".equals(arguments.getString("updateInstaller"))) {
                UpdateAcceptance.exerciseInstaller(this);
                result.putString("stream", "PASS Android installer session fixture\n");
                finish(0, result);
                return;
            }
            require(BlazeCoreNative.available(), "trusted BlazeCore library unavailable");
            require(BlazeCoreNative.selectorControlAvailable(), "selector-control ABI unavailable");
            require(VpnService.prepare(context) == null, "VPN consent must be granted on the isolated AVD");
            directory = new File(context.getNoBackupFilesDir(), "acceptance-" + System.nanoTime());
            Method open = NativeSession.class.getDeclaredMethod("open", String.class, boolean.class);
            open.setAccessible(true);
            require((Boolean) open.invoke(null, directory.getAbsolutePath(), true), "isolated client session failed");
            JSONObject imported = awaitCommand("import", decoded("config"));
            require(imported.isNull("error") && imported.getInt("profiles") == 1, "profile import failed: " + imported);
            if (arguments.containsKey("probe")) {
                require(!NativeSession.tunnelRunning(), "unexpected VPN before offline probe");
                verifyProbe(NativeSession.offlineProbe(decoded("probe")));
                require(!NativeSession.tunnelRunning(), "offline probe started VPN");
                stage("offline_probe_b");
                require(awaitCommand("probe_settings", "").isNull("error"), "cannot configure client checks");
                state("probe_all", "");
                long deadline = System.nanoTime() + 10_000_000_000L;
                while (state("status", "").optInt("reachable") != 1) {
                    require(System.nanoTime() < deadline, "client offline check failed");
                    Thread.sleep(40);
                }
                require(!NativeSession.tunnelRunning(), "client started a tunnel for ping");
                stage("offline_client_a");
            }
            DnsAcceptance.run(context.getSystemService(ConnectivityManager.class));
            startVpn(context);
            awaitRoute("A");
            DnsAcceptance.verify(awaitVpn(context.getSystemService(ConnectivityManager.class)), "a");
            long first = ClientVpnService.tunnelHandle();
            require(first > 0, "core returned an invalid generation handle");
            String report;
            if ("true".equals(arguments.getString("legacyFallback"))) {
                exerciseLegacyFallback(context, first, decoded("replacement"));
                report = "PASS v0.31 fallback A->pending->A, same process/service/interface/FD/core session";
            } else if (arguments.containsKey("replacement")) {
                if (arguments.containsKey("probe")) exerciseActiveProbe(first, decoded("probe"));
                exerciseRuntimeConfig(context, first, decoded("replacement"));
                report = "PASS runtimeConfig A->B->rollback A, same process/service/interface/FD/core session, held flow survived rejected edit";
            } else {
                exerciseLeastPing(context, first);
                report = "PASS leastPing A->B->fallback C->A, held flow, actual TUN/JNI and stale generation";
            }
            stopVpn();
            require(state("shutdown", "").optBoolean("stopped"), "isolated client shutdown failed");
            result.putString("stream", report + "\n");
            finish(0, result);
        } catch (Throwable failure) {
            try { state("disconnect", ""); } catch (Throwable ignored) {}
            try { state("shutdown", ""); } catch (Throwable ignored) {}
            result.putString("stream", "FAIL Android native acceptance: " + failure + "\n");
            finish(1, result);
        } finally {
            if (directory != null) deleteOwned(directory);
        }
    }

    private String decoded(String key) {
        byte[] bytes = android.util.Base64.decode(arguments.getString(key), android.util.Base64.DEFAULT);
        return new String(bytes, StandardCharsets.UTF_8);
    }

    private void exerciseLeastPing(Context context, long first) throws Exception {
        try (Socket held = stream()) {
            require(exchange(held).equals("A"), "held connection did not use A");
            stage("fail_a");
            awaitRoute("B");
            require(exchange(held).equals("A"), "existing TUN stream changed outbound");
            stage("all_dead");
            awaitRoute("C");
            stage("recover_a");
            awaitRoute("A");
            require(exchange(held).equals("A"), "recovery changed an established stream");
            ConnectivityManager manager = context.getSystemService(ConnectivityManager.class);
            Network vpn = awaitVpn(manager);
            long initial = generation(first);
            require(awaitCommand("import", decoded("ordinary")).optInt("profiles") == 2, "ordinary import failed");
            JSONObject ordinary = awaitCommand("select_last", "");
            require(ordinary.isNull("error") && ordinary.isNull("update_error"), "leaving leastPing failed " + ordinary);
            verifyTraffic(manager, vpn, "B");
            require(generation(first) > initial, "ordinary exit not applied in original core");
            JSONObject graph = awaitCommand("select_first", "");
            require(graph.isNull("error") && graph.isNull("update_error"), "restoring leastPing failed " + graph);
            awaitRoute("A");
            verifyVpn(manager, vpn);
            require(generation(first) > initial + 1, "graph not restored in original core");
            require(exchange(held).equals("A"), "observer replacement closed held stream");
        }
        stopVpn();
        require(BlazeCoreNative.selectOutbound(first, "blazer-graph-group-0", "blazer-graph-outbound-1") == -2,
                "stopped generation accepted a selector mutation");
        startVpn(context);
        long second = ClientVpnService.tunnelHandle();
        require(second > first, "restart did not allocate a fresh core generation");
        require(!BlazeCoreNative.notifyNetworkChanged(first), "stale handle changed the new network");
        require(BlazeCoreNative.selectOutbound(first, "blazer-graph-group-0", "blazer-graph-outbound-2") == -2,
                "old generation mutated the restarted session");
        awaitRoute("A");
    }


    private static final class TunnelEvidence implements AutoCloseable {
        private final ConnectivityManager manager;
        private final Network network;
        private final ClientVpnService service;
        private final android.os.ParcelFileDescriptor descriptor;
        private final int fd;
        private final int pid;
        private final long handle;
        private final String interfaceName;
        private final java.util.concurrent.atomic.AtomicBoolean lost = new java.util.concurrent.atomic.AtomicBoolean();
        private final ConnectivityManager.NetworkCallback callback;

        TunnelEvidence(Context context, long handle) throws Exception {
            manager = context.getSystemService(ConnectivityManager.class);
            network = awaitVpn(manager);
            this.handle = handle;
            require(NativeSession.tunnelHandle() == handle, "unexpected initial core handle");
            service = currentService();
            descriptor = currentDescriptor(service);
            require(descriptor.getFileDescriptor().valid(), "initial VPN descriptor is closed");
            fd = descriptor.getFd();
            pid = android.os.Process.myPid();
            interfaceName = interfaceOf(manager, network);
            callback = new ConnectivityManager.NetworkCallback() {
                @Override public void onLost(Network gone) {
                    if (gone.equals(network)) lost.set(true);
                }
            };
            android.net.NetworkRequest watch = new android.net.NetworkRequest.Builder()
                .addTransportType(NetworkCapabilities.TRANSPORT_VPN)
                .removeCapability(NetworkCapabilities.NET_CAPABILITY_NOT_VPN).build();
            manager.registerNetworkCallback(watch, callback);
        }

        void verify() throws Exception {
            verifyVpn(manager, network);
            require(!lost.get() && interfaceName.equals(interfaceOf(manager, network)),
                "VPN interface was lost or replaced");
            require(android.os.Process.myPid() == pid && NativeSession.tunnelRunning()
                    && NativeSession.tunnelHandle() == handle,
                "embedded core process or session changed");
            require(currentService() == service && currentDescriptor(service) == descriptor
                    && descriptor.getFileDescriptor().valid() && descriptor.getFd() == fd,
                "VPN service or owned TUN descriptor changed");
        }

        @Override public void close() {
            manager.unregisterNetworkCallback(callback);
        }

        private static String interfaceOf(ConnectivityManager manager, Network network) {
            android.net.LinkProperties links = manager.getLinkProperties(network);
            String name = links == null ? null : links.getInterfaceName();
            require(name != null && !name.isEmpty(), "missing VPN interface");
            return name;
        }

        private static ClientVpnService currentService() throws Exception {
            java.lang.reflect.Field field = ClientVpnService.class.getDeclaredField("active");
            field.setAccessible(true);
            Object active = field.get(null);
            if (active instanceof java.util.concurrent.atomic.AtomicReference<?>) {
                active = ((java.util.concurrent.atomic.AtomicReference<?>) active).get();
            }
            require(active instanceof ClientVpnService, "VPN service is no longer active");
            return (ClientVpnService) active;
        }

        private static android.os.ParcelFileDescriptor currentDescriptor(ClientVpnService service)
                throws Exception {
            java.lang.reflect.Field field = ClientVpnService.class.getDeclaredField("descriptor");
            field.setAccessible(true);
            android.os.ParcelFileDescriptor value = (android.os.ParcelFileDescriptor) field.get(service);
            require(value != null, "VPN service does not own a TUN descriptor");
            return value;
        }
    }

    private static void verifyProbe(String reply) throws Exception {
        require(reply != null, "probe returned no response");
        JSONObject report = new JSONObject(reply);
        require("ok".equals(report.optString("status")), "probe failed " + report.optString("status"));
        require(report.getJSONArray("micros").getLong(0) > 0, "missing probe time");
    }

    private void exerciseActiveProbe(long handle, String profile) throws Exception {
        long initial = generation(handle);
        require(NativeSession.offlineProbe(profile) == null, "offline probe accepted during VPN");
        String command = new JSONObject().put("probe", new JSONObject(profile).put("method", "get")).toString();
        require(NativeSession.runtimeConfig(0, command) == null, "zero handle accepted");
        awaitRoute("A");
        try (Socket held = stream()) {
            require(exchange(held).equals("A"), "original route changed");
            verifyProbe(NativeSession.runtimeConfig(handle, command));
            require(generation(handle) == initial, "probe changed active config");
            require(exchange(held).equals("A"), "probe interrupted active stream");
            awaitRoute("A");
        }
        stage("active_probe_b");
    }

    private static void exerciseLegacyFallback(Context context, long handle, String replacement)
            throws Exception {
        try (TunnelEvidence tunnel = new TunnelEvidence(context, handle)) {
            require(NativeSession.runtimeConfig(handle, "{\"op\":\"status\"}") == null,
                    "legacy core unexpectedly negotiates runtime configuration");
            awaitRoute("A");
            try (Socket held = stream()) {
                require(exchange(held).equals("A"), "initial legacy traffic did not use A");
                JSONObject pending = awaitCommand("profile", replacement);
                require(pending.isNull("error") && "Connected".equals(pending.optString("connection")),
                        "legacy fallback disconnected ordinary traffic: " + pending);
                require(pending.getBoolean("pending_reconnect")
                        && "Unsupported".equals(pending.optString("update_error")),
                    "legacy core did not request reconnect without changing the route: " + pending);
                tunnel.verify();
                verifyTraffic(tunnel.manager, tunnel.network, "A");
                require(exchange(held).equals("A"), "pending legacy edit disturbed the established flow");
                JSONObject reverted = awaitCommand("rollback", "");
                require(reverted.isNull("error"), "legacy draft rollback failed: " + reverted);
                verifyDraft(reverted, false);
                verifyTraffic(tunnel.manager, tunnel.network, "A");
                tunnel.verify();
            }
        }
    }

    private static void exerciseRuntimeConfig(Context context, long handle, String replacement) throws Exception {
        try (TunnelEvidence tunnel = new TunnelEvidence(context, handle)) {
            long initial = generation(handle);
            awaitRoute("A");
            JSONObject changed = awaitCommand("profile", replacement);
            require(changed.isNull("error"), "live profile edit failed: " + changed);
            verifyDraft(changed, true);
            long applied = generation(handle);
            require(applied == initial + 1, "new profile did not commit exactly one generation");
            tunnel.verify();

            // A replaced outbound may retire existing flows. A rejected edit must not.
            try (Socket held = stream()) {
                require(exchange(held).equals("B"), "new connection did not use the edited profile");
                rejectOwnedMtu(handle, applied);
                tunnel.verify();
                require(exchange(held).equals("B"), "rejected TUN change disturbed the established connection");
                JSONObject rejected = awaitCommand("profile", "socks5://127.0.0.1:65536");
                require(!rejected.isNull("error"), "out-of-range port was accepted");
                require(generation(handle) == applied, "invalid profile changed the active generation");
                verifyTraffic(tunnel.manager, tunnel.network, "B");
                require(exchange(held).equals("B"), "rejected edit disturbed the established connection");
                tunnel.verify();
            }

            JSONObject restored = awaitCommand("rollback", "");
            require(restored.isNull("error"), "rollback failed: " + restored);
            verifyDraft(restored, false);
            require(generation(handle) == applied + 1, "rollback did not commit exactly one generation");
            verifyTraffic(tunnel.manager, tunnel.network, "A");
            require(awaitCommand("import", replacement).optInt("profiles") == 2, "second import failed");
            try (Socket held = stream()) {
                require(exchange(held).equals("A"), "original server unavailable");
                JSONObject switched = awaitCommand("select_last", "");
                require(switched.isNull("error") && switched.isNull("update_error"), "switch failed " + switched);
                verifyTraffic(tunnel.manager, tunnel.network, "B");
                require(exchange(held).equals("A"), "graceful switch dropped old stream");
                generation(handle);
            }
            tunnel.verify();
        }
    }

    private static void rejectOwnedMtu(long handle, long applied) throws Exception {
        String path = "/inbounds/blazer-ingress/tun/mtu";
        JSONObject edit = new JSONObject().put("op", "set").put("path", path).put("value", 1400);
        JSONObject request = new JSONObject().put("op", "patch").put("generation", applied)
            .put("changes", new org.json.JSONArray().put(edit));
        String raw = NativeSession.runtimeConfig(handle, request.toString());
        require(raw != null, "TUN change did not return a bounded result");
        JSONObject reply = new JSONObject(raw);
        require("restart_required".equals(reply.optString("status"))
                && path.equals(reply.getJSONArray("fields").getString(0)),
            "OS-owned TUN field was not rejected explicitly: " + reply);
        require(generation(handle) == applied, "rejected TUN field changed generation");
    }

    private static Network awaitVpn(ConnectivityManager manager) throws Exception {
        long deadline = System.nanoTime() + 5_000_000_000L;
        while (System.nanoTime() < deadline) {
            Network vpn = manager.getActiveNetwork();
            NetworkCapabilities caps = vpn == null ? null : manager.getNetworkCapabilities(vpn);
            if (caps != null && caps.hasTransport(NetworkCapabilities.TRANSPORT_VPN)) return vpn;
            Thread.sleep(40);
        }
        throw new AssertionError("missing Android VPN");
    }

    private static void verifyDraft(JSONObject status, boolean dirty) throws Exception {
        require(status.getBoolean("dirty") == dirty && status.getBoolean("can_rollback") == dirty,
                "unexpected draft state: " + status);
        require(!status.getBoolean("pending_reconnect") && status.isNull("update_error"),
                "profile was not applied live: " + status);
    }

    private static long generation(long handle) throws Exception {
        require(NativeSession.tunnelHandle() == handle && NativeSession.tunnelRunning(), "core session changed");
        String response = NativeSession.runtimeConfig(handle, "{\"op\":\"status\"}");
        require(response != null, "runtimeConfig unavailable");
        JSONObject status = new JSONObject(response);
        require("ready".equals(status.getString("status")), "runtimeConfig not ready");
        return status.getLong("generation");
    }

    private static void verifyVpn(ConnectivityManager manager, Network vpn) {
        require(vpn.equals(manager.getActiveNetwork()) && NativeSession.tunnelRouteLossMillis() == -1,
                "VPN network changed or lost its routes");
    }

    private static void verifyTraffic(ConnectivityManager manager, Network vpn, String expected) throws Exception {
        verifyVpn(manager, vpn);
        DnsAcceptance.verify(vpn, expected.toLowerCase(java.util.Locale.ROOT));
        try (Socket fresh = stream()) {
            String actual = exchange(fresh);
            require(expected.equals(actual), "expected fresh flow on " + expected + ", got " + actual);
        }
    }

    private static JSONObject state(String operation, String payload) throws Exception {
        return new JSONObject(AcceptanceBridge.execute(operation, payload));
    }

    private static void exerciseRouteLoss() {
        AtomicLong clock = new AtomicLong();
        ClientVpnService.RouteObserver observer = new ClientVpnService.RouteObserver(clock::get);
        observer.update(42, true);
        require(observer.lossMillis() == -1, "initial tunnel route missing");
        observer.update(42, false);
        clock.set(250);
        require(observer.lossMillis() == 250, "wrong duration for the first route loss");
        clock.set(800);
        observer.update(42, true);
        clock.set(850);
        observer.update(42, false);
        clock.set(900);
        observer.update(42, false);
        clock.set(1350);
        require(observer.lossMillis() == 500, "short recovery between polls did not restart the loss window");
        clock.set(1850);
        require(observer.lossMillis() == 1000, "loss continued for one second after the last restoration");
    }

    private static JSONObject awaitCommand(String operation, String payload) throws Exception {
        long request = state(operation, payload).getLong("request");
        long deadline = System.nanoTime() + 15_000_000_000L;
        while (System.nanoTime() < deadline) {
            JSONObject status = state("status", "");
            if (status.optLong("completed", -1) == request) return status;
            Thread.sleep(30);
        }
        throw new AssertionError(operation + " timed out");
    }

    private static void startVpn(Context context) throws Exception {
        ClientVpnService.request(context);
        long deadline = System.nanoTime() + 20_000_000_000L;
        while (System.nanoTime() < deadline) {
            JSONObject status = state("status", "");
            if ("Tun".equals(status.optString("active")) && ClientVpnService.tunnelRunning()) return;
            if (!status.isNull("error")) throw new AssertionError("TUN start failed: " + status);
            Thread.sleep(40);
        }
        throw new AssertionError("actual VPN did not become ready");
    }

    private static void stopVpn() throws Exception {
        state("disconnect", "");
        long deadline = System.nanoTime() + 10_000_000_000L;
        while (System.nanoTime() < deadline) {
            JSONObject status = state("status", "");
            if (!BlazeCoreNative.isRunning() && status.isNull("active") && !status.optBoolean("cleanup")) return;
            Thread.sleep(30);
        }
        throw new AssertionError("VPN or observer did not clean up");
    }

    private static Socket stream() throws Exception {
        Socket socket = new Socket();
        socket.connect(new InetSocketAddress("198.51.100.213", 443), 1500);
        socket.setSoTimeout(1500);
        return socket;
    }

    private static String exchange(Socket socket) throws Exception {
        socket.getOutputStream().write(new byte[] {'P', 'I', 'N', 'G'});
        byte[] reply = new byte[6];
        InputStream input = socket.getInputStream();
        int received = 0;
        while (received < reply.length) {
            int count = input.read(reply, received, reply.length - received);
            if (count < 0) throw new AssertionError("TUN stream closed");
            received += count;
        }
        String payload = new String(reply, StandardCharsets.US_ASCII);
        require(payload.endsWith(":PING"), "unexpected TUN reply");
        return payload.substring(0, 1);
    }

    private static void awaitRoute(String expected) throws Exception {
        long deadline = System.nanoTime() + 12_000_000_000L;
        String last = "unreachable";
        while (System.nanoTime() < deadline) {
            try (Socket socket = stream()) {
                last = exchange(socket);
                if (expected.equals(last)) return;
            } catch (java.io.IOException transientFailure) {}
            Thread.sleep(80);
        }
        throw new AssertionError("expected exit " + expected + ", observed " + last);
    }

    private void stage(String value) {
        Bundle update = new Bundle();
        update.putString("stage", value);
        sendStatus(0, update);
    }

    private static void require(boolean condition, String message) {
        if (!condition) throw new AssertionError(message);
    }

    private static void deleteOwned(File file) {
        File[] children = file.listFiles();
        if (children != null) for (File child : children) deleteOwned(child);
        file.delete();
    }
}
