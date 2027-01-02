import SwiftUI
import OSLog
#if canImport(UIKit)
import ImageIO
import UIKit
import UniformTypeIdentifiers
#endif

enum NativeStoreState: Equatable, Sendable { case local, starting, ready, suspending, suspended, failed }

struct InterruptedTransferRecord: Codable, Identifiable, Equatable, Sendable {
    let id: String
    let direction: String
    let peerDeviceId: String
    let peerName: String
    let totalFiles: Int
    let completedFiles: Int
    let transferredBytes: Int64
    let totalBytes: Int64
    let interruptedAt: Date
    let reason: String
    let batchID: UUID?

    init(
        id: String,
        direction: String,
        peerDeviceId: String = "",
        peerName: String,
        totalFiles: Int,
        completedFiles: Int,
        transferredBytes: Int64,
        totalBytes: Int64,
        interruptedAt: Date,
        reason: String,
        batchID: UUID? = nil
    ) {
        self.id = id
        self.direction = direction
        self.peerDeviceId = peerDeviceId
        self.peerName = peerName
        self.totalFiles = totalFiles
        self.completedFiles = completedFiles
        self.transferredBytes = transferredBytes
        self.totalBytes = totalBytes
        self.interruptedAt = interruptedAt
        self.reason = reason
        self.batchID = batchID
    }
}

@MainActor final class UniSyncStore: ObservableObject {
    private struct RemoteArrival: Equatable {
        let id: UUID
        let automaticPasteGeneration: Int?
        let receivedInstant: ContinuousClock.Instant
    }

    @Published var items: [PasteItem] = []
    @Published private(set) var workspaceSummary: WorkspaceSummary?
    @Published var selectedTeamID = ""
    @Published var teamActionInProgress = false
    var teamNotice: (text: String, success: Bool, teamID: String?)?
    /// A team invite opened from outside the app. Team puts it in the Join form and clears it.
    @Published var pendingTeamInvite: String?
    private static let teamRequestKey = "teams.pendingRequestID"
    var teamJoin = TeamJoinState(requestID: UserDefaults.standard.string(forKey: UniSyncStore.teamRequestKey)) {
        didSet {
            if oldValue.requestID != teamJoin.requestID {
                UserDefaults.standard.set(teamJoin.requestID, forKey: Self.teamRequestKey)
            }
        }
    }
    var teamPromptDeadline: ContinuousClock.Instant?
    private var hasLiveTeamWork: Bool {
        teamActionInProgress || (teamPromptDeadline.map { $0 > ContinuousClock.now } ?? false)
    }
    @Published var circle = CircleStatus()
    @Published private(set) var nearbyDevices: [NativeNearbyDevice] = []
    @Published private(set) var nearbyPairing: NativeNearbyPairing?
    @Published private(set) var requestingPairing = false
    @Published private(set) var offeringPairing = false
    @Published private(set) var joiningPairing = false
    /// An invitation waiting for the person to confirm it. Nothing is sent to the inviting device before that.
    @Published private(set) var pairingRequest: PairingRequest?
    @Published private(set) var pairingRequestError: String?
    @Published private(set) var pairingSession: PairingSession?
    @Published private(set) var capturing = false {
        didSet { updateCircleSyncingFlag() }
    }
    @Published var query = "" {
        didSet { if oldValue != query { resetHistory(debounce: true) } }
    }
    @Published var filter: ShelfTypeFilter = .all {
        didSet { if oldValue != filter { resetHistory() } }
    }
    @Published var pinnedOnly = false {
        didSet { if oldValue != pinnedOnly { resetHistory() } }
    }
    @Published var selectedPeerFilterID: String? {
        didSet { if oldValue != selectedPeerFilterID { resetHistory() } }
    }
    @Published private(set) var loadingHistory = false
    @Published private(set) var historyError = false
    /// The last refresh failed, so the clips on screen may be out of date.
    @Published private(set) var refreshFailed = false
    @Published private(set) var historyCursor: String?
    private var historyTask: Task<Void, Never>?
    private var recentPage: ClipboardHistoryPage?
    private var historyIDs: Set<UUID>?
    private var reloadHistoryPending = false
    private var refreshAfterPage = false
    @Published var selected: [UUID] = []
    @Published private(set) var downloadingItemIDs: Set<UUID> = []
    @Published private(set) var extractingOcrIDs: Set<UUID> = []
    @Published private(set) var pendingDeletes: [PendingDeleteToast] = []
    @Published private var deleteToastID: UUID?
    var visibleDeleteToast: PendingDeleteToast? {
        pendingDeletes.last { $0.id == deleteToastID && $0.expiresAt > deletionTime() }
    }
    @Published var arrival: ArrivalToast?
    @Published var statusToast: StatusToast?
    @Published var message: String?
    @Published var requestedTab: DockTab?
    @Published var showCircle = false
    @Published private(set) var hapticSuccessCount = 0
    @Published private(set) var hapticSelectionCount = 0
    @Published private(set) var hapticWarningCount = 0
    @Published var localOnlyDeletes: Bool {
        didSet { sharedDefaults.set(localOnlyDeletes, forKey: Self.localOnlyDeletesKey) }
    }
    @Published var automaticClipboardSync: Bool {
        didSet {
            guard automaticClipboardSync != oldValue else { return }
            sharedDefaults.set(automaticClipboardSync, forKey: UniSyncSharedContainer.automaticClipboardSyncKey)
            _ = sharedDefaults.synchronize()
            automaticPasteGeneration += 1
        }
    }
    @Published var transfers: [NativeFileTransfer] = [] {
        didSet { updateCircleSyncingFlag() }
    }
    private var pendingTextRecovery = CompanionTextRecovery(InterruptedTransferLog.loadPendingText())
    @Published private(set) var sendBatches: [SendBatchState] = [] {
        didSet {
            updateCircleSyncingFlag()
            savePendingTextIfNeeded()
        }
    }

    private func savePendingTextIfNeeded() {
        if let entries = pendingTextRecovery.changes(for: sendBatches) {
            InterruptedTransferLog.savePendingText(entries)
        }
    }
    @Published private(set) var retryingBatchRecipients: Set<String> = [] {
        didSet { updateCircleSyncingFlag() }
    }
    @Published private(set) var syncingBatchTextRecipients: Set<String> = [] {
        didSet { updateCircleSyncingFlag() }
    }
    @Published private(set) var interruptedTransfers: [InterruptedTransferRecord] = InterruptedTransferLog.load() {
        didSet { if oldValue != interruptedTransfers { InterruptedTransferLog.save(interruptedTransfers) } }
    }
    @Published private(set) var autoAcceptTransfers: Bool
    @Published private(set) var updatingAutoAcceptTransfers = false
    @Published var updateInfo: NativeUpdateCheck?
    @Published var checkingUpdates = false
    private var lastUpdateCheck = Date.distantPast
    @Published private(set) var nativeState: NativeStoreState = .local {
        didSet { updateCircleSyncingFlag() }
    }
    @Published private(set) var clipboardPolicyState: ClipboardDownloadPolicyState = .iosDefault
    @Published private(set) var policyLoaded = false
    @Published private(set) var savingPolicy = false
    @Published var policyError: String?
    @Published var policyStatusMessage: String?
    @Published private(set) var keepingOfflineIDs: Set<UUID> = []
    @Published private(set) var itemErrors: [UUID: String] = [:]
    @Published private(set) var sharedQueueEntries: [SharedQueueEntry] = []
    @Published private(set) var profileResolution: ProfileResolution
    @Published private(set) var deviceName: String
    @Published private(set) var relayURL: String
    @Published private(set) var hasRelayToken: Bool
    /// Why the saved relay can't be used as it is. Shown in the relay settings.
    @Published private(set) var relayWarning: String?
    @Published var otpConfig: OtpConfig = .default {
        didSet {
            if otpConfig.maskByDefault != oldValue.maskByDefault {
                otpMaskOverrides.removeAll()
            }
        }
    }
    /// Counts changes made here, so a read that started before one cannot put the old settings back.
    private var otpConfigChanges = 0
    private var otpConfigSave: Task<Void, Never>?
    @Published private(set) var smartLensCounts: SmartLensCounts = .empty
    @Published private(set) var activeOtps: [PasteItem] = []
    @Published private var otpMaskOverrides: [UUID: Bool] = [:]
    @Published var otpStatusMessage: String?

    private nonisolated static let localOnlyDeletesKey = "unisync.localOnlyDeletes"
    private nonisolated static let deviceNameKey = "unisync.deviceName"
    private nonisolated static let relayURLKey = "unisync.relayURL"
    private nonisolated static let relayTokenVault = SharedKeychainVault(
        service: SharedKeychainVault.defaultService,
        account: "offline-relay-token-v1"
    )

    private var deletionWrites: [UUID: Task<Bool, Never>] = [:]
    private var removalReceipts: [UUID: ClipRemoval] = [:]
    private var retainedDeletes: [(toast: PendingDeleteToast, scope: DeleteScope?)] = []
    private var deleteScope: DeleteScope?
    #if UNISYNC_STORE_TESTS
    var deletionTime: () -> Date = { Date() }
    #else
    private func deletionTime() -> Date { Date() }
    #endif
    private var undoInProgress = Set<UUID>()
    private var deleteTasks: [UUID: Task<Void, Never>] = [:]
    private var arrivalDismissTask: Task<Void, Never>?
    private var statusToastDismissTask: Task<Void, Never>?
    private var deleteToastDismissTask: Task<Void, Never>?
    private var statusGeneration = 0
    private var presencePoll: Task<Void, Never>?
    private var refreshTask: Task<Void, Never>?
    private var completedRefreshes = 0
    private var reconnectTask: Task<Void, Never>?
    private var refreshPending = false
    private var seedBackgroundArrivals = false
    private var eventRefresh: Task<Void, Never>?
    private var startEngineTask: Task<Void, Never>?
    private var stopEngineTask: Task<Void, Never>?
    private var suspendTask: Task<Void, Never>?
    private var queueDrainTask: Task<Void, Never>?
    private var pendingArrival: RemoteArrival?
    private var automaticPasteGeneration = 0
    private var lastAutoAppliedRemote: (id: UUID, copiedAt: Date, logical: UInt32)?
    private var pairingExpiration: Task<Void, Never>?
    /// Offer and cancel calls run off the main thread, one after another, so a cancel never withdraws a newer offer.
    private var pairingCalls: Task<Void, Never>?
    private var pairingOffer: UUID?
    private var pairingRequestTask: Task<Void, Never>?
    private var copyTask: Task<Void, Never>?
    private var consumingCodes = Set<UUID>()
    /// Set while a copy the person asked for is still being prepared.
    private var userCopy: UUID?
    private var appActive = false
    private var enteredBackground = false
    private var scheduledSyncRunning = false
    private var lastSyncActivity: ContinuousClock.Instant?
    private var streamingTeamTransfer = false
    private let reconnectLog = Logger(subsystem: "org.unisync.ios", category: "reconnect")
    #if DEBUG && targetEnvironment(simulator)
    private(set) var engineStartsForUITests = 0
    #endif
    private var ownPasteboardChange: Int? {
        didSet { if userCopy != nil { localClipboardChangedInstant = .now } }
    }
    private var lastObservedPasteboardChangeCount: Int?
    private var localClipboardChangedInstant: ContinuousClock.Instant?
    private var localDeviceID: String?
    private var relayConfigured = false
    private var pinUpdates: Set<UUID> = []
    private var materializationPurge: Task<Void, Never>?
    private var materializedItems: [UUID: [URL]] = [:]
    private var materializationTasks: [UUID: Task<[URL], Error>] = [:] {
        didSet { updateCircleSyncingFlag() }
    }
    private var ownerLock: DataDirOwnerLock?
    private var preparingTransfers = 0
    /// Shown while the chosen files are copied, before the batch exists.
    @Published private(set) var preparingBatch: SendBatchState?
    private var queueDrainRequested = false
    private var queueObserver: ShareQueueDarwinObserver?
    private let runtimeSnapshotWriter = DispatchQueue(label: "org.unisync.ios.runtime-snapshot", qos: .utility)
    #if canImport(UIKit)
    private var backgroundTaskID: UIBackgroundTaskIdentifier = .invalid
    private var backgroundTaskGeneration: UUID?
    #endif

    private let sharedDefaults: UserDefaults
    private var profileDirectory: URL
    /// Copying a profile from before the App Group takes as long as the history is large.
    private var profileMigration: Task<ProfileResolution, Never>?
    @Published private(set) var movingProfile = false
    private let cacheDirectory = URL.cachesDirectory.appending(path: "UniSync", directoryHint: .isDirectory)
    private let bridge = UniSyncIOSBridge.shared

    var nativeMode: Bool { nativeState != .local }
    var nativeReady: Bool { nativeState == .ready }
    var currentLocalDeviceID: String? { localDeviceID }

    var clipboardQueueEntries: [SharedQueueEntry] {
        sharedQueueEntries.filter { $0.destination == .clipboard }
    }

    var transferQueueEntries: [SharedQueueEntry] {
        sharedQueueEntries.filter { $0.destination == .directTransfer }
    }

    var pendingClipboardBadgeCount: Int {
        clipboardQueueEntries.count
    }

    var pendingTransferBadgeCount: Int {
        transfers.filter { $0.direction == "incoming" && $0.status == "offered" }.count + transferQueueEntries.count
    }

    var hasActiveTransfers: Bool {
        switch nativeState {
        case .suspending, .suspended, .failed:
            return false
        case .local, .starting, .ready:
            return transfers.contains { $0.isActive }
                || preparingTransfers > 0 || !retryingBatchRecipients.isEmpty
                || !syncingBatchTextRecipients.isEmpty
                || sendBatches.contains { $0.activeCount > 0 }
        }
    }

    var trackedBatchTransferIDs: Set<String> {
        sendBatches.reduce(into: Set<String>()) { result, batch in
            result.formUnion(batch.trackedTransferIds)
        }
    }

    func isRetryingRecipient(batchID: UUID, peerID: String) -> Bool {
        retryingBatchRecipients.contains(Self.retryKey(batchID: batchID, peerID: peerID))
    }

    func isSyncingBatchText(batchID: UUID, peerID: String) -> Bool {
        syncingBatchTextRecipients.contains(Self.retryKey(batchID: batchID, peerID: peerID))
    }

    #if UNISYNC_STORE_TESTS
    let copyBoard = UIPasteboard.withUniqueName()
    var pendingCopy: Task<Void, Never>? { copyTask }

    func waitForRefresh() async {
        await eventRefresh?.value
        await refreshTask?.value
    }

    init() {
        sharedDefaults = UserDefaults(suiteName: UUID().uuidString)!
        localOnlyDeletes = false
        automaticClipboardSync = true
        autoAcceptTransfers = false
        deviceName = "Fixture"
        relayURL = ""
        hasRelayToken = false
        profileDirectory = URL.temporaryDirectory.appending(path: UUID().uuidString)
        profileResolution = ProfileResolution(directory: profileDirectory, isSharedAppGroup: false, migratedFromLegacy: false)
        appActive = true
        nativeState = .ready
        UniSyncIOSBridge.onEvent = { [weak self] in self?.receive($0) }
    }
    #else
    var copyBoard: UIPasteboard { .general }

    init() {
        let defaults = UniSyncSharedContainer.sharedDefaults()
        UniSyncSharedContainer.migrateLegacyAutomaticClipboardSyncDefaultIfNeeded(shared: defaults)
        self.sharedDefaults = defaults
        self.localOnlyDeletes = defaults.bool(forKey: Self.localOnlyDeletesKey)
        self.automaticClipboardSync = defaults.object(forKey: UniSyncSharedContainer.automaticClipboardSyncKey) as? Bool ?? true
        self.autoAcceptTransfers = defaults.object(forKey: UniSyncSharedContainer.autoAcceptTransfersKey) as? Bool ?? true
        #if canImport(UIKit)
        let defaultName = UIDevice.current.name
        #else
        let defaultName = "iOS device"
        #endif
        let storedName = defaults.string(forKey: Self.deviceNameKey)?.trimmingCharacters(in: .whitespacesAndNewlines)
        self.deviceName = (storedName?.isEmpty == false ? storedName : nil) ?? defaultName
        self.relayURL = defaults.string(forKey: Self.relayURLKey)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        self.hasRelayToken = ((try? Self.relayTokenVault.load())?.isEmpty == false)
        let resolution: ProfileResolution
        if bridge.available, UniSyncSharedContainer.needsProfileMigration() {
            profileMigration = Task { await NativeCalls.run { UniSyncSharedContainer.resolveAndMigrateMainAppProfileDirectory() } }
            movingProfile = true
            resolution = ProfileResolution(
                directory: UniSyncSharedContainer.sharedProfileDirectoryURL() ?? URL.applicationSupportDirectory,
                isSharedAppGroup: true, migratedFromLegacy: false
            )
        } else {
            resolution = UniSyncSharedContainer.resolveAndMigrateMainAppProfileDirectory()
        }
        self.profileResolution = resolution
        self.profileDirectory = resolution.directory
        self.queueObserver = ShareQueueDarwinObserver { [weak self] in
            Task { @MainActor [weak self] in
                guard let self, self.canDrainSharedQueue else { return }
                self.drainSharedQueue()
            }
        }

        refreshSharedQueueSnapshot()

        guard bridge.available, ProcessInfo.processInfo.environment["XCODE_RUNNING_FOR_PREVIEWS"] != "1" else {
            return
        }
        UniSyncIOSBridge.onEvent = { [weak self] in self?.receive($0) }
        nativeState = .suspended
    }

    #endif

    private var historyQuery: ClipboardHistoryQuery {
        ClipboardHistoryQuery(
            text: query.trimmingCharacters(in: .whitespacesAndNewlines),
            filter: filter,
            pinnedOnly: pinnedOnly,
            deviceID: selectedPeerFilterID == "local-self" ? localDeviceID : selectedPeerFilterID
        )
    }

    private nonisolated static func fetchHistory(
        _ query: ClipboardHistoryQuery, cursor: String? = nil
    ) throws -> ClipboardHistoryPage {
        let args = try query.arguments(cursor: cursor)
        return try decode(UniSyncIOSBridge.shared.workspace("shelf.query", args))
    }

    private func matchesWorkspace(_ page: ClipboardHistoryPage) -> Bool {
        guard let summary = workspaceSummary else { return false }
        return page.spaces == summary.spaces && page.scope == summary.scope && page.workSafe == summary.work_safe
    }

    // Keep the unfiltered head available to arrivals, Copied Stack and Quick Shelf.
    // Only the matching IDs belong in the feed. Both sets use the same mutable rows.
    private func displayHistory(_ rows: [PasteItem], cursor: String?) {
        let matches = Set(rows.map(\.id))
        historyIDs = historyQuery == ClipboardHistoryQuery() ? nil : matches
        historyCursor = cursor
        var combined = historyIDs == nil ? rows : recentPage?.appending(to: rows) ?? rows
        if !deletionWrites.isEmpty { combined.removeAll { deletionWrites[$0.id] != nil } }
        if items != combined { items = combined }
        selected.removeAll { !matches.contains($0) }
    }

    private func resetHistory(debounce: Bool = false) {
        guard nativeMode else { return }
        historyTask?.cancel()
        historyTask = nil
        refreshAfterPage = false
        loadingHistory = false
        historyError = false
        selected = []
        if historyQuery == ClipboardHistoryQuery(), let recentPage {
            displayHistory(recentPage.items, cursor: recentPage.cursor)
        } else {
            displayHistory([], cursor: nil)
            if nativeReady, recentPage != nil { loadHistory(debounce: debounce) }
        }
    }

    func loadHistory(debounce: Bool = false, refreshing: Bool = false) {
        guard nativeReady else { return }
        if loadingHistory {
            if refreshing { refreshAfterPage = true }
            return
        }
        let request = historyQuery
        let start = refreshing ? nil : historyCursor
        let targetCount = refreshing ? filtered.count : 0
        loadingHistory = true
        historyError = false
        historyTask = Task { [weak self] in
            do {
                if debounce && !request.text.isEmpty { try await Task.sleep(for: .milliseconds(250)) }
                guard let self, !Task.isCancelled else { return }
                var rows = start == nil ? [] : self.filtered
                var cursor = start
                // Rebuild the loaded range after mutations without losing the user's place.
                repeat {
                    let page = try await NativeCalls.run { [cursor] in
                        try Self.fetchHistory(request, cursor: cursor)
                    }
                    guard !Task.isCancelled, self.nativeReady, request == self.historyQuery else { return }
                    guard self.matchesWorkspace(page) else {
                        self.resetStaleHistory()
                        self.refresh()
                        return
                    }
                    rows = page.appending(to: rows)
                    cursor = page.cursor
                } while cursor != nil && rows.count < targetCount
                self.displayHistory(rows, cursor: cursor)
            } catch {
                guard !Task.isCancelled else { return }
                // Keep the clips already on screen. A failed read says nothing about whether they still exist.
                self?.historyError = true
            }
            self?.loadingHistory = false
            if self?.refreshAfterPage == true {
                self?.refreshAfterPage = false
                self?.loadHistory(refreshing: true)
            }
        }
    }

