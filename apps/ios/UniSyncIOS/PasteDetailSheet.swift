import SwiftUI
import QuickLook
#if canImport(UIKit)
import UIKit
#endif

struct PasteDetailSheet: View {
    @EnvironmentObject private var appearance: UniSyncAppearance
    @EnvironmentObject private var store: UniSyncStore
    @Environment(\.colorScheme) private var scheme
    @Environment(\.dismiss) private var dismiss
    @Environment(\.openURL) private var openURL
    @State private var item: PasteItem
    @State private var tag = ""
    @State private var confirmingDiscard = false
    @State private var operation: DetailAction?
    @State private var errorText: String?
    @State private var fullText: String?
    @State private var imageBytes: Data?
    @State private var original: UIImage?
    @State private var showingImage = false
    @State private var sharingWithTeam = false
    @State private var recognition: String?
    @State private var attachments: [URL] = []
    @State private var previewURL: URL?
    /// The system share or export screen, which SwiftUI does not know about.
    @State private var systemScreen: UIViewController?
    @State private var richFormatMode: RichDisplayMode = .formatted

    private enum RichDisplayMode: String, CaseIterable, Identifiable {
        case formatted = "Formatted"
        case plain = "Plain"
        var id: String { rawValue }
    }

    init(item: PasteItem) { _item = State(initialValue: item) }

