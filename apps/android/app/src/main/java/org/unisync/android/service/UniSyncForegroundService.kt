package org.unisync.android.service

import android.app.AlarmManager
import android.app.ForegroundServiceStartNotAllowedException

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
import kotlinx.coroutines.flow.conflate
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
import org.json.JSONObject
import org.unisync.android.R
import org.unisync.android.clipboard.ClipboardCapture
import org.unisync.android.clipboard.ClipboardFiles
import org.unisync.android.ui.state.previewIsWholeText
import org.unisync.android.clipboard.canReadNewScreenshots
import org.unisync.android.clipboard.ScreenshotSession
import org.unisync.android.clipboard.ScreenshotStatus
import org.unisync.android.clipboard.clearRevokedScreenshotAccess
import org.unisync.android.clipboard.watchScreenshots
import org.unisync.android.clipboard.IncomingClipNotification
import org.unisync.android.clipboard.IncomingPasteQueue
import org.unisync.android.clipboard.SendStageManager
import org.unisync.android.clipboard.applyIncomingClipboard
import org.unisync.android.clipboard.canAutoCaptureInService
import org.unisync.android.clipboard.clipboardManager
import org.unisync.android.clipboard.isPhoneLocked
import org.unisync.android.clipboard.receivedFilesDirectory
import org.unisync.android.clipboard.settleIncomingInBackground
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
import org.unisync.android.ui.state.applySavedRelay
import org.unisync.android.ui.state.buildE2eeChip
import org.unisync.android.ui.state.isUniSyncKeyboardDefault
import org.unisync.android.ui.theme.UniSyncPrefs
import java.io.File
import java.util.concurrent.atomic.AtomicBoolean

/**
 * Persistent foreground service keeping the Rust E2EE UniSync engine alive on Android.
 *
 * Manages bounded WakeLock + WifiLock during active transfers and sync bursts,
 * screen-off-aware Wi-Fi MulticastLock hygiene, network & Doze reconnect callbacks,
 * Recents swipe-away (`onTaskRemoved`) recovery, persisted relay & transfer auto-accept
 * restoration, dynamic status notifications with Capture / Stop actions, and incoming
 * pairing, direct file-transfer, Team Arrival Offer, and OTP alerts.
 */
class UniSyncForegroundService : Service() {

    internal enum class EngineState { STOPPED, STARTING, READY, FAILED }

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private var promoted = false
    private var engineReady = false
    private val destroyed = AtomicBoolean(false)
    private val multicastGuard = Any()
    private var multicastLock: WifiManager.MulticastLock? = null
    internal var powerLocks: BackgroundPowerLockController? = null
        private set
    @Volatile
    private var isOnWifi = false
    @Volatile
    private var screenInteractive = true
    private var networkCallbackRegistered = false
    private var receiverRegistered = false
    private var unlockReceiverRegistered = false
    private var clipboardRegistered = false
    private var emptyClipboardRetry: Job? = null
    private var reconnectDebounceJob: Job? = null
    private var engineJob: Job? = null
    private var engineAttempt = -1L
    private val incomingPasteQueue = IncomingPasteQueue()
    private val otpAlerts = Mutex()
    private val teamOffersGuard = Mutex()
    private var shizuku: ShizukuCapture? = null
    private var screenshots: Job? = null
    private val screenshotObserver = Mutex()
    private var screenshotSession = ScreenshotSession()

    private fun screenshotCaptureEnabled() = !destroyed.get() &&
        engineState.value == EngineState.READY && !isStoppedByUser(this) &&
        UniSyncPrefs.screenshots(this) && UniSyncPrefs.automaticClipboardSync(this) &&
        canReadNewScreenshots(this)

    private fun canWatchScreenshots() = screenInteractive && screenshotCaptureEnabled()

    // SCREEN_ON can precede both the interactive flag and keyguard dismissal.
    private fun screenshotsLocked() =
        getSystemService(PowerManager::class.java)?.isInteractive != true || isPhoneLocked(this)

