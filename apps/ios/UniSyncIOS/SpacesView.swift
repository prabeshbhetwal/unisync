import SwiftUI

@MainActor
private func readSpaces<T: Decodable>(_ type: T.Type, _ operation: String, _ args: [String: Any] = [:]) async throws -> T {
    let object = try await MobileWorkspace.request("spaces.\(operation)", args)
    let decoder = JSONDecoder()
    decoder.keyDecodingStrategy = .convertFromSnakeCase
    return try decoder.decode(type, from: JSONSerialization.data(withJSONObject: object))
}

private enum RoutingMatch: String, CaseIterable, Decodable {
    case app = "app_id"
    case domain
    case schedule
    case profile = "browser_profile"
    case wifi = "wifi_ssid"
    case focus = "os_focus"
    case unknown

    init(from decoder: Decoder) throws {
        let key = try decoder.singleValueContainer().decode(String.self)
        self = Self(rawValue: key) ?? .unknown
    }

    /// iOS captures carry no browser profile, Wi-Fi name or Focus mode, so a new rule cannot use them.
    /// A rule of that kind made on another device stays visible and keeps its kind.
    static func offered(keeping current: RoutingMatch) -> [RoutingMatch] {
        let matchable: [RoutingMatch] = [.app, .domain, .schedule]
        return matchable.contains(current) || current == .unknown ? matchable : matchable + [current]
    }

    var title: String {
        switch self {
        case .app: "App or capture source"
        case .domain: "Domain"
        case .schedule: "Schedule"
        case .profile: "Browser profile"
        case .wifi: "Wi-Fi name"
        case .focus: "Focus mode"
        case .unknown: "Unsupported rule"
        }
    }

    var hint: String {
        switch self {
        case .app: "Clips saved in the app and from the share sheet both use the source name iOS. Use * as a wildcard."
        case .domain: "example.org also matches its subdomains. Applies to copied links and code domain hints."
        case .schedule: "Use mon-fri 09:00-17:30 or 22:00-06:00. Times are in this device’s time zone."
        case .profile, .wifi, .focus: "iOS captures don’t include this signal. This rule will stay inactive here."
        case .unknown: "Update UniSync to edit this rule."
        }
    }
}

private struct MobileSpaceRule: Decodable, Identifiable {
    var ruleId = ""
    var matchKind = RoutingMatch.domain
    var pattern = ""
    var targetSpace = "work"
    var priority: Int
    var enabled = true

    var id: String { ruleId }

    var arguments: [String: Any] {
        var result: [String: Any] = [
            "match_kind": matchKind.rawValue,
            "pattern": pattern.trimmingCharacters(in: .whitespacesAndNewlines),
            "target_space": targetSpace,
            "priority": priority,
            "enabled": enabled
        ]
        if !id.isEmpty { result["rule_id"] = id }
        return result
    }
}

private struct MobileSpaceDevice: Decodable, Identifiable {
    let id: String
    let name: String
    let platform: String
    let isSelf: Bool
    let role: String
    let allowedSpaces: Int

    var summary: String {
        if isSelf { return "This device · \(platform)" }
        let mask = role == "work" ? 2 : (role == "personal" ? 1 : 3)
        let receives = switch allowedSpaces & mask {
        case 1: "Personal only"
        case 2: "Work only"
        case 3: "Both spaces"
        default: "No matching space"
        }
        return "\(platform) · \(receives)"
    }
}

private struct MobileSpacesState: Decodable {
    let enabled: Bool
    let activeScope: String
    let workSafe: Bool
    let autoDetectAppSpace: Bool
    let requireBiometricPersonalUnlock: Bool?
    let devices: [MobileSpaceDevice]
    let routingRules: [MobileSpaceRule]

    var captureHint: String {
        switch devices.first(where: { $0.isSelf })?.role {
        case "work": "The device role sends all new captures to Work."
        case "personal": "The device role sends all new captures to Personal."
        default: "Unmatched captures go to \(activeScope == "work" ? "Work" : "Personal")."
        }
    }

