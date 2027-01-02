package org.unisync.android.nativebridge

import android.app.NotificationManager
import android.content.Context
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.unisync.android.otp.OtpNotificationManager
import org.unisync.android.ui.theme.UniSyncPrefs

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class BackgroundBridgeResilienceTest {
    private val context: Context get() = RuntimeEnvironment.getApplication()
    private val notificationManager: NotificationManager
        get() = context.getSystemService(NotificationManager::class.java)

    @Before
    fun setUp() {
        UniSyncBridge.resetTestingHooks()
        OtpNotificationManager.resetAnnouncedForTesting()
        UniSyncPrefs.prefs(context).edit().clear().commit()
    }

    @After
    fun tearDown() {
        UniSyncBridge.resetTestingHooks()
        OtpNotificationManager.resetAnnouncedForTesting()
        UniSyncPrefs.prefs(context).edit().clear().commit()
    }

    private fun textPaste(index: Int, now: Long = System.currentTimeMillis()) = PasteItem(
        id = "burst-item-$index",
        originDeviceId = "peer-mac",
        originDeviceName = "PraBookPro",
        updatedMs = now + index,
        primaryType = "PlainText",
        previewText = "payload-$index",
        sourceAppName = "Terminal",
        isCodeSnippet = false,
        codeLanguage = null,
        isPinned = false,
        tags = emptyList(),
        totalSizeBytes = 16L,
        fileName = null,
        blobCached = true
    )

    private fun otpPaste(
        id: String,
        code: String = "482910",
        originDeviceId: String = "peer-mac",
        now: Long = System.currentTimeMillis(),
        expiresAtMs: Long = now + 300_000L
    ) = PasteItem(
        id = id,
        originDeviceId = originDeviceId,
        originDeviceName = "PraBookPro",
        updatedMs = now,
        primaryType = "PlainText",
        previewText = code,
        sourceAppName = "Messages",
        isCodeSnippet = false,
        codeLanguage = null,
        isPinned = false,
        tags = listOf("otp"),
        totalSizeBytes = code.length.toLong(),
        fileName = null,
        blobCached = true,
        expiresAtMs = expiresAtMs,
        otpInfo = OtpInfo(
            code = code,
            normalizedCode = code,
            serviceName = "GitHub",
            channel = OtpChannel.SMS,
            confidence = 97
        ),
        smartLens = SmartLens.CODES
    )

    @Test
    fun remotePasteBurstOfOver256ItemsNeverDeadlocksAndRetainsLatest256() = runBlocking {
        assertEquals(256, UniSyncBridge.REMOTE_PASTE_BUFFER_CAPACITY)

        val burstSize = 320
        val allowDrain = CompletableDeferred<Unit>()
        val received = mutableListOf<String>()

        val collector = launch(Dispatchers.Unconfined) {
            UniSyncBridge.remotePastes.collect { item ->
                if (received.isEmpty()) {
                    allowDrain.await()
                }
                received.add(item.id)
            }
        }

        // Emit one sentinel so collector suspends at allowDrain.await(), then flood 320 items.
        assertTrue(UniSyncBridge.dispatchRemotePaste(textPaste(0)))
        for (i in 1..burstSize) {
            assertTrue(
                "BufferOverflow.DROP_OLDEST must never fail tryEmit during heavy burst (index=$i)",
                UniSyncBridge.dispatchRemotePaste(textPaste(i))
            )
        }

        allowDrain.complete(Unit)
        collector.cancel()

        // Sentinel + full 256-slot tail preserved without losing the newest items.
        assertEquals(1 + UniSyncBridge.REMOTE_PASTE_BUFFER_CAPACITY, received.size)
        assertEquals("burst-item-0", received.first())
        assertEquals("burst-item-$burstSize", received.last())
        assertEquals(
            "burst-item-${burstSize - UniSyncBridge.REMOTE_PASTE_BUFFER_CAPACITY + 1}",
            received[1]
        )
    }

    @Test
    fun restartEvictsTheOldestAnnouncementEvenIfItsNotificationIsStillPosted() {
        val now = System.currentTimeMillis()
        val ids = (1..512).map { "item-$it" }
        val prefs = UniSyncPrefs.prefs(context)
        prefs.edit().putString("announcedOtpItemIds", JSONArray(ids).toString()).commit()
        val oldest = otpPaste(id = ids.first(), code = "123456", now = now)
        OtpNotificationManager.postIncomingOtp(context, oldest, now)
        OtpNotificationManager.resetAnnouncedForTesting()
        val fresh = otpPaste(id = "fresh", code = "987654", now = now)
        val posted = OtpNotificationManager.reconcileAndSyncIncoming(
            context, { listOf(oldest, fresh) }, "self-android", { true }, now
        )
        assertEquals(listOf(fresh.id), posted.map { it.id })
        assertEquals(JSONArray(ids.drop(1) + fresh.id).toString(), prefs.getString("announcedOtpItemIds", null))
    }

    @Test
    fun badAnnouncementPreferencesDoNotBlockIncomingCodes() {
        val prefs = UniSyncPrefs.prefs(context)
        prefs.edit().putInt("announcedOtpItemIds", 42).commit()
        val now = System.currentTimeMillis()
        val fresh = otpPaste(id = "fresh", code = "987654", now = now)
        val posted = OtpNotificationManager.reconcileAndSyncIncoming(
            context, { listOf(fresh) }, "self-android", { true }, now
        )
        assertEquals(listOf(fresh.id), posted.map { it.id })
        assertEquals("""["fresh"]""", prefs.getString("announcedOtpItemIds", null))
    }

    @Test
    fun legacyAnnouncementSetStillPreventsReplay() {
        val prefs = UniSyncPrefs.prefs(context)
        prefs.edit().putStringSet("announcedOtpItemIds", setOf("seen")).commit()
        val now = System.currentTimeMillis()
        val seen = otpPaste(id = "seen", code = "123456", now = now)
        val posted = OtpNotificationManager.reconcileAndSyncIncoming(
            context, { listOf(seen) }, "self-android", { true }, now
        )
        assertTrue(posted.isEmpty())
    }

    @Test
    fun otpArrivalAdvancesStateVersionAndReconcilesFromActiveListEvenAfterHeavyBurst() {
        val now = System.currentTimeMillis()
        val otp = otpPaste(id = "otp-burst-survivor", code = "739201", now = now)
        val versionBefore = UniSyncBridge.stateVersion.value

        // Even if remotePastes receives 300 subsequent items with no live collector, dispatching
        // an OTP bumps stateVersion and listActiveOtps reconciliation guarantees delivery.
        assertTrue(UniSyncBridge.dispatchRemotePaste(otp))
        assertTrue(UniSyncBridge.stateVersion.value > versionBefore)
        for (i in 1..300) {
            assertTrue(UniSyncBridge.dispatchRemotePaste(textPaste(i, now)))
        }

        val localOtp = otpPaste(id = "otp-local", code = "111222", originDeviceId = "self-android", now = now)
        val hiddenOtp = otpPaste(id = "otp-hidden", code = "333444", originDeviceId = "peer-mac", now = now)

        assertTrue(
            OtpNotificationManager.reconcileAndSyncIncoming(
                context = context,
                activeOtps = { listOf(otp, localOtp) },
                localDeviceId = null,
                isVisible = { true },
                nowMs = now
            ).isEmpty()
        )
        assertTrue(notificationManager.activeNotifications.isEmpty())

        val posted = OtpNotificationManager.reconcileAndSyncIncoming(
            context = context,
            activeOtps = { listOf(otp, localOtp, hiddenOtp) },
            localDeviceId = "self-android",
            isVisible = { it != hiddenOtp.id },
            nowMs = now
        )
        assertEquals(listOf(otp.id), posted.map { it.id })
        assertNotNull(
            notificationManager.activeNotifications.firstOrNull { it.tag == otp.id }
        )

        // Subsequent stateVersion reconciliation must NOT double-post an already announced OTP
        val secondPass = OtpNotificationManager.reconcileAndSyncIncoming(
            context = context,
            activeOtps = { listOf(otp) },
            localDeviceId = "self-android",
            isVisible = { true },
            nowMs = now
        )
        assertTrue(secondPass.isEmpty())

        // Once the OTP is consumed/expired/removed from listActiveOtps(), reconciliation cancels it
        OtpNotificationManager.reconcileAndSyncIncoming(
            context = context,
            activeOtps = { emptyList() },
            localDeviceId = "self-android",
            isVisible = { true },
            nowMs = now
        )
        assertTrue(notificationManager.activeNotifications.isEmpty())
    }

    @Test
    fun workspaceBumpsStateVersionOnMutatingTeamAndWorkspaceOpsOnly() {
        UniSyncBridge.workspaceInvokerForTesting = { _, _ ->
            JSONObject().put("ok", true).put("data", JSONObject().put("handled", true)).toString()
        }

        val mutatingOps = listOf(
            "teams.create",
            "teams.join",
            "teams.nearby",
            "teams.respond",
            "teams.cancelRequest",
            "teams.rotate",
            "teams.policy",
            "teams.sender",
            "teams.revoke",
            "teams.leave",
            "team.create",
            "team.policy",
            "inbox.respond",
            "inbox.promote",
            "inbox.dismiss",
            "inbox.read",
            "inbox.view",
            "dispatch.send",
            "dispatch.sendMultiTeam",
            "dispatch.undoMultiTeam",
            "dispatch.split_route",
            "dispatch.cancel",
            "dispatch.retry",
            "spaces.switch",
            "share.tag",
            "share.setMetadata",
            "controls.run_gc",
            "controls.set_policy",
            "remote.setGrant",
            "mail.start",
            "mail.stop",
            "shelf.clip.pin",
            "stack.load",
            "stack.ack",
            "backup.restore",
            "workspace.sync",
            "workspace.linkPreviews"
        )
        for (op in mutatingOps) {
            assertTrue("Expected $op to bump stateVersion", UniSyncBridge.shouldBumpStateVersion(op))
            val before = UniSyncBridge.stateVersion.value
            UniSyncBridge.workspace(op, JSONObject())
            assertEquals("workspace($op) must increment stateVersion", before + 1, UniSyncBridge.stateVersion.value)
        }

        val readOnlyOps = listOf(
            "teams.state",
            "teams.list",
            "teams.invite",
            "team.state",
            "team.list",
            "team.invite",
            "inbox.list",
            "inbox.history",
            "inbox.inspectOffer",
            "inbox.copy",
            "dispatch.clips",
            "dispatch.screen",
            "dispatch.receipts",
            "dispatch.history",
            "dispatch.multiTeamResult",
            "spaces.state",
            "spaces.item",
            "share.delivery",
            "controls.status",
            "controls.preview_clear_unpinned_local",
            "remote.listHosts",
            "remote.listGrants",
            "remote.fetchHost",
            "mail.state",
            "mail.test",
            "mail.resume",
            "shelf.state",
            "shelf.query",
            "stack.state",
            "stack.peek",
            "stack.validate",
            "stack.prune",
            "backup.status",
            "backup.prepare",
            "workspace.summary",
            "workspace.visible"
        )
        for (op in readOnlyOps) {
            assertFalse("Expected read-only $op NOT to bump stateVersion", UniSyncBridge.shouldBumpStateVersion(op))
            val before = UniSyncBridge.stateVersion.value
            UniSyncBridge.workspace(op, JSONObject())
            assertEquals("Read-only workspace($op) must NOT increment stateVersion", before, UniSyncBridge.stateVersion.value)
        }
    }
}
