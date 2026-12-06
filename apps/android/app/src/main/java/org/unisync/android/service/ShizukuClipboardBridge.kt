package org.unisync.android.service

import android.content.ClipDescription
import android.content.ClipboardManager
import android.content.Context
import android.content.pm.PackageManager
import android.os.Build
import android.os.PersistableBundle
import rikka.shizuku.Shizuku
import org.unisync.android.nativebridge.UniSyncBridge

/**
 * Layer 4 (Opt-in Sideloaded Power Mode):
 * When the user grants Shizuku or runs the one-time ADB helper command:
 *   `adb shell appops set org.unisync.android READ_CLIPBOARD allow`
 *   `adb shell pm grant org.unisync.android android.permission.READ_LOGS`
 * UniSync receives 100% silent, instant background Android -> Desktop clipboard updates
 * without ever switching keyboards or flashing a translucent capture activity.
 */
object ShizukuClipboardBridge {

    const val SHIZUKU_REQ_CODE = 14130

    const val ADB_SETUP_COMMANDS = """adb shell appops set org.unisync.android READ_CLIPBOARD allow
adb shell appops set org.unisync.android SYSTEM_ALERT_WINDOW allow
adb shell pm grant org.unisync.android android.permission.READ_LOGS"""

    private var listener: ClipboardManager.OnPrimaryClipChangedListener? = null
    private var appContext: Context? = null

    fun isShizukuAvailable(): Boolean = runCatching { Shizuku.pingBinder() }.getOrDefault(false)

    fun hasShizukuPermission(): Boolean = runCatching {
        if (!Shizuku.pingBinder()) return false
        Shizuku.checkSelfPermission() == PackageManager.PERMISSION_GRANTED
    }.getOrDefault(false)

    fun requestShizukuPermission() {
        if (isShizukuAvailable() && !hasShizukuPermission()) {
            Shizuku.requestPermission(SHIZUKU_REQ_CODE)
        }
    }

    /**
     * Registers a direct system `OnPrimaryClipChangedListener` when the app holds
     * elevated clipboard-read capability (Shizuku or one-time ADB `READ_CLIPBOARD` grant).
     */
    fun startIfPermitted(context: Context) {
        if (listener != null) return
        val cm = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
        appContext = context.applicationContext

        val l = ClipboardManager.OnPrimaryClipChangedListener {
            runCatching {
                val clip = cm.primaryClip ?: return@runCatching
                if (clip.itemCount == 0) return@runCatching
                val sensitive = isClipSensitive(clip.description)
                val item = clip.getItemAt(0)
                val text = item.coerceToText(context)?.toString() ?: return@runCatching
                val html = item.htmlText
                if (text.isNotBlank()) {
                    UniSyncBridge.captureText(
                        text = text,
                        html = html,
                        sourceApp = "Android (Silent)",
                        isSensitive = sensitive
                    )
                }
            }
        }
        cm.addPrimaryClipChangedListener(l)
        listener = l
    }

    fun stop() {
        val ctx = appContext ?: return
        val l = listener ?: return
        val cm = ctx.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
        runCatching { cm.removePrimaryClipChangedListener(l) }
        listener = null
    }

    fun isClipSensitive(desc: ClipDescription?): Boolean {
        if (desc == null) return false
        val extras: PersistableBundle = desc.extras ?: return false
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            if (extras.getBoolean(ClipDescription.EXTRA_IS_SENSITIVE, false)) return true
        }
        return extras.getBoolean("android.content.extra.IS_SENSITIVE", false)
    }
}
