package org.unisync.android.ui.components

import androidx.compose.foundation.Canvas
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
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.BottomSheetDefaults
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.material3.ModalBottomSheetProperties
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.ui.window.SecureFlagPolicy
import androidx.compose.runtime.mutableStateOf
import androidx.lifecycle.viewmodel.compose.viewModel
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.unisync.android.clipboard.ImageText
import org.unisync.android.nativebridge.DeliveryReceiptState
import org.unisync.android.nativebridge.DetectedEntity
import org.unisync.android.nativebridge.DetectedEntityKind
import org.unisync.android.nativebridge.PasteItem
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.ui.state.AttachmentRequest
import org.unisync.android.ui.state.ClipImagePreview
import org.unisync.android.ui.state.ClipKind
import org.unisync.android.ui.state.absoluteTime
import org.unisync.android.ui.state.canLoadImageOriginal
import org.unisync.android.ui.state.cleanTrackingUrl
import org.unisync.android.ui.state.displayText
import org.unisync.android.ui.state.formatBytes
import org.unisync.android.ui.state.formatOtpCode
import org.unisync.android.ui.state.formatOtpCountdown
import org.unisync.android.ui.state.hasTrackingParams
import org.unisync.android.ui.state.kind
import org.unisync.android.ui.state.maskOtpCode
import org.unisync.android.ui.state.parseColorClip
import org.unisync.android.ui.state.raiseDownloadLimitLabel
import org.unisync.android.ui.state.hasImagePreview
import org.unisync.android.ui.state.rememberClipImagePreview
import org.unisync.android.ui.state.rememberImageFiles
import org.unisync.android.ui.state.previewIsWholeText
import org.unisync.android.ui.state.summarizeJsonLocally
import org.unisync.android.ui.state.textStats
import org.unisync.android.ui.theme.UniSyncCaption
import org.unisync.android.ui.theme.UniSyncCode
import org.unisync.android.ui.theme.UniSyncTheme
import java.util.Locale

/** WCAG contrast ratio of [a] against [b] → `AA ✓` readouts. */
private fun contrastRatio(a: Color, b: Color): Double {
    val la = a.luminance().toDouble() + 0.05
    val lb = b.luminance().toDouble() + 0.05
    return if (la > lb) la / lb else lb / la
}

@Composable
private fun CopyChipRow(label: String, value: String, onCopy: (String) -> Unit) {
    val c = UniSyncTheme.colors
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = 48.dp)
            .clip(RoundedCornerShape(8.dp))
            .background(c.surface.overlay)
            .padding(start = 12.dp),
        verticalAlignment = Alignment.CenterVertically
    ) {
        Text(label, style = UniSyncCaption, color = c.text.secondary, modifier = Modifier.padding(end = 12.dp))
        Text(
            value,
            fontFamily = FontFamily.Monospace,
            style = MaterialTheme.typography.bodyMedium,
            color = c.text.primary,
            modifier = Modifier.weight(1f)
        )
        UniSyncIconButton(UniSyncIcons.Copy, "Copy $label", onClick = { onCopy(value) })
    }
}

private enum class ExtractionState { IDLE, RUNNING, EMPTY, FAILED }

@Composable
private fun ExtractImageText(item: PasteItem, onExtracted: (String) -> Unit) {
    val context = LocalContext.current
    val c = UniSyncTheme.colors
    var state by remember(item.id) { mutableStateOf(ExtractionState.IDLE) }
    val running = state == ExtractionState.RUNNING
    if (running) {
        // Leaving the sheet, switching clips or receiving synced text cancels this request.
        LaunchedEffect(item.id) {
            try {
                val result = ImageText.extract(context, item)
                if (result.isNullOrBlank()) state = ExtractionState.EMPTY else onExtracted(result)
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Exception) {
                state = ExtractionState.FAILED
            } catch (_: UnsatisfiedLinkError) {
                state = ExtractionState.FAILED
            }
        }
    }
    OutlinedButton(
        onClick = { state = ExtractionState.RUNNING },
        enabled = !running,
        modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp),
        shape = CircleShape
    ) {
        Icon(UniSyncIcons.Ocr, null, modifier = Modifier.size(18.dp))
        Spacer(Modifier.size(8.dp))
        Text(if (running) "Extracting text…" else "Extract text")
    }
    when (state) {
        ExtractionState.IDLE -> Text(
            "English recognition runs on this device. Extracted text syncs with the image.",
            style = UniSyncCaption,
            color = c.text.secondary
        )
        ExtractionState.EMPTY -> Text("No text found.", style = UniSyncCaption, color = c.text.secondary)
        ExtractionState.FAILED -> Text("Couldn’t extract text. Try again.", style = UniSyncCaption, color = c.status.danger.fg)
        else -> Unit
    }
}

