import Foundation

/// Says which clips an export or restore left out. Engines without this report leave the fields out.
enum BackupReport {
    enum Operation { case export, restore }

    static func leftOut(_ result: [String: Any], during operation: Operation) -> String? {
        let reasons = (result["skipped"] as? [[String: Any]] ?? []).map { $0["reason"] as? String }
        let count = max(result["skippedCount"] as? Int ?? 0, reasons.count)
        guard count > 0 else { return nil }

        let known: [(reason: String, text: String)] = [
            ("attachmentUnavailable", operation == .export
                ? "attachment not available on this device" : "attachment missing from the backup"),
            ("sizeLimit", "too large for the backup"),
            ("storageLimit", "not enough UniSync storage")
        ]
        var remaining = count
        var parts = known.compactMap { entry -> String? in
            let matching = reasons.filter { $0 == entry.reason }.count
            remaining -= matching
            return matching > 0 ? "\(entry.text) (\(matching))" : nil
        }
        if remaining > 0 { parts.append("unknown reason (\(remaining))") }
        return "\(count) \(count == 1 ? "clip was" : "clips were") left out: \(parts.joined(separator: ", "))."
    }

    /// Backups don’t record which space a clip came from, so a restore always goes to Personal.
    static let restoreDestination = "Every clip goes into Personal, including clips that were in Work."

    static func restored(_ imported: Int, leftOut: String?) -> String {
        let outcome = switch imported {
        case 0: leftOut == nil ? "No clips needed to be added or updated." : "No clips were added or updated."
        case 1: "Restored 1 clip to Personal."
        default: "Restored \(imported) clips to Personal."
        }
        return [outcome, leftOut].compactMap(\.self).joined(separator: " ")
    }
}
