import ImageIO
import SwiftUI
import UIKit
import UniformTypeIdentifiers

private struct InboxEntry: Decodable, Identifiable {
    let id: String
    let title: String
    let kind: String
    let bytes: Int64
    let sensitive: Bool
    let read: Bool?
    let saved: Bool?

    var label: String { title.isEmpty ? (sensitive ? "Sensitive item" : kind) : title }
    var metadata: String { "\(kind) · \(ByteCountFormatter.string(fromByteCount: bytes, countStyle: .file))" }
}

private struct InboxDelivery: Decodable, Identifiable {
    let id: String
    let teamId: String
    let team: String
    let sender: String
    let device: String
    let time: Double
    let expires: Double?
    let note: String?
    let items: [InboxEntry]?
    let status: String?
    let count: Int?
    let accepted: Int?
    let bytes: Int64?
    let receipt: String?

    var entries: [InboxEntry] { items ?? [] }
    var date: Date { Date(timeIntervalSince1970: time / 1000) }
    var statusLabel: String {
        switch status {
        case "accepted_verified": "Received"
        case "streaming": "Receiving"
        case "awaiting_consent": "Waiting for them to accept"
        default: (status ?? "").replacingOccurrences(of: "_", with: " ").capitalized
        }
    }

    func arguments(for entry: InboxEntry) -> [String: Any] {
        ["dispatchId": id, "teamId": teamId, "itemId": entry.id]
    }

    var offerArguments: [String: Any] {
        ["dispatchId": id, "teamId": teamId, "offeredAt": Int64(time)]
    }

    func matches(_ other: InboxDelivery) -> Bool {
        id == other.id && teamId == other.teamId && time == other.time
    }
}

private struct InboxSnapshot: Decodable {
    var offers: [InboxDelivery]?
    var bundles: [InboxDelivery]?
    var history: [InboxDelivery]?
    var canPromote: Bool?

    var teams: [InboxDelivery] {
        var seen = Set<String>()
        return ((offers ?? []) + (bundles ?? []) + (history ?? [])).filter { seen.insert($0.teamId).inserted }
    }
}

private struct InboxDetail: Identifiable {
    let delivery: InboxDelivery
    let entry: InboxEntry
    let content: [String: Any]
    let image: UIImage?
    var id: String { entry.id }

    nonisolated static func clipboardImage(_ encoded: String) -> (data: Data, type: String)? {
        guard let bytes = Data(base64Encoded: encoded),
              let source = CGImageSourceCreateWithData(bytes as CFData, nil),
              CGImageSourceGetCount(source) > 0,
              let type = CGImageSourceGetType(source),
              UTType(type as String)?.conforms(to: .image) == true else { return nil }
        return (bytes, type as String)
    }

    // ImageIO downsamples while decoding, even when the sender supplied no thumbnail.
    nonisolated static func preview(_ encoded: String) -> UIImage? {
        guard let bytes = Data(base64Encoded: encoded),
              let source = CGImageSourceCreateWithData(bytes as CFData, nil) else { return nil }
        let options: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceThumbnailMaxPixelSize: 1200,
        ]
        guard let image = CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary) else { return nil }
        return UIImage(cgImage: image)
    }
}

struct TeamInboxView: View {
    @EnvironmentObject private var store: UniSyncStore
    @EnvironmentObject private var appearance: UniSyncAppearance
    @Environment(\.colorScheme) private var scheme
    @Environment(\.scenePhase) private var phase
    @State private var history = false
    @State private var teamID: String?
    @State private var snapshot = InboxSnapshot()
    @State private var inspected: InboxDelivery?
    @State private var detail: InboxDetail?
    @State private var busy = false
    @State private var loading = true
    @State private var failed = false
    @State private var revision = 0
    #if DEBUG && targetEnvironment(simulator)
    @State private var completedLoadsForUITests = 0
    #endif
    @State private var action: Task<Void, Never>?
    @State private var saveBundle: InboxDelivery?
    @State private var confirmSave = false
    @State private var confirmDismiss = false
    @State private var actionError: String?

    private var effectiveScheme: ColorScheme { appearance.effectiveScheme(for: scheme) }
    private var selectedTeam: String? {
        snapshot.teams.first(where: { $0.teamId == teamID })?.teamId
    }

    private func visible(_ deliveries: [InboxDelivery]?) -> [InboxDelivery] {
        let selected = selectedTeam
        return (deliveries ?? []).filter { selected == nil || $0.teamId == selected }
    }

