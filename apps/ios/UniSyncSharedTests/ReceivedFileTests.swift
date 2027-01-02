import Foundation
import XCTest

final class ReceivedFileTests: XCTestCase {
    private let manager = FileManager.default
    private var base: URL!

    override func setUpWithError() throws {
        base = manager.temporaryDirectory.resolvingSymlinksInPath().appending(path: UUID().uuidString)
        try manager.createDirectory(at: base, withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws {
        try manager.removeItem(at: base)
    }

    private func makeProfile(_ name: String) throws -> URL {
        let profile = base.appending(path: name)
        try manager.createDirectory(at: profile.appending(path: "received-files"), withIntermediateDirectories: true)
        return profile
    }

    func testIncomingCardsKeepSenderTextAndNativeNoticesVerbatim() {
        func cardNote(_ status: String, _ note: String?, direction: String = "incoming") -> String? {
            NativeFileTransfer(
                transfer_id: "t", direction: direction, peer_device_id: "mac", peer_device_name: "Mac",
                total_files: 1, completed_files: 0, total_bytes: 1, transferred_bytes: 0,
                bytes_per_sec: 0, status: status, note: note
            ).incomingNote
        }

        let multiline = "  First line\nSecond line\nRenamed paths include: draft.txt\nCreated separate folders: Docs  "
        for status in ["offered", "completed"] {
            XCTAssertEqual(cardNote(status, "For review"), "For review")
            XCTAssertEqual(cardNote(status, multiline), multiline)
            XCTAssertNil(cardNote(status, nil))
            XCTAssertNil(cardNote(status, " \n "))
            XCTAssertNil(cardNote(status, "\u{0}\u{1B}\u{200B}\u{202E}"))
            XCTAssertEqual(cardNote(status, "A\u{0}\u{1B}\u{200B}\u{202E}B\r\n👩‍💻"), "AB\n👩‍💻")
            XCTAssertNil(cardNote(status, "Outgoing", direction: "outgoing"))
        }
    }

    func testNoteKeepsFlagTagsAndArabicMarksButSkipsInvisibleSenderBeforeNotice() {
        func parts(_ note: String) -> [String] {
            NativeFileTransfer(
                transfer_id: "t", direction: "incoming", peer_device_id: "mac", peer_device_name: "Mac",
                total_files: 1, completed_files: 0, total_bytes: 1, transferred_bytes: 0,
                bytes_per_sec: 0, status: "offered", note: note
            ).incomingNoteParts
        }
        for code in ["gbeng", "gbsct", "gbwls"] {
            let tags = code.unicodeScalars.map { String(Unicode.Scalar(0xE0000 + $0.value)!) }.joined()
            let flag = "\u{1F3F4}" + tags + "\u{E007F}"
            XCTAssertEqual(parts(flag), [flag])
        }
        XCTAssertEqual(parts("\u{06DD}١\u{202E}"), ["\u{06DD}١"])
        let notice = "Renamed paths include: draft.txt"
        for invisible in ["\u{200D}", "\u{3164}"] {
            XCTAssertEqual(parts(invisible), [])
            XCTAssertEqual(parts(invisible + "\n" + notice), [notice])
        }
    }

    func testOnlyRegularFilesInsideTheReceivedFolderOpen() throws {
        let profile = try makeProfile("profile")
        let root = profile.appending(path: "received-files")
        let nested = root.appending(path: "folder")
        try manager.createDirectory(at: nested, withIntermediateDirectories: true)
        func resolve(_ path: String) -> URL? {
            ReceivedFile.resolve(path, receivedBy: Date(), profileDirectory: profile)
        }

        let file = nested.appending(path: "sample #2.txt")
        let bytes = Data("synthetic".utf8)
        try bytes.write(to: file)
        XCTAssertEqual(try resolve(file.path).map { try Data(contentsOf: $0) }, bytes)
        XCTAssertNil(resolve(nested.path))
        XCTAssertNil(resolve("folder/sample #2.txt"))
        XCTAssertNil(resolve(file.path + "\0.txt"))
        XCTAssertNil(resolve(nested.path + "/../folder/sample #2.txt"))

        let sibling = profile.appending(path: "received-files-other")
        try manager.createDirectory(at: sibling, withIntermediateDirectories: false)
        let outside = sibling.appending(path: "outside.txt")
        try bytes.write(to: outside)
        XCTAssertNil(resolve(outside.path))
        try manager.removeItem(at: file)
        XCTAssertNil(resolve(file.path))
        try manager.createSymbolicLink(at: file, withDestinationURL: outside)
        XCTAssertNil(resolve(file.path))
        try manager.createSymbolicLink(at: root.appending(path: "escape"), withDestinationURL: sibling)
        XCTAssertNil(resolve(root.path + "/escape/outside.txt"))
        let link = root.appending(path: "hardlink")
        try manager.linkItem(at: outside, to: link)
        XCTAssertNil(resolve(link.path))
        try manager.removeItem(at: root)
        try manager.createSymbolicLink(at: root, withDestinationURL: sibling)
        XCTAssertNil(resolve(root.path + "/outside.txt"))
    }

    /// Receipts from before the profile moved name the old folder.
    func testAFileWithTheSameNameNeverStandsInForTheReceivedOne() throws {
        let shared = try makeProfile("shared"), old = try makeProfile("old"), gone = base.appending(path: "gone")
        func write(_ name: String, in profile: URL) throws {
            try Data(profile.lastPathComponent.utf8).write(to: profile.appending(path: "received-files/\(name)"))
        }
        func contents(_ name: String, recordedIn profile: URL, receivedBy: Date? = Date()) throws -> String? {
            try ReceivedFile.resolve(
                profile.appending(path: "received-files/\(name)").path, receivedBy: receivedBy,
                profileDirectory: shared, legacyProfiles: [old, gone]
            ).map { try String(contentsOf: $0, encoding: .utf8) }
        }
        try write("report.txt", in: old)
        XCTAssertEqual(try contents("report.txt", recordedIn: old), "old")
        XCTAssertNil(try contents("report.txt", recordedIn: shared))
        XCTAssertNil(try contents("report.txt", recordedIn: gone))
        try write("report.txt", in: shared)
        XCTAssertEqual(try contents("report.txt", recordedIn: old), "old")
        try manager.removeItem(at: old.appending(path: "received-files/report.txt"))
        XCTAssertNil(try contents("report.txt", recordedIn: old))

        // The file at the recorded path is newer than the receipt, or the receipt has no date.
        XCTAssertNil(try contents("report.txt", recordedIn: shared, receivedBy: Date(timeIntervalSinceNow: -60)))
        XCTAssertNil(try contents("report.txt", recordedIn: shared, receivedBy: nil))

        try Data("database".utf8).write(to: old.appending(path: "unisync.db"))
        XCTAssertNil(ReceivedFile.resolve(
            old.appending(path: "unisync.db").path, receivedBy: Date(), profileDirectory: shared, legacyProfiles: [old]))
    }
}
