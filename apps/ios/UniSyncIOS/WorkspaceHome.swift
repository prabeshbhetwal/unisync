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
                    NavigationLink {
                        QuickShelfView(startPinned: true).navigationTitle("Pinned clips")
                    } label: { Label("Pinned clips", systemImage: "pin") }
                    NavigationLink(value: WorkspaceTool.stack) {
                        Label("Copied Stack", systemImage: "square.stack")
                    }
                    NavigationLink(value: WorkspaceTool.inbox) {
                        Label("Team Inbox", systemImage: "tray")
                    }
                    .badge((summary?.unread ?? 0) + (summary?.offers ?? 0))
                    NavigationLink {
                        SpacesView().navigationTitle("Spaces")
                    } label: {
                        LabeledContent {
                            Text(summary?.spaceTitle ?? "")
                        } label: { Label("Spaces", systemImage: "rectangle.split.2x1") }
                    }
                    NavigationLink(value: WorkspaceTool.shelf) {
                        Label("Browse all clips", systemImage: "tray.2")
                    }
                }
                .listRowBackground(UniSyncTokens.color("surface.raised", effective))

                Section("Sharing") {
                    Button("Personal Circle", systemImage: "laptopcomputer.and.iphone") {
                        store.showCircle = true
                    }
                    NavigationLink(value: WorkspaceTool.members) {
                        Label("Teams & members", systemImage: "person.3")
                    }
                    .badge(summary?.requests ?? 0)
                    NavigationLink {
                        TeamDispatchView().navigationTitle("Send to Team")
                    } label: {
                        Label("Send to Team", systemImage: "paperplane")
                    }
                }
                .listRowBackground(UniSyncTokens.color("surface.raised", effective))
            }
            .navigationTitle("Quick Shelf")
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Close") { dismiss() }
                }
            }
            .navigationBarTitleDisplayMode(.inline)
            .navigationDestination(for: WorkspaceTool.self) { tool in
                switch tool {
                case .members: TeamsView().navigationTitle("Teams & members")
                case .shelf: QuickShelfView().navigationTitle("Quick Shelf")
                case .stack: CopiedStackView().navigationTitle("Copied Stack")
                case .inbox: TeamInboxView().navigationTitle("Team Inbox")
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
            ShareSheetView(ids: items, destination: .teams)
        }
    }
}

struct SyncClipMenu: View {
    @EnvironmentObject private var store: UniSyncStore
    @State private var syncing = false
    @State private var message: String?
    let itemID: UUID

    var body: some View {
        if !store.circle.peers.isEmpty {
            Menu {
                ForEach(store.circle.peers) { peer in
                    Button(peer.name, systemImage: peer.platformSymbol) {
                        syncing = true
                        Task {
                            defer { syncing = false }
                            do {
                                let data = try await MobileWorkspace.request("workspace.sync", [
                                    "item_id": itemID.uuidString, "device_id": peer.id
                                ])
                                message = data["acknowledged"] as? Bool == true
                                    ? "Synced to \(peer.name)" : "Waiting for \(peer.name) to confirm"
                                store.refresh()
                            } catch {
                                message = error.localizedDescription
                            }
                        }
                    }
                }
            } label: {
                Label("Sync to device", systemImage: "arrow.triangle.2.circlepath")
            }
            .disabled(syncing)
            if let message { Text(message).font(.footnote).foregroundStyle(.secondary) }
        }
    }
}
