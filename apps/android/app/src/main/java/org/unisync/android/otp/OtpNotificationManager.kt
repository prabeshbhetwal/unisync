package org.unisync.android.otp

import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Bundle
import android.service.notification.StatusBarNotification
import androidx.core.app.NotificationCompat
import org.json.JSONArray
import org.json.JSONException
import org.unisync.android.R
import org.unisync.android.nativebridge.PasteItem
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.service.UniSyncForegroundService
import org.unisync.android.ui.MainActivity
import org.unisync.android.ui.theme.UniSyncPrefs

/**
 * Posts high-priority ephemeral notifications when a remote OTP arrives on Android,
 * with a copy-only action. Notifications auto-cancel on expiry via `setTimeoutAfter`.
 */
object OtpNotificationManager {
    internal const val EXTRA_OPEN_CODE_ID = "org.unisync.android.extra.OPEN_CODE_ID"
    const val OTP_CHANNEL_ID = "unisync_otp_codes"
    private const val OTP_NOTIFICATION_BASE_ID = 14500
    private const val EXTRA_MASKED = "org.unisync.android.extra.OTP_MASKED"
    private const val MAX_ANNOUNCED_IDS = 512
    private const val ANNOUNCED_IDS = "announcedOtpItemIds"

    private val announcedGuard = Any()
    private val announcedOtpIds = LinkedHashSet<String>()

    private fun recordAnnounced(itemId: String) {
        synchronized(announcedGuard) {
            announcedOtpIds.remove(itemId)
            announcedOtpIds.add(itemId)
            while (announcedOtpIds.size > MAX_ANNOUNCED_IDS) {
                val oldest = announcedOtpIds.iterator().next()
                announcedOtpIds.remove(oldest)
            }
        }
    }

    internal fun resetAnnouncedForTesting() {
        synchronized(announcedGuard) {
            announcedOtpIds.clear()
        }
    }

