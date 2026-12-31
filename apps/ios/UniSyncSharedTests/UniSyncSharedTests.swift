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

    func testShareExtensionLockContentionIsBoundedAndCancellable() async throws {
        let directory = tempRoot.appending(path: "BusyProfile", directoryHint: .isDirectory)
        let host = try DataDirOwnerLock.tryAcquire(in: directory, role: "ios-app")
        defer { host.release() }
        let cancelled = Task { try await DataDirOwnerLock.acquireForShareExtension(in: directory) }
        cancelled.cancel()
        do {
            _ = try await cancelled.value
            XCTFail("Cancelled lock request succeeded")
        } catch is CancellationError {}
        let start = ContinuousClock.now
        do {
            _ = try await DataDirOwnerLock.acquireForShareExtension(in: directory)
            XCTFail("The host still owns the shared profile")
        } catch SharedContainerError.lockBusy {
            XCTAssertGreaterThanOrEqual(start.duration(to: .now), .milliseconds(1250))
        }
        host.release()
        let owner = try await DataDirOwnerLock.acquireForShareExtension(in: directory)
        owner.release()
        try DataDirOwnerLock.tryAcquire(in: directory, role: "ios-app").release()
    }

    func testCustomAttachmentLimitAndUnlimitedCircleRule() throws {
        let mib = ClipboardDownloadPolicy.mib
        let unlimited = ClipboardDownloadPolicy.unlimitedBytes
        for bytes in [1, 1024, 251 * mib + 1, 2048 * mib, unlimited - 1] {
            let input = ClipboardDownloadPolicy.limitInput(bytes)
            XCTAssertEqual(ClipboardDownloadPolicy.parseLimitMiB(input), bytes)
        }
        XCTAssertEqual(ClipboardDownloadPolicy.parseLimitMiB("317,5"), 317 * mib + mib / 2)
        for value in ["", "0", "-1", "1e3", "NaN", "0.0000001", "8589934592", ClipboardDownloadPolicy.limitInput(unlimited)] {
            XCTAssertNil(ClipboardDownloadPolicy.parseLimitMiB(value))
        }

        let json = #"{"local":{"mode":"size_limit","limit_bytes":5242880},"shared":{"mode":"size_limit","limit_bytes":9007199254740991},"effective":{"mode":"size_limit","limit_bytes":9007199254740991},"uses_shared":true}"#
        let state = try JSONDecoder().decode(ClipboardDownloadPolicyState.self, from: Data(json.utf8))
        XCTAssertEqual(state.local.limitBytes, 5 * mib)
        XCTAssertTrue(state.effective.isUnlimited)
        XCTAssertTrue(state.effective.allowsAutoDownload(totalAttachmentBytes: unlimited + 1))
        XCTAssertFalse(state.effective.allowsAutoDownload(totalAttachmentBytes: nil))
        XCTAssertFalse(state.effective.allowsAutoDownload(totalAttachmentBytes: UInt64.max))
        XCTAssertFalse(ClipboardDownloadPolicy(mode: .sizeLimit, limitBytes: 0).normalized.isValid)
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
        XCTAssertEqual(iosDefault.limitBytes, 100 * 1_048_576)
        XCTAssertTrue(iosDefault.allowsAutoTextPaste)
        XCTAssertTrue(iosDefault.allowsAutoDownload(totalAttachmentBytes: 100 * 1_048_576))
        XCTAssertFalse(iosDefault.allowsAutoDownload(totalAttachmentBytes: 100 * 1_048_576 + 1))
        XCTAssertFalse(iosDefault.allowsAutoDownload(totalAttachmentBytes: nil))

        let json = #"{"local":{"mode":"text_only","limit_bytes":0},"shared":{"mode":"size_limit","limit_bytes":5242880},"effective":{"mode":"size_limit","limit_bytes":5242880},"uses_shared":true}"#
        let decoded = try JSONDecoder().decode(ClipboardDownloadPolicyState.self, from: Data(json.utf8))
        XCTAssertTrue(decoded.usesShared)
        XCTAssertEqual(decoded.local.mode, .textOnly)
        XCTAssertEqual(decoded.shared?.limitBytes, 5_242_880)
        XCTAssertEqual(decoded.effective.mode, .sizeLimit)
    }

    @MainActor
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
        let sampleSize = CGSize(width: 64, height: 64)
        let renderer = UIGraphicsImageRenderer(size: sampleSize)
        let pngBytes = renderer.pngData { ctx in
            UIColor.systemIndigo.setFill()
            ctx.fill(CGRect(origin: .zero, size: sampleSize))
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

    func testSharedKeychainVaultRoundtripMigrationAndZeroization() throws {
        let backend = InMemoryKeychainBackend()
        let testService = "org.unisync.ios.tests.\(UUID().uuidString)"
        let vault = SharedKeychainVault(
            service: testService,
            account: "unit-test-key",
            accessGroup: SharedKeychainVault.defaultAccessGroup,
            backend: backend
        )
        try vault.delete()
        XCTAssertNil(try vault.load())

        let firstSecret = Data("ed25519-identity-secret-v1".utf8)
        try vault.save(firstSecret)
        XCTAssertEqual(try vault.load(), firstSecret)
        XCTAssertEqual(backend.lastAccessGroup, SharedKeychainVault.defaultAccessGroup)
        XCTAssertEqual(backend.lastAccessible, kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly as String)

        let updatedSecret = Data("ed25519-identity-secret-v2".utf8)
        try vault.save(updatedSecret)
        XCTAssertEqual(try vault.load(), updatedSecret)

        try vault.delete()
        XCTAssertNil(try vault.load())

        // Migrate from legacy plaintext file -> Keychain and erase legacy file
        let legacyFile = tempRoot.appending(path: "identity.vault")
        let migratedSecret = Data("legacy-plaintext-vault-bytes".utf8)
        try migratedSecret.write(to: legacyFile)

        let didMigrate = try vault.migrateFromFile(at: legacyFile)
        XCTAssertTrue(didMigrate)
        XCTAssertFalse(FileManager.default.fileExists(atPath: legacyFile.path))
        XCTAssertEqual(try vault.load(), migratedSecret)

        // Second migration call is idempotent
        XCTAssertFalse(try vault.migrateFromFile(at: legacyFile))

        // Explicit zeroization clears buffer bytes
        var sensitive = Data([0xAA, 0xBB, 0xCC, 0xDD])
        SharedKeychainVault.zeroize(&sensitive)
        XCTAssertEqual(sensitive, Data([0, 0, 0, 0]))

        try vault.delete()

        // Also exercise live SystemKeychainBackend when entitlements are available (signed builds).
        let liveVault = SharedKeychainVault(service: testService, account: "live-probe")
        do {
            try liveVault.save(firstSecret)
            XCTAssertEqual(try liveVault.load(), firstSecret)
            try liveVault.delete()
        } catch SharedKeychainError.unexpectedStatus(let status) where status == errSecMissingEntitlement {
            // Expected in unsigned `CODE_SIGNING_ALLOWED=NO` standalone xctest runner.
        }
    }

    func testProfileDirectoryHardeningExcludesFromBackup() throws {
        let profileDir = tempRoot.appending(path: "HardenedProfile", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: profileDir, withIntermediateDirectories: true)
        let vaultFile = profileDir.appending(path: "identity.vault")
        let dbFile = profileDir.appending(path: "unisync.db")
        try Data("v".utf8).write(to: vaultFile)
        try Data("d".utf8).write(to: dbFile)

        UniSyncSharedContainer.hardenProfileDirectory(profileDir)

        let dirValues = try profileDir.resourceValues(forKeys: [.isExcludedFromBackupKey])
        XCTAssertEqual(dirValues.isExcludedFromBackup, true)
        let vaultValues = try vaultFile.resourceValues(forKeys: [.isExcludedFromBackupKey])
        XCTAssertEqual(vaultValues.isExcludedFromBackup, true)
        let dbValues = try dbFile.resourceValues(forKeys: [.isExcludedFromBackupKey])
        XCTAssertEqual(dbValues.isExcludedFromBackup, true)
    }

    func testParsedColorSupportsHexShortAlphaRGBAndHSL() throws {
        // #RGB
        let shortHex = try XCTUnwrap(ParsedColor("#0F8"))
        XCTAssertEqual(shortHex.red, 0)
        XCTAssertEqual(shortHex.green, 255)
        XCTAssertEqual(shortHex.blue, 136)
        XCTAssertEqual(shortHex.alpha, 1.0, accuracy: 0.001)

        // #RRGGBBAA
        let hexAlpha = try XCTUnwrap(ParsedColor("#4F46E580"))
        XCTAssertEqual(hexAlpha.red, 79)
        XCTAssertEqual(hexAlpha.green, 70)
        XCTAssertEqual(hexAlpha.blue, 229)
        XCTAssertEqual(hexAlpha.alpha, 128.0 / 255.0, accuracy: 0.01)

        // rgb() comma & CSS space/slash syntax
        let rgbComma = try XCTUnwrap(ParsedColor("rgb(79, 70, 229)"))
        XCTAssertEqual(rgbComma.hex, "#4F46E5")
        let rgbSpace = try XCTUnwrap(ParsedColor("rgb(79 70 229 / 50%)"))
        XCTAssertEqual(rgbSpace.red, 79)
        XCTAssertEqual(rgbSpace.alpha, 0.5, accuracy: 0.001)

        // hsl() / hsla()
        let hslRed = try XCTUnwrap(ParsedColor("hsl(0, 100%, 50%)"))
        XCTAssertEqual(hslRed.red, 255)
        XCTAssertEqual(hslRed.green, 0)
        XCTAssertEqual(hslRed.blue, 0)

        let hslaGreen = try XCTUnwrap(ParsedColor("hsla(120, 100%, 50%, 0.25)"))
        XCTAssertEqual(hslaGreen.red, 0)
        XCTAssertEqual(hslaGreen.green, 255)
        XCTAssertEqual(hslaGreen.blue, 0)
        XCTAssertEqual(hslaGreen.alpha, 0.25, accuracy: 0.001)

        // Invalid color strings rejected cleanly
        XCTAssertNil(ParsedColor("not-a-color"))
        XCTAssertNil(ParsedColor("123456"))
        XCTAssertNil(ParsedColor("facade"))
        XCTAssertNil(ParsedColor("#12345"))
        XCTAssertNil(ParsedColor("rgb(300, 0, 0)"))
    }

    func testAutomaticClipboardSyncDefaultMigratesOnceToSharedSuite() throws {
        let legacySuiteName = "org.unisync.test.legacy.\(UUID().uuidString)"
        let sharedSuiteName = "org.unisync.test.shared.\(UUID().uuidString)"
        let legacy = try XCTUnwrap(UserDefaults(suiteName: legacySuiteName))
        let shared = try XCTUnwrap(UserDefaults(suiteName: sharedSuiteName))
        defer {
            legacy.removePersistentDomain(forName: legacySuiteName)
            shared.removePersistentDomain(forName: sharedSuiteName)
        }

        legacy.set(false, forKey: UniSyncSharedContainer.automaticClipboardSyncKey)
        XCTAssertNil(shared.object(forKey: UniSyncSharedContainer.automaticClipboardSyncKey))

        UniSyncSharedContainer.migrateLegacyAutomaticClipboardSyncDefaultIfNeeded(
            standard: legacy,
            shared: shared
        )
        XCTAssertEqual(shared.object(forKey: UniSyncSharedContainer.automaticClipboardSyncKey) as? Bool, false)

        // Updating shared to true must NOT be overwritten by a subsequent migration call
        shared.set(true, forKey: UniSyncSharedContainer.automaticClipboardSyncKey)
        UniSyncSharedContainer.migrateLegacyAutomaticClipboardSyncDefaultIfNeeded(
            standard: legacy,
            shared: shared
        )
        XCTAssertEqual(shared.object(forKey: UniSyncSharedContainer.automaticClipboardSyncKey) as? Bool, true)
    }

    func testFlockRetryingEINTRAndImageFilenameSanitization() throws {
        let lockFile = tempRoot.appending(path: "eintr.lock")
        let fd = open(lockFile.path, O_CREAT | O_RDWR, S_IRUSR | S_IWUSR)
        XCTAssertGreaterThanOrEqual(fd, 0)
        defer { close(fd) }
        XCTAssertEqual(UniSyncSharedContainer.flockRetryingEINTR(fd, LOCK_EX | LOCK_NB), 0)
        XCTAssertEqual(UniSyncSharedContainer.flockRetryingEINTR(fd, LOCK_UN), 0)

        XCTAssertEqual(UniSyncSanitizer.imageFilename(fileName: ".hidden.png", mimeType: "image/png"), "hidden.png")
        XCTAssertEqual(UniSyncSanitizer.imageFilename(fileName: "...", mimeType: "image/png"), "Image.png")
        XCTAssertEqual(UniSyncSanitizer.imageFilename(fileName: "..", mimeType: "image/jpeg"), "Image.jpeg")
        XCTAssertEqual(UniSyncSanitizer.imageFilename(fileName: nil, mimeType: "image/png"), "Image.png")
        XCTAssertEqual(UniSyncSanitizer.imageFilename(fileName: "screenshot.png", mimeType: "image/png"), "screenshot.png")
    }

    func testNativeRecordDecodesCodeLanguageOCRTextAndImageDimensions() throws {
        let id = UUID()
        let json = """
        {
          "id": "\(id.uuidString)",
          "origin_device_id": "dev-1",
          "origin_device_name": "PraBookPro",
          "created_ms": 1730000000000,
          "primary_type": "Image",
          "preview_text": "Screenshot",
          "source_app_name": "Preview",
          "is_code_snippet": false,
          "code_language": null,
          "is_pinned": true,
          "tags": ["design", "qa"],
          "total_size_bytes": 123456,
          "file_name": "shot.png",
          "thumbnail_b64": null,
          "blob_cached": true,
          "kept_offline": true,
          "mime_type": "image/png",
          "ocr_text": "UNISYNC 2026",
          "image_width": 2880,
          "image_height": 1800
        }
        """
        let record = try JSONDecoder().decode(NativeRecord.self, from: Data(json.utf8))
        let item = record.item
        XCTAssertEqual(item.id, id)
        XCTAssertEqual(item.ocrText, "UNISYNC 2026")
        XCTAssertEqual(item.imageWidth, 2880)
        XCTAssertEqual(item.imageHeight, 1800)
        XCTAssertEqual(item.tags, ["design", "qa"])
        XCTAssertTrue(item.keptOffline)
        XCTAssertEqual(item.updatedAt, item.createdAt)
    }

    func testNativeRecordDecodesUpdatedTimestampAndPromoteInListReordersWithoutDuplicates() throws {
        let id = UUID()
        let json = """
        {
          "id": "\(id.uuidString)",
          "origin_device_id": "mac-1",
          "origin_device_name": "PraBookPro",
          "created_ms": 1730000000000,
          "updated_ms": 1730086400000,
          "copied_ms": 1730086399999,
          "copied_logical": 1,
          "copied_device_id": "android-3",
          "updated_device_id": "iphone-2",
          "primary_type": "Text",
          "preview_text": "Older note re-copied today",
          "source_app_name": "Notes",
          "is_code_snippet": false,
          "code_language": null,
          "is_pinned": false,
          "tags": ["work"],
          "total_size_bytes": 26,
          "file_name": null,
          "thumbnail_b64": null,
          "blob_cached": true,
          "kept_offline": false,
          "mime_type": "text/plain",
          "ocr_text": null,
          "image_width": null,
          "image_height": null
        }
        """
        let record = try JSONDecoder().decode(NativeRecord.self, from: Data(json.utf8))
        let decoded = record.item
        XCTAssertEqual(decoded.createdAt.timeIntervalSince1970, 1_730_000_000, accuracy: 0.001)
        XCTAssertEqual(decoded.updatedAt.timeIntervalSince1970, 1_730_086_400, accuracy: 0.001)
        XCTAssertEqual(decoded.copiedAt.timeIntervalSince1970, 1_730_086_399.999, accuracy: 0.0001)
        XCTAssertEqual(decoded.copiedLogical, 1)
        XCTAssertEqual(decoded.originDeviceId, "mac-1")
        XCTAssertEqual(decoded.updatedDeviceId, "iphone-2")
        XCTAssertEqual(decoded.copiedDeviceId, "android-3")

        let now = Date(timeIntervalSince1970: 1_730_086_400)
        let yesterday = Date(timeIntervalSince1970: 1_730_000_000)
        let pinnedOld = PasteItem(text: "Pinned old", pinned: true, createdAt: yesterday, updatedAt: yesterday)
        let pinnedNew = PasteItem(text: "Pinned new", pinned: true, createdAt: now.addingTimeInterval(-60), updatedAt: now.addingTimeInterval(-60))
        let today = PasteItem(text: "Today", pinned: false, createdAt: now.addingTimeInterval(-10), updatedAt: now.addingTimeInterval(-10))
        let old = PasteItem(id: id, text: "Yesterday", pinned: false, createdAt: yesterday, updatedAt: yesterday)

        let afterUnpinned = PasteItem.promoteInList([pinnedNew, pinnedOld, today, old], promoted: decoded)
        XCTAssertEqual(afterUnpinned.map(\.id), [pinnedNew.id, pinnedOld.id, id, today.id])

        var bumpedPinned = pinnedOld
        bumpedPinned.updatedAt = now.addingTimeInterval(10)
        let afterMetadata = PasteItem.promoteInList(afterUnpinned, promoted: bumpedPinned)
        XCTAssertEqual(afterMetadata.map(\.id), afterUnpinned.map(\.id))
        bumpedPinned.copiedAt = bumpedPinned.updatedAt
        let afterPinned = PasteItem.promoteInList(afterMetadata, promoted: bumpedPinned)
        XCTAssertEqual(afterPinned.map(\.id), [pinnedOld.id, pinnedNew.id, id, today.id])
    }

    func testSmartViewsFilterClassifiesItemsAndPreservesBackwardsCompatibleDecoding() throws {
        let now = Date()
        let futureMs = UInt64((now.timeIntervalSince1970 + 180) * 1000)
        let otpItem = PasteItem(
            type: .plainText,
            text: "482910",
            otpInfo: OtpInfo(code: "482910", serviceName: "GitHub", channel: .sms),
            expiresAtMs: futureMs,
            smartLens: .codes
        )
        let richNote = PasteItem(type: .richHtml, text: "Meeting notes", pinned: true, clipboardHTML: "<p>Meeting notes</p>")
        let linkItem = PasteItem(type: .url, text: "https://github.com/prabeshbhetwal/unisync")
        let emailNote = PasteItem(type: .plainText, text: "Reach out at security@unisync.org")
        let colorItem = PasteItem(type: .color, text: "#14B8A6")
        let codeItem = PasteItem(type: .code, text: "let x = 42", codeLanguage: "swift")
        let imageItem = PasteItem(type: .image, text: "Screenshot.png")
        let fileItem = PasteItem(type: .file, text: "report.pdf", fileName: "report.pdf")

        XCTAssertEqual(ShelfTypeFilter.allCases.map(\.title), ["All", "Codes", "Text", "Links", "Images", "Files", "Code", "Colors"])
        let expected: [(ShelfTypeFilter, PasteItem)] = [
            (.otp, otpItem), (.text, richNote), (.text, emailNote), (.link, linkItem),
            (.color, colorItem), (.code, codeItem), (.image, imageItem), (.file, fileItem),
        ]
        for (filter, item) in expected {
            XCTAssertEqual(ShelfTypeFilter.allCases.filter { $0.matches(item) }, [.all, filter], "\(filter)")
        }
        XCTAssertEqual(otpItem.otpInfo?.spokenLabel.contains("  "), false)
        XCTAssertEqual(OtpInfo(code: "482-913").spokenLabel, "Verification code 4 8 2 9 1 3")

        // Backwards-compatible decoding of legacy PasteItem JSON missing OTP/SmartLens fields.
        let legacyJSON = """
        {"id":"\(UUID().uuidString)","type":"plainText","text":"Legacy clip","pinned":false,"tags":[],"sourceDevice":"Mac","createdAt":0,"updatedAt":0,"cached":true,"keptOffline":false}
        """
        let decodedLegacy = try JSONDecoder().decode(PasteItem.self, from: Data(legacyJSON.utf8))
        XCTAssertEqual(decodedLegacy.text, "Legacy clip")
        XCTAssertNil(decodedLegacy.otpInfo)
        XCTAssertNil(decodedLegacy.expiresAtMs)
        XCTAssertEqual(decodedLegacy.resolvedSmartLens, .notes)

        // Verify ParsedColor OKLCH output for Dev & Design copy actions.
        let parsed = try XCTUnwrap(ParsedColor("#14B8A6"))
        XCTAssertEqual(parsed.hex, "#14B8A6")
        XCTAssertTrue(parsed.oklch.hasPrefix("oklch("))
    }

    func testOtpDecodingMaskingCountdownAndExpiry() throws {
        let now = Date()
        let activeMs = UInt64((now.timeIntervalSince1970 + 150) * 1000)
        let expiredMs = UInt64((now.timeIntervalSince1970 - 5) * 1000)

        let nativeJSON = """
        {
          "id": "\(UUID().uuidString)",
          "origin_device_name": "iPhone 16 Pro",
          "created_ms": 1700000000000,
          "primary_type": "Text",
          "preview_text": "482910",
          "is_code_snippet": false,
          "is_pinned": false,
          "tags": [],
          "total_size_bytes": 6,
          "blob_cached": true,
          "expires_at_ms": \(activeMs),
          "otp_info": {
            "code": "482910",
            "normalized_code": "482910",
            "service_name": "GitHub",
            "domain_hint": "github.com",
            "channel": "sms",
            "sender_label": "GitHub",
            "confidence": 96
          },
          "smart_lens": "codes",
          "detected_entities": [
            {"kind": "otp", "value": "482910", "label": "GitHub"}
          ]
        }
        """
        let record = try JSONDecoder().decode(NativeRecord.self, from: Data(nativeJSON.utf8))
        let item = record.item
        XCTAssertTrue(item.isOtp)
        XCTAssertEqual(item.otpInfo?.displayServiceName, "GitHub")
        XCTAssertEqual(item.otpInfo?.channel, .sms)
        XCTAssertEqual(item.otpInfo?.formattedDisplayCode, "482 910")
        XCTAssertEqual(item.otpInfo?.maskedDisplayCode, "••• •••")
        XCTAssertEqual(item.resolvedSmartLens, .codes)
        XCTAssertFalse(item.isOtpExpired(at: now))
        XCTAssertEqual(item.formattedOtpCountdown(at: now), "2:30")

        var expired = item
        expired.expiresAtMs = expiredMs
        XCTAssertTrue(expired.isOtpExpired(at: now))
        XCTAssertEqual(expired.formattedOtpCountdown(at: now), "Expired")
    }

    func testCaptureOtpPipelineQueuesValidOtpAndRejectsNonOtpWithoutWritingToDisk() throws {
        let queueRoot = tempRoot.appending(path: "otp-queue-root", directoryHint: .isDirectory)

        // 1. Non-OTP message must return .noCodeFound and never touch disk.
        let nonOtp = OtpCapturePipeline.capture(
            messageText: "Hey, are we still meeting for lunch at 1230?",
            sender: "Alex",
            channel: .sms,
            overrideQueueRoot: queueRoot
        )
        XCTAssertEqual(nonOtp, .noCodeFound)
        XCTAssertEqual(nonOtp.dialogMessage, "No verification code found")
        XCTAssertEqual(SharedOtpQueue.pendingCount(overrideRoot: queueRoot), 0)

        // 2. Valid OTP message queues sanitized code-only request when engine is unavailable.
        let captured = OtpCapturePipeline.capture(
            messageText: "Your GitHub verification code is 739204. Do not share this message.",
            sender: "GitHub",
            channel: .sms,
            overrideQueueRoot: queueRoot
        )
        XCTAssertEqual(captured, .queuedForSync(serviceName: "GitHub"))
        XCTAssertTrue(captured.dialogMessage.contains("GitHub"))
        XCTAssertEqual(SharedOtpQueue.pendingCount(overrideRoot: queueRoot), 1)

        // 3. Draining returns the sanitized request (never full raw body) and deletes it from disk.
        let drained = SharedOtpQueue.drainAll(overrideRoot: queueRoot)
        XCTAssertEqual(drained.count, 1)
        XCTAssertEqual(drained[0].input.sender, "GitHub")
        XCTAssertEqual(drained[0].input.channel, .sms)
        XCTAssertTrue(drained[0].input.rawText.contains("739204"))
        XCTAssertFalse(drained[0].input.rawText.contains("Do not share this message"))
        XCTAssertEqual(SharedOtpQueue.pendingCount(overrideRoot: queueRoot), 0)

        // 4. Expired entries are automatically pruned.
        let oldDate = Date().addingTimeInterval(-600)
        _ = try SharedOtpQueue.enqueue(
            OtpCaptureInput(rawText: "Verification code: 112233", channel: .email),
            overrideRoot: queueRoot,
            now: oldDate
        )
        XCTAssertTrue(SharedOtpQueue.drainAll(overrideRoot: queueRoot, now: Date()).isEmpty)
    }

    func testQueuedOtpSurvivesUntilEngineAcknowledgesIt() throws {
        let root = tempRoot.appending(path: "PendingCodes", directoryHint: .isDirectory)
        let request = try SharedOtpQueue.enqueue(
            OtpCaptureInput(rawText: "Verification code: 112233", channel: .shortcut), overrideRoot: root
        )

        XCTAssertEqual(SharedOtpQueue.drainAll(overrideRoot: root, removing: false).map(\.id), [request.id])
        XCTAssertEqual(SharedOtpQueue.drainAll(overrideRoot: root, removing: false).map(\.id), [request.id])
        try SharedOtpQueue.acknowledge(request.id, overrideRoot: root)
        XCTAssertEqual(SharedOtpQueue.pendingCount(overrideRoot: root), 0)
    }

    func testAckedPeerIDsDecodingPresentAndAbsentBackwardsCompatibility() throws {
        let idWithAcks = UUID()
        let jsonWithAcks = """
        {
          "id": "\(idWithAcks.uuidString)",
          "origin_device_id": "ios-self",
          "origin_device_name": "iPhone 16 Pro",
          "created_ms": 1730000000000,
          "primary_type": "Text",
          "preview_text": "Synced with receipts",
          "is_code_snippet": false,
          "is_pinned": false,
          "tags": [],
          "total_size_bytes": 20,
          "blob_cached": true,
          "acked_peer_ids": ["mac-1", "pc-2"]
        }
        """
        let decodedRecord = try JSONDecoder().decode(NativeRecord.self, from: Data(jsonWithAcks.utf8))
        XCTAssertEqual(decodedRecord.acked_peer_ids, ["mac-1", "pc-2"])
        XCTAssertEqual(decodedRecord.item.ackedPeerIds, ["mac-1", "pc-2"])

        // Legacy native payload without `acked_peer_ids` must decode cleanly to `[]`.
        let idLegacy = UUID()
        let jsonLegacy = """
        {
          "id": "\(idLegacy.uuidString)",
          "origin_device_name": "PraBookPro",
          "created_ms": 1730000000000,
          "primary_type": "Text",
          "preview_text": "Legacy record",
          "is_code_snippet": false,
          "is_pinned": false,
          "tags": [],
          "total_size_bytes": 13,
          "blob_cached": true
        }
        """
        let decodedLegacy = try JSONDecoder().decode(NativeRecord.self, from: Data(jsonLegacy.utf8))
        XCTAssertNil(decodedLegacy.acked_peer_ids)
        XCTAssertEqual(decodedLegacy.item.ackedPeerIds, [])

        // Legacy PasteItem JSON without `ackedPeerIds` also defaults to `[]`.
        let legacyItemJSON = """
        {"id":"\(UUID().uuidString)","type":"plainText","text":"Older item","pinned":false,"tags":[],"sourceDevice":"Mac","createdAt":0,"updatedAt":0,"cached":true,"keptOffline":false}
        """
        let decodedPasteItem = try JSONDecoder().decode(PasteItem.self, from: Data(legacyItemJSON.utf8))
        XCTAssertEqual(decodedPasteItem.ackedPeerIds, [])

        // Bridge delivery status JSON parsing helper.
        let bridgeAckJSON = #"{"ok":true,"data":{"acknowledged_device_ids":["mac-1","linux-3"]}}"#
        XCTAssertEqual(UniSyncIOSBridge.parseDeliveryAckPeerIDs(from: bridgeAckJSON), ["mac-1", "linux-3"])
        XCTAssertNil(UniSyncIOSBridge.parseDeliveryAckPeerIDs(from: #"{"ok":false,"error":"offline"}"#))
    }

    func testDeliveryReceiptStateTransitionsAndPerDeviceBreakdown() throws {
        let mac = CirclePeer(deviceId: "mac-1", name: "PraBookPro", platform: "macOS", transportTier: .lan, online: true)
        let pc = CirclePeer(deviceId: "pc-2", name: "PrabeshPC", platform: "Windows 11", transportTier: .lan, online: true)
        let surface = CirclePeer(deviceId: "win-3", name: "Surface 7", platform: "Windows 11", transportTier: .offline, online: false)
        let peers = [mac, pc, surface]
        let policy = ClipboardDownloadPolicy(mode: .sizeLimit, limitBytes: 10 * ClipboardDownloadPolicy.mib)

        // 1. `.waiting` names the devices that should get the clip; `.local` when there are none.
        let localItem = PasteItem(
            type: .plainText,
            text: "Local draft",
            originDeviceId: "ios-self",
            sourceDevice: "iPhone",
            ackedPeerIds: []
        )
        let waiting = localItem.deliveryReceiptState(peers: peers, localDeviceId: "ios-self", downloadPolicy: policy)
        XCTAssertEqual(waiting, .waiting(["PraBookPro", "PrabeshPC", "Surface 7"]))
        XCTAssertEqual(waiting.accessibilitySummary, "Waiting for PraBookPro and 2 more")
        var received = localItem
        received.originDeviceId = "mac-1"
        XCTAssertEqual(received.deliveryReceiptState(peers: [mac], localDeviceId: "ios-self"), .local)
        XCTAssertEqual(localItem.deliveryReceiptState(peers: [], localDeviceId: "ios-self", downloadPolicy: policy), .local)

        // 2. `.online(acked:total:)` when online peers acked while sleeping peer remains queued.
        var onlineItem = localItem
        onlineItem.ackedPeerIds = ["mac-1", "pc-2"]
        XCTAssertEqual(
            onlineItem.deliveryReceiptState(peers: peers, localDeviceId: "ios-self", downloadPolicy: policy),
            .online(acked: 3, total: 4)
        )
        let onlineBreakdown = onlineItem.peerReceiptBreakdown(
            peers: peers,
            localDeviceId: "ios-self",
            localDeviceName: "iPhone 16 Pro",
            downloadPolicy: policy
        )
        XCTAssertEqual(onlineBreakdown.first(where: { $0.isSelf })?.status, .origin)
        XCTAssertEqual(onlineBreakdown.first(where: { $0.id == "mac-1" })?.status, .cached)
        XCTAssertEqual(onlineBreakdown.first(where: { $0.id == "pc-2" })?.status, .cached)
        XCTAssertEqual(onlineBreakdown.first(where: { $0.id == "win-3" })?.status, .sleepingQueued)

        var restrictedItem = onlineItem
        restrictedItem.gatedPeerIds = ["win-3"]
        XCTAssertEqual(restrictedItem.deliveryReceiptState(peers: peers, localDeviceId: "ios-self"), .allDevices(total: 3))
        XCTAssertEqual(restrictedItem.peerReceiptBreakdown(peers: peers, localDeviceId: "ios-self").first { $0.id == "win-3" }?.status, .gated)

        // 3. All eligible peers have acknowledged the clip.
        var allAckedItem = localItem
        allAckedItem.ackedPeerIds = ["mac-1", "pc-2", "win-3"]
        XCTAssertEqual(
            allAckedItem.deliveryReceiptState(peers: peers, localDeviceId: "ios-self", downloadPolicy: policy),
            .allDevices(total: 4)
        )

        // 4. `.sizeLimit` when remote file exceeds auto-sync limit and is not cached locally.
        let largeFile = PasteItem(
            type: .file,
            text: "release-notes-v2.4.pdf",
            originDeviceId: "pc-2",
            sourceDevice: "PrabeshPC",
            cached: false,
            keptOffline: false,
            ackedPeerIds: ["mac-1"],
            byteSize: 15 * Int(ClipboardDownloadPolicy.mib),
            fileName: "release-notes-v2.4.pdf"
        )
        XCTAssertEqual(
            largeFile.deliveryReceiptState(peers: peers, localDeviceId: "ios-self", downloadPolicy: policy),
            .sizeLimit
        )
        XCTAssertFalse(largeFile.isHeldAboveSizeLimit(downloadPolicy: .init(mode: .textOnly, limitBytes: 0)))
        XCTAssertFalse(largeFile.isHeldAboveSizeLimit(downloadPolicy: .init(mode: .off, limitBytes: 0)))
        XCTAssertFalse(largeFile.isHeldAboveSizeLimit(downloadPolicy: .init(mode: .sizeLimit, limitBytes: ClipboardDownloadPolicy.unlimitedBytes)))
        var hugeFile = largeFile
        hugeFile.byteSize = 2048 * Int(ClipboardDownloadPolicy.mib) + 1
        XCTAssertEqual(hugeFile.nextSuggestedSizeLimitBytes, 2049 * ClipboardDownloadPolicy.mib)
        let limitBreakdown = largeFile.peerReceiptBreakdown(
            peers: peers,
            localDeviceId: "ios-self",
            localDeviceName: "iPhone 16 Pro",
            downloadPolicy: policy
        )
        XCTAssertEqual(limitBreakdown.first(where: { $0.isSelf })?.status, .onDemand)
        XCTAssertEqual(limitBreakdown.first(where: { $0.id == "pc-2" })?.status, .unconfirmed)
        XCTAssertEqual(limitBreakdown.first(where: { $0.id == "mac-1" })?.status, .metadata)
        XCTAssertEqual(limitBreakdown.first(where: { $0.id == "win-3" })?.status, .sleepingQueued)

        // Once downloaded (`cached = true`), receipt transitions cleanly out of `.sizeLimit`.
        var pulledFile = largeFile
        pulledFile.cached = true
        pulledFile.ackedPeerIds = ["mac-1", "win-3"]
        XCTAssertEqual(
            pulledFile.deliveryReceiptState(peers: peers, localDeviceId: "ios-self", downloadPolicy: policy),
            .online(acked: 3, total: 4)
        )
    }

    func testCleanURLStripsTrackingParametersAndPreservesFunctionalQueryAndFragment() throws {
        let bareUtm = "https://linear.app/changelog?utm=x"
        XCTAssertTrue(UniSyncURLCleaner.hasTrackingParameters(bareUtm))
        XCTAssertEqual(UniSyncURLCleaner.cleanURLString(from: bareUtm), "https://linear.app/changelog")
        XCTAssertEqual(UniSyncURLCleaner.displayDomain(from: bareUtm), "linear.app")

        let mixedParams = "https://www.example.com/docs/v2?page=3&utm_source=twitter&utm_medium=social&fbclid=IwAR123&gclid=abc&q=unisync#receipts"
        XCTAssertTrue(UniSyncURLCleaner.hasTrackingParameters(mixedParams))
        XCTAssertEqual(
            UniSyncURLCleaner.cleanURLString(from: mixedParams),
            "https://www.example.com/docs/v2?page=3&q=unisync#receipts"
        )
        XCTAssertEqual(UniSyncURLCleaner.displayDomain(from: mixedParams), "example.com")

        let cleanAlready = "https://github.com/prabeshbhetwal/unisync?tab=readme"
        XCTAssertFalse(UniSyncURLCleaner.hasTrackingParameters(cleanAlready))
        XCTAssertEqual(UniSyncURLCleaner.cleanURLString(from: cleanAlready), cleanAlready)

        XCTAssertNil(UniSyncURLCleaner.cleanURLString(from: "not a url"))
        XCTAssertNil(UniSyncURLCleaner.cleanURLString(from: "ftp://files.example.com/a?utm_source=x"))

        let urlItem = PasteItem(type: .url, text: bareUtm)
        XCTAssertEqual(urlItem.primarySmartActionTitle(), "Copy clean URL")
        XCTAssertEqual(urlItem.cleanURLString, "https://linear.app/changelog")

        // Verify local JSON & JWT helpers.
        let jsonItem = PasteItem(type: .plainText, text: #"{"b":2,"a":1}"#)
        XCTAssertEqual(jsonItem.jsonStructureSummary(), "{ 2 keys }")
        XCTAssertEqual(jsonItem.primarySmartActionTitle(), "Prettify JSON")
        XCTAssertNotNil(jsonItem.prettyPrintedJSON())
    }

    func testSharedLightAndDarkColors() throws {
        // Dark surfaces and text
        XCTAssertEqual(UniSyncTokens.hex("surface.sunken", .dark), "#111317")
        XCTAssertEqual(UniSyncTokens.hex("surface.canvas", .dark), "#111317")
        XCTAssertEqual(UniSyncTokens.hex("surface.base", .dark), "#191C22")
        XCTAssertEqual(UniSyncTokens.hex("surface.recess", .dark), "#22262F")
        XCTAssertEqual(UniSyncTokens.hex("surface.raised", .dark), "#191C22")
        XCTAssertEqual(UniSyncTokens.hex("surface.overlay", .dark), "#1A1E27F2")
        XCTAssertEqual(UniSyncTokens.hex("surface.floating", .dark), "#1E232DF7")
        XCTAssertEqual(UniSyncTokens.hex("text.primary", .dark), "#F2F4F8")
        XCTAssertEqual(UniSyncTokens.hex("text.secondary", .dark), "#A6AEBD")
        XCTAssertEqual(UniSyncTokens.hex("text.tertiary", .dark), "#909AAB")

        // Light surfaces and text
        XCTAssertEqual(UniSyncTokens.hex("surface.sunken", .light), "#F6F5F2")
        XCTAssertEqual(UniSyncTokens.hex("surface.canvas", .light), "#F6F5F2")
        XCTAssertEqual(UniSyncTokens.hex("surface.base", .light), "#FFFFFF")
        XCTAssertEqual(UniSyncTokens.hex("surface.recess", .light), "#EEEDE9")
        XCTAssertEqual(UniSyncTokens.hex("surface.raised", .light), "#FFFFFF")
        XCTAssertEqual(UniSyncTokens.hex("surface.overlay", .light), "#FAF9F6F5")
        XCTAssertEqual(UniSyncTokens.hex("surface.floating", .light), "#FFFFFFFC")
        XCTAssertEqual(UniSyncTokens.hex("text.primary", .light), "#14161A")
        XCTAssertEqual(UniSyncTokens.hex("text.secondary", .light), "#4B5361")
        XCTAssertEqual(UniSyncTokens.hex("text.tertiary", .light), "#606879")

        // Cobalt default accent on preserved `indigo` key
        XCTAssertEqual(AccentPalette.indigo.displayName, "Blue")
        XCTAssertEqual(AccentPalette.indigo.hex("solid", for: .dark), "#60A5FA")
        XCTAssertEqual(AccentPalette.indigo.hex("fg", for: .dark), "#7BB8FF")
        XCTAssertEqual(AccentPalette.indigo.hex("subtle", for: .dark), "#60A5FA26")
        XCTAssertEqual(AccentPalette.indigo.hex("border", for: .dark), "#60A5FA75")
        XCTAssertEqual(AccentPalette.indigo.hex("solid", for: .light), "#1D4ED8")
        XCTAssertEqual(AccentPalette.indigo.hex("subtle", for: .light), "#1D4ED81C")
        XCTAssertEqual(AccentPalette.indigo.hex("border", for: .light), "#1D4ED86B")

        XCTAssertEqual(AccentPalette.teal.displayName, "Teal")
        for palette in AccentPalette.allCases {
            for key in ["solid", "solidHover", "solidPressed", "onSolid", "fg", "subtle", "border", "ring"] {
                XCTAssertNotNil(palette.hex(key, for: .dark))
                XCTAssertNotNil(palette.hex(key, for: .light))
            }
        }

        // Delivery receipts
        let darkLocal = USReceiptTokens.local(for: .dark)
        XCTAssertEqual(darkLocal.bgHex, "#00000000")
        XCTAssertEqual(darkLocal.ringHex, "#A6AEBD38")
        XCTAssertEqual(darkLocal.inkHex, "#A6AEBD99")

        let darkOnline = USReceiptTokens.online(for: .dark)
        XCTAssertEqual(darkOnline.ringHex, "#2FE39A61")
        XCTAssertEqual(darkOnline.inkHex, "#2FE39A")

        let darkLimit = USReceiptTokens.limit(for: .dark)
        XCTAssertEqual(darkLimit.bgHex, "#F5B94E21")
        XCTAssertEqual(darkLimit.ringHex, "#F5B94E61")
        XCTAssertEqual(darkLimit.inkHex, "#F5B94E")

        let darkAll = USReceiptTokens.all(for: .dark)
        XCTAssertEqual(darkAll.bgHex, "#2FE39A21")
        XCTAssertEqual(darkAll.bgHoverHex, "#2FE39A38")
        XCTAssertEqual(darkAll.ringHex, "#2FE39A61")
        XCTAssertEqual(darkAll.inkHex, "#2FE39A")

        let lightAll = USReceiptTokens.all(for: .light)
        XCTAssertEqual(lightAll.bgHex, "#076B441C")
        XCTAssertEqual(lightAll.bgHoverHex, "#076B442E")
        XCTAssertEqual(lightAll.ringHex, "#076B4457")
        XCTAssertEqual(lightAll.inkHex, "#076B44")

        let lightLimit = USReceiptTokens.limit(for: .light)
        XCTAssertEqual(lightLimit.bgHex, "#8C50061C")
        XCTAssertEqual(lightLimit.ringHex, "#8C500657")
        XCTAssertEqual(lightLimit.inkHex, "#8C5006")
    }

    func testPromoteRecopiedAdvancesBeyondSameAndFutureCopiedAtWhilePreservingCreatedAt() throws {
        let base = Date(timeIntervalSince1970: 1_730_000_000)
        let now = base.addingTimeInterval(100)
        let future = now.addingTimeInterval(600)

        let pinnedID = UUID()
        let lowID = try XCTUnwrap(UUID(uuidString: "00000000-0000-0000-0000-000000000001"))
        let highID = try XCTUnwrap(UUID(uuidString: "FFFFFFFF-FFFF-FFFF-FFFF-FFFFFFFFFFFF"))

        let pinned = PasteItem(id: pinnedID, text: "Pinned", pinned: true, createdAt: base, updatedAt: base, copiedAt: base)
        let sameTimeHigh = PasteItem(
            id: highID, text: "Top at now", pinned: false,
            createdAt: base, updatedAt: now, copiedAt: now, copiedLogical: 4
        )
        let olderLow = PasteItem(
            id: lowID, text: "Recopied clip", pinned: false,
            createdAt: base.addingTimeInterval(-50), updatedAt: base, copiedAt: now, copiedLogical: 0
        )

        // 1. Same timestamp (even with lower logical & smaller UUID) strictly advances beyond current copiedAt.
        let afterSameTime = PasteItem.promoteRecopied(
            in: [pinned, sameTimeHigh, olderLow],
            itemID: lowID,
            now: now
        )
        XCTAssertEqual(afterSameTime.map(\.id), [pinnedID, lowID, highID])
        let promotedSame = try XCTUnwrap(afterSameTime.first { $0.id == lowID })
        XCTAssertGreaterThan(promotedSame.copiedAt, now)
        XCTAssertEqual(promotedSame.createdAt, olderLow.createdAt)

        // 2. Future timestamp on a sibling clip: recopying an older clip advances past the future copiedAt.
        let futureSibling = PasteItem(
            id: highID, text: "Future sibling", pinned: false,
            createdAt: base, updatedAt: future, copiedAt: future
        )
        let afterFutureSibling = PasteItem.promoteRecopied(
            in: [pinned, futureSibling, olderLow],
            itemID: lowID,
            now: now
        )
        XCTAssertEqual(afterFutureSibling.map(\.id), [pinnedID, lowID, highID])
        let promotedPastFuture = try XCTUnwrap(afterFutureSibling.first { $0.id == lowID })
        XCTAssertGreaterThan(promotedPastFuture.copiedAt, future)
        XCTAssertEqual(promotedPastFuture.createdAt, olderLow.createdAt)

        // 3. Future timestamp on the recopied clip itself: advances strictly forward, never regresses to `now`.
        let futureSelf = PasteItem(
            id: lowID, text: "Future self", pinned: false,
            createdAt: base, updatedAt: future, copiedAt: future
        )
        let afterFutureSelf = PasteItem.promoteRecopied(in: [futureSelf], itemID: lowID, now: now)
        let promotedSelf = try XCTUnwrap(afterFutureSelf.first)
        XCTAssertGreaterThan(promotedSelf.copiedAt, future)
        XCTAssertEqual(promotedSelf.createdAt, base)

        // 4. Repeated recopies at the exact same wall-clock `now` advance monotonically each time.
        let firstPass = PasteItem.promoteRecopied(in: afterFutureSibling, itemID: highID, now: now)
        XCTAssertEqual(firstPass.map(\.id), [pinnedID, highID, lowID])
        let firstHighCopiedAt = try XCTUnwrap(firstPass.first { $0.id == highID }?.copiedAt)
        XCTAssertGreaterThan(firstHighCopiedAt, promotedPastFuture.copiedAt)

        // 5. Normal past timestamps advance directly to `now`.
        let pastA = PasteItem(text: "Past A", createdAt: base, updatedAt: base, copiedAt: base)
        let pastB = PasteItem(text: "Past B", createdAt: base.addingTimeInterval(-10), updatedAt: base, copiedAt: base.addingTimeInterval(-10))
        let afterNormal = PasteItem.promoteRecopied(in: [pastA, pastB], itemID: pastB.id, now: now)
        XCTAssertEqual(afterNormal.map(\.id), [pastB.id, pastA.id])
        XCTAssertEqual(afterNormal.first?.copiedAt, now)
        XCTAssertEqual(afterNormal.first?.createdAt, pastB.createdAt)
        let whileDeleted = PasteItem.promoteRecopied(in: [pastB], itemID: pastB.id, now: now)
        let restored = PasteItem.promoteInList(whileDeleted, promoted: pastA)
        XCTAssertEqual(restored.map(\.id), [pastB.id, pastA.id])
        XCTAssertEqual(restored.last?.copiedAt, base)
        let afterDeletion = PasteItem.promoteRecopied(
            in: [pastB], itemID: pastB.id, pendingUndo: [futureSibling], now: now
        )
        XCTAssertEqual(afterDeletion.map(\.id), [pastB.id])
        let afterUndo = PasteItem.promoteInList(afterDeletion, promoted: futureSibling)
        XCTAssertEqual(afterUndo.map(\.id), [pastB.id, futureSibling.id])
        XCTAssertEqual(afterUndo.last?.copiedAt, future)
    }
}

private final class InMemoryKeychainBackend: KeychainStorageBackend, @unchecked Sendable {
    private let lock = NSLock()
    private var storage: [String: Data] = [:]
    private(set) var lastAccessGroup: String?
    private(set) var lastAccessible: String?

    private func key(for query: [String: Any]) -> String {
        let service = query[kSecAttrService as String] as? String ?? ""
        let account = query[kSecAttrAccount as String] as? String ?? ""
        let group = query[kSecAttrAccessGroup as String] as? String ?? ""
        return "\(group)|\(service)|\(account)"
    }

    func add(_ query: [String: Any]) -> OSStatus {
        lock.lock()
        defer { lock.unlock() }
        let k = key(for: query)
        if storage[k] != nil { return errSecDuplicateItem }
        guard let data = query[kSecValueData as String] as? Data else { return errSecParam }
        lastAccessGroup = query[kSecAttrAccessGroup as String] as? String
        lastAccessible = query[kSecAttrAccessible as String] as? String
        storage[k] = data
        return errSecSuccess
    }

    func update(_ query: [String: Any], attributes: [String: Any]) -> OSStatus {
        lock.lock()
        defer { lock.unlock() }
        let k = key(for: query)
        guard storage[k] != nil, let data = attributes[kSecValueData as String] as? Data else {
            return errSecItemNotFound
        }
        lastAccessGroup = query[kSecAttrAccessGroup as String] as? String
        lastAccessible = attributes[kSecAttrAccessible as String] as? String
        storage[k] = data
        return errSecSuccess
    }

    func copyMatching(_ query: [String: Any]) -> (OSStatus, Data?) {
        lock.lock()
        defer { lock.unlock() }
        let k = key(for: query)
        guard let data = storage[k] else { return (errSecItemNotFound, nil) }
        return (errSecSuccess, data)
    }

    func delete(_ query: [String: Any]) -> OSStatus {
        lock.lock()
        defer { lock.unlock() }
        let k = key(for: query)
        guard storage.removeValue(forKey: k) != nil else { return errSecItemNotFound }
        return errSecSuccess
    }
}
