import SwiftUI
import QuickLook

struct PasteDetailSheet: View {
    @EnvironmentObject private var store: UniSyncStore
    @Environment(\.dismiss) private var dismiss
    @State private var item: PasteItem
    @State private var tag = ""
    @State private var operation: DetailAction?
    @State private var errorText: String?
    @State private var fullText: String?
    @State private var imageBytes: Data?
    @State private var original: UIImage?
    @State private var showingImage = false
    @State private var recognition: String?
    @State private var attachments: [URL] = []
    @State private var previewURL: URL?
    @State private var presentation: DetailPresentation?

    init(item: PasteItem) { _item = State(initialValue: item) }

    private var attachment: Bool { item.type == .file || item.type == .image }
    private var liveItem: PasteItem { store.items.first { $0.id == item.id } ?? item }
    private var available: Bool { liveItem.cached || !attachments.isEmpty || imageBytes != nil }
    private var editing: Bool { !store.nativeMode && !attachment }
    private var activeError: String? { errorText ?? store.itemErrors[item.id] }

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    ContentTypeBadge(type: item.type)
                    switch item.type {
                    case .file:
                        Label(item.fileName ?? item.text, systemImage: "doc")
                            .font(.headline).textSelection(.enabled)
                    case .image:
                        if let image = original ?? item.data.flatMap({ UIImage(data: $0) }) {
                            Button { operation = .viewImage } label: {
                                Image(uiImage: image).resizable().scaledToFit().frame(maxWidth: .infinity, maxHeight: 240)
                            }.accessibilityLabel("View image at actual size")
                        } else { Label("Image", systemImage: "photo") }
                    default:
                        textContent
                    }
                    if attachment {
                        Label(available ? "On this device" : availabilityLabel,
                              systemImage: available ? "internaldrive" : "icloud.and.arrow.down")
                        if liveItem.keptOffline {
                            Label("Kept offline", systemImage: "checkmark.circle.fill")
                                .foregroundStyle(.tint)
                                .accessibilityIdentifier("detail.keptOfflineBadge")
                        }
                        if let bytes = item.byteSize {
                            LabeledContent("Size", value: ByteCountFormatter.string(fromByteCount: Int64(bytes), countStyle: .file))
                        }
                    }
                } footer: {
                    if attachment {
                        Text(attachmentFooterText)
                    }
                }

                if attachment {
                    Section("Actions") {
                        if !available {
                            Button("Download", systemImage: "arrow.down.circle") { operation = .download }
                        }
                        if !liveItem.keptOffline {
                            Button("Keep Offline", systemImage: "arrow.down.to.line.circle") { operation = .keepOffline }
                                .accessibilityIdentifier("detail.keepOffline")
                        }
                        if item.type == .file {
                            Button("Open", systemImage: "doc.text.magnifyingglass") { operation = .open }
                        } else {
                            Button("View Actual Size", systemImage: "arrow.up.left.and.arrow.down.right") { operation = .viewImage }
                            Button("Extract Text", systemImage: "text.viewfinder") { operation = .recognise }
                        }
                        Button("Save to Files", systemImage: "folder") { operation = .save }
                        Button("Share", systemImage: "square.and.arrow.up") { operation = .share }
                    }.disabled(operation != nil || store.keepingOfflineIDs.contains(item.id))
                }
                if let recognition {
                    Section("Extracted text") {
                        if recognition.isEmpty { Text("No text found in this image.").foregroundStyle(.secondary) }
                        else {
                            Text(recognition).textSelection(.enabled)
                            Button("Copy Text", systemImage: "doc.on.doc") { copyText(recognition) }
                        }
                    }
                }
                if let operation {
                    ProgressView(operation.progressLabel)
                } else if store.keepingOfflineIDs.contains(item.id) {
                    ProgressView("Saving for offline use…")
                }
                if let activeError {
                    Text(activeError).foregroundStyle(.red).accessibilityLabel("Error: \(activeError)")
                }
                if !store.nativeMode { tagsSection }
                Section {
                    Button("Copy \(item.type.title)", systemImage: "doc.on.doc") {
                        store.copy(editing ? item : liveItem)
                    }
                    if !attachment {
                        if editing {
                            ShareLink(item: item.text)
                        } else if let fullText {
                            ShareLink(item: fullText)
                        }
                    }
                    Button((store.nativeMode ? liveItem.pinned : item.pinned) ? "Unpin" : "Pin", systemImage: "pin") {
                        if store.nativeMode { store.togglePin(liveItem) } else { item.pinned.toggle() }
                    }
                    if !store.nativeMode {
                        Button("Delete", role: .destructive) { store.delete(item); dismiss() }
                    }
                }
                Section("Source") {
                    LabeledContent("Device", value: item.sourceDevice)
                    if let app = item.sourceApp { LabeledContent("App", value: app) }
                    LabeledContent("Captured", value: item.createdAt.formatted())
                }
            }
            .navigationTitle("\(item.type.title) details").navigationBarTitleDisplayMode(.inline)
            .toolbar {
                if !store.nativeMode {
                    ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } }
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button(store.nativeMode ? "Done" : "Save") {
                        if !store.nativeMode { store.update(item) }
                        dismiss()
                    }
                }
            }
            .onAppear {
                if !attachment && store.nativeMode && fullText == nil { operation = .readText }
            }
            .task(id: operation) {
                guard let action = operation else { return }
                errorText = nil
                do { try await perform(action) }
                catch {
                    if !Task.isCancelled { errorText = error.localizedDescription }
                }
                if !Task.isCancelled { operation = nil }
            }
            .quickLookPreview($previewURL, in: attachments)
            .sheet(item: $presentation) { destination in
                switch destination {
                case .export: DocumentExport(urls: attachments) { presentation = nil }.ignoresSafeArea()
                case .share: ActivitySheet(items: attachments) { presentation = nil }.presentationDetents([.medium, .large])
                }
            }
            .fullScreenCover(isPresented: $showingImage) {
                if let original { ImageDetailView(image: original) }
            }
        }
    }

    private var availabilityLabel: String {
        if store.canAutoDownload(liveItem) {
            return store.circle.onlineCount > 0 ? "Waiting to download…" : "Waiting for \(item.sourceDevice)"
        }
        return "Download from source device"
    }

    private var attachmentFooterText: String {
        if liveItem.keptOffline {
            return "Kept persistently in UniSync's offline cache on this device."
        }
        if available {
            return "Cached on this device. Choose Keep Offline to protect it from automatic cache cleanup."
        }
        let policy = store.clipboardPolicyState.effective
        if !store.canAutoDownload(liveItem) {
            switch policy.mode {
            case .off:
                return "Automatic clipboard download is off. Use Download or Keep Offline to retrieve the original from \(item.sourceDevice)."
            case .textOnly:
                return "Clipboard sync is set to text and links only. Use Download or Keep Offline to retrieve this attachment."
            case .sizeLimit:
                return "This item exceeds your \(ClipboardDownloadPolicy.formatLimit(policy.limitBytes)) auto-download limit. Keep \(item.sourceDevice) online and tap Download or Keep Offline."
            }
        }
        return "Keep \(item.sourceDevice) online while UniSync retrieves the original."
    }

    @ViewBuilder private var textContent: some View {
        if item.type == .color, let color = ParsedColor(fullText ?? item.text) {
            RoundedRectangle(cornerRadius: 12).fill(color.color).frame(height: 96)
            ForEach([color.hex, color.rgb, color.hsl], id: \.self) { value in
                Button(value) { copyText(value) }.font(.system(.body, design: .monospaced))
            }
        }
        if editing {
            TextEditor(text: $item.text).frame(minHeight: 120)
                .font(item.type == .code ? .system(.body, design: .monospaced) : .body)
        } else {
            if fullText == nil { Text("Preview").font(.caption).foregroundStyle(.secondary) }
            Text(fullText ?? item.text).textSelection(.enabled)
                .font(item.type == .code ? .system(.body, design: .monospaced) : .body)
            if fullText == nil && operation == nil { Button("Load Full Text") { operation = .readText } }
        }
    }

    private var tagsSection: some View {
        Section("Tags") {
            ForEach(item.tags, id: \.self) { existing in
                HStack {
                    Text(existing)
                    Spacer()
                    Button("Remove \(existing)", systemImage: "xmark.circle") { item.tags.removeAll { $0 == existing } }
                        .labelStyle(.iconOnly)
                }
            }
            HStack {
                TextField("Add tag", text: $tag)
                Button("Add") {
                    let clean = tag.trimmingCharacters(in: .whitespacesAndNewlines)
                    if !clean.isEmpty && !item.tags.contains(clean) { item.tags.append(clean) }
                    tag = ""
                }
            }
        }
    }

    private func perform(_ action: DetailAction) async throws {
        switch action {
        case .readText:
            let text = try await store.fullText(item)
            try Task.checkCancellation()
            fullText = text
        case .keepOffline:
            try await store.keepItemOffline(liveItem)
            try Task.checkCancellation()
        case .viewImage, .recognise:
            let data: Data
            if let imageBytes { data = imageBytes }
            else {
                data = try await store.fullImageData(item)
                try Task.checkCancellation()
                imageBytes = data
            }
            if action == .recognise {
                let text = try await Task.detached(priority: .userInitiated) { try ClipboardImageOCR.recognise(data) }.value
                try Task.checkCancellation()
                recognition = text
            } else {
                guard let image = UIImage(data: data) else { throw ClipboardImageError.unreadable }
                original = image
                showingImage = true
            }
        case .download, .open, .save, .share:
            if attachments.isEmpty || !attachments.allSatisfy({ FileManager.default.fileExists(atPath: $0.path) }) {
                let files = try await store.prepareAttachments(item)
                try Task.checkCancellation()
                guard !files.isEmpty else { throw CocoaError(.fileNoSuchFile) }
                attachments = files
            }
            switch action {
            case .open: previewURL = attachments.first
            case .save: presentation = .export
            case .share: presentation = .share
            default: break
            }
        }
    }

    private func copyText(_ value: String) {
        UIPasteboard.general.setItems([["public.utf8-plain-text": value, "com.unisync.origin": Data()]])
    }
}

