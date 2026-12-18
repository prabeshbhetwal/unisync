package org.unisync.android.ui.screens

import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class StorageControlsScreenTest {

    @Test
    fun parseStatusParsesFullContractPayload() {
        val raw = JSONObject().apply {
            put(
                "policy",
                JSONObject().apply {
                    put("media_ttl_days", 30)
                    put("max_storage_mb", 4096)
                    put("min_media_ttl_days", 1)
                    put("max_media_ttl_days", 365)
                    put("min_storage_mb", 128)
                    put("max_storage_mb_limit", 102400)
                    put("default_media_ttl_days", 7)
                    put("default_storage_mb", 2048)
                    put("persisted", true)
                    put("updated_at_ms", 1_710_000_000_000L)
                }
            )
            put(
                "storage",
                JSONObject().apply {
                    put("data_dir_known", true)
                    put("total_bytes", 1_073_741_824L)
                    put("database_bytes", 16_777_216L)
                    put("blobs_bytes", 536_870_912L)
                    put("blob_file_count", 42L)
                    put("clipboard_cache_bytes", 67_108_864L)
                    put("received_transfers_bytes", 452_984_832L)
                    put("max_storage_bytes", 4_294_967_296L)
                    put("usage_percent", 25.0)
                    put("total_items", 150L)
                    put("pinned_items", 12L)
                    put("unpinned_items", 138L)
                    put("active_otps", 3L)
                }
            )
            put(
                "transfers",
                JSONObject().apply {
                    put("active_count", 1L)
                    put("finished_count", 9L)
                    put("completed_count", 5L)
                    put("declined_count", 1L)
                    put("cancelled_count", 2L)
                    put("failed_count", 1L)
                    put("total_count", 10L)
                }
            )
            put(
                "pairing_lockout",
                JSONObject().apply {
                    put("reset_supported", true)
                    put("status_readable", false)
                    put("max_failed_attempts", 10)
                }
            )
        }

        val parsed = StorageControlsProtocol.parseStatus(raw)

        assertEquals(30, parsed.policy.mediaTtlDays)
        assertEquals(4096, parsed.policy.maxStorageMb)
        assertEquals(1, parsed.policy.minMediaTtlDays)
        assertEquals(365, parsed.policy.maxMediaTtlDays)
        assertEquals(128, parsed.policy.minStorageMb)
        assertEquals(102400, parsed.policy.maxStorageMbLimit)
        assertEquals(7, parsed.policy.defaultMediaTtlDays)
        assertEquals(2048, parsed.policy.defaultStorageMb)
        assertTrue(parsed.policy.persisted)
        assertEquals(1_710_000_000_000L, parsed.policy.updatedAtMs)

        assertTrue(parsed.storage.dataDirKnown)
        assertEquals(1_073_741_824L, parsed.storage.totalBytes)
        assertEquals(16_777_216L, parsed.storage.databaseBytes)
        assertEquals(536_870_912L, parsed.storage.blobsBytes)
        assertEquals(42L, parsed.storage.blobFileCount)
        assertEquals(67_108_864L, parsed.storage.clipboardCacheBytes)
        assertEquals(452_984_832L, parsed.storage.receivedTransfersBytes)
        assertEquals(4_294_967_296L, parsed.storage.maxStorageBytes)
        assertEquals(25.0, parsed.storage.usagePercent, 0.001)
        assertEquals(150L, parsed.storage.totalItems)
        assertEquals(12L, parsed.storage.pinnedItems)
        assertEquals(138L, parsed.storage.unpinnedItems)
        assertEquals(3L, parsed.storage.activeOtps)

        assertEquals(1L, parsed.transfers.activeCount)
        assertEquals(9L, parsed.transfers.finishedCount)
        assertEquals(5L, parsed.transfers.completedCount)
        assertEquals(1L, parsed.transfers.declinedCount)
        assertEquals(2L, parsed.transfers.cancelledCount)
        assertEquals(1L, parsed.transfers.failedCount)
        assertEquals(10L, parsed.transfers.totalCount)

        assertTrue(parsed.pairingLockout.resetSupported)
        assertFalse(parsed.pairingLockout.statusReadable)
        assertEquals(10, parsed.pairingLockout.maxFailedAttempts)
    }

    @Test
    fun parseStatusAppliesSafeDefaultsWhenFieldsAreMissingOrNegative() {
        val empty = StorageControlsProtocol.parseStatus(JSONObject())
        assertEquals(StorageControlsProtocol.DEFAULT_MEDIA_TTL_DAYS, empty.policy.mediaTtlDays)
        assertEquals(StorageControlsProtocol.DEFAULT_STORAGE_MB, empty.policy.maxStorageMb)
        assertEquals(1, empty.policy.minMediaTtlDays)
        assertEquals(365, empty.policy.maxMediaTtlDays)
        assertEquals(128, empty.policy.minStorageMb)
        assertEquals(102400, empty.policy.maxStorageMbLimit)
        assertFalse(empty.policy.persisted)
        assertFalse(empty.storage.dataDirKnown)
        assertEquals(0L, empty.storage.totalBytes)
        assertEquals(0.0, empty.storage.usagePercent, 0.001)
        assertEquals(0L, empty.transfers.finishedCount)
        assertTrue(empty.pairingLockout.resetSupported)
        assertFalse(empty.pairingLockout.statusReadable)
        assertEquals(10, empty.pairingLockout.maxFailedAttempts)

        val negative = JSONObject().apply {
            put(
                "storage",
                JSONObject().apply {
                    put("total_bytes", -500L)
                    put("database_bytes", -10L)
                    put("max_storage_bytes", -1L)
                    put("usage_percent", -42.5)
                    put("unpinned_items", -7L)
                }
            )
            put(
                "transfers",
                JSONObject().apply {
                    put("completed_count", 2L)
                    put("failed_count", 1L)
                    put("active_count", -3L)
                }
            )
        }
        val clamped = StorageControlsProtocol.parseStatus(negative)
        assertEquals(0L, clamped.storage.totalBytes)
        assertEquals(0L, clamped.storage.databaseBytes)
        assertEquals(0L, clamped.storage.maxStorageBytes)
        assertEquals(0.0, clamped.storage.usagePercent, 0.001)
        assertEquals(0L, clamped.storage.unpinnedItems)
        assertEquals(0L, clamped.transfers.activeCount)
        assertEquals(3L, clamped.transfers.finishedCount)
        assertEquals(3L, clamped.transfers.totalCount)

        // Missing or null usage_percent derives from total_bytes / max_storage_bytes,
        // and inverted min/max policy bounds are sanitized without throwing.
        val derivedAndInverted = JSONObject().apply {
            put(
                "policy",
                JSONObject().apply {
                    put("min_media_ttl_days", 30)
                    put("max_media_ttl_days", 10)
                    put("media_ttl_days", 15)
                    put("min_storage_mb", 1024)
                    put("max_storage_mb_limit", 512)
                    put("max_storage_mb", 700)
                }
            )
            put(
                "storage",
                JSONObject().apply {
                    put("data_dir_known", true)
                    put("total_bytes", 536_870_912L)
                    put("max_storage_bytes", 2_147_483_648L)
                    put("usage_percent", JSONObject.NULL)
                }
            )
        }
        val sanitized = StorageControlsProtocol.parseStatus(derivedAndInverted)
        assertEquals(30, sanitized.policy.minMediaTtlDays)
        assertEquals(30, sanitized.policy.maxMediaTtlDays)
        assertEquals(30, sanitized.policy.mediaTtlDays)
        assertEquals(1024, sanitized.policy.minStorageMb)
        assertEquals(1024, sanitized.policy.maxStorageMbLimit)
        assertEquals(1024, sanitized.policy.maxStorageMb)
        assertEquals(25.0, sanitized.storage.usagePercent, 0.001)
    }

    @Test
    fun unwrapPayloadSupportsDirectDataAndResultEnvelopes() {
        val direct = JSONObject().put("reset", true)
        assertEquals(true, StorageControlsProtocol.unwrapPayload(direct).getBoolean("reset"))

        val envelope = JSONObject()
            .put("ok", true)
            .put("data", JSONObject().put("saved", true))
        assertEquals(true, StorageControlsProtocol.unwrapPayload(envelope).getBoolean("saved"))

        val failed = JSONObject()
            .put("ok", false)
            .put("error", "Explicit confirmation is required")
        try {
            StorageControlsProtocol.unwrapPayload(failed)
            fail("Expected IllegalStateException on ok=false envelope")
        } catch (e: IllegalStateException) {
            assertEquals("Explicit confirmation is required", e.message)
        }
    }

    @Test
    fun parseMutationResultsHandlesAllOperations() {
        val setPolicy = StorageControlsProtocol.parseSetPolicyResult(
            JSONObject().apply {
                put("saved", true)
                put("persisted", true)
                put("policy", JSONObject().put("media_ttl_days", 14).put("max_storage_mb", 1024).put("persisted", true))
                put("status", JSONObject().put("policy", JSONObject().put("media_ttl_days", 14).put("max_storage_mb", 1024)))
            }
        )
        assertTrue(setPolicy.saved)
        assertTrue(setPolicy.persisted)
        assertEquals(14, setPolicy.policy.mediaTtlDays)
        assertEquals(1024, setPolicy.policy.maxStorageMb)
        assertNotNull(setPolicy.status)

        val gc = StorageControlsProtocol.parseGcResult(
            JSONObject().apply {
                put("removed_blobs", 6L)
                put("expired_items_purged", 3L)
                put("wal_checkpointed", true)
                put("before_bytes", 5_242_880L)
                put("after_bytes", 1_048_576L)
                put("reclaimed_bytes", 4_194_304L)
            }
        )
        assertEquals(6L, gc.removedBlobs)
        assertEquals(3L, gc.expiredItemsPurged)
        assertTrue(gc.walCheckpointed)
        assertEquals(4_194_304L, gc.reclaimedBytes)
        val summary = StorageControlsProtocol.formatGcSummary(gc)
        assertTrue(summary.contains("4.0 MB"))
        assertTrue(summary.contains("6 blobs removed"))
        assertTrue(summary.contains("3 expired items purged"))
        assertTrue(summary.contains("Database compacted"))

        val gcDerivedReclaimed = StorageControlsProtocol.parseGcResult(
            JSONObject().apply {
                put("removed_blobs", 1L)
                put("expired_items_purged", 1L)
                put("wal_checkpointed", false)
                put("before_bytes", 2_097_152L)
                put("after_bytes", 1_048_576L)
            }
        )
        assertEquals(1_048_576L, gcDerivedReclaimed.reclaimedBytes)
        val compactSummary = StorageControlsProtocol.formatGcSummary(gcDerivedReclaimed)
        assertTrue(compactSummary.contains("1 blob removed"))
        assertTrue(compactSummary.contains("1 expired item purged"))
        assertFalse(compactSummary.contains("Database compacted"))

        val transfers = StorageControlsProtocol.parseClearFinishedTransfersResult(
            JSONObject()
                .put("cleared_count", 4L)
                .put("remaining_active_count", 2L)
        )
        assertEquals(4L, transfers.clearedCount)
        assertEquals(2L, transfers.remainingActiveCount)

        val cleared = StorageControlsProtocol.parseClearUnpinnedResult(
            JSONObject().apply {
                put("cleared_count", 2L)
                put("preserved_pinned_count", 5L)
                put("deleted_ids", JSONArray(listOf("uuid-1", " ", "null", "uuid-2", "uuid-1")))
                put("local_only", true)
                put("undo_window_seconds", 120)
            }
        )
        assertEquals(2L, cleared.clearedCount)
        assertEquals(5L, cleared.preservedPinnedCount)
        assertEquals(listOf("uuid-1", "uuid-2"), cleared.deletedIds)
        assertTrue(cleared.localOnly)
        assertEquals(120, cleared.undoWindowSeconds)

        val restored = StorageControlsProtocol.parseRestoreItemsResult(
            JSONObject()
                .put("restored_count", 2L)
                .put("not_restored_count", 0L)
        )
        assertEquals(2L, restored.restoredCount)
        assertEquals(0L, restored.notRestoredCount)

        val reset = StorageControlsProtocol.parseResetPairingLockoutResult(
            JSONObject().put("reset", true)
        )
        assertTrue(reset.reset)
    }

    @Test
    fun validatePolicyDraftEnforcesDesktopBoundsAndDirtyDetection() {
        val current = StoragePolicySnapshot(
            mediaTtlDays = 7,
            maxStorageMb = 2048,
            minMediaTtlDays = 1,
            maxMediaTtlDays = 365,
            minStorageMb = 128,
            maxStorageMbLimit = 102400
        )

        // Unchanged -> valid, not dirty, cannot save
        val unchanged = StorageControlsProtocol.validatePolicyDraft("7", "2048", current)
        assertTrue(unchanged.isValid)
        assertFalse(unchanged.isDirty)
        assertFalse(unchanged.canSave)
        assertNull(unchanged.mediaTtlError)
        assertNull(unchanged.maxStorageError)

        // Leading whitespace / zero parsing to identical integer -> still not dirty
        val equivalent = StorageControlsProtocol.validatePolicyDraft(" 07 ", "2048", current)
        assertTrue(equivalent.isValid)
        assertFalse(equivalent.isDirty)
        assertFalse(equivalent.canSave)

        // Exact lower & upper bounds -> valid & dirty
        val lower = StorageControlsProtocol.validatePolicyDraft("1", "128", current)
        assertTrue(lower.isValid)
        assertTrue(lower.isDirty)
        assertTrue(lower.canSave)
        assertEquals(1, lower.mediaTtlDays)
        assertEquals(128, lower.maxStorageMb)

        val upper = StorageControlsProtocol.validatePolicyDraft("365", "102400", current)
        assertTrue(upper.isValid)
        assertTrue(upper.isDirty)
        assertTrue(upper.canSave)
        assertEquals(365, upper.mediaTtlDays)
        assertEquals(102400, upper.maxStorageMb)

        // Out-of-bounds & non-integer values -> rejected cleanly
        for (badDays in listOf("", " ", "0", "-1", "366", "7.5", "1e2", "abc", "999999999999")) {
            val res = StorageControlsProtocol.validatePolicyDraft(badDays, "2048", current)
            assertFalse("Expected '$badDays' days to be invalid", res.isValid)
            assertFalse(res.canSave)
            assertNotNull(res.mediaTtlError)
        }
        for (badMb in listOf("", "127", "102401", "-256", "512.5", "2GB", "999999999999")) {
            val res = StorageControlsProtocol.validatePolicyDraft("7", badMb, current)
            assertFalse("Expected '$badMb' MB to be invalid", res.isValid)
            assertFalse(res.canSave)
            assertNotNull(res.maxStorageError)
        }

        // Respects custom server-advertised bounds
        val customPolicy = current.copy(
            mediaTtlDays = 14,
            minMediaTtlDays = 7,
            maxMediaTtlDays = 60,
            maxStorageMb = 1024,
            minStorageMb = 512,
            maxStorageMbLimit = 4096
        )
        assertFalse(StorageControlsProtocol.validatePolicyDraft("6", "1024", customPolicy).isValid)
        assertFalse(StorageControlsProtocol.validatePolicyDraft("61", "1024", customPolicy).isValid)
        assertFalse(StorageControlsProtocol.validatePolicyDraft("14", "256", customPolicy).isValid)
        assertFalse(StorageControlsProtocol.validatePolicyDraft("14", "8192", customPolicy).isValid)
        assertTrue(StorageControlsProtocol.validatePolicyDraft("30", "2048", customPolicy).canSave)
    }

    @Test
    fun shouldSyncPolicyDraftsPreservesRestoredDraftsAcrossConfigChange() {
        val current = StoragePolicySnapshot(mediaTtlDays = 7, maxStorageMb = 2048)

        // Initial load populates drafts
        assertTrue(
            StorageControlsProtocol.shouldSyncPolicyDrafts(
                draftInitialized = false,
                forceSyncDrafts = false,
                previousPolicy = null,
                daysDraft = "",
                storageMbDraft = ""
            )
        )

        // Rotation / config change: drafts restored via rememberSaveable while snapshot is null
        assertFalse(
            StorageControlsProtocol.shouldSyncPolicyDrafts(
                draftInitialized = true,
                forceSyncDrafts = false,
                previousPolicy = null,
                daysDraft = "90",
                storageMbDraft = "5120"
            )
        )

        // Background refresh with clean draft updates smoothly
        assertTrue(
            StorageControlsProtocol.shouldSyncPolicyDrafts(
                draftInitialized = true,
                forceSyncDrafts = false,
                previousPolicy = current,
                daysDraft = "7",
                storageMbDraft = "2048"
            )
        )

        // Background refresh with unsaved edits preserves draft
        assertFalse(
            StorageControlsProtocol.shouldSyncPolicyDrafts(
                draftInitialized = true,
                forceSyncDrafts = false,
                previousPolicy = current,
                daysDraft = "30",
                storageMbDraft = "2048"
            )
        )

        // Explicit save forces sync even when previously dirty
        assertTrue(
            StorageControlsProtocol.shouldSyncPolicyDrafts(
                draftInitialized = true,
                forceSyncDrafts = true,
                previousPolicy = current,
                daysDraft = "30",
                storageMbDraft = "4096"
            )
        )
    }

    @Test
    fun requestPayloadBuildersMatchFrozenWireSchema() {
        val setArgs = StorageControlsProtocol.buildSetPolicyArgs(mediaTtlDays = 90, maxStorageMb = 5120)
        assertEquals(90, setArgs.getInt("media_ttl_days"))
        assertEquals(5120, setArgs.getInt("max_storage_mb"))
        assertEquals(2, setArgs.length())

        val confirmArgs = StorageControlsProtocol.buildConfirmArgs()
        assertTrue(confirmArgs.getBoolean("confirm"))
        assertEquals(1, confirmArgs.length())

        val clearLocal = StorageControlsProtocol.buildClearUnpinnedArgs(localOnly = true)
        assertTrue(clearLocal.getBoolean("confirm"))
        assertTrue(clearLocal.getBoolean("local_only"))

        val clearSynced = StorageControlsProtocol.buildClearUnpinnedArgs(localOnly = false)
        assertTrue(clearSynced.getBoolean("confirm"))
        assertFalse(clearSynced.getBoolean("local_only"))

        val restoreArgs = StorageControlsProtocol.buildRestoreItemsArgs(
            listOf(" 11111111-1111-1111-1111-111111111111 ", "", "   ", "22222222-2222-2222-2222-222222222222", "11111111-1111-1111-1111-111111111111")
        )
        val ids = restoreArgs.getJSONArray("item_ids")
        assertEquals(2, ids.length())
        assertEquals("11111111-1111-1111-1111-111111111111", ids.getString(0))
        assertEquals("22222222-2222-2222-2222-222222222222", ids.getString(1))
    }

    @Test
    fun usageRatioAndFormattingClampAndFormatPredictably() {
        // Zero usage
        val zero = StorageUsageSnapshot(totalBytes = 0L, maxStorageBytes = 2_147_483_648L, usagePercent = 0.0)
        assertEquals(0f, StorageControlsProtocol.usageProgressRatio(zero), 0.0001f)
        assertEquals("0%", StorageControlsProtocol.usagePercentLabel(zero))

        // Tiny positive usage
        val tiny = StorageUsageSnapshot(totalBytes = 512L, maxStorageBytes = 2_147_483_648L, usagePercent = 0.02)
        assertEquals("<0.1%", StorageControlsProtocol.usagePercentLabel(tiny))

        // Half full
        val half = StorageUsageSnapshot(totalBytes = 1024L, maxStorageBytes = 2048L, usagePercent = 50.0)
        assertEquals(0.5f, StorageControlsProtocol.usageProgressRatio(half), 0.0001f)
        assertEquals("50.0%", StorageControlsProtocol.usagePercentLabel(half))

        // Over quota clamps bar to 1.0f while retaining percentage label
        val over = StorageUsageSnapshot(totalBytes = 3072L, maxStorageBytes = 2048L, usagePercent = 150.0)
        assertEquals(1.0f, StorageControlsProtocol.usageProgressRatio(over), 0.0001f)
        assertEquals("150.0%", StorageControlsProtocol.usagePercentLabel(over))

        // Zero limit & non-finite percent never produce NaN
        val zeroLimit = StorageUsageSnapshot(totalBytes = 100L, maxStorageBytes = 0L, usagePercent = Double.NaN)
        assertEquals(0f, StorageControlsProtocol.usageProgressRatio(zeroLimit), 0.0001f)
        assertEquals("0%", StorageControlsProtocol.usagePercentLabel(zeroLimit))

        // Preset labels & countdown
        assertEquals(listOf("1d", "7d", "30d", "90d", "365d"), StorageControlsProtocol.MEDIA_TTL_PRESETS.map { StorageControlsProtocol.formatRetentionPresetLabel(it) })
        assertEquals(
            listOf("256 MB", "512 MB", "1 GB", "2 GB", "5 GB", "10 GB"),
            StorageControlsProtocol.STORAGE_LIMIT_MB_PRESETS.map { StorageControlsProtocol.formatStoragePresetLabel(it) }
        )
        assertEquals("2:00", StorageControlsProtocol.formatCountdown(120))
        assertEquals("1:05", StorageControlsProtocol.formatCountdown(65))
        assertEquals("0:09", StorageControlsProtocol.formatCountdown(9))
        assertEquals("0:00", StorageControlsProtocol.formatCountdown(0))
        assertEquals("0:00", StorageControlsProtocol.formatCountdown(-12))
    }

    @Test
    fun formatBridgeErrorProducesCleanUserFacingMessages() {
        assertEquals(
            "Storage controls are unavailable in this build.",
            StorageControlsProtocol.formatBridgeError(UnsatisfiedLinkError("missing symbol"), "Fallback")
        )
        assertEquals(
            "Fallback",
            StorageControlsProtocol.formatBridgeError(IllegalStateException(""), "Fallback")
        )
        assertEquals(
            "Fallback",
            StorageControlsProtocol.formatBridgeError(IllegalStateException("null"), "Fallback")
        )
        assertEquals(
            "Fallback",
            StorageControlsProtocol.formatBridgeError(null, "Fallback")
        )
        assertEquals(
            "Explicit confirmation is required",
            StorageControlsProtocol.formatBridgeError(
                RuntimeException("java.lang.IllegalStateException: Explicit confirmation is required"),
                "Fallback"
            )
        )
    }
}
