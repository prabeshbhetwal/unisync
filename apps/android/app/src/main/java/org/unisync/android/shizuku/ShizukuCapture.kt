package org.unisync.android.shizuku

import android.app.KeyguardManager
import android.content.ClipData
import android.content.ComponentName
import android.content.Context
import android.content.ServiceConnection
import android.content.pm.PackageManager
import android.os.Binder
import android.os.Build
import android.os.IBinder
import android.os.ParcelFileDescriptor
import android.os.Process
import android.os.UserManager
import java.lang.SecurityException
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.channels.BufferOverflow
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.unisync.android.BuildConfig
import org.unisync.android.shizuku.bridge.ClipboardUserService
import org.unisync.android.shizuku.bridge.IClipboardBridge
import org.unisync.android.shizuku.bridge.IClipboardCallback
import org.unisync.android.ui.theme.UniSyncPrefs
import rikka.shizuku.Shizuku

internal enum class ShizukuStatus {
    OFF, UNAVAILABLE, NEEDS_PERMISSION, DENIED, CONNECTING, ACTIVE, PAUSED, ERROR
}

private const val PERMISSION_REQUEST = 7642

internal fun shizukuSupported(context: Context): Boolean =
    Build.VERSION.SDK_INT >= Build.VERSION_CODES.S && context.getSystemService(UserManager::class.java).isSystemUser

/** Permission is only requested by an explicit tap. Never prompt during service startup. */
internal interface ShizukuAccess {
    fun preflight(): ShizukuStatus
    fun requestPermission()
    fun bind(connection: ServiceConnection)
    fun unbind(connection: ServiceConnection)
}

private class Manager(context: Context) : ShizukuAccess {
    private val args = Shizuku.UserServiceArgs(ComponentName(context, ClipboardUserService::class.java))
        .processNameSuffix("clipboard")
        .version(BuildConfig.VERSION_CODE)
        .daemon(false)

    override fun preflight(): ShizukuStatus = when {
        !Shizuku.pingBinder() -> ShizukuStatus.UNAVAILABLE
        Shizuku.isPreV11() || Shizuku.getVersion() < 13 || Shizuku.getUid() != Process.SHELL_UID -> ShizukuStatus.ERROR
        // The SDK caches successful self checks. A server-side call enforces
        // today's authorization even if this process survived a revocation.
        Shizuku.checkSelfPermission() == PackageManager.PERMISSION_GRANTED -> try {
            if (Shizuku.checkRemotePermission("android.permission.READ_CLIPBOARD_IN_BACKGROUND") ==
                PackageManager.PERMISSION_GRANTED
            ) ShizukuStatus.CONNECTING else ShizukuStatus.ERROR
        } catch (_: SecurityException) {
            ShizukuStatus.DENIED
        }
        Shizuku.shouldShowRequestPermissionRationale() -> ShizukuStatus.DENIED
        else -> ShizukuStatus.NEEDS_PERMISSION
    }

    override fun requestPermission() = Shizuku.requestPermission(PERMISSION_REQUEST)
    override fun bind(connection: ServiceConnection) = Shizuku.bindUserService(args, connection)

    override fun unbind(connection: ServiceConnection) {
        // Detach the SDK's cached callback before removing this non-daemon service.
        runCatching { Shizuku.unbindUserService(args, connection, false) }
        runCatching { Shizuku.unbindUserService(args, connection, true) }
    }
}

