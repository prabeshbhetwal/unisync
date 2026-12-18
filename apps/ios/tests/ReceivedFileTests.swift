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
        print("Received file checks passed")
    }
}
