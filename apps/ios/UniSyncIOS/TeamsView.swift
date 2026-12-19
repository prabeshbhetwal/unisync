import AVFoundation
import Combine
import CoreImage.CIFilterBuiltins
import SwiftUI
import UIKit

private struct TeamsSnapshot: Decodable {
    struct Device: Decodable, Identifiable {
        let id, name, platform: String
        let online, isSelf, canRevoke: Bool
    }
    struct Person: Decodable, Identifiable {
        let id, name, role, fingerprint: String
        let isSelf, canRevoke, trusted: Bool
        let devices: [Device]
    }
    struct Team: Decodable, Identifiable {
        let id, name, role, monogram, joinPolicy, policy: String
        let epoch, online: Int
        let expiresAt: Int64?
        let mesh, stealth, canInvite, canLeaveDevice: Bool
        let members: [Person]

        var target: [String: Any] { ["id": id, "epoch": epoch] }
        var access: String {
            switch joinPolicy {
            case "code_and_nearby": "Code, QR or nearby approval"
            case "code_or_qr_only": "Code or QR only"
            default: "Locked"
            }
        }
    }
    struct Room: Decodable, Identifiable {
        let id, name, host: String
        let nearby: Bool
    }
    struct Request: Decodable, Identifiable {
        struct Tile: Decodable {
            let background, glyph, description: String
            let lightInk: Bool
        }
        let id, teamId, name, device, platform, code: String
        let incoming: Bool
        let tiles: [Tile]
    }
    struct Invite: Decodable, Identifiable {
        let id, name, code, qr: String
        let expiresAt: Int64
    }

    let teams: [Team]
    let rooms: [Room]
    var requests: [Request]
    let profile: String
}

private func teamExpiry(_ milliseconds: Int64?) -> String {
    guard let milliseconds else { return "Until dissolved" }
    let date = Date(timeIntervalSince1970: Double(milliseconds) / 1_000)
    return "Expires \(date.formatted(date: .abbreviated, time: .shortened))"
}

private struct TeamConfirmation {
    let label: String
    let detail: String
    let destructive: Bool
    let action: () -> Void
}

private struct NewCircleApproval: View {
    let approve: (String) -> Void
    @State private var name = ""

    var body: some View {
        let trimmed = name.trimmingCharacters(in: .whitespacesAndNewlines)
        TextField("New circle name", text: $name)
        Button("Create and add") { approve(trimmed) }
            .disabled(trimmed.isEmpty || trimmed.utf8.count > 64)
    }
}

struct TeamsView: View {
    private enum FormMode { case create, join }
    @EnvironmentObject private var store: UniSyncStore
    @EnvironmentObject private var appearance: UniSyncAppearance
    @Environment(\.colorScheme) private var scheme
    @Environment(\.scenePhase) private var phase
    @State private var snapshot: TeamsSnapshot?
    @State private var teamID = ""
    @State private var form: FormMode?
    @State private var busy = false
    @State private var loadFailed = false
    @State private var revision = 0
    @State private var pendingTeamID: String?
    @State private var confirmation: TeamConfirmation?
    @State private var invite: TeamsSnapshot.Invite?
    @State private var name = ""
    @State private var monogram = ""
    @State private var duration = "session"
    @State private var access = "code_and_nearby"
    @State private var mesh = false
    @State private var stealth = false
    @State private var credential = ""
    @State private var roomID = ""
    @State private var scanning = false
    @State private var actionTask: Task<Void, Never>?
    @State private var cameraTask: Task<Void, Never>?
    @State private var refreshSequence = 0
    @State private var captured = UIScreen.main.isCaptured

    private var effectiveScheme: ColorScheme { appearance.effectiveScheme(for: scheme) }
    private var raised: Color { UniSyncTokens.color("surface.raised", effectiveScheme) }
    private var ready: Bool { store.nativeReady && phase == .active && !captured }
    private var primary: UniSyncProminentButtonStyle {
        .init(accent: appearance.accent, schemeOverride: effectiveScheme, fullWidth: true)
    }

