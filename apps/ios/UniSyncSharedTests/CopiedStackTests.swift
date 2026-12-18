import Foundation
import XCTest

final class CopiedStackTests: XCTestCase {

    // MARK: - Protocol Encoding & Decoding

    func testCodecEncodesExactProtocolRequestArgsForAllOperations() {
        XCTAssertEqual(CopiedStackOperation.state.rawValue, "stack.state")
        XCTAssertEqual(CopiedStackOperation.load.rawValue, "stack.load")
        XCTAssertEqual(CopiedStackOperation.enqueue.rawValue, "stack.enqueue")
        XCTAssertEqual(CopiedStackOperation.remove.rawValue, "stack.remove")
        XCTAssertEqual(CopiedStackOperation.reorder.rawValue, "stack.reorder")
        XCTAssertEqual(CopiedStackOperation.reverse.rawValue, "stack.reverse")
        XCTAssertEqual(CopiedStackOperation.setMode.rawValue, "stack.set_mode")
        XCTAssertEqual(CopiedStackOperation.pasteNext.rawValue, "stack.paste_next")
        XCTAssertEqual(CopiedStackOperation.peek.rawValue, "stack.peek")
        XCTAssertEqual(CopiedStackOperation.join.rawValue, "stack.join")
        XCTAssertEqual(CopiedStackOperation.undo.rawValue, "stack.undo")
        XCTAssertEqual(CopiedStackOperation.redo.rawValue, "stack.redo")
        XCTAssertEqual(CopiedStackOperation.clear.rawValue, "stack.clear")
        XCTAssertEqual(CopiedStackOperation.lock.rawValue, "stack.lock")
        XCTAssertEqual(CopiedStackOperation.prune.rawValue, "stack.prune")

        let idA = UUID()
        let idB = UUID()

        let stateArgs = CopiedStackCodec.encodeStateArgs(pruneStale: true)
        XCTAssertEqual(stateArgs["prune_stale"] as? Bool, true)

        let loadArgs = CopiedStackCodec.encodeLoadArgs(
            clipIDs: ["  \(idA.uuidString) ", "", idA.uuidString.lowercased(), idB.uuidString],
            mode: .lifo,
            replace: false
        )
        XCTAssertEqual(
            loadArgs["clip_ids"] as? [String],
            [idA.uuidString.lowercased(), idB.uuidString.lowercased()]
        )
        XCTAssertEqual(loadArgs["mode"] as? String, "lifo")
        XCTAssertEqual(loadArgs["replace"] as? Bool, false)

        let enqueueArgs = CopiedStackCodec.encodeEnqueueArgs(clipID: idA.uuidString, toggle: true)
        XCTAssertEqual(enqueueArgs["clip_id"] as? String, idA.uuidString.lowercased())
        XCTAssertEqual(enqueueArgs["toggle"] as? Bool, true)

        let removeEntryArgs = CopiedStackCodec.encodeRemoveArgs(entryID: "stk_demo:e1", clipID: idA.uuidString)
        XCTAssertEqual(removeEntryArgs["entry_id"] as? String, "stk_demo:e1")
        XCTAssertNil(removeEntryArgs["clip_id"])

        let removeClipArgs = CopiedStackCodec.encodeRemoveArgs(clipID: idB.uuidString)
        XCTAssertEqual(removeClipArgs["clip_id"] as? String, idB.uuidString.lowercased())

        let reorderDirArgs = CopiedStackCodec.encodeReorderArgs(entryID: "stk_demo:e2", direction: .next)
        XCTAssertEqual(reorderDirArgs["entry_id"] as? String, "stk_demo:e2")
        XCTAssertEqual(reorderDirArgs["direction"] as? String, "next")

        let reorderIndexArgs = CopiedStackCodec.encodeReorderArgs(entryID: "stk_demo:e2", toIndex: 0)
        XCTAssertEqual(reorderIndexArgs["entry_id"] as? String, "stk_demo:e2")
        XCTAssertEqual(reorderIndexArgs["to_index"] as? Int, 0)

        let reorderPairArgs = CopiedStackCodec.encodeReorderArgs(fromIndex: 2, toIndex: 0)
        XCTAssertEqual(reorderPairArgs["from_index"] as? Int, 2)
        XCTAssertEqual(reorderPairArgs["to_index"] as? Int, 0)

        let modeArgs = CopiedStackCodec.encodeSetModeArgs(mode: .fifo, flipMode: false, keepItems: true, armed: true)
        XCTAssertEqual(modeArgs["mode"] as? String, "fifo")
        XCTAssertEqual(modeArgs["flip_mode"] as? Bool, false)
        XCTAssertEqual(modeArgs["keep_items"] as? Bool, true)
        XCTAssertEqual(modeArgs["armed"] as? Bool, true)

        let pasteArgs = CopiedStackCodec.encodePasteNextArgs(plainTextOnly: true, consumeOtp: true)
        XCTAssertEqual(pasteArgs["plain_text_only"] as? Bool, true)
        XCTAssertEqual(pasteArgs["consume_otp"] as? Bool, true)

        let joinArgs = CopiedStackCodec.encodeJoinArgs(separator: ", ", clear: false)
        XCTAssertEqual(joinArgs["separator"] as? String, ", ")
        XCTAssertEqual(joinArgs["clear"] as? Bool, false)

        let clearArgs = CopiedStackCodec.encodeClearArgs(resetSession: true)
        XCTAssertEqual(clearArgs["reset_session"] as? Bool, true)

        let lockArgs = CopiedStackCodec.encodeLockArgs(locked: true, clear: true, reason: "Vault locked")
        XCTAssertEqual(lockArgs["locked"] as? Bool, true)
        XCTAssertEqual(lockArgs["clear"] as? Bool, true)
        XCTAssertEqual(lockArgs["reason"] as? String, "Vault locked")
    }

