import SwiftUI

struct SettingsView: View {
    @EnvironmentObject private var appearance: UniSyncAppearance
    @EnvironmentObject private var store: UniSyncStore

    var body: some View {
        NavigationStack {
            List {
                Section("Appearance") {
                    Picker("Theme", selection: $appearance.mode) {
                        ForEach(ThemeMode.allCases) { Text($0.rawValue.capitalized).tag($0) }
                    }
                    VStack(alignment: .leading) {
                        Text("Accent colour").font(.subheadline)
                        AccentPicker()
                    }
                }
                Section("Clipboard & Sync") {
                    Label("Capture on demand", systemImage: "doc.on.clipboard")
                    Text("Use Paste in Clipboard to capture text, links, images or files. Import Files lets you choose documents from Files.")
                        .font(.subheadline).foregroundStyle(.secondary)
                }
                Section("Privacy & Security") {
                    E2EEStatusChip(status: store.circle)
                    if !store.nativeMode {
                        Text("Local preview mode keeps clipboard items in memory for this session.")
                            .font(.footnote).foregroundStyle(.secondary)
                    }
                }
                Section("Software Updates") {
                    Button {
                        store.checkForUpdates()
                    } label: {
                        Label(store.checkingUpdates ? "Checking for updates…" : "Check for Updates", systemImage: "arrow.triangle.2.circlepath")
                    }
                    .disabled(store.checkingUpdates || !store.nativeReady)
                    if let info = store.updateInfo {
                        Text(info.update_available ? "Version \(info.latest_version) is available" : "Up to date · v\(info.current_version)")
                            .font(.footnote).foregroundStyle(.secondary)
                        if info.update_available, let url = info.download_url {
                            Button("Open Verified Release") { store.openUpdateRelease(url) }
                        }
                    }
                }
                Section("About UniSync") {
                    Text("Free and open source")
                    LabeledContent("Licence", value: "GPL-3.0-or-later")
                }
            }
            .listStyle(.insetGrouped)
            .contentMargins(.horizontal, 16, for: .scrollContent)
            .navigationTitle("Settings")
        }
    }
}