@Composable
private fun DetailImagePreview(item: PasteItem, preview: ClipImagePreview, onOpen: () -> Unit) {
    val c = UniSyncTheme.colors
    val shape = RoundedCornerShape(12.dp)
    val checkerLight = c.surface.overlay
    val checkerDark = c.surface.raised
    Box(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = 180.dp, max = 320.dp)
            .clip(shape)
            .border(1.dp, c.border.subtle, shape),
        contentAlignment = Alignment.Center
    ) {
        // 8 dp checkerboard canvas so transparent PNGs remain crisp in light & dark themes.
        Canvas(Modifier.matchParentSize()) {
            val cell = 8.dp.toPx()
            val cols = (size.width / cell).toInt() + 1
            val rows = (size.height / cell).toInt() + 1
            for (r in 0 until rows) {
                for (col in 0 until cols) {
                    drawRect(
                        color = if ((r + col) % 2 == 0) checkerLight else checkerDark,
                        topLeft = Offset(col * cell, r * cell),
                        size = Size(cell, cell)
                    )
                }
            }
        }
        if (preview.bitmap != null) {
            Image(
                bitmap = preview.bitmap,
                contentDescription = item.fileName ?: "Image preview",
                contentScale = ContentScale.Fit,
                modifier = Modifier.fillMaxSize().clickable(onClickLabel = "View full screen", onClick = onOpen)
            )
        } else if (preview.loading) {
            CircularProgressIndicator(Modifier.size(24.dp))
        } else {
            Icon(UniSyncIcons.TypeImage, null, tint = c.contentType.image, modifier = Modifier.size(56.dp))
        }
    }
}

