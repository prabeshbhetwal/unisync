package org.unisync.android.ui.state

import android.content.Context
import android.content.Intent
import android.net.Uri
import androidx.compose.ui.graphics.Color
import org.unisync.android.clipboard.writeTextClip
import org.unisync.android.nativebridge.PasteItem
import java.text.SimpleDateFormat
import java.util.Calendar
import java.util.Date
import java.util.Locale
import kotlin.math.abs
import kotlin.math.roundToInt

/** The 7 clip content types of DESIGN.md §7 (Html and Rtf share the Rich card). */
enum class ClipKind(val label: String) {
    TEXT("Text"),
    CODE("Code"),
    URL("Link"),
    RICH("Rich text"),
    IMAGE("Image"),
    FILE("File"),
    COLOR("Color")
}

/** Feed filter chips: `All · Pinned · Text · Links · Code · Images · Files · Colors`. */
enum class ClipFilter(val label: String) {
    ALL("All"),
    PINNED("Pinned"),
    TEXT("Text"),
    LINKS("Links"),
    CODE("Code"),
    IMAGES("Images"),
    FILES("Files"),
    COLORS("Colors");

    fun matches(item: PasteItem): Boolean {
        val kind = item.kind()
        return when (this) {
            ALL -> true
            PINNED -> item.isPinned
            TEXT -> kind == ClipKind.TEXT || kind == ClipKind.RICH
            LINKS -> kind == ClipKind.URL
            CODE -> kind == ClipKind.CODE
            IMAGES -> kind == ClipKind.IMAGE
            FILES -> kind == ClipKind.FILE
            COLORS -> kind == ClipKind.COLOR
        }
    }
}

private val URL_REGEX = Regex("^(https?|ftp)://\\S+$", RegexOption.IGNORE_CASE)
private val HEX_COLOR_REGEX = Regex("^#([0-9a-fA-F]{3}|[0-9a-fA-F]{4}|[0-9a-fA-F]{6}|[0-9a-fA-F]{8})$")
private val RGB_COLOR_REGEX = Regex(
    "^rgba?\\(\\s*(\\d{1,3})[\\s,]+(\\d{1,3})[\\s,]+(\\d{1,3})(?:[\\s,/]+([0-9.]+%?))?\\s*\\)$",
    RegexOption.IGNORE_CASE
)

/** A parsed CSS color clip: [color] to paint, plus [hex], [rgb], [hsl], and [alpha] readouts. */
data class ParsedColor(
    val color: Color,
    val hex: String,
    val rgb: String,
    val hsl: String,
    val alpha: String
)

private fun formatHsl(r: Int, g: Int, b: Int, a: Int): String {
    val rf = r / 255f
    val gf = g / 255f
    val bf = b / 255f
    val max = maxOf(rf, gf, bf)
    val min = minOf(rf, gf, bf)
    val d = max - min
    val l = (max + min) / 2f
    val s = if (d == 0f) 0f else d / (1f - abs(2f * l - 1f))
    val hDeg = when {
        d == 0f -> 0f
        max == rf -> 60f * (((gf - bf) / d) % 6f)
        max == gf -> 60f * (((bf - rf) / d) + 2f)
        else -> 60f * (((rf - gf) / d) + 4f)
    }.let { if (it < 0f) it + 360f else it }
    val hInt = hDeg.roundToInt() % 360
    val sPct = (s * 100f).roundToInt()
    val lPct = (l * 100f).roundToInt()
    return if (a >= 255) {
        "hsl($hInt $sPct% $lPct%)"
    } else {
        "hsl($hInt $sPct% $lPct% / ${"%.2f".format(Locale.ROOT, a / 255f)})"
    }
}

private fun formatAlpha(a: Int): String {
    val pct = ((a / 255f) * 100f).roundToInt()
    return "$pct% (${"%.2f".format(Locale.ROOT, a / 255f)})"
}

fun parseColorClip(raw: String): ParsedColor? {
    val text = raw.trim()
    HEX_COLOR_REGEX.matchEntire(text)?.let { m ->
        var h = m.groupValues[1]
        if (h.length == 3 || h.length == 4) {
            h = h.map { "$it$it" }.joinToString("")
        }
        val r = h.substring(0, 2).toInt(16)
        val g = h.substring(2, 4).toInt(16)
        val b = h.substring(4, 6).toInt(16)
        val a = if (h.length == 8) h.substring(6, 8).toInt(16) else 255
        return ParsedColor(
            color = Color(r, g, b, a),
            hex = "#" + h.uppercase(Locale.ROOT),
            rgb = if (a == 255) "rgb($r $g $b)" else "rgb($r $g $b / ${"%.2f".format(Locale.ROOT, a / 255f)})",
            hsl = formatHsl(r, g, b, a),
            alpha = formatAlpha(a)
        )
    }
    RGB_COLOR_REGEX.matchEntire(text)?.let { m ->
        val r = m.groupValues[1].toInt().coerceIn(0, 255)
        val g = m.groupValues[2].toInt().coerceIn(0, 255)
        val b = m.groupValues[3].toInt().coerceIn(0, 255)
        val alphaRaw = m.groupValues.getOrNull(4).orEmpty().trim()
        val a = when {
            alphaRaw.isEmpty() -> 255
            alphaRaw.endsWith("%") -> {
                val pct = alphaRaw.dropLast(1).toFloatOrNull()?.coerceIn(0f, 100f) ?: 100f
                ((pct / 100f) * 255f).roundToInt().coerceIn(0, 255)
            }
            else -> {
                val f = alphaRaw.toFloatOrNull()?.coerceIn(0f, 1f) ?: 1f
                (f * 255f).roundToInt().coerceIn(0, 255)
            }
        }
        val hex = if (a == 255) {
            "#%02X%02X%02X".format(Locale.ROOT, r, g, b)
        } else {
            "#%02X%02X%02X%02X".format(Locale.ROOT, r, g, b, a)
        }
        val rgb = if (a == 255) "rgb($r $g $b)" else "rgb($r $g $b / ${"%.2f".format(Locale.ROOT, a / 255f)})"
        return ParsedColor(
            color = Color(r, g, b, a),
            hex = hex,
            rgb = rgb,
            hsl = formatHsl(r, g, b, a),
            alpha = formatAlpha(a)
        )
    }
    return null
}

