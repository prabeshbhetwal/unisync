package org.unisync.android.service

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class NetworkChangesTest {
    @Test
    fun signalChangesAreIgnoredAndRealChangesAreNot() {
        val changes = NetworkChanges()
        assertTrue(changes.matters("home", setOf(1), validated = false))
        assertTrue(changes.matters("home", setOf(1), validated = true))
        assertFalse(changes.matters("home", setOf(1), validated = true))
        assertTrue(changes.matters("mobile", setOf(0), validated = true))
        assertFalse(changes.matters("home", setOf(1), validated = true))
        changes.lost("home")
        assertTrue(changes.matters("home", setOf(1), validated = true))
    }
}
