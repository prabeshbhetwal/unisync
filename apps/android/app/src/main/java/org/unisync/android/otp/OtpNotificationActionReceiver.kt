package org.unisync.android.otp

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.widget.Toast
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.launch
import org.unisync.android.clipboard.writeTextClip
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.ui.theme.UniSyncPrefs

/**
 * Handles Copy Code and Burn notification actions for ephemeral synced OTP alerts.
 */
class OtpNotificationActionReceiver : BroadcastReceiver() {

    override fun onReceive(context: Context, intent: Intent?) {
        val action = intent?.action ?: return
        val itemId = intent.getStringExtra(EXTRA_ITEM_ID)?.takeIf { it.isNotBlank() } ?: return
        val notifId = intent.getIntExtra(EXTRA_NOTIFICATION_ID, OtpNotificationManager.notificationIdFor(itemId))
        val appContext = context.applicationContext

        when (action) {
            ACTION_COPY_OTP -> {
                val code = intent.getStringExtra(EXTRA_OTP_CODE)?.takeIf { it.isNotBlank() } ?: return
                runCatching { appContext.writeTextClip("UniSync Code", code, sensitive = true) }
                OtpNotificationManager.cancel(appContext, notifId)
                val burnAfterPaste = UniSyncPrefs.otpBurnAfterPaste(appContext)
                Toast.makeText(
                    appContext,
                    if (burnAfterPaste) "Code copied & burned" else "Verification code copied",
                    Toast.LENGTH_SHORT
                ).show()
                scope.launch {
                    runCatching { UniSyncBridge.consumeOtp(itemId, burn = burnAfterPaste) }
                }
            }
            ACTION_BURN_OTP -> {
                OtpNotificationManager.cancel(appContext, notifId)
                Toast.makeText(appContext, "Verification code burned", Toast.LENGTH_SHORT).show()
                scope.launch {
                    runCatching { UniSyncBridge.consumeOtp(itemId, burn = true) }
                }
            }
        }
    }

    companion object {
        const val ACTION_COPY_OTP = "org.unisync.android.action.COPY_OTP"
        const val ACTION_BURN_OTP = "org.unisync.android.action.BURN_OTP"
        const val EXTRA_ITEM_ID = "org.unisync.android.extra.OTP_ITEM_ID"
        const val EXTRA_OTP_CODE = "org.unisync.android.extra.OTP_CODE"
        const val EXTRA_NOTIFICATION_ID = "org.unisync.android.extra.OTP_NOTIFICATION_ID"

        private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    }
}
