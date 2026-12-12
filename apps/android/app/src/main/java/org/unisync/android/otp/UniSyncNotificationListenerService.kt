package org.unisync.android.otp

import android.app.Notification
import android.content.Context
import android.os.Build
import android.os.Bundle
import android.service.notification.NotificationListenerService
import android.service.notification.StatusBarNotification
import androidx.core.app.NotificationCompat
import org.unisync.android.nativebridge.OtpCaptureRequest
import org.unisync.android.nativebridge.OtpChannel
import org.unisync.android.ui.theme.UniSyncPrefs
import java.util.Locale

internal data class ParsedNotificationResult(
    val request: OtpCaptureRequest?,
    val redactionDetected: Boolean = false
)

internal object OtpNotificationParser {
    private val SMS_PACKAGES = setOf(
        "com.samsung.android.messaging",
        "com.google.android.apps.messaging",
        "com.android.mms",
        "com.sec.android.mms",
        "com.oneplus.mms",
        "com.miui.mms",
        "com.sonyericsson.conversations",
        "com.motorola.messaging",
        "com.verizon.messaging.vzmsgs",
        "com.att.android.mobile.attmessages",
        "com.tmobile.vvm.application",
        "com.textra",
        "xyz.klinker.messenger",
        "com.moez.QKSMS",
        "org.fossify.messages",
        "com.simplemobiletools.smsmessenger"
    )

    private val EMAIL_PACKAGES = setOf(
        "com.google.android.gm",
        "com.google.android.gm.lite",
        "com.microsoft.office.outlook",
        "com.samsung.android.email.provider",
        "ch.protonmail.android",
        "com.fsck.k9",
        "net.thunderbird.android",
        "com.readdle.spark",
        "com.yahoo.mobile.client.android.mail",
        "me.bluemail.mail",
        "com.fastmail.app",
        "com.apple.android.mail",
        "de.tutao.tutanota",
        "eu.faircode.email",
        "com.zoho.mail",
        "com.aol.mobile.aolapp"
    )

    private val IGNORED_PACKAGES = setOf(
        "org.unisync.android",
        "android",
        "com.android.systemui",
        "com.android.vending",
        "com.android.providers.downloads",
        "com.google.android.music",
        "com.spotify.music"
    )

    private val REDACTED_PHRASES = listOf(
        "sensitive notification content hidden",
        "sensitive content hidden",
        "contents hidden",
        "hidden sensitive content",
        "content hidden",
        "notification content hidden"
    )

    fun classifyChannel(packageName: String, category: String?): OtpChannel {
        val pkg = packageName.lowercase(Locale.ROOT)
        return when {
            pkg in SMS_PACKAGES || pkg.endsWith(".mms") || pkg.contains("sms") -> OtpChannel.SMS
            pkg in EMAIL_PACKAGES || pkg.contains("mail") || category == Notification.CATEGORY_EMAIL -> OtpChannel.EMAIL
            else -> OtpChannel.NOTIFICATION
        }
    }

    fun shouldIgnorePackage(packageName: String, category: String?): Boolean {
        val pkg = packageName.lowercase(Locale.ROOT)
        if (pkg in IGNORED_PACKAGES) return true
        if (category == Notification.CATEGORY_TRANSPORT ||
            category == Notification.CATEGORY_PROGRESS ||
            category == Notification.CATEGORY_NAVIGATION ||
            category == Notification.CATEGORY_ALARM ||
            category == Notification.CATEGORY_STOPWATCH ||
            category == Notification.CATEGORY_LOCATION_SHARING
        ) {
            return true
        }
        return false
    }

    fun isRedactedText(
        textParts: List<String>,
        packageName: String,
        category: String?,
        visibility: Int,
        sdkInt: Int,
        hasSensitiveRankingFlag: Boolean = false
    ): Boolean {
        if (hasSensitiveRankingFlag) return true
        val combined = textParts.joinToString(" ").trim().lowercase(Locale.ROOT)
        if (REDACTED_PHRASES.any { phrase -> combined.contains(phrase) }) {
            return true
        }
        if (sdkInt >= 35) {
            val channel = classifyChannel(packageName, category)
            val isMessagingOrEmail = channel == OtpChannel.SMS ||
                channel == OtpChannel.EMAIL ||
                category == Notification.CATEGORY_MESSAGE ||
                category == Notification.CATEGORY_EMAIL
            if (isMessagingOrEmail && visibility == Notification.VISIBILITY_SECRET && combined.isEmpty()) {
                return true
            }
            if (isMessagingOrEmail && (combined == "new message" || combined == "new text message")) {
                return true
            }
        }
        return false
    }

