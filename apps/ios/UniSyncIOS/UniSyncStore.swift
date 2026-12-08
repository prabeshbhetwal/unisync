import SwiftUI
#if canImport(UIKit)
import ImageIO
import UIKit
import UniformTypeIdentifiers
#endif

enum NativeStoreState: Equatable { case local, starting, ready, failed }

@MainActor final class UniSyncStore: ObservableObject {
    @Published var items: [PasteItem] = []
    @Published var circle = CircleStatus()
    @Published private(set) var nearbyDevices: [NativeNearbyDevice] = []
    @Published private(set) var nearbyPairing: NativeNearbyPairing?
    @Published private(set) var requestingPairing = false
    @Published private(set) var offeringPairing = false
    @Published private(set) var joiningPairing = false
    @Published private(set) var pairingSession: PairingSession?
    @Published private(set) var capturing = false
    @Published var query = ""
    @Published var filter: FeedFilter = .all
    @Published var selected: [UUID] = []
    @Published var pendingDeletes: [PendingDeleteToast] = []
    @Published var arrival: ArrivalToast?
    @Published var message: String?
    @Published var autoCapture = false
    @Published var transfers: [NativeFileTransfer] = []
    @Published var autoAcceptTransfers = true
    @Published var updateInfo: NativeUpdateCheck?
    @Published var checkingUpdates = false
    @Published private(set) var nativeState: NativeStoreState = .local
    private var deleteTasks: [UUID: Task<Void, Never>] = [:]
    private var statusGeneration = 0
    private var presencePoll: Task<Void, Never>?
    private var refreshTask: Task<Void, Never>?
    private var refreshPending = false
    private var eventRefresh: Task<Void, Never>?
    private var pendingArrivalID: UUID?
    private var pairingExpiration: Task<Void, Never>?
    private var copyTask: Task<Void, Never>?
    private var appActive = true
    private var ownPasteboardChange: Int?
    private var pinUpdates: Set<UUID> = []
    private var materializedItems: [UUID: [URL]] = [:]
    private var materializationTasks: [UUID: Task<[URL], Error>] = [:]
    private var transferStages: [String: URL] = [:]
    private let profileDirectory = URL.applicationSupportDirectory.appending(path: "UniSync", directoryHint: .isDirectory)
    private let cacheDirectory = URL.cachesDirectory.appending(path: "UniSync", directoryHint: .isDirectory)
    private let bridge = UniSyncIOSBridge.shared
    var nativeMode: Bool { nativeState != .local }
    var nativeReady: Bool { nativeState == .ready }