    var body: some View {
        List {
            if captured {
                Label("Stop screen sharing or recording to use Teams.", systemImage: "eye.slash")
            } else if phase != .active {
                Label("Teams hidden", systemImage: "lock")
            } else if !store.nativeReady {
                Label("Teams will be available when UniSync is running.", systemImage: "network.slash")
            } else {
                if busy || (snapshot == nil && !loadFailed) { ProgressView("Updating teams…") }
                if loadFailed { Button("Couldn’t refresh teams. Retry") { revision += 1 } }
                if let snapshot {
                    content(snapshot)
                }
            }
        }
        .scrollContentBackground(.hidden)
        .background(UniSyncTokens.color("surface.canvas", effectiveScheme))
        .scrollDismissesKeyboard(.interactively)
        .refreshable { await refresh() }
        .onAppear { captured = UIScreen.main.isCaptured }
        .onReceive(NotificationCenter.default.publisher(for: UIScreen.capturedDidChangeNotification)) { _ in
            captured = UIScreen.main.isCaptured
        }
        .task(id: "\(ready)-\(revision)") {
            guard ready, !busy else { return }
            while !Task.isCancelled {
                await refresh()
                let fast = form == .join || pendingTeamID != nil
                try? await Task.sleep(for: .seconds(fast ? 1.5 : 3))
            }
        }
        .onChange(of: ready) { _, active in
            if !active {
                revision += 1
                clearPrivateContent()
            }
        }
        .onChange(of: phase) { _, phase in
            if phase == .background { cancelCamera() }
        }
        .onDisappear {
            actionTask?.cancel()
            actionTask = nil
            busy = false
            revision += 1
            cancelCamera()
            clearPrivateContent()
        }
        .sheet(item: $invite) { data in
            TeamInviteSheet(invite: data, captured: $captured)
        }
        .sheet(isPresented: $scanning) {
            QRScannerSheetView { value in
                guard scanning, ready, form == .join else { return }
                scanning = false
                let link = value.trimmingCharacters(in: .whitespacesAndNewlines)
                guard link.hasPrefix("unisync://team/v1/"), link.utf8.count <= 8192 else {
                    store.showToast("Scan a UniSync team invite.", kind: .warning)
                    return
                }
                roomID = ""
                credential = link
            }
        }
        .alert(confirmation?.label ?? "", isPresented: Binding(
            get: { confirmation != nil }, set: { if !$0 { confirmation = nil } }
        ), presenting: confirmation) { item in
            Button(item.label, role: item.destructive ? .destructive : nil) { item.action() }
            Button("Cancel", role: .cancel) {}
        } message: { item in
            Text(item.detail)
        }
    }

    @ViewBuilder
    private func content(_ data: TeamsSnapshot) -> some View {
        Section {
            HStack {
                Button(form == .create ? "Cancel" : "Create team") { toggle(.create) }
                    .disabled(busy || (form != .create && (pendingTeamID != nil || loadFailed)))
                Button(form == .join ? "Cancel" : "Join team") { toggle(.join) }
                    .disabled(busy || (form != .join && (pendingTeamID != nil || loadFailed)))
            }
            .buttonStyle(UniSyncSecondaryButtonStyle(schemeOverride: effectiveScheme, fullWidth: true))
        } footer: {
            Text("Only what you send is shared. Arrivals stay in Team Inbox until you move them to your personal clipboard.")
        }
        .listRowBackground(raised)

        if ready && !loadFailed {
            ForEach(data.requests) { request in
                let title = data.teams.first { $0.id == request.teamId }?.name
                    ?? data.rooms.first { $0.id == request.teamId }?.name ?? "Nearby team"
                verification(request, title: title)
                    .disabled(busy)
            }
        }
        if form == .create {
            createForm
                .disabled(busy || loadFailed || pendingTeamID != nil)
        } else if form == .join {
            joinForm(data)
                .disabled(busy || loadFailed || pendingTeamID != nil)
        } else if let team = data.teams.first(where: { $0.id == teamID }) ?? data.teams.first {
            details(team, teams: data.teams)
                .disabled(busy || loadFailed)
        } else if pendingTeamID == nil {
            ContentUnavailableView("No teams yet", systemImage: "person.3",
                description: Text("Create a team to invite people, or join one with a code, a QR link or nearby approval."))
                .listRowBackground(Color.clear)
        }
    }

