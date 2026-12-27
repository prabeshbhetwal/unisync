package org.unisync.android.ui.state

import org.unisync.android.nativebridge.ItemText
import org.unisync.android.nativebridge.PasteItem
import org.unisync.android.nativebridge.UniSyncBridge

/** The engine cuts the preview of a long clip, so the preview alone may be only its first part. */
internal val PasteItem.previewIsWholeText: Boolean
    get() = totalSizeBytes <= previewText.encodeToByteArray().size.toLong()

/** The clip's type and first words, for TalkBack. A code is named, never read out. */
internal fun PasteItem.spokenSummary(): String {
    val label = kind().label
    if (isOtp) return label
    val words = (fileName?.takeIf { isAttachment && it.isNotBlank() } ?: previewText)
        .trim().lineSequence().firstOrNull().orEmpty().take(60)
    return if (words.isBlank()) label else "$label, $words"
}

/** A clip's complete text, or null when it can't be loaded. Blocking, like the other engine calls. */
internal fun loadWholeText(
    item: PasteItem,
    load: (String) -> ItemText? = UniSyncBridge::itemText
): String? {
    if (item.previewIsWholeText) return item.previewText
    val full = runCatching { load(item.id) }.getOrNull() ?: return null
    return full.text ?: item.previewText
}