    func testCodecDecodesCompleteStackStateAndResponseEnvelopes() throws {
        let clipUUID = UUID().uuidString.lowercased()
        let itemDict: [String: Any] = [
            "entry_id": "stk_synthetic01:e1",
            "clip_id": clipUUID,
            "position": 1,
            "is_next": true,
            "enqueued_at_ms": Int64(1_760_000_000_000),
            "available": true,
            "stale": false,
            "work_safe_hidden": false,
            "primary_type": "Text",
            "preview_text": "Synthetic clip alpha",
            "file_name": NSNull(),
            "origin_device_name": "SynthPhone",
            "source_app_name": "Notes",
            "is_code_snippet": false,
            "code_language": NSNull(),
            "is_pinned": true,
            "is_otp": false,
            "is_expired": false,
            "expires_at_ms": NSNull(),
            "total_size_bytes": Int64(20),
        ]
        let stateDict: [String: Any] = [
            "session_id": "stk_synthetic01",
            "armed": true,
            "locked": false,
            "lock_reason": NSNull(),
            "work_safe": true,
            "mode": "fifo",
            "keep_items": false,
            "count": 1,
            "cursor_index": 0,
            "staged_count": 2,
            "stale_count": 0,
            "items": [itemDict],
            "next_item": itemDict,
            "last_staged": NSNull(),
            "last_staged_at_ms": NSNull(),
            "can_undo": true,
            "can_redo": false,
            "undo_depth": 1,
            "redo_depth": 0,
            "undo_label": "paste_next",
        ]

        let decodedState = try CopiedStackCodec.decode(
            CopiedStackStateResponse.self,
            from: ["state": stateDict]
        ).state

        XCTAssertEqual(decodedState.sessionId, "stk_synthetic01")
        XCTAssertTrue(decodedState.armed)
        XCTAssertFalse(decodedState.locked)
        XCTAssertTrue(decodedState.workSafe)
        XCTAssertEqual(decodedState.mode, .fifo)
        XCTAssertEqual(decodedState.count, 1)
        XCTAssertEqual(decodedState.stagedCount, 2)
        XCTAssertEqual(decodedState.items.first?.entryId, "stk_synthetic01:e1")
        XCTAssertEqual(decodedState.items.first?.clipId, clipUUID)
        XCTAssertEqual(decodedState.items.first?.position, 1)
        XCTAssertEqual(decodedState.items.first?.isNext, true)
        XCTAssertEqual(decodedState.items.first?.sourceAppName, "Notes")
        XCTAssertEqual(decodedState.nextItem?.entryId, "stk_synthetic01:e1")
        XCTAssertNil(decodedState.lastStaged)
        XCTAssertTrue(decodedState.canUndo)
        XCTAssertFalse(decodedState.canRedo)
        XCTAssertEqual(decodedState.undoLabel, "paste_next")
        XCTAssertEqual(decodedState.formattedUndoAction, "Undo Pop")

        let pastePayload: [String: Any] = [
            "state": stateDict,
            "staged": itemDict,
            "plain_text_only": true,
            "skipped_expired_otps": 1,
            "skipped_stale": 0,
            "skipped_work_safe": 0,
            "auto_disarmed": false,
            "wrapped": false,
        ]
        let pasteResponse = try CopiedStackCodec.decode(CopiedStackPasteNextResponse.self, from: pastePayload)
        XCTAssertEqual(pasteResponse.staged?.clipId, clipUUID)
        XCTAssertTrue(pasteResponse.plainTextOnly)
        XCTAssertEqual(pasteResponse.skippedExpiredOtps, 1)
        XCTAssertFalse(pasteResponse.autoDisarmed)
        XCTAssertFalse(pasteResponse.wrapped)

        let joinPayload: [String: Any] = [
            "state": stateDict,
            "joined_text": "alpha\nbeta",
            "joined_count": 2,
            "ordered_clip_ids": [clipUUID],
            "skipped_expired_otps": 0,
            "skipped_stale": 0,
            "skipped_non_text": 1,
            "skipped_work_safe": 0,
        ]
        let joinResponse = try CopiedStackCodec.decode(CopiedStackJoinResponse.self, from: joinPayload)
        XCTAssertEqual(joinResponse.joinedText, "alpha\nbeta")
        XCTAssertEqual(joinResponse.joinedCount, 2)
        XCTAssertEqual(joinResponse.skippedNonText, 1)
    }

    // MARK: - Initial IDs Seeding

    @MainActor
    func testBootstrapSeedsInitialIDsIdempotentlyAndRespectsLock() async {
        let clipA = SyntheticClip.make(text: "Synthetic item A")
        let clipB = SyntheticClip.make(text: "Synthetic item B")
        let backend = SyntheticStackBackend(clips: [clipA, clipB])
        let controller = CopiedStackController(transport: backend.makeTransport())

        // First bootstrap calls stack.state then stack.load(replace: false)
        await controller.bootstrap(initialIDs: [clipA.id.uppercased(), clipB.id, clipA.id])
        XCTAssertEqual(controller.state.count, 2)
        XCTAssertEqual(controller.state.items.map(\.clipId), [clipA.id, clipB.id])
        XCTAssertEqual(backend.recordedOps, ["stack.state", "stack.load"])
        XCTAssertEqual(backend.lastArgs["replace"] as? Bool, false)

        // Second bootstrap with identical IDs is idempotent (no duplicate stack.load)
        await controller.bootstrap(initialIDs: [clipA.id, clipB.id])
        XCTAssertEqual(backend.recordedOps, ["stack.state", "stack.load", "stack.state"])
        XCTAssertEqual(controller.state.count, 2)

        // When locked before bootstrap, initialIDs must NOT be loaded
        let lockedBackend = SyntheticStackBackend(clips: [clipA, clipB])
        lockedBackend.locked = true
        lockedBackend.lockReason = "Vault locked"
        let lockedController = CopiedStackController(transport: lockedBackend.makeTransport())

        await lockedController.bootstrap(initialIDs: [clipA.id])
        XCTAssertTrue(lockedController.state.locked)
        XCTAssertEqual(lockedController.state.count, 0)
        XCTAssertEqual(lockedBackend.recordedOps, ["stack.state"])
    }

    // MARK: - Paste Next Across Modes (FIFO, LIFO, Keep/Loop)

    @MainActor
    func testPasteNextAcrossFifoLifoAndKeepLoopModes() async {
        let clip1 = SyntheticClip.make(text: "First synthetic clip")
        let clip2 = SyntheticClip.make(text: "Second synthetic clip")
        let clip3 = SyntheticClip.make(text: "Third synthetic clip")
        let backend = SyntheticStackBackend(clips: [clip1, clip2, clip3])
        let controller = CopiedStackController(transport: backend.makeTransport())

        // 1. FIFO pop mode: 1 -> 2 -> 3
        await controller.load(clipIDs: [clip1.id, clip2.id, clip3.id], mode: .fifo, replace: true)
        XCTAssertEqual(controller.state.mode, .fifo)
        XCTAssertEqual(controller.state.items.map(\.clipId), [clip1.id, clip2.id, clip3.id])

        let fifoFirst = await controller.pasteNext(plainTextOnly: true, consumeOtp: false)
        XCTAssertEqual(fifoFirst?.staged?.clipId, clip1.id)
        XCTAssertEqual(fifoFirst?.plainTextOnly, true)
        XCTAssertEqual(controller.state.count, 2)
        XCTAssertEqual(controller.state.stagedCount, 1)
        XCTAssertEqual(controller.state.lastStaged?.clipId, clip1.id)

        // 2. Switch to LIFO mode on remaining [2, 3] -> active order becomes [3, 2]
        await controller.setMode(mode: .lifo)
        XCTAssertEqual(controller.state.mode, .lifo)
        XCTAssertEqual(controller.state.nextItem?.clipId, clip3.id)

        let lifoFirst = await controller.pasteNext()
        XCTAssertEqual(lifoFirst?.staged?.clipId, clip3.id)
        XCTAssertEqual(controller.state.count, 1)

        let lifoLast = await controller.pasteNext()
        XCTAssertEqual(lifoLast?.staged?.clipId, clip2.id)
        XCTAssertEqual(lifoLast?.autoDisarmed, true)
        XCTAssertEqual(controller.state.count, 0)
        XCTAssertFalse(controller.state.armed)

        // 3. Keep / Loop mode: keeps clips and wraps back to slot 0
        await controller.load(clipIDs: [clip1.id, clip2.id], mode: .fifo, replace: true)
        await controller.setMode(keepItems: true)
        XCTAssertTrue(controller.state.keepItems)

        let loop1 = await controller.pasteNext()
        XCTAssertEqual(loop1?.staged?.clipId, clip1.id)
        XCTAssertEqual(loop1?.wrapped, false)
        XCTAssertEqual(controller.state.count, 2)
        XCTAssertEqual(controller.state.cursorIndex, 1)

        let loop2 = await controller.pasteNext()
        XCTAssertEqual(loop2?.staged?.clipId, clip2.id)
        XCTAssertEqual(loop2?.wrapped, true)
        XCTAssertEqual(controller.state.count, 2)
        XCTAssertEqual(controller.state.cursorIndex, 0)
    }

