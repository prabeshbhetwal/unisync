package org.unisync.android.ui

import android.os.Looper
import kotlinx.coroutines.CompletableDeferred
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.unisync.android.ui.components.ClipEditDraft

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class ClipEditDraftTest {
    @Test
    fun backgroundChangesNeverReplaceWhatWasTyped() {
        val edit = ClipEditDraft()
        edit.start("clip-1", "first")
        edit.text = "mine"

        // A pin or tag leaves the text alone, so there is nothing to ask.
        assertFalse(edit.conflictsWith("first"))
        assertTrue(edit.conflictsWith("theirs"))
        assertEquals("mine", edit.text)

        edit.keepMine("theirs")
        assertFalse(edit.conflictsWith("theirs"))
        assertEquals("mine", edit.text)

        edit.stop()
        assertFalse(edit.isEditing("clip-1"))
    }

    @Test
    fun theDraftIsKeptUntilTheSaveSucceeds() {
        val edit = ClipEditDraft()
        edit.start("clip-1", "first")
        edit.text = "mine"
        val refused = CompletableDeferred<Boolean>()
        edit.save { refused.await() }
        assertTrue(edit.saving)
        refused.complete(false)
        shadowOf(Looper.getMainLooper()).idle()
        assertFalse(edit.saving)
        assertTrue(edit.isEditing("clip-1"))
        assertEquals("mine", edit.text)

        val written = mutableListOf<String>()
        edit.save { written += it; true }
        shadowOf(Looper.getMainLooper()).idle()
        assertEquals(listOf("mine"), written)
        assertFalse(edit.isEditing("clip-1"))
    }
}
