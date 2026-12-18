import Foundation
import SwiftUI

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
            port: String(UInt16(port) ?? 0),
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

    static func load() async throws -> MailAccount? {
        guard UserDefaults.standard.bool(forKey: consent) else { return nil }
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
            try keychain.save(data)
            UserDefaults.standard.set(true, forKey: consent)
        } catch {
            throw MailProblem("Couldn’t save the account in Keychain. Unlock your device and try again.")
        }
    }

    static func clear() async throws {
        UserDefaults.standard.removeObject(forKey: consent)
        do {
            try keychain.delete()
        } catch {
            throw MailProblem("Couldn’t remove the Keychain item. Unlock your device and retry removal.")
        }
    }
}

private struct MailStatus: Sendable {
    let saved: MailForm?
    let running: Bool
    let otpEnabled: Bool
}

@MainActor
enum MailCodes {
    // Awaiting Keychain and the native bridge yields the main actor. Serialize
    // transitions so a foreground callback cannot restart a forgotten account.
    private static var previous: Task<Void, Never>?

    private static func ordered<T: Sendable>(
        _ body: @escaping @MainActor () async throws -> T
    ) async throws -> T {
        let predecessor = previous
        let operation = Task { @MainActor in
            await predecessor?.value
            return try await body()
        }
        previous = Task { _ = await operation.result }
        return try await operation.value
    }

    static func resume() async {
        try? await ordered {
            guard let account = try await MailVault.load() else { return }
            _ = try await MobileWorkspace.request("mail.resume", account.request(enabled: true))
        }
    }

    fileprivate static func status() async throws -> MailStatus {
        try await ordered {
            let state = try await MobileWorkspace.request("mail.state")
            let account = try await MailVault.load()
            if let account, account.device != (state["device_id"] as? String) {
                throw MailProblem("The saved account belongs to a different device profile. Remove it to set up email codes.")
            }
            return MailStatus(
                saved: account?.form, running: state["running"] as? Bool == true,
                otpEnabled: state["otp_enabled"] as? Bool == true
            )
        }
    }

    fileprivate static func verify(_ draft: MailForm, password: String, save: Bool) async throws -> String {
        try await ordered {
            let state = try await MobileWorkspace.request("mail.state")
            guard let device = state["device_id"] as? String else {
                throw MailProblem("Can’t find this device profile. Restart UniSync and try again.")
            }
            let secret: String
            if password.isEmpty {
                guard let saved = try await MailVault.load(), saved.device == device, draft.sameLogin(as: saved.form) else {
                    throw MailProblem("Enter an app password for this server and username.")
                }
                secret = saved.password
            } else {
                secret = password
            }
            let account = MailAccount(device: device, form: draft.normalized, password: secret)
            let result = try await MobileWorkspace.request("mail.test", account.request(enabled: save))
            guard result["verified"] as? Bool == true else {
                throw MailProblem(result["issue"] as? String ?? "Couldn’t verify the mailbox.")
            }
            let supportsIdle = result["supports_idle"] as? Bool == true
            let mode = draft.idle && supportsIdle ? "IMAP IDLE ready" : "Polling"
            if !save {
                let unread = result["unseen_count"] as? Int ?? 0
                return "Connected · \(unread) unread · \(mode)"
            }

            let latest = try await MobileWorkspace.request("mail.state")
            guard latest["otp_enabled"] as? Bool == true, latest["device_id"] as? String == device else {
                throw MailProblem("Check your device profile and enable OTP Sync before saving.")
            }
            try await MailVault.save(account)
            let started = try await MobileWorkspace.request("mail.start", account.request(enabled: true))
            guard started["running"] as? Bool == true else {
                return "Account saved. Turn on OTP Sync to start checking mail."
            }
            return "Email codes enabled · \(mode)"
        }
    }

