package org.unisync.android.ui.components

import android.Manifest
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.provider.Settings
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.LocalContext
import androidx.core.app.ActivityCompat
import androidx.core.content.ContextCompat
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect

/** [blocked] means Android won't ask again, so [request] opens the app's settings page instead. */
internal class PermissionRequest(
    val granted: Boolean,
    val denied: Boolean,
    val blocked: Boolean,
    val request: () -> Unit
)

/** Asks for [permission] and notices when it is changed in Android Settings. */
@Composable
internal fun rememberPermissionRequest(permission: String, needed: Boolean = true): PermissionRequest {
    val context = LocalContext.current
    fun isGranted() = !needed ||
        ContextCompat.checkSelfPermission(context, permission) == PackageManager.PERMISSION_GRANTED
    var granted by remember { mutableStateOf(isGranted()) }
    var denied by rememberSaveable { mutableStateOf(false) }
    var blocked by rememberSaveable { mutableStateOf(false) }
    LifecycleEventEffect(Lifecycle.Event.ON_RESUME) { granted = isGranted() }
    val launcher = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { allowed ->
        val activity = context.findActivity()
        granted = allowed
        denied = !allowed
        blocked = !allowed && activity != null &&
            !ActivityCompat.shouldShowRequestPermissionRationale(activity, permission)
    }
    return PermissionRequest(granted, denied, blocked) {
        if (blocked) context.openPermissionSettings(permission) else launcher.launch(permission)
    }
}

private fun Context.openPermissionSettings(permission: String) {
    val intent = if (permission == Manifest.permission.POST_NOTIFICATIONS) {
        Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS).putExtra(Settings.EXTRA_APP_PACKAGE, packageName)
    } else {
        Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.fromParts("package", packageName, null))
    }
    runCatching { startActivity(intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)) }
}
