import SwiftUI

/// The open clip and what the person has changed in it. The feed owns it, so the edits survive when the pane
/// beside the list becomes a sheet and back.
@MainActor
final class ClipDraft: ObservableObject, Identifiable {
    nonisolated let id: UUID
    @Published var item: PasteItem
    @Published var tag = ""
    /// The whole stored text, once it has been read. Rows only hold a preview.
    @Published var fullText: String?

    init(_ item: PasteItem) {
        id = item.id
        self.item = item
    }

    var typedTag: String { tag.trimmingCharacters(in: .whitespacesAndNewlines) }

    func canEditText(nativeMode: Bool) -> Bool {
        item.type != .file && item.type != .image && (!nativeMode || fullText != nil)
    }

    func hasUnsavedChanges(from stored: PasteItem, nativeMode: Bool) -> Bool {
        (canEditText(nativeMode: nativeMode) && item.text != fullText ?? stored.text)
            || item.tags != stored.tags || !typedTag.isEmpty
    }
}

extension View {
    func confirmsDiscard(isPresented: Binding<Bool>, discard: @escaping () -> Void) -> some View {
        confirmationDialog("Discard changes?", isPresented: isPresented, titleVisibility: .visible) {
            Button("Discard changes", role: .destructive, action: discard)
            Button("Keep editing", role: .cancel) {}
        }
    }
}
