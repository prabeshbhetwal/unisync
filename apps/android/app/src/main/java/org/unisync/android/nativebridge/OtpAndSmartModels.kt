package org.unisync.android.nativebridge

import org.json.JSONArray
import org.json.JSONObject
import java.util.Locale

enum class OtpChannel(val wireValue: String, val displayLabel: String) {
    SMS("sms", "SMS"),
    EMAIL("email", "Email"),
    NOTIFICATION("notification", "Notification"),
    CLIPBOARD("clipboard", "Clipboard"),
    IMAP("imap", "IMAP"),
    SHORTCUT("shortcut", "Shortcut");

    companion object {
        fun fromWire(raw: String?): OtpChannel {
            val clean = raw?.trim()?.lowercase(Locale.ROOT) ?: return NOTIFICATION
            return entries.firstOrNull { it.wireValue == clean } ?: when (clean) {
                "text", "messages" -> SMS
                "mail" -> EMAIL
                "notif" -> NOTIFICATION
                "clip" -> CLIPBOARD
                "shortcuts" -> SHORTCUT
                else -> NOTIFICATION
            }
        }
    }
}

data class OtpInfo(
    val code: String,
    val normalizedCode: String,
    val serviceName: String? = null,
    val domainHint: String? = null,
    val channel: OtpChannel = OtpChannel.NOTIFICATION,
    val senderLabel: String? = null,
    val confidence: Int = 0,
    val consumedAtMs: Long? = null,
    /** When the code label ends on copied text. The text itself stays in history. */
    val badgeExpiresAtMs: Long? = null
)

enum class SmartLens(val wireValue: String, val displayLabel: String) {
    CODES("codes", "Codes"),
    NOTES("notes", "Notes & Docs"),
    WEB_CONTACTS("web_contacts", "Web & Contacts"),
    DEV_DESIGN("dev_design", "Dev & Design"),
    MEDIA("media", "Media"),
    FILES("files", "Files");

    companion object {
        fun fromWire(raw: String?): SmartLens? {
            val clean = raw?.trim()?.lowercase(Locale.ROOT) ?: return null
            return entries.firstOrNull { it.wireValue == clean }
        }
    }
}

enum class DetectedEntityKind(val wireValue: String, val displayLabel: String) {
    OTP("otp", "Code"),
    EMAIL("email", "Email"),
    PHONE("phone", "Phone"),
    TRACKING_NUMBER("tracking_number", "Tracking"),
    JWT("jwt", "JWT"),
    UUID("uuid", "UUID"),
    JSON("json", "JSON"),
    COLOR("color", "Color"),
    URL("url", "Link");

    companion object {
        fun fromWire(raw: String?): DetectedEntityKind? {
            val clean = raw?.trim()?.lowercase(Locale.ROOT) ?: return null
            return entries.firstOrNull { it.wireValue == clean }
        }
    }
}

data class DetectedEntity(
    val kind: DetectedEntityKind,
    val value: String,
    val label: String,
    val actionUrl: String? = null,
    val metadata: String? = null
)

/** Translucent circular delivery receipt state backed by QUIC `replica_ack` (`acked_peer_ids`) and download policy. */
sealed class DeliveryReceiptState {
    /** Saved locally on this device only (no remote peer has acknowledged yet). */
    data object Local : DeliveryReceiptState()

    /** Confirmed by some eligible devices. */
    data class Online(val acked: Int, val total: Int) : DeliveryReceiptState()

    /** Metadata synced, but attachment payload exceeds auto-sync limit and is held on demand. */
    data object SizeLimit : DeliveryReceiptState()

    /** All eligible devices have confirmed receipt. */
    data class AllDevices(val total: Int) : DeliveryReceiptState()
}

