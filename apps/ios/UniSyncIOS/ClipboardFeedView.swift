import SwiftUI
import UniformTypeIdentifiers

struct ClipboardFeedView: View {
    @EnvironmentObject private var store: UniSyncStore
    @State private var detail: PasteItem?
    @State private var shareItem: PasteItem?
    @State private var selecting = false
    @State private var importing = false

    private var selectedHasOfflineCandidate: Bool {
        store.selected.contains { id in
            guard let item = store.items.first(where: { $0.id == id }) else { return false }
            return (item.type == .file || item.type == .image) && !item.keptOffline
        }
    }

    var body: some View {
        NavigationStack {
            List {
                if !store.clipboardQueueEntries.isEmpty {
                    Section("Queued from Share") {
                        ForEach(store.clipboardQueueEntries) { entry in
                            SharedQueueEntryRow(entry: entry)
                        }
                    }
                }
                Section {
                    if store.filtered.isEmpty {
                        ContentUnavailableView(emptyTitle, systemImage: store.filter.symbol, description: Text(emptyDescription))
                    }
                    ForEach(store.filtered) { item in
                        Button {
                            if selecting { store.toggleSelection(item.id) } else { detail = item }
                        } label: {
                            PasteCard(
                                item: item,
                                selection: store.selected.firstIndex(of: item.id).map { $0 + 1 },
                                status: cardAttachmentStatus(for: item)
                            )
                        }
                        .buttonStyle(.plain)
                        .swipeActions(edge: .leading) { pinButton(item).tint(.orange) }
                        .swipeActions {
                            if !store.nativeMode {
                                Button("Delete", systemImage: "trash", role: .destructive) { store.delete(item) }
                            }
                        }
                        .contextMenu {
                            Button("Copy \(item.type.title)", systemImage: "doc.on.doc") { store.copy(item) }
                            if item.type == .richHtml || item.type == .url {
                                Button("Copy Plain Text", systemImage: "text.alignleft") { store.copyPlainText(item) }
                            }
                            if (item.type == .file || item.type == .image) && !item.keptOffline {
                                Button("Keep Offline", systemImage: "arrow.down.to.line.circle") {
                                    store.keepItemOfflineInBackground(item)
                                }
                                .disabled(store.keepingOfflineIDs.contains(item.id))
                            }
                            Button("Share", systemImage: "square.and.arrow.up") { shareItem = item }
                            Button("Show Details", systemImage: "info.circle") { detail = item }
                            pinButton(item)
                            if !store.nativeMode {
                                Button("Delete", systemImage: "trash", role: .destructive) { store.delete(item) }
                            }
                        }
                    }
                } header: {
                    Menu {
                        Picker("Library", selection: $store.filter) {
                            ForEach(FeedFilter.allCases) { destination in
                                Label(destination.title, systemImage: destination.symbol).tag(destination)
                            }
                        }.pickerStyle(.inline)
                    } label: {
                        HStack {
                            Label(store.filter.title, systemImage: store.filter.symbol).font(.headline)
                            Image(systemName: "chevron.up.chevron.down").font(.caption)
                            Spacer()
                        }.frame(minHeight: 44).contentShape(Rectangle())
                    }
                    .accessibilityIdentifier("clipboard.libraryView")
                    .textCase(nil)
                    .accessibilityLabel("Library view, \(store.filter.title)")
                    .accessibilityHint("Choose history, pinned items, or a content type")
                }
            }
            .listStyle(.plain)
            .navigationTitle("Clipboard")
            .searchable(text: $store.query, prompt: "Search \(store.filter.title.lowercased())")
            .onChange(of: store.filter) { _, _ in
                store.selected = []
                store.query = ""
                selecting = false
            }
            .toolbar {
                ToolbarItem(placement: .topBarLeading) { E2EEStatusChip(status: store.circle) }
                ToolbarItemGroup(placement: .topBarTrailing) {
                    if selecting {
                        if selectedHasOfflineCandidate {
                            Button("Keep Offline") {
                                store.keepSelectedOffline()
                                selecting = false
                            }
                        }
                        Button("Copy \(store.selected.count)") { store.copySelected(); selecting = false }
                            .disabled(store.selected.isEmpty)
                        Button("Done") { store.selected = []; selecting = false }
                    } else {
                        Menu {
                            Button("Capture Clipboard", systemImage: "doc.on.clipboard") { store.captureFromPasteboard() }
                            Button("Import Files", systemImage: "folder") { importing = true }
                            Button("Select Items", systemImage: "checkmark.circle") { selecting = true }
                                .disabled(store.filtered.isEmpty)
                        } label: { Label("Clipboard Actions", systemImage: "ellipsis.circle") }
                        .accessibilityIdentifier("clipboard.actions")
                    }
                }
            }
            .safeAreaInset(edge: .bottom) {
                if !selecting {
                    PasteButton(supportedContentTypes: [.item]) { providers in store.captureFromPasteboard(providers) }
                        .accessibilityIdentifier("clipboard.paste")
                        .labelStyle(.titleAndIcon)
                        .frame(maxWidth: .infinity, alignment: .trailing)
                        .padding(.horizontal).padding(.vertical, 4)
                        .accessibilityHint("Capture the clipboard into UniSync")
                }
            }
            .fileImporter(isPresented: $importing, allowedContentTypes: [.data], allowsMultipleSelection: true) { result in
                switch result {
                case .success(let urls): store.importFiles(urls)
                case .failure(let error): if (error as NSError).code != NSUserCancelledError { store.message = error.localizedDescription }
                }
            }
            .sheet(item: $shareItem) { ClipboardShareView(item: $0) }
            .sheet(item: $detail) { item in
                PasteDetailSheet(item: item)
                    .presentationDetents(item.type == .file || item.type == .image ? [.large] : [.medium, .large])
                    .presentationDragIndicator(.visible)
            }
        }
    }