    /// Whether a clip that left the loaded list was really removed. Paging, search and failed refreshes
    /// also shorten the list, and those must not close a clip the person has open.
    func isRemoved(_ id: UUID) async -> Bool {
        if items.contains(where: { $0.id == id }) { return false }
        if deletionWrites[id] != nil || pendingDeletes.contains(where: { $0.item.id == id }) { return true }
        guard nativeMode else { return true }
        guard nativeReady else { return false }
        return await MobileWorkspace.visibility(of: id) == .hidden
    }

    private func resetStaleHistory() {
        recentPage = nil
        resetHistory()
    }

    var filtered: [PasteItem] {
        let now = Date()
        let activePeer = selectedPeerFilterID.flatMap { peerID in
            circle.peers.first { $0.deviceId == peerID }
        }
        return items.filter { item in
            if item.isOtp && item.isOtpExpired(at: now) {
                return false
            }
            if nativeMode {
                // FTS may have matched tags, OCR, or words outside the preview.
                return historyIDs?.contains(item.id) ?? true
            }
            if let peerID = selectedPeerFilterID {
                if peerID == "local-self" {
                    let isSelfOrigin = (localDeviceID != nil && item.originDeviceId == localDeviceID)
                        || item.originDeviceId == nil
                        || item.sourceDevice == "This device"
                        || item.sourceDevice == deviceName
                    if !isSelfOrigin { return false }
                } else {
                    let matchesID = item.originDeviceId == peerID
                    let matchesName = activePeer.map { item.sourceDevice.localizedCaseInsensitiveCompare($0.name) == .orderedSame } ?? false
                    if !matchesID && !matchesName { return false }
                }
            }
            return filter.matches(item) && (!pinnedOnly || item.pinned)
                && (query.isEmpty
                    || item.text.localizedCaseInsensitiveContains(query)
                    || (item.fileName?.localizedCaseInsensitiveContains(query) ?? false)
                    || (item.otpInfo?.displayServiceName.localizedCaseInsensitiveContains(query) ?? false)
                    || (item.ocrText?.localizedCaseInsensitiveContains(query) ?? false)
                    || (item.codeLanguage?.localizedCaseInsensitiveContains(query) ?? false)
                    || item.tags.contains { $0.localizedCaseInsensitiveContains(query) })
        }
    }

    func deliveryReceiptState(for item: PasteItem) -> DeliveryReceiptState {
        item.deliveryReceiptState(
            peers: circle.peers,
            localDeviceId: localDeviceID,
            downloadPolicy: activeClipboardPolicy
        )
    }

    func peerReceiptBreakdown(for item: PasteItem) -> [PeerReceiptEntry] {
        item.peerReceiptBreakdown(
            peers: circle.peers,
            localDeviceId: localDeviceID,
            localDeviceName: deviceName,
            downloadPolicy: activeClipboardPolicy
        )
    }

    func refreshDeliveryStatus(for itemID: UUID) {
        guard nativeMode, nativeReady else { return }
        Task { [weak self] in
            let status = await NativeCalls.run {
                UniSyncIOSBridge.parseDeliveryStatus(from: UniSyncIOSBridge.shared.clipboardDeliveryStatus(itemID))
            }
            guard let self, let status,
                  let index = self.items.firstIndex(where: { $0.id == itemID }) else { return }
            var item = self.items[index]
            let gated = status.gated_peer_ids ?? item.gatedPeerIds
            if item.ackedPeerIds != status.acknowledged_device_ids || item.gatedPeerIds != gated {
                item.ackedPeerIds = status.acknowledged_device_ids
                item.gatedPeerIds = gated
                self.items[index] = item
            }
        }
    }

    func downloadAttachmentInBackground(_ item: PasteItem) {
        guard (item.type == .file || item.type == .image), !downloadingItemIDs.contains(item.id) else { return }
        itemErrors[item.id] = nil
        downloadingItemIDs.insert(item.id)
        Task { [weak self] in
            guard let self else { return }
            defer { self.downloadingItemIDs.remove(item.id) }
            do {
                _ = try await self.prepareAttachments(item)
                self.hapticSuccessCount += 1
                self.showToast(
                    "Downloaded \(item.fileName ?? item.type.title)",
                    symbol: "arrow.down.circle.fill",
                    kind: .success
                )
            } catch {
                self.itemErrors[item.id] = error.localizedDescription
                self.hapticWarningCount += 1
            }
        }
    }

    func extractImageOcrInBackground(_ item: PasteItem) {
        guard item.type == .image, !extractingOcrIDs.contains(item.id) else { return }
        itemErrors[item.id] = nil
        extractingOcrIDs.insert(item.id)
        Task { [weak self] in
            guard let self else { return }
            defer { self.extractingOcrIDs.remove(item.id) }
            do {
                let bytes = try await self.fullImageData(item)
                let recognised = try await Task.detached(priority: .userInitiated) {
                    try ClipboardImageOCR.recognise(bytes)
                }.value
                try await self.requireVisible(item.id)
                let trimmed = recognised.trimmingCharacters(in: .whitespacesAndNewlines)
                if trimmed.isEmpty {
                    self.showToast("No text found in image", symbol: "text.viewfinder", kind: .info)
                } else {
                    self.saveOcrText(for: item.id, text: trimmed)
                    self.hapticSuccessCount += 1
                    self.showToast("Text extracted", symbol: "text.viewfinder", kind: .success)
                }
            } catch {
                self.itemErrors[item.id] = error.localizedDescription
                self.hapticWarningCount += 1
            }
        }
    }

    var activeClipboardPolicy: ClipboardDownloadPolicy? {
        !nativeMode || policyLoaded ? clipboardPolicyState.effective : nil
    }

    func raiseAutoSyncLimit(to limitBytes: UInt64) {
        guard let active = activeClipboardPolicy else { return }
        guard active.mode == .sizeLimit, !active.isUnlimited,
              limitBytes > active.limitBytes, limitBytes < ClipboardDownloadPolicy.unlimitedBytes else { return }
        let clamped = max(ClipboardDownloadPolicy.mib, limitBytes)
        updateClipboardDownloadPolicy(
            ClipboardDownloadPolicy(mode: .sizeLimit, limitBytes: clamped),
            applyToCircle: false
        )
        hapticSuccessCount += 1
        showToast(
            "Auto-sync limit raised to \(ClipboardDownloadPolicy.formatLimit(clamped))",
            symbol: "arrow.up.circle.fill",
            kind: .success
        )
    }

    /// How many clips a filter holds, or nil when only part of the history is loaded and the engine keeps no total.
    func clipCount(for filter: ShelfTypeFilter) -> Int? {
        let now = Date()
        let loaded = items.filter { filter.matches($0) && !($0.isOtp && $0.isOtpExpired(at: now)) }.count
        switch filter {
        case .otp: return max(loaded, smartLensCounts.codes)
        case .image: return max(loaded, smartLensCounts.count(for: .media))
        case .file: return max(loaded, smartLensCounts.count(for: .files))
        case .all, .text, .link, .code, .color: return nil
        }
    }

    func isOtpMasked(_ item: PasteItem) -> Bool {
        guard item.isOtp else { return false }
        return otpMaskOverrides[item.id] ?? otpConfig.maskByDefault
    }

    func toggleRevealOtp(_ item: PasteItem) {
        guard item.isOtp else { return }
        if isOtpMasked(item) {
            let defaultMask = otpConfig.maskByDefault
            whenVisible(item.id) {
                guard self.otpConfig.maskByDefault == defaultMask, self.isOtpMasked(item) else { return }
                self.otpMaskOverrides[item.id] = false
            }
        } else {
            otpMaskOverrides[item.id] = true
        }
        hapticSelectionCount += 1
    }

    private nonisolated static func decode<T: Decodable & Sendable>(_ json: String) throws -> T {
        let result = try JSONDecoder().decode(NativeResult<T>.self, from: Data(json.utf8))
        guard result.ok, let value = result.data else {
            throw NativeError(message: result.error ?? "Unexpected native response")
        }
        return value
    }

    // MARK: - Toasts & Deep Links

    func showToast(_ text: String, symbol: String = "checkmark.circle.fill", kind: StatusToastKind = .info, duration: Duration = .milliseconds(3200)) {
        statusToastDismissTask?.cancel()
        let toast = StatusToast(text: text, symbol: symbol, kind: kind)
        statusToast = toast
        Self.announce(text)
        statusToastDismissTask = Task { [weak self] in
            try? await Task.sleep(for: duration)
            guard !Task.isCancelled, let self, self.statusToast?.id == toast.id else { return }
            self.statusToast = nil
            self.statusToastDismissTask = nil
        }
    }

    /// Toasts are only visible, so VoiceOver has to be told about them.
    private static func announce(_ text: String) {
        var announcement = AttributedString(text)
        announcement.accessibilitySpeechAnnouncementPriority = .high
        AccessibilityNotification.Announcement(announcement).post()
    }

    /// A toast with an action must stay reachable while someone is still navigating to it by ear.
    private static var keepsActionToasts: Bool {
        #if canImport(UIKit)
        UIAccessibility.isVoiceOverRunning || UIAccessibility.isSwitchControlRunning
        #else
        false
        #endif
    }

    func dismissStatusToast() {
        statusToastDismissTask?.cancel()
        statusToastDismissTask = nil
        statusToast = nil
    }

    func presentArrival(_ item: PasteItem) {
        arrivalDismissTask?.cancel()
        let toast = ArrivalToast(item: item)
        arrival = toast
        Self.announce("New clip from \(item.sourceDevice): \(item.type.title)")
        guard !Self.keepsActionToasts else { return }
        arrivalDismissTask = Task { [weak self] in
            try? await Task.sleep(for: .milliseconds(3200))
            guard !Task.isCancelled, let self, self.arrival?.id == toast.id else { return }
            self.arrival = nil
            self.arrivalDismissTask = nil
        }
    }

    func dismissArrival() {
        arrivalDismissTask?.cancel()
        arrivalDismissTask = nil
        arrival = nil
    }

    func dismissDeleteToast() {
        deleteToastDismissTask?.cancel()
        deleteToastDismissTask = nil
        deleteToastID = nil
    }

    func handleIncomingURL(_ url: URL) {
        guard url.scheme?.lowercased() == "unisync" else { return }
        switch IncomingLink(url) {
        case .pairing:
            requestPairing(link: url.absoluteString)
        case .team(let invite):
            // The newest link wins. An older pairing question must not stay in front of the invite.
            dismissPairingRequest()
            pendingTeamInvite = invite
            WorkspaceShortcuts.shared.request = .members
        case .unreadable:
            message = "This link can’t be read. Ask for a new invite link or QR code."
        }
    }

    private func updateCircleSyncingFlag() {
        let shouldSync = capturing || hasActiveTransfers || !materializationTasks.isEmpty
        if circle.syncing != shouldSync {
            circle.syncing = shouldSync
        }
    }

    // MARK: - Engine Lifecycle, Owner Lock & Background Handoff

    private func awaitEngineReadyIfStarting() async {
        if nativeState == .starting, let startTask = startEngineTask {
            await startTask.value
        }
    }

    private func startNativeEngine() {
        guard bridge.available else { return }
        guard nativeState != .starting && nativeState != .ready else { return }
        let pendingStop = stopEngineTask
        nativeState = .starting
        if let profileMigration {
            startEngineTask = Task { [weak self] in
                await pendingStop?.value
                let resolution = await profileMigration.value
                guard let self else { return }
                self.profileMigration = nil
                self.movingProfile = false
                self.profileResolution = resolution
                self.profileDirectory = resolution.directory
                guard !Task.isCancelled, self.nativeState == .starting else { return }
                self.nativeState = .suspended
                self.startNativeEngine()
                await self.startEngineTask?.value
            }
            return
        }
        let directory = profileDirectory
        do {
            try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
            UniSyncSharedContainer.hardenProfileDirectory(directory)
        } catch {
            nativeState = .failed
            message = "Couldn’t open your saved clips: \(error.localizedDescription)"
            return
        }

        let activeDeviceName = deviceName
        let savedRelayURL = relayURL

        startEngineTask?.cancel()
        startEngineTask = Task { [weak self] in
            // Serialize with any in-flight engine suspension so stop() + lock.release()
            // always complete before a new start() can acquire the lock or boot the engine.
            if let pendingStop {
                await pendingStop.value
            }
            guard !Task.isCancelled else { return }

            let startup = Task.detached(priority: .userInitiated) { () -> Result<(DataDirOwnerLock, NativeStart, String?), Error> in
                do {
                    // Wait briefly if the Share Extension is currently finishing a short P2P push and releasing the lock.
                    var acquired: DataDirOwnerLock?
                    var lastError: Error?
                    for attempt in 0..<20 {
                        if Task.isCancelled { throw CancellationError() }
                        do {
                            acquired = try DataDirOwnerLock.tryAcquire(in: directory, role: "ios-app")
                            break
                        } catch SharedContainerError.lockBusy(let role, let pid) {
                            lastError = SharedContainerError.lockBusy(role: role, pid: pid)
                            if attempt < 19 {
                                try? await Task.sleep(for: .milliseconds(250))
                            }
                        }
                    }
                    guard let lock = acquired else {
                        throw lastError ?? SharedContainerError.lockBusy(role: "another UniSync process", pid: nil)
                    }

                    if Task.isCancelled {
                        lock.release()
                        throw CancellationError()
                    }

                    let bridge = UniSyncIOSBridge.shared
                    _ = bridge.registerSharedKeychainVault()
                    // Before starting the engine, rebase legacy SQLCipher file references once while DataDirOwnerLock is held.
                    let receipt = UniSyncSharedContainer.loadMigrationReceipt(in: directory)
                    if let receipt, !receipt.referencesRebased {
                        let rebaseResponse = bridge.rebaseClipboardPaths(
                            oldDir: receipt.legacyProfilePath,
                            sharedDir: receipt.sharedProfilePath
                        )
                        if let _: NativeRebasePathsResult = try? Self.decode(rebaseResponse) {
                            UniSyncSharedContainer.markMigrationReferencesRebased(in: directory)
                        }
                    }

                    if Task.isCancelled {
                        lock.release()
                        throw CancellationError()
                    }

                    let response = bridge.start(dataDir: directory.path, deviceName: activeDeviceName)
                    do {
                        let startResult: NativeStart = try Self.decode(response)
                        var relayWarning: String?
                        if !savedRelayURL.isEmpty {
                            let storedToken: String?
                            if var rawToken = try? Self.relayTokenVault.load(), !rawToken.isEmpty {
                                defer { SharedKeychainVault.zeroize(&rawToken) }
                                storedToken = String(data: rawToken, encoding: .utf8)
                            } else {
                                storedToken = nil
                            }
                            do {
                                relayWarning = try RelaySettings.apply(savedRelayURL, token: storedToken) {
                                    bridge.configureRelay(url: $0, token: $1)
                                }.warning.map { RelaySettings.notice(warning: $0, hasToken: storedToken != nil) }
                            } catch {
                                relayWarning = "This relay isn’t in use. \(error.localizedDescription)"
                            }
                        }
                        UniSyncSharedContainer.hardenProfileDirectory(directory)
                        if startResult.already_running != true {
                            bridge.cleanupClipboardImports()
                            UniSyncSharedContainer.sweepAbandonedMigrations()
                            SharedImportQueue.sweepAbandonedStaging()
                            // Do not wipe transfer staging on launch: Rust's TransferJournal retains
                            // pending/resumable outgoing offers (`needs_sources`) across restarts.
                            // SendStageManager sweeps orphaned directories only after a confirmed idle snapshot.
                        }
                        return .success((lock, startResult, relayWarning))
                    } catch {
                        lock.release()
                        throw error
                    }
                } catch {
                    return .failure(error)
                }
            }
            let outcome = await withTaskCancellationHandler {
                await startup.value
            } onCancel: {
                startup.cancel()
            }

            guard let self, !Task.isCancelled else {
                if case .success(let pair) = outcome {
                    _ = await NativeCalls.run {
                        _ = UniSyncIOSBridge.shared.stop()
                        pair.0.release()
                    }
                }
                return
            }

            switch outcome {
            case .success(let pair):
                self.ownerLock = pair.0
                self.relayWarning = pair.2
                #if DEBUG && targetEnvironment(simulator)
                self.engineStartsForUITests += 1
                #endif
                self.nativeState = .ready
                self.publishRuntimeSnapshot(active: self.appActive)
                self.noteForeground()
                if self.appActive { self.startPresencePoll() }
                if UserDefaults.standard.bool(forKey: "workspace.linkPreviews") {
                    _ = try? await MobileWorkspace.request("workspace.linkPreviews", ["enabled": true])
                }
                if self.appActive { Task { await MailCodes.resume() } }
            case .failure(let error):
                if error is CancellationError { return }
                self.nativeState = .failed
                self.message = "UniSync couldn't start. \(error.localizedDescription)"
            }
        }
    }

    func handleScenePhase(_ phase: ScenePhase) {
        switch phase {
        case .active:
            guard !appActive else { return }
            appActive = true
            enteredBackground = false
            suspendTask?.cancel()
            suspendTask = nil
            endBackgroundTaskIfNeeded()
            observePasteboardRevisionOnForeground()
            if nativeState == .suspended || nativeState == .suspending || nativeState == .failed {
                startNativeEngine()
            } else {
                noteForeground()
                if nativeReady && presencePoll == nil { startPresencePoll() }
                if nativeReady { Task { await MailCodes.resume() } }
            }
            publishRuntimeSnapshot(active: true)
        case .inactive:
            #if canImport(UIKit)
            if appActive && (nativeReady || nativeState == .starting) { beginBackgroundTaskIfNeeded() }
            #endif
            appActive = false
            if userCopy == nil { copyTask?.cancel() }
            pendingArrival = nil
        case .background:
            handleDidEnterBackground()
        @unknown default:
            appActive = false
        }
    }

    /// Releases engine & `instance.lock` ownership cleanly before iOS suspends SQLite WAL in the App Group container,
    /// allowing the Share Extension to run safely when the host app was previously used and minimized.
    func handleDidEnterBackground() {
        guard !enteredBackground else { return }
        enteredBackground = true
        appActive = false
        captureTickets.removeAll()
        // A copy the person started may finish in the background time iOS grants.
        if userCopy == nil { copyTask?.cancel() }
        eventRefresh?.cancel()
        eventRefresh = nil
        pendingArrival = nil
        presencePoll?.cancel()
        presencePoll = nil
        publishRuntimeSnapshot(active: false)

        #if canImport(UIKit)
        if nativeMode { UniSyncAppDelegate.scheduleBackgroundSync() }
        #endif
        startSuspensionHandoff()
    }

    private func startSuspensionHandoff() {
        guard nativeState == .ready || nativeState == .starting, !scheduledSyncRunning, suspendTask == nil else { return }
        #if canImport(UIKit)
        beginBackgroundTaskIfNeeded()
        #endif
        let enteredAt = ContinuousClock.now
        let priorRefreshes = completedRefreshes
        suspendTask = Task { [weak self] in
            guard let self else { return }
            while !Task.isCancelled && !self.appActive && self.hasHandoffTime(since: enteredAt) {
                if self.completedRefreshes != priorRefreshes && !self.hasLiveBackgroundWork
                    && enteredAt.duration(to: .now) >= .seconds(2) { break }
                self.refresh(reloadHistory: false)
                try? await Task.sleep(for: .seconds(1))
            }
            guard !Task.isCancelled, !self.appActive else { return }
            await self.releaseEngineForSuspension(reason: "iOS suspended UniSync while this transfer was in progress.")
            guard !Task.isCancelled else { return }
            self.suspendTask = nil
            self.endBackgroundTaskIfNeeded()
        }
    }

    /// The screen stays on while this is true, because iOS pauses transfers when it locks.
    var movingFiles: Bool {
        preparingBatch != nil || transfers.contains { $0.status == "transferring" }
    }

    private var hasLiveBackgroundWork: Bool {
        transfers.contains { $0.status == "transferring" } || preparingTransfers > 0
            || !retryingBatchRecipients.isEmpty || !syncingBatchTextRecipients.isEmpty
            || hasLiveTeamWork || streamingTeamTransfer
            || !materializationTasks.isEmpty || capturing || userCopy != nil
            || pairingSession != nil || joiningPairing || queueDrainTask != nil
            || nativeState == .starting
            || (lastSyncActivity.map { $0.duration(to: .now) < .seconds(5) } ?? false)
    }

    private func hasHandoffTime(since enteredAt: ContinuousClock.Instant) -> Bool {
        #if canImport(UIKit)
        guard backgroundTaskID != .invalid else { return false }
        let remaining = UIApplication.shared.backgroundTimeRemaining
        // Leave time to stop Rust and close SQLCipher before UIKit expires the grant.
        if remaining < Double.greatestFiniteMagnitude { return remaining > 8 }
        return enteredAt.duration(to: .now) < .seconds(20)
        #else
        return false
        #endif
    }

