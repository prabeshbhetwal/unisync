package org.unisync.android.nativebridge

import org.json.JSONObject

internal enum class ClipboardDownloadMode(val wireValue: String, val label: String) {
    OFF("off", "Off"),
    TEXT_ONLY("text_only", "Text and links only"),
    SIZE_LIMIT("size_limit", "Up to a size limit")
}

internal data class ClipboardDownloadPolicy(val mode: ClipboardDownloadMode, val limitBytes: Long = 0) {
    init {
        require(if (mode == ClipboardDownloadMode.SIZE_LIMIT) limitBytes > 0 else limitBytes == 0L)
    }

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
        return ClipboardDownloadPolicy(mode, entry.getLong("limit_bytes"))
    }

    return ClipboardDownloadPolicyState(
        local = parse(data.getJSONObject("local")),
        shared = data.optJSONObject("shared")?.let(::parse),
        effective = parse(data.getJSONObject("effective")),
        usesShared = data.getBoolean("uses_shared")
    )
}
