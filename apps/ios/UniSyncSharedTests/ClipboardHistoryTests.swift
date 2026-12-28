import Foundation
import XCTest

final class ClipboardHistoryTests: XCTestCase {
    func testFeedPassesSearchLensPeerAndOpaqueCursorToNativeHistory() throws {
        let peer = String(repeating: "a", count: 32)
        let request = ClipboardHistoryQuery(text: "two words", filter: .link, deviceID: peer)
        let args = try JSONSerialization.jsonObject(with: Data(request.arguments(cursor: "scan.page2").utf8)) as? [String: Any]
        XCTAssertEqual(args?["query"] as? String, "two words")
        XCTAssertEqual(args?["tab"] as? String, peer)
        XCTAssertEqual(args?["type_filter"] as? String, "link")
        XCTAssertNil(args?["smart_lens"])
        XCTAssertEqual(args?["cursor"] as? String, "scan.page2")
        XCTAssertEqual(args?["sort_order"] as? String, "pinned_first")
        XCTAssertEqual(args?["include_team_inbox"] as? Bool, false)

        let pinned = try ClipboardHistoryQuery(pinnedOnly: true).arguments(cursor: nil)
        let first = try JSONSerialization.jsonObject(with: Data(pinned.utf8)) as? [String: Any]
        XCTAssertEqual(first?["pinned_only"] as? Bool, true)
        XCTAssertNil(first?["cursor"])
        XCTAssertNil(first?["smart_lens"])
    }

    func testPagesRetainNativeMatchesBeyond500AndDeduplicateOverlaps() throws {
        let ids = (0..<598).map { _ in UUID() }
        var rows: [PasteItem] = []
        for index in 0..<3 {
            let records: [[String: Any]] = ids.dropFirst(index * 199).prefix(200).map { id in
                [
                    "id": id.uuidString, "created_ms": 1000, "origin_device_name": "Synthetic",
                    "primary_type": "Text", "preview_text": "Other preview", "tags": ["two words"],
                    "is_code_snippet": false, "is_pinned": false, "total_size_bytes": 10, "blob_cached": true
                ]
            }
            let page = try ShelfCodec.decode(ClipboardHistoryPage.self, from: [
                "items": records, "effective_space": "work", "spaces_enabled": true, "work_safe": true,
                "next_cursor": index == 2 ? NSNull() : "page-\(index + 1)" as Any
            ])
            XCTAssertEqual(page.cursor, index == 2 ? nil : "page-\(index + 1)")
            rows = page.appending(to: rows)
        }
        XCTAssertEqual(rows.map(\.id), ids)
    }

    func testMarkupOnlyAccompaniesOriginalNonSensitiveCopy() throws {
        func response(_ html: String, sensitive: Bool = false) throws -> ShelfClipCopyResponse {
            try ShelfCodec.decode(ShelfClipCopyResponse.self, from: [
                "copied": true, "mode": "default", "text": "Sample", "html": html, "sensitive": sensitive
            ])
        }
        let html = "<b>Sample</b>"
        let rich = try response(html)
        XCTAssertEqual(rich.clipboardHTML(for: .default, isOtp: false), html)
        for mode in ShelfCopyMode.allCases where mode != .default {
            XCTAssertNil(rich.clipboardHTML(for: mode, isOtp: false))
        }
        XCTAssertNil(rich.clipboardHTML(for: .default, isOtp: true))
        XCTAssertNil(try response(html, sensitive: true).clipboardHTML(for: .default, isOtp: false))
        XCTAssertNil(try response("  ").clipboardHTML(for: .default, isOtp: false))
    }

    @MainActor
    func testRejectedAsyncWriteNeverBurnsCode() async {
        let clip = ShelfClip(id: UUID().uuidString, originDeviceId: "fixture", originDeviceName: "Fixture",
                             createdMs: 1, previewText: "000000", otpInfo: OtpInfo(code: "000000"))
        var calls: [String] = []
        let controller = QuickShelfController { operation, _ in
            calls.append(operation)
            return ["copied": true, "item_id": clip.id, "text": "000000", "sensitive": true]
        }
        let copied = await controller.copyToClipboard(clip, mode: .default, burnOtp: true) { _ in
            await Task.yield()
            return false
        }
        XCTAssertFalse(copied)
        XCTAssertEqual(calls, ["shelf.clip.copy"])
    }

    @MainActor
    func testSingleAndBatchDeletePassDeviceScope() async {
        var scopes: [Bool] = []
        let controller = QuickShelfController { operation, args in
            guard operation == "shelf.clip.action" else { return [:] }
            XCTAssertEqual(args["action"] as? String, "delete")
            if let local = args["local_only"] as? Bool { scopes.append(local) }
            return ["ok": true, "item_ids": args["item_ids"] ?? []]
        }
        let ids = [UUID().uuidString, UUID().uuidString]
        await controller.performClipAction(.delete, itemIds: [ids[0]], localOnly: true)
        await controller.performClipAction(.delete, itemIds: ids, localOnly: true)
        await controller.performClipAction(.delete, itemIds: ids, localOnly: false)
        XCTAssertEqual(scopes, [true, true, false])
    }

    func testPurgingMaterializedCopiesLeavesOtherDirectoriesAndSymlinkTargetsAlone() throws {
        let manager = FileManager.default
        let sandbox = manager.temporaryDirectory.appending(path: UUID().uuidString)
        defer { try? manager.removeItem(at: sandbox) }
        let cache = ClipboardMaterializationCache(cacheDirectory: sandbox)
        let id = UUID()
        let one = cache.directory(for: id)
        let other = cache.directory(for: UUID())
        let root = one.deletingLastPathComponent()
        let unrelated = root.appending(path: "other")
        let imports = sandbox.appending(path: "clipboard-imports")
        for directory in [one, other, unrelated, imports] {
            try manager.createDirectory(at: directory, withIntermediateDirectories: true)
        }
        try manager.createSymbolicLink(at: cache.directory(for: UUID()), withDestinationURL: imports)
        try cache.purge([id])
        XCTAssertFalse(manager.fileExists(atPath: one.path))
        XCTAssertTrue(manager.fileExists(atPath: other.path))
        try cache.purge(nil)
        XCTAssertFalse(manager.fileExists(atPath: other.path))
        XCTAssertTrue(manager.fileExists(atPath: unrelated.path))
        XCTAssertTrue(manager.fileExists(atPath: imports.path))
        try manager.removeItem(at: root)
        try manager.createSymbolicLink(at: root, withDestinationURL: imports)
        XCTAssertThrowsError(try cache.purge(nil))
    }
}
