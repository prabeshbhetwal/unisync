import Foundation
import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

// Only this redacted form is kept in the view after loading a saved account.
private struct MailForm: Codable, Equatable, Sendable {
    var host = ""
    var username = ""
    var port = "993"
    var mailbox = "INBOX"
    var idle = true

    var normalized: MailForm {
        let folder = mailbox.trimmingCharacters(in: .whitespacesAndNewlines)
        return MailForm(
            host: host.trimmingCharacters(in: .whitespacesAndNewlines),
            username: username.trimmingCharacters(in: .whitespacesAndNewlines),
            port: String(UInt16(port.trimmingCharacters(in: .whitespacesAndNewlines)) ?? 0),
            mailbox: folder.isEmpty ? "INBOX" : folder,
            idle: idle
        )
    }

    func sameLogin(as other: MailForm?) -> Bool {
        guard let other else { return false }
        let login = normalized
        // Use byte equality, including for Unicode usernames.
        return login.host.utf8.elementsEqual(other.host.utf8) && login.port == other.port
            && login.username.utf8.elementsEqual(other.username.utf8)
    }
}

private struct MailAccount: Codable, Sendable {
    let device: String
    let form: MailForm
    let password: String

    func request(enabled: Bool) -> [String: Any] {
        [
            "device_id": device, "enabled": enabled, "host": form.host,
            "port": Int(form.port) ?? 0, "mailbox": form.mailbox,
            "username": form.username, "password": password,
            "use_idle": form.idle, "use_tls": true,
        ]
    }
}

private struct MailProblem: Error {
    let explanation: String
    init(_ explanation: String) { self.explanation = explanation }
}

// No shared access group, cloud synchronization or plaintext fallback. A
// Keychain item can survive uninstall, so consent also requires this install's flag.
private enum MailVault {
    private static let keychain = SharedKeychainVault(account: "email-codes-v1", accessGroup: nil)
    private static let consent = "unisync.emailCodesEnabled"
    private static let removalPending = "unisync.emailCodesRemovalPending"

    static var hasAccount: Bool {
        UserDefaults.standard.bool(forKey: consent) || UserDefaults.standard.bool(forKey: removalPending)
    }

    static func removeOrphan() async {
        // A previous installation may have left an item. Never read it to infer consent.
        if !hasAccount { try? keychain.delete() }
    }

    static func load() async throws -> MailAccount? {
        guard !UserDefaults.standard.bool(forKey: removalPending) else {
            throw MailProblem("Removal is pending. Unlock your device and retry removing the account.")
        }
        guard UserDefaults.standard.bool(forKey: consent) else {
            await removeOrphan()
            return nil
        }
        do {
            guard var data = try keychain.load() else { throw SharedKeychainError.invalidData }
            defer { SharedKeychainVault.zeroize(&data) }
            return try JSONDecoder().decode(MailAccount.self, from: data)
        } catch {
            throw MailProblem("Can’t open the saved account. Unlock this device and retry, or remove the account.")
        }
    }

    static func save(_ account: MailAccount) async throws {
        do {
            var data = try JSONEncoder().encode(account)
            defer { SharedKeychainVault.zeroize(&data) }
            try Task.checkCancellation()
            try keychain.save(data)
            UserDefaults.standard.removeObject(forKey: removalPending)
            UserDefaults.standard.set(true, forKey: consent)
        } catch {
            throw MailProblem("Couldn’t save the account in Keychain. Unlock your device and try again.")
        }
    }

    static func clear() async throws {
        // Block automatic resume immediately. Keep a retry path if deletion fails.
        UserDefaults.standard.set(true, forKey: removalPending)
        do {
            try keychain.delete()
            UserDefaults.standard.removeObject(forKey: consent)
            UserDefaults.standard.removeObject(forKey: removalPending)
        } catch {
            throw MailProblem("Couldn’t remove the Keychain item. Unlock your device and retry removal.")
        }
    }
}

private struct MailState: Sendable {
    let device: String
    let running: Bool
    let connecting: Bool
    let lastError: String?
    let otpEnabled: Bool
    let pause: String?

