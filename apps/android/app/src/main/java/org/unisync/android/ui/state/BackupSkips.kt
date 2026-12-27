package org.unisync.android.ui.state

import org.json.JSONObject

/**
 * What a backup export or restore left out, read from the optional `skippedCount` and `skipped`
 * fields. Empty when nothing was skipped or the engine doesn't report it.
 */
internal fun skippedNote(result: JSONObject): String {
    val entries = result.optJSONArray("skipped")
    val count = maxOf(result.optInt("skippedCount", 0), entries?.length() ?: 0)
    if (count == 0) return ""
    val reasons = (0 until (entries?.length() ?: 0))
        .mapNotNull { entries?.optJSONObject(it)?.optString("reason")?.takeIf(String::isNotEmpty) }
        .groupingBy { it }.eachCount()
        .map { (reason, n) -> "$n ${skipReason(reason)}" }
    val clips = if (count == 1) "1 clip was" else "$count clips were"
    return " $clips left out" + if (reasons.isEmpty()) "." else ": ${reasons.joinToString(", ")}."
}

private fun skipReason(reason: String) = when (reason) {
    "attachmentUnavailable" -> "with a file that wasn't available"
    "sizeLimit" -> "over the size limit"
    "storageLimit" -> "over the storage limit"
    else -> "for another reason"
}

internal data class VaultRestored(val count: Int?, val skipped: String) {
    val message: String get() = (count?.let(::restoredMessage) ?: "Restored.") + skipped
}
