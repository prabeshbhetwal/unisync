package org.unisync.android.ime

import android.content.ClipDescription
import android.content.ClipboardManager
import android.content.Context
import android.content.res.Configuration
import android.inputmethodservice.InputMethodService
import android.os.Build
import android.view.Gravity
import android.view.View
import android.view.ViewOutlineProvider
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputMethodManager
import android.widget.HorizontalScrollView
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import android.widget.Toast
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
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
import org.unisync.android.R
import org.unisync.android.clipboard.CaptureResult
import org.unisync.android.clipboard.ClipboardCapture
import org.unisync.android.clipboard.ClipboardFiles
import org.unisync.android.clipboard.canAutoCaptureFromDefaultIme
import org.unisync.android.clipboard.canAutoCaptureInService
import org.unisync.android.clipboard.clipboardManager
import org.unisync.android.clipboard.copyAttachments
import org.unisync.android.nativebridge.DeliveryReceiptState
import org.unisync.android.nativebridge.EngineStatus
import org.unisync.android.nativebridge.PasteItem
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.service.UniSyncForegroundService
import org.unisync.android.ui.state.ClipKind
import org.unisync.android.ui.state.ImageThumbnailCache
import org.unisync.android.ui.state.buildE2eeChip
import org.unisync.android.ui.state.cleanTrackingUrl
import org.unisync.android.ui.state.computeDeliveryReceiptState
import org.unisync.android.ui.state.displayText
import org.unisync.android.ui.state.formatBytes
import org.unisync.android.ui.state.formatOtpCode
import org.unisync.android.ui.state.formatOtpCountdown
import org.unisync.android.ui.state.hasTrackingParams
import org.unisync.android.ui.state.isUniSyncKeyboardDefault
import org.unisync.android.ui.state.kind
import org.unisync.android.ui.state.maskOtpCode
import org.unisync.android.ui.state.middleTruncate
import org.unisync.android.ui.state.parseColorClip
import org.unisync.android.ui.state.relativeTime
import org.unisync.android.ui.state.urlDomain
import org.unisync.android.ui.theme.UniSyncExtendedColors
import org.unisync.android.ui.theme.UniSyncPrefs
import java.util.Locale

/**
 * Layer 2: Built-in UniSync Clipboard Switcher Keyboard (IME), restyled with the Encrypted Precision
 * tokens and the user's Dark/Light + accent choice (`UniSyncPrefs`).
 *
 * Designed as a fast secondary clipboard-picker keyboard: switch to it from any text field to browse
 * and paste your Circle history (or Grab the current clipboard), then tap `⌨` to return in one tap
 * to your typing keyboard.
 */
