package org.unisync.android.ime

import android.content.ClipDescription
import android.content.ClipboardManager
import android.content.Context
import android.content.res.Configuration
import android.inputmethodservice.InputMethodService
import android.view.Gravity
import android.view.View
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputMethodManager
import android.widget.HorizontalScrollView
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import android.widget.Toast
import androidx.core.view.inputmethod.EditorInfoCompat
import androidx.core.view.inputmethod.InputConnectionCompat
import androidx.core.view.inputmethod.InputContentInfoCompat
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.unisync.android.nativebridge.PasteItem
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.clipboard.CaptureResult
import org.unisync.android.clipboard.ClipboardCapture
import org.unisync.android.clipboard.ClipboardFiles
import org.unisync.android.clipboard.canAutoCaptureFromDefaultIme
import org.unisync.android.clipboard.clipboardManager
import org.unisync.android.clipboard.copyAttachments
import org.unisync.android.service.UniSyncForegroundService
import org.unisync.android.ui.state.ClipKind
import org.unisync.android.ui.state.buildE2eeChip
import org.unisync.android.ui.state.displayText
import org.unisync.android.ui.state.formatBytes
import org.unisync.android.ui.state.kind
import org.unisync.android.ui.state.isUniSyncKeyboardDefault
import org.unisync.android.ui.state.middleTruncate
import org.unisync.android.ui.state.parseColorClip
import org.unisync.android.ui.state.relativeTime
import org.unisync.android.ui.state.urlDomain
import org.unisync.android.ui.theme.UniSyncExtendedColors
import org.unisync.android.ui.theme.UniSyncPrefs

/**
 * Layer 2: Built-in UniSync Clipboard Keyboard (IME), restyled with the Encrypted Precision
 * tokens and the user's Dark/Light + accent choice (`UniSyncPrefs`).
 *
 * Android allows the current default IME to read the clipboard. Attachment insertion also
 * requires the focused editor to advertise support for that MIME type.
 */
