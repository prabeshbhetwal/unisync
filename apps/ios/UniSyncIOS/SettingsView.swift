import SwiftUI

struct SettingsView: View {
    @EnvironmentObject private var appearance: UniSyncAppearance
    @EnvironmentObject private var store: UniSyncStore
    var body: some View {
        NavigationStack { Form {
            Section("Appearance") {
                Picker("Theme", selection: $appearance.mode) { ForEach(ThemeMode.allCases) { Text($0.rawValue.capitalized).tag($0) } }
                AccentPicker()
            }
            Section("Clipboard & Sync") {
                Toggle("Automatic capture", isOn: $store.autoCapture).disabled(true)
                Text("Automatic capture is not available yet. Use Capture Now; iOS may ask for pasteboard permission.").font(.footnote).foregroundStyle(.secondary)
                Text("Ignored content settings are not available yet.").font(.footnote).foregroundStyle(.secondary)
            }
            Section("Keyboard & Share Extension") {
                Text("Enable the UniSync keyboard in Settings → General → Keyboard → Keyboards. Full Access is required for shared history.")
                Text("Use the system Share menu to send content to UniSync after the Share Extension is installed.")
            }
            Section("Software Updates (Sparkle)") {
                Button {
                    store.checkForUpdates()
                } label: {
                    Label(store.checkingUpdates ? "Checking Sparkle Appcast…" : "Check for Updates", systemImage: "arrow.triangle.2.circlepath")
                }
                .disabled(store.checkingUpdates)
                if let info = store.updateInfo {
                    Text(info.update_available ? "Update available: v\(info.latest_version)" : "Up to date (v\(info.current_version))")
                        .font(.footnote)
                        .foregroundStyle(.secondary)
                    if info.update_available, let url = info.download_url {
                        Button("Open Verified Release") { store.openUpdateRelease(url) }
                    }
                }
            }
            Section("Privacy & Security") { Text("Local first. Paired Circle transfers use end-to-end encryption. Without the native engine, captured items remain in memory only.") }
            Section("About UniSync") { Text("100% Free & Open Source"); Text("GPL-3.0-or-later").foregroundStyle(.secondary) }
        }.navigationTitle("Settings") }
    }
}
