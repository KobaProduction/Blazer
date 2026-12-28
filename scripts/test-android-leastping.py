"""Real Android VPN/JNI acceptance on the isolated Blazer_API_35 AVD.

Default: leastPing via a selector-capable -Acceptance APK.
--runtime-config: replace a live SOCKS profile and roll it back with a
build-android.ps1 -Acceptance -WorkspaceCore -Abi x86_64 APK.
--legacy-fallback: verify ordinary v0.31 keeps A until explicit reconnect.
All scenarios use an isolated catalog and adb reverse to loopback fixtures.
"""

import argparse
import base64
import importlib.util
import json
import os
from pathlib import Path
import queue
import re
import subprocess
import threading
import time


NO_WINDOW = getattr(subprocess, "CREATE_NO_WINDOW", 0)
PACKAGE = "com.kobaproduction.blazer.acceptance"
RUNNER = PACKAGE + "/com.kobaproduction.blazer.AcceptanceInstrumentation"
spec = importlib.util.spec_from_file_location(
    "blazer_native_fixtures", Path(__file__).with_name("probe-balancer-contract.py")
)
fixtures = importlib.util.module_from_spec(spec)
spec.loader.exec_module(fixtures)


def document(a, b, c):
    def outbound(tag, server):
        return {"tag": tag, "protocol": "socks", "settings": {
            "servers": [{"address": "127.0.0.1", "port": server.server_address[1]}]
        }}
    return {
        "remarks": "Android native leastPing acceptance",
        "outbounds": [outbound("global", c), outbound("candidate-a", a), outbound("candidate-b", b)],
        "routing": {"domainStrategy": "AsIs", "balancers": [{
            "tag": "least", "selector": ["candidate-"], "strategy": {"type": "leastPing"},
            "fallbackTag": "global",
        }], "rules": [{"type": "field", "network": "tcp", "balancerTag": "least"}]},
        "observatory": {"subjectSelector": ["candidate-"],
            "probeURL": "http://health.fixture.invalid/check", "probeInterval": "200ms",
            "enableConcurrency": True},
    }


def adb_tool(options, *arguments, timeout=30, check=True):
    result = subprocess.run(
        [str(options.adb), "-s", options.serial, *arguments], capture_output=True,
        text=True, creationflags=NO_WINDOW, timeout=timeout,
    )
    if check:
        assert result.returncode == 0, f"adb {arguments[0]} failed: {result.stdout} {result.stderr}"
    return result.stdout.strip()


def require_isolated_avd(options):
    if not re.fullmatch(r"emulator-[0-9]+", options.serial):
        raise SystemExit("physical Android devices are excluded")
    name = adb_tool(options, "emu", "avd", "name").splitlines()
    if not name or name[0] != "Blazer_API_35":
        raise SystemExit("expected the isolated Blazer_API_35 AVD")
    if adb_tool(options, "shell", "getprop", "ro.kernel.qemu") != "1":
        raise SystemExit("target is not an emulator")
    deadline = time.monotonic() + 120
    while adb_tool(options, "shell", "getprop", "sys.boot_completed") != "1":
        assert time.monotonic() < deadline, "AVD boot timed out"
        time.sleep(1)


def encoded_argument(name: str, value: str) -> list[str]:
    return ["-e", name, base64.b64encode(value.encode()).decode("ascii")]


def instrument(options, a, b, c):
    if options.runtime_config or options.legacy_fallback:
        args = encoded_argument("config", f"socks5://127.0.0.1:{a.server_address[1]}#A")
        args += encoded_argument("replacement", f"socks5://127.0.0.1:{b.server_address[1]}#B")
        if options.legacy_fallback:
            args += ["-e", "legacyFallback", "true"]
            expected = "PASS v0.31 fallback A->pending->A, same process/service/interface/FD/core session"
        else:
            probe = {"config": {
                "version": 1,
                "inbounds": {"test": {"listen": "127.0.0.1:1080", "protocol": {"type": "mixed"}, "routing": "main"}},
                "outbounds": {"peer": {"server": f"127.0.0.1:{b.server_address[1]}", "protocol": {"type": "socks"}}},
                "routing": {"main": {"rules": [], "default": {"type": "route", "target": "peer"}}},
            }, "method": "head", "url": "http://health.fixture.invalid/check",
                "attempts": 1, "warmup": False, "reuse": False, "timeout_ms": 5000}
            args += encoded_argument("probe", json.dumps(probe))
            expected = "PASS runtimeConfig A->B->rollback A, same process/service/interface/FD/core session"
    else:
        args = encoded_argument("config", json.dumps(document(a, b, c)))
        args += encoded_argument("ordinary", f"socks5://127.0.0.1:{b.server_address[1]}#B")
        expected = "PASS leastPing A->B->fallback C->A"
    process = subprocess.Popen(
        [str(options.adb), "-s", options.serial, "shell", "am", "instrument", "-w", "-r",
         *args, RUNNER],
        stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
        creationflags=NO_WINDOW,
    )
    lines = queue.Queue()

    def drain():
        for line in process.stdout:
            lines.put(line.rstrip())
        lines.put(None)

    reader = threading.Thread(target=drain, daemon=True)
    reader.start()
    observed = []
    deadline = time.monotonic() + 150
    try:
        while time.monotonic() < deadline:
            try:
                line = lines.get(timeout=0.5)
            except queue.Empty:
                continue
            if line is None:
                break
            observed.append(line)
            print(line, flush=True)
            if "stage=fail_a" in line:
                a.healthy = False
            elif "stage=all_dead" in line:
                b.healthy = False
            elif "stage=recover_a" in line:
                a.healthy = True
        else:
            raise AssertionError("Android native acceptance timed out")
        assert process.wait(timeout=5) == 0, "adb instrumentation process failed"
        output = "\n".join(observed)
        assert expected in output, output
        assert "INSTRUMENTATION_CODE: 0" in output, output
    finally:
        if process.poll() is None:
            process.terminate()
        process.wait(timeout=5)
        reader.join(timeout=2)
        process.stdout.close()