private enum DetailAction {
    case readText, keepOffline, viewImage, recognise, download, open, save, share
    var progressLabel: String {
        switch self {
        case .readText: "Loading full text…"
        case .keepOffline: "Saving for offline use…"
        case .viewImage: "Loading original image…"
        case .recognise: "Extracting text…"
        default: "Preparing files…"
        }
    }
}

private enum DetailPresentation: Int, Identifiable {
    case export, share
    var id: Int { rawValue }
}

struct ClipboardShareView: View {
    let item: PasteItem
    @EnvironmentObject private var store: UniSyncStore
    @Environment(\.dismiss) private var dismiss
    @State private var shareItems: [Any] = []
    @State private var errorText: String?

    var body: some View {
        Group {
            if !shareItems.isEmpty {
                ActivitySheet(items: shareItems) { dismiss() }
            } else if let errorText {
                VStack(spacing: 16) {
                    Text(errorText)
                    Button("Done") { dismiss() }
                }.padding()
            } else { ProgressView("Preparing to share…") }
        }
        .presentationDetents([.medium, .large])
        .task {
            guard shareItems.isEmpty, errorText == nil else { return }
            do {
                if item.type == .file || item.type == .image {
                    let urls = try await store.prepareAttachments(item)
                    try Task.checkCancellation()
                    guard !urls.isEmpty else { throw CocoaError(.fileNoSuchFile) }
                    shareItems = urls
                } else {
                    let text = try await store.fullText(item)
                    try Task.checkCancellation()
                    shareItems = [text]
                }
            } catch { if !Task.isCancelled { errorText = error.localizedDescription } }
        }
    }
}

