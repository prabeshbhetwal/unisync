package org.unisync.android.service

import android.app.KeyguardManager
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.BroadcastReceiver
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.SharedPreferences
import android.content.pm.ServiceInfo
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.net.wifi.WifiManager
import android.os.Build
import android.os.IBinder
import android.os.PowerManager
import android.os.SystemClock
import android.util.Log
import androidx.core.app.NotificationCompat
import androidx.core.app.ServiceCompat
import androidx.core.content.ContextCompat
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableSharedFlow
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
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import org.unisync.android.R
import org.unisync.android.clipboard.ClipboardCapture
import org.unisync.android.clipboard.ClipboardFiles
import org.unisync.android.clipboard.IncomingPasteQueue
import org.unisync.android.clipboard.SendStageManager
import org.unisync.android.clipboard.applyIncomingClipboard
import org.unisync.android.clipboard.canAutoCaptureInService
import org.unisync.android.clipboard.clipboardManager
import org.unisync.android.clipboard.receivedFilesDirectory
import org.unisync.android.clipboard.writeTextClip
import org.unisync.android.nativebridge.EngineStatus
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.otp.OtpCaptureCoordinator
import org.unisync.android.otp.OtpNotificationManager
import org.unisync.android.shizuku.ShizukuCapture
import org.unisync.android.shizuku.ShizukuStatus
import org.unisync.android.shizuku.cleanBridgeCache
import org.unisync.android.shizuku.shizukuSupported
import org.unisync.android.ui.MainActivity
import org.unisync.android.ui.state.buildE2eeChip
import org.unisync.android.ui.state.isUniSyncKeyboardDefault
import org.unisync.android.ui.theme.UniSyncPrefs
import java.io.File
import java.util.concurrent.atomic.AtomicBoolean

/**
 * Persistent foreground service keeping the Rust E2EE UniSync engine alive on Android.
 *
 * Manages Wi-Fi-only MulticastLock power hygiene, network & Doze reconnect callbacks,
 * persisted relay & transfer auto-accept restoration, dynamic status notifications with
 * Capture / Stop actions, and incoming pairing / file-transfer alerts.
 */
class UniSyncForegroundService : Service() {

    internal enum class EngineState { STOPPED, STARTING, READY, FAILED }

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private var promoted = false
    private var engineReady = false
    private val destroyed = AtomicBoolean(false)
    private val multicastGuard = Any()
    private var multicastLock: WifiManager.MulticastLock? = null
    @Volatile
    private var isOnWifi = false
    @Volatile
    private var screenInteractive = true
    private var networkCallbackRegistered = false
    private var receiverRegistered = false
    private var clipboardRegistered = false
    private var emptyClipboardRetry: Job? = null
    private var reconnectDebounceJob: Job? = null
    private var engineJob: Job? = null
    private var engineAttempt = -1L
    private val incomingPasteQueue = IncomingPasteQueue()
    private val otpAlerts = Mutex()
    private var shizuku: ShizukuCapture? = null

    private fun refreshShizuku(requestPermission: Boolean = false) {
        if (destroyed.get()) return
        if (!UniSyncPrefs.shizukuCapture(this) || !shizukuSupported(this) ||
            !UniSyncPrefs.automaticClipboardSync(this) || engineState.value != EngineState.READY
        ) {
            shizuku?.close()
            shizuku = null
            mutableShizukuStatus.value = if (UniSyncPrefs.shizukuCapture(this)) ShizukuStatus.PAUSED else ShizukuStatus.OFF
            return
        }
        val active = shizuku
        if (active != null) {
            active.refresh(requestPermission)
        } else {
            shizuku = ShizukuCapture(applicationContext, scope, mutableShizukuStatus, engineReady = {
                !destroyed.get() && !stoppedByUser.get() && engineState.value == EngineState.READY
            }).also { it.start(requestPermission) }
        }
    }