    init(_ data: [String: Any]) throws {
        guard let device = data["device_id"] as? String, let workOnly = data["work_only"] as? Bool,
              let workSafe = data["work_safe"] as? Bool, let enabled = data["otp_enabled"] as? Bool,
              let running = data["running"] as? Bool else {
            throw MailProblem("Can’t verify access to Personal. Try again.")
        }
        self.device = device
        self.running = running
        connecting = data["connecting"] as? Bool ?? false
        lastError = data["last_error"] as? String
        self.otpEnabled = enabled
        if workOnly {
            pause = "Email codes are unavailable on work-only devices."
        } else if workSafe {
            pause = "Paused while Work Safe is active."
        } else {
            pause = nil
        }
    }
}

private struct MailStatus: Sendable {
    let saved: MailForm?
    let state: MailState
}

@MainActor
enum MailCodes {
    // Serialize vault changes and watcher transitions. The network test runs
    // outside this queue and cannot undo a later removal or verification.
    private static var previous: Task<Void, Never>?
    private static var revision: UInt64 = 0

    private static func ordered<T: Sendable>(
        _ body: @escaping @MainActor () async throws -> T
    ) async throws -> T {
        let predecessor = previous
        let operation = Task { @MainActor in
            await predecessor?.value
            try Task.checkCancellation()
            return try await body()
        }
        previous = Task { _ = await operation.result }
        return try await withTaskCancellationHandler {
            try await operation.value
        } onCancel: {
            operation.cancel()
        }
    }

    private static func state() async throws -> MailState {
        let data = try await MobileWorkspace.request("mail.state")
        return try MailState(data)
    }

    static func resume() async {
        try? await ordered {
            if !MailVault.hasAccount {
                await MailVault.removeOrphan()
                return
            }
            let current = try await state()
            guard current.pause == nil, current.otpEnabled, let account = try await MailVault.load(),
                  account.device == current.device else { return }
            try Task.checkCancellation()
            _ = try await MobileWorkspace.request("mail.resume", account.request(enabled: true))
        }
    }

    fileprivate static func status() async throws -> MailStatus {
        try await ordered {
            let current = try await state()
            guard current.pause == nil else { return MailStatus(saved: nil, state: current) }
            let account = try await MailVault.load()
            if let account, account.device != current.device {
                throw MailProblem("The saved account belongs to a different device profile. Remove it to set up email codes.")
            }
            return MailStatus(saved: account?.form, state: current)
        }
    }

    fileprivate static func verify(_ draft: MailForm, password: String, save: Bool) async throws -> String {
        let (account, attempt) = try await ordered {
            let current = try await state()
            if let pause = current.pause { throw MailProblem(pause) }
            let secret: String
            if password.isEmpty {
                guard let saved = try await MailVault.load(), saved.device == current.device,
                      draft.sameLogin(as: saved.form) else {
                    throw MailProblem("Enter an app password for this server and username.")
                }
                secret = saved.password
            } else {
                secret = password
            }
            revision &+= 1
            return (MailAccount(device: current.device, form: draft.normalized, password: secret), revision)
        }

        try Task.checkCancellation()
        let result = try await MobileWorkspace.request("mail.test", account.request(enabled: save))
        try Task.checkCancellation()
        guard result["verified"] as? Bool == true else {
            throw MailProblem(result["issue"] as? String ?? "Couldn’t verify the mailbox.")
        }
        let mode = draft.idle && result["supports_idle"] as? Bool == true ? "Checking continuously" : "Checking every 15 seconds"
        let unread = result["unseen_count"] as? Int ?? 0
        return try await ordered {
            guard attempt == revision else { throw MailProblem("Account settings changed. Try again.") }
            let latest = try await state()
            if let pause = latest.pause { throw MailProblem(pause) }
            guard latest.device == account.device else { throw MailProblem("Device profile changed. Reopen email codes.") }
            if !save { return "Connected · \(unread) unread · \(mode)" }
            guard latest.otpEnabled else { throw MailProblem("Turn on verification code sync before saving.") }
            try Task.checkCancellation()
            try await MailVault.save(account)
            try Task.checkCancellation()
            let started = try await MobileWorkspace.request("mail.start", account.request(enabled: true))
            let active = try MailState(started)
            if let pause = active.pause { return pause }
            if let error = active.lastError { throw MailProblem(error) }
            guard active.running else { return "Account saved. Checking the mail connection." }
            return "Email codes enabled · \(mode)"
        }
    }

