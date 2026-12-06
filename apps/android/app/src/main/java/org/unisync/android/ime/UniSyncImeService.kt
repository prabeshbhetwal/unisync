package org.unisync.android.ime

import android.content.ClipboardManager
import android.content.Context
import android.graphics.Color
import android.inputmethodservice.InputMethodService
import android.view.Gravity
import android.view.View
import android.view.inputmethod.InputMethodManager
import android.widget.Button
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.service.ShizukuClipboardBridge

/**
 * Layer 2: Built-in UniSync Clipboard Keyboard (IME).
 * Because active IMEs always hold input focus on Android 10+, switching to the UniSync
 * Clipboard Keyboard lets you:
 *  1. Capture the current Android clipboard with 1 tap (zero OS restrictions)
 *  2. Browse & paste any synced item from Mac, Windows, or Linux directly into the active text field
 *  3. Tap the globe/keyboard button to jump straight back to your regular keyboard
 */
class UniSyncImeService : InputMethodService() {

    private var listContainer: LinearLayout? = null

    override fun onCreateInputView(): View {
        val root = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setBackgroundColor(Color.parseColor("#0F1117"))
            setPadding(24, 18, 24, 24)
        }

        val header = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }

        val title = TextView(this).apply {
            text = "UniSync E2EE Clipboard"
            setTextColor(Color.WHITE)
            textSize = 14f
            layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
        }

        val syncBtn = Button(this).apply {
            text = "Sync Now"
            setOnClickListener {
                captureCurrentClipboard()
                refreshItems()
            }
        }

        val switchKbBtn = Button(this).apply {
            text = "Keyboard"
            setOnClickListener {
                val imm = getSystemService(Context.INPUT_METHOD_SERVICE) as InputMethodManager
                imm.showInputMethodPicker()
            }
        }

        header.addView(title)
        header.addView(syncBtn)
        header.addView(switchKbBtn)
        root.addView(header)

        val scroll = ScrollView(this).apply {
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT,
                540
            )
        }
        val itemsLayout = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(0, 12, 0, 12)
        }
        listContainer = itemsLayout
        scroll.addView(itemsLayout)
        root.addView(scroll)

        refreshItems()
        return root
    }

    override fun onStartInputView(info: android.view.inputmethod.EditorInfo?, restarting: Boolean) {
        super.onStartInputView(info, restarting)
        captureCurrentClipboard()
        refreshItems()
    }

    private fun captureCurrentClipboard() {
        runCatching {
            val cm = getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
            val clip = cm.primaryClip ?: return
            if (clip.itemCount == 0) return
            val sensitive = ShizukuClipboardBridge.isClipSensitive(clip.description)
            val item = clip.getItemAt(0)
            val text = item.coerceToText(this)?.toString() ?: return
            if (text.isNotBlank()) {
                UniSyncBridge.captureText(text, item.htmlText, "UniSync IME", sensitive)
            }
        }
    }

    private fun refreshItems() {
        val container = listContainer ?: return
        container.removeAllViews()
        val items = UniSyncBridge.searchItems("", false, 20)
        if (items.isEmpty()) {
            container.addView(TextView(this).apply {
                text = "No synced clipboard items yet."
                setTextColor(Color.parseColor("#9CA3AF"))
                setPadding(12, 24, 12, 24)
            })
            return
        }

        for (item in items) {
            val card = LinearLayout(this).apply {
                orientation = LinearLayout.VERTICAL
                setBackgroundColor(Color.parseColor("#181B25"))
                setPadding(24, 18, 24, 18)
                val lp = LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.MATCH_PARENT,
                    LinearLayout.LayoutParams.WRAP_CONTENT
                )
                lp.setMargins(0, 6, 0, 6)
                layoutParams = lp
                setOnClickListener {
                    currentInputConnection?.commitText(item.previewText, 1)
                }
            }
            card.addView(TextView(this).apply {
                text = "${item.originDeviceName} · ${item.primaryType}"
                setTextColor(Color.parseColor("#818CF8"))
                textSize = 11f
            })
            card.addView(TextView(this).apply {
                text = item.previewText.take(180)
                setTextColor(Color.parseColor("#F3F4F6"))
                textSize = 13f
                maxLines = 2
            })
            container.addView(card)
        }
    }
}
