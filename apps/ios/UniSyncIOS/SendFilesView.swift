import PhotosUI
import QuickLook
import SwiftUI
import UIKit
import UniformTypeIdentifiers

struct SendFilesView: View {
    @EnvironmentObject private var appearance: UniSyncAppearance
    @EnvironmentObject private var store: UniSyncStore
    @Environment(\.colorScheme) private var scheme
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var selectedPeerIDs: [String] = []
    @State private var hasExplicitSelection = false
    @State private var selectionFeedbackCount = 0
    @State private var files: [TransferDraftFile] = []
    @State private var note = ""
    @State private var pickingFiles = false
    @State private var pickedPhotos: [PhotosPickerItem] = []
    @State private var loadingPhotos = false
    @State private var showingOptions = false
    @State private var dropTargeted = false
    @State private var stackFanned = false
    @State private var sending = false
    @State private var errorMessage: String?

    private var effectiveScheme: ColorScheme { appearance.effectiveScheme(for: scheme) }
    private var peers: [CirclePeer] { store.circle.peers }
    private var selectedPeers: [CirclePeer] {
        selectedPeerIDs.compactMap { id in peers.first { $0.id == id } }
    }
    private var singleRecipient: CirclePeer? {
        selectedPeers.count == 1 ? selectedPeers.first : nil
    }
    private var allPeersSelected: Bool {
        !peers.isEmpty && selectedPeers.count == peers.count
    }
    private var canQueueOffline: Bool {
        !store.nativeReady && UniSyncSharedContainer.isAvailable
    }
    private var transfers: [NativeFileTransfer] {
        #if DEBUG && targetEnvironment(simulator)
        if let json = ProcessInfo.processInfo.environment["UNISYNC_UI_TEST_TRANSFERS"],
           let fixture = try? JSONDecoder().decode([NativeFileTransfer].self, from: Data(json.utf8)) {
            return fixture
        }
        #endif
        return store.transfers
    }
    private var standaloneTransfers: [NativeFileTransfer] {
        let tracked = store.trackedBatchTransferIDs
        return transfers.filter {
            !($0.direction == "outgoing" && tracked.contains($0.id)) && !$0.awaitsAnswer
        }
    }
    private var requests: [NativeFileTransfer] { transfers.filter(\.awaitsAnswer) }

