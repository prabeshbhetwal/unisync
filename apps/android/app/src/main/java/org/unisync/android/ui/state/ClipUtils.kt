package org.unisync.android.ui.state

import android.content.Context
import android.content.Intent
import android.net.Uri
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
import org.json.JSONArray
import org.json.JSONObject
import org.json.JSONTokener
import org.unisync.android.clipboard.writeTextClip
import org.unisync.android.nativebridge.DeliveryReceiptState
import org.unisync.android.nativebridge.DetectedEntity
import org.unisync.android.nativebridge.DetectedEntityKind
import org.unisync.android.nativebridge.PasteItem
import org.unisync.android.nativebridge.PeerDeliveryEntry
import org.unisync.android.nativebridge.PeerDeliveryStatus
import org.unisync.android.nativebridge.PeerInfo
import org.unisync.android.nativebridge.SmartLens
import org.unisync.android.nativebridge.UNLIMITED_ATTACHMENT_BYTES
import java.nio.charset.StandardCharsets
import java.text.SimpleDateFormat
import java.util.Base64
import java.util.Calendar
import java.util.Date
import java.util.Locale
import kotlin.math.abs
import kotlin.math.atan2
import kotlin.math.cbrt
import kotlin.math.pow
import kotlin.math.roundToInt
import kotlin.math.sqrt

/** Card presentation kind for UniSync clipboard items. */
enum class ClipKind(val label: String) {
    OTP("Code"),
    TEXT("Text"),
    CODE("Code"),
    URL("Link"),
    RICH("Rich text"),
    IMAGE("Image"),
    FILE("File"),
    COLOR("Color")
}

/**
 * Intent-driven UniSync Smart Views replacing static format chips:
 * `All · Pinned · Codes · Notes & Docs · Web & Contacts · Dev & Design · Media · Files`.
 */
enum class ClipFilter(val label: String, val smartLens: SmartLens? = null) {
    ALL("All"),
    PINNED("Pinned"),
    CODES("Codes", SmartLens.CODES),
    NOTES("Notes & Docs", SmartLens.NOTES),
    WEB_CONTACTS("Web & Contacts", SmartLens.WEB_CONTACTS),
    DEV_DESIGN("Dev & Design", SmartLens.DEV_DESIGN),
    MEDIA("Media", SmartLens.MEDIA),
    FILES("Files", SmartLens.FILES),
    TEXT("Text"),
    LINKS("Links"),
    IMAGES("Images"),
    CODE("Code"),
    COLORS("Colors");

    companion object {
        val contentFilters = listOf(ALL, CODES, TEXT, LINKS, IMAGES, FILES, CODE, COLORS)
    }

    fun matches(item: PasteItem): Boolean = when (this) {
        ALL -> true
        PINNED -> item.isPinned
        TEXT -> item.kind() in setOf(ClipKind.TEXT, ClipKind.RICH)
        LINKS -> item.kind() == ClipKind.URL
        IMAGES -> item.kind() == ClipKind.IMAGE
        CODE -> item.kind() == ClipKind.CODE
        COLORS -> item.kind() == ClipKind.COLOR
        else -> item.effectiveSmartLens() == smartLens
    }
}

private val URL_REGEX = Regex("^(https?|ftp)://\\S+$", RegexOption.IGNORE_CASE)
private val HEX_COLOR_REGEX = Regex("^#([0-9a-fA-F]{3}|[0-9a-fA-F]{4}|[0-9a-fA-F]{6}|[0-9a-fA-F]{8})$")
private val RGB_COLOR_REGEX = Regex(
    "^rgba?\\(\\s*(\\d{1,3})[\\s,]+(\\d{1,3})[\\s,]+(\\d{1,3})(?:[\\s,/]+([0-9.]+%?))?\\s*\\)$",
    RegexOption.IGNORE_CASE
)

/** A parsed CSS color clip: [color] to paint, plus [hex], [rgb], [hsl], [oklch], and [alpha] readouts. */
data class ParsedColor(
    val color: Color,
    val hex: String,
    val rgb: String,
    val hsl: String,
    val oklch: String,
    val alpha: String
)

private fun srgbChannelToLinear(c: Int): Double {
    val v = c.toDouble() / 255.0
    return if (v <= 0.04045) v / 12.92 else ((v + 0.055) / 1.055).pow(2.4)
}

