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

public extension CopiedStackItem {
    /// When text joined from these clips must leave the system clipboard: with the first clip that must.
    static func earliestExpiry(of clipIDs: [String], in items: [CopiedStackItem], now: Date = Date()) -> Date? {
        let wanted = Set(clipIDs.map { CopiedStackCodec.normalizeClipID($0) })
        return items.filter { wanted.contains($0.normalizedClipId) }.compactMap { item -> Date? in
            if let milliseconds = item.expiresAtMs {
                return Date(timeIntervalSince1970: Double(milliseconds) / 1_000)
            }
            if item.isOtp { return now.addingTimeInterval(PasteItem.sensitiveClipboardLifetime) }
            return PasteItem(text: item.previewText).clipboardExpiration(now: now)
        }.min()
    }
}