    var body: some View {
        NavigationStack {
            List {
                if !requests.isEmpty {
                    TitledSection("Waiting for you") {
                        ForEach(requests) { TransferRow(transfer: $0) }
                    }
                    .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))
                }

                if !store.transferQueueEntries.isEmpty {
                    TitledSection("Queued files") {
                        ForEach(store.transferQueueEntries) { entry in
                            QueuedFileTransferRow(entry: entry)
                        }
                    }
                    .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))
                }

                Section {
                    if peers.isEmpty {
                        HStack(spacing: 12) {
                            Image(systemName: "laptopcomputer.and.iphone")
                                .font(.title3)
                                .dynamicTypeSize(...DynamicTypeSize.xLarge)
                                .foregroundStyle(appearance.accent.fg(for: effectiveScheme))
                                .frame(width: 40, height: 40)
                                .background(appearance.accent.color("subtle", for: effectiveScheme), in: Circle())
                                .accessibilityHidden(true)
                            VStack(alignment: .leading, spacing: 2) {
                                Text("No paired devices yet")
                                    .font(.subheadline.weight(.semibold))
                                Text("Pair a device to send files to it. Files you’ve chosen stay here.")
                                    .font(.caption)
                                    .foregroundStyle(.secondaryText)
                            }
                        }
                        .padding(.vertical, 4)
                        Button("Pair a device") { store.showCircle = true }
                            .buttonStyle(UniSyncProminentButtonStyle(accent: appearance.accent, schemeOverride: effectiveScheme, fullWidth: true))
                            .accessibilityIdentifier("send.pairDevice")
                    } else {
                        ScrollView(.horizontal, showsIndicators: false) {
                            HStack(alignment: .top, spacing: 14) {
                                ForEach(peers) { peer in
                                    recipientAvatarButton(peer)
                                }
                            }
                            .padding(.vertical, 8)
                            .padding(.horizontal, 2)
                        }

                        recipientSelectionSummaryRow
                    }
                } header: {
                    if peers.isEmpty {
                        Text("Send to").foregroundStyle(.secondaryText)
                    } else {
                        HStack {
                            Text("Recipients · \(selectedPeers.count) selected").foregroundStyle(.secondaryText)
                                .accessibilityIdentifier("send.recipientCount")
                            Spacer()
                            if peers.count > 1 {
                                Button(allPeersSelected ? "Clear all" : "Select all") {
                                    hasExplicitSelection = true
                                    selectionFeedbackCount += 1
                                    withAnimation(USMotion.spring(reduceMotion: reduceMotion)) {
                                        selectedPeerIDs = allPeersSelected
                                            ? []
                                            : SendRecipientSelection.selectAll(peers)
                                    }
                                }
                                .buttonStyle(.plain)
                                .font(.caption.weight(.semibold))
                                .textCase(nil)
                                .foregroundStyle(appearance.accent.fg(for: effectiveScheme))
                                .disabled(sending)
                                .accessibilityIdentifier(
                                    allPeersSelected ? "send.clearAllRecipients" : "send.selectAllRecipients"
                                )
                            }
                        }
                    }
                }
                .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))
                .disabled(sending)

                TitledSection("Files") {
                    Button {
                        if !files.isEmpty && !reduceMotion {
                            withAnimation(USMotion.spring(reduceMotion: false)) {
                                stackFanned.toggle()
                            }
                        }
                        pickingFiles = true
                    } label: {
                        VStack(spacing: 10) {
                            if files.isEmpty {
                                Image(systemName: dropTargeted ? "tray.and.arrow.down.fill" : "tray.and.arrow.down")
                                    .font(.largeTitle)
                                    .accessibilityHidden(true)
                                Text(dropTargeted ? "Drop to add files" : "Choose or drop files")
                                    .font(.headline)
                                Text("Any size · End-to-end encrypted")
                                    .font(.caption)
                                    .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                            } else {
                                stagedFileStackVisual
                                Text("Add more files")
                                    .font(.subheadline.weight(.semibold))
                            }
                        }
                        .frame(maxWidth: .infinity, minHeight: 112)
                        .padding(12)
                        .background(
                            appearance.accent.color(dropTargeted ? "subtleHover" : "subtle", for: effectiveScheme),
                            in: RoundedRectangle(cornerRadius: 16, style: .continuous)
                        )
                        .overlay {
                            RoundedRectangle(cornerRadius: 16, style: .continuous)
                                .strokeBorder(
                                    appearance.accent.color(dropTargeted ? "solid" : "border", for: effectiveScheme),
                                    style: StrokeStyle(lineWidth: 1.5, dash: [6, 5])
                                )
                        }
                    }
                    .buttonStyle(.plain)
                    .foregroundStyle(appearance.accent.color("fg", for: effectiveScheme))
                    .accessibilityIdentifier("send.chooseFiles")
                    .accessibilityHint("Opens the Files picker. You can also drop documents here.")
                    .dropDestination(for: TransferDraftFile.self) { dropped, _ in
                        guard !sending, !dropped.isEmpty else { return false }
                        add(dropped)
                        return true
                    } isTargeted: { targeted in
                        withAnimation(USMotion.spring(reduceMotion: reduceMotion)) {
                            dropTargeted = targeted
                            stackFanned = targeted
                        }
                    }

                    HStack {
                        // The picker builds its label off the main actor, so the label cannot read view state.
                        PhotosPicker(selection: $pickedPhotos, matching: .any(of: [.images, .videos])) {
                            Label("Choose photos or videos", systemImage: "photo.on.rectangle")
                                .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                        }
                        .disabled(loadingPhotos)
                        .accessibilityIdentifier("send.choosePhotos")
                        .accessibilityValue(loadingPhotos ? "Loading" : "")
                        if loadingPhotos { ProgressView().controlSize(.small) }
                    }

                    ForEach(files) { file in
                        HStack(spacing: 10) {
                            Image(systemName: "doc.fill")
                                .font(.subheadline)
                                .foregroundStyle(UniSyncTokens.color("contentType.file", effectiveScheme))
                                .accessibilityHidden(true)
                            Text(file.url.lastPathComponent)
                                .font(.subheadline)
                                .lineLimit(2)
                            Spacer()
                            Button("Remove \(file.url.lastPathComponent)", systemImage: "minus.circle") {
                                withAnimation(USMotion.spring(reduceMotion: reduceMotion)) {
                                    files.removeAll { $0.id == file.id }
                                }
                            }
                            .labelStyle(.iconOnly)
                            .buttonStyle(.borderless)
                            .frame(minWidth: 44, minHeight: 44)
                        }
                    }
                }
                .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))
                .disabled(sending)

                if !files.isEmpty {
                    Section {
                        TextField("Optional note", text: $note, axis: .vertical).disabled(sending)
                        Button {
                            guard !selectedPeers.isEmpty, !sending else { return }
                            sending = true
                            let targets = selectedPeers
                            if store.nativeReady {
                                Task { await send(to: targets) }
                            } else if canQueueOffline {
                                Task { await queueOffline(to: targets) }
                            } else {
                                sending = false
                            }
                        } label: {
                            if sending {
                                HStack(spacing: 8) {
                                    ProgressView()
                                        .tint(UniSyncTokens.color("text.secondary", effectiveScheme))
                                    Text(sendingStatusLabel)
                                }
                                .frame(maxWidth: .infinity)
                            } else {
                                Label(
                                    primaryActionLabel,
                                    systemImage: store.nativeReady ? "paperplane.fill" : "clock.arrow.circlepath"
                                )
                                .frame(maxWidth: .infinity)
                            }
                        }
                        .buttonStyle(UniSyncProminentButtonStyle(accent: appearance.accent, schemeOverride: effectiveScheme, fullWidth: true))
                        .disabled(selectedPeers.isEmpty || sending || loadingPhotos || (!store.nativeReady && !canQueueOffline))
                        .accessibilityIdentifier("send.submit")

                        if !store.nativeReady && canQueueOffline {
                            Text("Sync engine is reconnecting. Queued transfers will send automatically once UniSync is ready.")
                                .font(.caption)
                                .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                        }
                    }
                    .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))
                }

                if let errorMessage {
                    Section {
                        Label(errorMessage, systemImage: "exclamationmark.triangle.fill")
                            .foregroundStyle(UniSyncTokens.color("status.danger.fg", effectiveScheme))
                    }
                    .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))
                }

                if !store.sendBatches.isEmpty || store.preparingBatch != nil {
                    Section {
                        if let preparing = store.preparingBatch {
                            SendBatchCardRow(batch: preparing)
                        }
                        ForEach(store.sendBatches) { batch in
                            SendBatchCardRow(batch: batch)
                        }
                    } header: {
                        HStack {
                            Text("Sent files").foregroundStyle(.secondaryText)
                            Spacer()
                            Text("\(store.sendBatches.count)")
                                .font(.caption.monospacedDigit())
                                .foregroundStyle(UniSyncTokens.color("text.tertiary", effectiveScheme))
                        }
                    } footer: {
                        if store.preparingBatch != nil || (store.hasActiveTransfers && store.sendBatches.contains(where: { $0.activeCount > 0 })) {
                            Text("Keep UniSync open until this finishes.").foregroundStyle(.secondaryText)
                        }
                    }
                    .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))
                }

                if !store.interruptedTransfers.isEmpty {
                    Section {
                        ForEach(store.interruptedTransfers) { interrupted in
                            InterruptedTransferRow(record: interrupted)
                        }
                    } header: {
                        Text("Paused").foregroundStyle(.secondaryText)
                    } footer: {
                        Text("Transfers pause when you leave UniSync. They continue when the devices reconnect, or you can retry.").foregroundStyle(.secondaryText)
                    }
                    .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))
                }

                if !standaloneTransfers.isEmpty || store.sendBatches.isEmpty {
                    Section {
                        if standaloneTransfers.isEmpty {
                            Text("No transfers yet. Files you send or receive appear here.")
                                .font(.footnote)
                                .foregroundStyle(.secondaryText)
                        } else {
                            ForEach(standaloneTransfers) { TransferRow(transfer: $0) }
                        }
                    } header: {
                        Text("Active and recent transfers").foregroundStyle(.secondaryText)
                    } footer: {
                        if standaloneTransfers.contains(where: { $0.isActive }) {
                            Text("Keep UniSync open until this finishes.").foregroundStyle(.secondaryText)
                        }
                    }
                    .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))
                }
            }
            .scrollContentBackground(.hidden)
            .readableWidth()
            .background(UniSyncTokens.color("surface.canvas", effectiveScheme))
            .navigationTitle("Transfers")
            .navigationBarTitleDisplayMode(.inline)
            .sensoryFeedback(.selection, trigger: selectionFeedbackCount)
            .toolbar {
                e2eeToolbarItem(placement: .topBarLeading, status: store.circle, accessibilityID: nil)
                ToolbarItem(placement: .topBarTrailing) {
                    Button {
                        showingOptions = true
                    } label: {
                        Label("Transfer settings", systemImage: "slider.horizontal.3")
                            .frame(minWidth: 44, minHeight: 44)
                    }
                    .accessibilityIdentifier("transfers.settings")
                }
            }
            .onChange(of: store.circle.peers.map(\.id), initial: true) { _, peerIDs in
                if !hasExplicitSelection && selectedPeerIDs.isEmpty {
                    let initial = SendRecipientSelection.defaultInitialSelection(from: store.circle.peers)
                    selectedPeerIDs = initial
                    if !initial.isEmpty {
                        hasExplicitSelection = true
                    }
                } else {
                    selectedPeerIDs = SendRecipientSelection.reconcile(selectedPeerIDs, validPeerIds: peerIDs)
                }
            }
            .fileImporter(isPresented: $pickingFiles, allowedContentTypes: [.item], allowsMultipleSelection: true) { result in
                switch result {
                case .success(let urls): add(urls.map { TransferDraftFile(url: $0) })
                case .failure(let error):
                    if (error as NSError).code != NSUserCancelledError {
                        errorMessage = "Couldn’t open those files. Choose them again."
                    }
                }
            }
            .onChange(of: pickedPhotos) { _, items in
                guard !items.isEmpty else { return }
                pickedPhotos = []
                Task { await addPhotos(items) }
            }
            .sheet(isPresented: $showingOptions) {
                NavigationStack {
                    Form {
                        TitledSection("Receiving") {
                            Toggle("Accept files from my devices automatically", isOn: Binding(
                                get: { store.autoAcceptTransfers },
                                set: { store.setAutoAcceptTransfers($0) }
                            ))
                            .disabled(!store.nativeReady || store.updatingAutoAcceptTransfers)
                            .accessibilityIdentifier("transfers.autoAccept")
                        }
                    }
                    .scrollContentBackground(.hidden)
                    .readableWidth()
                    .background(UniSyncTokens.color("surface.canvas", effectiveScheme))
                    .navigationTitle("Transfer settings")
                    .navigationBarTitleDisplayMode(.inline)
                    .toolbar {
                        ToolbarItem(placement: .confirmationAction) {
                            Button("Done") { showingOptions = false }
                        }
                    }
                }
                .presentationDetents([.medium, .large])
                .presentationDragIndicator(.visible)
            }
        }
    }

    /// Grows with the text size so a long device name wraps instead of being cut.
    private var nameWidth: CGFloat { UIFontMetrics(forTextStyle: .caption1).scaledValue(for: 96) }

    private var sendLabel: String {
        if let recipient = singleRecipient {
            return recipient.online ? "Send to \(recipient.name)" : "Reconnect and send to \(recipient.name)"
        }
        guard !selectedPeers.isEmpty else { return "Choose a recipient" }
        return "Send to \(selectedPeers.count) devices"
    }

    private var primaryActionLabel: String {
        if store.nativeReady { return sendLabel }
        if let recipient = singleRecipient {
            return "Queue for \(recipient.name)"
        }
        guard !selectedPeers.isEmpty else { return "Choose a recipient" }
        return "Queue for \(selectedPeers.count) devices"
    }

    private var sendingStatusLabel: String {
        if !store.nativeReady {
            return "Queueing transfer…"
        }
        return selectedPeers.count > 1 ? "Starting transfers…" : "Starting transfer…"
    }

    @ViewBuilder
    private var recipientSelectionSummaryRow: some View {
        if selectedPeers.isEmpty {
            HStack(spacing: 8) {
                Circle()
                    .fill(UniSyncTokens.color("text.disabled", effectiveScheme))
                    .frame(width: 6, height: 6)
                Text("Select one or more devices to send files.")
                    .font(.caption)
                    .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
            }
        } else if let recipient = singleRecipient {
            HStack(spacing: 8) {
                Circle()
                    .fill(
                        recipient.online
                            ? UniSyncTokens.color("status.success.solid", effectiveScheme)
                            : UniSyncTokens.color("status.warning.solid", effectiveScheme)
                    )
                    .frame(width: 6, height: 6)
                Text(
                    recipient.online
                        ? "Ready to send to \(recipient.name) via \(recipient.badgeTier.title)"
                        : "\(recipient.name) is offline · UniSync will reconnect before sending"
                )
                .font(.caption)
                .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
            }
        } else {
            let onlineCount = selectedPeers.filter(\.online).count
            let summary = SendRecipientSelection.formatRecipientSummary(names: selectedPeers.map(\.name))
            HStack(spacing: 8) {
                Circle()
                    .fill(
                        onlineCount == selectedPeers.count
                            ? UniSyncTokens.color("status.success.solid", effectiveScheme)
                            : UniSyncTokens.color("status.warning.solid", effectiveScheme)
                    )
                    .frame(width: 6, height: 6)
                Text(
                    onlineCount == selectedPeers.count
                        ? "Ready to send to \(selectedPeers.count) devices · \(summary)"
                        : onlineCount > 0
                            ? "\(onlineCount) of \(selectedPeers.count) online · UniSync will try to reconnect to offline devices"
                            : "Selected devices are offline · UniSync will try to reconnect before sending"
                )
                .font(.caption)
                .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
            }
        }
    }

    // MARK: - Blip-Style Circular Peer Target Selector

    private func recipientAvatarButton(_ peer: CirclePeer) -> some View {
        let selected = selectedPeerIDs.contains(peer.id)
        let spread: CGFloat = selected && !reduceMotion ? 1.04 : 1.0

        return Button {
            hasExplicitSelection = true
            selectionFeedbackCount += 1
            withAnimation(USMotion.spring(reduceMotion: reduceMotion)) {
                selectedPeerIDs = SendRecipientSelection.toggle(selectedPeerIDs, peerId: peer.id)
            }
        } label: {
            VStack(spacing: 6) {
                ZStack(alignment: .bottomTrailing) {
                    Circle()
                        .fill(
                            selected
                                ? appearance.accent.color("subtle", for: effectiveScheme)
                                : UniSyncTokens.color("surface.overlay", effectiveScheme)
                        )
                        .frame(width: 56, height: 56)
                        .overlay {
                            Image(systemName: peer.platformSymbol)
                                .font(.title3.weight(.medium))
                                .foregroundStyle(
                                    selected
                                        ? appearance.accent.fg(for: effectiveScheme)
                                        : UniSyncTokens.color("text.primary", effectiveScheme)
                                )
                                .accessibilityHidden(true)
                        }
                        .overlay {
                            Circle()
                                .strokeBorder(
                                    selected
                                        ? appearance.accent.solid(for: effectiveScheme)
                                        : UniSyncTokens.color("border.default", effectiveScheme),
                                    lineWidth: selected ? 2.25 : 1
                                )
                        }
                        .overlay {
                            if selected {
                                Circle()
                                    .stroke(appearance.accent.color("ring", for: effectiveScheme), lineWidth: 2)
                                    .padding(-4)
                            }
                        }

                    // Live online indicator dot or checkmark badge
                    ZStack {
                        if selected {
                            Image(systemName: "checkmark.circle.fill")
                                .font(.caption.weight(.semibold))
                                .symbolRenderingMode(.palette)
                                .foregroundStyle(
                                    appearance.accent.onSolid(for: effectiveScheme),
                                    appearance.accent.solid(for: effectiveScheme)
                                )
                                .background(UniSyncTokens.color("surface.raised", effectiveScheme), in: Circle())
                                .accessibilityHidden(true)
                        } else {
                            Circle()
                                .fill(
                                    peer.online
                                        ? UniSyncTokens.color("status.success.solid", effectiveScheme)
                                        : UniSyncTokens.color("text.disabled", effectiveScheme)
                                )
                                .frame(width: 10, height: 10)
                                .overlay(
                                    Circle().stroke(UniSyncTokens.color("surface.raised", effectiveScheme), lineWidth: 2)
                                )
                        }
                    }
                    .offset(x: 2, y: 2)
                }
                .scaleEffect(spread)

                Text(peer.name)
                    .font(.caption.weight(selected ? .semibold : .medium))
                    .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                    .lineLimit(3)
                    .multilineTextAlignment(.center)
                    .fixedSize(horizontal: false, vertical: true)
                    .frame(width: nameWidth)

                Text(peer.online ? peer.badgeTier.title : (peer.seenOnLan ? "Nearby" : "Offline"))
                    .font(.system(.caption, design: .monospaced))
                    .foregroundStyle(
                        peer.online
                            ? UniSyncTokens.color("status.success.fg", effectiveScheme)
                            : UniSyncTokens.color("text.tertiary", effectiveScheme)
                    )
                    .lineLimit(1)
            }
            .frame(minWidth: 74, minHeight: 88, alignment: .top)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityIdentifier("send.peer.\(peer.id)")
        .accessibilityLabel("\(peer.name), \(peer.online ? peer.badgeTier.title : "Offline")")
        .accessibilityHint(selected ? "Selected. Double-tap to deselect." : "Double-tap to select as recipient.")
        .accessibilityAddTraits(selected ? .isSelected : [])
    }

    // MARK: - Dropover-Inspired Fanned File Stack

    private var stagedFileStackVisual: some View {
        let fanned = stackFanned && !reduceMotion
        return ZStack {
            if files.count >= 2 {
                RoundedRectangle(cornerRadius: 8, style: .continuous)
                    .fill(UniSyncTokens.color("surface.raised", effectiveScheme))
                    .overlay(
                        RoundedRectangle(cornerRadius: 8, style: .continuous)
                            .stroke(UniSyncTokens.color("border.default", effectiveScheme), lineWidth: 1)
                    )
                    .frame(width: 72, height: 48)
                    .offset(x: fanned ? -26 : -10, y: fanned ? -3 : 3)
                    .rotationEffect(.degrees(fanned ? -14 : -7))
            }
            if files.count >= 3 {
                RoundedRectangle(cornerRadius: 8, style: .continuous)
                    .fill(UniSyncTokens.color("surface.raised", effectiveScheme))
                    .overlay(
                        RoundedRectangle(cornerRadius: 8, style: .continuous)
                            .stroke(UniSyncTokens.color("border.default", effectiveScheme), lineWidth: 1)
                    )
                    .frame(width: 72, height: 48)
                    .offset(x: fanned ? 26 : 10, y: fanned ? -2 : 2)
                    .rotationEffect(.degrees(fanned ? 14 : 7))
            }
            VStack(spacing: 2) {
                Text("\(files.count) \(files.count == 1 ? "file" : "files")")
                    .font(.system(.caption, design: .monospaced).weight(.semibold))
                    .monospacedDigit()
                Text("Staged")
                    .font(.caption)
                    .opacity(0.85)
            }
            .foregroundStyle(appearance.accent.onSolid(for: effectiveScheme))
            .frame(width: 82, height: 50)
            .background(
                appearance.accent.solid(for: effectiveScheme),
                in: RoundedRectangle(cornerRadius: 8, style: .continuous)
            )
            .offset(y: fanned ? -5 : 0)
            .scaleEffect(fanned ? 1.04 : 1.0)
        }
        .frame(height: 64)
        .animation(USMotion.spring(reduceMotion: reduceMotion), value: fanned)
        .accessibilityHidden(true)
    }

    private func add(_ selection: [TransferDraftFile]) {
        errorMessage = nil
        withAnimation(USMotion.spring(reduceMotion: reduceMotion)) {
            for file in selection where !files.contains(where: { $0.url == file.url }) {
                files.append(file)
            }
        }
    }

    @MainActor
    private func addPhotos(_ items: [PhotosPickerItem]) async {
        loadingPhotos = true
        defer { loadingPhotos = false }
        var missing = 0
        for item in items {
            if let file = try? await item.loadTransferable(type: TransferDraftFile.self) {
                add([file])
            } else {
                missing += 1
            }
        }
        if missing > 0 {
            errorMessage = "Couldn’t load \(missing) of \(items.count) items from Photos. Try choosing them again."
        }
    }

    @MainActor
    private func send(to targets: [CirclePeer]) async {
        defer { sending = false }
        do {
            _ = try await store.startFileTransferBatch(
                toPeerIds: targets.map(\.id),
                urls: files.map(\.url),
                note: note.isEmpty ? nil : note
            )
            files.removeAll()
            note = ""
            errorMessage = nil
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    @MainActor
    private func queueOffline(to targets: [CirclePeer]) async {
        defer { sending = false }
        do {
            try await store.queueFileTransferOffline(
                toPeers: targets,
                urls: files.map(\.url),
                note: note.isEmpty ? nil : note
            )
            files.removeAll()
            note = ""
            errorMessage = nil
        } catch {
            errorMessage = error.localizedDescription
        }
    }
}

private struct QueuedFileTransferRow: View {
    @EnvironmentObject private var store: UniSyncStore
    @EnvironmentObject private var appearance: UniSyncAppearance
    @Environment(\.colorScheme) private var scheme
    @State private var confirmingDiscard = false
    let entry: SharedQueueEntry

    private var waiting: Bool { entry.status == .queued && entry.requiresSendConfirmation && !pending.isEmpty }
    private var pending: [SharedTransferRecipient] { entry.pendingRecipients }
    private var held: [SharedTransferRecipient] {
        entry.resolvedTargetRecipients.filter { entry.unconfirmedPeerIds.contains($0.deviceId) }
    }

    var body: some View {
        let pairedIDs = Set(store.circle.peers.map(\.deviceId))
        let canOffer = pending.contains { pairedIDs.contains($0.deviceId) }
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Label(entry.summaryLabel, systemImage: entry.items.first?.kind.symbol ?? "doc")
                    .font(.subheadline.weight(.semibold))
                Spacer()
                if entry.status == .importing {
                    ProgressView().controlSize(.small)
                    Text("Preparing").font(.caption)
                } else if waiting {
                    Text("Review").font(.caption.weight(.medium))
                } else if entry.status == .queued {
                    Text("Queued").font(.caption)
                }
            }
            if entry.items.count > 1 {
                DisclosureGroup("Review files") {
                    ForEach(entry.items) { item in
                        Text(item.displayTitle).frame(maxWidth: .infinity, alignment: .leading)
                    }
                }
                .font(.caption)
            }
            if let note = entry.note, !note.isEmpty {
                Text(note).font(.subheadline).foregroundStyle(.secondaryText)
            }
            if !pending.isEmpty {
                Text("To \(pending.map(\.name).joined(separator: ", "))")
                    .font(.subheadline)
                if store.nativeReady && pending.contains(where: { !pairedIDs.contains($0.deviceId) }) {
                    Text("Only devices that are still paired can receive these files.")
                        .font(.caption).foregroundStyle(.secondaryText)
                }
            }
            if !held.isEmpty && entry.status != .importing {
                Label("Check active transfers for \(held.map(\.name).joined(separator: ", ")). Delivery is unconfirmed. These devices won’t be retried.",
                      systemImage: "exclamationmark.triangle")
                    .font(.caption)
                    .foregroundStyle(.secondaryText)
            }
            if let message = entry.errorMessage {
                Text(message).font(.caption).foregroundStyle(.secondaryText)
            }
            if entry.status != .importing {
                HStack(spacing: 12) {
                    if !pending.isEmpty && (waiting || entry.status == .failed) {
                        Button {
                            store.confirmQueuedSend(entry)
                        } label: {
                            Label(waiting ? "Send files" : "Retry pending", systemImage: waiting ? "paperplane" : "arrow.clockwise")
                        }
                        .buttonStyle(UniSyncProminentButtonStyle(accent: appearance.accent, schemeOverride: appearance.effectiveScheme(for: scheme)))
                        .disabled(!store.nativeReady || !canOffer)
                        .accessibilityIdentifier("send.queue.confirm")
                    }
                    Button("Discard", role: .destructive) { confirmingDiscard = true }
                        .buttonStyle(.bordered)
                        .accessibilityIdentifier("send.queue.discard")
                }
                .frame(minHeight: 44)
                .confirmationDialog("Discard these queued files?", isPresented: $confirmingDiscard, titleVisibility: .visible) {
                    Button("Discard queued copy", role: .destructive) { store.discardQueuedTransfer(entry) }
                    Button("Cancel", role: .cancel) {}
                } message: {
                    Text("This permanently removes the queued copy from this device.")
                }
            }
        }
        .padding(.vertical, 4)
    }
}