private fun formatOklch(r: Int, g: Int, b: Int, a: Int): String {
    val lr = srgbChannelToLinear(r)
    val lg = srgbChannelToLinear(g)
    val lb = srgbChannelToLinear(b)
    val l = 0.4122214708 * lr + 0.5363325363 * lg + 0.0514459929 * lb
    val m = 0.2119034982 * lr + 0.6806995451 * lg + 0.1073969566 * lb
    val s = 0.0883024619 * lr + 0.2817188376 * lg + 0.6299787005 * lb
    val lCbrt = cbrt(l)
    val mCbrt = cbrt(m)
    val sCbrt = cbrt(s)
    val okL = (0.2104542553 * lCbrt + 0.7936177850 * mCbrt - 0.0040720468 * sCbrt).coerceIn(0.0, 1.0)
    val okA = 1.9779984951 * lCbrt - 2.4285922050 * mCbrt + 0.4505937099 * sCbrt
    val okB = 0.0259040371 * lCbrt + 0.7827717662 * mCbrt - 0.8086757660 * sCbrt
    val chroma = sqrt(okA * okA + okB * okB)
    var hue = Math.toDegrees(atan2(okB, okA))
    if (hue < 0.0) hue += 360.0
    if (chroma < 1e-4) hue = 0.0
    return if (a >= 255) {
        String.format(Locale.ROOT, "oklch(%.1f%% %.3f %.1f)", okL * 100.0, chroma, hue)
    } else {
        String.format(Locale.ROOT, "oklch(%.1f%% %.3f %.1f / %.0f%%)", okL * 100.0, chroma, hue, (a / 255.0) * 100.0)
    }
}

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
            oklch = formatOklch(r, g, b, a),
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
            oklch = formatOklch(r, g, b, a),
            alpha = formatAlpha(a)
        )
    }
    return null
}

