package org.unisync.android.ime

import android.app.KeyguardManager
import android.content.Context
import android.text.InputType
import android.view.inputmethod.EditorInfo

/** The keyboard can open over the lock screen, so it must never show clips or codes there. */
internal fun clipsLocked(context: Context): Boolean {
    val keyguard = context.getSystemService(KeyguardManager::class.java) ?: return true
    return keyguard.isDeviceLocked || keyguard.isKeyguardLocked
}

/** Checked right before a clip goes into a field, which may have changed since the clip was shown or tapped. */
internal fun canInsertClip(context: Context, shownFor: EditorInfo?, now: EditorInfo?): Boolean =
    now != null && shownFor === now && !now.isPasswordField() && !clipsLocked(context)

internal fun EditorInfo.isPasswordField(): Boolean {
    val variation = inputType and InputType.TYPE_MASK_VARIATION
    return when (inputType and InputType.TYPE_MASK_CLASS) {
        InputType.TYPE_CLASS_TEXT -> variation == InputType.TYPE_TEXT_VARIATION_PASSWORD ||
            variation == InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD ||
            variation == InputType.TYPE_TEXT_VARIATION_WEB_PASSWORD
        InputType.TYPE_CLASS_NUMBER -> variation == InputType.TYPE_NUMBER_VARIATION_PASSWORD
        else -> false
    }
}