    func runScheduledSync(processing: Bool) async -> Bool {
        #if canImport(UIKit)
        if !UIApplication.shared.isProtectedDataAvailable {
            // The shared profile and identity use after-first-unlock protection and can
            // still be available while the screen is locked. Never bootstrap an identity here.
            guard var identity = try? SharedKeychainVault().load(), !identity.isEmpty else { return false }
            SharedKeychainVault.zeroize(&identity)
        }
        #endif
        guard nativeMode, !scheduledSyncRunning, !Task.isCancelled else { return false }
        if appActive { return await reconnectAndRead() }
        scheduledSyncRunning = true
        suspendTask?.cancel()
        suspendTask = nil
        endBackgroundTaskIfNeeded()
        defer {
            scheduledSyncRunning = false
            if enteredBackground && !appActive { startSuspensionHandoff() }
        }
        startNativeEngine()

        let started = ContinuousClock.now
        let catchUpWindow: Duration = processing ? .seconds(20) : .seconds(8)
        let deadline = started.advanced(by: processing ? .seconds(52) : .seconds(22))
        var readySince: ContinuousClock.Instant?
        let priorRefreshes = completedRefreshes
        while !Task.isCancelled, !appActive, ContinuousClock.now < deadline {
            if nativeReady {
                if readySince == nil { readySince = .now }
                if let readySince, readySince.duration(to: .now) >= catchUpWindow,
                   completedRefreshes != priorRefreshes, !hasLiveBackgroundWork { break }
                refresh(reloadHistory: false)
            } else if nativeState == .failed { break }
            try? await Task.sleep(for: .seconds(1))
        }
        if !appActive {
            await releaseEngineForSuspension(reason: "iOS background sync ended before the transfer completed.")
        }
        return !Task.isCancelled && completedRefreshes != priorRefreshes
    }

    private func releaseEngineForSuspension(reason: String) async {
        if let existingStop = stopEngineTask {
            await existingStop.value
            if stopEngineTask == existingStop { stopEngineTask = nil }
        }
        guard let stopTask = beginEngineStop(reason: reason) else { return }
        await stopTask.value
        await InterruptedTransferLog.flush()
        if stopEngineTask == stopTask { stopEngineTask = nil }
    }

    private func beginEngineStop(reason: String) -> Task<Void, Never>? {
        guard !appActive, stopEngineTask == nil,
              nativeState == .ready || nativeState == .starting else { return nil }

        // Record truthful interruption state for any transfer still in flight before stopping the engine.
        recordInterruptedTransfers(reason: reason)
        nativeState = .suspending
        bridge.closeEngineAdmission()
        cancelPairing()
        streamingTeamTransfer = false
        statusGeneration += 1
        eventRefresh?.cancel()
        eventRefresh = nil
        let inFlightStart = startEngineTask
        startEngineTask?.cancel()
        startEngineTask = nil
        presencePoll?.cancel()
        presencePoll = nil
        let inFlightRefresh = refreshTask
        refreshTask?.cancel()
        refreshTask = nil
        reconnectTask?.cancel()
        reconnectTask = nil
        refreshPending = false
        seedBackgroundArrivals = false
        reloadHistoryPending = false
        let inFlightDrain = queueDrainTask
        inFlightDrain?.cancel()
        queueDrainRequested = false
        for task in materializationTasks.values { task.cancel() }
        if userCopy != nil {
            userCopy = nil
            copyTask?.cancel()
            message = "The copy didn't finish before UniSync closed. Copy it again."
        }
        resetStaleHistory()

        let stopTask = Task { [weak self] in
            // Wait for any cancelled startup task to unwind cleanly before stopping.
            if let inFlightStart {
                await inFlightStart.value
            }
            guard let self else { return }
            let lockToRelease = self.ownerLock
            self.ownerLock = nil

            await NativeCalls.run { _ = UniSyncIOSBridge.shared.stop() }
            // Finish the cancelled claim's queue writes before another owner can recover it.
            await inFlightDrain?.value
            if let lockToRelease { await NativeCalls.run { lockToRelease.release() } }
            await inFlightRefresh?.value

            // Only transition to `.suspended` AFTER stop() + lock.release() have completed.
            if self.nativeState == .suspending {
                self.nativeState = .suspended
            }
            self.publishRuntimeSnapshot(active: self.appActive)
            await withCheckedContinuation { continuation in
                self.runtimeSnapshotWriter.async { continuation.resume() }
            }
        }
        stopEngineTask = stopTask
        return stopTask
    }

    private func recordInterruptedTransfers(reason: String) {
        let active = transfers.filter { $0.isActive }
        guard !active.isEmpty else { return }
        let now = Date()
        for transfer in active {
            let matchedBatchID = sendBatches.first(where: { $0.trackedTransferIds.contains(transfer.id) })?.id
            let record = InterruptedTransferRecord(
                id: transfer.id,
                direction: transfer.direction,
                peerDeviceId: transfer.peer_device_id,
                peerName: transfer.peer_device_name,
                totalFiles: transfer.total_files,
                completedFiles: transfer.completed_files,
                transferredBytes: transfer.transferred_bytes,
                totalBytes: transfer.total_bytes,
                interruptedAt: now,
                reason: reason,
                batchID: matchedBatchID
            )
            if let idx = interruptedTransfers.firstIndex(where: { $0.id == record.id }) {
                interruptedTransfers[idx] = record
            } else {
                interruptedTransfers.insert(record, at: 0)
            }
        }
        // Clear stale active entries from the in-memory list so UI never displays a frozen "Transferring" row.
        // Staged files and live send batches remain preserved so accepted offers can auto-resume or be retried.
        transfers.removeAll { $0.isActive }
    }

    func dismissInterruptedTransfer(_ id: String) {
        interruptedTransfers.removeAll { $0.id == id }
    }

    #if canImport(UIKit)
    private func beginBackgroundTaskIfNeeded() {
        guard backgroundTaskID == .invalid else { return }
        let generation = UUID()
        backgroundTaskGeneration = generation
        backgroundTaskID = UIApplication.shared.beginBackgroundTask(withName: "org.unisync.ios.suspend-handoff") { [weak self] in
            guard let self, self.backgroundTaskGeneration == generation else { return }
            let reason = "iOS background execution time expired before the transfer completed."
            var stopping: Task<Void, Never>?
            if !self.appActive {
                self.suspendTask?.cancel()
                self.suspendTask = nil
                stopping = self.beginEngineStop(reason: reason) ?? self.stopEngineTask
                if stopping != nil && self.nativeState == .starting {
                    self.startEngineTask?.cancel()
                    self.startEngineTask = nil
                    self.nativeState = .suspending
                }
            }
            // UIKit requires the expiration handler to end the grant promptly. The
            // stop task still owns the profile until all native calls have returned.
            self.endBackgroundTaskIfNeeded()
            if let stopping {
                Task { @MainActor [weak self] in
                    await stopping.value
                    if self?.stopEngineTask == stopping { self?.stopEngineTask = nil }
                }
            }
        }
        if backgroundTaskID == .invalid { backgroundTaskGeneration = nil }
    }
    #endif

    private func endBackgroundTaskIfNeeded() {
        #if canImport(UIKit)
        guard backgroundTaskID != .invalid else { return }
        let id = backgroundTaskID
        backgroundTaskID = .invalid
        backgroundTaskGeneration = nil
        UIApplication.shared.endBackgroundTask(id)
        #endif
    }

    func observePasteboardRevisionOnForeground() {
        #if canImport(UIKit)
        let current = copyBoard.changeCount
        if let previous = lastObservedPasteboardChangeCount,
           current != previous,
           current != ownPasteboardChange {
            localClipboardChangedInstant = ContinuousClock.now
            copyTask?.cancel()
        }
        lastObservedPasteboardChangeCount = current
        #endif
    }

    // MARK: - Refresh, Policy & Events

    func prepareBackgroundArrivalNotifications() async {
        guard nativeReady else {
            BackgroundArrivals.resetBaseline()
            return
        }
        seedBackgroundArrivals = true
        refresh(reloadHistory: false)
        await refreshTask?.value
    }

    func refresh(reloadHistory: Bool = true) {
        guard nativeReady else { return }
        refreshPending = true
        reloadHistoryPending = reloadHistoryPending || reloadHistory
        guard refreshTask == nil else { return }
        refreshTask = Task { [weak self] in
            while let self, self.refreshPending {
                self.refreshPending = false
                let reloadHistory = self.reloadHistoryPending
                self.reloadHistoryPending = false
                let arrival = self.pendingArrival
                self.statusGeneration += 1
                let statusGen = self.statusGeneration
                let readBackgroundState = self.enteredBackground || self.scheduledSyncRunning
                let readHistory = self.appActive
                let otpConfigChanges = self.otpConfigChanges
                let seedingArrivals = self.seedBackgroundArrivals
                let checkTeamOffers = seedingArrivals || readBackgroundState
                    || UserDefaults.standard.bool(forKey: BackgroundArrivals.enabledKey)
                self.seedBackgroundArrivals = false
                let snapshot = Task.detached {
                    let bridge = UniSyncIOSBridge.shared
                    let searchResp = readHistory ? Result { try Self.fetchHistory(ClipboardHistoryQuery()) } : nil
                    let statusResp = bridge.status()
                    let pairedPeerIDs = Self.fetchPairedPeerIDs(fromStatusJSON: statusResp)
                    let refreshedTransfers = SendStageManager.shared.refreshTransfers(
                        listTransfers: { bridge.listTransfers() },
                        fetchPairedPeerIds: { pairedPeerIDs }
                    )
                    return (
                        searchResp,
                        statusResp,
                        refreshedTransfers,
                        readHistory ? bridge.clipboardDownloadPolicy() : nil,
                        bridge.listActiveOtps(),
                        readHistory ? bridge.getOtpConfig() : nil,
                        readHistory ? bridge.smartLensCounts() : nil,
                        bridge.workspace("workspace.summary", "{}"),
                        pairedPeerIDs,
                        checkTeamOffers ? bridge.workspace("inbox.list", "{}") : nil,
                        readBackgroundState ? bridge.workspace("inbox.history", "{}") : nil
                    )
                }
                let responses = await withTaskCancellationHandler {
                    await snapshot.value
                } onCancel: {
                    snapshot.cancel()
                }

                guard !Task.isCancelled, self.nativeReady else { return }
                let summary: WorkspaceSummary? = try? Self.decode(responses.7)
                self.reconcileDeleteScope(summary.map { DeleteScope($0.access) })
                if let summary, summary != self.workspaceSummary {
                    if summary.work_safe && self.workspaceSummary?.work_safe != true {
                        self.purgeMaterializedClips()
                    }
                    if self.appActive, self.workspaceSummary?.mailPaused == true && !summary.mailPaused {
                        Task { await MailCodes.resume() }
                    }
                    self.workspaceSummary = summary
                }

                let policy: ClipboardDownloadPolicyState? = responses.3.flatMap { try? Self.decode($0) }
                if let policyState = policy {
                    if policyState != self.clipboardPolicyState {
                        self.clipboardPolicyState = policyState
                    }
                    if !self.policyLoaded { self.policyLoaded = true }
                }

                let otps: [NativeRecord]? = try? Self.decode(responses.4)
                if let otps {
                    let mapped = otps.map(\.item)
                    if mapped != self.activeOtps { self.activeOtps = mapped }
                }

                if let raw = responses.5, otpConfigChanges == self.otpConfigChanges,
                   let cfg: OtpConfig = try? Self.decode(raw), cfg != self.otpConfig {
                    self.otpConfig = cfg
                }

                if let raw = responses.6, let counts: SmartLensCounts = try? Self.decode(raw), counts != self.smartLensCounts {
                    self.smartLensCounts = counts
                }

                if let status: NativeStatus = try? Self.decode(responses.1) {
                    if statusGen == self.statusGeneration { self.apply(status) }
                    if summary != nil { self.completedRefreshes += 1 }
                }

                if let history = responses.0, self.appActive {
                    do {
                        let page = try history.get()
                        guard summary != nil else { throw NativeError(message: "The current space is unknown.") }
                        guard self.matchesWorkspace(page) else {
                            // The Space changed between the two reads. Never show clips from the previous one.
                            self.resetStaleHistory()
                            throw NativeError(message: "The current space changed.")
                        }
                        self.refreshFailed = false
                        let items = page.items
                        let changed = page != self.recentPage
                        let scopeChanged = self.recentPage.map { !self.matchesWorkspace($0) } ?? true
                        self.recentPage = page
                        if scopeChanged {
                            self.resetHistory()
                        } else if changed || reloadHistory {
                            if self.historyQuery == ClipboardHistoryQuery(), !self.loadingHistory,
                               self.items.count <= page.items.count {
                                self.displayHistory(page.items, cursor: page.cursor)
                            } else {
                                self.loadHistory(refreshing: true)
                            }
                        }
                        if let shown = self.arrival, !items.contains(where: { $0.id == shown.item.id }),
                           await self.isRemoved(shown.item.id), self.arrival?.id == shown.id {
                            self.dismissArrival()
                        }
                        if let arrival, self.appActive, self.pendingArrival == arrival {
                            await self.resolveArrival(arrival, from: page, policy: policy?.effective)
                        }
                        guard !Task.isCancelled, self.nativeReady else { return }
                    } catch {
                        // One failed read must not empty the feed, close an open clip or drop the selection.
                        // Clips are cleared only when they belong to a Space that is no longer current.
                        if summary != nil, let recentPage = self.recentPage, !self.matchesWorkspace(recentPage) {
                            self.resetStaleHistory()
                            self.dismissArrival()
                        }
                        self.refreshFailed = true
                    }
                }

                if let list = responses.2 {
                    self.applyTransfers(list, pairedPeerIDs: responses.8)
                }
                if let raw = responses.10, let history: BackgroundTeamHistory = try? Self.decode(raw) {
                    self.streamingTeamTransfer = history.history.contains { $0.status == "streaming" }
                }
                let background = !seedingArrivals && !self.appActive && (self.enteredBackground || self.scheduledSyncRunning)
                if self.appActive || background || seedingArrivals {
                    if let otps, let localID = self.localDeviceID {
                        if BackgroundArrivals.observe(otps.filter { $0.origin_device_id != nil && $0.origin_device_id != localID }
                            .map { $0.id.uuidString }, kind: .code, background: background) { self.lastSyncActivity = .now }
                    }
                    if let transfers = responses.2 {
                        if BackgroundArrivals.observe(transfers.filter { $0.direction == "incoming" && ($0.isActive || $0.status == "completed") }
                            .map(\.id), kind: .file, background: background) { self.lastSyncActivity = .now }
                    }
                    if let rawOffers = responses.9, let inbox: BackgroundTeamOffers = try? Self.decode(rawOffers) {
                        if BackgroundArrivals.observe(inbox.offers.map { "\($0.id).\($0.time)" }, kind: .team, background: background) {
                            self.lastSyncActivity = .now
                        }
                    }
                }
            }
            self?.refreshTask = nil
        }
    }

    func refreshClipboardPolicy() {
        guard nativeReady else { return }
        Task { [weak self] in
            let response = await NativeCalls.run { UniSyncIOSBridge.shared.clipboardDownloadPolicy() }
            guard let self else { return }
            do {
                let state: ClipboardDownloadPolicyState = try Self.decode(response)
                self.clipboardPolicyState = state
                self.policyLoaded = true
                self.policyError = nil
            } catch {
                self.policyError = error.localizedDescription
            }
        }
    }

    func updateClipboardDownloadPolicy(_ policy: ClipboardDownloadPolicy, applyToCircle: Bool) {
        let normalized = policy.normalized
        guard normalized.isValid else {
            policyError = "Enter a valid attachment size."
            return
        }
        policyError = nil
        policyStatusMessage = nil

        guard nativeMode else {
            let newShared = applyToCircle ? normalized : clipboardPolicyState.shared
            clipboardPolicyState = ClipboardDownloadPolicyState(
                local: applyToCircle ? clipboardPolicyState.local : normalized,
                shared: newShared,
                effective: normalized,
                usesShared: applyToCircle
            )
            policyLoaded = true
            policyStatusMessage = applyToCircle
                ? "Applied to paired devices (preview mode)."
                : "Updated for this device (preview mode)."
            return
        }

        guard nativeReady, !savingPolicy else { return }
        automaticPasteGeneration += 1
        savingPolicy = true
        Task { [weak self] in
            let response = await NativeCalls.run {
                UniSyncIOSBridge.shared.setClipboardDownloadPolicy(
                    mode: normalized.mode.rawValue,
                    limitBytes: normalized.limitBytes,
                    applyToCircle: applyToCircle
                )
            }
            guard let self else { return }
            self.savingPolicy = false
            do {
                let updated: ClipboardDownloadPolicyState = try Self.decode(response)
                self.clipboardPolicyState = updated
                self.policyLoaded = true
                self.policyError = nil
                self.policyStatusMessage = applyToCircle
                    ? "Applied rule to all paired devices."
                    : "Updated rule for this device."
                self.refresh()
            } catch {
                self.policyError = error.localizedDescription
            }
        }
    }

    /// Receiving-device policy check determining whether a remote attachment is eligible for automatic download.
    func canAutoDownload(_ item: PasteItem) -> Bool {
        guard item.type == .file || item.type == .image else { return false }
        if let localDeviceID, let origin = item.originDeviceId, origin == localDeviceID {
            return true
        }
        guard !nativeMode || policyLoaded, let bytes = item.byteSize, bytes >= 0 else { return false }
        return clipboardPolicyState.effective.allowsAutoDownload(totalAttachmentBytes: UInt64(bytes))
    }

    private func resolveArrival(_ arrival: RemoteArrival, from page: ClipboardHistoryPage, policy: ClipboardDownloadPolicy?) async {
        defer { if pendingArrival == arrival { pendingArrival = nil } }
        do {
            if !page.items.contains(where: { $0.id == arrival.id }) {
                // Avoid scanning history for a deleted clip or one outside the current Space.
                try await requireVisible(arrival.id)
            }
            let item = try await page.arrival(arrival.id, isCurrent: { self.pendingArrival == arrival }) { cursor in
                try await NativeCalls.run { try Self.fetchHistory(ClipboardHistoryQuery(), cursor: cursor) }
            }
            guard let item else { return }
            try await requireVisible(item.id)
            guard appActive, pendingArrival == arrival, matchesWorkspace(page) else { return }
            presentArrival(item)
            if policy?.allowsAutoTextPaste == true, let generation = arrival.automaticPasteGeneration {
                maybeAutoApplyRemotePaste(item, generation: generation, receivedInstant: arrival.receivedInstant)
            }
        } catch {
            // A failed lookup says nothing about the loaded feed. Never paste without a visible record.
        }
    }

    /// Applies an incoming remote text/link item to `UIPasteboard.general` ONLY when current policy allows text paste
    /// and no newer local clipboard revision exists (compared via monotonic local receipt time, never raw sender wall clock).
    private func maybeAutoApplyRemotePaste(
        _ item: PasteItem,
        generation: Int,
        receivedInstant: ContinuousClock.Instant
    ) {
        #if canImport(UIKit)
        guard canAutoApplyRemotePaste(generation: generation) else { return }
        if let localDeviceID, let sender = item.copiedDeviceId ?? item.updatedDeviceId ?? item.originDeviceId,
           sender == localDeviceID { return }
        // Never auto-pull a full image or apply a file/image to system clipboard on arrival.
        guard item.type != .file, item.type != .image else { return }
        if let last = lastAutoAppliedRemote, last.id == item.id,
           (item.copiedAt, item.copiedLogical) <= (last.copiedAt, last.logical) { return }

        let currentCount = copyBoard.changeCount
        if let observed = lastObservedPasteboardChangeCount,
           currentCount != observed,
           currentCount != ownPasteboardChange {
            lastObservedPasteboardChangeCount = currentCount
            localClipboardChangedInstant = ContinuousClock.now
            return
        }
        if let localChangedInstant = localClipboardChangedInstant, receivedInstant <= localChangedInstant {
            return
        }

        lastAutoAppliedRemote = (item.id, item.copiedAt, item.copiedLogical)
        copyTask?.cancel()
        copyTask = Task { [weak self] in
            guard let self else { return }
            do {
                guard self.canAutoApplyRemotePaste(generation: generation) else { return }
                try await self.writeClipboard(item, plainText: false, canWriteText: {
                    guard self.canAutoApplyRemotePaste(generation: generation) else { return false }
                    let unchanged = self.copyBoard.changeCount == currentCount
                    if !unchanged { self.observePasteboardRevisionOnForeground() }
                    return unchanged
                })
            } catch is CancellationError {
                return
            } catch {
                // Keep item in history without interrupting with a modal alert; user can copy manually.
            }
        }
        #endif
    }

    private func canAutoApplyRemotePaste(generation: Int) -> Bool {
        appActive && automaticClipboardSync && !savingPolicy && userCopy == nil && generation == automaticPasteGeneration
            && (!nativeMode || policyLoaded) && clipboardPolicyState.effective.allowsAutoTextPaste
    }

    func keepItemOffline(_ item: PasteItem) async throws {
        guard item.type == .file || item.type == .image else { return }
        itemErrors[item.id] = nil
        keepingOfflineIDs.insert(item.id)
        defer { keepingOfflineIDs.remove(item.id) }

        guard nativeMode else {
            if let index = items.firstIndex(where: { $0.id == item.id }) {
                items[index].keptOffline = true
                items[index].cached = true
            }
            return
        }

        guard nativeReady else {
            let error = NativeError(message: "Sync isn’t running yet. Try again in a moment.")
            itemErrors[item.id] = error.localizedDescription
            throw error
        }

        let itemID = item.id
        do {
            let result: NativeKeepOfflineResult = try await NativeCalls.run {
                try Self.decode(UniSyncIOSBridge.shared.keepClipboardItemOffline(itemID))
            }
            if let index = items.firstIndex(where: { $0.id == itemID }) {
                items[index].keptOffline = result.kept_offline
                if result.kept_offline {
                    items[index].cached = true
                }
            }
            refresh()
        } catch {
            itemErrors[item.id] = error.localizedDescription
            throw error
        }
    }

