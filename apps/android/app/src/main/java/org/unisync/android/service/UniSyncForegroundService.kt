package org.unisync.android.service

import android.app.KeyguardManager
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.content.SharedPreferences
import android.net.wifi.WifiManager
import android.os.Build
import android.os.IBinder
import androidx.core.app.NotificationCompat
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import org.unisync.android.R
import org.unisync.android.clipboard.ClipboardCapture
import org.unisync.android.clipboard.IncomingPasteQueue
import org.unisync.android.clipboard.applyIncomingClipboard
import org.unisync.android.clipboard.canAutoCaptureLegacy
import org.unisync.android.clipboard.clipboardManager
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.ui.MainActivity
import org.unisync.android.ui.state.isUniSyncKeyboardDefault
import org.unisync.android.ui.theme.UniSyncPrefs
import java.io.File

/**
 * Persistent foreground service keeping the Rust E2EE UniSync engine alive on Android.
 *
 * Incoming text can be prepared for Paste when the clipboard revision is readable.
 * The engine handles attachment prefetch. Android uses files in explicit clip actions.
 */
class UniSyncForegroundService : Service() {

    internal enum class EngineState { STOPPED, STARTING, READY, FAILED }

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private var promoted = false
    private var multicastLock: WifiManager.MulticastLock? = null
    private var engineJob: Job? = null
    private val incomingPasteQueue = IncomingPasteQueue()
    private val prefsListener = SharedPreferences.OnSharedPreferenceChangeListener { _, key ->
        if (key == null || key == UniSyncPrefs.KEY_AUTOMATIC_CLIPBOARD_SYNC) {
            incomingPasteQueue.onAutomaticSyncChanged(UniSyncPrefs.automaticClipboardSync(this))
        }
    }
    private val legacyClipboardListener = ClipboardManager.OnPrimaryClipChangedListener {
        if (!canAutoCaptureLegacy(UniSyncPrefs.automaticClipboardSync(this))) return@OnPrimaryClipChangedListener
        val (clip, _) = ClipboardCapture.read(this)
        if (clip != null) scope.launch {
            if (!canAutoCaptureLegacy(UniSyncPrefs.automaticClipboardSync(this@UniSyncForegroundService))) {
                return@launch
            }
            ClipboardCapture.capture(this@UniSyncForegroundService, clip, "Android")
        }
    }

    override fun onCreate() {
        super.onCreate()
        ensureNotificationChannel()
        promoted = runCatching {
            startForeground(NOTIFICATION_ID, buildStatusNotification("Encrypted sync with paired devices"))
        }.isSuccess
        if (!promoted) {
            mutableEngineState.value = EngineState.FAILED
            stopSelf()
            return
        }

        // Acquire Wi-Fi multicast lock so Rust mDNS LAN discovery sees Mac & Windows peers
        runCatching {
            val wifi = applicationContext.getSystemService(Context.WIFI_SERVICE) as WifiManager
            multicastLock = wifi.createMulticastLock("UniSyncMdnsLock").apply {
                setReferenceCounted(true)
                acquire()
            }
        }

        UniSyncPrefs.prefs(this).registerOnSharedPreferenceChangeListener(prefsListener)

        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q) {
            clipboardManager(this).addPrimaryClipChangedListener(legacyClipboardListener)
        }

