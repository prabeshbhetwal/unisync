package org.unisync.android.ui.state

import android.app.ActivityManager
import android.content.ComponentName
import android.content.Context
import android.content.pm.PackageManager
import android.provider.Settings
import android.view.inputmethod.InputMethodManager
import org.unisync.android.service.ShizukuClipboardBridge
import org.unisync.android.service.UniSyncAccessibilityService
import org.unisync.android.service.UniSyncForegroundService

const val SHIZUKU_PACKAGE = "moe.shizuku.privileged.api"

/** Live status of the capture layers shown on the Capture Hub (DESIGN.md §10.4). */
data class CaptureLayers(
    val serviceRunning: Boolean,
    val tileAdded: Boolean,
    val imeEnabled: Boolean,
    val imeDefault: Boolean,
    val accessibilityOn: Boolean,
    val shizukuInstalled: Boolean,
    val shizukuRunning: Boolean,
    val shizukuGranted: Boolean
)

enum class CaptureCoverage(val label: String, val explanation: String) {
    FULL(
        "Full",
        "Silent background capture is on. Every copy reaches your circle, end-to-end encrypted."
    ),
    GOOD(
        "Good",
        "Copies are detected automatically. Add the keyboard or Shizuku for fully silent capture."
    ),
    BASIC(
        "Basic",
        "Incoming sync works. To capture what you copy here, enable a layer below or use Capture now."
    )
}

fun CaptureLayers.coverage(): CaptureCoverage = when {
    shizukuGranted || (accessibilityOn && imeEnabled) -> CaptureCoverage.FULL
    accessibilityOn || imeEnabled || tileAdded -> CaptureCoverage.GOOD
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

@Suppress("DEPRECATION")
private fun isShizukuInstalled(context: Context): Boolean {
    return try {
        context.packageManager.getPackageInfo(SHIZUKU_PACKAGE, 0)
        true
    } catch (e: PackageManager.NameNotFoundException) {
        false
    } catch (e: RuntimeException) {
        false
    }
}

fun readCaptureLayers(context: Context, tileRequested: Boolean): CaptureLayers =
    CaptureLayers(
        serviceRunning = isServiceRunning(context),
        tileAdded = tileRequested,
        imeEnabled = isImeEnabled(context),
        imeDefault = isImeDefault(context),
        accessibilityOn = isAccessibilityOn(context),
        shizukuInstalled = isShizukuInstalled(context),
        shizukuRunning = ShizukuClipboardBridge.isShizukuAvailable(),
        shizukuGranted = ShizukuClipboardBridge.hasShizukuPermission()
    )