    fileprivate static func forget() async throws {
        try await ordered {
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

    private enum Action { case load, test, save, forget }
    private enum Field: Hashable { case host, username, password, mailbox, port }
    @State private var form = MailForm()
    @State private var password = ""
    @State private var status: MailStatus?
    @State private var pending: Action?
    @State private var issue: String?
    @State private var notice: String?
    @State private var confirmForget = false
    @FocusState private var editing: Field?

    private var effectiveScheme: ColorScheme { appearance.effectiveScheme(for: scheme) }
    private var raised: Color { UniSyncTokens.color("surface.raised", effectiveScheme) }
    private var canReuse: Bool { form.sameLogin(as: status?.saved) }
    private var valid: Bool {
        let login = form.normalized
        return pending == nil && store.nativeReady && status != nil && !login.host.isEmpty
            && !login.username.isEmpty && login.port != "0" && (!password.isEmpty || canReuse)
    }

    private var stateLabel: String {
        guard let status, store.nativeReady else { return "Unavailable" }
        if status.running { return "On" }
        return status.saved == nil ? "Off" : "Paused"
    }

    var body: some View {
        List {
            Section {
                LabeledContent {
                    Text(stateLabel)
                        .foregroundStyle(status?.running == true
                            ? UniSyncTokens.color("status.success.fg", effectiveScheme)
                            : UniSyncTokens.color("text.secondary", effectiveScheme))
                } label: {
                    Label("Check unread mail", systemImage: "envelope.badge")
                }
                Text("UniSync scans short previews on this device without marking mail as read. Codes and service details sync to your Circle.")
                    .font(.subheadline)
                    .foregroundStyle(.secondary)
            } footer: {
                Text("iOS can suspend mail checks in the background. Open UniSync to resume checking.")
            }
            .listRowBackground(raised)

            if status != nil && store.nativeReady {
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
                } else if let status, store.nativeReady {
                    Button("Test connection") { perform(.test) }
                        .buttonStyle(UniSyncSecondaryButtonStyle(schemeOverride: effectiveScheme, fullWidth: true))
                        .disabled(!valid)
                        .accessibilityIdentifier("mail.test")
                    Button(status.saved == nil ? "Verify and enable" : "Verify and save changes") { perform(.save) }
                        .buttonStyle(UniSyncProminentButtonStyle(
                            accent: appearance.accent, schemeOverride: effectiveScheme, fullWidth: true
                        ))
                        .disabled(!valid || !status.otpEnabled)
                        .accessibilityIdentifier("mail.save")
                } else {
                    Button("Retry") { perform(.load) }
                }
                if status?.saved != nil || status?.running == true || (status == nil && issue != nil) {
                    Button("Turn off and remove account", role: .destructive) { confirmForget = true }
                        .disabled(pending != nil)
                        .accessibilityIdentifier("mail.forget")
                }
            }
            .listRowBackground(raised)
        }
        .listStyle(.insetGrouped)
        .scrollContentBackground(.hidden)
        .background(UniSyncTokens.color("surface.canvas", effectiveScheme))
        .scrollDismissesKeyboard(.interactively)
        .toolbar {
            ToolbarItemGroup(placement: .keyboard) {
                Spacer()
                Button("Done") { editing = nil }
            }
        }
        .task(id: store.nativeReady) { await run(.load) }
        .onDisappear { password = "" }
        .confirmationDialog("Turn off email codes?", isPresented: $confirmForget, titleVisibility: .visible) {
            Button("Remove account", role: .destructive) { perform(.forget) }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("This stops mail checks and removes the saved account from this device. Messages in your mailbox are unchanged.")
        }
    }

    private var accountSection: some View {
        Section {
            TextField("IMAP server", text: editable($form.host))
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
                Text("Leave blank to keep your saved app password.").font(.footnote).foregroundStyle(.secondary)
            }
        } header: {
            Label("IMAP account · TLS", systemImage: "lock.fill")
        } footer: {
            Text("Use your provider’s IMAP app password. The account stays in Keychain on this device.")
        }
        .textInputAutocapitalization(.never)
        .autocorrectionDisabled()
        .disabled(pending != nil)
        .listRowBackground(raised)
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
                    Text("Use IMAP IDLE")
                    Text("Wait for new mail when supported. Otherwise check every 15 seconds.")
                        .font(.footnote)
                        .foregroundStyle(.secondary)
                }
            }
            .tint(appearance.accent.solid(for: effectiveScheme))
        } footer: {
            if status?.otpEnabled == false {
                Text("Turn on OTP Sync in Settings to enable mail checks.")
                    .foregroundStyle(UniSyncTokens.color("status.warning.fg", effectiveScheme))
            }
        }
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
            notice = nil
            issue = nil
        })
    }

    private func perform(_ action: Action) {
        Task { await run(action) }
    }

    private func run(_ action: Action) async {
        guard pending == nil else { return }
        pending = action
        defer { pending = nil }
        editing = nil
        issue = nil
        notice = nil
        do {
            switch action {
            case .test, .save:
                notice = try await MailCodes.verify(form, password: password, save: action == .save)
                if action == .test { return }
            case .forget:
                try await MailCodes.forget()
                notice = "Email codes turned off. Account removed."
            case .load:
                break
            }
            password = ""
            status = try await MailCodes.status()
            form = status?.saved ?? MailForm()
        } catch {
            if action == .load || action == .forget || !(error is MailProblem) {
                password = ""
                status = nil
            }
            issue = (error as? MailProblem)?.explanation ?? "Can’t reach the sync engine. Open UniSync and try again."
        }
    }
}
