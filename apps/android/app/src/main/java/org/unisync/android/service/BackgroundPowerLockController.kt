package org.unisync.android.service

import android.annotation.SuppressLint
import android.content.Context
import android.net.wifi.WifiManager
import android.os.Build
import android.os.PowerManager
import android.os.SystemClock
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/**
 * Coordinates a bounded, non-leaking [PowerManager.PARTIAL_WAKE_LOCK] and [WifiManager.WifiLock]
 * while direct file transfers, Team dispatches, or active sync bursts are in flight.
 *
 * Guarantees:
 * - Every WakeLock acquisition uses a bounded timeout so the OS always enforces an upper bound.
 * - Overlapping transfer/burst work is reference-tracked so locks stay held until ALL active work finishes.
 * - [releaseAll] unconditionally releases both locks and cancels pending timers on error or service destruction.
 */
internal class BackgroundPowerLockController(
    context: Context,
    private val wakeLockTimeoutMs: Long = DEFAULT_WAKELOCK_TIMEOUT_MS,
    private val burstLeaseMs: Long = DEFAULT_BURST_LEASE_MS,
    private val clockMs: () -> Long = SystemClock::elapsedRealtime,
    private val onActiveWorkChanged: (Boolean) -> Unit = {}
) {
    private val guard = Any()
    private val appContext = context.applicationContext

    private val wakeLock: PowerManager.WakeLock? = runCatching {
        val pm = appContext.getSystemService(Context.POWER_SERVICE) as? PowerManager
        pm?.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, WAKELOCK_TAG)?.apply {
            setReferenceCounted(false)
        }
    }.getOrNull()

    private val wifiLock: WifiManager.WifiLock? = runCatching {
        val wifi = appContext.getSystemService(Context.WIFI_SERVICE) as? WifiManager
        wifi?.createWifiLock(preferredWifiLockMode(), WIFILOCK_TAG)?.apply {
            setReferenceCounted(false)
        }
    }.getOrNull()

    private var released = false
    private var directTransferActive = false
    private var teamTransferActive = false
    private val activeLeases = mutableSetOf<String>()
    private var burstUntilMs = 0L
    private var burstExpiryJob: Job? = null
    private var wakeLockExpiresAtMs = 0L
    private var lastReportedActive = false

    val hasActiveWork: Boolean
        get() = synchronized(guard) { computeActiveLocked(clockMs()) }

    val isWakeLockHeld: Boolean
        get() = synchronized(guard) { runCatching { wakeLock?.isHeld == true }.getOrDefault(false) }

    val isWifiLockHeld: Boolean
        get() = synchronized(guard) { runCatching { wifiLock?.isHeld == true }.getOrDefault(false) }

    fun setDirectTransferActive(active: Boolean) {
        val changed = synchronized(guard) {
            if (released) return
            directTransferActive = active
            reconcileLocksLocked()
        }
        changed?.let(onActiveWorkChanged)
    }

    fun setTeamTransferActive(active: Boolean) {
        val changed = synchronized(guard) {
            if (released) return
            teamTransferActive = active
            reconcileLocksLocked()
        }
        changed?.let(onActiveWorkChanged)
    }

    fun acquireLease(token: String) {
        if (token.isBlank()) return
        val changed = synchronized(guard) {
            if (released) return
            activeLeases.add(token)
            reconcileLocksLocked()
        }
        changed?.let(onActiveWorkChanged)
    }

    fun releaseLease(token: String) {
        val changed = synchronized(guard) {
            if (released) return
            activeLeases.remove(token)
            reconcileLocksLocked()
        }
        changed?.let(onActiveWorkChanged)
    }

    /**
     * Holds WakeLock + WifiLock for a short bounded sync burst (e.g. incoming paste, OTP,
     * Team offer handshake, or Doze/network reconnect) and automatically releases when quiet.
     */
    fun pulseSyncBurst(scope: CoroutineScope, durationMs: Long = burstLeaseMs) {
        val bounded = durationMs.coerceIn(MIN_BURST_MS, wakeLockTimeoutMs)
        val changed = synchronized(guard) {
            if (released) return
            val now = clockMs()
            val targetUntil = now + bounded
            if (targetUntil > burstUntilMs) {
                burstUntilMs = targetUntil
            }
            val remaining = (burstUntilMs - now).coerceAtLeast(1L)
            burstExpiryJob?.cancel()
            burstExpiryJob = scope.launch {
                delay(remaining)
                expireBurstIfElapsed()
            }
            reconcileLocksLocked()
        }
        changed?.let(onActiveWorkChanged)
    }

    internal fun expireBurstIfElapsed() {
        val changed = synchronized(guard) {
            if (released) return
            if (clockMs() >= burstUntilMs) {
                burstUntilMs = 0L
                burstExpiryJob = null
            }
            reconcileLocksLocked()
        }
        changed?.let(onActiveWorkChanged)
    }

    /**
     * Releases all active transfer/burst work flags while keeping the controller usable
     * (for error recovery when transfer polling fails).
     */
    fun clearActiveTransfers() {
        val changed = synchronized(guard) {
            if (released) return
            directTransferActive = false
            teamTransferActive = false
            reconcileLocksLocked()
        }
        changed?.let(onActiveWorkChanged)
    }

    /** Permanently releases both WakeLock and WifiLock and cancels any pending burst timer. */
    fun releaseAll() {
        val changed = synchronized(guard) {
            released = true
            directTransferActive = false
            teamTransferActive = false
            activeLeases.clear()
            burstUntilMs = 0L
            burstExpiryJob?.cancel()
            burstExpiryJob = null
            releaseUnderlyingLocksLocked()
            val notify = if (lastReportedActive) false else null
            lastReportedActive = false
            notify
        }
        changed?.let(onActiveWorkChanged)
    }

    private fun computeActiveLocked(now: Long): Boolean {
        if (released) return false
        val burstLive = burstUntilMs > now
        return directTransferActive || teamTransferActive || activeLeases.isNotEmpty() || burstLive
    }

    private fun reconcileLocksLocked(): Boolean? {
        val now = clockMs()
        if (burstUntilMs in 1L..now) {
            burstUntilMs = 0L
        }
        val active = computeActiveLocked(now)
        if (active) {
            val continuous = directTransferActive || teamTransferActive || activeLeases.isNotEmpty()
            val desiredTimeout = if (continuous) {
                wakeLockTimeoutMs
            } else {
                (burstUntilMs - now).coerceIn(MIN_BURST_MS, wakeLockTimeoutMs)
            }
            acquireUnderlyingLocksLocked(now, desiredTimeout)
        } else {
            releaseUnderlyingLocksLocked()
        }
        return if (active != lastReportedActive) {
            lastReportedActive = active
            active
        } else {
            null
        }
    }

    private fun acquireUnderlyingLocksLocked(now: Long, timeoutMs: Long) {
        wakeLock?.let { lock ->
            runCatching {
                val needsExtend = !lock.isHeld || (wakeLockExpiresAtMs - now) < (timeoutMs / 2L)
                if (needsExtend) {
                    lock.acquire(timeoutMs)
                    wakeLockExpiresAtMs = now + timeoutMs
                }
            }
        }
        wifiLock?.let { lock ->
            runCatching {
                if (!lock.isHeld) {
                    lock.acquire()
                }
            }
        }
    }

    private fun releaseUnderlyingLocksLocked() {
        wakeLockExpiresAtMs = 0L
        wakeLock?.let { lock ->
            runCatching {
                if (lock.isHeld) lock.release()
            }
        }
        wifiLock?.let { lock ->
            runCatching {
                if (lock.isHeld) lock.release()
            }
        }
    }

    companion object {
        internal const val WAKELOCK_TAG = "UniSync:BackgroundTransferLock"
        internal const val WIFILOCK_TAG = "UniSync:TransferWifiLock"
        internal const val DEFAULT_WAKELOCK_TIMEOUT_MS = 10 * 60 * 1_000L
        internal const val DEFAULT_BURST_LEASE_MS = 15 * 1_000L
        private const val MIN_BURST_MS = 1_000L

        // The explicit SDK argument also lets tests exercise both sides of the API guard.
        @SuppressLint("InlinedApi")
        @Suppress("DEPRECATION")
        internal fun preferredWifiLockMode(sdkInt: Int = Build.VERSION.SDK_INT): Int =
            if (sdkInt >= Build.VERSION_CODES.Q) {
                WifiManager.WIFI_MODE_FULL_LOW_LATENCY
            } else {
                WifiManager.WIFI_MODE_FULL_HIGH_PERF
            }
    }
}
