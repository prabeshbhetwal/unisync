package org.unisync.android.ui.components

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
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.customActions
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import org.unisync.android.nativebridge.DetectedEntity
import org.unisync.android.nativebridge.PasteItem
import org.unisync.android.ui.state.ClipKind
import org.unisync.android.ui.state.ParsedColor
import org.unisync.android.ui.state.displayText
import org.unisync.android.ui.state.formatBytes
import org.unisync.android.ui.state.kind
import org.unisync.android.ui.state.middleTruncate
import org.unisync.android.ui.state.openUrl
import org.unisync.android.ui.state.parseColorClip
import org.unisync.android.ui.state.relativeTime
import org.unisync.android.ui.state.rememberThumbnailBitmap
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
private fun CardBody(item: PasteItem, kind: ClipKind, descriptionLabel: String) {
    val c = UniSyncTheme.colors
    val context = LocalContext.current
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
                UniSyncIconButton(
                    icon = UniSyncIcons.Open,
                    contentDescription = "Open link in browser",
                    onClick = { openUrl(context, url) },
                    tint = c.accent.fg
                )
            }
        }

        ClipKind.IMAGE -> {
            val thumb = rememberThumbnailBitmap(item.id, item.thumbnailB64)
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
                    if (thumb != null) {
                        Image(
                            bitmap = thumb,
                            contentDescription = item.fileName ?: "Image preview",
                            contentScale = ContentScale.Crop,
                            modifier = Modifier.fillMaxSize()
                        )
                        // Subtle 1 dp inset frame for crisp edge separation on dark obsidian cards.
                        Box(
                            modifier = Modifier
                                .fillMaxSize()
                                .border(1.dp, if (c.isDark) c.highlight else c.border.subtle, shape)
                        )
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
                GlyphCircle(UniSyncIcons.TypeFile, tint = c.contentType.file)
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
            .clip(CircleShape)
            .background(c.surface.overlay)
            .border(1.dp, c.border.subtle, CircleShape)
            .padding(2.dp),
        horizontalArrangement = Arrangement.spacedBy(2.dp)
    ) {
        listOf(false to "Formatted", true to "Plain").forEach { (isPlain, label) ->
            val selected = plainSelected == isPlain
            Box(
                modifier = Modifier
                    .clip(CircleShape)
                    .background(if (selected) c.accent.subtle else Color.Transparent)
                    .clickable(role = Role.Tab) { onToggle(isPlain) }
                    .padding(horizontal = 8.dp, vertical = 3.dp)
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

/**
 * List card for UniSync Smart Views: meta row · body · rich toggle / entity chips · pills · actions.
 * Tap = copy, long-press or `⋯` = detail sheet, with full TalkBack customActions.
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
    modifier: Modifier = Modifier,
    onCopyPlain: () -> Unit = onCopy,
    onActivateEntity: (DetectedEntity) -> Unit = {}
) {
    val c = UniSyncTheme.colors
    val context = LocalContext.current
    val kind = item.kind()
    val hasRichFormat = kind == ClipKind.RICH || item.clipboardHtml != null
    var plainMode by remember(item.id) { mutableStateOf(false) }
    val activeCopy = if (hasRichFormat && plainMode) onCopyPlain else onCopy
    val remote = thisDeviceId != null && item.originDeviceId != thisDeviceId
    val time = relativeTime(item.updatedMs, nowMs)
    val summary = item.displayText().take(80)
    val label = buildString {
        append(kind.label).append(" from ")
        append(item.sourceAppName ?: "an app")
        if (remote) append(" on ").append(item.originDeviceName)
        append(", ").append(time).append(". ").append(summary).append('.')
        if (item.isPinned) append(" Pinned.")
    }
    val accessibilityActions = buildList {
        add(CustomAccessibilityAction("Copy") { activeCopy(); true })
        add(CustomAccessibilityAction("Details") { onOpenDetail(); true })
        add(CustomAccessibilityAction(if (item.isPinned) "Unpin" else "Pin") { onTogglePin(); true })
        add(CustomAccessibilityAction("Share") { onShare(); true })
        if (kind == ClipKind.URL) {
            add(CustomAccessibilityAction("Open link") { openUrl(context, item.displayText().trim()); true })
        }
        add(CustomAccessibilityAction("Remove") { onDelete(); true })
    }

    UniSyncCard(
        modifier = modifier
            .fillMaxWidth()
            .semantics { customActions = accessibilityActions },
        containerColor = c.surface.raised,
        onClick = activeCopy,
        onLongClick = onOpenDetail
    ) {
        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp)
            ) {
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
            }
            if (hasRichFormat) {
                RichFormatToggle(plainSelected = plainMode, onToggle = { plainMode = it })
            }
            CardBody(item, kind, descriptionLabel = label)
            SmartEntityChipsRow(
                entities = item.detectedEntities,
                onActivate = onActivateEntity
            )
        }
        Row(verticalAlignment = Alignment.CenterVertically) {
            Box(Modifier.weight(1f)) { CardPills(item, kind) }
            UniSyncIconButton(
                icon = UniSyncIcons.Pin,
                contentDescription = if (item.isPinned) "Unpin" else "Pin",
                onClick = onTogglePin,
                tint = if (item.isPinned) c.accent.fg else c.text.secondary
            )
            UniSyncIconButton(UniSyncIcons.Copy, if (hasRichFormat && plainMode) "Copy plain text" else "Copy", activeCopy)
            UniSyncIconButton(UniSyncIcons.Share, "Share", onShare)
            UniSyncIconButton(UniSyncIcons.More, "Details", onOpenDetail)
            UniSyncIconButton(UniSyncIcons.Delete, "Remove", onDelete, tint = c.status.danger.fg)
        }
    }
}
