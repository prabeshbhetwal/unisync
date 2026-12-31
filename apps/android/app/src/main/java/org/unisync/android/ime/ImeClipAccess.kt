package org.unisync.android.ime

import android.content.Context
import android.text.InputType
import android.view.inputmethod.EditorInfo
import org.unisync.android.clipboard.isPhoneLocked

/** Checked right before a clip goes into a field, which may have changed since the clip was shown or tapped. */
internal fun canInsertClip(context: Context, shownFor: EditorInfo?, now: EditorInfo?): Boolean =
    now != null && shownFor === now && !now.isPasswordField() && !isPhoneLocked(context)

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
