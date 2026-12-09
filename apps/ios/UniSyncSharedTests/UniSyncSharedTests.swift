import UIKit
import UniformTypeIdentifiers
import XCTest

final class UniSyncSharedTests: XCTestCase {
    private var tempRoot: URL!

    override func setUpWithError() throws {
        try super.setUpWithError()
        tempRoot = FileManager.default.temporaryDirectory
            .appending(path: "unisync-shared-tests-\(UUID().uuidString)", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: tempRoot, withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws {
        if let tempRoot {
            try? FileManager.default.removeItem(at: tempRoot)
        }
        try super.tearDownWithError()
    }

    func testLegacyProfileMigrationPreservesIdentityAndRecordsReceipt() throws {
        let legacyAppSupport = tempRoot.appending(path: "LegacyAppSupport", directoryHint: .isDirectory)
        let legacyProfile = legacyAppSupport.appending(path: "UniSync", directoryHint: .isDirectory)
        let legacyImports = legacyProfile.appending(path: "clipboard-imports/item-1", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: legacyImports, withIntermediateDirectories: true)

        let identityBytes = Data("pre-upgrade-identity-key-material".utf8)
        let dbBytes = Data("sqlcipher-header-placeholder".utf8)
        let importedBytes = Data("large-file-payload".utf8)
        try identityBytes.write(to: legacyProfile.appending(path: "identity.vault"))
        try dbBytes.write(to: legacyProfile.appending(path: "unisync.db"))
        try importedBytes.write(to: legacyImports.appending(path: "clip.bin"))
        try Data("stale-lock".utf8).write(to: legacyProfile.appending(path: "instance.lock"))
        try Data("role=ios-app\npid=99999\n".utf8).write(to: legacyProfile.appending(path: "instance.owner"))

        let sharedProfile = tempRoot.appending(path: "AppGroup/Library/Application Support/UniSync", directoryHint: .isDirectory)

        let resolution = UniSyncSharedContainer.resolveAndMigrateMainAppProfileDirectory(
            applicationSupport: legacyAppSupport,
            sharedProfileOverride: sharedProfile
        )

        XCTAssertTrue(resolution.isSharedAppGroup)
        XCTAssertTrue(resolution.migratedFromLegacy)
        XCTAssertEqual(resolution.directory.standardizedFileURL, sharedProfile.standardizedFileURL)
        XCTAssertEqual(try Data(contentsOf: sharedProfile.appending(path: "identity.vault")), identityBytes)
        XCTAssertEqual(try Data(contentsOf: sharedProfile.appending(path: "unisync.db")), dbBytes)
        XCTAssertEqual(try Data(contentsOf: sharedProfile.appending(path: "clipboard-imports/item-1/clip.bin")), importedBytes)
        XCTAssertFalse(FileManager.default.fileExists(atPath: sharedProfile.appending(path: "instance.lock").path))
        XCTAssertFalse(FileManager.default.fileExists(atPath: sharedProfile.appending(path: "instance.owner").path))

        // Original legacy profile must remain preserved untouched.
        XCTAssertEqual(try Data(contentsOf: legacyProfile.appending(path: "identity.vault")), identityBytes)

        // Migration receipt tracks old/new paths and rebase completion state.
        let receipt = try XCTUnwrap(UniSyncSharedContainer.loadMigrationReceipt(in: sharedProfile))
        XCTAssertEqual(receipt.legacyProfilePath, legacyProfile.path)
        XCTAssertEqual(receipt.sharedProfilePath, sharedProfile.path)
        XCTAssertFalse(receipt.referencesRebased)

        UniSyncSharedContainer.markMigrationReferencesRebased(in: sharedProfile)
        let rebasedReceipt = try XCTUnwrap(UniSyncSharedContainer.loadMigrationReceipt(in: sharedProfile))
        XCTAssertTrue(rebasedReceipt.referencesRebased)

        // Second resolution must reuse the shared profile without re-migrating.
        let second = UniSyncSharedContainer.resolveAndMigrateMainAppProfileDirectory(
            applicationSupport: legacyAppSupport,
            sharedProfileOverride: sharedProfile
        )
        XCTAssertTrue(second.isSharedAppGroup)
        XCTAssertFalse(second.migratedFromLegacy)
    }

    func testDataDirOwnerLockPreventsConcurrentOwnershipAndReleasesCleanly() throws {
        let dir = tempRoot.appending(path: "OwnerLockDir", directoryHint: .isDirectory)
        let firstLock = try DataDirOwnerLock.tryAcquire(in: dir, role: "ios-app")

        XCTAssertThrowsError(try DataDirOwnerLock.tryAcquire(in: dir, role: "ios-share-extension")) { error in
            guard case SharedContainerError.lockBusy(let role, let pid) = error else {
                XCTFail("Expected lockBusy, got \(error)")
                return
            }
            XCTAssertEqual(role, "ios-app")
            XCTAssertEqual(pid, getpid())
        }

        firstLock.release()

        let secondLock = try DataDirOwnerLock.tryAcquire(in: dir, role: "ios-share-extension")
        secondLock.release()
    }

    func testClipboardDownloadPolicyNormalizationAndReceivingDeviceEnforcement() throws {
        let off = ClipboardDownloadPolicy(mode: .off, limitBytes: 999).normalized
        XCTAssertEqual(off.limitBytes, 0)
        XCTAssertFalse(off.allowsAutoTextPaste)
        XCTAssertFalse(off.allowsAutoDownload(totalAttachmentBytes: 1))

        let textOnly = ClipboardDownloadPolicy(mode: .textOnly, limitBytes: 5_242_880).normalized
        XCTAssertEqual(textOnly.limitBytes, 0)
        XCTAssertTrue(textOnly.allowsAutoTextPaste)
        XCTAssertFalse(textOnly.allowsAutoDownload(totalAttachmentBytes: 100))

        let iosDefault = ClipboardDownloadPolicy.iosDefault
        XCTAssertEqual(iosDefault.mode, .sizeLimit)
        XCTAssertEqual(iosDefault.limitBytes, 5 * 1_048_576)
        XCTAssertTrue(iosDefault.allowsAutoTextPaste)
        XCTAssertTrue(iosDefault.allowsAutoDownload(totalAttachmentBytes: 5 * 1_048_576))
        XCTAssertFalse(iosDefault.allowsAutoDownload(totalAttachmentBytes: 5 * 1_048_576 + 1))
        XCTAssertFalse(iosDefault.allowsAutoDownload(totalAttachmentBytes: nil))

        let json = #"{"local":{"mode":"text_only","limit_bytes":0},"shared":{"mode":"size_limit","limit_bytes":5242880},"effective":{"mode":"size_limit","limit_bytes":5242880},"uses_shared":true}"#
        let decoded = try JSONDecoder().decode(ClipboardDownloadPolicyState.self, from: Data(json.utf8))
        XCTAssertTrue(decoded.usesShared)
        XCTAssertEqual(decoded.local.mode, .textOnly)
        XCTAssertEqual(decoded.shared?.limitBytes, 5_242_880)
        XCTAssertEqual(decoded.effective.mode, .sizeLimit)
    }

    func testSharedItemExtractorHandlesTextURLImageAndFile() async throws {
        let stagingDir = tempRoot.appending(path: "ExtractStaging", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: stagingDir, withIntermediateDirectories: true)

        // 1. Plain text
        let textProvider = NSItemProvider(object: "Hello UniSync Share" as NSString)
        let extractedText = try await SharedItemExtractor.extractProvider(textProvider, into: stagingDir)
        let textItem = try XCTUnwrap(extractedText)
        XCTAssertEqual(textItem.kind, .text)
        XCTAssertEqual(textItem.text, "Hello UniSync Share")

        // 2. Web URL
        let urlProvider = NSItemProvider(object: NSURL(string: "https://example.com/unisync")!)
        let extractedURL = try await SharedItemExtractor.extractProvider(urlProvider, into: stagingDir)
        let urlItem = try XCTUnwrap(extractedURL)
        XCTAssertEqual(urlItem.kind, .url)
        XCTAssertEqual(urlItem.text, "https://example.com/unisync")

        // 3. Real PNG image
        let renderer = UIGraphicsImageRenderer(size: CGSize(width: 64, height: 64))
        let pngBytes = renderer.pngData { ctx in
            UIColor.systemIndigo.setFill()
            ctx.fill(CGRect(x: 0, y: 0, width: 64, height: 64))
        }
        let imageProvider = NSItemProvider()
        imageProvider.suggestedName = "sample-photo"
        imageProvider.registerDataRepresentation(forTypeIdentifier: UTType.png.identifier, visibility: .all) { completion in
            completion(pngBytes, nil)
            return nil
        }
        let extractedImage = try await SharedItemExtractor.extractProvider(imageProvider, into: stagingDir)
        let imageItem = try XCTUnwrap(extractedImage)
        XCTAssertEqual(imageItem.kind, .image)
        XCTAssertEqual(imageItem.mimeType, "image/png")
        XCTAssertNotNil(imageItem.relativePath)
        XCTAssertNotNil(imageItem.thumbnailRelativePath)
        XCTAssertGreaterThan(imageItem.byteSize, 0)

        // 4. Local file attachment
        let sourceDoc = tempRoot.appending(path: "report.txt")
        let docData = Data("UniSync shared file contents".utf8)
        try docData.write(to: sourceDoc)
        let fileProvider = NSItemProvider()
        fileProvider.suggestedName = "report.txt"
        fileProvider.registerFileRepresentation(forTypeIdentifier: UTType.plainText.identifier, fileOptions: [], visibility: .all) { completion in
            completion(sourceDoc, false, nil)
            return nil
        }
        let extractedFile = try await SharedItemExtractor.extractProvider(fileProvider, into: stagingDir)
        let fileItem = try XCTUnwrap(extractedFile)
        XCTAssertEqual(fileItem.kind, .file)
        XCTAssertEqual(fileItem.fileName, "report.txt")
        XCTAssertEqual(fileItem.byteSize, Int64(docData.count))

        // 5. Video file attachment (streamed via file representation)
        let sourceVideo = tempRoot.appending(path: "clip.mp4")
        let videoData = Data(repeating: 0xAB, count: 4096)
        try videoData.write(to: sourceVideo)
        let videoProvider = NSItemProvider()
        videoProvider.suggestedName = "clip.mp4"
        videoProvider.registerFileRepresentation(forTypeIdentifier: UTType.mpeg4Movie.identifier, fileOptions: [], visibility: .all) { completion in
            completion(sourceVideo, false, nil)
            return nil
        }
        let extractedVideo = try await SharedItemExtractor.extractProvider(videoProvider, into: stagingDir)
        let videoItem = try XCTUnwrap(extractedVideo)
        XCTAssertEqual(videoItem.kind, .video)
        XCTAssertEqual(videoItem.fileName, "clip.mp4")
        XCTAssertEqual(videoItem.byteSize, Int64(videoData.count))
    }

    func testSharedImportQueueLifecycleAndInterruptionRecovery() throws {
        // Skip only if neither real App Group nor debug override is configured in this host environment.
        try XCTSkipUnless(UniSyncSharedContainer.isAvailable, "App Group container unavailable in test process.")

        let entryID = UUID()
        let stagingDir = try SharedImportQueue.createStagingDirectory(for: entryID)
        let stagedFile = stagingDir.appending(path: "video.mp4")
        try Data("mp4-placeholder".utf8).write(to: stagedFile)

        let entry = SharedQueueEntry(
            id: entryID,
            destination: .clipboard,
            items: [
                SharedAttachmentItem(
                    kind: .video,
                    relativePath: "files/video.mp4",
                    fileName: "video.mp4",
                    mimeType: "video/mp4",
                    byteSize: 15
                )
            ]
        )

        try SharedImportQueue.enqueue(entry)
        defer { SharedImportQueue.remove(id: entryID) }

        let listed = SharedImportQueue.listEntries()
        XCTAssertTrue(listed.contains { $0.id == entryID && $0.status == .queued })

        let claimed = try XCTUnwrap(SharedImportQueue.claimEntry(id: entryID))
        XCTAssertEqual(claimed.status, .importing)
        XCTAssertEqual(claimed.attempts, 1)

        // Simulate recovery after an interrupted suspension.
        SharedImportQueue.recoverInterruptedImports(staleAfter: 0)
        let recovered = SharedImportQueue.listEntries().first { $0.id == entryID }
        XCTAssertEqual(recovered?.status, .queued)

        SharedImportQueue.markFailed(id: entryID, message: "Peer offline")
        XCTAssertEqual(SharedImportQueue.listEntries().first { $0.id == entryID }?.status, .failed)

        SharedImportQueue.retry(id: entryID)
        XCTAssertEqual(SharedImportQueue.listEntries().first { $0.id == entryID }?.status, .queued)

        SharedImportQueue.markCompleted(id: entryID)
        XCTAssertNil(SharedImportQueue.listEntries().first { $0.id == entryID })
    }
}
