package org.unisync.android.shizuku.bridge

import android.app.ActivityManager
import android.app.KeyguardManager
import android.content.AttributionSource
import android.content.ClipboardManager
import android.content.Context
import android.content.ContextWrapper
import android.content.Intent
import android.content.pm.PackageManager
import android.content.res.AssetFileDescriptor
import android.net.Uri
import android.os.Binder
import android.os.Bundle
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.os.ParcelFileDescriptor
import android.os.Process
import android.system.Os
import android.system.OsConstants
import androidx.annotation.RequiresApi
import java.io.FileNotFoundException
import java.lang.reflect.InvocationTargetException

private const val SHELL_PACKAGE = "com.android.shell"
private const val OWNER_USER = 0

/** Only constructed inside the ADB-shell UserService. Never use the app's attribution here. */
@RequiresApi(31)
internal class ShellContext private constructor(base: Context) : ContextWrapper(base) {
    private val shellSource = AttributionSource.Builder(Process.myUid())
        .setPackageName(SHELL_PACKAGE).build()
    private val keyguard = checkNotNull(base.getSystemService(KeyguardManager::class.java))

    override fun getPackageName() = SHELL_PACKAGE
    override fun getOpPackageName() = SHELL_PACKAGE
    override fun getAttributionTag(): String? = null
    override fun getAttributionSource(): AttributionSource = shellSource

    fun isUnlocked() = !keyguard.isDeviceLocked && !keyguard.isKeyguardLocked

    // ContextImpl.createPackageContext inherits its container's AppOps package. Give the OS
    // ClipboardManager our wrapper directly, letting it handle changes to IClipboard's signature
    // (attribution tag, user and device ID). This main looper belongs to the UserService alone.
    fun newClipboardManager(): ClipboardManager =
        ClipboardManager::class.java.getConstructor(Context::class.java, Handler::class.java)
            .newInstance(this, Handler(Looper.getMainLooper()))

    fun openImage(image: ImageCandidate): ParcelFileDescriptor? {
        val uri = image.uri
        // getPrimaryClip grants the shell read access. Never rely on shell's storage privileges.
        if (!hasReadGrant(uri)) return null
        return withProvider(uri) { provider ->
            val api = Class.forName("android.content.IContentProvider")
            val offered = runCatching {
                val types = api.getMethod(
                    "getStreamTypes", AttributionSource::class.java, Uri::class.java, String::class.java
                ).invoke(provider, shellSource, uri, "image/*") as? Array<*>
                types?.firstOrNull { it is String && it in supportedImageTypes } as? String
            }.getOrNull()
            val open = api.getMethod(
                "openTypedAssetFile", AttributionSource::class.java, Uri::class.java,
                String::class.java, Bundle::class.java, Class.forName("android.os.ICancellationSignal")
            )
            image.openGrantedImage({ hasReadGrant(uri) }, offered) { type ->
                try {
                    open.invoke(provider, shellSource, uri, type, null, null) as AssetFileDescriptor?
                } catch (e: InvocationTargetException) {
                    when (e.cause) {
                        is FileNotFoundException, is UnsupportedOperationException, is IllegalArgumentException -> null
                        else -> throw e
                    }
                }
            }
        }
    }

    private fun hasReadGrant(uri: Uri) = checkUriPermission(
        uri, Process.myPid(), Process.myUid(), Intent.FLAG_GRANT_READ_URI_PERMISSION
    ) == PackageManager.PERMISSION_GRANTED

    // An app_process has no AMS application record for ContentResolver.acquireProvider.
    // Follow AOSP cmds/content: acquire externally with a scoped Binder token and release it.
    private fun withProvider(
        uri: Uri,
        block: (Any) -> ParcelFileDescriptor?
    ): ParcelFileDescriptor? {
        val manager = ActivityManager::class.java.getMethod("getService").invoke(null)
        val am = Class.forName("android.app.IActivityManager")
        val release = am.getMethod(
            "removeContentProviderExternalAsUser", String::class.java, IBinder::class.java,
            Int::class.javaPrimitiveType
        )
        val token = Binder()
        val authority = uri.authority ?: return null
        val holder = am.getMethod(
            "getContentProviderExternal", String::class.java, Int::class.javaPrimitiveType,
            IBinder::class.java, String::class.java
        ).invoke(manager, authority, OWNER_USER, token, SHELL_PACKAGE) ?: return null
        try {
            val provider = holder.javaClass.getField("provider").get(holder) ?: return null
            return block(provider)
        } finally {
            runCatching { release.invoke(manager, authority, token, OWNER_USER) }
        }
    }

    companion object {
        fun create(): ShellContext {
            check(Process.myUid() == Process.SHELL_UID)
            // Shizuku's UserService.create has already initialized ActivityThread.systemMain().
            val type = Class.forName("android.app.ActivityThread")
            val thread = type.getMethod("currentActivityThread").invoke(null)
            val system = type.getMethod("getSystemContext").invoke(thread) as Context
            check(system.packageManager.checkPermission(
                "android.permission.READ_CLIPBOARD_IN_BACKGROUND", SHELL_PACKAGE
            ) == PackageManager.PERMISSION_GRANTED)
            return ShellContext(system)
        }
    }
}

@RequiresApi(30)
internal fun ImageCandidate.openGrantedImage(
    hasGrant: () -> Boolean,
    offered: String? = null,
    openTyped: (String) -> AssetFileDescriptor?
): ParcelFileDescriptor? {
    val representations = listOfNotNull(preferred, offered, "image/*", if (advertised) "*/*" else null)
    val asset = representations.distinct().firstNotNullOfOrNull { mime ->
        if (!hasGrant()) return null
        openTyped(mime)
    } ?: return null
    var accepted = false
    try {
        if (!hasGrant() || !asset.isWholeReadOnlyFile()) return null
        // Hand off the original PFD, including the error channel of a reliable pipe.
        accepted = true
        return asset.parcelFileDescriptor
    } finally {
        if (!accepted) asset.close()
    }
}

// A raw descriptor cannot express an asset subrange. Also reject providers that return a
// writable handle or a device/socket when asked for a read-only image.
@RequiresApi(30)
private fun AssetFileDescriptor.isWholeReadOnlyFile(): Boolean {
    if (startOffset != 0L || (declaredLength >= 0 && declaredLength != parcelFileDescriptor.statSize)) {
        return false
    }
    val flags = Os.fcntlInt(fileDescriptor, OsConstants.F_GETFL, 0)
    if ((flags and OsConstants.O_ACCMODE) != OsConstants.O_RDONLY) return false
    val mode = Os.fstat(fileDescriptor).st_mode
    return OsConstants.S_ISREG(mode) || OsConstants.S_ISFIFO(mode)
}
