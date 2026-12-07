import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

struct PasteDetailSheet: View {
    @EnvironmentObject private var store: UniSyncStore
    @Environment(\.dismiss) private var dismiss
    @State private var item: PasteItem
    @State private var tag = ""
    init(item: PasteItem) { _item = State(initialValue: item) }
    var body: some View {
        NavigationStack { Form {
            Section("Preview") {
                ContentTypeBadge(type: item.type)
                if item.type == .color, let color = ParsedColor(item.text) {
                    RoundedRectangle(cornerRadius: 12).fill(color.color).frame(height: 96)
                    ForEach([color.hex, color.rgb, color.hsl], id: \.self) { value in Button(value) { copy(value) }.font(.system(.body, design: .monospaced)) }
                }
                TextEditor(text: $item.text).disabled(store.nativeMode).frame(minHeight: 160).font(item.type == .code ? .system(.body, design: .monospaced) : .body)
            }
            if !store.nativeMode { Section("Tags") {
                ForEach(item.tags, id: \.self) { existing in HStack { Text(existing); Spacer(); Button("Remove", systemImage: "xmark.circle") { item.tags.removeAll { $0 == existing } }.labelStyle(.iconOnly) } }
                HStack { TextField("Add tag", text: $tag); Button("Add") { let clean = tag.trimmingCharacters(in: .whitespacesAndNewlines); if !clean.isEmpty && !item.tags.contains(clean) { item.tags.append(clean) }; tag = "" } }
            }
            }
            Section { Button(store.nativeMode ? "Copy Preview" : "Copy") { store.copy(item) }; ShareLink(item: item.text); if !store.nativeMode { Button(item.pinned ? "Unpin" : "Pin") { item.pinned.toggle() }; Button("Delete", role: .destructive) { store.delete(item); dismiss() } } }
        }.navigationTitle("Clipboard item").navigationBarTitleDisplayMode(.inline).toolbar { ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } }; ToolbarItem(placement: .confirmationAction) { Button(store.nativeMode ? "Done" : "Save") { if !store.nativeMode { store.update(item) }; dismiss() } } } }
    }
    private func copy(_ value: String) {
        #if canImport(UIKit)
        UIPasteboard.general.string = value
        #endif
    }
}
