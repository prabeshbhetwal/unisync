import AVFoundation
import CoreImage.CIFilterBuiltins
import SwiftUI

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
        let mesh, stealth, canInvite: Bool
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
            let background, glyph: String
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
    let requests: [Request]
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

    private var effectiveScheme: ColorScheme { appearance.effectiveScheme(for: scheme) }
    private var raised: Color { UniSyncTokens.color("surface.raised", effectiveScheme) }
    private var ready: Bool { store.nativeReady && phase == .active }
    private var primary: UniSyncProminentButtonStyle {
        .init(accent: appearance.accent, schemeOverride: effectiveScheme, fullWidth: true)
    }

    var body: some View {
        List {
            if !store.nativeReady {
                Label("Teams will be available when UniSync is running.", systemImage: "network.slash")
            } else {
                if busy || (snapshot == nil && !loadFailed) { ProgressView("Updating teams…") }
                if loadFailed { Button("Couldn’t refresh teams. Retry") { revision += 1 } }
                if let snapshot {
                    content(snapshot)
                        .disabled(busy || loadFailed)
                }
            }
        }
        .scrollContentBackground(.hidden)
        .background(UniSyncTokens.color("surface.canvas", effectiveScheme))
        .scrollDismissesKeyboard(.interactively)
        .refreshable { revision += 1 }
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
                invite = nil
                credential = ""
                confirmation = nil
            }
        }
        .sheet(item: $invite) { data in
            TeamInviteSheet(invite: data)
        }
        .sheet(isPresented: $scanning) {
            QRScannerSheetView { value in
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
                Button(form == .join ? "Cancel" : "Join team") { toggle(.join) }
            }
            .buttonStyle(UniSyncSecondaryButtonStyle(schemeOverride: effectiveScheme, fullWidth: true))
            .disabled(pendingTeamID != nil)
        } footer: {
            Text("Only what you send is shared. Arrivals stay in Team Inbox until you move them to your personal clipboard.")
        }
        .listRowBackground(raised)

        if phase == .active {
            ForEach(data.requests) { request in
                let title = data.teams.first { $0.id == request.teamId }?.name
                    ?? data.rooms.first { $0.id == request.teamId }?.name ?? "Nearby team"
                verification(request, title: title)
            }
        }
        if form == .create {
            createForm
        } else if form == .join {
            joinForm(data)
        } else if let team = data.teams.first(where: { $0.id == teamID }) ?? data.teams.first {
            details(team, teams: data.teams)
        } else if pendingTeamID == nil {
            ContentUnavailableView("No teams yet", systemImage: "person.3",
                description: Text("Create a team to invite people, or join one with a code, a QR link or nearby approval."))
                .listRowBackground(Color.clear)
        }
    }

    private func toggle(_ mode: FormMode) {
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
            if access != "locked" {
                Toggle("Hide team and host names on the network", isOn: $stealth)
            }
            Toggle("Allow mesh VPN alongside LAN", isOn: $mesh)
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
        Section {
            Text("You’ll share your name (\(data.profile)) and device with the team. Use invites only from hosts you trust.")
                .font(.footnote).foregroundStyle(.secondary)
            SecureField("6-digit code or team QR link", text: $credential)
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
                .onChange(of: credential) { _, raw in
                    if raw.utf8.count > 8192 { credential = "" }
                }
            if link { Label("Team QR link ready", systemImage: "qrcode").font(.footnote) }
            Button { requestCamera() } label: { Label("Scan team QR", systemImage: "qrcode.viewfinder") }
                .buttonStyle(UniSyncSecondaryButtonStyle(schemeOverride: effectiveScheme, fullWidth: true))
            if !link && (!data.rooms.isEmpty || !roomID.isEmpty) {
                Picker("Room for this code", selection: $roomID) {
                    Text(data.rooms.count == 1 ? "Detected room" : "Choose a room").tag("")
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
                if !link && !roomID.isEmpty { args["id"] = roomID }
                perform("join", args, "Joined team")
            }
            .buttonStyle(primary)
            .disabled(input.isEmpty || pendingTeamID != nil)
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
        Task { @MainActor in
            if await AVCaptureDevice.requestAccess(for: .video) {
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
                .accessibilityHidden(true)
                Text(request.code).font(.largeTitle.monospacedDigit())
            }
            .privacySensitive()
            Text("Compare the six digits and four tiles in person. Decline if they differ. The host has one minute to respond.")
                .font(.footnote).foregroundStyle(.secondary)
            if request.incoming {
                Button("Review request") {
                    confirm("Codes match", "Only admit \(request.name) to \(title) if their device shows \(request.code).") {
                        respond(request, approve: true)
                    }
                }
                Button("Decline", role: .destructive) { respond(request, approve: false) }
            }
        } header: {
            Text(request.incoming ? "Join request · \(title)" : "Waiting for \(title)")
        }
        .listRowBackground(raised)
    }

    private func respond(_ request: TeamsSnapshot.Request, approve: Bool) {
        perform("respond", [
            "id": request.teamId, "requestId": request.id, "approve": approve, "code": request.code
        ], approve ? "Approval sent" : "Request declined")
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
                Text("\(team.role) · \(team.online) online · Room \(String(team.id.prefix(8)))")
                Text(teamExpiry(team.expiresAt))
                Text("\(team.access) · \(team.mesh ? "LAN + mesh VPN" : "LAN only")")
                if team.stealth { Label("Names hidden on the network", systemImage: "eye.slash") }
            }
            .font(.subheadline).foregroundStyle(.secondary)
            if team.canInvite {
                Button { perform("invite", team.target) } label: {
                    Label("Show invite", systemImage: "qrcode")
                }
                Button("Rotate invite") {
                    confirm("Rotate invite", "The current code and QR on this device will stop working for \(team.name).", destructive: true) {
                        perform("rotate", team.target, "Invite rotated. Show invite for the new code.")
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

        let host = team.role == "Host"
        let label = host ? "Dissolve team" : "Leave team"
        Section {
            Button(label, role: .destructive) {
                let impact = host ? "End \(team.name) for everyone?" : "Leave \(team.name) on this device?"
                confirm(label, "\(impact) Unpromoted Team Inbox items on this device will be deleted. Personal copies stay.", destructive: true) {
                    var args = team.target
                    args["dissolve"] = host
                    perform("leave", args, host ? "Team dissolved" : "Left team")
                }
            }
        }
        .listRowBackground(raised)
    }

    private func updatePolicy(_ team: TeamsSnapshot.Team, value: String) {
        guard value != team.policy else { return }
        let apply = { perform("policy", ["id": team.id, "policy": value], "Inbox setting saved") }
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
                    Text("\(device.platform) · \(status) · \(String(device.id.prefix(8)))")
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
                            perform("sender", ["id": team.id, "userId": person.id, "trusted": value], "Sender setting saved")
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
        confirm(label, "Remove \(whom) from \(team.name)? The team key will rotate.", destructive: true) {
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
        busy = true
        revision += 1
        Task { @MainActor in
            defer {
                busy = false
                revision += 1
            }
            do {
                let reply = try await MobileWorkspace.request("teams.\(operation)", args)
                switch operation {
                case "create", "join", "nearby":
                    if operation == "nearby" { pendingTeamID = args["id"] as? String }
                    if let id = reply["id"] as? String { teamID = id }
                    form = nil
                    roomID = ""
                    credential = ""
                case "invite":
                    if ready {
                        invite = try JSONDecoder().decode(TeamsSnapshot.Invite.self, from: JSONSerialization.data(withJSONObject: reply))
                    }
                case "leave": teamID = ""
                default: break
                }
                if !message.isEmpty { store.showToast(message, kind: .success) }
            } catch {
                store.showToast(error.localizedDescription, kind: .warning)
            }
        }
    }

    private func refresh() async {
        let current = revision
        do {
            let reply = try await MobileWorkspace.request("teams.state")
            guard !Task.isCancelled, current == revision, ready, !busy else { return }
            let next = try JSONDecoder().decode(TeamsSnapshot.self, from: JSONSerialization.data(withJSONObject: reply))
            let waiting = next.requests.first { !$0.incoming }?.teamId
            if let previous = pendingTeamID, waiting == nil {
                if next.teams.contains(where: { $0.id == previous }) {
                    teamID = previous
                    form = nil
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
            guard !Task.isCancelled, current == revision else { return }
            invite = nil
            loadFailed = true
        }
    }
}

private struct TeamInviteSheet: View {
    let invite: TeamsSnapshot.Invite
    @Environment(\.dismiss) private var dismiss
    @Environment(\.scenePhase) private var phase
    @State private var image: UIImage?

    var body: some View {
        NavigationStack {
            ScrollView {
                if phase == .active {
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
            if !Task.isCancelled { dismiss() }
        }
    }
}
