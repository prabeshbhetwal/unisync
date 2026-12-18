import CoreFoundation
import Foundation
import SwiftUI

// MARK: - Models (PRO-81 Contract)

struct StoragePolicySnapshot: Equatable, Sendable {
    let mediaTTLDays: Int
    let maxStorageMB: Int
    let minMediaTTLDays: Int
    let maxMediaTTLDays: Int
    let minStorageMB: Int
    let maxStorageMBLimit: Int
    let defaultMediaTTLDays: Int
    let defaultStorageMB: Int
    let persisted: Bool
    let updatedAtMs: UInt64

    static let fallbackBounds = StoragePolicySnapshot(
        mediaTTLDays: 7,
        maxStorageMB: 2048,
        minMediaTTLDays: 1,
        maxMediaTTLDays: 365,
        minStorageMB: 128,
        maxStorageMBLimit: 102_400,
        defaultMediaTTLDays: 7,
        defaultStorageMB: 2048,
        persisted: false,
        updatedAtMs: 0
    )

    static func parse(from dict: [String: Any]) -> StoragePolicySnapshot {
        let minTTL = max(1, ControlsJSON.int(dict, "min_media_ttl_days", default: 1))
        let maxTTL = max(minTTL, ControlsJSON.int(dict, "max_media_ttl_days", default: 365))
        let defaultTTL = ControlsJSON.int(dict, "default_media_ttl_days", default: 7)
        let minMB = max(1, ControlsJSON.int(dict, "min_storage_mb", default: 128))
        let maxMB = max(minMB, ControlsJSON.int(dict, "max_storage_mb_limit", default: 102_400))
        let defaultMB = ControlsJSON.int(dict, "default_storage_mb", default: 2048)

        return StoragePolicySnapshot(
            mediaTTLDays: ControlsJSON.int(dict, "media_ttl_days", default: defaultTTL),
            maxStorageMB: ControlsJSON.int(dict, "max_storage_mb", default: defaultMB),
            minMediaTTLDays: minTTL,
            maxMediaTTLDays: maxTTL,
            minStorageMB: minMB,
            maxStorageMBLimit: maxMB,
            defaultMediaTTLDays: defaultTTL,
            defaultStorageMB: defaultMB,
            persisted: ControlsJSON.bool(dict, "persisted", default: false),
            updatedAtMs: ControlsJSON.uint64(dict, "updated_at_ms", default: 0)
        )
    }
}

struct StorageUsageSnapshot: Equatable, Sendable {
    let dataDirKnown: Bool
    let totalBytes: UInt64
    let databaseBytes: UInt64
    let blobsBytes: UInt64
    let blobFileCount: UInt64
    let clipboardCacheBytes: UInt64
    let receivedTransfersBytes: UInt64
    let maxStorageBytes: UInt64
    let usagePercent: Double
    let totalItems: UInt64
    let pinnedItems: UInt64
    let unpinnedItems: UInt64
    let activeOtps: UInt64

    var usageFraction: Double {
        let normalized = usagePercent / 100.0
        guard normalized.isFinite else { return 0 }
        return min(max(normalized, 0), 1)
    }

    static func parse(from dict: [String: Any]) -> StorageUsageSnapshot {
        StorageUsageSnapshot(
            dataDirKnown: ControlsJSON.bool(dict, "data_dir_known", default: false),
            totalBytes: ControlsJSON.uint64(dict, "total_bytes", default: 0),
            databaseBytes: ControlsJSON.uint64(dict, "database_bytes", default: 0),
            blobsBytes: ControlsJSON.uint64(dict, "blobs_bytes", default: 0),
            blobFileCount: ControlsJSON.uint64(dict, "blob_file_count", default: 0),
            clipboardCacheBytes: ControlsJSON.uint64(dict, "clipboard_cache_bytes", default: 0),
            receivedTransfersBytes: ControlsJSON.uint64(dict, "received_transfers_bytes", default: 0),
            maxStorageBytes: ControlsJSON.uint64(dict, "max_storage_bytes", default: 2_147_483_648),
            usagePercent: ControlsJSON.double(dict, "usage_percent", default: 0),
            totalItems: ControlsJSON.uint64(dict, "total_items", default: 0),
            pinnedItems: ControlsJSON.uint64(dict, "pinned_items", default: 0),
            unpinnedItems: ControlsJSON.uint64(dict, "unpinned_items", default: 0),
            activeOtps: ControlsJSON.uint64(dict, "active_otps", default: 0)
        )
    }
}

struct TransferControlsSnapshot: Equatable, Sendable {
    let activeCount: UInt64
    let finishedCount: UInt64
    let completedCount: UInt64
    let declinedCount: UInt64
    let cancelledCount: UInt64
    let failedCount: UInt64
    let totalCount: UInt64

    static func parse(from dict: [String: Any]) -> TransferControlsSnapshot {
        TransferControlsSnapshot(
            activeCount: ControlsJSON.uint64(dict, "active_count", default: 0),
            finishedCount: ControlsJSON.uint64(dict, "finished_count", default: 0),
            completedCount: ControlsJSON.uint64(dict, "completed_count", default: 0),
            declinedCount: ControlsJSON.uint64(dict, "declined_count", default: 0),
            cancelledCount: ControlsJSON.uint64(dict, "cancelled_count", default: 0),
            failedCount: ControlsJSON.uint64(dict, "failed_count", default: 0),
            totalCount: ControlsJSON.uint64(dict, "total_count", default: 0)
        )
    }
}

struct PairingLockoutSnapshot: Equatable, Sendable {
    let resetSupported: Bool
    let statusReadable: Bool
    let maxFailedAttempts: Int

    static func parse(from dict: [String: Any]) -> PairingLockoutSnapshot {
        PairingLockoutSnapshot(
            resetSupported: ControlsJSON.bool(dict, "reset_supported", default: true),
            statusReadable: ControlsJSON.bool(dict, "status_readable", default: false),
            maxFailedAttempts: max(1, ControlsJSON.int(dict, "max_failed_attempts", default: 10))
        )
    }
}

struct StorageControlsSnapshot: Equatable, Sendable {
    let policy: StoragePolicySnapshot
    let storage: StorageUsageSnapshot
    let transfers: TransferControlsSnapshot
    let pairingLockout: PairingLockoutSnapshot

    static func parse(from dict: [String: Any]) throws -> StorageControlsSnapshot {
        guard let policyObj = ControlsJSON.object(dict, "policy"),
              let storageObj = ControlsJSON.object(dict, "storage"),
              let transfersObj = ControlsJSON.object(dict, "transfers"),
              let lockoutObj = ControlsJSON.object(dict, "pairing_lockout") else {
            throw StorageControlsParseError.invalidPayload("Unexpected storage controls status response.")
        }
        return StorageControlsSnapshot(
            policy: StoragePolicySnapshot.parse(from: policyObj),
            storage: StorageUsageSnapshot.parse(from: storageObj),
            transfers: TransferControlsSnapshot.parse(from: transfersObj),
            pairingLockout: PairingLockoutSnapshot.parse(from: lockoutObj)
        )
    }
}

struct PolicySaveResult: Equatable, Sendable {
    let saved: Bool
    let persisted: Bool
    let policy: StoragePolicySnapshot?
    let status: StorageControlsSnapshot?

    static func parse(from dict: [String: Any]) -> PolicySaveResult {
        let policy = ControlsJSON.object(dict, "policy").map { StoragePolicySnapshot.parse(from: $0) }
        let status = ControlsJSON.object(dict, "status").flatMap { try? StorageControlsSnapshot.parse(from: $0) }
        return PolicySaveResult(
            saved: ControlsJSON.bool(dict, "saved", default: false),
            persisted: ControlsJSON.bool(dict, "persisted", default: policy?.persisted ?? false),
            policy: policy,
            status: status
        )
    }
}

