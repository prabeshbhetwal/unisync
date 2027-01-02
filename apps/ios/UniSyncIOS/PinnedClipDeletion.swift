import SwiftUI

extension View {
    /// Asks before a pinned clip is deleted. Other clips go straight away, with Undo.
    func deletesPinnedClip(
        _ item: Binding<PasteItem?>, shelfSpaces: ShelfSpacesInfo? = nil, deleted: @escaping () -> Void = {}
    ) -> some View {
        modifier(PinnedClipDeletion(item: item, shelfSpaces: shelfSpaces, deleted: deleted))
    }
}

private struct PinnedClipDeletion: ViewModifier {
    @EnvironmentObject private var store: UniSyncStore
    @Binding var item: PasteItem?
    let shelfSpaces: ShelfSpacesInfo?
    let deleted: () -> Void

    func body(content: Content) -> some View {
        content.alert("Delete this pinned clip?", isPresented: Binding(get: { item != nil }, set: { if !$0 { item = nil } }), presenting: item) { clip in
            Button("Delete", role: .destructive) {
                store.delete(clip, shelfSpaces: shelfSpaces)
                deleted()
            }
            Button("Cancel", role: .cancel) {}
        } message: { _ in
            Text("You can undo this for a short time.")
        }
    }
}
