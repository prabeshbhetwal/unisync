package org.unisync.android.clipboard

import android.content.Context
import android.net.Uri
import android.provider.OpenableColumns
import org.unisync.android.ui.state.formatBytes

private const val SPARE_BYTES = 32L * 1024 * 1024

/** Combined size of [uris] as reported by their providers. Unknown sizes count as zero. */
internal fun attachmentBytes(context: Context, uris: List<Uri>): Long = uris.sumOf { uri ->
    runCatching {
        context.contentResolver.query(uri, arrayOf(OpenableColumns.SIZE), null, null, null)?.use { c ->
            if (c.moveToFirst() && !c.isNull(0)) c.getLong(0).coerceAtLeast(0L) else 0L
        }
    }.getOrNull() ?: 0L
}

/** A message for the user when [uris] can't be copied onto this phone, otherwise null. */
internal fun notEnoughSpace(
    context: Context,
    uris: List<Uri>,
    freeBytes: Long = context.filesDir.usableSpace,
    needed: Long = attachmentBytes(context, uris)
): String? =
    if (needed > 0L && needed + SPARE_BYTES > freeBytes) {
        "Not enough space on this phone (needs ${formatBytes(needed)})"
    } else {
        null
    }
