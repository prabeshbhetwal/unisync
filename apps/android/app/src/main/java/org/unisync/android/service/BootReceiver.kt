package org.unisync.android.service

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent

/**
 * Restarts [UniSyncForegroundService] after device boot or an in-place app update.
 *
 * Uses [UniSyncForegroundService.startFromBootOrUpdate] so Android 14/15 (`targetSdk 35`)
 * `ForegroundServiceStartNotAllowedException` / `SecurityException` restrictions are handled
 * safely without crashing.
 */
class BootReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent?) {
        when (intent?.action) {
            Intent.ACTION_BOOT_COMPLETED,
            Intent.ACTION_MY_PACKAGE_REPLACED -> {
                if (UniSyncForegroundService.hasProfile(context)) {
                    UniSyncForegroundService.startFromBootOrUpdate(context)
                }
            }
        }
    }
}
