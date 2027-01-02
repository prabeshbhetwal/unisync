import UniformTypeIdentifiers
import XCTest

final class ReliabilityTests: XCTestCase {
    private var root: URL!

    override func setUpWithError() throws {
        try super.setUpWithError()
        root = FileManager.default.temporaryDirectory
            .appending(path: "unisync-reliability-\(UUID().uuidString)", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws {
        if let root { try? FileManager.default.removeItem(at: root) }
        try super.tearDownWithError()
    }

    func testShutdownStopsTheEngineBeforeWaitingForRunningCalls() {
        let gate = NativeCallGate()
        gate.open()
        XCTAssertTrue(gate.begin())
        // Only stopping the engine ends the running call, so waiting first would never return.
        let stopped = gate.shutdown { () -> Bool in
            gate.end()
            return true
        }
        XCTAssertTrue(stopped)
        XCTAssertFalse(gate.begin())
    }

    func testCopiedSecretsLeaveTheClipboardAndOrdinaryClipsStay() {
        let now = Date(timeIntervalSince1970: 1_000)
        XCTAssertNil(PasteItem(text: "Lunch at noon").clipboardExpiration(fullText: "Lunch at noon", now: now))
        let token = PasteItem(text: "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.c2lnbmF0dXJlLXZhbHVlLWhlcmU")
        XCTAssertEqual(
            token.clipboardExpiration(fullText: nil, now: now),
            now.addingTimeInterval(PasteItem.sensitiveClipboardLifetime)
        )
    }

    func testFallbackCodeIsTheNumberNearestTheKeyword() {
        let message = "In 2024 we changed our sign-in page. Your verification code is 482913."
        XCTAssertEqual(OtpCapturePipeline.extractFallbackOtp(from: message)?.normalizedCode, "482913")
    }

    func testShortcutsFallbackKeepsOnlyCodeAndExpiryAndDropsStaleReplay() throws {
        let outcome = OtpCapturePipeline.capture(
            messageText: "Private fixture. Verification code: 482913. Valid for 1 minute. Do not share.",
            overrideQueueRoot: root
        )
        XCTAssertEqual(outcome, .queuedForSync(serviceName: nil))
        let request = try XCTUnwrap(SharedOtpQueue.drainAll(overrideRoot: root, removing: false).first)
        XCTAssertEqual(request.input.rawText, "Verification code: 482913. Valid for 60 seconds.")
        let received = Date(timeIntervalSince1970: Double(request.input.receivedAtMs) / 1000)
        XCTAssertEqual(SharedOtpQueue.pendingCount(overrideRoot: root, now: received.addingTimeInterval(59)), 1)
        XCTAssertTrue(SharedOtpQueue.isExpired(request, at: received.addingTimeInterval(60)))
        XCTAssertTrue(SharedOtpQueue.drainAll(
            overrideRoot: root, now: received.addingTimeInterval(120), removing: false
        ).isEmpty)
        XCTAssertEqual(SharedOtpQueue.pendingCount(overrideRoot: root), 0)
    }

    func testShortcutsExpiryUsesReceiptTimeAndNeverExtendsQueueRetention() throws {
        let now = Date(timeIntervalSince1970: 1_750_000_000)
        let input = OtpCaptureInput(rawText: "Verification code: 482913. Expires in 90 seconds.",
                                    receivedAtMs: 1_749_999_910_000)
        try SharedOtpQueue.enqueue(input, overrideRoot: root, now: now)
        XCTAssertEqual(SharedOtpQueue.pendingCount(overrideRoot: root, now: now), 0)
        _ = OtpCapturePipeline.capture(messageText: "Verification code: 482913. Valid for 10 minutes.",
                                       overrideQueueRoot: root)
        let request = try XCTUnwrap(SharedOtpQueue.drainAll(overrideRoot: root, removing: false).first)
        XCTAssertEqual(request.input.rawText, "Verification code: 482913. Valid for 600 seconds.")
        XCTAssertEqual(SharedOtpQueue.pendingCount(overrideRoot: root, now: request.createdAt.addingTimeInterval(300)), 0)
    }

    func testClockRollbackPrunesFutureCodesEvenIfAlreadyReadForReplay() throws {
        let received = Date(timeIntervalSince1970: 1_750_000_000)
        let earlier = received.addingTimeInterval(-120)
        let input = OtpCaptureInput(rawText: "Verification code: 482913", receivedAtMs: 1_750_000_000_000)
        let read = try SharedOtpQueue.enqueue(input, overrideRoot: root, now: received)
        XCTAssertTrue(SharedOtpQueue.isExpired(read, at: earlier))
        XCTAssertTrue(SharedOtpQueue.drainAll(overrideRoot: root, now: earlier, removing: false).isEmpty)
        XCTAssertEqual(SharedOtpQueue.pendingCount(overrideRoot: root, now: received), 0)
        try SharedOtpQueue.enqueue(input, overrideRoot: root, now: earlier)
        XCTAssertEqual(SharedOtpQueue.pendingCount(overrideRoot: root, now: earlier), 0)
    }

    func testLegacyOwnerCanDrainTheSeparateQueueOnlyWhileSharedProfileIsUninitialized() throws {
        let support = root.appending(path: "private")
        let legacy = UniSyncSharedContainer.legacyProfile(support)
        let shared = root.appending(path: "group/UniSync")
        let queue = root.appending(path: "group/UniSyncShared")
        let owner = try DataDirOwnerLock.tryAcquire(in: legacy, role: "ios-app")
        defer { owner.release() }
        let original = Data("fixture".utf8)
        try original.write(to: legacy.appending(path: "unisync.db"))
        // The held legacy lock makes migration fail, just as it would during another startup.
        let profile = UniSyncSharedContainer.resolveAndMigrateMainAppProfileDirectory(
            applicationSupport: support, sharedProfileOverride: shared
        )
        XCTAssertFalse(profile.isSharedAppGroup)
        let share = SharedQueueEntry(items: [.init(kind: .text, text: "fixture")])
        try SharedImportQueue.enqueue(share, overrideRoot: queue)
        let code = try SharedOtpQueue.enqueue(.init(rawText: "Verification code: 482913"), overrideRoot: queue)
        XCTAssertNotNil(SharedImportQueue.claimNextQueuedEntry(overrideRoot: queue))
        let ready = SharedImportQueue.beginDrain(into: profile, sharedProfile: shared, overrideRoot: queue)
        XCTAssertEqual(ready?.first?.status, .queued)
        XCTAssertFalse(FileManager.default.fileExists(atPath: shared.path))
        try FileManager.default.createDirectory(at: shared, withIntermediateDirectories: true)
        XCTAssertNotNil(SharedImportQueue.beginDrain(into: profile, sharedProfile: shared, overrideRoot: queue))
        let recovered = try XCTUnwrap(SharedImportQueue.claimNextQueuedEntry(overrideRoot: queue))
        XCTAssertEqual(recovered.id, share.id)
        XCTAssertEqual(SharedOtpQueue.drainAll(overrideRoot: queue, removing: false).map(\.id), [code.id])
        try original.write(to: shared.appending(path: "identity.vault"))
        XCTAssertNil(SharedImportQueue.beginDrain(into: profile, sharedProfile: shared, overrideRoot: queue))
        XCTAssertNil(SharedImportQueue.beginDrain(into: profile, sharedProfile: nil, overrideRoot: queue))
        XCTAssertEqual(SharedImportQueue.listEntries(overrideRoot: queue).first?.status, .importing)
        XCTAssertEqual(SharedOtpQueue.pendingCount(overrideRoot: queue), 1)
        XCTAssertEqual(try Data(contentsOf: legacy.appending(path: "unisync.db")), original)
        XCTAssertEqual(try Data(contentsOf: shared.appending(path: "identity.vault")), original)
    }

    func testExclusiveHostRecoversAFreshClipboardClaimOnceAfterRelaunch() throws {
        let profile = root.appending(path: "profile")
        let share = try DataDirOwnerLock.tryAcquire(in: profile, role: "ios-share-extension")
        let entry = SharedQueueEntry(items: [.init(kind: .text, text: "fixture")])
        try SharedImportQueue.enqueue(entry, overrideRoot: root)
        XCTAssertNotNil(SharedImportQueue.claimEntry(id: entry.id, overrideRoot: root))
        XCTAssertThrowsError(try DataDirOwnerLock.tryAcquire(in: profile, role: "ios-app"))
        XCTAssertNil(SharedImportQueue.claimNextQueuedEntry(overrideRoot: root))
        share.release()

        let host = try DataDirOwnerLock.tryAcquire(in: profile, role: "ios-app")
        defer { host.release() }
        SharedImportQueue.recoverInterruptedImports(overrideRoot: root)
        let retry = try XCTUnwrap(SharedImportQueue.claimNextQueuedEntry(overrideRoot: root))
        XCTAssertEqual(retry.id, entry.id)
        XCTAssertEqual(retry.attempts, 2)
        XCTAssertNil(SharedImportQueue.claimNextQueuedEntry(overrideRoot: root))
        SharedImportQueue.markCompleted(id: retry.id, overrideRoot: root)
        SharedImportQueue.recoverInterruptedImports(overrideRoot: root)
        XCTAssertTrue(SharedImportQueue.listEntries(overrideRoot: root).isEmpty)
    }

    func testSkippedShareDiscardsItsQueueCopyWithoutApplyingADescription() throws {
        let entry = SharedQueueEntry(clipboardDescription: "fixture", items: [.init(kind: .text)])
        try SharedImportQueue.enqueue(entry, overrideRoot: root)
        let claim = try XCTUnwrap(SharedImportQueue.claimNextQueuedEntry(overrideRoot: root))
        let batch = try SharedNativeCapture.captureClipboardEntry(claim, profileDirectory: root, overrideRoot: root)
        XCTAssertFalse(batch.allCaptured)
        XCTAssertTrue(batch.capturedItemIDs.isEmpty)
        XCTAssertEqual(batch.notice?.title, "No items were added to history.")
        XCTAssertTrue(SharedImportQueue.listEntries(overrideRoot: root).isEmpty)
    }

    private final class CaptureBridge: ClipboardCaptureBridge {
        let id = UUID(), ticket = UUID()
        var operations: [String] = []
        var onWrite: (() -> Void)?
        var metadataReply = #"{"ok":true,"data":{"updated":true}}"#

        func status() -> String {
            #"{"ok":true,"data":{"circle_epoch":1,"peers":[{"device_id":"phone","device_name":"Phone","platform":"Ios","is_self":false,"connected":true}]}}"#
        }
        func refreshConnectivity() -> String { operations.append("refresh"); return "" }
        func clipboardDeliveryStatus(_ id: UUID) -> String { XCTFail(); return "" }

        func capture(_ text: NativeTextInput) -> String {
            operations.append(text.text)
            switch text.text {
            case "interrupt": return #"{"ok":false,"error":"interrupted"}"#
            case "skip": return #"{"ok":true,"data":{"suppressed":true}}"#
            default: return #"{"ok":true,"data":{"id":"\#(id)","capture_ticket":"\#(ticket)"}}"#
            }
        }
        func workspace(_ operation: String, _ arguments: String) -> String {
            onWrite?()
            operations.append(operation)
            let args = try? JSONSerialization.jsonObject(with: Data(arguments.utf8)) as? [String: Any]
            XCTAssertEqual(args?["item_id"] as? String, id.uuidString)
            XCTAssertEqual(args?["ticket"] as? String, ticket.uuidString)
            if operation == "share.delivery" {
                return #"{"ok":true,"data":{"acknowledged_device_ids":["phone"]}}"#
            }
            if operation == "share.tag" { XCTAssertEqual(args?["tags"] as? [String], ["work"]) }
            if operation == "share.setMetadata" { XCTAssertEqual(args?["description"] as? String, "private note") }
            return metadataReply
        }
        func capture(image: Data, metadata: NativeImageInput) -> String { XCTFail(); return "" }
        func capture(files: NativeFilesInput) -> String { XCTFail(); return "" }
        func cleanupClipboardImports() {}
        func setTags(_ id: UUID, tags: [String]) -> String { XCTFail(); return "" }
    }

    func testAlreadyImportedItemsHaveMetadataWhenTheNextCaptureFails() throws {
        let pending = SharedAttachmentItem(kind: .text, text: "interrupt")
        let entry = SharedQueueEntry(clipboardDescription: " private note ", tags: [" work ", ""],
                                     items: [.init(kind: .text, text: "first"), pending])
        try SharedImportQueue.enqueue(entry, overrideRoot: root)
        let claim = try XCTUnwrap(SharedImportQueue.claimNextQueuedEntry(overrideRoot: root))
        let bridge = CaptureBridge()
        bridge.onWrite = { [root] in
            XCTAssertEqual(SharedImportQueue.listEntries(overrideRoot: root).first?.items, entry.items)
        }
        XCTAssertThrowsError(try SharedNativeCapture.captureClipboardEntry(
            claim, profileDirectory: root, bridge: bridge, overrideRoot: root
        ))
        XCTAssertEqual(bridge.operations, ["first", "share.tag", "share.setMetadata", "interrupt"])
        SharedImportQueue.recoverInterruptedImports(overrideRoot: root)
        let retry = try XCTUnwrap(SharedImportQueue.claimNextQueuedEntry(overrideRoot: root))
        XCTAssertEqual(retry.items, [pending])
        XCTAssertEqual(retry.tags, entry.tags)
        XCTAssertEqual(retry.clipboardDescription, entry.clipboardDescription)
    }

    func testExtensionClaimSyncsOnlySavedItemsWithoutConfirmingAPartialShare() async throws {
        let entry = SharedQueueEntry(clipboardDescription: "private note", tags: ["work"],
                                     items: [.init(kind: .text, text: "skip"), .init(kind: .text, text: "saved")])
        try SharedImportQueue.enqueue(entry, overrideRoot: root)
        let bridge = CaptureBridge()
        let outcome = await SharedNativeCapture.deliverClipboardEntry(
            id: entry.id, profileDirectory: root, bridge: bridge, deadline: .now + .seconds(5), overrideRoot: root
        )
        XCTAssertEqual(bridge.operations, ["skip", "saved", "share.tag", "share.setMetadata", "refresh", "share.delivery"])
        guard case .queued(let title, _) = outcome else { return XCTFail("Partial share claimed delivery") }
        XCTAssertEqual(title, "Only some items were added to history.")
        XCTAssertTrue(SharedImportQueue.listEntries(overrideRoot: root).isEmpty)
    }

    func testExtensionReportsDeliveryAfterWritingMetadataAndReceivingTheTicketAck() async throws {
        let entry = SharedQueueEntry(clipboardDescription: "private note", tags: ["work"],
                                     items: [.init(kind: .text, text: "saved")])
        try SharedImportQueue.enqueue(entry, overrideRoot: root)
        let bridge = CaptureBridge()
        let result = await SharedNativeCapture.deliverClipboardEntry(
            id: entry.id, profileDirectory: root, bridge: bridge, deadline: .now + .seconds(5), overrideRoot: root
        )
        XCTAssertEqual(bridge.operations, ["saved", "share.tag", "share.setMetadata", "refresh", "share.delivery"])
        guard case .delivered(let title, _) = result else { return XCTFail("Expected confirmed delivery") }
        XCTAssertEqual(title, "Shared to Phone")
        XCTAssertTrue(SharedImportQueue.listEntries(overrideRoot: root).isEmpty)
    }

    func testExtensionDoesNotRecaptureAHostClaimOrClaimDeliveryForSuppression() async throws {
        let entry = SharedQueueEntry(items: [.init(kind: .text, text: "skip")])
        try SharedImportQueue.enqueue(entry, overrideRoot: root)
        let bridge = CaptureBridge()
        XCTAssertNotNil(SharedImportQueue.claimNextQueuedEntry(overrideRoot: root))
        let busy = await SharedNativeCapture.deliverClipboardEntry(
            id: entry.id, profileDirectory: root, bridge: bridge, deadline: .now + .seconds(5), overrideRoot: root
        )
        guard case .queued(let queued, _) = busy else { return XCTFail("Expected handoff") }
        XCTAssertEqual(queued, "Queued for UniSync")
        XCTAssertTrue(bridge.operations.isEmpty)
        SharedImportQueue.requeueInterrupted(id: entry.id, overrideRoot: root)
        let skipped = await SharedNativeCapture.deliverClipboardEntry(
            id: entry.id, profileDirectory: root, bridge: bridge, deadline: .now + .seconds(5), overrideRoot: root
        )
        guard case .queued(let title, _) = skipped else { return XCTFail("Suppressed share claimed delivery") }
        XCTAssertEqual(title, "No items were added to history.")
        XCTAssertEqual(bridge.operations, ["skip"])
        XCTAssertTrue(SharedImportQueue.listEntries(overrideRoot: root).isEmpty)
    }

    func testHostReportsMetadataFailureWithoutReplayingSavedContent() throws {
        let entry = SharedQueueEntry(clipboardDescription: "private note", tags: ["work"],
                                     items: [.init(kind: .text, text: "saved")])
        try SharedImportQueue.enqueue(entry, overrideRoot: root)
        let claim = try XCTUnwrap(SharedImportQueue.claimNextQueuedEntry(overrideRoot: root))
        let bridge = CaptureBridge()
        bridge.metadataReply = #"{"ok":true,"data":{"updated":false}}"#
        let batch = try SharedNativeCapture.captureClipboardEntry(
            claim, profileDirectory: root, bridge: bridge, overrideRoot: root
        )
        XCTAssertEqual(bridge.operations, ["saved", "share.tag", "share.setMetadata"])
        XCTAssertEqual(batch.tickets[bridge.id], bridge.ticket)
        XCTAssertEqual(batch.notice?.detail, "Some tags or descriptions couldn’t be saved.")
        XCTAssertNil(SharedImportQueue.claimNextQueuedEntry(overrideRoot: root))
    }

    func testAnInterruptedBatchRetainsOnlyUnprocessedItems() throws {
        let skipped = SharedAttachmentItem(kind: .text)
        let pending = SharedAttachmentItem(kind: .text, text: "pending")
        try SharedImportQueue.enqueue(SharedQueueEntry(items: [skipped, pending]), overrideRoot: root)
        let claim = try XCTUnwrap(SharedImportQueue.claimNextQueuedEntry(overrideRoot: root))
        // The unlinked test bridge fails on the second item.
        XCTAssertThrowsError(try SharedNativeCapture.captureClipboardEntry(claim, profileDirectory: root, overrideRoot: root))
        SharedImportQueue.recoverInterruptedImports(overrideRoot: root)
        XCTAssertEqual(SharedImportQueue.claimNextQueuedEntry(overrideRoot: root)?.items, [pending])
    }

    func testSuppressionIsNeitherASaveNorAConfirmedDuplicate() throws {
        var batch = SharedNativeCapture.CaptureBatchResult()
        let suppressed: NativeCapture = try SharedNativeCapture.decode(#"{"ok":true,"data":{"suppressed":true}}"#)
        batch.record(suppressed)
        XCTAssertFalse(batch.allCaptured)
        XCTAssertTrue(batch.capturedItemIDs.isEmpty)
        XCTAssertEqual(batch.skippedNotice, "No items were added to history.")
        batch.record(NativeCapture(id: UUID(), capture_ticket: UUID(), suppressed: nil))
        XCTAssertEqual(batch.skippedNotice, "Only some items were added to history.")
        XCTAssertFalse(batch.allCaptured)
    }

    func testProcessedImageAndThumbnailAreDiscardedBeforeRetryingTheRest() throws {
        let image = SharedAttachmentItem(kind: .image, relativePath: "files/image.png", thumbnailRelativePath: "files/thumb.jpg")
        let pending = SharedAttachmentItem(kind: .text, text: "pending")
        let entry = SharedQueueEntry(items: [image, pending])
        let files = try SharedImportQueue.createStagingDirectory(for: entry.id, overrideRoot: root)
        try Data([1]).write(to: files.appending(path: "image.png"))
        try Data([2]).write(to: files.appending(path: "thumb.jpg"))
        try SharedImportQueue.enqueue(entry, overrideRoot: root)
        let claim = try XCTUnwrap(SharedImportQueue.claimNextQueuedEntry(overrideRoot: root))
        try SharedImportQueue.finishClipboardItem(image, claim: claim, overrideRoot: root)
        XCTAssertTrue(try FileManager.default.contentsOfDirectory(atPath: files.path).isEmpty)
        SharedImportQueue.recoverInterruptedImports(overrideRoot: root)
        let retry = try XCTUnwrap(SharedImportQueue.claimNextQueuedEntry(overrideRoot: root))
        XCTAssertEqual(retry.items, [pending])
        XCTAssertThrowsError(try SharedImportQueue.finishClipboardItem(pending, claim: claim, overrideRoot: root))
        XCTAssertEqual(SharedImportQueue.listEntries(overrideRoot: root).first?.items, [pending])
    }

    func testOnlyPeersThatAcknowledgedEveryCapturedItemCanConfirmTheShare() async {
        let first = UUID(), second = UUID()
        let peers: Set<String> = ["phone", "tablet"]
        var batch = SharedNativeCapture.CaptureBatchResult()
        batch.record(NativeCapture(id: first, capture_ticket: nil, suppressed: nil))
        batch.record(NativeCapture(id: second, capture_ticket: nil, suppressed: nil))
        XCTAssertNil(batch.skippedNotice)
        let split = await batch.confirmDelivery(among: peers, until: .now + .milliseconds(100), refresh: {}) {
            $0 == first ? ["phone"] : ["tablet"]
        }
        XCTAssertTrue(split.isEmpty)
        let common = await batch.confirmDelivery(among: peers, until: .now + .seconds(2), refresh: {}) {
            $0 == first ? ["phone", "tablet", "self"] : ["tablet", "self"]
        }
        XCTAssertEqual(common, ["tablet"])
        let unknown = await batch.confirmDelivery(among: peers, until: .now + .seconds(2), refresh: {}) {
            $0 == first ? ["phone"] : nil
        }
        XCTAssertTrue(unknown.isEmpty)
    }

    func testStagingSweepRemovesOnlyOldFoldersWithoutAManifest() throws {
        let paths = try UniSyncSharedContainer.ensureSharedPaths(overrideRoot: root)
        let abandoned = paths.entries.appending(path: UUID().uuidString, directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: abandoned, withIntermediateDirectories: true)

        SharedImportQueue.sweepAbandonedStaging(overrideRoot: root)
        XCTAssertTrue(FileManager.default.fileExists(atPath: abandoned.path), "A share in progress must stay.")

        SharedImportQueue.sweepAbandonedStaging(now: Date().addingTimeInterval(7_200), overrideRoot: root)
        XCTAssertFalse(FileManager.default.fileExists(atPath: abandoned.path))
    }

    func testReceivedFilesAreLookedForInBothOldProfileFolders() throws {
        let support = root.appending(path: "Support", directoryHint: .isDirectory)
        let shared = root.appending(path: "Shared", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: shared, withIntermediateDirectories: true)
        let current = support.appending(path: "UniSync", directoryHint: .isDirectory).path
        XCTAssertEqual(
            UniSyncSharedContainer.legacyProfiles(for: shared, applicationSupport: support).map(\.path), [current]
        )

        let receipt = ProfileMigrationReceipt(
            legacyProfilePath: "/previous/container/UniSync", sharedProfilePath: shared.path,
            migratedAt: Date(), referencesRebased: true
        )
        let encoder = JSONEncoder()
        encoder.dateEncodingStrategy = .iso8601
        try encoder.encode(receipt).write(to: shared.appending(path: "migration-receipt.json"))
        XCTAssertEqual(
            UniSyncSharedContainer.legacyProfiles(for: shared, applicationSupport: support).map(\.path),
            [current, "/previous/container/UniSync"]
        )
    }

    func testAHiddenClipIsToldApartFromAFailedRead() {
        XCTAssertEqual(MobileWorkspace.visibility(reply: #"{"ok":true,"data":{"visible":true}}"#), .visible)
        XCTAssertEqual(
            MobileWorkspace.visibility(reply: #"{"ok":false,"error":"Item unavailable in the current Space"}"#), .hidden
        )
        XCTAssertEqual(MobileWorkspace.visibility(reply: #"{"ok":false,"error":"Engine is not running"}"#), .unknown)
        XCTAssertEqual(MobileWorkspace.visibility(reply: ""), .unknown)
    }

    func testACopiedCodeStaysInHistoryButLeavesTheClipboard() {
        let now = Date(timeIntervalSince1970: 1_000)
        let info = OtpInfo(code: "482910", channel: .clipboard)
        let copied = PasteItem(text: "Your code is 482910", otpInfo: info)
        XCTAssertTrue(copied.burningKeepsClip)
        XCTAssertEqual(copied.clipboardExpiration(fullText: nil, now: now), now.addingTimeInterval(120))

        let captured = PasteItem(text: "482910", otpInfo: info, expiresAtMs: 2_000_000)
        XCTAssertFalse(captured.burningKeepsClip)
        XCTAssertFalse(PasteItem(text: "note").burningKeepsClip)
    }

    func testTheReportedDeletionWinsOverTheMissingExpiry() throws {
        let copied = PasteItem(text: "482910", otpInfo: OtpInfo(code: "482910", channel: .clipboard))
        func deleted(_ reply: String, burn: Bool) throws -> Bool {
            try JSONDecoder().decode(NativeOtpConsumeResult.self, from: Data(reply.utf8)).deleted(copied, burn: burn)
        }
        XCTAssertTrue(try deleted(#"{"consumed":true,"burned":true}"#, burn: true))
        XCTAssertTrue(try deleted(#"{"consumed":true,"burned":true}"#, burn: false))
        XCTAssertFalse(try deleted(#"{"consumed":true,"burned":false}"#, burn: true))
        XCTAssertFalse(try deleted(#"{"consumed":true}"#, burn: true))
    }

    func testAShortenedPreviewDoesNotHideASecret() {
        let now = Date(timeIntervalSince1970: 1_000)
        let token = "eyJhbGciOiJIUzI1NiJ9." + String(repeating: "a", count: 600) + ".c2lnbmF0dXJl"
        let shortened = PasteItem(text: String(token.prefix(500)))
        XCTAssertNil(shortened.clipboardExpiration(fullText: nil, now: now))
        XCTAssertEqual(
            shortened.clipboardExpiration(fullText: token, now: now),
            now.addingTimeInterval(PasteItem.sensitiveClipboardLifetime)
        )
    }

    func testAClipShowsOnlyAfterAPositiveAnswerForItsSpace() {
        var gate = ClipVisibilityGate<String?>()
        XCTAssertFalse(gate.shows(in: nil))
        let first = gate.ask()
        XCTAssertFalse(gate.shows(in: "work"))
        XCTAssertTrue(gate.answer(.visible, to: first, in: "work"))
        XCTAssertTrue(gate.shows(in: "work"))
        XCTAssertFalse(gate.shows(in: "personal"))
        XCTAssertFalse(gate.shows(in: nil))

        // Going back to the first Space needs a new answer, and the old question no longer counts.
        let second = gate.ask()
        XCTAssertFalse(gate.shows(in: "work"))
        XCTAssertFalse(gate.answer(.visible, to: first, in: "work"))
        XCTAssertFalse(gate.shows(in: "work"))
        XCTAssertTrue(gate.answer(.unknown, to: second, in: "work"))
        XCTAssertFalse(gate.shows(in: "work"))
        XCTAssertTrue(gate.answer(.visible, to: second, in: nil))
        XCTAssertTrue(gate.shows(in: nil))
    }

    @MainActor
    func testJoinedTextLeavesTheClipboardWithItsFirstExpiringClip() async throws {
        func clip(_ id: String, expiresAtMs: Int64? = nil) -> CopiedStackItem {
            CopiedStackItem(
                entryId: "entry-\(id)", clipId: id, position: 0, isNext: false, enqueuedAtMs: 0,
                previewText: "Lunch at noon", expiresAtMs: expiresAtMs
            )
        }
        let plain = UUID().uuidString, late = UUID().uuidString, soon = UUID().uuidString, other = UUID().uuidString
        let items = [
            clip(plain), clip(late, expiresAtMs: 90_000), clip(soon, expiresAtMs: 60_000), clip(other, expiresAtMs: 1_000),
        ]
        let now = Date(timeIntervalSince1970: 1_000)
        let secret = now.addingTimeInterval(PasteItem.sensitiveClipboardLifetime)
        func expiry(_ ids: [String], text: String = "Lunch at noon") async throws -> Date? {
            try await CopiedStackItem.earliestExpiry(of: ids, in: items, now: now) { _ in text }
        }
        let first = try await expiry([plain, late, soon])
        XCTAssertEqual(first, Date(timeIntervalSince1970: 60))
        let ordinary = try await expiry([plain])
        XCTAssertNil(ordinary)
        // The preview looks ordinary. Only the whole text shows the access token.
        let token = try await expiry([plain], text: "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.c2lnbmF0dXJl")
        XCTAssertEqual(token, secret)
        let unlisted = try await expiry([UUID().uuidString])
        XCTAssertEqual(unlisted, secret)
    }

    @MainActor
    func testAnAttachmentWithNoContentCountsAsUnreadable() async throws {
        let empty = NSItemProvider()
        empty.registerDataRepresentation(
            forTypeIdentifier: UTType.utf8PlainText.identifier, visibility: .all
        ) { completion in
            completion(nil, CocoaError(.fileReadUnknown))
            return nil
        }
        let item = NSExtensionItem()
        item.attachments = [NSItemProvider(object: "Readable text" as NSString), empty]

        let result = try await SharedItemExtractor.extract(from: [item], stagingFilesDirectory: root)
        XCTAssertEqual(result.items.count, 1)
        XCTAssertEqual(result.unreadable, 1)
        XCTAssertEqual(result.notice, "1 of 2 items added. One couldn’t be read.")
    }

    @MainActor
    func testOneUnreadableAttachmentKeepsTheOthers() async throws {
        let broken = NSItemProvider()
        broken.registerDataRepresentation(forTypeIdentifier: UTType.png.identifier, visibility: .all) { completion in
            completion(nil, CocoaError(.fileReadUnknown))
            return nil
        }
        let item = NSExtensionItem()
        item.attachments = [NSItemProvider(object: "Readable text" as NSString), broken]

        let result = try await SharedItemExtractor.extract(from: [item], stagingFilesDirectory: root)
        XCTAssertEqual(result.items.count, 1)
        XCTAssertEqual(result.unreadable, 1)
        XCTAssertEqual(result.notice, "1 of 2 items added. One couldn’t be read.")
    }
}
