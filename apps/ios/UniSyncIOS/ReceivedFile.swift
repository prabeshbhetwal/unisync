import Foundation

enum ReceivedFile {
    // Revalidate at each tap. A receipt may outlive the file or its original directory.
    /// `legacyProfiles` are the places the profile lived before it moved into the App Group. Receipts
    /// written before the move keep those absolute paths, and the file may be in either folder.
    static func resolve(_ path: String, profileDirectory: URL, legacyProfiles: [URL] = []) -> URL? {
        guard path.hasPrefix("/"), !path.utf8.contains(0), !path.split(separator: "/").contains("..") else {
            return nil
        }
        let file = URL(fileURLWithPath: path, isDirectory: false).standardizedFileURL
        let current = receivedFiles(in: profileDirectory)
        let legacy = legacyProfiles.map { receivedFiles(in: $0) }
        // The recorded path is exact. Another file can have the same name in the other folder.
        for root in [current] + legacy {
            if let found = regularFile(file, under: root) { return found }
        }
        guard let old = legacy.first(where: { file.path.hasPrefix($0.path + "/") }),
              !FileManager.default.fileExists(atPath: file.path) else { return nil }
        let relative = String(file.path.dropFirst(old.path.count + 1))
        for root in legacy + [current] {
            if let found = regularFile(root.appending(path: relative, directoryHint: .notDirectory), under: root) {
                return found
            }
        }
        return nil
    }

    // Resolve the trusted profile only. A replaced received-files directory must fail closed.
    private static func receivedFiles(in profile: URL) -> URL {
        profile.resolvingSymlinksInPath().appending(path: "received-files", directoryHint: .isDirectory)
    }

    private static func regularFile(_ file: URL, under root: URL) -> URL? {
        guard file.path.hasPrefix(root.path + "/"),
              file.resolvingSymlinksInPath().path == file.path,
              let attributes = try? FileManager.default.attributesOfItem(atPath: file.path),
              attributes[.type] as? FileAttributeType == .typeRegular,
              attributes[.referenceCount] as? Int == 1,
              FileManager.default.isReadableFile(atPath: file.path) else { return nil }
        return file
    }
}