    private func clearPrivateContent() {
        invite = nil
        scanning = false
        credential = ""
        confirmation = nil
        snapshot?.requests = []
    }

    private func cancelCamera() {
        cameraTask?.cancel()
        cameraTask = nil
        scanning = false
    }

    private func toggle(_ mode: FormMode) {
        cancelCamera()
        form = form == mode ? nil : mode
        credential = ""
        roomID = ""
        name = ""
        monogram = ""
        duration = "session"
        access = "code_and_nearby"
        mesh = false
        stealth = false
    }

    private var createForm: some View {
        let trimmed = name.trimmingCharacters(in: .whitespacesAndNewlines)
        return Section {
            TextField("Team name", text: $name)
            if trimmed.utf8.count > 64 {
                Text("Use up to 64 bytes for the name.").foregroundStyle(.red).font(.caption)
            }
            TextField("Initials (optional)", text: $monogram)
                .autocorrectionDisabled().textInputAutocapitalization(.characters)
                .onChange(of: monogram) { _, value in
                    monogram = String(value.filter { $0.isASCII && ($0.isLetter || $0.isNumber) }.prefix(2)).uppercased()
                }
            Picker("Duration", selection: $duration) {
                Text("4 hours").tag("session")
                Text("12 hours").tag("today")
                Text("Until dissolved").tag("persistent")
            }
            Picker("Who can join", selection: $access) {
                Text("Code, QR or nearby approval").tag("code_and_nearby")
                Text("Code or QR only").tag("code_or_qr_only")
                Text("Locked").tag("locked")
            }
            .onChange(of: access) { _, next in
                if next == "locked" { stealth = false }
            }
            if access != "locked" {
                Toggle("Hide team and host names on the network", isOn: $stealth)
            }
            Toggle("Also allow connections over a private network", isOn: $mesh)
            Button("Create team") {
                perform("create", [
                    "name": trimmed, "monogram": monogram, "ttl": duration,
                    "joinPolicy": access, "mesh": mesh, "stealth": stealth
                ], "Team created")
            }
            .buttonStyle(primary)
            .disabled(trimmed.isEmpty || trimmed.utf8.count > 64)
        } header: {
            Text("New team")
        } footer: {
            Text(access == "locked" ? "A locked team cannot accept new members or issue invites." :
                "Anyone with the current code or QR can join without approval.")
        }
        .listRowBackground(raised)
    }

    @ViewBuilder
    private func joinForm(_ data: TeamsSnapshot) -> some View {
        let input = credential.trimmingCharacters(in: .whitespacesAndNewlines)
        let link = input.hasPrefix("unisync://team/v1/")
        let selectedRoom = roomID.isEmpty
            ? (data.rooms.count == 1 ? data.rooms.first : nil)
            : data.rooms.first { $0.id == roomID }
        Section {
            Text("You’ll share your name (\(data.profile)) and device with the team. Use invites only from hosts you trust.")
                .font(.footnote).foregroundStyle(.secondary)
            SecureField("6-digit code or team QR link", text: Binding(
                get: { credential },
                set: { raw in
                    guard raw.utf8.count <= 8192 else {
                        credential = ""
                        store.showToast("Invite too long. Enter a code or scan the QR again.", kind: .warning)
                        return
                    }
                    credential = raw
                }
            ))
            .textContentType(.oneTimeCode)
            .textInputAutocapitalization(.never)
            .autocorrectionDisabled()
            .privacySensitive()
            if link { Label("Team QR link ready", systemImage: "qrcode").font(.footnote) }
            Button { requestCamera() } label: { Label("Scan team QR", systemImage: "qrcode.viewfinder") }
                .buttonStyle(UniSyncSecondaryButtonStyle(schemeOverride: effectiveScheme, fullWidth: true))
            if !link && (!data.rooms.isEmpty || !roomID.isEmpty) {
                Picker("Room for this code", selection: $roomID) {
                    Text(data.rooms.count == 1 ? (data.rooms.first?.name ?? "Choose a room") : "Choose a room").tag("")
                    ForEach(data.rooms) { room in
                        Text("\(room.name) · \(String(room.id.prefix(8)))").tag(room.id)
                    }
                    if !roomID.isEmpty && !data.rooms.contains(where: { $0.id == roomID }) {
                        Text("Room unavailable").tag(roomID)
                    }
                }
            }
            Button("Join team") {
                var args: [String: Any] = ["credential": input]
                if !link {
                    guard let selectedRoom else { return }
                    args["id"] = selectedRoom.id
                }
                perform("join", args, "Joined team")
            }
            .buttonStyle(primary)
            .disabled(input.isEmpty || pendingTeamID != nil || (!link && selectedRoom == nil))
        } header: {
            Text("Join a team")
        }
        .listRowBackground(raised)

        Section("Nearby rooms") {
            if data.rooms.isEmpty {
                Text("No rooms found yet. Connect to the host’s network or scan their QR code.")
                    .foregroundStyle(.secondary)
            }
            ForEach(data.rooms) { room in
                VStack(alignment: .leading, spacing: 5) {
                    Text(room.name).font(.headline)
                    Text([room.host, String(room.id.prefix(8))].filter { !$0.isEmpty }.joined(separator: " · "))
                        .font(.caption).foregroundStyle(.secondary)
                    if room.nearby {
                        Button("Ask host to join") {
                            confirm("Request access", "Send your name and device to \(room.name)? Compare the verification code with the host in person.") {
                                perform("nearby", ["id": room.id])
                            }
                        }
                        .buttonStyle(.borderless).frame(minHeight: 44)
                        .disabled(pendingTeamID != nil)
                    } else {
                        Text("Invite code or QR required").font(.footnote)
                    }
                }
            }
        }
        .listRowBackground(raised)
    }

