package org.unisync.android

import android.content.Context
import org.json.JSONObject
import org.robolectric.shadows.ShadowSystemClock
import org.unisync.android.clipboard.SendStageManager
import org.unisync.android.nativebridge.PasteItem
import java.time.Duration

/** Model persistent removal of the fixture peers, including the missing-receipt grace period. */
internal fun finishTestTransfers(context: Context) {
    SendStageManager.cleanupCompletedTransfers(context, emptyList()) { emptySet() }
    if (SendStageManager.hasActiveStaging()) {
        ShadowSystemClock.advanceBy(Duration.ofMinutes(6))
        SendStageManager.cleanupCompletedTransfers(context, emptyList()) { emptySet() }
    }
    check(!SendStageManager.hasActiveStaging()) { "Test left a staged transfer behind" }
}

internal fun testFileOffer(
    peerId: String,
    transferId: String = peerId,
    status: String = "offered",
    direction: String = "outgoing"
) = JSONObject().put("ok", true).put(
    "data", JSONObject()
        .put("transfer_id", transferId)
        .put("peer_device_id", peerId)
        .put("direction", direction)
        .put("status", status)
)

internal fun testClip(text: String, copiedMs: Long = System.currentTimeMillis(), id: String = "clip") = PasteItem(
    id = id,
    originDeviceId = "pc",
    originDeviceName = "Office PC",
    updatedMs = copiedMs,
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
    createdMs = copiedMs
)
