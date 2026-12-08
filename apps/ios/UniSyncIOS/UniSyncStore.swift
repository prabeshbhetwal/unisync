import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

enum NativeStoreState: Equatable { case local, starting, ready, failed }

@MainActor final class UniSyncStore: ObservableObject {
    @Published var items: [PasteItem] = []
    @Published var circle = CircleStatus()
    @Published private(set) var nearbyDevices: [NativeNearbyDevice] = []
    @Published private(set) var nearbyPairing: NativeNearbyPairing?
    @Published private(set) var requestingPairing = false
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
    private var refreshGeneration = 0
    private var statusGeneration = 0
    private var presencePoll: Task<Void, Never>?
    private let bridge = UniSyncIOSBridge.shared
    var nativeMode: Bool { nativeState != .local }
    var nativeReady: Bool { nativeState == .ready }

    init() {
        guard bridge.available, ProcessInfo.processInfo.environment["XCODE_RUNNING_FOR_PREVIEWS"] != "1" else { return }
        nativeState = .starting
        let base = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first!
        let directory = base.appendingPathComponent("UniSync", isDirectory: true)
        do { try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true) }
        catch { nativeState = .failed; message = "Could not prepare native storage: \(error.localizedDescription)"; return }
        #if canImport(UIKit)
        let deviceName = UIDevice.current.name
        #else
        let deviceName = "iOS device"
        #endif
        Task { [weak self] in
            let response = await Task.detached { UniSyncIOSBridge.shared.start(dataDir: directory.path, deviceName: deviceName) }.value
            guard let self else { return }
            do {
                let _: NativeStart = try self.decode(response)
                self.nativeState = .ready
                self.refresh()
                self.startPresencePoll()
            } catch { self.nativeState = .failed; self.message = "Native engine could not start: \(error.localizedDescription)" }
        }
    }
    var filtered: [PasteItem] {
        items.filter { filter.matches($0) && (query.isEmpty || $0.text.localizedCaseInsensitiveContains(query) || $0.tags.contains { $0.localizedCaseInsensitiveContains(query) }) }
    }
    private func decode<T: Decodable>(_ json: String) throws -> T {
        let result = try JSONDecoder().decode(NativeResult<T>.self, from: Data(json.utf8))
        guard result.ok, let value = result.data else { throw NativeError(message: result.error ?? "Unexpected native response") }
        return value
    }
    func refresh() {
        guard nativeReady else { return }
        refreshGeneration += 1
        statusGeneration += 1
        let generation = refreshGeneration
        let statusGen = statusGeneration
        Task { [weak self] in
            let responses = await Task.detached { (UniSyncIOSBridge.shared.search(limit: 200), UniSyncIOSBridge.shared.status(), UniSyncIOSBridge.shared.listTransfers()) }.value
            guard let self, generation == self.refreshGeneration else { return }
            do {
                let records: [NativeRecord] = try self.decode(responses.0)
                let status: NativeStatus = try self.decode(responses.1)
                self.items = records.map(\.item)
                if statusGen == self.statusGeneration { self.apply(status) }
                if let list: [NativeFileTransfer] = try? self.decode(responses.2) {
                    self.transfers = list
                }
            } catch { self.message = "Could not refresh native data: \(error.localizedDescription)" }
        }
    }

    /// Foreground entry: wake discovery and retries, then re-read presence. The 4s poll does not call this.
    func noteForeground() {
        guard nativeReady else { return }
        Task.detached { _ = UniSyncIOSBridge.shared.refreshConnectivity() }
        refreshPresence()
    }

    /// Re-reads peer presence without replacing the clipboard list, so a missed engine callback cannot leave a device online.
    func refreshPresence() {
        guard nativeReady else { return }
        statusGeneration += 1
        let generation = statusGeneration
        Task { [weak self] in
            let response = await Task.detached { UniSyncIOSBridge.shared.status() }.value
            guard let self, generation == self.statusGeneration else { return }
            if let status: NativeStatus = try? self.decode(response) { self.apply(status) }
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
                let result: NativeNearbyPairingResult = try self.decode(response)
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
            do { let _: NativeNearbyPairingDecision = try self.decode(response) }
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
                self?.refreshPresence()
            }
        }
    }
    func capture() {
        #if canImport(UIKit)
        guard !nativeMode || nativeReady else { message = "The native engine is not ready."; return }
        guard let text = UIPasteboard.general.string, !text.isEmpty else { message = "No text on the clipboard."; return }
        if nativeReady {
            Task { [weak self] in
                let response = await Task.detached { UniSyncIOSBridge.shared.capture(text: text) }.value
                guard let self else { return }
                do { let result: NativeCapture = try self.decode(response); if result.suppressed == true { self.message = "This item was not captured." }; self.refresh() }
                catch { self.message = "Capture failed: \(error.localizedDescription)" }
            }
        } else {
            let type: PasteContentType = URL(string: text)?.scheme.map { ["http", "https"].contains($0.lowercased()) } == true ? .url : .plainText
            items.insert(PasteItem(type: type, text: text), at: 0)
        }
        #else
        message = "Clipboard access is unavailable."
        #endif
    }
    func pairWithQr(_ uri: String) {
        guard nativeReady else { message = "Pairing requires the native engine."; return }
        guard uri.hasPrefix("unisync://pair/v1/") else { message = "Enter a valid UniSync pairing link."; return }
        Task { [weak self] in
            let response = await Task.detached { UniSyncIOSBridge.shared.pairWithQr(uri) }.value
            guard let self else { return }
            do { let result: NativePair = try self.decode(response); self.message = "Paired with \(result.peer_name)."; self.refresh() }
            catch { self.message = "Pairing failed: \(error.localizedDescription)" }
        }
    }
    func copy(_ item: PasteItem) {
        #if canImport(UIKit)
        UIPasteboard.general.string = item.text
        #endif
    }
    func copySelected() {
        let copies = selected.compactMap { id in items.first { $0.id == id } }
        selected = []
        Task { for (index, item) in copies.enumerated() { if index > 0 { try? await Task.sleep(for: .seconds(1)) }; copy(item) } }
    }
    func togglePin(_ item: PasteItem) { guard !nativeMode else { return }; if let index = items.firstIndex(where: { $0.id == item.id }) { items[index].pinned.toggle() } }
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
        guard nativeReady else { message = "Sending files requires the native engine."; return }
        let paths = urls.map(\.path)
        Task { [weak self] in
            let response = await Task.detached { UniSyncIOSBridge.shared.sendFiles(toPeerId: peerId, filePaths: paths, note: note) }.value
            guard let self else { return }
            if let _: NativeFileTransfer = try? self.decode(response) {
                self.message = "Streaming \(paths.count) file(s)…"
                self.refresh()
            } else {
                self.message = "Could not start file transfer."
            }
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
                let info: NativeUpdateCheck = try self.decode(response)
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