    private func requestCamera() {
        guard ready, cameraTask == nil else { return }
        cameraTask = Task { @MainActor in
            let allowed = await AVCaptureDevice.requestAccess(for: .video)
            guard !Task.isCancelled else { return }
            cameraTask = nil
            guard ready, form == .join, !busy, !loadFailed, pendingTeamID == nil else { return }
            if allowed {
                scanning = true
            } else {
                store.showToast("Allow camera access in Settings or use the invite code.", kind: .warning)
            }
        }
    }

    private func verification(_ request: TeamsSnapshot.Request, title: String) -> some View {
        Section {
            if request.incoming { Text(request.name).font(.headline) }
            Text("\(request.device) · \(request.platform)").font(.subheadline)
            HStack(spacing: 14) {
                LazyVGrid(columns: [GridItem(.fixed(24), spacing: 3), GridItem(.fixed(24))], spacing: 3) {
                    ForEach(request.tiles.indices, id: \.self) { index in
                        let tile = request.tiles[index]
                        Text(tile.glyph).font(.system(size: 14, weight: .bold))
                            .foregroundStyle(tile.lightInk ? Color.white : Color.black)
                            .frame(width: 24, height: 24)
                            .background(Color(hex: tile.background), in: RoundedRectangle(cornerRadius: 5))
                    }
                }
                .frame(width: 51)
                .accessibilityElement(children: .ignore)
                .accessibilityLabel(request.tiles.map(\.description).joined(separator: ", "))
                Text(request.code).font(.largeTitle.monospacedDigit())
            }
            .privacySensitive()
            Text("Compare the six digits on both screens. Decline if they differ.")
                .font(.footnote).foregroundStyle(.secondary)
            if request.incoming {
                if request.teamId == String(repeating: "0", count: 32) {
                    Text("Choose a circle below or create a new one. Your clipboard history stays private.")
                    ForEach((snapshot?.teams ?? []).filter { $0.canInvite && $0.joinPolicy == "code_and_nearby" }) { circle in
                        Button("Add to " + circle.name) {
                            confirm("Compare codes", "Only add this device if it shows the same six digits.") {
                                respond(request, approve: true, circle: circle.id)
                            }
                        }
                    }
                    NewCircleApproval { newName in
                        confirm("Compare codes", "Only add \(request.name) to \(newName) if their device shows \(request.code).") {
                            perform("respond", [
                                "id": request.teamId, "requestId": request.id, "code": request.code,
                                "chooseCircle": true, "approve": true, "newCircleName": newName
                            ], "Circle created and device added")
                        }
                    }
                    .id(request.id)
                } else {
                Button("Review request") {
                    confirm("Codes match", "Only admit \(request.name) to \(title) if their device shows \(request.code).") {
                        respond(request, approve: true)
                    }
                }
                }
                Button("Decline", role: .destructive) { respond(request, approve: false) }
            } else {
                Button("Cancel request") {
                    perform("cancelRequest", ["requestId": request.id], "Request cancelled")
                }
            }
        } header: {
            Text(request.incoming ? "Join request · \(title)" : "Waiting for \(title)")
        }
        .listRowBackground(raised)
    }