    // MARK: - Reorder, Reverse, Remove & Ephemeral Entry IDs

    @MainActor
    func testReorderReverseRemoveAndSessionScopedEntryIDs() async throws {
        let clipA = SyntheticClip.make(text: "Clip A")
        let clipB = SyntheticClip.make(text: "Clip B")
        let clipC = SyntheticClip.make(text: "Clip C")
        let backend = SyntheticStackBackend(clips: [clipA, clipB, clipC])
        let controller = CopiedStackController(transport: backend.makeTransport())

        await controller.load(clipIDs: [clipA.id, clipB.id, clipC.id], mode: .fifo, replace: true)
        let session = controller.state.sessionId
        XCTAssertTrue(session.hasPrefix("stk_"))
        for item in controller.state.items {
            XCTAssertTrue(item.entryId.hasPrefix("\(session):e"))
        }

        let entryC = try XCTUnwrap(controller.state.items.last?.entryId)
        // Move C to top ("next") -> [C, A, B]
        let movedTop = await controller.reorder(entryID: entryC, direction: .next)
        XCTAssertEqual(movedTop?.moved, true)
        XCTAssertEqual(controller.state.items.map(\.clipId), [clipC.id, clipA.id, clipB.id])

        // Move C down -> [A, C, B]
        let movedDown = await controller.reorder(entryID: entryC, direction: .down)
        XCTAssertEqual(movedDown?.moved, true)
        XCTAssertEqual(controller.state.items.map(\.clipId), [clipA.id, clipC.id, clipB.id])

        // Index drag reorder: move index 2 (B) -> index 0 -> [B, A, C]
        let movedIndex = await controller.reorder(fromIndex: 2, toIndex: 0)
        XCTAssertEqual(movedIndex?.moved, true)
        XCTAssertEqual(controller.state.items.map(\.clipId), [clipB.id, clipA.id, clipC.id])

        // Reverse order -> [C, A, B]
        let reversed = await controller.reverseOrder()
        XCTAssertEqual(reversed?.reversed, true)
        XCTAssertEqual(controller.state.items.map(\.clipId), [clipC.id, clipA.id, clipB.id])

        // Remove middle entry via ephemeral session-scoped entry_id
        XCTAssertEqual(controller.state.items.count, 3)
        let entryA = controller.state.items[1].entryId
        let removed = await controller.remove(entryID: entryA)
        XCTAssertEqual(removed?.removed, true)
        XCTAssertEqual(controller.state.items.map(\.clipId), [clipC.id, clipB.id])
    }

    // MARK: - Undo, Redo & Join

    @MainActor
    func testUndoRedoAndJoinAll() async {
        let clipA = SyntheticClip.make(text: "Line One")
        let clipB = SyntheticClip.make(text: "Line Two")
        let backend = SyntheticStackBackend(clips: [clipA, clipB])
        let controller = CopiedStackController(transport: backend.makeTransport())

        await controller.load(clipIDs: [clipA.id, clipB.id], mode: .fifo, replace: true)

        // Pop A, then undo pop -> A restored to top
        _ = await controller.pasteNext()
        XCTAssertEqual(controller.state.items.map(\.clipId), [clipB.id])
        XCTAssertTrue(controller.state.canUndo)
        XCTAssertEqual(controller.state.undoLabel, "paste_next")

        let undoPop = await controller.undo()
        XCTAssertEqual(undoPop?.undone, true)
        XCTAssertEqual(controller.state.items.map(\.clipId), [clipA.id, clipB.id])
        XCTAssertTrue(controller.state.canRedo)

        let redoPop = await controller.redo()
        XCTAssertEqual(redoPop?.redone, true)
        XCTAssertEqual(controller.state.items.map(\.clipId), [clipB.id])

        // Undo back to [A, B], then test Join All
        _ = await controller.undo()
        let joined = await controller.joinAll(separator: ", ", clear: true)
        XCTAssertEqual(joined?.joinedText, "Line One, Line Two")
        XCTAssertEqual(joined?.joinedCount, 2)
        XCTAssertEqual(controller.state.count, 0)

        // Clear/Join is undoable
        let undoJoin = await controller.undo()
        XCTAssertEqual(undoJoin?.undone, true)
        XCTAssertEqual(controller.state.count, 2)
    }

    // MARK: - Lock-Safe Clearing, Session Rotation & Error Handling

    @MainActor
    func testLockSafeClearingRedactsInMemoryStateAndRotatesSession() async {
        let clipA = SyntheticClip.make(text: "Sensitive synthetic entry")
        let backend = SyntheticStackBackend(clips: [clipA])
        let controller = CopiedStackController(transport: backend.makeTransport())

        await controller.load(clipIDs: [clipA.id], mode: .fifo, replace: true)
        let originalSession = controller.state.sessionId
        XCTAssertEqual(controller.state.count, 1)

        // Locking redacts everything in memory and clears transient notices
        await controller.setLocked(true, clear: false, reason: "Biometric lock active")
        XCTAssertTrue(controller.state.locked)
        XCTAssertEqual(controller.state.lockReason, "Biometric lock active")
        XCTAssertEqual(controller.state.count, 0)
        XCTAssertTrue(controller.state.items.isEmpty)
        XCTAssertNil(controller.state.nextItem)
        XCTAssertNil(controller.state.lastStaged)
        XCTAssertFalse(controller.state.canUndo)
        XCTAssertFalse(controller.state.canRedo)
        XCTAssertNil(controller.notice)

        // Mutating ops while locked fail with typed `.locked` error and leak nothing
        let blockedPop = await controller.pasteNext()
        XCTAssertNil(blockedPop)
        XCTAssertEqual(controller.lastError?.isLocked, true)
        XCTAssertTrue(controller.state.items.isEmpty)

        // Clear with reset_session: true is allowed while locked and rotates session_id
        let clearedWhileLocked = await controller.clear(resetSession: true)
        XCTAssertNotNil(clearedWhileLocked)
        XCTAssertNotEqual(controller.state.sessionId, originalSession)
        XCTAssertTrue(controller.state.locked)

        // Unlock after clear shows empty queue under the fresh session
        await controller.setLocked(false)
        XCTAssertFalse(controller.state.locked)
        XCTAssertEqual(controller.state.count, 0)
        XCTAssertNotEqual(controller.state.sessionId, originalSession)
    }

