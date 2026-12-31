package org.unisync.android.ui

import android.content.ClipDescription
import android.content.Context
import android.os.Looper
import androidx.compose.material3.SnackbarHostState
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.cancel
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.unisync.android.clipboard.clipboardManager
import org.unisync.android.nativebridge.OtpInfo
import org.unisync.android.nativebridge.PasteItem
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.testClip
import org.unisync.android.ui.state.ClipActions
import org.unisync.android.ui.theme.UniSyncPrefsState

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class SensitiveCopyTest {
    private val context: Context get() = RuntimeEnvironment.getApplication()
    private val scope = CoroutineScope(Job() + Dispatchers.Main)
    private val actions by lazy {
        ClipActions(context, scope, SnackbarHostState(), UniSyncPrefsState(context), { true }) { _, _ -> }
    }
    private val code = testClip("Your code is 123 456").copy(otpInfo = OtpInfo("123 456", "123456"))

    @After
    fun tearDown() {
        scope.cancel()
        UniSyncBridge.resetTestingHooks()
    }

    @Test
    fun ordinaryCopyMarksTheCodeUsedWithoutRequestingDeletion() {
        val used = java.util.concurrent.CountDownLatch(1)
        UniSyncBridge.workspaceInvokerForTesting = { operation, args ->
            if (operation == "shelf.clip.action" && JSONObject(args).getString("action") == "mark_otp_used") used.countDown()
            """{"ok":true,"data":{"visible":true}}"""
        }
        actions.copy(code.copy(expiresAtMs = System.currentTimeMillis() + 60_000))
        val deadline = System.nanoTime() + 5_000_000_000L
        while (used.count > 0 && System.nanoTime() < deadline) {
            shadowOf(Looper.getMainLooper()).idle()
            Thread.sleep(5)
        }
        assertEquals(0L, used.count)
        assertTrue(clipboardManager(context).primaryClip!!.description.extras?.getBoolean(ClipDescription.EXTRA_IS_SENSITIVE) == true)
    }

    @Test
    fun everyWayOfCopyingACodeHidesItFromClipboardPreviews() {
        listOf<(PasteItem) -> Unit>(
            actions::copy,
            actions::copyAsPlainText,
            { actions.copyValue("123456", it) }
        ).forEach { copy ->
            copied { copy(code) }.let {
                assertEquals("123456", it.first)
                assertTrue(it.second)
            }
        }
        assertFalse(copied { actions.copy(testClip("Plain words")) }.second)
    }

    private fun copied(copy: () -> Unit): Pair<String, Boolean> {
        UniSyncBridge.workspaceInvokerForTesting = { _, _ -> """{"ok":true,"data":{"visible":true}}""" }
        clipboardManager(context).clearPrimaryClip()
        copy()
        val deadline = System.currentTimeMillis() + 5_000
        while (clipboardManager(context).primaryClip == null && System.currentTimeMillis() < deadline) {
            shadowOf(Looper.getMainLooper()).idle()
            Thread.sleep(5)
        }
        val clip = checkNotNull(clipboardManager(context).primaryClip)
        return clip.getItemAt(0).text.toString() to
            (clip.description.extras?.getBoolean(ClipDescription.EXTRA_IS_SENSITIVE) == true)
    }
}
