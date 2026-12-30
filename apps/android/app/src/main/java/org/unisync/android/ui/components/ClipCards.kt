package org.unisync.android.ui.components

import android.animation.ValueAnimator
import androidx.compose.animation.animateContentSize
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.customActions
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import org.unisync.android.nativebridge.DeliveryReceiptState
import org.unisync.android.nativebridge.DetectedEntity
import org.unisync.android.nativebridge.DetectedEntityKind
import org.unisync.android.nativebridge.PasteItem
import org.unisync.android.ui.state.AttachmentRequest
import org.unisync.android.ui.state.ClipKind
import org.unisync.android.ui.state.ParsedColor
import org.unisync.android.ui.state.cleanTrackingUrl
import org.unisync.android.ui.state.colorContrastSummary
import org.unisync.android.ui.state.decodeJwtLocally
import org.unisync.android.ui.state.displayText
import org.unisync.android.ui.state.formatBytes
import org.unisync.android.ui.state.hasTrackingParams
import org.unisync.android.ui.state.hasImagePreview
import org.unisync.android.ui.state.kind
import org.unisync.android.ui.state.middleTruncate
import org.unisync.android.ui.state.parseColorClip
import org.unisync.android.ui.state.raiseDownloadLimitLabel
import org.unisync.android.ui.state.relativeTime
import org.unisync.android.ui.state.rememberClipImagePreview
import org.unisync.android.ui.state.rememberImageFiles
import org.unisync.android.ui.state.summarizeJsonLocally
import org.unisync.android.ui.state.textStats
import org.unisync.android.ui.state.urlDomain
import org.unisync.android.ui.theme.UniSyncCaption
import org.unisync.android.ui.theme.UniSyncCode
import org.unisync.android.ui.theme.UniSyncTheme
import java.util.Locale

@Composable
fun kindIcon(kind: ClipKind): ImageVector = when (kind) {
    ClipKind.OTP -> UniSyncIcons.OtpKey
    ClipKind.TEXT -> UniSyncIcons.TypeText
    ClipKind.CODE -> UniSyncIcons.TypeCode
    ClipKind.URL -> UniSyncIcons.TypeUrl
    ClipKind.RICH -> UniSyncIcons.TypeRich
    ClipKind.IMAGE -> UniSyncIcons.TypeImage
    ClipKind.FILE -> UniSyncIcons.TypeFile
    ClipKind.COLOR -> UniSyncIcons.TypeColor
}

/** Content-type glyph tints (icons only) — DESIGN.md §3.5. */
@Composable
fun kindTint(kind: ClipKind): Color {
    val t = UniSyncTheme.colors.contentType
    return when (kind) {
        ClipKind.OTP -> UniSyncTheme.colors.accent.fg
        ClipKind.TEXT -> t.text
        ClipKind.CODE -> t.code
        ClipKind.URL -> t.url
        ClipKind.RICH -> t.html
        ClipKind.IMAGE -> t.image
        ClipKind.FILE -> t.file
        ClipKind.COLOR -> t.color
    }
}

/** Live color swatch with a checkerboard under any alpha, 1 dp `border.default` ring. */
@Composable
fun ColorSwatch(color: Color, modifier: Modifier = Modifier, size: Dp = 28.dp) {
    val c = UniSyncTheme.colors
    val shape = RoundedCornerShape(8.dp)
    val light = c.surface.overlay
    val dark = c.surface.raised
    Box(
        modifier = modifier
            .size(size)
            .clip(shape)
            .border(1.dp, c.border.default, shape)
    ) {
        Canvas(Modifier.size(size)) {
            val cell = this.size.width / 4f
            for (row in 0 until 4) {
                for (col in 0 until 4) {
                    drawRect(
                        color = if ((row + col) % 2 == 0) light else dark,
                        topLeft = Offset(col * cell, row * cell),
                        size = Size(cell, cell)
                    )
                }
            }
        }
        Box(Modifier.size(size).background(color))
    }
}