    func testClientDefenseInDepthRedactsLockedSnapshotEvenIfItemsPresent() {
        let leakedItem = CopiedStackItem(
            entryId: "stk_1:e1",
            clipId: UUID().uuidString.lowercased(),
            position: 1,
            isNext: true,
            enqueuedAtMs: 1_760_000_000_000,
            previewText: "Should never remain visible"
        )
        let rawLocked = CopiedStackState(
            sessionId: "stk_1",
            armed: true,
            locked: true,
            lockReason: "Locked",
            workSafe: false,
            mode: .fifo,
            keepItems: false,
            count: 1,
            cursorIndex: 0,
            stagedCount: 3,
            staleCount: 1,
            items: [leakedItem],
            nextItem: leakedItem,
            lastStaged: leakedItem,
            lastStagedAtMs: 1_760_000_000_000,
            canUndo: true,
            canRedo: true,
            undoDepth: 2,
            redoDepth: 1,
            undoLabel: "paste_next"
        )

        let redacted = rawLocked.redactedIfLocked()
        XCTAssertTrue(redacted.locked)
        XCTAssertFalse(redacted.armed)
        XCTAssertEqual(redacted.count, 0)
        XCTAssertEqual(redacted.stagedCount, 0)
        XCTAssertEqual(redacted.staleCount, 0)
        XCTAssertTrue(redacted.items.isEmpty)
        XCTAssertNil(redacted.nextItem)
        XCTAssertNil(redacted.lastStaged)
        XCTAssertNil(redacted.lastStagedAtMs)
        XCTAssertFalse(redacted.canUndo)
        XCTAssertFalse(redacted.canRedo)
        XCTAssertEqual(redacted.undoDepth, 0)
        XCTAssertEqual(redacted.redoDepth, 0)
        XCTAssertNil(redacted.undoLabel)
    }

    @MainActor
    func testErrorParsingAndBackendLockErrorRedactsControllerImmediately() async {
        XCTAssertEqual(
            CopiedStackError.parseWireMessage("stack_locked: Vault locked"),
            .locked("Vault locked")
        )
        XCTAssertEqual(
            CopiedStackError.parseWireMessage("invalid_op: Unknown action"),
            .invalidOperation("Unknown action")
        )
        XCTAssertEqual(
            CopiedStackError.parseWireMessage("invalid_args: Missing clip_id"),
            .invalidArguments("Missing clip_id")
        )
        XCTAssertEqual(
            CopiedStackError.parseWireMessage("storage_error: Engine closed"),
            .storage("Engine closed")
        )

        let clipA = SyntheticClip.make(text: "Clip before unexpected lock")
        let backend = SyntheticStackBackend(clips: [clipA])
        let controller = CopiedStackController(transport: backend.makeTransport())
        await controller.load(clipIDs: [clipA.id], replace: true)
        XCTAssertEqual(controller.state.count, 1)

        // Simulate vault locking out-of-band before next op
        backend.locked = true
        backend.lockReason = "Session locked"
        let res = await controller.pasteNext()
        XCTAssertNil(res)
        XCTAssertTrue(controller.state.locked)
        XCTAssertTrue(controller.state.items.isEmpty)
        XCTAssertEqual(controller.lastError, .locked("Session locked"))
    }

    func testLiveClipResolutionMatchesLowercaseRustUUIDAgainstSwiftUUID() {
        let clipUUID = UUID()
        let syntheticItem = PasteItem(
            id: clipUUID,
            type: .plainText,
            text: "Synthetic live payload",
            sourceDevice: "SynthMac"
        )
        let otpUUID = UUID()
        let syntheticOtp = PasteItem(
            id: otpUUID,
            type: .plainText,
            text: "123456",
            otpInfo: OtpInfo(code: "123456", serviceName: "SyntheticSvc", channel: .shortcut)
        )

        let stackEntry = CopiedStackItem(
            entryId: "stk_a:e1",
            clipId: clipUUID.uuidString.lowercased(),
            position: 1,
            isNext: true,
            enqueuedAtMs: 1_760_000_000_000,
            previewText: "Synthetic live payload"
        )
        let otpEntry = CopiedStackItem(
            entryId: "stk_a:e2",
            clipId: otpUUID.uuidString.lowercased(),
            position: 2,
            isNext: false,
            enqueuedAtMs: 1_760_000_000_000,
            isOtp: true
        )

        let resolvedClip = CopiedStackCodec.resolveLiveClip(
            for: stackEntry,
            in: [syntheticItem],
            activeOtps: [syntheticOtp]
        )
        XCTAssertEqual(resolvedClip?.id, clipUUID)

        let resolvedOtp = CopiedStackCodec.resolveLiveClip(
            for: otpEntry,
            in: [syntheticItem],
            activeOtps: [syntheticOtp]
        )
        XCTAssertEqual(resolvedOtp?.id, otpUUID)
    }

    // MARK: - Visibility (`require_visible`), Space/Work Safe Redaction & Store Sync Refresh

