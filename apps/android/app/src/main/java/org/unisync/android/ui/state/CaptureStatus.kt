package org.unisync.android.ui.state

import android.content.ComponentName
import android.content.Context
import org.unisync.android.ui.theme.UniSyncPrefs
import android.provider.Settings
import android.view.inputmethod.InputMethodManager
import org.unisync.android.ime.UniSyncImeService

/** Live status of the capture layers shown on the Capture Hub (DESIGN.md §10.4). */
data class CaptureLayers(
    val tileAdded: Boolean,
    val imeEnabled: Boolean,
    val imeDefault: Boolean
)

enum class CaptureCoverage(val label: String, val explanation: String) {
    KEYBOARD(
        "Keyboard selected",
        "UniSync Clipboard Keyboard is selected for one-tap history pasting and grabbing from any text field — tap ⌨ anytime to return to your typing keyboard."
    ),
    SHORTCUTS(
        "Shortcuts ready",
        "Keep your usual typing keyboard and use the Quick Settings tile or Share → UniSync from any app to sync on demand."
    ),
    BASIC(
        "App and Share",
        "Keep your usual typing keyboard and use Share → UniSync in any app, or open UniSync to capture your clipboard."
    )
}

fun CaptureLayers.coverage(): CaptureCoverage = when {
    // The keyboard only captures while it is the selected one; having it enabled does nothing.
    imeDefault -> CaptureCoverage.KEYBOARD
    tileAdded -> CaptureCoverage.SHORTCUTS
    else -> CaptureCoverage.BASIC
}

private fun isImeEnabled(context: Context): Boolean = runCatching {
    val imm = context.getSystemService(Context.INPUT_METHOD_SERVICE) as InputMethodManager
    imm.enabledInputMethodList.any { ComponentName.unflattenFromString(it.id) == keyboardComponent(context) }
}.getOrDefault(false)

private fun keyboardComponent(context: Context) = ComponentName(context, UniSyncImeService::class.java)

internal fun isUniSyncKeyboardDefault(context: Context): Boolean = runCatching {
    val current = Settings.Secure.getString(
        context.contentResolver,
        Settings.Secure.DEFAULT_INPUT_METHOD
    ).orEmpty()
    ComponentName.unflattenFromString(current) == keyboardComponent(context)
}.getOrDefault(false)

fun readCaptureLayers(context: Context, tileRequested: Boolean = UniSyncPrefs.tileAdded(context)): CaptureLayers =
    CaptureLayers(
        tileAdded = tileRequested,
        imeEnabled = isImeEnabled(context),
        imeDefault = isUniSyncKeyboardDefault(context)
    )
