import SwiftUI
import UserNotifications

struct SettingsView: View {
    @EnvironmentObject private var appearance: UniSyncAppearance
    @EnvironmentObject private var store: UniSyncStore
    @Environment(\.colorScheme) private var scheme

    @State private var draftLimitMiB = ClipboardDownloadPolicy.limitInput(ClipboardDownloadPolicy.defaultIOSLimitBytes)
    @State private var deviceNameDraft = ""
    @State private var relayURLDraft = ""
    @State private var relayTokenDraft = ""
    @AppStorage("workspace.remoteArrivals") private var remoteArrivals = true
    @AppStorage(BackgroundArrivals.enabledKey) private var backgroundArrivals = false
    @Environment(\.openURL) private var openURL
    @Environment(\.scenePhase) private var scenePhase
    @State private var notificationPermissionDenied = false
    @State private var requestingNotificationPermission = false
    @AppStorage("workspace.linkPreviews") private var linkPreviews = false
    @Environment(\.dockTabIsActive) private var active
    @State private var hosts: [RemoteComputer] = []
    @State private var hostProblem: String?
    @State private var loadingHosts = false
    @State private var refreshNumber = 0
    @State private var confirmingApplyToAll = false
    @State private var search = ""
    @AppStorage(TimelineSide.key) private var timelineSide = TimelineSide.right
    @State private var savingPreviewPreference = false

    private var effectiveScheme: ColorScheme { appearance.effectiveScheme(for: scheme) }

    private var draftPolicy: ClipboardDownloadPolicy? {
        let current = store.clipboardPolicyState.effective
        guard current.mode == .sizeLimit, !current.isUnlimited else { return current }
        guard let bytes = ClipboardDownloadPolicy.parseLimitMiB(draftLimitMiB) else { return nil }
        return ClipboardDownloadPolicy(mode: .sizeLimit, limitBytes: bytes)
    }

    private var customLimit: UInt64 {
        ClipboardDownloadPolicy.parseLimitMiB(draftLimitMiB) ?? ClipboardDownloadPolicy.defaultIOSLimitBytes
    }

    private struct HostRefresh: Equatable {
        struct Peer: Equatable {
            let id, name: String
            let online: Bool
        }
        let active, ready: Bool
        let peers: [Peer]
        let number: Int
    }

    private var hostRefresh: HostRefresh {
        HostRefresh(active: active, ready: store.nativeReady,
                    peers: store.circle.peers.map { .init(id: $0.id, name: $0.name, online: $0.online) },
                    number: refreshNumber)
    }

    // Load outside the filtered list so a search for a hostname can reveal this section.
    private func refreshHosts() async {
        guard active else { return }
        guard store.nativeReady else {
            hosts = []
            loadingHosts = false
            hostProblem = "Waiting for UniSync to connect."
            return
        }
        loadingHosts = true
        defer { if !Task.isCancelled { loadingHosts = false } }
        do {
            let data = try await MobileWorkspace.request("remote.listHosts")
            let list = try JSONDecoder().decode(RemoteComputer.ListResponse.self, from: JSONSerialization.data(withJSONObject: data))
            try Task.checkCancellation()
            hosts = list.hosts
            hostProblem = nil
        } catch {
            guard !Task.isCancelled else { return }
            hosts = []
            hostProblem = "Couldn’t load paired computers."
        }
    }