    func testAvailabilityClassificationAndRedactionForSpaceScopeWorkSafeExpiredAndDeleted() {
        let clipUUID = UUID()
        let liveItem = PasteItem(
            id: clipUUID,
            type: .plainText,
            text: "Synthetic live text",
            sourceDevice: "SynthMac"
        )

        let visibleItem = CopiedStackItem(
            entryId: "stk_vis:e1",
            clipId: clipUUID.uuidString.lowercased(),
            position: 1,
            isNext: true,
            enqueuedAtMs: 1_760_000_000_000,
            available: true,
            stale: false,
            workSafeHidden: false,
            previewText: "Synthetic live text"
        )
        XCTAssertTrue(visibleItem.isStageable)
        XCTAssertEqual(visibleItem.availability(workSafe: false), .available)
        XCTAssertEqual(
            CopiedStackCodec.resolveLiveClip(for: visibleItem, in: [liveItem])?.id,
            clipUUID
        )

        // Work Safe hidden (with available: false under require_visible)
        let workSafeItem = CopiedStackItem(
            entryId: "stk_vis:e2",
            clipId: clipUUID.uuidString.lowercased(),
            position: 2,
            isNext: true,
            enqueuedAtMs: 1_760_000_000_000,
            available: false,
            stale: false,
            workSafeHidden: true,
            previewText: "Leaked preview should be stripped",
            fileName: "secret.txt",
            sourceAppName: "Notes",
            codeLanguage: "swift"
        )
        XCTAssertFalse(workSafeItem.isStageable)
        XCTAssertEqual(workSafeItem.availability(workSafe: true), .hiddenByWorkSafe)
        XCTAssertEqual(workSafeItem.availability(workSafe: false), .hiddenBySpaceScope)
        XCTAssertNil(CopiedStackCodec.resolveLiveClip(for: workSafeItem, in: [liveItem]))

        // Out-of-current-Space-scope (available: false, stale: false, workSafeHidden: false)
        let spaceHiddenItem = CopiedStackItem(
            entryId: "stk_vis:e3",
            clipId: clipUUID.uuidString.lowercased(),
            position: 3,
            isNext: false,
            enqueuedAtMs: 1_760_000_000_000,
            available: false,
            stale: false,
            workSafeHidden: false,
            previewText: "Should not remain"
        )
        XCTAssertFalse(spaceHiddenItem.isStageable)
        XCTAssertEqual(spaceHiddenItem.availability(workSafe: false), .hiddenBySpaceScope)
        XCTAssertEqual(spaceHiddenItem.availability(workSafe: true), .hiddenByWorkSafe)
        XCTAssertNil(CopiedStackCodec.resolveLiveClip(for: spaceHiddenItem, in: [liveItem]))

        // Expired item
        let expiredItem = CopiedStackItem(
            entryId: "stk_vis:e4",
            clipId: clipUUID.uuidString.lowercased(),
            position: 4,
            isNext: false,
            enqueuedAtMs: 1_760_000_000_000,
            available: false,
            stale: false,
            workSafeHidden: false,
            previewText: "999888",
            isOtp: true,
            isExpired: true
        )
        XCTAssertFalse(expiredItem.isStageable)
        XCTAssertEqual(expiredItem.availability(workSafe: false), .expired)
        XCTAssertNil(CopiedStackCodec.resolveLiveClip(for: expiredItem, in: [liveItem]))

        // Deleted / locally tombstoned item
        let deletedItem = CopiedStackItem(
            entryId: "stk_vis:e5",
            clipId: clipUUID.uuidString.lowercased(),
            position: 5,
            isNext: false,
            enqueuedAtMs: 1_760_000_000_000,
            available: false,
            stale: true,
            workSafeHidden: false,
            previewText: "Deleted text"
        )
        XCTAssertFalse(deletedItem.isStageable)
        XCTAssertEqual(deletedItem.availability(workSafe: false), .unavailableOrDeleted)
        XCTAssertNil(CopiedStackCodec.resolveLiveClip(for: deletedItem, in: [liveItem]))

        // Defense-in-depth state sanitization strips preview metadata on non-stageable items
        let rawState = CopiedStackState(
            sessionId: "stk_vis",
            armed: true,
            locked: false,
            lockReason: nil,
            workSafe: true,
            mode: .fifo,
            keepItems: false,
            count: 2,
            cursorIndex: 0,
            stagedCount: 1,
            staleCount: 1,
            items: [workSafeItem, deletedItem],
            nextItem: workSafeItem,
            lastStaged: deletedItem,
            lastStagedAtMs: 1_760_000_000_500,
            canUndo: false,
            canRedo: false,
            undoDepth: 0,
            redoDepth: 0,
            undoLabel: nil
        )
        let sanitized = rawState.sanitizedForVisibility()
        XCTAssertNil(sanitized.nextItem)
        XCTAssertEqual(sanitized.items[0].previewText, "")
        XCTAssertNil(sanitized.items[0].fileName)
        XCTAssertNil(sanitized.items[0].sourceAppName)
        XCTAssertNil(sanitized.items[0].codeLanguage)
        XCTAssertFalse(sanitized.items[0].isNext)
        XCTAssertEqual(sanitized.items[1].previewText, "")
        XCTAssertEqual(sanitized.lastStaged?.previewText, "")
        XCTAssertFalse(sanitized.lastStaged?.isStageable ?? true)
    }

    @MainActor
    func testStoreSyncRefreshTransitionsVisibilityWithoutRacingBootstrapOrMutations() async {
        let clipWork = SyntheticClip.make(text: "Synthetic work clip")
        let clipPersonal = SyntheticClip.make(text: "Synthetic personal clip")
        let backend = SyntheticStackBackend(clips: [clipWork, clipPersonal])
        let controller = CopiedStackController(transport: backend.makeTransport())

        // 1. Store sync refresh before initial bootstrap is ignored (never races initialIDs)
        let skippedBeforeBootstrap = await controller.refreshForStoreSync()
        XCTAssertFalse(skippedBeforeBootstrap)
        XCTAssertTrue(backend.recordedOps.isEmpty)

        // 2. Bootstrap with initialIDs succeeds cleanly
        await controller.bootstrap(initialIDs: [clipPersonal.id, clipWork.id])
        XCTAssertEqual(controller.state.count, 2)
        XCTAssertEqual(controller.state.nextItem?.clipId, clipPersonal.id)
        XCTAssertEqual(controller.state.items[0].previewText, "Synthetic personal clip")

        // 3. Simulate Spaces / Work Safe toggle hiding personal clip (require_visible -> unavailable)
        backend.workSafe = true
        backend.hiddenClipIDs.insert(clipPersonal.id)
        let didRefresh = await controller.refreshForStoreSync()
        XCTAssertTrue(didRefresh)
        XCTAssertTrue(controller.state.workSafe)
        XCTAssertEqual(controller.state.items[0].available, false)
        XCTAssertEqual(controller.state.items[0].workSafeHidden, true)
        XCTAssertEqual(controller.state.items[0].previewText, "")
        XCTAssertEqual(controller.state.items[0].availability(workSafe: true), .hiddenByWorkSafe)
        XCTAssertEqual(controller.state.nextItem?.clipId, clipWork.id)

        // 4. Simulate backup.restore deleting clipWork -> stale & redacted on next store sync refresh
        backend.deletedClipIDs.insert(clipWork.id)
        let refreshedAfterRestore = await controller.refreshForStoreSync()
        XCTAssertTrue(refreshedAfterRestore)
        XCTAssertEqual(controller.state.items[1].stale, true)
        XCTAssertEqual(controller.state.items[1].available, false)
        XCTAssertEqual(controller.state.items[1].previewText, "")
        XCTAssertNil(controller.state.nextItem)

        // 5. Verify storeSyncFingerprint changes when live store items mutate
        let id1 = UUID()
        let id2 = UUID()
        let t0 = Date(timeIntervalSince1970: 1_760_000_000)
        let item1 = PasteItem(id: id1, type: .plainText, text: "Alpha", createdAt: t0, updatedAt: t0)
        let item2 = PasteItem(id: id2, type: .plainText, text: "Beta", createdAt: t0, updatedAt: t0)
        let fpInitial = CopiedStackCodec.storeSyncFingerprint(items: [item1, item2], activeOtps: [])
        let fpAfterDelete = CopiedStackCodec.storeSyncFingerprint(items: [item1], activeOtps: [])
        XCTAssertNotEqual(fpInitial, fpAfterDelete)

        // 6. Stale in-flight refreshForStoreSync must never overwrite a concurrent lock
        let racingBackend = SyntheticStackBackend(clips: [clipWork])
        let gate = RefreshGate()
        let racingController = CopiedStackController(transport: { op, args in
            if op == "stack.state", gate.nextStateCallNumber() == 2 {
                let snapshot = try await racingBackend.makeTransport()(op, args)
                gate.signalEntered()
                await gate.waitForRelease()
                return snapshot
            }
            return try await racingBackend.makeTransport()(op, args)
        })
        await racingController.bootstrap(initialIDs: [clipWork.id])
        XCTAssertFalse(racingController.state.locked)
        XCTAssertEqual(racingController.state.count, 1)

        let refreshTask = Task { await racingController.refreshForStoreSync() }
        await gate.waitForEntered()
        racingController.applyLocalLockRedaction(reason: "Locked mid-refresh")
        XCTAssertTrue(racingController.state.locked)

        gate.release()
        let appliedStale = await refreshTask.value
        XCTAssertFalse(appliedStale)
        XCTAssertTrue(racingController.state.locked)
        XCTAssertTrue(racingController.state.items.isEmpty)
    }
}