@Composable
private fun DetailBody(
    item: PasteItem,
    initialImage: Int,
    resolvedText: String,
    kind: ClipKind,
    editing: Boolean,
    draft: String,
    onDraftChange: (String) -> Unit,
    onViewImage: (() -> Unit) -> Unit,
    onCopyValue: (String) -> Unit,
    maskCodes: Boolean
) {
    val c = UniSyncTheme.colors
    val text = resolvedText
    if (editing) {
        OutlinedTextField(
            value = draft,
            onValueChange = onDraftChange,
            modifier = Modifier.fillMaxWidth(),
            textStyle = if (kind == ClipKind.CODE) UniSyncCode.copy(color = c.text.primary) else MaterialTheme.typography.bodyLarge,
            shape = RoundedCornerShape(8.dp),
            colors = uniSyncFieldColors(),
            minLines = 4,
            maxLines = 12,
            label = { Text("Edit text") }
        )
        return
    }
    when (kind) {
        ClipKind.COLOR -> {
            val parsed = remember(text) { parseColorClip(text) }
            if (parsed == null) {
                SelectionContainer { Text(text, style = MaterialTheme.typography.bodyLarge, color = c.text.primary) }
            } else {
                Row(horizontalArrangement = Arrangement.spacedBy(16.dp), verticalAlignment = Alignment.CenterVertically) {
                    ColorSwatch(parsed.color, size = 96.dp)
                    Column(verticalArrangement = Arrangement.spacedBy(8.dp), modifier = Modifier.weight(1f)) {
                        CopyChipRow("HEX", parsed.hex, onCopyValue)
                        CopyChipRow("RGB", parsed.rgb, onCopyValue)
                    }
                }
                CopyChipRow("HSL", parsed.hsl, onCopyValue)
                CopyChipRow("OKLCH", parsed.oklch, onCopyValue)
                CopyChipRow("Alpha", parsed.alpha, onCopyValue)
                val onWhite = contrastRatio(parsed.color, Color.White)
                val onBlack = contrastRatio(parsed.color, Color.Black)
                Text(
                    text = "vs white ${String.format(Locale.ROOT, "%.1f", onWhite)}:1 ${if (onWhite >= 4.5) "AA ✓" else "—"}" +
                        "  ·  vs black ${String.format(Locale.ROOT, "%.1f", onBlack)}:1 ${if (onBlack >= 4.5) "AA ✓" else "—"}",
                    style = UniSyncCaption,
                    color = c.text.secondary
                )
            }
        }

        ClipKind.CODE -> {
            val highlighted = remember(text, c.isDark) { highlightCode(text, c.code) }
            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .clip(RoundedCornerShape(8.dp))
                    .background(c.code.bg)
                    .padding(horizontal = 10.dp, vertical = 8.dp)
            ) {
                SelectionContainer { Text(highlighted, style = UniSyncCode) }
            }
            Text(
                text = "${text.lines().size} lines · ${item.codeLanguage ?: "code"}",
                style = UniSyncCaption,
                color = c.text.tertiary
            )
        }

        ClipKind.IMAGE, ClipKind.FILE -> {
            val imageClip = kind == ClipKind.IMAGE
            var retry by remember(item.id) { mutableIntStateOf(0) }
            var current by remember(item.id, initialImage) { mutableIntStateOf(initialImage) }
            val page = rememberImageFiles(item, current, retry)
            val displayed = if (page.files.isEmpty()) current else current.coerceIn(page.offset, page.offset + page.files.lastIndex)
            val entry = page.files.getOrNull(displayed - page.offset)
            val previewItem = if (entry != null && (page.total > 1 || item.manifestSpilled)) {
                item.copy(fileName = entry.value, imageFiles = listOf(entry), thumbnailB64 = null)
            } else item
            val preview = if (previewItem.hasImagePreview) rememberClipImagePreview(previewItem, detail = true, retry = retry)
                else ClipImagePreview()
            val fullImage = preview.bitmap
            var viewing by remember(item.id) { mutableStateOf(false) }
            val openViewer = { onViewImage { viewing = true } }
            if (imageClip || preview.loading || fullImage != null) {
                DetailImagePreview(previewItem, preview, openViewer)
            }
            if (fullImage != null && viewing) {
                ClipImageViewer(fullImage, previewItem.fileName) { viewing = false }
            }
            if (page.total > 1 && entry != null) {
                Text(entry.value, style = MaterialTheme.typography.bodyMedium)
                Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween) {
                    TextButton(onClick = { current = displayed - 1 }, enabled = displayed > 0 && current >= displayed) { Text("Previous") }
                    Text("${displayed + 1} of ${page.total}", style = UniSyncCaption)
                    TextButton(onClick = { current = displayed + 1 }, enabled = displayed + 1 < page.total && current <= displayed) { Text("Next") }
                }
            }
            if (page.failed) {
                TextButton(onClick = { retry++ }) { Text("Couldn’t load images. Retry") }
            }
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp)
            ) {
                if (imageClip) {
                    Text(
                        text = listOfNotNull(item.fileName, formatBytes(item.totalSizeBytes)).joinToString(" · "),
                        style = UniSyncCaption,
                        color = c.text.secondary,
                        modifier = Modifier.weight(1f)
                    )
                } else {
                    GlyphCircle(UniSyncIcons.TypeFile, tint = c.contentType.file, size = 48.dp)
                    Column(Modifier.weight(1f)) {
                        Text(item.fileName ?: text, style = MaterialTheme.typography.titleSmall, color = c.text.primary)
                        Text(formatBytes(item.totalSizeBytes), style = UniSyncCaption, color = c.text.tertiary)
                    }
                }
                if (fullImage != null) {
                    TextButton(onClick = openViewer) { Text("Zoom") }
                }
                if (item.blobCached) {
                    UniSyncPill("On device", style = PillStyle.SUCCESS, icon = UniSyncIcons.Cached)
                } else {
                    UniSyncPill("Download needed", style = PillStyle.INFO, icon = UniSyncIcons.Lazy)
                }
            }
            if (fullImage == null && !preview.loading && previewItem.canLoadImageOriginal) {
                TextButton(onClick = { retry++ }) { Text("Retry image preview") }
            }
            if (!imageClip) return
            var extractedText by remember(item.id, item.ocrText) { mutableStateOf<String?>(null) }
            val imageText = item.ocrText?.takeIf { it.isNotBlank() } ?: extractedText
            if (!imageText.isNullOrBlank()) {
                UniSyncCard(modifier = Modifier.fillMaxWidth(), containerColor = c.surface.raised) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp)
                    ) {
                        Icon(UniSyncIcons.Ocr, null, tint = c.accent.fg, modifier = Modifier.size(16.dp))
                        Text(
                            "Image text",
                            style = MaterialTheme.typography.titleSmall,
                            color = c.text.primary,
                            modifier = Modifier.weight(1f)
                        )
                        TextButton(
                            onClick = { onCopyValue(imageText) },
                            modifier = Modifier.heightIn(min = 48.dp)
                        ) { Text("Copy text", color = c.accent.fg) }
                    }
                    Text(imageText, style = MaterialTheme.typography.bodyMedium, color = c.text.primary)
                }
            } else {
                ExtractImageText(item) { extractedText = it }
            }
        }

        ClipKind.OTP -> {
            val otp = item.otpInfo
            var revealed by remember(item.id, maskCodes) { mutableStateOf(!maskCodes) }
            if (otp != null) {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .clip(RoundedCornerShape(10.dp))
                        .background(c.surface.overlay)
                        .padding(start = 14.dp, end = 6.dp, top = 10.dp, bottom = 10.dp),
                    verticalAlignment = Alignment.CenterVertically
                ) {
                    Text(
                        text = if (revealed) formatOtpCode(otp.code) else maskOtpCode(otp.code),
                        fontFamily = FontFamily.Monospace,
                        style = MaterialTheme.typography.headlineMedium,
                        color = c.text.primary,
                        modifier = Modifier.weight(1f)
                    )
                    UniSyncIconButton(
                        icon = if (revealed) UniSyncIcons.VisibilityOff else UniSyncIcons.Visibility,
                        contentDescription = if (revealed) "Hide code" else "Show code",
                        onClick = { revealed = !revealed }
                    )
                }
                Text(
                    text = listOfNotNull(
                        otp.serviceName,
                        otp.channel.displayLabel,
                        otp.senderLabel,
                        "Expires in ${formatOtpCountdown(item.codeExpiresAtMs)}"
                    ).joinToString(" · "),
                    style = UniSyncCaption,
                    color = c.text.secondary
                )
            } else {
                SelectionContainer { Text(text, style = MaterialTheme.typography.bodyLarge, color = c.text.primary) }
            }
        }

        else -> {
            if (kind == ClipKind.URL && !item.urlTitle.isNullOrBlank()) {
                Text(item.urlTitle, style = MaterialTheme.typography.titleSmall, color = c.text.primary)
            }
            SelectionContainer {
                Text(text, style = MaterialTheme.typography.bodyLarge, color = c.text.primary)
            }
            val jsonSummary = remember(text) {
                if (kind == ClipKind.TEXT) summarizeJsonLocally(text) else null
            }
            if (jsonSummary != null) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp)
                ) {
                    UniSyncPill("${jsonSummary.kind} · ${jsonSummary.count}", style = PillStyle.ACCENT, uppercase = false)
                    TextButton(
                        onClick = { onCopyValue(jsonSummary.pretty) },
                        modifier = Modifier.heightIn(min = 48.dp)
                    ) { Text("Copy pretty JSON", color = c.accent.fg) }
                }
            }
            if (kind == ClipKind.TEXT || kind == ClipKind.RICH) {
                Text(textStats(text), style = UniSyncCaption, color = c.text.tertiary)
            }
        }
    }
}

