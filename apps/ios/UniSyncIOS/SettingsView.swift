import SwiftUI

struct SettingsView: View {
    @EnvironmentObject private var appearance: UniSyncAppearance
    @EnvironmentObject private var store: UniSyncStore
    @Environment(\.colorScheme) private var scheme

    @State private var draftMode: ClipboardDownloadMode = .sizeLimit
    @State private var draftLimitMiB: Int = 5
    @State private var exactNonWholeLimitBytes: UInt64?
    @State private var initializedDraft = false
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

                otpAndShortcutsSection
                    .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))

                Section("Device") {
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
                }
                .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))

                Section("Privacy & Security") {
                    E2EEStatusChip(status: store.circle, accessibilityID: nil)
                    Label {
                        Text("Device keys stay encrypted on this device and are excluded from iCloud backups.")
                            .font(.footnote)
                            .foregroundStyle(.secondary)
                    } icon: {
                        Image(systemName: "lock.shield")
                            .foregroundStyle(UniSyncTokens.color("status.success.fg", effectiveScheme))
                            .accessibilityHidden(true)
                    }
                }
                .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))

                Section("Advanced") {
                    DisclosureGroup("Custom Relay Server") {
                        Text("Connect a self-hosted relay for offline syncing. The relay only sees encrypted data.")
                            .font(.footnote)
                            .foregroundStyle(.secondary)
                        TextField("Relay URL (optional)", text: $relayURLDraft)
                            .keyboardType(.URL)
                            .textInputAutocapitalization(.never)
                            .autocorrectionDisabled()
                        SecureField(
                            store.hasRelayToken ? "Access token saved" : "Access token (optional)",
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
                }
                .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))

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
                        if let notes = info.release_notes, !notes.isEmpty {
                            Text(notes)
                                .font(.footnote)
                                .foregroundStyle(.secondary)
                        }
                        #if UNISYNC_SIDELOAD_UPDATER
                        if info.update_available, let url = info.download_url {
                            Button("Download Update") { store.openUpdateRelease(url) }
                        }
                        #else
                        if info.update_available, let releases = URL(string: "https://github.com/prabeshbhetwal/unisync/releases/latest") {
                            Link("View release notes", destination: releases)
                        }
                        #endif
                    }
                }
                .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))

                Section("About UniSync") {
                    LabeledContent("License", value: "GPL-3.0")
                    LabeledContent("Privacy", value: "Encrypted · No tracking")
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
                store.refreshOtpConfig()
            }
            .onChange(of: store.deviceName) { _, newName in
                deviceNameDraft = newName
            }
            .onChange(of: store.relayURL) { _, newURL in
                relayURLDraft = newURL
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
                if newMode == .sizeLimit && draftLimitMiB < 1 {
                    draftLimitMiB = 5
                }
                if initializedDraft && draftPolicy.normalized != store.clipboardPolicyState.effective.normalized {
                    store.updateClipboardDownloadPolicy(draftPolicy, applyToCircle: false)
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
                            ForEach(ClipboardDownloadPolicy.presetMiBValues, id: \.self) { mb in
                                let selected = exactNonWholeLimitBytes == nil && draftLimitMiB == mb
                                Button("\(mb) MB") {
                                    exactNonWholeLimitBytes = nil
                                    draftLimitMiB = mb
                                    store.updateClipboardDownloadPolicy(
                                        ClipboardDownloadPolicy(
                                            mode: .sizeLimit,
                                            limitBytes: UInt64(max(1, mb)) * ClipboardDownloadPolicy.mib
                                        ),
                                        applyToCircle: false
                                    )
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
                                let clamped = max(1, min(1024, newValue))
                                draftLimitMiB = clamped
                                store.updateClipboardDownloadPolicy(
                                    ClipboardDownloadPolicy(
                                        mode: .sizeLimit,
                                        limitBytes: UInt64(clamped) * ClipboardDownloadPolicy.mib
                                    ),
                                    applyToCircle: false
                                )
                            }
                        ),
                        in: 1...1024
                    ) {
                        Text("Custom limit: \(draftLimitMiB) MB")
                            .font(.footnote.monospacedDigit())
                    }
                    .frame(minHeight: 44)
                }
                .padding(.vertical, 4)
            }

            VStack(alignment: .leading, spacing: 10) {
                applyCircleButton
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
            Text("Changes apply immediately on this device. Larger attachments stay available on demand.")
        }
    }

    @ViewBuilder
    private var otpAndShortcutsSection: some View {
        Section {
            Toggle(
                isOn: Binding(
                    get: { store.otpConfig.enabled },
                    set: { enabled in
                        var next = store.otpConfig
                        next.enabled = enabled
                        store.updateOtpConfig(next)
                    }
                )
            ) {
                VStack(alignment: .leading, spacing: 2) {
                    Text("Enable OTP Sync")
                    Text("Sync extracted verification codes ephemerally across your Circle.")
                        .font(.footnote)
                        .foregroundStyle(.secondary)
                }
            }
            .tint(appearance.accent.solid(for: effectiveScheme))
            .accessibilityIdentifier("settings.otp.enabled")

            Toggle(
                isOn: Binding(
                    get: { store.otpConfig.burnAfterPaste },
                    set: { burn in
                        var next = store.otpConfig
                        next.burnAfterPaste = burn
                        store.updateOtpConfig(next)
                    }
                )
            ) {
                VStack(alignment: .leading, spacing: 2) {
                    Text("Burn after paste")
                    Text("Immediately purge a code from your Circle after copying it.")
                        .font(.footnote)
                        .foregroundStyle(.secondary)
                }
            }
            .tint(appearance.accent.solid(for: effectiveScheme))
            .accessibilityIdentifier("settings.otp.burnAfterPaste")

            Toggle(
                isOn: Binding(
                    get: { store.otpConfig.maskByDefault },
                    set: { mask in
                        var next = store.otpConfig
                        next.maskByDefault = mask
                        store.updateOtpConfig(next)
                    }
                )
            ) {
                VStack(alignment: .leading, spacing: 2) {
                    Text("Mask codes by default")
                    Text("Hide verification digits until you tap the eye icon (safe for screen sharing).")
                        .font(.footnote)
                        .foregroundStyle(.secondary)
                }
            }
            .tint(appearance.accent.solid(for: effectiveScheme))
            .accessibilityIdentifier("settings.otp.maskByDefault")

            Picker(
                "Code expiration",
                selection: Binding(
                    get: { store.otpConfig.defaultTtlSecs },
                    set: { ttl in
                        var next = store.otpConfig
                        next.defaultTtlSecs = ttl
                        store.updateOtpConfig(next)
                    }
                )
            ) {
                ForEach(OtpConfig.ttlPresetSeconds, id: \.self) { seconds in
                    Text("\(seconds / 60) min").tag(seconds)
                }
            }
            .tint(appearance.accent.fg(for: effectiveScheme))
            .accessibilityIdentifier("settings.otp.ttl")

            VStack(alignment: .leading, spacing: 10) {
                HStack(spacing: 8) {
                    Image(systemName: "bolt.horizontal.circle.fill")
                        .font(.title3)
                        .foregroundStyle(appearance.accent.fg(for: effectiveScheme))
                        .accessibilityHidden(true)
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Apple Shortcuts Personal Automation")
                            .font(.subheadline.weight(.semibold))
                        Text("Forward SMS & Mail 2FA codes automatically with zero raw message storage.")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                }

                VStack(alignment: .leading, spacing: 6) {
                    Label("1. Open Shortcuts → Automation → + → Message or Email containing \"code\".", systemImage: "1.circle.fill")
                        .font(.footnote)
                        .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                    Label("2. Choose \"Capture OTP in UniSync\" and set it to \"Run Immediately\".", systemImage: "2.circle.fill")
                        .font(.footnote)
                        .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                }
                .padding(10)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(
                    UniSyncTokens.color("surface.overlay", effectiveScheme),
                    in: RoundedRectangle(cornerRadius: 10, style: .continuous)
                )

                Button {
                    store.runTestOtpCapture()
                    store.requestedTab = 0
                } label: {
                    Label("Test OTP Capture", systemImage: "key.fill")
                        .frame(maxWidth: .infinity)
                }
                .buttonStyle(UniSyncProminentButtonStyle(accent: appearance.accent, schemeOverride: effectiveScheme, fullWidth: true))
                .accessibilityIdentifier("settings.otp.testCapture")

                if let status = store.otpStatusMessage {
                    Label(status, systemImage: "checkmark.circle.fill")
                        .font(.footnote)
                        .foregroundStyle(UniSyncTokens.color("status.success.fg", effectiveScheme))
                }
            }
            .padding(.vertical, 6)
        } header: {
            Text("OTP & Shortcuts Automation")
        } footer: {
            Text("Only the extracted verification code and short service label are synced. Full SMS and email bodies never leave this device.")
        }
    }

    private var applyCircleButton: some View {
        Button {
            store.updateClipboardDownloadPolicy(draftPolicy, applyToCircle: true)
        } label: {
            Text("Apply to all paired devices")
                .multilineTextAlignment(.center)
                .frame(maxWidth: .infinity)
        }
        .buttonStyle(UniSyncSecondaryButtonStyle(schemeOverride: effectiveScheme, fullWidth: true))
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