// MARK: - Synthetic In-Memory Stack Backend (No Real Clipboard / No Persistence)

@MainActor
private final class RefreshGate {
    private var stateCallCount = 0
    private var didEnter = false
    private var isReleased = false
    private var enterWaiter: CheckedContinuation<Void, Never>?
    private var releaseWaiter: CheckedContinuation<Void, Never>?

    func nextStateCallNumber() -> Int {
        stateCallCount += 1
        return stateCallCount
    }

    func signalEntered() {
        didEnter = true
        if let waiter = enterWaiter {
            enterWaiter = nil
            waiter.resume()
        }
    }

    func waitForEntered() async {
        if didEnter { return }
        await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
            MainActor.assumeIsolated {
                if self.didEnter {
                    continuation.resume()
                } else {
                    self.enterWaiter = continuation
                }
            }
        }
    }

    func waitForRelease() async {
        if isReleased { return }
        await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
            MainActor.assumeIsolated {
                if self.isReleased {
                    continuation.resume()
                } else {
                    self.releaseWaiter = continuation
                }
            }
        }
    }

    func release() {
        isReleased = true
        if let waiter = releaseWaiter {
            releaseWaiter = nil
            waiter.resume()
        }
    }
}

private struct SyntheticClip {
    let id: String
    let text: String
    let primaryType: String
    let deviceName: String

    static func make(
        text: String,
        primaryType: String = "Text",
        deviceName: String = "SynthDevice"
    ) -> SyntheticClip {
        SyntheticClip(
            id: UUID().uuidString.lowercased(),
            text: text,
            primaryType: primaryType,
            deviceName: deviceName
        )
    }
}

@MainActor
private final class SyntheticStackBackend {
    private struct Entry {
        let entryId: String
        let clipId: String
        let enqueuedAtMs: Int64
    }

    private struct Snapshot {
        let entries: [Entry]
        let mode: CopiedStackMode
        let keepItems: Bool
        let armed: Bool
        let cursorIndex: Int
        let stagedCount: Int
        let lastStaged: Entry?
        let label: String
    }

    private struct WireError: LocalizedError {
        let message: String
        var errorDescription: String? { message }
    }

    private let clipsByID: [String: SyntheticClip]
    private var sessionCounter = 1
    private var entrySeq = 0
    private var sessionId = "stk_synth0001"
    private var entries: [Entry] = []
    private var mode: CopiedStackMode = .fifo
    private var keepItems = false
    private var armed = false
    private var cursorIndex = 0
    private var stagedCount = 0
    private var lastStaged: Entry?
    private var lastStagedAtMs: Int64?
    private var undoStack: [Snapshot] = []
    private var redoStack: [Snapshot] = []

    var locked = false
    var lockReason: String?
    var workSafe = false
    var hiddenClipIDs: Set<String> = []
    var deletedClipIDs: Set<String> = []
    private(set) var recordedOps: [String] = []
    private(set) var lastArgs: [String: Any] = [:]

    init(clips: [SyntheticClip]) {
        self.clipsByID = Dictionary(uniqueKeysWithValues: clips.map { ($0.id, $0) })
    }

    func makeTransport() -> CopiedStackTransport {
        return { [weak self] operation, args in
            guard let self else {
                throw WireError(message: "storage_error: backend deallocated")
            }
            return try self.handle(operation: operation, args: args)
        }
    }

