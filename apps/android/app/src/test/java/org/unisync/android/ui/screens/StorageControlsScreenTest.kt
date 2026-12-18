package org.unisync.android.ui.screens

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class StorageControlsScreenTest {
    private fun snapshot() = JSONObject(
        """
        {
          "work_safe": false,
          "clear_space": "Personal",
          "policy": {"media_ttl_days": 30, "max_storage_mb": 4096},
          "storage": {
            "database_bytes": 2048,
            "blobs_bytes": 4294967296,
            "clipboard_cache_bytes": 1024,
            "received_transfers_bytes": null
          },
          "transfers": {"active_count": 2, "finished_count": 4, "failed_count": 1},
          "max_pairing_failures": 10
        }
        """.trimIndent()
    )

    @Test
    fun keepsFileSizesIndependentFromTheRetentionBudget() {
        val state = StorageSnapshot.parse(snapshot())
        assertEquals("Personal", state.clearSpace)
        assertEquals(RetentionPolicy(30, 4096), state.policy)
        assertEquals(2048L, state.database ?: -1L)
        assertEquals(4294967296L, state.attachments ?: -1L)
        assertEquals(1024L, state.cache ?: -1L)
        assertNull(state.received)
        assertEquals(2, state.active)
        assertEquals(4, state.finished)
        assertEquals(1, state.failed)
        assertEquals(10, state.pairingLimit)
    }

    @Test
    fun hidesUsageUnderWorkSafeAndDoesNotGuessUnavailableSettings() {
        val data = snapshot().put("work_safe", true).put("policy", JSONObject.NULL)
        val state = StorageSnapshot.parse(data)
        assertTrue(state.workSafe)
        assertNull(state.clearSpace)
        assertNull(state.policy)
        assertNull(state.database)
        assertNull(state.attachments)
        assertNull(state.cache)
        assertNull(state.received)
    }

    @Test
    fun localClearRequiresAValidPreviewOfTheDisplayedSpace() {
        val data = JSONObject().put("count", 3).put("space", "Personal").put("token", "a".repeat(64))
        val preview = LocalClearPreview.parse(data, "Personal")
        assertEquals("Clear 3 unpinned clips from Personal?", preview.title)
        assertTrue(preview.confirmation().getBoolean("confirm"))
        assertEquals(data.getString("token"), preview.confirmation().getString("token"))
        assertTrue(runCatching { LocalClearPreview.parse(data, "Work") }.isFailure)
        assertTrue(runCatching { LocalClearPreview.parse(data.put("token", ""), "Personal") }.isFailure)
        assertNull(StorageSnapshot.parse(snapshot().put("clear_space", "Both")).clearSpace)
    }

    @Test
    fun validatesWholeNumbersUsingDesktopLimits() {
        assertEquals(RetentionPolicy(1, 128), RetentionPolicy.parse("1", "128"))
        assertEquals(RetentionPolicy(365, 102400), RetentionPolicy.parse(" 365 ", "102400"))
        for (days in listOf("", "0", "-3", "3.5", "366", "99999999999999")) {
            assertNull(RetentionPolicy.parse(days, "2048"))
        }
        for (limit in listOf("127", "+128", "128.0", "1e5", "102401")) {
            assertNull(RetentionPolicy.parse("7", limit))
        }
    }

    @Test
    fun onlyConfirmedTransferCleanupAcknowledgesLossOfResumeProgress() {
        val policy = RetentionPolicy(30, 8192)
        val save = StorageAction.SAVE.arguments(policy)
        assertEquals(30, save.getInt("media_ttl_days"))
        assertEquals(8192, save.getInt("max_storage_mb"))
        for (action in StorageAction.entries) {
            val args = action.arguments(policy)
            assertTrue(args.getBoolean("confirm"))
            if (action == StorageAction.CLEAR) {
                assertTrue(args.getBoolean("discard_failed"))
                assertTrue(action.warning.contains("resume"))
            } else {
                assertFalse(args.has("discard_failed"))
            }
        }
        assertTrue(StorageAction.CLEAN.warning.contains("permanently"))
        assertTrue(StorageAction.SAVE.warning.contains("including text"))
    }
}
