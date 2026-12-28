import SwiftUI

private struct StorageSnapshot: Decodable {
    struct Policy: Decodable {
        let mediaTtlDays: Int
        let maxStorageMb: Int
    }

    struct Disk: Decodable {
        let databaseBytes: Int64?
        let blobsBytes: Int64?
        let clipboardCacheBytes: Int64?
        let receivedTransfersBytes: Int64?
    }

    struct Transfers: Decodable {
        let activeCount: Int
        let finishedCount: Int
        let failedCount: Int
    }

    let workSafe: Bool
    let clearSpace: String?
    let policy: Policy?
    let storage: Disk?
    let transfers: Transfers
    let maxPairingFailures: Int

    static func decode(_ object: [String: Any]) throws -> Self {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        return try decoder.decode(Self.self, from: JSONSerialization.data(withJSONObject: object))
    }
}

struct StorageControlsView: View {
    private struct ClearPreview {
        let space: String
        let count: Int
        let token: String
        var title: String {
            "Clear \(count) unpinned \(count == 1 ? "clip" : "clips") from \(space)?"
        }
    }

    private enum Field { case days, budget }
    private enum Action: String {
        case save = "controls.set_policy"
        case clean = "controls.run_gc"
        case clear = "controls.clear_finished_transfers"
        case reset = "controls.reset_pairing_lockout"

        static let retentionWarning = "Cleanup applies to all Spaces on this device. It permanently removes old media and can remove older clips, including text, to meet the storage limit. Pinned, tagged and offline clips are exempt from trimming. Expiring clips still expire."

        var title: String {
            switch self {
            case .save: "Save policy"
            case .clean: "Run cleanup"
            case .clear: "Clear finished transfers"
            case .reset: "Reset pairing lockout"
            }
        }

        var warning: String {
            switch self {
            case .save: "Automatic cleanup will use these settings. \(Self.retentionWarning)"
            case .clean: Self.retentionWarning
            case .clear: "This removes completed, declined, cancelled and failed transfers. Failed transfers lose their progress and can’t resume. Active transfers and saved files stay in place."
            case .reset: "This clears the failed pairing attempts on this device. Existing pairings stay in place."
            }
        }
    }

    @EnvironmentObject private var store: UniSyncStore
    @EnvironmentObject private var appearance: UniSyncAppearance
    @Environment(\.colorScheme) private var scheme
    @FocusState private var focused: Field?
    @State private var snapshot: StorageSnapshot?
    @State private var pending: Action?
    @State private var clearPreview: ClearPreview?
    @State private var busy = false
    @State private var errorMessage: String?
    @State private var daysDraft: String?
    @State private var budgetDraft: String?

    private var colors: ColorScheme { appearance.effectiveScheme(for: scheme) }
    private var surface: Color { UniSyncTokens.color("surface.raised", colors) }
    private var days: String { daysDraft ?? snapshot?.policy.map { String($0.mediaTtlDays) } ?? "" }
    private var budget: String { budgetDraft ?? snapshot?.policy.map { String($0.maxStorageMb) } ?? "" }
    private var validDays: Int? { Self.number(days, in: 1...365) }
    private var validBudget: Int? { Self.number(budget, in: 128...102400) }
    private var dirty: Bool {
        validDays != snapshot?.policy?.mediaTtlDays || validBudget != snapshot?.policy?.maxStorageMb
    }

