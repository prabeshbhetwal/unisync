package org.unisync.android.ime

import android.app.KeyguardManager
import android.content.Context
import android.text.InputType
import android.view.View
import android.view.ViewGroup
import android.view.inputmethod.EditorInfo
import android.widget.TextView
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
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
import org.unisync.android.nativebridge.ItemText
import org.unisync.android.nativebridge.DeliveryReceiptState
import org.unisync.android.nativebridge.OtpInfo
import org.unisync.android.service.UniSyncForegroundService
import org.unisync.android.testClip
import org.unisync.android.ui.state.loadWholeText
import org.unisync.android.ui.theme.UniSyncPrefs

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class ImeClipAccessTest {
    private val context: Context get() = RuntimeEnvironment.getApplication()
    private val keyguard get() = shadowOf(context.getSystemService(KeyguardManager::class.java))

    @Before
    fun setUp() {
        UniSyncForegroundService.resetLifecycleForTesting()
        assertTrue(UniSyncForegroundService.profileDirectory(context).mkdirs())
    }

    @After
    fun tearDown() {
        UniSyncForegroundService.resetLifecycleForTesting()
        UniSyncForegroundService.profileDirectory(context).deleteRecursively()
        UniSyncPrefs.prefs(context).edit().clear().commit()
    }

    @Test
    fun lockedPhoneShowsOnlyTheNoticeAndTheKeyboardSwitch() {
        listOf(true to false, false to true).forEach { (deviceLocked, keyguardShowing) ->
            keyguard.setIsDeviceLocked(deviceLocked)
            keyguard.setKeyguardLocked(keyguardShowing)
            val shown = visibleText()
            assertTrue(shown.toString(), "Unlock to see clips" in shown)
            assertTrue(shown.any { it.startsWith("Return to previous keyboard") })
            assertFalse("Capture" in shown)
            assertFalse("Recent" in shown)
        }
    }

    @Test
    fun stoppedSyncOffersStartInsteadOfABlankPanel() {
        keyguard.setIsDeviceLocked(false)
        keyguard.setKeyguardLocked(false)
        UniSyncForegroundService.stop(context)
        val shown = visibleText()
        assertTrue(shown.toString(), "Sync is off" in shown && "Start" in shown)
    }

    @Test
    fun passwordFieldsAreRecognised() {
        fun field(type: Int) = EditorInfo().apply { inputType = type }.isPasswordField()
        assertTrue(field(InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_PASSWORD))
        assertTrue(field(InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD))
        assertTrue(field(InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_WEB_PASSWORD))
        assertTrue(field(InputType.TYPE_CLASS_NUMBER or InputType.TYPE_NUMBER_VARIATION_PASSWORD))
        assertFalse(field(InputType.TYPE_CLASS_TEXT))
        assertFalse(field(InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_EMAIL_ADDRESS))
        assertFalse(field(InputType.TYPE_CLASS_NUMBER))
    }

    @Test
    fun aClipOnlyGoesIntoTheUnlockedFieldItWasShownFor() {
        keyguard.setIsDeviceLocked(false)
        keyguard.setKeyguardLocked(false)
        val field = EditorInfo().apply { inputType = InputType.TYPE_CLASS_TEXT }
        val next = EditorInfo().apply { inputType = InputType.TYPE_CLASS_TEXT }
        val password = EditorInfo().apply {
            inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_PASSWORD
        }
        assertTrue(canInsertClip(context, field, field))
        assertFalse(canInsertClip(context, field, next))
        assertFalse(canInsertClip(context, field, password))
        assertFalse(canInsertClip(context, password, password))
        assertFalse(canInsertClip(context, null, null))

        keyguard.setKeyguardLocked(true)
        assertFalse(canInsertClip(context, field, field))
    }

    @Test
    fun longClipsAreInsertedWholeOrNotAtAll() {
        val long = testClip("The first part").copy(totalSizeBytes = 100_000)
        assertEquals("The whole text", loadWholeText(long) { ItemText("The whole text", null, null) })
        assertNull(loadWholeText(long) { null })
        assertNull(loadWholeText(long) { ItemText(null, "<b>Rich text only</b>", null) })
        assertNull(loadWholeText(long) { error("engine stopped") })
        assertEquals("Short", loadWholeText(testClip("Short")) { error("must not be loaded") })
    }

    @Test
    fun hiddenCodeIsAbsentFromTheCardLabelAndVisibleText() {
        val service = Robolectric.buildService(UniSyncImeService::class.java).create()
        try {
            val item = testClip("Your code is 482910").copy(otpInfo = OtpInfo("482910", "482910"))
            val colors = UniSyncPrefs.resolveColors(context, false)
            UniSyncPrefs.setOtpMaskByDefault(context, true)
            val hidden = service.get().buildCard(colors, item, 0, DeliveryReceiptState.Local)
            assertEquals("Verification code hidden", hidden.contentDescription)
            assertTrue("••• •••" in hidden.visibleLabels())
            assertTrue(hidden.visibleLabels().none { "482910" in it || "482 910" in it })

            UniSyncPrefs.setOtpMaskByDefault(context, false)
            val shown = service.get().buildCard(colors, item, 0, DeliveryReceiptState.Local)
            assertEquals("Verification code 482 910", shown.contentDescription)
            assertTrue("482 910" in shown.visibleLabels())
        } finally {
            service.destroy()
        }
    }

    private fun visibleText(): List<String> {
        val service = Robolectric.buildService(UniSyncImeService::class.java).create()
        return try {
            service.get().onCreateInputView().visibleLabels()
        } finally {
            service.destroy()
        }
    }

    private fun View.visibleLabels(): List<String> = when {
        visibility != View.VISIBLE -> emptyList()
        this is TextView -> listOf(text.toString())
        this is ViewGroup -> (0 until childCount).flatMap { getChildAt(it).visibleLabels() }
        else -> listOfNotNull(contentDescription?.toString())
    }
}
