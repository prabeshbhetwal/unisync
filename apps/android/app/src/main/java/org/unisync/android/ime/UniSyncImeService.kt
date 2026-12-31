package org.unisync.android.ime

import android.content.BroadcastReceiver
import android.content.ClipDescription
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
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
import androidx.core.content.ContextCompat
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
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.unisync.android.R
import org.unisync.android.clipboard.isPhoneLocked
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
import org.unisync.android.nativebridge.codeUseMessage
import org.unisync.android.nativebridge.codeWasBurned
import org.unisync.android.service.UniSyncForegroundService
import org.unisync.android.ui.MainActivity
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
import org.unisync.android.ui.state.loadWholeText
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
 * and paste your synced history (or capture the current clipboard), then tap the keyboard button to return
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
    private var grabButton: View? = null
    // The clip strip and the Recent/Pinned filter, hidden while there is a notice instead of clips.
    private var clipPanels: List<View> = emptyList()
    private var showPinned = false
    private var refreshJob: Job? = null
    // The field the clips on screen were loaded for.
    private var shownFor: EditorInfo? = null
    private val lockReceiver = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) {
            if (intent.action == Intent.ACTION_SCREEN_OFF) hideClips()
            else if (isInputViewShown) refreshItems()
        }
    }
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
        ContextCompat.registerReceiver(
            this,
            lockReceiver,
            IntentFilter(Intent.ACTION_SCREEN_OFF).apply {
                addAction(Intent.ACTION_SCREEN_ON)
                addAction(Intent.ACTION_USER_PRESENT)
            },
            ContextCompat.RECEIVER_NOT_EXPORTED
        )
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
        hideClips()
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

    override fun onFinishInputView(finishingInput: Boolean) {
        super.onFinishInputView(finishingInput)
        hideClips()
    }

    override fun onDestroy() {
        unregisterReceiver(lockReceiver)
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
        val e2ee = imeLabel("Checking sync…", 12f, c.text.secondary.argb())
        e2eeLabel = e2ee
        titleCol.addView(e2ee)
        header.addView(titleCol)

        val grab = pillButton("Capture", c.accent.onSolid.argb(), c.accent.solid.argb(), null, ripple) {
            captureCurrentClipboard(announce = true)
        }
        grabButton = grab
        header.addView(grab)
        header.addView(
            ImageView(this).apply {
                setImageResource(R.drawable.ic_ime_keyboard)
                setColorFilter(c.text.primary.argb())
                setPadding(dp(12), dp(12), dp(12), dp(12))
                background = rippleBg(c.surface.overlay.argb(), 24f, c.border.default.argb(), ripple)
                isFocusable = true
                setOnClickListener { returnToPreviousKeyboard() }
                contentDescription = "Return to previous keyboard. Long-press to choose keyboard."
                setOnLongClickListener {
                    showKeyboardPicker()
                    true
                }
                layoutParams = LinearLayout.LayoutParams(
                    dp(48),
                    dp(48)
                ).apply { marginStart = dp(8) }
            }
        )
        root.addView(header)

        // Quick clip strip with circular receipt tint dots and dynamic smart chips
        val stripRow = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            minimumHeight = dp(48)
            setPadding(dp(10), 0, dp(10), 0)
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT,
                LinearLayout.LayoutParams.WRAP_CONTENT
            )
        }
        clipStripRow = stripRow
        root.addView(hairline(c.border.subtle.argb()))
        val strip = HorizontalScrollView(this).apply {
            isHorizontalScrollBarEnabled = false
            isFillViewport = false
            setBackgroundColor(c.surface.base.argb())
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT,
                LinearLayout.LayoutParams.WRAP_CONTENT
            )
            addView(stripRow)
        }
        root.addView(strip)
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
        val filters = HorizontalScrollView(this).apply {
            isHorizontalScrollBarEnabled = false
            addView(chips)
        }
        root.addView(filters)
        clipPanels = listOf(strip, filters)

        // Clip panel: scrollable list of rich cards, shorter where the screen is short (landscape)
        val list = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(dp(12), dp(4), dp(12), dp(12))
        }
        listContainer = list
        root.addView(ScrollView(this).apply {
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT,
                dp(minOf(168, resources.configuration.screenHeightDp / 4))
            )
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
        if (announce && isPhoneLocked(this)) return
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
        if (!UniSyncForegroundService.hasProfile(this)) {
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
                UniSyncForegroundService.isStoppedByUser(this@UniSyncImeService) -> CaptureResult.SYNC_OFF
                !UniSyncForegroundService.resumeIfAllowed(this@UniSyncImeService) ->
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
        if (!canInsertClip(this, shownFor, editor)) return refreshItems()
        scope.launch {
            try {
                val files = ClipboardFiles.get(this@UniSyncImeService, item)
                if (currentInputConnection !== connection ||
                    !canInsertClip(this@UniSyncImeService, editor, currentInputEditorInfo)
                ) return@launch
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
        val locked = isPhoneLocked(this)
        grabButton?.visibility = if (locked) View.GONE else View.VISIBLE
        e2eeLabel?.text = "Checking sync…"
        e2eeLabel?.visibility = if (locked) View.GONE else View.VISIBLE
        if (locked) {
            showNotice(c, "Unlock to see clips")
            return
        }
        if (!UniSyncForegroundService.hasProfile(this)) {
            e2eeLabel?.text = "Setup needed"
            showNotice(c, "Set up UniSync to see your clips here.", "Open UniSync") {
                startActivity(Intent(this, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
            }
            return
        }
        if (UniSyncForegroundService.isStoppedByUser(this) ||
            UniSyncForegroundService.engineState.value == UniSyncForegroundService.EngineState.FAILED
        ) {
            showSyncOff(c)
            return
        }
        val field = currentInputEditorInfo
        // Nothing that was loaded for another field stays on screen while this one's clips load.
        if (field !== shownFor) hideClips()
        refreshJob = scope.launch {
            if (!UniSyncForegroundService.awaitEngine()) {
                showSyncOff(c)
                return@launch
            }
            val (status, items, activeOtps) = withContext(Dispatchers.IO) {
                val s = UniSyncBridge.status.value ?: runCatching { UniSyncBridge.getStatus() }.getOrNull()
                val list = runCatching { UniSyncBridge.searchItems("", showPinned, 30) }.getOrDefault(emptyList())
                val otps = runCatching { UniSyncBridge.listActiveOtps() }.getOrDefault(emptyList())
                Triple(s, list, otps)
            }
            // The phone may have locked, or the field changed, while the clips were loading.
            if (isPhoneLocked(this@UniSyncImeService) || currentInputEditorInfo !== field) {
                refreshItems()
                return@launch
            }
            val relayActive = UniSyncBridge.relayConfigured.value ||
                status?.relayConfigured == true ||
                UniSyncPrefs.relayActive(this@UniSyncImeService)
            val chip = buildE2eeChip(status, syncing = false, relayConfigured = relayActive)
            e2eeLabel?.text = if (status == null) "Sync status unavailable" else chip.label
            shownFor = field
            if (field?.isPasswordField() == true) {
                // One-time codes are often typed into password fields, so only the code stays available.
                showNotice(c, "Clips are hidden in password fields.")
                refreshAtExpiry(activeOtps, renderActiveOtpBanner(c, activeOtps))
                return@launch
            }
            clipPanels.forEach { it.visibility = View.VISIBLE }
            val bannerId = renderActiveOtpBanner(c, activeOtps)
            val clips = items.filter { it.id != bannerId }
            renderClipStrip(c, status, clips)
            renderItems(c, status, clips)
            refreshAtExpiry(activeOtps, bannerId)
        }
    }

    /** Takes the shown code away when it ends. Runs in [refreshJob], so closing the keyboard cancels it. */
    private suspend fun refreshAtExpiry(codes: List<PasteItem>, bannerId: String?) {
        val end = codes.firstOrNull { it.id == bannerId }?.codeExpiresAtMs ?: return
        delay((end - System.currentTimeMillis()).coerceAtLeast(0L))
        refreshItems()
    }

    private fun showSyncOff(c: UniSyncExtendedColors) {
        e2eeLabel?.visibility = View.GONE
        showNotice(c, "Sync is off", "Start") {
            if (UniSyncForegroundService.start(this)) refreshItems()
            else Toast.makeText(this, "Couldn't start background sync", Toast.LENGTH_SHORT).show()
        }
    }

    /** Takes every clip and code off the keyboard at once and stops any that are still loading. */
    private fun hideClips() {
        refreshJob?.cancel()
        shownFor = null
        showNotice(colors ?: return, "")
    }

    /** Replaces every clip and code on the keyboard with a message. */
    private fun showNotice(
        c: UniSyncExtendedColors,
        message: String,
        actionLabel: String? = null,
        action: () -> Unit = {}
    ) {
        clipPanels.forEach { it.visibility = View.GONE }
        clipStripRow?.removeAllViews()
        otpBannerContainer?.apply {
            removeAllViews()
            visibility = View.GONE
        }
        val list = listContainer ?: return
        list.removeAllViews()
        list.addView(
            imeLabel(message, 14f, c.text.primary.argb()).apply { setPadding(dp(4), dp(24), dp(4), dp(16)) }
        )
        if (actionLabel != null) {
            list.addView(
                pillButton(
                    actionLabel, c.accent.onSolid.argb(), c.accent.solid.argb(), null, c.accent.ring.argb(), action
                )
            )
        }
    }

    /** Inserts a clip's complete text, or nothing when it can't be loaded. */
    private fun insertText(item: PasteItem, transform: (String) -> String = { it }) {
        val connection = currentInputConnection ?: return
        val editor = currentInputEditorInfo
        if (!canInsertClip(this, shownFor, editor)) return refreshItems()
        scope.launch {
            val text = withContext(Dispatchers.IO) { loadWholeText(item) }
            // The user may have moved to another field, or locked the phone, while the text was loading.
            if (currentInputConnection !== connection ||
                !canInsertClip(this@UniSyncImeService, editor, currentInputEditorInfo)
            ) return@launch
            if (text == null || !connection.commitText(transform(text), 1)) {
                Toast.makeText(this@UniSyncImeService, "Couldn't insert this clip", Toast.LENGTH_SHORT).show()
                return@launch
            }
            withContext(Dispatchers.IO) { runCatching { UniSyncBridge.promoteItem(item.id) } }
        }
    }

    private fun insertCode(item: PasteItem) {
        val code = item.otpInfo?.normalizedCode ?: return
        // Codes may go into password fields, but only the field they were shown for.
        if (isPhoneLocked(this) || currentInputEditorInfo !== shownFor) return refreshItems()
        if (item.codeExpired()) {
            Toast.makeText(this, "This code has expired", Toast.LENGTH_SHORT).show()
            return refreshItems()
        }
        if (currentInputConnection?.commitText(code, 1) != true) return
        val burn = UniSyncPrefs.otpBurnAfterPaste(this) && item.codeCanBeBurned
        scope.launch {
            val response = withContext(Dispatchers.IO) {
                runCatching { UniSyncBridge.consumeOtp(item.id, burn = burn) }.getOrNull()
            }
            Toast.makeText(
                this@UniSyncImeService,
                codeUseMessage("inserted", burn, codeWasBurned(response)),
                Toast.LENGTH_SHORT
            ).show()
            refreshItems()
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
        items: List<PasteItem>
    ) {
        val row = clipStripRow ?: return
        row.removeAllViews()
        val now = System.currentTimeMillis()
        val peers = status?.peers.orEmpty()
        val thisDeviceId = status?.deviceId?.takeIf { it.isNotEmpty() }

        // Codes have their own banner and never appear in the strip.
        val prioritized = items.filter { it.otpInfo == null && !it.isExpired(now) }.take(6)

        if (prioritized.isEmpty()) {
            row.addView(
                imeLabel("Clips from your devices appear here", 12f, c.text.tertiary.argb())
            )
            return
        }

        prioritized.forEach { item ->
            val kind = item.kind()
            val receiptState = computeDeliveryReceiptState(item, peers, thisDeviceId)
            val text = item.displayText()
            val chipView = when {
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
                        insertText(item) { hex }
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
                        insertText(item, ::cleanTrackingUrl)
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
                        insertText(item)
                    }
                }
            }
            row.addView(chipView)
        }
    }

    /** Shows the newest usable code and returns its item ID, or null when there is none. */
    private fun renderActiveOtpBanner(c: UniSyncExtendedColors, activeOtps: List<PasteItem>): String? {
        val banner = otpBannerContainer ?: return null
        banner.removeAllViews()
        val now = System.currentTimeMillis()
        val otpItem = activeOtps.firstOrNull { it.otpInfo != null && !it.codeExpired(now) }
        val otp = otpItem?.otpInfo
        if (otpItem == null || otp == null) {
            banner.visibility = View.GONE
            return null
        }
        banner.visibility = View.VISIBLE
        val masked = UniSyncPrefs.otpMaskByDefault(this)
        val displayCode = if (masked) maskOtpCode(otp.code) else formatOtpCode(otp.code)
        val service = otp.serviceName?.takeIf { it.isNotBlank() } ?: "Verification code"
        val countdown = formatOtpCountdown(otpItem.codeExpiresAtMs, now)

        val chip = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            minimumHeight = dp(48)
            setPadding(dp(14), dp(8), dp(14), dp(8))
            background = rippleBg(c.accent.subtle.argb(), 12f, c.accent.border.argb(), c.accent.ring.argb())
            isClickable = true
            isFocusable = true
            val codeLabel = if (masked) "code hidden" else "code $displayCode"
            contentDescription = "Insert $service, $codeLabel, expires in $countdown"
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT,
                LinearLayout.LayoutParams.WRAP_CONTENT
            )
            setOnClickListener { insertCode(otpItem) }
        }
        val leftCol = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
        }
        leftCol.addView(
            imeLabel("$service · ${otp.channel.displayLabel} · $countdown", 12f, c.accent.fg.argb(), bold = true)
        )
        leftCol.addView(
            imeLabel(displayCode, 16f, c.text.primary.argb(), bold = true, mono = true)
        )
        chip.addView(leftCol)
        chip.addView(imeLabel("Insert", 12.5f, c.accent.fg.argb(), bold = true))
        banner.addView(chip)
        return otpItem.id
    }

    private fun renderItems(c: UniSyncExtendedColors, status: EngineStatus?, items: List<PasteItem>) {
        val container = listContainer ?: return
        container.removeAllViews()
        if (items.isEmpty()) {
            container.addView(
                imeLabel(
                    if (showPinned) "No pinned clips yet." else "Tap Capture to add the current clipboard.",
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

    internal fun buildCard(
        c: UniSyncExtendedColors,
        item: PasteItem,
        now: Long,
        receiptState: DeliveryReceiptState
    ): View {
        val kind = item.kind()
        val text = item.displayText()
        val otp = item.otpInfo
        val masked = otp != null && UniSyncPrefs.otpMaskByDefault(this)
        val codeText = otp?.let { if (masked) maskOtpCode(it.code) else formatOtpCode(it.code) }
        val card = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            minimumHeight = dp(48)
            setPadding(dp(12), dp(10), dp(12), dp(10))
            background = rippleBg(c.surface.raised.argb(), 12f, c.border.subtle.argb(), c.accent.ring.argb())
            isClickable = true
            isFocusable = true
            contentDescription = when {
                masked -> "Verification code hidden"
                codeText != null -> "Verification code $codeText"
                else -> "${kind.label}: ${text.take(60)}"
            }
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT,
                LinearLayout.LayoutParams.WRAP_CONTENT
            ).apply { bottomMargin = dp(8) }
            setOnClickListener {
                when {
                    item.isAttachment -> pasteAttachment(item)
                    item.otpInfo != null -> insertCode(item)
                    else -> insertText(item)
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
            append(kind.label)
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
            imeLabel(meta, 12f, tint, bold = true).apply {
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
                val label = listOfNotNull(
                    otp?.serviceName,
                    otp?.channel?.displayLabel,
                    formatOtpCountdown(item.codeExpiresAtMs, now)
                ).joinToString(" · ")
                LinearLayout(this).apply {
                    orientation = LinearLayout.VERTICAL
                    addView(imeLabel(codeText.orEmpty(), 16f, c.text.primary.argb(), bold = true, mono = true))
                    if (label.isNotEmpty()) {
                        addView(imeLabel(label, 12f, c.accent.fg.argb()))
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
