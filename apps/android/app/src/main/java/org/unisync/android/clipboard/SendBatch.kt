package org.unisync.android.clipboard

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.async
import kotlinx.coroutines.awaitAll
import kotlinx.coroutines.withContext
import org.json.JSONObject
import org.unisync.android.nativebridge.PeerInfo
import org.unisync.android.nativebridge.UniSyncBridge

internal fun List<String>.toggleRecipient(id: String): List<String> =
    if (id in this) this - id else this + id

internal data class SendBatchResult(
    val startedPeers: Set<String>,
    val failed: List<String>,
    val unconfirmedPeers: Set<String>
) {
    val started: Int get() = startedPeers.size
    val unconfirmed: Int get() = unconfirmedPeers.size
}

// A slow reconnect should not block a second device or exhaust the IO pool.
private val sendDispatcher = Dispatchers.IO.limitedParallelism(3)

/** Offer the same read-only files once per requested device, even if another device is offline. */
internal suspend fun StagedSendResult.offerToRecipients(
    requestedIds: List<String>,
    peers: List<PeerInfo>,
    note: String,
    send: (String, List<String>, String?) -> JSONObject = UniSyncBridge::sendFiles
): SendBatchResult = withContext(NonCancellable) {
    // Once staging is complete, account for every native offer even if the tab closes.
    val paired = peers.filterNot { it.isSelf }.associateBy { it.deviceId }
    val failures = mutableListOf<String>()
    val transfers = mutableMapOf<String, String>()
    val started = mutableSetOf<String>()
    val unconfirmed = mutableSetOf<String>()
    try {
        val message = note.trim().ifBlank { null }
        val ids = requestedIds.distinct().sortedByDescending { paired[it]?.connected == true }
        val responses = ids.map { id ->
            async(sendDispatcher) {
                if (id !in paired) null else runCatching { send(id, stagedPaths, message) }.getOrNull()
            }
        }.awaitAll()
        for ((id, response) in ids.zip(responses)) {
            // An interrupted bridge can return an error after Rust persisted an offer.
            // Its top-level attempt_id is not a transfer receipt. Keep the sources until idle.
            val transferId = response?.optJSONObject("data")?.opt("transfer_id") as? String
            when {
                id !in paired -> failures.add(id)
                response == null || response.opt("ok") !is Boolean || response.optBoolean("unconfirmed") ->
                    unconfirmed.add(id)
                !response.optBoolean("ok") -> failures.add(id)
                transferId.isNullOrBlank() || transferId == "null" -> unconfirmed.add(id)
                else -> {
                    started.add(id)
                    transfers[transferId] = id
                }
            }
        }
        SendBatchResult(started, failures, unconfirmed)
    } finally {
        SendStageManager.bindOrDiscard(stageDir, transfers, waitForIdle = unconfirmed.isNotEmpty())
    }
}