private struct DocumentExport: UIViewControllerRepresentable {
    let urls: [URL]
    let finish: () -> Void
    func makeCoordinator() -> Coordinator { Coordinator(finish: finish) }
    func makeUIViewController(context: Context) -> UIDocumentPickerViewController {
        let picker = UIDocumentPickerViewController(forExporting: urls, asCopy: true)
        picker.delegate = context.coordinator
        return picker
    }
    func updateUIViewController(_ controller: UIDocumentPickerViewController, context: Context) {}

    final class Coordinator: NSObject, UIDocumentPickerDelegate {
        let finish: () -> Void
        init(finish: @escaping () -> Void) { self.finish = finish }
        func documentPickerWasCancelled(_ controller: UIDocumentPickerViewController) { finish() }
        func documentPicker(_ controller: UIDocumentPickerViewController, didPickDocumentsAt urls: [URL]) { finish() }
    }
}

private struct ActivitySheet: UIViewControllerRepresentable {
    let items: [Any]
    let finish: () -> Void
    func makeUIViewController(context: Context) -> UIActivityViewController {
        let controller = UIActivityViewController(activityItems: items, applicationActivities: nil)
        controller.completionWithItemsHandler = { _, _, _, _ in finish() }
        return controller
    }
    func updateUIViewController(_ controller: UIActivityViewController, context: Context) {}
}