// MARK: - Multi-Recipient Batch Card & Per-Recipient Rows

private struct SendBatchCardRow: View {
    @EnvironmentObject private var appearance: UniSyncAppearance
    @EnvironmentObject private var store: UniSyncStore
    @Environment(\.colorScheme) private var scheme
    @State private var confirmingCancel = false
    let batch: SendBatchState

    private var effectiveScheme: ColorScheme { appearance.effectiveScheme(for: scheme) }
    private var mostlySent: Bool {
        batch.recipients.contains { $0.canCancel && $0.progressFraction > 0.5 }
    }

    private var isSyncingTextAny: Bool {
        batch.recipients.contains { store.isSyncingBatchText(batchID: batch.id, peerID: $0.peerId) }
    }

    private var showsUnpaired: Bool {
        batch.totalTargets == 1 && batch.recipients.first?.showsUnpaired == true
    }

    private var badgeText: String {
        if showsUnpaired { return "Unpaired" }
        if batch.totalTargets == 1, let only = batch.recipients.first, only.needsSources && !only.phase.isActive {
            return "Auto-resume"
        }
        if batch.isAllCompleted && batch.hasPendingText && !isSyncingTextAny {
            return "Text pending"
        }
        return batch.targetSummaryBadge
    }

    private var badgeVariant: UniSyncPill.Variant {
        if showsUnpaired { return .status("attention") }
        if batch.isAllCompleted && !batch.hasPendingText { return .status("online") }
        if batch.activeCount > 0 || isSyncingTextAny { return .status("syncing") }
        if batch.needsAnySources || batch.failedCount > 0 || batch.unconfirmedCount > 0 || batch.hasPendingText {
            return .status("attention")
        }
        return .neutral
    }