    var body: some View {
        List {
            if !store.nativeReady {
                Text("Storage controls appear once UniSync has opened your history.")
                    .foregroundStyle(.secondaryText)
            } else {
                if let errorMessage {
                    Label(errorMessage, systemImage: "exclamationmark.triangle")
                        .foregroundStyle(UniSyncTokens.color("status.danger.fg", colors))
                }
                TitledSection("On this device") {
                    if let state = snapshot, !state.workSafe, let disk = state.storage {
                        LabeledContent("Database", value: Self.size(disk.databaseBytes))
                        LabeledContent("Encrypted attachments", value: Self.size(disk.blobsBytes))
                        LabeledContent("Clipboard cache", value: Self.size(disk.clipboardCacheBytes))
                        if let received = disk.receivedTransfersBytes {
                            LabeledContent("Received files", value: Self.size(received))
                        }
                    }
                    if busy {
                        ProgressView("Updating storage…")
                    } else {
                        Button("Refresh", systemImage: "arrow.clockwise") {
                            Task { await request() }
                        }
                    }
                }
                .listRowBackground(surface)

                if let state = snapshot {
                    retentionSection(state)
                        .listRowBackground(surface)
                    historySection(state)
                        .listRowBackground(surface)
                    TitledSection("Transfer history") {
                        LabeledContent("Finished", value: String(state.transfers.finishedCount))
                        LabeledContent("Failed", value: String(state.transfers.failedCount))
                        LabeledContent("Active", value: String(state.transfers.activeCount))
                        actionButton(.clear)
                            .disabled(state.transfers.finishedCount == 0)
                    }
                    .listRowBackground(surface)

                    TitledSection("Pairing security") {
                        Text("After \(state.maxPairingFailures) failed attempts, reset locally to pair again.")
                            .font(.footnote)
                            .foregroundStyle(.secondaryText)
                        actionButton(.reset)
                    }
                    .listRowBackground(surface)
                }
            }
        }
        .disabled(busy)
        .listStyle(.insetGrouped)
        .scrollContentBackground(.hidden)
        .readableWidth()
        .background(UniSyncTokens.color("surface.canvas", colors))
        .scrollDismissesKeyboard(.interactively)
        .toolbar {
            ToolbarItemGroup(placement: .keyboard) {
                Spacer()
                Button("Done") { focused = nil }
            }
        }
        .task(id: store.nativeState) {
            if store.nativeReady {
                await request()
            } else {
                pending = nil
                clearPreview = nil
                snapshot = nil
            }
        }
        .confirmationDialog(
            "\(pending?.title ?? "Confirm")?",
            isPresented: Binding(get: { pending != nil }, set: { if !$0 { pending = nil } }),
            titleVisibility: .visible,
            presenting: pending
        ) { action in
            Button(action.title, role: action == .clear || action == .clean ? .destructive : nil) {
                Task { await request(action) }
            }
            Button("Cancel", role: .cancel) {}
        } message: { action in
            Text(action.warning)
        }
        .alert(
            clearPreview?.title ?? "Clear unpinned history?",
            isPresented: Binding(get: { clearPreview != nil }, set: { if !$0 { clearPreview = nil } }),
            presenting: clearPreview
        ) { preview in
            Button("Cancel", role: .cancel) {}
            Button("Clear on this device", role: .destructive) {
                Task { await clearHistory(confirmed: preview) }
            }
        } message: { _ in
            Text("This removes history only on this device, including tagged clips and offline copies. Pinned clips, one-time codes and other devices are unaffected. This can’t be undone.")
        }
    }

    private func historySection(_ state: StorageSnapshot) -> some View {
        TitledSection("Clipboard history") {
            if state.workSafe {
                Text("Turn off Work Safe to clear history.")
            } else if let space = state.clearSpace, space == "Personal" || space == "Work" {
                Text("\(space) on this device. Pinned clips and one-time codes are kept.")
                    .font(.footnote)
                    .foregroundStyle(.secondaryText)
                Button("Clear unpinned history…") {
                    focused = nil
                    Task { await clearHistory() }
                }
                .buttonStyle(UniSyncSecondaryButtonStyle(schemeOverride: colors, fullWidth: true))
            } else {
                Text("Select Personal or Work in Spaces to clear history.")
            }
        }
    }

    private func clearHistory(confirmed: ClearPreview? = nil) async {
        guard store.nativeReady, !busy, snapshot?.workSafe == false, let space = snapshot?.clearSpace else { return }
        busy = true
        errorMessage = nil
        defer { busy = false }
        do {
            if let confirmed {
                guard confirmed.space == space else { return }
                let result = try await MobileWorkspace.request("controls.clear_unpinned_local", [
                    "confirm": true, "token": confirmed.token
                ])
                store.purgeMaterializedClips()
                store.refresh()
                snapshot = try StorageSnapshot.decode(result["status"] as? [String: Any] ?? [:])
                store.showToast("Cleared unpinned history from \(space) on this device.", kind: .success)
            } else {
                let result = try await MobileWorkspace.request("controls.preview_clear_unpinned_local")
                guard store.nativeReady, result["space"] as? String == space,
                      let count = result["count"] as? Int, count >= 0,
                      let token = result["token"] as? String, token.count == 64 else {
                    store.showToast("Refresh and review the current space again.", kind: .warning)
                    return
                }
                if count == 0 {
                    store.showToast("No eligible clips in \(space).")
                } else {
                    clearPreview = ClearPreview(space: space, count: count, token: token)
                }
            }
        } catch {
            store.showToast("Couldn’t clear history. Refresh and review the current space again.", kind: .warning)
        }
    }

