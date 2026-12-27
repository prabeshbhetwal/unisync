import Foundation

public extension PasteItem {
    /// How long a copied secret may stay on the system clipboard when it has no expiry of its own.
    static let sensitiveClipboardLifetime: TimeInterval = 120

    /// When this clip must leave the system clipboard, or `nil` for ordinary clips.
    func clipboardExpiration(now: Date = Date()) -> Date? {
        if let expiresAt { return expiresAt }
        // shortcut: codes and access tokens are the only secrets a record identifies; use the
        // engine's sensitivity flag here once records carry it.
        let secret = isOtp || resolvedDetectedEntities.contains { $0.kind == .jwt }
        return secret ? now.addingTimeInterval(Self.sensitiveClipboardLifetime) : nil
    }
}