    var routingHint: String {
        if !enabled { return "Enable Spaces to use your rules." }
        if devices.contains(where: { $0.isSelf && $0.role != "dual" }) {
            return "Set this device to Both to use your rules."
        }
        if !autoDetectAppSpace { return "App and domain matches are off. Schedules still run." }
        return "Lower priority numbers run first. A matching rule takes priority over automatic detection."
    }
}

struct SpacesView: View {
    @EnvironmentObject private var store: UniSyncStore
    @EnvironmentObject private var appearance: UniSyncAppearance
    @Environment(\.colorScheme) private var scheme
    @Environment(\.scenePhase) private var scenePhase
    @State private var snapshot: MobileSpacesState?
    @State private var editor: MobileSpaceRule?
    @State private var loading: String?
    @State private var refreshPending = false
    private var busy: Bool { loading != nil }
    @State private var problem: String?

    private var effectiveScheme: ColorScheme { appearance.effectiveScheme(for: scheme) }
    private var surface: Color { UniSyncTokens.color("surface.raised", effectiveScheme) }

    var body: some View {
        List {
            if let problem, editor == nil {
                Section {
                    Text(problem).foregroundStyle(UniSyncTokens.color("status.danger.fg", effectiveScheme))
                    Button("Reload Spaces") { change("state") }
                }
                .listRowBackground(surface)
            }
            if let state = snapshot {
                scopeControls(state)
                if !state.workSafe && loading != "work_safe" {
                    deviceControls(state)
                    rules(state)
                }
            } else if problem == nil {
                ProgressView("Loading Spaces…")
                    .listRowBackground(surface)
            }
        }
        .listStyle(.insetGrouped)
        .scrollContentBackground(.hidden)
        .readableWidth()
        .background(UniSyncTokens.color("surface.canvas", effectiveScheme))
        .tint(appearance.accent.fg(for: effectiveScheme))
        .disabled(busy)
        .task { await request("state") }
        .onChange(of: store.nativeReady) { _, _ in change("state") }
        .onChange(of: store.circle.epoch) { _, _ in change("state") }
        .onChange(of: scenePhase) { _, phase in
            if phase == .active { change("state") }
        }
        .refreshable { await request("state") }
        .sheet(item: $editor, onDismiss: { if snapshot != nil { problem = nil } }) { rule in
            MobileRuleEditor(initial: rule, busy: busy, problem: problem, submit: change)
                .interactiveDismissDisabled(busy)
        }
    }

    private func change(_ op: String, _ args: [String: Any] = [:]) {
        Task { await request(op, args) }
    }

    private func request(_ op: String, _ args: [String: Any] = [:]) async {
        guard !busy else {
            if op == "state" { refreshPending = true }
            return
        }
        loading = op
        if op != "state" || editor == nil { problem = nil }
        defer {
            loading = nil
            if refreshPending {
                refreshPending = false
                change("state")
            }
        }
        do {
            let updated = try await readSpaces(MobileSpacesState.self, op, args)
            snapshot = updated
            if op != "state" || updated.workSafe { editor = nil }
            if op != "state" { store.refresh() }
        } catch is CancellationError {
            return
        } catch {
            if op == "state" || op == "work_safe" {
                snapshot = nil
                editor = nil
            }
            problem = error.localizedDescription
        }
    }

    private func switchBinding(_ value: Bool, operation: String) -> Binding<Bool> {
        Binding(get: { value }, set: { next in
            guard next != value else { return }
            Task {
                if operation == "work_safe", !next, snapshot?.requireBiometricPersonalUnlock == true {
                    switch await OwnerCheck.ask() {
                    case .confirmed: break
                    case .declined: return
                    case .unavailable(let explanation):
                        problem = explanation
                        return
                    }
                }
                await request(operation, ["enabled": next])
            }
        })
    }