    init() {
        guard bridge.available, ProcessInfo.processInfo.environment["XCODE_RUNNING_FOR_PREVIEWS"] != "1" else { return }
        nativeState = .starting
        let directory = profileDirectory
        do { try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true) }
        catch { nativeState = .failed; message = "Could not prepare native storage: \(error.localizedDescription)"; return }
        #if canImport(UIKit)
        let deviceName = UIDevice.current.name
        #else
        let deviceName = "iOS device"
        #endif
        UniSyncIOSBridge.onEvent = { [weak self] in self?.receive($0) }
        let transferRoot = cacheDirectory.appending(path: "transfer-staging", directoryHint: .isDirectory)
        Task { [weak self] in
            let response = await Task.detached {
                let bridge = UniSyncIOSBridge.shared
                let response = bridge.start(dataDir: directory.path, deviceName: deviceName)
                if let result = try? Self.decode(response) as NativeStart, result.already_running != true {
                    bridge.cleanupClipboardImports()
                    // The outgoing worker and its local source map are process-local.
                    try? FileManager.default.removeItem(at: transferRoot)
                }
                return response
            }.value
            guard let self else { return }
            do {
                let _: NativeStart = try Self.decode(response)
                self.nativeState = .ready
                self.refresh()
                self.startPresencePoll()
            } catch { self.nativeState = .failed; self.message = "Native engine could not start: \(error.localizedDescription)" }
        }
    }
    var filtered: [PasteItem] {
        items.filter { filter.matches($0) && (query.isEmpty || $0.text.localizedCaseInsensitiveContains(query) || $0.tags.contains { $0.localizedCaseInsensitiveContains(query) }) }
    }
    private nonisolated static func decode<T: Decodable>(_ json: String) throws -> T {
        let result = try JSONDecoder().decode(NativeResult<T>.self, from: Data(json.utf8))
        guard result.ok, let value = result.data else { throw NativeError(message: result.error ?? "Unexpected native response") }
        return value
    }
    func refresh() {
        guard nativeReady else { return }
        refreshPending = true
        guard refreshTask == nil else { return }
        refreshTask = Task { [weak self] in
            while let self, self.refreshPending {
                self.refreshPending = false
                let arrivalID = self.pendingArrivalID
                self.statusGeneration += 1
                let statusGen = self.statusGeneration
                let responses = await Task.detached {
                    let bridge = UniSyncIOSBridge.shared
                    return (bridge.search(limit: 200), bridge.status(), bridge.listTransfers())
                }.value
                do {
                    let records: [NativeRecord] = try Self.decode(responses.0)
                    let items = records.map(\.item)
                    if items != self.items { self.items = items }
                    if self.appActive, let arrivalID,
                       let item = items.first(where: { $0.id == arrivalID }) {
                        self.arrival = ArrivalToast(item: item)
                        if self.pendingArrivalID == arrivalID { self.pendingArrivalID = nil }
                    }
                } catch {
                    self.message = "Could not refresh clipboard history: \(error.localizedDescription)"
                }
                if statusGen == self.statusGeneration, let status: NativeStatus = try? Self.decode(responses.1) {
                    self.apply(status)
                }
                if let list: [NativeFileTransfer] = try? Self.decode(responses.2) { self.applyTransfers(list) }
            }
            self?.refreshTask = nil
        }
    }

    func setAppActive(_ active: Bool) {
        appActive = active
        if active {
            noteForeground()
        } else {
            cancelPairing()
            copyTask?.cancel()
            eventRefresh?.cancel()
            eventRefresh = nil
            pendingArrivalID = nil
        }
    }

    func noteForeground() {
        guard nativeReady else { return }
        Task.detached { _ = UniSyncIOSBridge.shared.refreshConnectivity() }
        refresh()
    }

    private func receive(_ event: NativeEvent) {
        switch event {
        case .pairingCompleted: cancelPairing()
        case .remotePaste(let id): if appActive { pendingArrivalID = id }
        case .changed: break
        }
        guard appActive, nativeReady, eventRefresh == nil else { return }
        eventRefresh = Task { [weak self] in
            try? await Task.sleep(for: .milliseconds(250))
            guard !Task.isCancelled, let self else { return }
            self.eventRefresh = nil
            self.refresh()
        }
    }

    /// Re-reads peer presence without replacing the clipboard list, so a missed engine callback cannot leave a device online.
    func refreshPresence() {
        guard nativeReady else { return }
        statusGeneration += 1
        let generation = statusGeneration
        Task { [weak self] in
            let response = await Task.detached { UniSyncIOSBridge.shared.status() }.value
            guard let self, generation == self.statusGeneration else { return }
            if let status: NativeStatus = try? Self.decode(response) { self.apply(status) }
        }
    }

    private func apply(_ status: NativeStatus) {
        circle = CircleStatus(peers: status.peers.filter { !$0.is_self }.map(\.peer), epoch: status.circle_id == nil ? nil : status.circle_epoch)
        nearbyDevices = (status.nearby_unpaired ?? []).filter(\.supports_nearby_pairing)
        nearbyPairing = status.nearby_pairing
    }

    func requestNearbyPairing(_ peer: NativeNearbyDevice) {
        guard nativeReady, !requestingPairing else { return }
        requestingPairing = true
        Task { [weak self] in
            let response = await Task.detached { UniSyncIOSBridge.shared.requestNearbyPairing(peer.id) }.value
            guard let self else { return }
            self.requestingPairing = false
            do {
                let result: NativeNearbyPairingResult = try Self.decode(response)
                self.message = "Paired with \(result.peer_name)."
            } catch { self.message = error.localizedDescription }
            self.refreshPresence()
        }
    }

    func respondToNearbyPairing(_ prompt: NativeNearbyPairing, approve: Bool) {
        Task { [weak self] in
            let response = await Task.detached {
                UniSyncIOSBridge.shared.respondToNearbyPairing(prompt.id, approve: approve)
            }.value
            guard let self else { return }
            do { let _: NativeNearbyPairingDecision = try Self.decode(response) }
            catch { self.message = error.localizedDescription }
            self.refreshPresence()
        }
    }

    private func startPresencePoll() {
        presencePoll?.cancel()
        presencePoll = Task { [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(for: .seconds(4))
                guard !Task.isCancelled else { return }
                if self?.appActive == true { self?.refresh() }
            }
        }
    }
    func capture() { captureFromPasteboard() }

    func captureFromPasteboard() {
        #if canImport(UIKit)
        guard canBeginCapture() else { return }
        let pasteboard = UIPasteboard.general
        let formats = pasteboard.types
        guard pasteboard.changeCount != ownPasteboardChange, !ClipboardProvider.isProtected(formats) else {
            message = "This clipboard content is already in UniSync or is marked private."
            return
        }
        captureFromPasteboard(pasteboard.itemProviders, formats: formats)
        #else
        message = "Clipboard access is unavailable."
        #endif
    }

    #if canImport(UIKit)
    func captureFromPasteboard(_ providers: [NSItemProvider]) {
        guard UIPasteboard.general.changeCount != ownPasteboardChange else {
            message = "This clipboard content is already in UniSync."
            return
        }
        captureFromPasteboard(providers, formats: providers.flatMap(\.registeredTypeIdentifiers))
    }

    private func captureFromPasteboard(_ providers: [NSItemProvider], formats: [String]) {
        guard canBeginCapture() else { return }
        let formats = Array(Set(formats + providers.flatMap(\.registeredTypeIdentifiers)))
        guard !ClipboardProvider.isProtected(formats) else {
            message = "This clipboard content is already in UniSync or is marked private."
            return
        }
        guard !providers.isEmpty else { message = "No supported content on the clipboard."; return }
        beginCapture { staging in
            var payloads: [ClipboardPayload] = []
            for provider in providers {
                if let payload = try await ClipboardProvider.read(provider, formats: formats, into: staging) {
                    payloads.append(payload)
                }
            }
            return payloads
        }
    }
    #endif

    func importFiles(_ urls: [URL]) {
        guard canBeginCapture(), !urls.isEmpty else { return }
        beginCapture { staging in
            let files = try await Task.detached {
                try urls.map { try ClipboardFiles.stage($0, in: staging) }
            }.value
            return files.map { .file($0, formats: []) }
        }
    }

    private func canBeginCapture() -> Bool {
        guard appActive, !capturing else { return false }
        guard !nativeMode || nativeReady else { message = "The native engine is not ready."; return false }
        return true
    }

    private func beginCapture(load: @escaping @MainActor (URL) async throws -> [ClipboardPayload]) {
        capturing = true
        let native = nativeReady
        let root = native ? profileDirectory : cacheDirectory
        let imports = root.appending(path: "clipboard-imports", directoryHint: .isDirectory)
        let staging = imports.appending(path: UUID().uuidString, directoryHint: .isDirectory)
        Task { [weak self] in
            guard let self else { return }
            defer { self.capturing = false }
            do {
                if native {
                    try FileManager.default.createDirectory(at: imports, withIntermediateDirectories: true)
                    var owned = imports
                    var values = URLResourceValues()
                    values.isExcludedFromBackup = true
                    try owned.setResourceValues(values)
                }
                let payloads = try await load(staging)
                guard self.appActive else { throw NativeError(message: "Return to UniSync to capture clipboard content.") }
                guard !payloads.isEmpty else { throw NativeError(message: "No supported content on the clipboard.") }
                if native {
                    try await self.captureNative(payloads)
                } else {
                    self.captureLocal(payloads)
                }
            } catch {
                self.message = "Capture failed: \(error.localizedDescription)"
            }
            if native {
                await Task.detached { UniSyncIOSBridge.shared.cleanupClipboardImports() }.value
                self.refresh()
            } else if !self.materializedItems.values.joined().contains(where: { $0.deletingLastPathComponent() == staging }) {
                try? FileManager.default.removeItem(at: staging)
            }
        }
    }

    private func captureNative(_ payloads: [ClipboardPayload]) async throws {
        let responses = await Task.detached {
            let bridge = UniSyncIOSBridge.shared
            var responses: [String] = []
            let files = payloads.compactMap(\.fileURL)
            if !files.isEmpty {
                let formats = payloads.flatMap(\.formats)
                responses.append(bridge.capture(files: NativeFilesInput(paths: files.map(\.path), formats: formats)))
            }
            for payload in payloads {
                switch payload {
                case .text(let text): responses.append(bridge.capture(text))
                case .image(let bytes, let metadata): responses.append(bridge.capture(image: bytes, metadata: metadata))
                case .file: break
                }
            }
            return responses
        }.value
        let results = responses.map { response in Result { try Self.decode(response) as NativeCapture } }
        if let error = results.compactMap({ result -> Error? in
            if case .failure(let error) = result { return error }
            return nil
        }).first { throw error }
        if results.allSatisfy({ (try? $0.get().suppressed) == true }) {
            message = "This clipboard content was already captured or is protected."
        }
    }

    private func captureLocal(_ payloads: [ClipboardPayload]) {
        let files = payloads.compactMap(\.fileURL)
        if let first = files.first {
            let name = files.count == 1 ? first.lastPathComponent : "\(files.count) files"
            let item = PasteItem(type: .file, text: name, fileName: name)
            materializedItems[item.id] = files
            items.insert(item, at: 0)
        }
        for payload in payloads {
            switch payload {
            case .text(let text):
                let type: PasteContentType = text.html != nil || text.rtf != nil ? .richHtml
                    : URL(string: text.text)?.scheme != nil ? .url : .plainText
                items.insert(PasteItem(type: type, text: text.text, clipboardHTML: text.html, clipboardRTF: text.rtf), at: 0)
            case .image(let data, let metadata):
                items.insert(PasteItem(type: .image, text: "Image", byteSize: data.count, data: data, mimeType: metadata.mime_type), at: 0)
            case .file: break
            }
        }
    }

    func offerPairing() {
        guard nativeReady, appActive, pairingSession == nil, !offeringPairing, !joiningPairing else { return }
        offeringPairing = true
        defer { offeringPairing = false }
        do {
            let result: NativePinOffer = try Self.decode(bridge.offerPin())
            let session = result.session
            pairingSession = session
            pairingExpiration = Task { [weak self] in
                try? await Task.sleep(for: .seconds(max(0, session.expiresAt.timeIntervalSinceNow)))
                guard !Task.isCancelled else { return }
                self?.cancelPairing()
            }
        } catch { message = "Could not show a PIN: \(error.localizedDescription)" }
    }

    func cancelPairing() {
        pairingExpiration?.cancel()
        pairingExpiration = nil
        if pairingSession != nil { bridge.cancelPin() }
        pairingSession = nil
    }

    func joinPairing(pin: String, address: String) {
        let target = address.trimmingCharacters(in: .whitespacesAndNewlines)
        guard pin.utf8.count == 6, pin.utf8.allSatisfy({ (48...57).contains($0) }), !target.isEmpty else {
            message = "Enter the invitation address and six-digit PIN."
            return
        }
        join { UniSyncIOSBridge.shared.joinPin(address: target, pin: pin) }
    }

    func pairWithQr(_ uri: String) {
        guard nativeReady else { message = "Pairing requires the native engine."; return }
        guard uri.hasPrefix("unisync://pair/v1/") else { message = "Enter a valid UniSync pairing link."; return }
        join { UniSyncIOSBridge.shared.pairWithQr(uri) }
    }

    private func join(_ connect: @escaping @Sendable () -> String) {
        guard appActive, nativeReady, !joiningPairing else { return }
        cancelPairing()
        joiningPairing = true
        Task { [weak self] in
            let response = await Task.detached(operation: connect).value
            guard let self else { return }
            self.joiningPairing = false
            do { let result: NativePair = try Self.decode(response); self.message = "Paired with \(result.peer_name)."; self.refresh() }
            catch { self.message = "Pairing failed: \(error.localizedDescription)" }
        }
    }
    func copy(_ item: PasteItem) {
        #if canImport(UIKit)
        copyItems([item])
        #endif
    }

    func copyPlainText(_ item: PasteItem) {
        #if canImport(UIKit)
        copyItems([item], plainText: true)
        #endif
    }

    func copySelected() {
        let copies = selected.compactMap { id in items.first { $0.id == id } }
        selected = []
        #if canImport(UIKit)
        copyItems(copies)
        #endif
    }

    #if canImport(UIKit)
    private func copyItems(_ copies: [PasteItem], plainText: Bool = false) {
        guard appActive, !copies.isEmpty else { return }
        copyTask?.cancel()
        copyTask = Task { [weak self] in
            guard let self else { return }
            do {
                for (index, item) in copies.enumerated() {
                    if index > 0 { try await Task.sleep(for: .seconds(1)) }
                    try await self.writeClipboard(item, plainText: plainText)
                }
            } catch is CancellationError {
                return
            } catch { self.message = "Copy failed: \(error.localizedDescription)" }
        }
    }

    private func writeClipboard(_ item: PasteItem, plainText: Bool) async throws {
        let pasteboard = UIPasteboard.general
        switch item.type {
        case .file:
            let urls = try await prepareAttachments(item)
            let providers = try urls.map(ClipboardProvider.fileProvider)
            try Task.checkCancellation()
            pasteboard.setItemProviders(providers, localOnly: true, expirationDate: nil)
        case .image:
            let bytes = try await fullImageData(item)
            let type = ClipboardProvider.imageType(bytes) ?? item.mimeType.flatMap { UTType(mimeType: $0) }
            guard let type else { throw NativeError(message: "The image format could not be identified.") }
            try Task.checkCancellation()
            pasteboard.setItems([[type.identifier: bytes, ClipboardProvider.origin: Data([1])]], options: [.localOnly: true])
        default:
            let content = try await textRepresentations(item)
            let text = content.text ?? content.rtf_b64.flatMap(ClipboardProvider.plainTextFromRTF) ?? content.html
            var values: [String: Any] = [ClipboardProvider.origin: Data([1])]
            if let text { values[UTType.utf8PlainText.identifier] = text }
            if !plainText {
                if item.type == .url, let text,
                   let url = URL(string: text.trimmingCharacters(in: .whitespacesAndNewlines)),
                   url.scheme != nil, !url.isFileURL {
                    values[UTType.url.identifier] = url
                }
                if let html = content.html { values[UTType.html.identifier] = Data(html.utf8) }
                if let rtf = content.rtf_b64 { values[UTType.rtf.identifier] = rtf }
            }
            guard values.count > 1 else { throw NativeError(message: "No text representation is available.") }
            try Task.checkCancellation()
            pasteboard.setItems([values], options: [.localOnly: true])
        }
        ownPasteboardChange = pasteboard.changeCount
    }
    #endif

    private func textRepresentations(_ item: PasteItem) async throws -> NativeItemText {
        guard !nativeMode || nativeReady else { throw NativeError(message: "The native engine is not ready.") }
        if !nativeReady { return NativeItemText(text: item.text, html: item.clipboardHTML, rtf_b64: item.clipboardRTF) }
        let id = item.id
        return try await Task.detached { try Self.decode(UniSyncIOSBridge.shared.itemText(id)) }.value
    }

    func fullText(_ item: PasteItem) async throws -> String {
        let content = try await textRepresentations(item)
        if let text = content.text { return text }
        #if canImport(UIKit)
        if let rtf = content.rtf_b64, let text = ClipboardProvider.plainTextFromRTF(rtf) { return text }
        #endif
        if let html = content.html { return html }
        throw NativeError(message: "No plain text is available for this item.")
    }

    func fullImageData(_ item: PasteItem) async throws -> Data {
        guard item.type == .image else { throw NativeError(message: "This item is not an image.") }
        guard nativeMode else {
            if let data = item.data { return data }
            throw NativeError(message: "Image data is unavailable.")
        }
        guard let url = try await prepareAttachments(item).first else {
            throw NativeError(message: "Image data is unavailable.")
        }
        return try await Task.detached { try Data(contentsOf: url, options: .mappedIfSafe) }.value
    }

    func prepareAttachments(_ item: PasteItem) async throws -> [URL] {
        guard item.type == .file || item.type == .image else {
            throw NativeError(message: "This item has no attachments.")
        }
        if let urls = materializedItems[item.id], urls.allSatisfy({ FileManager.default.fileExists(atPath: $0.path) }) {
            return urls
        }
        if let task = materializationTasks[item.id] { return try await task.value }
        guard !nativeMode || nativeReady else { throw NativeError(message: "The native engine is not ready.") }
        let native = nativeReady
        let directory = cacheDirectory.appending(path: "clipboard-materialized/\(item.id.uuidString)", directoryHint: .isDirectory)
        let task = Task.detached { try Self.materialize(item, native: native, at: directory) }
        materializationTasks[item.id] = task
        defer { materializationTasks[item.id] = nil }
        let urls = try await task.value
        materializedItems[item.id] = urls
        if native, let index = items.firstIndex(where: { $0.id == item.id }) { items[index].cached = true }
        return urls
    }

    private nonisolated static func materialize(_ item: PasteItem, native: Bool, at directory: URL) throws -> [URL] {
        let manager = FileManager.default
        let receipt = directory.appending(path: "paths.json")
        if let data = try? Data(contentsOf: receipt), let paths = try? JSONDecoder().decode([String].self, from: data),
           !paths.isEmpty, paths.allSatisfy({ manager.fileExists(atPath: directory.appending(path: $0).path) }) {
            return paths.map { directory.appending(path: $0) }
        }
        let content = directory.appending(path: "content", directoryHint: .isDirectory)
        try manager.createDirectory(at: content, withIntermediateDirectories: true)
        let output = item.type == .file ? content : content.appending(path: Self.imageFilename(item))
        let urls: [URL]
        if native {
            let result: NativeAttachments = try Self.decode(UniSyncIOSBridge.shared.materialize(item.id, to: output))
            let paths = result.paths ?? (result.path.map { [$0] } ?? [])
            urls = paths.map { URL(fileURLWithPath: $0) }
        } else if item.type == .image, let bytes = item.data, !bytes.isEmpty {
            try bytes.write(to: output, options: .atomic)
            urls = [output]
        } else {
            throw NativeError(message: "The attachment is no longer available.")
        }
        guard !urls.isEmpty, urls.allSatisfy({ $0.path.hasPrefix(directory.path + "/") }) else {
            throw NativeError(message: "The attachment path was invalid.")
        }
        let paths = urls.map { String($0.path.dropFirst(directory.path.count + 1)) }
        try JSONEncoder().encode(paths).write(to: receipt, options: .atomic)
        return urls
    }

    private nonisolated static func imageFilename(_ item: PasteItem) -> String {
        let base = item.fileName.map { URL(fileURLWithPath: $0).deletingPathExtension().lastPathComponent } ?? "Image"
        #if canImport(UIKit)
        let ext = item.mimeType.flatMap { UTType(mimeType: $0)?.preferredFilenameExtension } ?? "png"
        #else
        let ext = "png"
        #endif
        return base + "." + ext
    }

    func togglePin(_ item: PasteItem) {
        guard let index = items.firstIndex(where: { $0.id == item.id }) else { return }
        guard nativeMode else { items[index].pinned.toggle(); return }
        guard nativeReady, pinUpdates.insert(item.id).inserted else { return }
        let pinned = !items[index].pinned
        let id = item.id
        Task { [weak self] in
            let response = await Task.detached { UniSyncIOSBridge.shared.setPinned(id, pinned: pinned) }.value
            guard let self else { return }
            self.pinUpdates.remove(id)
            do {
                let result: NativePinUpdate = try Self.decode(response)
                if let index = self.items.firstIndex(where: { $0.id == id }) { self.items[index].pinned = result.pinned }
                self.refresh()
            } catch { self.message = "Could not update pin: \(error.localizedDescription)" }
        }
    }
    func update(_ item: PasteItem) { guard !nativeMode else { return }; if let index = items.firstIndex(where: { $0.id == item.id }) { items[index] = item } }
    func delete(_ item: PasteItem) {
        guard !nativeMode, let index = items.firstIndex(where: { $0.id == item.id }) else { return }
        items.remove(at: index)
        selected.removeAll { $0 == item.id }
        pendingDeletes.append(PendingDeleteToast(item: item, index: index, expiresAt: Date().addingTimeInterval(60)))
        deleteTasks[item.id] = Task { [weak self] in
            try? await Task.sleep(for: .seconds(60))
            guard !Task.isCancelled, let self else { return }
            self.pendingDeletes.removeAll { $0.item.id == item.id }
            self.deleteTasks[item.id] = nil
        }
    }
    func undo(_ deletion: PendingDeleteToast) {
        guard deletion.expiresAt > Date(), let index = pendingDeletes.firstIndex(where: { $0.item.id == deletion.item.id }) else { return }
        deleteTasks[deletion.item.id]?.cancel(); deleteTasks[deletion.item.id] = nil
        pendingDeletes.remove(at: index)
        items.insert(deletion.item, at: min(deletion.index, items.count))
    }
    func toggleSelection(_ id: UUID) { if selected.contains(id) { selected.removeAll { $0 == id } } else { selected.append(id) } }

    func sendFiles(toPeerId peerId: String, urls: [URL], note: String? = nil) {
        Task { [weak self] in
            guard let self else { return }
            do { try await self.startFileTransfer(toPeerId: peerId, urls: urls, note: note) }
            catch { self.message = "Could not start file transfer: \(error.localizedDescription)" }
        }
    }

    func startFileTransfer(toPeerId peerId: String, urls: [URL], note: String? = nil) async throws {
        guard nativeReady else { throw NativeError(message: "Sending files requires the native engine.") }
        guard !urls.isEmpty else { throw NativeError(message: "Choose files or folders to send.") }
        let staging = cacheDirectory.appending(path: "transfer-staging/\(UUID().uuidString)", directoryHint: .isDirectory)
        let transfer: NativeFileTransfer = try await Task.detached {
            do {
                let paths = try urls.map { try ClipboardFiles.stage($0, in: staging).path }
                return try Self.decode(UniSyncIOSBridge.shared.sendFiles(toPeerId: peerId, filePaths: paths, note: note))
            } catch {
                try? FileManager.default.removeItem(at: staging)
                throw error
            }
        }.value
        transferStages[transfer.id] = staging
        if transfers.contains(where: { $0.id == transfer.id }) { applyTransfers(transfers) }
        message = "File transfer started."
        refresh()
    }

    private func applyTransfers(_ list: [NativeFileTransfer]) {
        transfers = list
        let finished = Set(["completed", "declined", "cancelled", "failed"])
        let released = list.compactMap { transfer in
            finished.contains(transfer.status) ? transferStages.removeValue(forKey: transfer.id) : nil
        }
        if !released.isEmpty {
            Task.detached { for url in released { try? FileManager.default.removeItem(at: url) } }
        }
    }

    func acceptTransfer(_ id: String) {
        guard nativeReady else { return }
        Task { [weak self] in
            _ = await Task.detached { UniSyncIOSBridge.shared.acceptTransfer(id: id) }.value
            self?.refresh()
        }
    }

    func declineTransfer(_ id: String) {
        guard nativeReady else { return }
        Task { [weak self] in
            _ = await Task.detached { UniSyncIOSBridge.shared.declineTransfer(id: id, reason: "Declined") }.value
            self?.refresh()
        }
    }

    func cancelTransfer(_ id: String) {
        guard nativeReady else { return }
        Task { [weak self] in
            _ = await Task.detached { UniSyncIOSBridge.shared.cancelTransfer(id: id, reason: "Cancelled") }.value
            self?.refresh()
        }
    }

    func setAutoAcceptTransfers(_ enabled: Bool) {
        autoAcceptTransfers = enabled
        guard nativeReady else { return }
        Task.detached { _ = UniSyncIOSBridge.shared.configureTransfers(autoAccept: enabled) }
    }

    func checkForUpdates() {
        checkingUpdates = true
        Task { [weak self] in
            let response = await Task.detached { UniSyncIOSBridge.shared.checkForUpdates() }.value
            guard let self else { return }
            self.checkingUpdates = false
            do {
                let info: NativeUpdateCheck = try Self.decode(response)
                self.updateInfo = info
                self.message = info.update_available
                    ? "Update available: v\(info.latest_version)"
                    : "UniSync is up to date (v\(info.current_version))."
            } catch {
                self.message = "Update check: \(error.localizedDescription)"
            }
        }
    }

    func openUpdateRelease(_ urlString: String) {
        bridge.openUpdateUrl(urlString)
    }
}
private struct NativeError: LocalizedError { let message: String; var errorDescription: String? { message } }

