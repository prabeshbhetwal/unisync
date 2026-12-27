package org.unisync.android

import org.unisync.android.nativebridge.PasteItem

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