    private var effectiveScheme: ColorScheme { appearance.effectiveScheme(for: scheme) }
    private var attachment: Bool { item.type == .file || item.type == .image }
    private var liveItem: PasteItem { store.items.first { $0.id == item.id } ?? item }
    private var available: Bool { liveItem.cached || !attachments.isEmpty || imageBytes != nil }
    private var editing: Bool { !attachment && (!store.nativeMode || fullText != nil) }
    private var hasUnsavedChanges: Bool {
        let originalText = fullText ?? liveItem.text
        let textChanged = editing && item.text != originalText
        let tagsChanged = item.tags != liveItem.tags
        return textChanged || tagsChanged || !typedTag.isEmpty
    }
    private var typedTag: String { tag.trimmingCharacters(in: .whitespacesAndNewlines) }
    private var activeError: String? { errorText ?? store.itemErrors[item.id] ?? store.message }

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    HStack {
                        SmartLensBadge(lens: item.resolvedSmartLens)
                        Spacer()
                        if let otp = item.otpInfo {
                            UniSyncPill(text: otp.channel.title, symbol: otp.channel.symbol, variant: .accent)
                        } else if let lang = item.codeLanguage, !lang.isEmpty {
                            UniSyncPill(text: lang.lowercased(), variant: .neutral)
                        } else if item.type == .richHtml {
                            UniSyncPill(text: "Rich", variant: .accent)
                        }
                        DeliveryReceiptBadge(
                            state: store.deliveryReceiptState(for: liveItem),
                            entries: store.peerReceiptBreakdown(for: liveItem),
                            schemeOverride: effectiveScheme,
                            compactLayout: true,
                            onOpenPopover: { store.refreshDeliveryStatus(for: liveItem.id) }
                        )
                    }
                    if let otp = item.otpInfo {
                        otpDetailContent(otp)
                    } else {
                        switch item.type {
                        case .file:
                            Label(item.fileName ?? item.text, systemImage: "doc")
                                .font(.headline)
                                .textSelection(.enabled)
                        case .image:
                            if let image = original ?? item.data.flatMap({ UIImage(data: $0) }) {
                                Button { operation = .viewImage } label: {
                                    Image(uiImage: image)
                                        .resizable()
                                        .scaledToFit()
                                        .frame(maxWidth: .infinity, maxHeight: 240)
                                        .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
                                }
                                .accessibilityLabel("View image full screen")
                            } else {
                                Label("Image", systemImage: "photo")
                            }
                        default:
                            textContent
                        }
                    }
                    if attachment {
                        Label(
                            available ? "On this device" : availabilityLabel,
                            systemImage: available ? "internaldrive" : "icloud.and.arrow.down"
                        )
                        if liveItem.keptOffline {
                            Label("Kept offline", systemImage: "checkmark.circle.fill")
                                .foregroundStyle(UniSyncTokens.color("status.success.fg", effectiveScheme))
                                .accessibilityIdentifier("detail.keptOfflineBadge")
                        }
                        if let w = item.imageWidth, let h = item.imageHeight, w > 0, h > 0 {
                            LabeledContent("Dimensions", value: "\(w) × \(h)")
                                .monospacedDigit()
                        }
                        if let bytes = item.byteSize {
                            LabeledContent(
                                "Size",
                                value: ByteCountFormatter.string(fromByteCount: Int64(bytes), countStyle: .file)
                            )
                            .monospacedDigit()
                        }
                    }
                } footer: {
                    if attachment {
                        Text(attachmentFooterText)
                    }
                }
                .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))

                // Stays in place while the text loads, so the page does not move.
                if store.nativeReady {
                    ClipSpaceControls(itemID: item.id) { dismiss() }
                        .disabled(hasUnsavedChanges || operation != nil)
                    Section("Workspace") {
                        SyncClipMenu(itemID: item.id)
                        Button("Send to Team") { sharingWithTeam = true }
                        NavigationLink("Copied Stack") {
                            CopiedStackView(initialIDs: [item.id.uuidString]).navigationTitle("Copied Stack")
                        }
                    }
                    .disabled(hasUnsavedChanges || operation != nil)
                    .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))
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
                        if liveItem.isHeldAboveSizeLimit(localDeviceId: store.currentLocalDeviceID, downloadPolicy: store.activeClipboardPolicy) {
                            let suggested = ClipboardDownloadPolicy.formatLimit(liveItem.nextSuggestedSizeLimitBytes)
                            Button("Raise Download Limit to \(suggested)", systemImage: "arrow.up.circle") {
                                store.raiseAutoSyncLimit(to: liveItem.nextSuggestedSizeLimitBytes)
                            }
                        }
                        if item.type == .file {
                            Button("Open", systemImage: "doc.text.magnifyingglass") { operation = .open }
                                .accessibilityIdentifier("detail.openFile")
                        } else {
                            Button("View Full Screen", systemImage: "arrow.up.left.and.arrow.down.right") { operation = .viewImage }
                            Button("Extract Text", systemImage: "text.viewfinder") { operation = .recognise }
                        }
                        Button("Save to Files", systemImage: "folder") { operation = .save }
                        Button("Share", systemImage: "square.and.arrow.up") { operation = .share }
                    }
                    .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))
                    .disabled(operation != nil || store.keepingOfflineIDs.contains(item.id))
                }

                if let ocr = recognition ?? item.ocrText, !ocr.isEmpty || recognition != nil {
                    Section("Extracted text") {
                        if ocr.isEmpty {
                            Text("No text found in this image.").foregroundStyle(.secondary)
                        } else {
                            Text(ocr).textSelection(.enabled)
                            Button("Copy Text", systemImage: "doc.on.doc") { copyText(ocr) }
                        }
                    }
                    .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))
                }

                if let operation {
                    Section {
                        ProgressView(operation.progressLabel)
                    }
                    .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))
                } else if store.keepingOfflineIDs.contains(item.id) {
                    Section {
                        ProgressView("Saving for offline use…")
                    }
                    .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))
                }

                if let activeError {
                    Section {
                        Text(activeError)
                            .foregroundStyle(UniSyncTokens.color("status.danger.fg", effectiveScheme))
                            .accessibilityLabel("Error: \(activeError)")
                    }
                    .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))
                }

                if !item.resolvedDetectedEntities.isEmpty && !item.isOtp {
                    Section("Detected Entities") {
                        DetectedEntityActionsBar(
                            entities: item.resolvedDetectedEntities,
                            onCopy: { value, toast in
                                copyText(value, toastMessage: toast, promoteItemID: item.id)
                            },
                            onOpenURL: { url in store.whenVisible(item.id) { openURL(url) } }
                        )
                        if let jwt = item.decodedJWT() {
                            VStack(alignment: .leading, spacing: 6) {
                                LabeledContent("JWT Claims", value: jwt.summary)
                                    .font(.footnote)
                                Text(jwt.payloadJSON)
                                    .font(.system(.caption, design: .monospaced))
                                    .foregroundStyle(UniSyncTokens.color("code.fg", effectiveScheme))
                                    .textSelection(.enabled)
                                    .frame(maxWidth: .infinity, alignment: .leading)
                                    .padding(8)
                                    .background(
                                        UniSyncTokens.color("code.bg", effectiveScheme),
                                        in: RoundedRectangle(cornerRadius: 8, style: .continuous)
                                    )
                                Button("Copy Decoded Payload", systemImage: "doc.on.doc") {
                                    copyText(jwt.payloadJSON, toastMessage: "Copied JWT Payload", promoteItemID: item.id)
                                }
                                .frame(minHeight: 44)
                            }
                        } else if let json = ClipJSON.parsed(item) {
                            VStack(alignment: .leading, spacing: 6) {
                                LabeledContent("JSON Structure", value: json.summary)
                                    .font(.footnote)
                                Text(json.pretty)
                                    .font(.system(.caption, design: .monospaced))
                                    .foregroundStyle(UniSyncTokens.color("code.fg", effectiveScheme))
                                    .textSelection(.enabled)
                                    .frame(maxWidth: .infinity, alignment: .leading)
                                    .padding(8)
                                    .background(
                                        UniSyncTokens.color("code.bg", effectiveScheme),
                                        in: RoundedRectangle(cornerRadius: 8, style: .continuous)
                                    )
                                Button("Copy Pretty JSON", systemImage: "curlybraces") {
                                    copyText(json.pretty, toastMessage: "Copied Pretty JSON", promoteItemID: item.id)
                                }
                                .frame(minHeight: 44)
                            }
                        }
                    }
                    .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))
                }

                if item.type == .url {
                    Section("Link Actions") {
                        if let title = liveItem.urlTitle, !title.isEmpty {
                            Text(verbatim: title).font(.headline).lineLimit(3)
                        }
                        if item.hasCleanableTrackingURL, let clean = item.cleanURLString {
                            VStack(alignment: .leading, spacing: 4) {
                                Text("Tracking parameters detected")
                                    .font(.caption.weight(.semibold))
                                    .foregroundStyle(appearance.accent.fg(for: effectiveScheme))
                                Text(clean)
                                    .font(.system(.footnote, design: .monospaced))
                                    .foregroundStyle(.secondary)
                                    .textSelection(.enabled)
                            }
                            Button("Copy Clean URL", systemImage: "sparkles") {
                                copyText(clean, toastMessage: "Copied Clean URL", promoteItemID: item.id)
                            }
                            .frame(minHeight: 44)
                        }
                        if let clean = item.cleanURLString, let url = URL(string: clean) {
                            Button("Open in Browser", systemImage: "safari") {
                                store.whenVisible(item.id) { openURL(url) }
                            }
                            .frame(minHeight: 44)
                        }
                    }
                    .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))
                }

                tagsSection
                    .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))

                Section {
                    if item.isOtp {
                        Button {
                            store.copyAndBurnOtp(liveItem)
                            dismiss()
                        } label: {
                            Label("Copy & Burn", systemImage: "bolt.fill")
                                .frame(maxWidth: .infinity)
                        }
                        .buttonStyle(UniSyncProminentButtonStyle(accent: appearance.accent, schemeOverride: effectiveScheme, fullWidth: true))

                        Button("Copy Only", systemImage: "doc.on.doc") {
                            store.copyOtp(liveItem)
                            if store.otpConfig.burnAfterPaste { dismiss() }
                        }
                        .frame(minHeight: 44)

                        Button("Burn Code Now", systemImage: "flame.fill", role: .destructive) {
                            store.burnOtp(liveItem)
                            dismiss()
                        }
                        Menu("Not a Code", systemImage: "hand.raised.slash") {
                            NotACodeButtons {
                                store.dismissOtp(liveItem, suppressSender: $0)
                                dismiss()
                            }
                        }
                    } else {
                        Button {
                            if item.type == .richHtml && richFormatMode == .plain {
                                store.copyPlainText(editing ? item : liveItem)
                            } else {
                                store.copy(editing ? item : liveItem)
                            }
                        } label: {
                            Label(
                                item.type == .richHtml
                                    ? (richFormatMode == .plain ? "Copy Plain Text" : "Copy Formatted")
                                    : "Copy \(item.type.title)",
                                systemImage: "doc.on.doc"
                            )
                            .frame(maxWidth: .infinity)
                        }
                        .buttonStyle(UniSyncProminentButtonStyle(accent: appearance.accent, schemeOverride: effectiveScheme, fullWidth: true))

                        if item.type == .richHtml {
                            Button("Copy Plain Text", systemImage: "text.alignleft") {
                                store.copyPlainText(editing ? item : liveItem)
                            }
                        }

                        if !attachment && editing {
                            Button("Share", systemImage: "square.and.arrow.up") {
                                store.whenVisible(item.id) { presentActivityController(items: [item.text]) }
                            }
                        }
                        Button((store.nativeMode ? liveItem.pinned : item.pinned) ? "Unpin" : "Pin", systemImage: "pin") {
                            if store.nativeMode { store.togglePin(liveItem) } else { item.pinned.toggle() }
                        }
                        Button("Remove", systemImage: "trash", role: .destructive) {
                            store.delete(liveItem)
                            dismiss()
                        }
                        .disabled(store.nativeMode && !store.nativeReady)
                    }
                }
                .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))

                Section("Delivered to") {
                    let breakdown = store.peerReceiptBreakdown(for: liveItem)
                    ForEach(breakdown) { entry in
                        HStack(spacing: 10) {
                            Image(systemName: entry.platformSymbol)
                                .font(.subheadline)
                                .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                                .frame(width: 24)
                                .accessibilityHidden(true)
                            VStack(alignment: .leading, spacing: 2) {
                                Text(entry.name)
                                    .font(.subheadline.weight(.medium))
                                Text(entry.isSelf ? "This device" : "\(entry.platform) · \(entry.transportTitle)")
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                            }
                            Spacer()
                            UniSyncPill(
                                text: entry.status.label,
                                symbol: entry.status.symbol,
                                variant: entry.status == .origin ? .accent
                                    : entry.status == .cached ? .status("online")
                                    : entry.status == .onDemand ? .status("attention")
                                    : .neutral
                            )
                        }
                    }
                }
                .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))

                Section("Source") {
                    LabeledContent("Device", value: item.sourceDevice)
                    if let app = item.sourceApp { LabeledContent("App", value: app) }
                    LabeledContent("Captured", value: item.createdAt.formatted())
                        .monospacedDigit()
                    if liveItem.updatedAt.timeIntervalSince(item.createdAt) > 1 {
                        LabeledContent("Last copied", value: liveItem.updatedAt.formatted())
                            .monospacedDigit()
                    }
                }
                .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))
            }
            .scrollContentBackground(.hidden)
            .background(UniSyncTokens.color("surface.canvas", effectiveScheme))
            .navigationTitle("\(item.type.title) details")
            .navigationBarTitleDisplayMode(.inline)
            .sheet(isPresented: $sharingWithTeam) {
                NavigationStack { ShareSheetView(ids: [item.id], destination: .teams, source: item) }
                    .tint(appearance.accent.fg(for: effectiveScheme))
            }
            .toolbar {
                if hasUnsavedChanges || !store.nativeMode {
                    ToolbarItem(placement: .cancellationAction) { Button("Cancel") {
                        if hasUnsavedChanges { confirmingDiscard = true } else { dismiss() }
                    } }
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button(hasUnsavedChanges || !store.nativeMode ? "Save" : "Done") {
                        if hasUnsavedChanges || !store.nativeMode {
                            addTypedTag()
                            store.update(item, originalText: fullText ?? liveItem.text)
                        }
                        dismiss()
                    }
                }
            }
            .confirmationDialog("Discard changes?", isPresented: $confirmingDiscard, titleVisibility: .visible) {
                Button("Discard Changes", role: .destructive) { dismiss() }
                Button("Keep Editing", role: .cancel) {}
            }
            .onAppear {
                store.refreshDeliveryStatus(for: item.id)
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
            .fullScreenCover(isPresented: $showingImage) {
                if let original { ImageDetailView(image: original) }
            }
        }
        .modifier(SpaceChangeCover(itemID: item.id, onCover: {
            showingImage = false
            previewURL = nil
            sharingWithTeam = false
            systemScreen?.dismiss(animated: false)
            systemScreen = nil
        }, close: { dismiss() }))
        .modifier(ToastOverlay())
        .interactiveDismissDisabled(hasUnsavedChanges)
    }

    private func addTypedTag() {
        let clean = typedTag
        if !clean.isEmpty && !item.tags.contains(clean) { item.tags.append(clean) }
        tag = ""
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
        guard let policy = store.activeClipboardPolicy else {
            return "Use Download or Keep Offline to retrieve the original while the clipboard rule is unavailable."
        }
        if !store.canAutoDownload(liveItem) {
            switch policy.mode {
            case .off:
                return "Automatic clipboard download is off. Use Download or Keep Offline to retrieve the original from \(item.sourceDevice)."
            case .textOnly:
                return "Clipboard sync is set to text and links only. Use Download or Keep Offline to retrieve this attachment."
            case .sizeLimit:
                guard let bytes = liveItem.byteSize, bytes >= 0, !policy.isUnlimited else {
                    return "Attachment size unavailable. Use Download or Keep Offline to retrieve it."
                }
                return "This item exceeds your \(ClipboardDownloadPolicy.formatLimit(policy.limitBytes)) auto-download limit. Keep \(item.sourceDevice) online and tap Download or Keep Offline."
            }
        }
        return "Keep \(item.sourceDevice) online while UniSync retrieves the original."
    }

    @ViewBuilder private var textContent: some View {
        if item.type == .color, let color = ParsedColor(fullText ?? item.text) {
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .fill(color.color)
                .frame(height: 96)
                .overlay(
                    RoundedRectangle(cornerRadius: 12, style: .continuous)
                        .stroke(UniSyncTokens.color("border.default", effectiveScheme), lineWidth: 1)
                )
            HStack {
                let onWhite = color.contrastRatio(againstWhite: true)
                let onBlack = color.contrastRatio(againstWhite: false)
                Text(String(format: "On white %.1f:1%@", onWhite, onWhite >= 4.5 ? " · AA" : ""))
                    .font(.caption.monospacedDigit())
                    .foregroundStyle(.secondary)
                Spacer()
                Text(String(format: "On black %.1f:1%@", onBlack, onBlack >= 4.5 ? " · AA" : ""))
                    .font(.caption.monospacedDigit())
                    .foregroundStyle(.secondary)
            }
            ForEach([color.hex, color.oklch, color.rgb, color.hsl, "--color-token: \(color.hex);"], id: \.self) { value in
                Button(value) { copyText(value, promoteItemID: item.id) }
                    .font(.system(.body, design: .monospaced))
                    .frame(minHeight: 44)
            }
        }
        if item.type == .richHtml {
            Picker("Format", selection: $richFormatMode) {
                ForEach(RichDisplayMode.allCases) { mode in
                    Text(mode.rawValue).tag(mode)
                }
            }
            .pickerStyle(.segmented)
            .accessibilityIdentifier("detail.richFormatPicker")
            if richFormatMode == .formatted {
                Text("Rich HTML / RTF formatting is preserved when copying to compatible apps.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
        }
        if editing {
            TextEditor(text: $item.text)
                .frame(minHeight: 120)
                .font(item.type == .code ? .system(.body, design: .monospaced) : .body)
        } else {
            if fullText == nil { Text("Preview").font(.caption).foregroundStyle(.secondary) }
            Text(fullText ?? item.text)
                .textSelection(.enabled)
                .font(item.type == .code ? .system(.body, design: .monospaced) : .body)
            if fullText == nil && operation == nil {
                Button("Load Full Text") { operation = .readText }
                    .frame(minHeight: 44)
            }
        }
    }

    @ViewBuilder
    private func otpDetailContent(_ otp: OtpInfo) -> some View {
        TimelineView(.periodic(from: .now, by: 1)) { context in
            let masked = store.isOtpMasked(liveItem)
            let countdown = liveItem.formattedOtpCountdown(at: context.date)
            VStack(alignment: .leading, spacing: 10) {
                HStack {
                    Text(otp.displayServiceName)
                        .font(.headline)
                    Spacer()
                    if let countdown {
                        Label(countdown, systemImage: "timer")
                            .font(.subheadline.weight(.semibold).monospacedDigit())
                            .foregroundStyle(UniSyncTokens.color("status.info.fg", effectiveScheme))
                    }
                }
                HStack {
                    Text(masked ? otp.maskedDisplayCode : otp.formattedDisplayCode)
                        .font(.system(.largeTitle, design: .monospaced).weight(.bold))
                        .tracking(2)
                        .textSelection(.enabled)
                    Spacer()
                    Button {
                        store.toggleRevealOtp(liveItem)
                    } label: {
                        Image(systemName: masked ? "eye" : "eye.slash")
                            .frame(minWidth: 44, minHeight: 44)
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(masked ? "Reveal code" : "Mask code")
                }
                if let sender = otp.senderLabel, !sender.isEmpty {
                    LabeledContent("Sender", value: sender)
                }
                if let domain = otp.domainHint, !domain.isEmpty {
                    LabeledContent("Domain", value: domain)
                }
            }
            .padding(.vertical, 4)
        }
    }

    private var tagsSection: some View {
        Section("Tags") {
            ForEach(item.tags, id: \.self) { existing in
                HStack {
                    Text(existing)
                    Spacer()
                    Button("Remove \(existing)", systemImage: "xmark.circle") {
                        item.tags.removeAll { $0 == existing }
                    }
                    .labelStyle(.iconOnly)
                    .frame(minWidth: 44, minHeight: 44)
                }
            }
            HStack {
                TextField("Add tag", text: $tag)
                Button("Add") { addTypedTag() }
                .frame(minWidth: 44, minHeight: 44)
            }
        }
    }

    private func perform(_ action: DetailAction) async throws {
        switch action {
        case .readText:
            let text = try await store.fullText(item)
            try await store.requireVisible(item.id)
            fullText = text
            item.text = text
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
            try await store.requireVisible(item.id)
            if action == .recognise {
                let text = try await Task.detached(priority: .userInitiated) { try ClipboardImageOCR.recognise(data) }.value
                try await store.requireVisible(item.id)
                recognition = text
                if !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                    store.saveOcrText(for: item.id, text: text)
                }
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
            try await store.requireVisible(item.id)
            switch action {
            case .open:
                previewURL = attachments.first
            case .save:
                presentDocumentExporter(urls: attachments)
            case .share:
                presentActivityController(items: attachments)
            default:
                break
            }
        }
    }

    private func copyText(_ value: String, toastMessage: String = "Copied", promoteItemID: UUID? = nil) {
        Task {
            do {
                let expiration = try await store.clipboardExpiration(of: item)
                try await store.requireVisible(item.id)
                store.writeLocalText(
                    value, expirationDate: expiration,
                    toastMessage: toastMessage, promoteItemID: promoteItemID
                )
            } catch {
                dismiss()
            }
        }
    }

    private func presentDocumentExporter(urls: [URL]) {
        #if canImport(UIKit)
        guard let host = Self.topViewController() else { return }
        let picker = UIDocumentPickerViewController(forExporting: urls, asCopy: true)
        host.present(picker, animated: true)
        systemScreen = picker
        #endif
    }

    private func presentActivityController(items: [Any]) {
        #if canImport(UIKit)
        guard let host = Self.topViewController() else { return }
        let activity = UIActivityViewController(activityItems: items, applicationActivities: nil)
        if let popover = activity.popoverPresentationController {
            popover.sourceView = host.view
            popover.sourceRect = CGRect(x: host.view.bounds.midX, y: host.view.bounds.midY, width: 1, height: 1)
            popover.permittedArrowDirections = []
        }
        host.present(activity, animated: true)
        systemScreen = activity
        #endif
    }

    #if canImport(UIKit)
    private static func topViewController() -> UIViewController? {
        let scene = UIApplication.shared.connectedScenes
            .compactMap { $0 as? UIWindowScene }
            .first { $0.activationState == .foregroundActive }
        var controller = scene?.windows.first(where: \.isKeyWindow)?.rootViewController
        while let presented = controller?.presentedViewController {
            controller = presented
        }
        return controller
    }
    #endif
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
                        .frame(minHeight: 44)
                }
                .padding()
            } else {
                ProgressView("Preparing to share…")
            }
        }
        .presentationDetents([.medium, .large])
        .task {
            guard shareItems.isEmpty, errorText == nil else { return }
            do {
                if item.type == .file || item.type == .image {
                    let urls = try await store.prepareAttachments(item)
                    try await store.requireVisible(item.id)
                    guard !urls.isEmpty else { throw CocoaError(.fileNoSuchFile) }
                    shareItems = urls
                } else {
                    let text = try await store.fullText(item)
                    try await store.requireVisible(item.id)
                    shareItems = [text]
                }
            } catch { if !Task.isCancelled { errorText = error.localizedDescription } }
        }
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
