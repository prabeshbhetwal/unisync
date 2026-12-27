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
        XCTAssertNil(PasteItem(text: "Lunch at noon").clipboardExpiration(now: now))
        let token = PasteItem(text: "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.c2lnbmF0dXJlLXZhbHVlLWhlcmU")
        XCTAssertEqual(
            token.clipboardExpiration(now: now),
            now.addingTimeInterval(PasteItem.sensitiveClipboardLifetime)
        )
    }

    func testFallbackCodeIsTheNumberNearestTheKeyword() {
        let message = "In 2024 we changed our sign-in page. Your verification code is 482913."
        XCTAssertEqual(OtpCapturePipeline.extractFallbackOtp(from: message)?.normalizedCode, "482913")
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

    func testOldProfileIsDeletedOnlyAfterItsReferencesMoved() throws {
        let support = root.appending(path: "Support", directoryHint: .isDirectory)
        let old = support.appending(path: "UniSync", directoryHint: .isDirectory)
        let shared = root.appending(path: "Shared", directoryHint: .isDirectory)
        for folder in [old, shared] {
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            try Data("database".utf8).write(to: folder.appending(path: "unisync.db"))
        }
        func receipt(rebased: Bool) -> ProfileMigrationReceipt {
            ProfileMigrationReceipt(
                legacyProfilePath: old.path, sharedProfilePath: shared.path, migratedAt: Date(), referencesRebased: rebased
            )
        }
        for unfinished in [nil, receipt(rebased: false)] {
            XCTAssertFalse(UniSyncSharedContainer.removeMigratedLegacyProfile(
                receipt: unfinished, sharedProfile: shared, applicationSupport: support
            ))
            XCTAssertTrue(UniSyncSharedContainer.hasProfileData(in: old))
        }
        XCTAssertTrue(UniSyncSharedContainer.removeMigratedLegacyProfile(
            receipt: receipt(rebased: true), sharedProfile: shared, applicationSupport: support
        ))
        XCTAssertFalse(FileManager.default.fileExists(atPath: old.path))
        XCTAssertTrue(UniSyncSharedContainer.hasProfileData(in: shared))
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
