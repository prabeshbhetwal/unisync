package org.unisync.android.ui.state

import android.app.ActivityManager
import android.content.ComponentName
import android.content.Context
import android.provider.Settings
import android.view.inputmethod.InputMethodManager
import org.unisync.android.service.UniSyncAccessibilityService
import org.unisync.android.service.UniSyncForegroundService

/** Live status of the capture layers shown on the Capture Hub (DESIGN.md §10.4). */
data class CaptureLayers(
    val serviceRunning: Boolean,
    val tileAdded: Boolean,
    val imeEnabled: Boolean,
    val imeDefault: Boolean,
    val accessibilityOn: Boolean
)

enum class CaptureCoverage(val label: String, val explanation: String) {
    KEYBOARD(
        "Keyboard active",
        "Grab while the UniSync keyboard is active. Android 10 and later let the default keyboard and the focused app read the clipboard."
    ),
    SHORTCUTS(
        "Shortcuts available",
        "Android 10 and later let the focused app read the clipboard. The tile opens a capture window, and Accessibility detects some Copy actions."
    ),
    BASIC(
        "App and Share",
        "Android 10 and later let the focused app or default keyboard read the clipboard. Copy and return to UniSync, use Grab below, or choose Share → UniSync in the source app."
    )
}

fun CaptureLayers.coverage(): CaptureCoverage = when {
    imeDefault -> CaptureCoverage.KEYBOARD
    accessibilityOn || tileAdded -> CaptureCoverage.SHORTCUTS
    else -> CaptureCoverage.BASIC
}

@Suppress("DEPRECATION")
private fun isServiceRunning(context: Context): Boolean = runCatching {
    val am = context.getSystemService(Context.ACTIVITY_SERVICE) as ActivityManager
    am.getRunningServices(Int.MAX_VALUE).any {
        it.service.className == UniSyncForegroundService::class.java.name
    }
}.getOrDefault(false)

private fun isAccessibilityOn(context: Context): Boolean = runCatching {
    val enabled = Settings.Secure.getString(
        context.contentResolver,
        Settings.Secure.ENABLED_ACCESSIBILITY_SERVICES
    ).orEmpty()
    val component = ComponentName(context, UniSyncAccessibilityService::class.java)
    val full = component.flattenToString()
    val short = component.flattenToShortString()
    enabled.split(':').any { it.equals(full, ignoreCase = true) || it.equals(short, ignoreCase = true) }
}.getOrDefault(false)

private fun isImeEnabled(context: Context): Boolean = runCatching {
    val imm = context.getSystemService(Context.INPUT_METHOD_SERVICE) as InputMethodManager
    imm.enabledInputMethodList.any { it.packageName == context.packageName }
}.getOrDefault(false)

private fun isImeDefault(context: Context): Boolean = runCatching {
    val current = Settings.Secure.getString(
        context.contentResolver,
        Settings.Secure.DEFAULT_INPUT_METHOD
    ).orEmpty()
    current.startsWith(context.packageName + "/")
}.getOrDefault(false)

fun readCaptureLayers(context: Context, tileRequested: Boolean): CaptureLayers =
    CaptureLayers(
        serviceRunning = isServiceRunning(context),
        tileAdded = tileRequested,
        imeEnabled = isImeEnabled(context),
        imeDefault = isImeDefault(context),
        accessibilityOn = isAccessibilityOn(context)
    )
