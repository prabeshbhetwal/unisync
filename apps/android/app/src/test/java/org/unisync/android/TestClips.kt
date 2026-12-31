package org.unisync.android

import org.json.JSONObject
import org.unisync.android.nativebridge.PasteItem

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
