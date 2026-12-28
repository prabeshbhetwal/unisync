import SwiftUI

struct PairedComputersSection: View {
    let hosts: [RemoteComputer]
    let problem: String?
    let loading: Bool
    let refresh: () -> Void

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
                Text(problem).foregroundStyle(.secondaryText)
            } else if hosts.isEmpty { Text("No paired computers").foregroundStyle(.secondaryText) }
            Button("Refresh", systemImage: "arrow.clockwise", action: refresh)
                .disabled(loading)
        } header: {
            Text("Paired computers").foregroundStyle(.secondaryText)
        } footer: {
            Text("Allow remote changes on each personal computer. Only the settings it shares appear here.").foregroundStyle(.secondaryText)
        }
    }
}

struct RemoteComputersView: View {
    @State var host: RemoteComputer
    @State private var busy = false
    @State private var status: String?
    @State private var limit = ClipboardDownloadPolicy.limitInput(ClipboardDownloadPolicy.defaultIOSLimitBytes)
    @State private var unlimited = false
    @EnvironmentObject private var appearance: UniSyncAppearance
    @Environment(\.colorScheme) private var scheme
    @Environment(\.dockTabIsActive) private var active
    private var colors: ColorScheme { appearance.effectiveScheme(for: scheme) }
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
                LabeledContent("Last seen") {
                    if let seen = host.lastSeenDate { Text(seen, style: .relative) }
                    else { Text("Unknown") }
                }
                if host.platform == .linux, let session = host.validSnapshot?.display_session {
                    LabeledContent("Display session", value: session.label)
                }
                if let status { Text(status).font(.footnote).foregroundStyle(.secondaryText) }
                if busy { ProgressView() }
                else { Button("Refresh") { Task { await request() } } }
            }
            .listRowBackground(UniSyncTokens.color("surface.raised", colors))

            if let snapshot = host.validSnapshot {
                if host.authorized && snapshot.authorized {
                    Section {
                        controls(snapshot)
                    }
                    .listRowBackground(UniSyncTokens.color("surface.raised", colors))
                    .disabled(stale || busy || !host.canEdit || phase != .active || !active)
                }
                if !snapshot.local_only_statuses.isEmpty {
                    TitledSection("Managed on this computer") {
                        ForEach(snapshot.local_only_statuses, id: \.capability) { item in
                            HStack {
                                VStack(alignment: .leading) {
                                    Text(item.title)
                                    Text(item.enabled.map { $0 ? "Enabled" : "Disabled" } ?? "Unknown")
                                        .font(.caption).foregroundStyle(.secondaryText)
                                }
                                Spacer()
                                Text(host.platform.badge).font(.caption.weight(.medium))
                                    .padding(.horizontal, 10).padding(.vertical, 5)
                                    .background(.quaternary, in: Capsule())
                            }
                        }
                    }
                    .listRowBackground(UniSyncTokens.color("surface.raised", colors))
                }
            }
        }
        .scrollDismissesKeyboard(.interactively)
        .toolbar {
            ToolbarItemGroup(placement: .keyboard) {
                Spacer()
                Button("Done") {
                    UIApplication.shared.sendAction(#selector(UIResponder.resignFirstResponder), to: nil, from: nil, for: nil)
                }
            }
        }
        .scrollContentBackground(.hidden)
        .readableWidth()
        .background(UniSyncTokens.color("surface.canvas", colors))
        .navigationTitle(host.host_name)
        .task(id: phase == .active && active) {
            syncLimit()
            if active, phase == .active, host.online { await request() }
            else { stale = true }
        }
    }

    private func syncLimit() {
        let bytes = host.validSnapshot?.limit_bytes ?? 0
        unlimited = bytes == ClipboardDownloadPolicy.unlimitedBytes
        if !unlimited, bytes > 0 { limit = ClipboardDownloadPolicy.limitInput(bytes) }
    }

    @ViewBuilder private func controls(_ snapshot: ComputerSnapshot) -> some View {
        if snapshot.granted_scopes.contains("startup"), let enabled = snapshot.startup_enabled {
            Toggle("Open at login", isOn: binding(enabled, ComputerChange.startup))
        }
        let presets = snapshot.selectableHotkeyPresets
        if !presets.isEmpty {
            let selection = Binding<String?>(get: { snapshot.selectedHotkeyPreset }, set: { preset in
                guard let preset else { return }
                Task { await request(.hotkey(preset)) }
            })
            Picker("Hotkeys", selection: selection) {
                if snapshot.selectedHotkeyPreset == nil {
                    Text("Custom or unknown").tag(nil as String?).disabled(true)
                }
                ForEach(presets, id: \.self) { Text($0).tag(Optional($0)) }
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
                    Toggle("Unlimited", isOn: $unlimited)
                    let proposed = unlimited ? ClipboardDownloadPolicy.unlimitedBytes : ClipboardDownloadPolicy.parseLimitMiB(limit)
                    HStack {
                        if !unlimited {
                            TextField("Limit in MB", text: $limit).keyboardType(.decimalPad)
                            Text("MB").foregroundStyle(.secondaryText)
                        }
                        Button("Apply") {
                            if let proposed { Task { await request(.incoming(.sizeLimit, proposed)) } }
                        }
                        .disabled(proposed == nil || proposed == bytes)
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
            guard active, !stale, phase == .active, let allowed = change.arguments(for: host) else { return }
            args = allowed
        }
        busy = true
        status = nil
        defer {
            busy = false
            syncLimit()
        }
        do {
            let data = try await MobileWorkspace.request(change == nil ? "remote.fetchHost" : "remote.requestChange", args)
            let reply = try JSONDecoder().decode(RemoteComputer.Response.self, from: JSONSerialization.data(withJSONObject: data))
            guard host.accept(reply) else {
                stale = true
                status = reply.message?.isEmpty != false || reply.status == "confirmed" ? "No fresh confirmation. Refresh to check." : reply.message
                return
            }
            stale = !active || phase != .active
            if change != nil && host.canEdit { status = "Confirmed by \(host.host_name)" }
        } catch {
            stale = true
            status = "Couldn’t verify current settings. Refresh to check."
        }
    }
}