struct GcRunResult: Equatable, Sendable {
    let removedBlobs: UInt64
    let expiredItemsPurged: UInt64
    let walCheckpointed: Bool
    let beforeBytes: UInt64
    let afterBytes: UInt64
    let reclaimedBytes: UInt64
    let status: StorageControlsSnapshot?

    static func parse(from dict: [String: Any]) -> GcRunResult {
        let status = ControlsJSON.object(dict, "status").flatMap { try? StorageControlsSnapshot.parse(from: $0) }
        return GcRunResult(
            removedBlobs: ControlsJSON.uint64(dict, "removed_blobs", default: 0),
            expiredItemsPurged: ControlsJSON.uint64(dict, "expired_items_purged", default: 0),
            walCheckpointed: ControlsJSON.bool(dict, "wal_checkpointed", default: false),
            beforeBytes: ControlsJSON.uint64(dict, "before_bytes", default: 0),
            afterBytes: ControlsJSON.uint64(dict, "after_bytes", default: 0),
            reclaimedBytes: ControlsJSON.uint64(dict, "reclaimed_bytes", default: 0),
            status: status
        )
    }
}

struct ClearUnpinnedResult: Equatable, Sendable {
    let clearedCount: UInt64
    let preservedPinnedCount: UInt64
    let deletedIDs: [String]
    let localOnly: Bool
    let undoWindowSeconds: Int
    let status: StorageControlsSnapshot?

    static func parse(from dict: [String: Any]) -> ClearUnpinnedResult {
        let status = ControlsJSON.object(dict, "status").flatMap { try? StorageControlsSnapshot.parse(from: $0) }
        return ClearUnpinnedResult(
            clearedCount: ControlsJSON.uint64(dict, "cleared_count", default: 0),
            preservedPinnedCount: ControlsJSON.uint64(dict, "preserved_pinned_count", default: 0),
            deletedIDs: ControlsJSON.stringArray(dict, "deleted_ids"),
            localOnly: ControlsJSON.bool(dict, "local_only", default: false),
            undoWindowSeconds: max(0, ControlsJSON.int(dict, "undo_window_seconds", default: 120)),
            status: status
        )
    }
}

struct RestoreItemsResult: Equatable, Sendable {
    let restoredCount: UInt64
    let notRestoredCount: UInt64
    let status: StorageControlsSnapshot?

    static func parse(from dict: [String: Any]) -> RestoreItemsResult {
        let status = ControlsJSON.object(dict, "status").flatMap { try? StorageControlsSnapshot.parse(from: $0) }
        return RestoreItemsResult(
            restoredCount: ControlsJSON.uint64(dict, "restored_count", default: 0),
            notRestoredCount: ControlsJSON.uint64(dict, "not_restored_count", default: 0),
            status: status
        )
    }
}

struct ClearFinishedTransfersResult: Equatable, Sendable {
    let clearedCount: UInt64
    let remainingActiveCount: UInt64
    let status: StorageControlsSnapshot?

    static func parse(from dict: [String: Any]) -> ClearFinishedTransfersResult {
        let status = ControlsJSON.object(dict, "status").flatMap { try? StorageControlsSnapshot.parse(from: $0) }
        return ClearFinishedTransfersResult(
            clearedCount: ControlsJSON.uint64(dict, "cleared_count", default: 0),
            remainingActiveCount: ControlsJSON.uint64(dict, "remaining_active_count", default: 0),
            status: status
        )
    }
}

struct ResetPairingLockoutResult: Equatable, Sendable {
    let reset: Bool
    let status: StorageControlsSnapshot?

    static func parse(from dict: [String: Any]) -> ResetPairingLockoutResult {
        let status = ControlsJSON.object(dict, "status").flatMap { try? StorageControlsSnapshot.parse(from: $0) }
        return ResetPairingLockoutResult(
            reset: ControlsJSON.bool(dict, "reset", default: false),
            status: status
        )
    }
}

private struct PendingUnpinnedUndo: Identifiable, Equatable, Sendable {
    let id: UUID
    let clearedCount: UInt64
    let preservedPinnedCount: UInt64
    let deletedIDs: [String]
    let expiresAt: Date
}

private struct StorageLimitPreset: Identifiable, Equatable, Sendable {
    let megabytes: Int
    let label: String
    var id: Int { megabytes }
}

private enum StorageControlsParseError: LocalizedError, Equatable, Sendable {
    case invalidPayload(String)

    var errorDescription: String? {
        switch self {
        case .invalidPayload(let message):
            return message
        }
    }
}

// MARK: - Safe Foundation JSON Extraction

private enum ControlsJSON {
    private static func isCFBoolean(_ number: NSNumber) -> Bool {
        CFGetTypeID(number) == CFBooleanGetTypeID()
    }

    static func bool(_ dict: [String: Any], _ key: String, default fallback: Bool = false) -> Bool {
        guard let raw = dict[key] else { return fallback }
        if type(of: raw) == Bool.self, let value = raw as? Bool {
            return value
        }
        if let number = raw as? NSNumber {
            return isCFBoolean(number) ? number.boolValue : fallback
        }
        return fallback
    }

    static func int(_ dict: [String: Any], _ key: String, default fallback: Int = 0) -> Int {
        guard let raw = dict[key], type(of: raw) != Bool.self else { return fallback }
        if let number = raw as? NSNumber {
            guard !isCFBoolean(number) else { return fallback }
            let doubleVal = number.doubleValue
            guard doubleVal.isFinite else { return fallback }
            if doubleVal >= Double(Int.max) { return Int.max }
            if doubleVal <= Double(Int.min) { return Int.min }
            return Int(clamping: number.int64Value)
        }
        switch raw {
        case let value as Int:
            return value
        case let value as Int64:
            return Int(clamping: value)
        case let value as UInt64:
            return Int(clamping: value)
        case let value as Double:
            return value.isFinite ? Int(value) : fallback
        default:
            return fallback
        }
    }

    static func uint64(_ dict: [String: Any], _ key: String, default fallback: UInt64 = 0) -> UInt64 {
        guard let raw = dict[key], type(of: raw) != Bool.self else { return fallback }
        if let number = raw as? NSNumber {
            guard !isCFBoolean(number) else { return fallback }
            let doubleVal = number.doubleValue
            guard doubleVal.isFinite, doubleVal >= 0 else { return fallback }
            return number.uint64Value
        }
        switch raw {
        case let value as UInt64:
            return value
        case let value as Int64:
            return value >= 0 ? UInt64(value) : fallback
        case let value as Int:
            return value >= 0 ? UInt64(value) : fallback
        case let value as Double:
            return value.isFinite && value >= 0 ? UInt64(value) : fallback
        default:
            return fallback
        }
    }

    static func double(_ dict: [String: Any], _ key: String, default fallback: Double = 0.0) -> Double {
        guard let raw = dict[key], type(of: raw) != Bool.self else { return fallback }
        if let number = raw as? NSNumber {
            guard !isCFBoolean(number) else { return fallback }
            let value = number.doubleValue
            return value.isFinite ? value : fallback
        }
        switch raw {
        case let value as Double:
            return value.isFinite ? value : fallback
        case let value as Int:
            return Double(value)
        case let value as Int64:
            return Double(value)
        case let value as UInt64:
            return Double(value)
        default:
            return fallback
        }
    }

    static func stringArray(_ dict: [String: Any], _ key: String) -> [String] {
        guard let raw = dict[key] as? [Any] else { return [] }
        return raw.compactMap { $0 as? String }
    }

    static func object(_ dict: [String: Any], _ key: String) -> [String: Any]? {
        dict[key] as? [String: Any]
    }
}

// MARK: - Storage & Transfer Controls View

struct StorageControlsView: View {
    private enum PolicyField: Hashable, Sendable {
        case mediaTTLDays
        case maxStorageMB
    }