/** Owned by UniSyncForegroundService. Connection changes run on main, imports on IO. */
internal class ShizukuCapture(
    private val context: Context,
    private val scope: CoroutineScope,
    private val status: MutableStateFlow<ShizukuStatus>,
    private val engineReady: () -> Boolean,
    private val manager: ShizukuAccess = Manager(context)
) {
    @Volatile private var current: Session? = null
    private var closed = false
    private var reconnect: Job? = null
    private var retries = 0
    private val received = Shizuku.OnBinderReceivedListener {
        if (!closed && status.value == ShizukuStatus.CONNECTING) disconnect()
        refresh()
    }
    private val dead = Shizuku.OnBinderDeadListener {
        if (!closed) {
            disconnect()
            refresh()
        }
    }
    private val permission = Shizuku.OnRequestPermissionResultListener { request, result ->
        if (!closed && request == PERMISSION_REQUEST) {
            refresh()
            if (result != PackageManager.PERMISSION_GRANTED && status.value == ShizukuStatus.NEEDS_PERMISSION) {
                status.value = ShizukuStatus.DENIED
            }
        }
    }

    fun start(requestPermission: Boolean = false) {
        Shizuku.addBinderReceivedListener(received)
        Shizuku.addBinderDeadListener(dead)
        Shizuku.addRequestPermissionResultListener(permission)
        refresh(requestPermission)
    }

    private fun enabled() = engineReady() && UniSyncPrefs.shizukuCapture(context) &&
        UniSyncPrefs.automaticClipboardSync(context) && shizukuSupported(context)

    private fun unlocked(): Boolean {
        val lock = context.getSystemService(KeyguardManager::class.java)
        return !lock.isDeviceLocked && !lock.isKeyguardLocked
    }

    fun pauseForLock() {
        if (closed) return
        disconnect()
        if (status.value == ShizukuStatus.CONNECTING || status.value == ShizukuStatus.ACTIVE) {
            status.value = ShizukuStatus.PAUSED
        }
    }

    fun refresh(requestPermission: Boolean = false) {
        retries = 0
        connect(requestPermission)
    }

    private fun connect(requestPermission: Boolean) {
        if (closed) return
        val next = when {
            !UniSyncPrefs.shizukuCapture(context) -> ShizukuStatus.OFF
            !enabled() || !unlocked() -> ShizukuStatus.PAUSED
            else -> runCatching { manager.preflight() }.getOrDefault(ShizukuStatus.ERROR)
        }
        if (next != ShizukuStatus.CONNECTING) {
            disconnect()
            status.value = next
            if (requestPermission && next == ShizukuStatus.NEEDS_PERMISSION) {
                runCatching { manager.requestPermission() }.onFailure { status.value = ShizukuStatus.ERROR }
            }
            return
        }
        if (current != null) return
        reconnect?.cancel()
        status.value = ShizukuStatus.CONNECTING
        val session = Session()
        current = session
        session.timeout = scope.launch(Dispatchers.Main) {
            delay(12_000)
            if (current === session && status.value == ShizukuStatus.CONNECTING) fail()
        }
        runCatching { manager.bind(session) }.onFailure { fail(retry = true) }
    }

    private fun fail(retry: Boolean = false) {
        disconnect()
        status.value = ShizukuStatus.ERROR
        // A quick unlock can race the previous helper's termination. Give the
        // SDK a chance to clear the dead binder, but don't spin on a broken ROM.
        if (retry && retries < 3) {
            val wait = 1_000L shl retries++
            reconnect = scope.launch(Dispatchers.Main) {
                delay(wait)
                connect(requestPermission = false)
            }
        }
    }

    private fun disconnect() {
        reconnect?.cancel()
        val old = current ?: return
        current = null
        old.timeout?.cancel()
        old.worker?.cancel()
        old.events.cancel()
        // The helper may outlive a lost manager binder. Stop listening through the
        // direct one-way connection even if Shizuku cannot process an unbind.
        old.stopRemote()
        manager.unbind(old)
    }

    fun close() {
        closed = true
        Shizuku.removeBinderReceivedListener(received)
        Shizuku.removeBinderDeadListener(dead)
        Shizuku.removeRequestPermissionResultListener(permission)
        disconnect()
        status.value = if (UniSyncPrefs.shizukuCapture(context)) ShizukuStatus.PAUSED else ShizukuStatus.OFF
    }

    private class Event(val clip: ClipData, val timestamp: Long, val image: ParcelFileDescriptor?) {
        fun close() { runCatching { image?.close() } }
    }

    private inner class Session : ServiceConnection {
        var timeout: Job? = null
        var worker: Job? = null
        val events = Channel<Event>(8, BufferOverflow.DROP_OLDEST, onUndeliveredElement = Event::close)
        private var remote: IClipboardBridge? = null

        private fun allowed() = current === this && enabled() && unlocked()

        private fun authorized(): Boolean {
            if (!allowed()) return false
            val access = runCatching { manager.preflight() }.getOrDefault(ShizukuStatus.ERROR)
            if (access == ShizukuStatus.CONNECTING) return allowed()
            scope.launch(Dispatchers.Main) {
                if (current === this@Session) {
                    disconnect()
                    status.value = access
                }
            }
            return false
        }

        fun stopRemote() {
            runCatching { remote?.stop(callback) }
        }

        private val callback = object : IClipboardCallback.Stub() {
            override fun onClip(clip: ClipData?, timestamp: Long, image: ParcelFileDescriptor?) {
                if (Binder.getCallingUid() == Process.SHELL_UID && clip != null && current === this@Session &&
                    events.trySend(Event(clip, timestamp, image)).isSuccess
                ) return
                runCatching { image?.close() }
            }
        }

        override fun onServiceConnected(name: ComponentName, binder: IBinder) {
            if (current !== this || remote != null) return
            val bridge = IClipboardBridge.Stub.asInterface(binder)
            remote = bridge
            worker = scope.launch(Dispatchers.Main) {
                if (current !== this@Session) return@launch
                val ok = withContext(Dispatchers.IO) {
                    val started = runCatching { allowed() && bridge.start(callback) }.getOrDefault(false)
                    // Binder calls are not cancellable. Clean up on this thread
                    // before returning into a possibly cancelled Main continuation.
                    if (started && current !== this@Session) stopRemote()
                    started
                }
                if (current !== this@Session) return@launch
                if (!ok) return@launch fail(retry = true)
                timeout?.cancel()
                status.value = ShizukuStatus.ACTIVE
                launch {
                    delay(10_000)
                    if (current === this@Session) retries = 0
                }
                withContext(Dispatchers.IO) {
                    for (event in events) {
                        try {
                            if (authorized()) {
                                captureBridgeClip(context, event.clip, event.image, event.timestamp, ::authorized, ::allowed)
                            }
                        } catch (cancel: CancellationException) {
                            throw cancel
                        } catch (_: Exception) {
                            // A malformed or expired clip must not stop later copies or expose its data.
                        } finally {
                            event.close()
                        }
                    }
                }
            }
        }

        override fun onServiceDisconnected(name: ComponentName) {
            if (current !== this) return
            // Let the SDK finish removing its old ServiceConnection before binding again.
            scope.launch(Dispatchers.Main) {
                if (current !== this@Session) return@launch
                fail(retry = true)
            }
        }
    }
}
