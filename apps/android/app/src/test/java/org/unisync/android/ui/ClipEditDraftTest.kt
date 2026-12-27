package org.unisync.android.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.unisync.android.ui.components.ClipEditDraft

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
}