private enum ClipboardPayload: Sendable {
    case text(NativeTextInput)
    case image(Data, NativeImageInput)
    case file(URL, formats: [String])

    var fileURL: URL? {
        if case .file(let url, _) = self { return url }
        return nil
    }

    var formats: [String] {
        switch self {
        case .text(let text): text.formats
        case .image(_, let metadata): metadata.formats
        case .file(_, let formats): formats
        }
    }
}

private enum ClipboardFiles {
    static func stage(_ url: URL, in directory: URL, suggestedName: String? = nil, fileExtension: String? = nil) throws -> URL {
        guard url.isFileURL else { throw NativeError(message: "Expected a local file or folder.") }
        let manager = FileManager.default
        try manager.createDirectory(at: directory, withIntermediateDirectories: true)
        #if canImport(UIKit)
        let scoped = url.startAccessingSecurityScopedResource()
        defer { if scoped { url.stopAccessingSecurityScopedResource() } }
        var coordinatorError: NSError?
        var result: Result<URL, Error>?
        NSFileCoordinator().coordinate(readingItemAt: url, options: .withoutChanges, error: &coordinatorError) { readable in
            result = Result { try copy(readable, to: directory, suggestedName: suggestedName, fileExtension: fileExtension) }
        }
        if let coordinatorError { throw coordinatorError }
        guard let result else { throw NativeError(message: "The file provider did not grant read access.") }
        return try result.get()
        #else
        return try copy(url, to: directory, suggestedName: suggestedName, fileExtension: fileExtension)
        #endif
    }