    private func scopeControls(_ state: MobileSpacesState) -> some View {
        Section {
            Toggle(isOn: switchBinding(state.enabled, operation: "enabled")) {
                Label("Use Spaces", systemImage: "square.split.2x1")
            }
            .disabled(state.workSafe)
            if state.enabled {
                Toggle(isOn: switchBinding(state.workSafe, operation: "work_safe")) {
                    Label("Work Safe", systemImage: "lock.shield")
                    Text("Hide Personal clips while sharing your screen and send new captures to Work.")
                }
                if state.workSafe {
                    LabeledContent("Work only") {
                        UniSyncPill(text: "Locked", symbol: "lock.fill", variant: .accent)
                    }
                } else {
                    Picker("Show in history", selection: Binding(
                        get: { state.activeScope },
                        set: { if $0 != state.activeScope { change("scope", ["scope": $0]) } }
                    )) {
                        Text("Personal").tag("personal")
                        Text("Work").tag("work")
                        Text("Both").tag("both")
                    }
                    .pickerStyle(.segmented)
                }
            }
        } header: {
            Text("Personal & Work").foregroundStyle(.secondaryText)
        } footer: {
            if state.workSafe {
                Text("Turn off Work Safe to switch spaces or see device roles and routing rules.").foregroundStyle(.secondaryText)
            } else if state.enabled {
                Text("\(state.captureHint) Open a clip’s details to move it or share it once.").foregroundStyle(.secondaryText)
            } else {
                Text("Separate your clipboard history into Personal and Work. Device roles still apply when Spaces is off.").foregroundStyle(.secondaryText)
            }
        }
        .listRowBackground(surface)
    }

    private func deviceControls(_ state: MobileSpacesState) -> some View {
        Section {
            ForEach(state.devices) { device in
                VStack(alignment: .leading, spacing: 6) {
                    Text(device.name).font(.body.weight(.medium))
                    Text(device.summary).font(.caption).foregroundStyle(.secondaryText)
                    Picker("Role for \(device.name)", selection: Binding(
                        get: { device.role },
                        set: { role in
                            if role != device.role { change("role", ["device_id": device.id, "role": role]) }
                        }
                    )) {
                        Text("Personal").tag("personal")
                        Text("Work").tag("work")
                        Text("Both").tag("dual")
                    }
                    .pickerStyle(.segmented)
                }
                .padding(.vertical, 4)
            }
        } header: {
            Text("Device roles").foregroundStyle(.secondaryText)
        } footer: {
            Text("A single space on this device takes priority over rules. Other devices can only receive spaces they also allow.").foregroundStyle(.secondaryText)
        }
        .listRowBackground(surface)
    }

    private func rules(_ state: MobileSpacesState) -> some View {
        Section {
            Toggle("Detect apps and domains", isOn: switchBinding(state.autoDetectAppSpace, operation: "auto_detect"))
            Text(state.routingHint).font(.footnote).foregroundStyle(.secondaryText)
            ForEach(state.routingRules) { rule in
                HStack(spacing: 12) {
                    Button {
                        problem = nil
                        editor = rule
                    } label: {
                        VStack(alignment: .leading, spacing: 4) {
                            Text(rule.pattern).lineLimit(2)
                            Text("\(rule.matchKind.title) → \(rule.targetSpace.capitalized) · Priority \(rule.priority)")
                                .font(.caption).foregroundStyle(.secondaryText)
                        }
                        .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityHint("Edit routing rule")
                    Toggle("Enable rule for \(rule.pattern)", isOn: Binding(
                        get: { rule.enabled },
                        set: { enabled in
                            var next = rule
                            next.enabled = enabled
                            change("save_rule", next.arguments)
                        }
                    ))
                    .labelsHidden()
                }
                .disabled(rule.matchKind == .unknown)
            }
            Button {
                problem = nil
                let highest = state.routingRules.map(\.priority).max() ?? 0
                editor = MobileSpaceRule(priority: min(highest + 10, Int(Int32.max)))
            } label: {
                Label("Add routing rule", systemImage: "plus.circle")
            }
        } header: {
            Text("Automatic routing").foregroundStyle(.secondaryText)
        } footer: {
            if !state.routingRules.isEmpty { Text("Tap a rule to edit its priority, destination or pattern.").foregroundStyle(.secondaryText) }
        }
        .listRowBackground(surface)
    }
}

private struct MobileRuleEditor: View {
    @Environment(\.dismiss) private var dismiss
    @EnvironmentObject private var appearance: UniSyncAppearance
    @Environment(\.colorScheme) private var scheme
    @State private var rule: MobileSpaceRule
    @State private var priority: String
    @State private var confirmingDelete = false

