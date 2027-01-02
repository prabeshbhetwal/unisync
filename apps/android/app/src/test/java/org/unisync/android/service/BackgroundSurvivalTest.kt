package org.unisync.android.service

import android.Manifest
import android.app.AlarmManager
import android.app.ForegroundServiceStartNotAllowedException
import android.app.KeyguardManager
import android.app.Notification
import android.app.NotificationManager
import android.content.ClipData
import android.content.ClipDescription
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.database.MatrixCursor
import android.net.Uri
import android.net.wifi.WifiManager
import android.os.Build
import android.os.PowerManager
import android.provider.MediaStore
import android.provider.Settings
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.util.ReflectionHelpers
import org.unisync.android.clipboard.FixtureProvider
import org.unisync.android.clipboard.ScreenshotStatus
import org.unisync.android.clipboard.clipboardManager
import org.unisync.android.clipboard.registerProvider
import org.unisync.android.nativebridge.OtpInfo
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.otp.OtpNotificationManager
import org.unisync.android.testClip
import org.unisync.android.ui.MainActivity
import org.unisync.android.ui.theme.UniSyncPrefs
import java.util.concurrent.atomic.AtomicInteger

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class BackgroundSurvivalTest {
    private val context: Context get() = RuntimeEnvironment.getApplication()
    private val notificationManager: NotificationManager
        get() = context.getSystemService(NotificationManager::class.java)
    private val alarmManager: AlarmManager
        get() = context.getSystemService(AlarmManager::class.java)

    @Before
    fun setUp() {
        UniSyncForegroundService.resetLifecycleForTesting()
        UniSyncBridge.resetTestingHooks()
        UniSyncForegroundService.profileDirectory(context).deleteRecursively()
        UniSyncPrefs.prefs(context).edit().clear().commit()
    }

    @After
    fun tearDown() {
        UniSyncForegroundService.cancelTaskRemovedRecovery(context)
        UniSyncForegroundService.resetLifecycleForTesting()
        UniSyncBridge.resetTestingHooks()
        UniSyncForegroundService.profileDirectory(context).deleteRecursively()
        UniSyncPrefs.prefs(context).edit().clear().commit()
    }

    private fun setEngineStateForTesting(state: UniSyncForegroundService.EngineState) {
        val flow = ReflectionHelpers.getStaticField<MutableStateFlow<UniSyncForegroundService.EngineState>>(
            UniSyncForegroundService::class.java,
            "mutableEngineState"
        )
        flow.value = state
    }

    @Test
    fun restartingAfterDismissingACodeDoesNotCopyItAgain() = runBlocking {
        val service = Robolectric.buildService(UniSyncForegroundService::class.java).get()
        setEngineStateForTesting(UniSyncForegroundService.EngineState.READY)
        shadowOf(context.getSystemService(KeyguardManager::class.java)).setIsDeviceLocked(false)
        UniSyncBridge.workspaceInvokerForTesting = { _, _ -> """{"ok":true,"data":{"visible":true}}""" }
        val now = System.currentTimeMillis()
        val code = testClip("111222", now - 1_000, "one").copy(otpInfo = OtpInfo("111222", "111222"))
        service.reconcileOtpAlerts(true, "phone") { listOf(code) }
        val clipboard = clipboardManager(context)
        assertEquals("111222", clipboard.primaryClip?.getItemAt(0)?.text)
        notificationManager.cancelAll()
        clipboard.setPrimaryClip(ClipData.newPlainText("local", "Keep this"))
        OtpNotificationManager.resetAnnouncedForTesting()
        service.reconcileOtpAlerts(true, "phone") { listOf(code) }
        assertEquals("Keep this", clipboard.primaryClip?.getItemAt(0)?.text)
        assertTrue(notificationManager.activeNotifications.isEmpty())
        assertFalse(UniSyncPrefs.prefs(context).all.toString().contains("111222"))
        val fresh = testClip("333444", now, "two").copy(otpInfo = OtpInfo("333444", "333444"))
        service.reconcileOtpAlerts(true, "phone") { listOf(fresh, code) }
        assertEquals("333444", clipboard.primaryClip?.getItemAt(0)?.text)
    }

    @Test
    fun olderCodeArrivingLateCannotOverwriteAnAlreadyAnnouncedCode() = runBlocking {
        val service = Robolectric.buildService(UniSyncForegroundService::class.java).get()
        setEngineStateForTesting(UniSyncForegroundService.EngineState.READY)
        shadowOf(context.getSystemService(KeyguardManager::class.java)).setIsDeviceLocked(false)
        UniSyncBridge.workspaceInvokerForTesting = { _, _ -> """{"ok":true,"data":{"visible":true}}""" }
        val now = System.currentTimeMillis()
        val newer = testClip("111222", now - 1_000, "b").copy(otpInfo = OtpInfo("111222", "111222"))
        val older = testClip("333444", now - 9_000, "a").copy(otpInfo = OtpInfo("333444", "333444"))
        service.reconcileOtpAlerts(true, "phone") { listOf(newer) }
        val clipboard = clipboardManager(context)
        assertEquals("111222", clipboard.primaryClip?.getItemAt(0)?.text)
        service.reconcileOtpAlerts(true, "phone") { listOf(newer, older) }
        assertEquals("111222", clipboard.primaryClip?.getItemAt(0)?.text)
        assertTrue(notificationManager.activeNotifications.any { it.tag == older.id })

        clipboard.setPrimaryClip(ClipData.newPlainText("local", "Keep this"))
        service.reconcileOtpAlerts(true, "phone") { listOf(older.copy(id = "late"), newer) }
        assertEquals("Keep this", clipboard.primaryClip?.getItemAt(0)?.text)
    }

    @Test
    fun recoveryCopiesNewestEligibleCodeWithLogicalAndIdTieBreaks() = runBlocking {
        val service = Robolectric.buildService(UniSyncForegroundService::class.java).get()
        setEngineStateForTesting(UniSyncForegroundService.EngineState.READY)
        shadowOf(context.getSystemService(KeyguardManager::class.java)).setIsDeviceLocked(false)
        UniSyncBridge.workspaceInvokerForTesting = { _, _ -> """{"ok":true,"data":{"visible":true}}""" }
        val now = System.currentTimeMillis()
        fun code(id: String, value: String, ms: Long, logical: Long) = testClip(value, ms, id).copy(
            otpInfo = OtpInfo(value, value), expiresAtMs = now + 60_000, copiedLogical = logical
        )
        val newest = code("b", "111222", now - 1_000, 2)
        val older = code("z", "333444", now - 2_000, 9).copy(updatedMs = now)
        service.reconcileOtpAlerts(syncIncoming = true, localDeviceId = "phone") {
            listOf(
                code("expired", "888888", now, 0).copy(expiresAtMs = now - 1),
                code("used", "777777", now, 0).copy(otpInfo = OtpInfo("777777", "777777", consumedAtMs = now)),
                code("badge", "666666", now, 0).copy(
                    expiresAtMs = null, otpInfo = OtpInfo("666666", "666666", badgeExpiresAtMs = now - 1)
                ),
                newest, older
            )
        }
        val clipboard = clipboardManager(context)
        assertEquals("111222", clipboard.primaryClip?.getItemAt(0)?.text)
        assertTrue(clipboard.primaryClipDescription?.extras?.getBoolean(ClipDescription.EXTRA_IS_SENSITIVE) == true)

        service.reconcileOtpAlerts(syncIncoming = true, localDeviceId = "phone") {
            listOf(
                code("local", "111111", now, 0).copy(originDeviceId = "phone"),
                code("a", "222222", now - 500, 2),
                code("c", "444444", now - 500, 2),
                code("y", "555555", now - 500, 1)
            )
        }
        assertEquals("444444", clipboard.primaryClip?.getItemAt(0)?.text)
    }

    private fun sampleOfferJson(
        id: String = "dispatch-1",
        teamName: String = "Design Team",
        sender: String = "Alex",
        sensitive: Boolean = false,
        note: String? = "Slide deck updates",
        expiresMs: Long? = System.currentTimeMillis() + 300_000L
    ): JSONObject = JSONObject().apply {
        put("id", id)
        put("teamId", "00112233445566778899aabbccddeeff")
        put("team", teamName)
        put("sender", sender)
        put("device", "MacBook Pro")
        put("time", System.currentTimeMillis())
        if (expiresMs != null) put("expires", expiresMs) else put("expires", JSONObject.NULL)
        put("bytes", 2048L)
        if (note != null) put("note", note) else put("note", JSONObject.NULL)
        put(
            "items",
            JSONArray().put(
                JSONObject().apply {
                    put("id", "item-1")
                    put("kind", "Text")
                    put("bytes", 2048L)
                    put("sensitive", sensitive)
                    put("title", if (sensitive) "" else "Draft notes")
                }
            )
        )
    }

    // -------------------------------------------------------------------------
    // 1. Incoming Team Arrival Offer Notifications & Deep-Link Routing
    // -------------------------------------------------------------------------

    @Test
    fun teamOfferNotificationChannelPostsWhenBackgroundedTargetsInboxAndCancelsWhenCleared() {
        TeamOfferNotificationManager.ensureChannel(context)
        val channel = notificationManager.getNotificationChannel(UniSyncForegroundService.TEAM_OFFERS_CHANNEL_ID)
        assertNotNull(channel)
        assertEquals(NotificationManager.IMPORTANCE_HIGH, channel!!.importance)

        val now = System.currentTimeMillis()
        val parsed = TeamOfferNotificationManager.parsePendingOffers(
            JSONObject().apply {
                put(
                    "offers",
                    JSONArray()
                        .put(sampleOfferJson(id = "offer-live", expiresMs = now + 120_000L))
                        .put(sampleOfferJson(id = "offer-expired", expiresMs = now - 1_000L))
                )
            },
            nowMs = now
        )
        assertEquals(1, parsed.size)
        assertEquals("offer-live", parsed.single().dispatchId)

        // Backgrounded -> posts heads-up notification targeting Team Inbox
        val posted = TeamOfferNotificationManager.reconcile(
            context = context,
            offers = parsed,
            appInForeground = false,
            nowMs = now
        )
        assertTrue(posted)
        val notif = shadowOf(notificationManager).getNotification(TeamOfferNotificationManager.NOTIFICATION_ID)
        assertNotNull(notif)
        assertEquals(UniSyncForegroundService.TEAM_OFFERS_CHANNEL_ID, notif!!.channelId)
        assertEquals(Notification.CATEGORY_MESSAGE, notif.category)
        val title = notif.extras.getCharSequence(Notification.EXTRA_TITLE)?.toString().orEmpty()
        val text = notif.extras.getCharSequence(Notification.EXTRA_TEXT)?.toString().orEmpty()
        assertTrue(title.contains("Alex"))
        assertTrue(text.contains("Design Team"))
        assertTrue(text.contains("Slide deck updates"))

        // Tap PendingIntent routes directly to MainActivity with EXTRA_OPEN_TAB = TAB_TEAM_INBOX
        val tapIntent = shadowOf(notif.contentIntent).savedIntent
        assertEquals(MainActivity::class.java.name, tapIntent.component?.className)
        assertEquals(
            UniSyncForegroundService.TAB_TEAM_INBOX,
            tapIntent.getStringExtra(UniSyncForegroundService.EXTRA_OPEN_TAB)
        )
        assertEquals(
            UniSyncForegroundService.TAB_TEAM_INBOX,
            MainActivity.extractOpenTab(tapIntent, ignoreLaunchedFromHistory = true)
        )
        // Stale Recents relaunch with FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY must be ignored on cold create
        val staleHistoryIntent = Intent(tapIntent).addFlags(Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY)
        assertNull(MainActivity.extractOpenTab(staleHistoryIntent, ignoreLaunchedFromHistory = true))

        // Action button also routes to Team Inbox
        assertEquals(1, notif.actions.size)
        val actionIntent = shadowOf(notif.actions[0].actionIntent).savedIntent
        assertEquals(
            UniSyncForegroundService.TAB_TEAM_INBOX,
            actionIntent.getStringExtra(UniSyncForegroundService.EXTRA_OPEN_TAB)
        )

        // Foregrounded -> cancels notification cleanly
        assertFalse(
            TeamOfferNotificationManager.reconcile(
                context = context,
                offers = parsed,
                appInForeground = true,
                nowMs = now
            )
        )
        assertNull(shadowOf(notificationManager).getNotification(TeamOfferNotificationManager.NOTIFICATION_ID))

        // Backgrounded again -> posts; then offers accepted/declined/cleared -> cancels cleanly
        assertTrue(
            TeamOfferNotificationManager.reconcile(
                context = context,
                offers = parsed,
                appInForeground = false,
                nowMs = now
            )
        )
        assertNotNull(shadowOf(notificationManager).getNotification(TeamOfferNotificationManager.NOTIFICATION_ID))
        assertFalse(
            TeamOfferNotificationManager.reconcile(
                context = context,
                offers = emptyList(),
                appInForeground = false,
                nowMs = now
            )
        )
        assertNull(shadowOf(notificationManager).getNotification(TeamOfferNotificationManager.NOTIFICATION_ID))
    }

    @Test
    fun teamOfferSensitiveNoteIsRedactedFromNotification() {
        val now = System.currentTimeMillis()
        val parsed = TeamOfferNotificationManager.parsePendingOffers(
            JSONObject().put(
                "offers",
                JSONArray().put(
                    sampleOfferJson(
                        id = "offer-secret",
                        sensitive = true,
                        note = "TOP-SECRET-API-KEY",
                        expiresMs = now + 60_000L
                    )
                )
            ),
            nowMs = now
        )
        assertEquals(1, parsed.size)
        assertTrue(parsed.single().hasSensitiveItems)
        assertNull(parsed.single().note)

        TeamOfferNotificationManager.reconcile(context, parsed, appInForeground = false, nowMs = now)
        val notif = shadowOf(notificationManager).getNotification(TeamOfferNotificationManager.NOTIFICATION_ID)
        assertNotNull(notif)
        val text = notif!!.extras.getCharSequence(Notification.EXTRA_TEXT)?.toString().orEmpty()
        assertFalse(text.contains("TOP-SECRET-API-KEY"))
    }

    @Test
    fun foregroundServiceObservesTeamOffersAndStreamingTransfersAndReleasesOnDestroy() = runBlocking {
        assertTrue(UniSyncForegroundService.profileDirectory(context).mkdirs())
        val now = System.currentTimeMillis()
        var currentOffers = JSONArray().put(sampleOfferJson(id = "live-offer-1", expiresMs = now + 180_000L))
        var streamingStatus = "streaming"

        UniSyncBridge.workspaceInvokerForTesting = { op, _ ->
            when (op) {
                "inbox.list" -> JSONObject().put("ok", true)
                    .put("data", JSONObject().put("offers", currentOffers).put("bundles", JSONArray()))
                    .toString()
                "inbox.history" -> JSONObject().put("ok", true)
                    .put(
                        "data",
                        JSONObject().put(
                            "history",
                            JSONArray().put(JSONObject().put("id", "d1").put("status", streamingStatus))
                        )
                    )
                    .toString()
                "dispatch.receipts" -> JSONObject().put("ok", true)
                    .put("data", JSONObject().put("batches", JSONArray()))
                    .toString()
                else -> JSONObject().put("ok", true).put("data", JSONObject()).toString()
            }
        }

        val controller = Robolectric.buildService(UniSyncForegroundService::class.java).create()
        val service = controller.get()
        try {
            setEngineStateForTesting(UniSyncForegroundService.EngineState.READY)
            UniSyncForegroundService.reportMainClipboardFocus(false)

            service.refreshTeamOffersAndTransfers()

            assertNotNull(shadowOf(notificationManager).getNotification(TeamOfferNotificationManager.NOTIFICATION_ID))
            val locks = requireNotNull(service.powerLocks)
            assertTrue("WakeLock should be held during streaming team transfer", locks.isWakeLockHeld)
            assertTrue("WifiLock should be held during streaming team transfer", locks.isWifiLockHeld)

            // Once offers clear and transfer completes, notification cancels cleanly
            currentOffers = JSONArray()
            streamingStatus = "accepted_verified"
            service.refreshTeamOffersAndTransfers()
            assertNull(shadowOf(notificationManager).getNotification(TeamOfferNotificationManager.NOTIFICATION_ID))
        } finally {
            controller.destroy()
        }

        // After destroy, zero wake/wifi/multicast lock leaks
        assertNull(service.powerLocks)
        assertFalse(service.isMulticastLockHeldForTesting())
    }

    @Test
    fun onlyStreamingDeviceReceiptsKeepOutgoingTeamWorkActive() {
        val receipts = JSONObject(
            """{"batches":[{"device_receipts":[{"state":"Offering"},{"state":"AwaitingConsent"}]},
                {"device_receipts":[{"state":"Streaming"},{"state":"AcceptedVerified"}]}]}"""
        )
        assertTrue(TeamOfferNotificationManager.hasActiveTeamTransfer(dispatchReceiptsJson = receipts))
        receipts.getJSONArray("batches").remove(1)
        assertFalse(TeamOfferNotificationManager.hasActiveTeamTransfer(dispatchReceiptsJson = receipts))
        assertFalse(
            TeamOfferNotificationManager.hasActiveTeamTransfer(
                inboxHistoryJson = JSONObject("""{"history":[{"status":"offering"},{"status":"awaiting_consent"}]}""")
            )
        )
    }

    // -------------------------------------------------------------------------
    // 2. WakeLock + WifiLock Acquisition & Zero-Leak Release
    // -------------------------------------------------------------------------

    @Test
    fun powerLockControllerAcquiresAndReleasesCleanlyAcrossOverlappingTransfersBurstsAndErrors() {
        var fakeClock = 1_000L
        val transitions = mutableListOf<Boolean>()
        val controller = BackgroundPowerLockController(
            context = context,
            wakeLockTimeoutMs = 60_000L,
            burstLeaseMs = 5_000L,
            clockMs = { fakeClock },
            onActiveWorkChanged = { transitions.add(it) }
        )

        assertFalse(controller.hasActiveWork)
        assertFalse(controller.isWakeLockHeld)
        assertFalse(controller.isWifiLockHeld)

        // Direct transfer acquires both WakeLock and WifiLock
        controller.setDirectTransferActive(true)
        assertTrue(controller.hasActiveWork)
        assertTrue(controller.isWakeLockHeld)
        assertTrue(controller.isWifiLockHeld)
        assertEquals(listOf(true), transitions)

        // Overlapping Team transfer keeps locks held even after direct transfer finishes
        controller.setTeamTransferActive(true)
        controller.setDirectTransferActive(false)
        assertTrue(controller.hasActiveWork)
        assertTrue(controller.isWakeLockHeld)
        assertTrue(controller.isWifiLockHeld)

        // Finishing Team transfer releases both cleanly
        controller.setTeamTransferActive(false)
        assertFalse(controller.hasActiveWork)
        assertFalse(controller.isWakeLockHeld)
        assertFalse(controller.isWifiLockHeld)
        assertEquals(listOf(true, false), transitions)

        // Error recovery clears both active flags cleanly
        controller.setDirectTransferActive(true)
        controller.setTeamTransferActive(true)
        controller.clearActiveTransfers()
        assertFalse(controller.isWakeLockHeld)
        assertFalse(controller.isWifiLockHeld)

        // Sync burst holds locks for bounded duration then releases cleanly once elapsed
        val burstScope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined)
        try {
            controller.pulseSyncBurst(burstScope, durationMs = 2_000L)
            assertTrue(controller.hasActiveWork)
            assertTrue(controller.isWakeLockHeld)
            assertTrue(controller.isWifiLockHeld)

            fakeClock += 2_500L
            controller.expireBurstIfElapsed()
            assertFalse(controller.hasActiveWork)
            assertFalse(controller.isWakeLockHeld)
            assertFalse(controller.isWifiLockHeld)
        } finally {
            burstScope.cancel()
        }

        // Explicit lease + releaseAll (onDestroy) leaves zero leaks and ignores subsequent acquisitions
        controller.acquireLease("transfer-lease")
        assertTrue(controller.isWakeLockHeld)
        assertTrue(controller.isWifiLockHeld)
        controller.releaseAll()
        assertFalse(controller.hasActiveWork)
        assertFalse(controller.isWakeLockHeld)
        assertFalse(controller.isWifiLockHeld)

        controller.setDirectTransferActive(true)
        assertFalse(controller.isWakeLockHeld)
        assertFalse(controller.isWifiLockHeld)

        // Verify Wi-Fi lock mode selection across API levels
        assertEquals(
            WifiManager.WIFI_MODE_FULL_LOW_LATENCY,
            BackgroundPowerLockController.preferredWifiLockMode(Build.VERSION_CODES.Q)
        )
        @Suppress("DEPRECATION")
        assertEquals(
            WifiManager.WIFI_MODE_FULL_HIGH_PERF,
            BackgroundPowerLockController.preferredWifiLockMode(Build.VERSION_CODES.P)
        )
    }

    // -------------------------------------------------------------------------
    // 3. MulticastLock Retention on Screen-Off & Doze Reconnect Hygiene
    // -------------------------------------------------------------------------

    @Test
    @Suppress("DEPRECATION") // turnScreenOn also sends a broadcast, which would mask the missing-event case.
    fun screenshotServiceRecoversAfterScreenOnWithoutUserPresentAndStopsWhenDisabled() {
        val keyguard = shadowOf(context.getSystemService(KeyguardManager::class.java))
        val power = shadowOf(context.getSystemService(PowerManager::class.java))
        // Start asleep so READY cannot trigger an unlocked scan before the simulated screen-off.
        power.setIsInteractive(false)
        shadowOf(RuntimeEnvironment.getApplication()).grantPermissions(Manifest.permission.READ_MEDIA_IMAGES)
        UniSyncPrefs.setBoolean(context, UniSyncPrefs.KEY_SCREENSHOTS, true)
        val queries = AtomicInteger()
        registerProvider(context, object : FixtureProvider() {
            override fun getType(uri: Uri) = "image/jpeg"
            override fun query(
                uri: Uri, projection: Array<out String>?, selection: String?,
                selectionArgs: Array<out String>?, sortOrder: String?
            ): MatrixCursor {
                queries.incrementAndGet()
                return MatrixCursor(requireNotNull(projection))
            }
        }, MediaStore.AUTHORITY)
        fun awaitStatus(expected: ScreenshotStatus) = runBlocking {
            withTimeout(5_000) { UniSyncForegroundService.screenshotStatus.first { it == expected } }
        }
        val controller = Robolectric.buildService(UniSyncForegroundService::class.java).create()
        val service = controller.get()
        try {
            service.handleSystemBroadcastForTesting(Intent(Intent.ACTION_SCREEN_OFF))
            setEngineStateForTesting(UniSyncForegroundService.EngineState.READY)
            service.handleSystemBroadcastForTesting(Intent(Intent.ACTION_SCREEN_ON))
            awaitStatus(ScreenshotStatus.WAITING_FOR_UNLOCK)
            assertEquals(0, queries.get())
            keyguard.setIsDeviceLocked(true)
            power.setIsInteractive(true)
            keyguard.setKeyguardLocked(true)
            keyguard.setIsDeviceLocked(false)
            Thread.sleep(250)
            assertEquals(0, queries.get())
            keyguard.setKeyguardLocked(false)
            awaitStatus(ScreenshotStatus.WATCHING)
            service.handleSystemBroadcastForTesting(Intent(Intent.ACTION_USER_PRESENT))
            assertEquals(ScreenshotStatus.WATCHING, UniSyncForegroundService.screenshotStatus.value)
            assertEquals(1, queries.get())
            service.handleSystemBroadcastForTesting(Intent(Intent.ACTION_SCREEN_OFF))
            awaitStatus(ScreenshotStatus.PAUSED)
            service.handleSystemBroadcastForTesting(Intent(Intent.ACTION_SCREEN_ON))
            awaitStatus(ScreenshotStatus.WATCHING)
            UniSyncPrefs.setBoolean(context, UniSyncPrefs.KEY_AUTOMATIC_CLIPBOARD_SYNC, false)
            awaitStatus(ScreenshotStatus.PAUSED)
            service.handleSystemBroadcastForTesting(Intent(Intent.ACTION_USER_PRESENT))
            assertEquals(ScreenshotStatus.PAUSED, UniSyncForegroundService.screenshotStatus.value)
            assertEquals(2, queries.get())
        } finally {
            controller.destroy()
        }
    }

    @Test
    fun multicastLockStaysHeldDuringScreenOffWhileTransferActiveAndDozeExitTriggersReconnect() {
        assertTrue(UniSyncForegroundService.profileDirectory(context).mkdirs())
        val reconnectCount = AtomicInteger(0)
        UniSyncForegroundService.connectivityRefreshHookForTesting = { reconnectCount.incrementAndGet() }

        val controller = Robolectric.buildService(UniSyncForegroundService::class.java).create()
        val service = controller.get()
        try {
            setEngineStateForTesting(UniSyncForegroundService.EngineState.READY)
            val locks = requireNotNull(service.powerLocks)

            // On Wi-Fi + active direct transfer -> MulticastLock MUST remain held across ACTION_SCREEN_OFF
            service.setWifiStateForTesting(true)
            locks.setDirectTransferActive(true)
            assertTrue(service.isMulticastLockHeldForTesting())

            service.handleSystemBroadcastForTesting(Intent(Intent.ACTION_SCREEN_OFF))
            assertTrue(
                "MulticastLock must stay held during screen-off while active transfer is in flight",
                service.isMulticastLockHeldForTesting()
            )
            assertTrue(locks.isWakeLockHeld)
            assertTrue(locks.isWifiLockHeld)

            // Once transfer completes while screen is still off -> MulticastLock releases for battery hygiene
            locks.setDirectTransferActive(false)
            assertFalse(service.isMulticastLockHeldForTesting())
            assertFalse(locks.isWakeLockHeld)
            assertFalse(locks.isWifiLockHeld)

            // Exiting Doze (ACTION_DEVICE_IDLE_MODE_CHANGED with isDeviceIdleMode == false) triggers
            // immediate reconnect + WakeLock/WifiLock/MulticastLock burst even while screen is off
            val pm = context.getSystemService(PowerManager::class.java)
            shadowOf(pm).setIsDeviceIdleMode(true)
            service.handleSystemBroadcastForTesting(Intent(PowerManager.ACTION_DEVICE_IDLE_MODE_CHANGED))
            assertEquals(0, reconnectCount.get())

            shadowOf(pm).setIsDeviceIdleMode(false)
            service.handleSystemBroadcastForTesting(Intent(PowerManager.ACTION_DEVICE_IDLE_MODE_CHANGED))
            assertEquals(1, reconnectCount.get())
            assertTrue(locks.isWakeLockHeld)
            assertTrue(locks.isWifiLockHeld)
        } finally {
            controller.destroy()
        }
        assertFalse(service.isMulticastLockHeldForTesting())
    }

    // -------------------------------------------------------------------------
    // 4. Swipe-Away Survival (onTaskRemoved) & Boot/Update Safety on API 35
    // -------------------------------------------------------------------------

    @Test
    fun onTaskRemovedSchedulesRecoveryOnlyWhenNotStoppedByUserAndStopCancelsIt() {
        assertTrue(UniSyncForegroundService.profileDirectory(context).mkdirs())
        val controller = Robolectric.buildService(UniSyncForegroundService::class.java).create()
        val service = controller.get()
        try {
            // Active service swiped from Recents -> schedules recovery alarm for ServiceRestartReceiver
            service.onTaskRemoved(Intent(Intent.ACTION_MAIN))
            val scheduled = shadowOf(alarmManager).scheduledAlarms
            assertEquals(1, scheduled.size)
            // Robolectric 4.14 exposes the PendingIntent only through this field.
            @Suppress("DEPRECATION")
            val alarmOp = requireNotNull(scheduled.single().operation)
            val alarmIntent = shadowOf(alarmOp).savedIntent
            assertEquals(ServiceRestartReceiver::class.java.name, alarmIntent.component?.className)
            assertEquals(ServiceRestartReceiver.ACTION_RESTART_SERVICE, alarmIntent.action)

            // User taps Stop -> cancels recovery alarm and subsequent onTaskRemoved schedules nothing
            UniSyncForegroundService.stop(context)
            assertTrue(shadowOf(alarmManager).scheduledAlarms.isEmpty())

            service.onTaskRemoved(Intent(Intent.ACTION_MAIN))
            assertTrue(shadowOf(alarmManager).scheduledAlarms.isEmpty())
        } finally {
            controller.destroy()
        }
    }

    @Test
    fun serviceRestartReceiverHonorsStopAndRestartsStoppedServiceSafely() {
        assertTrue(UniSyncForegroundService.profileDirectory(context).mkdirs())
        val receiver = ServiceRestartReceiver()
        val restartIntent = Intent(context, ServiceRestartReceiver::class.java)
            .setAction(ServiceRestartReceiver.ACTION_RESTART_SERVICE)
        val app = shadowOf(RuntimeEnvironment.getApplication())

        // Stopped by user -> must NOT restart
        UniSyncForegroundService.stop(context)
        receiver.onReceive(context, restartIntent)
        assertNull(app.nextStartedService)

        // A new process still honours Stop
        UniSyncForegroundService.resetLifecycleForTesting()
        receiver.onReceive(context, restartIntent)
        assertNull(app.nextStartedService)

        // Not stopped by user -> restarts foreground service
        UniSyncPrefs.setBoolean(context, UniSyncPrefs.KEY_STOPPED_BY_USER, false)
        receiver.onReceive(context, restartIntent)
        val started = app.nextStartedService
        assertNotNull(started)
        assertEquals(UniSyncForegroundService::class.java.name, started.component?.className)

        // Already READY -> no duplicate start
        setEngineStateForTesting(UniSyncForegroundService.EngineState.READY)
        receiver.onReceive(context, restartIntent)
        assertNull(app.nextStartedService)
    }

    @Test
    @Config(sdk = [35])
    fun bootReceiverAndRestartReceiverSurviveForegroundServiceStartNotAllowedExceptionOnApi35() {
        assertTrue(UniSyncForegroundService.profileDirectory(context).mkdirs())
        UniSyncForegroundService.foregroundServiceStarterForTesting = { _, _ ->
            throw ForegroundServiceStartNotAllowedException("Background FGS start restricted on API 35")
        }

        // BootReceiver must NEVER crash on API 35 FGS restriction and should post recovery alert
        val bootReceiver = BootReceiver()
        bootReceiver.onReceive(context, Intent(Intent.ACTION_BOOT_COMPLETED))
        assertEquals(UniSyncForegroundService.EngineState.STOPPED, UniSyncForegroundService.engineState.value)
        val recoveryNotif = shadowOf(notificationManager).getNotification(UniSyncForegroundService.RECOVERY_NOTIFICATION_ID)
        assertNotNull("Fallback tap-to-resume notification should be posted when API 35 blocks boot FGS", recoveryNotif)

        // Clear and test ServiceRestartReceiver with SecurityException as well
        notificationManager.cancel(UniSyncForegroundService.RECOVERY_NOTIFICATION_ID)
        UniSyncForegroundService.foregroundServiceStarterForTesting = { _, _ ->
            throw SecurityException("Restricted foreground service type")
        }
        ServiceRestartReceiver().onReceive(
            context,
            Intent(context, ServiceRestartReceiver::class.java)
                .setAction(ServiceRestartReceiver.ACTION_RESTART_SERVICE)
        )
        assertEquals(UniSyncForegroundService.EngineState.STOPPED, UniSyncForegroundService.engineState.value)
        assertNotNull(shadowOf(notificationManager).getNotification(UniSyncForegroundService.RECOVERY_NOTIFICATION_ID))
    }

    @Suppress("DEPRECATION")
    @Test
    @Config(sdk = [35])
    fun manifestDeclaresRequiredBackgroundPermissionsAndServiceMetadata() {
        val pm = context.packageManager
        val pkgInfo = pm.getPackageInfo(
            context.packageName,
            PackageManager.GET_PERMISSIONS or PackageManager.GET_SERVICES or PackageManager.GET_RECEIVERS
        )
        val perms = pkgInfo.requestedPermissions.orEmpty().toSet()
        assertTrue(Manifest.permission.WAKE_LOCK in perms)
        assertFalse(Manifest.permission.REQUEST_IGNORE_BATTERY_OPTIMIZATIONS in perms)
        assertTrue("android.permission.FOREGROUND_SERVICE_CONNECTED_DEVICE" in perms)
        assertTrue("android.permission.FOREGROUND_SERVICE_REMOTE_MESSAGING" in perms)

        val fgsInfo = pkgInfo.services.orEmpty().firstOrNull {
            it.name == UniSyncForegroundService::class.java.name
        }
        assertNotNull(fgsInfo)
        assertEquals(0, fgsInfo!!.flags and ServiceInfo.FLAG_STOP_WITH_TASK)

        val restartReceiver = pkgInfo.receivers.orEmpty().firstOrNull {
            it.name == ServiceRestartReceiver::class.java.name
        }
        assertNotNull(restartReceiver)
        assertFalse(restartReceiver!!.exported)
    }

    // -------------------------------------------------------------------------
    // 5. Doze / Battery Optimization Exemption Helper & Intent Fallback
    // -------------------------------------------------------------------------

    @Test
    fun batteryOptimizationHelperChecksExemptionAndFallsBackAcrossSettingsIntents() {
        val pm = context.getSystemService(PowerManager::class.java)
        shadowOf(pm).setIgnoringBatteryOptimizations(context.packageName, false)
        assertFalse(BatteryOptimizationHelper.isIgnoringBatteryOptimizations(context))

        val attempted = mutableListOf<Intent>()
        val launched = BatteryOptimizationHelper.launchExemptionFlow(context) { intent ->
            attempted.add(intent)
            if (intent.action == Settings.ACTION_APPLICATION_DETAILS_SETTINGS) {
                throw android.content.ActivityNotFoundException()
            }
        }
        assertTrue(launched)
        assertEquals(
            listOf(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS),
            attempted.map { it.action }
        )
        assertEquals("package:${context.packageName}", attempted.first().data?.toString())
        assertFalse(BatteryOptimizationHelper.launchExemptionFlow(context) { throw SecurityException() })

        shadowOf(pm).setIgnoringBatteryOptimizations(context.packageName, true)
        assertTrue(BatteryOptimizationHelper.isIgnoringBatteryOptimizations(context))
    }
}
