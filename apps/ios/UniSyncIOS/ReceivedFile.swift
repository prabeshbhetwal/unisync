import Foundation

enum ReceivedFile {
    // Revalidate at each tap. A receipt may outlive the file or its original directory.
    static func resolve(_ path: String, profileDirectory: URL) -> URL? {
        guard path.hasPrefix("/"), !path.utf8.contains(0), !path.split(separator: "/").contains("..") else {
            return nil
        }
        // Resolve the trusted profile only. A replaced received-files directory must fail closed.
        let root = profileDirectory.resolvingSymlinksInPath().appending(path: "received-files", directoryHint: .isDirectory)
        let file = URL(fileURLWithPath: path, isDirectory: false).standardizedFileURL
        guard file.path.hasPrefix(root.path + "/"),
              file.resolvingSymlinksInPath().path == file.path,
              let attributes = try? FileManager.default.attributesOfItem(atPath: file.path),
              attributes[.type] as? FileAttributeType == .typeRegular,
              attributes[.referenceCount] as? Int == 1,
              FileManager.default.isReadableFile(atPath: file.path) else { return nil }
        return file
    }
}