/**
 * Detail / edit sheet — `ModalBottomSheet` with 28 dp top radius (DESIGN.md §10.3).
 * Text-like clips can be edited inline; rich/code clips include "Copy as plain text".
 */
@OptIn(ExperimentalMaterial3Api::class, ExperimentalLayoutApi::class)
@Composable
fun ClipDetailSheet(
    item: PasteItem,
    thisDeviceId: String?,
    onDismiss: () -> Unit,
    onCopy: () -> Unit,
    onCopyPlain: () -> Unit,
    onShare: () -> Unit,
    onOpen: () -> Unit,
    onSave: () -> Unit,
    onTogglePin: () -> Unit,
    onDelete: () -> Unit,
    onSaveEdit: suspend (String) -> Boolean,
    onUpdateTags: (List<String>) -> Unit,
    onViewImage: (() -> Unit) -> Unit,
    attachmentRequest: AttachmentRequest?,
    onRequestAttachment: (AttachmentRequest) -> Unit,
    onCopyValue: (String) -> Unit,
    onActivateEntity: (DetectedEntity) -> Unit = {},
    onBurnOtp: (() -> Unit)? = null,
    onDismissOtp: (() -> Unit)? = null,
    onMuteOtpSender: (() -> Unit)? = null,
    maskCodes: Boolean = false,
    receiptState: DeliveryReceiptState = DeliveryReceiptState.Local,
    onOpenReceipts: (() -> Unit)? = null,
    onCopyCleanUrl: (() -> Unit)? = null,
    onRaiseDownloadLimit: (() -> Unit)? = null,
    initialImage: Int = 0,
    deleteCodeAfterCopy: Boolean = false,
    workspaceActions: @Composable () -> Unit = {}
) {
    val c = UniSyncTheme.colors
    val kind = item.kind()
    val burnOtp = onBurnOtp?.takeIf { item.codeCanBeBurned }
    val deletesOnCopy = item.codeCanBeBurned && deleteCodeAfterCopy
    var confirmCopyAndDelete by remember(item.id, deletesOnCopy) { mutableStateOf(false) }
    var confirmCodeDeletion by remember(item.id, burnOtp != null) { mutableStateOf(false) }
    var confirmRemoveLabel by remember(item.id, item.isOtp) { mutableStateOf(false) }
    val editable = kind == ClipKind.TEXT || kind == ClipKind.CODE || kind == ClipKind.RICH || kind == ClipKind.URL
    val supportsPlainCopy = !item.isOtp && !item.isAttachment && (item.clipboardHtml != null || kind == ClipKind.RICH || kind == ClipKind.CODE)
    val edit = viewModel<ClipEditDraft>()
    val editing = editable && edit.isEditing(item.id)
    val needsFullText = remember(item.id, item.updatedMs) {
        !item.isAttachment && !item.previewIsWholeText
    }
    // Keyed on the clip only, so a pin or tag from another device doesn't close an edit.
    var fullTextReady by remember(item.id) { mutableStateOf(!needsFullText) }
    var fullTextFailed by remember(item.id) { mutableStateOf(false) }
    var fullTextRetry by remember(item.id) { mutableIntStateOf(0) }
    var fullText by remember(item.id) { mutableStateOf(item.displayText()) }
    // The clip version [fullText] was read from. Saving waits until a newer one has been compared.
    var fullTextMs by remember(item.id) { mutableStateOf<Long?>(null) }
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    val remote = thisDeviceId != null && item.originDeviceId != thisDeviceId

    LaunchedEffect(item.id, item.updatedMs, fullTextRetry) {
        fullTextFailed = false
        if (!needsFullText) {
            fullText = item.displayText()
            fullTextReady = true
            fullTextMs = item.updatedMs
        } else {
            val hydrated = withContext(Dispatchers.IO) {
                runCatching { UniSyncBridge.itemText(item.id)?.text }.getOrNull()
            }
            if (!hydrated.isNullOrEmpty()) {
                fullText = hydrated
                fullTextReady = true
                fullTextMs = item.updatedMs
            } else {
                fullTextReady = false
                fullTextFailed = true
            }
        }
    }

    ModalBottomSheet(
        onDismissRequest = {
            // A save under way still needs the draft in case it fails.
            if (!edit.saving) edit.stop()
            onDismiss()
        },
        sheetState = sheetState,
        properties = ModalBottomSheetProperties(
            securePolicy = if (item.isOtp) SecureFlagPolicy.SecureOn else SecureFlagPolicy.Inherit
        ),
        shape = RoundedCornerShape(topStart = 28.dp, topEnd = 28.dp),
        containerColor = c.surface.base,
        contentColor = c.text.primary,
        scrimColor = c.scrim,
        dragHandle = { BottomSheetDefaults.DragHandle(color = c.border.control) }
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .imePadding()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 16.dp)
                .navigationBarsPadding(),
            verticalArrangement = Arrangement.spacedBy(12.dp)
        ) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                Icon(kindIcon(kind), null, tint = kindTint(kind), modifier = Modifier.size(24.dp))
                Column(Modifier.weight(1f)) {
                    Text(kind.label, Modifier.asHeading(), style = MaterialTheme.typography.titleMedium, color = c.text.primary)
                    Text(
                        text = listOfNotNull(
                            item.sourceAppName,
                            if (remote) "↓ ${item.originDeviceName}" else "This phone",
                            absoluteTime(item.updatedMs)
                        ).joinToString(" · "),
                        style = UniSyncCaption,
                        color = c.text.tertiary
                    )
                }
                DeliveryReceiptBadge(state = receiptState, onClick = onOpenReceipts)
                if (!item.isOtp) UniSyncIconButton(
                    icon = UniSyncIcons.Pin,
                    contentDescription = if (item.isPinned) "Unpin" else "Pin",
                    onClick = onTogglePin,
                    tint = if (item.isPinned) c.accent.fg else c.text.secondary
                )
            }

            DetailBody(
                item = item,
                initialImage = initialImage,
                resolvedText = fullText,
                kind = kind,
                editing = editing,
                draft = edit.text,
                onDraftChange = { if (!edit.saving) edit.text = it },
                onViewImage = onViewImage,
                onCopyValue = onCopyValue,
                maskCodes = maskCodes
            )

            if (fullTextFailed) {
                TextButton(
                    onClick = { fullTextRetry++ },
                    modifier = Modifier.heightIn(min = 48.dp)
                ) { Text("Couldn't load the full text · Retry") }
            }
            if (editing && fullTextReady && edit.conflictsWith(fullText)) {
                ClipEditConflict(
                    onKeepMine = { edit.keepMine(fullText) },
                    onUseTheirs = { edit.start(item.id, fullText) }
                )
            }

            if (!editing) {
                org.unisync.android.ui.screens.ClipSpaceControls(item.id, onDismiss)
                FlowRow { workspaceActions() }
            }

            item.detectedEntities
                .filter { it.kind == DetectedEntityKind.JWT }
                .forEach { jwtEntity -> JwtDecodedClaimsCard(jwtEntity) }

            SmartEntityChipsRow(
                entities = item.detectedEntities,
                onActivate = onActivateEntity
            )

            if (!editing) {
                ClipTags(item, onUpdateTags)
            }

            if (editing) {
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Button(
                        onClick = { edit.save(onSaveEdit) },
                        enabled = !edit.saving && fullTextMs == item.updatedMs && !edit.conflictsWith(fullText) &&
                            edit.text.isNotBlank() && edit.text != fullText,
                        modifier = Modifier
                            .weight(1f)
                            .heightIn(min = 48.dp),
                        shape = CircleShape,
                        colors = ButtonDefaults.buttonColors(
                            containerColor = c.accent.solid,
                            contentColor = c.accent.onSolid
                        )
                    ) { Text(if (edit.saving) "Saving…" else "Save changes") }
                    OutlinedButton(
                        onClick = edit::stop,
                        enabled = !edit.saving,
                        modifier = Modifier.heightIn(min = 48.dp),
                        shape = CircleShape
                    ) { Text("Cancel") }
                }
            } else {
                Button(
                    onClick = if (deletesOnCopy) ({ confirmCopyAndDelete = true }) else onCopy,
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = 48.dp),
                    shape = CircleShape,
                    colors = if (deletesOnCopy) {
                        ButtonDefaults.buttonColors(c.surface.overlay, c.status.danger.fg)
                    } else {
                        ButtonDefaults.buttonColors(c.accent.solid, c.accent.onSolid)
                    }
                ) {
                    Icon(UniSyncIcons.Copy, null, modifier = Modifier.size(18.dp))
                    Spacer(Modifier.size(8.dp))
                    Text(when {
                        deletesOnCopy -> "Copy and delete"
                        item.isOtp -> "Copy code"
                        item.isAttachment -> "Copy ${kind.label.lowercase()}"
                        else -> "Copy"
                    })
                }
                if (deletesOnCopy) {
                    Text(
                        "Your settings delete this code after copying.",
                        style = MaterialTheme.typography.bodySmall,
                        color = c.text.secondary
                    )
                }
                if (kind == ClipKind.URL && hasTrackingParams(fullText)) {
                    OutlinedButton(
                        onClick = {
                            if (onCopyCleanUrl != null) onCopyCleanUrl()
                            else onCopyValue(cleanTrackingUrl(fullText))
                        },
                        modifier = Modifier
                            .fillMaxWidth()
                            .heightIn(min = 48.dp),
                        shape = CircleShape
                    ) {
                        Icon(UniSyncIcons.Copy, null, modifier = Modifier.size(18.dp))
                        Spacer(Modifier.size(8.dp))
                        Text("Copy clean URL", color = c.accent.fg)
                    }
                }
                if (supportsPlainCopy) {
                    OutlinedButton(
                        onClick = onCopyPlain,
                        modifier = Modifier
                            .fillMaxWidth()
                            .heightIn(min = 48.dp),
                        shape = CircleShape
                    ) {
                        Icon(UniSyncIcons.TypeText, null, modifier = Modifier.size(18.dp))
                        Spacer(Modifier.size(8.dp))
                        Text("Copy as plain text", color = c.text.primary)
                    }
                }
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp), modifier = Modifier.fillMaxWidth()) {
                    OutlinedButton(
                        onClick = onShare,
                        modifier = Modifier
                            .weight(1f)
                            .heightIn(min = 48.dp),
                        shape = CircleShape
                    ) {
                        Icon(UniSyncIcons.Share, null, modifier = Modifier.size(18.dp))
                        Spacer(Modifier.size(8.dp))
                        Text("Share")
                    }
                    if (item.isAttachment) {
                        OutlinedButton(
                            onClick = onOpen,
                            modifier = Modifier
                                .weight(1f)
                                .heightIn(min = 48.dp),
                            shape = CircleShape
                        ) {
                            Text("Open")
                        }
                        OutlinedButton(
                            onClick = onSave,
                            modifier = Modifier
                                .weight(1f)
                                .heightIn(min = 48.dp),
                            shape = CircleShape
                        ) {
                            Text("Save as")
                        }
                    } else if (editable) {
                        OutlinedButton(
                            onClick = { edit.start(item.id, fullText) },
                            enabled = fullTextReady,
                            modifier = Modifier
                                .weight(1f)
                                .heightIn(min = 48.dp),
                            shape = CircleShape
                        ) {
                            Icon(UniSyncIcons.Edit, null, modifier = Modifier.size(18.dp))
                            Spacer(Modifier.size(8.dp))
                            Text("Edit")
                        }
                    }
                }
                if (item.isAttachment) {
                    when {
                        attachmentRequest != null -> Text(
                            "Waiting for the original from your devices…",
                            style = MaterialTheme.typography.bodySmall,
                            color = c.text.secondary
                        )
                        item.keptOffline -> UniSyncPill("Kept offline", style = PillStyle.SUCCESS)
                        else -> Text(
                            "Keep offline saves a copy on this device for later.",
                            style = MaterialTheme.typography.bodySmall,
                            color = c.text.secondary
                        )
                    }
                    FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        if (!item.blobCached) {
                            TextButton(
                                enabled = attachmentRequest == null,
                                onClick = { onRequestAttachment(AttachmentRequest.DOWNLOAD) },
                                modifier = Modifier.heightIn(min = 48.dp)
                            ) { Text("Download now") }
                        }
                        if (!item.keptOffline) {
                            TextButton(
                                enabled = attachmentRequest == null,
                                onClick = { onRequestAttachment(AttachmentRequest.KEEP_OFFLINE) },
                                modifier = Modifier.heightIn(min = 48.dp)
                            ) { Text("Keep offline") }
                        }
                        if (!item.blobCached && onRaiseDownloadLimit != null) {
                            TextButton(
                                enabled = attachmentRequest == null,
                                onClick = onRaiseDownloadLimit,
                                modifier = Modifier.heightIn(min = 48.dp)
                            ) { Text(raiseDownloadLimitLabel(item.totalSizeBytes)) }
                        }
                    }
                }
                if (item.isOtp) {
                    if (onDismissOtp != null) {
                        OutlinedButton(
                            onClick = { confirmRemoveLabel = true },
                            modifier = Modifier
                                .fillMaxWidth()
                                .heightIn(min = 48.dp),
                            shape = CircleShape
                        ) {
                            Text("Remove code label", color = c.text.secondary)
                        }
                    }
                    if (onMuteOtpSender != null) {
                        TextButton(
                            onClick = onMuteOtpSender,
                            modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp)
                        ) { Text("Mute this sender", color = c.text.secondary) }
                    }
                }
                HorizontalDivider(color = c.border.subtle)
                TextButton(
                    onClick = if (burnOtp != null) ({ confirmCodeDeletion = true }) else onDelete,
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = 48.dp)
                ) {
                    Icon(UniSyncIcons.Delete, null, tint = c.status.danger.fg, modifier = Modifier.size(18.dp))
                    Spacer(Modifier.size(8.dp))
                    Text(if (burnOtp != null) "Delete code" else "Delete clip", color = c.status.danger.fg)
                }
            }
            Spacer(Modifier.height(8.dp))
        }
        if (confirmCopyAndDelete && deletesOnCopy) {
            ConfirmCopyAndDeleteCode(onCopy) { confirmCopyAndDelete = false }
        }
        if (confirmCodeDeletion && burnOtp != null) {
            ConfirmDialog(
                title = "Delete this code?",
                text = "UniSync will permanently delete this code from this device and paired devices.",
                confirmLabel = "Delete permanently",
                onConfirm = burnOtp,
                onDismiss = { confirmCodeDeletion = false }
            )
        }
        if (confirmRemoveLabel && onDismissOtp != null) {
            ConfirmDialog(
                title = "Remove code label?",
                text = "The text will appear as a regular clip without code masking or automatic expiry on your devices.",
                confirmLabel = "Remove label",
                onConfirm = onDismissOtp,
                onDismiss = { confirmRemoveLabel = false }
            )
        }
    }
}