    func keepItemOfflineInBackground(_ item: PasteItem) {
        Task { [weak self] in
            guard let self else { return }
            do {
                try await self.keepItemOffline(item)
            } catch {
                // Error is already surfaced on the item row (`itemErrors[item.id]`).
            }
        }
    }

    func keepSelectedOffline() {
        let targets = selected.compactMap { id in
            items.first { $0.id == id && ($0.type == .file || $0.type == .image) && !$0.keptOffline }
        }
        selected = []
        guard !targets.isEmpty else { return }
        Task { [weak self] in
            guard let self else { return }
            for item in targets {
                try? await self.keepItemOffline(item)
            }
        }
    }

    func noteForeground() {
        guard nativeReady, reconnectTask == nil else { return }
        reconnectTask = Task { [weak self] in
            let reconnect = Task.detached { UniSyncIOSBridge.shared.refreshConnectivity() }
            let response = await withTaskCancellationHandler {
                await reconnect.value
            } onCancel: {
                reconnect.cancel()
            }
            guard let self, !Task.isCancelled, self.nativeReady else { return }
            if let result: NativeReconnectResult = try? Self.decode(response), result.refreshed {
                self.reconnectLog.debug("Requested connectivity refresh")
            } else {
                self.reconnectLog.notice("Connectivity refresh was unavailable")
            }
            self.reconnectTask = nil
            self.refresh()
        }
        drainSharedQueue()
    }

    private struct NativeReconnectResult: Decodable, Sendable { let refreshed: Bool }

    private func reconnectAndRead() async -> Bool {
        let priorRefreshes = completedRefreshes
        noteForeground()
        await reconnectTask?.value
        await refreshTask?.value
        return !Task.isCancelled && completedRefreshes != priorRefreshes
    }

