import Foundation

// From apps/ios: swiftc -swift-version 6 UniSyncIOS/ReceivedFile.swift tests/ReceivedFileTests.swift -o /tmp/received-file-tests && /tmp/received-file-tests
@main
enum ReceivedFileTests {
    static func main() throws {
        let manager = FileManager.default
        let profile = manager.temporaryDirectory.appending(path: UUID().uuidString)
        let root = profile.appending(path: "received-files")
        let nested = root.appending(path: "folder")
        try manager.createDirectory(at: nested, withIntermediateDirectories: true)
        defer { try? manager.removeItem(at: profile) }

        func resolve(_ path: String) -> URL? {
            ReceivedFile.resolve(path, profileDirectory: profile)
        }

        let file = nested.appending(path: "sample #2.txt")
        let bytes = Data("synthetic".utf8)
        try bytes.write(to: file)
        let accepted = resolve(file.path)
        precondition(accepted?.lastPathComponent == file.lastPathComponent)
        precondition(accepted.flatMap { try? Data(contentsOf: $0) } == bytes)
        precondition(resolve(nested.path) == nil)
        precondition(resolve("folder/sample #2.txt") == nil)
        precondition(resolve(file.path + "\0.txt") == nil)
        precondition(resolve(nested.path + "/../folder/sample #2.txt") == nil)

        let sibling = profile.appending(path: "received-files-other")
        try manager.createDirectory(at: sibling, withIntermediateDirectories: false)
        let outside = sibling.appending(path: "outside.txt")
        try bytes.write(to: outside)
        precondition(resolve(outside.path) == nil)
        try manager.removeItem(at: file)
        precondition(resolve(file.path) == nil)
        try manager.createSymbolicLink(at: file, withDestinationURL: outside)
        precondition(resolve(file.path) == nil)
        try manager.createSymbolicLink(at: root.appending(path: "escape"), withDestinationURL: sibling)
        precondition(resolve(root.path + "/escape/outside.txt") == nil)
        let link = root.appending(path: "hardlink")
        try manager.linkItem(at: outside, to: link)
        precondition(resolve(link.path) == nil)
        try manager.removeItem(at: root)
        try manager.createSymbolicLink(at: root, withDestinationURL: sibling)
        precondition(resolve(root.path + "/outside.txt") == nil)

        try checkMovedProfile()
        print("Received file checks passed")
    }

    /// Receipts from before the profile moved name the old folder.
    private static func checkMovedProfile() throws {
        let manager = FileManager.default
        let base = manager.temporaryDirectory.appending(path: UUID().uuidString)
        defer { try? manager.removeItem(at: base) }
        let shared = base.appending(path: "shared"), old = base.appending(path: "old")
        let gone = base.appending(path: "previous-container")
        for profile in [shared, old] {
            try manager.createDirectory(at: profile.appending(path: "received-files"), withIntermediateDirectories: true)
        }
        func write(_ name: String, in profile: URL) throws {
            try Data(profile.lastPathComponent.utf8).write(to: profile.appending(path: "received-files/\(name)"))
        }
        func contents(_ name: String, recordedIn profile: URL) -> String? {
            ReceivedFile.resolve(
                profile.appending(path: "received-files/\(name)").path, profileDirectory: shared, legacyProfiles: [old, gone]
            ).flatMap { try? String(contentsOf: $0, encoding: .utf8) }
        }
        try write("copied.txt", in: shared)
        precondition(contents("copied.txt", recordedIn: old) == "shared")
        try write("late.txt", in: old)
        precondition(contents("late.txt", recordedIn: old) == "old")
        precondition(contents("late.txt", recordedIn: gone) == "old")
        // A new file with the same name must not stand in for the recorded one.
        try write("late.txt", in: shared)
        precondition(contents("late.txt", recordedIn: old) == "old")
        precondition(contents("late.txt", recordedIn: shared) == "shared")
        try Data("database".utf8).write(to: old.appending(path: "unisync.db"))
        precondition(ReceivedFile.resolve(old.appending(path: "unisync.db").path, profileDirectory: shared, legacyProfiles: [old]) == nil)
        precondition(contents("missing.txt", recordedIn: old) == nil)
    }
}
