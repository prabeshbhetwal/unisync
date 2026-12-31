import Foundation
import XCTest

private final class LockedTestState<Value>: @unchecked Sendable {
    private let lock = NSLock()
    private var value: Value

    init(_ initial: Value) {
        self.value = initial
    }

    func withLock<R>(_ body: (inout Value) -> R) -> R {
        lock.lock()
        defer { lock.unlock() }
        return body(&value)
    }

    func snapshot() -> Value {
        withLock { $0 }
    }
}

final class SendBatchAndStageTests: XCTestCase {
    private var tempRoot: URL!

    override func setUpWithError() throws {
        try super.setUpWithError()
        tempRoot = FileManager.default.temporaryDirectory
            .appending(path: "unisync-send-batch-tests-\(UUID().uuidString)", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: tempRoot, withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws {
        if let tempRoot {
            try? FileManager.default.removeItem(at: tempRoot)
        }
        try super.tearDownWithError()
    }

    // MARK: - Helpers

    private func makeFile(named name: String, content: String, in directory: URL? = nil) throws -> URL {
        let dir = directory ?? tempRoot!
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let url = dir.appending(path: name)
        try Data(content.utf8).write(to: url)
        return url
    }

    private func makePeer(
        id: String,
        name: String,
        platform: String = "macOS",
        online: Bool = true
    ) -> CirclePeer {
        CirclePeer(
            deviceId: id,
            name: name,
            platform: platform,
            transportTier: online ? .lan : .offline,
            online: online
        )
    }

    private static func makeTransferJSON(
        id: String,
        peerId: String,
        peerName: String,
        status: String = "offered",
        direction: String = "outgoing",
        totalFiles: Int = 1,
        completedFiles: Int = 0,
        totalBytes: Int64 = 100,
        transferredBytes: Int64 = 0,
        bytesPerSec: Int64 = 0,
        needsSources: Bool? = nil,
        error: String? = nil
    ) -> String {
        var data: [String: Any] = [
            "transfer_id": id,
            "direction": direction,
            "peer_device_id": peerId,
            "peer_device_name": peerName,
            "total_files": totalFiles,
            "completed_files": completedFiles,
            "total_bytes": totalBytes,
            "transferred_bytes": transferredBytes,
            "bytes_per_sec": bytesPerSec,
            "status": status,
        ]
        if let needsSources {
            data["needs_sources"] = needsSources
        }
        if let error {
            data["error"] = error
        }
        let envelope: [String: Any] = ["ok": true, "data": data]
        let bytes = try! JSONSerialization.data(withJSONObject: envelope)
        return String(decoding: bytes, as: UTF8.self)
    }

    private static func makeTransferListJSON(_ transfers: [NativeFileTransfer]) -> String {
        let items: [[String: Any]] = transfers.map { t in
            var dict: [String: Any] = [
                "transfer_id": t.transfer_id,
                "direction": t.direction,
                "peer_device_id": t.peer_device_id,
                "peer_device_name": t.peer_device_name,
                "total_files": t.total_files,
                "completed_files": t.completed_files,
                "total_bytes": t.total_bytes,
                "transferred_bytes": t.transferred_bytes,
                "bytes_per_sec": t.bytes_per_sec,
                "status": t.status,
            ]
            if let needs = t.needs_sources { dict["needs_sources"] = needs }
            if let error = t.error { dict["error"] = error }
            return dict
        }
        let envelope: [String: Any] = ["ok": true, "data": items]
        let bytes = try! JSONSerialization.data(withJSONObject: envelope)
        return String(decoding: bytes, as: UTF8.self)
    }

    // MARK: - Selection & Wire Decoding Tests

    func testRecipientSelectionToggleReconcileOrderingAndSummary() {
        let mac = makePeer(id: "mac-1", name: "MacBook Pro", online: true)
        let pc = makePeer(id: "pc-2", name: "Office PC", platform: "Windows 11", online: false)
        let ipad = makePeer(id: "ipad-3", name: "iPad Air", platform: "iPadOS", online: true)
        let linux = makePeer(id: "lin-4", name: "Workstation", platform: "Linux", online: false)

        // Toggle adds and removes cleanly without duplicates.
        var chosen: [String] = []
        chosen = SendRecipientSelection.toggle(chosen, peerId: "pc-2")
        chosen = SendRecipientSelection.toggle(chosen, peerId: "mac-1")
        XCTAssertEqual(chosen, ["pc-2", "mac-1"])
        chosen = SendRecipientSelection.toggle(chosen, peerId: "pc-2")
        XCTAssertEqual(chosen, ["mac-1"])

        // Reconcile prunes removed peers and NEVER substitutes another peer.
        let reconciled = SendRecipientSelection.reconcile(
            ["gone-peer", "mac-1", "mac-1", "pc-2"],
            validPeerIds: ["ipad-3", "mac-1"]
        )
        XCTAssertEqual(reconciled, ["mac-1"])
        XCTAssertEqual(
            SendRecipientSelection.reconcile(["gone-peer"], validPeerIds: ["ipad-3", "mac-1"]),
            []
        )

        // Default initial selection picks first online peer, or first offline peer if none online.
        XCTAssertEqual(SendRecipientSelection.defaultInitialSelection(from: [pc, ipad, mac]), ["ipad-3"])
        XCTAssertEqual(SendRecipientSelection.defaultInitialSelection(from: [pc, linux]), ["pc-2"])
        XCTAssertEqual(SendRecipientSelection.defaultInitialSelection(from: []), [])

        // Offer ordering puts online peers first while keeping relative order and deduplicating.
        let ordered = SendRecipientSelection.orderedForOffer(
            ["pc-2", "ipad-3", "pc-2", "mac-1", "unpaired-9"],
            peers: [mac, pc, ipad, linux]
        )
        XCTAssertEqual(ordered, ["ipad-3", "mac-1", "pc-2", "unpaired-9"])

        // Summary formatting for 0, 1, 2, 3+ recipients.
        XCTAssertEqual(SendRecipientSelection.formatRecipientSummary(names: []), "")
        XCTAssertEqual(SendRecipientSelection.formatRecipientSummary(names: ["MacBook Pro"]), "MacBook Pro")
        XCTAssertEqual(
            SendRecipientSelection.formatRecipientSummary(names: ["MacBook Pro", "Office PC"]),
            "MacBook Pro, Office PC"
        )
        XCTAssertEqual(
            SendRecipientSelection.formatRecipientSummary(names: ["MacBook Pro", "Office PC", "iPad Air"]),
            "MacBook Pro +2 more"
        )
    }

    func testInterruptedOfferAndPendingTextRecoverOnlyFromMatchingReceipt() throws {
        let attempt = UUID().uuidString.lowercased()
        let text = UUID()
        let json = #"{"ok":false,"error":"Interrupted","unconfirmed":true,"attempt_id":"\#(attempt)"}"#
        guard case let .unconfirmed(_, attemptID) = SendOfferResponse.parse(json) else {
            return XCTFail("An attempt ID alone is not a confirmed offer")
        }
        XCTAssertEqual(attemptID, attempt)
        let pending = SendRecipientState(peerId: "mac", peerName: "Private name", transferId: attemptID,
                                         phase: .unconfirmed("Interrupted"), pendingTextItemIDs: [text])
        XCTAssertFalse(pending.canRetryPendingText)
        let batch = SendBatchState(stagedPaths: ["private/path"], note: "Private note", recipients: [pending])
        let encoded = try JSONEncoder().encode(CompanionTextCheckpoint.capture([batch]))
        let body = String(decoding: encoded, as: UTF8.self)
        XCTAssertFalse(body.contains("Private"))
        XCTAssertFalse(body.contains("private"))
        let entries = try JSONDecoder().decode([CompanionTextCheckpoint].self, from: encoded)
        func receipt(_ id: String, _ peer: String, _ status: String) throws -> NativeFileTransfer {
            let json = Self.makeTransferJSON(id: id, peerId: peer, peerName: "Device", status: status)
            let value = try JSONDecoder().decode(NativeResult<NativeFileTransfer>.self, from: Data(json.utf8))
            return try XCTUnwrap(value.data)
        }
        let completed = try receipt(attempt, "mac", "completed")
        var awaitingReceipt = batch
        awaitingReceipt.reconcile(with: [], pairedPeerIds: [])
        XCTAssertFalse(awaitingReceipt.recipients[0].isPaired)
        XCTAssertEqual(awaitingReceipt.unconfirmedCount, 1)
        XCTAssertEqual(awaitingReceipt.targetSummaryBadge, "Unpaired")
        XCTAssertEqual(CompanionTextCheckpoint.capture([awaitingReceipt]), entries)
        XCTAssertFalse(awaitingReceipt.canRetryPendingText(peerId: "mac"))
        awaitingReceipt.reconcile(with: [try receipt(attempt, "other", "failed")], pairedPeerIds: ["mac"])
        XCTAssertTrue(awaitingReceipt.recipients[0].isPaired)
        XCTAssertFalse(awaitingReceipt.recipients[0].isRetryEligible)
        XCTAssertFalse(awaitingReceipt.canRetryPendingText(peerId: "mac"))
        awaitingReceipt.reconcile(with: [completed], pairedPeerIds: ["mac"])
        XCTAssertEqual(awaitingReceipt.unconfirmedCount, 0)
        XCTAssertEqual(awaitingReceipt.retryableTextPeerIds, ["mac"])
        awaitingReceipt.reconcile(with: [completed], pairedPeerIds: [])
        XCTAssertTrue(awaitingReceipt.retryableTextPeerIds.isEmpty)
        XCTAssertEqual(CompanionTextCheckpoint.capture([awaitingReceipt]), entries)

        var fresh = CompanionTextRecovery([])
        XCTAssertEqual(fresh.changes(for: [batch]), entries)
        XCTAssertNil(fresh.changes(for: [batch]))

        var recovery = CompanionTextRecovery(entries)
        var visible: [SendBatchState] = []
        let launch = Date()
        var delayedStatus = CompanionTextRecovery(entries)
        let unknown = try receipt(attempt, "mac", "future-state")
        delayedStatus.restore(into: &visible, transfers: [unknown], paired: ["mac"], now: launch)
        delayedStatus.restore(into: &visible, transfers: [unknown], paired: ["mac"], now: launch.addingTimeInterval(301))
        delayedStatus.restore(into: &visible, transfers: [], paired: ["mac"], now: launch.addingTimeInterval(302))
        XCTAssertTrue(visible.isEmpty)
        XCTAssertNil(delayedStatus.changes(for: visible))
        let unrelated = try receipt(attempt, "other", "completed")
        delayedStatus.restore(into: &visible, transfers: [completed, unrelated], paired: ["mac"], now: launch.addingTimeInterval(303))
        XCTAssertEqual(visible.first?.retryableTextPeerIds, ["mac"])
        visible.removeAll()
        var membershipLag = CompanionTextRecovery(entries)
        membershipLag.restore(into: &visible, transfers: [completed], paired: nil, now: launch)
        membershipLag.restore(into: &visible, transfers: [completed], paired: [], now: launch.addingTimeInterval(301))
        XCTAssertTrue(visible.isEmpty)
        XCTAssertNil(membershipLag.changes(for: visible))
        membershipLag.restore(into: &visible, transfers: [completed], paired: ["mac"], now: launch.addingTimeInterval(302))
        XCTAssertEqual(visible.first?.retryableTextPeerIds, ["mac"])
        visible.removeAll()
        recovery.restore(into: &visible, transfers: [], paired: [], now: launch)
        XCTAssertTrue(visible.isEmpty)
        XCTAssertNil(recovery.changes(for: visible))
        recovery.restore(into: &visible, transfers: [], paired: ["mac"], now: launch)
        XCTAssertTrue(visible.isEmpty)
        XCTAssertNil(recovery.changes(for: visible))
        recovery.restore(into: &visible, transfers: [completed], paired: ["mac"], now: launch.addingTimeInterval(1))
        XCTAssertEqual(visible.first?.retryableTextPeerIds, ["mac"])
        XCTAssertNil(recovery.changes(for: visible))
        XCTAssertEqual(recovery.changes(for: []), [])

        var stale = CompanionTextRecovery(entries)
        var missing: [SendBatchState] = []
        stale.restore(into: &missing, transfers: [], paired: ["mac"], now: launch)
        stale.restore(into: &missing, transfers: [], paired: ["mac"], now: launch.addingTimeInterval(301))
        XCTAssertEqual(stale.changes(for: missing), [])
        for other in [try receipt("different", "mac", "completed"), try receipt(attempt, "other", "offered"),
                      try receipt(attempt, "mac", "cancelled")] {
            XCTAssertTrue(CompanionTextCheckpoint.restore(entries, transfers: [other], paired: ["mac"]).isEmpty)
        }
        XCTAssertTrue(CompanionTextCheckpoint.restore(entries, transfers: [completed], paired: []).isEmpty)
        let restored = CompanionTextCheckpoint.restore(entries, transfers: [completed], paired: ["mac"])
        var recovered = try XCTUnwrap(restored.first)
        XCTAssertEqual(recovered.id, batch.id)
        XCTAssertEqual(recovered.retryableTextPeerIds, ["mac"])
        XCTAssertFalse(recovered.hasRetainedStage)
        XCTAssertTrue(recovered.setPendingTextItemIDs([], forPeer: "mac", expectedTransferId: attempt))
        XCTAssertTrue(CompanionTextCheckpoint.capture([recovered]).isEmpty)

        var mixed = batch
        mixed.recipients.append(SendRecipientState(peerId: "other", peerName: "Other", transferId: "b", phase: .offered))
        let original = SendBatchOfferResult(batch: mixed, startedCount: 1, failedPeerIds: [],
                                            unconfirmedCount: 1, feedbackMessage: "Stale")
        let revised = original.reconciling(with: [completed, try receipt("b", "other", "declined")],
                                           pairedPeerIds: ["mac", "other"])
        XCTAssertEqual(revised.confirmedPeerIds, ["mac"])
        XCTAssertEqual(revised.failedPeerIds, ["other"])
        XCTAssertTrue(revised.feedbackMessage.contains("1 device"))
        XCTAssertFalse(revised.feedbackMessage.contains("Stale"))

        mixed.recipients[1].pendingTextItemIDs = [UUID()]
        let both = CompanionTextCheckpoint.capture([mixed])
        var partial = CompanionTextRecovery(both)
        var shown: [SendBatchState] = []
        partial.restore(into: &shown, transfers: [completed], paired: ["mac", "other"])
        XCTAssertEqual(shown.first?.retryableTextPeerIds, ["mac"])
        XCTAssertNil(partial.changes(for: shown))
        partial.restore(into: &shown, transfers: [try receipt("b", "other", "completed")], paired: ["mac", "other"])
        XCTAssertEqual(shown.count, 1)
        XCTAssertEqual(shown.first?.retryableTextPeerIds, ["mac", "other"])
        XCTAssertNil(partial.changes(for: shown))
    }

    func testAttemptOwnsSourcesAcrossDismissalAndMissingOrUnrelatedReceipts() async throws {
        let manager = SendStageManager(rootDirectory: tempRoot.appending(path: "interrupted-stage"))
        let stage = try manager.stage(urls: [try makeFile(named: "photo.png", content: "pixels")])
        let id = UUID().uuidString.lowercased()
        let result = await SendBatchCoordinator.offerToRecipients(
            stage: stage, requestedPeerIds: ["mac"], peers: [makePeer(id: "mac", name: "Mac")],
            note: nil, stageManager: manager
        ) { _, _, _ in
            #"{"ok":false,"unconfirmed":true,"attempt_id":"\#(id)"}"#
        }
        let text = UUID()
        let held = result.reconciling(with: [], pairedPeerIds: []).batchRetainingUnsentText([text])
        XCTAssertEqual(held.recipients.first?.normalizedPendingTextItemIDs, [text])
        XCTAssertTrue(held.retryableAnyPeerIds.isEmpty)
        manager.releaseRetainToken(try XCTUnwrap(result.batch.retainToken), for: stage.stageDir,
                                   transfers: [], pairedPeerIds: { [] })
        XCTAssertTrue(manager.isTracked(stage.stageDir))
        func receipt(_ peer: String, _ direction: String) -> NativeFileTransfer {
            NativeFileTransfer(transfer_id: id, direction: direction, peer_device_id: peer,
                               peer_device_name: peer, total_files: 1, completed_files: 1,
                               total_bytes: 6, transferred_bytes: 6, bytes_per_sec: 0, status: "completed")
        }
        manager.cleanupCompletedTransfers([receipt("mac", "incoming")])
        manager.cleanupCompletedTransfers([receipt("other", "outgoing")])
        XCTAssertTrue(manager.isTracked(stage.stageDir))
        manager.cleanupCompletedTransfers([
            receipt("mac", "outgoing"), receipt("other", "outgoing"), receipt("mac", "incoming")
        ])
        XCTAssertFalse(manager.isTracked(stage.stageDir))
    }

    func testLossOfMembershipAllowsLocalCancelButNeverAnotherOffer() {
        let recipient = SendRecipientState(peerId: "mac", peerName: "Mac", transferId: "one", phase: .offered)
        var batch = SendBatchState(recipients: [recipient])
        for status in ["offered", "transferring", "failed"] {
            let live = NativeFileTransfer(
                transfer_id: "one", direction: "outgoing", peer_device_id: "mac", peer_device_name: "Mac",
                total_files: 1, completed_files: 0, total_bytes: 20, transferred_bytes: 0,
                bytes_per_sec: 0, status: status, needs_sources: status == "failed"
            )
            batch.reconcile(with: [live], pairedPeerIds: [])
            XCTAssertEqual(batch.targetSummaryBadge, "Unpaired")
            XCTAssertEqual(batch.cancellableTransferIds, ["one"])
            XCTAssertTrue(batch.retryableAnyPeerIds.isEmpty)
        }
        batch.reconcile(with: [], pairedPeerIds: [])
        XCTAssertTrue(batch.cancellableTransferIds.isEmpty)
        XCTAssertEqual(batch.unconfirmedCount, 1)
    }

    @MainActor
    func testLiveOrResumableOfferIsNotReportedAsAnAllFailedShare() async throws {
        let recipient = SendRecipientState(peerId: "mac", peerName: "Mac", transferId: "one", phase: .offered)
        let initial = SendBatchOfferResult(
            batch: SendBatchState(recipients: [recipient]), startedCount: 1,
            failedPeerIds: [], unconfirmedCount: 0, feedbackMessage: "Started"
        )
        let text = UUID()
        for status in ["offered", "transferring", "completed", "failed"] {
            let resuming = status == "failed"
            let receipt = NativeFileTransfer(
                transfer_id: "one", direction: "outgoing", peer_device_id: "mac", peer_device_name: "Mac",
                total_files: 1, completed_files: 0, total_bytes: 6, transferred_bytes: 0,
                bytes_per_sec: 0, status: status, needs_sources: resuming
            )
            let offer = initial.reconciling(with: [receipt], pairedPeerIds: resuming ? ["mac"] : [])
            XCTAssertFalse(offer.isAllFailed)
            XCTAssertEqual(offer.unconfirmedCount, 1)
            XCTAssertTrue(offer.failedPeerIds.isEmpty)
            XCTAssertTrue(offer.confirmedRecipients.isEmpty)
            let batch = offer.batchRetainingUnsentText([text])
            XCTAssertTrue(batch.retryableAnyPeerIds.isEmpty)
            XCTAssertEqual(batch.recipients.first?.normalizedPendingTextItemIDs, [text])
            let outcome = try CircleShareExecutor.evaluateOfferResult(offer, totalPeers: 1)
            XCTAssertFalse(outcome.fullyConfirmed)
            XCTAssertTrue(outcome.message.contains("Check Transfers"))
        }
    }

    func testRetryCannotTakeAnotherRecipientsReceipt() async throws {
        let manager = SendStageManager(rootDirectory: tempRoot.appending(path: "collision-stage"))
        let stage = try manager.stage(urls: [try makeFile(named: "image.png", content: "sample")])
        let peers = [makePeer(id: "mac", name: "Mac"), makePeer(id: "pc", name: "PC")]
        let offer = await SendBatchCoordinator.offerToRecipients(
            stage: stage, requestedPeerIds: ["mac", "pc"], peers: peers, note: nil, stageManager: manager
        ) { peer, _, _ in
            peer == "mac" ? Self.makeTransferJSON(id: "one", peerId: peer, peerName: "Mac")
                : #"{"ok":false,"error":"Offline"}"#
        }
        XCTAssertEqual(offer.batch.retryablePeerIds, ["pc"])
        let updated = await SendBatchCoordinator.retryRecipients(
            batch: offer.batch, peerIds: ["pc"], peers: peers, stageManager: manager
        ) { peer, _, _ in
            Self.makeTransferJSON(id: "one", peerId: peer, peerName: "PC")
        }
        XCTAssertEqual(updated.recipients.first { $0.peerId == "mac" }?.transferId, "one")
        XCTAssertNil(updated.recipients.first { $0.peerId == "pc" }?.transferId)
        XCTAssertEqual(updated.unconfirmedCount, 1)
        XCTAssertTrue(updated.retryableAnyPeerIds.isEmpty)
    }

    func testInterruptedRetryReleasesFilesAfterItsOwnReceipt() throws {
        let manager = SendStageManager(rootDirectory: tempRoot.appending(path: "attempt-stage"))
        let stage = try manager.stage(urls: [try makeFile(named: "image.png", content: "sample")])
        let hold = UUID()
        manager.bindOrDiscard(stageDir: stage.stageDir, peersByTransfer: [:], retainToken: hold)
        let token = try XCTUnwrap(manager.beginRetryOffer(stageDir: stage.stageDir))
        manager.finishRetryOffer(stageDir: stage.stageDir, tempToken: token,
                                 transferId: "one", peerId: "mac", waitForIdle: true)
        manager.cleanupCompletedTransfers([], pairedPeerIds: { [] })
        manager.releaseRetainToken(hold, for: stage.stageDir)
        XCTAssertTrue(manager.isTracked(stage.stageDir))
        let live = ["one", "two"].map { id in
            NativeFileTransfer(transfer_id: id, direction: "outgoing", peer_device_id: "mac",
                               peer_device_name: "Mac", total_files: 1, completed_files: 0,
                               total_bytes: 6, transferred_bytes: 0, bytes_per_sec: 0,
                               status: id == "one" ? "completed" : "transferring")
        }
        manager.cleanupCompletedTransfers(live)
        XCTAssertFalse(manager.isTracked(stage.stageDir))
    }

    func testUnknownOrDuplicateTransferReceiptsKeepFilesAndTextOnHold() async throws {
        let manager = SendStageManager(rootDirectory: tempRoot.appending(path: "ambiguous-stage"))
        let stage = try manager.stage(urls: [try makeFile(named: "one.txt", content: "1")])
        let peers = ["mac", "pc", "tablet"].map { makePeer(id: $0, name: $0) }
        let result = await SendBatchCoordinator.offerToRecipients(
            stage: stage, requestedPeerIds: peers.map(\.id), peers: peers, note: nil, stageManager: manager
        ) { peer, _, _ in
            Self.makeTransferJSON(id: peer == "mac" ? "one" : "duplicate", peerId: peer, peerName: peer,
                                  status: peer == "mac" ? "future-state" : "offered")
        }
        XCTAssertEqual(result.startedCount, 0)
        XCTAssertEqual(result.unconfirmedCount, 3)
        XCTAssertTrue(result.failedPeerIds.isEmpty)
        var batch = result.batchRetainingUnsentText([UUID()])
        let unknown = NativeFileTransfer(transfer_id: "one", direction: "outgoing", peer_device_id: "mac",
            peer_device_name: "Mac", total_files: 1, completed_files: 0, total_bytes: 6,
            transferred_bytes: 0, bytes_per_sec: 0, status: "future-state")
        batch.reconcile(with: [unknown], pairedPeerIds: Set(peers.map(\.id)))
        XCTAssertTrue(batch.retryableAnyPeerIds.isEmpty)
        XCTAssertEqual(batch.unconfirmedCount, 3)
        XCTAssertTrue(manager.isTracked(stage.stageDir))
    }

    func testTerminalOfferAndUnpairedUnknownResponseAreNotCountedTwice() async throws {
        let manager = SendStageManager(rootDirectory: tempRoot.appending(path: "declined-stage"))
        let stage = try manager.stage(urls: [try makeFile(named: "one.txt", content: "1")])
        let peers = [makePeer(id: "mac", name: "Mac"), makePeer(id: "pc", name: "PC")]
        let result = await SendBatchCoordinator.offerToRecipients(
            stage: stage, requestedPeerIds: ["mac", "pc"], peers: peers, note: nil, stageManager: manager
        ) { peer, _, _ in
            if peer == "pc" { return "" }
            return Self.makeTransferJSON(id: "t-1", peerId: peer, peerName: "Mac", status: "declined")
        }
        XCTAssertEqual(result.startedCount, 0)
        XCTAssertEqual(result.failedPeerIds, ["mac"])
        XCTAssertEqual(result.unconfirmedCount, 1)
        let refreshed = result.reconciling(with: [], pairedPeerIds: ["mac"])
        XCTAssertFalse(refreshed.isAllFailed)
        XCTAssertEqual(refreshed.failedPeerIds, ["mac"])
        XCTAssertEqual(refreshed.unconfirmedCount, 1)
        XCTAssertTrue(refreshed.feedbackMessage.contains("Check active transfers"))
        let rejoined = refreshed.reconciling(with: [], pairedPeerIds: ["mac", "pc"])
        XCTAssertFalse(rejoined.batch.canRetry(peerId: "pc"))
        XCTAssertEqual(rejoined.failedPeerIds, ["mac"])
        XCTAssertEqual(rejoined.unconfirmedCount, 1)
    }

    func testNativeFileTransferAndOfferResponseBackwardCompatibleDecoding() throws {
        // Legacy payload missing optional newer fields decodes cleanly.
        let legacyJSON = """
        {
          "transfer_id": "t-legacy",
          "direction": "outgoing",
          "peer_device_id": "mac-1",
          "peer_device_name": "MacBook",
          "total_files": 2,
          "completed_files": 1,
          "total_bytes": 200,
          "transferred_bytes": 100,
          "bytes_per_sec": 50,
          "status": "transferring"
        }
        """
        let legacy = try JSONDecoder().decode(NativeFileTransfer.self, from: Data(legacyJSON.utf8))
        XCTAssertFalse(legacy.needsSources)
        XCTAssertTrue(legacy.isActive)
        XCTAssertFalse(legacy.isTerminal)
        XCTAssertTrue(legacy.retainsStagedSources)
        XCTAssertEqual(legacy.progressFraction, 0.5, accuracy: 0.001)
        XCTAssertEqual(legacy.resolvedSavedPaths, [])

        // Extended payload with `needs_sources: true` on a failed outgoing transfer retains sources.
        let resumableJSON = """
        {
          "transfer_id": "t-resume",
          "direction": "outgoing",
          "peer_device_id": "mac-1",
          "peer_device_name": "MacBook",
          "total_files": 1,
          "completed_files": 0,
          "total_bytes": 500,
          "transferred_bytes": 250,
          "bytes_per_sec": 0,
          "eta_secs": 12,
          "status": "failed",
          "needs_sources": true,
          "save_dir": "/tmp/downloads",
          "saved_paths": ["/tmp/downloads/doc.pdf"],
          "created_at_ms": 1730000000000,
          "updated_at_ms": 1730000005000,
          "error": "Peer disconnected"
        }
        """
        let resumable = try JSONDecoder().decode(NativeFileTransfer.self, from: Data(resumableJSON.utf8))
        XCTAssertTrue(resumable.needsSources)
        XCTAssertTrue(resumable.isTerminal)
        XCTAssertTrue(resumable.retainsStagedSources)
        XCTAssertEqual(resumable.eta_secs, 12)
        XCTAssertEqual(resumable.resolvedSavedPaths, ["/tmp/downloads/doc.pdf"])

        // Offer response parsing rules (started / confirmed failed / unconfirmed).
        let started = SendOfferResponse.parse(Self.makeTransferJSON(id: "t-1", peerId: "mac-1", peerName: "MacBook"))
        if case .started(let transfer) = started {
            XCTAssertEqual(transfer.transfer_id, "t-1")
        } else {
            XCTFail("Expected .started, got \(started)")
        }

        let failed = SendOfferResponse.parse(#"{"ok":false,"error":"Peer offline"}"#)
        XCTAssertEqual(failed, .failed("Peer offline"))

        let unconfirmedFlag = SendOfferResponse.parse(#"{"ok":false,"error":"Interrupted","unconfirmed":true}"#)
        XCTAssertEqual(unconfirmedFlag, .unconfirmed("Interrupted"))

        let blankTransferId = SendOfferResponse.parse(Self.makeTransferJSON(id: "   ", peerId: "mac-1", peerName: "MacBook"))
        if case .unconfirmed = blankTransferId {} else {
            XCTFail("Blank transfer ID must be classified as .unconfirmed")
        }

        let malformed = SendOfferResponse.parse("not-valid-json")
        if case .unconfirmed = malformed {} else {
            XCTFail("Malformed response must be classified as .unconfirmed")
        }
    }

    // MARK: - SendStageManager Tests

    func testStageManagerDeduplicatesCollidingNamesRejectsSymlinksAndIsolatesErrors() throws {
        let stageRoot = tempRoot.appending(path: "stage-root", directoryHint: .isDirectory)
        let manager = SendStageManager(rootDirectory: stageRoot)

        let dirA = tempRoot.appending(path: "srcA", directoryHint: .isDirectory)
        let dirB = tempRoot.appending(path: "srcB", directoryHint: .isDirectory)
        let file1 = try makeFile(named: "report.txt", content: "first-copy", in: dirA)
        let file2 = try makeFile(named: "Report.txt", content: "second-copy", in: dirB)
        let missing = tempRoot.appending(path: "does-not-exist.bin")
        let symlink = tempRoot.appending(path: "link.txt")
        try FileManager.default.createSymbolicLink(at: symlink, withDestinationURL: file1)

        let staged = try manager.stage(urls: [file1, file2, missing, symlink])
        XCTAssertEqual(staged.stagedPaths.count, 2)
        XCTAssertEqual(staged.failedCount, 2)
        XCTAssertEqual(staged.totalBytes, Int64("first-copy".utf8.count + "second-copy".utf8.count))
        XCTAssertEqual(staged.fileNames.count, 2)
        XCTAssertNotEqual(staged.fileNames[0].lowercased(), staged.fileNames[1].lowercased())
        XCTAssertTrue(staged.fileNames[1].contains("(2)"))
        XCTAssertTrue(manager.isTracked(staged.stageDir))

        // Unreadable-only selection discards stage directory immediately.
        let emptyStage = try manager.stage(urls: [missing, symlink])
        XCTAssertTrue(emptyStage.stagedPaths.isEmpty)
        XCTAssertEqual(emptyStage.failedCount, 2)
        XCTAssertFalse(FileManager.default.fileExists(atPath: emptyStage.stageDir.path))
        XCTAssertFalse(manager.isTracked(emptyStage.stageDir))

        // Clean up first stage.
        manager.bindOrDiscard(stageDir: staged.stageDir, peersByTransfer: [:], waitForIdle: false)
        XCTAssertFalse(FileManager.default.fileExists(atPath: staged.stageDir.path))
    }

    func testRefCountedCleanupPreservesSourcesForSiblingPendingNeedsSourcesAndUnconfirmed() throws {
        let stageRoot = tempRoot.appending(path: "stage-refcount", directoryHint: .isDirectory)
        let manager = SendStageManager(rootDirectory: stageRoot)
        let source = try makeFile(named: "archive.bin", content: "synthetic-payload-bytes")

        let staged = try manager.stage(urls: [source])
        manager.bindOrDiscard(
            stageDir: staged.stageDir,
            peersByTransfer: ["t-peer-a": "peer-a", "t-peer-b": "peer-b"],
            waitForIdle: false
        )

        // 1. Peer A completes while Peer B is still transferring -> stageDir MUST remain.
        manager.cleanupCompletedTransfers([
            NativeFileTransfer(
                transfer_id: "t-peer-a", direction: "outgoing",
                peer_device_id: "peer-a", peer_device_name: "Mac",
                total_files: 1, completed_files: 1, total_bytes: 23, transferred_bytes: 23,
                bytes_per_sec: 0, status: "completed"
            ),
            NativeFileTransfer(
                transfer_id: "t-peer-b", direction: "outgoing",
                peer_device_id: "peer-b", peer_device_name: "PC",
                total_files: 1, completed_files: 0, total_bytes: 23, transferred_bytes: 10,
                bytes_per_sec: 10, status: "transferring"
            ),
        ])
        XCTAssertTrue(FileManager.default.fileExists(atPath: staged.stageDir.path))
        XCTAssertTrue(manager.isTracked(staged.stageDir))

        // 2. Peer B fails AFTER acceptance (`needs_sources == true`) -> stageDir MUST remain for auto-resume.
        manager.cleanupCompletedTransfers([
            NativeFileTransfer(
                transfer_id: "t-peer-a", direction: "outgoing",
                peer_device_id: "peer-a", peer_device_name: "Mac",
                total_files: 1, completed_files: 1, total_bytes: 23, transferred_bytes: 23,
                bytes_per_sec: 0, status: "completed"
            ),
            NativeFileTransfer(
                transfer_id: "t-peer-b", direction: "outgoing",
                peer_device_id: "peer-b", peer_device_name: "PC",
                total_files: 1, completed_files: 0, total_bytes: 23, transferred_bytes: 10,
                bytes_per_sec: 0, status: "failed", needs_sources: true
            ),
        ])
        XCTAssertTrue(FileManager.default.fileExists(atPath: staged.stageDir.path))

        // 3. Peer B temporarily absent from snapshot while still paired -> MUST NOT delete.
        manager.cleanupCompletedTransfers([], pairedPeerIds: { Set(["peer-a", "peer-b"]) })
        XCTAssertTrue(FileManager.default.fileExists(atPath: staged.stageDir.path))

        // 4. An empty refresh can precede rejoining. A later loss starts a fresh timer.
        let now = Date()
        manager.cleanupCompletedTransfers([], now: now, pairedPeerIds: { [] })
        XCTAssertTrue(manager.isTracked(staged.stageDir))
        manager.cleanupCompletedTransfers([], now: now.addingTimeInterval(240), pairedPeerIds: { ["peer-b"] })
        manager.cleanupCompletedTransfers([], now: now.addingTimeInterval(360), pairedPeerIds: { ["peer-a"] })
        XCTAssertTrue(manager.isTracked(staged.stageDir))
        manager.cleanupCompletedTransfers([], now: now.addingTimeInterval(661), pairedPeerIds: { ["peer-a"] })
        XCTAssertFalse(FileManager.default.fileExists(atPath: staged.stageDir.path))
        XCTAssertFalse(manager.hasActiveStaging)
    }

    func testDismissalDoesNotDropLiveSourceWhenMembershipAndReceiptsBrieflyDisappear() throws {
        let manager = SendStageManager(rootDirectory: tempRoot.appending(path: "disconnected-stage"))
        let file = try makeFile(named: "mobile.png", content: "pixels")
        for wasInterrupted in [true, false] {
            let stage = try manager.stage(urls: [file])
            let token = UUID()
            manager.bindOrDiscard(stageDir: stage.stageDir, peersByTransfer: ["a": "mac"],
                                  retainToken: token, attemptIDs: wasInterrupted ? ["a"] : [])
            func receipt(_ status: String) -> NativeFileTransfer {
                NativeFileTransfer(transfer_id: "a", direction: "outgoing", peer_device_id: "mac",
                                   peer_device_name: "Mac", total_files: 1, completed_files: 0,
                                   total_bytes: 6, transferred_bytes: 0, bytes_per_sec: 0, status: status)
            }
            manager.cleanupCompletedTransfers([receipt("transferring")])
            manager.releaseRetainToken(token, for: stage.stageDir, transfers: [], pairedPeerIds: { [] })
            XCTAssertTrue(manager.isTracked(stage.stageDir))
            XCTAssertTrue(FileManager.default.fileExists(atPath: stage.stagedPaths[0]))
            manager.cleanupCompletedTransfers([receipt("completed")], pairedPeerIds: { ["mac"] })
            XCTAssertFalse(manager.isTracked(stage.stageDir))
        }
    }

    func testOrphanSweepAndUnconfirmedWaitForIdleSurviveActiveOffersAndFailedRefresh() throws {
        let stageRoot = tempRoot.appending(path: "stage-orphan", directoryHint: .isDirectory)
        let manager = SendStageManager(rootDirectory: stageRoot)

        // Simulate an untracked staged folder left from before an app restart.
        let priorProcessDir = stageRoot.appending(path: UUID().uuidString, directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: priorProcessDir, withIntermediateDirectories: true)
        _ = try makeFile(named: "persisted.pdf", content: "pdf-bytes", in: priorProcessDir)

        // Also create an unconfirmed (`waitForIdle: true`) stage.
        let source = try makeFile(named: "new.bin", content: "new-bytes")
        let unconfirmedStage = try manager.stage(urls: [source])
        manager.bindOrDiscard(stageDir: unconfirmedStage.stageDir, peersByTransfer: [:], waitForIdle: true)

        // Failed bridge refresh MUST return nil and NEVER delete anything.
        let failedRefresh = manager.refreshTransfers(listTransfers: { #"{"ok":false,"error":"engine stopped"}"# })
        XCTAssertNil(failedRefresh)
        XCTAssertTrue(FileManager.default.fileExists(atPath: priorProcessDir.path))
        XCTAssertTrue(FileManager.default.fileExists(atPath: unconfirmedStage.stageDir.path))

        // Snapshot with a persisted resumable (`needs_sources: true`) transfer -> NOT idle, keep both!
        let busyList = [
            NativeFileTransfer(
                transfer_id: "t-persisted", direction: "outgoing",
                peer_device_id: "peer-x", peer_device_name: "Laptop",
                total_files: 1, completed_files: 0, total_bytes: 9, transferred_bytes: 0,
                bytes_per_sec: 0, status: "failed", needs_sources: true
            ),
        ]
        let busyRefresh = manager.refreshTransfers(listTransfers: { Self.makeTransferListJSON(busyList) })
        XCTAssertEqual(busyRefresh?.count, 1)
        XCTAssertTrue(FileManager.default.fileExists(atPath: priorProcessDir.path))
        XCTAssertTrue(FileManager.default.fileExists(atPath: unconfirmedStage.stageDir.path))

        // Once confirmed idle (only terminal non-resumable transfers remain), BOTH are swept cleanly.
        let idleList = [
            NativeFileTransfer(
                transfer_id: "t-persisted", direction: "outgoing",
                peer_device_id: "peer-x", peer_device_name: "Laptop",
                total_files: 1, completed_files: 1, total_bytes: 9, transferred_bytes: 9,
                bytes_per_sec: 0, status: "completed", needs_sources: false
            ),
        ]
        let idleRefresh = manager.refreshTransfers(listTransfers: { Self.makeTransferListJSON(idleList) })
        XCTAssertEqual(idleRefresh?.count, 1)
        XCTAssertFalse(FileManager.default.fileExists(atPath: priorProcessDir.path))
        XCTAssertFalse(FileManager.default.fileExists(atPath: unconfirmedStage.stageDir.path))
    }

    // MARK: - Multi-Recipient Batch, Bounded Concurrency, Progress & Independent Retry Tests

    func testMultiRecipientBatchFanOutBoundedConcurrencyProgressAndIndependentRetry() async throws {
        let stageRoot = tempRoot.appending(path: "stage-batch", directoryHint: .isDirectory)
        let manager = SendStageManager(rootDirectory: stageRoot)
        let file = try makeFile(named: "deck.pdf", content: String(repeating: "A", count: 1000))
        let staged = try manager.stage(urls: [file])

        let peers = [
            makePeer(id: "offline-1", name: "Studio PC", platform: "Windows", online: false),
            makePeer(id: "online-1", name: "MacBook Pro", platform: "macOS", online: true),
            makePeer(id: "online-2", name: "iPad Pro", platform: "iPadOS", online: true),
            makePeer(id: "online-3", name: "Linux Box", platform: "Linux", online: true),
            makePeer(id: "offline-2", name: "Travel Air", platform: "macOS", online: false),
        ]

        struct FanOutMetrics {
            var inFlight = 0
            var maxInFlight = 0
            var callOrder: [String] = []
            var seenPaths: [[String]] = []
        }
        let metrics = LockedTestState(FanOutMetrics())

        let result = await SendBatchCoordinator.offerToRecipients(
            stage: staged,
            requestedPeerIds: ["offline-1", "online-1", "online-2", "online-3", "offline-2", "unpaired-z", "online-1"],
            peers: peers,
            note: "  Q4 review  ",
            stageManager: manager,
            retainBatchPin: true
        ) { peerId, paths, note in
            XCTAssertEqual(note, "Q4 review")
            metrics.withLock { m in
                m.inFlight += 1
                m.maxInFlight = max(m.maxInFlight, m.inFlight)
                m.callOrder.append(peerId)
                m.seenPaths.append(paths)
            }
            try? await Task.sleep(for: .milliseconds(25))
            metrics.withLock { $0.inFlight -= 1 }

            switch peerId {
            case "online-1":
                return Self.makeTransferJSON(id: "t-1", peerId: peerId, peerName: "MacBook Pro", status: "offered", totalBytes: 1000)
            case "online-2":
                return Self.makeTransferJSON(id: "t-2", peerId: peerId, peerName: "iPad Pro", status: "offered", totalBytes: 1000)
            case "online-3":
                return #"{"ok":false,"error":"Peer timed out"}"#
            case "offline-1":
                return #"{"ok":false,"error":"Interrupted","unconfirmed":true}"#
            case "offline-2":
                return #"{"ok":false,"error":"Peer offline"}"#
            default:
                return #"{"ok":false,"error":"Unexpected peer"}"#
            }
        }

        let recorded = metrics.snapshot()
        // Bounded concurrency <= 3, unpaired peer never called, duplicate peer deduplicated.
        XCTAssertLessThanOrEqual(recorded.maxInFlight, SendBatchCoordinator.maxConcurrentOffers)
        XCTAssertEqual(recorded.callOrder.count, 5)
        XCTAssertFalse(recorded.callOrder.contains("unpaired-z"))
        // All offers shared the exact same read-only staged file paths.
        XCTAssertTrue(recorded.seenPaths.allSatisfy { $0 == staged.stagedPaths })

        XCTAssertEqual(result.startedCount, 2)
        XCTAssertEqual(result.unconfirmedCount, 1)
        XCTAssertEqual(result.failedPeerIds, ["online-3", "offline-2", "unpaired-z"])
        XCTAssertTrue(result.feedbackMessage.contains("Started sending to 2 devices"))
        XCTAssertTrue(result.feedbackMessage.contains("Check active transfers before retrying"))

        var batch = result.batch
        XCTAssertEqual(batch.totalTargets, 6)
        XCTAssertEqual(batch.activeCount, 2)
        XCTAssertEqual(batch.unconfirmedCount, 1)
        XCTAssertEqual(batch.failedCount, 3)
        XCTAssertNotNil(batch.retainToken)
        XCTAssertTrue(batch.canRetry(peerId: "online-3"))
        XCTAssertTrue(batch.canRetry(peerId: "offline-2"))
        // Unconfirmed AND unpaired peers MUST NOT be retryable!
        XCTAssertFalse(batch.canRetry(peerId: "offline-1"))
        XCTAssertFalse(batch.retryablePeerIds.contains("offline-1"))
        XCTAssertFalse(batch.canRetry(peerId: "unpaired-z"))
        XCTAssertFalse(batch.retryablePeerIds.contains("unpaired-z"))
        XCTAssertEqual(batch.recipients.first { $0.peerId == "unpaired-z" }?.isPaired, false)

        // Revoking a previously failed or active peer via reconcile disables Retry for that peer.
        var revokedProbe = batch
        let reducedPaired = Set(peers.map(\.deviceId).filter { $0 != "offline-2" && $0 != "online-2" })
        revokedProbe.reconcile(
            with: [
                NativeFileTransfer(
                    transfer_id: "t-1", direction: "outgoing",
                    peer_device_id: "online-1", peer_device_name: "MacBook Pro",
                    total_files: 1, completed_files: 1, total_bytes: 1000, transferred_bytes: 1000,
                    bytes_per_sec: 0, status: "completed"
                ),
            ],
            pairedPeerIds: reducedPaired
        )
        XCTAssertEqual(revokedProbe.recipients.first { $0.peerId == "offline-2" }?.isPaired, false)
        XCTAssertFalse(revokedProbe.canRetry(peerId: "offline-2"))
        XCTAssertEqual(revokedProbe.recipients.first { $0.peerId == "online-2" }?.isPaired, false)
        XCTAssertFalse(revokedProbe.canRetry(peerId: "online-2"))
        XCTAssertTrue(revokedProbe.canRetry(peerId: "online-3"))

        // Reconcile progress: online-1 completes, online-2 is 50% transferred at 200 B/s.
        batch.reconcile(
            with: [
                NativeFileTransfer(
                    transfer_id: "t-1", direction: "outgoing",
                    peer_device_id: "online-1", peer_device_name: "MacBook Pro",
                    total_files: 1, completed_files: 1, total_bytes: 1000, transferred_bytes: 1000,
                    bytes_per_sec: 0, status: "completed"
                ),
                NativeFileTransfer(
                    transfer_id: "t-2", direction: "outgoing",
                    peer_device_id: "online-2", peer_device_name: "iPad Pro",
                    total_files: 1, completed_files: 0, total_bytes: 1000, transferred_bytes: 500,
                    bytes_per_sec: 200, status: "transferring"
                ),
            ],
            pairedPeerIds: Set(peers.map(\.deviceId))
        )
        XCTAssertEqual(batch.completedCount, 1)
        XCTAssertEqual(batch.aggregateTotalBytes, 6000)
        XCTAssertEqual(batch.aggregateTransferredBytes, 1500)
        XCTAssertEqual(batch.aggregateProgress, 0.25, accuracy: 0.001)
        XCTAssertEqual(batch.aggregateBytesPerSec, 200)
        XCTAssertEqual(batch.targetSummaryBadge, "1/6 delivered")

        // Independent per-recipient retry ONLY sends to `online-3` and skips `.unconfirmed` `offline-1`.
        let retriedPeers = LockedTestState<[String]>([])
        batch = await SendBatchCoordinator.retryRecipients(
            batch: batch,
            peerIds: ["online-3", "offline-1", "online-1"],
            peers: peers,
            stageManager: manager
        ) { peerId, paths, _ in
            retriedPeers.withLock { $0.append(peerId) }
            XCTAssertEqual(paths, staged.stagedPaths)
            return Self.makeTransferJSON(id: "t-3-retry", peerId: peerId, peerName: "Linux Box", status: "offered", totalBytes: 1000)
        }
        XCTAssertEqual(retriedPeers.snapshot(), ["online-3"])
        XCTAssertEqual(batch.recipients.first { $0.peerId == "online-3" }?.transferId, "t-3-retry")
        XCTAssertEqual(batch.recipients.first { $0.peerId == "online-3" }?.phase, .offered)
        // Completed sibling `online-1` stays untouched.
        XCTAssertEqual(batch.recipients.first { $0.peerId == "online-1" }?.phase, .completed)

        // Even after all transfers finish, staged directory stays alive while retainToken is held.
        let allTerminal = [
            NativeFileTransfer(
                transfer_id: "t-1", direction: "outgoing", peer_device_id: "online-1", peer_device_name: "MacBook Pro",
                total_files: 1, completed_files: 1, total_bytes: 1000, transferred_bytes: 1000, bytes_per_sec: 0, status: "completed"
            ),
            NativeFileTransfer(
                transfer_id: "t-2", direction: "outgoing", peer_device_id: "online-2", peer_device_name: "iPad Pro",
                total_files: 1, completed_files: 1, total_bytes: 1000, transferred_bytes: 1000, bytes_per_sec: 0, status: "completed"
            ),
            NativeFileTransfer(
                transfer_id: "t-3-retry", direction: "outgoing", peer_device_id: "online-3", peer_device_name: "Linux Box",
                total_files: 1, completed_files: 1, total_bytes: 1000, transferred_bytes: 1000, bytes_per_sec: 0, status: "completed"
            ),
        ]
        manager.cleanupCompletedTransfers(allTerminal)
        XCTAssertTrue(FileManager.default.fileExists(atPath: staged.stageDir.path))

        // Releasing retainToken with confirmed idle snapshot cleans up stageDir safely.
        let token = try XCTUnwrap(batch.retainToken)
        manager.releaseRetainToken(token, for: staged.stageDir, transfers: allTerminal)
        XCTAssertFalse(FileManager.default.fileExists(atPath: staged.stageDir.path))
    }

    func testSingleRecipientPreservationAndAutoCleanupOnCompletion() async throws {
        let stageRoot = tempRoot.appending(path: "stage-single", directoryHint: .isDirectory)
        let manager = SendStageManager(rootDirectory: stageRoot)
        let file = try makeFile(named: "notes.md", content: "# Hello")
        let staged = try manager.stage(urls: [file])
        let mac = makePeer(id: "mac-1", name: "MacBook Pro", online: true)

        let result = await SendBatchCoordinator.offerToRecipients(
            stage: staged,
            requestedPeerIds: ["mac-1"],
            peers: [mac],
            note: nil,
            stageManager: manager,
            retainBatchPin: true
        ) { peerId, _, _ in
            Self.makeTransferJSON(id: "t-single", peerId: peerId, peerName: "MacBook Pro", status: "offered", totalBytes: 7)
        }

        XCTAssertEqual(result.startedCount, 1)
        XCTAssertEqual(result.feedbackMessage, "Started sending to 1 device")
        XCTAssertEqual(result.batch.totalTargets, 1)
        XCTAssertEqual(result.batch.fileSummaryLabel, "notes.md")
        XCTAssertEqual(result.batch.targetSummaryBadge, "Waiting")

        var batch = result.batch
        let completedSnapshot = [
            NativeFileTransfer(
                transfer_id: "t-single", direction: "outgoing",
                peer_device_id: "mac-1", peer_device_name: "MacBook Pro",
                total_files: 1, completed_files: 1, total_bytes: 7, transferred_bytes: 7,
                bytes_per_sec: 0, status: "completed"
            ),
        ]
        batch.reconcile(with: completedSnapshot, pairedPeerIds: Set(["mac-1"]))
        XCTAssertTrue(batch.isAllCompleted)
        XCTAssertEqual(batch.targetSummaryBadge, "Delivered")
        XCTAssertEqual(batch.aggregateProgress, 1.0, accuracy: 0.001)

        if let token = batch.retainToken {
            manager.releaseRetainToken(token, for: staged.stageDir, transfers: completedSnapshot)
        }
        XCTAssertFalse(FileManager.default.fileExists(atPath: staged.stageDir.path))
    }

    // MARK: - Offline SharedQueue & Share Extension Multi-Recipient Handoff Tests

    func testSharedQueueLegacyDecodingAndOfflineMultiRecipientEnqueue() throws {
        // 1. Legacy manifest JSON without `targetRecipients` decodes cleanly.
        let legacyID = UUID()
        let legacyJSON = """
        {
          "id": "\(legacyID.uuidString)",
          "createdAt": "2026-01-01T00:00:00Z",
          "destination": "directTransfer",
          "targetPeerId": "mac-legacy",
          "targetPeerName": "MacBook",
          "tags": [],
          "items": [],
          "status": "queued",
          "attempts": 0
        }
        """
        let decoder = JSONDecoder()
        decoder.dateDecodingStrategy = .iso8601
        let decodedLegacy = try decoder.decode(SharedQueueEntry.self, from: Data(legacyJSON.utf8))
        XCTAssertEqual(decodedLegacy.resolvedTargetPeerIds, ["mac-legacy"])
        XCTAssertEqual(decodedLegacy.resolvedTargetRecipients, [
            SharedTransferRecipient(deviceId: "mac-legacy", name: "MacBook")
        ])
        XCTAssertEqual(decodedLegacy.targetPeerName, "MacBook")
        XCTAssertTrue(decodedLegacy.requiresSendConfirmation)
        let interrupted = legacyJSON.replacingOccurrences(of: #""attempts": 0"#, with: #""attempts": 1"#)
        let legacyRetry = try decoder.decode(SharedQueueEntry.self, from: Data(interrupted.utf8))
        XCTAssertEqual(legacyRetry.status, .failed)
        XCTAssertTrue(legacyRetry.pendingRecipients.isEmpty)
        XCTAssertEqual(legacyRetry.unconfirmedPeerIds, ["mac-legacy"])

        // 2. Offline multi-recipient enqueue stages files safely and persists manifest.
        let queueRoot = tempRoot.appending(path: "offline-queue", directoryHint: .isDirectory)
        let dir1 = tempRoot.appending(path: "q1", directoryHint: .isDirectory)
        let dir2 = tempRoot.appending(path: "q2", directoryHint: .isDirectory)
        let f1 = try makeFile(named: "photo.jpg", content: "jpg-bytes-1", in: dir1)
        let f2 = try makeFile(named: "photo.jpg", content: "jpg-bytes-2", in: dir2)

        let recipients = [
            SharedTransferRecipient(deviceId: "mac-1", name: "MacBook"),
            SharedTransferRecipient(deviceId: "pc-2", name: "Office PC"),
            SharedTransferRecipient(deviceId: "ipad-3", name: "iPad"),
        ]
        let queued = try SharedImportQueue.enqueueDirectTransfer(
            urls: [f1, f2],
            recipients: recipients,
            note: "Offline handoff",
            overrideRoot: queueRoot
        )
        XCTAssertEqual(queued.destination, .directTransfer)
        XCTAssertEqual(queued.resolvedTargetPeerIds, ["mac-1", "pc-2", "ipad-3"])
        XCTAssertEqual(queued.targetPeerName, "MacBook +2 more")
        XCTAssertEqual(queued.items.count, 2)

        let listed = SharedImportQueue.listEntries(overrideRoot: queueRoot)
        XCTAssertEqual(listed.count, 1)
        XCTAssertEqual(listed[0].id, queued.id)

        XCTAssertEqual(try SharedNativeCapture.resolveDirectTransferFiles(for: queued, overrideRoot: queueRoot).count, 2)
    }

    func testShareRequiresExplicitHostConfirmationAndCannotReplay() throws {
        let root = try XCTUnwrap(tempRoot)
        let id = UUID()
        let files = try SharedImportQueue.createStagingDirectory(for: id, overrideRoot: root)
        _ = try makeFile(named: "one.txt", content: "fixture", in: files)
        let entry = SharedQueueEntry(
            id: id, destination: .directTransfer,
            targetRecipients: [.init(deviceId: "one", name: "Laptop")],
            requiresSendConfirmation: true,
            items: [.init(kind: .file, relativePath: "files/one.txt", fileName: "one.txt", byteSize: 7)]
        )
        try SharedImportQueue.enqueue(entry, overrideRoot: root)
        XCTAssertThrowsError(try SharedImportQueue.enqueue(entry, overrideRoot: root))
        let reviewed = try XCTUnwrap(SharedImportQueue.listEntries(overrideRoot: root).first)
        XCTAssertTrue(reviewed.requiresSendConfirmation)
        XCTAssertNil(SharedImportQueue.claimEntry(id: id, overrideRoot: root))
        SharedImportQueue.retry(id: id, overrideRoot: root)
        XCTAssertNil(SharedImportQueue.claimNextQueuedEntry(overrideRoot: root))
        try SharedImportQueue.confirmSend(reviewed, overrideRoot: root)
        XCTAssertThrowsError(try SharedImportQueue.confirmSend(reviewed, overrideRoot: root))
        let claim = try XCTUnwrap(SharedImportQueue.claimNextQueuedEntry(overrideRoot: root))
        XCTAssertThrowsError(try SharedImportQueue.discardTransfer(reviewed, transfers: [], overrideRoot: root))
        XCTAssertThrowsError(try SharedImportQueue.discardTransfer(claim, transfers: [], overrideRoot: root))
        SharedImportQueue.discardStagingDirectory(for: id, overrideRoot: root)
        SharedImportQueue.requeueInterrupted(id: id, overrideRoot: root)
        XCTAssertNil(SharedImportQueue.claimNextQueuedEntry(overrideRoot: root))
        let raw = SharedImportQueue.offerQueuedFile(claim: claim, peerId: "one", overrideRoot: root) {
            Self.makeTransferJSON(id: "sent", peerId: "one", peerName: "Laptop", status: "completed")
        }
        guard case .started = SendOfferResponse.parse(raw) else { return XCTFail("Expected a receipt") }
        _ = SharedImportQueue.offerQueuedFile(claim: claim, peerId: "one", overrideRoot: root) {
            XCTFail("A checkpointed device was offered twice")
            return ""
        }
        // Crash after native success but before final queue cleanup.
        SharedImportQueue.recoverInterruptedImports(staleAfter: 0, overrideRoot: root)
        XCTAssertTrue(SharedImportQueue.listEntries(overrideRoot: root).isEmpty)
        XCTAssertFalse(FileManager.default.fileExists(atPath: files.path))
    }

    func testQueueCheckpointsDuringConcurrentFanOutAndOnlyRetriesKnownFailures() async throws {
        let root = try XCTUnwrap(tempRoot)
        let manager = SendStageManager(rootDirectory: root.appending(path: "host-stage"))
        let peers = ["accepted", "failed", "unknown"].map { makePeer(id: $0, name: $0) }
        let queued = try SharedImportQueue.enqueueDirectTransfer(
            urls: [try makeFile(named: "sample.txt", content: "sample")],
            recipients: peers.map { .init(deviceId: $0.id, name: $0.name) },
            overrideRoot: root
        )
        let claim = try XCTUnwrap(SharedImportQueue.claimNextQueuedEntry(overrideRoot: root))
        let originals = try SharedNativeCapture.resolveDirectTransferFiles(for: claim, overrideRoot: root)
        let stage = try manager.stage(urls: originals, requireAll: true)
        let outcome = await SendBatchCoordinator.offerToRecipients(
            stage: stage, requestedPeerIds: claim.pendingRecipients.map(\.deviceId),
            peers: peers, note: nil, stageManager: manager
        ) { peerId, paths, _ in
            XCTAssertEqual(paths, stage.stagedPaths)
            XCTAssertNotEqual(paths, originals.map(\.path))
            return SharedImportQueue.offerQueuedFile(claim: claim, peerId: peerId, overrideRoot: root) {
                switch peerId {
                case "accepted":
                    return Self.makeTransferJSON(id: "transfer", peerId: peerId, peerName: peerId)
                case "failed":
                    return #"{"ok":false,"error":"offline"}"#
                default:
                    return #"{"ok":false,"unconfirmed":true}"#
                }
            }
        }
        let live = try XCTUnwrap(outcome.startedBatch)
        XCTAssertEqual(live.recipients.map(\.peerId), ["accepted"])
        XCTAssertTrue(live.retryablePeerIds.isEmpty)
        try SharedImportQueue.finishDirectTransfer(claim, overrideRoot: root)
        let pending = try XCTUnwrap(SharedImportQueue.listEntries(overrideRoot: root).first)
        XCTAssertEqual(pending.status, .failed)
        XCTAssertEqual(pending.resolvedTargetPeerIds, ["failed", "unknown"])
        XCTAssertEqual(pending.pendingRecipients.map(\.deviceId), ["failed"])
        XCTAssertEqual(pending.unconfirmedPeerIds, ["unknown"])
        SharedImportQueue.retry(id: queued.id, overrideRoot: root)
        XCTAssertNil(SharedImportQueue.claimNextQueuedEntry(overrideRoot: root))
        try SharedImportQueue.confirmSend(pending, overrideRoot: root)
        let retry = try XCTUnwrap(SharedImportQueue.claimNextQueuedEntry(overrideRoot: root))
        XCTAssertThrowsError(try SharedImportQueue.finishDirectTransfer(claim, overrideRoot: root))
        _ = SharedImportQueue.offerQueuedFile(claim: claim, peerId: "failed", overrideRoot: root) {
            XCTFail("Stale attempt was allowed to send")
            return ""
        }
        _ = SharedImportQueue.offerQueuedFile(claim: retry, peerId: "failed", overrideRoot: root) {
            Self.makeTransferJSON(id: "retry", peerId: "failed", peerName: "failed")
        }
        try SharedImportQueue.finishDirectTransfer(retry, overrideRoot: root)
        let held = try XCTUnwrap(SharedImportQueue.listEntries(overrideRoot: root).first)
        XCTAssertEqual(held.resolvedTargetPeerIds, ["unknown"])
        XCTAssertThrowsError(try SharedImportQueue.confirmSend(held, overrideRoot: root))
        XCTAssertTrue(FileManager.default.fileExists(atPath: originals[0].path))
        let active = NativeFileTransfer(
            transfer_id: "pending", direction: "outgoing", peer_device_id: "unknown", peer_device_name: "Device",
            total_files: 1, completed_files: 0, total_bytes: 6, transferred_bytes: 0,
            bytes_per_sec: 0, status: "failed", needs_sources: true
        )
        XCTAssertThrowsError(try SharedImportQueue.discardTransfer(held, transfers: [active], overrideRoot: root))
        try SharedImportQueue.discardTransfer(held, transfers: [], overrideRoot: root)
        XCTAssertFalse(FileManager.default.fileExists(atPath: originals[0].path))
        manager.releaseRetainToken(try XCTUnwrap(live.retainToken), for: stage.stageDir)
        manager.cleanupCompletedTransfers([
            NativeFileTransfer(
                transfer_id: "transfer", direction: "outgoing", peer_device_id: "accepted", peer_device_name: "Laptop",
                total_files: 1, completed_files: 0, total_bytes: 6, transferred_bytes: 0,
                bytes_per_sec: 0, status: "failed", needs_sources: true
            )
        ])
        XCTAssertTrue(FileManager.default.fileExists(atPath: stage.stagedPaths[0]))
    }

    func testInterruptedOfferNeverReplaysOrBlocksUnattemptedSiblings() throws {
        let root = try XCTUnwrap(tempRoot)
        let recipients = ["started", "interrupted", "waiting"].map { SharedTransferRecipient(deviceId: $0, name: $0) }
        try SharedImportQueue.enqueueDirectTransfer(
            urls: [try makeFile(named: "sample.txt", content: "fixture")], recipients: recipients, overrideRoot: root
        )
        let claim = try XCTUnwrap(SharedImportQueue.claimNextQueuedEntry(overrideRoot: root))
        _ = SharedImportQueue.offerQueuedFile(claim: claim, peerId: "started", overrideRoot: root) {
            Self.makeTransferJSON(id: "t", peerId: "started", peerName: "started")
        }
        _ = SharedImportQueue.offerQueuedFile(claim: claim, peerId: "interrupted", overrideRoot: root) {
            // Simulate process death after Rust persisted the offer but before the reply could be recorded.
            SharedImportQueue.recoverInterruptedImports(staleAfter: 0, overrideRoot: root)
            return Self.makeTransferJSON(id: "u", peerId: "interrupted", peerName: "interrupted")
        }
        let recovered = try XCTUnwrap(SharedImportQueue.listEntries(overrideRoot: root).first)
        XCTAssertEqual(recovered.status, .failed)
        XCTAssertEqual(recovered.unconfirmedPeerIds, ["interrupted"])
        XCTAssertEqual(recovered.pendingRecipients.map(\.deviceId), ["waiting"])
        XCTAssertNil(SharedImportQueue.claimNextQueuedEntry(overrideRoot: root))
        try SharedImportQueue.confirmSend(recovered, overrideRoot: root)
        let retry = try XCTUnwrap(SharedImportQueue.claimNextQueuedEntry(overrideRoot: root))
        XCTAssertEqual(retry.pendingRecipients.map(\.deviceId), ["waiting"])
        _ = SharedImportQueue.offerQueuedFile(claim: retry, peerId: "interrupted", overrideRoot: root) {
            XCTFail("An interrupted offer must remain on hold")
            return ""
        }
    }

    func testQueuedStagingRejectsPartialCopiesMissingItemsAndEscapingLinks() throws {
        let root = try XCTUnwrap(tempRoot)
        let manager = SendStageManager(rootDirectory: root.appending(path: "stages"))
        let source = try makeFile(named: "a.txt", content: "first")
        let other = try makeFile(named: "b.txt", content: "second")
        let entry = try SharedImportQueue.enqueueDirectTransfer(
            urls: [source, other], recipients: [.init(deviceId: "peer", name: "Peer")], overrideRoot: root
        )
        let urls = try SharedNativeCapture.resolveDirectTransferFiles(for: entry, overrideRoot: root)
        try FileManager.default.removeItem(at: urls[1])
        XCTAssertThrowsError(try SharedNativeCapture.resolveDirectTransferFiles(for: entry, overrideRoot: root))
        XCTAssertThrowsError(try manager.stage(urls: urls, requireAll: true))
        XCTAssertFalse(manager.hasActiveStaging)
        XCTAssertTrue(FileManager.default.fileExists(atPath: urls[0].path))
        try FileManager.default.createSymbolicLink(at: urls[1], withDestinationURL: other)
        XCTAssertThrowsError(try SharedNativeCapture.resolveDirectTransferFiles(for: entry, overrideRoot: root))
        XCTAssertThrowsError(try manager.stage(urls: [urls[0].deletingLastPathComponent()], requireAll: true))
        var mixed = entry
        mixed.items[1].relativePath = nil
        XCTAssertThrowsError(try SharedNativeCapture.resolveDirectTransferFiles(for: mixed, overrideRoot: root))
        XCTAssertTrue(FileManager.default.fileExists(atPath: other.path))
        XCTAssertEqual(SharedImportQueue.listEntries(overrideRoot: root).first?.id, entry.id)
    }

    func testReceiptsCannotRestoreInvalidRetries() async throws {
        let manager = SendStageManager(rootDirectory: tempRoot.appending(path: "host-stage"))
        let stage = try manager.stage(urls: [try makeFile(named: "test", content: "fixture")])
        let peers = ["removed", "resuming", "unknown"].map { makePeer(id: $0, name: $0) }
        let outcome = await SendBatchCoordinator.offerToRecipients(
            stage: stage, requestedPeerIds: peers.map(\.id), peers: peers, note: nil, stageManager: manager
        ) { peerId, _, _ in
            Self.makeTransferJSON(id: peerId, peerId: peerId == "unknown" ? "wrong" : peerId, peerName: peerId)
        }
        var batch = outcome.batch
        let transfers = ["removed", "resuming"].map { peerId in
            NativeFileTransfer(
                transfer_id: peerId, direction: "outgoing", peer_device_id: peerId, peer_device_name: peerId,
                total_files: 1, completed_files: 0, total_bytes: 7, transferred_bytes: 0,
                bytes_per_sec: 0, status: "failed", needs_sources: peerId == "resuming"
            )
        }
        batch.reconcile(with: transfers, pairedPeerIds: ["resuming"])
        batch.reconcile(with: transfers, pairedPeerIds: ["resuming", "unknown"])
        XCTAssertTrue(batch.retryablePeerIds.isEmpty)
        XCTAssertEqual(batch.unconfirmedCount, 1)
        var missing = outcome.batch
        missing.reconcile(with: [transfers[1]], pairedPeerIds: ["resuming"])
        missing.reconcile(with: [], pairedPeerIds: [])
        missing.reconcile(with: [], pairedPeerIds: Set(peers.map(\.id)))
        XCTAssertTrue(missing.retryablePeerIds.isEmpty)
        XCTAssertEqual(missing.unconfirmedCount, 3)
        missing.reconcile(with: transfers, pairedPeerIds: Set(peers.map(\.id)))
        XCTAssertEqual(missing.retryablePeerIds, ["removed"])
        XCTAssertEqual(missing.unconfirmedCount, 1)
        _ = await SendBatchCoordinator.retryRecipients(
            batch: batch, peerIds: peers.map(\.id), peers: peers, stageManager: manager
        ) { _, _, _ in
            XCTFail("Revoked, auto-resuming and unconfirmed recipients cannot be retried")
            return ""
        }
    }

    func testRetryRejectsAStageMissingOneFile() async throws {
        let manager = SendStageManager(rootDirectory: tempRoot.appending(path: "retry-stage"))
        let stage = try manager.stage(urls: [
            try makeFile(named: "one.txt", content: "1"),
            try makeFile(named: "two.txt", content: "2")
        ])
        let peer = makePeer(id: "laptop", name: "Laptop")
        let result = await SendBatchCoordinator.offerToRecipients(
            stage: stage, requestedPeerIds: [peer.id], peers: [peer], note: nil, stageManager: manager
        ) { _, _, _ in
            #"{"ok":false,"error":"offline"}"#
        }
        try FileManager.default.removeItem(atPath: stage.stagedPaths[1])
        let retried = await SendBatchCoordinator.retryRecipients(
            batch: result.batch, peerIds: [peer.id], peers: [peer], stageManager: manager
        ) { _, _, _ in
            XCTFail("A partial retry must not enter Rust")
            return ""
        }
        XCTAssertFalse(retried.hasRetainedStage)
        XCTAssertTrue(retried.retryablePeerIds.isEmpty)
        XCTAssertFalse(manager.hasActiveStaging)
    }

    // MARK: - PRO-219 Transfer Sources JSON Contract, Stored-Clip Retries & Cancellation Tests

    func testTransferSourcesJSONContractExternalArrayVsStoredClipObject() throws {
        // 1. External file sends (empty sourceItemIDs) encode as a plain JSON array of path strings.
        let externalJSON = UniSyncIOSBridge.encodeTransferSourcesJSON(
            filePaths: ["/tmp/a.png", "/tmp/b.pdf"]
        )
        let externalParsed = try JSONSerialization.jsonObject(with: Data(externalJSON.utf8))
        XCTAssertEqual(externalParsed as? [String], ["/tmp/a.png", "/tmp/b.pdf"])

        // 2. Stored clipboard clip sends encode as {"paths":[...],"item_ids":[...]} with exact keys only,
        // deduplicated and lowercased UUID strings matching Rust TransferSources(deny_unknown_fields).
        let id1 = UUID()
        let id2 = UUID()
        let storedJSON = UniSyncIOSBridge.encodeTransferSourcesJSON(
            filePaths: ["/staged/photo.png", "/staged/doc.pdf"],
            sourceItemIDs: [id1, id2, id1]
        )
        let storedObject = try XCTUnwrap(
            JSONSerialization.jsonObject(with: Data(storedJSON.utf8)) as? [String: Any]
        )
        XCTAssertEqual(Set(storedObject.keys), Set(["paths", "item_ids"]))
        XCTAssertEqual(storedObject["paths"] as? [String], ["/staged/photo.png", "/staged/doc.pdf"])
        XCTAssertEqual(
            storedObject["item_ids"] as? [String],
            [id1.uuidString.lowercased(), id2.uuidString.lowercased()]
        )
    }

    func testStoredClipBatchPreservesSourceItemIDsAcrossRetriesAndCodablePersistence() async throws {
        let manager = SendStageManager(rootDirectory: tempRoot.appending(path: "stored-retry-stage"))
        let file1 = try makeFile(named: "photo.png", content: "png-bytes")
        let file2 = try makeFile(named: "spec.pdf", content: "pdf-bytes")
        let stage = try manager.stage(urls: [file1, file2], requireAll: true)
        let peer = makePeer(id: "mac-1", name: "MacBook", online: true)
        let clipA = UUID()
        let clipB = UUID()

        let offeredPayloads = LockedTestState<[String]>([])
        let initial = await SendBatchCoordinator.offerToRecipients(
            stage: stage,
            requestedPeerIds: [peer.id],
            peers: [peer],
            note: nil,
            sourceItemIDs: [clipA, clipB, clipA],
            stageManager: manager,
            retainBatchPin: true,
            sendWithSources: { _, paths, _, itemIDs in
                let payload = UniSyncIOSBridge.encodeTransferSourcesJSON(filePaths: paths, sourceItemIDs: itemIDs)
                offeredPayloads.withLock { $0.append(payload) }
                return #"{"ok":false,"error":"Peer offline"}"#
            }
        )

        XCTAssertTrue(initial.isAllFailed)
        XCTAssertEqual(initial.primaryFailureMessage, "Peer offline")
        XCTAssertEqual(initial.batch.sourceItemIDs, [clipA, clipB])
        XCTAssertTrue(initial.batch.hasSourceItemRestrictions)

        // Verify initial offer payload carried {"paths":[...],"item_ids":[...]}.
        let firstObj = try XCTUnwrap(
            JSONSerialization.jsonObject(with: Data(try XCTUnwrap(offeredPayloads.snapshot().first).utf8)) as? [String: Any]
        )
        XCTAssertEqual(Set(firstObj.keys), Set(["paths", "item_ids"]))
        XCTAssertEqual(firstObj["item_ids"] as? [String], [clipA.uuidString.lowercased(), clipB.uuidString.lowercased()])

        // Persist and decode SendBatchState -> sourceItemIDs MUST survive Codable round-trip.
        let encoded = try JSONEncoder().encode(initial.batch)
        let decoded = try JSONDecoder().decode(SendBatchState.self, from: encoded)
        XCTAssertEqual(decoded, initial.batch)
        XCTAssertEqual(decoded.sourceItemIDs, [clipA, clipB])

        // Legacy SendBatchState JSON without `sourceItemIDs` decodes backward-compatibly as [].
        var legacyDict = try XCTUnwrap(JSONSerialization.jsonObject(with: encoded) as? [String: Any])
        legacyDict.removeValue(forKey: "sourceItemIDs")
        let legacyDecoded = try JSONDecoder().decode(
            SendBatchState.self,
            from: JSONSerialization.data(withJSONObject: legacyDict)
        )
        XCTAssertEqual(legacyDecoded.sourceItemIDs, [])

        // Legacy 3-arg retry overload MUST refuse to strip stored-clip sourceItemIDs.
        let refused = await SendBatchCoordinator.retryRecipients(
            batch: decoded,
            peerIds: [peer.id],
            peers: [peer],
            stageManager: manager
        ) { _, _, _ in
            XCTFail("Stored-clip retry must never drop sourceItemIDs")
            return ""
        }
        XCTAssertEqual(refused.sourceItemIDs, [clipA, clipB])
        XCTAssertEqual(refused.recipients.first?.phase, .failed("Stored clip retry requires source clip checks."))

        // Source-aware manual retry MUST re-send {"paths":[...],"item_ids":[...]} with every source UUID.
        let retryPayloads = LockedTestState<[String]>([])
        let retried = await SendBatchCoordinator.retryRecipients(
            batch: decoded,
            peerIds: [peer.id],
            peers: [peer],
            stageManager: manager,
            sendWithSources: { peerId, paths, _, itemIDs in
                let payload = UniSyncIOSBridge.encodeTransferSourcesJSON(filePaths: paths, sourceItemIDs: itemIDs)
                retryPayloads.withLock { $0.append(payload) }
                return Self.makeTransferJSON(id: "t-retry-1", peerId: peerId, peerName: "MacBook", status: "offered")
            }
        )
        XCTAssertEqual(retried.sourceItemIDs, [clipA, clipB])
        XCTAssertEqual(retried.recipients.first?.transferId, "t-retry-1")
        XCTAssertEqual(retried.recipients.first?.phase, .offered)
        let retryObj = try XCTUnwrap(
            JSONSerialization.jsonObject(with: Data(try XCTUnwrap(retryPayloads.snapshot().first).utf8)) as? [String: Any]
        )
        XCTAssertEqual(Set(retryObj.keys), Set(["paths", "item_ids"]))
        XCTAssertEqual(retryObj["paths"] as? [String], stage.stagedPaths)
        XCTAssertEqual(retryObj["item_ids"] as? [String], [clipA.uuidString.lowercased(), clipB.uuidString.lowercased()])

        if let token = retried.retainToken, let dir = retried.stageDir {
            manager.releaseRetainToken(token, for: dir)
        }
    }

    func testStagingCopiesNestedFilesInChunksAndRefusesLinksInsideFolders() throws {
        let manager = SendStageManager(rootDirectory: tempRoot.appending(path: "staged"))
        let source = tempRoot.appending(path: "source", directoryHint: .isDirectory)
        let nested = source.appending(path: "nested", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: nested, withIntermediateDirectories: true)
        let bytes = Data(repeating: 0x39, count: 512 * 1024 + 13)
        try bytes.write(to: nested.appending(path: "long.png"))
        try Data().write(to: source.appending(path: "empty"))
        let stage = try manager.stage(urls: [source], requireAll: true)
        let copy = URL(fileURLWithPath: try XCTUnwrap(stage.stagedPaths.first))
        XCTAssertEqual(stage.totalBytes, Int64(bytes.count))
        XCTAssertEqual(try Data(contentsOf: copy.appending(path: "nested/long.png")), bytes)
        XCTAssertEqual(try Data(contentsOf: copy.appending(path: "empty")), Data())
        manager.bindOrDiscard(stageDir: stage.stageDir, peersByTransfer: [:])
        let unrelated = try makeFile(named: "outside", content: "not selected")
        try FileManager.default.createSymbolicLink(at: nested.appending(path: "link"), withDestinationURL: unrelated)
        XCTAssertThrowsError(try manager.stage(urls: [source], requireAll: true))
        XCTAssertFalse(manager.hasActiveStaging)
        XCTAssertTrue(FileManager.default.fileExists(atPath: unrelated.path))
    }

    func testAllOrNothingStagingAndCancelledStagingCleanUpCompletely() async throws {
        let stageRoot = tempRoot.appending(path: "all-or-nothing-stage", directoryHint: .isDirectory)
        let manager = SendStageManager(rootDirectory: stageRoot)
        let good = try makeFile(named: "good.png", content: "good-bytes")
        let missing = tempRoot.appending(path: "missing.png")

        // 1. requireAll: true aborts on missing sibling and removes the entire partial stage dir.
        XCTAssertThrowsError(try manager.stage(urls: [good, missing], requireAll: true))
        XCTAssertFalse(manager.hasActiveStaging)
        let afterFail = (try? FileManager.default.contentsOfDirectory(atPath: stageRoot.path)) ?? []
        XCTAssertTrue(afterFail.isEmpty, "Partial stage directory must be discarded when requireAll fails")

        // 2. Stored-clip coordinator rejects a partial stage (failedCount > 0) and discards it without offering.
        let partialStage = try manager.stage(urls: [good, missing], requireAll: false)
        XCTAssertEqual(partialStage.failedCount, 1)
        let peer = makePeer(id: "mac-1", name: "MacBook")
        let offer = await SendBatchCoordinator.offerToRecipients(
            stage: partialStage,
            requestedPeerIds: [peer.id],
            peers: [peer],
            note: nil,
            sourceItemIDs: [UUID()],
            stageManager: manager,
            sendWithSources: { _, _, _, _ in
                XCTFail("Partial stored-clip stage must never be offered")
                return ""
            }
        )
        XCTAssertTrue(offer.isAllFailed)
        XCTAssertFalse(manager.hasActiveStaging)
        XCTAssertFalse(FileManager.default.fileExists(atPath: partialStage.stageDir.path))

        // 3. Cancelled task aborts staging inside SendStageManager.stage with CancellationError
        // and leaves no staged files behind.
        let cancelledTask = Task { () throws -> StagedSendResult in
            while !Task.isCancelled {
                await Task.yield()
            }
            return try manager.stage(urls: [good], requireAll: true)
        }
        cancelledTask.cancel()
        do {
            _ = try await cancelledTask.value
            XCTFail("Cancelled staging must throw CancellationError")
        } catch is CancellationError {
            XCTAssertFalse(manager.hasActiveStaging)
            let afterCancel = (try? FileManager.default.contentsOfDirectory(atPath: stageRoot.path)) ?? []
            XCTAssertTrue(afterCancel.isEmpty)
        }
    }

    func testPartitionRetryPeerIdsSeparatesFileAndTextOnlyRetriesAndPreservesCodable() throws {
        let clipA = UUID()
        let clipB = UUID()
        let batch = SendBatchState(
            stageDir: tempRoot.appending(path: "retained"),
            retainToken: UUID(),
            stagedPaths: [tempRoot.appending(path: "retained/photo.png").path],
            sourceItemIDs: [UUID()],
            recipients: [
                SendRecipientState(peerId: "failed-file", peerName: "Mac", phase: .failed("Offline"), pendingTextItemIDs: [clipA, clipB, clipA]),
                SendRecipientState(peerId: "offered-text", peerName: "PC", transferId: "t-pc", phase: .offered, pendingTextItemIDs: [clipB]),
                SendRecipientState(peerId: "completed-text", peerName: "iPad", transferId: "t-ipad", phase: .completed, pendingTextItemIDs: [clipA]),
                SendRecipientState(peerId: "unconfirmed", peerName: "Linux", phase: .unconfirmed("Interrupted"), pendingTextItemIDs: [clipA]),
                SendRecipientState(peerId: "revoked", peerName: "Old", transferId: "t-old", phase: .completed, isPaired: false, pendingTextItemIDs: [clipA]),
                SendRecipientState(peerId: "done", peerName: "Done", transferId: "t-done", phase: .completed, pendingTextItemIDs: [])
            ]
        )

        let partition = batch.partitionRetryPeerIds([
            "failed-file", "offered-text", "completed-text", "unconfirmed", "revoked", "done", "offered-text"
        ])
        XCTAssertEqual(partition.filePeerIds, ["failed-file"])
        XCTAssertEqual(partition.textOnlyPeerIds, ["offered-text", "completed-text"])
        XCTAssertEqual(batch.retryablePeerIds, ["failed-file"])
        XCTAssertEqual(batch.retryableTextPeerIds, ["offered-text", "completed-text"])
        XCTAssertEqual(batch.retryableAnyPeerIds, ["failed-file", "offered-text", "completed-text"])

        // When staged files are cleared, failed file retry stops while text-only retries remain available.
        var withoutStage = batch
        withoutStage.stageDir = nil
        withoutStage.retainToken = nil
        withoutStage.stagedPaths = []
        let noStagePartition = withoutStage.partitionRetryPeerIds([
            "failed-file", "offered-text", "completed-text", "unconfirmed", "revoked"
        ])
        XCTAssertEqual(noStagePartition.filePeerIds, [])
        XCTAssertEqual(noStagePartition.textOnlyPeerIds, ["offered-text", "completed-text"])

        // Codable omits pendingTextItemIDs when nil/empty and preserves deduplicated IDs when set.
        let encoded = try JSONEncoder().encode(batch)
        let rawObj = try XCTUnwrap(JSONSerialization.jsonObject(with: encoded) as? [String: Any])
        let rawRecipients = try XCTUnwrap(rawObj["recipients"] as? [[String: Any]])
        XCTAssertNil(rawRecipients.first { $0["peerId"] as? String == "done" }?["pendingTextItemIDs"])
        let decoded = try JSONDecoder().decode(SendBatchState.self, from: encoded)
        XCTAssertEqual(decoded.recipients.first { $0.peerId == "failed-file" }?.pendingTextItemIDs, [clipA, clipB])
        XCTAssertNil(decoded.recipients.first { $0.peerId == "done" }?.pendingTextItemIDs)
    }

    func testMultiChunkStagingCopiesAcrossChunkBoundariesAndRespectsCancellation() async throws {
        let stageRoot = tempRoot.appending(path: "multi-chunk-stage", directoryHint: .isDirectory)
        let manager = SendStageManager(rootDirectory: stageRoot)
        let payload = Data((0..<(1024 * 1024 + 131_077)).map { UInt8($0 & 0xFF) })
        let source = tempRoot.appending(path: "large-photo.png")
        try payload.write(to: source)

        let staged = try manager.stage(urls: [source], requireAll: true)
        let copiedURL = URL(fileURLWithPath: try XCTUnwrap(staged.stagedPaths.first))
        XCTAssertEqual(staged.totalBytes, Int64(payload.count))
        XCTAssertEqual(try Data(contentsOf: copiedURL), payload)
        manager.bindOrDiscard(stageDir: staged.stageDir, peersByTransfer: [:])
        XCTAssertFalse(manager.hasActiveStaging)

        let targetDir = tempRoot.appending(path: "cancel-direct", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: targetDir, withIntermediateDirectories: true)
        let cancelledDirect = Task { () throws -> (url: URL, byteSize: Int64) in
            while !Task.isCancelled {
                await Task.yield()
            }
            return try SendStageManager.stageItem(from: source, into: targetDir)
        }
        cancelledDirect.cancel()
        do {
            _ = try await cancelledDirect.value
            XCTFail("Cancelled stageItem must throw CancellationError")
        } catch is CancellationError {
            let leftover = (try? FileManager.default.contentsOfDirectory(atPath: targetDir.path)) ?? []
            XCTAssertTrue(leftover.isEmpty)
        }
    }
}