    private var badgeSymbol: String {
        if showsUnpaired { return "exclamationmark.triangle.fill" }
        if batch.isAllCompleted && !batch.hasPendingText { return "checkmark.circle.fill" }
        if batch.activeCount > 0 || isSyncingTextAny { return "arrow.up.circle.fill" }
        if batch.needsAnySources { return "arrow.triangle.2.circlepath" }
        if batch.failedCount > 0 || batch.unconfirmedCount > 0 || batch.hasPendingText {
            return "exclamationmark.triangle.fill"
        }
        return "paperplane.fill"
    }

    private var canDismiss: Bool {
        batch.activeCount == 0 && !batch.needsAnySources && !isRetryingAny && !isSyncingTextAny
    }

    private var isRetryingAny: Bool {
        batch.recipients.contains { store.isRetryingRecipient(batchID: batch.id, peerID: $0.peerId) }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(alignment: .top, spacing: 8) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(batch.fileSummaryLabel)
                        .font(.headline)
                        .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                        .lineLimit(2)
                    if let note = batch.note, !note.isEmpty {
                        Text(note)
                            .font(.caption)
                            .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                            .lineLimit(2)
                    }
                }
                Spacer(minLength: 6)
                UniSyncPill(text: badgeText, symbol: badgeSymbol, variant: badgeVariant)
            }

            VStack(alignment: .leading, spacing: 4) {
                Text(aggregateSummaryLine)
                    .font(.caption.monospacedDigit())
                    .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))

                ProgressView(value: min(max(batch.aggregateProgress, 0), 1))
                    .tint(
                        batch.isAllCompleted
                            ? UniSyncTokens.color("status.success.solid", effectiveScheme)
                            : appearance.accent.solid(for: effectiveScheme)
                    )
            }

            VStack(spacing: 8) {
                ForEach(batch.recipients) { recipient in
                    SendBatchRecipientRow(batch: batch, recipient: recipient)
                }
            }

            if (!batch.retryableAnyPeerIds.isEmpty && !isSyncingTextAny) || !batch.cancellableTransferIds.isEmpty || canDismiss {
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 10) { batchActionButtons }
                    VStack(alignment: .leading, spacing: 8) { batchActionButtons }
                }
                .padding(.top, 2)
            }
        }
        .padding(.vertical, 6)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("send.batch.\(batch.id.uuidString)")
    }

    @ViewBuilder
    private var batchActionButtons: some View {
        let retryablePeers = batch.retryableAnyPeerIds
        if !retryablePeers.isEmpty && !isSyncingTextAny {
            let textOnly = batch.retryablePeerIds.isEmpty
            Button {
                Task { await store.retryFailedRecipients(in: batch.id) }
            } label: {
                Label(
                    textOnly
                        ? (retryablePeers.count == 1 ? "Retry text" : "Retry text (\(retryablePeers.count))")
                        : (retryablePeers.count == 1 ? "Retry" : "Retry failed (\(retryablePeers.count))"),
                    systemImage: "arrow.clockwise"
                )
            }
            .buttonStyle(UniSyncSecondaryButtonStyle(schemeOverride: effectiveScheme))
            .disabled(!store.nativeReady || isRetryingAny)
            .accessibilityIdentifier("send.batch.retryFailed")
        }

        if !batch.cancellableTransferIds.isEmpty {
            Button(
                batch.cancellableTransferIds.count > 1 ? "Cancel all" : "Cancel",
                role: .destructive
            ) {
                if mostlySent { confirmingCancel = true } else { store.cancelBatch(batch.id) }
            }
            .confirmationDialog("Cancel this transfer?", isPresented: $confirmingCancel, titleVisibility: .visible) {
                Button("Cancel transfer", role: .destructive) { store.cancelBatch(batch.id) }
                Button("Keep sending", role: .cancel) {}
            } message: {
                Text("More than half has been sent.")
            }
            .buttonStyle(.bordered)
            .frame(minHeight: 44)
            .disabled(!store.nativeReady)
            .accessibilityIdentifier("send.batch.cancelAll")
        }

        if canDismiss {
            Button("Dismiss") {
                store.dismissBatch(batch.id)
            }
            .buttonStyle(UniSyncSecondaryButtonStyle(schemeOverride: effectiveScheme))
            .accessibilityIdentifier("send.batch.dismiss")
        }
    }

    private var aggregateSummaryLine: String {
        if batch.aggregateTotalBytes == 0 && batch.activeCount > 0 { return "Preparing files…" }
        let transferred = ByteCountFormatter.string(fromByteCount: batch.aggregateTransferredBytes, countStyle: .file)
        let total = ByteCountFormatter.string(fromByteCount: batch.aggregateTotalBytes, countStyle: .file)
        var parts = ["\(transferred) of \(total)"]
        if batch.aggregateBytesPerSec > 0 {
            let rate = ByteCountFormatter.string(fromByteCount: batch.aggregateBytesPerSec, countStyle: .file)
            parts.append("\(rate)/s")
        }
        if batch.skippedUnreadableCount > 0 {
            let count = batch.skippedUnreadableCount
            parts.append("\(count) unreadable skipped")
        }
        return parts.joined(separator: " · ")
    }
}