internal fun parseClipTags(draft: String): List<String> =
    draft.split(',').map { it.trim() }.filter { it.isNotEmpty() }.distinct()

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun ClipTags(item: PasteItem, onUpdateTags: (List<String>) -> Unit) {
    // Keep the draft on failure. A successful write refreshes the current tags.
    var draft by remember(item.id, item.tags) { mutableStateOf<String?>(null) }
    val text = draft
    if (text == null) {
        FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            item.tags.forEach { UniSyncPill(it, uppercase = false, modifier = Modifier.align(Alignment.CenterVertically)) }
            TextButton(onClick = { draft = item.tags.joinToString(", ") }) {
                Icon(UniSyncIcons.Tag, null, modifier = Modifier.size(16.dp))
                Spacer(Modifier.size(6.dp))
                Text(if (item.tags.isEmpty()) "Add tags" else "Edit tags")
            }
        }
    } else {
        OutlinedTextField(
            value = text,
            onValueChange = { draft = it },
            singleLine = true,
            label = { Text("Comma-separated tags") },
            colors = uniSyncFieldColors(),
            modifier = Modifier.fillMaxWidth()
        )
        val tags = parseClipTags(text)
        Row {
            TextButton(onClick = { draft = null }) { Text("Cancel") }
            TextButton(enabled = tags != item.tags, onClick = { onUpdateTags(tags) }) {
                Text(if (tags.isEmpty()) "Remove all tags" else "Save tags")
            }
        }
    }
}