    private static func copy(_ url: URL, to directory: URL, suggestedName: String?, fileExtension: String?) throws -> URL {
        let attributes = try url.resourceValues(forKeys: [.isDirectoryKey, .isRegularFileKey, .isSymbolicLinkKey])
        guard attributes.isSymbolicLink != true, attributes.isDirectory == true || attributes.isRegularFile == true else {
            throw NativeError(message: "Only regular files and folders can be imported.")
        }
        let candidates = [suggestedName, url.lastPathComponent].compactMap { $0 }
        guard var name = candidates.first(where: { name in
            !name.isEmpty && name != "." && name != ".." && !name.contains("/")
                && !name.contains("\\") && !name.contains("\0")
                && !name.dropFirst().hasPrefix(":")
        }) else { throw NativeError(message: "The file has an invalid name.") }
        if attributes.isDirectory != true, suggestedName == name,
           (name as NSString).pathExtension.isEmpty, let fileExtension, !fileExtension.isEmpty {
            name += "." + fileExtension
        }
        let manager = FileManager.default
        let knownNames = Set(try manager.contentsOfDirectory(atPath: directory.path).map { $0.lowercased() })
        let ext = (name as NSString).pathExtension
        let base = (name as NSString).deletingPathExtension
        var unique = name
        var index = 2
        while knownNames.contains(unique.lowercased()) {
            unique = "\(base) (\(index))" + (ext.isEmpty ? "" : ".\(ext)")
            index += 1
        }
        let destination = directory.appending(path: unique)
        try manager.copyItem(at: url, to: destination)
        return destination
    }
}