class UniSyncImeService : InputMethodService() {

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main)

    private var colors: UniSyncExtendedColors? = null
    private var clipStripRow: LinearLayout? = null
    private var otpBannerContainer: LinearLayout? = null
    private var listContainer: LinearLayout? = null
    private var chipRow: LinearLayout? = null
    private var e2eeLabel: TextView? = null
    private var showPinned = false
    private var refreshJob: Job? = null
    private val clipboardListener = ClipboardManager.OnPrimaryClipChangedListener {
        // Only one observer reads a change. Keep the IME as the fallback when sync isn't running.
        if (!UniSyncForegroundService.observingClipboard) captureCurrentClipboard()
    }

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

    private fun returnToPreviousKeyboard() {
        val switched = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            runCatching { switchToPreviousInputMethod() }.getOrDefault(false)
        } else {
            false
        }
        if (!switched) {
            showKeyboardPicker()
        }
    }

    private fun showKeyboardPicker() {
        val imm = getSystemService(Context.INPUT_METHOD_SERVICE) as InputMethodManager
        imm.showInputMethodPicker()
    }

    private fun buildRoot(c: UniSyncExtendedColors): View {
        colors = c
        val ripple = c.accent.ring.argb()
        val root = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setBackgroundColor(c.surface.base.argb())
        }
        // Respect bottom gesture-bar / navigation bar insets so cards aren't hidden behind system bars.
        ViewCompat.setOnApplyWindowInsetsListener(root) { v, insets ->
            val navBottom = insets.getInsets(WindowInsetsCompat.Type.navigationBars()).bottom
            v.setPadding(v.paddingLeft, v.paddingTop, v.paddingRight, navBottom)
            insets
        }
        root.addView(hairline(c.border.subtle.argb()))

        // Header: mark · UniSync · E2EE status · Grab · 1-tap previous keyboard switcher
        val header = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(dp(12), dp(4), dp(8), dp(4))
        }
        header.addView(ImageView(this).apply {
            setImageResource(R.drawable.unisync_mark)
            importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
            layoutParams = LinearLayout.LayoutParams(dp(28), dp(28))
        })
        val titleCol = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(dp(10), 0, dp(8), 0)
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
                returnToPreviousKeyboard()
            }.apply {
                minWidth = dp(48)
                contentDescription = "Return to previous keyboard. Long-press to choose keyboard."
                setOnLongClickListener {
                    showKeyboardPicker()
                    true
                }
                layoutParams = LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.WRAP_CONTENT,
                    LinearLayout.LayoutParams.WRAP_CONTENT
                ).apply { leftMargin = dp(8) }
            }
        )
        root.addView(header)

        // 44 dp UniSync IME quick clip strip with circular receipt tint dots and dynamic smart chips
        val stripRow = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            minimumHeight = dp(44)
            setPadding(dp(10), 0, dp(10), 0)
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT,
                dp(44)
            )
        }
        clipStripRow = stripRow
        root.addView(hairline(c.border.subtle.argb()))
        root.addView(HorizontalScrollView(this).apply {
            isHorizontalScrollBarEnabled = false
            isFillViewport = false
            setBackgroundColor(c.surface.base.argb())
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT,
                dp(44)
            )
            addView(stripRow)
        })
        root.addView(hairline(c.border.subtle.argb()))

        // Active OTP 1-tap insertion banner (shown whenever an unexpired OTP is available)
        val otpBanner = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(dp(12), dp(4), dp(12), dp(4))
            visibility = View.GONE
        }
        otpBannerContainer = otpBanner
        root.addView(otpBanner)

        // Filter chips: Recent · Pinned (>= 48 dp touch height)
        val chips = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            setPadding(dp(12), dp(2), dp(12), dp(6))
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
                text, 13f,
                if (selected) c.accent.fg.argb() else c.text.secondary.argb(),
                bold = selected
            ).apply {
                gravity = Gravity.CENTER
                minHeight = dp(48)
                minWidth = dp(48)
                setPadding(dp(16), dp(8), dp(16), dp(8))
                background = rippleBg(
                    if (selected) c.accent.subtle.argb() else c.surface.overlay.argb(),
                    10f,
                    if (selected) c.accent.border.argb() else c.border.default.argb(),
                    c.accent.ring.argb()
                )
                isClickable = true
                isFocusable = true
                contentDescription = "$text clips" + if (selected) ", selected" else ""
                setOnClickListener {
                    showPinned = pinned
                    rebuildChips(c)
                    refreshItems()
                }
            }
            row.addView(
                chip,
                LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.WRAP_CONTENT,
                    LinearLayout.LayoutParams.WRAP_CONTENT
                ).apply { rightMargin = dp(8) }
            )
        }
    }

    private fun captureCurrentClipboard(announce: Boolean = false) {
        if (!announce && !canAutoCaptureInService(this)) return
        if (!isUniSyncKeyboardDefault(this)) {
            if (announce) {
                Toast.makeText(
                    this,
                    "Switch to UniSync Clipboard Keyboard to grab, or use the Quick Settings tile.",
                    Toast.LENGTH_SHORT
                ).show()
            }
            return
        }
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
                else -> ClipboardCapture.capture(this@UniSyncImeService, clip, "UniSync keyboard") {
                    announce || (canAutoCaptureInService(this@UniSyncImeService) &&
                        isUniSyncKeyboardDefault(this@UniSyncImeService))
                }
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
                withContext(Dispatchers.IO) {
                    runCatching { UniSyncBridge.promoteItem(item.id) }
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
            val (status, items, activeOtps) = withContext(Dispatchers.IO) {
                val s = UniSyncBridge.status.value ?: runCatching { UniSyncBridge.getStatus() }.getOrNull()
                val list = runCatching { UniSyncBridge.searchItems("", showPinned, 30) }.getOrDefault(emptyList())
                val otps = runCatching { UniSyncBridge.listActiveOtps() }.getOrDefault(emptyList())
                Triple(s, list, otps)
            }
            val relayActive = UniSyncBridge.relayConfigured.value ||
                status?.relayConfigured == true ||
                UniSyncPrefs.relayActive(this@UniSyncImeService)
            val chip = buildE2eeChip(status, syncing = false, relayConfigured = relayActive)
            e2eeLabel?.text = chip.label
            renderClipStrip(c, status, items, activeOtps)
            renderActiveOtpBanner(c, activeOtps)
            renderItems(c, status, items)
        }
    }

    private fun attachmentShortKind(item: PasteItem): String {
        val ext = item.fileName?.substringAfterLast('.', "")
            ?.takeIf { it.isNotBlank() && it.length <= 5 }
            ?.uppercase(Locale.ROOT)
        if (ext != null) return ext
        return if (item.kind() == ClipKind.IMAGE) "IMG" else "File"
    }

    private fun renderClipStrip(
        c: UniSyncExtendedColors,
        status: EngineStatus?,
        items: List<PasteItem>,
        activeOtps: List<PasteItem>
    ) {
        val row = clipStripRow ?: return
        row.removeAllViews()
        val now = System.currentTimeMillis()
        val peers = status?.peers.orEmpty()
        val thisDeviceId = status?.deviceId?.takeIf { it.isNotEmpty() }
        val maskedOtp = UniSyncPrefs.otpMaskByDefault(this)

        val prioritized = buildList {
            activeOtps.firstOrNull { it.otpInfo != null && !it.isExpired(now) }?.let { add(it) }
            items.forEach { candidate ->
                if (!candidate.isExpired(now) && none { it.id == candidate.id }) {
                    add(candidate)
                }
            }
        }.take(6)

        if (prioritized.isEmpty()) {
            row.addView(
                imeLabel("Copy on any Circle device — clips appear here", 11.5f, c.text.tertiary.argb())
            )
            return
        }

        prioritized.forEach { item ->
            val kind = item.kind()
            val receiptState = computeDeliveryReceiptState(item, peers, thisDeviceId)
            val text = item.displayText()
            val chipView = when {
                kind == ClipKind.OTP && item.otpInfo != null -> {
                    val otp = item.otpInfo
                    val shown = if (maskedOtp) maskOtpCode(otp.code) else formatOtpCode(otp.code)
                    imeStripChip(
                        colors = c,
                        receiptState = receiptState,
                        primaryText = shown,
                        smartTag = "Burn",
                        smartTagColor = c.status.success.fg.argb(),
                        mono = true,
                        accentFill = true,
                        contentDescriptionText = "Insert and burn verification code $shown"
                    ) {
                        if (currentInputConnection?.commitText(otp.normalizedCode, 1) == true) {
                            scope.launch(Dispatchers.IO) {
                                runCatching { UniSyncBridge.consumeOtp(item.id, burn = true) }
                            }
                            Toast.makeText(this@UniSyncImeService, "Code inserted & burned", Toast.LENGTH_SHORT).show()
                            refreshItems()
                        }
                    }
                }

                kind == ClipKind.COLOR -> {
                    val parsed = parseColorClip(text)
                    val hex = parsed?.hex ?: text.trim().take(12)
                    imeStripChip(
                        colors = c,
                        receiptState = receiptState,
                        primaryText = hex,
                        swatchColor = parsed?.color?.argb(),
                        mono = true,
                        contentDescriptionText = "Insert color $hex"
                    ) {
                        if (currentInputConnection?.commitText(hex, 1) == true) {
                            scope.launch(Dispatchers.IO) {
                                runCatching { UniSyncBridge.promoteItem(item.id) }
                            }
                        }
                    }
                }

                item.isAttachment && !item.blobCached -> {
                    val ext = attachmentShortKind(item)
                    imeStripChip(
                        colors = c,
                        receiptState = DeliveryReceiptState.SizeLimit,
                        primaryText = "Download $ext",
                        contentDescriptionText = "Download ${item.fileName ?: ext}"
                    ) {
                        pasteAttachment(item)
                    }
                }

                kind == ClipKind.URL && hasTrackingParams(text) -> {
                    val cleaned = cleanTrackingUrl(text)
                    imeStripChip(
                        colors = c,
                        receiptState = receiptState,
                        primaryText = urlDomain(cleaned),
                        smartTag = "Clean",
                        smartTagColor = c.accent.fg.argb(),
                        contentDescriptionText = "Insert clean URL for ${urlDomain(cleaned)}"
                    ) {
                        if (currentInputConnection?.commitText(cleaned, 1) == true) {
                            scope.launch(Dispatchers.IO) {
                                runCatching { UniSyncBridge.promoteItem(item.id) }
                            }
                        }
                    }
                }

                item.isAttachment -> {
                    imeStripChip(
                        colors = c,
                        receiptState = receiptState,
                        primaryText = middleTruncate(item.fileName ?: attachmentShortKind(item), 18),
                        contentDescriptionText = "Insert ${item.fileName ?: kind.label}"
                    ) {
                        pasteAttachment(item)
                    }
                }

                else -> {
                    val preview = text.replace('\n', ' ').trim().take(20)
                    imeStripChip(
                        colors = c,
                        receiptState = receiptState,
                        primaryText = preview.ifEmpty { kind.label },
                        mono = kind == ClipKind.CODE,
                        contentDescriptionText = "Insert $preview"
                    ) {
                        if (currentInputConnection?.commitText(item.previewText, 1) == true) {
                            scope.launch(Dispatchers.IO) {
                                runCatching { UniSyncBridge.promoteItem(item.id) }
                            }
                        }
                    }
                }
            }
            row.addView(chipView)
        }
    }

    private fun renderActiveOtpBanner(c: UniSyncExtendedColors, activeOtps: List<PasteItem>) {
        val banner = otpBannerContainer ?: return
        banner.removeAllViews()
        val now = System.currentTimeMillis()
        val otpItem = activeOtps.firstOrNull { it.otpInfo != null && !it.isExpired(now) }
        val otp = otpItem?.otpInfo
        if (otpItem == null || otp == null) {
            banner.visibility = View.GONE
            return
        }
        banner.visibility = View.VISIBLE
        val masked = UniSyncPrefs.otpMaskByDefault(this)
        val displayCode = if (masked) maskOtpCode(otp.code) else formatOtpCode(otp.code)
        val service = otp.serviceName?.takeIf { it.isNotBlank() } ?: "Verification code"
        val countdown = formatOtpCountdown(otpItem.expiresAtMs, now)

        val chip = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            minimumHeight = dp(48)
            setPadding(dp(14), dp(8), dp(14), dp(8))
            background = rippleBg(c.accent.subtle.argb(), 12f, c.accent.border.argb(), c.accent.ring.argb())
            isClickable = true
            isFocusable = true
            contentDescription = "Insert $service code $displayCode, expires in $countdown"
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT,
                LinearLayout.LayoutParams.WRAP_CONTENT
            )
            setOnClickListener {
                val inserted = currentInputConnection?.commitText(otp.normalizedCode, 1) == true
                if (inserted) {
                    val burn = UniSyncPrefs.otpBurnAfterPaste(this@UniSyncImeService)
                    scope.launch(Dispatchers.IO) {
                        runCatching { UniSyncBridge.consumeOtp(otpItem.id, burn = burn) }
                    }
                    Toast.makeText(
                        this@UniSyncImeService,
                        if (burn) "Code inserted & burned" else "Code inserted",
                        Toast.LENGTH_SHORT
                    ).show()
                    refreshItems()
                }
            }
        }
        val leftCol = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
        }
        leftCol.addView(
            imeLabel("$service · ${otp.channel.displayLabel} · $countdown", 11f, c.accent.fg.argb(), bold = true)
        )
        leftCol.addView(
            imeLabel(displayCode, 16f, c.text.primary.argb(), bold = true, mono = true)
        )
        chip.addView(leftCol)
        chip.addView(imeLabel("Insert", 12.5f, c.accent.fg.argb(), bold = true))
        banner.addView(chip)
    }

    private fun renderItems(c: UniSyncExtendedColors, status: EngineStatus?, items: List<PasteItem>) {
        val container = listContainer ?: return
        container.removeAllViews()
        if (items.isEmpty()) {
            container.addView(
                imeLabel(
                    if (showPinned) "No pinned clips yet." else "Tap Grab to add the current clipboard.",
                    13f, c.text.secondary.argb()
                ).apply { setPadding(dp(4), dp(24), dp(4), dp(24)) }
            )
            return
        }
        val now = System.currentTimeMillis()
        val peers = status?.peers.orEmpty()
        val thisDeviceId = status?.deviceId?.takeIf { it.isNotEmpty() }
        items.forEach { item ->
            val receiptState = computeDeliveryReceiptState(item, peers, thisDeviceId)
            container.addView(buildCard(c, item, now, receiptState))
        }
    }

    private fun buildCard(
        c: UniSyncExtendedColors,
        item: PasteItem,
        now: Long,
        receiptState: DeliveryReceiptState
    ): View {
        val kind = item.kind()
        val text = item.displayText()
        val card = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            minimumHeight = dp(48)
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
                if (item.isAttachment) {
                    pasteAttachment(item)
                } else if (item.otpInfo != null) {
                    if (currentInputConnection?.commitText(item.otpInfo.normalizedCode, 1) == true) {
                        val burn = UniSyncPrefs.otpBurnAfterPaste(this@UniSyncImeService)
                        scope.launch(Dispatchers.IO) {
                            runCatching { UniSyncBridge.consumeOtp(item.id, burn = burn) }
                        }
                    }
                } else if (currentInputConnection?.commitText(item.previewText, 1) == true) {
                    scope.launch(Dispatchers.IO) {
                        runCatching { UniSyncBridge.promoteItem(item.id) }
                    }
                }
            }
            // Long-press = pin / unpin (await JNI completion before refreshing UI).
            setOnLongClickListener {
                val nextPinned = !item.isPinned
                scope.launch {
                    val ok = withContext(Dispatchers.IO) {
                        runCatching { UniSyncBridge.setPinned(item.id, nextPinned).optBoolean("ok", true) }
                            .getOrDefault(false)
                    }
                    Toast.makeText(
                        this@UniSyncImeService,
                        when {
                            !ok -> "Couldn't update pin"
                            nextPinned -> "Pinned"
                            else -> "Unpinned"
                        },
                        Toast.LENGTH_SHORT
                    ).show()
                    refreshItems()
                }
                true
            }
        }
        val tint = when (kind) {
            ClipKind.OTP -> c.accent.fg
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
        val metaRow = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT,
                LinearLayout.LayoutParams.WRAP_CONTENT
            )
        }
        metaRow.addView(
            imeLabel(meta, 10f, tint, bold = true).apply {
                layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
            }
        )
        metaRow.addView(
            ReceiptDotView(this, receiptState, c.receipt).apply {
                layoutParams = LinearLayout.LayoutParams(dp(12), dp(12)).apply { leftMargin = dp(6) }
            }
        )
        card.addView(metaRow)

        val body: View = when (kind) {
            ClipKind.OTP -> {
                val otp = item.otpInfo
                val masked = UniSyncPrefs.otpMaskByDefault(this)
                val codeText = otp?.let { if (masked) maskOtpCode(it.code) else formatOtpCode(it.code) } ?: text
                val label = listOfNotNull(
                    otp?.serviceName,
                    otp?.channel?.displayLabel,
                    formatOtpCountdown(item.expiresAtMs, now)
                ).joinToString(" · ")
                LinearLayout(this).apply {
                    orientation = LinearLayout.VERTICAL
                    addView(imeLabel(codeText, 16f, c.text.primary.argb(), bold = true, mono = true))
                    if (label.isNotEmpty()) {
                        addView(imeLabel(label, 11.5f, c.accent.fg.argb()))
                    }
                }
            }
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
            ClipKind.IMAGE -> buildImageBody(c, item)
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

    private fun buildImageBody(c: UniSyncExtendedColors, item: PasteItem): View {
        val row = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        if (!item.thumbnailB64.isNullOrBlank()) {
            val thumbView = ImageView(this).apply {
                scaleType = ImageView.ScaleType.CENTER_CROP
                background = roundedBg(c.surface.overlay.argb(), 8f, c.border.subtle.argb())
                clipToOutline = true
                outlineProvider = ViewOutlineProvider.BACKGROUND
                contentDescription = item.fileName ?: "Image thumbnail"
                layoutParams = LinearLayout.LayoutParams(dp(48), dp(48)).apply { rightMargin = dp(10) }
            }
            row.addView(thumbView)
            scope.launch {
                val bmp = ImageThumbnailCache.decodeThumbnail(item.id, item.thumbnailB64)
                if (bmp != null && !bmp.isRecycled) {
                    thumbView.setImageBitmap(bmp)
                }
            }
        }
        val subtitle = listOfNotNull(
            item.fileName ?: "Image",
            formatBytes(item.totalSizeBytes),
            if (item.blobCached) "On device" else "Download needed"
        ).joinToString(" · ")
        row.addView(
            imeLabel(subtitle, 13f, c.text.secondary.argb()).apply {
                layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
            }
        )
        return row
    }
}