    private static let mediaDayPresets: [Int] = [1, 7, 30, 90, 365]
    private static let storageLimitPresets: [StorageLimitPreset] = [
        StorageLimitPreset(megabytes: 256, label: "256 MB"),
        StorageLimitPreset(megabytes: 512, label: "512 MB"),
        StorageLimitPreset(megabytes: 1024, label: "1 GB"),
        StorageLimitPreset(megabytes: 2048, label: "2 GB"),
        StorageLimitPreset(megabytes: 5120, label: "5 GB"),
        StorageLimitPreset(megabytes: 10_240, label: "10 GB"),
    ]

    @EnvironmentObject private var store: UniSyncStore
    @EnvironmentObject private var appearance: UniSyncAppearance
    @Environment(\.colorScheme) private var scheme
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    @FocusState private var focusedField: PolicyField?

    @State private var snapshot: StorageControlsSnapshot?
    @State private var isLoading = false
    @State private var isRefreshing = false
    @State private var errorMessage: String?

    @State private var mediaTTLDaysDraft = "7"
    @State private var maxStorageMBDraft = "2048"
    @State private var hasSyncedPolicyDrafts = false

    @State private var isSavingPolicy = false
    @State private var isRunningGC = false
    @State private var isClearingUnpinned = false
    @State private var isRestoringItems = false
    @State private var isClearingTransfers = false
    @State private var isResettingLockout = false

    @State private var showingGCConfirmation = false
    @State private var showingClearUnpinnedConfirmation = false
    @State private var showingClearTransfersConfirmation = false
    @State private var showingResetLockoutConfirmation = false

    @State private var lastGCResult: GcRunResult?
    @State private var pendingUndo: PendingUnpinnedUndo?
    @State private var undoExpirationTask: Task<Void, Never>?
    @State private var lastTransferCleanupSummary: String?
    @State private var lastLockoutResetAt: Date?

    private var effectiveScheme: ColorScheme { appearance.effectiveScheme(for: scheme) }
    private var activePolicy: StoragePolicySnapshot { snapshot?.policy ?? .fallbackBounds }
    private var engineUnavailable: Bool { store.nativeMode && !store.nativeReady }

    private var isMutating: Bool {
        isSavingPolicy || isRunningGC || isClearingUnpinned || isRestoringItems || isClearingTransfers || isResettingLockout
    }

    private var parsedMediaTTLDays: Int? {
        Self.parsePositiveInteger(
            mediaTTLDaysDraft,
            min: activePolicy.minMediaTTLDays,
            max: activePolicy.maxMediaTTLDays
        )
    }

    private var parsedMaxStorageMB: Int? {
        Self.parsePositiveInteger(
            maxStorageMBDraft,
            min: activePolicy.minStorageMB,
            max: activePolicy.maxStorageMBLimit
        )
    }

    private var isPolicyValid: Bool {
        parsedMediaTTLDays != nil && parsedMaxStorageMB != nil
    }

    private var isPolicyDirty: Bool {
        guard let current = snapshot?.policy else { return false }
        guard let draftDays = parsedMediaTTLDays, let draftMB = parsedMaxStorageMB else {
            return true
        }
        return draftDays != current.mediaTTLDays || draftMB != current.maxStorageMB
    }

    var body: some View {
        List {
            if let errorMessage {
                errorBannerSection(errorMessage)
                    .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))
            }

