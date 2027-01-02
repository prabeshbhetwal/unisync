import Foundation

/// The basic search ABI caps the result at 500. The shelf endpoint runs the same
/// native search with an opaque keyset cursor and Space checks on every page.
struct ClipboardHistoryQuery: Equatable, Sendable {
    var text = ""
    var filter: ShelfTypeFilter = .all
    var pinnedOnly = false
    var deviceID: String?

    func arguments(cursor: String?) throws -> String {
        var args = ShelfCodec.queryArgs(
            tab: deviceID ?? "all", query: text, typeFilter: filter, spaceScope: nil,
            pinnedOnly: pinnedOnly, limit: 200, cursor: cursor, includeHits: false
        )
        args["sort_order"] = "pinned_first"
        return String(decoding: try JSONSerialization.data(withJSONObject: args), as: UTF8.self)
    }
}

struct ClipboardHistoryPage: Decodable, Equatable, Sendable {
    let items: [PasteItem]
    let cursor: String?
    let scope: String
    let spaces: Bool
    let workSafe: Bool

    private enum CodingKeys: String, CodingKey {
        case items, cursor = "next_cursor", scope = "effective_space"
        case spaces = "spaces_enabled", workSafe = "work_safe"
    }

    init(from decoder: Decoder) throws {
        let data = try decoder.container(keyedBy: CodingKeys.self)
        // Decode only the fields used by the feed. Rich payloads are fetched live on copy.
        items = try data.decode([NativeRecord].self, forKey: .items).map(\.item)
        cursor = try data.decodeIfPresent(String.self, forKey: .cursor)
        scope = try data.decode(String.self, forKey: .scope)
        spaces = try data.decode(Bool.self, forKey: .spaces)
        workSafe = try data.decode(Bool.self, forKey: .workSafe)
    }

    func appending(to previous: [PasteItem]) -> [PasteItem] {
        var seen = Set(previous.map(\.id))
        return previous + items.filter { seen.insert($0.id).inserted }
    }

    /// Follow the native cursor without changing the feed, its filter or the user's scroll position.
    @MainActor
    func arrival(
        _ id: UUID, isCurrent: () -> Bool, nextPage: (String) async throws -> ClipboardHistoryPage
    ) async throws -> PasteItem? {
        var page = self
        var seen = Set<String>()
        while true {
            try Task.checkCancellation()
            guard isCurrent(), page.scope == scope, page.spaces == spaces, page.workSafe == workSafe else { return nil }
            if let item = page.items.first(where: { $0.id == id }) { return item }
            guard let cursor = page.cursor, seen.insert(cursor).inserted else { return nil }
            page = try await nextPage(cursor)
        }
    }
}