    private func handle(operation: String, args: [String: Any]) throws -> [String: Any] {
        recordedOps.append(operation)
        lastArgs = args

        if locked && operation != "stack.state" && operation != "stack.lock" && operation != "stack.clear" {
            throw WireError(message: "stack_locked: \(lockReason ?? "Stack is locked")")
        }

        switch operation {
        case "stack.state":
            return ["state": stateDict()]

        case "stack.load":
            let ids = args["clip_ids"] as? [String] ?? []
            let replace = args["replace"] as? Bool ?? true
            if let modeRaw = args["mode"] as? String, let parsed = CopiedStackMode(rawValue: modeRaw) {
                mode = parsed
            }
            pushUndo(label: "load")
            if replace {
                entries.removeAll()
                cursorIndex = 0
            }
            var loaded = 0
            var skippedDupes = 0
            var rejectedMissing = 0
            for raw in ids {
                let id = raw.lowercased()
                guard clipsByID[id] != nil else {
                    rejectedMissing += 1
                    continue
                }
                if entries.contains(where: { $0.clipId == id }) {
                    skippedDupes += 1
                    continue
                }
                entries.append(makeEntry(clipId: id))
                loaded += 1
            }
            if !entries.isEmpty { armed = true }
            return [
                "state": stateDict(),
                "loaded": loaded,
                "skipped_duplicates": skippedDupes,
                "rejected_missing": rejectedMissing,
                "rejected_expired_otps": 0,
                "rejected_work_safe": 0,
            ]

        case "stack.enqueue":
            guard let clipId = (args["clip_id"] as? String)?.lowercased() else {
                throw WireError(message: "invalid_args: clip_id required")
            }
            let toggle = args["toggle"] as? Bool ?? false
            if let existingIdx = entries.firstIndex(where: { $0.clipId == clipId }) {
                if toggle {
                    pushUndo(label: "remove")
                    entries.remove(at: existingIdx)
                    clampCursor()
                    return ["state": stateDict(), "action": "dequeued", "entry_id": NSNull()]
                }
                return ["state": stateDict(), "action": "already_queued", "entry_id": entries[existingIdx].entryId]
            }
            guard clipsByID[clipId] != nil else {
                return ["state": stateDict(), "action": "rejected_missing", "entry_id": NSNull()]
            }
            pushUndo(label: "enqueue")
            let entry = makeEntry(clipId: clipId)
            entries.append(entry)
            armed = true
            return ["state": stateDict(), "action": "enqueued", "entry_id": entry.entryId]

        case "stack.remove":
            let entryId = args["entry_id"] as? String
            let clipId = (args["clip_id"] as? String)?.lowercased()
            let idx = entries.firstIndex { entry in
                if let entryId { return entry.entryId == entryId }
                if let clipId { return entry.clipId == clipId }
                return false
            }
            guard let idx else {
                return ["state": stateDict(), "removed": false]
            }
            pushUndo(label: "remove")
            entries.remove(at: idx)
            clampCursor()
            return ["state": stateDict(), "removed": true]

        case "stack.reorder":
            var ordered = activeOrderEntries()
            let fromIdx: Int?
            if let explicitFrom = args["from_index"] as? Int {
                fromIdx = (0..<ordered.count).contains(explicitFrom) ? explicitFrom : nil
            } else if let entryId = args["entry_id"] as? String {
                fromIdx = ordered.firstIndex(where: { $0.entryId == entryId })
            } else if let clipId = (args["clip_id"] as? String)?.lowercased() {
                fromIdx = ordered.firstIndex(where: { $0.clipId == clipId })
            } else {
                fromIdx = nil
            }
            guard let src = fromIdx, !ordered.isEmpty else {
                return ["state": stateDict(), "moved": false]
            }
            let target: Int
            if let explicitTo = args["to_index"] as? Int {
                target = min(max(explicitTo, 0), ordered.count - 1)
            } else if let dir = args["direction"] as? String {
                switch dir {
                case "up": target = max(0, src - 1)
                case "down": target = min(ordered.count - 1, src + 1)
                case "top", "next": target = 0
                case "bottom": target = ordered.count - 1
                default: throw WireError(message: "invalid_args: unknown direction")
                }
            } else {
                throw WireError(message: "invalid_args: direction or to_index required")
            }
            if src == target {
                return ["state": stateDict(), "moved": false]
            }
            pushUndo(label: "reorder")
            let moved = ordered.remove(at: src)
            ordered.insert(moved, at: target)
            applyActiveOrder(ordered)
            return ["state": stateDict(), "moved": true]

        case "stack.reverse":
            guard entries.count > 1 else {
                return ["state": stateDict(), "reversed": false]
            }
            pushUndo(label: "reverse")
            entries.reverse()
            cursorIndex = 0
            return ["state": stateDict(), "reversed": true]

        case "stack.set_mode":
            pushUndo(label: "set_mode")
            if let modeRaw = args["mode"] as? String, let parsed = CopiedStackMode(rawValue: modeRaw) {
                mode = parsed
            }
            if args["flip_mode"] as? Bool == true {
                mode = mode.flipped
            }
            if let keep = args["keep_items"] as? Bool {
                keepItems = keep
                if !keep { cursorIndex = 0 }
            }
            if let armedArg = args["armed"] as? Bool {
                armed = armedArg
            }
            return ["state": stateDict()]

        case "stack.paste_next":
            let plainOnly = args["plain_text_only"] as? Bool ?? false
            var ordered = activeOrderEntries()
            guard !ordered.isEmpty else {
                let disarmed = armed
                armed = false
                return [
                    "state": stateDict(),
                    "staged": NSNull(),
                    "plain_text_only": plainOnly,
                    "skipped_expired_otps": 0,
                    "skipped_stale": 0,
                    "skipped_work_safe": 0,
                    "auto_disarmed": disarmed,
                    "wrapped": false,
                ]
            }
            pushUndo(label: "paste_next")
            let stagedEntry: Entry
            var wrapped = false
            var autoDisarmed = false
            if keepItems {
                let idx = min(max(cursorIndex, 0), ordered.count - 1)
                stagedEntry = ordered[idx]
                if idx + 1 >= ordered.count {
                    cursorIndex = 0
                    wrapped = true
                } else {
                    cursorIndex = idx + 1
                }
            } else {
                stagedEntry = ordered.remove(at: 0)
                applyActiveOrder(ordered)
                if ordered.isEmpty {
                    autoDisarmed = armed
                    armed = false
                }
            }
            stagedCount += 1
            lastStaged = stagedEntry
            lastStagedAtMs = 1_760_000_001_000
            return [
                "state": stateDict(),
                "staged": itemDict(stagedEntry, position: 0, isNext: false),
                "plain_text_only": plainOnly,
                "skipped_expired_otps": 0,
                "skipped_stale": 0,
                "skipped_work_safe": 0,
                "auto_disarmed": autoDisarmed,
                "wrapped": wrapped,
            ]

        case "stack.peek":
            let ordered = activeOrderEntries()
            let next: Any = ordered.isEmpty
                ? NSNull()
                : itemDict(ordered[min(cursorIndex, ordered.count - 1)], position: 1, isNext: true)
            return ["state": stateDict(), "next_item": next]

        case "stack.join":
            let sep = args["separator"] as? String ?? "\n"
            let clear = args["clear"] as? Bool ?? true
            let ordered = activeOrderEntries()
            let texts = ordered.compactMap { clipsByID[$0.clipId]?.text }
            let ids = ordered.map(\.clipId)
            if clear && !entries.isEmpty {
                pushUndo(label: "join")
                entries.removeAll()
                armed = false
                cursorIndex = 0
            }
            return [
                "state": stateDict(),
                "joined_text": texts.joined(separator: sep),
                "joined_count": texts.count,
                "ordered_clip_ids": ids,
                "skipped_expired_otps": 0,
                "skipped_stale": 0,
                "skipped_non_text": 0,
                "skipped_work_safe": 0,
            ]

        case "stack.undo":
            guard let previous = undoStack.popLast() else {
                return ["state": stateDict(), "undone": false, "action": NSNull()]
            }
            redoStack.append(captureSnapshot(label: previous.label))
            restore(previous)
            return ["state": stateDict(), "undone": true, "action": previous.label]

        case "stack.redo":
            guard let next = redoStack.popLast() else {
                return ["state": stateDict(), "redone": false, "action": NSNull()]
            }
            undoStack.append(captureSnapshot(label: next.label))
            restore(next)
            return ["state": stateDict(), "redone": true, "action": next.label]

        case "stack.clear":
            let resetSession = args["reset_session"] as? Bool ?? false
            let clearedCount = entries.count
            if !resetSession && !locked {
                pushUndo(label: "clear")
            }
            entries.removeAll()
            armed = false
            cursorIndex = 0
            if resetSession {
                rotateSession()
                undoStack.removeAll()
                redoStack.removeAll()
                stagedCount = 0
                lastStaged = nil
                lastStagedAtMs = nil
            }
            return ["state": stateDict(), "cleared_count": clearedCount]

        case "stack.lock":
            let nextLocked = args["locked"] as? Bool ?? true
            let clear = args["clear"] as? Bool ?? false
            let reason = args["reason"] as? String
            locked = nextLocked
            lockReason = nextLocked ? reason : nil
            if nextLocked && clear {
                entries.removeAll()
                armed = false
                cursorIndex = 0
                stagedCount = 0
                lastStaged = nil
                lastStagedAtMs = nil
                undoStack.removeAll()
                redoStack.removeAll()
                rotateSession()
            }
            return ["state": stateDict()]

        case "stack.prune":
            return ["state": stateDict(), "pruned_stale": 0, "pruned_expired_otps": 0]

        default:
            throw WireError(message: "invalid_op: Unknown operation \(operation)")
        }
    }

