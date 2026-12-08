package org.unisync.android.service

import android.accessibilityservice.AccessibilityService
import android.content.Intent
import android.view.accessibility.AccessibilityEvent
import org.unisync.android.ui.ClipboardGrabActivity

/**
 * Best-effort capture for exposed Copy controls and clipboard notifications.
 * The focused activity still has to obtain a readable clip from Android.
 */
class UniSyncAccessibilityService : AccessibilityService() {

    @Volatile
    private var lastTriggerMs = 0L

    override fun onAccessibilityEvent(event: AccessibilityEvent?) {
        if (event == null) return
        val pkg = event.packageName?.toString() ?: return
        if (pkg == packageName) return

        val joinedText = (event.text + listOfNotNull(event.contentDescription))
            .joinToString(" ").lowercase().trim()
        val isCopyTrigger = when (event.eventType) {
            AccessibilityEvent.TYPE_VIEW_CLICKED ->
                joinedText == "copy" || joinedText == "cut" || joinedText.startsWith("copy ")
            AccessibilityEvent.TYPE_NOTIFICATION_STATE_CHANGED ->
                joinedText.contains("copied to clipboard") || joinedText == "copied"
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
