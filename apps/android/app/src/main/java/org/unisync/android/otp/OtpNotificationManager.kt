package org.unisync.android.otp

import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.os.Bundle
import androidx.core.app.NotificationCompat
import org.unisync.android.R
import org.unisync.android.nativebridge.PasteItem
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.service.UniSyncForegroundService
import org.unisync.android.ui.MainActivity
import org.unisync.android.ui.theme.UniSyncPrefs

/**
 * Posts high-priority ephemeral notifications when a remote OTP arrives on Android,
 * with one-tap Copy Code and Burn actions that auto-cancel on expiry via `setTimeoutAfter`.
 */
object OtpNotificationManager {
    const val OTP_CHANNEL_ID = "unisync_otp_codes"
    private const val OTP_NOTIFICATION_BASE_ID = 14500
    private const val EXTRA_MASKED = "org.unisync.android.extra.OTP_MASKED"

    fun ensureChannel(context: Context) {
        val nm = context.getSystemService(NotificationManager::class.java) ?: return
        val channel = NotificationChannel(
            OTP_CHANNEL_ID,
            "UniSync Verification Codes",
            NotificationManager.IMPORTANCE_HIGH
        ).apply {
            description = "Ephemeral one-time verification codes synced across your Circle"
            setShowBadge(false)
        }
        nm.createNotificationChannel(channel)
    }

    fun notificationIdFor(itemId: String): Int =
        OTP_NOTIFICATION_BASE_ID + ((itemId.hashCode() and 0x7FFF) % 500)

    // The native list already filters by current Space and Work Safe. A missing engine
    // returns an empty list, so stale alerts from a previous process also fail closed.
    internal fun reconcile(context: Context, activeOtps: () -> List<PasteItem> = UniSyncBridge::listActiveOtps) {
        val manager = context.getSystemService(NotificationManager::class.java) ?: return
        val posted = runCatching { manager.activeNotifications }.getOrNull()
            ?.filter { it.notification.channelId == OTP_CHANNEL_ID }.orEmpty()
        if (posted.isEmpty()) return

        val allowed = if (UniSyncPrefs.otpSyncEnabled(context)) {
            activeOtps().filter { it.canNotify() }.mapTo(mutableSetOf()) { it.id }
        } else emptySet()
        val mask = UniSyncPrefs.otpMaskByDefault(context)
        for (alert in posted) {
            val extras = alert.notification.extras
            // Notification IDs can collide. Require the exact item ID, including after restart.
            val id = extras.getString(OtpNotificationActionReceiver.EXTRA_ITEM_ID)
            if (id == null || id !in allowed || (mask && !extras.getBoolean(EXTRA_MASKED))) {
                runCatching { manager.cancel(alert.tag, alert.id) }
            }
        }
    }

    private fun PasteItem.canNotify(nowMs: Long = System.currentTimeMillis()): Boolean =
        otpInfo != null && otpInfo.consumedAtMs == null && !isExpired(nowMs)

    /** Returns whether the item is eligible for incoming actions, even if Android blocks alerts. */
    fun postIncomingOtp(
        context: Context,
        item: PasteItem,
        nowMs: Long = System.currentTimeMillis()
    ): Boolean {
        val otp = item.otpInfo ?: return false
        val appContext = context.applicationContext
        if (!item.canNotify(nowMs) || !UniSyncPrefs.otpSyncEnabled(appContext)) return false
        ensureChannel(appContext)

        val remainingMs = item.expiresAtMs?.let { it - nowMs } ?: 300_000L
        val notifId = notificationIdFor(item.id)
        val masked = UniSyncPrefs.otpMaskByDefault(appContext)
        val displayCode = if (masked) {
            "•".repeat(otp.normalizedCode.length.coerceIn(4, 8))
        } else {
            otp.code
        }
        val serviceLabel = otp.serviceName?.takeIf { it.isNotBlank() } ?: "Verification code"
        val title = "$serviceLabel · ${otp.channel.displayLabel}"
        val body = if (masked) {
            "Code hidden ($displayCode) from ${item.originDeviceName}. Tap Copy Code."
        } else {
            "Code $displayCode from ${item.originDeviceName}"
        }

        val openCodesIntent = Intent(appContext, MainActivity::class.java).apply {
            putExtra(UniSyncForegroundService.EXTRA_OPEN_TAB, UniSyncForegroundService.TAB_CODES)
            flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
        }
        val openPi = PendingIntent.getActivity(
            appContext,
            notifId,
            openCodesIntent,
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
        )

        val copyIntent = Intent(appContext, OtpNotificationActionReceiver::class.java).apply {
            action = OtpNotificationActionReceiver.ACTION_COPY_OTP
            putExtra(OtpNotificationActionReceiver.EXTRA_ITEM_ID, item.id)
            putExtra(OtpNotificationActionReceiver.EXTRA_NOTIFICATION_ID, notifId)
        }
        val copyPi = PendingIntent.getBroadcast(
            appContext,
            notifId * 3 + 1,
            copyIntent,
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
        )

        val burnIntent = Intent(appContext, OtpNotificationActionReceiver::class.java).apply {
            action = OtpNotificationActionReceiver.ACTION_BURN_OTP
            putExtra(OtpNotificationActionReceiver.EXTRA_ITEM_ID, item.id)
            putExtra(OtpNotificationActionReceiver.EXTRA_NOTIFICATION_ID, notifId)
        }
        val burnPi = PendingIntent.getBroadcast(
            appContext,
            notifId * 3 + 2,
            burnIntent,
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
        )

        val notification = NotificationCompat.Builder(appContext, OTP_CHANNEL_ID)
            .addExtras(Bundle().apply {
                putString(OtpNotificationActionReceiver.EXTRA_ITEM_ID, item.id)
                putBoolean(EXTRA_MASKED, masked)
            })
            .setSmallIcon(R.drawable.ic_stat_unisync)
            .setContentTitle(title)
            .setContentText(body)
            .setPriority(NotificationCompat.PRIORITY_HIGH)
            .setCategory(NotificationCompat.CATEGORY_MESSAGE)
            .setVisibility(NotificationCompat.VISIBILITY_PRIVATE)
            .setAutoCancel(true)
            .setTimeoutAfter(remainingMs)
            .setContentIntent(openPi)
            .addAction(0, "Copy Code", copyPi)
            .addAction(0, "Burn", burnPi)
            .build()

        runCatching {
            appContext.getSystemService(NotificationManager::class.java)?.notify(notifId, notification)
        }
        return true
    }

    fun cancel(context: Context, notificationId: Int) {
        runCatching {
            context.getSystemService(NotificationManager::class.java)?.cancel(notificationId)
        }
    }
}
