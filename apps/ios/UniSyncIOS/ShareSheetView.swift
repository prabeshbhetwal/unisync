import SwiftUI

/// Lightweight host-ready SwiftUI sheet used for previews and in-app share confirmation.
/// The standalone Share Extension target (`UniSyncShareExtension`) hosts `ShareViewController`
/// and stages attachments through `SharedImportQueue` inside `group.org.unisync.shared`.
struct ShareSheetView: View {
    let incoming: PasteItem
    let onSave: (PasteItem) -> Void
    @State private var item: PasteItem
    @State private var tag = ""

    init(incoming: PasteItem, onSave: @escaping (PasteItem) -> Void) {
        self.incoming = incoming
        self.onSave = onSave
        _item = State(initialValue: incoming)
    }

    var body: some View {
        NavigationStack {
            Form {
                Section("Send to your Circle") {
                    ContentTypeBadge(type: item.type)
                    Text(item.text).lineLimit(8)
                }
                Section("Tags") {
                    ForEach(item.tags, id: \.self) { value in
                        Button(value + "  ×") { item.tags.removeAll { $0 == value } }
                            .frame(minHeight: 44)
                    }
                    HStack {
                        TextField("Add tag", text: $tag)
                        Button("Add") {
                            let value = tag.trimmingCharacters(in: .whitespacesAndNewlines)
                            if !value.isEmpty && !item.tags.contains(value) { item.tags.append(value) }
                            tag = ""
                        }
                        .frame(minHeight: 44)
                    }
                }
                Button("Share to UniSync") { onSave(item) }
                    .buttonStyle(.borderedProminent)
                    .frame(minHeight: 44)
            }
            .navigationTitle("UniSync")
        }
    }
}