@Composable
private fun CardBody(item: PasteItem, kind: ClipKind, descriptionLabel: String, selectionMode: Boolean, onOpenLink: () -> Unit, onImage: (Int) -> Unit) {
    val c = UniSyncTheme.colors
    val text = item.displayText()
    when (kind) {
        ClipKind.CODE -> {
            val highlighted = remember(text, c.isDark) { highlightCode(text.take(600), c.code) }
            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .semantics(mergeDescendants = true) { contentDescription = descriptionLabel }
                    .clip(RoundedCornerShape(8.dp))
                    .background(c.code.bg)
                    .padding(horizontal = 10.dp, vertical = 8.dp)
            ) {
                Text(
                    text = highlighted,
                    style = UniSyncCode,
                    maxLines = 4,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.padding(end = 56.dp)
                )
                UniSyncPill(
                    text = item.codeLanguage?.lowercase(Locale.ROOT) ?: "code",
                    uppercase = false,
                    modifier = Modifier.align(Alignment.TopEnd)
                )
            }
        }

        ClipKind.URL -> {
            val url = text.trim()
            // Keep the Open link icon button OUTSIDE mergeDescendants so TalkBack can focus & activate it directly.
            Row(verticalAlignment = Alignment.CenterVertically) {
                Column(
                    modifier = Modifier
                        .weight(1f)
                        .semantics(mergeDescendants = true) { contentDescription = descriptionLabel },
                    verticalArrangement = Arrangement.spacedBy(2.dp)
                ) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp)
                    ) {
                        Icon(
                            UniSyncIcons.TypeUrl,
                            contentDescription = null,
                            tint = c.contentType.url,
                            modifier = Modifier.size(16.dp)
                        )
                        Text(
                            text = urlDomain(url),
                            style = MaterialTheme.typography.labelLarge,
                            color = c.text.primary,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis
                        )
                    }
                    Text(
                        text = middleTruncate(url, 56),
                        style = MaterialTheme.typography.bodySmall,
                        color = c.text.secondary,
                        maxLines = 1
                    )
                    if (!item.urlTitle.isNullOrBlank()) {
                        Text(
                            text = item.urlTitle,
                            style = MaterialTheme.typography.bodyMedium,
                            color = c.text.primary,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis
                        )
                    }
                }
                if (!selectionMode) UniSyncIconButton(
                    icon = UniSyncIcons.Open,
                    contentDescription = "Open link in browser",
                    onClick = onOpenLink,
                    tint = c.accent.fg
                )
            }
        }

        ClipKind.IMAGE -> {
            val preview = rememberClipImagePreview(item)
            val shape = RoundedCornerShape(8.dp)
            Column(
                modifier = Modifier.semantics(mergeDescendants = true) { contentDescription = descriptionLabel },
                verticalArrangement = Arrangement.spacedBy(6.dp)
            ) {
                Box(
                    modifier = Modifier
                        .fillMaxWidth()
                        .height(140.dp)
                        .clip(shape)
                        .background(c.surface.overlay)
                        .border(1.dp, if (c.isDark) c.highlight else c.border.subtle, shape),
                    contentAlignment = Alignment.Center
                ) {
                    if (preview.bitmap != null) {
                        Image(
                            bitmap = preview.bitmap,
                            contentDescription = item.fileName ?: "Image preview",
                            contentScale = ContentScale.Fit,
                            modifier = Modifier.fillMaxSize().then(
                                if (selectionMode) Modifier else Modifier.clickable(
                                    role = Role.Button, onClickLabel = "View image"
                                ) { onImage(0) }
                            )
                        )
                        if (!selectionMode) {
                            Icon(
                                UniSyncIcons.Zoom, null, tint = Color.White,
                                modifier = Modifier.align(Alignment.TopEnd).padding(8.dp)
                                    .background(Color.Black.copy(alpha = 0.68f), CircleShape)
                                    .padding(6.dp).size(16.dp)
                            )
                        }
                        Box(
                            modifier = Modifier
                                .fillMaxSize()
                                .border(1.dp, if (c.isDark) c.highlight else c.border.subtle, shape)
                        )
                    } else if (preview.loading) {
                        CircularProgressIndicator(Modifier.size(24.dp))
                    } else {
                        Icon(
                            UniSyncIcons.TypeImage,
                            contentDescription = null,
                            tint = c.contentType.image,
                            modifier = Modifier.size(40.dp)
                        )
                    }
                }
                Text(
                    text = listOfNotNull(item.fileName, formatBytes(item.totalSizeBytes)).joinToString(" · "),
                    style = UniSyncCaption,
                    color = c.text.tertiary,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis
                )
                if (!item.ocrText.isNullOrBlank()) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(4.dp)
                    ) {
                        Icon(UniSyncIcons.Ocr, null, tint = c.text.secondary, modifier = Modifier.size(14.dp))
                        Text(
                            text = item.ocrText.replace('\n', ' '),
                            style = UniSyncCaption,
                            color = c.text.secondary,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis
                        )
                    }
                }
            }
        }

        ClipKind.FILE -> {
            Row(
                modifier = Modifier.semantics(mergeDescendants = true) { contentDescription = descriptionLabel },
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp)
            ) {
                val files = rememberImageFiles(item).files
                if (item.hasImagePreview || files.isNotEmpty()) {
                    Row(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                        repeat(files.size.coerceIn(1, 2)) { position ->
                            val source = if (files.size > 1 || (item.manifestSpilled && files.isNotEmpty())) {
                                val entry = files[position]
                                item.copy(fileName = entry.value, imageFiles = listOf(entry), thumbnailB64 = null)
                            } else item
                            val preview = rememberClipImagePreview(source)
                            Box(
                                Modifier.size(if (files.size > 1) 56.dp else 64.dp)
                                    .clip(RoundedCornerShape(8.dp)).background(c.surface.overlay)
                                    .semantics {
                                        if (!selectionMode && preview.bitmap == null) {
                                            contentDescription = source.fileName ?: "Image"
                                        }
                                    }
                                    .then(if (selectionMode) Modifier else Modifier.clickable(
                                        role = Role.Button, onClickLabel = "View image",
                                        onClick = { onImage(position) }
                                    )),
                                contentAlignment = Alignment.Center
                            ) {
                                when {
                                    preview.bitmap != null -> Image(
                                        bitmap = preview.bitmap,
                                        contentDescription = source.fileName?.let { "Image preview: $it" } ?: "Image preview",
                                        contentScale = ContentScale.Fit,
                                        modifier = Modifier.fillMaxSize()
                                    )
                                    preview.loading -> CircularProgressIndicator(Modifier.size(22.dp))
                                    else -> Icon(UniSyncIcons.TypeImage, null, tint = c.contentType.image)
                                }
                            }
                        }
                    }
                } else {
                    GlyphCircle(UniSyncIcons.TypeFile, tint = c.contentType.file)
                }
                Column(Modifier.weight(1f)) {
                    Text(
                        text = middleTruncate(item.fileName ?: text, 34),
                        style = MaterialTheme.typography.labelLarge,
                        color = c.text.primary,
                        maxLines = 1
                    )
                    Text(
                        text = formatBytes(item.totalSizeBytes),
                        style = UniSyncCaption,
                        color = c.text.tertiary
                    )
                }
            }
        }

        ClipKind.COLOR -> {
            val parsed: ParsedColor? = remember(text) { parseColorClip(text) }
            Row(
                modifier = Modifier.semantics(mergeDescendants = true) { contentDescription = descriptionLabel },
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(12.dp)
            ) {
                ColorSwatch(parsed?.color ?: Color.Transparent, size = 34.dp)
                Column(verticalArrangement = Arrangement.spacedBy(2.dp), modifier = Modifier.weight(1f)) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp)
                    ) {
                        Text(
                            text = parsed?.hex ?: text.trim(),
                            fontFamily = FontFamily.Monospace,
                            style = MaterialTheme.typography.labelLarge,
                            color = c.text.primary
                        )
                        if (parsed != null) {
                            val lum = parsed.color.luminance().toDouble()
                            val vsWhite = (1.0 + 0.05) / (lum + 0.05)
                            val vsBlack = (lum + 0.05) / 0.05
                            val bestGrade = if (maxOf(vsWhite, vsBlack) >= 7.0) "AAA" else if (maxOf(vsWhite, vsBlack) >= 4.5) "AA" else "Low"
                            UniSyncPill("WCAG $bestGrade", style = if (bestGrade == "Low") PillStyle.WARNING else PillStyle.SUCCESS, uppercase = false)
                        }
                    }
                    if (parsed != null) {
                        Text(
                            text = parsed.oklch,
                            fontFamily = FontFamily.Monospace,
                            style = UniSyncCaption,
                            color = c.text.secondary,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis
                        )
                    }
                }
            }
        }

        ClipKind.OTP, ClipKind.RICH, ClipKind.TEXT -> {
            Text(
                text = text,
                style = MaterialTheme.typography.bodyMedium,
                color = c.text.primary,
                maxLines = if (kind == ClipKind.RICH) 3 else 4,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.semantics(mergeDescendants = true) { contentDescription = descriptionLabel }
            )
        }
    }
}

