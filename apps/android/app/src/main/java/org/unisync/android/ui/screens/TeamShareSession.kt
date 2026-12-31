package org.unisync.android.ui.screens

import android.os.SystemClock
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/** One share being written and sent. Its owner decides how long it lives: the sheet, or a ViewModel. */
internal class ShareDraft(
    val scope: CoroutineScope,
    repository: ShareSheetRepository,
    caption: String,
    val onDone: (String) -> Unit
) {
    val state = ShareDraftState(caption)
    val session = TeamShareSession(scope, repository, state, onDone)
    val circleSession = CircleShareSession(scope, state, onDone)
}

/** Main-thread owner of one submission. Undo replaces the poller without extending its deadline. */
internal class TeamShareSession(
    private val scope: CoroutineScope,
    private val repository: ShareSheetRepository,
    private val state: ShareDraftState,
    private val onDone: (String) -> Unit
) {
    private var pollJob: Job? = null
    private var deadline = 0L

    fun send(itemIds: List<String>, review: TeamShareReview, approvedTargets: Map<String, TeamShareSelection>?) {
        if (state.busy) return
        val selections = state.teamSelections
        ShareSheetLogic.validateTargets(selections)?.let {
            state.error = it
            return
        }
        if (review.warnings.isNotEmpty() && approvedTargets != selections) {
            state.error = "Review the privacy warnings for these recipients before sending."
            return
        }
        if (!review.validTargets(selections) || !review.reviewVersions.keys.containsAll(itemIds)) {
            state.error = "Review the clips and recipients again."
            return
        }
        val targets = ShareSheetLogic.explicitTargets(selections, review.rosters, review.selfUserId)
        state.beginSend()
        pollJob = scope.launch {
            try {
                val submission = repository.sendMultiTeam(
                    targets, itemIds, review.reviewVersions, state.teamMessage,
                    state.undoDelaySecs, review.overrideIds
                )
                deadline = pollDeadline(SystemClock.elapsedRealtime(), state.undoDelaySecs)
                handle(submission)
                poll()
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                state.stop(e.message ?: "Team send failed")
            }
        }
    }

    fun undo() {
        val id = state.pendingUndoId ?: return
        if (state.undoClosed || state.undoing) return
        state.undoing = true
        val previous = pollJob
        previous?.cancel()
        pollJob = scope.launch {
            previous?.join()
            try {
                handle(repository.undoMultiTeam(id), fromUndo = true)
            } catch (e: CancellationException) {
                throw e
            } catch (_: Exception) {
                state.error = "Could not confirm Undo. Checking send status…"
            } finally {
                state.undoing = false
            }
            poll()
        }
    }

    private fun handle(submission: MultiTeamSubmission, fromUndo: Boolean = false) {
        if (state.accept(submission, fromUndo)) onDone(ShareSheetLogic.completionSummary(submission))
    }

    private suspend fun poll() {
        val id = state.pendingUndoId ?: return
        try {
            pollUntilDone(deadline, query = { repository.multiTeamResult(id) }) { handle(it) }
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            state.stop(e.message ?: "Check team history before retrying.")
        }
    }
}

internal fun pollDeadline(nowMs: Long, undoDelaySecs: Int): Long = nowMs + (undoDelaySecs + 30L) * 1_000L

internal suspend fun pollUntilDone(
    deadline: Long,
    query: suspend () -> MultiTeamSubmission,
    now: () -> Long = { SystemClock.elapsedRealtime() },
    waitForPoll: suspend () -> Unit = { delay(400L) },
    accept: (MultiTeamSubmission) -> Unit
) {
    var failures = 0
    while (now() < deadline) {
        waitForPoll()
        val submission = try {
            query()
        } catch (e: CancellationException) {
            throw e
        } catch (_: Exception) {
            if (++failures >= 5) error("Lost contact with the send. Check team history before retrying.")
            continue
        }
        failures = 0
        accept(submission)
        if (!submission.isPending) return
    }
    error("Send status timed out. Check team history before retrying.")
}