    private func retentionSection(_ state: StorageSnapshot) -> some View {
        TitledSection("Keep history for") {
            if state.workSafe {
                Text("Turn off Work Safe to manage retention across all Spaces.")
            } else if state.policy == nil {
                Text("Saved storage settings are unreadable or unsupported. No settings were changed.")
            } else {
                policyField("Keep media (days)", hint: "1–365", field: .days,
                            value: Binding(get: { days }, set: { daysDraft = $0 }), valid: validDays != nil)
                policyField("Storage limit (MB)", hint: "128–102400", field: .budget,
                            value: Binding(get: { budget }, set: { budgetDraft = $0 }), valid: validBudget != nil)
                Text("The limit applies to removable history and cache. Database size and received files are separate.")
                    .font(.footnote)
                    .foregroundStyle(.secondaryText)
                Button(Action.save.title) { confirm(.save) }
                    .buttonStyle(UniSyncProminentButtonStyle(accent: appearance.accent, schemeOverride: colors, fullWidth: true))
                    .disabled(!dirty || validDays == nil || validBudget == nil)
                if dirty {
                    Button("Discard changes") {
                        daysDraft = nil
                        budgetDraft = nil
                    }
                }
                Text(Action.retentionWarning)
                    .font(.footnote)
                    .foregroundStyle(.secondaryText)
                actionButton(.clean).disabled(dirty)
            }
        }
    }

    private func policyField(_ title: String, hint: String, field: Field, value: Binding<String>, valid: Bool) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            LabeledContent(title) {
                TextField(hint, text: value)
                    .keyboardType(.numberPad)
                    .multilineTextAlignment(.trailing)
                    .monospacedDigit()
                    .focused($focused, equals: field)
                    .accessibilityLabel(title)
            }
            if !valid {
                Text("Enter a whole number in the range \(hint).")
                    .font(.footnote)
                    .foregroundStyle(UniSyncTokens.color("status.danger.fg", colors))
            }
        }
    }

    private func actionButton(_ action: Action) -> some View {
        Button(action.title) { confirm(action) }
            .buttonStyle(UniSyncSecondaryButtonStyle(schemeOverride: colors, fullWidth: true))
    }

    private func confirm(_ action: Action) {
        focused = nil
        pending = action
    }

    private func request(_ action: Action? = nil) async {
        guard store.nativeReady, !busy else { return }
        busy = true
        errorMessage = nil
        defer { busy = false }
        do {
            guard let action else {
                let response = try await MobileWorkspace.request("controls.status")
                try Task.checkCancellation()
                snapshot = try StorageSnapshot.decode(response)
                return
            }
            var args: [String: Any] = ["confirm": true]
            if action == .save {
                guard let validDays, let validBudget else { return }
                args["media_ttl_days"] = validDays
                args["max_storage_mb"] = validBudget
            } else if action == .clear {
                args["discard_failed"] = true
            }
            let response = try await MobileWorkspace.request(action.rawValue, args)
            snapshot = try StorageSnapshot.decode(response["status"] as? [String: Any] ?? [:])
            switch action {
            case .save:
                daysDraft = nil
                budgetDraft = nil
                store.showToast("Storage policy saved", kind: .success)
            case .clean:
                store.purgeMaterializedClips()
                store.refresh()
                if response["wal_checkpointed"] as? Bool == true {
                    store.showToast("Storage cleanup complete", kind: .success)
                } else {
                    errorMessage = "Cleanup finished, but the database checkpoint didn’t complete."
                }
            case .clear:
                store.refresh()
                if response["uncleared_count"] as? Int == 0 {
                    store.showToast("Finished transfers cleared", kind: .success)
                } else {
                    errorMessage = "Some transfer entries could not be cleared."
                }
            case .reset:
                store.showToast("Pairing lockout reset", kind: .success)
            }
        } catch is CancellationError {
            return
        } catch {
            errorMessage = action == nil ? "Couldn’t load storage settings. Try refreshing."
                : "Couldn’t confirm the result. Refresh to check the current settings."
        }
    }

    private static func number(_ raw: String, in range: ClosedRange<Int>) -> Int? {
        let text = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard text.allSatisfy({ $0.isASCII && $0.isNumber }),
              let value = Int(text), range.contains(value) else { return nil }
        return value
    }

    private static func size(_ bytes: Int64?) -> String {
        guard let bytes else { return "Unavailable" }
        return ByteCountFormatter.string(fromByteCount: bytes, countStyle: .binary)
    }
}