    private val prefsListener = SharedPreferences.OnSharedPreferenceChangeListener { _, key ->
        if (key == null || key == UniSyncPrefs.KEY_OTP_SYNC_ENABLED || key == UniSyncPrefs.KEY_OTP_MASK_BY_DEFAULT) {
            scope.launch { reconcileOtpAlerts() }
        }
        if (key == null || key == UniSyncPrefs.KEY_AUTOMATIC_CLIPBOARD_SYNC) {
            incomingPasteQueue.onAutomaticSyncChanged(UniSyncPrefs.automaticClipboardSync(this))
        }
        if (key == null || key == UniSyncPrefs.KEY_AUTOMATIC_CLIPBOARD_SYNC || key == UniSyncPrefs.KEY_SHIZUKU_CAPTURE) {
            refreshShizuku()
        }
        if (key == UniSyncPrefs.KEY_DEVICE_NAME && mutableEngineState.value == EngineState.READY) {
            val clean = UniSyncPrefs.deviceName(this).trim()
            if (clean.isNotEmpty()) {
                scope.launch {
                    runCatching { UniSyncBridge.setDeviceName(clean) }
                }
            }
        }
    }

    private suspend fun reconcileOtpAlerts() = otpAlerts.withLock {
        OtpNotificationManager.reconcile(this)
    }

    private fun canObserveCopies(): Boolean =
        !destroyed.get() && !stoppedByUser.get() && canAutoCaptureInService(this)

    private val clipboardListener = ClipboardManager.OnPrimaryClipChangedListener {
        emptyClipboardRetry?.cancel()
        if (mainHasClipboardFocus.get() || !canObserveCopies()) return@OnPrimaryClipChangedListener
        val initial = ClipboardCapture.read(this)
        emptyClipboardRetry = scope.launch(Dispatchers.Main.immediate) {
            val context = this@UniSyncForegroundService
            val (clip, _) = ClipboardCapture.retryEmptyRead(context, initial) {
                !mainHasClipboardFocus.get() && canObserveCopies()
            }
            // A later callback supersedes a pending read, never an import already in progress.
            if (clip != null) scope.launch {
                ClipboardCapture.capture(context, clip, "Android", ::canObserveCopies)
            }
        }
    }

    private val networkCallback = object : ConnectivityManager.NetworkCallback() {
        override fun onAvailable(network: Network) {
            refreshWifiState()
            scheduleConnectivityRefresh()
        }

        override fun onCapabilitiesChanged(network: Network, networkCapabilities: NetworkCapabilities) {
            isOnWifi = networkCapabilities.hasTransport(NetworkCapabilities.TRANSPORT_WIFI)
            updateMulticastLock()
            scheduleConnectivityRefresh()
        }

        override fun onLost(network: Network) {
            refreshWifiState()
            scheduleConnectivityRefresh()
        }
    }