#if canImport(UIKit)
@MainActor private enum ClipboardProvider {
    static let origin = "com.unisync.origin"

    static func isProtected(_ identifiers: [String]) -> Bool {
        let protected = Set([
            origin, "unisyncorigin", "application/x-unisync-origin",
            "org.nspasteboard.concealedtype", "org.nspasteboard.transienttype",
            "org.nspasteboard.autogeneratedtype", "com.agilebits.onepassword",
            "de.petermaurer.transientpasteboardtype", "excludeclipboardcontentfrommonitorprocessing",
            "clipboard viewer ignore", "x-kde-passwordmanagerhint",
        ])
        return identifiers.contains { protected.contains($0.lowercased()) }
    }

    static func read(_ provider: NSItemProvider, formats: [String], into directory: URL) async throws -> ClipboardPayload? {
        let types = provider.registeredTypeIdentifiers.compactMap(UTType.init)
        if provider.hasItemConformingToTypeIdentifier(UTType.fileURL.identifier) {
            let url = try await loadURL(provider, file: true)
            let staged = try await Task.detached { try ClipboardFiles.stage(url, in: directory) }.value
            return .file(staged, formats: formats)
        }
        if let advertised = types.first(where: { $0.conforms(to: .image) }) {
            let bytes = try await data(provider, as: advertised.identifier)
            guard !bytes.isEmpty,
                  let mime = (imageType(bytes) ?? advertised).preferredMIMEType else {
                throw NativeError(message: "The clipboard image format could not be identified.")
            }
            let thumbnail = await Task.detached { imageThumbnail(bytes) }.value
            return .image(bytes, NativeImageInput(mime_type: mime, thumbnail: thumbnail, formats: formats))
        }
        if provider.hasItemConformingToTypeIdentifier(UTType.url.identifier) {
            let url = try await loadURL(provider, file: false)
            if url.isFileURL {
                let staged = try await Task.detached { try ClipboardFiles.stage(url, in: directory) }.value
                return .file(staged, formats: formats)
            }
            return .text(NativeTextInput(text: url.absoluteString, html: nil, rtf: nil, formats: formats))
        }
        let hasText = provider.canLoadObject(ofClass: NSString.self)
        if let fileType = types.first(where: {
            $0.conforms(to: .directory)
                || ($0.conforms(to: .data) && !$0.conforms(to: .text) && (!hasText || provider.suggestedName != nil))
                || (provider.suggestedName != nil && $0 != .plainText && $0 != .utf8PlainText
                    && $0 != .html && $0 != .rtf && $0.preferredFilenameExtension != nil)
        }) {
            return .file(try await loadFile(provider, as: fileType, into: directory), formats: formats)
        }
        let htmlData = provider.hasItemConformingToTypeIdentifier(UTType.html.identifier)
            ? try await data(provider, as: UTType.html.identifier) : nil
        let rtf = provider.hasItemConformingToTypeIdentifier(UTType.rtf.identifier)
            ? try await data(provider, as: UTType.rtf.identifier) : nil
        let html = htmlData.flatMap { String(data: $0, encoding: .utf8) }
        let text: String
        if hasText {
            text = try await loadString(provider)
        } else if let rtf {
            text = plainTextFromRTF(rtf) ?? ""
        } else {
            text = html?.replacingOccurrences(of: "<[^>]+>", with: "", options: .regularExpression) ?? ""
        }
        guard !text.isEmpty || html != nil || rtf != nil else { return nil }
        return .text(NativeTextInput(text: text, html: html, rtf: rtf, formats: formats))
    }

