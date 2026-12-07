import SwiftUI

// The host must load item providers, save through the shared engine, and complete its extension request.
struct ShareSheetView: View {
    let incoming: PasteItem
    let onSave: (PasteItem) -> Void
    @State private var item: PasteItem
    @State private var tag = ""
    init(incoming: PasteItem, onSave: @escaping (PasteItem) -> Void) { self.incoming = incoming; self.onSave = onSave; _item = State(initialValue: incoming) }
    var body: some View {
        NavigationStack { Form {
            Section("Send to your Circle") { ContentTypeBadge(type: item.type); Text(item.text).lineLimit(8) }
            Section("Tags") {
                ForEach(item.tags, id: \.self) { value in Button(value + "  ×") { item.tags.removeAll { $0 == value } } }
                HStack { TextField("Add tag", text: $tag); Button("Add") { let value = tag.trimmingCharacters(in: .whitespacesAndNewlines); if !value.isEmpty && !item.tags.contains(value) { item.tags.append(value) }; tag = "" } }
            }
            Button("Save & Sync to Circle") { onSave(item) }.buttonStyle(.borderedProminent)
        }.navigationTitle("UniSync") }
    }
}
