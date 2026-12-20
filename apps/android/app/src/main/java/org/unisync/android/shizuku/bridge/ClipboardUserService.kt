package org.unisync.android.shizuku.bridge

import android.content.ClipData
import android.content.ClipDescription
import android.content.ClipboardManager
import android.os.Binder
import android.os.Build
import android.os.DeadObjectException
import android.os.IBinder
import android.os.ParcelFileDescriptor
import android.os.Process
import androidx.annotation.Keep
import org.unisync.android.BuildConfig
import org.unisync.android.clipboard.computeClipHash
import java.util.concurrent.ArrayBlockingQueue
import java.util.concurrent.Executor
import java.util.concurrent.ThreadPoolExecutor
import java.util.concurrent.TimeUnit
import kotlin.system.exitProcess

/** Instantiated by Shizuku in its dedicated app_process, never by Android's Service manager. */
@Keep
class ClipboardUserService : IClipboardBridge.Stub() {
    private var monitor: ClipboardMonitor? = null
    private var clientUid: Int? = null
    // A provider can block on open. Keep the clipboard looper responsive and
    // bound the queue to the newest pending image in this dedicated process.
    private val imageWorker = ThreadPoolExecutor(
        0, 1, 10L, TimeUnit.SECONDS, ArrayBlockingQueue(1), ThreadPoolExecutor.DiscardOldestPolicy()
    )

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
                openImage = shell::openImage,
                imageWorker = imageWorker
            ).also { monitor = it }
            current.start(callback)
        } catch (_: Exception) {
            false
        } finally {
            Binder.restoreCallingIdentity(identity)
        }
    }

    @Synchronized
    override fun stop(callback: IClipboardCallback?) {
        if (Binder.getCallingUid() != clientUid || callback == null) return
        // A late start completion must never stop a replacement registration.
        // This non-daemon process is dedicated to one UniSync connection. Exit
        // even when the manager has died and cannot perform its usual teardown.
        if (monitor?.isRegistered(callback) == true) destroy()
    }

    @Synchronized
    override fun destroy() {
        // Shizuku sends its reserved destroy transaction from the UserService's own UID.
        val caller = Binder.getCallingUid()
        if (caller != clientUid && caller != Process.myUid()) return
        monitor?.stop()
        monitor = null
        clientUid = null
        exitProcess(0)
    }
}

/** One registration per client. ClipboardManager dispatches changes serially on its handler. */
internal class ClipboardMonitor(
    private val clipboard: () -> ClipboardManager,
    private val unlocked: () -> Boolean,
    private val openImage: (ImageCandidate) -> ParcelFileDescriptor?,
    private val imageWorker: Executor = Executor { it.run() },
    private val now: () -> Long = System::currentTimeMillis
) {
    @Volatile private var current: Registration? = null

    fun isRegistered(callback: IClipboardCallback) = current?.callback?.asBinder() == callback.asBinder()

    @Synchronized
    fun start(callback: IClipboardCallback): Boolean {
        if (isRegistered(callback)) return true
        stop()
        if (!unlocked()) return false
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
        private var lastClock = lastTimestamp
        // Some One UI builds omit timestamps. Android can classify a photo's
        // caption as well as plain text. Keep only a fingerprint for matching
        // delayed notifications, never open the existing image on registration.
        private var previous = manager.primaryClipDescription?.takeIf {
            it.timestamp == 0L && !it.isBlocked() &&
                (!it.hasMimeType("image/*") ||
                    (Build.VERSION.SDK_INT >= 31 &&
                        it.classificationStatus == ClipDescription.CLASSIFICATION_NOT_COMPLETE))
        }?.let {
            manager.primaryClip?.let(::selectClip)?.let { item -> computeClipHash(item.clip) }
        }
        private var lockedEvent = false
        @Volatile private var revision = 0L

        override fun binderDied() = synchronized(this@ClipboardMonitor) {
            if (current === this) stop()
        }

        override fun onPrimaryClipChanged() {
            if (current !== this) return
            try {
                val clock = now()
                if (!unlocked()) {
                    revision++
                    lastTimestamp = clock
                    lastClock = clock
                    lockedEvent = true
                    return
                }
                // Recover if the wall clock was corrected backwards after registration.
                if (clock < lastClock) lastTimestamp = clock - 1
                lastClock = clock
                val description = manager.primaryClipDescription ?: run {
                    revision++
                    previous = null
                    return
                }
                if (description.isStale()) return
                val event = ++revision
                if (description.isBlocked()) return
                val source = manager.primaryClip ?: return
                val stamp = source.description.timestamp
                if (source.description.isStale() || source.description.isBlocked()) return
                if (stamp > 0L) lastTimestamp = stamp

                val selection = selectClip(source) ?: return
                if (stamp == 0L && (lockedEvent || previous != null)) {
                    val fingerprint = computeClipHash(selection.clip)
                    if (lockedEvent) {
                        lockedEvent = false
                        previous = fingerprint
                        return
                    }
                    // A new photo can reuse the same URI. When the only event is
                    // completion of classification, prefer skipping a possible replay.
                    if (previous == fingerprint && (selection.image == null ||
                            (Build.VERSION.SDK_INT >= 31 &&
                                source.description.classificationStatus == ClipDescription.CLASSIFICATION_COMPLETE))
                    ) return
                }
                previous = null
                lockedEvent = false
                if (current !== this || !unlocked()) return
                val image = selection.image
                if (image == null) {
                    publish(event, selection.clip, stamp, null)
                } else {
                    imageWorker.execute {
                        try {
                            if (current !== this || revision != event || !unlocked()) return@execute
                            openImage(image)?.use { publish(event, selection.clip, stamp, it) }
                        } catch (_: Exception) {
                            // A revoked grant or an unavailable representation affects this copy only.
                        }
                    }
                }
            } catch (_: Exception) {
                // Malformed clips, revoked grants and unavailable providers are local to an event.
            }
        }

        // One UI can return zero. In that case rely on change events and app-side content dedup.
        private fun ClipDescription.isStale() =
            timestamp != 0L && timestamp <= lastTimestamp

        private fun publish(event: Long, clip: ClipData, timestamp: Long, image: ParcelFileDescriptor?) {
            if (!unlocked()) return
            synchronized(this@ClipboardMonitor) {
                if (current !== this || revision != event) return
                try {
                    callback.onClip(clip, timestamp, image)
                } catch (_: DeadObjectException) {
                    stop()
                }
            }
        }
    }
}