private fun imageFormat(item: PasteItem): String {
    val ext = item.fileName?.substringAfterLast('.', "")?.uppercase(Locale.ROOT).orEmpty()
    if (ext.isNotEmpty() && ext.length <= 4) return ext
    val mimeExt = item.mimeType?.substringAfter('/', "")?.uppercase(Locale.ROOT).orEmpty()
    return if (mimeExt.isNotEmpty() && mimeExt.length <= 4) mimeExt else "IMG"
}

/** Format / availability pills shown under the body. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun CardPills(item: PasteItem, kind: ClipKind) {
    val hasAny = kind == ClipKind.RICH || kind == ClipKind.FILE || kind == ClipKind.IMAGE || item.tags.isNotEmpty()
    if (!hasAny) return
    FlowRow(
        horizontalArrangement = Arrangement.spacedBy(6.dp),
        verticalArrangement = Arrangement.spacedBy(4.dp)
    ) {
        when (kind) {
            ClipKind.RICH -> {
                UniSyncPill("Rich", style = PillStyle.ACCENT)
                val type = item.primaryType.uppercase(Locale.ROOT)
                UniSyncPill(if (type.contains("RTF")) "RTF" else "HTML")
            }
            ClipKind.FILE -> {
                if (item.blobCached) {
                    UniSyncPill("On device", style = PillStyle.SUCCESS, icon = UniSyncIcons.Cached)
                } else {
                    UniSyncPill("Download needed", style = PillStyle.INFO, icon = UniSyncIcons.Lazy)
                }
                if (item.keptOffline) {
                    UniSyncPill("Kept offline", style = PillStyle.SUCCESS)
                }
            }
            ClipKind.IMAGE -> {
                UniSyncPill(imageFormat(item))
                if (item.blobCached) {
                    UniSyncPill("On device", style = PillStyle.SUCCESS, icon = UniSyncIcons.Cached)
                } else {
                    UniSyncPill("Download needed", style = PillStyle.INFO, icon = UniSyncIcons.Lazy)
                }
                if (item.keptOffline) {
                    UniSyncPill("Kept offline", style = PillStyle.SUCCESS)
                }
                if (!item.ocrText.isNullOrBlank()) {
                    UniSyncPill("OCR", style = PillStyle.ACCENT, icon = UniSyncIcons.Ocr)
                }
            }
            else -> Unit
        }
        item.tags.take(3).forEach { UniSyncPill(it, uppercase = false) }
    }
}

@Composable
private fun RichFormatToggle(
    plainSelected: Boolean,
    onToggle: (Boolean) -> Unit
) {
    val c = UniSyncTheme.colors
    Row(
        modifier = Modifier
            .selectableGroup()
            .background(c.surface.overlay, CircleShape)
            .border(1.dp, c.border.subtle, CircleShape)
            .padding(2.dp),
        horizontalArrangement = Arrangement.spacedBy(2.dp)
    ) {
        listOf(false to "Formatted", true to "Plain").forEach { (isPlain, label) ->
            val selected = plainSelected == isPlain
            Box(
                modifier = Modifier
                    .heightIn(min = 48.dp)
                    .clip(CircleShape)
                    .background(if (selected) c.accent.subtle else Color.Transparent)
                    .selectable(selected = selected, role = Role.RadioButton) { onToggle(isPlain) }
                    .padding(horizontal = 12.dp, vertical = 3.dp),
                contentAlignment = Alignment.Center
            ) {
                Text(
                    text = label,
                    style = UniSyncCaption,
                    color = if (selected) c.accent.fg else c.text.secondary
                )
            }
        }
    }
}

private enum class InlineChipTone { PRIMARY, NEUTRAL, LIMIT, DANGER }

@Composable
private fun InlineActionChip(
    label: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    icon: ImageVector? = null,
    tone: InlineChipTone = InlineChipTone.NEUTRAL,
    enabled: Boolean = true
) {
    val c = UniSyncTheme.colors
    val bg = when (tone) {
        InlineChipTone.PRIMARY -> c.accent.subtle
        InlineChipTone.NEUTRAL -> c.surface.overlay
        InlineChipTone.LIMIT -> c.receipt.limit.bg
        InlineChipTone.DANGER -> c.surface.overlay
    }
    val border = when (tone) {
        InlineChipTone.PRIMARY -> c.accent.border
        InlineChipTone.NEUTRAL -> c.border.default
        InlineChipTone.LIMIT -> c.receipt.limit.ring
        InlineChipTone.DANGER -> c.status.danger.fg.copy(alpha = 0.4f)
    }
    val fg = when (tone) {
        InlineChipTone.PRIMARY -> c.accent.fg
        InlineChipTone.NEUTRAL -> c.text.primary
        InlineChipTone.LIMIT -> c.receipt.limit.ink
        InlineChipTone.DANGER -> c.status.danger.fg
    }
    val effectiveFg = if (enabled) fg else c.text.disabled
    Row(
        modifier = modifier
            .heightIn(min = 48.dp)
            .clip(CircleShape)
            .background(bg)
            .border(1.dp, border, CircleShape)
            .clickable(enabled = enabled, role = Role.Button, onClick = onClick)
            .padding(horizontal = 12.dp, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp)
    ) {
        if (icon != null) {
            Icon(icon, contentDescription = null, tint = effectiveFg, modifier = Modifier.size(15.dp))
        }
        Text(
            text = label,
            style = MaterialTheme.typography.labelMedium,
            color = effectiveFg,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis
        )
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun InlineExpandedDrawer(
    item: PasteItem,
    kind: ClipKind,
    hasRichFormat: Boolean,
    nowMs: Long,
    receiptState: DeliveryReceiptState,
    attachmentRequest: AttachmentRequest?,
    onCopy: () -> Unit,
    onCopyPlain: () -> Unit,
    onCopyValue: (String) -> Unit,
    onCopyCleanUrl: () -> Unit,
    onRequestAttachment: (AttachmentRequest) -> Unit,
    onRaiseDownloadLimit: (() -> Unit)?,
    onOpenCleanLink: () -> Unit,
    onCopyFencedCode: () -> Unit,
    onTogglePin: () -> Unit,
    onShare: () -> Unit,
    onOpenReceipts: () -> Unit,
    onDelete: () -> Unit
) {
    val c = UniSyncTheme.colors
    val text = item.displayText()
    val jwtEntity = remember(item.detectedEntities) {
        item.detectedEntities.firstOrNull { it.kind == DetectedEntityKind.JWT }
    }
    val localJwt = remember(text, nowMs / 30_000L) {
        if (kind == ClipKind.TEXT || kind == ClipKind.CODE) decodeJwtLocally(text, nowMs) else null
    }
    val jsonSummary = remember(text) {
        if (kind == ClipKind.TEXT || kind == ClipKind.CODE) summarizeJsonLocally(text) else null
    }

    Column(
        modifier = Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(10.dp))
            .background(c.surface.recess)
            .border(1.dp, c.border.subtle, RoundedCornerShape(10.dp))
            .padding(10.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp)
    ) {
        // OCR is synced metadata and can be copied before downloading the original.
        if (kind == ClipKind.IMAGE && !item.ocrText.isNullOrBlank()) {
            InlineActionChip(
                label = "Copy OCR text",
                icon = UniSyncIcons.Ocr,
                tone = InlineChipTone.PRIMARY,
                onClick = { onCopyValue(item.ocrText) }
            )
        }
        when {
            item.isAttachment && !item.blobCached -> {
                Text(
                    text = if (attachmentRequest != null) {
                        "Downloading from your devices…"
                    } else if (onRaiseDownloadLimit == null) {
                        "Not downloaded"
                    } else {
                        "Not downloaded · ${formatBytes(item.totalSizeBytes)}"
                    },
                    style = UniSyncCaption,
                    color = c.receipt.limit.ink
                )
                FlowRow(
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp)
                ) {
                    InlineActionChip(
                        label = if (attachmentRequest == AttachmentRequest.DOWNLOAD) {
                            "Downloading…"
                        } else {
                            "Download ${formatBytes(item.totalSizeBytes)}"
                        },
                        icon = UniSyncIcons.Lazy,
                        tone = InlineChipTone.LIMIT,
                        enabled = attachmentRequest == null,
                        onClick = { onRequestAttachment(AttachmentRequest.DOWNLOAD) }
                    )
                    if (!item.keptOffline) {
                        InlineActionChip(
                            label = "Keep Offline",
                            icon = UniSyncIcons.Cached,
                            enabled = attachmentRequest == null,
                            onClick = { onRequestAttachment(AttachmentRequest.KEEP_OFFLINE) }
                        )
                    }
                    if (onRaiseDownloadLimit != null) {
                        InlineActionChip(
                            label = raiseDownloadLimitLabel(item.totalSizeBytes),
                            icon = UniSyncIcons.Rules,
                            enabled = attachmentRequest == null,
                            onClick = onRaiseDownloadLimit
                        )
                    }
                }
            }

            kind == ClipKind.COLOR -> {
                val parsed = remember(text) { parseColorClip(text) }
                if (parsed != null) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(10.dp)
                    ) {
                        ColorSwatch(parsed.color, size = 36.dp)
                        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                            Text(
                                text = parsed.hex,
                                fontFamily = FontFamily.Monospace,
                                style = MaterialTheme.typography.labelLarge,
                                color = c.text.primary
                            )
                            Text(
                                text = colorContrastSummary(parsed.color),
                                style = UniSyncCaption,
                                color = c.text.secondary
                            )
                        }
                    }
                    FlowRow(
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                        verticalArrangement = Arrangement.spacedBy(8.dp)
                    ) {
                        InlineActionChip(
                            label = "HEX",
                            icon = UniSyncIcons.Copy,
                            tone = InlineChipTone.PRIMARY,
                            onClick = { onCopyValue(parsed.hex) }
                        )
                        InlineActionChip(
                            label = "OKLCH",
                            icon = UniSyncIcons.Copy,
                            onClick = { onCopyValue(parsed.oklch) }
                        )
                        InlineActionChip(
                            label = "RGB",
                            icon = UniSyncIcons.Copy,
                            onClick = { onCopyValue(parsed.rgb) }
                        )
                    }
                }
            }

            kind == ClipKind.IMAGE -> {
                if (!item.ocrText.isNullOrBlank()) {
                    Box(
                        modifier = Modifier
                            .fillMaxWidth()
                            .clip(RoundedCornerShape(8.dp))
                            .background(c.surface.sunken)
                            .border(1.dp, c.border.subtle, RoundedCornerShape(8.dp))
                            .padding(8.dp)
                    ) {
                        Text(
                            text = item.ocrText,
                            style = MaterialTheme.typography.bodySmall,
                            color = c.text.primary,
                            maxLines = 4,
                            overflow = TextOverflow.Ellipsis
                        )
                    }
                }
                FlowRow(
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp)
                ) {
                    InlineActionChip(
                        label = "Copy",
                        icon = UniSyncIcons.Copy,
                        onClick = onCopy
                    )
                    InlineActionChip(
                        label = "Share",
                        icon = UniSyncIcons.Share,
                        onClick = onShare
                    )
                    if (!item.keptOffline) {
                        InlineActionChip(
                            label = "Keep Offline",
                            icon = UniSyncIcons.Cached,
                            enabled = attachmentRequest == null,
                            onClick = { onRequestAttachment(AttachmentRequest.KEEP_OFFLINE) }
                        )
                    }
                }
            }

            kind == ClipKind.URL -> {
                val rawUrl = text.trim()
                val cleaned = remember(rawUrl) { cleanTrackingUrl(rawUrl) }
                val stripped = cleaned != rawUrl
                if (stripped) {
                    Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                        Text(
                            text = "Clean URL · tracking parameters removed",
                            style = UniSyncCaption,
                            color = c.accent.fg
                        )
                        Text(
                            text = middleTruncate(cleaned, 64),
                            style = UniSyncCode,
                            color = c.text.secondary,
                            maxLines = 1
                        )
                    }
                }
                FlowRow(
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp)
                ) {
                    InlineActionChip(
                        label = "Copy Clean URL",
                        icon = UniSyncIcons.Copy,
                        tone = InlineChipTone.PRIMARY,
                        onClick = onCopyCleanUrl
                    )
                    InlineActionChip(
                        label = "Open",
                        icon = UniSyncIcons.Open,
                        onClick = onOpenCleanLink
                    )
                    InlineActionChip(
                        label = "Share",
                        icon = UniSyncIcons.Share,
                        onClick = onShare
                    )
                }
            }

            kind == ClipKind.FILE -> {
                FlowRow(
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp)
                ) {
                    InlineActionChip(
                        label = "Copy File",
                        icon = UniSyncIcons.Copy,
                        tone = InlineChipTone.PRIMARY,
                        onClick = onCopy
                    )
                    InlineActionChip(
                        label = "Share",
                        icon = UniSyncIcons.Share,
                        onClick = onShare
                    )
                    if (!item.keptOffline) {
                        InlineActionChip(
                            label = "Keep Offline",
                            icon = UniSyncIcons.Cached,
                            enabled = attachmentRequest == null,
                            onClick = { onRequestAttachment(AttachmentRequest.KEEP_OFFLINE) }
                        )
                    }
                }
            }

            jwtEntity != null || localJwt != null -> {
                if (jwtEntity != null) {
                    JwtDecodedClaimsCard(jwtEntity)
                } else if (localJwt != null) {
                    Column(
                        modifier = Modifier
                            .fillMaxWidth()
                            .clip(RoundedCornerShape(8.dp))
                            .background(c.surface.sunken)
                            .border(1.dp, c.border.subtle, RoundedCornerShape(8.dp))
                            .padding(8.dp),
                        verticalArrangement = Arrangement.spacedBy(4.dp)
                    ) {
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.SpaceBetween
                        ) {
                            Text("Decoded JWT", style = MaterialTheme.typography.labelLarge, color = c.text.primary)
                            localJwt.isExpired?.let { exp ->
                                UniSyncPill(
                                    text = if (exp) "Expired" else "Not expired",
                                    style = if (exp) PillStyle.DANGER else PillStyle.NEUTRAL,
                                    uppercase = false
                                )
                            }
                        }
                        localJwt.alg?.let { Text("alg: $it", style = UniSyncCode, color = c.text.secondary) }
                        localJwt.iss?.let { Text("iss: $it", style = UniSyncCode, color = c.text.secondary) }
                        localJwt.sub?.let { Text("sub: $it", style = UniSyncCode, color = c.text.secondary) }
                    }
                }
                FlowRow(
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp)
                ) {
                    InlineActionChip(
                        label = "Copy Token",
                        icon = UniSyncIcons.Copy,
                        tone = InlineChipTone.PRIMARY,
                        onClick = onCopy
                    )
                    if (localJwt != null) {
                        InlineActionChip(
                            label = "Copy Payload",
                            icon = UniSyncIcons.TypeCode,
                            onClick = { onCopyValue(localJwt.payloadPretty) }
                        )
                    }
                    InlineActionChip(label = "Share", icon = UniSyncIcons.Share, onClick = onShare)
                }
            }

            jsonSummary != null -> {
                val highlightedJson = remember(jsonSummary.pretty, c.isDark) {
                    highlightCode(jsonSummary.pretty.take(480), c.code)
                }
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp)
                ) {
                    UniSyncPill(
                        text = "${jsonSummary.kind} · ${jsonSummary.count}",
                        style = PillStyle.ACCENT,
                        uppercase = false
                    )
                    if (jsonSummary.previewKeys.isNotEmpty()) {
                        Text(
                            text = jsonSummary.previewKeys.joinToString(", "),
                            style = UniSyncCaption,
                            color = c.text.tertiary,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f)
                        )
                    }
                }
                Box(
                    modifier = Modifier
                        .fillMaxWidth()
                        .clip(RoundedCornerShape(8.dp))
                        .background(c.code.bg)
                        .padding(horizontal = 10.dp, vertical = 8.dp)
                ) {
                    Text(
                        text = highlightedJson,
                        style = UniSyncCode,
                        maxLines = 8,
                        overflow = TextOverflow.Ellipsis
                    )
                }
                FlowRow(
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp)
                ) {
                    InlineActionChip(
                        label = "Copy Pretty JSON",
                        icon = UniSyncIcons.TypeCode,
                        tone = InlineChipTone.PRIMARY,
                        onClick = { onCopyValue(jsonSummary.pretty) }
                    )
                    InlineActionChip(label = "Copy Raw", icon = UniSyncIcons.Copy, onClick = onCopy)
                    InlineActionChip(label = "Share", icon = UniSyncIcons.Share, onClick = onShare)
                }
            }

            kind == ClipKind.CODE -> {
                val expandedCode = remember(text, c.isDark) { highlightCode(text.take(900), c.code) }
                Box(
                    modifier = Modifier
                        .fillMaxWidth()
                        .clip(RoundedCornerShape(8.dp))
                        .background(c.code.bg)
                        .padding(horizontal = 10.dp, vertical = 8.dp)
                ) {
                    Text(
                        text = expandedCode,
                        style = UniSyncCode,
                        maxLines = 10,
                        overflow = TextOverflow.Ellipsis
                    )
                }
                FlowRow(
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp)
                ) {
                    InlineActionChip(
                        label = "Copy Code",
                        icon = UniSyncIcons.Copy,
                        tone = InlineChipTone.PRIMARY,
                        onClick = onCopy
                    )
                    InlineActionChip(
                        label = "Plain Text",
                        icon = UniSyncIcons.TypeText,
                        onClick = onCopyPlain
                    )
                    InlineActionChip(
                        label = "Markdown Fence",
                        icon = UniSyncIcons.TypeCode,
                        onClick = onCopyFencedCode
                    )
                }
            }

            else -> {
                Text(
                    text = textStats(text),
                    style = UniSyncCaption,
                    color = c.text.tertiary
                )
                FlowRow(
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp)
                ) {
                    InlineActionChip(
                        label = "Copy",
                        icon = UniSyncIcons.Copy,
                        tone = InlineChipTone.PRIMARY,
                        onClick = onCopy
                    )
                    if (hasRichFormat) {
                        InlineActionChip(
                            label = "Plain Text",
                            icon = UniSyncIcons.TypeText,
                            onClick = onCopyPlain
                        )
                    }
                    InlineActionChip(label = "Share", icon = UniSyncIcons.Share, onClick = onShare)
                }
            }
        }

        HorizontalDivider(color = c.border.subtle)

        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(4.dp)
        ) {
            Row(
                modifier = Modifier
                    .weight(1f)
                    .heightIn(min = 48.dp)
                    .clip(RoundedCornerShape(8.dp))
                    .clickable(role = Role.Button, onClick = onOpenReceipts)
                    .padding(horizontal = 4.dp, vertical = 6.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp)
            ) {
                DeliveryReceiptBadge(state = receiptState, onClick = null)
                Text(
                    text = deliveryReceiptSummary(receiptState),
                    style = UniSyncCaption,
                    color = c.text.secondary,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis
                )
            }
            UniSyncIconButton(
                icon = UniSyncIcons.Pin,
                contentDescription = if (item.isPinned) "Unpin" else "Pin",
                onClick = onTogglePin,
                tint = if (item.isPinned) c.accent.fg else c.text.secondary,
                iconSize = 18.dp
            )
        }
        HorizontalDivider(color = c.border.subtle)
        TextButton(onClick = onDelete, modifier = Modifier.heightIn(min = 48.dp)) {
            Text("Delete", color = c.text.secondary)
        }
    }
}

/**
 * Zero-Eye-Travel inline expandable list card for UniSync Smart Views:
 * tap expands in-place (`surface.recess`) with dynamic content-aware actions,
 * long-press or `⋯` opens the full detail sheet, and the 12 dp circular receipt badge
 * opens the per-device breakdown bottom sheet.
 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
fun ClipCard(
    item: PasteItem,
    thisDeviceId: String?,
    nowMs: Long,
    onCopy: () -> Unit,
    onTogglePin: () -> Unit,
    onShare: () -> Unit,
    onDelete: () -> Unit,
    onOpenDetail: () -> Unit,
    onOpenLink: (clean: Boolean) -> Unit,
    onCopyFencedCode: () -> Unit,
    modifier: Modifier = Modifier,
    onCopyPlain: () -> Unit = onCopy,
    onActivateEntity: (DetectedEntity) -> Unit = {},
    receiptState: DeliveryReceiptState = DeliveryReceiptState.Local,
    onOpenReceipts: () -> Unit = {},
    expanded: Boolean = false,
    onToggleExpand: () -> Unit = {},
    attachmentRequest: AttachmentRequest? = null,
    onRequestAttachment: (AttachmentRequest) -> Unit = {},
    onRaiseDownloadLimit: (() -> Unit)? = null,
    onCopyValue: (String) -> Unit = {},
    onCopyCleanUrl: () -> Unit = onCopy,
    selectionMode: Boolean = false,
    selected: Boolean = false,
    onOpenImage: (Int) -> Unit = { onOpenDetail() }
) {
    val c = UniSyncTheme.colors
    val kind = item.kind()
    val hasRichFormat = kind == ClipKind.RICH || item.clipboardHtml != null
    val showExpanded = expanded && !selectionMode
    var plainMode by remember(item.id) { mutableStateOf(false) }
    val activeCopy = if (hasRichFormat && plainMode) onCopyPlain else onCopy
    val remote = thisDeviceId != null && item.originDeviceId != thisDeviceId
    val time = relativeTime(item.copiedMs, nowMs)
    val summary = item.displayText().take(80)
    val animatorsEnabled = ValueAnimator.areAnimatorsEnabled()
    val chevronRotation by animateFloatAsState(
        targetValue = if (showExpanded) 180f else 0f,
        animationSpec = if (animatorsEnabled) tween(180) else tween(0),
        label = "expand-chevron"
    )
    val label = buildString {
        append(kind.label).append(" from ")
        append(item.sourceAppName ?: "an app")
        if (remote) append(" on ").append(item.originDeviceName)
        append(", ").append(time).append(". ").append(summary).append('.')
        if (item.isPinned) append(" Pinned.")
    }
    val accessibilityActions = buildList {
        add(CustomAccessibilityAction(if (showExpanded) "Collapse" else "Expand actions") { onToggleExpand(); true })
        add(CustomAccessibilityAction("Copy") { activeCopy(); true })
        add(CustomAccessibilityAction("Delivery receipts") { onOpenReceipts(); true })
        add(CustomAccessibilityAction("Details") { onOpenDetail(); true })
        add(CustomAccessibilityAction(if (item.isPinned) "Unpin" else "Pin") { onTogglePin(); true })
        add(CustomAccessibilityAction("Share") { onShare(); true })
        if (kind == ClipKind.URL) {
            add(CustomAccessibilityAction("Copy clean URL") { onCopyCleanUrl(); true })
            add(CustomAccessibilityAction("Open link") { onOpenLink(true); true })
        }
        add(CustomAccessibilityAction("Delete") { onDelete(); true })
    }

    val motionModifier = if (animatorsEnabled) {
        Modifier.animateContentSize(
            animationSpec = spring(dampingRatio = 0.85f, stiffness = 500f)
        )
    } else {
        Modifier
    }

    UniSyncCard(
        modifier = modifier
            .fillMaxWidth()
            .then(motionModifier)
            .then(if (selectionMode) Modifier else Modifier.semantics { customActions = accessibilityActions }),
        containerColor = if (selectionMode && selected) c.accent.subtle else c.surface.raised,
        borderColor = when {
            selectionMode && selected -> c.accent.border
            showExpanded -> c.accent.border
            else -> c.border.subtle
        },
        onClick = if (selectionMode) null else onToggleExpand,
        onLongClick = if (selectionMode) null else onOpenDetail
    ) {
        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Row(
                modifier = if (selectionMode && selected) Modifier.heightIn(min = 34.dp).padding(end = 44.dp) else Modifier,
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp)
            ) {
                if (selectionMode) {
                    Box(
                        modifier = Modifier
                            .size(22.dp)
                            .clip(CircleShape)
                            .background(if (selected) c.accent.solid else Color.Transparent)
                            .border(
                                1.5.dp,
                                if (selected) c.accent.solid else c.border.control,
                                CircleShape
                            ),
                        contentAlignment = Alignment.Center
                    ) {
                        if (selected) {
                            Icon(
                                UniSyncIcons.Check,
                                contentDescription = null,
                                tint = c.accent.onSolid,
                                modifier = Modifier.size(14.dp)
                            )
                        }
                    }
                }
                Icon(kindIcon(kind), contentDescription = null, tint = kindTint(kind), modifier = Modifier.size(16.dp))
                Text(
                    text = item.sourceAppName ?: kind.label,
                    style = UniSyncCaption,
                    color = c.text.tertiary,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f, fill = false)
                )
                UniSyncPill(
                    text = (if (remote) "↓ " else "") + item.originDeviceName.ifBlank { "This phone" },
                    uppercase = false,
                    modifier = Modifier.weight(1f, fill = false)
                )
                Box(Modifier.weight(1f))
                if (item.isPinned) {
                    Icon(UniSyncIcons.Pin, contentDescription = "Pinned", tint = c.text.secondary, modifier = Modifier.size(14.dp))
                }
                Text(text = time, style = UniSyncCaption, color = c.text.tertiary)
                if (!selectionMode) {
                    DeliveryReceiptBadge(state = receiptState, onClick = onOpenReceipts)
                    Icon(
                        imageVector = UniSyncIcons.Expand,
                        contentDescription = if (showExpanded) "Collapse" else "Expand",
                        tint = c.text.tertiary,
                        modifier = Modifier
                            .size(18.dp)
                            .rotate(chevronRotation)
                    )
                }
            }
            if (hasRichFormat && !selectionMode) {
                RichFormatToggle(plainSelected = plainMode, onToggle = { plainMode = it })
            }
            CardBody(item, kind, label, selectionMode, onOpenLink = { onOpenLink(false) }, onImage = onOpenImage)
            if (!selectionMode) {
                SmartEntityChipsRow(
                    entities = item.detectedEntities,
                    onActivate = onActivateEntity
                )
            }
        }
        if (selectionMode) {
            Box(modifier = Modifier.padding(top = 4.dp)) { CardPills(item, kind) }
        } else {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                modifier = Modifier.padding(top = 4.dp)
            ) {
                Box(Modifier.weight(1f)) { CardPills(item, kind) }
                if (!showExpanded && item.isAttachment && !item.blobCached) {
                    InlineActionChip(
                        label = if (attachmentRequest != null) "Fetching…" else "Download",
                        icon = UniSyncIcons.Lazy,
                        tone = InlineChipTone.LIMIT,
                        enabled = attachmentRequest == null,
                        onClick = { onRequestAttachment(AttachmentRequest.DOWNLOAD) }
                    )
                } else if (!showExpanded) {
                    UniSyncIconButton(
                        icon = UniSyncIcons.Copy,
                        contentDescription = if (hasRichFormat && plainMode) "Copy plain text" else "Copy",
                        onClick = activeCopy
                    )
                    UniSyncIconButton(UniSyncIcons.Share, "Share", onShare)
                }
                UniSyncIconButton(UniSyncIcons.More, "Details", onOpenDetail)
            }
        }
        if (showExpanded) {
            InlineExpandedDrawer(
                item = item,
                kind = kind,
                hasRichFormat = hasRichFormat,
                nowMs = nowMs,
                receiptState = receiptState,
                attachmentRequest = attachmentRequest,
                onCopy = activeCopy,
                onCopyPlain = onCopyPlain,
                onCopyValue = onCopyValue,
                onCopyCleanUrl = onCopyCleanUrl,
                onRequestAttachment = onRequestAttachment,
                onRaiseDownloadLimit = onRaiseDownloadLimit,
                onOpenCleanLink = { onOpenLink(true) },
                onCopyFencedCode = onCopyFencedCode,
                onTogglePin = onTogglePin,
                onShare = onShare,
                onOpenReceipts = onOpenReceipts,
                onDelete = onDelete
            )
        }
    }
}