    private func receive(_ event: NativeEvent) {
        switch event {
        case .pairingCompleted: cancelPairing()
        case .remotePaste(let id):
            lastSyncActivity = .now
            if appActive {
                pendingArrival = RemoteArrival(
                    id: id,
                    automaticPasteGeneration: automaticClipboardSync ? automaticPasteGeneration : nil,
                    receivedInstant: ContinuousClock.now
                )
            }
        case .changed: break
        }
        guard appActive || enteredBackground || scheduledSyncRunning, nativeReady, eventRefresh == nil else { return }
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
            let response = await NativeCalls.run { UniSyncIOSBridge.shared.status() }
            guard let self, generation == self.statusGeneration else { return }
            if let status: NativeStatus = try? Self.decode(response) { self.apply(status) }
        }
    }

    /// Reads which pairing request is open now. No answer counts as none, and the next status read brings it back.
    func readNearbyPairing() async -> NativeNearbyPairing? {
        for _ in 0..<3 {
            statusGeneration += 1
            let generation = statusGeneration
            let response = await NativeCalls.run { UniSyncIOSBridge.shared.status() }
            // A newer read was started meanwhile, so this answer can be out of date.
            guard generation == statusGeneration else { continue }
            let status: NativeStatus? = try? Self.decode(response)
            if let status { apply(status) }
            nearbyPairing = status.flatMap(openPairing)
            break
        }
        return nearbyPairing
    }

    #if DEBUG && targetEnvironment(simulator)
    /// Stands in for a nearby device that asks to pair, which needs a second device.
    var uiTestPairing: NativeNearbyPairing? { didSet { refreshPresence() } }
    #endif

    private func openPairing(in status: NativeStatus) -> NativeNearbyPairing? {
        #if DEBUG && targetEnvironment(simulator)
        if let uiTestPairing { return uiTestPairing }
        #endif
        return status.nearby_pairing
    }

    private func apply(_ status: NativeStatus) {
        if let id = status.device_id, !id.isEmpty {
            localDeviceID = id
        }
        if let name = status.device_name?.trimmingCharacters(in: .whitespacesAndNewlines), !name.isEmpty, name != deviceName {
            deviceName = name
        }
        let remotePeers = status.peers.filter { !$0.is_self }.map(\.peer)
        relayConfigured = status.relay_configured ?? !relayURL.isEmpty
        let viaRelay = relayConfigured || remotePeers.contains { $0.online && $0.transportTier == .relay }
        // This runs every few seconds. Publishing an unchanged value redraws every open screen.
        let updatedCircle = CircleStatus(
            peers: remotePeers,
            epoch: status.circle_id == nil ? nil : status.circle_epoch,
            syncing: capturing || hasActiveTransfers || !materializationTasks.isEmpty,
            viaRelay: viaRelay
        )
        if updatedCircle != circle { circle = updatedCircle }
        let updatedNearby = (status.nearby_unpaired ?? []).filter(\.supports_nearby_pairing)
        if updatedNearby != nearbyDevices { nearbyDevices = updatedNearby }
        let pairing = openPairing(in: status)
        if pairing != nearbyPairing { nearbyPairing = pairing }
        publishRuntimeSnapshot(active: appActive)
    }

    private func publishRuntimeSnapshot(active: Bool) {
        guard UniSyncSharedContainer.isAvailable else { return }
        let snapshot = SharedRuntimeSnapshot(
            updatedAt: Date(),
            hasCircle: circle.epoch != nil || !circle.peers.isEmpty,
            circleEpoch: circle.epoch,
            peers: circle.peers.map {
                SharedPeerSummary(
                    deviceId: $0.deviceId,
                    name: $0.name,
                    platform: $0.platform,
                    online: $0.online,
                    transportTitle: $0.badgeTier.title
                )
            },
            mainAppActive: active
        )
        runtimeSnapshotWriter.async {
            SharedImportQueue.saveRuntimeSnapshot(snapshot)
        }
    }

    // MARK: - Share Extension Persistent Queue Coordination

    private var canDrainSharedQueue: Bool {
        #if canImport(UIKit)
        return appActive || scheduledSyncRunning || backgroundTaskID != .invalid
        #else
        return appActive || scheduledSyncRunning
        #endif
    }

    func refreshSharedQueueSnapshot() {
        guard UniSyncSharedContainer.isAvailable else {
            sharedQueueEntries = []
            return
        }
        Task { [weak self] in
            let entries = await Task.detached(priority: .utility) {
                SharedImportQueue.listEntries()
            }.value
            guard let self else { return }
            if entries != self.sharedQueueEntries {
                self.sharedQueueEntries = entries
            }
        }
    }

    func drainSharedQueue() {
        guard UniSyncSharedContainer.isAvailable else { return }
        guard nativeReady, ownerLock != nil else {
            refreshSharedQueueSnapshot()
            return
        }
        guard queueDrainTask == nil else {
            queueDrainRequested = true
            return
        }
        let profile = profileResolution

        queueDrainTask = Task { [weak self] in
            guard let self else { return }
            defer {
                self.queueDrainTask = nil
                if self.queueDrainRequested {
                    self.queueDrainRequested = false
                    self.drainSharedQueue()
                }
            }

            let initialEntries = await Task.detached(priority: .utility) {
                SharedImportQueue.beginDrain(into: profile)
            }.value
            guard let initialEntries else {
                self.refreshSharedQueueSnapshot()
                return
            }
            self.sharedQueueEntries = initialEntries

            if self.canDrainSharedQueue && self.nativeReady {
                let pending = await Task.detached(priority: .userInitiated) {
                    SharedOtpQueue.drainAll(removing: false)
                }.value
                for request in pending {
                    guard self.canDrainSharedQueue, self.nativeReady, !Task.isCancelled else { break }
                    do {
                        try await NativeCalls.run {
                            if !SharedOtpQueue.isExpired(request) {
                                let _: NativeRecord? = try Self.decodeOptional(UniSyncIOSBridge.shared.captureOtp(request.input))
                            }
                            try SharedOtpQueue.acknowledge(request.id)
                        }
                    } catch { continue }
                }
                if !pending.isEmpty { self.refresh() }
            }

            while self.nativeReady && self.canDrainSharedQueue && !Task.isCancelled {
                let claimed = await Task.detached(priority: .userInitiated) {
                    SharedImportQueue.claimNextQueuedEntry()
                }.value
                self.sharedQueueEntries = await Task.detached { SharedImportQueue.listEntries() }.value
                guard let entry = claimed else { break }
                guard self.nativeReady, !Task.isCancelled else {
                    await Task.detached { SharedImportQueue.requeueInterrupted(id: entry.id) }.value
                    break
                }

                switch entry.destination {
                case .clipboard:
                    do {
                        let batch = try await Task.detached(priority: .userInitiated) {
                            try SharedNativeCapture.captureClipboardEntry(entry, profileDirectory: profile.directory)
                        }.value
                        self.rememberTickets(batch.tickets)
                        if let notice = batch.notice {
                            self.message = notice.title + " " + notice.detail
                        }
                        self.refresh()
                    } catch {
                        if Task.isCancelled || !self.nativeReady || error is CancellationError {
                            await Task.detached { SharedImportQueue.requeueInterrupted(id: entry.id) }.value
                            break
                        }
                        await Task.detached {
                            SharedImportQueue.markFailed(id: entry.id, message: error.localizedDescription)
                        }.value
                    }

                case .directTransfer:
                    let failure: String?
                    do {
                        let urls = try await Task.detached(priority: .userInitiated) {
                            try SharedNativeCapture.resolveDirectTransferFiles(for: entry)
                        }.value
                        _ = try await self.startFileTransferBatchOffer(
                            toPeerIds: entry.pendingRecipients.map(\.deviceId),
                            urls: urls,
                            note: entry.note,
                            retainBatchPin: true,
                            recordBatchOnAllFailed: false,
                            queueClaim: entry
                        )
                        failure = nil
                    } catch {
                        failure = error.localizedDescription
                    }

                    // Only the per-device checkpoints decide which recipients can be retried.
                    // An I/O error here must leave the claim intact for conservative recovery.
                    do {
                        try await Task.detached {
                            try SharedImportQueue.finishDirectTransfer(entry, error: failure)
                        }.value
                    } catch {
                        self.message = "Could not update the file queue. Check active transfers before sending again."
                    }
                }

                self.sharedQueueEntries = await Task.detached { SharedImportQueue.listEntries() }.value
            }
        }
    }

    func confirmQueuedSend(_ entry: SharedQueueEntry) {
        guard nativeReady, appActive else { return }
        Task { [weak self] in
            do {
                try await Task.detached(priority: .userInitiated) {
                    try SharedImportQueue.confirmSend(entry)
                }.value
                self?.drainSharedQueue()
            } catch {
                self?.message = error.localizedDescription
                self?.refreshSharedQueueSnapshot()
            }
        }
    }

    func discardQueuedTransfer(_ entry: SharedQueueEntry) {
        Task { [weak self] in
            do {
                try await NativeCalls.run {
                    let transfers: [NativeFileTransfer]
                    if entry.unconfirmedPeerIds.isEmpty {
                        transfers = []
                    } else {
                        transfers = try Self.decode(UniSyncIOSBridge.shared.listTransfers())
                    }
                    try SharedImportQueue.discardTransfer(entry, transfers: transfers)
                }
            } catch {
                self?.message = error.localizedDescription
            }
            self?.refreshSharedQueueSnapshot()
        }
    }

    func retrySharedQueueEntry(_ id: UUID) {
        Task { [weak self] in
            await Task.detached(priority: .userInitiated) {
                SharedImportQueue.retry(id: id)
            }.value
            guard let self else { return }
            self.refreshSharedQueueSnapshot()
            self.drainSharedQueue()
        }
    }

    func removeSharedQueueEntry(_ id: UUID) {
        Task { [weak self] in
            await Task.detached(priority: .userInitiated) {
                SharedImportQueue.remove(id: id)
            }.value
            self?.refreshSharedQueueSnapshot()
        }
    }

    // MARK: - Ephemeral Cross-Device OTP Bridge & Smart Lenses

    func refreshOtpConfig() {
        guard nativeReady else { return }
        let changes = otpConfigChanges
        Task { [weak self] in
            let response = await NativeCalls.run { UniSyncIOSBridge.shared.getOtpConfig() }
            guard let self, changes == self.otpConfigChanges else { return }
            if let cfg: OtpConfig = try? Self.decode(response) {
                self.otpConfig = cfg
            }
        }
    }

    func updateOtpConfig(_ updated: OtpConfig) {
        let previous = otpConfig
        guard !nativeMode || nativeReady else {
            message = "UniSync isn't ready, so the code settings weren't changed. Try again in a moment."
            return
        }
        otpConfig = updated
        guard nativeMode else { return }
        otpConfigChanges += 1
        let changes = otpConfigChanges
        // Saves run in order, so the engine keeps the last choice.
        let earlierSave = otpConfigSave
        otpConfigSave = Task { [weak self] in
            await earlierSave?.value
            let response = await NativeCalls.run { UniSyncIOSBridge.shared.setOtpConfig(updated) }
            guard let self else { return }
            do {
                let saved: OtpConfig = try Self.decode(response)
                if changes == self.otpConfigChanges {
                    self.otpConfigChanges += 1
                    self.otpConfig = saved
                }
                await MailCodes.resume()
            } catch {
                if self.otpConfig == updated { self.otpConfig = previous }
                self.message = "Could not save code settings: \(error.localizedDescription)"
            }
        }
    }

    func captureOtp(
        messageText: String,
        sender: String? = nil,
        channel: OtpChannel = .shortcut,
        switchToCodes: Bool = false
    ) {
        let input = OtpCaptureInput(rawText: messageText, sender: sender, channel: channel)
        guard nativeReady else {
            if let info = OtpCapturePipeline.extractFallbackOtp(from: messageText, sender: sender, channel: channel) {
                let expiresAtMs = UInt64((Date().timeIntervalSince1970 + Double(otpConfig.defaultTtlSecs)) * 1000.0)
                let item = PasteItem(
                    type: .plainText,
                    text: info.code,
                    sourceApp: channel.title,
                    otpInfo: info,
                    expiresAtMs: expiresAtMs,
                    smartLens: .codes
                )
                items.insert(item, at: 0)
                activeOtps.insert(item, at: 0)
                if switchToCodes { requestedTab = .codes }
                hapticSuccessCount += 1
                let msg = OtpCaptureOutcome.saved(item: item).dialogMessage
                otpStatusMessage = msg
                showToast(msg, symbol: "key.fill", kind: .success)
            } else {
                otpStatusMessage = "No verification code found"
                showToast("No verification code found", symbol: "exclamationmark.circle", kind: .warning)
            }
            return
        }

        Task { [weak self] in
            let response = await NativeCalls.run {
                UniSyncIOSBridge.shared.captureOtp(input)
            }
            guard let self else { return }
            do {
                let record: NativeRecord? = try Self.decodeOptional(response)
                if let item = record?.item {
                    self.items = PasteItem.promoteInList(self.items, promoted: item)
                    if switchToCodes { self.requestedTab = .codes }
                    self.hapticSuccessCount += 1
                    let msg = OtpCaptureOutcome.saved(item: item).dialogMessage
                    self.otpStatusMessage = msg
                    self.showToast(msg, symbol: "key.fill", kind: .success)
                    self.refresh()
                } else {
                    self.otpStatusMessage = "No verification code found"
                    self.showToast("No verification code found", symbol: "exclamationmark.circle", kind: .warning)
                }
            } catch {
                self.message = "Couldn’t capture the code: \(error.localizedDescription)"
            }
        }
    }

    func runTestOtpCapture() {
        let code = String(format: "%06d", Int.random(in: 100_000...999_999))
        captureOtp(
            messageText: "Your UniSync test verification code is \(code). It expires in 5 minutes.\n@unisync.example #\(code)",
            sender: "UniSync test capture",
            channel: .shortcut,
            switchToCodes: true
        )
    }

    func copyOtp(_ item: PasteItem) {
        copyCode(item, burn: otpConfig.burnAfterPaste)
    }

    func copyAndBurnOtp(_ item: PasteItem) {
        copyCode(item, burn: true)
    }

    func requireVisible(_ id: UUID) async throws {
        if nativeMode {
            guard nativeReady else { throw NativeError(message: "Sync isn’t running yet. Try again in a moment.") }
            let result = try await MobileWorkspace.request("workspace.visible", ["item_id": id.uuidString])
            guard nativeReady, result["visible"] as? Bool == true, deletionWrites[id] == nil else {
                throw NativeError(message: "Clip unavailable in this space.")
            }
        }
        try Task.checkCancellation()
    }

    func whenVisible(_ id: UUID, perform: @escaping @MainActor () -> Void) {
        Task {
            do {
                try await requireVisible(id)
                perform()
            } catch is CancellationError {
                return
            } catch {
                refresh()
                showToast("Clip unavailable in this space", symbol: "lock.fill", kind: .warning)
            }
        }
    }

    func copyDerivedText(
        _ value: String, from item: PasteItem, toast: String, promote: Bool = true,
        onFailure: (() -> Void)? = nil
    ) {
        startCopy { store, _ in
            do { try await store.writeDerived(value, from: item, toast: toast, promote: promote) }
            catch {
                guard !Task.isCancelled else { return }
                guard let onFailure else { throw error }
                onFailure()
            }
        }
    }

    private func writeDerived(_ value: String, from item: PasteItem, toast: String, promote: Bool = true) async throws {
        let expiration = try await clipboardExpiration(of: item)
        try await requireVisible(item.id)
        // A newer copy cancels this one, even when this one finishes loading later.
        try Task.checkCancellation()
        guard writePreparedText(value, expirationDate: expiration, toastMessage: toast, promoteItemID: promote ? item.id : nil) else {
            throw ClipboardCopy.Failure.unconfirmedWrite
        }
    }

    /// Runs the copy the person asked for last. Starting another one cancels it.
    @discardableResult
    func startCopy(
        onFinish: (@MainActor () -> Void)? = nil,
        _ work: @escaping @MainActor (_ store: UniSyncStore, _ copy: UUID) async throws -> Void
    ) -> Task<Void, Never> {
        automaticPasteGeneration += 1
        copyTask?.cancel()
        let copy = UUID()
        userCopy = copy
        let task = Task { [weak self] in
            defer { onFinish?() }
            guard let self else { return }
            defer { if self.userCopy == copy { self.userCopy = nil } }
            do {
                try Task.checkCancellation()
                try await work(self, copy)
            } catch is CancellationError {
                return
            } catch ClipboardCopy.Failure.incompleteConsumption {
                self.message = ClipboardCopy.Failure.incompleteConsumption.localizedDescription
            } catch {
                guard !Task.isCancelled else { return }
                self.message = "Copy failed: \(error.localizedDescription)"
            }
        }
        copyTask = task
        return task
    }

    /// Judges a clip by its whole stored text, because the list holds only a preview of a large clip.
    func clipboardExpiration(of item: PasteItem) async throws -> Date? {
        guard item.expiresAt == nil, item.type != .file, item.type != .image else {
            return item.clipboardExpiration(fullText: nil)
        }
        return item.clipboardExpiration(fullText: try await fullText(item))
    }

    /// Copies something worked out from the whole clip. The list holds only a preview of a large clip,
    /// so a value built from `item.text` could be cut off without anyone noticing.
    func copyDerived(from item: PasteItem, toast: String, _ derive: @escaping @Sendable (PasteItem) -> String?) {
        startCopy { store, _ in
            try await store.requireVisible(item.id)
            var whole = item
            whole.text = try await store.fullText(item)
            let source = whole
            let value = await NativeCalls.run { derive(source) }
            try Task.checkCancellation()
            guard let value else {
                store.showToast("This clip has no such content to copy", symbol: "exclamationmark.circle", kind: .warning)
                return
            }
            try await store.writeDerived(value, from: item, toast: toast)
        }
    }

    private func copyCode(_ item: PasteItem, burn: Bool) {
        #if canImport(UIKit)
        guard !consumingCodes.contains(item.id) else { return }
        startCopy { store, _ in
            try await store.writeCode(item)
            store.hapticSuccessCount += 1
            do {
                let deleted = try await store.consumeCopiedCode(item, burn: burn)
                guard !Task.isCancelled else { return }
                let toast = deleted ? "Code copied and deleted"
                    : burn ? "Copied. The clip stays in your history" : "Copied verification code"
                store.showToast(toast, symbol: deleted ? "trash" : "key.fill", kind: .success)
            } catch {
                throw ClipboardCopy.Failure.incompleteConsumption
            }
        }
        #endif
    }

    private func consumeCopiedCode(_ item: PasteItem, burn: Bool) async throws -> Bool {
        let deleted: Bool
        if nativeMode {
            consumingCodes.insert(item.id)
            defer {
                consumingCodes.remove(item.id)
                refresh()
            }
            let result: NativeOtpConsumeResult = try await NativeCalls.run {
                try Self.decode(UniSyncIOSBridge.shared.consumeOtp(item.id, burn: burn))
            }
            deleted = result.deleted(item, burn: burn)
        } else {
            deleted = burn && !item.burningKeepsClip
        }
        if deleted { removeOtp(item.id) }
        return deleted
    }

    func burnOtp(_ item: PasteItem) {
        endOtp(item, failure: "Couldn’t delete this code") {
            let result: NativeOtpConsumeResult = try Self.decode(UniSyncIOSBridge.shared.consumeOtp(item.id, burn: true))
            return result.deleted(item, burn: true)
                ? ("Verification code deleted", true) : ("Code marked as used. The clip stays in your history", false)
        }
    }

    func dismissOtp(_ item: PasteItem, suppressSender: Bool) {
        endOtp(item, failure: "Couldn't dismiss this code") {
            let result: NativeOtpDismissResult = try Self.decode(
                UniSyncIOSBridge.shared.dismissOtp(item.id, suppressSender: suppressSender)
            )
            guard result.dismissed else { throw NativeError(message: "The code is still in your history.") }
            return (result.suppressed ? "Dismissed. Codes from this sender will be ignored" : "Marked as not a code", true)
        }
    }

    /// Removes a code from the screen only after the engine confirms, so a failure never looks like success.
    private func endOtp(
        _ item: PasteItem, failure: String,
        _ call: @escaping @Sendable () throws -> (confirmation: String, removed: Bool)
    ) {
        guard nativeMode else {
            removeOtp(item.id)
            return
        }
        guard nativeReady else {
            message = "\(failure). UniSync isn't ready yet."
            return
        }
        Task { [weak self] in
            do {
                let (confirmation, removed) = try await NativeCalls.run(call)
                guard let self else { return }
                if removed { self.removeOtp(item.id) }
                self.hapticWarningCount += 1
                self.showToast(confirmation, symbol: "key.slash", kind: .info)
            } catch {
                self?.message = "\(failure). \(error.localizedDescription)"
            }
            self?.refresh()
        }
    }

    private func removeOtp(_ id: UUID) {
        items.removeAll { $0.id == id }
        activeOtps.removeAll { $0.id == id }
        otpMaskOverrides.removeValue(forKey: id)
    }

    private nonisolated static func decodeOptional<T: Decodable & Sendable>(_ json: String) throws -> T? {
        let result = try JSONDecoder().decode(NativeResult<T?>.self, from: Data(json.utf8))
        guard result.ok else {
            throw NativeError(message: result.error ?? "Unexpected native response")
        }
        return result.data ?? nil
    }

    // MARK: - Pairing

    /// Shows who is asking and what joining would change. Every way into pairing starts here.
    func requestPairing(link: String) {
        guard let invitation = PairingInvitation(link: link) else {
            message = "This pairing link can't be read. Ask for a new link or QR code."
            return
        }
        requestPairing(invitation)
    }

    func requestPairing(pin: String, address: String) {
        guard let invitation = PairingInvitation(pin: pin, address: address) else {
            message = "Enter the invitation address and six-digit PIN."
            return
        }
        requestPairing(invitation)
    }

    func requestPairing(_ peer: NativeNearbyDevice) {
        requestPairing(PairingInvitation(
            route: .nearby(deviceID: peer.id), name: peer.device_name, deviceID: peer.id
        ))
    }

    private func requestPairing(_ invitation: PairingInvitation) {
        guard !joiningPairing, !requestingPairing else {
            message = "Another device is being paired. Try again when it finishes."
            return
        }
        pairingRequestTask?.cancel()
        pairingRequestTask = Task { [weak self] in
            await self?.awaitEngineReadyIfStarting()
            guard let self, !Task.isCancelled else { return }
            guard self.nativeReady else {
                self.message = "UniSync is still starting. Open the invitation again in a moment."
                return
            }
            do {
                // The confirmation names the current Circle, so read it now instead of trusting the last poll.
                let circle = try await Self.currentCircle()
                guard !Task.isCancelled else { return }
                self.pairingRequestError = nil
                self.pairingRequest = PairingRequest(invitation: invitation, circle: circle)
            } catch {
                guard !Task.isCancelled else { return }
                self.message = "Couldn’t check your current devices, so nothing was joined: \(error.localizedDescription)"
            }
        }
    }

    private nonisolated static func currentCircle() async throws -> PairingCircle {
        try await NativeCalls.run { try readCircle() }
    }

    private nonisolated static func readCircle() throws -> PairingCircle {
        // Read the tag first. If the Circle changes before the members are read, joining with the older tag fails.
        let details: NativePairingJoinDetails = try decode(UniSyncIOSBridge.shared.pairingJoinDetails(""))
        let status: NativeStatus = try decode(UniSyncIOSBridge.shared.status())
        return PairingCircle(id: status.circle_id, members: status.peers.filter { !$0.is_self }.map {
            .init(id: $0.device_id, name: PairingInvitation.displayName($0.device_name) ?? "Unnamed device")
        }, tag: details.circle)
    }

    private enum PairingAttempt: Sendable {
        case answered(String)
        /// Nothing was sent. The person has to read this request before joining.
        case askAgain(PairingRequest)
    }

    /// Reads the Circle again in the same call that joins. It can change while an offer is withdrawn.
    private nonisolated static func attempt(
        _ request: PairingRequest, _ connect: @escaping @Sendable () -> String
    ) async throws -> PairingAttempt {
        try await NativeCalls.run {
            if let updated = request.updated(for: try readCircle()) { return .askAgain(updated) }
            return .answered(connect())
        }
    }

    /// Joins only the request the person is looking at, and only while the Circle it describes is still current.
    func confirmPairing(_ request: PairingRequest) {
        guard pairingRequest?.id == request.id, appActive, nativeReady, !joiningPairing, !requestingPairing else { return }
        pairingRequestError = nil
        joiningPairing = true
        Task { [weak self] in
            do {
                let circle = try await Self.currentCircle()
                guard let self else { return }
                guard self.pairingRequest?.id == request.id, self.appActive, self.nativeReady else {
                    self.joiningPairing = false
                    return
                }
                if let updated = request.updated(for: circle) {
                    self.joiningPairing = false
                    self.pairingRequest = updated
                    return
                }
                switch request.invitation.route {
                case .link(let uri):
                    self.join(request) {
                        UniSyncIOSBridge.shared.joinWithQr(
                            uri, replaceCircle: request.replacesCircle, circle: request.circle.tag)
                    }
                case .pin(let pin, let address):
                    self.join(request) {
                        UniSyncIOSBridge.shared.joinWithPin(
                            address: address, pin: pin,
                            replaceCircle: request.replacesCircle, circle: request.circle.tag)
                    }
                case .nearby(let deviceID):
                    self.joiningPairing = false
                    self.pairingRequest = nil
                    self.requestNearbyPairing(deviceID, for: request)
                }
            } catch {
                self?.joiningPairing = false
                self?.pairingRequestError = "Couldn’t check your current devices: \(error.localizedDescription)"
            }
        }
    }

    func dismissPairingRequest() {
        guard !joiningPairing else { return }
        pairingRequestTask?.cancel()
        pairingRequest = nil
        pairingRequestError = nil
    }

    private func requestNearbyPairing(_ deviceID: String, for request: PairingRequest) {
        guard nativeReady, !requestingPairing else { return }
        requestingPairing = true
        Task { [weak self] in
            let outcome: Result<PairingAttempt, Error>
            do {
                outcome = .success(try await Self.attempt(request) {
                    UniSyncIOSBridge.shared.requestNearbyPairing(deviceID)
                })
            } catch { outcome = .failure(error) }
            guard let self else { return }
            self.requestingPairing = false
            do {
                guard case .answered(let response) = try outcome.get() else {
                    if case .success(.askAgain(let updated)) = outcome { self.pairingRequest = updated }
                    return
                }
                let result: NativeNearbyPairingResult = try Self.decode(response)
                self.hapticSuccessCount += 1
                self.showToast("Paired with \(result.peer_name)", symbol: "checkmark.shield.fill", kind: .success)
            } catch { self.message = error.localizedDescription }
            self.refreshPresence()
        }
    }

    func respondToNearbyPairing(_ prompt: NativeNearbyPairing, approve: Bool) {
        #if DEBUG && targetEnvironment(simulator)
        uiTestPairing = nil
        #endif
        Task { [weak self] in
            let response = await NativeCalls.run {
                UniSyncIOSBridge.shared.respondToNearbyPairing(prompt.id, approve: approve)
            }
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
                if self?.appActive == true { self?.refresh(reloadHistory: false) }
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
            showToast("Already in UniSync or marked private", symbol: "lock.fill", kind: .info)
            return
        }
        captureFromPasteboard(pasteboard.itemProviders, formats: formats)
        #else
        showToast("Clipboard access is unavailable", symbol: "exclamationmark.triangle", kind: .warning)
        #endif
    }

    #if canImport(UIKit)
    func captureFromPasteboard(_ providers: [NSItemProvider]) {
        guard UIPasteboard.general.changeCount != ownPasteboardChange else {
            showToast("Already in UniSync", symbol: "checkmark.circle.fill", kind: .info)
            return
        }
        captureFromPasteboard(providers, formats: providers.flatMap(\.registeredTypeIdentifiers))
    }

    private func captureFromPasteboard(_ providers: [NSItemProvider], formats: [String]) {
        guard canBeginCapture() else { return }
        let formats = Array(Set(formats + providers.flatMap(\.registeredTypeIdentifiers)))
        guard !ClipboardProvider.isProtected(formats) else {
            showToast("Already in UniSync or marked private", symbol: "lock.fill", kind: .info)
            return
        }
        guard !providers.isEmpty else {
            showToast(ClipboardReadError.empty.localizedDescription, symbol: "doc.on.clipboard", kind: .warning)
            return
        }
        beginCapture { staging in
            #if DEBUG && targetEnvironment(simulator)
            // Stands in for an app that takes its time to hand over what was copied.
            if let delay = ProcessInfo.processInfo.environment["UNISYNC_UI_TEST_PASTE_DELAY"].flatMap(Double.init) {
                try await Task.sleep(for: .seconds(delay))
            }
            #endif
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
        guard !nativeMode || nativeReady || nativeState == .starting else {
            message = "Sync isn’t running yet. Try again in a moment."
            return false
        }
        return true
    }

    private func beginCapture(load: @escaping @MainActor (URL) async throws -> [ClipboardPayload]) {
        capturing = true
        let tappedIn = workspaceSummary?.access
        Task { [weak self] in
            guard let self else { return }
            defer { self.capturing = false }

            // If a user taps Paste immediately after launch while the engine is still starting,
            // wait cleanly for startEngineTask rather than failing at once
            await self.awaitEngineReadyIfStarting()
            guard !self.nativeMode || self.nativeReady else {
                self.message = "Sync isn’t running yet. Try again in a moment."
                return
            }

            let native = self.nativeReady
            // Right after launch the space is not known at the tap, so take it as soon as it can be read.
            let space: WorkspaceSummary.Access?
            if native, tappedIn == nil { space = await self.currentAccess() } else { space = tappedIn }
            let root = native ? self.profileDirectory : self.cacheDirectory
            let imports = root.appending(path: "clipboard-imports", directoryHint: .isDirectory)
            let staging = imports.appending(path: UUID().uuidString, directoryHint: .isDirectory)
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
                guard !payloads.isEmpty else { throw ClipboardReadError.unsupported }
                if native {
                    // Reading a paste can take a while. Ask UniSync itself, because the last refresh can be old.
                    guard let space, await self.currentAccess() == space else { throw ClipboardReadError.spaceChanged }
                    try await self.captureNative(payloads)
                } else {
                    self.captureLocal(payloads)
                }
                self.hapticSuccessCount += 1
            } catch let error as ClipboardReadError {
                self.showToast(error.localizedDescription, symbol: "doc.on.clipboard", kind: .warning)
            } catch let error as NativeError {
                self.message = "Couldn’t save this: \(error.localizedDescription)"
            } catch {
                // System errors name classes and type identifiers, which mean nothing to the reader.
                self.showToast(ClipboardReadError.unreadable.localizedDescription, symbol: "doc.on.clipboard", kind: .warning)
            }
            if native {
                await NativeCalls.run { UniSyncIOSBridge.shared.cleanupClipboardImports() }
                self.refresh()
            } else if !self.materializedItems.values.joined().contains(where: { $0.deletingLastPathComponent() == staging }) {
                try? FileManager.default.removeItem(at: staging)
            }
        }
    }

    private func currentAccess() async -> WorkspaceSummary.Access? {
        let response = await NativeCalls.run { UniSyncIOSBridge.shared.workspace("workspace.summary", "{}") }
        let summary: WorkspaceSummary? = try? Self.decode(response)
        return summary?.access
    }

    private var captureTickets: [UUID: (ticket: UUID, expires: Date)] = [:]

    func captureTicket(for id: UUID) -> UUID? {
        guard let value = captureTickets[id], value.expires > Date() else { return nil }
        return value.ticket
    }

    private func rememberTickets(_ tickets: [UUID: UUID]) {
        captureTickets = captureTickets.filter { $0.value.expires > Date() }
        for (id, ticket) in tickets { captureTickets[id] = (ticket, Date().addingTimeInterval(120)) }
    }

    private func captureNative(_ payloads: [ClipboardPayload]) async throws {
        let responses = await NativeCalls.run {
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
        }
        let results = responses.map { response in Result { try Self.decode(response) as NativeCapture } }
        for result in results {
            if let capture = try? result.get(), let id = capture.id, let ticket = capture.capture_ticket {
                rememberTickets([id: ticket])
            }
        }
        if let error = results.compactMap({ result -> Error? in
            if case .failure(let error) = result { return error }
            return nil
        }).first { throw error }
        if results.allSatisfy({ (try? $0.get().suppressed) == true }) {
            showToast("Already captured or protected", symbol: "lock.fill", kind: .info)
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
        guard pairingSession == nil else { return }
        offer(failure: "Could not show a PIN") {
            let result: NativePinOffer = try Self.decode(UniSyncIOSBridge.shared.offerPin())
            return result.session
        }
    }

    func offerQrPairing() {
        offer(failure: "Could not create a pairing QR code") {
            let result: NativeStartPairingResult = try Self.decode(UniSyncIOSBridge.shared.startPairing(qrMode: true))
            return result.session
        }
    }

    private func offer(failure: String, _ start: @escaping @Sendable () throws -> PairingSession) {
        guard nativeReady, appActive, !offeringPairing, !joiningPairing else { return }
        cancelPairing()
        let offer = UUID()
        pairingOffer = offer
        offeringPairing = true
        let earlier = pairingCalls
        pairingCalls = Task { [weak self] in
            await earlier?.value
            let result = await NativeCalls.run { Result { try start() } }
            guard let self else { return }
            // The person may have left while the engine was preparing the offer.
            guard self.pairingOffer == offer, self.appActive, self.nativeReady else {
                if self.pairingOffer == offer {
                    self.pairingOffer = nil
                    self.offeringPairing = false
                }
                await NativeCalls.run { UniSyncIOSBridge.shared.cancelPin() }
                return
            }
            self.offeringPairing = false
            switch result {
            case .success(let session):
                self.pairingSession = session
                self.pairingExpiration = Task { [weak self] in
                    try? await Task.sleep(for: .seconds(max(0, session.expiresAt.timeIntervalSinceNow)))
                    guard !Task.isCancelled else { return }
                    self?.cancelPairing()
                }
            case .failure(let error):
                self.pairingOffer = nil
                self.message = "\(failure): \(error.localizedDescription)"
            }
        }
    }

    func cancelPairing() {
        pairingExpiration?.cancel()
        pairingExpiration = nil
        offeringPairing = false
        pairingOffer = nil
        guard pairingSession != nil else { return }
        pairingSession = nil
        let earlier = pairingCalls
        pairingCalls = Task {
            await earlier?.value
            await NativeCalls.run { UniSyncIOSBridge.shared.cancelPin() }
        }
    }

    /// Call only from `confirmPairing`, which owns `joiningPairing` and has checked the Circle.
    private func join(_ request: PairingRequest, _ connect: @escaping @Sendable () -> String) {
        cancelPairing()
        let withdrawn = pairingCalls
        Task { [weak self] in
            await withdrawn?.value
            let outcome: Result<PairingAttempt, Error>
            do { outcome = .success(try await Self.attempt(request, connect)) } catch { outcome = .failure(error) }
            guard let self else { return }
            self.joiningPairing = false
            do {
                guard case .answered(let response) = try outcome.get() else {
                    if case .success(.askAgain(let updated)) = outcome { self.pairingRequest = updated }
                    return
                }
                let result: NativePair = try Self.decode(response)
                if self.pairingRequest?.id == request.id { self.pairingRequest = nil }
                self.hapticSuccessCount += 1
                self.showToast("Paired with \(result.peer_name)", symbol: "checkmark.shield.fill", kind: .success)
                self.refresh()
            } catch {
                self.hapticWarningCount += 1
                if PairingRequest.isCircleChange(error), let circle = try? await Self.currentCircle() {
                    if self.pairingRequest?.id == request.id { self.pairingRequest = request.askingAgain(for: circle) }
                } else {
                    self.pairingRequestError = "Pairing failed: \(error.localizedDescription)"
                }
            }
        }
    }

    // MARK: - Copy & Attachment Materialization

    /// Writes local-only text to `UIPasteboard.general` tagged with `com.unisync.origin`
    /// and updates `ownPasteboardChange` + `lastObservedPasteboardChangeCount` so UniSync
    /// never mistakes its own write for an external local copy or echo.
    func writeInboxClipboard(_ data: Data, typeIdentifier: String, sensitive: Bool) {
        #if canImport(UIKit)
        guard !Task.isCancelled else { return }
        let board = copyBoard
        var values: [String: Any] = [typeIdentifier: data, ClipboardProvider.origin: Data([1])]
        var options: [UIPasteboard.OptionsKey: Any] = [.localOnly: true]
        if sensitive {
            values["org.nspasteboard.ConcealedType"] = Data()
            values["org.nspasteboard.TransientType"] = Data()
            options[.expirationDate] = Date().addingTimeInterval(60)
        }
        board.setItems([values], options: options)
        ownPasteboardChange = board.changeCount
        lastObservedPasteboardChangeCount = board.changeCount
        hapticSuccessCount += 1
        #endif
    }

    func writeLocalText(_ value: String, expirationDate: Date?, toastMessage: String) {
        automaticPasteGeneration += 1
        copyTask?.cancel()
        writePreparedText(value, expirationDate: expirationDate, toastMessage: toastMessage)
    }

    @discardableResult
    func writePreparedText(
        _ value: String,
        html: String? = nil,
        expirationDate: Date? = nil,
        toastMessage: String? = "Copied",
        promoteItemID: UUID? = nil
    ) -> Bool {
        #if canImport(UIKit)
        guard !Task.isCancelled, setLocalText(value, html: html, expirationDate: expirationDate) else { return false }
        hapticSuccessCount += 1
        if let toastMessage {
            showToast(toastMessage, symbol: "doc.on.doc.fill", kind: .success)
        }
        if let promoteItemID {
            Task { [weak self] in
                await self?.promoteRecopiedItem(promoteItemID)
            }
        }
        return true
        #else
        return false
        #endif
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
        #if canImport(UIKit)
        guard copies.count == selected.count else {
            showToast("A selected clip is no longer available", symbol: "exclamationmark.circle", kind: .warning)
            return
        }
        let copied = selected
        copyItems(copies) { [weak self] in
            // A selection made while the clips were loading belongs to the next action.
            if self?.selected == copied { self?.selected = [] }
        }
        #endif
    }

    private func promoteRecopiedItem(_ itemID: UUID) async {
        guard nativeMode, nativeReady else {
            items = PasteItem.promoteRecopied(in: items, itemID: itemID, pendingUndo: pendingDeletes.map(\.item))
            return
        }
        do {
            let result: NativePromoteResult = try await NativeCalls.run {
                try Self.decode(UniSyncIOSBridge.shared.promoteItem(itemID))
            }
            if let record = result.item {
                items = PasteItem.promoteInList(items, promoted: record.item)
            }
        } catch {
            // Best-effort promotion; the local clipboard write already succeeded.
        }
        refresh()
    }

    #if canImport(UIKit)
    private func setLocalText(_ value: String, html: String? = nil, expirationDate: Date?) -> Bool {
        let pasteboard = copyBoard
        var options: [UIPasteboard.OptionsKey: Any] = [.localOnly: true]
        options[.expirationDate] = expirationDate
        var values: [String: Any] = [UTType.utf8PlainText.identifier: value, ClipboardProvider.origin: Data([1])]
        if let html, !html.isEmpty { values[UTType.html.identifier] = Data(html.utf8) }
        let before = pasteboard.changeCount
        pasteboard.setItems([values], options: options)
        guard pasteboard.changeCount != before else { return false }
        ownPasteboardChange = pasteboard.changeCount
        lastObservedPasteboardChangeCount = pasteboard.changeCount
        return true
    }

    private func writeCode(_ item: PasteItem) async throws {
        do {
            try await ClipboardCopy.writeCode(item, requireVisible: requireVisible) { code, expiry in
                setLocalText(code, expirationDate: expiry)
            }
        } catch {
            if !Task.isCancelled { refresh() }
            throw error
        }
    }

    private func copyItems(
        _ copies: [PasteItem], plainText: Bool = false, onSuccess: @escaping @MainActor () -> Void = {}
    ) {
        guard appActive, !copies.isEmpty, !copies.contains(where: { consumingCodes.contains($0.id) }) else { return }
        let burn = otpConfig.burnAfterPaste
        startCopy { store, copy in
            try await ClipboardCopy.selection(copies, burn: burn) {
                let summary: String
                if copies.count > 1 {
                    summary = try await store.writeClipboard(copies, for: copy)
                } else if copies[0].isDedicatedCode {
                    try await store.writeCode(copies[0])
                    summary = "Copied verification code"
                } else {
                    try await store.writeClipboard(copies[0], plainText: plainText)
                    summary = "Copied"
                }
                onSuccess()
                store.hapticSuccessCount += 1
                store.showToast(summary, symbol: "doc.on.doc.fill", kind: .success)
            } consume: { item, burn in
                _ = try await store.consumeCopiedCode(item, burn: burn)
            } promote: { id in
                await store.promoteRecopiedItem(id)
            }
        }
    }

    /// Puts several clips on the clipboard in one write, because each write replaces the one before it.
    private func writeClipboard(_ copies: [PasteItem], for copy: UUID) async throws -> String {
        let onlyText = copies.allSatisfy { $0.type != .file && $0.type != .image }
        var texts: [String] = []
        var expirations: [Date?] = []
        var providers: [NSItemProvider] = []
        for item in copies {
            try await requireVisible(item.id)
            switch item.type {
            case .file:
                providers += try await prepareAttachments(item).map(ClipboardProvider.fileProvider)
                expirations.append(item.clipboardExpiration(fullText: nil))
            case .image:
                let image = try await imageRepresentation(item)
                providers.append(ClipboardProvider.dataProvider(image.bytes, type: image.type))
                expirations.append(item.clipboardExpiration(fullText: nil))
            default:
                let text = item.isDedicatedCode ? try ClipboardCopy.code(item) : try await fullText(item)
                texts.append(text)
                expirations.append(item.clipboardExpiration(fullText: text))
                providers.append(ClipboardProvider.dataProvider(Data(text.utf8), type: .utf8PlainText))
            }
        }
        // Loading can take a while. Check again that every clip may still be copied.
        for item in copies { try await requireVisible(item.id) }
        // A newer copy replaces this one, even when this one finishes loading later.
        try Task.checkCancellation()
        guard userCopy == copy else { throw CancellationError() }
        let expiration = expirations.compactMap { $0 }.min()
        if let expiration, expiration <= Date() { throw ClipboardCopy.Failure.unavailableCode }
        let pasteboard = copyBoard
        let before = pasteboard.changeCount
        if onlyText {
            var options: [UIPasteboard.OptionsKey: Any] = [.localOnly: true]
            options[.expirationDate] = expiration
            pasteboard.setItems([[
                UTType.utf8PlainText.identifier: texts.joined(separator: "\n"), ClipboardProvider.origin: Data([1]),
            ]], options: options)
        } else {
            pasteboard.setItemProviders(providers, localOnly: true, expirationDate: expiration)
        }
        guard pasteboard.changeCount != before else { throw ClipboardCopy.Failure.unconfirmedWrite }
        ownPasteboardChange = pasteboard.changeCount
        lastObservedPasteboardChangeCount = pasteboard.changeCount
        return onlyText ? "Copied \(copies.count) clips as one text" : "Copied \(copies.count) clips together"
    }

    private func imageRepresentation(_ item: PasteItem) async throws -> (bytes: Data, type: UTType) {
        let bytes = try await fullImageData(item)
        let type = ClipboardProvider.imageType(bytes) ?? item.mimeType.flatMap { UTType(mimeType: $0) }
        guard let type else { throw NativeError(message: "The image format could not be identified.") }
        return (bytes, type)
    }

    func writeClipboard(
        _ item: PasteItem,
        plainText: Bool,
        canWriteText: () -> Bool = { true },
        beforeWrite: @MainActor () async throws -> Void = {}
    ) async throws {
        try await requireVisible(item.id)
        let pasteboard = copyBoard
        let expiration = item.clipboardExpiration(fullText: nil)
        var options: [UIPasteboard.OptionsKey: Any] = [.localOnly: true]
        options[.expirationDate] = expiration
        switch item.type {
        case .file:
            let urls = try await prepareAttachments(item)
            let providers = try urls.map(ClipboardProvider.fileProvider)
            try await requireVisible(item.id)
            try await beforeWrite()
            try Task.checkCancellation()
            pasteboard.setItemProviders(providers, localOnly: true, expirationDate: expiration)
        case .image:
            let image = try await imageRepresentation(item)
            try await requireVisible(item.id)
            try await beforeWrite()
            try Task.checkCancellation()
            pasteboard.setItems([[image.type.identifier: image.bytes, ClipboardProvider.origin: Data([1])]], options: options)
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
            options[.expirationDate] = item.clipboardExpiration(fullText: text)
            guard values.count > 1 else { throw NativeError(message: "No text representation is available.") }
            try await requireVisible(item.id)
            try await beforeWrite()
            try Task.checkCancellation()
            guard canWriteText() else { return }
            pasteboard.setItems([values], options: options)
        }
        ownPasteboardChange = pasteboard.changeCount
        lastObservedPasteboardChangeCount = pasteboard.changeCount
    }
    #endif

    private func textRepresentations(_ item: PasteItem) async throws -> NativeItemText {
        guard !nativeMode || nativeReady else { throw NativeError(message: "Sync isn’t running yet. Try again in a moment.") }
        if !nativeReady { return NativeItemText(text: item.text, html: item.clipboardHTML, rtf_b64: item.clipboardRTF) }
        let id = item.id
        return try await NativeCalls.run { try Self.decode(UniSyncIOSBridge.shared.itemText(id)) }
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
        let bytes = try await Task.detached { try Data(contentsOf: url, options: .mappedIfSafe) }.value
        try await requireVisible(item.id)
        return bytes
    }

    func purgeMaterializedClips(_ ids: Set<UUID>? = nil) {
        guard ids?.isEmpty != true else { return }
        materializedItems = materializedItems.filter { !(ids?.contains($0.key) ?? true) }
        let writers = materializationTasks.filter { ids?.contains($0.key) ?? true }
        for (id, writer) in writers {
            writer.cancel()
            materializationTasks[id] = nil
        }
        // A native download can finish after cancellation. Drain it before removal,
        // and let any new materialization wait for the removal to finish.
        let previous = materializationPurge
        let cache = ClipboardMaterializationCache(cacheDirectory: cacheDirectory)
        materializationPurge = Task.detached(priority: .utility) { [weak self] in
            await previous?.value
            for writer in writers.values { _ = await writer.result }
            do { try cache.purge(ids) }
            catch { await self?.showToast("Couldn’t clear cached clip files", kind: .warning) }
        }
    }

    private final class CancellableContinuationBox<T: Sendable>: @unchecked Sendable {
        private let lock = NSLock()
        private var continuation: CheckedContinuation<T, Error>?
        private var completed: Result<T, Error>?

        func attach(_ continuation: CheckedContinuation<T, Error>) {
            lock.lock()
            if let completed {
                lock.unlock()
                continuation.resume(with: completed)
            } else {
                self.continuation = continuation
                lock.unlock()
            }
        }

        func finish(_ result: Result<T, Error>) {
            lock.lock()
            guard completed == nil else {
                lock.unlock()
                return
            }
            completed = result
            let cont = continuation
            continuation = nil
            lock.unlock()
            cont?.resume(with: result)
        }
    }

    private nonisolated static func awaitCancellable<T: Sendable>(_ task: Task<T, Error>) async throws -> T {
        try Task.checkCancellation()
        let box = CancellableContinuationBox<T>()
        return try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { continuation in
                box.attach(continuation)
                Task {
                    box.finish(await task.result)
                }
            }
        } onCancel: {
            box.finish(.failure(CancellationError()))
        }
    }

    func prepareAttachments(_ item: PasteItem) async throws -> [URL] {
        try Task.checkCancellation()
        guard item.type == .file || item.type == .image else {
            throw NativeError(message: "This item has no attachments.")
        }
        try await requireVisible(item.id)
        try Task.checkCancellation()
        if let urls = materializedItems[item.id], urls.allSatisfy({ FileManager.default.fileExists(atPath: $0.path) }) {
            return urls
        }
        if let task = materializationTasks[item.id] {
            let urls = try await Self.awaitCancellable(task)
            try Task.checkCancellation()
            try await requireVisible(item.id)
            try Task.checkCancellation()
            guard !task.isCancelled else { throw CancellationError() }
            return urls
        }
        guard !nativeMode || nativeReady else { throw NativeError(message: "Sync isn’t running yet. Try again in a moment.") }
        let native = nativeReady
        let directory = ClipboardMaterializationCache(cacheDirectory: cacheDirectory).directory(for: item.id)
        let purge = materializationPurge
        let itemID = item.id
        let task = Task.detached {
            await purge?.value
            try Task.checkCancellation()
            return try Self.materialize(item, native: native, at: directory)
        }
        materializationTasks[itemID] = task
        Task { @MainActor [weak self] in
            _ = await task.result
            if self?.materializationTasks[itemID] == task {
                self?.materializationTasks[itemID] = nil
            }
        }
        let urls = try await Self.awaitCancellable(task)
        try Task.checkCancellation()
        try await requireVisible(itemID)
        try Task.checkCancellation()
        guard !task.isCancelled else { throw CancellationError() }
        materializedItems[itemID] = urls
        itemErrors[itemID] = nil
        if native, let index = items.firstIndex(where: { $0.id == itemID }) { items[index].cached = true }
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
        UniSyncSanitizer.imageFilename(fileName: item.fileName, mimeType: item.mimeType)
    }

    // MARK: - Pinning & Local Editing

    func togglePin(_ item: PasteItem) {
        // A clip opened from Quick Shelf or search can sit outside the loaded pages.
        let index = items.firstIndex(where: { $0.id == item.id })
        hapticSelectionCount += 1
        guard nativeMode else {
            if let index { items[index].pinned.toggle() }
            return
        }
        guard nativeReady else {
            message = "Could not update pin. UniSync isn't ready yet."
            return
        }
        guard pinUpdates.insert(item.id).inserted else { return }
        let pinned = !(index.map { items[$0].pinned } ?? item.pinned)
        let id = item.id
        Task { [weak self] in
            let response = await NativeCalls.run { UniSyncIOSBridge.shared.setPinned(id, pinned: pinned) }
            guard let self else { return }
            self.pinUpdates.remove(id)
            do {
                let result: NativePinUpdate = try Self.decode(response)
                guard result.changed else {
                    self.refresh()
                    self.message = pinned ? "Couldn’t pin this clip." : "Couldn’t unpin this clip."
                    return
                }
                if let index = self.items.firstIndex(where: { $0.id == id }) { self.items[index].pinned = result.pinned }
                self.refresh()
            } catch { self.message = "Could not update pin: \(error.localizedDescription)" }
        }
    }

    func update(_ item: PasteItem, originalText: String? = nil) {
        let existing = items.first { $0.id == item.id }
        let isAttachment = item.type == .file || item.type == .image
        let cleanTags = item.tags
            .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { !$0.isEmpty }
        var normalized = item
        normalized.tags = cleanTags

        guard nativeMode else {
            if let index = items.firstIndex(where: { $0.id == item.id }) { items[index] = normalized }
            return
        }
        guard nativeReady else {
            message = "Sync isn’t running yet. Try again in a moment."
            return
        }

        let textChanged = !isAttachment && (originalText.map { $0 != normalized.text } ?? (existing?.text != normalized.text))
        let tagsChanged = existing?.tags != cleanTags
        guard textChanged || tagsChanged else { return }

        if let index = items.firstIndex(where: { $0.id == item.id }) {
            items[index] = normalized
        }
        let itemID = normalized.id
        let nextText = normalized.text
        Task { [weak self] in
            let outcome: Result<Void, Error> = await NativeCalls.run {
                do {
                    if textChanged {
                        let _: NativeEditTextResult = try Self.decode(
                            UniSyncIOSBridge.shared.editText(itemID, newText: nextText)
                        )
                    }
                    if tagsChanged {
                        let _: NativeUpdatedResult = try Self.decode(
                            UniSyncIOSBridge.shared.setTags(itemID, tags: cleanTags)
                        )
                    }
                    return .success(())
                } catch {
                    return .failure(error)
                }
            }
            guard let self else { return }
            switch outcome {
            case .success:
                self.hapticSuccessCount += 1
                self.refresh()
            case .failure(let error):
                self.message = "Could not save changes: \(error.localizedDescription)"
                self.refresh()
            }
        }
    }

    func saveOcrText(for itemID: UUID, text: String) {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        if let index = items.firstIndex(where: { $0.id == itemID }) {
            items[index].ocrText = trimmed
        }
        guard nativeMode, nativeReady else { return }
        Task { [weak self] in
            let response = await NativeCalls.run {
                UniSyncIOSBridge.shared.setOcrText(itemID, ocrText: trimmed)
            }
            guard let self else { return }
            if (try? Self.decode(response) as NativeUpdatedResult) != nil {
                self.refresh()
            }
        }
    }

    func setDeviceName(_ name: String) {
        let trimmed = name.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        if trimmed.utf8.count > 256 || trimmed.unicodeScalars.contains(where: { CharacterSet.controlCharacters.contains($0) }) {
            hapticWarningCount += 1
            message = "Device name must be 256 bytes or fewer and cannot contain control characters."
            return
        }
        let previousName = deviceName
        deviceName = trimmed
        sharedDefaults.set(trimmed, forKey: Self.deviceNameKey)
        guard nativeMode else {
            hapticSuccessCount += 1
            showToast("Device name updated", symbol: "checkmark.circle.fill", kind: .success)
            return
        }
        Task { [weak self] in
            guard let self else { return }
            await self.awaitEngineReadyIfStarting()
            guard self.nativeReady else {
                self.message = "Sync isn’t running yet. Try again in a moment."
                return
            }
            let response = await NativeCalls.run {
                UniSyncIOSBridge.shared.setDeviceName(trimmed)
            }
            do {
                let updated: NativeDeviceNameResult = try Self.decode(response)
                self.deviceName = updated.device_name
                self.sharedDefaults.set(updated.device_name, forKey: Self.deviceNameKey)
                self.hapticSuccessCount += 1
                self.showToast("Device name updated", symbol: "checkmark.circle.fill", kind: .success)
                self.refresh()
            } catch {
                self.deviceName = previousName
                self.sharedDefaults.set(previousName, forKey: Self.deviceNameKey)
                self.message = "Could not update device name: \(error.localizedDescription)"
            }
        }
    }

    func revokeDevice(_ peer: CirclePeer) {
        guard nativeMode else {
            circle.peers.removeAll { $0.deviceId == peer.deviceId }
            hapticWarningCount += 1
            showToast("Revoked \(peer.name)", symbol: "person.badge.minus", kind: .info)
            return
        }
        guard nativeReady else {
            message = "Sync isn’t running yet. Try again in a moment."
            return
        }
        let targetID = peer.deviceId
        let targetName = peer.name
        Task { [weak self] in
            let response = await NativeCalls.run {
                UniSyncIOSBridge.shared.revokeDevice(targetID, reason: "Revoked from iOS")
            }
            guard let self else { return }
            do {
                let _: NativeRevokeResult = try Self.decode(response)
                self.hapticWarningCount += 1
                self.showToast("Revoked \(targetName)", symbol: "checkmark.shield.fill", kind: .success)
                self.refresh()
            } catch {
                self.message = "Could not revoke \(targetName): \(error.localizedDescription)"
            }
        }
    }

    func configureRelay(url: String, token: String?) {
        let cleanURL = url.trimmingCharacters(in: .whitespacesAndNewlines)
        let cleanToken = token?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        if !cleanURL.isEmpty {
            guard RelaySettings.isAddress(cleanURL) else {
                message = "Enter a relay address that starts with https:// or http://."
                return
            }
        }

        let effectiveToken: String?
        if cleanURL.isEmpty {
            do { try Self.relayTokenVault.delete() } catch {
                message = "Couldn't remove the access token from the Keychain, so the relay wasn't changed. Unlock your iPhone and try again."
                return
            }
            hasRelayToken = false
            effectiveToken = nil
        } else if !cleanToken.isEmpty {
            do {
                var raw = Data(cleanToken.utf8)
                defer { SharedKeychainVault.zeroize(&raw) }
                try Self.relayTokenVault.save(raw)
                hasRelayToken = true
            } catch {
                message = "Couldn't save the access token in the Keychain, so the relay wasn't changed. Unlock your iPhone and try again."
                return
            }
            effectiveToken = cleanToken
        } else if var stored = try? Self.relayTokenVault.load(), !stored.isEmpty {
            defer { SharedKeychainVault.zeroize(&stored) }
            effectiveToken = String(data: stored, encoding: .utf8)
            hasRelayToken = true
        } else {
            effectiveToken = nil
            hasRelayToken = false
        }

        relayURL = cleanURL
        sharedDefaults.set(cleanURL, forKey: Self.relayURLKey)

        guard nativeMode else {
            relayConfigured = !cleanURL.isEmpty
            circle.viaRelay = relayConfigured
            hapticSuccessCount += 1
            showToast(cleanURL.isEmpty ? "Offline relay cleared" : "Offline relay saved", symbol: "checkmark.circle.fill", kind: .success)
            return
        }
        guard nativeReady else {
            message = "Sync isn’t running yet. Try again in a moment."
            return
        }
        Task { [weak self] in
            do {
                let result: NativeUpdatedResult = try await NativeCalls.run {
                    guard !cleanURL.isEmpty else {
                        return try Self.decode(UniSyncIOSBridge.shared.configureRelay(url: nil, token: nil))
                    }
                    return try RelaySettings.apply(cleanURL, token: effectiveToken) {
                        UniSyncIOSBridge.shared.configureRelay(url: $0, token: $1)
                    }
                }
                guard let self else { return }
                self.relayConfigured = !cleanURL.isEmpty
                self.relayWarning = result.warning.map {
                    RelaySettings.notice(warning: $0, hasToken: effectiveToken != nil)
                }
                if let notice = self.relayWarning {
                    self.hapticWarningCount += 1
                    self.message = "Offline relay saved. \(notice)"
                } else {
                    self.hapticSuccessCount += 1
                    self.showToast(
                        cleanURL.isEmpty ? "Offline relay cleared" : "Offline relay saved",
                        symbol: "checkmark.circle.fill",
                        kind: .success
                    )
                }
                self.refreshPresence()
            } catch {
                self?.message = "Couldn’t save the relay: \(error.localizedDescription)"
            }
        }
    }

    // Match the original effective Space, including the distinction between
    // disabled Spaces and the combined feed. Work Safe always selects Work.
    private struct DeleteScope: Equatable {
        let name: String
        let spaces: Bool
        let workOnly: Bool

        init(_ access: WorkspaceSummary.Access) {
            spaces = access.spaces
            name = !spaces ? "both" : (access.workSafe ? "work" : access.scope)
            workOnly = access.workOnly && name != "work"
        }
    }

    private func reconcileDeleteScope(_ scope: DeleteScope?) {
        guard scope != deleteScope else { return }
        deleteScope = scope
        // Only filter what Clips can offer. The original receipt and timers
        // keep running while the user is in a different Space.
        let now = deletionTime()
        pendingDeletes = retainedDeletes.compactMap {
            $0.scope == scope && $0.toast.expiresAt > now ? $0.toast : nil
        }
    }

    private func canUndo(_ deletion: PendingDeleteToast) -> Bool {
        deletion.expiresAt > deletionTime() && pendingDeletes.contains {
            $0.id == deletion.id && $0.expiresAt == deletion.expiresAt
        }
    }

    func delete(_ item: PasteItem, shelfSpaces: ShelfSpacesInfo? = nil) {
        guard !nativeMode || nativeReady else {
            message = "Sync isn’t running yet. Try again in a moment."
            return
        }
        guard deleteTasks[item.id] == nil, deletionWrites[item.id] == nil, !undoInProgress.contains(item.id) else { return }
        // A detail opened from Quick Shelf can refer to a clip outside the loaded feed.
        let index = items.firstIndex(where: { $0.id == item.id }) ?? items.count
        guard index < items.count || nativeReady else { return }
        // Quick Shelf can finish a Space change before the feed's next summary arrives.
        let scope = shelfSpaces.map {
            DeleteScope(.init(scope: $0.effectiveScope.rawValue, spaces: $0.enabled,
                              workSafe: $0.enabled && $0.workSafe, workOnly: workspaceSummary?.work_only ?? false))
        } ?? workspaceSummary.map { DeleteScope($0.access) } ?? recentPage.map {
            DeleteScope(.init(scope: $0.scope, spaces: $0.spaces, workSafe: $0.workSafe, workOnly: false))
        }
        guard !nativeMode || scope != nil else {
            message = "Wait for your Space to load and try again."
            return
        }
        reconcileDeleteScope(scope)
        if index < items.count { items.remove(at: index) }
        selected.removeAll { $0 == item.id }
        let toast = PendingDeleteToast(item: item, index: index, expiresAt: deletionTime().addingTimeInterval(60))
        retainedDeletes.append((toast, scope))
        pendingDeletes.append(toast)
        deleteToastID = toast.id
        hapticWarningCount += 1
        Self.announce("Clip deleted. Undo available")

        deleteToastDismissTask?.cancel()
        // The deletion's own 60-second limit removes the toast when it is kept for assistive technology.
        deleteToastDismissTask = Self.keepsActionToasts ? nil : Task { [weak self] in
            try? await Task.sleep(for: .seconds(8))
            guard !Task.isCancelled, let self, self.deleteToastID == toast.id else { return }
            self.deleteToastID = nil
            self.deleteToastDismissTask = nil
        }

        deleteTasks[item.id] = Task { [weak self] in
            try? await Task.sleep(for: .seconds(60))
            guard !Task.isCancelled, let self else { return }
            self.finishDeletion(toast)
        }

        if nativeMode {
            let itemID = item.id
            let localOnly = localOnlyDeletes
            deletionWrites[itemID] = Task { [weak self] in
                guard let self else { return false }
                defer { self.deletionWrites[itemID] = nil }
                do {
                    guard let scope else { throw NativeError(message: "Wait for your Space to load and try again.") }
                    let id = itemID.uuidString.lowercased()
                    let result = try await ClipRemoval.delete(
                        ids: [id], localOnly: localOnly, scope: scope.name, using: MobileWorkspace.request
                    )
                    guard let receipt = result.removals[id] else { throw NativeError(message: "The clip wasn’t deleted.") }
                    if self.deleteTasks[itemID] != nil { self.removalReceipts[itemID] = receipt }
                    self.purgeMaterializedClips([itemID])
                    self.refresh()
                    return true
                } catch {
                    self.finishDeletion(toast)
                    // Never reinsert a snapshot after a Space change.
                    self.refresh()
                    self.message = "Could not delete item: \(error.localizedDescription)"
                    return false
                }
            }
        }
    }

    private func finishDeletion(_ deletion: PendingDeleteToast) {
        let id = deletion.id
        deleteTasks.removeValue(forKey: id)?.cancel()
        removalReceipts[id] = nil
        retainedDeletes.removeAll { $0.toast.id == id }
        pendingDeletes.removeAll { $0.id == id }
        if deleteToastID == id { dismissDeleteToast() }
    }

    func undo(_ deletion: PendingDeleteToast) {
        let itemID = deletion.id
        guard canUndo(deletion) else { return }
        guard nativeMode else {
            finishDeletion(deletion)
            if !items.contains(where: { $0.id == deletion.item.id }) {
                items = PasteItem.promoteInList(items, promoted: deletion.item)
            }
            hapticSuccessCount += 1
            showToast("Item restored", symbol: "arrow.uturn.backward.circle.fill", kind: .success)
            return
        }
        guard undoInProgress.insert(itemID).inserted else { return }
        let write = deletionWrites[itemID]
        Task { [weak self] in
            guard let self else { return }
            defer { self.undoInProgress.remove(itemID) }
            if let write, await !write.value { return }
            guard self.canUndo(deletion), let receipt = self.removalReceipts[itemID] else { return }
            // A Space change can reach the engine before the next feed refresh.
            guard let access = await self.currentAccess(), DeleteScope(access) == self.deleteScope,
                  self.canUndo(deletion) else {
                self.refresh()
                return
            }
            do {
                let result = try await receipt.undo(using: MobileWorkspace.request)
                guard self.removalReceipts[itemID] === receipt else { self.refresh(); return }
                let stillVisible = self.canUndo(deletion)
                self.finishDeletion(deletion)
                guard stillVisible else { self.refresh(); return }
                guard result.affectedCount == 1 else {
                    self.message = "Undo unavailable. This clip changed or expired."
                    self.refresh()
                    return
                }
                self.hapticSuccessCount += 1
                self.showToast("Item restored", symbol: "arrow.uturn.backward.circle.fill", kind: .success)
                self.refresh()
            } catch {
                guard self.canUndo(deletion), self.removalReceipts[itemID] === receipt else { self.refresh(); return }
                self.message = "Could not restore item: \(error.localizedDescription)"
                self.refresh()
            }
        }
    }

    func toggleSelection(_ id: UUID) {
        hapticSelectionCount += 1
        if selected.contains(id) { selected.removeAll { $0 == id } } else { selected.append(id) }
    }

    // MARK: - Direct File Transfers

    private nonisolated static func retryKey(batchID: UUID, peerID: String) -> String {
        "\(batchID.uuidString):\(peerID)"
    }

    private nonisolated static func fetchPairedPeerIDs(fromStatusJSON statusJSON: String) -> Set<String>? {
        guard let status: NativeStatus = try? Self.decode(statusJSON) else { return nil }
        return Set(status.peers.filter { !$0.is_self }.map(\.device_id))
    }

    func sendFiles(toPeerId peerId: String, urls: [URL], note: String? = nil) {
        Task { [weak self] in
            guard let self else { return }
            do { try await self.startFileTransfer(toPeerId: peerId, urls: urls, note: note) }
            catch { self.message = "Could not start file transfer: \(error.localizedDescription)" }
        }
    }

    func startFileTransfer(toPeerId peerId: String, urls: [URL], note: String? = nil) async throws {
        let offer = try await startFileTransferBatchOffer(
            toPeerIds: [peerId],
            urls: urls,
            note: note,
            retainBatchPin: true,
            recordBatchOnAllFailed: false
        )
        if offer.startedCount == 0 && offer.unconfirmedCount == 0 {
            let detail = offer.batch.recipients.first?.errorMessage
                ?? (offer.feedbackMessage.isEmpty ? "Could not start file transfer." : offer.feedbackMessage)
            throw NativeError(message: detail)
        }
    }

    @discardableResult
    func startFileTransferBatch(
        toPeerIds peerIds: [String],
        urls: [URL],
        note: String? = nil,
        sourceItemIDs: [UUID] = [],
        requireAll: Bool = false
    ) async throws -> SendBatchState {
        let normalizedItemIDs = SendBatchState.normalizeSourceItemIDs(sourceItemIDs)
        preparingBatch = SendBatchState(
            sourceItemIDs: normalizedItemIDs,
            fileNames: urls.map(\.lastPathComponent),
            recipients: circle.peers.filter { peerIds.contains($0.deviceId) }.map {
                SendRecipientState(peerId: $0.deviceId, peerName: $0.name, platform: $0.platform, totalFiles: urls.count)
            }
        )
        defer { preparingBatch = nil }
        let offer = try await startFileTransferBatchOffer(
            toPeerIds: peerIds,
            urls: urls,
            note: note,
            retainBatchPin: true,
            recordBatchOnAllFailed: true,
            sourceItemIDs: normalizedItemIDs,
            requireAll: requireAll || !normalizedItemIDs.isEmpty
        )
        if !normalizedItemIDs.isEmpty && offer.isAllFailed {
            throw NativeError(message: offer.primaryFailureMessage)
        }
        if offer.startedCount == 0 && offer.unconfirmedCount == 0 && offer.batch.retryablePeerIds.isEmpty {
            let detail = offer.primaryFailureMessage
            throw NativeError(message: detail)
        }
        return sendBatches.first(where: { $0.id == offer.batch.id }) ?? offer.batch
    }

    func sendStoredClipsToCircle(
        plan: CircleSharePlan,
        clips: [PasteItem],
        onPhaseChange: (@MainActor (String) -> Void)? = nil,
        onOffersStarting: (@MainActor () -> Void)? = nil
    ) async throws -> CircleShareResult {
        return try await CircleShareExecutor.execute(
            plan: plan,
            clips: clips,
            requireVisible: { [weak self] id in
                guard let self else { throw CancellationError() }
                try await self.requireVisible(id)
            },
            prepareAttachments: { [weak self] clip in
                guard let self else { throw CancellationError() }
                return try await self.prepareAttachments(clip)
            },
            textRepresentations: { [weak self] clip in
                guard let self else { throw CancellationError() }
                return try await self.textRepresentations(clip)
            },
            offerFiles: { [weak self] peerIDs, urls, note, sourceItemIDs, startHook in
                guard let self else { throw CancellationError() }
                self.preparingBatch = SendBatchState(
                    sourceItemIDs: sourceItemIDs,
                    fileNames: urls.map(\.lastPathComponent),
                    recipients: self.circle.peers.filter { peerIDs.contains($0.deviceId) }.map {
                        SendRecipientState(peerId: $0.deviceId, peerName: $0.name, platform: $0.platform, totalFiles: urls.count)
                    }
                )
                defer { self.preparingBatch = nil }
                return try await self.startFileTransferBatchOffer(
                    toPeerIds: peerIDs,
                    urls: urls,
                    note: note,
                    retainBatchPin: true,
                    recordBatchOnAllFailed: true,
                    sourceItemIDs: sourceItemIDs,
                    companionTextIDs: plan.syncItemIDs,
                    requireAll: true,
                    onOffersStarting: startHook
                )
            },
            syncClip: Self.syncStoredClip,
            syncCompanion: Self.syncCompanionTextClip,
            onPendingTextUpdate: { [weak self] batchID, peerID, transferID, remaining in
                self?.updateBatchPendingText(
                    batchID: batchID,
                    peerID: peerID,
                    transferID: transferID,
                    remainingItemIDs: remaining
                )
            },
            onPendingTextSyncingChange: { [weak self] batchID, peerID, active in
                self?.setRecipientTextSyncing(batchID: batchID, peerID: peerID, active: active)
            },
            onPhaseChange: onPhaseChange,
            onOffersStarting: onOffersStarting
        )
    }

    private func updateBatchPendingText(
        batchID: UUID,
        peerID: String,
        transferID: String,
        remainingItemIDs: [UUID]
    ) {
        guard let idx = sendBatches.firstIndex(where: { $0.id == batchID }) else { return }
        var batch = sendBatches[idx]
        guard batch.setPendingTextItemIDs(remainingItemIDs, forPeer: peerID, expectedTransferId: transferID) else {
            return
        }
        if batch != sendBatches[idx] {
            sendBatches[idx] = batch
        }
    }

    private func setRecipientTextSyncing(batchID: UUID, peerID: String, active: Bool) {
        let key = Self.retryKey(batchID: batchID, peerID: peerID)
        if active {
            syncingBatchTextRecipients.insert(key)
        } else {
            syncingBatchTextRecipients.remove(key)
        }
    }

    private static func syncStoredClip(peerID: String, itemID: UUID) async throws -> Bool {
        let data = try await MobileWorkspace.request("workspace.sync", [
            "device_id": peerID,
            "item_id": itemID.uuidString
        ])
        return data["acknowledged"] as? Bool == true
    }

    /// Runs companion text sync in an uncancelled MainActor task once a file offer is confirmed
    /// so leaving or dismissing the originating view after confirmation cannot abort delivery
    /// or drop pending text updates.
    private static func syncCompanionTextClip(peerID: String, itemID: UUID, transferID: String) async throws -> Bool {
        try await Task { @MainActor in
            let data = try await MobileWorkspace.request("workspace.sync", [
                "device_id": peerID,
                "item_id": itemID.uuidString,
                "transfer_id": transferID
            ])
            return data["acknowledged"] as? Bool == true
        }.value
    }

    private func startFileTransferBatchOffer(
        toPeerIds peerIds: [String],
        urls: [URL],
        note: String?,
        retainBatchPin: Bool,
        recordBatchOnAllFailed: Bool,
        queueClaim: SharedQueueEntry? = nil,
        sourceItemIDs: [UUID] = [],
        companionTextIDs: [UUID] = [],
        requireAll: Bool = false,
        onOffersStarting: (@MainActor () -> Void)? = nil
    ) async throws -> SendBatchOfferResult {
        try Task.checkCancellation()
        guard nativeReady else { throw NativeError(message: "Sync isn’t running yet. Try again in a moment.") }
        guard !urls.isEmpty else { throw NativeError(message: "Choose files or folders to send.") }
        var seenPeerIDs = Set<String>()
        let uniquePeerIDs = peerIds.filter { !$0.isEmpty && seenPeerIDs.insert($0).inserted }
        guard !uniquePeerIDs.isEmpty else { throw NativeError(message: "Choose at least one recipient device.") }

        let cleanNote: String? = {
            guard let note else { return nil }
            let trimmed = note.trimmingCharacters(in: .whitespacesAndNewlines)
            return trimmed.isEmpty ? nil : trimmed
        }()
        let normalizedSourceIDs = SendBatchState.normalizeSourceItemIDs(sourceItemIDs)
        let mustStageAll = requireAll || !normalizedSourceIDs.isEmpty || queueClaim != nil

        preparingTransfers += 1
        defer { preparingTransfers -= 1 }
        let worker = Task.detached(priority: .userInitiated) { () -> (offer: SendBatchOfferResult, refreshedTransfers: [NativeFileTransfer]?, pairedPeerIDs: Set<String>) in
            try Task.checkCancellation()
            let stage = try SendStageManager.shared.stage(urls: urls, requireAll: mustStageAll)
            guard !stage.stagedPaths.isEmpty else {
                throw NativeError(message: "Couldn't read the selected files. Try picking them again.")
            }
            if Task.isCancelled {
                SendStageManager.shared.bindOrDiscard(stageDir: stage.stageDir, peersByTransfer: [:])
                throw CancellationError()
            }

            let bridge = UniSyncIOSBridge.shared
            let statusJSON = bridge.status()
            if Task.isCancelled {
                SendStageManager.shared.bindOrDiscard(stageDir: stage.stageDir, peersByTransfer: [:])
                throw CancellationError()
            }
            guard let status: NativeStatus = try? Self.decode(statusJSON) else {
                SendStageManager.shared.bindOrDiscard(stageDir: stage.stageDir, peersByTransfer: [:])
                throw NativeError(message: "Couldn't check paired devices. Try again when sync is running.")
            }
            if Task.isCancelled {
                SendStageManager.shared.bindOrDiscard(stageDir: stage.stageDir, peersByTransfer: [:])
                throw CancellationError()
            }

            if let onOffersStarting {
                let cancelledBeforeOffers = await MainActor.run { () -> Bool in
                    if Task.isCancelled { return true }
                    onOffersStarting()
                    return false
                }
                if cancelledBeforeOffers || Task.isCancelled {
                    SendStageManager.shared.bindOrDiscard(stageDir: stage.stageDir, peersByTransfer: [:])
                    throw CancellationError()
                }
            }

            let pairedPeers = status.peers.filter { !$0.is_self }.map(\.peer)
            let pairedPeerIDs = Set(pairedPeers.map(\.deviceId))

            let offer = await SendBatchCoordinator.offerToRecipients(
                stage: stage,
                requestedPeerIds: uniquePeerIDs,
                peers: pairedPeers,
                note: cleanNote,
                sourceItemIDs: normalizedSourceIDs,
                stageManager: SendStageManager.shared,
                retainBatchPin: retainBatchPin,
                sendWithSources: { peerID, paths, offerNote, itemIDs in
                    guard !Task.isCancelled else { return #"{"ok":false,"error":"Native engine unavailable"}"# }
                    if let queueClaim {
                        return SharedImportQueue.offerQueuedFile(claim: queueClaim, peerId: peerID) {
                            bridge.sendFiles(toPeerId: peerID, filePaths: paths, note: offerNote, sourceItemIDs: itemIDs)
                        }
                    }
                    return bridge.sendFiles(toPeerId: peerID, filePaths: paths, note: offerNote, sourceItemIDs: itemIDs)
                }
            )

            let refreshed = await Task {
                SendStageManager.shared.refreshTransfers(
                    listTransfers: { bridge.listTransfers() },
                    fetchPairedPeerIds: { pairedPeerIDs }
                )
            }.value
            return (offer, refreshed, pairedPeerIDs)
        }
        let outcome = try await withTaskCancellationHandler {
            try await worker.value
        } onCancel: {
            worker.cancel()
        }

        let offer: SendBatchOfferResult
        if let refreshed = outcome.refreshedTransfers {
            offer = outcome.offer.reconciling(with: refreshed, pairedPeerIds: outcome.pairedPeerIDs)
        } else {
            offer = outcome.offer
        }
        let visibleBatch: SendBatchState?
        if queueClaim != nil {
            visibleBatch = offer.startedBatch
        } else if !offer.isAllFailed
                    || (recordBatchOnAllFailed && !offer.batch.retryablePeerIds.isEmpty) {
            visibleBatch = offer.batchRetainingUnsentText(companionTextIDs)
        } else {
            visibleBatch = nil
        }
        if let visibleBatch {
            sendBatches.insert(visibleBatch, at: 0)
        } else if let token = offer.batch.retainToken, let stageDir = offer.batch.stageDir {
            Task.detached(priority: .utility) {
                SendStageManager.shared.releaseRetainToken(token, for: stageDir)
            }
        }

        if let refreshed = outcome.refreshedTransfers {
            applyTransfers(refreshed, pairedPeerIDs: outcome.pairedPeerIDs)
        }

        if offer.startedCount > 0 && offer.failedPeerIds.isEmpty && offer.unconfirmedCount == 0 {
            hapticSuccessCount += 1
            let toastText = offer.feedbackMessage.isEmpty ? "File transfer started" : offer.feedbackMessage
            showToast(toastText, symbol: "paperplane.fill", kind: .success)
        } else if visibleBatch != nil || queueClaim != nil {
            hapticWarningCount += 1
            let toastText = offer.feedbackMessage.isEmpty ? "Some transfers could not start" : offer.feedbackMessage
            showToast(toastText, symbol: "exclamationmark.triangle.fill", kind: .warning)
        }

        refresh()
        return offer
    }

    func queueFileTransferOffline(
        toPeers peers: [CirclePeer],
        urls: [URL],
        note: String? = nil
    ) async throws {
        guard UniSyncSharedContainer.isAvailable else {
            throw NativeError(message: "Offline file queue is unavailable right now.")
        }
        guard !urls.isEmpty else {
            throw NativeError(message: "Choose files or folders to queue.")
        }
        var seen = Set<String>()
        let recipients = peers.compactMap { peer -> SharedTransferRecipient? in
            guard !peer.deviceId.isEmpty, seen.insert(peer.deviceId).inserted else { return nil }
            return SharedTransferRecipient(deviceId: peer.deviceId, name: peer.name)
        }
        guard !recipients.isEmpty else {
            throw NativeError(message: "Choose at least one recipient device.")
        }

        let cleanNote: String? = {
            guard let note else { return nil }
            let trimmed = note.trimmingCharacters(in: .whitespacesAndNewlines)
            return trimmed.isEmpty ? nil : trimmed
        }()

        let entry = try await Task.detached(priority: .userInitiated) {
            try SharedImportQueue.enqueueDirectTransfer(
                urls: urls,
                recipients: recipients,
                note: cleanNote
            )
        }.value

        // The engine may have come online while the file provider was copying.
        drainSharedQueue()
        hapticSuccessCount += 1
        let targetSummary = entry.recipientSummaryLabel
            ?? (recipients.count == 1 ? recipients[0].name : "\(recipients.count) devices")
        showToast("Queued for \(targetSummary)", symbol: "clock.badge.checkmark", kind: .success)
    }

    func retryBatchRecipient(batchID: UUID, peerID: String) async {
        await retryBatchRecipients(batchID: batchID, peerIDs: [peerID])
    }

    func retryFailedRecipients(in batchID: UUID) async {
        guard let batch = sendBatches.first(where: { $0.id == batchID }) else { return }
        await retryBatchRecipients(batchID: batchID, peerIDs: batch.retryableAnyPeerIds)
    }

    private func retryBatchRecipients(batchID: UUID, peerIDs requestedPeerIDs: [String]) async {
        guard nativeReady else {
            hapticWarningCount += 1
            showToast("Wait for UniSync to reconnect before retrying.", symbol: "exclamationmark.triangle.fill", kind: .warning)
            return
        }
        guard let batch = sendBatches.first(where: { $0.id == batchID }) else { return }
        let unlockedPeerIDs = requestedPeerIDs.filter { peerID in
            let key = Self.retryKey(batchID: batchID, peerID: peerID)
            return !retryingBatchRecipients.contains(key) && !syncingBatchTextRecipients.contains(key)
        }
        let partition = batch.partitionRetryPeerIds(unlockedPeerIDs)
        let fileRetryPeerIDs = partition.filePeerIds
        let textOnlyPeerIDs = partition.textOnlyPeerIds
        let targetPeerIDs = fileRetryPeerIDs + textOnlyPeerIDs
        guard !targetPeerIDs.isEmpty else { return }

        let keys = targetPeerIDs.map { Self.retryKey(batchID: batchID, peerID: $0) }
        for key in keys { retryingBatchRecipients.insert(key) }
        defer {
            for key in keys { retryingBatchRecipients.remove(key) }
        }

        typealias RetryOutcome = (updated: SendBatchState, refreshed: [NativeFileTransfer]?, pairedPeerIDs: Set<String>?)
        let outcome = await Task.detached(priority: .userInitiated) { () -> RetryOutcome in
            let bridge = UniSyncIOSBridge.shared
            let statusJSON = bridge.status()
            guard let status: NativeStatus = try? Self.decode(statusJSON) else {
                return (batch, nil, nil)
            }
            let peers = status.peers.filter { !$0.is_self }.map(\.peer)
            let pairedIDs = Set(peers.map(\.deviceId))

            // Require a fresh transfer snapshot before re-offering files or retrying companion text
            // so a revoked device or newly failed/declined transfer never receives stale retries.
            guard let latest: [NativeFileTransfer] = try? Self.decode(bridge.listTransfers()) else {
                return (batch, nil, nil)
            }
            var verified = batch
            verified.reconcile(with: latest, pairedPeerIds: pairedIDs)

            guard !fileRetryPeerIDs.isEmpty else {
                return (verified, latest, pairedIDs)
            }

            let eligible = fileRetryPeerIDs.filter { peerID in
                guard let previous = batch.recipients.first(where: { $0.peerId == peerID })?.transferId else {
                    return true
                }
                return latest.contains {
                    $0.transfer_id == previous && $0.direction == "outgoing" && $0.peer_device_id == peerID
                }
            }
            let updated = await SendBatchCoordinator.retryRecipients(
                batch: verified,
                peerIds: eligible,
                peers: peers,
                stageManager: SendStageManager.shared,
                sendWithSources: { peerID, paths, offerNote, itemIDs in
                    bridge.sendFiles(toPeerId: peerID, filePaths: paths, note: offerNote, sourceItemIDs: itemIDs)
                }
            )

            let refreshed = SendStageManager.shared.refreshTransfers(
                listTransfers: { bridge.listTransfers() },
                fetchPairedPeerIds: { pairedIDs }
            )
            return (updated, refreshed, pairedIDs)
        }.value

        guard let pairedPeerIDs = outcome.pairedPeerIDs else {
            showToast("Couldn’t verify transfer status. Try again when connected.", symbol: "exclamationmark.triangle.fill", kind: .warning)
            return
        }
        var startedCount = 0
        var unconfirmedCount = 0
        var pendingText: [(peer: String, transfer: String, items: [UUID])] = []
        let fileRetrySet = Set(fileRetryPeerIDs)
        var previousTransferByPeer: [String: String?] = [:]
        for peerID in fileRetryPeerIDs {
            previousTransferByPeer[peerID] = batch.recipients.first(where: { $0.peerId == peerID })?.transferId
        }

        if let idx = sendBatches.firstIndex(where: { $0.id == batchID }) {
            var current = sendBatches[idx]
            for peerID in fileRetryPeerIDs {
                if let updatedRecipient = outcome.updated.recipients.first(where: { $0.peerId == peerID }),
                   let recipientIndex = current.recipients.firstIndex(where: { $0.peerId == peerID }) {
                    current.recipients[recipientIndex] = updatedRecipient
                }
            }
            if !fileRetryPeerIDs.isEmpty {
                if outcome.updated.stageDir == nil {
                    current.stageDir = nil
                }
                if outcome.updated.retainToken == nil {
                    current.retainToken = nil
                }
            }
            for peerID in textOnlyPeerIDs where !fileRetrySet.contains(peerID) {
                if let updatedRecipient = outcome.updated.recipients.first(where: { $0.peerId == peerID }),
                   let recipientIndex = current.recipients.firstIndex(where: { $0.peerId == peerID }) {
                    current.recipients[recipientIndex] = updatedRecipient
                }
            }
            sendBatches[idx] = current
        }

        // Reconcile against the freshest transfer snapshot BEFORE deciding which recipients
        // are safely confirmed for companion text delivery.
        if let refreshed = outcome.refreshed {
            applyTransfers(refreshed, pairedPeerIDs: pairedPeerIDs)
        }

        if let reconciledBatch = sendBatches.first(where: { $0.id == batchID }) {
            for peerID in fileRetryPeerIDs {
                guard let reconciledRecipient = reconciledBatch.recipients.first(where: { $0.peerId == peerID }) else {
                    continue
                }
                let previousID = previousTransferByPeer[peerID] ?? nil
                if reconciledRecipient.transferId != previousID && reconciledRecipient.hasConfirmedFileOffer {
                    startedCount += 1
                    if reconciledRecipient.canRetryPendingText, let transferID = reconciledRecipient.transferId {
                        pendingText.append((peerID, transferID, reconciledRecipient.normalizedPendingTextItemIDs))
                    }
                    interruptedTransfers.removeAll { $0.batchID == batchID && $0.peerDeviceId == peerID }
                } else if reconciledRecipient.transferId == previousID && reconciledRecipient.canRetryPendingText,
                          let transferID = reconciledRecipient.transferId {
                    pendingText.append((peerID, transferID, reconciledRecipient.normalizedPendingTextItemIDs))
                } else if reconciledRecipient.phase.isUnconfirmed {
                    unconfirmedCount += 1
                }
            }
            for peerID in textOnlyPeerIDs where !fileRetrySet.contains(peerID) {
                guard let reconciledRecipient = reconciledBatch.recipients.first(where: { $0.peerId == peerID }),
                      reconciledRecipient.canRetryPendingText,
                      let transferID = reconciledRecipient.transferId else {
                    continue
                }
                pendingText.append((peerID, transferID, reconciledRecipient.normalizedPendingTextItemIDs))
            }
        }

        var attemptedTextCount = 0
        var missingTextCount = 0
        for (peer, transfer, items) in pendingText {
            attemptedTextCount += items.count
            let remaining = await CircleShareExecutor.sendPendingText(
                peerID: peer,
                itemIDs: items,
                syncClip: { peerID, itemID in
                    try await Self.syncCompanionTextClip(peerID: peerID, itemID: itemID, transferID: transfer)
                },
                onProgress: { [weak self] currentRemaining in
                    self?.updateBatchPendingText(
                        batchID: batchID,
                        peerID: peer,
                        transferID: transfer,
                        remainingItemIDs: currentRemaining
                    )
                }
            )
            missingTextCount += remaining.count
            updateBatchPendingText(
                batchID: batchID,
                peerID: peer,
                transferID: transfer,
                remainingItemIDs: remaining
            )
        }

        if fileRetryPeerIDs.isEmpty {
            let confirmedTextCount = attemptedTextCount - missingTextCount
            if attemptedTextCount == 0 {
                hapticWarningCount += 1
                showToast("Check transfer status before retrying text.", symbol: "exclamationmark.triangle.fill", kind: .warning)
            } else if missingTextCount == 0 {
                hapticSuccessCount += 1
                let label = confirmedTextCount == 1 ? "Synced missing text" : "Synced \(confirmedTextCount) text clips"
                showToast(label, symbol: "checkmark.circle.fill", kind: .success)
            } else {
                hapticWarningCount += 1
                showToast(
                    "Confirmed \(confirmedTextCount) of \(attemptedTextCount) text clips. \(missingTextCount) still waiting.",
                    symbol: "exclamationmark.triangle.fill",
                    kind: .warning
                )
            }
        } else if missingTextCount > 0 {
            hapticWarningCount += 1
            showToast(
                "Retried \(startedCount) of \(fileRetryPeerIDs.count) devices. \(missingTextCount) text deliveries unconfirmed.",
                symbol: "exclamationmark.triangle.fill",
                kind: .warning
            )
        } else if startedCount == fileRetryPeerIDs.count {
            hapticSuccessCount += 1
            if fileRetryPeerIDs.count == 1 && textOnlyPeerIDs.isEmpty,
               let name = batch.recipients.first(where: { $0.peerId == fileRetryPeerIDs[0] })?.peerName {
                showToast("Retrying transfer to \(name)", symbol: "arrow.clockwise", kind: .success)
            } else {
                showToast("Retrying \(startedCount) \(startedCount == 1 ? "device" : "devices")", symbol: "arrow.clockwise", kind: .success)
            }
        } else if startedCount > 0 {
            hapticWarningCount += 1
            showToast("Retried \(startedCount) of \(fileRetryPeerIDs.count) devices", symbol: "exclamationmark.triangle.fill", kind: .warning)
        } else if attemptedTextCount > 0 {
            hapticWarningCount += 1
            let count = fileRetryPeerIDs.count
            showToast(
                "Synced missing text. Couldn’t retry \(count) \(count == 1 ? "device" : "devices").",
                symbol: "exclamationmark.triangle.fill",
                kind: .warning
            )
        } else if unconfirmedCount > 0 {
            hapticWarningCount += 1
            showToast("Check active transfers before retrying", symbol: "exclamationmark.triangle.fill", kind: .warning)
        } else {
            hapticWarningCount += 1
            let latestBatch = sendBatches.first(where: { $0.id == batchID }) ?? outcome.updated
            let failureDetail = fileRetryPeerIDs.compactMap { peerID -> String? in
                guard let recipient = latestBatch.recipients.first(where: { $0.peerId == peerID }) else { return nil }
                switch recipient.phase {
                case .failed(let reason):
                    let trimmed = reason.trimmingCharacters(in: .whitespacesAndNewlines)
                    return trimmed.isEmpty ? nil : trimmed
                case .declined(let reason):
                    let trimmed = reason?.trimmingCharacters(in: .whitespacesAndNewlines)
                    return (trimmed?.isEmpty == false) ? trimmed : "Transfer declined."
                case .cancelled(let reason):
                    let trimmed = reason?.trimmingCharacters(in: .whitespacesAndNewlines)
                    return (trimmed?.isEmpty == false) ? trimmed : "Transfer cancelled."
                default:
                    return nil
                }
            }.first
            showToast(
                failureDetail ?? "Retry could not start. Check device connection.",
                symbol: "exclamationmark.triangle.fill",
                kind: .warning
            )
        }

        refresh()
    }

    func cancelBatch(_ batchID: UUID) {
        guard nativeReady, let batch = sendBatches.first(where: { $0.id == batchID }) else { return }
        let transferIDs = batch.cancellableTransferIds
        guard !transferIDs.isEmpty else { return }
        Task { [weak self] in
            let failures = await NativeCalls.run {
                transferIDs.filter { id in
                    let reply = UniSyncIOSBridge.shared.cancelTransfer(id: id, reason: "Cancelled")
                    return (try? Self.decode(reply) as NativeAcknowledgement) == nil
                }.count
            }
            if failures > 0 {
                self?.message = "\(failures) of \(transferIDs.count) transfers couldn't be cancelled. They may have finished already."
            }
            self?.refresh()
        }
    }

    func dismissBatch(_ batchID: UUID) {
        guard let idx = sendBatches.firstIndex(where: { $0.id == batchID }) else { return }
        pendingTextRecovery.dismiss(batchID)
        let batch = sendBatches.remove(at: idx)
        if let token = batch.retainToken, let stageDir = batch.stageDir {
            let nativeAvailable = nativeReady
            Task.detached(priority: .utility) {
                SendStageManager.shared.releaseRetainToken(token, for: stageDir)
                if nativeAvailable {
                    let bridge = UniSyncIOSBridge.shared
                    let pairedIDs = Self.fetchPairedPeerIDs(fromStatusJSON: bridge.status())
                    _ = SendStageManager.shared.refreshTransfers(
                        listTransfers: { bridge.listTransfers() },
                        fetchPairedPeerIds: { pairedIDs }
                    )
                }
            }
        }
    }

    private func applyTransfers(_ list: [NativeFileTransfer], pairedPeerIDs: Set<String>? = nil) {
        if list != transfers { transfers = list }
        let resolvedIDs = Set(
            list.filter { $0.isActive || $0.status == "completed" || $0.status == "cancelled" }
                .map(\.id)
        )
        if interruptedTransfers.contains(where: { resolvedIDs.contains($0.id) }) {
            interruptedTransfers.removeAll { resolvedIDs.contains($0.id) }
        }

        var tokensToRelease: [(UUID, URL)] = []
        var batches = sendBatches
        pendingTextRecovery.restore(into: &batches, transfers: list, paired: pairedPeerIDs)
        for idx in batches.indices {
            batches[idx].reconcile(with: list, pairedPeerIds: pairedPeerIDs)
            if batches[idx].isAllCompleted,
               let token = batches[idx].retainToken,
               let stageDir = batches[idx].stageDir {
                batches[idx].retainToken = nil
                tokensToRelease.append((token, stageDir))
            }
        }
        if batches != sendBatches {
            sendBatches = batches
        } else {
            savePendingTextIfNeeded()
        }

        if !tokensToRelease.isEmpty {
            let nativeAvailable = nativeReady
            Task.detached(priority: .utility) { [tokensToRelease] in
                for (token, stageDir) in tokensToRelease {
                    SendStageManager.shared.releaseRetainToken(token, for: stageDir)
                }
                if nativeAvailable {
                    let bridge = UniSyncIOSBridge.shared
                    let pairedIDs = Self.fetchPairedPeerIDs(fromStatusJSON: bridge.status())
                    _ = SendStageManager.shared.refreshTransfers(
                        listTransfers: { bridge.listTransfers() },
                        fetchPairedPeerIds: { pairedIDs }
                    )
                }
            }
        }
    }

    func acceptTransfer(_ id: String) {
        answerTransfer(failure: "Couldn't accept this transfer") { UniSyncIOSBridge.shared.acceptTransfer(id: id) }
    }

    func declineTransfer(_ id: String) {
        answerTransfer(failure: "Couldn't decline this transfer") {
            UniSyncIOSBridge.shared.declineTransfer(id: id, reason: "Declined")
        }
    }

    func cancelTransfer(_ id: String) {
        answerTransfer(failure: "Couldn't cancel this transfer") {
            UniSyncIOSBridge.shared.cancelTransfer(id: id, reason: "Cancelled")
        }
    }

    private func answerTransfer(failure: String, _ call: @escaping @Sendable () -> String) {
        guard nativeReady else {
            message = "\(failure). UniSync isn't ready yet."
            return
        }
        Task { [weak self] in
            do {
                let _: NativeAcknowledgement = try await NativeCalls.run { try Self.decode(call()) }
            } catch {
                self?.message = "\(failure). \(error.localizedDescription)"
            }
            self?.refresh()
        }
    }

    func setAutoAcceptTransfers(_ enabled: Bool) {
        guard nativeReady else { return }
        guard !updatingAutoAcceptTransfers else { return }
        updatingAutoAcceptTransfers = true
        Task { [weak self] in
            let response = await NativeCalls.run { UniSyncIOSBridge.shared.setAutoAcceptPreference(enabled) }
            guard let self else { return }
            updatingAutoAcceptTransfers = false
            guard let result: NativeUpdatedResult = try? Self.decode(response), result.updated else {
                showToast("Couldn’t update transfer settings", kind: .warning)
                return
            }
            autoAcceptTransfers = enabled
        }
    }

    // MARK: - Updates

    func checkForUpdates(automatic: Bool = false) {
        guard nativeReady, !checkingUpdates,
              ProcessInfo.processInfo.environment["UNISYNC_LOOPBACK_ONLY"] != "1" else { return }
        if automatic && Date().timeIntervalSince(lastUpdateCheck) < 86_400 { return }
        lastUpdateCheck = Date()
        checkingUpdates = true
        Task { [weak self] in
            let response = await NativeCalls.run { UniSyncIOSBridge.shared.checkForUpdates() }
            guard let self else { return }
            self.checkingUpdates = false
            do {
                let info: NativeUpdateCheck = try Self.decode(response)
                self.updateInfo = info
                guard !automatic else { return }
                if info.update_available {
                    self.showToast("Update available: v\(info.latest_version)", symbol: "arrow.down.circle.fill", kind: .info)
                } else {
                    self.showToast("Up to date (v\(info.current_version))", symbol: "checkmark.circle.fill", kind: .success)
                }
            } catch {
                guard !automatic else { return }
                self.message = "Update check: \(error.localizedDescription)"
            }
        }
    }

    func openUpdateRelease(_ urlString: String) {
        #if canImport(UIKit)
        guard let url = URL(string: urlString),
              url.scheme == "https" || url.scheme == "itms-beta" else { return }
        UIApplication.shared.open(url, options: [:], completionHandler: nil)
        #endif
    }
}

