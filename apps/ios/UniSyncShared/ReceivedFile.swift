import Foundation

enum ReceivedFile {
    /// Returns the file a receipt names, or `nil` when it is gone or cannot be shown to be the same file.
    ///
    /// Checked again at each tap, because a receipt may outlive the file. Only the exact recorded path counts:
    /// a file with the same name in another folder may be a different one. `receivedBy` is when the transfer last
    /// changed. A file created after that took the place of the received one.
    /// `legacyProfiles` are the places the profile lived before it moved into the App Group.
    static func resolve(
        _ path: String, receivedBy: Date?, profileDirectory: URL, legacyProfiles: [URL] = []
    ) -> URL? {
        guard let receivedBy,
              path.hasPrefix("/"), !path.utf8.contains(0), !path.split(separator: "/").contains("..") else {
            return nil
        }
        let file = URL(fileURLWithPath: path, isDirectory: false).standardizedFileURL
        for profile in [profileDirectory] + legacyProfiles {
            if let found = regularFile(file, under: receivedFiles(in: profile), receivedBy: receivedBy) { return found }
        }
        return nil
    }

    // Resolve the trusted profile only. A replaced received-files directory must fail closed.
    private static func receivedFiles(in profile: URL) -> URL {
        profile.resolvingSymlinksInPath().appending(path: "received-files", directoryHint: .isDirectory)
    }

    private static func regularFile(_ file: URL, under root: URL, receivedBy: Date) -> URL? {
        guard file.path.hasPrefix(root.path + "/"),
              file.resolvingSymlinksInPath().path == file.path,
              let attributes = try? FileManager.default.attributesOfItem(atPath: file.path),
              attributes[.type] as? FileAttributeType == .typeRegular,
              attributes[.referenceCount] as? Int == 1,
              // Receipts store whole milliseconds, so allow for the rounding.
              let created = attributes[.creationDate] as? Date, created <= receivedBy.addingTimeInterval(1),
              FileManager.default.isReadableFile(atPath: file.path) else { return nil }
        return file
    }
}
