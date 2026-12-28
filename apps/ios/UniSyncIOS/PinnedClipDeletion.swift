import SwiftUI

extension View {
    /// Asks before a pinned clip is deleted. Other clips go straight away, with Undo.
    func deletesPinnedClip(_ item: Binding<PasteItem?>, deleted: @escaping () -> Void = {}) -> some View {
        modifier(PinnedClipDeletion(item: item, deleted: deleted))
    }
}

private struct PinnedClipDeletion: ViewModifier {
    @EnvironmentObject private var store: UniSyncStore
    @Binding var item: PasteItem?
    let deleted: () -> Void

    func body(content: Content) -> some View {
        content.alert("Delete this pinned clip?", isPresented: Binding(get: { item != nil }, set: { if !$0 { item = nil } }), presenting: item) { clip in
            Button("Delete", role: .destructive) {
                store.delete(clip)
                deleted()
            }
            Button("Cancel", role: .cancel) {}
        } message: { _ in
            Text("You can undo this for a short time.")
        }
    }
}
