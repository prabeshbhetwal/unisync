package org.unisync.android.service

import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import androidx.core.app.NotificationCompat
import org.json.JSONObject
import org.unisync.android.R
import org.unisync.android.ui.MainActivity

internal data class TeamOfferSummary(
    val dispatchId: String,
    val teamId: String,
    val teamName: String,
    val senderName: String,
    val deviceName: String,
    val offeredAtMs: Long,
    val expiresAtMs: Long?,
    val itemCount: Int,
    val totalBytes: Long,
    val note: String?,
    val hasSensitiveItems: Boolean
) {
    val alertKey: String get() = "$dispatchId:$offeredAtMs"
}

/**
 * Manages the dedicated `unisync_team_offers` notification channel and live alert lifecycle
 * for incoming Team Arrival Offers.
 */
object TeamOfferNotificationManager {
    const val CHANNEL_ID = "unisync_team_offers"
    internal const val NOTIFICATION_ID = 14134
    private const val REVIEW_ACTION_REQUEST_CODE = 14135

    private val stateGuard = Any()
    private var lastAlertedOfferKeys: Set<String> = emptySet()

    fun ensureChannel(context: Context) {
        val nm = context.getSystemService(NotificationManager::class.java) ?: return
        val name = runCatching { context.getString(R.string.channel_team_offers_name) }
            .getOrDefault("UniSync Team Offers")
        val desc = runCatching { context.getString(R.string.channel_team_offers_desc) }
            .getOrDefault("Incoming Team Inbox offers waiting for your decision")
        val channel = NotificationChannel(
            CHANNEL_ID,
            name,
            NotificationManager.IMPORTANCE_HIGH
        ).apply {
            description = desc
        }
        nm.createNotificationChannel(channel)
    }

    /**
     * Parses pending Team Arrival Offers from the canonical `UniSyncBridge.workspace("inbox.list")`
     * JSON payload, filtering out expired or malformed rows.
     */
    internal fun parsePendingOffers(
        inboxListJson: JSONObject,
        nowMs: Long = System.currentTimeMillis()
    ): List<TeamOfferSummary> {
        val array = inboxListJson.optJSONArray("offers") ?: return emptyList()
        val result = ArrayList<TeamOfferSummary>(array.length())
        for (i in 0 until array.length()) {
            val row = array.optJSONObject(i) ?: continue
            val dispatchId = row.optString("id").trim()
            if (dispatchId.isEmpty()) continue
            val expires = if (!row.isNull("expires")) {
                row.optLong("expires", 0L).takeIf { it > 0L }
            } else {
                null
            }
            if (expires != null && expires <= nowMs) continue
            val items = row.optJSONArray("items")
            var hasSensitive = false
            if (items != null) {
                for (j in 0 until items.length()) {
                    if (items.optJSONObject(j)?.optBoolean("sensitive", false) == true) {
                        hasSensitive = true
                        break
                    }
                }
            }
            val rawNote = if (!row.isNull("note")) {
                row.optString("note").trim().takeIf { it.isNotEmpty() && it != "null" }
            } else {
                null
            }
            result.add(
                TeamOfferSummary(
                    dispatchId = dispatchId,
                    teamId = row.optString("teamId").trim(),
                    teamName = row.optString("team").trim().ifEmpty { "Team" },
                    senderName = row.optString("sender").trim().ifEmpty { "Teammate" },
                    deviceName = row.optString("device").trim(),
                    offeredAtMs = row.optLong("time", nowMs),
                    expiresAtMs = expires,
                    itemCount = (items?.length() ?: 0).coerceAtLeast(row.optInt("count", 0)),
                    totalBytes = row.optLong("bytes", 0L),
                    note = if (hasSensitive) null else rawNote,
                    hasSensitiveItems = hasSensitive
                )
            )
        }
        return result
    }

    /**
     * Checks the incoming history and outgoing per-device receipts for streaming transfers.
     * Pending offers can wait for consent or an offline device for hours.
     */
    internal fun hasActiveTeamTransfer(
        inboxHistoryJson: JSONObject? = null,
        dispatchReceiptsJson: JSONObject? = null
    ): Boolean {
        val history = inboxHistoryJson?.optJSONArray("history")
        if (history != null) {
            for (i in 0 until history.length()) {
                if (history.optJSONObject(i)?.optString("status") == "streaming") return true
            }
        }
        val batches = dispatchReceiptsJson?.optJSONArray("batches") ?: return false
        for (i in 0 until batches.length()) {
            val deviceReceipts = batches.optJSONObject(i)?.optJSONArray("device_receipts") ?: continue
            for (j in 0 until deviceReceipts.length()) {
                if (deviceReceipts.optJSONObject(j)?.optString("state") == "Streaming") return true
            }
        }
        return false
    }