def assert_dns_route(servers, label, expected):
    name = bytes([len(label)]) + label.encode("ascii") + b"\x07fixture\x04test\x00"
    for record, kind in (("A", 1), ("AAAA", 28)):
        question = name + kind.to_bytes(2, "big") + b"\x00\x01"
        routes = {server.label for server in servers if question in server.dns_requests}
        # Android can omit AAAA, but all requests it sends must follow the same route.
        if record == "AAAA" and not routes:
            continue
        assert routes == {expected.label}, (
            f"Android {record} for {label}.fixture.test expected only {expected.label}, got {sorted(routes)}"
        )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--adb", type=Path, default=Path(os.environ.get("ANDROID_HOME", "")) / "platform-tools/adb.exe")
    parser.add_argument("--serial", required=True, help="explicit emulator serial, e.g. emulator-5556")
    parser.add_argument("--acceptance-suffix", default="", type=str)
    scenario = parser.add_mutually_exclusive_group()
    scenario.add_argument("--runtime-config", action="store_true", help="test hot replacement and rollback")
    scenario.add_argument("--legacy-fallback", action="store_true", help="verify a v0.31 core keeps the old route")
    parser.add_argument("--apk", type=Path, default=Path("target/android/acceptance/blazer-acceptance.apk"))
    options = parser.parse_args()
    global PACKAGE, RUNNER
    if options.acceptance_suffix:
        if not re.fullmatch(r"[a-z][a-z0-9]{0,20}", options.acceptance_suffix):
            parser.error("invalid acceptance suffix")
        PACKAGE += "." + options.acceptance_suffix
        RUNNER = PACKAGE + "/com.kobaproduction.blazer.AcceptanceInstrumentation"
    if not __debug__:
        parser.error("run without -O: fixture assertions are required")
    options.adb = options.adb.resolve(strict=True)
    apk = options.apk.resolve(strict=True)
    require_isolated_avd(options)
    adb_tool(options, "install", "-r", str(apk), timeout=90)
    previous = adb_tool(options, "shell", "cmd", "appops", "get", PACKAGE, "ACTIVATE_VPN", check=False)
    mode = re.search(r"ACTIVATE_VPN:\s+(allow|ignore|deny|default)", previous)
    forwarded = []
    try:
        adb_tool(options, "shell", "cmd", "appops", "set", PACKAGE, "ACTIVATE_VPN", "allow")
        adb_tool(options, "shell", "am", "force-stop", PACKAGE)
        with fixtures.upstream("A", 0.005) as a, fixtures.upstream("B", 0.150) as b, fixtures.upstream("C", 0) as c:
            servers = (a, b) if (options.runtime_config or options.legacy_fallback) else (a, b, c)
            for server in servers:
                server.socket_timeout = 60
                server.allowed_destinations = {("health.fixture.invalid", 80), ("198.51.100.213", 443)}
                server.dns_requests = []
                # Refuse the primary on B so a live switch must use the backup.
                server.dns_targets = {("9.9.9.9" if server is b else "1.1.1.1", 53)}
                port = server.server_address[1]
                adb_tool(options, "reverse", "--no-rebind", f"tcp:{port}", f"tcp:{port}")
                forwarded.append(port)
            instrument(options, a, b, c)
            assert not a.errors and not b.errors and not c.errors
            # The graph's TCP rule selects leastPing, but DNS uses its default outbound (global C).
            initial = a if options.runtime_config or options.legacy_fallback else c
            assert_dns_route(servers, "a", initial)
            if not options.legacy_fallback:
                assert_dns_route(servers, "b", b)
            target = ("198.51.100.213", 443)
            if options.legacy_fallback:
                assert target in a.payloads and not b.payloads, "legacy core unexpectedly changed the route"
            elif options.runtime_config:
                assert a.probe_methods == ["HEAD"] and b.probe_methods == ["HEAD", "GET"], "probe used wrong exit or method"
                assert target in a.payloads and target in b.payloads, "missing TUN fixture traffic"
            else:
                assert a.probes and b.probes, "native shared observer never reached both subjects"
                assert set(a.probe_methods + b.probe_methods) == {"GET"}
    finally:
        adb_tool(options, "shell", "am", "force-stop", PACKAGE, check=False)
        for port in forwarded:
            adb_tool(options, "reverse", "--remove", f"tcp:{port}", check=False)
        adb_tool(options, "shell", "cmd", "appops", "set", PACKAGE, "ACTIVATE_VPN", mode[1] if mode else "default", check=False)


if __name__ == "__main__":
    main()