/** Per-device delivery status displayed inside the Delivery Receipts modal bottom sheet. */
enum class PeerDeliveryStatus(val label: String) {
    ORIGIN("Origin"),
    CACHED("Cached"),
    CONFIRMED("Confirmed"),
    METADATA("Metadata confirmed"),
    ONLINE_UNCONFIRMED("Online · Unconfirmed"),
    OFFLINE_UNCONFIRMED("Offline · Unconfirmed"),
    GATED("Not eligible"),
    ON_DEMAND("On demand")
}

/** Per-peer breakdown row for the Delivery Receipts modal bottom sheet. */
data class PeerDeliveryEntry(
    val deviceId: String,
    val deviceName: String,
    val platform: String,
    val isSelf: Boolean,
    val connected: Boolean,
    val status: PeerDeliveryStatus
)

data class CustomOtpRule(
    val id: String,
    val name: String,
    val pattern: String,
    val serviceHint: String? = null,
    val enabled: Boolean = true
) {
    fun toJson(): JSONObject = JSONObject().apply {
        put("id", id)
        put("name", name)
        put("pattern", pattern)
        if (!serviceHint.isNullOrBlank()) put("service_hint", serviceHint.trim())
        put("enabled", enabled)
    }
}

data class OtpConfig(
    val enabled: Boolean = true,
    val autoCopyIncoming: Boolean = true,
    val autoClearClipboardOnExpiry: Boolean = true,
    val burnAfterPaste: Boolean = false,
    val maskByDefault: Boolean = false,
    val defaultTtlSecs: Long = 300L,
    val dedupWindowSecs: Long = 90L,
    val suppressedSenders: List<String> = emptyList(),
    val suppressedApps: List<String> = emptyList(),
    val allowlistSenders: List<String> = emptyList(),
    val customRules: List<CustomOtpRule> = emptyList()
) {
    fun toJson(): JSONObject = JSONObject().apply {
        put("enabled", enabled)
        put("auto_copy_incoming", autoCopyIncoming)
        put("auto_clear_clipboard_on_expiry", autoClearClipboardOnExpiry)
        put("burn_after_paste", burnAfterPaste)
        put("mask_by_default", maskByDefault)
        put("default_ttl_secs", defaultTtlSecs)
        put("dedup_window_secs", dedupWindowSecs)
        put("suppressed_senders", JSONArray(suppressedSenders))
        put("suppressed_apps", JSONArray(suppressedApps))
        put("allowlist_senders", JSONArray(allowlistSenders))
        put("custom_rules", JSONArray().apply {
            customRules.forEach { put(it.toJson()) }
        })
    }
}

/** Transient in-memory capture payload fed to native Rust `extract_otp`. Never logged or persisted. */
data class OtpCaptureRequest(
    val rawText: String,
    val title: String? = null,
    val sender: String? = null,
    val appId: String? = null,
    val appName: String? = null,
    val channel: OtpChannel = OtpChannel.NOTIFICATION,
    val receivedAtMs: Long = 0L
) {
    fun toJson(): JSONObject = JSONObject().apply {
        put("raw_text", rawText)
        if (!title.isNullOrBlank()) put("title", title)
        if (!sender.isNullOrBlank()) put("sender", sender)
        if (!appId.isNullOrBlank()) put("app_id", appId)
        if (!appName.isNullOrBlank()) put("app_name", appName)
        put("channel", channel.wireValue)
        put("received_at_ms", receivedAtMs)
    }
}

private fun JSONObject.optCleanString(key: String): String? =
    if (has(key) && !isNull(key)) optString(key).takeIf { it.isNotEmpty() && it != "null" } else null

private fun JSONObject.optNullableLong(key: String): Long? =
    if (has(key) && !isNull(key)) optLong(key) else null

internal fun parseStringArray(arr: JSONArray?): List<String> {
    if (arr == null) return emptyList()
    return (0 until arr.length()).mapNotNull { idx ->
        arr.optString(idx).trim().takeIf { it.isNotEmpty() && it != "null" }
    }
}

private fun JSONArray?.toStringList(): List<String> = parseStringArray(this)

/**
 * Whether the engine deleted the code. It may keep one it was asked to burn, and its own setting may
 * burn one it was only told was used.
 */