    internal fun buildOpenInboxIntent(context: Context): Intent =
        Intent(context, MainActivity::class.java).apply {
            putExtra(UniSyncForegroundService.EXTRA_OPEN_TAB, UniSyncForegroundService.TAB_TEAM_INBOX)
            flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
        }

    /**
     * Posts/updates the incoming Team Arrival Offer notification when backgrounded, or cancels it
     * cleanly when offers clear or the app is in foreground.
     *
     * @return true if a notification is currently posted, false if cancelled/suppressed.
     */
    internal fun reconcile(
        context: Context,
        offers: List<TeamOfferSummary>,
        appInForeground: Boolean,
        nowMs: Long = System.currentTimeMillis()
    ): Boolean {
        val appContext = context.applicationContext
        val nm = appContext.getSystemService(NotificationManager::class.java) ?: return false
        val activeOffers = offers.filter { it.expiresAtMs == null || it.expiresAtMs > nowMs }
        if (activeOffers.isEmpty() || appInForeground) {
            synchronized(stateGuard) {
                if (activeOffers.isEmpty()) {
                    lastAlertedOfferKeys = emptySet()
                }
            }
            runCatching { nm.cancel(NOTIFICATION_ID) }
            return false
        }

        ensureChannel(appContext)
        val currentKeys = activeOffers.mapTo(mutableSetOf()) { it.alertKey }
        val onlyAlertOnce = synchronized(stateGuard) {
            val same = currentKeys == lastAlertedOfferKeys
            lastAlertedOfferKeys = currentKeys
            same
        }

        val first = activeOffers.first()
        val title = if (activeOffers.size == 1) {
            "Team offer from ${first.senderName}"
        } else {
            "${activeOffers.size} incoming Team offers"
        }
        val body = if (activeOffers.size == 1) {
            val itemLabel = when (val count = first.itemCount) {
                0 -> "Items"
                1 -> "1 item"
                else -> "$count items"
            }
            val base = "${first.teamName} · $itemLabel waiting in Team Inbox"
            val noteSuffix = first.note?.takeIf { !first.hasSensitiveItems }?.let { " — ${it.take(80)}" }.orEmpty()
            base + noteSuffix
        } else {
            val teams = activeOffers.map { it.teamName }.distinct().take(2).joinToString(", ")
            "$teams · Open Team Inbox to accept or decline"
        }

        val openInboxIntent = buildOpenInboxIntent(appContext)
        val openPi = PendingIntent.getActivity(
            appContext,
            NOTIFICATION_ID,
            openInboxIntent,
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
        )
        val reviewPi = PendingIntent.getActivity(
            appContext,
            REVIEW_ACTION_REQUEST_CODE,
            openInboxIntent,
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
        )
        val reviewLabel = runCatching { appContext.getString(R.string.notif_action_review_offer) }
            .getOrDefault("Review in Inbox")

        val builder = NotificationCompat.Builder(appContext, CHANNEL_ID)
            .setSmallIcon(R.drawable.ic_stat_unisync)
            .setContentTitle(title)
            .setContentText(body)
            .setStyle(NotificationCompat.BigTextStyle().bigText(body))
            .setPriority(NotificationCompat.PRIORITY_HIGH)
            .setCategory(NotificationCompat.CATEGORY_MESSAGE)
            .setVisibility(NotificationCompat.VISIBILITY_PRIVATE)
            .setOnlyAlertOnce(onlyAlertOnce)
            .setAutoCancel(true)
            .setContentIntent(openPi)
            .addAction(0, reviewLabel, reviewPi)

        // Auto-dismiss once the latest expiring offer expires (only when every offer has an expiry).
        if (activeOffers.all { it.expiresAtMs != null }) {
            val latestExpiry = activeOffers.maxOf { it.expiresAtMs!! }
            val timeoutMs = (latestExpiry - nowMs).coerceAtLeast(1_000L)
            builder.setTimeoutAfter(timeoutMs)
        }

        runCatching { nm.notify(NOTIFICATION_ID, builder.build()) }
        return true
    }

    fun cancel(context: Context) {
        synchronized(stateGuard) {
            lastAlertedOfferKeys = emptySet()
        }
        runCatching {
            context.applicationContext.getSystemService(NotificationManager::class.java)
                ?.cancel(NOTIFICATION_ID)
        }
    }

    internal fun resetForTesting() {
        synchronized(stateGuard) {
            lastAlertedOfferKeys = emptySet()
        }
    }
}