    fileprivate static func forget() async throws {
        try await ordered {
            revision &+= 1
            let stopped = try? await MobileWorkspace.request("mail.stop")
            try await MailVault.clear()
            if stopped == nil {
                throw MailProblem("Account removed. Restart UniSync to make sure mail checks have stopped.")
            }
        }
    }
}

struct MailCodesView: View {
    @EnvironmentObject private var store: UniSyncStore
    @EnvironmentObject private var appearance: UniSyncAppearance
    @Environment(\.colorScheme) private var scheme
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.dockTabIsActive) private var active

    private struct Access: Equatable {
        let active: Bool
        let workSafe: Bool
    }
    private var canLoad: Bool { active && store.nativeReady && scenePhase != .background }
    private var workSafe: Bool { store.workspaceSummary?.work_safe == true }
    private var pause: String? {
        workSafe ? "Paused while Work Safe is active." : status?.state.pause
    }

    private enum Action { case load, test, save, forget }
    private enum Field: Hashable { case host, username, password, mailbox, port }
    @State private var form = MailForm()
    /// The person changed the form, so reloading the saved account must not replace it.
    @State private var formEdited = false
    @State private var password = ""
    @State private var status: MailStatus?
    @State private var pending: Action?
    @State private var issue: String?
    @State private var notice: String?
    @State private var confirmForget = false
    @State private var actionTask: Task<Void, Never>?
    @State private var generation: UInt64 = 0
    @FocusState private var editing: Field?

    private var effectiveScheme: ColorScheme { appearance.effectiveScheme(for: scheme) }
    private var raised: Color { UniSyncTokens.color("surface.raised", effectiveScheme) }
    private var canReuse: Bool { form.sameLogin(as: status?.saved) }
    private var valid: Bool {
        let login = form.normalized
        return pending == nil && canLoad && status != nil && pause == nil && !login.host.isEmpty
            && !login.username.isEmpty && login.port != "0" && (!password.isEmpty || canReuse)
    }

    private var stateLabel: String {
        guard canLoad else { return "Waiting" }
        if pause != nil { return "Paused" }
        guard let status else { return pending == .load ? "Checking" : "Unavailable" }
        if status.state.running { return "On" }
        if status.state.connecting { return "Connecting" }
        if status.state.lastError != nil { return "Needs attention" }
        return status.saved == nil ? "Off" : "Paused"
    }

    var body: some View {
        List {
            Section {
                LabeledContent {
                    Text(stateLabel)
                        .foregroundStyle(status?.state.running == true
                            ? UniSyncTokens.color("status.success.fg", effectiveScheme)
                            : UniSyncTokens.color("text.secondary", effectiveScheme))
                } label: {
                    Label("Check unread mail", systemImage: "envelope.badge")
                }
                Text("UniSync scans unread messages on this device without marking them as read. Codes sync to Personal only. Checks pause while Work Safe is on and on work-only devices.")
                    .font(.subheadline)
                    .foregroundStyle(.secondaryText)
                if let error = status?.state.lastError {
                    Text(error).font(.subheadline)
                }
            } footer: {
                Text("iOS can suspend mail checks in the background. Open UniSync to resume checking.").foregroundStyle(.secondaryText)
            }
            .listRowBackground(raised)

            if let pause, canLoad {
                Section { Label(pause, systemImage: "lock.fill") }
                    .listRowBackground(raised)
            } else if status != nil && canLoad {
                accountSection
                optionsSection
            }

            Section {
                if let issue {
                    Label(issue, systemImage: "exclamationmark.triangle")
                        .font(.subheadline)
                        .foregroundStyle(UniSyncTokens.color("status.danger.fg", effectiveScheme))
                } else if let notice {
                    Label(notice, systemImage: "checkmark.circle")
                        .font(.subheadline)
                        .foregroundStyle(UniSyncTokens.color("status.success.fg", effectiveScheme))
                }
                if pending != nil {
                    ProgressView(progressLabel)
                } else if let status, canLoad, pause == nil {
                    Button("Test connection") { perform(.test) }
                        .buttonStyle(UniSyncSecondaryButtonStyle(schemeOverride: effectiveScheme, fullWidth: true))
                        .disabled(!valid)
                        .accessibilityIdentifier("mail.test")
                    Button(status.saved == nil ? "Verify and enable" : "Verify and save changes") { perform(.save) }
                        .buttonStyle(UniSyncProminentButtonStyle(
                            accent: appearance.accent, schemeOverride: effectiveScheme, fullWidth: true
                        ))
                        .disabled(!valid || !status.state.otpEnabled)
                        .accessibilityIdentifier("mail.save")
                } else if canLoad && pause == nil && issue != nil {
                    Button("Retry") { perform(.load) }
                }
                if MailVault.hasAccount || status?.state.running == true {
                    Button("Turn off and remove account", role: .destructive) { confirmForget = true }
                        .disabled(pending == .forget)
                        .accessibilityIdentifier("mail.forget")
                }
            }
            .listRowBackground(raised)
        }
        .listStyle(.insetGrouped)
        .scrollContentBackground(.hidden)
        .readableWidth()
        .background(UniSyncTokens.color("surface.canvas", effectiveScheme))
        .scrollDismissesKeyboard(.interactively)
        .redacted(reason: scenePhase == .active ? [] : .privacy)
        .toolbar {
            ToolbarItemGroup(placement: .keyboard) {
                Spacer()
                Button("Done") { editing = nil }
            }
        }
        .task(id: Access(active: canLoad, workSafe: workSafe)) {
            if workSafe { reset() } else { stop() }
            if canLoad { perform(.load) }
        }
        .task(id: canLoad && pause == nil && status?.saved != nil) {
            guard canLoad, pause == nil, status?.saved != nil else { return }
            while !Task.isCancelled {
                try? await Task.sleep(for: .seconds(3))
                guard !Task.isCancelled else { return }
                if let data = try? await MobileWorkspace.request("mail.state"),
                   let state = try? MailState(data), !Task.isCancelled,
                   let current = status, current.state.device == state.device {
                    status = MailStatus(saved: current.saved, state: state)
                }
            }
        }
        .onChange(of: active && scenePhase != .background) { _, visible in
            if !visible {
                editing = nil
                password = ""
            }
        }
        // Changing tabs also ends up here. Only leaving the page forgets what was typed.
        .onDisappear { if active { reset() } else { stop() } }
        .onChange(of: issue ?? notice) { _, message in
            #if canImport(UIKit)
            if let message { UIAccessibility.post(notification: .announcement, argument: message) }
            #endif
        }
        .confirmationDialog("Turn off email codes?", isPresented: $confirmForget, titleVisibility: .visible) {
            Button("Remove account", role: .destructive) { perform(.forget) }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("This stops mail checks and removes the saved account from this device. Messages in your mailbox are unchanged.")
        }
    }

    private var accountSection: some View {
        Section {
            Menu("Use Gmail or iCloud Settings", systemImage: "envelope") {
                Button("Gmail") { usePreset("imap.gmail.com") }
                Button("iCloud Mail") { usePreset("imap.mail.me.com") }
            }
            .accessibilityIdentifier("mail.preset")
            TextField("Mail server", text: editable($form.host))
                .keyboardType(.URL)
                .focused($editing, equals: .host)
                .accessibilityIdentifier("mail.host")
            TextField("Username or email", text: editable($form.username))
                .keyboardType(.emailAddress)
                .focused($editing, equals: .username)
                .accessibilityIdentifier("mail.username")
            SecureField(canReuse ? "App password · saved" : "App password", text: editable($password))
                .privacySensitive()
                .focused($editing, equals: .password)
                .accessibilityIdentifier("mail.password")
            if canReuse {
                Text("Leave blank to keep your saved app password.").font(.footnote).foregroundStyle(.secondaryText)
            }
        } header: {
            Label("Mail account", systemImage: "lock.fill").foregroundStyle(.secondaryText)
        } footer: {
            Text("Create an app password with your mail provider and use it here. The connection needs direct TLS, usually on port 993. The account stays in Keychain on this device.").foregroundStyle(.secondaryText)
        }
        .privacySensitive()
        .textInputAutocapitalization(.never)
        .autocorrectionDisabled()
        .disabled(pending != nil)
        .listRowBackground(raised)
    }

    private func usePreset(_ host: String) {
        editable($form.host).wrappedValue = host
        editable($form.port).wrappedValue = "993"
    }

    private var optionsSection: some View {
        Section {
            LabeledContent("Mailbox") {
                TextField("INBOX", text: editable($form.mailbox))
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                    .multilineTextAlignment(.trailing)
                    .focused($editing, equals: .mailbox)
            }
            LabeledContent("Port") {
                TextField("993", text: editable($form.port))
                    .keyboardType(.numberPad)
                    .multilineTextAlignment(.trailing)
                    .focused($editing, equals: .port)
            }
            if form.normalized.port == "0" {
                Text("Enter a port from 1 to 65535.")
                    .font(.footnote)
                    .foregroundStyle(UniSyncTokens.color("status.danger.fg", effectiveScheme))
            }
            Toggle(isOn: editable($form.idle)) {
                VStack(alignment: .leading, spacing: 2) {
                    Text("Check for codes continuously")
                    Text("Waits for new mail when the provider supports it. Otherwise UniSync checks every 15 seconds.")
                        .font(.footnote)
                        .foregroundStyle(.secondaryText)
                }
            }
            .tint(appearance.accent.solid(for: effectiveScheme))
        } footer: {
            if status?.state.otpEnabled == false {
                Text("Turn on verification code sync in Settings to check email.")
                    .foregroundStyle(UniSyncTokens.color("status.warning.fg", effectiveScheme))
            }
        }
        .privacySensitive()
        .disabled(pending != nil)
        .listRowBackground(raised)
    }

    private var progressLabel: String {
        switch pending {
        case .load: "Loading settings…"
        case .forget: "Removing account…"
        default: "Verifying connection…"
        }
    }

    private func editable<Value>(_ binding: Binding<Value>) -> Binding<Value> {
        Binding(get: { binding.wrappedValue }, set: { value in
            binding.wrappedValue = value
            formEdited = true
            notice = nil
            issue = nil
        })
    }

    /// Ends the running check and forgets the password. The rest of the form stays, because getting
    /// an app password usually means leaving UniSync.
    private func stop() {
        generation &+= 1
        // Explicit removal must finish even if the view closes.
        if pending != .forget { actionTask?.cancel() }
        actionTask = nil
        pending = nil
        password = ""
        status = nil
        editing = nil
        issue = nil
        notice = nil
        confirmForget = false
    }

    private func reset() {
        stop()
        form = MailForm()
        formEdited = false
    }

    private func perform(_ action: Action) {
        guard pending == nil || (action == .forget && pending != .forget) else { return }
        if action == .forget { reset() }
        let current = generation
        pending = action
        editing = nil
        issue = nil
        notice = nil
        actionTask = Task { await run(action, generation: current) }
    }

    private func run(_ action: Action, generation current: UInt64) async {
        defer {
            if current == generation {
                pending = nil
                actionTask = nil
            }
        }
        do {
            try Task.checkCancellation()
            let message: String?
            switch action {
            case .test, .save:
                message = try await MailCodes.verify(form, password: password, save: action == .save)
            case .forget:
                try await MailCodes.forget()
                message = "Email codes turned off. Account removed."
            case .load:
                message = nil
            }
            guard current == generation, canLoad, !Task.isCancelled else { return }
            let next = try await MailCodes.status()
            guard current == generation, !Task.isCancelled else { return }
            status = next
            if action != .test || next.state.pause != nil {
                password = ""
                if action != .load || !formEdited {
                    form = next.saved ?? MailForm()
                    formEdited = false
                }
            }
            if next.state.pause == nil || action == .forget { notice = message }
        } catch {
            guard current == generation, !Task.isCancelled else { return }
            let latest: MailStatus?
            if action == .test || action == .save {
                latest = try? await MailCodes.status()
            } else {
                latest = nil
            }
            guard current == generation, !Task.isCancelled else { return }
            status = latest
            if latest == nil || latest?.state.pause != nil {
                password = ""
            }
            issue = (error as? MailProblem)?.explanation ?? "Can’t reach the sync engine. Open UniSync and try again."
        }
    }
}
