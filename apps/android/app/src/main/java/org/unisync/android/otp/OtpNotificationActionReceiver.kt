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

/** A notification copy never authorizes deletion. Old burn intents are ignored. */
class OtpNotificationActionReceiver : BroadcastReceiver() {

    override fun onReceive(context: Context, intent: Intent?) {
        if (intent?.action != ACTION_COPY_OTP) return
        val itemId = intent.getStringExtra(EXTRA_ITEM_ID)?.takeIf { it.isNotBlank() } ?: return
        val notifId = intent.getIntExtra(EXTRA_NOTIFICATION_ID, OtpNotificationManager.notificationIdFor(itemId))
        val appContext = context.applicationContext

        if (notifId != OtpNotificationManager.notificationIdFor(itemId)) return
        val pending = goAsync()
        scope.launch {
            try {
                // An immutable notification can outlive a Space, the clip or the engine.
                val codes = runCatching { UniSyncBridge.listActiveOtps() }.getOrNull()
                val item = codes?.firstOrNull { it.id == itemId }
                if (codes == null) return@launch say(appContext, "Couldn’t read this code. Open UniSync to try again.")
                if (item == null) return@launch say(appContext, "This code has expired")
                if (!runCatching { UniSyncBridge.visibleInWorkspace(itemId) }.getOrDefault(false)) {
                    return@launch say(appContext, "This code isn’t available in the current Space")
                }
                if (!withContext(Dispatchers.Main) { copyCode(appContext, item) }) {
                    return@launch say(appContext, "This code has expired")
                }
                val marked = runCatching { UniSyncBridge.markOtpUsed(itemId) }.isSuccess
                say(appContext, if (marked) "Code copied" else "Code copied. Couldn’t mark it as used.")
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
            if (item.codeExpired()) return false
            return runCatching { context.writeTextClip("UniSync Code", code, sensitive = true) }.isSuccess
        }

        const val ACTION_COPY_OTP = "org.unisync.android.action.COPY_OTP"
        const val EXTRA_ITEM_ID = "org.unisync.android.extra.OTP_ITEM_ID"
        const val EXTRA_NOTIFICATION_ID = "org.unisync.android.extra.OTP_NOTIFICATION_ID"

        private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    }
}