internal fun codeWasBurned(response: JSONObject?): Boolean =
    response?.optBoolean("ok") == true && response.optJSONObject("data")?.optBoolean("burned") == true

/** What to say after a code was copied or inserted ([verb]). */
internal fun codeUseMessage(verb: String, burnRequested: Boolean, burned: Boolean): String = when {
    burned -> "Code $verb and deleted"
    burnRequested -> "Code $verb but couldn’t be deleted"
    else -> "Code $verb"
}

internal fun parseOtpInfo(obj: JSONObject?): OtpInfo? {
    if (obj == null) return null
    val code = obj.optCleanString("code") ?: return null
    val normalized = obj.optCleanString("normalized_code") ?: code
    return OtpInfo(
        code = code,
        normalizedCode = normalized,
        serviceName = obj.optCleanString("service_name"),
        domainHint = obj.optCleanString("domain_hint"),
        channel = OtpChannel.fromWire(obj.optCleanString("channel")),
        senderLabel = obj.optCleanString("sender_label"),
        confidence = obj.optInt("confidence", 0),
        consumedAtMs = obj.optNullableLong("consumed_at_ms"),
        badgeExpiresAtMs = obj.optNullableLong("badge_expires_at_ms")
    )
}

internal fun parseDetectedEntities(arr: JSONArray?): List<DetectedEntity> {
    if (arr == null) return emptyList()
    return (0 until arr.length()).mapNotNull { idx ->
        val o = arr.optJSONObject(idx) ?: return@mapNotNull null
        val kind = DetectedEntityKind.fromWire(o.optCleanString("kind")) ?: return@mapNotNull null
        val value = o.optCleanString("value") ?: return@mapNotNull null
        val label = o.optCleanString("label") ?: value
        DetectedEntity(
            kind = kind,
            value = value,
            label = label,
            actionUrl = o.optCleanString("action_url"),
            metadata = o.optCleanString("metadata")
        )
    }
}

internal fun parseOtpConfig(obj: JSONObject): OtpConfig {
    val rulesArr = obj.optJSONArray("custom_rules") ?: JSONArray()
    val rules = (0 until rulesArr.length()).mapNotNull { idx ->
        val r = rulesArr.optJSONObject(idx) ?: return@mapNotNull null
        val id = r.optCleanString("id") ?: return@mapNotNull null
        val name = r.optCleanString("name") ?: return@mapNotNull null
        val pattern = r.optCleanString("pattern") ?: return@mapNotNull null
        CustomOtpRule(
            id = id,
            name = name,
            pattern = pattern,
            serviceHint = r.optCleanString("service_hint"),
            enabled = r.optBoolean("enabled", true)
        )
    }
    return OtpConfig(
        enabled = obj.optBoolean("enabled", true),
        autoCopyIncoming = obj.optBoolean("auto_copy_incoming", true),
        autoClearClipboardOnExpiry = obj.optBoolean("auto_clear_clipboard_on_expiry", true),
        burnAfterPaste = obj.optBoolean("burn_after_paste", false),
        maskByDefault = obj.optBoolean("mask_by_default", false),
        defaultTtlSecs = obj.optLong("default_ttl_secs", 300L),
        dedupWindowSecs = obj.optLong("dedup_window_secs", 90L),
        suppressedSenders = obj.optJSONArray("suppressed_senders").toStringList(),
        suppressedApps = obj.optJSONArray("suppressed_apps").toStringList(),
        allowlistSenders = obj.optJSONArray("allowlist_senders").toStringList(),
        customRules = rules
    )
}

internal fun parseSmartLensCounts(obj: JSONObject?): Map<SmartLens, Int> {
    if (obj == null) return emptyMap()
    val out = mutableMapOf<SmartLens, Int>()
    val keys = obj.keys()
    while (keys.hasNext()) {
        val key = keys.next()
        val lens = SmartLens.fromWire(key) ?: continue
        out[lens] = obj.optInt(key, 0)
    }
    return out
}