private struct SendBatchRecipientRow: View {
    @EnvironmentObject private var appearance: UniSyncAppearance
    @EnvironmentObject private var store: UniSyncStore
    @Environment(\.colorScheme) private var scheme
    let batch: SendBatchState
    let recipient: SendRecipientState

    private var effectiveScheme: ColorScheme { appearance.effectiveScheme(for: scheme) }
    private var isRetrying: Bool {
        store.isRetryingRecipient(batchID: batch.id, peerID: recipient.peerId)
    }
    private var isSyncingText: Bool {
        store.isSyncingBatchText(batchID: batch.id, peerID: recipient.peerId)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 8) {
                Image(systemName: transferPlatformSymbol(for: recipient.platform))
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                    .frame(width: 24, height: 24)
                    .background(UniSyncTokens.color("surface.raised", effectiveScheme), in: Circle())
                    .accessibilityHidden(true)

                Text(recipient.peerName)
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                    .lineLimit(1)

                Spacer(minLength: 6)

                if isRetrying || isSyncingText || recipient.phase == .preparing || recipient.phase == .offered {
                    ProgressView()
                        .controlSize(.mini)
                }

                Text(statusDisplayLabel)
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(statusForegroundColor)
                    .padding(.horizontal, 7)
                    .padding(.vertical, 3)
                    .background(statusBackgroundColor, in: Capsule())
            }