    fun ensureChannel(context: Context) {
        val nm = context.getSystemService(NotificationManager::class.java) ?: return
        val channel = NotificationChannel(
            OTP_CHANNEL_ID,
            "UniSync Verification Codes",
            NotificationManager.IMPORTANCE_HIGH
        ).apply {
            description = "Verification codes from your paired devices"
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
        cancelDisallowed(context, manager, posted, allowed)
    }

    /**
     * Reconciles posted OTP alerts AND posts any active, visible remote OTP from [activeOtps]
     * that was not yet announced (guaranteeing no incoming OTP is lost even if a heavy burst
     * overflowed the remote-paste event buffer). Returns newly posted OTP items.
     */
    internal fun reconcileAndSyncIncoming(
        context: Context,
        activeOtps: () -> List<PasteItem> = UniSyncBridge::listActiveOtps,
        localDeviceId: String? = UniSyncBridge.status.value?.deviceId,
        isVisible: (String) -> Boolean = UniSyncBridge::visibleInWorkspace,
        nowMs: Long = System.currentTimeMillis()
    ): List<PasteItem> {
        val appContext = context.applicationContext
        val manager = appContext.getSystemService(NotificationManager::class.java) ?: return emptyList()
        val posted = runCatching { manager.activeNotifications }.getOrNull()
            ?.filter { it.notification.channelId == OTP_CHANNEL_ID }.orEmpty()

        if (!UniSyncPrefs.otpSyncEnabled(appContext)) {
            if (posted.isNotEmpty()) {
                cancelDisallowed(appContext, manager, posted, emptySet())
            }
            return emptyList()
        }

        val current = runCatching { activeOtps() }.getOrDefault(emptyList())
        val activeNotifiable = current.filter { it.canNotify(nowMs) }
        if (posted.isNotEmpty()) {
            val allowed = activeNotifiable.mapTo(mutableSetOf()) { it.id }
            cancelDisallowed(appContext, manager, posted, allowed)
        }

        if (localDeviceId.isNullOrBlank()) return emptyList()
        // A restarted process must not replay a code over the user's newer clipboard.
        // Keep only bounded item IDs, never the code or message, even after dismissal.
        val prefs = UniSyncPrefs.prefs(appContext)
        synchronized(announcedGuard) {
            if (announcedOtpIds.isEmpty()) {
                val saved = try {
                    val ids = JSONArray(prefs.getString(ANNOUNCED_IDS, null) ?: "[]")
                    List(ids.length()) { ids.getString(it) }
                } catch (_: java.lang.ClassCastException) {
                    // Older builds used an unordered StringSet. Preserve its IDs until the next write.
                    val legacy = prefs.all[ANNOUNCED_IDS] as? Set<*>
                    if (legacy == null) prefs.edit().remove(ANNOUNCED_IDS).apply()
                    legacy.orEmpty().filterIsInstance<String>()
                } catch (_: JSONException) {
                    prefs.edit().remove(ANNOUNCED_IDS).apply()
                    emptyList()
                }
                saved.takeLast(MAX_ANNOUNCED_IDS).forEach(::recordAnnounced)
                posted.mapNotNull { it.notification.extras.getString(OtpNotificationActionReceiver.EXTRA_ITEM_ID) }
                    .filterNot { it in announcedOtpIds }
                    .forEach(::recordAnnounced)
            }
        }
        val newlyPosted = mutableListOf<PasteItem>()
        for (item in activeNotifiable) {
            if (item.originDeviceId == localDeviceId) continue
            val alreadyAnnounced = synchronized(announcedGuard) { item.id in announcedOtpIds }
            if (alreadyAnnounced) continue
            if (!runCatching { isVisible(item.id) }.getOrDefault(false)) continue
            if (postIncomingOtp(appContext, item, nowMs)) {
                newlyPosted.add(item)
            }
        }
        if (newlyPosted.isNotEmpty()) {
            // Reconciliation runs on the service IO dispatcher. Commit before allowing auto-copy.
            val ids = synchronized(announcedGuard) { JSONArray(announcedOtpIds).toString() }
            if (!prefs.edit().putString(ANNOUNCED_IDS, ids).commit()) return emptyList()
        }
        return newlyPosted
    }

    private fun cancelDisallowed(
        context: Context,
        manager: NotificationManager,
        posted: List<StatusBarNotification>,
        allowed: Set<String>
    ) {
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
        otpInfo != null && otpInfo.consumedAtMs == null && !codeExpired(nowMs)

    internal fun newestIncomingCode(active: List<PasteItem>, localDeviceId: String): PasteItem? {
        val now = System.currentTimeMillis()
        return active.asSequence()
            .filter { it.originDeviceId != localDeviceId && it.canNotify(now) && !it.otpInfo?.normalizedCode.isNullOrBlank() }
            .sortedWith(compareBy(PasteItem::copiedMs, PasteItem::copiedLogical, PasteItem::id).reversed())
            .firstOrNull { UniSyncBridge.visibleInWorkspace(it.id) }
    }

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

        val remainingMs = item.codeExpiresAtMs?.let { it - nowMs } ?: 300_000L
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
            "Code hidden ($displayCode) from ${item.originDeviceName}. Tap Copy code."
        } else {
            "Code $displayCode from ${item.originDeviceName}"
        }

        val openCodesIntent = Intent(appContext, MainActivity::class.java).apply {
            putExtra(UniSyncForegroundService.EXTRA_OPEN_TAB, UniSyncForegroundService.TAB_CODES)
            putExtra(EXTRA_OPEN_CODE_ID, item.id)
            data = Uri.Builder().scheme("unisync-otp").authority("open").appendPath(item.id).build()
            flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
        }
        val openPi = PendingIntent.getActivity(
            appContext,
            notifId,
            openCodesIntent,
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
        )

        // Android ignores extras when identifying PendingIntents. The item URI keeps
        // actions distinct even when two OTPs map to the same numeric notification ID.
        val itemUri = Uri.Builder().scheme("unisync-otp").authority("item").appendPath(item.id).build()
        val copyIntent = Intent(appContext, OtpNotificationActionReceiver::class.java).apply {
            action = OtpNotificationActionReceiver.ACTION_COPY_OTP
            data = itemUri
            putExtra(OtpNotificationActionReceiver.EXTRA_ITEM_ID, item.id)
            putExtra(OtpNotificationActionReceiver.EXTRA_NOTIFICATION_ID, notifId)
        }
        val copyPi = PendingIntent.getBroadcast(
            appContext,
            notifId * 3 + 1,
            copyIntent,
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
            .setPublicVersion(
                NotificationCompat.Builder(appContext, OTP_CHANNEL_ID)
                    .setSmallIcon(R.drawable.ic_stat_unisync)
                    .setContentTitle("Verification code received")
                    .build()
            )
            .setAutoCancel(true)
            .setTimeoutAfter(remainingMs)
            .setContentIntent(openPi)
            .addAction(unlockedAction("Copy code", copyPi))
            .build()

        runCatching {
            appContext.getSystemService(NotificationManager::class.java)?.notify(item.id, notifId, notification)
        }
        recordAnnounced(item.id)
        return true
    }

    /** From Android 12 the phone must be unlocked before the action runs. */
    private fun unlockedAction(title: String, intent: PendingIntent) =
        NotificationCompat.Action.Builder(0, title, intent).setAuthenticationRequired(true).build()

    fun cancel(context: Context, itemId: String, notificationId: Int) {
        runCatching {
            val manager = context.getSystemService(NotificationManager::class.java) ?: return
            manager.cancel(itemId, notificationId)
            // An action from a notification posted before an update can still arrive.
            if (manager.activeNotifications.any {
                    it.tag == null && it.id == notificationId &&
                        it.notification.extras.getString(OtpNotificationActionReceiver.EXTRA_ITEM_ID) == itemId
                }
            ) manager.cancel(notificationId)
        }
    }
}
