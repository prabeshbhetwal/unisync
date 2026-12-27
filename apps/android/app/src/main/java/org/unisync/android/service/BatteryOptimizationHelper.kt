package org.unisync.android.service

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.PowerManager
import android.provider.Settings

/**
 * Checks Android Doze / Battery Optimization exemption state and constructs safe Settings
 * intents so UniSync can keep encrypted sync, transfers, and Team offers responsive in the
 * background like messaging apps.
 */
object BatteryOptimizationHelper {

    /** Returns true when Android allows UniSync unrestricted background execution under Doze. */
    fun isIgnoringBatteryOptimizations(context: Context): Boolean = runCatching {
        val pm = context.applicationContext.getSystemService(PowerManager::class.java)
        pm?.isIgnoringBatteryOptimizations(context.packageName) ?: false
    }.getOrDefault(false)

    fun isSamsungDevice(manufacturer: String = Build.MANUFACTURER.orEmpty()): Boolean =
        manufacturer.equals("samsung", ignoreCase = true)

    private fun batterySettingsListIntent(): Intent =
        Intent(Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)

    fun appDetailsIntent(context: Context): Intent =
        Intent(
            Settings.ACTION_APPLICATION_DETAILS_SETTINGS,
            Uri.fromParts("package", context.packageName, null)
        ).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)

    /** Opens this app's system settings, with the system-wide optimization list as a fallback. */
    fun launchExemptionFlow(
        context: Context,
        launcher: (Intent) -> Unit = { context.startActivity(it) }
    ): Boolean =
        listOf(appDetailsIntent(context), batterySettingsListIntent()).any { intent ->
            runCatching { launcher(intent) }.isSuccess
        }
}
