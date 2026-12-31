package org.unisync.android.ui

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.async
import kotlinx.coroutines.runBlocking
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.unisync.android.nativebridge.OtpChannel
import org.unisync.android.nativebridge.OtpInfo
import org.unisync.android.nativebridge.PasteItem
import org.unisync.android.ui.screens.CopiedStackCodec
import org.unisync.android.ui.screens.CopiedStackController
import org.unisync.android.ui.screens.CopiedStackTransport
import org.unisync.android.ui.screens.StackClipboardSink
import org.unisync.android.ui.screens.StackEnqueueAction
import org.unisync.android.ui.screens.StackEntryRef
import org.unisync.android.ui.screens.StackHistorySource
import org.unisync.android.ui.screens.StackMode
import org.unisync.android.ui.screens.StackOps
import org.unisync.android.ui.screens.StackReorderDirection
import org.unisync.android.ui.screens.friendlyUndoLabel
import org.unisync.android.ui.screens.normalizeClipIds
import org.unisync.android.ui.screens.stackOtpTitle
import org.unisync.android.ui.state.ClipFilter
import org.unisync.android.ui.state.ClipKind

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class CopiedStackTest {

    @Test
    fun jsonCodecEncodesAllFifteenStackOperationsMatchingSharedContract() {
        assertEquals("stack.state", StackOps.STATE)
        assertEquals("stack.load", StackOps.LOAD)
        assertEquals("stack.enqueue", StackOps.ENQUEUE)
        assertEquals("stack.remove", StackOps.REMOVE)
        assertEquals("stack.reorder", StackOps.REORDER)
        assertEquals("stack.reverse", StackOps.REVERSE)
        assertEquals("stack.set_mode", StackOps.SET_MODE)
        assertEquals("stack.paste_next", StackOps.PASTE_NEXT)
        assertEquals("stack.peek", StackOps.PEEK)
        assertEquals("stack.join", StackOps.JOIN)
        assertEquals("stack.undo", StackOps.UNDO)
        assertEquals("stack.redo", StackOps.REDO)
        assertEquals("stack.clear", StackOps.CLEAR)
        assertEquals("stack.lock", StackOps.LOCK)
        assertEquals("stack.prune", StackOps.PRUNE)

        val stateArgs = CopiedStackCodec.encodeStateArgs(pruneStale = true)
        assertTrue(stateArgs.getBoolean("prune_stale"))

        val loadArgs = CopiedStackCodec.encodeLoadArgs(
            clipIds = listOf(" clip-a ", "clip-b", "clip-a", ""),
            mode = StackMode.LIFO,
            replace = false,
        )
        val clipIdsArr = loadArgs.getJSONArray("clip_ids")
        assertEquals(2, clipIdsArr.length())
        assertEquals("clip-a", clipIdsArr.getString(0))
        assertEquals("clip-b", clipIdsArr.getString(1))
        assertEquals("lifo", loadArgs.getString("mode"))
        assertFalse(loadArgs.getBoolean("replace"))

        val enqueueArgs = CopiedStackCodec.encodeEnqueueArgs("clip-a", toggle = true)
        assertEquals("clip-a", enqueueArgs.getString("clip_id"))
        assertTrue(enqueueArgs.getBoolean("toggle"))

        val removeArgs = CopiedStackCodec.encodeRemoveArgs(entryId = "stk_1:e2")
        assertEquals("stk_1:e2", removeArgs.getString("entry_id"))
        assertFalse(removeArgs.has("clip_id"))

        val reorderDirArgs = CopiedStackCodec.encodeReorderDirectionArgs(
            direction = StackReorderDirection.NEXT,
            entryId = "stk_1:e3",
        )
        assertEquals("stk_1:e3", reorderDirArgs.getString("entry_id"))
        assertEquals("next", reorderDirArgs.getString("direction"))

        val reorderToIdxArgs = CopiedStackCodec.encodeReorderToIndexArgs(toIndex = 0, clipId = "clip-b")
        assertEquals("clip-b", reorderToIdxArgs.getString("clip_id"))
        assertEquals(0, reorderToIdxArgs.getInt("to_index"))

        val reorderIndicesArgs = CopiedStackCodec.encodeReorderIndicesArgs(fromIndex = 2, toIndex = 0)
        assertEquals(2, reorderIndicesArgs.getInt("from_index"))
        assertEquals(0, reorderIndicesArgs.getInt("to_index"))

        val modeArgs = CopiedStackCodec.encodeSetModeArgs(
            mode = StackMode.FIFO,
            flipMode = true,
            keepItems = true,
            armed = true,
        )
        assertEquals("fifo", modeArgs.getString("mode"))
        assertTrue(modeArgs.getBoolean("flip_mode"))
        assertTrue(modeArgs.getBoolean("keep_items"))
        assertTrue(modeArgs.getBoolean("armed"))

        val pasteArgs = CopiedStackCodec.encodePasteNextArgs(plainTextOnly = true, entryId = "entry-1")
        assertTrue(pasteArgs.getBoolean("plain_text_only"))
        assertEquals("entry-1", pasteArgs.getString("entry_id"))
        assertFalse(pasteArgs.has("consume_otp"))

        val joinArgs = CopiedStackCodec.encodeJoinArgs(separator = ", ", clear = false)
        assertEquals(", ", joinArgs.getString("separator"))
        assertFalse(joinArgs.getBoolean("clear"))

        val clearArgs = CopiedStackCodec.encodeClearArgs(resetSession = true)
        assertTrue(clearArgs.getBoolean("reset_session"))

        val lockArgs = CopiedStackCodec.encodeLockArgs(locked = true, clear = true, reason = "Vault locked")
        assertTrue(lockArgs.getBoolean("locked"))
        assertTrue(lockArgs.getBoolean("clear"))
        assertEquals("Vault locked", lockArgs.getString("reason"))

        assertEquals(0, CopiedStackCodec.encodeReverseArgs().length())
        assertEquals(0, CopiedStackCodec.encodePeekArgs().length())
        assertEquals(0, CopiedStackCodec.encodeUndoArgs().length())
        assertEquals(0, CopiedStackCodec.encodeRedoArgs().length())
        assertEquals(0, CopiedStackCodec.encodePruneArgs().length())

        // Defensive unwrapping supports both direct workspace JSON objects and {ok,data} envelopes.
        val direct = JSONObject().put("state", JSONObject().put("session_id", "stk_direct"))
        assertEquals("stk_direct", CopiedStackCodec.unwrapPayload(direct).getJSONObject("state").getString("session_id"))

        val wrapped = JSONObject()
            .put("ok", true)
            .put("data", JSONObject().put("state", JSONObject().put("session_id", "stk_wrapped")))
        assertEquals("stk_wrapped", CopiedStackCodec.unwrapPayload(wrapped).getJSONObject("state").getString("session_id"))

        var failed = false
        try {
            CopiedStackCodec.unwrapPayload(
                JSONObject().put("ok", false).put("error", "stack_locked: sealed"),
            )
        } catch (e: IllegalStateException) {
            failed = e.message == "stack_locked: sealed"
        }
        assertTrue(failed)
    }

    @Test
    fun jsonCodecDecodesStackStateRedactionsNullablesAndClipKinds() {
        val raw = JSONObject().put(
            "state",
            JSONObject().apply {
                put("session_id", "stk_deadbeef")
                put("armed", true)
                put("locked", false)
                put("lock_reason", JSONObject.NULL)
                put("work_safe", true)
                put("mode", "lifo")
                put("keep_items", true)
                put("count", 3)
                put("cursor_index", 1)
                put("staged_count", 4)
                put("stale_count", 1)
                put("can_undo", true)
                put("can_redo", false)
                put("undo_depth", 2)
                put("redo_depth", 0)
                put("undo_label", "paste_next")
                put("last_staged_at_ms", 1_700_000_005_000L)

                val item1 = syntheticItemJson(
                    entryId = "stk_deadbeef:e1",
                    clipId = "clip-code",
                    position = 1,
                    isNext = false,
                    primaryType = "Text",
                    previewText = "val x = 42",
                    isCodeSnippet = true,
                    codeLanguage = "kotlin",
                    isPinned = true,
                )
                val item2 = syntheticItemJson(
                    entryId = "stk_deadbeef:e2",
                    clipId = "clip-hidden",
                    position = 2,
                    isNext = false,
                    primaryType = "Text",
                    previewText = "SHOULD_NOT_APPEAR",
                    fileName = "secret.txt",
                    workSafeHidden = true,
                )
                val item3 = syntheticItemJson(
                    entryId = "stk_deadbeef:e3",
                    clipId = "clip-stale",
                    position = 3,
                    isNext = false,
                    primaryType = "Unknown",
                    previewText = "DELETED_CONTENT",
                    available = false,
                    stale = true,
                )
                put("items", JSONArray().put(item1).put(item2).put(item3))
                put("next_item", item1)
                put("last_staged", item1)
            },
        )

        val env = CopiedStackCodec.parseStateResponse(raw)
        assertEquals("stk_deadbeef", env.state.sessionId)
        assertTrue(env.state.armed)
        assertFalse(env.state.locked)
        assertNull(env.state.lockReason)
        assertTrue(env.state.workSafe)
        assertEquals(StackMode.LIFO, env.state.mode)
        assertTrue(env.state.keepItems)
        assertEquals(3, env.state.count)
        assertEquals(1, env.state.cursorIndex)
        assertEquals(4, env.state.stagedCount)
        assertEquals(1, env.state.staleCount)
        assertTrue(env.state.canUndo)
        assertFalse(env.state.canRedo)
        assertEquals(2, env.state.undoDepth)
        assertEquals("paste_next", env.state.undoLabel)
        assertEquals("stage", friendlyUndoLabel(env.state.undoLabel))

        // Work Safe hidden and stale items must never retain leaked preview text or file names.
        val codeMeta = requireNotNull(env.liveMetaByEntryId["stk_deadbeef:e1"])
        assertEquals(ClipKind.CODE, codeMeta.clipKind())
        assertEquals("val x = 42", codeMeta.previewText)

        val hiddenMeta = requireNotNull(env.liveMetaByEntryId["stk_deadbeef:e2"])
        assertEquals("", hiddenMeta.previewText)
        assertNull(hiddenMeta.fileName)

        val staleMeta = requireNotNull(env.liveMetaByEntryId["stk_deadbeef:e3"])
        assertEquals("", staleMeta.previewText)
        assertNull(staleMeta.fileName)

        // Defense-in-depth: locked response drops all items, armed flag, and metadata even if present.
        val lockedPayload = JSONObject().put(
            "state",
            JSONObject().apply {
                put("session_id", "stk_locked")
                put("armed", true)
                put("locked", true)
                put("lock_reason", "Biometric lock active")
                put("work_safe", false)
                put("mode", "fifo")
                put("keep_items", false)
                put("count", 2)
                put("items", JSONArray().put(syntheticItemJson("stk_locked:e1", "clip-1", 1, true, "Text", "nope")))
            },
        )
        val lockedEnv = CopiedStackCodec.parseStateResponse(lockedPayload)
        assertTrue(lockedEnv.state.locked)
        assertFalse(lockedEnv.state.armed)
        assertEquals("Biometric lock active", lockedEnv.state.lockReason)
        assertEquals(0, lockedEnv.state.count)
        assertTrue(lockedEnv.state.entries.isEmpty())
        assertTrue(lockedEnv.liveMetaByEntryId.isEmpty())
    }

    @Test
    fun initialIdsSeedingDeduplicatesAndRemainsIdempotentAcrossRecompositions() = runBlocking {
        val clip1 = syntheticClip(id = "clip-1", previewText = "First synthetic clip")
        val clip2 = syntheticClip(id = "clip-2", previewText = "Second synthetic clip")
        val clip3 = syntheticClip(id = "clip-3", previewText = "Third synthetic clip")
        val backend = FakeStackBackendTransport(clips = listOf(clip1, clip2, clip3))
        val sink = FakeClipboardSink()
        val controller = CopiedStackController(backend, sink, FakeHistorySource(listOf(clip1, clip2, clip3)))

        assertEquals(listOf("clip-1", "clip-2"), normalizeClipIds(listOf(" clip-1 ", "clip-2", "CLIP-1", "", "   ")))

        controller.initialize(listOf(" clip-1 ", "clip-2", "clip-1", ""))
        assertEquals(listOf("clip-1", "clip-2"), controller.uiState.value.session.entries.map { it.clipId })
        assertEquals(1, backend.calls.count { it.first == StackOps.LOAD })
        val firstLoadArgs = backend.calls.first { it.first == StackOps.LOAD }.second
        assertFalse(firstLoadArgs.getBoolean("replace"))

        // Recomposition with the exact same initialIds must NOT trigger another stack.load.
        controller.initialize(listOf("clip-1", "clip-2"))
        assertEquals(1, backend.calls.count { it.first == StackOps.LOAD })

        // Manually removing clip-1 and recomposing must NOT re-add clip-1.
        val firstEntry = controller.uiState.value.session.entries.first()
        controller.removeEntry(firstEntry)
        assertEquals(listOf("clip-2"), controller.uiState.value.session.entries.map { it.clipId })

        controller.initialize(listOf("clip-1", "clip-2"))
        assertEquals(1, backend.calls.count { it.first == StackOps.LOAD })
        assertEquals(listOf("clip-2"), controller.uiState.value.session.entries.map { it.clipId })

        // Introducing a genuinely new clip ID seeds ONLY that new ID.
        controller.initialize(listOf("clip-1", "clip-2", "clip-3"))
        assertEquals(2, backend.calls.count { it.first == StackOps.LOAD })
        val secondLoadIds = backend.calls.last { it.first == StackOps.LOAD }.second.getJSONArray("clip_ids")
        assertEquals(1, secondLoadIds.length())
        assertEquals("clip-3", secondLoadIds.getString(0))
        assertEquals(listOf("clip-2", "clip-3"), controller.uiState.value.session.entries.map { it.clipId })
    }

    @Test
    fun pasteNextStagesAcrossFifoLifoPlainTextOtpAndKeepLoopModes() = runBlocking {
        val textClip = syntheticClip(id = "clip-text", primaryType = "Html", previewText = "Hello bold", clipboardHtml = "<b>Hello bold</b>")
        val imgClip = syntheticClip(id = "clip-img", primaryType = "Image", previewText = "", fileName = "diagram.png", totalSizeBytes = 24_576L)
        val otpClip = syntheticClip(
            id = "clip-otp",
            primaryType = "Text",
            previewText = "482910",
            otpInfo = OtpInfo(code = "482910", normalizedCode = "482910", serviceName = "SynthAuth", channel = OtpChannel.SMS, confidence = 99),
            expiresAtMs = 9_999_999_999_999L,
        )
        val allClips = listOf(textClip, imgClip, otpClip)
        val backend = FakeStackBackendTransport(clips = allClips)
        val sink = FakeClipboardSink()
        // Staging must work even when an item is outside the picker's current search window.
        val history = FakeHistorySource(history = listOf(textClip, imgClip))
        val controller = CopiedStackController(backend, sink, history)

        controller.initialize(listOf("clip-text", "clip-img", "clip-otp"))
        assertEquals(StackMode.FIFO, controller.uiState.value.session.mode)
        assertEquals(3, controller.uiState.value.session.count)

        // Stage #1 in FIFO with plainTextOnly = true -> text clip staged as plain text.
        controller.setPlainTextOnly(true)
        controller.pasteNext()
        assertEquals(1, sink.staged.size)
        assertEquals("clip-text", sink.staged[0].id)
        assertTrue(sink.staged[0].plainTextOnly)
        assertFalse(sink.staged[0].isOtp)
        assertEquals(2, controller.uiState.value.session.count)
        assertEquals(1, controller.uiState.value.session.stagedCount)
        assertEquals("clip-text", controller.uiState.value.session.lastStagedEntry?.clipId)

        // Re-copying last staged clip stages without advancing the queue.
        controller.copyLastStagedAgain()
        assertEquals(2, sink.staged.size)
        assertEquals("clip-text", sink.staged[1].id)
        assertEquals(2, controller.uiState.value.session.count)

        // Switch to LIFO -> clip-otp (newest remaining) is now next!
        controller.setMode(StackMode.LIFO)
        assertEquals("clip-otp", controller.uiState.value.session.entries.first().clipId)
        controller.pasteNext()
        assertEquals("clip-otp", sink.staged[2].id)
        assertTrue(sink.staged[2].isOtp)
        assertTrue(backend.calls.any { it.first == StackOps.ACK })

        // Stage last remaining item (image attachment) -> stack auto-disarms.
        controller.setPlainTextOnly(false)
        controller.pasteNext()
        assertEquals("clip-img", sink.staged[3].id)
        assertFalse(sink.staged[3].plainTextOnly)
        assertEquals(0, controller.uiState.value.session.count)
        assertFalse(controller.uiState.value.session.armed)
        assertTrue(sink.messages.any { it.contains("stack complete", ignoreCase = true) })

        // Load two items and enable Keep & Loop -> cycling wraps cleanly without removing entries.
        controller.loadClips(listOf("clip-text", "clip-img"), mode = StackMode.FIFO, replace = true)
        controller.setKeepItems(true)
        assertTrue(controller.uiState.value.session.keepItems)
        assertEquals(0, controller.uiState.value.session.cursorIndex)

        controller.pasteNext()
        assertEquals("clip-text", sink.staged.last().id)
        assertEquals(2, controller.uiState.value.session.count)
        assertEquals(1, controller.uiState.value.session.cursorIndex)

        controller.pasteNext()
        assertEquals("clip-img", sink.staged.last().id)
        assertEquals(2, controller.uiState.value.session.count)
        assertEquals(0, controller.uiState.value.session.cursorIndex)
        assertTrue(sink.messages.any { it.contains("looped", ignoreCase = true) })
    }

    @Test
    fun reorderReverseRemoveAndMultiStepUndoRedoWorkWithSessionScopedIds() = runBlocking {
        val c1 = syntheticClip("clip-1", "Alpha")
        val c2 = syntheticClip("clip-2", "Beta")
        val c3 = syntheticClip("clip-3", "Gamma")
        val backend = FakeStackBackendTransport(clips = listOf(c1, c2, c3))
        val sink = FakeClipboardSink()
        val controller = CopiedStackController(backend, sink, FakeHistorySource(listOf(c1, c2, c3)))

        controller.initialize(listOf("clip-1", "clip-2", "clip-3"))
        val sessionId = controller.uiState.value.session.sessionId
        assertTrue(sessionId.startsWith("stk_"))
        assertTrue(controller.uiState.value.session.entries.all { it.belongsToSession(sessionId) })

        // Move clip-3 to Next (top) -> sends session-scoped entry_id + direction = "next".
        val third = controller.uiState.value.session.entries[2]
        controller.reorderEntry(third, StackReorderDirection.NEXT)
        assertEquals(listOf("clip-3", "clip-1", "clip-2"), controller.uiState.value.session.entries.map { it.clipId })
        val reorderCall = backend.calls.last { it.first == StackOps.REORDER }.second
        assertEquals(third.entryId, reorderCall.getString("entry_id"))
        assertEquals("next", reorderCall.getString("direction"))

        // Move index 0 down -> [clip-1, clip-3, clip-2]
        controller.reorderEntry(controller.uiState.value.session.entries[0], StackReorderDirection.DOWN)
        assertEquals(listOf("clip-1", "clip-3", "clip-2"), controller.uiState.value.session.entries.map { it.clipId })

        // Reverse -> [clip-2, clip-3, clip-1]
        controller.reverseOrder()
        assertEquals(listOf("clip-2", "clip-3", "clip-1"), controller.uiState.value.session.entries.map { it.clipId })

        // Reorder by index (from 2 to 0) -> [clip-1, clip-2, clip-3]
        controller.reorderByIndex(fromIndex = 2, toIndex = 0)
        assertEquals(listOf("clip-1", "clip-2", "clip-3"), controller.uiState.value.session.entries.map { it.clipId })

        // Multi-step Undo + Redo
        assertTrue(controller.uiState.value.session.canUndo)
        controller.undo()
        assertEquals(listOf("clip-2", "clip-3", "clip-1"), controller.uiState.value.session.entries.map { it.clipId })
        assertTrue(controller.uiState.value.session.canRedo)

        controller.undo()
        assertEquals(listOf("clip-1", "clip-3", "clip-2"), controller.uiState.value.session.entries.map { it.clipId })

        controller.redo()
        assertEquals(listOf("clip-2", "clip-3", "clip-1"), controller.uiState.value.session.entries.map { it.clipId })
    }

    @Test
    fun joinAndCopyCombinesTextClipsRespectsKeepModeAndDoesNotRetainJoinedText() = runBlocking {
        val c1 = syntheticClip("clip-1", "Row One")
        val c2 = syntheticClip("clip-2", "Row Two")
        val img = syntheticClip("clip-img", primaryType = "Image", previewText = "", fileName = "shot.png")
        val backend = FakeStackBackendTransport(clips = listOf(c1, c2, img))
        val sink = FakeClipboardSink()
        val controller = CopiedStackController(backend, sink, FakeHistorySource(listOf(c1, c2, img)))

        controller.initialize(listOf("clip-1", "clip-img", "clip-2"))

        // In Keep/Loop mode, default join preserves the queue (clear = false).
        controller.setKeepItems(true)
        controller.joinAndCopy(separator = ", ")
        assertEquals(listOf("Row One, Row Two"), sink.joinedTexts)
        assertEquals(3, controller.uiState.value.session.count)
        assertFalse(backend.calls.last { it.first == StackOps.JOIN }.second.getBoolean("clear"))

        // In normal consume mode, default join removes joined text clips and preserves un-joined non-text clips.
        controller.setKeepItems(false)
        controller.joinAndCopy(separator = "\n")
        assertEquals("Row One\nRow Two", sink.joinedTexts.last())
        assertEquals(listOf("clip-img"), controller.uiState.value.session.entries.map { it.clipId })
        assertTrue(backend.calls.last { it.first == StackOps.JOIN }.second.getBoolean("clear"))
        // Joining when only non-text clips remain reports no joinable text and preserves the queue.
        controller.joinAndCopy(separator = "\n")
        assertEquals(1, controller.uiState.value.session.count)
        assertTrue(sink.rejectCount > 0)
    }

    @Test
    fun ephemeralScopedEntryIdsRotateOnResetAndFallbackSafely() = runBlocking {
        val c1 = syntheticClip("clip-1", "Synthetic A")
        val c2 = syntheticClip("clip-2", "Synthetic B")
        val backend = FakeStackBackendTransport(clips = listOf(c1, c2))
        val sink = FakeClipboardSink()
        val controller = CopiedStackController(backend, sink, FakeHistorySource(listOf(c1, c2)))

        controller.initialize(listOf("clip-1", "clip-2"))
        val oldSessionId = controller.uiState.value.session.sessionId
        val oldEntry = controller.uiState.value.session.entries.first()
        assertTrue(oldEntry.belongsToSession(oldSessionId))
        assertFalse(oldEntry.belongsToSession("stk_other"))
        assertFalse(oldEntry.belongsToSession(""))

        // Clear with session rotation mints a new session_id and invalidates old entry IDs.
        controller.clear(resetSession = true)
        val newSessionId = controller.uiState.value.session.sessionId
        assertNotEquals(oldSessionId, newSessionId)
        assertFalse(oldEntry.belongsToSession(newSessionId))
        assertTrue(controller.liveMeta.value.isEmpty())

        // Re-enqueue clip-1 in new session; passing a stale StackEntryRef from old session falls back to clip_id.
        controller.enqueueClip("clip-1")
        val newEntry = controller.uiState.value.session.entries.single()
        assertTrue(newEntry.belongsToSession(newSessionId))
        assertNotEquals(oldEntry.entryId, newEntry.entryId)

        controller.removeEntry(oldEntry)
        val removeArgs = backend.calls.last { it.first == StackOps.REMOVE }.second
        assertFalse(removeArgs.has("entry_id"))
        assertEquals("clip-1", removeArgs.getString("clip_id"))
        assertEquals(0, controller.uiState.value.session.count)
    }

    @Test
    fun invalidationsDuringReverseScrubBothCachesUntilOneFreshRead() = runBlocking {
        val clips = mutableListOf(syntheticClip("clip-1", "Synthetic first"), syntheticClip("clip-2", "Synthetic second"))
        val backend = FakeStackBackendTransport(clips)
        val controller = CopiedStackController(backend, FakeClipboardSink(), FakeHistorySource(clips))
        controller.initialize(clips.map { it.id })
        controller.openPicker()
        assertEquals(2, controller.liveMeta.value.size)
        assertEquals(2, controller.historyClips.value.size)

        // Hold a response containing clip-1 after the backend has already reversed the queue.
        val release = CompletableDeferred<Unit>()
        backend.onReply = { if (it == StackOps.REVERSE) release.await() }
        val reverse = async(start = CoroutineStart.UNDISPATCHED) { controller.reverseOrder() }
        assertFalse(reverse.isCompleted)
        backend.deleteClip(clips.removeAt(0).id)
        controller.refresh()
        controller.refresh()
        assertTrue(controller.uiState.value.busy)
        assertTrue(controller.liveMeta.value.isEmpty())
        assertTrue(controller.historyClips.value.isEmpty())
        assertEquals(1, backend.calls.count { it.first == StackOps.STATE })

        var stillScrubbed = false
        backend.onStateCall = {
            stillScrubbed = controller.liveMeta.value.isEmpty() && controller.historyClips.value.isEmpty()
        }
        release.complete(Unit)
        reverse.await()
        assertTrue(stillScrubbed)
        assertEquals(2, backend.calls.count { it.first == StackOps.STATE })
        assertFalse(controller.uiState.value.busy)
        val entries = controller.uiState.value.session.entries
        assertEquals(listOf("clip-2", "clip-1"), entries.map { it.clipId })
        assertTrue(entries.last().stale)
        assertFalse(controller.liveMeta.value.values.any { it.previewText == "Synthetic first" })
        assertEquals(listOf("clip-2"), controller.historyClips.value.map { it.id })
    }

    @Test
    fun reorderOvertakingARefreshReloadsHistoryAndDiscardsTheOlderState() = runBlocking {
        val clips = mutableListOf(syntheticClip("clip-1", "Synthetic first"), syntheticClip("clip-2", "Synthetic second"))
        val backend = FakeStackBackendTransport(clips)
        val controller = CopiedStackController(backend, FakeClipboardSink(), FakeHistorySource(clips))
        controller.initialize(clips.map { it.id })
        controller.openPicker()
        backend.onReply = {
            if (it == StackOps.STATE) {
                backend.onReply = null
                backend.deleteClip(clips.removeAt(0).id)
                controller.reorderByIndex(fromIndex = 1, toIndex = 0)
            }
        }
        controller.refresh()
        assertEquals(3, backend.calls.count { it.first == StackOps.STATE })
        val entries = controller.uiState.value.session.entries
        assertEquals(listOf("clip-2", "clip-1"), entries.map { it.clipId })
        assertTrue(entries.last().stale)
        assertEquals(listOf("clip-2"), controller.historyClips.value.map { it.id })
        assertFalse(controller.uiState.value.pickerLoading)
    }

    @Test
    fun bootstrapInvalidationsRefreshAfterSeedingWithoutReplayingTheSelection() = runBlocking {
        val clip = syntheticClip("clip-1", "Synthetic first")
        val backend = FakeStackBackendTransport(listOf(clip))
        val controller = CopiedStackController(backend, FakeClipboardSink(), FakeHistorySource(emptyList()))
        var stillScrubbed = false
        backend.onReply = { operation ->
            if (operation == StackOps.STATE && backend.calls.size == 1) controller.refresh()
            if (operation == StackOps.LOAD) {
                backend.deleteClip(clip.id)
                controller.refresh()
                backend.onStateCall = { stillScrubbed = controller.liveMeta.value.isEmpty() }
            }
        }
        controller.initialize(listOf(clip.id))
        assertEquals(listOf(StackOps.STATE, StackOps.LOAD, StackOps.STATE), backend.calls.map { it.first })
        assertTrue(stillScrubbed)
        assertTrue(controller.uiState.value.session.entries.single().stale)
        assertFalse(controller.uiState.value.loading)
        assertFalse(controller.uiState.value.busy)
        controller.initialize(listOf(clip.id))
        assertEquals(1, backend.calls.count { it.first == StackOps.LOAD })
    }

    @Test
    fun aCopyConfirmedWithoutTheNewQueueIsNotReportedAsFailed() = runBlocking {
        val clip = syntheticClip("clip-1", "Synthetic first")
        val backend = FakeStackBackendTransport(listOf(clip))
        val sink = FakeClipboardSink()
        val controller = CopiedStackController(backend, sink, FakeHistorySource(emptyList()))
        controller.initialize(listOf(clip.id))
        backend.ackReply = JSONObject().put("committed", true).put("warning", "Copied, but the queue wasn't saved")
        controller.pasteNext()
        assertEquals(1, sink.staged.size)
        assertEquals(0, sink.rejectCount)
        assertEquals("Copied, but the queue wasn't saved", sink.messages.last())
        assertEquals(StackOps.STATE, backend.calls.last().first)
        assertEquals(0, controller.uiState.value.session.count)
    }

    @Test
    fun invalidationDuringPasteStillValidatesAndAcknowledgesExactlyOnce() = runBlocking {
        val clip = syntheticClip("clip-1", "Synthetic first")
        val backend = FakeStackBackendTransport(listOf(clip))
        val sink = FakeClipboardSink()
        val controller = CopiedStackController(backend, sink, FakeHistorySource(emptyList()))
        controller.initialize(listOf(clip.id))
        backend.onReply = {
            if (it == StackOps.PASTE_NEXT || it == StackOps.ACK) controller.refresh()
        }
        controller.pasteNext()
        assertEquals(1, sink.staged.size)
        assertEquals(1, controller.uiState.value.session.stagedCount)
        assertEquals(0, controller.uiState.value.session.count)
        assertEquals(
            listOf(StackOps.PASTE_NEXT, StackOps.VALIDATE, StackOps.ACK, StackOps.STATE),
            backend.calls.drop(2).map { it.first },
        )
    }

    @Test
    fun lockSafeClearingScrubsInMemoryStateAndDropsStaleInFlightRefresh() = runBlocking {
        val c1 = syntheticClip("clip-1", "Confidential synthetic text")
        val c2 = syntheticClip("clip-2", "Second synthetic text")
        val backend = FakeStackBackendTransport(clips = listOf(c1, c2))
        val sink = FakeClipboardSink()
        val controller = CopiedStackController(backend, sink, FakeHistorySource(listOf(c1, c2)))

        controller.initialize(listOf("clip-1", "clip-2"))
        controller.openPicker()
        assertTrue(controller.uiState.value.pickerOpen)
        assertEquals(2, controller.liveMeta.value.size)
        assertEquals(2, controller.historyClips.value.size)

        // Start a refresh that suspends while we lock the stack concurrently.
        val refreshStarted = CompletableDeferred<Unit>()
        val allowRefreshReturn = CompletableDeferred<Unit>()
        backend.onStateCall = {
            refreshStarted.complete(Unit)
            allowRefreshReturn.await()
        }
        val staleRefreshJob = async { controller.refresh() }
        refreshStarted.await()

        // Lock while refresh is still in flight -> must scrub all sensitive state immediately!
        backend.onStateCall = null
        controller.setLocked(locked = true, clear = false, reason = "Vault locked")
        assertTrue(controller.uiState.value.session.locked)
        assertEquals("Vault locked", controller.uiState.value.session.lockReason)
        assertFalse(controller.uiState.value.pickerOpen)
        assertEquals("", controller.uiState.value.pickerQuery)
        assertTrue(controller.uiState.value.session.entries.isEmpty())
        assertTrue(controller.liveMeta.value.isEmpty())
        assertTrue(controller.historyClips.value.isEmpty())

        // Now release the earlier in-flight refresh; its unlocked payload MUST be discarded!
        allowRefreshReturn.complete(Unit)
        staleRefreshJob.await()
        assertTrue(controller.uiState.value.session.locked)
        assertTrue(controller.uiState.value.session.entries.isEmpty())
        assertTrue(controller.liveMeta.value.isEmpty())
        assertTrue(controller.historyClips.value.isEmpty())

        // Clearing while locked is allowed and rotates session cleanly without unlocking.
        val lockedSessionBefore = controller.uiState.value.session.sessionId
        controller.clear(resetSession = true)
        assertTrue(controller.uiState.value.session.locked)
        assertNotEquals(lockedSessionBefore, controller.uiState.value.session.sessionId)

        // Unlocking restores clean unlocked state.
        controller.setLocked(locked = false)
        assertFalse(controller.uiState.value.session.locked)
        assertTrue(controller.historyClips.value.isEmpty())

        // Screen disposal scrubs sensitive caches too.
        controller.clearSensitiveInMemoryState()
        assertTrue(controller.liveMeta.value.isEmpty())
        assertTrue(controller.historyClips.value.isEmpty())
    }

    @Test
    fun externalStackLockedErrorAndRecoverableErrorsAreHandledSafely() = runBlocking {
        val c1 = syntheticClip("clip-1", "Synthetic clip")
        val backend = FakeStackBackendTransport(clips = listOf(c1))
        val sink = FakeClipboardSink()
        val controller = CopiedStackController(backend, sink, FakeHistorySource(listOf(c1)))

        controller.initialize(listOf("clip-1"))
        assertEquals(1, controller.uiState.value.session.count)

        // Backend locked externally (e.g., vault auto-lock) before client tapped Paste Next.
        backend.forceLockedExternal(reason = "Auto-locked on idle")
        controller.pasteNext()
        assertTrue(controller.uiState.value.session.locked)
        assertEquals("Auto-locked on idle", controller.uiState.value.session.lockReason)
        assertTrue(controller.liveMeta.value.isEmpty())
        assertTrue(controller.historyClips.value.isEmpty())
        assertNull(controller.uiState.value.error)

        // Unlock and simulate a transient storage error.
        controller.setLocked(locked = false)
        backend.nextError = IllegalStateException("storage_error: temporary busy")
        controller.toggleClipInStack("clip-1")
        assertEquals("temporary busy", controller.uiState.value.error)
        assertTrue(sink.rejectCount > 0)

        // Retry / clearError recovers cleanly.
        controller.clearError()
        assertNull(controller.uiState.value.error)
        controller.refresh()
        assertNull(controller.uiState.value.error)
    }

    @Test
    fun stalePruningPeekAndToggleWorkAccurately() = runBlocking {
        val c1 = syntheticClip("clip-1", "First")
        val c2 = syntheticClip("clip-2", "Second")
        val backend = FakeStackBackendTransport(clips = listOf(c1, c2))
        val sink = FakeClipboardSink()
        val controller = CopiedStackController(backend, sink, FakeHistorySource(listOf(c1, c2)))

        controller.initialize()
        controller.toggleClipInStack("clip-1")
        controller.toggleClipInStack("clip-2")
        assertEquals(2, controller.uiState.value.session.count)

        val peeked = controller.peekNext()
        assertEquals("clip-1", peeked?.nextItem?.ref?.clipId)

        // Delete clip-1 from backend history -> becomes stale -> prune removes it.
        backend.deleteClip("clip-1")
        controller.refresh()
        assertEquals(1, controller.uiState.value.session.staleCount)
        assertTrue(controller.uiState.value.session.entries.first().stale)

        controller.prune()
        assertEquals(0, controller.uiState.value.session.staleCount)
        assertEquals(listOf("clip-2"), controller.uiState.value.session.entries.map { it.clipId })

        // Toggle clip-2 off removes it cleanly.
        controller.toggleClipInStack("clip-2")
        assertEquals(0, controller.uiState.value.session.count)

        // Picker filter updates cleanly.
        controller.updatePickerFilter(ClipFilter.DEV_DESIGN)
        assertEquals(ClipFilter.DEV_DESIGN, controller.uiState.value.pickerFilter)
        assertEquals(StackEnqueueAction.ENQUEUED, StackEnqueueAction.fromWire("enqueued"))
        assertEquals(StackEnqueueAction.UNKNOWN, StackEnqueueAction.fromWire("bogus"))
    }

    @Test
    fun pickerFilterFindsClipsOlderThanTheFirstPage() = runBlocking {
        val history = List(200) { syntheticClip("clip-$it", "Clip $it") }
        val controller = CopiedStackController(
            FakeStackBackendTransport(clips = history), FakeClipboardSink(), FakeHistorySource(history)
        )
        controller.initialize()
        controller.openPicker()
        assertEquals(120, controller.historyClips.value.size)
        controller.updatePickerFilter(ClipFilter.MEDIA)
        assertEquals(200, controller.historyClips.value.size)
        controller.togglePickerPinned()
        assertTrue(controller.uiState.value.pickerPinnedOnly)
        assertEquals(ClipFilter.MEDIA, controller.uiState.value.pickerFilter)
        controller.updatePickerFilter(ClipFilter.ALL)
        assertTrue(controller.uiState.value.pickerPinnedOnly)
        assertEquals(200, controller.historyClips.value.size)
        controller.togglePickerPinned()
        assertFalse(controller.uiState.value.pickerPinnedOnly)
        assertEquals(120, controller.historyClips.value.size)
    }

    @Test
    fun pickerAndQueueTitlesOmitMaskedAndExpiredCodes() {
        val value = "123456"
        assertEquals("Verification code ••••••", stackOtpTitle(value, masked = true, expired = false))
        assertEquals("Expired verification code", stackOtpTitle(value, masked = false, expired = true))
        assertEquals("Verification code", stackOtpTitle(null, masked = false, expired = false))
    }

    @Test
    fun failedWritesPreserveBothTheNextClipAndJoinedQueue() = runBlocking {
        val clip = syntheticClip("clip-test", "Synthetic")
        val backend = FakeStackBackendTransport(clips = listOf(clip))
        val sink = FakeClipboardSink().apply { failWrites = true }
        val controller = CopiedStackController(backend, sink, FakeHistorySource(emptyList()))
        controller.initialize(listOf(clip.id))
        controller.pasteNext()
        controller.joinAndCopy(clear = true)
        assertEquals(2, backend.calls.count { it.first == StackOps.VALIDATE })
        assertFalse(backend.calls.any { it.first == StackOps.ACK })
        assertEquals(1, controller.uiState.value.session.count)
        assertEquals(0, controller.uiState.value.session.stagedCount)
        assertNotNull(controller.uiState.value.error)
        sink.failWrites = false
        controller.pasteNext()
        assertEquals(1, backend.calls.count { it.first == StackOps.ACK })
        assertEquals(0, controller.uiState.value.session.count)
    }

    // =========================================================================
    // Synthetic test doubles (ZERO real clipboard, ZERO disk, ZERO private data)
    // =========================================================================

    internal data class StagedRecord(
        val id: String,
        val plainTextOnly: Boolean,
        val isOtp: Boolean,
    )

    internal class FakeClipboardSink : StackClipboardSink {
        val staged = mutableListOf<StagedRecord>()
        val joinedTexts = mutableListOf<String>()
        val messages = mutableListOf<String>()
        var confirmCount = 0
        var rejectCount = 0

        var failWrites = false

        override suspend fun stageItem(
            record: JSONObject,
            plainTextOnly: Boolean,
            isOtp: Boolean,
            beforeWrite: suspend () -> Unit,
        ) {
            beforeWrite()
            check(!failWrites)
            staged += StagedRecord(record.getString("id"), plainTextOnly, isOtp)
        }

        override fun copyJoinedText(text: String, clipIds: List<String>) {
            check(!failWrites)
            joinedTexts += text
        }

        override fun feedbackConfirm() {
            confirmCount++
        }

        override fun feedbackReject() {
            rejectCount++
        }

        override fun notify(message: String) {
            messages += message
        }
    }

    internal class FakeHistorySource(
        private val history: List<PasteItem>,
    ) : StackHistorySource {
        override suspend fun searchHistory(query: String, limit: Int): List<PasteItem> {
            val clean = query.trim().lowercase()
            return history
                .filter { clean.isEmpty() || it.previewText.lowercase().contains(clean) }
                .take(limit)
        }
    }

    /**
     * In-memory fake mirroring `crates/unisync-ffi/src/workspace/stack.rs`'s exact JSON contract.
     */
    internal class FakeStackBackendTransport(clips: List<PasteItem>) : CopiedStackTransport {
        private data class Entry(val entryId: String, val clipId: String, val enqueuedAtMs: Long)
        private data class Snapshot(
            val action: String,
            val armed: Boolean,
            val mode: StackMode,
            val keepItems: Boolean,
            val cursorIndex: Int,
            val stagedCount: Int,
            val entries: List<Entry>,
            val lastStaged: Entry?,
            val lastStagedAtMs: Long?,
        )

        private val clipsById = LinkedHashMap<String, PasteItem>().apply {
            clips.forEach { put(it.id, it) }
        }
        private var sessionCounter = 1
        private var sessionId = "stk_test0001"
        private var entrySeq = 0
        private var armed = false
        private var locked = false
        private var lockReason: String? = null
        private var mode = StackMode.FIFO
        private var keepItems = false
        private var cursorIndex = 0
        private var stagedCount = 0
        private val entries = mutableListOf<Entry>()
        private var lastStaged: Entry? = null
        private var lastStagedAtMs: Long? = null
        private val undoStack = ArrayDeque<Snapshot>()
        private val redoStack = ArrayDeque<Snapshot>()
        private var clockMs = 1_700_000_000_000L

        val calls = mutableListOf<Pair<String, JSONObject>>()
        var nextError: Throwable? = null
        var ackReply: JSONObject? = null
        var onStateCall: (suspend () -> Unit)? = null
        var onReply: (suspend (String) -> Unit)? = null

        fun deleteClip(clipId: String) {
            clipsById.remove(clipId)
        }

        fun forceLockedExternal(reason: String) {
            locked = true
            lockReason = reason
        }

        private var commit: (() -> Unit)? = null

        override suspend fun call(operation: String, args: JSONObject): JSONObject {
            calls += operation to JSONObject(args.toString())
            nextError?.let { err ->
                nextError = null
                throw err
            }
            if (operation == StackOps.STATE) {
                onStateCall?.invoke()
            }
            val response = when (operation) {
                StackOps.STATE -> JSONObject().put("state", stateJson())
                StackOps.LOAD -> handleLoad(args)
                StackOps.ENQUEUE -> handleEnqueue(args)
                StackOps.REMOVE -> handleRemove(args)
                StackOps.REORDER -> handleReorder(args)
                StackOps.REVERSE -> handleReverse()
                StackOps.SET_MODE -> handleSetMode(args)
                StackOps.PASTE_NEXT -> handlePasteNext(args)
                StackOps.VALIDATE -> {
                    requireUnlocked()
                    check(args.getString("ticket") == "test" && commit != null)
                    JSONObject().put("valid", true)
                }
                StackOps.ACK -> {
                    requireUnlocked()
                    check(args.getString("ticket") == "test")
                    checkNotNull(commit).invoke()
                    commit = null
                    ackReply ?: JSONObject().put("state", stateJson())
                }
                StackOps.PEEK -> handlePeek()
                StackOps.JOIN -> handleJoin(args)
                StackOps.UNDO -> handleUndo()
                StackOps.REDO -> handleRedo()
                StackOps.CLEAR -> handleClear(args)
                StackOps.LOCK -> handleLock(args)
                StackOps.PRUNE -> handlePrune()
                else -> throw IllegalArgumentException("invalid_op: $operation")
            }
            onReply?.invoke(operation)
            return response
        }

        private fun requireUnlocked() {
            if (locked) throw IllegalStateException("stack_locked: ${lockReason ?: "Copied Stack is locked"}")
        }

        private fun popOrder(): List<Entry> =
            if (mode == StackMode.FIFO) entries.toList() else entries.asReversed().toList()

        private fun setFromPopOrder(ordered: List<Entry>) {
            entries.clear()
            if (mode == StackMode.FIFO) entries.addAll(ordered) else entries.addAll(ordered.asReversed())
        }

        private fun pushUndo(action: String) {
            undoStack.addLast(
                Snapshot(
                    action = action,
                    armed = armed,
                    mode = mode,
                    keepItems = keepItems,
                    cursorIndex = cursorIndex,
                    stagedCount = stagedCount,
                    entries = entries.toList(),
                    lastStaged = lastStaged,
                    lastStagedAtMs = lastStagedAtMs,
                ),
            )
            redoStack.clear()
        }

        private fun applySnapshot(snap: Snapshot) {
            armed = snap.armed
            mode = snap.mode
            keepItems = snap.keepItems
            cursorIndex = snap.cursorIndex
            stagedCount = snap.stagedCount
            entries.clear()
            entries.addAll(snap.entries)
            lastStaged = snap.lastStaged
            lastStagedAtMs = snap.lastStagedAtMs
        }

        private fun allocEntry(clipId: String): Entry {
            entrySeq++
            clockMs += 10L
            return Entry(entryId = "$sessionId:e$entrySeq", clipId = clipId, enqueuedAtMs = clockMs)
        }

        private fun rotateSession() {
            sessionCounter++
            sessionId = "stk_test${sessionCounter.toString().padStart(4, '0')}"
            entrySeq = 0
        }

        private fun handleLoad(args: JSONObject): JSONObject {
            requireUnlocked()
            val arr = args.getJSONArray("clip_ids")
            val replace = args.optBoolean("replace", true)
            val reqMode = args.optString("mode").takeIf { it.isNotEmpty() }?.let { StackMode.fromWire(it) }
            pushUndo("load")
            if (reqMode != null) mode = reqMode
            if (replace) {
                entries.clear()
                lastStaged = null
                lastStagedAtMs = null
                cursorIndex = 0
            }
            var loaded = 0
            var dups = 0
            var missing = 0
            val existing = entries.map { it.clipId }.toMutableSet()
            for (i in 0 until arr.length()) {
                val id = arr.getString(i)
                if (id in existing) {
                    dups++
                } else if (id !in clipsById) {
                    missing++
                } else {
                    entries += allocEntry(id)
                    existing += id
                    loaded++
                }
            }
            if (entries.isNotEmpty()) armed = true
            return JSONObject()
                .put("state", stateJson())
                .put("loaded", loaded)
                .put("skipped_duplicates", dups)
                .put("rejected_missing", missing)
                .put("rejected_expired_otps", 0)
                .put("rejected_work_safe", 0)
        }

        private fun handleEnqueue(args: JSONObject): JSONObject {
            requireUnlocked()
            val clipId = args.getString("clip_id")
            val toggle = args.optBoolean("toggle", false)
            val existing = entries.firstOrNull { it.clipId == clipId }
            if (existing != null) {
                if (toggle) {
                    pushUndo("remove")
                    entries.remove(existing)
                    return JSONObject()
                        .put("state", stateJson())
                        .put("action", "dequeued")
                        .put("entry_id", existing.entryId)
                }
                return JSONObject()
                    .put("state", stateJson())
                    .put("action", "already_queued")
                    .put("entry_id", existing.entryId)
            }
            if (clipId !in clipsById) {
                return JSONObject()
                    .put("state", stateJson())
                    .put("action", "rejected_missing")
                    .put("entry_id", JSONObject.NULL)
            }
            pushUndo("enqueue")
            val entry = allocEntry(clipId)
            entries += entry
            armed = true
            return JSONObject()
                .put("state", stateJson())
                .put("action", "enqueued")
                .put("entry_id", entry.entryId)
        }

        private fun handleRemove(args: JSONObject): JSONObject {
            requireUnlocked()
            val eid = args.optString("entry_id").takeIf { it.isNotEmpty() }
            val cid = args.optString("clip_id").takeIf { it.isNotEmpty() }
            val target = if (eid != null) {
                entries.firstOrNull { it.entryId == eid }
            } else {
                entries.firstOrNull { it.clipId == cid }
            }
            val removed = if (target != null) {
                pushUndo("remove")
                entries.remove(target)
                true
            } else {
                false
            }
            return JSONObject().put("state", stateJson()).put("removed", removed)
        }

        private fun handleReorder(args: JSONObject): JSONObject {
            requireUnlocked()
            val ordered = popOrder().toMutableList()
            val eid = args.optString("entry_id").takeIf { it.isNotEmpty() }
            val cid = args.optString("clip_id").takeIf { it.isNotEmpty() }
            val from = when {
                eid != null -> ordered.indexOfFirst { it.entryId == eid }
                cid != null -> ordered.indexOfFirst { it.clipId == cid }
                args.has("from_index") -> args.getInt("from_index")
                else -> -1
            }
            if (from !in ordered.indices) {
                return JSONObject().put("state", stateJson()).put("moved", false)
            }
            val to = if (args.has("to_index")) {
                args.getInt("to_index")
            } else {
                when (args.optString("direction")) {
                    "up" -> (from - 1).coerceAtLeast(0)
                    "down" -> (from + 1).coerceAtMost(ordered.lastIndex)
                    "top" -> 0
                    "bottom" -> ordered.lastIndex
                    "next" -> if (keepItems) cursorIndex % ordered.size else 0
                    else -> from
                }
            }
            if (to !in ordered.indices || from == to) {
                return JSONObject().put("state", stateJson()).put("moved", false)
            }
            pushUndo("reorder")
            val item = ordered.removeAt(from)
            ordered.add(to, item)
            setFromPopOrder(ordered)
            return JSONObject().put("state", stateJson()).put("moved", true)
        }

        private fun handleReverse(): JSONObject {
            requireUnlocked()
            if (entries.size <= 1) return JSONObject().put("state", stateJson()).put("reversed", false)
            pushUndo("reverse")
            setFromPopOrder(popOrder().asReversed())
            cursorIndex = 0
            return JSONObject().put("state", stateJson()).put("reversed", true)
        }

        private fun handleSetMode(args: JSONObject): JSONObject {
            requireUnlocked()
            pushUndo("set_mode")
            if (args.has("mode")) mode = StackMode.fromWire(args.getString("mode"))
            if (args.optBoolean("flip_mode", false)) mode = if (mode == StackMode.FIFO) StackMode.LIFO else StackMode.FIFO
            if (args.has("keep_items")) keepItems = args.getBoolean("keep_items")
            if (args.has("armed")) armed = args.getBoolean("armed")
            cursorIndex = 0
            return JSONObject().put("state", stateJson())
        }

        private fun handlePasteNext(args: JSONObject): JSONObject {
            requireUnlocked()
            val plain = args.optBoolean("plain_text_only", false)
            val ordered = popOrder()
            val recopy = args.has("entry_id")
            if (!recopy && ordered.isEmpty()) {
                return JSONObject()
                    .put("state", stateJson())
                    .put("staged", JSONObject.NULL)
                    .put("plain_text_only", plain)
                    .put("skipped_expired_otps", 0)
                    .put("skipped_stale", 0)
                    .put("skipped_work_safe", 0)
                    .put("auto_disarmed", false)
                    .put("wrapped", false)
            }
            val idx = if (keepItems && ordered.isNotEmpty()) cursorIndex % ordered.size else 0
            val winner = if (recopy) checkNotNull(lastStaged) else ordered[idx]
            val stagedPos = if (keepItems) idx + 1 else 0
            val wrapped = !recopy && keepItems && idx + 1 >= ordered.size
            val autoDisarmed = !recopy && !keepItems && ordered.size == 1
            commit = {
                if (!recopy) {
                    pushUndo("paste_next")
                    clockMs += 100L
                    if (keepItems) {
                        cursorIndex = (idx + 1) % ordered.size
                    } else {
                        entries.remove(winner)
                        cursorIndex = 0
                        if (entries.isEmpty()) armed = false
                    }
                    stagedCount++
                    lastStaged = winner
                    lastStagedAtMs = clockMs
                }
            }
            return JSONObject()
                .put("ticket", "test")
                .put("record", JSONObject().put("id", winner.clipId))
                .put("state", stateJson())
                .put("staged", itemJson(winner, position = stagedPos, isNext = false))
                .put("plain_text_only", plain)
                .put("skipped_expired_otps", 0)
                .put("skipped_stale", 0)
                .put("skipped_work_safe", 0)
                .put("auto_disarmed", autoDisarmed)
                .put("wrapped", wrapped)
        }

        private fun handlePeek(): JSONObject {
            requireUnlocked()
            val state = stateJson()
            return JSONObject()
                .put("state", state)
                .put("next_item", state.opt("next_item") ?: JSONObject.NULL)
        }

        private fun handleJoin(args: JSONObject): JSONObject {
            requireUnlocked()
            val sep = args.optString("separator", "\n")
            val clear = args.optBoolean("clear", true)
            val ordered = popOrder()
            val parts = mutableListOf<String>()
            val ids = mutableListOf<String>()
            var nonText = 0
            val joinedEntryIds = mutableSetOf<String>()
            for (e in ordered) {
                val clip = clipsById[e.clipId] ?: continue
                if (clip.isAttachment || clip.isOtp) {
                    nonText++
                } else {
                    parts += clip.previewText
                    ids += e.clipId
                    joinedEntryIds += e.entryId
                }
            }
            commit = {
                if (clear && parts.isNotEmpty() && entries.isNotEmpty()) {
                    pushUndo("join")
                    entries.removeAll { it.entryId in joinedEntryIds }
                    if (entries.isEmpty()) {
                        lastStaged = null
                        lastStagedAtMs = null
                        armed = false
                    }
                    cursorIndex = 0
                }
            }
            return JSONObject()
                .put("ticket", "test")
                .put("state", stateJson())
                .put("joined_text", parts.joinToString(sep))
                .put("joined_count", parts.size)
                .put("ordered_clip_ids", JSONArray(ids))
                .put("skipped_expired_otps", 0)
                .put("skipped_stale", 0)
                .put("skipped_non_text", nonText)
                .put("skipped_work_safe", 0)
        }

        private fun handleUndo(): JSONObject {
            requireUnlocked()
            val prev = undoStack.removeLastOrNull()
                ?: return JSONObject().put("state", stateJson()).put("undone", false).put("action", JSONObject.NULL)
            redoStack.addLast(
                Snapshot(
                    action = prev.action,
                    armed = armed,
                    mode = mode,
                    keepItems = keepItems,
                    cursorIndex = cursorIndex,
                    stagedCount = stagedCount,
                    entries = entries.toList(),
                    lastStaged = lastStaged,
                    lastStagedAtMs = lastStagedAtMs,
                ),
            )
            applySnapshot(prev)
            return JSONObject().put("state", stateJson()).put("undone", true).put("action", prev.action)
        }

        private fun handleRedo(): JSONObject {
            requireUnlocked()
            val next = redoStack.removeLastOrNull()
                ?: return JSONObject().put("state", stateJson()).put("redone", false).put("action", JSONObject.NULL)
            undoStack.addLast(
                Snapshot(
                    action = next.action,
                    armed = armed,
                    mode = mode,
                    keepItems = keepItems,
                    cursorIndex = cursorIndex,
                    stagedCount = stagedCount,
                    entries = entries.toList(),
                    lastStaged = lastStaged,
                    lastStagedAtMs = lastStagedAtMs,
                ),
            )
            applySnapshot(next)
            return JSONObject().put("state", stateJson()).put("redone", true).put("action", next.action)
        }

        private fun handleClear(args: JSONObject): JSONObject {
            val resetSession = args.optBoolean("reset_session", false)
            if (locked) {
                entries.clear()
                lastStaged = null
                lastStagedAtMs = null
                undoStack.clear()
                redoStack.clear()
                armed = false
                cursorIndex = 0
                stagedCount = 0
                rotateSession()
                return JSONObject().put("state", stateJson()).put("cleared_count", 0)
            }
            val cleared = entries.size
            if (resetSession) {
                entries.clear()
                lastStaged = null
                lastStagedAtMs = null
                undoStack.clear()
                redoStack.clear()
                armed = false
                cursorIndex = 0
                stagedCount = 0
                rotateSession()
            } else {
                if (entries.isNotEmpty()) pushUndo("clear")
                entries.clear()
                lastStaged = null
                lastStagedAtMs = null
                armed = false
                cursorIndex = 0
            }
            return JSONObject().put("state", stateJson()).put("cleared_count", cleared)
        }

        private fun handleLock(args: JSONObject): JSONObject {
            val nextLocked = args.optBoolean("locked", true)
            val clear = args.optBoolean("clear", false)
            val reason = args.optString("reason").takeIf { it.isNotEmpty() }
            locked = nextLocked
            if (locked) {
                lockReason = reason
                if (clear) {
                    entries.clear()
                    lastStaged = null
                    lastStagedAtMs = null
                    undoStack.clear()
                    redoStack.clear()
                    armed = false
                    cursorIndex = 0
                    stagedCount = 0
                    rotateSession()
                }
            } else {
                lockReason = null
            }
            return JSONObject().put("state", stateJson())
        }

        private fun handlePrune(): JSONObject {
            requireUnlocked()
            val staleIds = entries.filter { it.clipId !in clipsById }.map { it.entryId }.toSet()
            if (staleIds.isNotEmpty()) {
                pushUndo("prune")
                entries.removeAll { it.entryId in staleIds }
            }
            return JSONObject()
                .put("state", stateJson())
                .put("pruned_stale", staleIds.size)
                .put("pruned_expired_otps", 0)
        }

        private fun stateJson(): JSONObject {
            if (locked) {
                return JSONObject().apply {
                    put("session_id", sessionId)
                    put("armed", false)
                    put("locked", true)
                    put("lock_reason", lockReason ?: JSONObject.NULL)
                    put("work_safe", false)
                    put("mode", mode.wireValue)
                    put("keep_items", keepItems)
                    put("count", 0)
                    put("cursor_index", 0)
                    put("staged_count", 0)
                    put("stale_count", 0)
                    put("items", JSONArray())
                    put("next_item", JSONObject.NULL)
                    put("last_staged", JSONObject.NULL)
                    put("last_staged_at_ms", JSONObject.NULL)
                    put("can_undo", false)
                    put("can_redo", false)
                    put("undo_depth", 0)
                    put("redo_depth", 0)
                    put("undo_label", JSONObject.NULL)
                }
            }
            val ordered = popOrder()
            val nextIdx = if (ordered.isEmpty()) -1 else if (keepItems) cursorIndex % ordered.size else 0
            val itemsArr = JSONArray()
            var nextItemJson: JSONObject? = null
            var staleCount = 0
            ordered.forEachIndexed { idx, entry ->
                val isNext = idx == nextIdx
                val obj = itemJson(entry, position = idx + 1, isNext = isNext)
                if (obj.getBoolean("stale")) staleCount++
                if (isNext) nextItemJson = obj
                itemsArr.put(obj)
            }
            val lastStagedJson = lastStaged?.let { itemJson(it, position = 0, isNext = false) }
            return JSONObject().apply {
                put("session_id", sessionId)
                put("armed", armed)
                put("locked", false)
                put("lock_reason", JSONObject.NULL)
                put("work_safe", false)
                put("mode", mode.wireValue)
                put("keep_items", keepItems)
                put("count", ordered.size)
                put("cursor_index", if (keepItems && ordered.isNotEmpty()) cursorIndex % ordered.size else 0)
                put("staged_count", stagedCount)
                put("stale_count", staleCount)
                put("items", itemsArr)
                put("next_item", nextItemJson ?: JSONObject.NULL)
                put("last_staged", lastStagedJson ?: JSONObject.NULL)
                put("last_staged_at_ms", lastStagedAtMs ?: JSONObject.NULL)
                put("can_undo", undoStack.isNotEmpty())
                put("can_redo", redoStack.isNotEmpty())
                put("undo_depth", undoStack.size)
                put("redo_depth", redoStack.size)
                put("undo_label", undoStack.lastOrNull()?.action ?: JSONObject.NULL)
            }
        }

        private fun itemJson(entry: Entry, position: Int, isNext: Boolean): JSONObject {
            val clip = clipsById[entry.clipId]
            return if (clip == null) {
                syntheticItemJson(
                    entryId = entry.entryId,
                    clipId = entry.clipId,
                    position = position,
                    isNext = isNext,
                    primaryType = "Unknown",
                    previewText = "",
                    available = false,
                    stale = true,
                )
            } else {
                syntheticItemJson(
                    entryId = entry.entryId,
                    clipId = entry.clipId,
                    position = position,
                    isNext = isNext,
                    primaryType = clip.primaryType,
                    previewText = clip.previewText,
                    fileName = clip.fileName,
                    isCodeSnippet = clip.isCodeSnippet,
                    codeLanguage = clip.codeLanguage,
                    isPinned = clip.isPinned,
                    isOtp = clip.isOtp,
                    expiresAtMs = clip.expiresAtMs,
                    totalSizeBytes = clip.totalSizeBytes,
                )
            }
        }
    }
private fun syntheticClip(
        id: String,
        previewText: String,
        primaryType: String = "Text",
        fileName: String? = null,
        clipboardHtml: String? = null,
        otpInfo: OtpInfo? = null,
        expiresAtMs: Long? = null,
        totalSizeBytes: Long = previewText.length.toLong(),
    ): PasteItem = PasteItem(
        id = id,
        originDeviceId = "dev-synth-1",
        originDeviceName = "Synthetic Phone",
        updatedMs = 1_700_000_000_000L,
        primaryType = primaryType,
        previewText = previewText,
        sourceAppName = "TestApp",
        isCodeSnippet = false,
        codeLanguage = null,
        isPinned = false,
        tags = emptyList(),
        totalSizeBytes = totalSizeBytes,
        fileName = fileName,
        blobCached = true,
        clipboardHtml = clipboardHtml,
        expiresAtMs = expiresAtMs,
        otpInfo = otpInfo,
    )
}

