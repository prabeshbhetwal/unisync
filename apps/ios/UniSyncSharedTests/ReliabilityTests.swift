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

    @MainActor
    func testSkippedShareDiscardsItsQueueCopyWithoutApplyingADescription() async throws {
        let entry = SharedQueueEntry(clipboardDescription: "fixture", items: [.init(kind: .text)])
        try SharedImportQueue.enqueue(entry, overrideRoot: root)
        let claim = try XCTUnwrap(SharedImportQueue.claimNextQueuedEntry(overrideRoot: root))
        let batch = try SharedNativeCapture.captureClipboardEntry(claim, profileDirectory: root, overrideRoot: root)
        XCTAssertFalse(batch.allCaptured)
        XCTAssertTrue(batch.capturedItemIDs.isEmpty)
        let notice = await batch.finishImport(description: claim.clipboardDescription)
        XCTAssertEqual(notice?.title, "No items were added to history.")
        XCTAssertTrue(SharedImportQueue.listEntries(overrideRoot: root).isEmpty)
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
        XCTAssertEqual(batch.confirmedDevices(among: ["phone"]) { _ in ["phone"] }, [])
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

    func testOnlyPeersThatAcknowledgedEveryCapturedItemCanConfirmTheShare() {
        let first = UUID(), second = UUID()
        let peers: Set<String> = ["phone", "tablet"]
        var batch = SharedNativeCapture.CaptureBatchResult()
        batch.record(NativeCapture(id: first, capture_ticket: nil, suppressed: nil))
        batch.record(NativeCapture(id: second, capture_ticket: nil, suppressed: nil))
        XCTAssertNil(batch.skippedNotice)
        XCTAssertEqual(batch.confirmedDevices(among: peers) { $0 == first ? ["phone"] : ["tablet"] }, [])
        XCTAssertEqual(batch.confirmedDevices(among: peers) {
            $0 == first ? ["phone", "tablet", "self"] : ["tablet", "self"]
        }, ["tablet"])
        XCTAssertNil(batch.confirmedDevices(among: peers) { $0 == first ? ["phone"] : nil })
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
