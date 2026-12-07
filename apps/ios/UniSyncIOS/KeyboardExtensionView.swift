import SwiftUI

// Host in UIInputViewController; the host supplies data and textDocumentProxy callbacks.
struct KeyboardExtensionView: View {
    let items: [PasteItem]
    let hasFullAccess: Bool
    let onInsertText: (String) -> Void
    let onNextKeyboard: () -> Void
    let onPasteClipboard: () -> Void
    @State private var pinnedOnly = false
    var body: some View {
        VStack(spacing: 8) {
            HStack {
                Button(action: onNextKeyboard) { Image(systemName: "globe").frame(width: 44, height: 44) }.accessibilityLabel("Next keyboard")
                UniSyncLogoMark().frame(width: 26)
                Picker("Items", selection: $pinnedOnly) { Text("Recent").tag(false); Text("Pinned").tag(true) }.pickerStyle(.segmented)
                Button("Paste from Clipboard", action: onPasteClipboard)
            }
            if !hasFullAccess { Text("Allow Full Access in keyboard settings to use shared clipboard history.").font(.footnote) }
            else { ScrollView { LazyVGrid(columns: [GridItem(.flexible()), GridItem(.flexible())]) { ForEach(items.filter { !pinnedOnly || $0.pinned }) { item in Button { onInsertText(item.text) } label: { VStack(alignment: .leading) { ContentTypeBadge(type: item.type); Text(item.text).lineLimit(2) }.frame(maxWidth: .infinity, minHeight: 60, alignment: .leading).padding(6).background(.regularMaterial, in: RoundedRectangle(cornerRadius: 12)) }.buttonStyle(.plain) } } } }
        }.padding(8)
    }
}