private struct NativeError: LocalizedError, Sendable { let message: String; var errorDescription: String? { message } }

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
            let url = try await loadFileURL(provider)
            let staged = try await Task.detached { try ClipboardFiles.stage(url, in: directory) }.value
            return .file(staged, formats: formats)
        }
        if let advertised = types.first(where: { $0.conforms(to: .image) }) {
            let bytes: Data
            if let loaded = await data(provider, as: advertised.identifier), !loaded.isEmpty {
                bytes = loaded
            } else if let image = await loadUIImage(provider), let png = image.pngData(), !png.isEmpty {
                bytes = png
            } else {
                throw ClipboardReadError.unreadable
            }
            guard !bytes.isEmpty,
                  let mime = (imageType(bytes) ?? advertised).preferredMIMEType else {
                throw ClipboardReadError.unsupported
            }
            let thumbnail = await Task.detached { imageThumbnail(bytes) }.value
            return .image(bytes, NativeImageInput(mime_type: mime, thumbnail: thumbnail, formats: formats))
        }
        // A link that can’t be read still has text behind it, so fall through instead of failing.
        if provider.hasItemConformingToTypeIdentifier(UTType.url.identifier),
           let url = await ClipboardTextLoader.url(from: provider) {
            if url.isFileURL {
                let staged = try await Task.detached { try ClipboardFiles.stage(url, in: directory) }.value
                return .file(staged, formats: formats)
            }
            return .text(NativeTextInput(text: url.absoluteString, html: nil, rtf: nil, formats: formats))
        }
        let hasText = provider.canLoadObject(ofClass: NSString.self)
            || provider.hasItemConformingToTypeIdentifier(UTType.utf8PlainText.identifier)
            || provider.hasItemConformingToTypeIdentifier(UTType.plainText.identifier)
        if let fileType = types.first(where: {
            $0.conforms(to: .directory)
                || ($0.conforms(to: .data) && !$0.conforms(to: .text) && (!hasText || provider.suggestedName != nil))
                || (provider.suggestedName != nil && $0 != .plainText && $0 != .utf8PlainText
                    && $0 != .html && $0 != .rtf && $0.preferredFilenameExtension != nil)
        }) {
            return .file(try await loadFile(provider, as: fileType, into: directory), formats: formats)
        }
        let htmlData = provider.hasItemConformingToTypeIdentifier(UTType.html.identifier)
            ? await data(provider, as: UTType.html.identifier, within: ClipboardTextLoader.timeLimit) : nil
        let rtf = provider.hasItemConformingToTypeIdentifier(UTType.rtf.identifier)
            ? await data(provider, as: UTType.rtf.identifier, within: ClipboardTextLoader.timeLimit) : nil
        let html = htmlData.flatMap { String(data: $0, encoding: .utf8) }
        var resolvedText = await ClipboardTextLoader.text(from: provider)
        if resolvedText == nil, let rtf {
            resolvedText = plainTextFromRTF(rtf)
        }
        if resolvedText == nil, let html {
            resolvedText = html.replacingOccurrences(of: "<[^>]+>", with: "", options: .regularExpression)
        }
        let text = resolvedText ?? ""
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

    static func dataProvider(_ bytes: Data, type: UTType) -> NSItemProvider {
        let provider = NSItemProvider()
        for (identifier, data) in [(type.identifier, bytes), (origin, Data([1]))] {
            provider.registerDataRepresentation(forTypeIdentifier: identifier, visibility: .all) { completion in
                completion(data, nil)
                return nil
            }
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

    /// Photos and files can come from another device, so they get longer than text. The wait still ends.
    private static let attachmentTimeLimit = Duration.seconds(120)

    private static func data(
        _ provider: NSItemProvider, as identifier: String, within limit: Duration = attachmentTimeLimit
    ) async -> Data? {
        await ProviderReply.wait(until: .now + limit) { reply in
            provider.loadDataRepresentation(forTypeIdentifier: identifier) { bytes, _ in reply.send(bytes) }
        }
    }

    private static func loadFileURL(_ provider: NSItemProvider) async throws -> URL {
        if let bytes = await data(provider, as: UTType.fileURL.identifier, within: ClipboardTextLoader.timeLimit),
           let url = URL(dataRepresentation: bytes, relativeTo: nil), url.isFileURL { return url }
        guard let url = await ClipboardTextLoader.url(from: provider), url.isFileURL else { throw ClipboardReadError.unreadable }
        return url
    }

    private static func loadUIImage(_ provider: NSItemProvider) async -> UIImage? {
        await ProviderReply.wait(until: .now + attachmentTimeLimit) { reply in
            provider.loadObject(ofClass: UIImage.self) { object, _ in reply.send(object as? UIImage) }
        }
    }

    private static func loadFile(_ provider: NSItemProvider, as type: UTType, into directory: URL) async throws -> URL {
        let name = provider.suggestedName
        let ext = type.preferredFilenameExtension
        let staged: Result<URL, any Error>? = await ProviderReply.wait(until: .now + attachmentTimeLimit) { reply in
            provider.loadFileRepresentation(forTypeIdentifier: type.identifier) { url, _ in
                // The temporary provider URL expires when this callback returns.
                guard let url, reply.isWanted else { return reply.send(nil) }
                reply.send(Result { try ClipboardFiles.stage(url, in: directory, suggestedName: name, fileExtension: ext) })
            }
        }
        guard let staged else { throw ClipboardReadError.unreadable }
        return try staged.get()
    }
}
#endif
