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

        // 4. Peer B confirmed revoked from Circle -> safe to delete!
        manager.cleanupCompletedTransfers([], pairedPeerIds: { Set(["peer-a"]) })
        XCTAssertFalse(FileManager.default.fileExists(atPath: staged.stageDir.path))
        XCTAssertFalse(manager.hasActiveStaging)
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

        // Narrowing pending recipients keeps ONLY undelivered peers and updates summary.
        SharedImportQueue.updatePendingRecipients(
            id: queued.id,
            remainingRecipients: [SharedTransferRecipient(deviceId: "pc-2", name: "Office PC")],
            status: .queued,
            errorMessage: nil,
            overrideRoot: queueRoot
        )
        let narrowed = try XCTUnwrap(SharedImportQueue.listEntries(overrideRoot: queueRoot).first)
        XCTAssertEqual(narrowed.resolvedTargetPeerIds, ["pc-2"])
        XCTAssertEqual(narrowed.targetPeerName, "Office PC")

        // Narrowing to empty removes the queue entry and its staged directory.
        SharedImportQueue.updatePendingRecipients(
            id: queued.id,
            remainingRecipients: [],
            status: .queued,
            overrideRoot: queueRoot
        )
        XCTAssertTrue(SharedImportQueue.listEntries(overrideRoot: queueRoot).isEmpty)
    }

    func testShareDirectTransferDelivererPartialDeliveryAndUnconfirmedSafety() async throws {
        let queueRoot = tempRoot.appending(path: "share-handoff", directoryHint: .isDirectory)
        let doc = try makeFile(named: "contract.pdf", content: "pdf-synthetic-content")

        // Case 1: Multi-recipient partial delivery (mac-1 completes, pc-2 fails offline, ipad-3 times out & cancels).
        let entry1 = try SharedImportQueue.enqueueDirectTransfer(
            urls: [doc],
            recipients: [
                SharedTransferRecipient(deviceId: "mac-1", name: "MacBook"),
                SharedTransferRecipient(deviceId: "pc-2", name: "Office PC"),
                SharedTransferRecipient(deviceId: "ipad-3", name: "iPad"),
            ],
            note: "Sign please",
            overrideRoot: queueRoot
        )

        let cancelledIDs = LockedTestState<[String]>([])
        let outcome1 = await ShareDirectTransferDeliverer.deliver(
            entryID: entry1.id,
            timeoutSeconds: 0.05,
            pollIntervalMilliseconds: 10,
            overrideQueueRoot: queueRoot,
            refreshConnectivity: {},
            status: { #"{"ok":true,"data":{"circle_epoch":1,"peers":[{"device_id":"mac-1","device_name":"MacBook","platform":"macOS","is_self":false,"connected":true}]}}"# },
            sendFiles: { peerId, paths, _ in
                XCTAssertEqual(paths.count, 1)
                switch peerId {
                case "mac-1":
                    return Self.makeTransferJSON(id: "s-mac", peerId: "mac-1", peerName: "MacBook", status: "offered")
                case "ipad-3":
                    return Self.makeTransferJSON(id: "s-ipad", peerId: "ipad-3", peerName: "iPad", status: "offered")
                default:
                    return #"{"ok":false,"error":"Peer offline"}"#
                }
            },
            listTransfers: {
                Self.makeTransferListJSON([
                    NativeFileTransfer(
                        transfer_id: "s-mac", direction: "outgoing",
                        peer_device_id: "mac-1", peer_device_name: "MacBook",
                        total_files: 1, completed_files: 1, total_bytes: 21, transferred_bytes: 21,
                        bytes_per_sec: 0, status: "completed"
                    ),
                    NativeFileTransfer(
                        transfer_id: "s-ipad", direction: "outgoing",
                        peer_device_id: "ipad-3", peer_device_name: "iPad",
                        total_files: 1, completed_files: 0, total_bytes: 21, transferred_bytes: 5,
                        bytes_per_sec: 5, status: "transferring"
                    ),
                ])
            },
            cancelTransfer: { transferId, _ in
                cancelledIDs.withLock { $0.append(transferId) }
                return #"{"ok":true,"data":{"cancelled":true}}"#
            }
        )

        XCTAssertFalse(outcome1.delivered)
        XCTAssertEqual(outcome1.completedPeerIds, ["mac-1"])
        XCTAssertEqual(outcome1.remainingPeerIds, ["pc-2", "ipad-3"])
        XCTAssertEqual(cancelledIDs.snapshot(), ["s-ipad"])
        XCTAssertTrue(outcome1.title.contains("Delivered to 1 of 3 devices"))

        // Queue entry MUST be narrowed to ONLY pc-2 & ipad-3 (mac-1 never re-sent) with staged files intact.
        let remainingEntry1 = try XCTUnwrap(SharedImportQueue.listEntries(overrideRoot: queueRoot).first { $0.id == entry1.id })
        XCTAssertEqual(remainingEntry1.status, .queued)
        XCTAssertEqual(remainingEntry1.resolvedTargetPeerIds, ["pc-2", "ipad-3"])
        let stagedFiles1 = try SharedNativeCapture.resolveDirectTransferFiles(for: remainingEntry1, overrideRoot: queueRoot)
        XCTAssertEqual(stagedFiles1.count, 1)
        SharedImportQueue.remove(id: entry1.id, overrideRoot: queueRoot)

        // Case 2: Unconfirmed offer preserves staged files and marks `.failed` so auto-drain never duplicate-sends.
        let entry2 = try SharedImportQueue.enqueueDirectTransfer(
            urls: [doc],
            recipients: [
                SharedTransferRecipient(deviceId: "mac-1", name: "MacBook"),
                SharedTransferRecipient(deviceId: "pc-2", name: "Office PC"),
            ],
            note: nil,
            overrideRoot: queueRoot
        )
        let outcome2 = await ShareDirectTransferDeliverer.deliver(
            entryID: entry2.id,
            timeoutSeconds: 0.05,
            pollIntervalMilliseconds: 10,
            overrideQueueRoot: queueRoot,
            refreshConnectivity: {},
            status: { #"{"ok":false,"error":"unavailable"}"# },
            sendFiles: { peerId, _, _ in
                if peerId == "mac-1" {
                    return Self.makeTransferJSON(id: "s-mac-2", peerId: "mac-1", peerName: "MacBook", status: "completed")
                }
                return #"{"ok":false,"error":"Interrupted","unconfirmed":true}"#
            },
            listTransfers: { #"{"ok":true,"data":[]}"# },
            cancelTransfer: { _, _ in #"{"ok":true}"# }
        )
        XCTAssertFalse(outcome2.delivered)
        XCTAssertEqual(outcome2.completedPeerIds, ["mac-1"])
        XCTAssertEqual(outcome2.unconfirmedPeerIds, ["pc-2"])

        let preservedEntry2 = try XCTUnwrap(SharedImportQueue.listEntries(overrideRoot: queueRoot).first { $0.id == entry2.id })
        XCTAssertEqual(preservedEntry2.status, .failed)
        XCTAssertEqual(preservedEntry2.resolvedTargetPeerIds, ["pc-2"])
        // Auto-drain MUST NOT claim a `.failed` entry!
        XCTAssertNil(SharedImportQueue.claimNextQueuedEntry(overrideRoot: queueRoot))
        // Staged file MUST still exist on disk for any persisted Rust offer!
        XCTAssertEqual(try SharedNativeCapture.resolveDirectTransferFiles(for: preservedEntry2, overrideRoot: queueRoot).count, 1)
        SharedImportQueue.remove(id: entry2.id, overrideRoot: queueRoot)

        // Case 3: Single-recipient full delivery removes queue entry and preserves single-peer copy.
        let entry3 = try SharedImportQueue.enqueueDirectTransfer(
            urls: [doc],
            recipients: [SharedTransferRecipient(deviceId: "mac-1", name: "MacBook")],
            note: nil,
            overrideRoot: queueRoot
        )
        let outcome3 = await ShareDirectTransferDeliverer.deliver(
            entryID: entry3.id,
            timeoutSeconds: 0.1,
            pollIntervalMilliseconds: 10,
            overrideQueueRoot: queueRoot,
            refreshConnectivity: {},
            status: { #"{"ok":true,"data":{"circle_epoch":1,"peers":[]}}"# },
            sendFiles: { _, _, _ in
                Self.makeTransferJSON(id: "s-single", peerId: "mac-1", peerName: "MacBook", status: "completed")
            },
            listTransfers: { #"{"ok":true,"data":[]}"# },
            cancelTransfer: { _, _ in #"{"ok":true}"# }
        )
        XCTAssertTrue(outcome3.delivered)
        XCTAssertEqual(outcome3.title, "Delivered to MacBook")
        XCTAssertTrue(SharedImportQueue.listEntries(overrideRoot: queueRoot).isEmpty)

        // Case 4: Mixed outcome with 0 completed, 1 declined, and 1 offline/failed reports BOTH
        // the queued peer and the declined peer while narrowing the queue to ONLY the offline peer.
        let entry4 = try SharedImportQueue.enqueueDirectTransfer(
            urls: [doc],
            recipients: [
                SharedTransferRecipient(deviceId: "mac-1", name: "MacBook"),
                SharedTransferRecipient(deviceId: "pc-2", name: "Office PC"),
            ],
            note: nil,
            overrideRoot: queueRoot
        )
        let outcome4 = await ShareDirectTransferDeliverer.deliver(
            entryID: entry4.id,
            timeoutSeconds: 0.1,
            pollIntervalMilliseconds: 10,
            overrideQueueRoot: queueRoot,
            refreshConnectivity: {},
            status: { #"{"ok":true,"data":{"circle_epoch":1,"peers":[{"device_id":"mac-1","device_name":"MacBook","platform":"macOS","is_self":false,"connected":true}]}}"# },
            sendFiles: { peerId, _, _ in
                if peerId == "mac-1" {
                    return Self.makeTransferJSON(id: "s-mac-declined", peerId: "mac-1", peerName: "MacBook", status: "offered")
                }
                return #"{"ok":false,"error":"Peer offline"}"#
            },
            listTransfers: {
                Self.makeTransferListJSON([
                    NativeFileTransfer(
                        transfer_id: "s-mac-declined", direction: "outgoing",
                        peer_device_id: "mac-1", peer_device_name: "MacBook",
                        total_files: 1, completed_files: 0, total_bytes: 21, transferred_bytes: 0,
                        bytes_per_sec: 0, status: "declined", error: "Declined"
                    ),
                ])
            },
            cancelTransfer: { _, _ in #"{"ok":true}"# }
        )
        XCTAssertFalse(outcome4.delivered)
        XCTAssertEqual(outcome4.completedPeerIds, [])
        XCTAssertEqual(outcome4.remainingPeerIds, ["pc-2"])
        XCTAssertEqual(outcome4.title, "Queued for 1 device")
        XCTAssertTrue(outcome4.detail.contains("Office PC"))
        XCTAssertTrue(outcome4.detail.contains("MacBook declined."))
        let remainingEntry4 = try XCTUnwrap(SharedImportQueue.listEntries(overrideRoot: queueRoot).first { $0.id == entry4.id })
        XCTAssertEqual(remainingEntry4.status, .queued)
        XCTAssertEqual(remainingEntry4.resolvedTargetPeerIds, ["pc-2"])
        SharedImportQueue.remove(id: entry4.id, overrideRoot: queueRoot)
    }
}