private fun syntheticItemJson(
    entryId: String,
    clipId: String,
    position: Int,
    isNext: Boolean,
    primaryType: String,
    previewText: String,
    fileName: String? = null,
    available: Boolean = true,
    stale: Boolean = false,
    workSafeHidden: Boolean = false,
    isCodeSnippet: Boolean = false,
    codeLanguage: String? = null,
    isPinned: Boolean = false,
    isOtp: Boolean = false,
    isExpired: Boolean = false,
    expiresAtMs: Long? = null,
    totalSizeBytes: Long = previewText.length.toLong(),
): JSONObject = JSONObject().apply {
    put("entry_id", entryId)
    put("clip_id", clipId)
    put("position", position)
    put("is_next", isNext)
    put("enqueued_at_ms", 1_700_000_000_000L)
    put("available", available)
    put("stale", stale)
    put("work_safe_hidden", workSafeHidden)
    put("primary_type", primaryType)
    put("preview_text", previewText)
    put("file_name", fileName ?: JSONObject.NULL)
    put("origin_device_name", "Synthetic Phone")
    put("source_app_name", "TestApp")
    put("is_code_snippet", isCodeSnippet)
    put("code_language", codeLanguage ?: JSONObject.NULL)
    put("is_pinned", isPinned)
    put("is_otp", isOtp)
    put("is_expired", isExpired)
    put("expires_at_ms", expiresAtMs ?: JSONObject.NULL)
    put("total_size_bytes", totalSizeBytes)
}
