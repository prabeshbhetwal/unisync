package org.unisync.android.otp

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.provider.Telephony
import org.unisync.android.nativebridge.OtpCaptureRequest
import org.unisync.android.nativebridge.OtpChannel
import org.unisync.android.ui.theme.UniSyncPrefs

internal data class SmsPart(
    val originatingAddress: String?,
    val body: String,
    val timestampMs: Long
)

/**
 * Layer 2 Optional Opt-In SMS OTP Receiver (`android.provider.Telephony.SMS_RECEIVED`).
 *
 * Strictly inactive unless the user explicitly opts in via UniSync Settings AND grants
 * `RECEIVE_SMS` runtime permission. Essential on Android 15+ where system notification
 * OTP redaction hides verification codes from non-privileged NotificationListenerServices.
 *
 * Privacy invariant: NEVER logs or persists raw SMS bodies.
 */
class OtpSmsReceiver : BroadcastReceiver() {

    override fun onReceive(context: Context, intent: Intent?) {
        if (intent?.action != Telephony.Sms.Intents.SMS_RECEIVED_ACTION) return
        val appContext = context.applicationContext
        if (!UniSyncPrefs.otpSyncEnabled(appContext)) return
        if (!UniSyncPrefs.otpSmsFallbackEnabled(appContext)) return

        val messages = runCatching {
            Telephony.Sms.Intents.getMessagesFromIntent(intent)
        }.getOrNull() ?: return
        if (messages.isEmpty()) return

        val parts = messages.mapNotNull { sms ->
            val body = sms?.messageBody ?: return@mapNotNull null
            SmsPart(
                originatingAddress = sms.displayOriginatingAddress ?: sms.originatingAddress,
                body = body,
                timestampMs = sms.timestampMillis
            )
        }
        val requests = assembleMultipartSmsRequests(parts)
        // Hold the broadcast so Android doesn't end the process before the code is read.
        val pending = goAsync()
        OtpCaptureCoordinator.submitFromBroadcast(appContext, requests) { pending?.finish() }
    }

    companion object {
        /**
         * Groups multipart SMS PDUs by sender while preserving arrival order, returning
         * transient [OtpCaptureRequest] payloads for Rust OTP extraction.
         */
        internal fun assembleMultipartSmsRequests(
            parts: List<SmsPart>,
            fallbackNowMs: Long = System.currentTimeMillis()
        ): List<OtpCaptureRequest> {
            if (parts.isEmpty()) return emptyList()
            val grouped = mutableMapOf<String, MutableList<SmsPart>>()
            for (part in parts) {
                val key = part.originatingAddress?.trim().orEmpty()
                grouped.getOrPut(key) { mutableListOf() }.add(part)
            }
            return grouped.mapNotNull { (senderKey, senderParts) ->
                val fullBody = senderParts.joinToString(separator = "") { it.body }.trim()
                if (fullBody.isEmpty()) return@mapNotNull null
                val sender = senderKey.takeIf { it.isNotEmpty() }
                // Carrier SMSC timestamps can be skewed by timezone/DST offsets (e.g. +/- 1h);
                // keep receivedAtMs anchored to the local clock when skewed by more than 60s.
                val rawTs = senderParts.maxOfOrNull { it.timestampMs } ?: 0L
                val ts = if (rawTs > 0L && kotlin.math.abs(rawTs - fallbackNowMs) <= 60_000L) {
                    rawTs
                } else {
                    fallbackNowMs
                }
                OtpCaptureRequest(
                    rawText = fullBody,
                    title = sender,
                    sender = sender,
                    appId = "android.telephony.sms",
                    appName = "SMS",
                    channel = OtpChannel.SMS,
                    receivedAtMs = ts
                )
            }
        }
    }
}