            Text(recipientProgressSummary)
                .font(.caption.monospacedDigit())
                .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))

            if recipient.phase == .transferring, let currentFile = recipient.currentFile, !currentFile.isEmpty {
                Label(currentFile, systemImage: "doc")
                    .font(.caption)
                    .foregroundStyle(UniSyncTokens.color("text.tertiary", effectiveScheme))
                    .lineLimit(1)
            }

            if recipient.phase == .transferring || recipient.phase == .completed {
                ProgressView(value: min(max(recipient.progressFraction, 0), 1))
                    .tint(
                        recipient.phase == .completed
                            ? UniSyncTokens.color("status.success.solid", effectiveScheme)
                            : appearance.accent.solid(for: effectiveScheme)
                    )
            }

            if recipient.showsUnpaired {
                Text("This device is no longer paired. Check its transfers before sending again.")
                    .font(.caption)
                    .foregroundStyle(UniSyncTokens.color("status.warning.fg", effectiveScheme))
            } else if recipient.needsSources {
                Text("Waiting for \(recipient.peerName) to reconnect to auto-resume.")
                    .font(.caption)
                    .foregroundStyle(UniSyncTokens.color("status.warning.fg", effectiveScheme))
            } else if recipient.phase.isUnconfirmed {
                Text("Check the other device before retrying.")
                    .font(.caption)
                    .foregroundStyle(UniSyncTokens.color("status.warning.fg", effectiveScheme))
            } else if let error = recipient.errorMessage, !error.isEmpty, !recipient.phase.isCompleted {
                Text(error)
                    .font(.caption)
                    .foregroundStyle(UniSyncTokens.color("status.danger.fg", effectiveScheme))
            }

            if isSyncingText {
                HStack(spacing: 6) {
                    ProgressView().controlSize(.small)
                    Text("Syncing text…")
                        .font(.caption.weight(.medium))
                        .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                }
            } else if recipient.canRetryPendingText {
                let count = recipient.normalizedPendingTextItemIDs.count
                Text("\(count) \(count == 1 ? "text clip" : "text clips") didn’t confirm.")
                    .font(.caption)
                    .foregroundStyle(UniSyncTokens.color("status.warning.fg", effectiveScheme))
            }

            let canRetryFile = batch.canRetry(peerId: recipient.peerId)
            let canRetryText = !canRetryFile && !isSyncingText && batch.canRetryPendingText(peerId: recipient.peerId)
            if recipient.canCancel || canRetryFile || canRetryText {
                HStack(spacing: 8) {
                    if recipient.canCancel, let transferID = recipient.transferId {
                        Button("Cancel", role: .destructive) {
                            store.cancelTransfer(transferID)
                        }
                        .buttonStyle(.bordered)
                        .controlSize(.small)
                        .frame(minHeight: 44)
                        .disabled(!store.nativeReady)
                        .accessibilityIdentifier("send.recipient.\(recipient.peerId).cancel")
                    }
                    if canRetryFile || canRetryText {
                        if isRetrying {
                            HStack(spacing: 6) {
                                ProgressView().controlSize(.small)
                                Text("Retrying…")
                                    .font(.caption.weight(.medium))
                                    .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                            }
                            .frame(minHeight: 36)
                        } else {
                            Button {
                                Task { await store.retryBatchRecipient(batchID: batch.id, peerID: recipient.peerId) }
                            } label: {
                                Label(canRetryText ? "Retry text" : "Retry", systemImage: "arrow.clockwise")
                            }
                            .buttonStyle(UniSyncSecondaryButtonStyle(schemeOverride: effectiveScheme))
                            .disabled(!store.nativeReady)
                            .accessibilityIdentifier("send.recipient.\(recipient.peerId).retry")
                        }
                    }
                }
            }
        }
        .padding(10)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(
            UniSyncTokens.color("surface.overlay", effectiveScheme),
            in: RoundedRectangle(cornerRadius: 8, style: .continuous)
        )
        .overlay(
            RoundedRectangle(cornerRadius: 8, style: .continuous)
                .stroke(UniSyncTokens.color("border.subtle", effectiveScheme), lineWidth: 1)
        )
    }

    private var statusDisplayLabel: String {
        if recipient.showsUnpaired { return "Unpaired" }
        if isRetrying { return "Retrying" }
        if recipient.needsSources && !recipient.phase.isActive { return "Auto-resume" }
        return recipient.phase.statusLabel
    }

    private var statusForegroundColor: Color {
        if recipient.showsUnpaired { return UniSyncTokens.color("status.warning.fg", effectiveScheme) }
        if isRetrying { return UniSyncTokens.color("e2ee.syncing.fg", effectiveScheme) }
        if recipient.needsSources && !recipient.phase.isActive {
            return UniSyncTokens.color("status.warning.fg", effectiveScheme)
        }
        switch recipient.phase {
        case .completed:
            return UniSyncTokens.color("status.success.fg", effectiveScheme)
        case .preparing, .offered, .transferring:
            return UniSyncTokens.color("e2ee.syncing.fg", effectiveScheme)
        case .unconfirmed, .queuedOffline:
            return UniSyncTokens.color("status.warning.fg", effectiveScheme)
        case .failed, .declined, .cancelled:
            return UniSyncTokens.color("status.danger.fg", effectiveScheme)
        }
    }

    private var statusBackgroundColor: Color {
        if recipient.showsUnpaired { return UniSyncTokens.color("e2ee.attention.bg", effectiveScheme) }
        if isRetrying { return UniSyncTokens.color("e2ee.syncing.bg", effectiveScheme) }
        if recipient.needsSources && !recipient.phase.isActive {
            return UniSyncTokens.color("e2ee.attention.bg", effectiveScheme)
        }
        switch recipient.phase {
        case .completed:
            return UniSyncTokens.color("e2ee.online.bg", effectiveScheme)
        case .preparing, .offered, .transferring:
            return UniSyncTokens.color("e2ee.syncing.bg", effectiveScheme)
        case .unconfirmed, .queuedOffline:
            return UniSyncTokens.color("e2ee.attention.bg", effectiveScheme)
        case .failed, .declined, .cancelled:
            return UniSyncTokens.color("signal.roseSub", effectiveScheme)
        }
    }

    private var recipientProgressSummary: String {
        let totalFiles = max(recipient.totalFiles, batch.fileCount)
        let completedFiles = recipient.phase.isCompleted ? totalFiles : recipient.completedFiles
        let totalBytes = max(recipient.totalBytes, batch.totalBytesPerRecipient)
        if recipient.phase == .preparing && totalBytes == 0 {
            return "\(totalFiles) \(totalFiles == 1 ? "file" : "files")"
        }
        let transferredBytes = recipient.phase.isCompleted ? totalBytes : recipient.transferredBytes
        let transferred = ByteCountFormatter.string(fromByteCount: transferredBytes, countStyle: .file)
        let total = ByteCountFormatter.string(fromByteCount: totalBytes, countStyle: .file)
        var parts = [
            "\(completedFiles) of \(totalFiles) \(totalFiles == 1 ? "file" : "files")",
            "\(transferred) of \(total)"
        ]
        if recipient.phase == .transferring && recipient.bytesPerSec > 0 {
            let speed = ByteCountFormatter.string(fromByteCount: recipient.bytesPerSec, countStyle: .file)
            parts.append("\(speed)/s")
        }
        if recipient.phase == .transferring, let eta = recipient.etaSecs, eta > 0 {
            parts.append(formatTransferETA(eta))
        }
        return parts.joined(separator: " · ")
    }
}