    private func cardAttachmentStatus(for item: PasteItem) -> PasteCardAttachmentStatus? {
        guard item.type == .file || item.type == .image else { return nil }
        if store.keepingOfflineIDs.contains(item.id) {
            return .savingOffline
        }
        if let error = store.itemErrors[item.id] {
            return .error(error)
        }
        if item.keptOffline {
            return .keptOffline
        }
        if item.cached {
            return .cached
        }
        if store.canAutoDownload(item) {
            return .waiting(sourceDevice: item.sourceDevice, peerOnline: store.circle.onlineCount > 0)
        }
        return .onDemand
    }

    private func pinButton(_ item: PasteItem) -> some View {
        Button(item.pinned ? "Unpin" : "Pin", systemImage: item.pinned ? "pin.slash" : "pin") { store.togglePin(item) }
    }

    private var emptyTitle: String {
        if !store.query.isEmpty { return "No matches" }
        switch store.filter {
        case .all: return "No clipboard items"
        case .pinned: return "No pinned items"
        case .text: return "No text items"
        case .code: return "No code snippets"
        default: return "No \(store.filter.title.lowercased())"
        }
    }

    private var emptyDescription: String {
        if !store.query.isEmpty { return "Try another word in this view." }
        if store.filter == .pinned { return "Pin a clipboard item to find it here." }
        return "Paste from the clipboard, share from another app, or import a file using Clipboard Actions."
    }
}

struct SharedQueueEntryRow: View {
    @EnvironmentObject private var store: UniSyncStore
    let entry: SharedQueueEntry

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack {
                Label(entry.summaryLabel, systemImage: entry.items.first?.kind.symbol ?? "square.and.arrow.down")
                    .font(.subheadline.weight(.medium))
                    .lineLimit(2)
                Spacer()
                statusBadge
            }
            if let peerName = entry.targetPeerName {
                Text("Recipient: \(peerName)")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            if let error = entry.errorMessage, !error.isEmpty {
                Text(error)
                    .font(.caption)
                    .foregroundStyle(.red)
            } else if entry.status == .queued {
                Text("Waiting in the shared queue.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            if entry.status == .failed || entry.status == .queued {
                HStack(spacing: 12) {
                    Button("Retry") { store.retrySharedQueueEntry(entry.id) }
                        .buttonStyle(.bordered)
                        .controlSize(.small)
                        .frame(minHeight: 44)
                    Button("Discard", role: .destructive) { store.removeSharedQueueEntry(entry.id) }
                        .buttonStyle(.bordered)
                        .controlSize(.small)
                        .frame(minHeight: 44)
                }
            }
        }
        .padding(.vertical, 4)
    }