    private let initialKind: RoutingMatch
    let busy: Bool
    let problem: String?
    let submit: @MainActor (String, [String: Any]) -> Void

    init(
        initial: MobileSpaceRule,
        busy: Bool,
        problem: String?,
        submit: @escaping @MainActor (String, [String: Any]) -> Void
    ) {
        _rule = State(initialValue: initial)
        _priority = State(initialValue: String(initial.priority))
        initialKind = initial.matchKind
        self.busy = busy
        self.problem = problem
        self.submit = submit
    }

    private var effectiveScheme: ColorScheme { appearance.effectiveScheme(for: scheme) }
    private var surface: Color { UniSyncTokens.color("surface.raised", effectiveScheme) }

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    Picker("Match", selection: $rule.matchKind) {
                        ForEach(RoutingMatch.offered(keeping: initialKind), id: \.self) { kind in
                            Text(kind.title).tag(kind)
                        }
                    }
                    TextField("Match pattern", text: $rule.pattern)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                } footer: {
                    Text(rule.matchKind.hint).foregroundStyle(.secondaryText)
                }
                .listRowBackground(surface)
                Section {
                    Picker("Route to", selection: $rule.targetSpace) {
                        Text("Personal").tag("personal")
                        Text("Work").tag("work")
                    }
                    .pickerStyle(.segmented)
                    LabeledContent("Priority") {
                        TextField("Number", text: $priority)
                            .multilineTextAlignment(.trailing)
                            .keyboardType(.numbersAndPunctuation)
                    }
                } header: {
                    Text("Route to").foregroundStyle(.secondaryText)
                } footer: {
                    Text(Int32(priority) == nil ? "Enter a whole number." : "Lower numbers run first.").foregroundStyle(.secondaryText)
                }
                .listRowBackground(surface)
                if let problem {
                    Text(problem)
                        .foregroundStyle(UniSyncTokens.color("status.danger.fg", effectiveScheme))
                        .listRowBackground(surface)
                }
                if !rule.id.isEmpty {
                    Button("Delete rule", role: .destructive) { confirmingDelete = true }
                        .listRowBackground(surface)
                        .confirmationDialog("Delete this rule?", isPresented: $confirmingDelete, titleVisibility: .visible) {
                            Button("Delete rule", role: .destructive) {
                                submit("delete_rule", ["rule_id": rule.id])
                            }
                        }
                }
            }
            .scrollContentBackground(.hidden)
            .readableWidth()
            .background(UniSyncTokens.color("surface.canvas", effectiveScheme))
            .navigationTitle(rule.id.isEmpty ? "New routing rule" : "Edit routing rule")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } }
                ToolbarItem(placement: .confirmationAction) {
                    Button("Save") {
                        guard let number = Int32(priority) else { return }
                        rule.priority = Int(number)
                        submit("save_rule", rule.arguments)
                    }
                    .disabled(rule.pattern.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || Int32(priority) == nil)
                }
            }
        }
        .tint(appearance.accent.fg(for: effectiveScheme))
        .disabled(busy)
    }
}

private struct ClipSpaceInfo: Decodable {
    let enabled: Bool
    let workSafe: Bool
    let spaceId: String
    let isReceivedBridge: Bool
    let bridgedExpiresAtMs: Int64?