        scope.launch(Dispatchers.Main.immediate) {
            UniSyncBridge.remotePastes.collect { item ->
                incomingPasteQueue.onRemotePaste(
                    item = item,
                    nowMs = System.currentTimeMillis(),
                    automaticSyncEnabled = UniSyncPrefs.automaticClipboardSync(this@UniSyncForegroundService),
                    accessVersion = clipboardAccessVersion.value.takeIf { canInspectClipboard() }
                )
            }
        }
        scope.launch(Dispatchers.Main.immediate) {
            combine(
                incomingPasteQueue.pending,
                clipboardAccessVersion,
                engineState,
                UniSyncBridge.stateVersion
            ) { pending, access, state, _ ->
                pending?.takeIf { state == EngineState.READY } to access
            }.collectLatest { (pending, access) ->
                if (pending == null) return@collectLatest
                incomingPasteQueue.processPending(
                    entry = pending,
                    currentAccessVersion = access,
                    automaticSyncEnabled = { UniSyncPrefs.automaticClipboardSync(this@UniSyncForegroundService) },
                    allowsTextPaste = {
                        withContext(Dispatchers.IO) {
                            runCatching { UniSyncBridge.clipboardDownloadPolicy().effective.allowsTextPaste }
                                .getOrDefault(false)
                        }
                    },
                    canInspectClipboard = ::canInspectClipboard,
                    apply = { item, revision, allowEmpty ->
                        runCatching { applyIncomingClipboard(item, revision, allowEmpty) }
                    }
                )
            }
        }
        scope.launch {
            val notifications = getSystemService(NotificationManager::class.java)
            UniSyncBridge.stateVersion.map {
                runCatching { UniSyncBridge.getStatus()?.nearbyPairing?.takeIf { it.incoming } }.getOrNull()
            }.distinctUntilChanged().collect { prompt ->
                if (prompt == null) {
                    notifications.cancel(PAIRING_NOTIFICATION_ID)
                } else {
                    val openApp = PendingIntent.getActivity(
                        this@UniSyncForegroundService, PAIRING_NOTIFICATION_ID,
                        Intent(this@UniSyncForegroundService, MainActivity::class.java),
                        PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
                    )
                    val notification = NotificationCompat.Builder(this@UniSyncForegroundService, PAIRING_CHANNEL_ID)
                        .setSmallIcon(R.drawable.ic_stat_unisync)
                        .setContentTitle("UniSync pairing request")
                        .setContentText("${prompt.deviceName} wants to pair. Open UniSync to respond.")
                        .setContentIntent(openApp)
                        .setVisibility(NotificationCompat.VISIBILITY_PRIVATE)
                        .setAutoCancel(true)
                        .build()
                    runCatching { notifications.notify(PAIRING_NOTIFICATION_ID, notification) }
                }
            }
        }
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (!promoted) return START_NOT_STICKY
        if (engineJob?.isActive != true) {
            mutableEngineState.value = EngineState.STARTING
            engineJob = scope.launch(Dispatchers.Main.immediate) {
                val ready = withContext(nativeLifecycleDispatcher) {
                    val dataDir = profileDirectory(this@UniSyncForegroundService)
                    val deviceName = "${Build.MANUFACTURER} ${Build.MODEL}".trim()
                    runCatching { dataDir.isDirectory && UniSyncBridge.start(dataDir.absolutePath, deviceName).optBoolean("ok") }
                        .getOrDefault(false)
                }
                mutableEngineState.value = if (ready) EngineState.READY else EngineState.FAILED
                while (ready && isActive) {
                    runCatching { ClipboardCapture.cleanupImports() }
                    delay(5 * 60 * 1_000L)
                }
            }
        }
        return START_STICKY
    }

    override fun onDestroy() {
        UniSyncPrefs.prefs(this).unregisterOnSharedPreferenceChangeListener(prefsListener)
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q) {
            clipboardManager(this).removePrimaryClipChangedListener(legacyClipboardListener)
        }
        scope.cancel()
        if (promoted) mutableEngineState.value = EngineState.STOPPED
        runCatching {
            if (multicastLock?.isHeld == true) multicastLock?.release()
        }
        if (engineJob != null) nativeCleanupScope.launch { runCatching { UniSyncBridge.stop() } }
        getSystemService(NotificationManager::class.java).cancel(PAIRING_NOTIFICATION_ID)
        super.onDestroy()
    }

    override fun onBind(intent: Intent?): IBinder? = null

    private fun canInspectClipboard(): Boolean =
        !getSystemService(KeyguardManager::class.java).isDeviceLocked &&
            (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q || mainHasClipboardFocus || isUniSyncKeyboardDefault(this))

    private fun ensureNotificationChannel() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            val channel = NotificationChannel(
                CHANNEL_ID,
                "UniSync Background Sync",
                NotificationManager.IMPORTANCE_MIN
            ).apply {
                description = "Keeps end-to-end encrypted clipboard sync active"
                setShowBadge(false)
            }
            val nm = getSystemService(NotificationManager::class.java)
            nm.createNotificationChannel(channel)
            nm.createNotificationChannel(NotificationChannel(
                PAIRING_CHANNEL_ID, "UniSync pairing requests", NotificationManager.IMPORTANCE_DEFAULT
            ))
        }
    }

    private fun buildStatusNotification(text: String): Notification {
        val openIntent = Intent(this, MainActivity::class.java)
        val pi = PendingIntent.getActivity(
            this,
            0,
            openIntent,
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
        )
        return NotificationCompat.Builder(this, CHANNEL_ID)
            .setContentTitle("UniSync")
            .setContentText(text)
            .setSmallIcon(R.drawable.ic_stat_unisync)
            .setOngoing(true)
            .setContentIntent(pi)
            .build()
    }

    companion object {
        private val nativeLifecycleDispatcher = Dispatchers.IO.limitedParallelism(1)
        private val nativeCleanupScope = CoroutineScope(SupervisorJob() + nativeLifecycleDispatcher)
        private val mutableEngineState = MutableStateFlow(EngineState.STOPPED)
        internal val engineState = mutableEngineState.asStateFlow()
        private val clipboardAccessVersion = MutableStateFlow(0L)
        private var mainHasClipboardFocus = false
        private var stoppedByUser = false

        internal fun reportMainClipboardFocus(hasFocus: Boolean) {
            if (mainHasClipboardFocus == hasFocus) return
            mainHasClipboardFocus = hasFocus
            clipboardAccessChanged()
        }

        internal fun clipboardAccessChanged() {
            clipboardAccessVersion.update { it + 1 }
        }

        internal suspend fun awaitEngine(): Boolean =
            withTimeoutOrNull(10_000) {
                engineState.first { it == EngineState.READY || it == EngineState.FAILED } == EngineState.READY
            } == true

        private const val CHANNEL_ID = "unisync_sync_channel"
        private const val NOTIFICATION_ID = 14129
        private const val PAIRING_CHANNEL_ID = "unisync_pairing_requests"
        private const val PAIRING_NOTIFICATION_ID = 14130

        fun profileDirectory(context: Context): File = context.filesDir.resolve("unisync-data")

        fun hasProfile(context: Context): Boolean = profileDirectory(context).isDirectory

        fun start(context: Context): Boolean {
            stoppedByUser = false
            return requestStart(context)
        }

        internal fun startFromDefaultKeyboard(context: Context, explicit: Boolean): Boolean =
            if (explicit) start(context) else !stoppedByUser && requestStart(context)

        internal fun stop(context: Context) {
            stoppedByUser = true
            context.stopService(Intent(context, UniSyncForegroundService::class.java))
        }

        private fun requestStart(context: Context): Boolean {
            if (!profileDirectory(context).isDirectory) return false
            if (engineState.value == EngineState.STARTING || engineState.value == EngineState.READY) return true
            return runCatching {
                context.startForegroundService(Intent(context, UniSyncForegroundService::class.java))
                mutableEngineState.value = EngineState.STARTING
                true
            }.getOrDefault(false)
        }
    }
}