    @ViewBuilder
    private var statusBadge: some View {
        switch entry.status {
        case .queued:
            Text("Queued")
                .font(.caption2.weight(.semibold))
                .foregroundStyle(.orange)
        case .importing:
            HStack(spacing: 4) {
                ProgressView().controlSize(.mini)
                Text("Importing")
                    .font(.caption2.weight(.semibold))
            }
        case .failed:
            Text("Needs attention")
                .font(.caption2.weight(.semibold))
                .foregroundStyle(.red)
        }
    }
}

private extension FeedFilter {
    var title: String { self == .all ? "All History" : rawValue }
    var symbol: String {
        switch self {
        case .all: "clock"
        case .pinned: "pin"
        case .text: "text.alignleft"
        case .links: "link"
        case .code: "chevron.left.forwardslash.chevron.right"
        case .images: "photo"
        case .files: "doc"
        case .colors: "paintpalette"
        }
    }
}

enum PasteCardAttachmentStatus: Equatable {
    case savingOffline
    case keptOffline
    case cached
    case waiting(sourceDevice: String, peerOnline: Bool)
    case onDemand
    case error(String)
}

struct PasteCard: View {
    let item: PasteItem
    var selection: Int? = nil
    var status: PasteCardAttachmentStatus? = nil

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                ContentTypeBadge(type: item.type)
                Spacer()
                if let selection {
                    Text("\(selection)").font(.caption.bold()).accessibilityLabel("Selection \(selection)")
                }
                if item.pinned { Image(systemName: "pin.fill").accessibilityLabel("Pinned") }
            }
            HStack(alignment: .top, spacing: 12) {
                if item.type == .color, let color = ParsedColor(item.text) {
                    RoundedRectangle(cornerRadius: 6).fill(color.color).frame(width: 42, height: 42)
                } else if item.type == .image, let data = item.data, let image = UIImage(data: data) {
                    Image(uiImage: image).resizable().scaledToFill().frame(width: 56, height: 56)
                        .clipped().clipShape(RoundedRectangle(cornerRadius: 8)).accessibilityHidden(true)
                } else if item.type == .file {
                    Image(systemName: "doc").font(.title2).foregroundStyle(.tint).accessibilityHidden(true)
                }
                Text(item.type == .file ? (item.fileName ?? item.text) : item.text)
                    .font(item.type == .code ? .system(.footnote, design: .monospaced) : .body)
                    .lineLimit(4).multilineTextAlignment(.leading)
            }
            if let resolvedStatus {
                attachmentStatusLabel(resolvedStatus)
            }
            ViewThatFits(in: .horizontal) {
                HStack { Text(item.sourceDevice); if let app = item.sourceApp { Text(app) }; Spacer(); Text(item.createdAt, style: .relative) }
                VStack(alignment: .leading) { Text(item.sourceDevice); Text(item.createdAt, style: .relative) }
            }.font(.caption).foregroundStyle(.secondary)
        }
        .padding(.vertical, 6).contentShape(Rectangle()).accessibilityElement(children: .combine)
    }

    private var resolvedStatus: PasteCardAttachmentStatus? {
        if let status { return status }
        guard item.type == .file || item.type == .image else { return nil }
        if item.keptOffline { return .keptOffline }
        return item.cached ? .cached : .onDemand
    }

    @ViewBuilder
    private func attachmentStatusLabel(_ status: PasteCardAttachmentStatus) -> some View {
        switch status {
        case .savingOffline:
            HStack(spacing: 6) {
                ProgressView().controlSize(.mini)
                Text("Saving offline…").font(.caption).foregroundStyle(.secondary)
            }
        case .keptOffline:
            Label("Kept offline", systemImage: "checkmark.circle.fill")
                .font(.caption)
                .foregroundStyle(.tint)
        case .cached:
            Label("On this device", systemImage: "internaldrive")
                .font(.caption)
        case .waiting(let source, let online):
            Label(online ? "Waiting to download…" : "Waiting for \(source)", systemImage: "icloud.and.arrow.down")
                .font(.caption)
                .foregroundStyle(.secondary)
        case .onDemand:
            Label("Download from source device", systemImage: "icloud.and.arrow.down")
                .font(.caption)
        case .error(let message):
            Label(message, systemImage: "exclamationmark.triangle.fill")
                .font(.caption)
                .foregroundStyle(.red)
        }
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
