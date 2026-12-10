import SwiftUI

struct SettingsView: View {
    @EnvironmentObject private var appearance: UniSyncAppearance
    @EnvironmentObject private var store: UniSyncStore
    @Environment(\.colorScheme) private var scheme

    @State private var draftMode: ClipboardDownloadMode = .sizeLimit
    @State private var draftLimitMiB: Int = 5
    @State private var exactNonWholeLimitBytes: UInt64?
    @State private var initializedDraft = false
    @State private var hasUnsavedPolicyEdits = false
    @State private var deviceNameDraft = ""
    @State private var relayURLDraft = ""
    @State private var relayTokenDraft = ""

    private var effectiveScheme: ColorScheme { appearance.effectiveScheme(for: scheme) }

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
                    .tint(appearance.accent.fg(for: effectiveScheme))
                    .id("themePicker-\(appearance.accent.rawValue)-\(effectiveScheme)")
                    VStack(alignment: .leading, spacing: 8) {
                        Text("Accent color").font(.subheadline)
                        AccentPicker()
                    }
                }
                .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))

                clipboardAndSyncSection
                    .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))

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
                                .accessibilityHidden(true)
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
                                .foregroundStyle(UniSyncTokens.color("status.warning.fg", effectiveScheme))
                                .accessibilityHidden(true)
                        }
                    }
                    Label {
                        Text("Use Paste in Clipboard to capture text, links, images or files, or Import Files to pick documents directly.")
                            .font(.footnote)
                            .foregroundStyle(.secondary)
                    } icon: {
                        Image(systemName: "doc.on.clipboard")
                            .foregroundStyle(.secondary)
                            .accessibilityHidden(true)
                    }
                }
                .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))

                Section("Privacy & Security") {
                    E2EEStatusChip(status: store.circle, accessibilityID: nil)
                    Label {
                        Text("Device keys are protected in the Apple Keychain (ThisDeviceOnly), and clipboard storage is excluded from iCloud backups.")
                            .font(.footnote)
                            .foregroundStyle(.secondary)
                    } icon: {
                        Image(systemName: "lock.shield")
                            .foregroundStyle(UniSyncTokens.color("status.success.fg", effectiveScheme))
                            .accessibilityHidden(true)
                    }
                    if !store.nativeMode {
                        Text("Local preview mode keeps clipboard items in memory for this session.")
                            .font(.footnote)
                            .foregroundStyle(.secondary)
                    }
                }
                .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))

                Section("Device & Offline Relay") {
                    HStack(spacing: 12) {
                        TextField("Device name", text: $deviceNameDraft)
                            .textInputAutocapitalization(.words)
                            .submitLabel(.done)
                            .onSubmit {
                                store.setDeviceName(deviceNameDraft)
                            }
                        Button("Save") {
                            store.setDeviceName(deviceNameDraft)
                        }
                        .frame(minHeight: 44)
                        .disabled(
                            deviceNameDraft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                                || deviceNameDraft.trimmingCharacters(in: .whitespacesAndNewlines) == store.deviceName
                        )
                    }

                    TextField("Offline relay URL (optional)", text: $relayURLDraft)
                        .keyboardType(.URL)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                    SecureField(
                        store.hasRelayToken ? "Access token saved in Keychain" : "Relay access token (optional)",
                        text: $relayTokenDraft
                    )
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                    HStack(spacing: 12) {
                        Button("Save Relay") {
                            store.configureRelay(url: relayURLDraft, token: relayTokenDraft)
                            relayTokenDraft = ""
                        }
                        .buttonStyle(UniSyncSecondaryButtonStyle(schemeOverride: effectiveScheme))
                        if !store.relayURL.isEmpty || store.hasRelayToken {
                            Button("Clear", role: .destructive) {
                                relayURLDraft = ""
                                relayTokenDraft = ""
                                store.configureRelay(url: "", token: nil)
                            }
                            .frame(minHeight: 44)
                        }
                    }
                }
                .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))

                #if UNISYNC_SIDELOAD_UPDATER
                Section("Software Updates") {
                    Button {
                        store.checkForUpdates()
                    } label: {
                        Label(
                            store.checkingUpdates ? "Checking for updates…" : "Check for Updates",
                            systemImage: "arrow.triangle.2.circlepath"
                        )
                    }
                    .disabled(store.checkingUpdates || !store.nativeReady)
                    if let info = store.updateInfo {
                        Text(info.update_available ? "Version \(info.latest_version) is available" : "Up to date · v\(info.current_version)")
                            .font(.footnote)
                            .foregroundStyle(.secondary)
                        if info.update_available, let url = info.download_url {
                            Button("Open Verified Release") { store.openUpdateRelease(url) }
                        }
                    }
                }
                .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))
                #endif

                Section("About UniSync") {
                    Text("Free and open source")
                    LabeledContent("License", value: "GPL-3.0-or-later")
                    LabeledContent("Privacy", value: "Zero telemetry · On-device E2EE")
                    if let supportURL = URL(string: "https://github.com/prabeshbhetwal/unisync") {
                        Link(destination: supportURL) {
                            Label("Source Code & Support", systemImage: "safari")
                        }
                    }
                }
                .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))
            }
            .listStyle(.insetGrouped)
            .scrollContentBackground(.hidden)
            .background(UniSyncTokens.color("surface.canvas", effectiveScheme))
            .contentMargins(.horizontal, 16, for: .scrollContent)
            .navigationTitle("Settings")
            .toolbar {
                e2eeToolbarItem(placement: .topBarTrailing, status: store.circle, accessibilityID: nil)
            }
            .onAppear {
                syncDraftFromStore(force: !initializedDraft)
                if deviceNameDraft.isEmpty { deviceNameDraft = store.deviceName }
                if relayURLDraft.isEmpty { relayURLDraft = store.relayURL }
                store.refreshClipboardPolicy()
            }
            .onChange(of: store.deviceName) { _, newName in
                deviceNameDraft = newName
            }
            .onChange(of: store.relayURL) { _, newURL in
                relayURLDraft = newURL
            }
            .onChange(of: store.clipboardPolicyState) { _, _ in
                // Preserve any unsaved local edits if a remote refresh arrives while the user is adjusting rules.
                syncDraftFromStore(force: !hasUnsavedPolicyEdits)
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
            .tint(appearance.accent.solid(for: effectiveScheme))
            .accessibilityIdentifier("settings.automaticClipboardSync")

            VStack(alignment: .leading, spacing: 6) {
                HStack(alignment: .firstTextBaseline) {
                    Label("Active on this device", systemImage: state.effective.mode.symbol)
                        .font(.subheadline.weight(.semibold))
                    Spacer()
                    UniSyncPill(text: state.usesShared ? "Circle rule" : "This device", variant: .accent)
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
            .tint(appearance.accent.fg(for: effectiveScheme))
            .id("policyPicker-\(appearance.accent.rawValue)-\(effectiveScheme)")
            .accessibilityIdentifier("settings.policy.modePicker")
            .onChange(of: draftMode) { _, newMode in
                if initializedDraft {
                    hasUnsavedPolicyEdits = (draftPolicy != store.clipboardPolicyState.effective)
                }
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
                                    hasUnsavedPolicyEdits = true
                                }
                                .font(.caption.weight(.semibold).monospacedDigit())
                                .padding(.horizontal, 12)
                                .frame(minHeight: 44)
                                .foregroundStyle(
                                    selected
                                        ? appearance.accent.onSolid(for: effectiveScheme)
                                        : UniSyncTokens.color("text.primary", effectiveScheme)
                                )
                                .background(
                                    selected
                                        ? appearance.accent.solid(for: effectiveScheme)
                                        : UniSyncTokens.color("surface.overlay", effectiveScheme),
                                    in: RoundedRectangle(cornerRadius: 8, style: .continuous)
                                )
                                .buttonStyle(.plain)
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
                                hasUnsavedPolicyEdits = true
                            }
                        ),
                        in: 1...1024
                    ) {
                        Text("Custom limit: \(draftLimitMiB) MiB")
                            .font(.footnote.monospacedDigit())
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
                        .foregroundStyle(UniSyncTokens.color("status.success.fg", effectiveScheme))
                }
                if let error = store.policyError {
                    Label(error, systemImage: "exclamationmark.triangle.fill")
                        .font(.footnote)
                        .foregroundStyle(UniSyncTokens.color("status.danger.fg", effectiveScheme))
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
            hasUnsavedPolicyEdits = false
            store.updateClipboardDownloadPolicy(draftPolicy, applyToCircle: false)
        } label: {
            Text("Use on this device")
                .multilineTextAlignment(.center)
                .frame(maxWidth: .infinity)
        }
        .buttonStyle(UniSyncSecondaryButtonStyle(schemeOverride: effectiveScheme, fullWidth: true))
        .accessibilityIdentifier("settings.policy.useLocal")
    }

    private var applyCircleButton: some View {
        Button {
            hasUnsavedPolicyEdits = false
            store.updateClipboardDownloadPolicy(draftPolicy, applyToCircle: true)
        } label: {
            Text("Apply to all paired devices")
                .multilineTextAlignment(.center)
                .frame(maxWidth: .infinity)
        }
        .buttonStyle(UniSyncProminentButtonStyle(accent: appearance.accent, schemeOverride: effectiveScheme, fullWidth: true))
        .accessibilityIdentifier("settings.policy.applyCircle")
    }

    private func syncDraftFromStore(force: Bool) {
        guard force else { return }
        initializedDraft = true
        hasUnsavedPolicyEdits = false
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
