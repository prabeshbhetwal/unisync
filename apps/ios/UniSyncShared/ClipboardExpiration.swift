import Foundation

public extension PasteItem {
    /// How long a copied secret may stay on the system clipboard when it has no expiry of its own.
    static let sensitiveClipboardLifetime: TimeInterval = 120

    /// When this clip must leave the system clipboard, or `nil` for ordinary clips.
    /// `text` can be a shortened preview, which hides a long access token, so pass the whole text of a text clip.
    func clipboardExpiration(fullText: String?, now: Date = Date()) -> Date? {
        if let expiresAt { return expiresAt }
        // shortcut: codes and access tokens are the only secrets a record identifies; use the
        // engine's sensitivity flag here once records carry it.
        let entities = resolvedDetectedEntities + (fullText.map { PasteItem(text: $0).resolvedDetectedEntities } ?? [])
        let secret = isOtp || entities.contains { $0.kind == .jwt }
        return secret ? now.addingTimeInterval(Self.sensitiveClipboardLifetime) : nil
    }
}

public extension PasteItem {
    /// Copied text that contains a code is ordinary history. Only its code badge expires, so burning
    /// marks the code as used and keeps the clip.
    var burningKeepsClip: Bool { isOtp && expiresAtMs == nil }
}

public extension ShelfClip {
    var burningKeepsClip: Bool { isOtp && expiresAtMs == nil }
}

public extension CopiedStackItem {
    /// When text joined from these clips must leave the system clipboard: with the first clip that must.
    /// `fullText` reads the whole clip, because a stack item holds only a preview.
    @MainActor
    static func earliestExpiry(
        of clipIDs: [String], in items: [CopiedStackItem], now: Date = Date(),
        fullText: @MainActor (UUID) async throws -> String
    ) async throws -> Date? {
        var earliest: Date?
        for id in Set(clipIDs.map({ CopiedStackCodec.normalizeClipID($0) })) {
            let expiry: Date?
            let matches = items.filter { $0.normalizedClipId == id }
            if let milliseconds = matches.compactMap(\.expiresAtMs).min() {
                expiry = Date(timeIntervalSince1970: Double(milliseconds) / 1_000)
            } else if matches.isEmpty || matches.contains(where: \.isOtp) {
                // Nothing is known about a clip that is not in the stack, so treat it as a secret.
                expiry = now.addingTimeInterval(PasteItem.sensitiveClipboardLifetime)
            } else {
                guard let uuid = UUID(uuidString: id) else {
                    throw CopiedStackError.invalidResponse("The joined clips are unavailable.")
                }
                let text = try await fullText(uuid)
                expiry = PasteItem(text: text).clipboardExpiration(fullText: text, now: now)
            }
            earliest = [earliest, expiry].compactMap { $0 }.min()
        }
        return earliest
    }
}