    private func respond(_ request: TeamsSnapshot.Request, approve: Bool, circle: String? = nil) {
        perform("respond", [
            "id": circle ?? request.teamId, "chooseCircle": request.teamId == String(repeating: "0", count: 32), "requestId": request.id, "approve": approve, "code": request.code
        ], approve ? "Device added" : "Request declined")
    }

    @ViewBuilder
    private func details(_ team: TeamsSnapshot.Team, teams: [TeamsSnapshot.Team]) -> some View {
        Section {
            Picker("Current team", selection: Binding(get: { team.id }, set: { teamID = $0 })) {
                ForEach(teams) { item in
                    Text("\(item.monogram) · \(item.name)").tag(item.id)
                }
            }
            VStack(alignment: .leading, spacing: 5) {
                Text("\(team.role) · \(team.online) online")
                Text(teamExpiry(team.expiresAt))
                Text("\(team.access) · \(team.mesh ? "Nearby and private networks" : "Nearby only")")
                if team.stealth { Label("Names hidden on the network", systemImage: "eye.slash") }
            }
            .font(.subheadline).foregroundStyle(.secondary)
            if team.canInvite {
                Button { perform("invite", team.target) } label: {
                    Label("Show invite", systemImage: "qrcode")
                }
                Button("Rotate invite") {
                    confirm("Rotate invite", "The current code and QR on this device will stop working for \(team.name).", destructive: true) {
                        perform("rotate", team.target, "Invite updated. Open the invite to see the new code.")
                    }
                }
            }
        }
        .listRowBackground(raised)

        Section {
            Picker("Incoming transfers", selection: Binding(get: { team.policy }, set: { updatePolicy(team, value: $0) })) {
                Text("Ask every time").tag("ask_every_time")
                Text("Auto-accept up to 10 MB").tag("auto_accept_under_10mb")
                Text("Auto-accept all").tag("auto_accept_all")
            }
        } header: {
            Text("Team Inbox on this device")
        } footer: {
            Text("Trusted senders bypass this rule. Flagged sensitive items always need approval.")
        }
        .listRowBackground(raised)

        Section("Members · \(team.members.count)") {
            ForEach(team.members) { person in
                personRow(person, team: team)
            }
        }
        .id(team.id)
        .listRowBackground(raised)

        Section {
            if team.canLeaveDevice {
                Button("Leave on this device", role: .destructive) { leave(team, dissolve: false) }
            }
            if team.role == "Host" {
                Button("Dissolve team", role: .destructive) { leave(team, dissolve: true) }
            }
        }
        .listRowBackground(raised)
    }

    private func leave(_ team: TeamsSnapshot.Team, dissolve: Bool) {
        let label = dissolve ? "Dissolve team" : "Leave on this device"
        let impact = dissolve ? "End \(team.name) for everyone on all devices?"
            : "Leave \(team.name) on this device? Other devices stay in the team."
        confirm(label, "\(impact) Unpromoted Team Inbox items here will be deleted. Personal copies stay.", destructive: true) {
            var args = team.target
            args["dissolve"] = dissolve
            perform("leave", args, dissolve ? "Team dissolved" : "Left team on this device")
        }
    }

    private func updatePolicy(_ team: TeamsSnapshot.Team, value: String) {
        guard value != team.policy else { return }
        let apply = {
            var args = team.target
            args["policy"] = value
            perform("policy", args, "Inbox setting saved")
        }
        if value == "ask_every_time" {
            apply()
        } else {
            let label = value == "auto_accept_under_10mb" ? "Auto-accept up to 10 MB" : "Auto-accept all"
            confirm(label, "This setting applies to everyone in \(team.name). Flagged sensitive items still require approval.", action: apply)
        }
    }

