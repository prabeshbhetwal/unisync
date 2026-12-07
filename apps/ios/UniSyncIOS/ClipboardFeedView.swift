import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

struct ClipboardFeedView: View {
    @EnvironmentObject private var store: UniSyncStore
    @State private var detail: PasteItem?
    @State private var selecting = false
    var body: some View {
        NavigationStack {
            List {
                ScrollView(.horizontal, showsIndicators: false) { HStack { ForEach(FeedFilter.allCases) { filter in Button(filter.rawValue) { store.filter = filter }.buttonStyle(.bordered).tint(store.filter == filter ? nil : .secondary) } } }.listRowSeparator(.hidden)
                if store.nativeMode { Text("Native records show previews; full-content retrieval and editing are not yet available.").font(.footnote).foregroundStyle(.secondary) }
                if store.filtered.isEmpty { ContentUnavailableView("No clipboard items", systemImage: "doc.on.clipboard", description: Text("Use Capture Now to add text from your clipboard.")) }
                ForEach(store.filtered) { item in
                    Button { if selecting { store.toggleSelection(item.id) } else { detail = item } } label: { PasteCard(item: item, selection: store.selected.firstIndex(of: item.id).map { $0 + 1 }) }
                        .buttonStyle(.plain)
                        .swipeActions(edge: .leading) { if !store.nativeMode { Button(item.pinned ? "Unpin" : "Pin", systemImage: "pin") { store.togglePin(item) }.tint(.orange) } }
                        .swipeActions { if !store.nativeMode { Button("Delete", systemImage: "trash", role: .destructive) { store.delete(item) } } }
                        .contextMenu {
                            Button(store.nativeMode ? "Copy Preview" : "Copy", systemImage: "doc.on.doc") { store.copy(item) }
                            Button("Copy Plain Text", systemImage: "text.alignleft") { store.copy(item) }
                            ShareLink(item: item.text)
                            if !store.nativeMode {
                                Button(item.pinned ? "Unpin" : "Pin", systemImage: "pin") { store.togglePin(item) }
                                Button("Delete", systemImage: "trash", role: .destructive) { store.delete(item) }
                            }
                        }
                }
            }.listStyle(.plain).navigationTitle("Clipboard").searchable(text: $store.query)
            .toolbar {
                ToolbarItem(placement: .topBarLeading) { Button(selecting ? "Done" : "Select") { selecting.toggle(); if !selecting { store.selected = [] } } }
                ToolbarItemGroup(placement: .topBarTrailing) {
                    if selecting { Button("Copy \(store.selected.count)") { store.copySelected(); selecting = false }.disabled(store.selected.isEmpty) }
                    Button("Capture Now", systemImage: "bolt.fill") { store.capture() }
                }
            }
            .sheet(item: $detail) { PasteDetailSheet(item: $0) }
        }
    }
}
struct PasteCard: View {
    let item: PasteItem
    var selection: Int? = nil
    @Environment(\.colorScheme) private var scheme
    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack { ContentTypeBadge(type: item.type); Spacer(); if let selection { Text("\(selection)").font(.caption.bold()) }; if item.pinned { Image(systemName: "pin.fill") } }
            HStack(alignment: .top) {
                if item.type == .color, let color = ParsedColor(item.text) { RoundedRectangle(cornerRadius: 6).fill(color.color).frame(width: 42, height: 42) }
                #if canImport(UIKit)
                if item.type == .image, let data = item.data, let image = UIImage(data: data) { Image(uiImage: image).resizable().scaledToFill().frame(width: 56, height: 56).clipped().clipShape(RoundedRectangle(cornerRadius: 8)) }
                #endif
                Text(item.text).font(item.type == .code ? .system(.footnote, design: .monospaced) : .body).lineLimit(4).textSelection(.enabled)
            }
            HStack { Label(item.sourceDevice, systemImage: "laptopcomputer"); if let app = item.sourceApp { Text(app) }; Spacer(); Text(item.createdAt, style: .relative) }.font(.caption).foregroundStyle(.secondary)
            if item.type == .file { Label(item.cached ? "Cached" : "Lazy — Tap to Fetch", systemImage: item.cached ? "internaldrive" : "icloud.and.arrow.down").font(.caption) }
        }.padding(.vertical, 6)
    }
}
struct ParsedColor {
    let red: Int; let green: Int; let blue: Int
    init?(_ text: String) {
        let value = text.trimmingCharacters(in: .whitespacesAndNewlines).trimmingCharacters(in: CharacterSet(charactersIn: "#"))
        guard value.count == 6, let number = Int(value, radix: 16) else { return nil }
        red = (number >> 16) & 255; green = (number >> 8) & 255; blue = number & 255
    }
    var color: Color { Color(red: Double(red)/255, green: Double(green)/255, blue: Double(blue)/255) }
    var hex: String { String(format: "#%02X%02X%02X", red, green, blue) }
    var rgb: String { "rgb(\(red), \(green), \(blue))" }
    var hsl: String {
        let r = Double(red)/255, g = Double(green)/255, b = Double(blue)/255
        let maxValue = max(r, g, b), minValue = min(r, g, b), delta = maxValue - minValue, lightness = (maxValue + minValue)/2
        var hue = 0.0
        if delta != 0 { if maxValue == r { hue = ((g-b)/delta).truncatingRemainder(dividingBy: 6) } else if maxValue == g { hue = (b-r)/delta+2 } else { hue = (r-g)/delta+4 }; hue *= 60; if hue < 0 { hue += 360 } }
        let saturation = delta == 0 ? 0 : delta / (1 - abs(2*lightness-1))
        return "hsl(\(Int(hue.rounded())), \(Int((saturation*100).rounded()))%, \(Int((lightness*100).rounded()))%)"
    }
}
