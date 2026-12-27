package org.unisync.android.otp

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.widget.Toast
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.unisync.android.nativebridge.PasteItem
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

        if (action != ACTION_COPY_OTP && action != ACTION_BURN_OTP) return
        if (notifId != OtpNotificationManager.notificationIdFor(itemId)) return
        val pending = goAsync()
        scope.launch {
            try {
                val copy = action == ACTION_COPY_OTP
                val burnWanted = !copy || UniSyncPrefs.otpBurnAfterPaste(appContext)
                // An immutable notification can outlive a Space, the clip or the engine.
                val codes = runCatching { UniSyncBridge.listActiveOtps() }.getOrNull()
                val item = codes?.firstOrNull { it.id == itemId }
                if (codes == null) return@launch say(appContext, "Couldn’t read this code. Open UniSync to try again.")
                if (item == null) return@launch say(appContext, "This code has expired")
                if (!runCatching { UniSyncBridge.visibleInWorkspace(itemId) }.getOrDefault(false)) {
                    return@launch say(appContext, "This code isn’t available in the current Space")
                }
                if (copy && !withContext(Dispatchers.Main) { copyCode(appContext, item) }) {
                    return@launch say(appContext, "This code has expired")
                }
                val burn = burnWanted && item.codeCanBeBurned
                if (!copy && !burn) return@launch say(appContext, "This was copied text, so it stays in your history")
                val success = runCatching {
                    UniSyncBridge.consumeOtp(itemId, burn = burn).optBoolean("ok")
                }.getOrDefault(false)
                val text = when {
                    !success && !copy -> "Couldn’t burn this code"
                    !success && burn -> "Code copied but could not be burned"
                    !copy -> "Verification code burned"
                    burn -> "Code copied & burned"
                    else -> "Verification code copied"
                }
                say(appContext, text)
            } finally {
                OtpNotificationManager.cancel(appContext, itemId, notifId)
                pending?.finish()
            }
        }
    }

    private suspend fun say(context: Context, text: String) = withContext(Dispatchers.Main) {
        Toast.makeText(context, text, Toast.LENGTH_SHORT).show()
    }

    companion object {
        internal fun copyCode(context: Context, item: PasteItem): Boolean {
            val code = item.otpInfo?.normalizedCode?.takeIf { it.isNotBlank() } ?: return false
            if (item.codeExpiresAtMs?.let { it <= System.currentTimeMillis() } == true) return false
            return runCatching { context.writeTextClip("UniSync Code", code, sensitive = true) }.isSuccess
        }

        const val ACTION_COPY_OTP = "org.unisync.android.action.COPY_OTP"
        const val ACTION_BURN_OTP = "org.unisync.android.action.BURN_OTP"
        const val EXTRA_ITEM_ID = "org.unisync.android.extra.OTP_ITEM_ID"
        const val EXTRA_NOTIFICATION_ID = "org.unisync.android.extra.OTP_NOTIFICATION_ID"

        private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    }
}
