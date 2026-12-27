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
import org.unisync.android.testClip
import org.unisync.android.ui.theme.UniSyncPrefs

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