class UniSyncImeService : InputMethodService() {

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main)

    private var colors: UniSyncExtendedColors? = null
    private var listContainer: LinearLayout? = null
    private var chipRow: LinearLayout? = null
    private var e2eeLabel: TextView? = null
    private var showPinned = false
    private var refreshJob: Job? = null
    private val clipboardListener = ClipboardManager.OnPrimaryClipChangedListener { captureCurrentClipboard() }

    private fun systemDark(): Boolean =
        (resources.configuration.uiMode and Configuration.UI_MODE_NIGHT_MASK) == Configuration.UI_MODE_NIGHT_YES

    private fun resolveColors(): UniSyncExtendedColors =
        UniSyncPrefs.resolveColors(this, systemDark())

    override fun onCreateInputView(): View = buildRoot(resolveColors())

    override fun onCreate() {
        super.onCreate()
        clipboardManager(this).addPrimaryClipChangedListener(clipboardListener)
        scope.launch {
            UniSyncBridge.stateVersion.collect {
                if (isInputViewShown) refreshItems()
            }
        }
    }

    override fun onBindInput() {
        super.onBindInput()
        captureCurrentClipboard()
        UniSyncForegroundService.clipboardAccessChanged()
    }

    override fun onStartInput(info: EditorInfo?, restarting: Boolean) {
        super.onStartInput(info, restarting)
        captureCurrentClipboard()
        UniSyncForegroundService.clipboardAccessChanged()
    }

    override fun onStartInputView(info: EditorInfo?, restarting: Boolean) {
        super.onStartInputView(info, restarting)
        val fresh = resolveColors()
        val old = colors
        // Theme or accent changed in Settings since this view was built -> rebuild it.
        if (old != null && (old.isDark != fresh.isDark || old.accentName != fresh.accentName)) {
            setInputView(buildRoot(fresh))
        }
        refreshItems()
    }

    override fun onDestroy() {
        clipboardManager(this).removePrimaryClipChangedListener(clipboardListener)
        scope.cancel()
        super.onDestroy()
    }

    private fun buildRoot(c: UniSyncExtendedColors): View {
        colors = c
        val ripple = c.accent.ring.argb()
        val root = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setBackgroundColor(c.surface.base.argb())
        }
        root.addView(hairline(c.border.subtle.argb()))

        // Header (44 dp): mark · UniSync · E2EE status · Grab · keyboard switcher
        val header = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(dp(12), dp(6), dp(8), dp(6))
        }
        header.addView(MarkView(this, c.brand.from.argb(), c.brand.via.argb(), c.brand.to.argb()).apply {
            layoutParams = LinearLayout.LayoutParams(dp(28), dp(28))
        })
        val titleCol = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(dp(10), 0, 0, 0)
            layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
        }
        titleCol.addView(imeLabel("UniSync", 15f, c.text.primary.argb(), bold = true))
        val e2ee = imeLabel("Local only", 11f, c.e2ee.localOnly.fg.argb())
        e2eeLabel = e2ee
        titleCol.addView(e2ee)
        header.addView(titleCol)

        header.addView(
            pillButton("⚡ Grab", c.accent.onSolid.argb(), c.accent.solid.argb(), null, ripple) {
                captureCurrentClipboard(announce = true)
            }
        )
        header.addView(
            pillButton("⌨", c.text.primary.argb(), c.surface.overlay.argb(), c.border.default.argb(), ripple) {
                val imm = getSystemService(Context.INPUT_METHOD_SERVICE) as InputMethodManager
                imm.showInputMethodPicker()
            }.apply {
                contentDescription = "Switch keyboard"
                layoutParams = LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.WRAP_CONTENT,
                    LinearLayout.LayoutParams.WRAP_CONTENT
                ).apply { leftMargin = dp(8) }
            }
        )
        root.addView(header)

        // Filter chips: Recent · Pinned
        val chips = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            setPadding(dp(12), dp(2), dp(12), dp(8))
        }
        chipRow = chips
        rebuildChips(c)
        root.addView(HorizontalScrollView(this).apply {
            isHorizontalScrollBarEnabled = false
            addView(chips)
        })

        // Clip panel: 264 dp scrollable list of rich cards
        val list = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(dp(12), dp(4), dp(12), dp(12))
        }
        listContainer = list
        root.addView(ScrollView(this).apply {
            layoutParams = LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, dp(264))
            addView(list)
        })

        refreshItems()
        return root
    }

    private fun rebuildChips(c: UniSyncExtendedColors) {
        val row = chipRow ?: return
        row.removeAllViews()
        listOf("Recent" to false, "Pinned" to true).forEach { (text, pinned) ->
            val selected = showPinned == pinned
            val chip = imeLabel(
                text, 12f,
                if (selected) c.accent.fg.argb() else c.text.secondary.argb(),
                bold = selected
            ).apply {
                gravity = Gravity.CENTER
                minHeight = dp(32)
                setPadding(dp(14), 0, dp(14), 0)
                background = rippleBg(
                    if (selected) c.accent.subtle.argb() else c.surface.overlay.argb(),
                    8f,
                    if (selected) c.accent.border.argb() else c.border.default.argb(),
                    c.accent.ring.argb()
                )
                isClickable = true
                contentDescription = "$text clips"
                setOnClickListener {
                    showPinned = pinned
                    rebuildChips(c)
                    refreshItems()
                }
            }
            row.addView(chip, LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT,
                LinearLayout.LayoutParams.WRAP_CONTENT
            ).apply { rightMargin = dp(8) })
        }
    }

    private fun captureCurrentClipboard(announce: Boolean = false) {
        if (!canAutoCaptureFromDefaultIme(UniSyncPrefs.automaticClipboardSync(this), explicit = announce)) return
        if (!isUniSyncKeyboardDefault(this)) return
        if (!UniSyncForegroundService.profileDirectory(this).isDirectory) {
            if (announce) Toast.makeText(this, CaptureResult.UNAVAILABLE.message, Toast.LENGTH_SHORT).show()
            return
        }
        val (clip, readResult) = ClipboardCapture.read(this)
        if (clip == null && !announce) return
        scope.launch {
            if (!canAutoCaptureFromDefaultIme(
                    UniSyncPrefs.automaticClipboardSync(this@UniSyncImeService),
                    explicit = announce
                )
            ) return@launch
            val result = when {
                clip == null -> readResult
                !UniSyncForegroundService.startFromDefaultKeyboard(this@UniSyncImeService, explicit = announce) ->
                    CaptureResult.UNAVAILABLE
                else -> ClipboardCapture.capture(this@UniSyncImeService, clip, "UniSync keyboard")
            }
            if (announce) Toast.makeText(this@UniSyncImeService, result.message, Toast.LENGTH_SHORT).show()
        }
    }

    private fun pasteAttachment(item: PasteItem) {
        val connection = currentInputConnection ?: return
        val editor = currentInputEditorInfo ?: return
        scope.launch {
            try {
                val files = ClipboardFiles.get(this@UniSyncImeService, item)
                if (currentInputConnection !== connection || currentInputEditorInfo !== editor) return@launch
                val file = files.singleOrNull()
                val accepted = file != null && EditorInfoCompat.getContentMimeTypes(editor).any {
                    ClipDescription.compareMimeTypes(file.mimeType, it)
                } && InputConnectionCompat.commitContent(
                    connection,
                    editor,
                    InputContentInfoCompat(
                        file.uri(this@UniSyncImeService),
                        ClipDescription(file.file.name, arrayOf(file.mimeType)),
                        null
                    ),
                    InputConnectionCompat.INPUT_CONTENT_GRANT_READ_URI_PERMISSION,
                    null
                )
                if (!accepted) {
                    copyAttachments(files)
                    Toast.makeText(
                        this@UniSyncImeService,
                        "Copied. Paste in an app that accepts files.",
                        Toast.LENGTH_SHORT
                    ).show()
                }
            } catch (e: CancellationException) {
                throw e
            } catch (_: Exception) {
                Toast.makeText(this@UniSyncImeService, "Couldn't get this attachment", Toast.LENGTH_SHORT).show()
            }
        }
    }

    private fun refreshItems() {
        val c = colors ?: return
        refreshJob?.cancel()
        refreshJob = scope.launch {
            if (!UniSyncForegroundService.awaitEngine()) return@launch
            val (status, items) = withContext(Dispatchers.IO) {
                val s = runCatching { UniSyncBridge.getStatus() }.getOrNull()
                val list = runCatching { UniSyncBridge.searchItems("", showPinned, 30) }.getOrDefault(emptyList())
                s to list
            }
            val chip = buildE2eeChip(status, syncing = false, relayConfigured = false)
            e2eeLabel?.text = chip.label
            renderItems(c, items)
        }
    }

    private fun renderItems(c: UniSyncExtendedColors, items: List<PasteItem>) {
        val container = listContainer ?: return
        container.removeAllViews()
        if (items.isEmpty()) {
            container.addView(
                imeLabel(
                    if (showPinned) "No pinned clips yet." else "Use Grab to add the current clipboard.",
                    13f, c.text.tertiary.argb()
                ).apply { setPadding(dp(4), dp(24), dp(4), dp(24)) }
            )
            return
        }
        val now = System.currentTimeMillis()
        items.forEach { item -> container.addView(buildCard(c, item, now)) }
    }

    private fun buildCard(c: UniSyncExtendedColors, item: PasteItem, now: Long): View {
        val kind = item.kind()
        val text = item.displayText()
        val card = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(dp(12), dp(10), dp(12), dp(10))
            background = rippleBg(c.surface.raised.argb(), 12f, c.border.subtle.argb(), c.accent.ring.argb())
            isClickable = true
            isFocusable = true
            contentDescription = "${kind.label}: ${text.take(60)}"
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT,
                LinearLayout.LayoutParams.WRAP_CONTENT
            ).apply { bottomMargin = dp(8) }
            setOnClickListener {
                if (item.isAttachment) pasteAttachment(item)
                else currentInputConnection?.commitText(item.previewText, 1)
            }
            // Long-press = pin / unpin
            setOnLongClickListener {
                scope.launch(Dispatchers.IO) { runCatching { UniSyncBridge.setPinned(item.id, !item.isPinned) } }
                Toast.makeText(
                    this@UniSyncImeService,
                    if (item.isPinned) "Unpinned" else "Pinned",
                    Toast.LENGTH_SHORT
                ).show()
                refreshItems()
                true
            }
        }
        val tint = when (kind) {
            ClipKind.TEXT -> c.contentType.text
            ClipKind.CODE -> c.contentType.code
            ClipKind.URL -> c.contentType.url
            ClipKind.RICH -> c.contentType.html
            ClipKind.IMAGE -> c.contentType.image
            ClipKind.FILE -> c.contentType.file
            ClipKind.COLOR -> c.contentType.color
        }.argb()
        val meta = buildString {
            append(kind.label.uppercase())
            append("  ·  ").append(item.originDeviceName.ifBlank { "This phone" })
            append("  ·  ").append(relativeTime(item.updatedMs, now))
            if (item.isPinned) append("  ·  Pinned")
        }
        card.addView(imeLabel(meta, 10f, tint, bold = true))

        val body: View = when (kind) {
            ClipKind.CODE -> imeLabel(text.take(240), 12.5f, c.code.fg.argb(), mono = true).apply {
                maxLines = 4
                setPadding(dp(8), dp(6), dp(8), dp(6))
                background = roundedBg(c.code.bg.argb(), 8f)
            }
            ClipKind.URL -> LinearLayout(this).apply {
                orientation = LinearLayout.VERTICAL
                addView(imeLabel(urlDomain(text), 14f, c.text.primary.argb(), bold = true))
                addView(imeLabel(middleTruncate(text.trim(), 48), 12f, c.accent.fg.argb()))
            }
            ClipKind.COLOR -> {
                val parsed = parseColorClip(text)
                LinearLayout(this).apply {
                    orientation = LinearLayout.HORIZONTAL
                    gravity = Gravity.CENTER_VERTICAL
                    addView(View(this@UniSyncImeService).apply {
                        background = roundedBg(parsed?.color?.argb() ?: 0, 8f, c.border.default.argb())
                        layoutParams = LinearLayout.LayoutParams(dp(28), dp(28)).apply { rightMargin = dp(10) }
                    })
                    addView(imeLabel(parsed?.hex ?: text.trim(), 14f, c.text.primary.argb(), mono = true))
                }
            }
            ClipKind.IMAGE -> imeLabel(
                listOfNotNull(item.fileName ?: "Image", formatBytes(item.totalSizeBytes)).joinToString(" · "),
                13f, c.text.secondary.argb()
            )
            ClipKind.FILE -> imeLabel(
                listOfNotNull(
                    middleTruncate(item.fileName ?: text, 32),
                    formatBytes(item.totalSizeBytes),
                    if (item.blobCached) "On device" else "Download needed"
                ).joinToString(" · "),
                13f, c.text.primary.argb()
            )
            ClipKind.TEXT, ClipKind.RICH -> imeLabel(text.take(200), 13f, c.text.primary.argb()).apply { maxLines = 2 }
        }
        body.setPadding(body.paddingLeft, body.paddingTop + dp(6), body.paddingRight, body.paddingBottom)
        card.addView(body)
        return card
    }
}
