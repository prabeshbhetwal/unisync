import SwiftUI

struct SettingsView: View {
    @EnvironmentObject private var appearance: UniSyncAppearance
    @EnvironmentObject private var store: UniSyncStore

    @State private var draftMode: ClipboardDownloadMode = .sizeLimit
    @State private var draftLimitMiB: Int = 5
    @State private var exactNonWholeLimitBytes: UInt64?
    @State private var initializedDraft = false

    private var draftPolicy: ClipboardDownloadPolicy {
        switch draftMode {
        case .off:
            return ClipboardDownloadPolicy(mode: .off, limitBytes: 0)
        case .textOnly:
            return ClipboardDownloadPolicy(mode: .textOnly, limitBytes: 0)
        case .sizeLimit:
            if let exact = exactNonWholeLimitBytes {
                return ClipboardDownloadPolicy(mode: .sizeLimit, limitBytes: exact)
            }
            return ClipboardDownloadPolicy(
                mode: .sizeLimit,
                limitBytes: UInt64(max(1, draftLimitMiB)) * ClipboardDownloadPolicy.mib
            )
        }
    }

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

                clipboardAndSyncSection

                Section("Share Extension & Storage") {
                    if store.profileResolution.isSharedAppGroup {
                        Label {
                            VStack(alignment: .leading, spacing: 2) {
                                Text("Share to UniSync Ready")
                                    .font(.subheadline.weight(.medium))
                                Text("Shared App Group (\(UniSyncSharedContainer.appGroupIdentifier)) is active. Share text, links, photos, videos, or files from other apps even when UniSync is closed.")
                                    .font(.footnote)
                                    .foregroundStyle(.secondary)
                            }
                        } icon: {
                            Image(systemName: "square.and.arrow.up.circle.fill")
                                .foregroundStyle(.tint)
                        }
                    } else {
                        Label {
                            VStack(alignment: .leading, spacing: 2) {
                                Text("Shared App Group Unavailable")
                                    .font(.subheadline.weight(.medium))
                                Text(store.profileResolution.diagnosticMessage ?? "Using this app's local storage. Enable App Group \(UniSyncSharedContainer.appGroupIdentifier) in Xcode signing & capabilities to share from other apps.")
                                    .font(.footnote)
                                    .foregroundStyle(.secondary)
                            }
                        } icon: {
                            Image(systemName: "exclamationmark.triangle.fill")
                                .foregroundStyle(.orange)
                        }
                    }
                    Label {
                        Text("Use Paste in Clipboard to capture text, links, images or files, or Import Files to pick documents directly.")
                            .font(.footnote)
                            .foregroundStyle(.secondary)
                    } icon: {
                        Image(systemName: "doc.on.clipboard")
                            .foregroundStyle(.secondary)
                    }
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
            .onAppear {
                syncDraftFromStore(force: !initializedDraft)
                store.refreshClipboardPolicy()
            }
            .onChange(of: store.clipboardPolicyState) { _, _ in
                syncDraftFromStore(force: true)
            }
        }
    }

    @ViewBuilder
    private var clipboardAndSyncSection: some View {
        let state = store.clipboardPolicyState
        Section {
            Toggle(isOn: $store.automaticClipboardSync) {
                VStack(alignment: .leading, spacing: 4) {
                    Text("Automatic clipboard sync")
                    Text("Prepare incoming text for Paste while UniSync is open.")
                        .font(.footnote)
                        .foregroundStyle(.secondary)
                }
            }
            .accessibilityIdentifier("settings.automaticClipboardSync")

            VStack(alignment: .leading, spacing: 6) {
                HStack(alignment: .firstTextBaseline) {
                    Label("Active on this device", systemImage: state.effective.mode.symbol)
                        .font(.subheadline.weight(.semibold))
                    Spacer()
                    Text(state.usesShared ? "Circle rule" : "This device")
                        .font(.caption.weight(.medium))
                        .padding(.horizontal, 8)
                        .padding(.vertical, 3)
                        .background(.tint.opacity(0.14), in: Capsule())
                        .foregroundStyle(.tint)
                }
                Text(state.effective.summaryText)
                    .font(.body)
                    .accessibilityIdentifier("settings.policy.effectiveSummary")
                if state.usesShared {
                    Text("This device local override: \(state.local.summaryText)")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                } else if let shared = state.shared {
                    Text("Circle shared rule: \(shared.summaryText) (overridden locally)")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                } else {
                    Text("No Circle-wide rule set yet.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
            }
            .padding(.vertical, 4)

            Picker("Clipboard download rule", selection: $draftMode) {
                ForEach(ClipboardDownloadMode.allCases) { mode in
                    Text(mode.title).tag(mode)
                }
            }
            .accessibilityIdentifier("settings.policy.modePicker")
            .onChange(of: draftMode) { _, newMode in
                if newMode == .sizeLimit && draftLimitMiB < 1 {
                    draftLimitMiB = 5
                }
            }

            Text(draftMode.descriptionText(automaticClipboardSync: store.automaticClipboardSync))
                .font(.footnote)
                .foregroundStyle(.secondary)

            if draftMode == .sizeLimit {
                VStack(alignment: .leading, spacing: 10) {
                    HStack {
                        Text("Maximum attachment size")
                            .font(.subheadline)
                        Spacer()
                        Text(ClipboardDownloadPolicy.formatLimit(draftPolicy.limitBytes))
                            .font(.subheadline.weight(.semibold).monospacedDigit())
                            .accessibilityIdentifier("settings.policy.limitValue")
                    }

                    ScrollView(.horizontal, showsIndicators: false) {
                        HStack(spacing: 8) {
                            ForEach(ClipboardDownloadPolicy.presetMiBValues, id: \.self) { mib in
                                let selected = exactNonWholeLimitBytes == nil && draftLimitMiB == mib
                                Button("\(mib) MiB") {
                                    exactNonWholeLimitBytes = nil
                                    draftLimitMiB = mib
                                }
                                .buttonStyle(.bordered)
                                .tint(selected ? .accentColor : .secondary)
                                .controlSize(.small)
                                .frame(minHeight: 44)
                                .accessibilityAddTraits(selected ? .isSelected : [])
                            }
                        }
                    }

                    Stepper(
                        value: Binding(
                            get: { draftLimitMiB },
                            set: { newValue in
                                exactNonWholeLimitBytes = nil
                                draftLimitMiB = max(1, min(1024, newValue))
                            }
                        ),
                        in: 1...1024
                    ) {
                        Text("Custom limit: \(draftLimitMiB) MiB")
                            .font(.footnote)
                    }
                    .frame(minHeight: 44)
                }
                .padding(.vertical, 4)
            }

            VStack(alignment: .leading, spacing: 10) {
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 10) {
                        applyLocalButton
                        applyCircleButton
                    }
                    VStack(spacing: 10) {
                        applyLocalButton
                        applyCircleButton
                    }
                }
                .disabled(store.savingPolicy || (store.nativeMode && !store.nativeReady))

                if store.savingPolicy {
                    ProgressView("Saving clipboard rule…")
                        .font(.footnote)
                }
                if let status = store.policyStatusMessage {
                    Label(status, systemImage: "checkmark.circle")
                        .font(.footnote)
                        .foregroundStyle(.secondary)
                }
                if let error = store.policyError {
                    Label(error, systemImage: "exclamationmark.triangle.fill")
                        .font(.footnote)
                        .foregroundStyle(.red)
                }
            }
            .padding(.vertical, 4)
        } header: {
            Text("Clipboard & Sync")
        } footer: {
            Text("Size limits are enforced on this receiving device per copied item's total attachment bytes. \"Apply to all paired devices\" propagates your choice across the Circle, including devices previously set locally; a later local change overrides until a newer shared rule is applied. Manual Download and Keep Offline always stay available.")
        }
    }

    private var applyLocalButton: some View {
        Button {
            store.updateClipboardDownloadPolicy(draftPolicy, applyToCircle: false)
        } label: {
            Text("Use on this device")
                .font(.subheadline.weight(.medium))
                .multilineTextAlignment(.center)
                .frame(maxWidth: .infinity, minHeight: 44)
        }
        .buttonStyle(.bordered)
        .accessibilityIdentifier("settings.policy.useLocal")
    }

    private var applyCircleButton: some View {
        Button {
            store.updateClipboardDownloadPolicy(draftPolicy, applyToCircle: true)
        } label: {
            Text("Apply to all paired devices")
                .font(.subheadline.weight(.semibold))
                .multilineTextAlignment(.center)
                .frame(maxWidth: .infinity, minHeight: 44)
        }
        .buttonStyle(.borderedProminent)
        .accessibilityIdentifier("settings.policy.applyCircle")
    }

    private func syncDraftFromStore(force: Bool) {
        guard force else { return }
        initializedDraft = true
        let effective = store.clipboardPolicyState.effective
        draftMode = effective.mode
        if effective.mode == .sizeLimit && effective.limitBytes > 0 {
            if effective.limitBytes % ClipboardDownloadPolicy.mib == 0 {
                exactNonWholeLimitBytes = nil
                draftLimitMiB = max(1, Int(effective.limitBytes / ClipboardDownloadPolicy.mib))
            } else {
                exactNonWholeLimitBytes = effective.limitBytes
                draftLimitMiB = max(1, Int((effective.limitBytes + ClipboardDownloadPolicy.mib - 1) / ClipboardDownloadPolicy.mib))
            }
        } else {
            exactNonWholeLimitBytes = nil
            let localBytes = store.clipboardPolicyState.local.limitBytes
            if localBytes > 0 && localBytes % ClipboardDownloadPolicy.mib == 0 {
                draftLimitMiB = max(1, Int(localBytes / ClipboardDownloadPolicy.mib))
            } else {
                draftLimitMiB = 5
            }
        }
    }
}
