import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

@MainActor final class UniSyncStore: ObservableObject {
    @Published var items: [PasteItem] = []
    @Published var circle = CircleStatus()
    @Published var query = ""
    @Published var filter: FeedFilter = .all
    @Published var selected: [UUID] = []
    @Published var pendingDeletes: [PendingDeleteToast] = []
    @Published var arrival: ArrivalToast?
    @Published var message: String?
    @Published var autoCapture = false
    private var deleteTasks: [UUID: Task<Void, Never>] = [:]
    let bridge = UniSyncIOSBridge.shared
    var filtered: [PasteItem] {
        items.filter { filter.matches($0) && (query.isEmpty || $0.text.localizedCaseInsensitiveContains(query) || $0.tags.contains { $0.localizedCaseInsensitiveContains(query) }) }
    }
    func capture() {
        #if canImport(UIKit)
        guard let text = UIPasteboard.general.string, !text.isEmpty else { message = "No text on the clipboard."; return }
        let type: PasteContentType = URL(string: text)?.scheme.map { ["http", "https"].contains($0.lowercased()) } == true ? .url : .plainText
        items.insert(PasteItem(type: type, text: text), at: 0)
        #else
        message = "Clipboard access is unavailable."
        #endif
    }
    func copy(_ item: PasteItem) {
        #if canImport(UIKit)
        UIPasteboard.general.string = item.text
        #endif
    }
    func copySelected() {
        let copies = selected.compactMap { id in items.first { $0.id == id } }
        selected = []
        Task { for (index, item) in copies.enumerated() { if index > 0 { try? await Task.sleep(for: .seconds(1)) }; copy(item) } }
    }
    func togglePin(_ item: PasteItem) { if let index = items.firstIndex(where: { $0.id == item.id }) { items[index].pinned.toggle() } }
    func update(_ item: PasteItem) { if let index = items.firstIndex(where: { $0.id == item.id }) { items[index] = item } }
    func delete(_ item: PasteItem) {
        guard let index = items.firstIndex(where: { $0.id == item.id }) else { return }
        items.remove(at: index)
        selected.removeAll { $0 == item.id }
        pendingDeletes.append(PendingDeleteToast(item: item, index: index, expiresAt: Date().addingTimeInterval(60)))
        deleteTasks[item.id] = Task { [weak self] in
            try? await Task.sleep(for: .seconds(60))
            guard !Task.isCancelled, let self else { return }
            self.pendingDeletes.removeAll { $0.item.id == item.id }
            self.deleteTasks[item.id] = nil
        }
    }
    func undo(_ deletion: PendingDeleteToast) {
        guard deletion.expiresAt > Date(), let index = pendingDeletes.firstIndex(where: { $0.item.id == deletion.item.id }) else { return }
        deleteTasks[deletion.item.id]?.cancel(); deleteTasks[deletion.item.id] = nil
        pendingDeletes.remove(at: index)
        items.insert(deletion.item, at: min(deletion.index, items.count))
    }
    func toggleSelection(_ id: UUID) { if selected.contains(id) { selected.removeAll { $0 == id } } else { selected.append(id) } }
}
