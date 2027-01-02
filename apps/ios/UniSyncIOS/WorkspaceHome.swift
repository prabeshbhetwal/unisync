import SwiftUI

struct WorkspaceSummary: Decodable, Sendable, Equatable {
    let scope: String
    let spaces: Bool
    let work_safe: Bool
    let work_only: Bool
    var mailPaused: Bool { work_safe || work_only }
    let unread: Int
    let offers: Int
    let requests: Int

    /// Everything that decides which clips may be shown.
    struct Access: Equatable, Sendable {
        let scope: String
        let spaces, workSafe, workOnly: Bool
    }

    var access: Access { Access(scope: scope, spaces: spaces, workSafe: work_safe, workOnly: work_only) }
    var pending: Int { unread + offers + requests }
    /// Work Safe and a Work-only device both lock the space, so there is nothing to choose.
    var canSwitchSpace: Bool { spaces && !work_safe && !work_only }
    var spaceTitle: String? {
        guard spaces else { return nil }
        if work_safe { return "Work Safe" }
        switch scope {
        case "personal": return "Personal"
        case "work": return "Work"
        default: return "Both spaces"
        }
    }
}

struct WorkspaceHome: View {
    @Environment(\.dismiss) private var dismiss
    @Binding var path: [WorkspaceTool]
    @EnvironmentObject private var store: UniSyncStore
    @EnvironmentObject private var appearance: UniSyncAppearance
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        let summary = store.workspaceSummary
        let effective = appearance.effectiveScheme(for: scheme)
        NavigationStack(path: $path) {
            List {
                Section {
                    NavigationLink(value: WorkspaceTool.shelf) {
                        Label("Quick Shelf", systemImage: "tray.2")
                    }
                    NavigationLink(value: WorkspaceTool.stack) {
                        Label("Copied Stack", systemImage: "square.stack")
                    }
                    NavigationLink {
                        QuickShelfView(startPinned: true).navigationTitle("Pinned clips")
                    } label: { Label("Pinned clips", systemImage: "pin") }
                }
                .listRowBackground(UniSyncTokens.color("surface.raised", effective))

                Section {
                    Button { store.showCircle = true } label: {
                        Label {
                            Text("Devices").foregroundStyle(UniSyncTokens.color("text.primary", effective))
                        } icon: {
                            Image(systemName: "laptopcomputer.and.iphone")
                        }
                    }
                    NavigationLink(value: WorkspaceTool.members) {
                        Label("Team", systemImage: "person.3")
                    }
                    .badge(summary?.requests ?? 0)
                    NavigationLink(value: WorkspaceTool.inbox) {
                        Label("Team inbox", systemImage: "tray")
                    }
                    .badge((summary?.unread ?? 0) + (summary?.offers ?? 0))
                    NavigationLink {
                        TeamDispatchView().navigationTitle("Send to team")
                    } label: {
                        Label("Send to team", systemImage: "paperplane")
                    }
                    NavigationLink {
                        SpacesView().navigationTitle("Spaces")
                    } label: {
                        LabeledContent {
                            Text(summary?.spaceTitle ?? "")
                        } label: { Label("Spaces", systemImage: "rectangle.split.2x1") }
                    }
                }
                .listRowBackground(UniSyncTokens.color("surface.raised", effective))
            }
            .navigationTitle("More")
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Close") { dismiss() }
                }
            }
            .navigationBarTitleDisplayMode(.inline)
            .navigationDestination(for: WorkspaceTool.self) { tool in
                switch tool {
                case .members: TeamsView().navigationTitle("Team")
                case .shelf: QuickShelfView().navigationTitle("Quick Shelf")
                case .stack: CopiedStackView().navigationTitle("Copied Stack")
                case .inbox: TeamInboxView().navigationTitle("Team inbox")
                }
            }
            .scrollContentBackground(.hidden)
            .background(UniSyncTokens.color("surface.canvas", effective))
            .onAppear { store.refresh() }
        }
    }
}

struct WorkspaceSelection: Identifiable {
    let id = UUID()
    let stack: Bool
    let items: [UUID]

    @MainActor @ViewBuilder var destination: some View {
        let ids = items.map(\.uuidString)
        if stack {
            CopiedStackView(initialIDs: ids).navigationTitle("Copied Stack")
        } else {
            TeamDispatchView(initialIDs: ids).navigationTitle("Send to team").navigationBarTitleDisplayMode(.inline)
        }
    }
}

struct SyncClipMenu: View {
    @EnvironmentObject private var store: UniSyncStore
    @State private var syncing = false
    @State private var message: String?
    let itemID: UUID
    var isAttachment: Bool = false

    var body: some View {
        if !store.circle.peers.isEmpty {
            Menu {
                if isAttachment {
                    Section("Syncs clipboard history and preview only. Use Share to send the full original.") {
                        peerButtons
                    }
                } else {
                    peerButtons
                }
            } label: {
                VStack(alignment: .leading, spacing: 2) {
                    Label("Sync to device", systemImage: "arrow.triangle.2.circlepath")
                    if isAttachment {
                        Text("Syncs clipboard history and preview only. Use Share to send the full original.")
                            .font(.caption)
                            .foregroundStyle(.secondaryText)
                    }
                }
            }
            .disabled(syncing)
            if let message { Text(message).font(.footnote).foregroundStyle(.secondaryText) }
        }
    }

    @ViewBuilder
    private var peerButtons: some View {
        ForEach(store.circle.peers) { peer in
            Button(peer.name, systemImage: peer.platformSymbol) {
                syncing = true
                Task {
                    defer { syncing = false }
                    do {
                        let data = try await MobileWorkspace.request("workspace.sync", [
                            "item_id": itemID.uuidString, "device_id": peer.id
                        ])
                        if data["acknowledged"] as? Bool == true {
                            message = isAttachment
                                ? "History confirmed by \(peer.name)"
                                : "Synced to \(peer.name)"
                        } else {
                            message = "Waiting for \(peer.name) to confirm"
                        }
                        store.refresh()
                    } catch {
                        message = "Couldn’t reach \(peer.name). Check that it’s on, then try again."
                    }
                }
            }
        }
    }
}