    fun parseNotification(
        packageName: String,
        appLabel: String?,
        notification: Notification,
        postTimeMs: Long,
        sdkInt: Int = Build.VERSION.SDK_INT,
        hasSensitiveRankingFlag: Boolean = false
    ): ParsedNotificationResult {
        if ((notification.flags and Notification.FLAG_ONGOING_EVENT) != 0) {
            return ParsedNotificationResult(null)
        }
        if ((notification.flags and Notification.FLAG_GROUP_SUMMARY) != 0) {
            return ParsedNotificationResult(null)
        }
        if (shouldIgnorePackage(packageName, notification.category)) {
            return ParsedNotificationResult(null)
        }

        val extras: Bundle = notification.extras ?: Bundle.EMPTY
        val title = extras.getCharSequence(Notification.EXTRA_TITLE)?.toString()?.trim().orEmpty()
        val text = extras.getCharSequence(Notification.EXTRA_TEXT)?.toString()?.trim().orEmpty()
        val bigText = extras.getCharSequence(Notification.EXTRA_BIG_TEXT)?.toString()?.trim().orEmpty()
        val subText = extras.getCharSequence(Notification.EXTRA_SUB_TEXT)?.toString()?.trim().orEmpty()
        val textLines = extras.getCharSequenceArray(Notification.EXTRA_TEXT_LINES)
            ?.mapNotNull { it?.toString()?.trim()?.takeIf { line -> line.isNotEmpty() } }
            .orEmpty()

        val messagingLines = mutableListOf<String>()
        var messagingSender: String? = null
        runCatching {
            val style = NotificationCompat.MessagingStyle.extractMessagingStyleFromNotification(notification)
            if (style != null) {
                for (msg in style.messages.takeLast(3)) {
                    val body = msg.text?.toString()?.trim().orEmpty()
                    if (body.isNotEmpty()) messagingLines += body
                    val personName = msg.person?.name?.toString()?.trim()
                    if (!personName.isNullOrEmpty()) messagingSender = personName
                }
            }
        }

        val bodyParts = buildList {
            if (bigText.isNotEmpty()) add(bigText)
            if (text.isNotEmpty() && text != bigText) add(text)
            if (subText.isNotEmpty() && subText != title && subText != text) add(subText)
            textLines.forEach { line -> if (line !in this) add(line) }
            messagingLines.forEach { line -> if (line !in this) add(line) }
        }

        val redacted = isRedactedText(
            textParts = bodyParts,
            packageName = packageName,
            category = notification.category,
            visibility = notification.visibility,
            sdkInt = sdkInt,
            hasSensitiveRankingFlag = hasSensitiveRankingFlag
        )
        if (redacted) {
            return ParsedNotificationResult(request = null, redactionDetected = true)
        }

        val rawText = buildList {
            if (title.isNotEmpty()) add(title)
            addAll(bodyParts)
        }.joinToString("\n").trim()

        if (rawText.isEmpty()) {
            return ParsedNotificationResult(null)
        }

        val channel = classifyChannel(packageName, notification.category)
        val sender = messagingSender ?: title.takeIf { it.isNotEmpty() } ?: subText.takeIf { it.isNotEmpty() }

        return ParsedNotificationResult(
            request = OtpCaptureRequest(
                rawText = rawText,
                title = title.takeIf { it.isNotEmpty() },
                sender = sender,
                appId = packageName,
                appName = appLabel?.takeIf { it.isNotBlank() } ?: packageName,
                channel = channel,
                receivedAtMs = postTimeMs.takeIf { it > 0L } ?: System.currentTimeMillis()
            ),
            redactionDetected = false
        )
    }
}

/**
 * Layer 1 OTP Bridge: official Android [NotificationListenerService] listening for SMS, email,
 * and messaging notifications. Extracts verification codes transiently in memory via Rust
 * without ever logging or persisting full message bodies.
 */
class UniSyncNotificationListenerService : NotificationListenerService() {

    override fun onNotificationPosted(
        sbn: StatusBarNotification?,
        rankingMap: NotificationListenerService.RankingMap?
    ) {
        if (sbn == null) return
        if (!UniSyncPrefs.otpSyncEnabled(applicationContext)) return
        val pkg = sbn.packageName ?: return
        val notification = sbn.notification ?: return

        val sensitiveRanking = hasSensitiveContentInRanking(sbn.key, rankingMap)
        val appLabel = resolveAppLabel(applicationContext, pkg)
        val parsed = OtpNotificationParser.parseNotification(
            packageName = pkg,
            appLabel = appLabel,
            notification = notification,
            postTimeMs = sbn.postTime,
            sdkInt = Build.VERSION.SDK_INT,
            hasSensitiveRankingFlag = sensitiveRanking
        )
        if (parsed.redactionDetected) {
            OtpCaptureCoordinator.recordRedactionDetected(applicationContext)
            return
        }
        val request = parsed.request ?: return
        OtpCaptureCoordinator.submit(applicationContext, request)
    }

    override fun onNotificationPosted(sbn: StatusBarNotification?) {
        onNotificationPosted(sbn, null)
    }

    private fun hasSensitiveContentInRanking(
        key: String?,
        rankingMap: NotificationListenerService.RankingMap?
    ): Boolean {
        if (Build.VERSION.SDK_INT < 35 || key == null || rankingMap == null) return false
        return runCatching {
            val ranking = NotificationListenerService.Ranking()
            if (!rankingMap.getRanking(key, ranking)) return false
            val method = NotificationListenerService.Ranking::class.java.methods.firstOrNull {
                it.name == "hasSensitiveContent" || it.name == "isSensitiveContent"
            }
            (method?.invoke(ranking) as? Boolean) == true
        }.getOrDefault(false)
    }

    private fun resolveAppLabel(context: Context, packageName: String): String? = runCatching {
        val pm = context.packageManager
        val appInfo = pm.getApplicationInfo(packageName, 0)
        pm.getApplicationLabel(appInfo)?.toString()?.takeIf { it.isNotBlank() }
    }.getOrNull()
}
