package org.unisync.android.nativebridge

import org.json.JSONObject
import java.math.RoundingMode

// Largest exact integer across the v1 peers, including the desktop webview.
internal const val UNLIMITED_ATTACHMENT_BYTES = 9_007_199_254_740_991L
internal const val DEFAULT_LIMIT_BYTES = 100L * 1_048_576L
private val bytesPerMiB = 1_048_576.toBigDecimal()
private val limitPattern = Regex("""(?:[0-9]{1,10}(?:[.,][0-9]{1,20})?|[.,][0-9]{1,20})""")

internal fun Long.asMiB(): String =
    toBigDecimal().divide(bytesPerMiB).stripTrailingZeros().toPlainString()

internal fun String.asLimitBytes(): Long? {
    val input = trim()
    if (!limitPattern.matches(input)) return null
    return input.replace(',', '.').toBigDecimal().multiply(bytesPerMiB)
        .setScale(0, RoundingMode.DOWN).longValueExact().takeIf { it in 1L until UNLIMITED_ATTACHMENT_BYTES }
}

internal enum class ClipboardDownloadMode(val wireValue: String, val label: String) {
    OFF("off", "Off (history only)"),
    TEXT_ONLY("text_only", "Text and links only"),
    SIZE_LIMIT("size_limit", "Text + attachments")
}

internal data class ClipboardDownloadPolicy(val mode: ClipboardDownloadMode, val limitBytes: Long = 0) {
    init {
        require(if (mode == ClipboardDownloadMode.SIZE_LIMIT) limitBytes > 0 else limitBytes == 0L)
    }

    val unlimited: Boolean get() = mode == ClipboardDownloadMode.SIZE_LIMIT && limitBytes == UNLIMITED_ATTACHMENT_BYTES
    fun canRaiseLimitFor(bytes: Long): Boolean =
        mode == ClipboardDownloadMode.SIZE_LIMIT && !unlimited && bytes > limitBytes && bytes < UNLIMITED_ATTACHMENT_BYTES

    val allowsTextPaste: Boolean get() = mode != ClipboardDownloadMode.OFF
}

internal data class ClipboardDownloadPolicyState(
    val local: ClipboardDownloadPolicy,
    val shared: ClipboardDownloadPolicy?,
    val effective: ClipboardDownloadPolicy,
    val usesShared: Boolean
)

internal fun parseClipboardDownloadPolicyState(data: JSONObject): ClipboardDownloadPolicyState {
    fun parse(entry: JSONObject): ClipboardDownloadPolicy {
        val mode = ClipboardDownloadMode.entries.first { it.wireValue == entry.getString("mode") }
        val bytes = entry.get("limit_bytes")
        require(bytes is Long || bytes is Int)
        return ClipboardDownloadPolicy(mode, (bytes as Number).toLong())
    }

    return ClipboardDownloadPolicyState(
        local = parse(data.getJSONObject("local")),
        shared = data.optJSONObject("shared")?.let(::parse),
        effective = parse(data.getJSONObject("effective")),
        usesShared = data.getBoolean("uses_shared")
    )
}