private struct InterruptedTransferRow: View {
    @EnvironmentObject private var appearance: UniSyncAppearance
    @EnvironmentObject private var store: UniSyncStore
    @Environment(\.colorScheme) private var scheme
    let record: InterruptedTransferRecord

    private var effectiveScheme: ColorScheme { appearance.effectiveScheme(for: scheme) }

    private var retryableBatch: SendBatchState? {
        guard let batchID = record.batchID,
              !record.peerDeviceId.isEmpty,
              let batch = store.sendBatches.first(where: { $0.id == batchID }),
              batch.canRetry(peerId: record.peerDeviceId) else {
            return nil
        }
        return batch
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack {
                Text("\(record.direction == "outgoing" ? "To" : "From") \(record.peerName)")
                    .font(.headline)
                Spacer()
                Label("Interrupted", systemImage: "pause.circle.fill")
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(UniSyncTokens.color("status.warning.fg", effectiveScheme))
            }
            Text("\(record.completedFiles) of \(record.totalFiles) \(record.totalFiles == 1 ? "file" : "files") · \(ByteCountFormatter.string(fromByteCount: record.transferredBytes, countStyle: .file)) of \(ByteCountFormatter.string(fromByteCount: record.totalBytes, countStyle: .file))")
                .font(.caption.monospacedDigit())
                .foregroundStyle(.secondaryText)
            Text(record.reason)
                .font(.footnote)
                .foregroundStyle(.secondaryText)
            HStack(spacing: 10) {
                if let batch = retryableBatch {
                    let isRetrying = store.isRetryingRecipient(batchID: batch.id, peerID: record.peerDeviceId)
                    Button {
                        Task { await store.retryBatchRecipient(batchID: batch.id, peerID: record.peerDeviceId) }
                    } label: {
                        Label(isRetrying ? "Retrying…" : "Retry", systemImage: "arrow.clockwise")
                    }
                    .buttonStyle(UniSyncProminentButtonStyle(accent: appearance.accent, schemeOverride: effectiveScheme))
                    .disabled(!store.nativeReady || isRetrying)
                }
                Button("Dismiss") {
                    store.dismissInterruptedTransfer(record.id)
                }
                .buttonStyle(UniSyncSecondaryButtonStyle(schemeOverride: effectiveScheme))
            }
        }
        .padding(.vertical, 4)
    }
}

private struct TransferNotePart: View {
    let text: String
    @State private var height: CGFloat = 96

    var body: some View {
        ScrollView {
            Text(verbatim: text)
                .font(.subheadline)
                .foregroundStyle(.secondaryText)
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading)
                .accessibilityLabel(Text(verbatim: "Note: \(text)"))
                .onGeometryChange(for: CGFloat.self) { min(96, ceil($0.size.height)) } action: { height = $0 }
        }
        .scrollBounceBehavior(.basedOnSize)
        .frame(height: height)
    }
}

private struct TransferRow: View {
    @EnvironmentObject private var appearance: UniSyncAppearance
    @EnvironmentObject private var store: UniSyncStore
    @Environment(\.colorScheme) private var scheme
    let transfer: NativeFileTransfer

    private var effectiveScheme: ColorScheme { appearance.effectiveScheme(for: scheme) }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack {
                Text("\(transfer.direction == "outgoing" ? "To" : "From") \(transfer.peer_device_name)")
                    .font(.headline)
                    .lineLimit(1)
                Spacer(minLength: 6)
                UniSyncPill(
                    text: transfer.needsSources && transfer.status == "failed"
                        ? "Auto-resume"
                        : transfer.status.capitalized,
                    variant: pillVariant
                )
            }

            Text(summaryLine)
                .font(.caption.monospacedDigit())
                .foregroundStyle(.secondaryText)

            ForEach(Array(transfer.incomingNoteParts.enumerated()), id: \.offset) { _, part in
                TransferNotePart(text: part)
            }

            if let currentFile = transfer.current_file, !currentFile.isEmpty, transfer.status == "transferring" {
                Label(currentFile, systemImage: "doc")
                    .font(.caption)
                    .foregroundStyle(UniSyncTokens.color("text.tertiary", effectiveScheme))
                    .lineLimit(1)
            }

            if transfer.status == "transferring" || transfer.status == "completed" {
                ProgressView(value: min(max(transfer.progressFraction, 0), 1))
                    .tint(
                        transfer.status == "completed"
                            ? UniSyncTokens.color("status.success.solid", effectiveScheme)
                            : appearance.accent.solid(for: effectiveScheme)
                    )
            }

