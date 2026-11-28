package com.kobaproduction.blazer;

import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageInstaller;
import android.os.Build;

/** Receives the private callback from Android's package installer. */
public final class UpdateInstallReceiver extends BroadcastReceiver {
    @Override public void onReceive(Context context, Intent intent) {
        int session = intent.getIntExtra(PackageInstaller.EXTRA_SESSION_ID, -1);
        int status = intent.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE);
        if (session < 0) return;
        Intent confirmation = Build.VERSION.SDK_INT >= 33
            ? intent.getParcelableExtra(Intent.EXTRA_INTENT, Intent.class)
            : intent.getParcelableExtra(Intent.EXTRA_INTENT);
        if (!AndroidUpdates.result(session, status, confirmation)
            && status == PackageInstaller.STATUS_PENDING_USER_ACTION) {
            UpdateInstaller.abandon(context, session);
        }
    }
}
