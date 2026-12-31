package org.unisync.android.clipboard

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.async
import kotlinx.coroutines.awaitAll
import kotlinx.coroutines.withContext
import org.json.JSONObject
import org.unisync.android.nativebridge.PeerInfo
import org.unisync.android.nativebridge.UniSyncBridge
import java.util.UUID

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

private fun JSONObject?.receiptId(): String? =
    (this?.optJSONObject("data")?.opt("transfer_id") as? String)
        ?.takeIf { it.isNotBlank() && it == it.trim() && !it.equals("null", ignoreCase = true) }
        ?.lowercase()

private fun JSONObject?.attemptId(): String? {
    val value = this?.opt("attempt_id") as? String ?: return null
    return runCatching { UUID.fromString(value).toString() }.getOrNull()
        ?.takeIf { it.equals(value, ignoreCase = true) }
}

private enum class OfferStatus { STARTED, COMPLETED, FAILED, RESUMING, UNKNOWN }

private fun JSONObject?.offerStatus(peer: String, uniqueReceipt: Boolean): OfferStatus {
    if (this == null || opt("ok") !is Boolean || (has("unconfirmed") && opt("unconfirmed") != false)) {
        return OfferStatus.UNKNOWN
    }
    if (!getBoolean("ok")) {
        return if (isNull("data") && isNull("attempt_id")) OfferStatus.FAILED else OfferStatus.UNKNOWN
    }
    val data = optJSONObject("data") ?: return OfferStatus.UNKNOWN
    if (!uniqueReceipt || !isNull("attempt_id") || data.opt("peer_device_id") != peer ||
        data.opt("direction") != "outgoing" || (data.has("needs_sources") && data.opt("needs_sources") !is Boolean)
    ) return OfferStatus.UNKNOWN
    if (data.optBoolean("needs_sources")) return OfferStatus.RESUMING
    return when (data.opt("status")) {
        "offered", "transferring" -> OfferStatus.STARTED
        "completed" -> OfferStatus.COMPLETED
        "failed", "declined", "cancelled" -> OfferStatus.FAILED
        else -> OfferStatus.UNKNOWN
    }
}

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
    val attempts = mutableSetOf<String>()
    var waitForIdle = false
    try {
        val message = note.trim().ifBlank { null }
        val ids = requestedIds.distinct().sortedByDescending { paired[it]?.connected == true }
        val responses = ids.map { id ->
            async(sendDispatcher) {
                if (id !in paired) null else runCatching { send(id, stagedPaths, message) }.getOrNull()
            }
        }.awaitAll()
        // A repeated ID cannot identify two owners. Treat both replies as ambiguous,
        // even when one of them happens to name the right device.
        val uses = responses.flatMap { listOfNotNull(it.receiptId(), it.attemptId()) }.groupingBy { it }.eachCount()
        for ((id, response) in ids.zip(responses)) {
            if (id !in paired) {
                failures.add(id)
                continue
            }
            val transferId = response.receiptId()
            when (response.offerStatus(id, transferId != null && uses[transferId] == 1)) {
                OfferStatus.FAILED -> failures.add(id)
                OfferStatus.COMPLETED -> started.add(id)
                OfferStatus.STARTED -> {
                    started.add(id)
                    transfers[checkNotNull(transferId)] = id
                }
                OfferStatus.RESUMING -> {
                    unconfirmed.add(id)
                    transfers[checkNotNull(transferId)] = id
                }
                OfferStatus.UNKNOWN -> {
                    // A top-level attempt ID may recover a native owner later.
                    // It cannot establish whether the offer succeeded or failed.
                    unconfirmed.add(id)
                    val attempt = response.attemptId()
                    if (attempt != null && uses[attempt] == 1 && response?.opt("ok") == false &&
                        response.isNull("data") && response.opt("unconfirmed") == true
                    ) {
                        attempts.add(attempt)
                        transfers[attempt] = id
                    } else {
                        waitForIdle = true
                    }
                }
            }
        }
        SendBatchResult(started, failures, unconfirmed)
    } finally {
        SendStageManager.bindOrDiscard(stageDir, transfers, waitForIdle = waitForIdle, attempts = attempts)
    }
}
