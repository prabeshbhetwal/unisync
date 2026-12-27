package org.unisync.android.ui

import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.unisync.android.ui.state.VaultRestored
import org.unisync.android.ui.state.skippedNote

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class BackupSkipsTest {
    private fun skipped(vararg reasons: String) = JSONObject()
        .put("skippedCount", reasons.size)
        .put("skipped", JSONArray(reasons.map { JSONObject().put("itemId", "a").put("reason", it) }))

    @Test
    fun leftOutClipsAreCountedWithTheirReasons() {
        assertEquals("", skippedNote(JSONObject()))
        assertEquals(" 1 clip was left out: 1 over the size limit.", skippedNote(skipped("sizeLimit")))
        assertEquals(
            " 3 clips were left out: 2 with a file that wasn't available, 1 over the storage limit.",
            skippedNote(skipped("attachmentUnavailable", "storageLimit", "attachmentUnavailable"))
        )
        assertEquals(" 2 clips were left out.", skippedNote(JSONObject().put("skippedCount", 2)))
        assertEquals("Restored 2 clips. 1 clip was left out: 1 over the size limit.",
            VaultRestored(2, skippedNote(skipped("sizeLimit"))).message)
    }
}