    @Synchronized
    private fun refreshScreenshots(restart: Boolean = false, afterUnlock: Boolean = false) {
        clearRevokedScreenshotAccess(this)
        val permitted = screenshotCaptureEnabled()
        if (restart || !permitted) screenshotSession = ScreenshotSession()
        if (permitted && !screenInteractive) screenshotSession.lock()
        val enabled = screenInteractive && permitted
        if (!enabled || restart || (afterUnlock && screenshotStatus.value == ScreenshotStatus.WAITING_FOR_UNLOCK)) {
            screenshots?.cancel()
            screenshots = null
            mutableScreenshotStatus.value = ScreenshotStatus.PAUSED
        }
        if (enabled && screenshots?.isActive != true) {
            val unlockedAt = if (screenshotsLocked()) null else System.currentTimeMillis()
            val captureSession = screenshotSession
            screenshots = scope.launch {
                val session = coroutineContext[Job]
                fun report(status: ScreenshotStatus) = synchronized(this@UniSyncForegroundService) {
                    if (screenshots === session) mutableScreenshotStatus.value = status
                }
                try {
                    // Wait for a cancelled provider read to finish before changing capture windows.
                    screenshotObserver.withLock {
                        watchScreenshots(
                            applicationContext, unlockedAt, captureSession, locked = ::screenshotsLocked,
                            status = ::report, enabled = ::canWatchScreenshots
                        )
                    }
                } finally {
                    report(ScreenshotStatus.PAUSED)
                }
            }
        }
    }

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
                !destroyed.get() && !isStoppedByUser(this) && engineState.value == EngineState.READY
            }).also { it.start(requestPermission) }
        }
    }

    private val prefsListener = SharedPreferences.OnSharedPreferenceChangeListener { _, key ->
        if (key == null || key == UniSyncPrefs.KEY_OTP_SYNC_ENABLED || key == UniSyncPrefs.KEY_OTP_MASK_BY_DEFAULT) {
            scope.launch { reconcileOtpAlerts(syncIncoming = false) }
        }
        if (key == null || key == UniSyncPrefs.KEY_AUTOMATIC_CLIPBOARD_SYNC) {
            incomingPasteQueue.onAutomaticSyncChanged(UniSyncPrefs.automaticClipboardSync(this))
        }
        if (key == null || key == UniSyncPrefs.KEY_AUTOMATIC_CLIPBOARD_SYNC || key == UniSyncPrefs.KEY_SHIZUKU_CAPTURE) {
            refreshShizuku()
        }
        when (key) {
            null, UniSyncPrefs.KEY_AUTOMATIC_CLIPBOARD_SYNC, UniSyncPrefs.KEY_SCREENSHOTS,
            UniSyncPrefs.KEY_COPY_SCREENSHOTS, UniSyncPrefs.KEY_SHARE_SCREENSHOTS -> refreshScreenshots(restart = true)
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

    private suspend fun reconcileOtpAlerts(syncIncoming: Boolean, localDeviceId: String? = null) {
        val autoCopyCode = otpAlerts.withLock {
            if (!syncIncoming || engineState.value != EngineState.READY) {
                OtpNotificationManager.reconcile(this)
                null
            } else {
                val posted = OtpNotificationManager.reconcileAndSyncIncoming(this, localDeviceId = localDeviceId)
                if (posted.isNotEmpty()) powerLocks?.pulseSyncBurst(scope)
                posted.lastOrNull()?.otpInfo?.normalizedCode
            }
        }
        // Android lets a background app write the clipboard; only reading needs focus.
        if (!autoCopyCode.isNullOrBlank() &&
            UniSyncPrefs.otpAutoCopyIncoming(this) &&
            !isPhoneLocked(this)
        ) {
            withContext(Dispatchers.Main.immediate) {
                runCatching {
                    writeTextClip("UniSync Code", autoCopyCode, sensitive = true)
                }
            }
        }
    }

    private fun canObserveCopies(): Boolean =
        !destroyed.get() && !isStoppedByUser(this) && canAutoCaptureInService(this)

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

    private val networkChanges = NetworkChanges()

    private val networkCallback = object : ConnectivityManager.NetworkCallback() {
        override fun onAvailable(network: Network) {
            refreshWifiState()
            powerLocks?.pulseSyncBurst(scope)
            scheduleConnectivityRefresh()
        }

        override fun onCapabilitiesChanged(network: Network, networkCapabilities: NetworkCapabilities) {
            isOnWifi = networkCapabilities.hasTransport(NetworkCapabilities.TRANSPORT_WIFI)
            updateMulticastLock()
            val transports = TRANSPORTS.filter { networkCapabilities.hasTransport(it) }.toSet()
            val validated = networkCapabilities.hasCapability(NetworkCapabilities.NET_CAPABILITY_VALIDATED)
            if (!networkChanges.matters(network, transports, validated)) return
            powerLocks?.pulseSyncBurst(scope)
            scheduleConnectivityRefresh()
        }

        override fun onLost(network: Network) {
            networkChanges.lost(network)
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
                        refreshWifiState()
                        powerLocks?.pulseSyncBurst(scope)
                        scheduleConnectivityRefresh(immediate = true)
                    }
                }
                PowerManager.ACTION_POWER_SAVE_MODE_CHANGED -> {
                    val pm = getSystemService(PowerManager::class.java)
                    if (pm != null && !pm.isPowerSaveMode) {
                        refreshWifiState()
                        scheduleConnectivityRefresh()
                    }
                }
                Intent.ACTION_SCREEN_OFF -> {
                    screenInteractive = false
                    refreshScreenshots()
                    shizuku?.pauseForLock()
                    updateMulticastLock()
                }
                Intent.ACTION_USER_PRESENT -> {
                    if (getSystemService(PowerManager::class.java)?.isInteractive == true) screenInteractive = true
                    refreshScreenshots(afterUnlock = true)
                    shizuku?.refresh()
                    refreshWifiState()
                    updateMulticastLock()
                    // A clip that arrived while the phone was locked can be written now.
                    clipboardAccessChanged()
                }
                Intent.ACTION_SCREEN_ON -> {
                    screenInteractive = true
                    refreshScreenshots()
                    shizuku?.refresh()
                    refreshWifiState()
                    powerLocks?.pulseSyncBurst(scope)
                    scheduleConnectivityRefresh()
                }
            }
        }
    }

    // Samsung System UI sends this protected broadcast from outside the system UID.
    private val unlockReceiver = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) {
            if (intent.action == Intent.ACTION_USER_PRESENT) systemStateReceiver.onReceive(context, intent)
        }
    }

    override fun onCreate() {
        super.onCreate()
        ensureNotificationChannels()
        promoted = promoteToForeground(buildStatusNotification("Starting encrypted sync…"))
        if (!promoted) {
            synchronized(UniSyncForegroundService) {
                clearPendingStart()
                if (!isStoppedByUser(this)) mutableEngineState.value = EngineState.FAILED
                stopSelf()
            }
            return
        }
        cancelRecoveryNotification(applicationContext)
        cancelTaskRemovedRecovery(applicationContext)

        screenInteractive = runCatching {
            getSystemService(PowerManager::class.java)?.isInteractive ?: true
        }.getOrDefault(true)

        powerLocks = BackgroundPowerLockController(
            context = applicationContext,
            onActiveWorkChanged = { updateMulticastLock() }
        )

        // Prepare Wi-Fi MulticastLock (held on Wi-Fi while screen is on OR active sync/transfers are in flight).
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
                addAction(PowerManager.ACTION_POWER_SAVE_MODE_CHANGED)
                addAction(Intent.ACTION_SCREEN_OFF)
                addAction(Intent.ACTION_SCREEN_ON)
            }
            ContextCompat.registerReceiver(this, systemStateReceiver, filter, ContextCompat.RECEIVER_NOT_EXPORTED)
            receiverRegistered = true
        }
        runCatching {
            ContextCompat.registerReceiver(
                this, unlockReceiver, IntentFilter(Intent.ACTION_USER_PRESENT), ContextCompat.RECEIVER_EXPORTED
            )
            unlockReceiverRegistered = true
        }

        UniSyncPrefs.prefs(this).registerOnSharedPreferenceChangeListener(prefsListener)

        scope.launch(Dispatchers.Main.immediate) {
            engineState.collect { refreshScreenshots() }
        }

        scope.launch(Dispatchers.Main.immediate) {
            shizukuRequests.collect { refreshShizuku(permissionRequested.getAndSet(false)) }
        }
        scope.launch(Dispatchers.Main.immediate) {
            mainForeground.collect { focused ->
                if (focused) {
                    screenInteractive = getSystemService(PowerManager::class.java)?.isInteractive == true
                    refreshScreenshots()
                }
            }
        }

        // The selected IME's service can be unbound while Gallery has no text field.
        clipboardManager(this).addPrimaryClipChangedListener(clipboardListener)
        clipboardRegistered = true
        clipboardObservers++

        // Space changes, Work Safe, remote burns, and high-burst OTP arrivals all advance stateVersion.
        // Serialize visibility checks and posting with cleanup so stale alerts cannot win and no OTP is lost.
        scope.launch {
            val localDeviceId = UniSyncBridge.status.map { it?.deviceId }.distinctUntilChanged()
            combine(engineState, UniSyncBridge.stateVersion, localDeviceId) { state, _, deviceId -> state to deviceId }
                .collect { (state, deviceId) ->
                    reconcileOtpAlerts(syncIncoming = state == EngineState.READY, localDeviceId = deviceId)
                }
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
                powerLocks?.pulseSyncBurst(scope)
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
                        !isPhoneLocked(this@UniSyncForegroundService)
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
            }.conflate().collect { (pending, access) ->
                // Unrelated delivery events must not restart a slow text read. The queue
                // checks again after the read in case a newer copy superseded this one.
                if (pending == null || incomingPasteQueue.pending.value !== pending) return@collect
                var hydratedItem = pending.item
                var textComplete = true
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
                                if (!pending.item.previewIsWholeText) {
                                    val full = runCatching { UniSyncBridge.itemText(pending.item.id) }.getOrNull()
                                    // Never paste only the start of a long clip; keep it queued instead.
                                    textComplete = full?.text != null
                                    if (full?.text != null) {
                                        hydratedItem = pending.item.copy(
                                            previewText = full.text,
                                            clipboardHtml = full.html
                                        )
                                    }
                                }
                            }
                            allowed && engineState.value == EngineState.READY &&
                                (pending.item.previewIsWholeText || runCatching {
                                    UniSyncBridge.visibleInWorkspace(pending.item.id) &&
                                        UniSyncBridge.clipboardDownloadPolicy().effective.allowsTextPaste
                                }.getOrDefault(false))
                        }
                    },
                    canInspectClipboard = {
                        textComplete && UniSyncPrefs.pasteIncomingClips(this@UniSyncForegroundService) &&
                            canInspectClipboard()
                    },
                    applyWithoutReading = { entry ->
                        textComplete && settleIncomingInBackground(entry, hydratedItem, mainHasClipboardFocus.get())
                    },
                    apply = { _, revision, allowEmpty ->
                        runCatching { applyIncomingClipboard(hydratedItem, revision, allowEmpty && access == clipboardAccessVersion.value) }
                            .onFailure { if (!mainHasClipboardFocus.get()) IncomingClipNotification.post(this@UniSyncForegroundService, hydratedItem) }
                            .getOrThrow()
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

        // Observe incoming file transfer offers, maintain WakeLock+WifiLock during active transfers,
        // and clean up completed send-stage directories.
        scope.launch {
            val notifications = getSystemService(NotificationManager::class.java)
            combine(engineState, UniSyncBridge.stateVersion, mainForeground) { state, _, _ -> state }
                .collect { state ->
                    if (state != EngineState.READY) {
                        powerLocks?.setDirectTransferActive(false)
                        return@collect
                    }
                    delay(150)
                    val transfers = SendStageManager.refreshTransfers(this@UniSyncForegroundService)
                    if (transfers == null) {
                        powerLocks?.setDirectTransferActive(SendStageManager.isPreparingSend())
                        return@collect
                    }
                    // A failed resumable send retains its originals while waiting
                    // for reconnect, but does not need a CPU or Wi-Fi lock.
                    val activeDirect = SendStageManager.isPreparingSend() ||
                        transfers.any { isActiveDirectTransferStatus(it.status) }
                    powerLocks?.setDirectTransferActive(activeDirect)

                    val incomingOffers = transfers.filter { it.direction == "incoming" && it.status == "offered" }
                    if (incomingOffers.isNotEmpty()) {
                        powerLocks?.pulseSyncBurst(scope)
                    }
                    if (incomingOffers.isEmpty() || mainHasClipboardFocus.get()) {
                        notifications.cancel(TransferNotifications.OFFER_ID)
                    } else {
                        val notification = TransferNotifications.offer(this@UniSyncForegroundService, incomingOffers)
                        runCatching { notifications.notify(TransferNotifications.OFFER_ID, notification) }
                    }
                    TransferNotifications.updateProgress(this@UniSyncForegroundService, transfers)
                    // Copying a large file must not hold up the lock and offer updates above.
                    scope.launch { TransferNotifications.settleEnded(applicationContext, transfers) }
                }
        }

        // Observe incoming Team Arrival Offers & active Team dispatches on stateVersion/focus changes.
        scope.launch {
            combine(engineState, UniSyncBridge.stateVersion, mainForeground) { state, _, _ -> state }
                .collect { state ->
                    if (state != EngineState.READY) {
                        powerLocks?.setTeamTransferActive(false)
                        if (state == EngineState.STOPPED || state == EngineState.FAILED) {
                            TeamOfferNotificationManager.cancel(this@UniSyncForegroundService)
                        }
                        return@collect
                    }
                    delay(150)
                    refreshTeamOffersAndTransfers()
                }
        }
    }

    internal suspend fun refreshTeamOffersAndTransfers() = teamOffersGuard.withLock {
        if (destroyed.get() || engineState.value != EngineState.READY) return@withLock
        val inboxList = runCatching { UniSyncBridge.workspace("inbox.list") }.getOrNull()
        if (inboxList != null) {
            val offers = TeamOfferNotificationManager.parsePendingOffers(inboxList)
            TeamOfferNotificationManager.reconcile(
                context = this@UniSyncForegroundService,
                offers = offers,
                appInForeground = mainHasClipboardFocus.get()
            )
        }
        val inboxHistory = runCatching { UniSyncBridge.workspace("inbox.history") }.getOrNull()
        val dispatchReceipts = runCatching {
            UniSyncBridge.workspace("dispatch.receipts", JSONObject().put("limit", 20))
        }.getOrNull()
        val activeTeamTransfer = TeamOfferNotificationManager.hasActiveTeamTransfer(
            inboxHistoryJson = inboxHistory,
            dispatchReceiptsJson = dispatchReceipts
        )
        powerLocks?.setTeamTransferActive(activeTeamTransfer)
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == ACTION_STOP) {
            setStoppedByUser(this, true)
            refreshScreenshots()
            markStopped()
            cancelTaskRemovedRecovery(applicationContext)
            stopSelf(startId)
            return START_NOT_STICKY
        }
        if (!promoted) return START_NOT_STICKY
        val attempt = acceptStart(this, engineReady)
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
                                startError = res.optString("user_message").takeIf { it.isNotBlank() }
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
                        // Require confirmation of the saved transfer policy before reporting sync ready.
                        if (!applyTransferSettings()) {
                            startError = "Sync is off. Couldn't apply file transfer settings."
                            runCatching { UniSyncBridge.stop() }.onFailure {
                                Log.e(LOG_TAG, "Failed to stop sync after transfer setup failed", it)
                            }
                            return@withContext false
                        }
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
                withContext(Dispatchers.IO) {
                    while (isActive) {
                        runCatching { ClipboardCapture.cleanupImports() }
                        delay(5 * 60 * 1_000L)
                        // An idle engine may emit no further events after a peer disappears.
                        // Keep the staging lock, native reads and file removal off the UI thread.
                        if (SendStageManager.hasActiveStaging()) {
                            runCatching { SendStageManager.refreshTransfers(applicationContext) }
                        }
                    }
                }
            }
        }
        return START_STICKY
    }

    private fun applyTransferSettings(): Boolean = runCatching {
        val autoAccept = UniSyncPrefs.autoAcceptTransfers(this)
        val downloadDir = receivedFilesDirectory(this).apply { mkdirs() }.absolutePath
        val result = UniSyncBridge.configureTransfers(autoAccept, downloadDir)
        val applied = result.optBoolean("ok") && result.optJSONObject("data")?.optBoolean("updated") == true
        if (!applied) {
            Log.e(LOG_TAG, "Transfer setup failed: ${result.optString("error", "missing acknowledgement")}")
        }
        applied
    }.onFailure {
        Log.e(LOG_TAG, "Failed to apply file transfer settings", it)
    }.getOrDefault(false)

    private fun applyPersistedEngineSettings() {
        runCatching { cleanBridgeCache(applicationContext) }
        runCatching { SendStageManager.refreshTransfers(this) }

        val savedDeviceName = UniSyncPrefs.deviceName(this).trim()
        if (savedDeviceName.isNotEmpty()) {
            runCatching { UniSyncBridge.setDeviceName(savedDeviceName) }
        }

        applySavedRelay(this)

        runCatching {
            UniSyncBridge.getOtpConfig()?.let { OtpCaptureCoordinator.syncConfigPrefs(this, it) }
        }
    }

    override fun onTaskRemoved(rootIntent: Intent?) {
        super.onTaskRemoved(rootIntent)
        if (isStoppedByUser(this) || destroyed.get() || !hasProfile(this)) return
        // Keep START_STICKY service running AND schedule a bounded AlarmManager safety net
        // in case an aggressive OEM ROM tears down the process after swiping from Recents.
        scheduleTaskRemovedRecovery(applicationContext)
    }

    override fun onDestroy() {
        destroyed.set(true)
        refreshScreenshots()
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
        if (unlockReceiverRegistered) {
            runCatching { unregisterReceiver(unlockReceiver) }
            unlockReceiverRegistered = false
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
        TeamOfferNotificationManager.cancel(this)
        IncomingClipNotification.cancel(this)
        markDestroyed()
        powerLocks?.releaseAll()
        powerLocks = null
        releaseMulticastLock()
        if (engineJob != null) nativeCleanupScope.launch { runCatching { UniSyncBridge.stop() } }
        getSystemService(NotificationManager::class.java)?.apply {
            cancel(PAIRING_NOTIFICATION_ID)
            cancel(TransferNotifications.OFFER_ID)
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

    internal fun updateMulticastLock() {
        synchronized(multicastGuard) {
            val lock = multicastLock ?: return
            val shouldHold = shouldHoldMulticastLock(
                isOnWifi = isOnWifi,
                screenInteractive = screenInteractive,
                hasActiveSyncOrTransfer = powerLocks?.hasActiveWork == true,
                destroyed = destroyed.get()
            )
            runCatching {
                if (shouldHold && !lock.isHeld) {
                    lock.acquire()
                } else if (!shouldHold && lock.isHeld) {
                    lock.release()
                }
            }
        }
    }

    internal fun setWifiStateForTesting(onWifi: Boolean) {
        isOnWifi = onWifi
        updateMulticastLock()
    }

    internal fun handleSystemBroadcastForTesting(intent: Intent) {
        systemStateReceiver.onReceive(this, intent)
    }

    internal fun isMulticastLockHeldForTesting(): Boolean = synchronized(multicastGuard) {
        runCatching { multicastLock?.isHeld == true }.getOrDefault(false)
    }

    private fun releaseMulticastLock() {
        synchronized(multicastGuard) {
            runCatching {
                if (multicastLock?.isHeld == true) multicastLock?.release()
            }
        }
    }

    @Synchronized
    private fun scheduleConnectivityRefresh(immediate: Boolean = false) {
        if (engineState.value != EngineState.READY) return
        reconnectDebounceJob?.cancel()
        val testHook = connectivityRefreshHookForTesting
        if (immediate && testHook != null) {
            runCatching { testHook() }
            return
        }
        reconnectDebounceJob = scope.launch {
            if (!immediate) delay(350)
            if (engineState.value == EngineState.READY) {
                runCatching {
                    val hook = connectivityRefreshHookForTesting
                    if (hook != null) hook() else UniSyncBridge.refreshConnectivity()
                }
            }
        }
    }

    private fun canInspectClipboard(): Boolean =
        !isPhoneLocked(this) &&
            (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q || mainHasClipboardFocus.get() || isUniSyncKeyboardDefault(this))

    private fun foregroundServiceType(): Int = when {
        Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE ->
            ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE or
                ServiceInfo.FOREGROUND_SERVICE_TYPE_REMOTE_MESSAGING
        Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q ->
            ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE
        else -> 0
    }

    private fun promoteToForeground(notification: Notification): Boolean {
        val primaryType = foregroundServiceType()
        val primary = runCatching {
            ServiceCompat.startForeground(this, NOTIFICATION_ID, notification, primaryType)
        }
        if (primary.isSuccess) return true
        Log.w(LOG_TAG, "startForeground failed with type=$primaryType", primary.exceptionOrNull())
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE &&
            primaryType != ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE
        ) {
            val fallback = runCatching {
                ServiceCompat.startForeground(
                    this,
                    NOTIFICATION_ID,
                    notification,
                    ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE
                )
            }
            if (fallback.isSuccess) return true
            Log.e(LOG_TAG, "startForeground connectedDevice fallback failed", fallback.exceptionOrNull())
        }
        return false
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
            description = "Alerts when a nearby device asks to pair with this phone"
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
        TeamOfferNotificationManager.ensureChannel(this)
        OtpNotificationManager.ensureChannel(this)
    }

    private fun formatNotificationText(status: EngineStatus?, relayActive: Boolean, state: EngineState): String {
        if (state == EngineState.STARTING) return "Starting encrypted sync…"
        if (state == EngineState.FAILED) return "Encrypted sync couldn't start"
        val online = status?.peers.orEmpty().count { !it.isSelf && it.connected }
        if (online > 0) return "Connected to $online ${if (online == 1) "device" else "devices"} · encrypted"
        val chip = buildE2eeChip(status, syncing = false, relayConfigured = relayActive)
        return when (chip.label) {
            "Local only" -> "Local only · pair a device to sync"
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
            .addAction(0, "Sync clipboard", capturePi)
            .addAction(0, "Stop", stopPi)
            .build()
    }

    companion object {
        private val TRANSPORTS = intArrayOf(
            NetworkCapabilities.TRANSPORT_WIFI,
            NetworkCapabilities.TRANSPORT_CELLULAR,
            NetworkCapabilities.TRANSPORT_ETHERNET,
            NetworkCapabilities.TRANSPORT_VPN
        )
        const val ACTION_STOP = "org.unisync.android.action.STOP_SERVICE"
        const val EXTRA_OPEN_TAB = "org.unisync.android.extra.OPEN_TAB"
        const val TAB_SEND = "send"
        const val TAB_CIRCLE = "circle"
        const val TAB_CODES = "codes"
        const val TAB_CAPTURE = "capture"
        const val TAB_TEAM_INBOX = "inbox"
        const val TRANSFERS_CHANNEL_ID = "unisync_file_transfers"
        const val TEAM_OFFERS_CHANNEL_ID = TeamOfferNotificationManager.CHANNEL_ID

        private val ACTIVE_DIRECT_TRANSFER_STATUSES = setOf(
            "transferring",
            "sending",
            "receiving",
            "streaming",
            "verifying",
            "resuming",
            "accepted"
        )

        internal fun shouldHoldMulticastLock(
            isOnWifi: Boolean,
            screenInteractive: Boolean,
            hasActiveSyncOrTransfer: Boolean,
            destroyed: Boolean
        ): Boolean = !destroyed && isOnWifi && (screenInteractive || hasActiveSyncOrTransfer)

        internal fun isActiveDirectTransferStatus(status: String): Boolean =
            status.trim().lowercase() in ACTIVE_DIRECT_TRANSFER_STATUSES

        private val nativeLifecycleDispatcher = Dispatchers.IO.limitedParallelism(1)
        private val nativeCleanupScope = CoroutineScope(SupervisorJob() + nativeLifecycleDispatcher)
        private val mutableEngineState = MutableStateFlow(EngineState.STOPPED)
        internal val engineState = mutableEngineState.asStateFlow()
        private val mutableScreenshotStatus = MutableStateFlow(ScreenshotStatus.PAUSED)
        internal val screenshotStatus = mutableScreenshotStatus.asStateFlow()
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
        private val mainForeground = MutableStateFlow(false)

        @Volatile
        internal var connectivityRefreshHookForTesting: (() -> Unit)? = null

        @Volatile
        internal var foregroundServiceStarterForTesting: ((Context, Intent) -> Boolean)? = null

        // Both service lifecycles and clipboard callbacks run on the main thread.
        private var clipboardObservers = 0
        internal val observingClipboard: Boolean
            get() = clipboardObservers > 0 && mutableEngineState.value != EngineState.FAILED

        /** Stored, so a phone restart, a rotation or a new code can't undo the user's Stop. */
        internal fun isStoppedByUser(context: Context): Boolean =
            UniSyncPrefs.getBoolean(context, UniSyncPrefs.KEY_STOPPED_BY_USER, false)

        private fun setStoppedByUser(context: Context, stopped: Boolean) =
            UniSyncPrefs.setBoolean(context, UniSyncPrefs.KEY_STOPPED_BY_USER, stopped)

        /** Why the engine couldn't start, when it can be said in plain words. */
        @Volatile
        internal var startError: String? = null
            private set

        internal fun reportMainClipboardFocus(hasFocus: Boolean) {
            if (!mainHasClipboardFocus.compareAndSet(!hasFocus, hasFocus)) return
            mainForeground.value = hasFocus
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
        private const val CAPTURE_ACTION_REQUEST_CODE = 14132
        private const val STOP_ACTION_REQUEST_CODE = 14133
        internal const val RECOVERY_CHANNEL_ID = "unisync_sync_recovery"
        internal const val RECOVERY_NOTIFICATION_ID = 14136
        internal const val TASK_REMOVED_RECOVERY_REQUEST_CODE = 14137
        internal const val TASK_REMOVED_RECOVERY_DELAY_MS = 2_000L

        fun profileDirectory(context: Context): File = context.filesDir.resolve("unisync-data")

        /** True once this phone is set up. A first-run restore makes the folder before it has succeeded. */
        fun hasProfile(context: Context): Boolean =
            profileDirectory(context).isDirectory && !UniSyncPrefs.setupUnfinished(context)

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
        private fun acceptStart(context: Context, engineReady: Boolean): Long? {
            clearPendingStart()
            if (isStoppedByUser(context)) return null
            startError = null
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
            clearPendingStart()
            mutableEngineState.value = EngineState.STOPPED
        }

        @Synchronized
        internal fun resetLifecycleForTesting() {
            markStopped()
            startError = null
            mainHasClipboardFocus.set(false)
            mainForeground.value = false
            connectivityRefreshHookForTesting = null
            foregroundServiceStarterForTesting = null
            TeamOfferNotificationManager.resetForTesting()
            OtpNotificationManager.resetAnnouncedForTesting()
        }

        @Synchronized
        fun start(context: Context): Boolean {
            setStoppedByUser(context, false)
            return requestStart(context, postRecoveryOnBlock = false)
        }

        /**
         * Starts the foreground service from `BOOT_COMPLETED` / `MY_PACKAGE_REPLACED` while
         * safely handling Android 14/15 (`targetSdk 35`) background FGS restrictions.
         */
        @Synchronized
        internal fun startFromBootOrUpdate(context: Context): Boolean {
            if (isStoppedByUser(context)) return false
            return requestStart(context, postRecoveryOnBlock = true)
        }

        /**
         * Safely restarts the foreground service from [ServiceRestartReceiver] after
         * Recents swipe-away, honoring an explicit user Stop and catching API 31–35 restrictions.
         */
        @Synchronized
        internal fun restartFromBackgroundRecovery(context: Context): Boolean {
            if (isStoppedByUser(context) || !hasProfile(context)) return false
            if (engineState.value == EngineState.STARTING || engineState.value == EngineState.READY) return true
            return requestStart(context, postRecoveryOnBlock = true)
        }

        // Resume a lost service only while the activity is visible. Honour notification Stop.
        @Synchronized
        internal fun resumeIfAllowed(context: Context, postRecoveryOnBlock: Boolean = false): Boolean =
            !isStoppedByUser(context) && requestStart(context, postRecoveryOnBlock)

        @Synchronized
        internal fun stop(context: Context) {
            setStoppedByUser(context, true)
            markStopped()
            cancelTaskRemovedRecovery(context)
            cancelRecoveryNotification(context)
            context.stopService(Intent(context, UniSyncForegroundService::class.java))
        }

        internal fun taskRemovedRecoveryPendingIntent(context: Context, create: Boolean = true): PendingIntent? {
            val intent = Intent(context.applicationContext, ServiceRestartReceiver::class.java).apply {
                action = ServiceRestartReceiver.ACTION_RESTART_SERVICE
            }
            val flags = PendingIntent.FLAG_IMMUTABLE or
                if (create) PendingIntent.FLAG_UPDATE_CURRENT else PendingIntent.FLAG_NO_CREATE
            return PendingIntent.getBroadcast(
                context.applicationContext,
                TASK_REMOVED_RECOVERY_REQUEST_CODE,
                intent,
                flags
            )
        }

        internal fun scheduleTaskRemovedRecovery(
            context: Context,
            delayMs: Long = TASK_REMOVED_RECOVERY_DELAY_MS
        ): Boolean {
            if (isStoppedByUser(context) || !hasProfile(context)) return false
            val alarmManager = context.applicationContext.getSystemService(AlarmManager::class.java) ?: return false
            val pi = taskRemovedRecoveryPendingIntent(context, create = true) ?: return false
            val triggerAt = SystemClock.elapsedRealtime() + delayMs.coerceAtLeast(500L)
            return runCatching {
                alarmManager.setAndAllowWhileIdle(AlarmManager.ELAPSED_REALTIME_WAKEUP, triggerAt, pi)
                true
            }.onFailure { err ->
                Log.w(LOG_TAG, "Couldn't schedule task-removed recovery alarm", err)
            }.getOrDefault(false)
        }

        internal fun cancelTaskRemovedRecovery(context: Context) {
            val pi = taskRemovedRecoveryPendingIntent(context, create = false) ?: return
            runCatching {
                context.applicationContext.getSystemService(AlarmManager::class.java)?.cancel(pi)
                pi.cancel()
            }
        }

        private fun isForegroundServiceStartNotAllowed(t: Throwable): Boolean =
            Build.VERSION.SDK_INT >= Build.VERSION_CODES.S &&
                t is ForegroundServiceStartNotAllowedException

        private fun postBackgroundRecoveryNotification(context: Context) {
            val appContext = context.applicationContext
            val nm = appContext.getSystemService(NotificationManager::class.java) ?: return
            runCatching {
                val recoveryChannel = NotificationChannel(
                    RECOVERY_CHANNEL_ID,
                    "UniSync Background Recovery",
                    NotificationManager.IMPORTANCE_DEFAULT
                ).apply {
                    description = "Alerts if Android pauses background sync after restart"
                }
                nm.createNotificationChannel(recoveryChannel)
                val openIntent = Intent(appContext, MainActivity::class.java).apply {
                    flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
                }
                val openPi = PendingIntent.getActivity(
                    appContext,
                    RECOVERY_NOTIFICATION_ID,
                    openIntent,
                    PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
                )
                val title = runCatching { appContext.getString(R.string.notif_recovery_title) }
                    .getOrDefault("UniSync background sync paused")
                val body = runCatching { appContext.getString(R.string.notif_recovery_body) }
                    .getOrDefault("Android paused background sync after restart. Tap to resume encrypted sync.")
                val notification = NotificationCompat.Builder(appContext, RECOVERY_CHANNEL_ID)
                    .setSmallIcon(R.drawable.ic_stat_unisync)
                    .setContentTitle(title)
                    .setContentText(body)
                    .setContentIntent(openPi)
                    .setVisibility(NotificationCompat.VISIBILITY_PRIVATE)
                    .setAutoCancel(true)
                    .build()
                nm.notify(RECOVERY_NOTIFICATION_ID, notification)
            }
        }

        private fun cancelRecoveryNotification(context: Context) {
            runCatching {
                context.applicationContext.getSystemService(NotificationManager::class.java)
                    ?.cancel(RECOVERY_NOTIFICATION_ID)
            }
        }

        private fun requestStart(context: Context, postRecoveryOnBlock: Boolean): Boolean {
            if (!profileDirectory(context).isDirectory) return false
            if (engineState.value == EngineState.STARTING || engineState.value == EngineState.READY) return true
            val now = SystemClock.elapsedRealtime()
            if (now < pendingUntil) return true
            mutableEngineState.value = EngineState.STOPPED
            pendingUntil = now + 10_000L
            val serviceIntent = Intent(context, UniSyncForegroundService::class.java)
            var blockedByOs = false
            val queued = try {
                val starter = foregroundServiceStarterForTesting
                if (starter != null) {
                    starter(context, serviceIntent)
                } else {
                    context.startForegroundService(serviceIntent) != null
                }
            } catch (e: SecurityException) {
                blockedByOs = true
                Log.w(LOG_TAG, "Background foreground-service start blocked by security policy", e)
                false
            } catch (e: IllegalStateException) {
                blockedByOs = true
                if (isForegroundServiceStartNotAllowed(e)) {
                    Log.w(LOG_TAG, "ForegroundServiceStartNotAllowedException starting sync service from background", e)
                } else {
                    Log.w(LOG_TAG, "IllegalStateException starting sync service", e)
                }
                false
            } catch (t: Throwable) {
                Log.e(LOG_TAG, "Unexpected error starting UniSyncForegroundService", t)
                false
            }
            if (!queued) {
                clearPendingStart()
                if (blockedByOs && postRecoveryOnBlock) {
                    postBackgroundRecoveryNotification(context)
                }
            }
            return queued
        }
    }
}
