#Requires -Version 7.0
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
. "$PSScriptRoot/android-native-build.ps1"

function Invoke-Step {
    param([string]$Tool, [string[]]$Arguments, [switch]$CaptureOutput)
    if ($Tool -cne 'fixture-readelf' -or ($Arguments -join ' ') -cne '--dyn-syms --wide fixture.so' -or -not $CaptureOutput) {
        throw 'Unexpected JNI symbol inspection.'
    }
    ($script:available | ForEach-Object { "12: 0000000000000a00 8 FUNC GLOBAL DEFAULT 16 Java_com_blazecore_BlazeCoreNative_$_" }) -join "`n"
}

function Assert-MissingRuntimeMethod {
    param([string]$Expected)
    try {
        Assert-BlazeCoreJni 'fixture-readelf' 'fixture.so' 'arm64-v8a'
    } catch {
        if ($_.Exception.Message -like "*BlazeCoreNative_$Expected.") { return }
        throw
    }
    throw "Accepted an Android JNI bundle without $Expected."
}

$script:available = @('init', 'getVersion', 'start', 'stop', 'isRunning', 'getCapabilities', 'selectOutbound')
Assert-MissingRuntimeMethod 'validateConfig'
$script:available += 'validateConfig'
Assert-MissingRuntimeMethod 'runtimeConfig'
$script:available += 'runtimeConfig'
Assert-MissingRuntimeMethod 'offlineProbe'
$script:available += 'offlineProbe'
Assert-MissingRuntimeMethod 'notifyNetworkChanged'
$script:available += 'notifyNetworkChanged'
Assert-BlazeCoreJni 'fixture-readelf' 'fixture.so' 'arm64-v8a'
Write-Output 'Android JNI contract fixture passed for both delivery channels and development builds.'

if ($env:BLAZER_ANDROID_RUNTIME_JVM -eq '1') {
    if (!$env:JAVA_HOME) { throw 'Set JAVA_HOME to a JDK for the host runtime fixture.' }
    $suffix = if ($IsWindows) { '.exe' } else { '' }
    $javac = Join-Path $env:JAVA_HOME "bin/javac$suffix"
    $java = Join-Path $env:JAVA_HOME "bin/java$suffix"
    $temp = ([System.IO.Path]::GetTempPath()).TrimEnd([System.IO.Path]::DirectorySeparatorChar)
    $out = Join-Path $temp "blazer-runtime-jni-$([Guid]::NewGuid().ToString('N'))"
    [void](New-Item -ItemType Directory -Path $out)
    try {
        $service = Join-Path $out 'VpnService.java'
        $build = Join-Path $out 'CoreBuild.java'
        $fixture = Join-Path $out 'RuntimeConfigGateFixture.java'
        Set-Content -LiteralPath $service -Encoding utf8NoBOM -Value 'package android.net; public class VpnService {}'
        Set-Content -LiteralPath $build -Encoding utf8NoBOM -Value 'package com.blazecore; final class CoreBuild {static final String VERSION = "fixture";}'
        @'
package com.blazecore;

import java.util.concurrent.atomic.AtomicInteger;
import java.util.concurrent.atomic.AtomicLong;

final class RuntimeConfigGateFixture {
    private static void require(boolean valid, String message) {
        if (!valid) throw new AssertionError(message);
    }

    public static void main(String[] args) {
        AtomicLong handle = new AtomicLong(7);
        AtomicInteger calls = new AtomicInteger();
        String status = "{\"op\":\"status\"}";
        BlazeCoreNative.RuntimeConfigGate.NativeRequest submit = (h, request) -> {
            require(h == 7 && (status.equals(request) || "patch".equals(request)), "wrong native request");
            calls.incrementAndGet();
            return "applied";
        };
        require(BlazeCoreNative.RuntimeConfigGate.call(7, status, handle::get, () -> 9, submit) == null,
                "old JNI ABI cannot apply live edits");
        require(BlazeCoreNative.RuntimeConfigGate.call(0, status, handle::get, () -> 16, submit) == null,
                "zero handle must not call native");
        require(BlazeCoreNative.RuntimeConfigGate.call(8, status, handle::get, () -> 16, submit) == null,
                "stale handle must not call native");
        require(BlazeCoreNative.RuntimeConfigGate.call(7, status, handle::get, () -> {
            handle.set(8);
            return 16;
        }, submit) == null, "session replaced during capability read must not call native");
        require(calls.get() == 0, "unauthorized native runtime invocation");
        handle.set(7);
        require("applied".equals(BlazeCoreNative.RuntimeConfigGate.call(7, "patch", handle::get, () -> 17, submit)),
                "bit 4 must preserve the response for the matching session");
        require(calls.get() == 1, "positive path should submit just once");
        require(BlazeCoreNative.RuntimeConfigGate.call(7, status, handle::get, () -> 16, (h, r) -> {
            handle.set(0);
            return "applied";
        }) == null, "closed session must not publish the former acknowledgement");
        handle.set(7);
        require(BlazeCoreNative.RuntimeConfigGate.call(7, status, handle::get, () -> 16, (h, r) -> {
            throw new UnsatisfiedLinkError("fixture");
        }) == null, "missing JNI symbol remains unsupported");
        System.out.println("Android host JVM runtime capability and session-identity fixtures passed.");
    }
}
'@ | Set-Content -LiteralPath $fixture -Encoding utf8NoBOM
        $repository = Split-Path -Parent $PSScriptRoot
        $source = Join-Path $repository 'src/platform/android/packaging/java/com/blazecore/BlazeCoreNative.java'
        $lease = Join-Path $repository 'src/platform/android/packaging/java/com/kobaproduction/blazer/VpnTunnelLease.java'
        $lifecycle = Join-Path $repository 'tests/android-lifecycle/java/com/kobaproduction/blazer/VpnTunnelLeaseFixture.java'
        & $javac --release 17 -encoding UTF-8 -d $out $source $service $build $fixture $lease $lifecycle
        if ($LASTEXITCODE -ne 0) { throw 'Host JNI runtime fixture compilation failed.' }
        & $java -cp $out com.blazecore.RuntimeConfigGateFixture
        if ($LASTEXITCODE -ne 0) { throw 'Host JNI runtime fixture failed.' }
        & $java -cp $out com.kobaproduction.blazer.VpnTunnelLeaseFixture
        if ($LASTEXITCODE -ne 0) { throw 'Host tunnel lease fixture failed.' }
    } finally {
        $resolved = (Resolve-Path -LiteralPath $out).Path
        if ((Split-Path -Parent $resolved) -ne $temp -or (Split-Path -Leaf $resolved) -notmatch '^blazer-runtime-jni-[0-9a-f]{32}$') {
            throw 'Unexpected host JNI fixture directory; it was not removed.'
        }
        Remove-Item -LiteralPath $resolved -Recurse -Force
    }
}
