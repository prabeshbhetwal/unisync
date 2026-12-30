package org.unisync.android.clipboard

import android.app.KeyguardManager
import android.content.ClipData
import android.content.ClipboardManager
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.pm.ActivityInfo
import android.net.Uri
import android.os.Looper
import android.os.PersistableBundle
import android.provider.Settings
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Before
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowToast
import org.robolectric.util.ReflectionHelpers
import org.unisync.android.ime.UniSyncImeService
import org.unisync.android.nativebridge.PasteItem
import org.unisync.android.service.UniSyncForegroundService
import org.unisync.android.service.quickTileCaptureIntent
import org.unisync.android.ui.ClipboardGrabActivity
import org.unisync.android.ui.MainActivity
import org.unisync.android.ui.state.promotePasteItemInList
import org.unisync.android.ui.theme.UniSyncPrefs
import org.unisync.android.ui.theme.UniSyncPrefsState

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class AutomaticClipboardSyncAndTileTest {
    private val context: Context get() = RuntimeEnvironment.getApplication()
    private val clipboard: ClipboardManager get() = clipboardManager(context)

    @Before
    fun resetLifecycle() = UniSyncForegroundService.resetLifecycleForTesting()

    @After
    fun resetState() {
        UniSyncForegroundService.resetLifecycleForTesting()
        UniSyncForegroundService.profileDirectory(context).deleteRecursively()
        UniSyncPrefs.prefs(context).edit().clear().commit()
    }

    @Test
    fun automaticClipboardSyncDefaultsOnAndPreservesExistingOpenCapturePreference() {
        assertTrue(UniSyncPrefs.automaticClipboardSync(context))
        assertTrue(UniSyncPrefs.autoCaptureOnOpen(context))
        assertTrue(
            canAutoCaptureOnFocus(
                UniSyncPrefs.automaticClipboardSync(context),
                UniSyncPrefs.autoCaptureOnOpen(context)
            )
        )

        // Simulate an upgraded device that had already opted out of open-capture before this release.
        UniSyncPrefs.prefs(context).edit()
            .remove(UniSyncPrefs.KEY_AUTOMATIC_CLIPBOARD_SYNC)
            .putBoolean(UniSyncPrefs.KEY_AUTO_CAPTURE_ON_OPEN, false)
            .commit()

        val upgraded = UniSyncPrefsState(context)
        assertTrue(upgraded.automaticClipboardSync)
        assertFalse(upgraded.autoCaptureOnOpen)
        assertFalse(canAutoCaptureOnFocus(upgraded.automaticClipboardSync, upgraded.autoCaptureOnOpen))

        // Toggling per-device automatic sync off and back on must not clobber the stored open-capture opt-out.
        upgraded.updateAutomaticClipboardSync(false)
        assertFalse(UniSyncPrefs.automaticClipboardSync(context))
        assertFalse(UniSyncPrefs.autoCaptureOnOpen(context))

        val reloadedOff = UniSyncPrefsState(context)
        assertFalse(reloadedOff.automaticClipboardSync)
        assertFalse(reloadedOff.autoCaptureOnOpen)

        reloadedOff.updateAutomaticClipboardSync(true)
        assertTrue(UniSyncPrefs.automaticClipboardSync(context))
        assertFalse(UniSyncPrefs.autoCaptureOnOpen(context))
        assertFalse(canAutoCaptureOnFocus(reloadedOff.automaticClipboardSync, reloadedOff.autoCaptureOnOpen))
    }

    @Test
    fun offGatesAllAutomaticCapturePathsWhileKeepingExplicitCapture() {
        assertFalse(canAutoCaptureOnFocus(automaticSync = false, autoCaptureOnOpen = true))
        assertFalse(canAutoCaptureOnFocus(automaticSync = false, autoCaptureOnOpen = false))
        assertFalse(canAutoCaptureOnFocus(automaticSync = true, autoCaptureOnOpen = false))
        assertTrue(canAutoCaptureOnFocus(automaticSync = true, autoCaptureOnOpen = true))

        assertFalse(canAutoCaptureFromDefaultIme(automaticSync = false, explicit = false))
        assertTrue(canAutoCaptureFromDefaultIme(automaticSync = false, explicit = true))
        assertTrue(canAutoCaptureFromDefaultIme(automaticSync = true, explicit = false))
        assertTrue(canAutoCaptureFromDefaultIme(automaticSync = true, explicit = true))
    }

    @Test
    fun serviceRequiresSelectedUniSyncKeyboardUnlockedDeviceAndAutomaticSync() {
        val keyguard = shadowOf(context.getSystemService(KeyguardManager::class.java))
        keyguard.setIsDeviceLocked(false)
        fun selectKeyboard(component: String) {
            Settings.Secure.putString(context.contentResolver, Settings.Secure.DEFAULT_INPUT_METHOD, component)
        }
        selectKeyboard("other.example/.Keyboard")
        assertFalse(canAutoCaptureInService(context))
        selectKeyboard(ComponentName(context, UniSyncImeService::class.java).flattenToShortString())
        assertTrue(canAutoCaptureInService(context))
        UniSyncPrefs.setAutomaticClipboardSync(context, false)
        assertFalse(canAutoCaptureInService(context))
        UniSyncPrefs.setAutomaticClipboardSync(context, true)
        keyguard.setIsDeviceLocked(true)
        assertFalse(canAutoCaptureInService(context))
        keyguard.setIsDeviceLocked(false)
        selectKeyboard("other.example/.Keyboard")
        assertFalse(canAutoCaptureInService(context))
    }

    @Test
    fun runningServiceObservesGalleryCopyWithDefaultKeyboardUnbound() {
        UniSyncForegroundService.profileDirectory(context).mkdirs()
        ClipboardCapture.resetCacheForTesting()
        // Simulate a zero-timestamp device so we can observe a read without starting JNI.
        val zeroTimestamp = ClipboardManager.OnPrimaryClipChangedListener {
            ReflectionHelpers.callInstanceMethod<Void>(
                clipboard.primaryClipDescription,
                "setTimestamp",
                ReflectionHelpers.ClassParameter.from(Long::class.javaPrimitiveType, 0L)
            )
        }
        clipboard.addPrimaryClipChangedListener(zeroTimestamp)
        val service = Robolectric.buildService(UniSyncForegroundService::class.java).create()
        try {
            assertTrue(UniSyncForegroundService.observingClipboard)
            val image = ClipData.newRawUri("Gallery", Uri.parse("content://fixtures/unbound"))
            clipboard.setPrimaryClip(image)
            assertTrue(UniSyncPrefs.lastObservedZeroTsHash(context).isEmpty())

            Settings.Secure.putString(
                context.contentResolver, Settings.Secure.DEFAULT_INPUT_METHOD,
                ComponentName(context, UniSyncImeService::class.java).flattenToString()
            )
            clipboard.setPrimaryClip(image)
            assertEquals(computeClipHash(image), UniSyncPrefs.lastObservedZeroTsHash(context))

            UniSyncPrefs.setAutomaticClipboardSync(context, false)
            clipboard.setPrimaryClip(ClipData.newRawUri("Gallery", Uri.parse("content://fixtures/disabled")))
            assertEquals(computeClipHash(image), UniSyncPrefs.lastObservedZeroTsHash(context))
        } finally {
            service.destroy()
            clipboard.removePrimaryClipChangedListener(zeroTimestamp)
            ClipboardCapture.resetCacheForTesting()
        }
        assertFalse(UniSyncForegroundService.observingClipboard)
    }

    @Test
    @Config(sdk = [28])
    fun legacyClipboardStillWorksWithoutSelectingTheKeyboard() {
        assertTrue(canAutoCaptureInService(context))
        UniSyncPrefs.setAutomaticClipboardSync(context, false)
        assertFalse(canAutoCaptureInService(context))
    }

    @Test
    fun remotePasteArrivingWhileOffIsIgnoredAndDoesNotApplyAfterReenabling() = runBlocking {
        setLocalClipboard("Local text", revision = 10)
        val queue = IncomingPasteQueue()

        val whileOff = queue.onRemotePaste(
            item = textItem("id-while-off", "Remote while off", createdMs = 20),
            nowMs = 20,
            automaticSyncEnabled = false,
            accessVersion = 1L
        )
        assertNull(whileOff)
        assertNull(queue.pending.value)

        queue.onAutomaticSyncChanged(true)
        assertNull(queue.pending.value)
        assertEquals("Local text", clipboard.primaryClip?.getItemAt(0)?.text)

        val whileOn = requireNotNull(
            queue.onRemotePaste(
                item = textItem("id-after-on", "Remote after re-enable", createdMs = 30),
                nowMs = 30,
                automaticSyncEnabled = true,
                accessVersion = 1L
            )
        )
        val applied = queue.processPending(
            entry = whileOn,
            currentAccessVersion = 1L,
            automaticSyncEnabled = { true },
            allowsTextPaste = { true },
            canInspectClipboard = { true },
            apply = { item, revision, allowEmpty -> context.applyIncomingClipboard(item, revision, allowEmpty) }
        )
        assertTrue(applied)
        assertNull(queue.pending.value)
        assertEquals("Remote after re-enable", clipboard.primaryClip?.getItemAt(0)?.text)
    }

    @Test
    fun queuedRemotePasteIsDroppedWhenAutomaticSyncTurnsOffBeforeOrDuringInspection() = runBlocking {
        setLocalClipboard("Keep local", revision = 10)
        val queue = IncomingPasteQueue()

        // Case A: queued while backgrounded & ON, then automatic sync is turned OFF before focus returns.
        val deferred = requireNotNull(
            queue.onRemotePaste(
                item = textItem("id-queued", "Queued remote", createdMs = 20),
                nowMs = 20,
                automaticSyncEnabled = true,
                accessVersion = null
            )
        )
        assertEquals(deferred, queue.pending.value)

        queue.onAutomaticSyncChanged(false)
        assertNull(queue.pending.value)
        queue.onAutomaticSyncChanged(true)
        assertNull(queue.pending.value)
        assertEquals("Keep local", clipboard.primaryClip?.getItemAt(0)?.text)

        // Case B: automatic sync flips OFF while the async download policy check is running.
        val inFlight = requireNotNull(
            queue.onRemotePaste(
                item = textItem("id-inflight", "In-flight remote", createdMs = 30),
                nowMs = 30,
                automaticSyncEnabled = true,
                accessVersion = 2L
            )
        )
        var autoSync = true
        var applyCalls = 0
        val processed = queue.processPending(
            entry = inFlight,
            currentAccessVersion = 2L,
            automaticSyncEnabled = { autoSync },
            allowsTextPaste = {
                autoSync = false
                true
            },
            canInspectClipboard = { true },
            apply = { _, _, _ -> applyCalls++ }
        )
        assertFalse(processed)
        assertEquals(0, applyCalls)
        assertNull(queue.pending.value)
        assertEquals("Keep local", clipboard.primaryClip?.getItemAt(0)?.text)
    }

    @Test
    fun newerLocalCopyStillWinsOverDeferredRemotePasteWhenAutomaticSyncIsOn() = runBlocking {
        val queue = IncomingPasteQueue()
        val deferred = requireNotNull(
            queue.onRemotePaste(
                item = textItem("id-older-remote", "Older remote", createdMs = 50),
                nowMs = 50,
                automaticSyncEnabled = true,
                accessVersion = null
            )
        )

        // Focus is unavailable initially; pending remains queued.
        assertFalse(
            queue.processPending(
                entry = deferred,
                currentAccessVersion = 1L,
                automaticSyncEnabled = { true },
                allowsTextPaste = { true },
                canInspectClipboard = { false },
                apply = { item, revision, allowEmpty -> context.applyIncomingClipboard(item, revision, allowEmpty) }
            )
        )
        assertEquals(deferred, queue.pending.value)

        // User copies newer local text before returning to UniSync.
        setLocalClipboard("Newer local text", revision = 80)
        assertTrue(
            queue.processPending(
                entry = deferred,
                currentAccessVersion = 2L,
                automaticSyncEnabled = { true },
                allowsTextPaste = { true },
                canInspectClipboard = { true },
                apply = { item, revision, allowEmpty -> context.applyIncomingClipboard(item, revision, allowEmpty) }
            )
        )
        assertNull(queue.pending.value)
        assertEquals("Newer local text", clipboard.primaryClip?.getItemAt(0)?.text)
    }

    @Test
    fun downloadPolicyOffStillBlocksAutomaticPasteWhenAutomaticSyncIsOn() = runBlocking {
        setLocalClipboard("Keep local", revision = 10)
        val queue = IncomingPasteQueue()
        val entry = requireNotNull(
            queue.onRemotePaste(
                item = textItem("id-policy-off", "Blocked by download policy", createdMs = 30),
                nowMs = 30,
                automaticSyncEnabled = true,
                accessVersion = 1L
            )
        )
        var applyCalls = 0
        val applied = queue.processPending(
            entry = entry,
            currentAccessVersion = 1L,
            automaticSyncEnabled = { true },
            allowsTextPaste = { false },
            canInspectClipboard = { true },
            apply = { _, _, _ -> applyCalls++ }
        )
        assertFalse(applied)
        assertEquals(0, applyCalls)
        assertNull(queue.pending.value)
        assertEquals("Keep local", clipboard.primaryClip?.getItemAt(0)?.text)
    }

    @Test
    fun clipboardGrabActivityManifestAndTileIntentUseIsolatedTransientTask() {
        val info = context.packageManager.getActivityInfo(
            ComponentName(context, ClipboardGrabActivity::class.java),
            0
        )
        assertFalse(info.exported)
        assertNotEquals(context.packageName, info.taskAffinity)
        assertTrue(info.taskAffinity.isNullOrEmpty())
        assertEquals(ActivityInfo.LAUNCH_SINGLE_INSTANCE, info.launchMode)
        assertTrue(info.flags and ActivityInfo.FLAG_EXCLUDE_FROM_RECENTS != 0)
        assertTrue(info.flags and ActivityInfo.FLAG_NO_HISTORY != 0)

        val tileIntent = quickTileCaptureIntent(context)
        assertEquals(ClipboardGrabActivity::class.java.name, tileIntent.component?.className)
        assertTrue(tileIntent.flags and Intent.FLAG_ACTIVITY_NEW_TASK != 0)
        assertTrue(tileIntent.flags and Intent.FLAG_ACTIVITY_CLEAR_TASK != 0)
        assertTrue(tileIntent.flags and Intent.FLAG_ACTIVITY_EXCLUDE_FROM_RECENTS != 0)
        assertTrue(tileIntent.flags and Intent.FLAG_ACTIVITY_NO_ANIMATION != 0)
    }

    @Test
    fun tileCaptureOnSetUpDeviceFinishesWithoutStartingMainActivityOnSkippedClip() {
        assertTrue(UniSyncForegroundService.profileDirectory(context).mkdirs())
        UniSyncPrefs.setAutomaticClipboardSync(context, false)

        // Sensitive clip is immediately skipped without touching MainActivity.
        clipboard.setPrimaryClip(ClipData.newPlainText("Fixture app", "Sensitive clip").apply {
            description.extras = PersistableBundle().apply { putBoolean(SENSITIVE_EXTRA, true) }
        })
        val controller = Robolectric.buildActivity(ClipboardGrabActivity::class.java)
            .create().start().resume().visible()
        assertFalse(controller.get().isFinishing)
        assertNull(shadowOf(RuntimeEnvironment.getApplication()).nextStartedActivity)

        controller.windowFocusChanged(true)
        shadowOf(Looper.getMainLooper()).idle()

        assertNull(shadowOf(RuntimeEnvironment.getApplication()).nextStartedActivity)
        assertTrue(controller.get().isFinishing)
        assertEquals(CaptureResult.SKIPPED.message, ShadowToast.getTextOfLatestToast())
    }

    @Test
    fun tileCaptureLeavesExplicitlyStoppedSyncOff() {
        assertTrue(UniSyncForegroundService.profileDirectory(context).mkdirs())
        UniSyncForegroundService.stop(context)

        val controller = Robolectric.buildActivity(ClipboardGrabActivity::class.java).create()

        assertTrue(controller.get().isFinishing)
        assertTrue(UniSyncForegroundService.isStoppedByUser(context))
        assertNull(shadowOf(RuntimeEnvironment.getApplication()).nextStartedActivity)
        assertEquals(CaptureResult.SYNC_OFF.message, ShadowToast.getTextOfLatestToast())
    }

    @Test
    fun tileCaptureOpensMainActivityInOwnTaskOnlyWhenProfileNotSetUp() {
        UniSyncForegroundService.profileDirectory(context).deleteRecursively()

        val controller = Robolectric.buildActivity(ClipboardGrabActivity::class.java).create()
        val launched = shadowOf(RuntimeEnvironment.getApplication()).nextStartedActivity

        assertNotNull(launched)
        assertEquals(MainActivity::class.java.name, launched.component?.className)
        assertTrue(launched.flags and Intent.FLAG_ACTIVITY_NEW_TASK != 0)
        assertTrue(launched.flags and Intent.FLAG_ACTIVITY_CLEAR_TOP != 0)
        assertTrue(controller.get().isFinishing)
    }

    @Test
    fun twoRemoteCopiesInOneMillisecondKeepTheLaterLogicalRevision() {
        val queue = IncomingPasteQueue()
        setLocalClipboard("Previous text", 10)
        val first = textItem("a", "First", createdMs = 20)
        val later = textItem("b", "Second", createdMs = 20).copy(updatedLogical = 1, copiedLogical = 1)
        for (item in listOf(first, later)) {
            val entry = requireNotNull(queue.onRemotePaste(item, 30, true, 1L))
            context.applyIncomingClipboard(item, entry.revision, true)
        }
        assertEquals("Second", clipboard.primaryClip?.getItemAt(0)?.text)
        assertNull(queue.onRemotePaste(first, 30, true, 1L))
        assertNull(queue.onRemotePaste(later, 30, true, 1L))
        assertNull(queue.onRemotePaste(later.copy(updatedLogical = 2), 30, true, 1L))
        assertNotNull(queue.onRemotePaste(later.copy(updatedLogical = 2, copiedLogical = 2), 30, true, 1L))
    }

    @Test
    fun samsungStrippedMarkerDoesNotRecaptureAnAppWriteOrSuppressAnotherApp() {
        val text = "Synthetic copied text"
        context.writeTextClip("UniSync", text)
        clipboard.setPrimaryClip(ClipData.newPlainText("UniSync", text))
        assertEquals(CaptureResult.SKIPPED, ClipboardCapture.read(context).second)
        clipboard.setPrimaryClip(ClipData.newPlainText("Notes", text))
        assertEquals(text, ClipboardCapture.read(context).first?.text?.single()?.text)
    }

    @Test
    fun incomingPasteQueueAcceptsPromotedOlderRemoteClipAndRepeatedRecopies() {
        val queue = IncomingPasteQueue()

        // Newer clip B arrives first (revision 30).
        val first = requireNotNull(
            queue.onRemotePaste(
                item = textItem("id-b", "Today clip", createdMs = 30, updatedMs = 30),
                nowMs = 40,
                automaticSyncEnabled = true,
                accessVersion = 1L
            )
        )
        assertEquals(30L, first.revision)

        // A metadata change on the old clip must not displace a newer pending paste.
        val older = textItem("id-a", "Yesterday clip", createdMs = 10, updatedMs = 50)
        assertNull(queue.onRemotePaste(older, 55, true, 1L))
        assertEquals(first, queue.pending.value)

        // Re-copy on the Mac advances the copy timestamp.
        val promoted = requireNotNull(
            queue.onRemotePaste(
                item = older.copy(copiedMs = 50),
                nowMs = 55,
                automaticSyncEnabled = true,
                accessVersion = 1L
            )
        )
        assertEquals("id-a", promoted.item.id)
        assertEquals(50L, promoted.revision)

        // Duplicate delivery of the exact same revision is ignored.
        val duplicate = queue.onRemotePaste(
            item = older.copy(copiedMs = 50),
            nowMs = 56,
            automaticSyncEnabled = true,
            accessVersion = 1L
        )
        assertNull(duplicate)

        // A second genuine copy is accepted.
        val promotedAgain = requireNotNull(
            queue.onRemotePaste(
                item = older.copy(updatedMs = 60, copiedMs = 60),
                nowMs = 65,
                automaticSyncEnabled = true,
                accessVersion = 1L
            )
        )
        assertEquals("id-a", promotedAgain.item.id)
        assertEquals(60L, promotedAgain.revision)
    }

    @Test
    fun promotePasteItemInListReordersWithoutDuplicationAndRespectsPins() {
        val pinnedOld = textItem("p-old", "Pinned old", createdMs = 100, updatedMs = 100).copy(isPinned = true)
        val pinnedNew = textItem("p-new", "Pinned new", createdMs = 200, updatedMs = 200).copy(isPinned = true)
        val today = textItem("today", "Today", createdMs = 300, updatedMs = 300)
        val yesterday = textItem("yesterday", "Yesterday", createdMs = 50, updatedMs = 50)

        val restored = yesterday.copy(updatedMs = 400)
        assertEquals(listOf("today", "yesterday"),
            promotePasteItemInList(listOf(today, yesterday), restored).map { it.id })
        val bumpedYesterday = yesterday.copy(updatedMs = 400, copiedMs = 400)
        val afterUnpinned = promotePasteItemInList(
            listOf(pinnedNew, pinnedOld, today, yesterday),
            bumpedYesterday
        )
        assertEquals(listOf("p-new", "p-old", "yesterday", "today"), afterUnpinned.map { it.id })

        val bumpedPinned = pinnedOld.copy(updatedMs = 500, copiedMs = 500)
        val afterPinned = promotePasteItemInList(afterUnpinned, bumpedPinned)
        assertEquals(listOf("p-old", "p-new", "yesterday", "today"), afterPinned.map { it.id })
    }

    private fun setLocalClipboard(text: String, revision: Long) {
        clipboard.setPrimaryClip(ClipData.newPlainText("Other app", text))
        ReflectionHelpers.callInstanceMethod<Void>(
            clipboard.primaryClipDescription,
            "setTimestamp",
            ReflectionHelpers.ClassParameter.from(Long::class.javaPrimitiveType, revision)
        )
    }

    private fun textItem(
        id: String,
        text: String,
        createdMs: Long,
        updatedMs: Long = createdMs
    ) = PasteItem(
        id = id,
        originDeviceId = "peer-1",
        originDeviceName = "Synthetic Mac",
        updatedMs = updatedMs,
        primaryType = "Text",
        previewText = text,
        sourceAppName = null,
        isCodeSnippet = false,
        codeLanguage = null,
        isPinned = false,
        tags = emptyList(),
        totalSizeBytes = text.length.toLong(),
        fileName = null,
        blobCached = true,
        createdMs = createdMs
    )
}
