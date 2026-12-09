package org.unisync.android.ui.state

import android.content.ComponentName
import android.content.Context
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
        "Keyboard active",
        "While selected as the default keyboard, UniSync can read copies even when the keyboard panel is hidden."
    ),
    SHORTCUTS(
        "Shortcuts available",
        "Keep your usual keyboard and use Share → UniSync from the source app. The tile grabs the current clipboard on demand."
    ),
    BASIC(
        "App and Share",
        "Keep your usual keyboard and use Share → UniSync in the source app. You can also copy and return here to grab the clipboard."
    )
}

fun CaptureLayers.coverage(): CaptureCoverage = when {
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

fun readCaptureLayers(context: Context, tileRequested: Boolean): CaptureLayers =
    CaptureLayers(
        tileAdded = tileRequested,
        imeEnabled = isImeEnabled(context),
        imeDefault = isUniSyncKeyboardDefault(context)
    )