    private func personRow(_ person: TeamsSnapshot.Person, team: TeamsSnapshot.Team) -> some View {
        DisclosureGroup {
            ForEach(person.devices) { device in
                VStack(alignment: .leading, spacing: 4) {
                    Text(device.name)
                    let status = device.isSelf ? "This device" : (device.online ? "Online" : "Offline")
                    Text("\(device.platform) · \(status)")
                        .font(.caption).foregroundStyle(.secondary)
                    if device.canRevoke {
                        Button("Revoke device", role: .destructive) {
                            revoke(person, device: device, from: team)
                        }
                        .buttonStyle(.borderless).frame(minHeight: 44)
                    }
                }
            }
            if !person.isSelf {
                Toggle("Auto-accept from this sender", isOn: Binding(
                    get: { person.trusted },
                    set: { value in
                        let apply = {
                            var args = team.target
                            args["userId"] = person.id
                            args["trusted"] = value
                            perform("sender", args, "Sender setting saved")
                        }
                        if value {
                            confirm("Trust sender", "Automatically receive transfers of any size from \(person.name) in \(team.name). Flagged sensitive items still require approval.", action: apply)
                        } else {
                            apply()
                        }
                    }
                ))
            }
            if person.canRevoke {
                Button("Revoke member", role: .destructive) {
                    revoke(person, device: nil, from: team)
                }
                .buttonStyle(.borderless).frame(minHeight: 44)
            }
        } label: {
            VStack(alignment: .leading, spacing: 4) {
                Text(person.isSelf ? "\(person.name) (you)" : person.name).font(.headline)
                Text("\(person.role) · \(person.fingerprint)")
                    .font(.caption.monospaced()).foregroundStyle(.secondary)
                let online = person.devices.filter(\.online).count
                Text("\(online)/\(person.devices.count) online\(person.trusted ? " · Trusted sender" : "")")
                    .font(.caption).foregroundStyle(.secondary)
            }
        }
    }

    private func revoke(_ person: TeamsSnapshot.Person, device: TeamsSnapshot.Device?, from team: TeamsSnapshot.Team) {
        let whom = device.map { "\($0.name) (\($0.id.prefix(8))) belonging to \(person.name)" }
            ?? "\(person.name) (\(person.fingerprint)) and all their devices"
        let label = device == nil ? "Revoke member" : "Revoke device"
        confirm(label, "Remove \(whom) from \(team.name)? They will lose access to this circle.", destructive: true) {
            var args = team.target
            args["userId"] = person.id
            args["scope"] = device == nil ? "person" : "device"
            if let device { args["deviceId"] = device.id }
            perform("revoke", args, device == nil ? "Member revoked" : "Device revoked")
        }
    }

    private func confirm(_ label: String, _ detail: String, destructive: Bool = false, action: @escaping () -> Void) {
        confirmation = TeamConfirmation(label: label, detail: detail, destructive: destructive, action: action)
    }

    private func perform(_ operation: String, _ args: [String: Any], _ message: String = "") {
        guard ready, !busy, !loadFailed else { return }
        // Backgrounding can invalidate the reply. Stop tracking the cancelled
        // request now. The next state refresh restores it if it is still live.
        if operation == "cancelRequest" { pendingTeamID = nil }
        busy = true
        revision += 1
        let current = revision
        actionTask = Task { @MainActor in
            defer {
                if !Task.isCancelled {
                    actionTask = nil
                    busy = false
                    revision += 1
                }
            }
            do {
                let reply = try await MobileWorkspace.request("teams.\(operation)", args)
                guard !Task.isCancelled, current == revision, ready else { return }
                switch operation {
                case "respond":
                    if let id = reply["id"] as? String {
                        teamID = id
                        form = nil
                        roomID = ""
                        credential = ""
                    }
                case "create", "join", "nearby":
                    if operation == "nearby" {
                        pendingTeamID = args["id"] as? String
                        if let raw = reply["request"] as? [String: Any],
                           let request = try? JSONDecoder().decode(TeamsSnapshot.Request.self, from: JSONSerialization.data(withJSONObject: raw)),
                           !request.incoming, request.teamId == pendingTeamID {
                            snapshot?.requests.removeAll { !$0.incoming }
                            snapshot?.requests.insert(request, at: 0)
                        }
                    }
                    if let id = reply["id"] as? String { teamID = id }
                    form = nil
                    roomID = ""
                    credential = ""
                case "cancelRequest":
                    snapshot?.requests.removeAll { !$0.incoming }
                case "invite":
                    if ready {
                        invite = try JSONDecoder().decode(TeamsSnapshot.Invite.self, from: JSONSerialization.data(withJSONObject: reply))
                    }
                case "leave": teamID = ""
                default: break
                }
                if !message.isEmpty { store.showToast(message, kind: .success) }
            } catch {
                guard !Task.isCancelled, current == revision, ready else { return }
                store.showToast(error.localizedDescription, kind: .warning)
            }
        }
    }