/** Classifies a synced item into one of the 7 card types. */
fun PasteItem.kind(): ClipKind {
    val type = primaryType.lowercase(Locale.ROOT)
    return when {
        type.contains("image") -> ClipKind.IMAGE
        type.contains("file") || type.contains("folder") -> ClipKind.FILE
        type.contains("color") -> ClipKind.COLOR
        type.contains("html") || type.contains("rtf") || type.contains("rich") -> ClipKind.RICH
        isCodeSnippet -> ClipKind.CODE
        type.contains("url") || type.contains("link") -> ClipKind.URL
        URL_REGEX.matches(previewText.trim()) -> ClipKind.URL
        parseColorClip(previewText) != null -> ClipKind.COLOR
        else -> ClipKind.TEXT
    }
}

/** What to show as the textual body of a card. */
fun PasteItem.displayText(): String =
    previewText.ifBlank { fileName ?: "(binary item)" }

/** Registrable-ish domain of a URL (`www.` stripped), or the raw text. */
fun urlDomain(url: String): String {
    val host = runCatching { Uri.parse(url.trim()).host }.getOrNull()
    return (host ?: url.trim()).removePrefix("www.")
}

/** `github.com/prabesh…/DESIGN.md` — keeps head and tail, elides the middle. */
fun middleTruncate(text: String, max: Int): String {
    if (text.length <= max || max < 8) return text
    val keepEnd = (max - 1) / 3
    val keepStart = max - 1 - keepEnd
    return text.take(keepStart) + "…" + text.takeLast(keepEnd)
}

fun formatBytes(bytes: Long): String {
    if (bytes < 1024) return "$bytes B"
    val units = arrayOf("KB", "MB", "GB", "TB")
    var value = bytes.toDouble()
    var idx = -1
    while (value >= 1024 && idx < units.size - 1) {
        value /= 1024
        idx++
    }
    return String.format(Locale.ROOT, "%.1f %s", value, units[idx])
}

fun textStats(text: String): String {
    val chars = text.length
    val words = text.trim().split(Regex("\\s+")).count { it.isNotEmpty() }
    val lines = if (text.isEmpty()) 0 else text.lines().size
    return String.format(Locale.ROOT, "%,d chars · %,d words · %,d lines", chars, words, lines)
}

/** `now`, `2m`, `3h`, `4d`, `Mar 5` — tabular, compact. */
fun relativeTime(thenMs: Long, nowMs: Long = System.currentTimeMillis()): String {
    val diff = (nowMs - thenMs).coerceAtLeast(0L)
    val sec = diff / 1000
    return when {
        sec < 45 -> "now"
        sec < 3600 -> "${(sec / 60).coerceAtLeast(1)}m"
        sec < 86_400 -> "${sec / 3600}h"
        sec < 7 * 86_400 -> "${sec / 86_400}d"
        else -> SimpleDateFormat("MMM d", Locale.getDefault()).format(Date(thenMs))
    }
}

/** Long-form time for accessibility labels / detail sheet. */
fun absoluteTime(thenMs: Long): String =
    SimpleDateFormat("MMM d, yyyy · HH:mm", Locale.getDefault()).format(Date(thenMs))

fun isToday(thenMs: Long, nowMs: Long = System.currentTimeMillis()): Boolean {
    val a = Calendar.getInstance().apply { timeInMillis = thenMs }
    val b = Calendar.getInstance().apply { timeInMillis = nowMs }
    return a.get(Calendar.YEAR) == b.get(Calendar.YEAR) &&
        a.get(Calendar.DAY_OF_YEAR) == b.get(Calendar.DAY_OF_YEAR)
}

/** Promotes a re-copied clip into canonical history order (`isPinned DESC, updatedMs DESC`) without duplicates. */
fun promotePasteItemInList(items: List<PasteItem>, promoted: PasteItem): List<PasteItem> {
    val updated = buildList(items.size + 1) {
        add(promoted)
        items.forEach { if (it.id != promoted.id) add(it) }
    }
    return updated.sortedWith(
        compareByDescending<PasteItem> { it.isPinned }
            .thenByDescending { it.updatedMs }
    )
}

/** Copies local UI values without capturing them back into the circle. */
fun copyPlainText(context: Context, label: String, text: String) {
    context.writeTextClip(label, text, sensitive = label == "UniSync PIN" || label == "UniSync pairing link")
}

fun shareText(context: Context, text: String) {
    val send = Intent(Intent.ACTION_SEND).apply {
        type = "text/plain"
        putExtra(Intent.EXTRA_TEXT, text)
    }
    val chooser = Intent.createChooser(send, "Share clip").apply {
        addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
    }
    context.startActivity(chooser)
}

fun openUrl(context: Context, url: String) {
    val intent = Intent(Intent.ACTION_VIEW, Uri.parse(url.trim())).apply {
        addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
    }
    runCatching { context.startActivity(intent) }
}
