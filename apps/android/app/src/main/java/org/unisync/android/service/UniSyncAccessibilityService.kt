package org.unisync.android.service

import android.accessibilityservice.AccessibilityService
import android.content.Intent
import android.view.accessibility.AccessibilityEvent
import org.unisync.android.ui.ClipboardGrabActivity

/**
 * Layer 3 (out-of-the-box automatic capture, matching CrossPaste Android):
 * Detects copy actions / clipboard toast notifications across apps and triggers
 * a fast, invisible single-frame clipboard read via `ClipboardGrabActivity`.
 */
class UniSyncAccessibilityService : AccessibilityService() {

    @Volatile
    private var lastTriggerMs = 0L

    override fun onAccessibilityEvent(event: AccessibilityEvent?) {
        if (event == null) return
        val pkg = event.packageName?.toString() ?: return
        if (pkg == packageName) return

        val joinedText = event.text.joinToString(" ").lowercase()
        val isCopyTrigger = when (event.eventType) {
            AccessibilityEvent.TYPE_VIEW_CLICKED ->
                joinedText.contains("copy") || joinedText.contains("cut")
            AccessibilityEvent.TYPE_NOTIFICATION_STATE_CHANGED ->
                joinedText.contains("copied") || joinedText.contains("clipboard")
            else -> false
        }

        if (!isCopyTrigger) return
        val now = System.currentTimeMillis()
        if (now - lastTriggerMs < 650L) return
        lastTriggerMs = now

        val intent = Intent(this, ClipboardGrabActivity::class.java).apply {
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_NO_ANIMATION)
            putExtra(ClipboardGrabActivity.EXTRA_SOURCE_APP, pkg)
        }
        runCatching { startActivity(intent) }
    }

    override fun onInterrupt() = Unit
}