    var destination: String { spaceId == "work" ? "personal" : "work" }
    var expires: Date? { bridgedExpiresAtMs.map { Date(timeIntervalSince1970: Double($0) / 1_000) } }
}

/// Embedded in the clip detail form. Only request the item’s routing metadata.
struct ClipSpaceControls: View {
    let itemID: UUID
    let onMoved: () -> Void

    @EnvironmentObject private var store: UniSyncStore
    @EnvironmentObject private var appearance: UniSyncAppearance
    @Environment(\.colorScheme) private var scheme
    @State private var info: ClipSpaceInfo?
    @State private var busy = false
    @State private var problem: String?
    @State private var bridging = false
    @State private var confirming = false
    @State private var now = Date()
    private var effectiveScheme: ColorScheme { appearance.effectiveScheme(for: scheme) }

    var body: some View {
        Group {
            if problem != nil || info?.enabled == true {
                Section {
                    if let info, info.enabled {
                        LabeledContent("Space", value: info.spaceId.capitalized)
                        if info.workSafe {
                            Label("Work Safe is on. You can’t move this clip or share it once.", systemImage: "lock.shield")
                                .font(.footnote).foregroundStyle(.secondaryText)
                        } else if info.isReceivedBridge {
                            Text("Temporary copies cannot be forwarded.").font(.footnote).foregroundStyle(.secondaryText)
                        } else if problem == nil {
                            actions(info)
                        }
                    }
                    if let problem {
                        Text(problem).foregroundStyle(UniSyncTokens.color("status.danger.fg", effectiveScheme))
                        Button("Reload clip space") { Task { await request("item") } }
                    }
                }
                .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))
                .disabled(busy)
            } else if info == nil {
                ProgressView("Loading clip space")
            }
        }
        .task(id: itemID) { await request("item") }
        .task(id: info?.expires) {
            now = Date()
            guard let expiry = info?.expires else { return }
            while expiry > now {
                let delay = min(max(expiry.timeIntervalSinceNow, 0.01), 3600)
                do { try await Task.sleep(nanoseconds: UInt64(delay * 1_000_000_000)) }
                catch { return }
                now = Date()
            }
        }
    }

    @ViewBuilder
    private func actions(_ state: ClipSpaceInfo) -> some View {
        let target = state.destination.capitalized
        if let expires = state.expires, expires > now {
            LabeledContent("Shared once with \(target) until") {
                Text(expires, style: .time)
            }
            .font(.footnote)
        } else {
            Button("Share once with \(target) for 15 min", systemImage: "arrow.left.arrow.right") {
                bridging = true
                confirming = true
            }
        }
        Button("Move to \(target)", systemImage: "folder") {
            bridging = false
            confirming = true
        }
        .alert(bridging ? "Share once with \(target)?" : "Move to \(target)?", isPresented: $confirming) {
            Button("Cancel", role: .cancel) {}
            Button(bridging ? "Share once" : "Move") {
                let op = bridging ? "bridge" : "move"
                Task { await request(op, target: state.destination) }
            }
        } message: {
            if bridging {
                Text("Devices allowed in \(target) can receive a copy for 15 minutes. The original stays in \(state.spaceId.capitalized).")
            } else {
                Text("This changes the clip’s space and lets devices allowed in \(target) receive it. Existing copies may remain on other devices.")
            }
        }
    }

    private func request(_ op: String, target: String? = nil) async {
        guard !busy else { return }
        busy = true
        problem = nil
        defer { busy = false }
        var args = ["item_id": itemID.uuidString]
        args["target_space"] = target
        do {
            info = try await readSpaces(ClipSpaceInfo.self, op, args)
            if op != "item" { store.refresh() }
            if op == "move" { onMoved() }
        } catch is CancellationError {
            return
        } catch {
            if op == "item" { info = nil }
            problem = error.localizedDescription
        }
    }
}
