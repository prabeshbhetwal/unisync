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
        case "awaiting_consent": "Awaiting consent"
        default: (status ?? "").replacingOccurrences(of: "_", with: " ").capitalized
        }
    }

    func arguments(for entry: InboxEntry) -> [String: Any] {
        ["dispatchId": id, "itemId": entry.id]
    }
}

private struct InboxSnapshot: Decodable {
    var offers: [InboxDelivery]?
    var bundles: [InboxDelivery]?
    var history: [InboxDelivery]?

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
                controls
                if failed {
                    Label("Couldn’t refresh your inbox. Try again.", systemImage: "exclamationmark.circle")
                        .foregroundStyle(.secondary)
                } else if history {
                    pastTransfers
                } else {
                    inbox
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
        .onChange(of: phase) {
            if phase != .active {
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
            while !Task.isCancelled && phase == .active {
                await load()
                do { try await Task.sleep(for: .seconds(8)) } catch { break }
            }
        }
        .sheet(item: $detail) { shown in
            inspector(shown)
                .presentationDetents([.medium, .large])
                .presentationDragIndicator(.visible)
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

    private var controls: some View {
        VStack(alignment: .leading, spacing: 10) {
            Picker("Team Inbox", selection: $history) {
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
                    .foregroundStyle(.secondary)
                Spacer()
                if loading || busy {
                    ProgressView()
                } else {
                    Button { loading = true; revision += 1 } label: {
                        Image(systemName: "arrow.clockwise").frame(width: 44, height: 44)
                    }
                    .accessibilityLabel("Refresh Team Inbox")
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
        if offers.isEmpty && bundles.isEmpty && !loading {
            ContentUnavailableView("You’re all caught up", systemImage: "tray",
                description: Text("Items your teammates send to this device will appear here."))
        }
        if !offers.isEmpty {
            Text("Awaiting your decision · \(offers.count)").font(.headline)
            ForEach(offers) { offer in
                let revealed = inspected?.id == offer.id
                InboxOfferCard(offer: revealed ? (inspected ?? offer) : offer, revealed: revealed) {
                    inspect(offer)
                } respond: { ids in
                    respond(offer, ids: ids)
                }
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
                                        Text(entry.metadata).font(.caption).foregroundStyle(.secondary)
                                    }
                                    Spacer()
                                    if entry.saved == true {
                                        UniSyncPill(text: "Saved", variant: .status("online"))
                                    } else if entry.read == false {
                                        UniSyncPill(text: "Unread", variant: .accent)
                                    }
                                    if entry.sensitive { Text("Inspect").font(.caption).foregroundStyle(.tint) }
                                    else { Image(systemName: "chevron.right").font(.caption).foregroundStyle(.secondary) }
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
                        if unsaved.count > 1 && !unsaved.contains(where: \.sensitive) {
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
        if records.isEmpty && !loading {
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
                    if let receipt = delivery.receipt {
                        Text("BLAKE3 · \(receipt.prefix(16))").font(.caption.monospaced()).foregroundStyle(.secondary)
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
                if let image = shown.image {
                    Image(uiImage: image).resizable().scaledToFit().frame(maxWidth: .infinity, maxHeight: 360)
                        .accessibilityLabel("Shared image")
                } else if shown.content["image"] != nil {
                    Text("This image can’t be previewed on this device.").foregroundStyle(.secondary)
                }
                if let notice = shown.content["notice"] as? String { Text(notice).foregroundStyle(.secondary) }
                if let text = shown.content["text"] as? String ?? shown.content["preview"] as? String ?? shown.content["ocr"] as? String {
                    Text(verbatim: text)
                        .font((shown.content["code"] as? Bool) == true ? .body.monospaced() : .body)
                }
                if let actionError { Text(actionError).font(.footnote).foregroundStyle(.red) }
                if busy { ProgressView() }
                if shown.content["canCopy"] as? Bool == true {
                    Button { copy(shown) } label: {
                        Label(entry.kind == "Image" ? "Copy image" : (entry.kind == "File" ? "Copy file names" : "Copy text"),
                              systemImage: "doc.on.doc")
                    }
                    .buttonStyle(UniSyncProminentButtonStyle(accent: appearance.accent, schemeOverride: effectiveScheme, fullWidth: true))
                }
                Button(entry.saved == true ? "Saved to Personal" : "Save to Personal") { confirmSave = true }
                    .buttonStyle(UniSyncSecondaryButtonStyle(schemeOverride: effectiveScheme, fullWidth: true))
                    .disabled(entry.saved == true)
                    .alert("Save to Personal?", isPresented: $confirmSave) {
                        Button("Save") { save(shown.delivery, entries: [entry]) }
                        Button("Cancel", role: .cancel) {}
                    } message: {
                        Text("This item will enter your personal history and may sync to paired devices.")
                    }
                Button("Dismiss from inbox", role: .destructive) { confirmDismiss = true }
                    .frame(maxWidth: .infinity, minHeight: 44)
                    .alert("Dismiss from inbox?", isPresented: $confirmDismiss) {
                        Button("Dismiss", role: .destructive) {
                            perform {
                                _ = try await MobileWorkspace.request("inbox.dismiss", shown.delivery.arguments(for: entry))
                                detail = nil
                                store.showToast("Dismissed from Team Inbox")
                            }
                        }
                        Button("Cancel", role: .cancel) {}
                    } message: { Text("Saved copies will stay in Personal.") }
            }
            .padding(20)
            .disabled(busy)
        }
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
        guard !busy, phase == .active else { return }
        let generation = revision
        do {
            let value = try await MobileWorkspace.request(history ? "inbox.history" : "inbox.list")
            guard !Task.isCancelled, generation == revision, !busy, phase == .active else { return }
            snapshot = try JSONDecoder().decode(InboxSnapshot.self, from: JSONSerialization.data(withJSONObject: value))
            if let inspected, snapshot.offers?.contains(where: { $0.id == inspected.id }) != true { self.inspected = nil }
            if let detail, snapshot.bundles?.contains(where: { $0.entries.contains(where: { $0.id == detail.id }) }) != true {
                self.detail = nil
            }
            failed = false
        } catch {
            guard !Task.isCancelled, generation == revision else { return }
            failed = true
            snapshot = InboxSnapshot()
            detail = nil
            inspected = nil
        }
        loading = false
    }

    private func perform(_ work: @escaping @MainActor () async throws -> Void) {
        guard !busy else { return }
        busy = true
        actionError = nil
        action = Task { @MainActor in
            defer { busy = false; revision += 1 }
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
            let data = try await MobileWorkspace.request("inbox.inspectOffer", ["dispatchId": offer.id, "reveal": true])
            try Task.checkCancellation()
            if phase == .active {
                inspected = try JSONDecoder().decode(InboxDelivery.self, from: JSONSerialization.data(withJSONObject: data))
            }
        }
    }

    private func respond(_ offer: InboxDelivery, ids: [String]?) {
        perform {
            _ = try await MobileWorkspace.request("inbox.respond", [
                "dispatchId": offer.id, "action": ids == nil ? "decline" : "accept", "itemIds": ids ?? [],
            ])
            inspected = nil
            store.showToast(ids == nil ? "Offer declined" : "Accepted. Items appear here after verification.")
        }
    }

    private func view(_ delivery: InboxDelivery, _ entry: InboxEntry) {
        perform {
            var args = delivery.arguments(for: entry)
            args["reveal"] = entry.sensitive
            let content = try await MobileWorkspace.request("inbox.view", args)
            var image: UIImage?
            if let encoded = content["image"] as? String {
                image = await Task.detached(priority: .userInitiated) { InboxDetail.preview(encoded) }.value
            }
            try Task.checkCancellation()
            guard phase == .active else { return }
            detail = InboxDetail(delivery: delivery, entry: entry, content: content, image: image)
        }
    }

    private func save(_ delivery: InboxDelivery, entries: [InboxEntry]) {
        perform {
            for entry in entries {
                var args = delivery.arguments(for: entry)
                args["consent"] = true
                args["reveal"] = entry.sensitive
                _ = try await MobileWorkspace.request("inbox.promote", args)
            }
            detail = nil
            store.refresh()
            store.showToast("Saved to Personal", kind: .success)
        }
    }

    private func copy(_ shown: InboxDetail) {
        perform {
            var args = shown.delivery.arguments(for: shown.entry)
            args["consent"] = true
            args["reveal"] = shown.entry.sensitive
            let content = try await MobileWorkspace.request("inbox.copy", args)
            try Task.checkCancellation()
            guard phase == .active, detail?.id == shown.id else { return }
            if let text = content["text"] as? String, !text.isEmpty {
                store.writeLocalText(text)
            } else if let encoded = content["image"] as? String, let bytes = Data(base64Encoded: encoded),
                      let source = CGImageSourceCreateWithData(bytes as CFData, nil),
                      let type = CGImageSourceGetType(source), UTType(type as String)?.conforms(to: .image) == true {
                UIPasteboard.general.setItems([[type as String: bytes, "com.unisync.origin": Data([1])]], options: [.localOnly: true])
                store.showToast("Copied image", kind: .success)
            } else {
                actionError = "This item can’t be copied on this device."
                return
            }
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
                Text(delivery.date, style: .relative).font(.caption).foregroundStyle(.secondary)
            }
            Text("\(delivery.team) · \(delivery.device)").font(.subheadline).foregroundStyle(.tint)
            if let note = delivery.note, !note.isEmpty { Text(verbatim: note).font(.subheadline) }
            if let expires = delivery.expires {
                Text("Expires \(Date(timeIntervalSince1970: expires / 1000).formatted(date: .abbreviated, time: .shortened))")
                    .font(.caption).foregroundStyle(.secondary)
            }
        }
    }
}

private struct InboxOfferCard: View {
    @EnvironmentObject private var appearance: UniSyncAppearance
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
                                .font(.caption).foregroundStyle(.secondary)
                        }
                    }
                    .frame(minHeight: 44)
                }
                HStack(spacing: 14) {
                    Button("Decline", role: .destructive) { confirmDecline = true }
                    Button(offer.entries.count == 1 ? "Accept" : "Accept \(ids.count) of \(offer.entries.count)") {
                        respond(ids)
                    }
                    .buttonStyle(UniSyncProminentButtonStyle(accent: appearance.accent, fullWidth: true))
                    .disabled(ids.isEmpty)
                }
            }
        }
        .alert("Decline this offer?", isPresented: $confirmDecline) {
            Button("Decline", role: .destructive) { respond(nil) }
            Button("Cancel", role: .cancel) {}
        } message: { Text("None of these items will be received.") }
    }
}
