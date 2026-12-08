package org.unisync.android.ui.components

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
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
import org.unisync.android.ui.state.urlDomain
import org.unisync.android.ui.theme.UniSyncCaption
import org.unisync.android.ui.theme.UniSyncCode
import org.unisync.android.ui.theme.UniSyncTheme
import java.util.Locale

@Composable
fun kindIcon(kind: ClipKind): ImageVector = when (kind) {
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
private fun CardBody(item: PasteItem, kind: ClipKind) {
    val c = UniSyncTheme.colors
    val context = LocalContext.current
    val text = item.displayText()
    when (kind) {
        ClipKind.CODE -> {
            val highlighted = remember(text, c.isDark) { highlightCode(text.take(600), c.code) }
            Box(
                modifier = Modifier
                    .fillMaxWidth()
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
            Row(verticalAlignment = Alignment.CenterVertically) {
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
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
            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Box(
                    modifier = Modifier
                        .fillMaxWidth()
                        .height(112.dp)
                        .clip(RoundedCornerShape(8.dp))
                        .background(c.surface.overlay)
                        .border(1.dp, c.border.subtle, RoundedCornerShape(8.dp)),
                    contentAlignment = Alignment.Center
                ) {
                    Icon(
                        UniSyncIcons.TypeImage,
                        contentDescription = null,
                        tint = c.contentType.image,
                        modifier = Modifier.size(40.dp)
                    )
                }
                Text(
                    text = listOfNotNull(item.fileName, formatBytes(item.totalSizeBytes)).joinToString(" · "),
                    style = UniSyncCaption,
                    color = c.text.tertiary,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis
                )
            }
        }

        ClipKind.FILE -> {
            Row(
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
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(12.dp)
            ) {
                ColorSwatch(parsed?.color ?: Color.Transparent, size = 28.dp)
                Column {
                    Text(
                        text = parsed?.hex ?: text.trim(),
                        fontFamily = FontFamily.Monospace,
                        style = MaterialTheme.typography.labelLarge,
                        color = c.text.primary
                    )
                    if (parsed != null) {
                        Text(text = parsed.rgb, style = UniSyncCaption, color = c.text.tertiary)
                    }
                }
            }
        }

        ClipKind.RICH, ClipKind.TEXT -> {
            Text(
                text = text,
                style = MaterialTheme.typography.bodyMedium,
                color = c.text.primary,
                maxLines = if (kind == ClipKind.RICH) 3 else 4,
                overflow = TextOverflow.Ellipsis
            )
        }
    }
}

private fun imageFormat(item: PasteItem): String {
    val ext = item.fileName?.substringAfterLast('.', "")?.uppercase(Locale.ROOT).orEmpty()
    return if (ext.isNotEmpty() && ext.length <= 4) ext else "IMG"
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
            }
            ClipKind.IMAGE -> UniSyncPill(imageFormat(item))
            else -> Unit
        }
        item.tags.take(3).forEach { UniSyncPill(it, uppercase = false) }
    }
}

/**
 * List card for any of the 7 content types (DESIGN.md §7.1): meta row · body · pills · actions.
 * Tap = copy, long-press = detail sheet.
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
    modifier: Modifier = Modifier
) {
    val c = UniSyncTheme.colors
    val kind = item.kind()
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
    UniSyncCard(
        modifier = modifier.fillMaxWidth(),
        containerColor = c.surface.raised,
        onClick = onCopy,
        onLongClick = onOpenDetail
    ) {
        Column(
            modifier = Modifier.semantics(mergeDescendants = true) { contentDescription = label },
            verticalArrangement = Arrangement.spacedBy(8.dp)
        ) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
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
            CardBody(item, kind)
        }
        Row(verticalAlignment = Alignment.CenterVertically) {
            Box(Modifier.weight(1f)) { CardPills(item, kind) }
            UniSyncIconButton(
                icon = UniSyncIcons.Pin,
                contentDescription = if (item.isPinned) "Unpin" else "Pin",
                onClick = onTogglePin,
                tint = if (item.isPinned) c.accent.fg else c.text.secondary
            )
            UniSyncIconButton(UniSyncIcons.Copy, "Copy", onCopy)
            UniSyncIconButton(UniSyncIcons.Share, "Share", onShare)
            UniSyncIconButton(UniSyncIcons.Delete, "Remove", onDelete, tint = c.status.danger.fg)
        }
    }
}