            if transfer.direction == "outgoing" && transfer.needsSources && transfer.status == "failed" {
                Text("Waiting for \(transfer.peer_device_name) to reconnect to auto-resume.")
                    .font(.footnote)
                    .foregroundStyle(UniSyncTokens.color("status.warning.fg", effectiveScheme))
            } else if let error = transfer.error, !error.isEmpty {
                Text(error)
                    .font(.footnote)
                    .foregroundStyle(UniSyncTokens.color("status.danger.fg", effectiveScheme))
            }

            if transfer.direction == "incoming" && transfer.status == "completed" {
                if transfer.resolvedSavedPaths.isEmpty {
                    Text("No received files available.")
                        .font(.footnote)
                        .foregroundStyle(.secondaryText)
                }
                ForEach(transfer.resolvedSavedPaths, id: \.self) { path in
                    ReceivedFileActions(path: path, receivedBy: transfer.updatedAt)
                }
            } else if transfer.direction == "incoming" && transfer.status == "offered" {
                HStack(spacing: 10) {
                    Button("Accept") { store.acceptTransfer(transfer.id) }
                        .buttonStyle(UniSyncProminentButtonStyle(accent: appearance.accent, schemeOverride: effectiveScheme))
                    Button("Decline", role: .destructive) { store.declineTransfer(transfer.id) }
                        .buttonStyle(.bordered)
                        .frame(minHeight: 44)
                }
            } else if transfer.status == "transferring"
                || (transfer.direction == "outgoing" && (transfer.status == "offered" || transfer.needsSources)) {
                Button("Cancel transfer", role: .destructive) { store.cancelTransfer(transfer.id) }
                    .buttonStyle(.bordered)
                    .frame(minHeight: 44)
                    .disabled(!store.nativeReady)
            }
        }
        .padding(.vertical, 4)
    }

    private var pillVariant: UniSyncPill.Variant {
        switch transfer.status {
        case "completed": return .status("online")
        case "transferring", "offered": return .status("syncing")
        case "failed", "declined", "cancelled": return .status("attention")
        default: return .neutral
        }
    }

    private var summaryLine: String {
        let transferred = ByteCountFormatter.string(fromByteCount: transfer.transferred_bytes, countStyle: .file)
        let total = ByteCountFormatter.string(fromByteCount: transfer.total_bytes, countStyle: .file)
        var parts = [
            "\(transfer.total_files) \(transfer.total_files == 1 ? "file" : "files")",
            "\(transferred) of \(total)"
        ]
        if transfer.status == "transferring" && transfer.bytes_per_sec > 0 {
            let rate = ByteCountFormatter.string(fromByteCount: transfer.bytes_per_sec, countStyle: .file)
            parts.append("\(rate)/s")
        }
        if transfer.status == "transferring", let eta = transfer.eta_secs, eta > 0 {
            parts.append(formatTransferETA(eta))
        }
        return parts.joined(separator: " · ")
    }
}

private struct ReceivedFileActions: View {
    @EnvironmentObject private var store: UniSyncStore
    @State private var preview: URL?
    @State private var export: ReceivedFileExport?
    let path: String
    let receivedBy: Date?

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Label((path as NSString).lastPathComponent, systemImage: "doc")
                .font(.subheadline.weight(.medium))
                .lineLimit(2)
                .truncationMode(.middle)
            HStack {
                Button("Open") {
                    guard let url = resolve() else { return }
                    guard QLPreviewController.canPreview(url as NSURL) else {
                        store.showToast("No preview available. Try Save or Share.", symbol: "doc")
                        return
                    }
                    preview = url
                }
                Button("Save") {
                    if let url = resolve() { export = .save(url) }
                }
                Button("Share") {
                    if let url = resolve() { export = .share(url) }
                }
            }
            .buttonStyle(.bordered)
            .frame(minHeight: 44)
        }
        .quickLookPreview($preview)
        .sheet(item: $export) { $0 }
    }

    private func resolve() -> URL? {
        let profile = store.profileResolution.directory
        let url = ReceivedFile.resolve(
            path, receivedBy: receivedBy, profileDirectory: profile,
            legacyProfiles: UniSyncSharedContainer.legacyProfiles(for: profile)
        )
        if url == nil {
            store.showToast("This received file is unavailable.", symbol: "exclamationmark.triangle", kind: .warning)
        }
        return url
    }
}

private enum ReceivedFileExport: Hashable, Identifiable, UIViewControllerRepresentable {
    case save(URL)
    case share(URL)

    nonisolated var id: Self { self }

    func makeUIViewController(context: Context) -> UIViewController {
        switch self {
        case .save(let url):
            UIDocumentPickerViewController(forExporting: [url], asCopy: true)
        case .share(let url):
            UIActivityViewController(activityItems: [url], applicationActivities: nil)
        }
    }

    func updateUIViewController(_ controller: UIViewController, context: Context) {}
}

private func transferPlatformSymbol(for platform: String) -> String {
    let lower = platform.lowercased()
    if lower.contains("mac") || lower.contains("darwin") { return "laptopcomputer" }
    if lower.contains("ipad") { return "ipad" }
    if lower.contains("ios") || lower.contains("iphone") { return "iphone" }
    if lower.contains("android") { return "iphone.gen3" }
    if lower.contains("win") { return "desktopcomputer" }
    if lower.contains("linux") { return "display" }
    return "laptopcomputer"
}

private extension NativeFileTransfer {
    var awaitsAnswer: Bool { direction == "incoming" && status == "offered" }
}

private func formatTransferETA(_ seconds: Int64) -> String {
    if seconds < 60 { return "\(seconds)s left" }
    let minutes = seconds / 60
    let remSeconds = seconds % 60
    if minutes < 60 {
        return remSeconds > 0 ? "\(minutes)m \(remSeconds)s left" : "\(minutes)m left"
    }
    let hours = minutes / 60
    let remMinutes = minutes % 60
    return remMinutes > 0 ? "\(hours)h \(remMinutes)m left" : "\(hours)h left"
}

// A received Transferable file only exists during the import callback.
// Hold a private copy until the draft is removed or the native transfer finishes staging it.
private final class DropDirectory: Sendable {
    let url: URL
    init() throws {
        url = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString, isDirectory: true)
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: false)
    }
    deinit { try? FileManager.default.removeItem(at: url) }
}

private struct TransferDraftFile: Identifiable, Transferable {
    let id = UUID()
    let url: URL
    private var owner: DropDirectory?

    init(url: URL) { self.url = url }

    private init(copying source: URL) throws {
        let directory = try DropDirectory()
        let staged = try SendStageManager.stageItem(from: source, into: directory.url)
        owner = directory
        url = staged.url
    }

    static var transferRepresentation: some TransferRepresentation {
        // Request file-provider representations. A path supplied as raw data should
        // never give a drag source access to an arbitrary file in this app's sandbox.
        FileRepresentation(importedContentType: .folder) { file in try TransferDraftFile(copying: file.file) }
        FileRepresentation(importedContentType: .data) { file in try TransferDraftFile(copying: file.file) }
    }
}
