import SwiftUI

struct PairedComputersSection: View {
    @EnvironmentObject private var store: UniSyncStore
    @State private var hosts: [RemoteComputer] = []
    @State private var problem: String?
    @State private var loading = false

    var body: some View {
        Section {
            ForEach(hosts) { host in
                NavigationLink {
                    RemoteComputersView(host: host)
                } label: {
                    LabeledContent {
                        Text(host.online ? "Online" : "Offline")
                    } label: {
                        Label(host.host_name, systemImage: "desktopcomputer")
                    }
                }
            }
            if loading { ProgressView() }
            else if let problem {
                Text(problem).foregroundStyle(.secondary)
                Button("Retry") { Task { await refresh() } }
            } else if hosts.isEmpty { Text("No paired computers").foregroundStyle(.secondary) }
        } header: {
            Text("Paired computers")
        } footer: {
            Text("Allow remote changes on each personal computer. Only the settings it shares appear here.")
        }
        .task(id: store.nativeReady) { await refresh() }
    }

    private func refresh() async {
        guard store.nativeReady else {
            hosts = []
            problem = "Waiting for UniSync to connect."
            return
        }
        loading = true
        defer { loading = false }
        do {
            let data = try await MobileWorkspace.request("remote.listHosts")
            let list = try JSONDecoder().decode(RemoteComputer.ListResponse.self, from: JSONSerialization.data(withJSONObject: data))
            try Task.checkCancellation()
            hosts = list.hosts
            problem = nil
        } catch {
            guard !Task.isCancelled else { return }
            hosts = []
            problem = "Couldn’t load paired computers."
        }
    }
}

struct RemoteComputersView: View {
    @State var host: RemoteComputer
    @State private var busy = false
    @State private var status: String?
    @State private var limit = ""
    @State private var stale = true
    @Environment(\.scenePhase) private var phase

    var body: some View {
        List {
            Section {
                if !host.online || host.validSnapshot?.online == false {
                    Label("Offline · Last known settings", systemImage: "wifi.slash")
                } else if !host.authorized || host.validSnapshot?.authorized == false {
                    Label("Enable access on this computer.", systemImage: "lock")
                } else if stale {
                    Text("Last known settings · Refresh to make changes")
                } else {
                    Label("Online", systemImage: "checkmark.circle")
                }
                let seen = host.validSnapshot?.last_seen_ms ?? host.last_seen_ms
                if seen > 0 {
                    LabeledContent("Last seen") { Text(Date(timeIntervalSince1970: Double(seen) / 1000), style: .relative) }
                }
                if host.platform == .linux, let session = host.validSnapshot?.display_session {
                    LabeledContent("Display session", value: session.label)
                }
                if let status { Text(status).font(.footnote).foregroundStyle(.secondary) }
                if busy { ProgressView() }
                else { Button("Refresh") { Task { await request() } } }
            }

            if let snapshot = host.validSnapshot {
                if host.authorized && snapshot.authorized {
                    Section {
                        controls(snapshot)
                    }
                    .disabled(stale || busy || !host.canEdit || phase != .active)
                }
                if !snapshot.local_only_statuses.isEmpty {
                    Section("Managed on this computer") {
                        ForEach(snapshot.local_only_statuses, id: \.capability) { item in
                            HStack {
                                VStack(alignment: .leading) {
                                    Text(item.title)
                                    Text(item.enabled.map { $0 ? "Enabled" : "Disabled" } ?? "Unknown")
                                        .font(.caption).foregroundStyle(.secondary)
                                }
                                Spacer()
                                Text(host.platform.badge).font(.caption.weight(.medium))
                                    .padding(.horizontal, 10).padding(.vertical, 5)
                                    .background(.quaternary, in: Capsule())
                            }
                        }
                    }
                }
            }
        }
        .navigationTitle(host.host_name)
        .task(id: phase) {
            if let bytes = host.validSnapshot?.limit_bytes { limit = ClipboardDownloadPolicy.limitInput(bytes) }
            if phase == .active, host.online { await request() }
            else { stale = true }
        }
    }

    @ViewBuilder private func controls(_ snapshot: ComputerSnapshot) -> some View {
        if snapshot.granted_scopes.contains("startup"), let enabled = snapshot.startup_enabled {
            Toggle("Open at login", isOn: binding(enabled, ComputerChange.startup))
        }
        if snapshot.granted_scopes.contains("hotkeys"), let preset = snapshot.hotkey_preset,
           !snapshot.available_hotkey_presets.isEmpty {
            Picker("Hotkeys", selection: binding(preset, ComputerChange.hotkey)) {
                ForEach(snapshot.available_hotkey_presets, id: \.self) { Text($0).tag($0) }
            }
        }
        if snapshot.granted_scopes.contains("work_safe"), let safe = snapshot.work_safe {
            Toggle("Work Safe", isOn: binding(safe, ComputerChange.workSafe))
        }
        if snapshot.granted_scopes.contains("sync_policy") {
            if let automatic = snapshot.auto_sync {
                Toggle("Automatic sync", isOn: binding(automatic, ComputerChange.automatic))
            }
            if let mode = snapshot.incoming_mode {
                let bytes = snapshot.limit_bytes ?? 0
                Picker("Incoming clips", selection: binding(mode) {
                    .incoming($0, bytes > 0 ? bytes : ClipboardDownloadPolicy.defaultIOSLimitBytes)
                }) {
                    ForEach(ClipboardDownloadMode.allCases) { Text($0.title).tag($0) }
                }
                if mode == .sizeLimit {
                    HStack {
                        TextField("Limit in MB", text: $limit).keyboardType(.decimalPad)
                        Text("MB").foregroundStyle(.secondary)
                        Button("Apply") {
                            if let bytes = ClipboardDownloadPolicy.parseLimitMiB(limit) {
                                Task { await request(.incoming(.sizeLimit, bytes)) }
                            }
                        }
                        .disabled(ClipboardDownloadPolicy.parseLimitMiB(limit) == nil)
                    }
                }
            }
        }
    }

    private func binding<Value>(_ value: Value, _ change: @escaping (Value) -> ComputerChange) -> Binding<Value> {
        Binding(get: { value }, set: { newValue in
            Task { await request(change(newValue)) }
        })
    }

    private func request(_ change: ComputerChange? = nil) async {
        guard !busy else { return }
        var args: [String: Any] = ["device_id": host.id]
        if let change {
            guard !stale, phase == .active, let allowed = change.arguments(for: host) else { return }
            args = allowed
        }
        busy = true
        status = nil
        defer {
            busy = false
            if let bytes = host.validSnapshot?.limit_bytes { limit = ClipboardDownloadPolicy.limitInput(bytes) }
        }
        do {
            let data = try await MobileWorkspace.request(change == nil ? "remote.fetchHost" : "remote.requestChange", args)
            let reply = try JSONDecoder().decode(RemoteComputer.Response.self, from: JSONSerialization.data(withJSONObject: data))
            guard host.accept(reply) else {
                stale = true
                status = reply.message.isEmpty || reply.status == "confirmed" ? "No fresh confirmation. Refresh to check." : reply.message
                return
            }
            stale = phase != .active
            if change != nil && host.canEdit { status = "Confirmed by \(host.host_name)" }
        } catch {
            stale = true
            status = "Couldn’t verify current settings. Refresh to check."
        }
    }
}
