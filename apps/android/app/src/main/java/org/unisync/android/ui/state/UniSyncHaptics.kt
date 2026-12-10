package org.unisync.android.ui.state

import android.os.Build
import android.view.HapticFeedbackConstants
import android.view.View

/**
 * Tactile haptic helpers respecting the user's system haptic settings.
 * Uses Android 11+ semantic `CONFIRM` / `REJECT` constants with safe pre-R fallbacks.
 */
internal object UniSyncHaptics {
    fun confirm(view: View) {
        val code = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            HapticFeedbackConstants.CONFIRM
        } else {
            HapticFeedbackConstants.KEYBOARD_TAP
        }
        view.performHapticFeedback(code)
    }

    fun reject(view: View) {
        val code = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            HapticFeedbackConstants.REJECT
        } else {
            HapticFeedbackConstants.LONG_PRESS
        }
        view.performHapticFeedback(code)
    }

    fun tick(view: View) {
        view.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
    }
}