    private val systemStateReceiver = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) {
            when (intent.action) {
                PowerManager.ACTION_DEVICE_IDLE_MODE_CHANGED -> {
                    val pm = getSystemService(PowerManager::class.java)
                    if (pm != null && !pm.isDeviceIdleMode) {
                        scheduleConnectivityRefresh()
                    }
                }
                Intent.ACTION_SCREEN_OFF -> {
                    screenInteractive = false
                    shizuku?.pauseForLock()
                    updateMulticastLock()
                }
                Intent.ACTION_USER_PRESENT -> shizuku?.refresh()
                Intent.ACTION_SCREEN_ON -> {
                    screenInteractive = true
                    shizuku?.refresh()
                    refreshWifiState()
                    scheduleConnectivityRefresh()
                }
            }
        }
    }

    override fun onCreate() {
        super.onCreate()
        ensureNotificationChannels()
        promoted = runCatching {
            ServiceCompat.startForeground(
                this,
                NOTIFICATION_ID,
                buildStatusNotification("Starting encrypted sync…"),
                foregroundServiceType()
            )
        }.isSuccess
        if (!promoted) {
            synchronized(UniSyncForegroundService) {
                clearPendingStart()
                if (!stoppedByUser.get()) mutableEngineState.value = EngineState.FAILED
                stopSelf()
            }
            return
        }

        screenInteractive = runCatching {
            getSystemService(PowerManager::class.java)?.isInteractive ?: true
        }.getOrDefault(true)

        // Prepare Wi-Fi MulticastLock (acquired strictly while active network has TRANSPORT_WIFI and screen is on).
        runCatching {
            val wifi = applicationContext.getSystemService(Context.WIFI_SERVICE) as WifiManager
            multicastLock = wifi.createMulticastLock("UniSyncMdnsLock").apply {
                setReferenceCounted(false)
            }
        }
        refreshWifiState()

        runCatching {
            val cm = getSystemService(ConnectivityManager::class.java)
            cm?.registerDefaultNetworkCallback(networkCallback)
            networkCallbackRegistered = cm != null
        }

        runCatching {
            val filter = IntentFilter().apply {
                addAction(PowerManager.ACTION_DEVICE_IDLE_MODE_CHANGED)
                addAction(Intent.ACTION_SCREEN_OFF)
                addAction(Intent.ACTION_SCREEN_ON)
                addAction(Intent.ACTION_USER_PRESENT)
            }
            ContextCompat.registerReceiver(this, systemStateReceiver, filter, ContextCompat.RECEIVER_NOT_EXPORTED)
            receiverRegistered = true
        }

        UniSyncPrefs.prefs(this).registerOnSharedPreferenceChangeListener(prefsListener)

        scope.launch(Dispatchers.Main.immediate) {
            shizukuRequests.collect { refreshShizuku(permissionRequested.getAndSet(false)) }
        }

        // The selected IME's service can be unbound while Gallery has no text field.
        clipboardManager(this).addPrimaryClipChangedListener(clipboardListener)
        clipboardRegistered = true
        clipboardObservers++

        // Space changes, Work Safe and remote burns all advance the bridge version.
        // Serialize the visibility check and post with cleanup so a stale post cannot win.
        scope.launch {
            UniSyncBridge.stateVersion.collect { reconcileOtpAlerts() }
        }
        scope.launch {
            combine(engineState, UniSyncBridge.stateVersion) { state, _ -> state }
                .collect { state ->
                    if (state == EngineState.READY) {
                        ClipboardFiles.pruneUnavailable(this@UniSyncForegroundService)
                    }
                }
        }
        scope.launch(Dispatchers.Main.immediate) {
            UniSyncBridge.remotePastes.collect { item ->
                val now = System.currentTimeMillis()
                if (item.isOtp) {
                    if (item.isExpired(now)) return@collect
                    val otpCode = otpAlerts.withLock {
                        val active = withContext(Dispatchers.IO) {
                            UniSyncBridge.listActiveOtps().firstOrNull { it.id == item.id }
                                ?.takeIf { UniSyncBridge.visibleInWorkspace(it.id) }
                        } ?: return@collect
                        if (!OtpNotificationManager.postIncomingOtp(this@UniSyncForegroundService, active)) return@collect
                        active.otpInfo?.normalizedCode
                    }
                    if (!otpCode.isNullOrBlank() &&
                        UniSyncPrefs.otpAutoCopyIncoming(this@UniSyncForegroundService) &&
                        canInspectClipboard()
                    ) {
                        runCatching {
                            this@UniSyncForegroundService.writeTextClip("UniSync Code", otpCode, sensitive = true)
                        }
                    }
                    return@collect
                }
                incomingPasteQueue.onRemotePaste(
                    item = item,
                    nowMs = now,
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
                var hydratedItem = pending.item
                incomingPasteQueue.processPending(
                    entry = pending,
                    currentAccessVersion = access,
                    automaticSyncEnabled = { UniSyncPrefs.automaticClipboardSync(this@UniSyncForegroundService) },
                    allowsTextPaste = {
                        withContext(Dispatchers.IO) {
                            val allowed = runCatching {
                                UniSyncBridge.clipboardDownloadPolicy().effective.allowsTextPaste &&
                                    UniSyncBridge.visibleInWorkspace(pending.item.id)
                            }.getOrDefault(false)
                            if (allowed) {
                                val previewBytes = pending.item.previewText.encodeToByteArray().size.toLong()
                                if (pending.item.totalSizeBytes > previewBytes) {
                                    val full = runCatching { UniSyncBridge.itemText(pending.item.id) }.getOrNull()
                                    if (full != null) {
                                        hydratedItem = pending.item.copy(
                                            previewText = full.text ?: pending.item.previewText,
                                            clipboardHtml = full.html ?: pending.item.clipboardHtml
                                        )
                                    }
                                }
                            }
                            allowed
                        }
                    },
                    canInspectClipboard = ::canInspectClipboard,
                    apply = { _, revision, allowEmpty ->
                        runCatching { applyIncomingClipboard(hydratedItem, revision, allowEmpty) }
                    }
                )
            }
        }

        // Dynamically update the ongoing foreground status notification from shared debounced status flow.
        scope.launch {
            val notifications = getSystemService(NotificationManager::class.java)
            combine(UniSyncBridge.status, UniSyncBridge.relayConfigured, engineState, shizukuStatus) { status, relay, state, capture ->
                val base = formatNotificationText(status, relay || UniSyncPrefs.relayActive(this@UniSyncForegroundService), state)
                when (capture) {
                    ShizukuStatus.UNAVAILABLE -> "Start Shizuku to resume background capture"
                    ShizukuStatus.DENIED, ShizukuStatus.NEEDS_PERMISSION -> "Allow Shizuku access in Capture"
                    ShizukuStatus.ERROR -> "Shizuku capture stopped. Open Capture to retry."
                    ShizukuStatus.ACTIVE -> "$base · Shizuku active"
                    else -> base
                }
            }.distinctUntilChanged().collect { text ->
                if (!destroyed.get() && promoted) {
                    runCatching { notifications.notify(NOTIFICATION_ID, buildStatusNotification(text)) }
                }
            }
        }

        // Observe incoming nearby pairing requests from shared debounced status flow.
        scope.launch {
            val notifications = getSystemService(NotificationManager::class.java)
            UniSyncBridge.status
                .map { it?.nearbyPairing?.takeIf { prompt -> prompt.incoming } }
                .distinctUntilChanged()
                .collect { prompt ->
                    if (prompt == null) {
                        notifications.cancel(PAIRING_NOTIFICATION_ID)
                    } else {
                        val openApp = PendingIntent.getActivity(
                            this@UniSyncForegroundService,
                            PAIRING_NOTIFICATION_ID,
                            Intent(this@UniSyncForegroundService, MainActivity::class.java).apply {
                                putExtra(EXTRA_OPEN_TAB, TAB_CIRCLE)
                            },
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

        // Observe incoming file transfer offers & clean up completed send-stage directories.
        scope.launch {
            val notifications = getSystemService(NotificationManager::class.java)
            UniSyncBridge.stateVersion.collect {
                if (engineState.value != EngineState.READY) return@collect
                delay(200)
                val transfers = SendStageManager.refreshTransfers(this@UniSyncForegroundService) ?: return@collect
                val incomingOffers = transfers.filter { it.direction == "incoming" && it.status == "offered" }
                if (incomingOffers.isEmpty() || mainHasClipboardFocus.get()) {
                    notifications.cancel(TRANSFER_NOTIFICATION_ID)
                } else {
                    val first = incomingOffers.first()
                    val title = if (incomingOffers.size == 1) {
                        "Incoming file from ${first.peerDeviceName}"
                    } else {
                        "${incomingOffers.size} incoming file transfers"
                    }
                    val body = if (incomingOffers.size == 1) {
                        "${first.totalFiles} file(s) waiting for your approval"
                    } else {
                        "Open UniSync Transfers tab to accept or decline"
                    }
                    val openSend = PendingIntent.getActivity(
                        this@UniSyncForegroundService,
                        TRANSFER_NOTIFICATION_ID,
                        Intent(this@UniSyncForegroundService, MainActivity::class.java).apply {
                            putExtra(EXTRA_OPEN_TAB, TAB_SEND)
                        },
                        PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
                    )
                    val notification = NotificationCompat.Builder(this@UniSyncForegroundService, TRANSFERS_CHANNEL_ID)
                        .setSmallIcon(R.drawable.ic_stat_unisync)
                        .setContentTitle(title)
                        .setContentText(body)
                        .setContentIntent(openSend)
                        .setVisibility(NotificationCompat.VISIBILITY_PRIVATE)
                        .setAutoCancel(true)
                        .build()
                    runCatching { notifications.notify(TRANSFER_NOTIFICATION_ID, notification) }
                }
            }
        }
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == ACTION_STOP) {
            markStopped()
            stopSelf(startId)
            return START_NOT_STICKY
        }
        if (!promoted) return START_NOT_STICKY
        val attempt = acceptStart(engineReady)
        if (attempt == null) {
            stopSelf(startId)
            return START_NOT_STICKY
        }
        if (engineJob?.isActive != true || (!engineReady && engineAttempt != attempt)) {
            engineJob?.cancel()
            engineAttempt = attempt
            engineJob = scope.launch(Dispatchers.Main.immediate) {
                val ready = withContext(nativeLifecycleDispatcher) {
                    val dataDir = profileDirectory(this@UniSyncForegroundService)
                    val deviceName = UniSyncPrefs.deviceName(this@UniSyncForegroundService)
                    val started = runCatching {
                        if (!dataDir.isDirectory) {
                            Log.e(LOG_TAG, "Profile directory missing: ${dataDir.absolutePath}")
                            false
                        } else {
                            val res = UniSyncBridge.start(dataDir.absolutePath, deviceName)
                            val ok = res.optBoolean("ok")
                            if (!ok) {
                                Log.e(
                                    LOG_TAG,
                                    "UniSyncBridge.start failed: ${res.optString("error", res.toString())}"
                                )
                            }
                            ok
                        }
                    }.onFailure { err ->
                        Log.e(LOG_TAG, "UniSyncBridge.start threw exception", err)
                    }.getOrDefault(false)
                    if (started) {
                        applyPersistedEngineSettings()
                        if (UniSyncPrefs.getBoolean(applicationContext, UniSyncPrefs.KEY_LINK_PREVIEWS, false)) {
                            runCatching {
                                UniSyncBridge.workspace("workspace.linkPreviews", org.json.JSONObject().put("enabled", true))
                            }
                        }
                    }
                    started
                }
                if (!ready) {
                    synchronized(UniSyncForegroundService) {
                        if (attempt == stopGeneration &&
                            mutableEngineState.compareAndSet(EngineState.STARTING, EngineState.FAILED)
                        ) stopSelf()
                    }
                    return@launch
                }
                engineReady = true
                mutableEngineState.compareAndSet(EngineState.STARTING, EngineState.READY)
                launch(Dispatchers.IO) { org.unisync.android.ui.screens.MailCodes.resume(applicationContext) }
                refreshShizuku()
                // Initial network and resume callbacks can arrive before native startup.
                scheduleConnectivityRefresh()
                while (isActive) {
                    runCatching { ClipboardCapture.cleanupImports() }
                    delay(5 * 60 * 1_000L)
                }
            }
        }
        return START_STICKY
    }

    private fun applyPersistedEngineSettings() {
        runCatching { cleanBridgeCache(applicationContext) }
        runCatching { SendStageManager.refreshTransfers(this) }

        val savedDeviceName = UniSyncPrefs.deviceName(this).trim()
        if (savedDeviceName.isNotEmpty()) {
            runCatching { UniSyncBridge.setDeviceName(savedDeviceName) }
        }

        val savedRelayUrl = UniSyncPrefs.relayUrl(this)
        if (savedRelayUrl.isNotBlank()) {
            val token = UniSyncPrefs.relayToken(this)
            val ok = runCatching {
                UniSyncBridge.configureRelay(savedRelayUrl, token).optBoolean("ok", false)
            }.getOrDefault(false)
            UniSyncPrefs.setRelayActive(this, ok)
        } else {
            UniSyncPrefs.setRelayActive(this, false)
        }

        val autoAccept = UniSyncPrefs.autoAcceptTransfers(this)
        val downloadDir = receivedFilesDirectory(this).apply { mkdirs() }.absolutePath
        runCatching { UniSyncBridge.configureTransfers(autoAccept, downloadDir) }
        runCatching {
            UniSyncBridge.getOtpConfig()?.let { OtpCaptureCoordinator.syncConfigPrefs(this, it) }
        }
    }

    override fun onDestroy() {
        destroyed.set(true)
        if (networkCallbackRegistered) {
            runCatching {
                getSystemService(ConnectivityManager::class.java)?.unregisterNetworkCallback(networkCallback)
            }
            networkCallbackRegistered = false
        }
        if (receiverRegistered) {
            runCatching { unregisterReceiver(systemStateReceiver) }
            receiverRegistered = false
        }
        UniSyncPrefs.prefs(this).unregisterOnSharedPreferenceChangeListener(prefsListener)
        shizuku?.close()
        shizuku = null
        permissionRequested.set(false)
        if (clipboardRegistered) {
            clipboardRegistered = false
            clipboardObservers--
            clipboardManager(this).removePrimaryClipChangedListener(clipboardListener)
        }
        scope.cancel()
        OtpNotificationManager.reconcile(this) { emptyList() }
        markDestroyed()
        releaseMulticastLock()
        if (engineJob != null) nativeCleanupScope.launch { runCatching { UniSyncBridge.stop() } }
        getSystemService(NotificationManager::class.java)?.apply {
            cancel(PAIRING_NOTIFICATION_ID)
            cancel(TRANSFER_NOTIFICATION_ID)
        }
        super.onDestroy()
    }

    override fun onBind(intent: Intent?): IBinder? = null

    private fun refreshWifiState() {
        val hasWifi = runCatching {
            val cm = getSystemService(ConnectivityManager::class.java)
            val caps = cm?.getNetworkCapabilities(cm.activeNetwork)
            caps?.hasTransport(NetworkCapabilities.TRANSPORT_WIFI) == true
        }.getOrDefault(false)
        isOnWifi = hasWifi
        updateMulticastLock()
    }

    private fun updateMulticastLock() {
        synchronized(multicastGuard) {
            val lock = multicastLock ?: return
            val shouldHold = isOnWifi && screenInteractive && !destroyed.get()
            runCatching {
                if (shouldHold && !lock.isHeld) {
                    lock.acquire()
                } else if (!shouldHold && lock.isHeld) {
                    lock.release()
                }
            }
        }
    }

    private fun releaseMulticastLock() {
        synchronized(multicastGuard) {
            runCatching {
                if (multicastLock?.isHeld == true) multicastLock?.release()
            }
        }
    }

    @Synchronized
    private fun scheduleConnectivityRefresh() {
        if (engineState.value != EngineState.READY) return
        reconnectDebounceJob?.cancel()
        reconnectDebounceJob = scope.launch {
            delay(350)
            if (engineState.value == EngineState.READY) {
                runCatching { UniSyncBridge.refreshConnectivity() }
            }
        }
    }

    private fun canInspectClipboard(): Boolean =
        !getSystemService(KeyguardManager::class.java).isDeviceLocked &&
            (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q || mainHasClipboardFocus.get() || isUniSyncKeyboardDefault(this))

    private fun foregroundServiceType(): Int =
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE
        } else {
            0
        }

    private fun ensureNotificationChannels() {
        val nm = getSystemService(NotificationManager::class.java) ?: return
        val syncChannel = NotificationChannel(
            CHANNEL_ID,
            "UniSync Background Sync",
            NotificationManager.IMPORTANCE_MIN
        ).apply {
            description = "Keeps end-to-end encrypted clipboard sync active"
            setShowBadge(false)
        }
        val pairingChannel = NotificationChannel(
            PAIRING_CHANNEL_ID,
            "UniSync pairing requests",
            NotificationManager.IMPORTANCE_DEFAULT
        ).apply {
            description = "Alerts when a nearby device requests to join your Circle"
        }
        val transferChannel = NotificationChannel(
            TRANSFERS_CHANNEL_ID,
            "UniSync file transfers",
            NotificationManager.IMPORTANCE_DEFAULT
        ).apply {
            description = "Incoming direct file transfer offers and share progress"
        }
        nm.createNotificationChannel(syncChannel)
        nm.createNotificationChannel(pairingChannel)
        nm.createNotificationChannel(transferChannel)
        OtpNotificationManager.ensureChannel(this)
    }

    private fun formatNotificationText(status: EngineStatus?, relayActive: Boolean, state: EngineState): String {
        if (state == EngineState.STARTING) return "Starting encrypted sync…"
        if (state == EngineState.FAILED) return "Encrypted sync couldn't start"
        val chip = buildE2eeChip(status, syncing = false, relayConfigured = relayActive)
        return when (chip.label) {
            "Local only" -> "Local only · pair a device in Circle to sync"
            else -> "${chip.label} · clipboard sync"
        }
    }

    private fun buildStatusNotification(text: String): Notification {
        val openIntent = Intent(this, MainActivity::class.java).apply {
            when (shizukuStatus.value) {
                ShizukuStatus.UNAVAILABLE, ShizukuStatus.NEEDS_PERMISSION, ShizukuStatus.DENIED,
                ShizukuStatus.ERROR -> putExtra(EXTRA_OPEN_TAB, TAB_CAPTURE)
                else -> Unit
            }
        }
        val openPi = PendingIntent.getActivity(
            this,
            0,
            openIntent,
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
        )
        val capturePi = PendingIntent.getActivity(
            this,
            CAPTURE_ACTION_REQUEST_CODE,
            quickTileCaptureIntent(this),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
        )
        val stopPi = PendingIntent.getService(
            this,
            STOP_ACTION_REQUEST_CODE,
            Intent(this, UniSyncForegroundService::class.java).setAction(ACTION_STOP),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
        )
        return NotificationCompat.Builder(this, CHANNEL_ID)
            .setContentTitle("UniSync")
            .setContentText(text)
            .setSmallIcon(R.drawable.ic_stat_unisync)
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setContentIntent(openPi)
            .addAction(0, "Capture", capturePi)
            .addAction(0, "Stop", stopPi)
            .build()
    }

    companion object {
        const val ACTION_STOP = "org.unisync.android.action.STOP_SERVICE"
        const val EXTRA_OPEN_TAB = "org.unisync.android.extra.OPEN_TAB"
        const val TAB_SEND = "send"
        const val TAB_CIRCLE = "circle"
        const val TAB_CODES = "codes"
        const val TAB_CAPTURE = "capture"
        const val TRANSFERS_CHANNEL_ID = "unisync_file_transfers"

        private val nativeLifecycleDispatcher = Dispatchers.IO.limitedParallelism(1)
        private val nativeCleanupScope = CoroutineScope(SupervisorJob() + nativeLifecycleDispatcher)
        private val mutableEngineState = MutableStateFlow(EngineState.STOPPED)
        internal val engineState = mutableEngineState.asStateFlow()
        private val mutableShizukuStatus = MutableStateFlow(ShizukuStatus.OFF)
        internal val shizukuStatus = mutableShizukuStatus.asStateFlow()
        private val shizukuRequests = MutableSharedFlow<Unit>(extraBufferCapacity = 1)
        private val permissionRequested = AtomicBoolean()

        internal fun checkShizuku(requestPermission: Boolean = false) {
            // Coalesce resume/retry events without losing an explicit permission tap.
            if (requestPermission && shizukuRequests.subscriptionCount.value > 0) permissionRequested.set(true)
            shizukuRequests.tryEmit(Unit)
        }
        private val clipboardAccessVersion = MutableStateFlow(0L)
        private val mainHasClipboardFocus = AtomicBoolean(false)
        private val stoppedByUser = AtomicBoolean(false)

        // Both service lifecycles and clipboard callbacks run on the main thread.
        private var clipboardObservers = 0
        internal val observingClipboard: Boolean
            get() = clipboardObservers > 0 && mutableEngineState.value != EngineState.FAILED

        internal fun reportMainClipboardFocus(hasFocus: Boolean) {
            if (!mainHasClipboardFocus.compareAndSet(!hasFocus, hasFocus)) return
            clipboardAccessChanged()
        }

        internal fun clipboardAccessChanged() {
            clipboardAccessVersion.update { it + 1 }
        }

        internal suspend fun awaitEngine(): Boolean =
            withTimeoutOrNull(10_000) {
                engineState.first { it == EngineState.READY || it == EngineState.FAILED } == EngineState.READY
            } == true

        private const val LOG_TAG = "UniSyncForegroundService"
        private const val CHANNEL_ID = "unisync_sync_channel"
        private const val NOTIFICATION_ID = 14129
        private const val PAIRING_CHANNEL_ID = "unisync_pairing_requests"
        private const val PAIRING_NOTIFICATION_ID = 14130
        private const val TRANSFER_NOTIFICATION_ID = 14131
        private const val CAPTURE_ACTION_REQUEST_CODE = 14132
        private const val STOP_ACTION_REQUEST_CODE = 14133

        fun profileDirectory(context: Context): File = context.filesDir.resolve("unisync-data")

        fun hasProfile(context: Context): Boolean = profileDirectory(context).isDirectory

        // A queued Android intent is not proof the service has begun startup.
        // Suppress duplicate requests briefly, then allow retry even if Android
        // discarded the first request without a lifecycle callback.
        private var pendingUntil = 0L
        // An earlier native start can finish after Stop and a new start request.
        private var stopGeneration = 0L

        @Synchronized
        private fun clearPendingStart() {
            pendingUntil = 0L
        }

        @Synchronized
        private fun acceptStart(engineReady: Boolean): Long? {
            clearPendingStart()
            if (stoppedByUser.get()) return null
            mutableEngineState.value = if (engineReady) EngineState.READY else EngineState.STARTING
            return stopGeneration
        }

        @Synchronized
        private fun markDestroyed() {
            if (mutableEngineState.value != EngineState.FAILED) {
                mutableEngineState.value = EngineState.STOPPED
            }
            // An explicit restart may already be queued for the next instance.
        }

        @Synchronized
        private fun markStopped() {
            stopGeneration++
            stoppedByUser.set(true)
            clearPendingStart()
            mutableEngineState.value = EngineState.STOPPED
        }

        @Synchronized
        internal fun resetLifecycleForTesting() {
            markStopped()
            stoppedByUser.set(false)
        }

        @Synchronized
        fun start(context: Context): Boolean {
            stoppedByUser.set(false)
            return requestStart(context)
        }

        // Resume a lost service only while the activity is visible. Honour notification Stop.
        @Synchronized
        internal fun resumeIfAllowed(context: Context): Boolean =
            !stoppedByUser.get() && requestStart(context)

        internal fun startFromDefaultKeyboard(context: Context, explicit: Boolean): Boolean =
            if (explicit) start(context) else resumeIfAllowed(context)

        @Synchronized
        internal fun stop(context: Context) {
            markStopped()
            context.stopService(Intent(context, UniSyncForegroundService::class.java))
        }

        private fun requestStart(context: Context): Boolean {
            if (!profileDirectory(context).isDirectory) return false
            if (engineState.value == EngineState.STARTING || engineState.value == EngineState.READY) return true
            val now = SystemClock.elapsedRealtime()
            if (now < pendingUntil) return true
            mutableEngineState.value = EngineState.STOPPED
            pendingUntil = now + 10_000L
            val queued = runCatching {
                context.startForegroundService(Intent(context, UniSyncForegroundService::class.java)) != null
            }.getOrDefault(false)
            if (!queued) clearPendingStart()
            return queued
        }
    }
}
