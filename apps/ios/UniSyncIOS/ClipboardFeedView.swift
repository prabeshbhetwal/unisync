import SwiftUI
import UniformTypeIdentifiers

struct ClipboardFeedView: View {
    @EnvironmentObject private var appearance: UniSyncAppearance
    @EnvironmentObject private var store: UniSyncStore
    @Environment(\.colorScheme) private var scheme
    @State private var detail: PasteItem?
    @State private var shareItem: PasteItem?
    @State private var selecting = false
    @State private var importing = false

    private var effectiveScheme: ColorScheme { appearance.effectiveScheme(for: scheme) }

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
                                .listRowBackground(cardRowBackground)
                        }
                    }
                }
                Section {
                    if store.filtered.isEmpty {
                        ContentUnavailableView(
                            emptyTitle,
                            systemImage: store.filter.symbol,
                            description: Text(emptyDescription)
                        )
                        .listRowBackground(Color.clear)
                        .listRowSeparator(.hidden)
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
                        .listRowInsets(EdgeInsets(top: 6, leading: 16, bottom: 6, trailing: 16))
                        .listRowSeparator(.hidden)
                        .listRowBackground(Color.clear)
                        .swipeActions(edge: .leading) {
                            pinButton(item)
                                .tint(UniSyncTokens.color("status.warning.solid", effectiveScheme))
                        }
                        .swipeActions {
                            Button("Remove", systemImage: "trash", role: .destructive) { store.delete(item) }
                                .disabled(store.nativeMode && !store.nativeReady)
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
                            Button("Remove", systemImage: "trash", role: .destructive) { store.delete(item) }
                                .disabled(store.nativeMode && !store.nativeReady)
                        }
                    }
                } header: {
                    Menu {
                        Picker("Library", selection: $store.filter) {
                            ForEach(FeedFilter.allCases) { destination in
                                Label(destination.title, systemImage: destination.symbol).tag(destination)
                            }
                        }
                        .pickerStyle(.inline)
                    } label: {
                        HStack(spacing: 6) {
                            Label(store.filter.title, systemImage: store.filter.symbol)
                                .font(.headline)
                                .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                            Image(systemName: "chevron.up.chevron.down")
                                .font(.caption)
                                .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                                .accessibilityHidden(true)
                            Spacer()
                        }
                        .padding(.horizontal, 16)
                        .frame(minHeight: 44)
                        .contentShape(Rectangle())
                    }
                    .listRowInsets(EdgeInsets())
                    .accessibilityIdentifier("clipboard.libraryView")
                    .textCase(nil)
                    .accessibilityLabel("Library view, \(store.filter.title)")
                    .accessibilityHint("Choose history, pinned items, or a content type")
                }
            }
            .listStyle(.plain)
            .scrollContentBackground(.hidden)
            .background(UniSyncTokens.color("surface.canvas", effectiveScheme))
            .navigationTitle("Clipboard")
            .searchable(text: $store.query, prompt: "Search \(store.filter.title.lowercased())")
            .onChange(of: store.filter) { _, _ in
                store.selected = []
                store.query = ""
                selecting = false
            }
            .toolbar {
                e2eeToolbarItem(placement: .topBarLeading, status: store.circle)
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
                        } label: {
                            Label("Clipboard Actions", systemImage: "ellipsis.circle")
                                .frame(minWidth: 44, minHeight: 44)
                        }
                        .accessibilityIdentifier("clipboard.actions")
                    }
                }
            }
            .safeAreaInset(edge: .bottom) {
                if !selecting {
                    HStack {
                        if let latestDeleted = store.pendingDeletes.last, store.visibleDeleteToast == nil {
                            Button {
                                store.undo(latestDeleted)
                            } label: {
                                Label("Undo", systemImage: "arrow.uturn.backward")
                                    .font(.caption.weight(.semibold))
                                    .padding(.horizontal, 12)
                                    .frame(minHeight: 36)
                                    .foregroundStyle(appearance.accent.color("fg", for: effectiveScheme))
                                    .background(appearance.accent.color("subtle", for: effectiveScheme), in: Capsule())
                                    .overlay(Capsule().stroke(appearance.accent.color("border", for: effectiveScheme), lineWidth: 1))
                            }
                            .buttonStyle(.plain)
                            .frame(minHeight: 44)
                            .accessibilityIdentifier("clipboard.undoDelete")
                        }
                        Spacer()
                        PasteButton(supportedContentTypes: [.item]) { providers in
                            store.captureFromPasteboard(providers)
                        }
                        .tint(appearance.accent.whiteTextFill(for: effectiveScheme))
                        .disabled((store.nativeMode && !store.nativeReady) || store.capturing)
                        .accessibilityIdentifier("clipboard.paste")
                        .labelStyle(.titleAndIcon)
                        .frame(minHeight: 44)
                        .accessibilityHint("Capture the clipboard into UniSync")
                    }
                    .padding(.horizontal, 16)
                    .padding(.vertical, 6)
                }
            }
            .fileImporter(isPresented: $importing, allowedContentTypes: [.data], allowsMultipleSelection: true) { result in
                switch result {
                case .success(let urls): store.importFiles(urls)
                case .failure(let error):
                    if (error as NSError).code != NSUserCancelledError {
                        store.message = error.localizedDescription
                    }
                }
            }
            .sheet(item: $shareItem) { ClipboardShareView(item: $0) }
            .sheet(item: $detail) { item in
                PasteDetailSheet(item: item)
                    .presentationDetents(item.type == .file || item.type == .image ? [.large] : [.medium, .large])
                    .presentationDragIndicator(.visible)
                    .presentationCornerRadius(28)
            }
        }
    }

    private var cardRowBackground: some View {
        UniSyncTokens.color("surface.raised", effectiveScheme)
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
    @EnvironmentObject private var appearance: UniSyncAppearance
    @EnvironmentObject private var store: UniSyncStore
    @Environment(\.colorScheme) private var scheme
    let entry: SharedQueueEntry

    private var effectiveScheme: ColorScheme { appearance.effectiveScheme(for: scheme) }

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
                    .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
            }
            if let error = entry.errorMessage, !error.isEmpty {
                Text(error)
                    .font(.caption)
                    .foregroundStyle(UniSyncTokens.color("status.danger.fg", effectiveScheme))
            } else if entry.status == .queued {
                Text("Waiting in the shared queue.")
                    .font(.caption)
                    .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
            }
            if entry.status == .failed || entry.status == .queued {
                HStack(spacing: 12) {
                    Button("Retry") { store.retrySharedQueueEntry(entry.id) }
                        .buttonStyle(UniSyncSecondaryButtonStyle(schemeOverride: effectiveScheme))
                    Button("Discard", role: .destructive) { store.removeSharedQueueEntry(entry.id) }
                        .buttonStyle(.bordered)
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
                .foregroundStyle(UniSyncTokens.color("status.warning.fg", effectiveScheme))
        case .importing:
            HStack(spacing: 4) {
                ProgressView().controlSize(.mini)
                Text("Importing")
                    .font(.caption2.weight(.semibold))
            }
        case .failed:
            Text("Needs attention")
                .font(.caption2.weight(.semibold))
                .foregroundStyle(UniSyncTokens.color("status.danger.fg", effectiveScheme))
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
    @EnvironmentObject private var appearance: UniSyncAppearance
    @Environment(\.colorScheme) private var scheme

    private var effectiveScheme: ColorScheme { appearance.effectiveScheme(for: scheme) }
    private var isSelected: Bool { selection != nil }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 6) {
                if let selection {
                    Text("\(selection)")
                        .font(.caption2.weight(.bold).monospacedDigit())
                        .foregroundStyle(appearance.accent.onSolid(for: effectiveScheme))
                        .frame(width: 22, height: 22)
                        .background(appearance.accent.solid(for: effectiveScheme), in: Circle())
                        .accessibilityLabel("Selection \(selection)")
                }
                ContentTypeBadge(type: item.type)
                Spacer()
                if item.pinned {
                    Image(systemName: "pin.fill")
                        .font(.caption)
                        .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                        .accessibilityLabel("Pinned")
                }
            }

            HStack(alignment: .top, spacing: 12) {
                if item.type == .color, let color = ParsedColor(item.text) {
                    RoundedRectangle(cornerRadius: 8, style: .continuous)
                        .fill(color.color)
                        .frame(width: 40, height: 40)
                        .overlay(
                            RoundedRectangle(cornerRadius: 8, style: .continuous)
                                .stroke(UniSyncTokens.color("border.default", effectiveScheme), lineWidth: 1)
                        )
                        .accessibilityHidden(true)
                } else if item.type == .image, let data = item.data, let image = UIImage(data: data) {
                    Image(uiImage: image)
                        .resizable()
                        .scaledToFill()
                        .frame(width: 56, height: 56)
                        .clipped()
                        .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
                        .overlay(
                            RoundedRectangle(cornerRadius: 8, style: .continuous)
                                .stroke(UniSyncTokens.color("border.subtle", effectiveScheme), lineWidth: 1)
                        )
                        .accessibilityHidden(true)
                } else if item.type == .file {
                    Image(systemName: "doc")
                        .font(.title2)
                        .foregroundStyle(UniSyncTokens.color("contentType.file", effectiveScheme))
                        .accessibilityHidden(true)
                }

                VStack(alignment: .leading, spacing: 4) {
                    if item.type == .code {
                        Text(item.text)
                            .font(.system(.footnote, design: .monospaced))
                            .foregroundStyle(UniSyncTokens.color("code.fg", effectiveScheme))
                            .lineLimit(4)
                            .multilineTextAlignment(.leading)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .padding(8)
                            .background(
                                UniSyncTokens.color("code.bg", effectiveScheme),
                                in: RoundedRectangle(cornerRadius: 8, style: .continuous)
                            )
                    } else {
                        Text(item.type == .file ? (item.fileName ?? item.text) : item.text)
                            .font(.body)
                            .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                            .lineLimit(4)
                            .multilineTextAlignment(.leading)
                    }

                    if item.type == .image, let w = item.imageWidth, let h = item.imageHeight, w > 0, h > 0 {
                        let sizeSuffix = item.byteSize.map {
                            " · \(ByteCountFormatter.string(fromByteCount: Int64($0), countStyle: .file))"
                        } ?? ""
                        Text("\(w) × \(h)\(sizeSuffix)")
                            .font(.caption.monospacedDigit())
                            .foregroundStyle(UniSyncTokens.color("text.tertiary", effectiveScheme))
                    } else if item.type == .file, let bytes = item.byteSize, bytes > 0 {
                        Text(ByteCountFormatter.string(fromByteCount: Int64(bytes), countStyle: .file))
                            .font(.caption.monospacedDigit())
                            .foregroundStyle(UniSyncTokens.color("text.tertiary", effectiveScheme))
                    }
                }
            }

            if hasFooterPills {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 6) {
                        if item.type == .richHtml {
                            UniSyncPill(text: "Rich", variant: .accent)
                        }
                        if let lang = item.codeLanguage, !lang.isEmpty {
                            UniSyncPill(text: lang.lowercased(), variant: .neutral)
                        }
                        if let ocr = item.ocrText, !ocr.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                            UniSyncPill(text: "OCR", symbol: "text.viewfinder", variant: .status("syncing"))
                        }
                        ForEach(item.tags.prefix(3), id: \.self) { tag in
                            UniSyncPill(text: tag, variant: .neutral)
                        }
                        if item.tags.count > 3 {
                            UniSyncPill(text: "+\(item.tags.count - 3)", variant: .neutral)
                        }
                    }
                }
            }

            if let resolvedStatus {
                attachmentStatusLabel(resolvedStatus)
            }

            ViewThatFits(in: .horizontal) {
                HStack(spacing: 6) {
                    Text(item.sourceDevice)
                    if let app = item.sourceApp {
                        Text("·")
                        Text(app)
                    }
                    Spacer()
                    Text(item.createdAt, style: .relative)
                        .monospacedDigit()
                }
                VStack(alignment: .leading, spacing: 2) {
                    Text(item.sourceDevice)
                    Text(item.createdAt, style: .relative)
                        .monospacedDigit()
                }
            }
            .font(.caption)
            .foregroundStyle(UniSyncTokens.color("text.tertiary", effectiveScheme))
        }
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(
            isSelected
                ? appearance.accent.color("subtle", for: effectiveScheme)
                : UniSyncTokens.color("surface.raised", effectiveScheme),
            in: RoundedRectangle(cornerRadius: 12, style: .continuous)
        )
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .stroke(
                    isSelected
                        ? appearance.accent.color("border", for: effectiveScheme)
                        : UniSyncTokens.color("border.subtle", effectiveScheme),
                    lineWidth: 1
                )
        )
        .contentShape(Rectangle())
        .accessibilityElement(children: .combine)
    }

    private var hasFooterPills: Bool {
        item.type == .richHtml
            || !(item.codeLanguage ?? "").isEmpty
            || !(item.ocrText?.trimmingCharacters(in: .whitespacesAndNewlines) ?? "").isEmpty
            || !item.tags.isEmpty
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
                Text("Saving offline…")
                    .font(.caption)
                    .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
            }
        case .keptOffline:
            Label("Kept offline", systemImage: "checkmark.circle.fill")
                .font(.caption.weight(.medium))
                .foregroundStyle(UniSyncTokens.color("status.success.fg", effectiveScheme))
        case .cached:
            Label("On this device", systemImage: "internaldrive")
                .font(.caption)
                .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
        case .waiting(let source, let online):
            Label(online ? "Waiting to download…" : "Waiting for \(source)", systemImage: "icloud.and.arrow.down")
                .font(.caption)
                .foregroundStyle(UniSyncTokens.color("status.info.fg", effectiveScheme))
        case .onDemand:
            Label("Download from source device", systemImage: "icloud.and.arrow.down")
                .font(.caption)
                .foregroundStyle(UniSyncTokens.color("status.info.fg", effectiveScheme))
        case .error(let message):
            Label(message, systemImage: "exclamationmark.triangle.fill")
                .font(.caption)
                .foregroundStyle(UniSyncTokens.color("status.danger.fg", effectiveScheme))
        }
    }
}