    var body: some View {
        let settings = IOSSetting.available.filter { $0.matches(search, hostnames: hosts.map(\.host_name)) }
        NavigationStack {
            List {
                ForEach(settings, id: \.self) { setting in
                    section(setting)
                        .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))
                }
            }
            .overlay {
                if settings.isEmpty { ContentUnavailableView.search(text: search) }
            }
            .searchable(text: $search, placement: .navigationBarDrawer(displayMode: .always), prompt: "Search settings")
            .listStyle(.insetGrouped)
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
            .background(UniSyncTokens.color("surface.canvas", effectiveScheme))
            .navigationTitle("Settings")
            .navigationBarTitleDisplayMode(.inline)
            .task(id: hostRefresh) { await refreshHosts() }
            .task(id: active && scenePhase == .active) {
                guard active, scenePhase == .active else { return }
                let denied = await withCheckedContinuation { continuation in
                    UNUserNotificationCenter.current().getNotificationSettings { @Sendable settings in
                        continuation.resume(returning: settings.authorizationStatus == .denied)
                    }
                }
                guard !Task.isCancelled, !requestingNotificationPermission else { return }
                notificationPermissionDenied = denied
            }
            .onChange(of: store.requestedSettingsSearch, initial: true) { _, term in
                guard let term else { return }
                search = term
                store.requestedSettingsSearch = nil
            }
            .onChange(of: active, initial: true) { _, visible in
                guard visible else {
                    relayTokenDraft = ""
                    // A search that a button typed should not still be there on the next visit.
                    if search == IOSSetting.codesSearch { search = "" }
                    return
                }
                syncDraftFromStore()
                if deviceNameDraft.isEmpty { deviceNameDraft = store.deviceName }
                if relayURLDraft.isEmpty { relayURLDraft = store.relayURL }
                store.refreshClipboardPolicy()
                store.refreshOtpConfig()
            }
            .onChange(of: store.deviceName) { _, name in deviceNameDraft = name }
            .onChange(of: store.relayURL) { _, url in relayURLDraft = url }
            .onChange(of: store.clipboardPolicyState) { _, _ in syncDraftFromStore() }
        }
    }

    @ViewBuilder private func section(_ setting: IOSSetting) -> some View {
        switch setting {
            case .appearance:
                TitledSection("Appearance") {
                    Picker("Theme", selection: $appearance.mode) {
                        ForEach(ThemeMode.allCases) { Text($0.displayName).tag($0) }
                    }
                    .tint(appearance.accent.fg(for: effectiveScheme))
                    .pickerStyle(.segmented)
                    .id("themePicker-\(appearance.accent.rawValue)-\(effectiveScheme)")
                    VStack(alignment: .leading, spacing: 8) {
                        Text("Accent color").font(.subheadline)
                        AccentPicker()
                    }
                    Picker("Edge timeline", selection: $timelineSide) {
                        ForEach(TimelineSide.allCases, id: \.self) { Text($0.rawValue).tag($0) }
                    }
                }

            case .clipboard: clipboardAndSyncSection
            case .computers:
                PairedComputersSection(hosts: hosts, problem: hostProblem, loading: loadingHosts) {
                    refreshNumber += 1
                }
            case .codes: otpAndShortcutsSection
            case .shortcuts:
                Section {
                    NavigationLink("Shortcuts") { shortcuts }
                }
            case .device:
                TitledSection("Device") {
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

            case .privacy:
                TitledSection("Spaces & privacy") {
                    NavigationLink("Visible spaces & Work Safe") { SpacesView().navigationTitle("Spaces") }
                    Toggle(isOn: $store.localOnlyDeletes) {
                        VStack(alignment: .leading, spacing: 4) {
                            Text("Local-only deletes")
                            Text("Remove clips from this device and keep them on your other devices.")
                                .font(.footnote)
                                .foregroundStyle(.secondaryText)
                        }
                    }
                    .tint(appearance.accent.solid(for: effectiveScheme))
                    .accessibilityIdentifier("settings.localOnlyDeletes")
                    Toggle("Arrival banners", isOn: $remoteArrivals)
                    Toggle("Background arrival notifications", isOn: Binding(
                        get: { backgroundArrivals && !notificationPermissionDenied }, set: updateBackgroundArrivals))
                        .accessibilityIdentifier("settings.backgroundArrivals")
                        .disabled(requestingNotificationPermission)
                    if notificationPermissionDenied {
                        Button("Open iOS notification settings") {
                            if let url = URL(string: UIApplication.openNotificationSettingsURLString) { openURL(url) }
                        }
                    }
                    Toggle("Fetch link titles", isOn: Binding(get: { linkPreviews }, set: { enabled in
                        savingPreviewPreference = true
                        Task {
                            defer { savingPreviewPreference = false }
                            do {
                                _ = try await MobileWorkspace.request("workspace.linkPreviews", ["enabled": enabled])
                                linkPreviews = enabled
                            } catch {
                                store.showToast("Couldn’t change link previews", kind: .warning)
                            }
                        }
                    }))
                    .disabled(savingPreviewPreference || !store.nativeReady)
                    Text("Fetching a title visits the eligible public URL when you copy it. The site sees your network address and the title can sync with the clip.")
                        .font(.footnote).foregroundStyle(.secondaryText)
                    E2EEStatusChip(status: store.circle, accessibilityID: nil)
                    Label {
                        Text("Device keys stay encrypted on this device and are excluded from iCloud backups.")
                            .font(.footnote)
                            .foregroundStyle(.secondaryText)
                    } icon: {
                        Image(systemName: "lock.shield")
                            .foregroundStyle(UniSyncTokens.color("status.success.fg", effectiveScheme))
                            .accessibilityHidden(true)
                    }
                }

            case .storage:
                TitledSection("Storage & backup") {
                    NavigationLink("Storage & transfers") { StorageControlsView().navigationTitle("Storage & transfers") }
                    NavigationLink("Encrypted backup") { VaultBackupView().navigationTitle("Encrypted backup") }
                }

            case .relay:
                TitledSection("Relay") {
                    if let warning = store.relayWarning {
                        Label(warning, systemImage: "exclamationmark.triangle")
                            .font(.footnote)
                            .foregroundStyle(UniSyncTokens.color("status.warning.fg", effectiveScheme))
                            .accessibilityIdentifier("settings.relay.warning")
                    }
                    DisclosureGroup("Custom relay server") {
                        Text("Connect a self-hosted relay for offline syncing. The relay only sees encrypted data.")
                            .font(.footnote)
                            .foregroundStyle(.secondaryText)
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
                            Button("Save relay") {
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

            case .updates:
                TitledSection("Software updates") {
                    Button {
                        store.checkForUpdates()
                    } label: {
                        Label(
                            store.checkingUpdates ? "Checking for updates…" : "Check for updates",
                            systemImage: "arrow.triangle.2.circlepath"
                        )
                    }
                    .disabled(store.checkingUpdates || !store.nativeReady)
                    if let info = store.updateInfo {
                        Text(info.update_available ? "Version \(info.latest_version) is available" : "Up to date · v\(info.current_version)")
                            .font(.footnote)
                            .foregroundStyle(.secondaryText)
                        if let notes = info.release_notes, !notes.isEmpty {
                            Text(notes)
                                .font(.footnote)
                                .foregroundStyle(.secondaryText)
                        }
                        #if UNISYNC_SIDELOAD_UPDATER
                        if info.update_available, let url = info.download_url, URL(string: url)?.pathExtension.lowercased() == "ipa" {
                            Button("Download update") { store.openUpdateRelease(url) }
                        }
                        #endif
                        if info.update_available, let releases = URL(string: "https://github.com/prabeshbhetwal/unisync/releases/latest") {
                            Link("View release notes", destination: releases)
                        }
                    }
                }

            case .about:
                TitledSection("About UniSync") {
                    LabeledContent("License", value: "GPL-3.0")
                    LabeledContent("Privacy", value: "Encrypted · No tracking")
                    #if !UNISYNC_APP_STORE
                    if let supportURL = URL(string: "https://github.com/prabeshbhetwal/unisync") {
                        Link(destination: supportURL) {
                            Label("Source code & support", systemImage: "safari")
                        }
                    }
                    #endif
                }
        }
    }

    private func updateBackgroundArrivals(_ enabled: Bool) {
        guard !requestingNotificationPermission else { return }
        guard enabled else {
            backgroundArrivals = false
            return
        }
        requestingNotificationPermission = true
        Task {
            defer { requestingNotificationPermission = false }
            do {
                let authorized = try await UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound])
                notificationPermissionDenied = !authorized
                if authorized {
                    await store.prepareBackgroundArrivalNotifications()
                    backgroundArrivals = true
                }
            } catch {
                store.showToast("Couldn’t request notification permission", kind: .warning)
            }
        }
    }

    private var shortcuts: some View {
        List {
            TitledSection("Share extension") {
                LabeledContent("Shared storage", value: UniSyncSharedContainer.isAvailable ? "Available" : "Unavailable")
                Text("Choose UniSync in Share → More. Only iOS can show whether it’s in your favorites.")
            }
            .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))
            TitledSection("Shortcuts automations") {
                Text("In Shortcuts, create a Message or Email automation. Pass the message to Capture code in UniSync.")
                if let url = URL(string: "shortcuts://") { Link("Open Shortcuts", destination: url) }
            }
            .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))
            TitledSection("Background transfers") {
                LabeledContent("Background grace", value: "Automatic on background")
                Text("iOS limits how long transfers can continue after you leave. Keep UniSync open for longer transfers.")
            }
            .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))
        }
        .scrollContentBackground(.hidden)
        .readableWidth()
        .background(UniSyncTokens.color("surface.canvas", effectiveScheme))
        .navigationTitle("Shortcuts")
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
                        .foregroundStyle(.secondaryText)
                }
            }
            .tint(appearance.accent.solid(for: effectiveScheme))
            .accessibilityIdentifier("settings.automaticClipboardSync")

            if store.activeClipboardPolicy == nil {
                if let error = store.policyError {
                    Text(error).foregroundStyle(.secondaryText)
                    Button("Retry") { store.refreshClipboardPolicy() }
                } else {
                    ProgressView("Loading clipboard rule…")
                }
            } else {
                VStack(alignment: .leading, spacing: 6) {
                    HStack(alignment: .firstTextBaseline) {
                        Label("Active on this device", systemImage: state.effective.mode.symbol)
                            .font(.subheadline.weight(.semibold))
                        Spacer()
                        UniSyncPill(text: state.usesShared ? "Rule for all devices" : "This device", variant: .accent)
                    }
                    Text(state.effective.summaryText)
                        .font(.body)
                        .accessibilityIdentifier("settings.policy.effectiveSummary")
                    if state.usesShared {
                        Text("This device local override: \(state.local.summaryText)")
                            .font(.caption)
                            .foregroundStyle(.secondaryText)
                    } else if let shared = state.shared {
                        Text("Rule for all devices: \(shared.summaryText) (this device uses its own)")
                            .font(.caption)
                            .foregroundStyle(.secondaryText)
                    } else {
                        Text("No rule for all devices yet.")
                            .font(.caption)
                            .foregroundStyle(.secondaryText)
                    }
                }
                .padding(.vertical, 4)

                Picker("Clipboard download rule", selection: Binding(
                    get: { state.effective.mode },
                    set: { mode in
                        guard mode != state.effective.mode else { return }
                        let bytes = mode == .sizeLimit ? customLimit : 0
                        store.updateClipboardDownloadPolicy(
                            ClipboardDownloadPolicy(mode: mode, limitBytes: bytes), applyToCircle: false
                        )
                    }
                )) {
                    ForEach(ClipboardDownloadMode.allCases) { mode in
                        Text(mode.title).tag(mode)
                    }
                }
                .tint(appearance.accent.fg(for: effectiveScheme))
                .id("policyPicker-\(appearance.accent.rawValue)-\(effectiveScheme)")
                .accessibilityIdentifier("settings.policy.modePicker")
                .disabled(store.savingPolicy || (store.nativeMode && !store.nativeReady))

                Text(state.effective.mode.descriptionText(automaticClipboardSync: store.automaticClipboardSync))
                    .font(.footnote)
                    .foregroundStyle(.secondaryText)

                if state.effective.mode == .sizeLimit {
                    Toggle("Set a custom limit", isOn: Binding(
                        get: { !state.effective.isUnlimited },
                        set: { enabled in
                            let bytes = enabled ? customLimit : ClipboardDownloadPolicy.unlimitedBytes
                            store.updateClipboardDownloadPolicy(
                                ClipboardDownloadPolicy(mode: .sizeLimit, limitBytes: bytes), applyToCircle: false
                            )
                        }
                    ))
                    .accessibilityIdentifier("settings.policy.customLimit")
                    .disabled(store.savingPolicy || (store.nativeMode && !store.nativeReady))

                    if state.effective.isUnlimited {
                        Text("Unlimited by size. Large attachments can use more data and storage.")
                            .font(.footnote)
                            .foregroundStyle(.secondaryText)
                    } else {
                        HStack {
                            TextField("Limit in MB", text: $draftLimitMiB)
                                .keyboardType(.decimalPad)
                                .multilineTextAlignment(.trailing)
                                .padding(.horizontal, 10)
                                .frame(maxWidth: 120, minHeight: 44)
                                .background(UniSyncTokens.color("surface.recess", effectiveScheme), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                                .overlay {
                                    RoundedRectangle(cornerRadius: 8, style: .continuous)
                                        .strokeBorder(UniSyncTokens.color("border.control", effectiveScheme), lineWidth: 1)
                                }
                                .accessibilityIdentifier("settings.policy.limitValue")
                            Text("MB per item").foregroundStyle(.secondaryText)
                            Button("Save") {
                                if let draftPolicy {
                                    store.updateClipboardDownloadPolicy(draftPolicy, applyToCircle: false)
                                }
                            }
                            .buttonStyle(.borderless)
                            .disabled(draftPolicy == nil || draftPolicy == state.effective)
                        }
                        .disabled(store.savingPolicy || (store.nativeMode && !store.nativeReady))
                        if draftPolicy == nil {
                            Text("Enter a size above 0 MB.")
                                .font(.footnote)
                                .foregroundStyle(UniSyncTokens.color("status.danger.fg", effectiveScheme))
                        }
                    }
                }

                VStack(alignment: .leading, spacing: 10) {
                    applyCircleButton
                        .disabled(draftPolicy == nil || store.savingPolicy || (store.nativeMode && !store.nativeReady))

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
            }
        } header: {
            Text("Clipboard & sync").foregroundStyle(.secondaryText)
        } footer: {
            Text("The limit applies to the combined size of each copied selection. Larger attachments stay available on demand.").foregroundStyle(.secondaryText)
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
                    Text("Sync verification codes")
                    Text("Codes found on one device appear on your other devices for a short time.")
                        .font(.footnote)
                        .foregroundStyle(.secondaryText)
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
                    Text("Delete after copying")
                    Text("Deletes a code from all your devices after you copy it.")
                        .font(.footnote)
                        .foregroundStyle(.secondaryText)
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
                    Text("Hide codes until you show them")
                    Text("Keeps codes private while you share your screen.")
                        .font(.footnote)
                        .foregroundStyle(.secondaryText)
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

            OtpRuleSettings()

            NavigationLink("Email accounts (IMAP)") { MailCodesView().navigationTitle("Email codes") }
            Text("Use a Shortcuts automation for Messages and Mail, or share selected text to UniSync.")
                .font(.footnote).foregroundStyle(.secondaryText)
            VStack(alignment: .leading, spacing: 10) {
                Button {
                    store.runTestOtpCapture()
                } label: {
                    Label("Test code capture", systemImage: "key.fill")
                        .frame(maxWidth: .infinity)
                }
                .buttonStyle(UniSyncSecondaryButtonStyle(schemeOverride: effectiveScheme))
                .accessibilityIdentifier("settings.otp.testCapture")

                if let status = store.otpStatusMessage {
                    Label(status, systemImage: "checkmark.circle.fill")
                        .font(.footnote)
                        .foregroundStyle(UniSyncTokens.color("status.success.fg", effectiveScheme))
                }
            }
            .padding(.vertical, 6)
        } header: {
            Text("Verification codes & email").foregroundStyle(.secondaryText)
        } footer: {
            Text("Shortcuts extracts the code locally. Sharing to Clipboard saves the text you select.").foregroundStyle(.secondaryText)
        }
    }

    private var applyCircleButton: some View {
        Button {
            confirmingApplyToAll = true
        } label: {
            Text("Apply to all paired devices")
                .multilineTextAlignment(.center)
                .frame(maxWidth: .infinity)
        }
        .buttonStyle(UniSyncSecondaryButtonStyle(schemeOverride: effectiveScheme, fullWidth: true))
        .accessibilityIdentifier("settings.policy.applyCircle")
        .confirmationDialog("Change this rule on all your devices?", isPresented: $confirmingApplyToAll, titleVisibility: .visible) {
            Button("Apply to all") {
                if let draftPolicy { store.updateClipboardDownloadPolicy(draftPolicy, applyToCircle: true) }
            }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("Paired devices that follow the shared rule will use: \(draftPolicy?.summaryText ?? "")")
        }
    }

    private func syncDraftFromStore() {
        let state = store.clipboardPolicyState
        if let finite = [state.effective, state.local].first(where: { $0.mode == .sizeLimit && !$0.isUnlimited }) {
            draftLimitMiB = ClipboardDownloadPolicy.limitInput(finite.limitBytes)
        } else if ClipboardDownloadPolicy.parseLimitMiB(draftLimitMiB) == nil {
            draftLimitMiB = ClipboardDownloadPolicy.limitInput(ClipboardDownloadPolicy.defaultIOSLimitBytes)
        }
    }
}