    static func plainTextFromRTF(_ data: Data) -> String? {
        try? NSAttributedString(data: data, options: [.documentType: NSAttributedString.DocumentType.rtf], documentAttributes: nil).string
    }

    static func fileProvider(_ url: URL) throws -> NSItemProvider {
        let attributes = try url.resourceValues(forKeys: [.contentTypeKey, .isDirectoryKey])
        let type = attributes.contentType ?? (attributes.isDirectory == true ? .folder : .data)
        let provider = NSItemProvider()
        provider.suggestedName = url.lastPathComponent
        provider.registerFileRepresentation(forTypeIdentifier: type.identifier, fileOptions: [], visibility: .all) { completion in
            completion(url, false, nil)
            return nil
        }
        provider.registerDataRepresentation(forTypeIdentifier: origin, visibility: .all) { completion in
            completion(Data([1]), nil)
            return nil
        }
        return provider
    }

    nonisolated static func imageType(_ bytes: Data) -> UTType? {
        guard let source = CGImageSourceCreateWithData(bytes as CFData, nil),
              let identifier = CGImageSourceGetType(source) else { return nil }
        return UTType(identifier as String)
    }

    private nonisolated static func imageThumbnail(_ bytes: Data) -> Data? {
        guard let source = CGImageSourceCreateWithData(bytes as CFData, nil),
              let image = CGImageSourceCreateThumbnailAtIndex(source, 0, [
                  kCGImageSourceCreateThumbnailFromImageAlways: true,
                  kCGImageSourceCreateThumbnailWithTransform: true,
                  kCGImageSourceThumbnailMaxPixelSize: 180,
              ] as CFDictionary) else { return nil }
        let bytes = NSMutableData()
        guard let dest = CGImageDestinationCreateWithData(bytes, UTType.jpeg.identifier as CFString, 1, nil) else { return nil }
        CGImageDestinationAddImage(dest, image, [kCGImageDestinationLossyCompressionQuality: 0.72] as CFDictionary)
        guard CGImageDestinationFinalize(dest) else { return nil }
        return bytes as Data
    }

