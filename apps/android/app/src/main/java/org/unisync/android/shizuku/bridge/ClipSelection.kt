package org.unisync.android.shizuku.bridge

import android.content.ClipData
import android.content.ClipDescription
import android.net.Uri
import android.os.BaseBundle
import org.unisync.android.BuildConfig
import org.unisync.android.clipboard.OWN_CLIP_EXTRA
import org.unisync.android.clipboard.SENSITIVE_EXTRA

// Keep the entire UTF-16 payload comfortably under Binder's suggested 64 KiB per transaction.
private const val MAX_TEXT_CHARS = 24 * 1024
private const val MAX_URI_CHARS = 4096
private val providerName = Regex("[a-zA-Z0-9_.-]+")

internal data class ImageCandidate(val uri: Uri, val advertised: Boolean, val preferred: String? = null)
internal val supportedImageTypes = setOf("image/jpeg", "image/png", "image/tiff", "image/bmp")
internal data class Selection(val clip: ClipData, val image: ImageCandidate? = null)

// A present but ill-typed marker is unsafe too. Typed getters can silently default to false.
@Suppress("DEPRECATION")
private fun BaseBundle.blocksCapture(): Boolean =
    (containsKey(OWN_CLIP_EXTRA) && get(OWN_CLIP_EXTRA) != false) ||
        (containsKey(SENSITIVE_EXTRA) && get(SENSITIVE_EXTRA) != false)

internal fun ClipDescription.isBlocked(): Boolean = extras?.blocksCapture() == true

/**
 * Rebuild the single item we will send. Never forward Intents, extras, labels, styled spans,
 * thumbnails or embedded data. Never coerce text or an Intent extra to a provider URI.
 */
internal fun selectClip(source: ClipData): Selection? {
    val description = source.description
    if (description.isBlocked() || source.itemCount !in 1..64) return null
    var image: ImageCandidate? = null
    var text: String? = null
    var html: String? = null
    val advertisesImage = description.hasMimeType("image/*")
    val requested = (0 until description.mimeTypeCount).firstNotNullOfOrNull {
        description.getMimeType(it).lowercase().takeIf(supportedImageTypes::contains)
    }

    for (index in 0 until source.itemCount) {
        val item = source.getItemAt(index)
        val intent = item.intent
        // Never deserialize third-party extras or nested clips in the shell process.
        if (intent?.extras != null || intent?.clipData != null) return null
        val imageIntent = intent?.type?.startsWith("image/", ignoreCase = true) == true
        val uri = item.uri ?: intent?.data?.takeIf { advertisesImage || imageIntent }
        if (uri?.scheme == "content") {
            // In particular, disallow user-qualified authorities such as 10@media.
            if (uri.toString().length > MAX_URI_CHARS || uri.authority == BuildConfig.APPLICATION_ID + ".fileprovider" ||
                !providerName.matches(uri.encodedAuthority.orEmpty())
            ) return null
            val preferred = intent?.type?.lowercase()?.takeIf(supportedImageTypes::contains) ?: requested
            val candidate = ImageCandidate(uri, advertisesImage || imageIntent, preferred)
            if (image == null || (!image.advertised && candidate.advertised)) image = candidate
        } else if (uri != null && uri.scheme !in listOf("https", "http", "ftp")) {
            return null
        } else if (text == null && intent == null) {
            text = (uri?.toString() ?: item.text?.toString())?.takeUnless { it.isBlank() }
            if (uri == null) html = item.htmlText
        }
    }

    val result = if (image != null) {
        ClipData(null, arrayOf("image/*"), ClipData.Item(image.uri))
    } else {
        if (text == null || text.length > MAX_TEXT_CHARS) return null
        if (html != null && html.length <= MAX_TEXT_CHARS - text.length) {
            ClipData.newHtmlText(null, text, html)
        } else {
            ClipData.newPlainText(null, text)
        }
    }
    return Selection(result, image)
}