    var body: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 14) {
                if store.nativeReady {
                    controls
                    if failed {
                        Label("Couldn’t refresh your inbox. Try again.", systemImage: "exclamationmark.circle")
                            .foregroundStyle(.secondaryText)
                    }
                    if history { pastTransfers } else { inbox }
                } else if store.nativeState == .failed || !store.nativeMode {
                    Label("Team inbox is unavailable while UniSync is offline.", systemImage: "network.slash")
                } else {
                    ProgressView("Connecting to team inbox…")
                }
            }
            .padding(16)
        }
        .background(UniSyncTokens.color("surface.canvas", effectiveScheme))
        .refreshable { await load() }
        .onChange(of: history) {
            teamID = nil
            inspected = nil
            snapshot = InboxSnapshot()
            loading = true
            revision += 1
        }
        .onChange(of: store.workspaceSummary) { revision += 1 }
        .onChange(of: store.nativeReady) { _, ready in
            if ready { loading = true; failed = false }
            revision += 1
        }
        .onChange(of: phase) {
            if phase != .active {
                action?.cancel()
                detail = nil
                inspected = nil
                saveBundle = nil
                confirmSave = false
                confirmDismiss = false
            }
            revision += 1
        }
        .onDisappear { action?.cancel() }
        .task(id: revision) {
            while !Task.isCancelled && phase == .active && store.nativeReady {
                await load()
                let expiry = ((snapshot.offers ?? []) + (snapshot.bundles ?? [])).compactMap(\.expires).min()
                let remaining = expiry.map { $0 / 1000 - Date().timeIntervalSince1970 } ?? 30
                let interval = failed || detail != nil || inspected != nil ? 8.0 : 30.0
                do { try await Task.sleep(for: .seconds(max(1, min(interval, remaining)))) } catch { break }
            }
        }
        .task(id: openExpiry) {
            guard let openExpiry else { return }
            do { try await Task.sleep(for: .seconds(max(0, openExpiry / 1000 - Date().timeIntervalSince1970))) } catch { return }
            hideExpired()
        }
        .sheet(item: $detail) { shown in
            if let current = detail, current.id == shown.id, phase == .active {
                inspector(current)
                    .presentationDetents([.medium, .large])
                    .presentationDragIndicator(.visible)
            }
        }
        .alert("Save all to Personal?", isPresented: Binding(
            get: { saveBundle != nil }, set: { if !$0 { saveBundle = nil } }
        ), presenting: saveBundle) { delivery in
            Button("Save all") { save(delivery, entries: delivery.entries.filter { $0.saved != true }) }
            Button("Cancel", role: .cancel) {}
        } message: { _ in
            Text("These items will enter your personal history and may sync to paired devices.")
        }
    }

    /// When the first open preview runs out. The list only reloads every few seconds.
    private var openExpiry: Double? {
        [detail?.delivery.expires, inspected?.expires].compactMap(\.self).min()
    }

    private func hideExpired() {
        let now = Date().timeIntervalSince1970 * 1000
        if let expires = detail?.delivery.expires, expires <= now {
            detail = nil
            confirmSave = false
            confirmDismiss = false
        }
        if let expires = inspected?.expires, expires <= now { inspected = nil }
    }

    private var controls: some View {
        VStack(alignment: .leading, spacing: 10) {
            Picker("Team inbox", selection: $history) {
                Text("Inbox").tag(false)
                Text("History").tag(true)
            }
            .pickerStyle(.segmented)
            .disabled(busy)
            HStack {
                Label(history ? "Recent incoming transfers, including declined offers."
                              : "Accepting keeps items here. Only Copy or Save moves them out.",
                      systemImage: history ? "clock" : "lock.shield")
                    .font(.footnote)
                    .foregroundStyle(.secondaryText)
                Spacer()
                if loading || busy {
                    ProgressView()
                } else {
                    Button { loading = true; revision += 1 } label: {
                        Image(systemName: "arrow.clockwise").frame(width: 44, height: 44)
                    }
                    .accessibilityLabel("Refresh team inbox")
                    .accessibilityIdentifier("inbox.refresh")
                    #if DEBUG && targetEnvironment(simulator)
                    .accessibilityValue("\(store.engineStartsForUITests):\(completedLoadsForUITests)")
                    #endif
                }
            }
            if snapshot.teams.count > 1 {
                Menu {
                    Button("All teams") { teamID = nil }
                    ForEach(snapshot.teams, id: \.teamId) { delivery in
                        Button(delivery.team) { teamID = delivery.teamId }
                    }
                } label: {
                    Label(snapshot.teams.first { $0.teamId == teamID }?.team ?? "All teams",
                          systemImage: "line.3.horizontal.decrease.circle")
                        .font(.subheadline.weight(.medium))
                }
            }
        }
    }

    @ViewBuilder private var inbox: some View {
        let offers = visible(snapshot.offers)
        let bundles = visible(snapshot.bundles)
        if offers.isEmpty && bundles.isEmpty && !loading && !failed {
            ContentUnavailableView("You’re all caught up", systemImage: "tray",
                description: Text("Items your teammates send to this device will appear here.").foregroundStyle(.secondaryText))
        }
        if !offers.isEmpty {
            Text("Awaiting your decision · \(offers.count)").font(.headline)
            ForEach(offers) { offer in
                let revealed = inspected?.matches(offer) == true
                InboxOfferCard(offer: revealed ? (inspected ?? offer) : offer, revealed: revealed) {
                    inspect(offer)
                } respond: { ids in
                    respond(offer, ids: ids)
                }
                .id("\(offer.teamId)-\(offer.id)-\(Int64(offer.time))")
                .disabled(busy)
            }
        }
        if !bundles.isEmpty {
            let unread = bundles.flatMap(\.entries).filter { $0.read == false }.count
            Text("Received · \(unread) unread").font(.headline)
            ForEach(bundles) { delivery in
                SectionCard {
                    VStack(alignment: .leading, spacing: 10) {
                        InboxDeliveryHeader(delivery: delivery)
                        ForEach(delivery.entries) { entry in
                            Divider()
                            Button { view(delivery, entry) } label: {
                                HStack(spacing: 10) {
                                    Image(systemName: entry.sensitive ? "lock.shield" : icon(for: entry.kind))
                                        .foregroundStyle(.tint)
                                    VStack(alignment: .leading, spacing: 4) {
                                        Text(entry.label).font(.subheadline.weight(.medium)).lineLimit(2)
                                        Text(entry.metadata).font(.caption).foregroundStyle(.secondaryText)
                                    }
                                    Spacer()
                                    if entry.saved == true {
                                        UniSyncPill(text: "Saved", variant: .status("online"))
                                    } else if entry.read == false {
                                        UniSyncPill(text: "Unread", variant: .accent)
                                    }
                                    if entry.sensitive { Text("Inspect").font(.caption).foregroundStyle(.tint) }
                                    else { Image(systemName: "chevron.right").font(.caption).foregroundStyle(.secondaryText) }
                                }
                                .frame(minHeight: 44)
                                .contentShape(Rectangle())
                            }
                            .buttonStyle(.plain)
                            .contextMenu {
                                if entry.read == false {
                                    Button("Mark as read", systemImage: "checkmark") {
                                        perform {
                                            _ = try await MobileWorkspace.request("inbox.read", delivery.arguments(for: entry))
                                            store.showToast("Marked as read")
                                        }
                                    }
                                }
                            }
                        }
                        let unsaved = delivery.entries.filter { $0.saved != true }
                        if snapshot.canPromote == true && unsaved.count > 1 && !unsaved.contains(where: \.sensitive) {
                            Button("Save all to Personal") { saveBundle = delivery }
                                .buttonStyle(UniSyncSecondaryButtonStyle(schemeOverride: effectiveScheme, fullWidth: true))
                        }
                    }
                }
                .disabled(busy)
            }
        }
    }

    @ViewBuilder private var pastTransfers: some View {
        let records = visible(snapshot.history)
        if records.isEmpty && !loading && !failed {
            ContentUnavailableView("No transfers yet", systemImage: "clock")
        }
        ForEach(records) { delivery in
            SectionCard {
                VStack(alignment: .leading, spacing: 8) {
                    InboxDeliveryHeader(delivery: delivery)
                    UniSyncPill(text: delivery.statusLabel, variant: delivery.status == "accepted_verified" ? .status("online") : .neutral)
                    let size = ByteCountFormatter.string(fromByteCount: delivery.bytes ?? 0, countStyle: .file)
                    if delivery.status == "accepted_verified" {
                        Text("\(delivery.accepted ?? 0) of \(delivery.count ?? 0) received · \(size) offered")
                    } else {
                        Text("\(delivery.count ?? 0) offered · \(size)")
                    }
                }
                .font(.footnote)
            }
        }
    }

    private func inspector(_ shown: InboxDetail) -> some View {
        let entry = shown.entry
        return ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                HStack {
                    Text(entry.metadata).font(.headline)
                    Spacer()
                    Button("Done") { detail = nil }
                }
                InboxDeliveryHeader(delivery: shown.delivery)
                if entry.sensitive { UniSyncPill(text: "Sensitive item", symbol: "lock.shield", variant: .status("attention")) }
                if let note = shown.content["note"] as? String, !note.isEmpty {
                    Text(verbatim: note).font(.subheadline)
                }
                if let image = shown.image {
                    Image(uiImage: image).resizable().scaledToFit().frame(maxWidth: .infinity, maxHeight: 360)
                        .accessibilityLabel("Shared image")
                } else if shown.content["image"] != nil {
                    Text("This image can’t be previewed on this device.").foregroundStyle(.secondaryText)
                }
                if let notice = shown.content["notice"] as? String { Text(notice).foregroundStyle(.secondaryText) }
                if let text = shown.content["text"] as? String ?? shown.content["preview"] as? String ?? shown.content["ocr"] as? String {
                    Text(verbatim: text)
                        .font((shown.content["code"] as? Bool) == true ? .body.monospaced() : .body)
                }
                if let actionError { Text(actionError).font(.footnote).foregroundStyle(UniSyncTokens.color("status.danger.fg", effectiveScheme)) }
                if busy { ProgressView() }
                if shown.content["canCopy"] as? Bool == true {
                    Button { copy(shown) } label: {
                        Label(entry.kind == "Image" ? "Copy image" : (entry.kind == "File" ? "Copy file names" : "Copy text"),
                              systemImage: "doc.on.doc")
                    }
                    .buttonStyle(UniSyncProminentButtonStyle(accent: appearance.accent, schemeOverride: effectiveScheme, fullWidth: true))
                }
                if entry.saved != true && snapshot.canPromote != true {
                    Text("Personal is unavailable in this space or on this device.")
                        .font(.footnote).foregroundStyle(.secondaryText)
                } else {
                    Button(entry.saved == true ? "Saved" : "Save to Personal") { confirmSave = true }
                        .accessibilityIdentifier("inbox.saveToPersonal")
                        .buttonStyle(UniSyncSecondaryButtonStyle(schemeOverride: effectiveScheme, fullWidth: true))
                        .disabled(entry.saved == true)
                        .alert("Save to Personal?", isPresented: $confirmSave) {
                            Button("Save") { save(shown.delivery, entries: [entry]) }
                            Button("Cancel", role: .cancel) {}
                        } message: {
                            Text("This item will enter your personal history and may sync to paired devices.")
                        }
                }
                Button("Dismiss from inbox", role: .destructive) { confirmDismiss = true }
                    .frame(maxWidth: .infinity, minHeight: 44)
                    .alert("Dismiss from inbox?", isPresented: $confirmDismiss) {
                        Button("Dismiss", role: .destructive) {
                            perform {
                                _ = try await MobileWorkspace.request("inbox.dismiss", shown.delivery.arguments(for: entry))
                                detail = nil
                                store.showToast("Dismissed from team inbox")
                            }
                        }
                        Button("Cancel", role: .cancel) {}
                    } message: { Text("Saved copies will stay in Personal.") }
            }
            .padding(20)
            .disabled(busy)
        }
        .themedForm()
        .tint(appearance.accent.fg(for: effectiveScheme))
    }

    private func icon(for kind: String) -> String {
        switch kind {
        case "Image": "photo"
        case "File": "doc"
        case "Url": "link"
        case "Color": "paintpalette"
        default: "doc.text"
        }
    }

    private func load() async {
        guard !busy, phase == .active, store.nativeReady else { return }
        let generation = revision
        do {
            let value = try await MobileWorkspace.request(history ? "inbox.history" : "inbox.list")
            guard !Task.isCancelled, generation == revision, !busy, phase == .active else { return }
            snapshot = try JSONDecoder().decode(InboxSnapshot.self, from: JSONSerialization.data(withJSONObject: value))
            if let inspected, snapshot.offers?.contains(where: { $0.matches(inspected) }) != true {
                self.inspected = nil
            }
            if let shown = detail {
                if let delivery = snapshot.bundles?.first(where: { $0.matches(shown.delivery) }),
                   let entry = delivery.entries.first(where: { $0.id == shown.id && $0.sensitive == shown.entry.sensitive }) {
                    detail = InboxDetail(delivery: delivery, entry: entry, content: shown.content, image: shown.image)
                } else {
                    detail = nil
                    confirmDismiss = false
                    confirmSave = false
                }
            }
            if snapshot.canPromote != true {
                saveBundle = nil
                confirmSave = false
            }
            failed = false
            #if DEBUG && targetEnvironment(simulator)
            completedLoadsForUITests += 1
            #endif
        } catch {
            guard !Task.isCancelled, generation == revision else { return }
            failed = true
            // Retain redacted rows through a refresh error, but close sensitive inspections
            // when the current membership cannot be verified.
            detail = nil
            inspected = nil
            saveBundle = nil
            confirmSave = false
            confirmDismiss = false
        }
        loading = false
    }

    static func startAction(
        in store: UniSyncStore, copying: Bool, finish: @escaping @MainActor () -> Void = {},
        _ work: @escaping @MainActor () async -> Void
    ) -> Task<Void, Never> {
        if copying {
            return store.startCopy(onFinish: finish) { _, _ in await work() }
        }
        return Task {
            defer { finish() }
            await work()
        }
    }

    private func perform(copying: Bool = false, _ work: @escaping @MainActor () async throws -> Void) {
        guard !busy else { return }
        busy = true
        actionError = nil
        action = Self.startAction(in: store, copying: copying, finish: {
            busy = false
            revision += 1
            if phase == .active { store.refresh() }
        }) {
            do { try await work() }
            catch is CancellationError { return }
            catch {
                let message = error.localizedDescription
                if detail != nil { actionError = message }
                else { store.showToast(message, symbol: "exclamationmark.circle", kind: .warning) }
            }
        }
    }

    private func inspect(_ offer: InboxDelivery) {
        if inspected?.id == offer.id { inspected = nil; return }
        perform {
            var args = offer.offerArguments
            args["reveal"] = true
            let data = try await MobileWorkspace.request("inbox.inspectOffer", args)
            try Task.checkCancellation()
            if phase == .active {
                inspected = try JSONDecoder().decode(InboxDelivery.self, from: JSONSerialization.data(withJSONObject: data))
            }
        }
    }

    private func respond(_ offer: InboxDelivery, ids: [String]?) {
        perform {
            var args = offer.offerArguments
            args["action"] = ids == nil ? "decline" : "accept"
            args["itemIds"] = ids ?? []
            _ = try await MobileWorkspace.request("inbox.respond", args)
            inspected = nil
            store.showToast(ids == nil ? "Offer declined" : "Accepted. Items appear here after verification.")
        }
    }

    private func view(_ delivery: InboxDelivery, _ entry: InboxEntry) {
        perform {
            var args = delivery.arguments(for: entry)
            args["reveal"] = entry.sensitive
            var content = try await MobileWorkspace.request("inbox.view", args)
            var image: UIImage?
            if let encoded = content["image"] as? String {
                image = await Task.detached(priority: .userInitiated) { InboxDetail.preview(encoded) }.value
                content["image"] = true // Keep the preview without retaining the full encoded data.
            }
            try Task.checkCancellation()
            guard phase == .active else { return }
            snapshot.canPromote = content["canPromote"] as? Bool
            detail = InboxDetail(delivery: delivery, entry: entry, content: content, image: image)
        }
    }

    private func save(_ delivery: InboxDelivery, entries: [InboxEntry]) {
        guard snapshot.canPromote == true else { return }
        perform {
            var missing = false
            var saved = 0
            var failure: String?
            for entry in entries {
                try Task.checkCancellation()
                var args = delivery.arguments(for: entry)
                args["consent"] = true
                args["reveal"] = entry.sensitive
                do {
                    let result = try await MobileWorkspace.request("inbox.promote", args)
                    saved += 1
                    if result["attachmentAvailable"] as? Bool == false { missing = true }
                } catch is CancellationError {
                    throw CancellationError()
                } catch {
                    failure = error.localizedDescription
                }
            }
            if let failure {
                throw SharedBridgeError(message: entries.count == 1
                    ? failure : "Saved \(saved) of \(entries.count) items. \(failure)")
            }
            detail = nil
            if missing {
                store.showToast("Saved to Personal. Some attachments are unavailable.", symbol: "exclamationmark.circle", kind: .warning)
            } else {
                store.showToast("Saved to Personal", kind: .success)
            }
        }
    }

    private func copy(_ shown: InboxDetail) {
        perform(copying: true) {
            var args = shown.delivery.arguments(for: shown.entry)
            args["consent"] = true
            args["reveal"] = shown.entry.sensitive
            let content = try await MobileWorkspace.request("inbox.copy", args)
            let payload: (data: Data, type: String)?
            if let text = content["text"] as? String, !text.isEmpty {
                payload = (Data(text.utf8), UTType.utf8PlainText.identifier)
            } else if let encoded = content["image"] as? String {
                payload = await Task.detached(priority: .userInitiated) {
                    InboxDetail.clipboardImage(encoded)
                }.value
                guard detail?.id == shown.id, phase == .active else { return }
                args["checkOnly"] = true
                let recheck = try await MobileWorkspace.request("inbox.copy", args)
                guard recheck["allowed"] as? Bool == true else { return }
            } else {
                payload = nil
            }
            try Task.checkCancellation()
            guard phase == .active, detail?.id == shown.id,
                  detail?.delivery.matches(shown.delivery) == true else { return }
            guard let payload else {
                actionError = "This item can’t be copied on this device."
                return
            }
            if let expires = shown.delivery.expires, expires <= Date().timeIntervalSince1970 * 1000 {
                detail = nil
                return
            }
            store.writeInboxClipboard(payload.data, typeIdentifier: payload.type, sensitive: shown.entry.sensitive)
            store.showToast(shown.entry.sensitive ? "Copied for one minute" : "Copied", kind: .success)
            detail = nil
        }
    }
}

