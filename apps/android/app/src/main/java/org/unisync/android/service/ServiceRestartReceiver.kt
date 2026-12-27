package org.unisync.android.service

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent

/**
 * Receives the bounded [android.app.AlarmManager] recovery trigger scheduled from
 * [UniSyncForegroundService.onTaskRemoved] if the OS tears down the process after
 * swiping UniSync away from Recents while the user did not tap Stop.
 */
class ServiceRestartReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent?) {
        if (intent?.action != ACTION_RESTART_SERVICE) return
        if (UniSyncForegroundService.isStoppedByUser(context)) return
        if (!UniSyncForegroundService.hasProfile(context)) return
        UniSyncForegroundService.restartFromBackgroundRecovery(context)
    }

    companion object {
        const val ACTION_RESTART_SERVICE = "org.unisync.android.action.RESTART_BACKGROUND_SYNC"
    }
}
