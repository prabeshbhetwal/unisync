package org.unisync.android.otp

import android.Manifest
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.PowerManager
import android.provider.Settings
import androidx.core.app.NotificationManagerCompat
import androidx.core.content.ContextCompat
import org.unisync.android.service.UniSyncForegroundService
import org.unisync.android.ui.theme.UniSyncPrefs

enum class OtpHealthOverallStatus(val label: String) {
    READY("Healthy"),
    ATTENTION("Needs attention"),
    SETUP_REQUIRED("Setup needed")
}

data class OtpHealthReport(
    val otpSyncEnabled: Boolean,
    val notificationAccessGranted: Boolean,
    val batteryUnrestricted: Boolean,
    val foregroundServiceActive: Boolean,
    val smsFallbackOptedIn: Boolean,
    val smsPermissionGranted: Boolean,
    val isSamsungDevice: Boolean,
    val isAndroid15OrHigher: Boolean,
    val redactionDetected: Boolean
) {
    val smsFallbackActive: Boolean
        get() = smsFallbackOptedIn && smsPermissionGranted

    val needsAndroid15SmsHint: Boolean
        get() = otpSyncEnabled && (redactionDetected || isAndroid15OrHigher) && !smsFallbackActive

    val overallStatus: OtpHealthOverallStatus
        get() = when {
            !otpSyncEnabled -> OtpHealthOverallStatus.ATTENTION
            !notificationAccessGranted && !smsFallbackActive -> OtpHealthOverallStatus.SETUP_REQUIRED
            !batteryUnrestricted || !foregroundServiceActive || redactionDetected && !smsFallbackActive ->
                OtpHealthOverallStatus.ATTENTION
            else -> OtpHealthOverallStatus.READY
        }

    val samsungBatteryGuidance: String
        get() = "On Samsung One UI: open App Battery → Unrestricted, and add UniSync to Device Care → Battery → Background usage limits → Never auto sleeping apps."

    val android15Guidance: String
        get() = if (redactionDetected) {
            "Android 15+ hid a sensitive OTP notification body. Enable optional SMS Fallback below to capture SMS codes reliably."
        } else {
            "Android 15+ may redact SMS verification codes in notifications. Enable optional SMS Fallback if SMS codes don't appear automatically."
        }
}

/**
 * Layer 3 Health Checker for Android OTP capture reliability, Samsung One UI battery rules,
 * Android 15+ notification redaction detection, and optional SMS fallback status.
 */
object OtpHealthChecker {

    fun inspect(
        context: Context,
        manufacturer: String = Build.MANUFACTURER.orEmpty(),
        sdkInt: Int = Build.VERSION.SDK_INT,
        foregroundActiveOverride: Boolean? = null
    ): OtpHealthReport {
        val appContext = context.applicationContext
        val notificationAccess = runCatching {
            NotificationManagerCompat.getEnabledListenerPackages(appContext).contains(appContext.packageName)
        }.getOrDefault(false)

        val batteryUnrestricted = runCatching {
            val pm = appContext.getSystemService(PowerManager::class.java)
            pm?.isIgnoringBatteryOptimizations(appContext.packageName) ?: false
        }.getOrDefault(false)

        val foregroundActive = foregroundActiveOverride
            ?: (UniSyncForegroundService.engineState.value == UniSyncForegroundService.EngineState.READY)

        val smsPermission = ContextCompat.checkSelfPermission(
            appContext,
            Manifest.permission.RECEIVE_SMS
        ) == PackageManager.PERMISSION_GRANTED

        return OtpHealthReport(
            otpSyncEnabled = UniSyncPrefs.otpSyncEnabled(appContext),
            notificationAccessGranted = notificationAccess,
            batteryUnrestricted = batteryUnrestricted,
            foregroundServiceActive = foregroundActive,
            smsFallbackOptedIn = UniSyncPrefs.otpSmsFallbackEnabled(appContext),
            smsPermissionGranted = smsPermission,
            isSamsungDevice = manufacturer.equals("samsung", ignoreCase = true),
            isAndroid15OrHigher = sdkInt >= 35,
            redactionDetected = OtpCaptureCoordinator.redactionDetected.value || UniSyncPrefs.otpRedactionDetected(appContext)
        )
    }

    fun notificationAccessIntent(): Intent =
        Intent(Settings.ACTION_NOTIFICATION_LISTENER_SETTINGS).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)

    fun batteryOptimizationIntent(context: Context): Intent {
        val appDetails = appDetailsIntent(context)
        val ignoreList = Intent(Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        val pm = context.packageManager
        return when {
            ignoreList.resolveActivity(pm) != null -> ignoreList
            else -> appDetails
        }
    }

    fun appDetailsIntent(context: Context): Intent =
        Intent(
            Settings.ACTION_APPLICATION_DETAILS_SETTINGS,
            Uri.fromParts("package", context.packageName, null)
        ).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
}
