package org.unisync.android.otp

import android.Manifest
import android.app.Notification
import android.app.NotificationManager
import android.content.Context
import android.content.Intent
import android.os.PowerManager
import android.provider.Settings
import android.provider.Telephony
import androidx.core.app.NotificationCompat
import androidx.core.app.Person
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.unisync.android.clipboard.SENSITIVE_EXTRA
import org.unisync.android.clipboard.clipboardManager
import org.unisync.android.nativebridge.OtpCaptureRequest
import org.unisync.android.nativebridge.OtpChannel
import org.unisync.android.nativebridge.OtpInfo
import org.unisync.android.nativebridge.PasteItem
import org.unisync.android.nativebridge.SmartLens
import org.unisync.android.ui.theme.UniSyncPrefs

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class OtpBridgeAndHealthTest {
    private val context: Context get() = RuntimeEnvironment.getApplication()
    private val dispatched = mutableListOf<OtpCaptureRequest>()

    @Before
    fun setUp() {
        dispatched.clear()
        OtpCaptureCoordinator.captureDispatcherForTesting = { req -> dispatched.add(req) }
        OtpCaptureCoordinator.clearRedactionDetected(context)
        UniSyncPrefs.prefs(context).edit().clear().commit()
    }

    @After
    fun tearDown() {
        OtpCaptureCoordinator.captureDispatcherForTesting = null
        OtpCaptureCoordinator.clearRedactionDetected(context)
        UniSyncPrefs.prefs(context).edit().clear().commit()
    }

    @Test
    fun notificationParserExtractsSamsungMessagesSmsOtp() {
        val notification = NotificationCompat.Builder(context, "sms")
            .setContentTitle("GitHub")
            .setContentText("Your GitHub verification code is 482910.")
            .setStyle(
                NotificationCompat.BigTextStyle()
                    .bigText("Your GitHub verification code is 482910. Expires in 5 minutes.")
            )
            .setCategory(Notification.CATEGORY_MESSAGE)
            .build()

        val result = OtpNotificationParser.parseNotification(
            packageName = "com.samsung.android.messaging",
            appLabel = "Messages",
            notification = notification,
            postTimeMs = 1_700_000_000_000L,
            sdkInt = 35
        )

        assertFalse(result.redactionDetected)
        val req = requireNotNull(result.request)
        assertEquals(OtpChannel.SMS, req.channel)
        assertEquals("GitHub", req.sender)
        assertEquals("Messages", req.appName)
        assertEquals("com.samsung.android.messaging", req.appId)
        assertTrue(req.rawText.contains("482910"))
    }

    @Test
    fun notificationParserExtractsGmailEmailOtpAndMessagingStyle() {
        val gmailNotif = NotificationCompat.Builder(context, "mail")
            .setContentTitle("Chase Security")
            .setContentText("One-time passcode: 918273")
            .setSubText("user@example.com")
            .setCategory(Notification.CATEGORY_EMAIL)
            .build()

        val gmailResult = OtpNotificationParser.parseNotification(
            packageName = "com.google.android.gm",
            appLabel = "Gmail",
            notification = gmailNotif,
            postTimeMs = 1_700_000_010_000L,
            sdkInt = 34
        )
        assertFalse(gmailResult.redactionDetected)
        val gmailReq = requireNotNull(gmailResult.request)
        assertEquals(OtpChannel.EMAIL, gmailReq.channel)
        assertEquals("Chase Security", gmailReq.sender)
        assertTrue(gmailReq.rawText.contains("918273"))

        val person = Person.Builder().setName("Stripe").build()
        val msgNotif = NotificationCompat.Builder(context, "chat")
            .setStyle(
                NotificationCompat.MessagingStyle(person)
                    .addMessage("Use 774209 to sign in to Stripe.", 1_700_000_020_000L, person)
            )
            .build()

        val msgResult = OtpNotificationParser.parseNotification(
            packageName = "com.custom.messenger",
            appLabel = "Custom Messenger",
            notification = msgNotif,
            postTimeMs = 1_700_000_020_000L,
            sdkInt = 34
        )
        val msgReq = requireNotNull(msgResult.request)
        assertEquals(OtpChannel.NOTIFICATION, msgReq.channel)
        assertEquals("Stripe", msgReq.sender)
        assertTrue(msgReq.rawText.contains("774209"))
    }

    @Test
    fun notificationParserDetectsAndroid15RedactionAndIgnoresSelfOrOngoing() {
        // Explicit Android 15 redacted placeholder
        val redactedNotif = NotificationCompat.Builder(context, "sms")
            .setContentTitle("Messages")
            .setContentText("Sensitive notification content hidden")
            .setCategory(Notification.CATEGORY_MESSAGE)
            .build()

        val redacted = OtpNotificationParser.parseNotification(
            packageName = "com.google.android.apps.messaging",
            appLabel = "Messages",
            notification = redactedNotif,
            postTimeMs = 1_700_000_030_000L,
            sdkInt = 35
        )
        assertTrue(redacted.redactionDetected)
        assertNull(redacted.request)

        // Android 15 sensitive ranking flag
        val rankingFlagged = OtpNotificationParser.parseNotification(
            packageName = "com.samsung.android.messaging",
            appLabel = "Messages",
            notification = NotificationCompat.Builder(context, "sms")
                .setContentTitle("Bank")
                .setContentText("New message")
                .build(),
            postTimeMs = 1_700_000_040_000L,
            sdkInt = 35,
            hasSensitiveRankingFlag = true
        )
        assertTrue(rankingFlagged.redactionDetected)
        assertNull(rankingFlagged.request)

        // Self-package and ongoing notifications must be ignored
        val selfNotif = NotificationCompat.Builder(context, "sync")
            .setContentTitle("UniSync")
            .setContentText("Code 123456")
            .build()
        assertNull(
            OtpNotificationParser.parseNotification(
                packageName = "org.unisync.android",
                appLabel = "UniSync",
                notification = selfNotif,
                postTimeMs = 1_700_000_050_000L
            ).request
        )

        val ongoingNotif = NotificationCompat.Builder(context, "sync")
            .setContentTitle("Ongoing")
            .setContentText("Code 654321")
            .setOngoing(true)
            .build()
        assertNull(
            OtpNotificationParser.parseNotification(
                packageName = "com.google.android.apps.messaging",
                appLabel = "Messages",
                notification = ongoingNotif,
                postTimeMs = 1_700_000_060_000L
            ).request
        )
    }

    @Test
    fun smsReceiverRespectsOptInGuardAndAssemblesMultipartMessages() {
        val receiver = OtpSmsReceiver()
        val intent = Intent(Telephony.Sms.Intents.SMS_RECEIVED_ACTION)

        // Default opt-in is false -> receiver must not dispatch anything
        assertFalse(UniSyncPrefs.otpSmsFallbackEnabled(context))
        receiver.onReceive(context, intent)
        assertTrue(dispatched.isEmpty())

        // Multipart concatenation groups by sender while keeping distinct senders separate
        val parts = listOf(
            SmsPart("+15551234567", "Your Acme Bank verification ", 1_700_000_100_000L),
            SmsPart("+15551234567", "code is 604918. Do not share.", 1_700_000_100_500L),
            SmsPart("GitHub", "G-829104 is your code.", 1_700_000_101_000L)
        )
        val requests = OtpSmsReceiver.assembleMultipartSmsRequests(
            parts = parts,
            fallbackNowMs = 1_700_000_101_000L
        )
        assertEquals(2, requests.size)
        assertEquals("+15551234567", requests[0].sender)
        assertEquals(OtpChannel.SMS, requests[0].channel)
        assertEquals("Your Acme Bank verification code is 604918. Do not share.", requests[0].rawText)
        assertEquals(1_700_000_100_500L, requests[0].receivedAtMs)

        assertEquals("GitHub", requests[1].sender)
        assertEquals("G-829104 is your code.", requests[1].rawText)

        // Skewed SMSC timestamp (+1h DST offset) must clamp to local clock fallbackNowMs
        val skewed = OtpSmsReceiver.assembleMultipartSmsRequests(
            parts = listOf(SmsPart("GitHub", "Code 112233", 1_700_000_101_000L + 3_600_000L)),
            fallbackNowMs = 1_700_000_101_000L
        )
        assertEquals(1_700_000_101_000L, skewed.single().receivedAtMs)

        // When OTP Sync master toggle is off, coordinator drops submissions
        UniSyncPrefs.setOtpSyncEnabled(context, false)
        OtpCaptureCoordinator.submit(context, requests[0])
        assertTrue(dispatched.isEmpty())

        // When enabled, coordinator forwards transiently
        UniSyncPrefs.setOtpSyncEnabled(context, true)
        OtpCaptureCoordinator.submit(context, requests[0])
        assertEquals(1, dispatched.size)
        assertEquals(requests[0].rawText, dispatched[0].rawText)
    }

    @Test
    fun healthCheckerReportsSamsungBatteryAndAndroid15States() {
        val pm = context.getSystemService(PowerManager::class.java)
        shadowOf(pm).setIgnoringBatteryOptimizations(context.packageName, false)
        Settings.Secure.putString(context.contentResolver, "enabled_notification_listeners", "")

        // Nothing granted yet -> SETUP_REQUIRED, Samsung guidance active, Android 15 hint shown
        val initial = OtpHealthChecker.inspect(
            context = context,
            manufacturer = "samsung",
            sdkInt = 35,
            foregroundActiveOverride = false
        )
        assertTrue(initial.isSamsungDevice)
        assertTrue(initial.isAndroid15OrHigher)
        assertFalse(initial.notificationAccessGranted)
        assertFalse(initial.batteryUnrestricted)
        assertFalse(initial.foregroundServiceActive)
        assertTrue(initial.needsAndroid15SmsHint)
        assertEquals(OtpHealthOverallStatus.SETUP_REQUIRED, initial.overallStatus)
        assertTrue(initial.samsungBatteryGuidance.contains("Unrestricted"))

        // Grant notification access, keep battery restricted -> ATTENTION
        Settings.Secure.putString(
            context.contentResolver,
            "enabled_notification_listeners",
            "${context.packageName}/${UniSyncNotificationListenerService::class.java.name}"
        )
        val partial = OtpHealthChecker.inspect(
            context = context,
            manufacturer = "samsung",
            sdkInt = 35,
            foregroundActiveOverride = true
        )
        assertTrue(partial.notificationAccessGranted)
        assertFalse(partial.batteryUnrestricted)
        assertEquals(OtpHealthOverallStatus.ATTENTION, partial.overallStatus)

        // Unrestricted battery + redaction detected without SMS fallback -> ATTENTION
        shadowOf(pm).setIgnoringBatteryOptimizations(context.packageName, true)
        OtpCaptureCoordinator.recordRedactionDetected(context)
        val redactedState = OtpHealthChecker.inspect(
            context = context,
            manufacturer = "Google",
            sdkInt = 35,
            foregroundActiveOverride = true
        )
        assertFalse(redactedState.isSamsungDevice)
        assertTrue(redactedState.redactionDetected)
        assertTrue(redactedState.needsAndroid15SmsHint)
        assertEquals(OtpHealthOverallStatus.ATTENTION, redactedState.overallStatus)

        // Opt in + grant RECEIVE_SMS -> READY
        UniSyncPrefs.setOtpSmsFallbackEnabled(context, true)
        shadowOf(RuntimeEnvironment.getApplication()).grantPermissions(Manifest.permission.RECEIVE_SMS)
        val ready = OtpHealthChecker.inspect(
            context = context,
            manufacturer = "Google",
            sdkInt = 35,
            foregroundActiveOverride = true
        )
        assertTrue(ready.smsFallbackActive)
        assertFalse(ready.needsAndroid15SmsHint)
        assertEquals(OtpHealthOverallStatus.READY, ready.overallStatus)
    }

    private fun testOtp(now: Long) =
        PasteItem(
            id = "otp-item-1",
            originDeviceId = "peer-mac",
            originDeviceName = "Test device",
            updatedMs = now,
            primaryType = "PlainText",
            previewText = "482910",
            sourceAppName = "Messages",
            isCodeSnippet = false,
            codeLanguage = null,
            isPinned = false,
            tags = listOf("otp"),
            totalSizeBytes = 6,
            fileName = null,
            blobCached = true,
            expiresAtMs = now + 240_000L,
            otpInfo = OtpInfo(
                code = "482910",
                normalizedCode = "482910",
                serviceName = "GitHub",
                channel = OtpChannel.SMS,
                confidence = 95
            ),
            smartLens = SmartLens.CODES
        )

    @Test
    fun reconciliationOnlyKeepsVisibleActiveCodesAndLeavesOtherChannelsAlone() {
        val manager = context.getSystemService(NotificationManager::class.java)
        val active = testOtp(System.currentTimeMillis())
        val hidden = active.copy(id = "Aa")
        val collision = active.copy(id = "BB")
        assertEquals(
            OtpNotificationManager.notificationIdFor(hidden.id),
            OtpNotificationManager.notificationIdFor(collision.id)
        )
        val consumed = active.copy(id = "consumed")
        val expired = active.copy(id = "expired")
        listOf(active, hidden, collision, consumed, expired).forEach {
            OtpNotificationManager.postIncomingOtp(context, it)
        }
        val collidingAlerts = manager.activeNotifications.filter { it.tag == hidden.id || it.tag == collision.id }
        assertEquals(2, collidingAlerts.size)
        collidingAlerts.forEach { alert ->
            alert.notification.actions.forEach { action ->
                val intent = shadowOf(action.actionIntent).savedIntent
                assertEquals(alert.tag, intent.getStringExtra(OtpNotificationActionReceiver.EXTRA_ITEM_ID))
                assertEquals(alert.tag, intent.data?.lastPathSegment)
            }
        }
        val legacy = NotificationCompat.Builder(context, OtpNotificationManager.OTP_CHANNEL_ID).build()
        manager.notify(11, legacy)
        manager.notify(12, NotificationCompat.Builder(context, "other").build())
        assertEquals(7, manager.activeNotifications.size)

        OtpNotificationManager.reconcile(context) {
            listOf(
                active, collision,
                consumed.copy(otpInfo = consumed.otpInfo!!.copy(consumedAtMs = 1L)),
                expired.copy(expiresAtMs = 1L)
            )
        }
        assertEquals(
            setOf(null, active.id, collision.id),
            manager.activeNotifications.map { it.tag }.toSet()
        )
        OtpNotificationManager.cancel(context, hidden.id, OtpNotificationManager.notificationIdFor(hidden.id))
        assertTrue(manager.activeNotifications.any { it.tag == collision.id })
        OtpNotificationManager.reconcile(context) { emptyList() }
        assertEquals(12, manager.activeNotifications.single().id)
        OtpNotificationManager.reconcile(context) { error("No native lookup without OTP alerts") }
    }

    @Test
    fun maskingAndSyncChangesRemoveUnsafeAlertsWithoutReposting() {
        val manager = context.getSystemService(NotificationManager::class.java)
        val item = testOtp(System.currentTimeMillis())
        assertFalse(OtpNotificationManager.postIncomingOtp(context, item.copy(expiresAtMs = 1L)))
        assertTrue(OtpNotificationManager.postIncomingOtp(context, item))
        UniSyncPrefs.setOtpMaskByDefault(context, true)
        OtpNotificationManager.reconcile(context) { listOf(item) }
        assertTrue(manager.activeNotifications.isEmpty())
        OtpNotificationManager.postIncomingOtp(context, item)
        OtpNotificationManager.reconcile(context) { listOf(item) }
        assertEquals(1, manager.activeNotifications.size)
        UniSyncPrefs.setOtpSyncEnabled(context, false)
        OtpNotificationManager.reconcile(context) { error("Disabled sync must not query codes") }
        assertTrue(manager.activeNotifications.isEmpty())
        assertFalse(OtpNotificationManager.postIncomingOtp(context, item))
    }

    @Test
    fun incomingOtpNotificationRespectsMaskingAndCopyActionSetsSensitiveClip() {
        UniSyncPrefs.setOtpMaskByDefault(context, true)
        val now = System.currentTimeMillis()
        val item = testOtp(now)
        OtpNotificationManager.postIncomingOtp(context, item, nowMs = now)
        val nm = context.getSystemService(NotificationManager::class.java)
        val posted = shadowOf(nm).allNotifications
        assertEquals(1, posted.size)
        val notif = posted.first()
        val text = notif.extras.getCharSequence(Notification.EXTRA_TEXT)?.toString().orEmpty()
        assertFalse("Masked notification must not reveal plaintext code", text.contains("482910"))
        assertTrue(text.contains("••••••"))
        assertEquals("Copy code", notif.actions.single().title.toString())
        assertEquals(OtpNotificationActionReceiver.ACTION_COPY_OTP, shadowOf(notif.actions.single().actionIntent).savedIntent.action)

        val intent = shadowOf(notif.actions[0].actionIntent).savedIntent
        assertEquals(item.id, intent.getStringExtra(OtpNotificationActionReceiver.EXTRA_ITEM_ID))
        assertFalse(intent.hasExtra("org.unisync.android.extra.OTP_CODE"))
        assertFalse(OtpNotificationActionReceiver.copyCode(context, item.copy(expiresAtMs = 1L)))
        assertTrue(OtpNotificationActionReceiver.copyCode(context, item))
        val clip = clipboardManager(context).primaryClip
        assertNotNull(clip)
        assertEquals("482910", clip!!.getItemAt(0).text.toString())
        assertTrue(clip.description.extras?.getBoolean(SENSITIVE_EXTRA) == true)
    }
}
