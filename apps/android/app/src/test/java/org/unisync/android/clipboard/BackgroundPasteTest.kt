package org.unisync.android.clipboard

import android.app.KeyguardManager
import android.app.NotificationManager
import android.content.ClipData
import android.content.Context
import android.content.ContextWrapper
import kotlinx.coroutines.runBlocking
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
import org.robolectric.shadows.ShadowSystemClock
import org.robolectric.util.ReflectionHelpers
import org.unisync.android.testClip
import org.unisync.android.ui.theme.UniSyncPrefs
import java.time.Duration

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class BackgroundPasteTest {
    private val context: Context get() = RuntimeEnvironment.getApplication()
    private val clipText get() = clipboardManager(context).primaryClip?.getItemAt(0)?.text?.toString()
    private val alerts get() = shadowOf(context.getSystemService(NotificationManager::class.java))
    private val now = System.currentTimeMillis()

    @Before
    fun setUp() {
        LastLocalCopy.resetForTesting()
        shadowOf(context.getSystemService(KeyguardManager::class.java)).setIsDeviceLocked(false)
        clipboardManager(context).setPrimaryClip(ClipData.newPlainText("old", "Old text"))
    }

    @After
    fun tearDown() {
        LastLocalCopy.resetForTesting()
        UniSyncPrefs.prefs(context).edit().clear().commit()
    }

    @Test
    fun liveClipIsWrittenWithoutClipboardFocus() {
        assertTrue(arrive("From the computer", copiedMs = now - 1_000))
        assertEquals("From the computer", clipText)
    }

    @Test
    fun newerLocalCopyIsKept() {
        LastLocalCopy.note(now - 500)
        assertTrue(arrive("From the computer", copiedMs = now - 1_000))
        assertEquals("Old text", clipText)
    }

    @Test
    fun oldClipWaitsUntilTheClipboardCanBeRead() {
        assertFalse(arrive("Copied long ago", copiedMs = now - BACKGROUND_PASTE_MAX_AGE_MS - 1))
        assertEquals("Old text", clipText)
    }

    @Test
    fun retryAfterDeepSleepWaitsForInspectionAndKeepsNewerLocalText() {
        val keyguard = shadowOf(context.getSystemService(KeyguardManager::class.java))
        keyguard.setIsDeviceLocked(true)
        val queue = IncomingPasteQueue()
        val entry = queue.onRemotePaste(testClip("From the computer", now - 1_000), now, true, null)!!
        assertFalse(process(queue, entry))

        ShadowSystemClock.simulateDeepSleep(Duration.ofMinutes(10))
        keyguard.setIsDeviceLocked(false)
        clipboardManager(context).setPrimaryClip(ClipData.newPlainText("local", "Newer local text"))
        // Robolectric stamps clips with uptime, while Android reports wall-clock milliseconds.
        ReflectionHelpers.callInstanceMethod<Void>(
            clipboardManager(context).primaryClipDescription, "setTimestamp",
            ReflectionHelpers.ClassParameter.from(Long::class.javaPrimitiveType, now + 600_000)
        )
        assertFalse(process(queue, entry))
        assertEquals("Newer local text", clipText)
        assertEquals(entry, queue.pending.value)

        runBlocking {
            assertTrue(queue.processPending(
                entry, currentAccessVersion = 2L,
                automaticSyncEnabled = { true },
                allowsTextPaste = { true },
                canInspectClipboard = { true },
                apply = { item, revision, allowEmpty -> context.applyIncomingClipboard(item, revision, allowEmpty) }
            ))
        }
        assertNull(queue.pending.value)
        assertEquals("Newer local text", clipText)
    }

    @Test
    fun supersededStaleCopyClearsWithoutAnAlert() {
        val queue = IncomingPasteQueue()
        val entry = queue.onRemotePaste(testClip("From PC", now - 1_000), now, true, null)!!
        context.writeTextClip("Copied", "Already copied")
        ShadowSystemClock.simulateDeepSleep(Duration.ofMinutes(6))
        assertTrue(process(queue, entry))
        assertNull(queue.pending.value)
        assertEquals("Already copied", clipText)
        assertEquals(0, alerts.size())
    }

    @Test
    fun staleAlertIsDismissedWhenInspectedOrHidden() = runBlocking {
        for (visible in listOf(true, false)) {
            val queue = IncomingPasteQueue()
            val entry = queue.onRemotePaste(testClip("Old", now - 400_000), now, true, null)!!
            assertFalse(process(queue, entry))
            assertEquals(1, alerts.size())
            var applied = false
            queue.processPending(entry, 2L, { true }, { visible }, { true }) { _, _, _ -> applied = true }
            assertEquals(visible, applied)
            assertNull(queue.pending.value)
            assertEquals(0, alerts.size())
        }
    }

    @Test
    fun replacingOrDisablingSyncClearsThePendingAlert() {
        val queue = IncomingPasteQueue()
        val entry = queue.onRemotePaste(testClip("One", now - 500_000), now, true, null)!!
        assertFalse(process(queue, entry))
        val next = queue.onRemotePaste(testClip("Two", now - 400_000), now, true, null)!!
        assertEquals(0, alerts.size())
        assertFalse(process(queue, next))
        queue.clearIfCurrent(entry)
        assertEquals(1, alerts.size())
        queue.onAutomaticSyncChanged(false)
        assertEquals(0, alerts.size())
    }

    @Test
    fun staleOnUnlockIsAnnouncedOnceWithoutWritingOrExposingText() {
        val keyguard = shadowOf(context.getSystemService(KeyguardManager::class.java))
        keyguard.setIsDeviceLocked(true)
        val queue = IncomingPasteQueue()
        val entry = queue.onRemotePaste(testClip("Private words", now - 1_000), now, true, null)!!
        assertFalse(process(queue, entry))
        ShadowSystemClock.simulateDeepSleep(Duration.ofMinutes(6))
        assertFalse(process(queue, entry))
        assertEquals(0, alerts.size())

        keyguard.setIsDeviceLocked(false)
        assertFalse(process(queue, entry))
        assertEquals("Old text", clipText)
        assertEquals(1, alerts.size())
        val alert = alerts.getNotification(IncomingClipNotification.NOTIFICATION_ID)
        assertFalse(alert.extras.toString().contains("Private words"))
        assertTrue(alert.actions.single().isAuthenticationRequired)
        IncomingClipNotification.cancel(context)
        assertFalse(process(queue, entry))
        assertEquals(0, alerts.size())
        assertEquals(entry, queue.pending.value)
    }

    @Test
    fun timeInTransitCountsAgainstTheRemainingBackgroundWindow() {
        val queue = IncomingPasteQueue()
        val entry = queue.onRemotePaste(testClip("Delayed", now - 299_000), now, true, null)!!
        ShadowSystemClock.advanceBy(Duration.ofMillis(1_001))
        assertFalse(process(queue, entry))
        assertEquals("Old text", clipText)
        assertEquals(entry, queue.pending.value)
    }

    @Test
    fun lockedPhoneKeepsTheClipQueuedUntilUnlock() {
        val keyguard = shadowOf(context.getSystemService(KeyguardManager::class.java))
        keyguard.setIsDeviceLocked(true)
        val queue = IncomingPasteQueue()
        val entry = queue.onRemotePaste(testClip("From the computer", now - 1_000), now, true, null)!!
        assertFalse(process(queue, entry))
        assertEquals("Old text", clipText)
        assertNotNull(queue.pending.value)

        keyguard.setIsDeviceLocked(false)
        assertTrue(process(queue, entry))
        assertEquals("From the computer", clipText)
        assertNull(queue.pending.value)
    }

    @Test
    fun turnedOffAnnouncesTheClipWithoutItsTextAndLeavesTheClipboardAlone() {
        UniSyncPrefs.prefs(context).edit().putBoolean(UniSyncPrefs.KEY_PASTE_INCOMING_CLIPS, false).commit()
        assertTrue(arrive("Private words", copiedMs = now - 1_000))
        assertEquals("Old text", clipText)

        val alert = alerts.getNotification(IncomingClipNotification.NOTIFICATION_ID)
        val title = alert.extras.getCharSequence("android.title").toString()
        assertEquals("From Office PC · text", title)
        assertFalse(alert.extras.toString().contains("Private words"))
        assertEquals("Copy", alert.actions.single().title.toString())
        assertTrue(alert.actions.single().isAuthenticationRequired)
    }

    @Test
    fun turnedOffStaysQuietWhileTheAppIsOpen() {
        UniSyncPrefs.prefs(context).edit().putBoolean(UniSyncPrefs.KEY_PASTE_INCOMING_CLIPS, false).commit()
        assertTrue(arrive("Private words", copiedMs = now - 1_000, appInFocus = true))
        assertEquals(0, alerts.size())
    }

    @Test
    fun aRefusedWriteIsAnnouncedAndStaysQueued() {
        val refusing = object : ContextWrapper(context) {
            override fun getSystemService(name: String): Any? =
                if (name == CLIPBOARD_SERVICE) null else super.getSystemService(name)
        }
        val queue = IncomingPasteQueue()
        val entry = queue.onRemotePaste(testClip("From the computer", now - 1_000), now, true, null)!!
        assertFalse(process(queue, entry, from = refusing))
        assertNotNull(queue.pending.value)
        assertEquals(1, alerts.size())

        assertTrue(process(queue, entry))
        assertEquals("From the computer", clipText)
        assertNull(queue.pending.value)
        assertEquals(0, alerts.size())
    }

    private fun arrive(text: String, copiedMs: Long, appInFocus: Boolean = false): Boolean {
        val queue = IncomingPasteQueue()
        return process(queue, queue.onRemotePaste(testClip(text, copiedMs), now, true, null)!!, appInFocus)
    }

    private fun process(
        queue: IncomingPasteQueue,
        entry: PendingRemotePaste,
        appInFocus: Boolean = false,
        from: Context = context
    ) = runBlocking {
        queue.processPending(
            entry = entry,
            currentAccessVersion = 1L,
            automaticSyncEnabled = { true },
            allowsTextPaste = { true },
            canInspectClipboard = { false },
            applyWithoutReading = { from.settleIncomingInBackground(it, it.item, appInFocus) },
            apply = { _, _, _ -> error("The clipboard can't be read in the background") }
        )
    }
}