private struct InboxDeliveryHeader: View {
    let delivery: InboxDelivery

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack {
                Text(delivery.sender).font(.headline).lineLimit(1)
                Spacer()
                ClipAge(date: delivery.date).font(.caption).foregroundStyle(.secondaryText)
            }
            Text("\(delivery.team) · \(delivery.device)").font(.subheadline).foregroundStyle(.tint)
            if let note = delivery.note, !note.isEmpty { Text(verbatim: note).font(.subheadline) }
            if let expires = delivery.expires {
                Text("Expires \(Date(timeIntervalSince1970: expires / 1000).formatted(date: .abbreviated, time: .shortened))")
                    .font(.caption).foregroundStyle(.secondaryText)
            }
        }
    }
}

private struct InboxOfferCard: View {
    @EnvironmentObject private var appearance: UniSyncAppearance
    @Environment(\.colorScheme) private var scheme
    let offer: InboxDelivery
    let revealed: Bool
    let inspect: () -> Void
    let respond: ([String]?) -> Void
    @State private var omitted: Set<String> = []
    @State private var confirmDecline = false

    var body: some View {
        let ids = offer.entries.map(\.id).filter { !omitted.contains($0) }
        SectionCard {
            VStack(alignment: .leading, spacing: 12) {
                InboxDeliveryHeader(delivery: offer)
                if offer.entries.contains(where: \.sensitive) {
                    Button(revealed ? "Hide sensitive previews" : "Inspect sensitive previews", action: inspect)
                        .font(.subheadline.weight(.medium))
                }
                ForEach(offer.entries) { entry in
                    Toggle(isOn: Binding(get: { !omitted.contains(entry.id) }, set: { selected in
                        if selected { omitted.remove(entry.id) } else { omitted.insert(entry.id) }
                    })) {
                        VStack(alignment: .leading, spacing: 4) {
                            Text(entry.label).font(.subheadline.weight(.medium)).lineLimit(2)
                            Text(entry.metadata + (entry.sensitive ? " · Sensitive" : ""))
                                .font(.caption).foregroundStyle(.secondaryText)
                        }
                    }
                    .frame(minHeight: 44)
                    .accessibilityIdentifier("inbox.offer.item.\(entry.id)")
                }
                HStack(spacing: 14) {
                    Button("Decline", role: .destructive) { confirmDecline = true }
                        .accessibilityIdentifier("inbox.offer.decline")
                    Button(offer.entries.count == 1 ? "Accept" : "Accept \(ids.count) of \(offer.entries.count)") {
                        respond(ids)
                    }
                    .buttonStyle(UniSyncProminentButtonStyle(accent: appearance.accent, schemeOverride: appearance.effectiveScheme(for: scheme), fullWidth: true))
                    .disabled(ids.isEmpty)
                    .accessibilityIdentifier("inbox.offer.accept")
                }
            }
        }
        .alert("Decline this offer?", isPresented: $confirmDecline) {
            Button("Decline", role: .destructive) { respond(nil) }
            Button("Cancel", role: .cancel) {}
        } message: { Text("None of these items will be received.") }
    }
}