    private func makeEntry(clipId: String) -> Entry {
        entrySeq += 1
        return Entry(entryId: "\(sessionId):e\(entrySeq)", clipId: clipId, enqueuedAtMs: 1_760_000_000_000)
    }

    private func rotateSession() {
        sessionCounter += 1
        entrySeq = 0
        sessionId = String(format: "stk_synth%04d", sessionCounter)
    }

    private func activeOrderEntries() -> [Entry] {
        mode == .fifo ? entries : Array(entries.reversed())
    }

    private func applyActiveOrder(_ ordered: [Entry]) {
        entries = mode == .fifo ? ordered : Array(ordered.reversed())
        clampCursor()
    }

    private func clampCursor() {
        if entries.isEmpty {
            cursorIndex = 0
        } else {
            cursorIndex = min(max(cursorIndex, 0), entries.count - 1)
        }
    }

    private func captureSnapshot(label: String) -> Snapshot {
        Snapshot(
            entries: entries,
            mode: mode,
            keepItems: keepItems,
            armed: armed,
            cursorIndex: cursorIndex,
            stagedCount: stagedCount,
            lastStaged: lastStaged,
            label: label
        )
    }

    private func pushUndo(label: String) {
        undoStack.append(captureSnapshot(label: label))
        redoStack.removeAll()
    }

    private func restore(_ snapshot: Snapshot) {
        entries = snapshot.entries
        mode = snapshot.mode
        keepItems = snapshot.keepItems
        armed = snapshot.armed
        cursorIndex = snapshot.cursorIndex
        stagedCount = snapshot.stagedCount
        lastStaged = snapshot.lastStaged
    }

    private func itemDict(_ entry: Entry, position: Int, isNext: Bool) -> [String: Any] {
        let clip = deletedClipIDs.contains(entry.clipId) ? nil : clipsByID[entry.clipId]
        let isHidden = clip != nil && hiddenClipIDs.contains(entry.clipId)
        let isStale = clip == nil
        let isAvailable = clip != nil && !isHidden
        return [
            "entry_id": entry.entryId,
            "clip_id": entry.clipId,
            "position": position,
            "is_next": isAvailable && isNext,
            "enqueued_at_ms": entry.enqueuedAtMs,
            "available": isAvailable,
            "stale": isStale,
            "work_safe_hidden": isHidden,
            "primary_type": isAvailable ? (clip?.primaryType ?? "Unknown") : "Unknown",
            "preview_text": isAvailable ? (clip?.text ?? "") : "",
            "file_name": NSNull(),
            "origin_device_name": isAvailable ? (clip?.deviceName ?? "") : "",
            "source_app_name": NSNull(),
            "is_code_snippet": false,
            "code_language": NSNull(),
            "is_pinned": false,
            "is_otp": false,
            "is_expired": false,
            "expires_at_ms": NSNull(),
            "total_size_bytes": isAvailable ? Int64(clip?.text.utf8.count ?? 0) : Int64(0),
        ]
    }

    private func stateDict() -> [String: Any] {
        if locked {
            return [
                "session_id": sessionId,
                "armed": false,
                "locked": true,
                "lock_reason": lockReason ?? NSNull(),
                "work_safe": workSafe,
                "mode": mode.rawValue,
                "keep_items": keepItems,
                "count": 0,
                "cursor_index": 0,
                "staged_count": 0,
                "stale_count": 0,
                "items": [],
                "next_item": NSNull(),
                "last_staged": NSNull(),
                "last_staged_at_ms": NSNull(),
                "can_undo": false,
                "can_redo": false,
                "undo_depth": 0,
                "redo_depth": 0,
                "undo_label": NSNull(),
            ]
        }

        let ordered = activeOrderEntries()
        let activeCursor = ordered.isEmpty ? 0 : (keepItems ? min(cursorIndex, ordered.count - 1) : 0)
        let firstStageableIdx: Int? = {
            guard !ordered.isEmpty else { return nil }
            for offset in 0..<ordered.count {
                let idx = keepItems ? (activeCursor + offset) % ordered.count : offset
                let cid = ordered[idx].clipId
                if clipsByID[cid] != nil && !deletedClipIDs.contains(cid) && !hiddenClipIDs.contains(cid) {
                    return idx
                }
            }
            return nil
        }()
        let itemDicts: [[String: Any]] = ordered.enumerated().map { idx, entry in
            itemDict(entry, position: idx + 1, isNext: idx == firstStageableIdx)
        }
        let nextDict: Any = firstStageableIdx.map { itemDicts[$0] } ?? NSNull()
        let stagedDict: Any = lastStaged.map { itemDict($0, position: 0, isNext: false) } ?? NSNull()
        let staleCount = ordered.filter { deletedClipIDs.contains($0.clipId) || clipsByID[$0.clipId] == nil }.count

        return [
            "session_id": sessionId,
            "armed": armed,
            "locked": false,
            "lock_reason": NSNull(),
            "work_safe": workSafe,
            "mode": mode.rawValue,
            "keep_items": keepItems,
            "count": ordered.count,
            "cursor_index": activeCursor,
            "staged_count": stagedCount,
            "stale_count": staleCount,
            "items": itemDicts,
            "next_item": nextDict,
            "last_staged": stagedDict,
            "last_staged_at_ms": lastStagedAtMs ?? NSNull(),
            "can_undo": !undoStack.isEmpty,
            "can_redo": !redoStack.isEmpty,
            "undo_depth": undoStack.count,
            "redo_depth": redoStack.count,
            "undo_label": undoStack.last?.label ?? NSNull(),
        ]
    }
}