            storageOverviewSection
                .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))

            retentionPolicySection
                .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))

            safeCleanupSection
                .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))

            transferCleanupSection
                .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))

            pairingSecuritySection
                .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))
        }
        .listStyle(.insetGrouped)
        .scrollContentBackground(.hidden)
        .background(UniSyncTokens.color("surface.canvas", effectiveScheme))
        .contentMargins(.horizontal, 16, for: .scrollContent)
        .refreshable {
            await loadStatus(showLoadingIndicator: false)
        }
        .toolbar {
            ToolbarItemGroup(placement: .keyboard) {
                Spacer()
                Button("Done") {
                    focusedField = nil
                }
            }
        }
        .task(id: store.nativeState) {
            guard store.nativeState != .starting,
                  store.nativeState != .suspending,
                  store.nativeState != .suspended else { return }
            await loadStatus(showLoadingIndicator: snapshot == nil)
        }
        .onDisappear {
            undoExpirationTask?.cancel()
            undoExpirationTask = nil
        }
        .confirmationDialog(
            "Run Safe Storage Cleanup?",
            isPresented: $showingGCConfirmation,
            titleVisibility: .visible
        ) {
            Button("Run Safe Cleanup") {
                Task { @MainActor in
                    await runSafeCleanup()
                }
            }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text(
                "This purges expired items, removes unreferenced encrypted blobs, evicts temporary cache, and compacts the database. Pinned clips, tagged clips, and items kept offline are always preserved."
            )
        }
        .confirmationDialog(
            "Clear unpinned history?",
            isPresented: $showingClearUnpinnedConfirmation,
            titleVisibility: .visible
        ) {
            Button("Clear Unpinned History", role: .destructive) {
                Task { @MainActor in
                    await clearUnpinnedHistory()
                }
            }
            Button("Cancel", role: .cancel) {}
        } message: {
            let unpinned = snapshot?.storage.unpinnedItems ?? 0
            let pinned = snapshot?.storage.pinnedItems ?? 0
            Text(
                "All \(unpinned) unpinned clipboard \(unpinned == 1 ? "item" : "items") will be removed. Your \(pinned) pinned \(pinned == 1 ? "clip stays" : "clips stay") protected, and you can undo this action for 2 minutes."
            )
        }
        .confirmationDialog(
            "Clear Finished Transfers?",
            isPresented: $showingClearTransfersConfirmation,
            titleVisibility: .visible
        ) {
            Button("Clear Finished Transfers", role: .destructive) {
                Task { @MainActor in
                    await clearFinishedTransfers()
                }
            }
            Button("Cancel", role: .cancel) {}
        } message: {
            let finished = snapshot?.transfers.finishedCount ?? 0
            let active = snapshot?.transfers.activeCount ?? 0
            Text(
                "Removes \(finished) finished transfer \(finished == 1 ? "entry" : "entries") from history. Active transfers (\(active)) and all saved files on this device remain untouched."
            )
        }
        .confirmationDialog(
            "Reset Pairing Lockout?",
            isPresented: $showingResetLockoutConfirmation,
            titleVisibility: .visible
        ) {
            Button("Reset Pairing Lockout") {
                Task { @MainActor in
                    await resetPairingLockout()
                }
            }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text(
                "Clears the local failed PIN/QR attempt counter so pairing can be retried immediately. Existing paired devices and encryption keys are not affected."
            )
        }
    }

    // MARK: - Error Banner

    @ViewBuilder
    private func errorBannerSection(_ message: String) -> some View {
        Section {
            VStack(alignment: .leading, spacing: 10) {
                HStack(alignment: .top, spacing: 10) {
                    Image(systemName: "exclamationmark.triangle.fill")
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(UniSyncTokens.color("status.danger.fg", effectiveScheme))
                        .accessibilityHidden(true)
                    VStack(alignment: .leading, spacing: 4) {
                        Text("Could not complete storage request")
                            .font(.subheadline.weight(.semibold))
                            .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                        Text(message)
                            .font(.footnote)
                            .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                    }
                }

                HStack(spacing: 10) {
                    Button {
                        Task { @MainActor in
                            await loadStatus(showLoadingIndicator: snapshot == nil)
                        }
                    } label: {
                        Label("Retry", systemImage: "arrow.clockwise")
                            .frame(maxWidth: .infinity)
                    }
                    .buttonStyle(UniSyncSecondaryButtonStyle(schemeOverride: effectiveScheme, fullWidth: true))
                    .disabled(isLoading || isRefreshing || isMutating)
                    .accessibilityIdentifier("controls.error.retry")

                    if snapshot != nil {
                        Button("Dismiss") {
                            errorMessage = nil
                        }
                        .buttonStyle(UniSyncSecondaryButtonStyle(schemeOverride: effectiveScheme))
                        .accessibilityIdentifier("controls.error.dismiss")
                    }
                }
            }
            .padding(.vertical, 4)
        }
    }

    // MARK: - Section 1: Storage Overview

    @ViewBuilder
    private var storageOverviewSection: some View {
        Section {
            HStack(spacing: 10) {
                Image(systemName: "internaldrive")
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(appearance.accent.fg(for: effectiveScheme))
                    .accessibilityHidden(true)
                Text("Encrypted Vault Usage")
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                Spacer()
                Button {
                    Task { @MainActor in
                        await loadStatus(showLoadingIndicator: false)
                    }
                } label: {
                    Group {
                        if isRefreshing {
                            ProgressView()
                                .controlSize(.small)
                        } else {
                            Label("Refresh", systemImage: "arrow.clockwise")
                                .font(.footnote.weight(.semibold))
                        }
                    }
                    .foregroundStyle(appearance.accent.fg(for: effectiveScheme))
                    .frame(minWidth: 44, minHeight: 44)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .disabled(isLoading || isRefreshing || isMutating || engineUnavailable)
                .accessibilityIdentifier("controls.storage.refresh")
                .accessibilityLabel("Refresh storage metrics")
            }

            if snapshot == nil && (isLoading || store.nativeState == .starting) {
                HStack(spacing: 10) {
                    ProgressView()
                    Text(store.nativeState == .starting ? "Starting encrypted storage engine…" : "Loading storage metrics…")
                        .font(.footnote)
                        .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                }
                .padding(.vertical, 6)
            } else if let storage = snapshot?.storage {
                if !storage.dataDirKnown {
                    HStack(alignment: .top, spacing: 8) {
                        Image(systemName: "info.circle.fill")
                            .font(.footnote.weight(.semibold))
                            .foregroundStyle(UniSyncTokens.color("status.info.fg", effectiveScheme))
                            .accessibilityHidden(true)
                        Text(
                            "Local storage directory is not registered yet. Disk byte totals will appear once storage finishes initializing; clip counts below remain live."
                        )
                        .font(.footnote)
                        .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                    }
                    .padding(10)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(
                        UniSyncTokens.color("surface.overlay", effectiveScheme),
                        in: RoundedRectangle(cornerRadius: 10, style: .continuous)
                    )
                }

                VStack(alignment: .leading, spacing: 8) {
                    HStack(alignment: .firstTextBaseline) {
                        Text("\(Self.formatBytes(storage.totalBytes)) of \(Self.formatBytes(storage.maxStorageBytes))")
                            .font(.subheadline.weight(.semibold).monospacedDigit())
                            .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                        Spacer(minLength: 8)
                        UniSyncPill(
                            text: storage.dataDirKnown ? Self.formatPercent(storage.usagePercent) : "Pending",
                            variant: usagePillVariant(for: storage)
                        )
                        .monospacedDigit()
                    }

                    ProgressView(value: storage.usageFraction)
                        .tint(usageTintColor(for: storage))
                        .accessibilityLabel("Storage used")
                        .accessibilityValue(
                            "\(Self.formatBytes(storage.totalBytes)) of \(Self.formatBytes(storage.maxStorageBytes)), \(Self.formatPercent(storage.usagePercent))"
                        )
                }
                .padding(.vertical, 4)

                LabeledContent("Database") {
                    Text(Self.formatBytes(storage.databaseBytes))
                        .font(.subheadline.monospacedDigit())
                        .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                }

                LabeledContent {
                    Text(Self.formatBytes(storage.blobsBytes))
                        .font(.subheadline.monospacedDigit())
                        .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                } label: {
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Encrypted Blobs")
                        Text("\(storage.blobFileCount) \(storage.blobFileCount == 1 ? "file" : "files")")
                            .font(.caption.monospacedDigit())
                            .foregroundStyle(UniSyncTokens.color("text.tertiary", effectiveScheme))
                    }
                }

                LabeledContent("Clipboard Cache") {
                    Text(Self.formatBytes(storage.clipboardCacheBytes))
                        .font(.subheadline.monospacedDigit())
                        .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                }

                LabeledContent("Received Transfers") {
                    Text(Self.formatBytes(storage.receivedTransfersBytes))
                        .font(.subheadline.monospacedDigit())
                        .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                }

                LabeledContent("Total Clips") {
                    Text("\(storage.totalItems)")
                        .font(.subheadline.weight(.semibold).monospacedDigit())
                        .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                }

                LabeledContent {
                    Text("\(storage.pinnedItems)")
                        .font(.subheadline.weight(.semibold).monospacedDigit())
                        .foregroundStyle(UniSyncTokens.color("status.success.fg", effectiveScheme))
                } label: {
                    Label("Pinned (Protected)", systemImage: "pin.fill")
                        .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                }

                LabeledContent("Unpinned Clips") {
                    Text("\(storage.unpinnedItems)")
                        .font(.subheadline.monospacedDigit())
                        .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                }

                LabeledContent("Active OTPs") {
                    Text("\(storage.activeOtps)")
                        .font(.subheadline.monospacedDigit())
                        .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                }
            } else {
                Text("Storage metrics are currently unavailable. Tap Refresh to try again.")
                    .font(.footnote)
                    .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
            }
        } header: {
            Text("Storage Overview")
        } footer: {
            Text("Byte totals reflect UniSync's encrypted vault, attachment blobs, clipboard cache, and received transfer folder on this device.")
        }
    }

    // MARK: - Section 2: Vault Retention & Storage Policy

    @ViewBuilder
    private var retentionPolicySection: some View {
        let policy = activePolicy

        Section {
            HStack(spacing: 8) {
                VStack(alignment: .leading, spacing: 2) {
                    Text("Policy Persistence")
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                    if policy.updatedAtMs > 0 {
                        Text("Updated \(Self.formatEpochMillis(policy.updatedAtMs))")
                            .font(.caption.monospacedDigit())
                            .foregroundStyle(UniSyncTokens.color("text.tertiary", effectiveScheme))
                    } else {
                        Text("Default retention limits active")
                            .font(.caption)
                            .foregroundStyle(UniSyncTokens.color("text.tertiary", effectiveScheme))
                    }
                }
                Spacer(minLength: 8)
                UniSyncPill(
                    text: policy.persisted ? "Persisted" : "Session Only",
                    symbol: policy.persisted ? "checkmark.shield" : "exclamationmark.triangle",
                    variant: policy.persisted ? .status("online") : .status("attention")
                )
            }
            .padding(.vertical, 2)

            VStack(alignment: .leading, spacing: 10) {
                HStack(alignment: .firstTextBaseline) {
                    Text("Keep media (days)")
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                    Spacer()
                    Text("\(policy.minMediaTTLDays)–\(policy.maxMediaTTLDays) days")
                        .font(.caption.monospacedDigit())
                        .foregroundStyle(UniSyncTokens.color("text.tertiary", effectiveScheme))
                }

                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 8) {
                        ForEach(Self.mediaDayPresets, id: \.self) { days in
                            presetChip(
                                title: "\(days)d",
                                accessibilityTitle: "\(days) \(days == 1 ? "day" : "days")",
                                selected: parsedMediaTTLDays == days
                            ) {
                                focusedField = nil
                                mediaTTLDaysDraft = "\(days)"
                            }
                            .accessibilityIdentifier("controls.policy.daysPreset.\(days)")
                        }
                    }
                    .padding(.vertical, 2)
                }

                HStack(spacing: 10) {
                    Text("Custom")
                        .font(.subheadline)
                        .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                    TextField("\(policy.minMediaTTLDays)–\(policy.maxMediaTTLDays)", text: $mediaTTLDaysDraft)
                        .keyboardType(.numberPad)
                        .multilineTextAlignment(.trailing)
                        .font(.body.monospacedDigit())
                        .focused($focusedField, equals: .mediaTTLDays)
                        .accessibilityIdentifier("controls.policy.mediaTTLDays")
                        .disabled(isSavingPolicy || engineUnavailable)
                    Text("days")
                        .font(.subheadline)
                        .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                }
                .frame(minHeight: 44)

                if parsedMediaTTLDays == nil {
                    Label(
                        "Enter a whole number between \(policy.minMediaTTLDays) and \(policy.maxMediaTTLDays) days.",
                        systemImage: "exclamationmark.triangle.fill"
                    )
                    .font(.footnote)
                    .foregroundStyle(UniSyncTokens.color("status.danger.fg", effectiveScheme))
                }
            }
            .padding(.vertical, 4)

            VStack(alignment: .leading, spacing: 10) {
                HStack(alignment: .firstTextBaseline) {
                    Text("Storage limit (MB)")
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                    Spacer()
                    Text("\(policy.minStorageMB)–\(policy.maxStorageMBLimit) MB")
                        .font(.caption.monospacedDigit())
                        .foregroundStyle(UniSyncTokens.color("text.tertiary", effectiveScheme))
                }

                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 8) {
                        ForEach(Self.storageLimitPresets) { preset in
                            presetChip(
                                title: preset.label,
                                accessibilityTitle: preset.label,
                                selected: parsedMaxStorageMB == preset.megabytes
                            ) {
                                focusedField = nil
                                maxStorageMBDraft = "\(preset.megabytes)"
                            }
                            .accessibilityIdentifier("controls.policy.storagePreset.\(preset.megabytes)")
                        }
                    }
                    .padding(.vertical, 2)
                }

                HStack(spacing: 10) {
                    Text("Custom")
                        .font(.subheadline)
                        .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                    TextField("\(policy.minStorageMB)–\(policy.maxStorageMBLimit)", text: $maxStorageMBDraft)
                        .keyboardType(.numberPad)
                        .multilineTextAlignment(.trailing)
                        .font(.body.monospacedDigit())
                        .focused($focusedField, equals: .maxStorageMB)
                        .accessibilityIdentifier("controls.policy.maxStorageMB")
                        .disabled(isSavingPolicy || engineUnavailable)
                    Text("MB")
                        .font(.subheadline)
                        .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                }
                .frame(minHeight: 44)

                if parsedMaxStorageMB == nil {
                    Label(
                        "Enter a whole number between \(policy.minStorageMB) and \(policy.maxStorageMBLimit) MB.",
                        systemImage: "exclamationmark.triangle.fill"
                    )
                    .font(.footnote)
                    .foregroundStyle(UniSyncTokens.color("status.danger.fg", effectiveScheme))
                }
            }
            .padding(.vertical, 4)

            Button {
                focusedField = nil
                Task { @MainActor in
                    await savePolicy()
                }
            } label: {
                if isSavingPolicy {
                    HStack(spacing: 8) {
                        ProgressView()
                            .tint(appearance.accent.onSolid(for: effectiveScheme))
                        Text("Saving Policy…")
                    }
                    .frame(maxWidth: .infinity)
                } else {
                    Label("Save Policy", systemImage: "checkmark.circle.fill")
                        .frame(maxWidth: .infinity)
                }
            }
            .buttonStyle(
                UniSyncProminentButtonStyle(
                    accent: appearance.accent,
                    schemeOverride: effectiveScheme,
                    fullWidth: true
                )
            )
            .disabled(snapshot == nil || !isPolicyDirty || !isPolicyValid || isMutating || engineUnavailable)
            .accessibilityIdentifier("controls.policy.save")
            .padding(.vertical, 2)
        } header: {
            Text("Vault Retention & Storage Policy")
        } footer: {
            Text("Automatic background cleanup enforces these limits while always protecting pinned clips, tagged clips, and items kept offline.")
        }
    }

    // MARK: - Section 3: Safe Storage Cleanup

    @ViewBuilder
    private var safeCleanupSection: some View {
        let unpinnedCount = snapshot?.storage.unpinnedItems ?? 0
        let pinnedCount = snapshot?.storage.pinnedItems ?? 0

        Section {
            VStack(alignment: .leading, spacing: 10) {
                Text("Reclaim space by purging expired clips, removing unreferenced encrypted blobs, evicting cache, and compacting the database.")
                    .font(.footnote)
                    .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))

                Button {
                    showingGCConfirmation = true
                } label: {
                    if isRunningGC {
                        HStack(spacing: 8) {
                            ProgressView()
                                .tint(UniSyncTokens.color("text.secondary", effectiveScheme))
                            Text("Running Safe Cleanup…")
                        }
                        .frame(maxWidth: .infinity)
                    } else {
                        Label("Run Safe Cleanup (GC)", systemImage: "arrow.triangle.2.circlepath")
                            .frame(maxWidth: .infinity)
                    }
                }
                .buttonStyle(UniSyncSecondaryButtonStyle(schemeOverride: effectiveScheme, fullWidth: true))
                .disabled(snapshot == nil || isMutating || engineUnavailable)
                .accessibilityIdentifier("controls.cleanup.runGC")

                if let gc = lastGCResult {
                    VStack(alignment: .leading, spacing: 4) {
                        Label(
                            "Reclaimed \(Self.formatBytes(gc.reclaimedBytes))",
                            systemImage: "checkmark.circle.fill"
                        )
                        .font(.footnote.weight(.semibold).monospacedDigit())
                        .foregroundStyle(UniSyncTokens.color("status.success.fg", effectiveScheme))

                        Text(
                            "\(gc.removedBlobs) unreferenced \(gc.removedBlobs == 1 ? "blob" : "blobs") · \(gc.expiredItemsPurged) expired \(gc.expiredItemsPurged == 1 ? "item" : "items") · \(gc.walCheckpointed ? "WAL compacted" : "WAL unchanged")"
                        )
                        .font(.caption.monospacedDigit())
                        .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))

                        if gc.beforeBytes > 0 || gc.afterBytes > 0 {
                            Text("\(Self.formatBytes(gc.beforeBytes)) → \(Self.formatBytes(gc.afterBytes))")
                                .font(.caption.monospacedDigit())
                                .foregroundStyle(UniSyncTokens.color("text.tertiary", effectiveScheme))
                        }
                    }
                    .padding(10)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(
                        UniSyncTokens.color("e2ee.online.bg", effectiveScheme),
                        in: RoundedRectangle(cornerRadius: 10, style: .continuous)
                    )
                    .overlay(
                        RoundedRectangle(cornerRadius: 10, style: .continuous)
                            .stroke(UniSyncTokens.color("e2ee.online.border", effectiveScheme), lineWidth: 1)
                    )
                    .accessibilityIdentifier("controls.cleanup.gcSummary")
                }
            }
            .padding(.vertical, 4)

            VStack(alignment: .leading, spacing: 10) {
                Text(
                    unpinnedCount > 0
                        ? "\(unpinnedCount) unpinned \(unpinnedCount == 1 ? "clip" : "clips") eligible · \(pinnedCount) pinned protected"
                        : "No unpinned clipboard items to clear · \(pinnedCount) pinned protected"
                )
                .font(.footnote.monospacedDigit())
                .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))

                Button(role: .destructive) {
                    showingClearUnpinnedConfirmation = true
                } label: {
                    Group {
                        if isClearingUnpinned {
                            HStack(spacing: 8) {
                                ProgressView()
                                    .tint(UniSyncTokens.color("status.danger.fg", effectiveScheme))
                                Text("Clearing Unpinned History…")
                            }
                        } else {
                            Label("Clear Unpinned Clipboard History", systemImage: "trash")
                        }
                    }
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(
                        (unpinnedCount == 0 || snapshot == nil || isMutating || engineUnavailable)
                            ? UniSyncTokens.color("text.disabled", effectiveScheme)
                            : UniSyncTokens.color("status.danger.fg", effectiveScheme)
                    )
                    .padding(.horizontal, 16)
                    .padding(.vertical, 10)
                    .frame(maxWidth: .infinity, minHeight: 44)
                    .background(
                        (unpinnedCount == 0 || snapshot == nil || isMutating || engineUnavailable)
                            ? UniSyncTokens.color("surface.overlay", effectiveScheme)
                            : UniSyncTokens.color("signal.roseSub", effectiveScheme),
                        in: RoundedRectangle(cornerRadius: 10, style: .continuous)
                    )
                    .overlay(
                        RoundedRectangle(cornerRadius: 10, style: .continuous)
                            .stroke(
                                (unpinnedCount == 0 || snapshot == nil || isMutating || engineUnavailable)
                                    ? UniSyncTokens.color("border.subtle", effectiveScheme)
                                    : UniSyncTokens.color("signal.roseBdr", effectiveScheme),
                                lineWidth: 1
                            )
                    )
                }
                .buttonStyle(.plain)
                .disabled(snapshot == nil || unpinnedCount == 0 || isMutating || engineUnavailable)
                .accessibilityIdentifier("controls.cleanup.clearUnpinned")

                if let undo = pendingUndo, !undo.deletedIDs.isEmpty {
                    undoBannerView(undo)
                }
            }
            .padding(.vertical, 4)
        } header: {
            Text("Safe Storage Cleanup")
        } footer: {
            Text("Pinned clips, tagged clips, and offline-kept items are never deleted by safe cleanup. Cleared unpinned items stay recoverable for 2 minutes.")
        }
    }

    @ViewBuilder
    private func undoBannerView(_ undo: PendingUnpinnedUndo) -> some View {
        TimelineView(.periodic(from: .now, by: 1)) { context in
            let remainingSeconds = max(0, Int(ceil(undo.expiresAt.timeIntervalSince(context.date))))

            VStack(alignment: .leading, spacing: 10) {
                HStack(alignment: .center, spacing: 8) {
                    Image(systemName: "arrow.uturn.backward.circle.fill")
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(UniSyncTokens.color("status.warning.fg", effectiveScheme))
                        .accessibilityHidden(true)

                    VStack(alignment: .leading, spacing: 2) {
                        Text("Cleared \(undo.clearedCount) unpinned \(undo.clearedCount == 1 ? "clip" : "clips")")
                            .font(.footnote.weight(.semibold).monospacedDigit())
                            .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                        Text("\(undo.preservedPinnedCount) pinned protected")
                            .font(.caption.monospacedDigit())
                            .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                    }

                    Spacer(minLength: 6)

                    HStack(spacing: 4) {
                        Image(systemName: "clock")
                            .font(.caption2.weight(.semibold))
                            .accessibilityHidden(true)
                        Text(remainingSeconds > 0 ? Self.formatCountdown(remainingSeconds) : "Expired")
                            .font(.caption.weight(.semibold).monospacedDigit())
                    }
                    .foregroundStyle(UniSyncTokens.color("status.warning.fg", effectiveScheme))
                    .padding(.horizontal, 8)
                    .padding(.vertical, 4)
                    .background(
                        UniSyncTokens.color("e2ee.attention.bg", effectiveScheme),
                        in: Capsule()
                    )
                    .overlay(
                        Capsule()
                            .stroke(UniSyncTokens.color("e2ee.attention.border", effectiveScheme), lineWidth: 1)
                    )
                }

                if remainingSeconds > 0 {
                    HStack(spacing: 10) {
                        Button {
                            Task { @MainActor in
                                await restoreClearedItems(undo)
                            }
                        } label: {
                            if isRestoringItems {
                                HStack(spacing: 6) {
                                    ProgressView()
                                        .tint(appearance.accent.onSolid(for: effectiveScheme))
                                    Text("Restoring…")
                                }
                                .frame(maxWidth: .infinity)
                            } else {
                                Label("Undo", systemImage: "arrow.uturn.backward")
                                    .frame(maxWidth: .infinity)
                            }
                        }
                        .buttonStyle(
                            UniSyncProminentButtonStyle(
                                accent: appearance.accent,
                                schemeOverride: effectiveScheme,
                                fullWidth: true
                            )
                        )
                        .disabled(isMutating || engineUnavailable)
                        .accessibilityIdentifier("controls.cleanup.undoRestore")

                        Button("Dismiss") {
                            dismissPendingUndo()
                        }
                        .buttonStyle(UniSyncSecondaryButtonStyle(schemeOverride: effectiveScheme))
                        .disabled(isRestoringItems)
                        .accessibilityIdentifier("controls.cleanup.undoDismiss")
                    }
                } else {
                    Text("The 2-minute undo grace window has ended.")
                        .font(.caption)
                        .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                }
            }
            .padding(12)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(
                UniSyncTokens.color("e2ee.attention.bg", effectiveScheme),
                in: RoundedRectangle(cornerRadius: 12, style: .continuous)
            )
            .overlay(
                RoundedRectangle(cornerRadius: 12, style: .continuous)
                    .stroke(UniSyncTokens.color("e2ee.attention.border", effectiveScheme), lineWidth: 1)
            )
            .accessibilityIdentifier("controls.cleanup.undoBanner")
        }
    }

    // MARK: - Section 4: Transfer History Cleanup

    @ViewBuilder
    private var transferCleanupSection: some View {
        let transfers = snapshot?.transfers

        Section {
            LabeledContent("Active Transfers") {
                Text("\(transfers?.activeCount ?? 0)")
                    .font(.subheadline.weight(.semibold).monospacedDigit())
                    .foregroundStyle(
                        (transfers?.activeCount ?? 0) > 0
                            ? UniSyncTokens.color("status.info.fg", effectiveScheme)
                            : UniSyncTokens.color("text.secondary", effectiveScheme)
                    )
            }

            LabeledContent("Finished Transfers") {
                Text("\(transfers?.finishedCount ?? 0)")
                    .font(.subheadline.weight(.semibold).monospacedDigit())
                    .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
            }

            if let transfers {
                HStack(spacing: 12) {
                    transferBreakdownItem(
                        title: "Completed",
                        count: transfers.completedCount,
                        color: UniSyncTokens.color("status.success.fg", effectiveScheme)
                    )
                    transferBreakdownItem(
                        title: "Declined",
                        count: transfers.declinedCount,
                        color: UniSyncTokens.color("status.warning.fg", effectiveScheme)
                    )
                    transferBreakdownItem(
                        title: "Cancelled",
                        count: transfers.cancelledCount,
                        color: UniSyncTokens.color("text.secondary", effectiveScheme)
                    )
                    transferBreakdownItem(
                        title: "Failed",
                        count: transfers.failedCount,
                        color: UniSyncTokens.color("status.danger.fg", effectiveScheme)
                    )
                }
                .padding(.vertical, 4)
            }

            VStack(alignment: .leading, spacing: 10) {
                Text("Direct Circle transfers support any file size. Clearing finished history never deletes saved files or interrupts active transfers.")
                    .font(.footnote)
                    .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))

                Button {
                    showingClearTransfersConfirmation = true
                } label: {
                    if isClearingTransfers {
                        HStack(spacing: 8) {
                            ProgressView()
                                .tint(UniSyncTokens.color("text.secondary", effectiveScheme))
                            Text("Clearing Finished Transfers…")
                        }
                        .frame(maxWidth: .infinity)
                    } else {
                        Label("Clear Finished Transfers", systemImage: "arrow.left.arrow.right")
                            .frame(maxWidth: .infinity)
                    }
                }
                .buttonStyle(UniSyncSecondaryButtonStyle(schemeOverride: effectiveScheme, fullWidth: true))
                .disabled(snapshot == nil || (transfers?.finishedCount ?? 0) == 0 || isMutating || engineUnavailable)
                .accessibilityIdentifier("controls.transfers.clearFinished")

                if let summary = lastTransferCleanupSummary {
                    Label(summary, systemImage: "checkmark.circle.fill")
                        .font(.footnote)
                        .foregroundStyle(UniSyncTokens.color("status.success.fg", effectiveScheme))
                }
            }
            .padding(.vertical, 4)
        } header: {
            Text("Transfer History Cleanup")
        } footer: {
            Text("Manage auto-accept preferences from the Transfers tab.")
        }
    }

    private func transferBreakdownItem(title: String, count: UInt64, color: Color) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text("\(count)")
                .font(.subheadline.weight(.semibold).monospacedDigit())
                .foregroundStyle(count > 0 ? color : UniSyncTokens.color("text.tertiary", effectiveScheme))
            Text(title)
                .font(.caption2)
                .foregroundStyle(UniSyncTokens.color("text.tertiary", effectiveScheme))
                .lineLimit(1)
                .minimumScaleFactor(0.8)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityElement(children: .combine)
        .accessibilityLabel("\(title): \(count)")
    }

    // MARK: - Section 5: Pairing Security

    @ViewBuilder
    private var pairingSecuritySection: some View {
        let lockout = snapshot?.pairingLockout
        let maxAttempts = lockout?.maxFailedAttempts ?? 10
        let resetSupported = lockout?.resetSupported ?? false
        let statusReadable = lockout?.statusReadable ?? false

        Section {
            VStack(alignment: .leading, spacing: 10) {
                HStack(alignment: .top, spacing: 10) {
                    Image(systemName: "lock.shield")
                        .font(.title3)
                        .foregroundStyle(appearance.accent.fg(for: effectiveScheme))
                        .accessibilityHidden(true)
                    VStack(alignment: .leading, spacing: 4) {
                        Text("PIN & QR Lockout Protection")
                            .font(.subheadline.weight(.semibold))
                            .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                        Text(
                            "Pairing locks automatically after \(maxAttempts) consecutive failed PIN or QR attempts to protect your Circle."
                        )
                        .font(.footnote.monospacedDigit())
                        .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                    }
                }

                if !statusReadable {
                    Text(
                        "Live lockout state is only reported when a pairing attempt fails. Reset below if pairing is currently blocked on this device."
                    )
                    .font(.caption)
                    .foregroundStyle(UniSyncTokens.color("text.tertiary", effectiveScheme))
                }

                Button {
                    showingResetLockoutConfirmation = true
                } label: {
                    if isResettingLockout {
                        HStack(spacing: 8) {
                            ProgressView()
                                .tint(UniSyncTokens.color("text.secondary", effectiveScheme))
                            Text("Resetting Lockout…")
                        }
                        .frame(maxWidth: .infinity)
                    } else {
                        Label("Reset Pairing Lockout", systemImage: "lock.open")
                            .frame(maxWidth: .infinity)
                    }
                }
                .buttonStyle(UniSyncSecondaryButtonStyle(schemeOverride: effectiveScheme, fullWidth: true))
                .disabled(snapshot == nil || !resetSupported || isMutating || engineUnavailable)
                .accessibilityIdentifier("controls.pairing.resetLockout")

                if let resetAt = lastLockoutResetAt {
                    Label(
                        "Pairing lockout reset at \(resetAt.formatted(date: .omitted, time: .shortened))",
                        systemImage: "checkmark.circle.fill"
                    )
                    .font(.footnote.monospacedDigit())
                    .foregroundStyle(UniSyncTokens.color("status.success.fg", effectiveScheme))
                }
            }
            .padding(.vertical, 4)
        } header: {
            Text("Pairing Security")
        } footer: {
            Text("Resetting the lockout only clears the local failed-attempt counter and leaves all paired devices untouched.")
        }
    }

    // MARK: - Preset Chip Builder

    private func presetChip(
        title: String,
        accessibilityTitle: String,
        selected: Bool,
        action: @escaping @MainActor () -> Void
    ) -> some View {
        Button(action: action) {
            Text(title)
                .font(.footnote.weight(selected ? .semibold : .medium).monospacedDigit())
                .foregroundStyle(
                    selected
                        ? appearance.accent.onSolid(for: effectiveScheme)
                        : UniSyncTokens.color("text.primary", effectiveScheme)
                )
                .padding(.horizontal, 12)
                .frame(minHeight: 44)
                .background(
                    selected
                        ? appearance.accent.solid(for: effectiveScheme)
                        : UniSyncTokens.color("surface.overlay", effectiveScheme),
                    in: RoundedRectangle(cornerRadius: 10, style: .continuous)
                )
                .overlay(
                    RoundedRectangle(cornerRadius: 10, style: .continuous)
                        .stroke(
                            selected
                                ? appearance.accent.color("border", for: effectiveScheme)
                                : UniSyncTokens.color("border.default", effectiveScheme),
                            lineWidth: 1
                        )
                )
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(isSavingPolicy || engineUnavailable)
        .accessibilityLabel(accessibilityTitle)
        .accessibilityAddTraits(selected ? .isSelected : [])
    }

    // MARK: - Visual Styling Helpers

    private func usagePillVariant(for storage: StorageUsageSnapshot) -> UniSyncPill.Variant {
        guard storage.dataDirKnown else { return .neutral }
        if storage.usagePercent >= 85 { return .status("attention") }
        return .status("online")
    }

    private func usageTintColor(for storage: StorageUsageSnapshot) -> Color {
        if storage.usagePercent >= 95 {
            return UniSyncTokens.color("status.danger.solid", effectiveScheme)
        }
        if storage.usagePercent >= 80 {
            return UniSyncTokens.color("status.warning.solid", effectiveScheme)
        }
        return appearance.accent.solid(for: effectiveScheme)
    }

    // MARK: - Bridge Operations (@MainActor)

    @MainActor
    private func loadStatus(showLoadingIndicator: Bool) async {
        if showLoadingIndicator {
            isLoading = true
        } else {
            isRefreshing = true
        }
        defer {
            isLoading = false
            isRefreshing = false
        }

        do {
            let response = try await MobileWorkspace.request("controls.status")
            guard !Task.isCancelled else { return }
            let parsed = try StorageControlsSnapshot.parse(from: response)
            applySnapshot(parsed, syncDrafts: !hasSyncedPolicyDrafts || !isPolicyDirty)
            errorMessage = nil
        } catch is CancellationError {
            return
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    @MainActor
    private func savePolicy() async {
        guard let days = parsedMediaTTLDays, let maxMB = parsedMaxStorageMB else { return }
        isSavingPolicy = true
        defer { isSavingPolicy = false }

        do {
            let response = try await MobileWorkspace.request(
                "controls.set_policy",
                [
                    "media_ttl_days": days,
                    "max_storage_mb": maxMB,
                ]
            )
            let result = PolicySaveResult.parse(from: response)
            if let updatedStatus = result.status {
                applySnapshot(updatedStatus, syncDrafts: result.saved)
            } else if result.saved {
                await loadStatus(showLoadingIndicator: false)
            }
            if result.saved {
                errorMessage = nil
                store.showToast(
                    result.persisted ? "Storage policy saved" : "Storage policy applied for this session",
                    symbol: "checkmark.circle.fill",
                    kind: result.persisted ? .success : .info
                )
            } else {
                errorMessage = "Storage policy was not saved."
                store.showToast("Could not save storage policy", symbol: "exclamationmark.triangle.fill", kind: .warning)
            }
        } catch {
            errorMessage = error.localizedDescription
            store.showToast("Could not save storage policy", symbol: "exclamationmark.triangle.fill", kind: .warning)
        }
    }

    @MainActor
    private func runSafeCleanup() async {
        isRunningGC = true
        defer { isRunningGC = false }

        do {
            let response = try await MobileWorkspace.request("controls.run_gc", ["confirm": true])
            let result = GcRunResult.parse(from: response)
            withAnimation(USMotion.spring(reduceMotion: reduceMotion)) {
                lastGCResult = result
            }
            if let updatedStatus = result.status {
                applySnapshot(updatedStatus, syncDrafts: !isPolicyDirty)
            } else {
                await loadStatus(showLoadingIndicator: false)
            }
            errorMessage = nil
            store.refresh()
            let toastText = result.reclaimedBytes > 0
                ? "Safe cleanup reclaimed \(Self.formatBytes(result.reclaimedBytes))"
                : "Safe cleanup finished · vault already compact"
            store.showToast(toastText, symbol: "checkmark.circle.fill", kind: .success)
        } catch {
            errorMessage = error.localizedDescription
            store.showToast("Safe cleanup failed", symbol: "exclamationmark.triangle.fill", kind: .warning)
        }
    }

    @MainActor
    private func clearUnpinnedHistory() async {
        isClearingUnpinned = true
        defer { isClearingUnpinned = false }

        do {
            let response = try await MobileWorkspace.request(
                "controls.clear_unpinned",
                [
                    "confirm": true,
                    "local_only": false,
                ]
            )
            let result = ClearUnpinnedResult.parse(from: response)
            if let updatedStatus = result.status {
                applySnapshot(updatedStatus, syncDrafts: !isPolicyDirty)
            } else {
                await loadStatus(showLoadingIndicator: false)
            }
            errorMessage = nil
            store.refresh()

            if !result.deletedIDs.isEmpty, result.undoWindowSeconds > 0 {
                let undo = PendingUnpinnedUndo(
                    id: UUID(),
                    clearedCount: result.clearedCount,
                    preservedPinnedCount: result.preservedPinnedCount,
                    deletedIDs: result.deletedIDs,
                    expiresAt: Date().addingTimeInterval(TimeInterval(result.undoWindowSeconds))
                )
                setPendingUndo(undo, windowSeconds: result.undoWindowSeconds)
            } else {
                dismissPendingUndo()
            }

            if result.clearedCount > 0 {
                store.showToast(
                    "Cleared \(result.clearedCount) unpinned \(result.clearedCount == 1 ? "clip" : "clips") · Undo available",
                    symbol: "trash.slash",
                    kind: .warning
                )
            } else {
                store.showToast("No unpinned clips to clear", symbol: "info.circle", kind: .info)
            }
        } catch {
            errorMessage = error.localizedDescription
            store.showToast("Could not clear unpinned history", symbol: "exclamationmark.triangle.fill", kind: .warning)
        }
    }

    @MainActor
    private func restoreClearedItems(_ undo: PendingUnpinnedUndo) async {
        guard !undo.deletedIDs.isEmpty else { return }
        isRestoringItems = true
        defer { isRestoringItems = false }

        do {
            let response = try await MobileWorkspace.request(
                "controls.restore_items",
                ["item_ids": undo.deletedIDs]
            )
            let result = RestoreItemsResult.parse(from: response)
            if let updatedStatus = result.status {
                applySnapshot(updatedStatus, syncDrafts: !isPolicyDirty)
            } else {
                await loadStatus(showLoadingIndicator: false)
            }
            errorMessage = nil
            dismissPendingUndo()
            store.refresh()

            if result.restoredCount > 0 {
                store.showToast(
                    "Restored \(result.restoredCount) \(result.restoredCount == 1 ? "clip" : "clips")",
                    symbol: "arrow.uturn.backward.circle.fill",
                    kind: .success
                )
            } else {
                store.showToast("Undo window expired before items could be restored", symbol: "clock", kind: .info)
            }
        } catch {
            errorMessage = error.localizedDescription
            store.showToast("Could not restore cleared clips", symbol: "exclamationmark.triangle.fill", kind: .warning)
        }
    }

    @MainActor
    private func clearFinishedTransfers() async {
        isClearingTransfers = true
        defer { isClearingTransfers = false }

        do {
            let response = try await MobileWorkspace.request(
                "controls.clear_finished_transfers",
                ["confirm": true]
            )
            let result = ClearFinishedTransfersResult.parse(from: response)
            if let updatedStatus = result.status {
                applySnapshot(updatedStatus, syncDrafts: !isPolicyDirty)
            } else {
                await loadStatus(showLoadingIndicator: false)
            }
            errorMessage = nil
            lastTransferCleanupSummary =
                "Cleared \(result.clearedCount) finished \(result.clearedCount == 1 ? "transfer" : "transfers") · \(result.remainingActiveCount) active untouched"
            store.refresh()
            store.showToast(
                result.clearedCount > 0
                    ? "Cleared \(result.clearedCount) finished \(result.clearedCount == 1 ? "transfer" : "transfers")"
                    : "No finished transfers to clear",
                symbol: "checkmark.circle.fill",
                kind: result.clearedCount > 0 ? .success : .info
            )
        } catch {
            errorMessage = error.localizedDescription
            store.showToast("Could not clear finished transfers", symbol: "exclamationmark.triangle.fill", kind: .warning)
        }
    }

    @MainActor
    private func resetPairingLockout() async {
        isResettingLockout = true
        defer { isResettingLockout = false }

        do {
            let response = try await MobileWorkspace.request(
                "controls.reset_pairing_lockout",
                ["confirm": true]
            )
            let result = ResetPairingLockoutResult.parse(from: response)
            if let updatedStatus = result.status {
                applySnapshot(updatedStatus, syncDrafts: !isPolicyDirty)
            } else {
                await loadStatus(showLoadingIndicator: false)
            }
            if result.reset {
                errorMessage = nil
                lastLockoutResetAt = Date()
                store.showToast(
                    "Pairing lockout reset",
                    symbol: "lock.open.fill",
                    kind: .success
                )
            } else {
                errorMessage = "Pairing lockout could not be reset."
                store.showToast("Could not reset pairing lockout", symbol: "exclamationmark.triangle.fill", kind: .warning)
            }
        } catch {
            errorMessage = error.localizedDescription
            store.showToast("Could not reset pairing lockout", symbol: "exclamationmark.triangle.fill", kind: .warning)
        }
    }

    @MainActor
    private func applySnapshot(_ next: StorageControlsSnapshot, syncDrafts: Bool) {
        snapshot = next
        if syncDrafts {
            mediaTTLDaysDraft = "\(next.policy.mediaTTLDays)"
            maxStorageMBDraft = "\(next.policy.maxStorageMB)"
            hasSyncedPolicyDrafts = true
        }
    }

    @MainActor
    private func setPendingUndo(_ undo: PendingUnpinnedUndo, windowSeconds: Int) {
        undoExpirationTask?.cancel()
        withAnimation(USMotion.spring(reduceMotion: reduceMotion)) {
            pendingUndo = undo
        }
        let targetID = undo.id
        undoExpirationTask = Task { @MainActor in
            try? await Task.sleep(for: .seconds(windowSeconds + 1))
            guard !Task.isCancelled, pendingUndo?.id == targetID else { return }
            withAnimation(USMotion.spring(reduceMotion: reduceMotion)) {
                pendingUndo = nil
            }
            undoExpirationTask = nil
        }
    }

    @MainActor
    private func dismissPendingUndo() {
        undoExpirationTask?.cancel()
        undoExpirationTask = nil
        withAnimation(USMotion.spring(reduceMotion: reduceMotion)) {
            pendingUndo = nil
        }
    }

    // MARK: - Formatting & Validation Helpers

    private static func parsePositiveInteger(_ raw: String, min: Int, max: Int) -> Int? {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, trimmed.allSatisfy({ $0.isASCII && $0.isNumber }), let value = Int(trimmed) else {
            return nil
        }
        guard (min...max).contains(value) else { return nil }
        return value
    }

    private static func formatBytes(_ bytes: UInt64) -> String {
        guard bytes > 0 else { return "0 B" }
        return ByteCountFormatter.string(fromByteCount: Int64(clamping: bytes), countStyle: .binary)
    }

    private static func formatPercent(_ value: Double) -> String {
        guard value.isFinite, value >= 0 else { return "0.0%" }
        return String(format: "%.1f%%", value)
    }

    private static func formatCountdown(_ totalSeconds: Int) -> String {
        let clamped = max(0, totalSeconds)
        let minutes = clamped / 60
        let seconds = clamped % 60
        return String(format: "%d:%02d", minutes, seconds)
    }

    private static func formatEpochMillis(_ ms: UInt64) -> String {
        let date = Date(timeIntervalSince1970: TimeInterval(ms) / 1000.0)
        return date.formatted(date: .abbreviated, time: .shortened)
    }
}