    private static func data(_ provider: NSItemProvider, as identifier: String) async throws -> Data {
        try await withCheckedThrowingContinuation { continuation in
            provider.loadDataRepresentation(forTypeIdentifier: identifier) { bytes, error in
                if let bytes { continuation.resume(returning: bytes) }
                else { continuation.resume(throwing: error ?? NativeError(message: "The clipboard data is unavailable.")) }
            }
        }
    }

    private static func loadURL(_ provider: NSItemProvider, file: Bool) async throws -> URL {
        if file, !provider.canLoadObject(ofClass: NSURL.self) {
            let bytes = try await data(provider, as: UTType.fileURL.identifier)
            if let url = URL(dataRepresentation: bytes, relativeTo: nil), url.isFileURL { return url }
        }
        return try await withCheckedThrowingContinuation { continuation in
            provider.loadObject(ofClass: NSURL.self) { object, error in
                if let url = object as? URL { continuation.resume(returning: url) }
                else { continuation.resume(throwing: error ?? NativeError(message: "The clipboard URL is unavailable.")) }
            }
        }
    }

    private static func loadString(_ provider: NSItemProvider) async throws -> String {
        try await withCheckedThrowingContinuation { continuation in
            provider.loadObject(ofClass: NSString.self) { object, error in
                if let text = object as? String { continuation.resume(returning: text) }
                else { continuation.resume(throwing: error ?? NativeError(message: "The clipboard text is unavailable.")) }
            }
        }
    }

    private static func loadFile(_ provider: NSItemProvider, as type: UTType, into directory: URL) async throws -> URL {
        let name = provider.suggestedName
        let ext = type.preferredFilenameExtension
        return try await withCheckedThrowingContinuation { continuation in
            provider.loadFileRepresentation(forTypeIdentifier: type.identifier) { url, error in
                guard let url else {
                    continuation.resume(throwing: error ?? NativeError(message: "The clipboard attachment is unavailable."))
                    return
                }
                // The temporary provider URL expires when this callback returns.
                continuation.resume(with: Result {
                    try ClipboardFiles.stage(url, in: directory, suggestedName: name, fileExtension: ext)
                })
            }
        }
    }
}
#endif
