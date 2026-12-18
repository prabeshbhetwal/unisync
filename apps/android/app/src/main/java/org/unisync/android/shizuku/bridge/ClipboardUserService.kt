package org.unisync.android.shizuku.bridge

import android.content.ClipData
import android.content.ClipDescription
import android.content.ClipboardManager
import android.os.Binder
import android.os.Build
import android.os.IBinder
import android.os.ParcelFileDescriptor
import android.os.Process
import androidx.annotation.Keep
import org.unisync.android.BuildConfig
import kotlin.system.exitProcess

/** Instantiated by Shizuku in its dedicated app_process, never by Android's Service manager. */
@Keep
class ClipboardUserService : IClipboardBridge.Stub() {
    private var monitor: ClipboardMonitor? = null
    private var clientUid: Int? = null

    @Synchronized
    override fun start(callback: IClipboardCallback?): Boolean {
        if (callback == null || Build.VERSION.SDK_INT < 31 || Process.myUid() != Process.SHELL_UID) {
            return false
        }
        val caller = Binder.getCallingUid()
        val identity = Binder.clearCallingIdentity()
        return try {
            val shell = ShellContext.create()
            if (shell.packageManager.getPackageUid(BuildConfig.APPLICATION_ID, 0) != caller) {
                return false
            }
            clientUid = caller
            val current = monitor ?: ClipboardMonitor(
                clipboard = shell::newClipboardManager,
                unlocked = shell::isUnlocked,
                openImage = shell::openImage
            ).also { monitor = it }
            current.start(callback)
        } catch (_: Exception) {
            false
        } finally {
            Binder.restoreCallingIdentity(identity)
        }
    }

    @Synchronized
    override fun stop() {
        val caller = Binder.getCallingUid()
        if (caller != clientUid && caller != Process.myUid()) return
        monitor?.stop()
        monitor = null
        clientUid = null
    }

    @Synchronized
    override fun destroy() {
        // Shizuku sends its reserved destroy transaction from the UserService's own UID.
        val caller = Binder.getCallingUid()
        if (caller != clientUid && caller != Process.myUid()) return
        stop()
        exitProcess(0)
    }
}

/** One registration per client. ClipboardManager dispatches changes serially on its handler. */
internal class ClipboardMonitor(
    private val clipboard: () -> ClipboardManager,
    private val unlocked: () -> Boolean,
    private val openImage: (ImageCandidate) -> ParcelFileDescriptor?,
    private val now: () -> Long = System::currentTimeMillis
) {
    @Volatile private var current: Registration? = null

    @Synchronized
    fun start(callback: IClipboardCallback): Boolean {
        if (current?.callback?.asBinder() == callback.asBinder()) return true
        stop()
        val registration = Registration(callback, clipboard())
        current = registration
        return try {
            callback.asBinder().linkToDeath(registration, 0)
            registration.manager.addPrimaryClipChangedListener(registration)
            true
        } catch (_: Exception) {
            stop()
            false
        }
    }

    @Synchronized
    fun stop() {
        val old = current ?: return
        current = null
        runCatching { old.manager.removePrimaryClipChangedListener(old) }
        runCatching { old.callback.asBinder().unlinkToDeath(old, 0) }
    }

    private inner class Registration(
        val callback: IClipboardCallback,
        val manager: ClipboardManager
    ) : IBinder.DeathRecipient, ClipboardManager.OnPrimaryClipChangedListener {
        // Classification can cause a second change event, including for a pre-existing clip.
        private var lastTimestamp = now()

        override fun binderDied() = synchronized(this@ClipboardMonitor) {
            if (current === this) stop()
        }

        override fun onPrimaryClipChanged() {
            if (current !== this) return
            try {
                if (!unlocked()) return
                val description = manager.primaryClipDescription ?: return
                if (description.isBlocked() || description.isStale()) return
                val source = manager.primaryClip ?: return
                val stamp = source.description.timestamp
                if (source.description.isStale() || source.description.isBlocked()) return
                if (stamp > 0L) lastTimestamp = stamp

                val selection = selectClip(source) ?: return
                if (current !== this || !unlocked()) return
                val image = selection.image?.let { openImage(it) ?: return }
                image.use { publish(selection.clip, it) }
            } catch (_: Exception) {
                // Malformed clips, revoked grants and unavailable providers are local to an event.
            }
        }

        // One UI can return zero. In that case rely on change events and app-side content dedup.
        private fun ClipDescription.isStale() =
            timestamp != 0L && timestamp <= lastTimestamp

        private fun publish(clip: ClipData, image: ParcelFileDescriptor?) {
            if (!unlocked()) return
            synchronized(this@ClipboardMonitor) {
                if (current !== this) return
                try {
                    callback.onClip(clip, image)
                } catch (_: Exception) {
                    stop()
                }
            }
        }
    }
}