/** Classifies a synced item into its presentation card kind. */
fun PasteItem.kind(): ClipKind {
    if (otpInfo != null) return ClipKind.OTP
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

/** Resolves the item's UniSync Smart Lens, preferring Rust's server/core classification with local fallback. */
fun PasteItem.effectiveSmartLens(): SmartLens {
    if (smartLens != null) return smartLens
    if (otpInfo != null) return SmartLens.CODES
    return when (kind()) {
        ClipKind.OTP -> SmartLens.CODES
        ClipKind.IMAGE -> SmartLens.MEDIA
        ClipKind.FILE -> SmartLens.FILES
        ClipKind.COLOR, ClipKind.CODE -> SmartLens.DEV_DESIGN
        ClipKind.URL -> SmartLens.WEB_CONTACTS
        ClipKind.TEXT, ClipKind.RICH -> when {
            detectedEntities.any {
                it.kind == DetectedEntityKind.JSON ||
                    it.kind == DetectedEntityKind.JWT ||
                    it.kind == DetectedEntityKind.UUID ||
                    it.kind == DetectedEntityKind.COLOR
            } -> SmartLens.DEV_DESIGN
            detectedEntities.any {
                it.kind == DetectedEntityKind.URL ||
                    it.kind == DetectedEntityKind.EMAIL ||
                    it.kind == DetectedEntityKind.PHONE ||
                    it.kind == DetectedEntityKind.TRACKING_NUMBER
            } -> SmartLens.WEB_CONTACTS
            else -> SmartLens.NOTES
        }
    }
}

/** Formats an OTP code with visual grouping (`"482910"` -> `"482 910"`). */
fun formatOtpCode(code: String): String {
    val trimmed = code.trim()
    return when {
        trimmed.length == 6 && trimmed.all { it.isDigit() } ->
            "${trimmed.substring(0, 3)} ${trimmed.substring(3)}"
        trimmed.length == 8 && trimmed.all { it.isDigit() } ->
            "${trimmed.substring(0, 4)} ${trimmed.substring(4)}"
        else -> trimmed
    }
}

/** Masks an OTP code while preserving visual group structure (`"482910"` -> `"••• •••"`). */
fun maskOtpCode(code: String): String {
    val formatted = formatOtpCode(code)
    return buildString(formatted.length) {
        for (ch in formatted) {
            append(if (ch == ' ' || ch == '-') ch else '•')
        }
    }
}

/** Remaining whole seconds until [expiresAtMs], or `null` if no expiry is set. */
fun otpRemainingSeconds(expiresAtMs: Long?, nowMs: Long = System.currentTimeMillis()): Long? {
    val expiry = expiresAtMs ?: return null
    return ((expiry - nowMs) / 1000L).coerceAtLeast(0L)
}

/** Formats remaining OTP lifetime as `m:ss`, or `"Expired"`. */
fun formatOtpCountdown(expiresAtMs: Long?, nowMs: Long = System.currentTimeMillis()): String {
    val secs = otpRemainingSeconds(expiresAtMs, nowMs) ?: return "Active"
    if (secs <= 0L) return "Expired"
    val mins = secs / 60L
    val rem = secs % 60L
    return "$mins:${rem.toString().padStart(2, '0')}"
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

/** Merge a re-copied clip without letting newer metadata reorder older copies. */
fun promotePasteItemInList(items: List<PasteItem>, promoted: PasteItem): List<PasteItem> {
    val updated = buildList(items.size + 1) {
        add(promoted)
        items.forEach { if (it.id != promoted.id) add(it) }
    }
    return updated.sortedWith(
        compareByDescending<PasteItem> { it.isPinned }
            .thenByDescending { it.copiedMs }
            .thenByDescending { it.copiedLogical }
            .thenByDescending { it.id }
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

fun openEntityAction(context: Context, entity: DetectedEntity): Boolean {
    val actionUrl = entity.actionUrl?.trim()?.takeIf { it.isNotEmpty() } ?: return false
    val intent = Intent(Intent.ACTION_VIEW, Uri.parse(actionUrl)).apply {
        addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
    }
    return runCatching {
        context.startActivity(intent)
        true
    }.getOrDefault(false)
}

/**
 * Computes the circular delivery receipt state from real QUIC `acked_peer_ids`, paired Circle
 * peers, and whether the attachment payload is cached locally (`blobCachedLocally`).
 */
fun computeDeliveryReceiptState(
    item: PasteItem,
    peers: List<PeerInfo>,
    thisDeviceId: String? = null,
    blobCachedLocally: Boolean = item.blobCached
): DeliveryReceiptState {
    if (item.isAttachment && !blobCachedLocally) {
        return DeliveryReceiptState.SizeLimit
    }
    val remotePeers = peers
        .distinctBy { it.deviceId }
        .filter { !it.isSelf && it.deviceId != thisDeviceId && it.deviceId !in item.gatedPeerIds }
    if (remotePeers.isEmpty()) {
        return DeliveryReceiptState.Local
    }
    val ackSet = item.ackedPeerIds.toSet()
    val confirmedRemote = remotePeers.count { peer ->
        peer.deviceId in ackSet
    }
    val totalCircle = remotePeers.size + 1
    return when {
        confirmedRemote == 0 -> DeliveryReceiptState.Local
        confirmedRemote >= remotePeers.size -> DeliveryReceiptState.AllDevices(total = totalCircle)
        else -> DeliveryReceiptState.Online(acked = confirmedRemote + 1, total = totalCircle)
    }
}

/**
 * Builds the per-device breakdown shown inside the Delivery Receipts `ModalBottomSheet`.
 */
fun buildPeerDeliveryBreakdown(
    item: PasteItem,
    peers: List<PeerInfo>,
    thisDeviceId: String? = null,
    blobCachedLocally: Boolean = item.blobCached
): List<PeerDeliveryEntry> {
    val ackSet = item.ackedPeerIds.toSet()
    val uniquePeers = peers.distinctBy { it.deviceId }
    val hasSelf = uniquePeers.any { it.isSelf || (thisDeviceId != null && it.deviceId == thisDeviceId) }
    val allPeers = buildList {
        if (!hasSelf) {
            val localId = thisDeviceId ?: "local-self"
            add(
                PeerInfo(
                    deviceId = localId,
                    deviceName = if (item.originDeviceId == localId && item.originDeviceName.isNotBlank()) {
                        item.originDeviceName
                    } else {
                        "This phone"
                    },
                    platform = "Android",
                    isSelf = true,
                    connected = true,
                    transportTier = "Lan"
                )
            )
        }
        addAll(uniquePeers)
    }
    val ordered = allPeers.sortedWith(
        compareByDescending<PeerInfo> { it.deviceId == item.originDeviceId }
            .thenByDescending { it.isSelf || (thisDeviceId != null && it.deviceId == thisDeviceId) }
            .thenByDescending { it.connected }
            .thenBy { it.deviceName.lowercase(Locale.ROOT) }
    )
    return ordered.map { peer ->
        val isSelfPeer = peer.isSelf || (thisDeviceId != null && peer.deviceId == thisDeviceId)
        val status = when {
            isSelfPeer && peer.deviceId == item.originDeviceId -> PeerDeliveryStatus.ORIGIN
            isSelfPeer -> if (item.isAttachment && !blobCachedLocally) {
                PeerDeliveryStatus.ON_DEMAND
            } else {
                PeerDeliveryStatus.CACHED
            }
            peer.deviceId in item.gatedPeerIds -> PeerDeliveryStatus.GATED
            peer.deviceId in ackSet && item.isAttachment -> PeerDeliveryStatus.METADATA
            peer.deviceId in ackSet -> PeerDeliveryStatus.CONFIRMED
            peer.connected -> PeerDeliveryStatus.ONLINE_UNCONFIRMED
            else -> PeerDeliveryStatus.OFFLINE_UNCONFIRMED
        }
        PeerDeliveryEntry(
            deviceId = peer.deviceId,
            deviceName = peer.deviceName.ifBlank { if (isSelfPeer) "This phone" else "Paired device" },
            platform = peer.platform,
            isSelf = isSelfPeer,
            connected = peer.connected || isSelfPeer,
            status = status
        )
    }
}

private val TRACKING_EXACT_PARAMS = setOf(
    "fbclid", "gclid", "dclid", "msclkid", "mc_cid", "mc_eid",
    "igshid", "si", "_hsenc", "_hsmi", "ref_src", "ref_url", "yclid", "wickedid"
)

private fun isTrackingParamName(rawKey: String): Boolean {
    val key = rawKey.lowercase(Locale.ROOT)
    return key.startsWith("utm_") || key in TRACKING_EXACT_PARAMS
}

/**
 * Strips common tracking query parameters (`?utm_*`, `fbclid`, `gclid`, `msclkid`, etc.)
 * while preserving meaningful parameters, path, and `#fragment`.
 */
fun cleanTrackingUrl(rawUrl: String): String {
    val trimmed = rawUrl.trim()
    val queryIdx = trimmed.indexOf('?')
    if (queryIdx < 0) return trimmed
    val hashIdx = trimmed.indexOf('#', startIndex = queryIdx)
    val base = trimmed.substring(0, queryIdx)
    val query = if (hashIdx >= 0) trimmed.substring(queryIdx + 1, hashIdx) else trimmed.substring(queryIdx + 1)
    val fragment = if (hashIdx >= 0) trimmed.substring(hashIdx) else ""
    if (query.isEmpty()) return base + fragment
    val kept = query.split('&').filter { pair ->
        if (pair.isEmpty()) return@filter false
        val eqIdx = pair.indexOf('=')
        val key = if (eqIdx >= 0) pair.substring(0, eqIdx) else pair
        !isTrackingParamName(key)
    }
    return if (kept.isEmpty()) base + fragment else "$base?${kept.joinToString("&")}$fragment"
}

fun hasTrackingParams(rawUrl: String): Boolean = cleanTrackingUrl(rawUrl) != rawUrl.trim()

/** Computes WCAG contrast ratio of [a] against [b]. */
fun wcagContrastRatio(a: Color, b: Color): Double {
    val la = a.luminance().toDouble() + 0.05
    val lb = b.luminance().toDouble() + 0.05
    return if (la > lb) la / lb else lb / la
}

/** Compact WCAG AA/AAA readout for inline and detail color cards. */
fun colorContrastSummary(color: Color): String {
    val onWhite = wcagContrastRatio(color, Color.White)
    val onBlack = wcagContrastRatio(color, Color.Black)
    val wBadge = when {
        onWhite >= 7.0 -> "AAA ✓"
        onWhite >= 4.5 -> "AA ✓"
        else -> "—"
    }
    val bBadge = when {
        onBlack >= 7.0 -> "AAA ✓"
        onBlack >= 4.5 -> "AA ✓"
        else -> "—"
    }
    return "vs white ${String.format(Locale.ROOT, "%.1f", onWhite)}:1 $wBadge · vs black ${String.format(Locale.ROOT, "%.1f", onBlack)}:1 $bBadge"
}

/** Local zero-network JWT claims preview for inline card expansion. */
data class LocalJwtSummary(
    val alg: String?,
    val iss: String?,
    val sub: String?,
    val expEpochSec: Long?,
    val isExpired: Boolean?,
    val payloadPretty: String
)

private val JWT_REGEX = Regex("^[A-Za-z0-9_-]{8,}\\.[A-Za-z0-9_-]{8,}\\.[A-Za-z0-9_-]*$")

private fun decodeBase64UrlUtf8(segment: String): String? = runCatching {
    val padded = when (segment.length % 4) {
        2 -> "$segment=="
        3 -> "$segment="
        else -> segment
    }
    String(Base64.getUrlDecoder().decode(padded), StandardCharsets.UTF_8)
}.getOrNull()

fun decodeJwtLocally(raw: String, nowMs: Long = System.currentTimeMillis()): LocalJwtSummary? {
    val token = raw.trim()
    if (!JWT_REGEX.matches(token)) return null
    val parts = token.split('.')
    if (parts.size != 3) return null
    val headerJson = decodeBase64UrlUtf8(parts[0])?.let { runCatching { JSONObject(it) }.getOrNull() } ?: return null
    val payloadJson = decodeBase64UrlUtf8(parts[1])?.let { runCatching { JSONObject(it) }.getOrNull() } ?: return null
    val expSec = if (payloadJson.has("exp") && !payloadJson.isNull("exp")) payloadJson.optLong("exp", -1L).takeIf { it > 0L } else null
    val expired = expSec?.let { it * 1000L <= nowMs }
    return LocalJwtSummary(
        alg = headerJson.optString("alg").takeIf { it.isNotBlank() && it != "null" },
        iss = payloadJson.optString("iss").takeIf { it.isNotBlank() && it != "null" },
        sub = payloadJson.optString("sub").takeIf { it.isNotBlank() && it != "null" },
        expEpochSec = expSec,
        isExpired = expired,
        payloadPretty = runCatching { payloadJson.toString(2) }.getOrElse { payloadJson.toString() }
    )
}

/** Local JSON summary for inline Dev & Design inspection. */
data class JsonSummary(
    val kind: String,
    val count: Int,
    val previewKeys: List<String>,
    val pretty: String
)

fun summarizeJsonLocally(raw: String): JsonSummary? {
    val trimmed = raw.trim()
    if (trimmed.length < 2) return null
    if (!((trimmed.startsWith('{') && trimmed.endsWith('}')) || (trimmed.startsWith('[') && trimmed.endsWith(']')))) {
        return null
    }
    val parsed = runCatching { JSONTokener(trimmed).nextValue() }.getOrNull() ?: return null
    return when (parsed) {
        is JSONObject -> {
            val keys = buildList {
                val iter = parsed.keys()
                while (iter.hasNext()) add(iter.next())
            }
            JsonSummary(
                kind = "JSON Object",
                count = keys.size,
                previewKeys = keys.take(5),
                pretty = runCatching { parsed.toString(2) }.getOrElse { trimmed }
            )
        }
        is JSONArray -> JsonSummary(
            kind = "JSON Array",
            count = parsed.length(),
            previewKeys = emptyList(),
            pretty = runCatching { parsed.toString(2) }.getOrElse { trimmed }
        )
        else -> null
    }
}

private const val BYTES_PER_MIB = 1_048_576L

/** Says that the button changes the rule for every clip on this phone, not just this one. */
fun raiseDownloadLimitLabel(itemSizeBytes: Long): String =
    "Always download files up to ${(nextDownloadLimitBytes(itemSizeBytes) / BYTES_PER_MIB).coerceAtLeast(1L)} MB"

/** Picks the next clean auto-sync size limit tier (in bytes) above [itemSizeBytes]. */
fun nextDownloadLimitBytes(itemSizeBytes: Long): Long {
    val tiersMiB = longArrayOf(25L, 50L, 100L, 250L, 500L)
    val needed = itemSizeBytes.coerceAtLeast(BYTES_PER_MIB)
    for (tier in tiersMiB) {
        val bytes = tier * BYTES_PER_MIB
        if (bytes >= needed) return bytes
    }
    val maxLimit = UNLIMITED_ATTACHMENT_BYTES - 1
    if (needed >= maxLimit) return maxLimit
    val mib = ((needed + BYTES_PER_MIB - 1) / BYTES_PER_MIB)
    val rounded = ((mib + 49L) / 50L) * 50L
    return minOf(rounded * BYTES_PER_MIB, maxLimit)
}
