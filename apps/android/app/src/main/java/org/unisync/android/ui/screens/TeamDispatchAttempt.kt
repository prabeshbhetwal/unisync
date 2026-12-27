package org.unisync.android.ui.screens

/**
 * A send or retry that was handed to the engine and whose result may never have come back.
 * A null [teamId] looks through the receipts of every team.
 */
internal data class DispatchAttempt(val teamId: String?, val startedMs: Long, val knownBatchIds: Set<String>)

/**
 * A receipt made after [attempt] started, or null. The engine gives no request id, so a match is
 * only a hint: another send could have made it. Throws when that can't be checked.
 */
internal suspend fun TeamDispatchRepository.receiptOf(attempt: DispatchAttempt): BatchDispatchReceipt? =
    listReceipts(teamCircleId = attempt.teamId, limit = 20).firstOrNull {
        it.createdAtMs >= attempt.startedMs && it.batchId !in attempt.knownBatchIds
    }

internal const val SEND_UNCONFIRMED = "Couldn't confirm whether this was sent. UniSync checks its receipts before it sends again."
internal const val EARLIER_SEND_UNKNOWN = "Couldn't check whether the last send went out. Try again."
internal const val SEND_POSSIBLY_FOUND =
    "A new receipt appeared, but UniSync can't tell whether it is this send. Check it before you send again."