    private func refresh() async {
        guard !Task.isCancelled, ready, !busy else { return }
        refreshSequence += 1
        let sequence = refreshSequence
        let current = revision
        do {
            let reply = try await MobileWorkspace.request("teams.state")
            guard !Task.isCancelled, current == revision, sequence == refreshSequence, ready, !busy else { return }
            let next = try JSONDecoder().decode(TeamsSnapshot.self, from: JSONSerialization.data(withJSONObject: reply))
            let waiting = next.requests.first { !$0.incoming }?.teamId
            if let previous = pendingTeamID, waiting == nil {
                if next.teams.contains(where: { $0.id == previous }) {
                    teamID = previous
                    form = nil
                    credential = ""
                    roomID = ""
                    store.showToast("Joined team", kind: .success)
                } else {
                    store.showToast("Request ended without joining. Check with the host.", kind: .warning)
                }
            }
            if let invite, !next.teams.contains(where: { $0.id == invite.id && $0.canInvite }) {
                self.invite = nil
            }
            pendingTeamID = waiting
            snapshot = next
            loadFailed = false
        } catch {
            guard !Task.isCancelled, current == revision, sequence == refreshSequence, ready, !busy else { return }
            confirmation = nil
            snapshot?.requests = []
            invite = nil
            loadFailed = true
        }
    }
}

private struct TeamInviteSheet: View {
    let invite: TeamsSnapshot.Invite
    @Binding var captured: Bool
    @EnvironmentObject private var store: UniSyncStore
    @Environment(\.dismiss) private var dismiss
    @Environment(\.scenePhase) private var phase
    @State private var image: UIImage?

    var body: some View {
        NavigationStack {
            ScrollView {
                if phase == .active && !captured {
                    VStack(spacing: 18) {
                        Text(invite.name).font(.title2.bold())
                        Text("\(String(invite.code.prefix(3))) \(String(invite.code.suffix(3)))")
                            .font(.largeTitle.monospacedDigit().weight(.semibold))
                        if let image {
                            Image(uiImage: image).interpolation(.none).resizable().scaledToFit()
                                .frame(maxWidth: 270)
                                .padding(18)
                                .background(.white, in: RoundedRectangle(cornerRadius: 16))
                                .accessibilityLabel("Team invitation QR code")
                        } else {
                            Text("Use the six-digit code if the QR is unavailable.").font(.footnote)
                        }
                        Text("Room \(String(invite.id.prefix(8))) · \(teamExpiry(invite.expiresAt))").font(.subheadline)
                        Text("Only show this to people you trust. Either invite lets someone join without approval.")
                            .font(.footnote).foregroundStyle(.secondary)
                    }
                    .multilineTextAlignment(.center)
                    .padding(24)
                    .privacySensitive()
                }
            }
            .navigationTitle("Team invite")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } } }
        }
        .task {
            let filter = CIFilter.qrCodeGenerator()
            filter.message = Data(invite.qr.utf8)
            filter.correctionLevel = "M"
            if let output = filter.outputImage {
                let scaled = output.transformed(by: CGAffineTransform(scaleX: 6, y: 6))
                if let cg = CIContext().createCGImage(scaled, from: scaled.extent) {
                    image = UIImage(cgImage: cg)
                }
            }
            let remaining = Double(invite.expiresAt) / 1_000 - Date().timeIntervalSince1970
            try? await Task.sleep(for: .seconds(max(0, remaining)))
            if !Task.isCancelled {
                dismiss()
                store.showToast("Invite expired. Show invite for a fresh code.", kind: .warning)
            }
        }
    }
}
