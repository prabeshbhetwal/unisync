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
        let id, name, role: String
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

        var title: String {
            name == "Private room · \(id.prefix(8))" ? "Private team" : name
        }
        var label: String { host.isEmpty ? title : "\(title) · \(host)" }
    }
    struct NearbyDevice: Decodable, Identifiable {
        let id, name, platform: String
    }
    struct Invite: Decodable, Identifiable {
        let id, name, code, qr: String
        let expiresAt: Int64
    }

    let teams: [Team]
    let rooms: [Room]
    let nearbyDevices: [NearbyDevice]
    var requests: [TeamJoinState.Request]
    let lastJoinedRequest: TeamJoinState.Completion?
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
    let requestID: String?
    let deviceID: String?
    let action: () -> Void
}

private struct NewCircleApproval: View {
    let approve: (String) -> Void
    @State private var name = ""

    var body: some View {
        let trimmed = name.trimmingCharacters(in: .whitespacesAndNewlines)
        TextField("New team name", text: $name)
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
    @State private var form: FormMode?
    @State private var localBusy = false
    @State private var loadFailed = false
    @State private var revision = 0
    @State private var confirmation: TeamConfirmation?
    @State private var invite: TeamsSnapshot.Invite?
    @State private var name = ""
    @State private var monogram = ""
    @State private var duration = "session"
    @State private var access = "code_and_nearby"
    @State private var mesh = false
    @State private var stealth = false
    @State private var advanced = false
    @State private var handoff: TeamNearbyHandoff?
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
    private var busy: Bool { localBusy || store.teamActionInProgress }
    private var waiting: Bool { store.teamJoin.requestID != nil }
    private var primary: UniSyncProminentButtonStyle {
        .init(accent: appearance.accent, schemeOverride: effectiveScheme, fullWidth: true)
    }

    var body: some View {
        List {
            if captured {
                Label("Stop screen sharing or recording to use Team.", systemImage: "eye.slash")
            } else if phase != .active {
                Label("Team is hidden", systemImage: "lock")
            } else if store.nativeState == .starting || store.nativeState == .suspending || store.nativeState == .suspended {
                ProgressView("Connecting to Team…")
            } else if !store.nativeReady {
                Label("Team is available when UniSync is running.", systemImage: "network.slash")
            } else {
                if busy || (snapshot == nil && !loadFailed) { ProgressView("Updating teams…") }
                if loadFailed { Button("Couldn’t refresh teams. Retry") { revision += 1 } }
                if let snapshot {
                    content(snapshot)
                }
            }
        }
        .scrollContentBackground(.hidden)
        .readableWidth()
        .background(UniSyncTokens.color("surface.canvas", effectiveScheme))
        .scrollDismissesKeyboard(.interactively)
        .refreshable { await refresh() }
        .onAppear { captured = UIScreen.main.isCaptured }
        .onReceive(NotificationCenter.default.publisher(for: UIScreen.capturedDidChangeNotification)) { _ in
            captured = UIScreen.main.isCaptured
        }
        .task(id: "\(ready)-\(revision)-\(busy)") {
            guard ready, !busy else { return }
            while !Task.isCancelled {
                await refresh()
                let fast = form == .join || waiting
                try? await Task.sleep(for: .seconds(fast ? 1.5 : 3))
            }
        }
        .onChange(of: ready) { _, active in
            if !active {
                revision += 1
                // The list and the invite hide themselves while the app is inactive. What was typed
                // stays, so a code can be fetched from another app.
                confirmation = nil
                snapshot = nil
            }
        }
        .onChange(of: captured) { _, captured in
            if captured { clearPrivateContent() }
        }
        .onChange(of: store.pendingNearbyJoin, initial: true) { _, device in
            guard let device else { return }
            store.pendingNearbyJoin = nil
            if form != .join { toggle(.join) }
            handoff = device
        }
        .onChange(of: store.pendingTeamInvite, initial: true) { _, link in
            guard let link else { return }
            store.pendingTeamInvite = nil
            cancelCamera()
            form = .join
            roomID = ""
            credential = link
            store.showToast("Invite ready. Check it’s from someone you trust, then tap Join team.",
                            symbol: "person.3", kind: .info, duration: .seconds(6))
        }
        .onChange(of: phase) { _, phase in
            if phase == .background { cancelCamera() }
        }
        .onDisappear {
            actionTask?.cancel()
            actionTask = nil
            localBusy = false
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
                guard let link = TeamInviteLink.credential(from: value) else {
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
                    .accessibilityIdentifier("teams.toggleCreate")
                    .disabled(busy || (form != .create && (waiting || loadFailed)))
                Button(form == .join ? "Cancel" : "Join team") { toggle(.join) }
                    .accessibilityIdentifier("teams.toggleJoin")
                    .disabled(busy || (form != .join && (waiting || loadFailed)))
            }
            .buttonStyle(UniSyncSecondaryButtonStyle(schemeOverride: effectiveScheme, fullWidth: true))
        } footer: {
            Text("Only what you send is shared. Arrivals stay in team inbox until you move them to your personal clipboard.").foregroundStyle(.secondaryText)
        }
        .listRowBackground(raised)

        if ready && !loadFailed {
            if waiting && !busy && (store.teamJoin.cancelling || !data.requests.contains(where: { !$0.incoming })) {
                ProgressView(store.teamJoin.cancelling
                    ? "Couldn’t cancel. Checking whether you joined…"
                    : "Checking the team owner’s response…")
            }
            ForEach(data.requests) { request in
                let title = data.teams.first { $0.id == request.teamId }?.name
                    ?? data.rooms.first { $0.id == request.teamId }?.title ?? "Nearby team"
                verification(request, title: title)
                    .disabled(busy)
            }
        }
        if form == .create {
            createForm
                .disabled(busy || loadFailed || waiting)
        } else if form == .join {
            joinForm(data)
                .disabled(busy || loadFailed || waiting)
        } else if let team = data.teams.first(where: { $0.id == store.selectedTeamID }) ?? data.teams.first {
            details(team, teams: data.teams)
                .disabled(busy || loadFailed)
        } else if !waiting && data.requests.isEmpty {
            ContentUnavailableView("No teams yet", systemImage: "person.3",
                description: Text("Create a team and invite people to it. Or join one with its QR code, its 6-digit code, or by asking a nearby device.").foregroundStyle(.secondaryText))
                .listRowBackground(Color.clear)
        }
    }

    private func clearPrivateContent() {
        handoff = nil
        invite = nil
        scanning = false
        credential = ""
        confirmation = nil
        snapshot = nil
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
        advanced = false
        handoff = nil
    }

    /// How many characters to remove from the end until the name fits the byte limit.
    private static func charactersOver(_ limit: Int, in name: String) -> Int {
        var kept = name
        while kept.utf8.count > limit { kept.removeLast() }
        return name.count - kept.count
    }

    private var createForm: some View {
        let trimmed = name.trimmingCharacters(in: .whitespacesAndNewlines)
        let tooLong = Self.charactersOver(64, in: trimmed)
        return Section {
            TextField("Team name", text: $name)
            if tooLong > 0 {
                Text("This name is too long. Remove about \(tooLong) \(tooLong == 1 ? "character" : "characters").")
                    .foregroundStyle(.red).font(.caption)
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
            .accessibilityIdentifier("teams.duration")
            Picker("Who can join", selection: $access) {
                Text("Code, QR or nearby approval").tag("code_and_nearby")
                Text("Code or QR only").tag("code_or_qr_only")
                Text("Locked").tag("locked")
            }
            .accessibilityIdentifier("teams.joinPolicy")
            .onChange(of: access) { _, next in
                if next == "locked" { stealth = false }
            }
            DisclosureGroup("Advanced", isExpanded: $advanced) {
                if access != "locked" {
                    Toggle("Hide team and owner names on the network", isOn: $stealth)
                }
                Toggle("Also allow connections over a private network", isOn: $mesh)
            }
            .accessibilityIdentifier("teams.advanced")
            Button("Create team") {
                perform("create", [
                    "name": trimmed, "monogram": monogram, "ttl": duration,
                    "joinPolicy": access, "mesh": mesh, "stealth": stealth
                ], "Team created")
            }
            .buttonStyle(primary)
            .disabled(trimmed.isEmpty || trimmed.utf8.count > 64)
            .accessibilityIdentifier("teams.submitCreate")
        } header: {
            Text("New team").foregroundStyle(.secondaryText)
        } footer: {
            Text(access == "locked" ? "A locked team cannot accept new members or issue invites." :
                "Anyone with the current code or QR can join without approval.").foregroundStyle(.secondaryText)
        }
        .listRowBackground(raised)
    }

    /// Three separate ways in: scan a QR code, type a code, or ask someone nearby.
    @ViewBuilder
    private func joinForm(_ data: TeamsSnapshot) -> some View {
        let input = credential.trimmingCharacters(in: .whitespacesAndNewlines)
        let link = TeamInviteLink.credential(from: input) != nil
        let selectedRoom = roomID.isEmpty
            ? (data.rooms.count == 1 ? data.rooms.first : nil)
            : data.rooms.first { $0.id == roomID }
        let blocker = TeamJoinForm.blocker(input: input, isLink: link, teamsFound: data.rooms.count,
                                           teamChosen: selectedRoom != nil, waiting: waiting)
        let join = {
            var args: [String: Any] = ["credential": input]
            if !link {
                guard let selectedRoom else { return }
                args["id"] = selectedRoom.id
            }
            perform("join", args, "Joined team")
        }

        Section {
            Text("You’ll share your name (\(data.profile)) and device with the team. Only use an invite from someone you trust.")
                .font(.footnote).foregroundStyle(.secondaryText)
            Button { requestCamera() } label: { Label("Scan team QR", systemImage: "qrcode.viewfinder") }
                .buttonStyle(UniSyncSecondaryButtonStyle(schemeOverride: effectiveScheme, fullWidth: true))
            if link {
                Label("Invite ready", systemImage: "qrcode").font(.footnote)
                    .accessibilityIdentifier("teams.join.inviteReady")
                Button("Join team", action: join)
                    .buttonStyle(primary)
                    .disabled(blocker != nil)
                    .accessibilityIdentifier("teams.join.submitInvite")
                if let blocker { Text(blocker).font(.footnote).foregroundStyle(.secondaryText) }
                Button("Remove invite", role: .destructive) { credential = "" }
            }
        } header: {
            Text("Scan a QR code").foregroundStyle(.secondaryText)
        }
        .listRowBackground(raised)

        if !link {
            Section {
                TextField("6-digit code", text: Binding(
                    get: { credential },
                    set: { raw in
                        guard raw.utf8.count <= TeamInviteLink.maxBytes else {
                            credential = ""
                            store.showToast("Invite too long. Enter a code or scan the QR again.", kind: .warning)
                            return
                        }
                        credential = TeamJoinForm.credential(from: raw)
                        if credential.isEmpty && raw.contains("://") {
                            store.showToast("This link can’t be read. Ask for a new invite link or QR code.", kind: .warning)
                        }
                    }
                ))
                .font(.system(.title3, design: .monospaced))
                .keyboardType(.numberPad)
                .textContentType(.oneTimeCode)
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
                .privacySensitive()
                .accessibilityIdentifier("teams.join.code")
                if !data.rooms.isEmpty || !roomID.isEmpty {
                    Picker("Team for this code", selection: $roomID) {
                        Text(data.rooms.count == 1 ? (data.rooms.first?.label ?? "Choose a team") : "Choose a team").tag("")
                        ForEach(data.rooms) { room in
                            Text(room.label).tag(room.id)
                        }
                        if !roomID.isEmpty && !data.rooms.contains(where: { $0.id == roomID }) {
                            Text("Team unavailable").tag(roomID)
                        }
                    }
                }
                Button("Join team", action: join)
                    .buttonStyle(primary)
                    .disabled(blocker != nil)
                    .accessibilityIdentifier("teams.join.submitCode")
                if let blocker {
                    Text(blocker).font(.footnote).foregroundStyle(.secondaryText)
                        .accessibilityIdentifier("teams.join.blocker")
                }
            } header: {
                Text("Enter a code").foregroundStyle(.secondaryText)
            } footer: {
                Text("A code works only while both devices are on the same network.").foregroundStyle(.secondaryText)
            }
            .listRowBackground(raised)
        }

        Section {
            Text("Choose someone on the same network. They can choose a team or create one when they approve. Your personal clipboard history stays private.")
                .font(.footnote).foregroundStyle(.secondaryText)
                .accessibilityIdentifier("teams.join.nearby")
            let wanted = handoff?.pick(from: data.nearbyDevices, name: \.name, platform: \.platform)
            if let handoff {
                if let wanted {
                    Text("\(wanted.name) asked to pair with you. Ask to join their team to share with them without syncing your history.")
                        .font(.footnote)
                    Button("Ask \(wanted.name) to join") { askToJoin(wanted, profile: data.profile) }
                        .buttonStyle(primary)
                        .disabled(waiting)
                        .accessibilityIdentifier("teams.join.handoff")
                } else {
                    Text("Looking for \(handoff.name)… Keep UniSync open on both devices.")
                        .foregroundStyle(.secondaryText)
                }
            } else if data.nearbyDevices.isEmpty {
                Text("No devices found yet. Keep UniSync open on both devices and allow local network access.")
                    .foregroundStyle(.secondaryText)
            }
            ForEach(data.nearbyDevices.filter { $0.id != wanted?.id }) { device in
                HStack {
                    VStack(alignment: .leading, spacing: 4) {
                        Text(device.name).font(.headline)
                        Text(device.platform).font(.caption).foregroundStyle(.secondaryText)
                    }
                    Spacer()
                    Button("Ask to join") { askToJoin(device, profile: data.profile) }
                        .buttonStyle(.borderless).frame(minHeight: 44)
                        .disabled(waiting)
                        .accessibilityLabel("Ask to join on \(device.name), \(device.platform)")
                }
            }
        } header: {
            Text("Find nearby").foregroundStyle(.secondaryText)
        }
        .listRowBackground(raised)

        TitledSection("Nearby teams") {
            if data.rooms.isEmpty {
                Text("No teams found yet. Join the same network as the team, or scan its QR code.")
                    .foregroundStyle(.secondaryText)
            }
            ForEach(data.rooms) { room in
                VStack(alignment: .leading, spacing: 5) {
                    Text(room.title).font(.headline)
                    if !room.host.isEmpty { Text(room.host).font(.caption).foregroundStyle(.secondaryText) }
                    if room.nearby {
                        Button("Ask to join") {
                            confirm("Request access", "Send your name and device to \(room.label)? Compare the six digits with the team owner in person. Your clipboard history stays private.") {
                                perform("nearby", ["id": room.id])
                            }
                        }
                        .buttonStyle(.borderless).frame(minHeight: 44)
                        .disabled(waiting)
                    } else {
                        Text("Invite code or QR required").font(.footnote)
                    }
                }
            }
        }
        .listRowBackground(raised)
    }

    /// Always asks first. Nothing is sent until the alert is confirmed.
    private func askToJoin(_ device: TeamsSnapshot.NearbyDevice, profile: String) {
        confirm("Send request", "Share your name (\(profile)) and device with \(device.name)? Compare the six digits on both screens before they approve. Your clipboard history stays private.", deviceID: device.id) {
            perform("nearby", ["deviceId": device.id])
        }
    }

    private func requestCamera() {
        guard ready, cameraTask == nil else { return }
        cameraTask = Task { @MainActor in
            let allowed = await AVCaptureDevice.requestAccess(for: .video)
            guard !Task.isCancelled else { return }
            cameraTask = nil
            guard ready, form == .join, !busy, !loadFailed, !waiting else { return }
            if allowed {
                scanning = true
            } else {
                store.showToast("Allow camera access in Settings or use the invite code.", kind: .warning)
            }
        }
    }

    private func verification(_ request: TeamJoinState.Request, title: String) -> some View {
        Section {
            if request.incoming { Text(request.name).font(.headline) }
            Text("\(request.device) · \(request.platform)").font(.subheadline)
            HStack(spacing: 14) {
                LazyVGrid(columns: [GridItem(.fixed(24), spacing: 3), GridItem(.fixed(24))], spacing: 3) {
                    ForEach(request.tiles.indices, id: \.self) { index in
                        let tile = request.tiles[index]
                        Text(tile.glyph).font(.system(size: 14, weight: .semibold))
                            .foregroundStyle(tile.lightInk ? Color.white : Color.black)
                            .frame(width: 24, height: 24)
                            .background(Color(hex: tile.background), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                    }
                }
                .frame(width: 51)
                .accessibilityElement(children: .ignore)
                .accessibilityLabel(request.tiles.map(\.description).joined(separator: ", "))
                Text(request.code).font(.largeTitle.monospacedDigit())
            }
            .privacySensitive()
            Text(request.incoming ? "Compare the six digits on both screens. Decline if they differ."
                 : "Keep UniSync open. Compare these six digits with the team owner and cancel if they differ. Your personal history stays private.")
                .font(.footnote).foregroundStyle(.secondaryText)
            if request.incoming {
                if request.hostChooses {
                    Text("Choose a team below or create a new one. Your clipboard history stays private.")
                    ForEach((snapshot?.teams ?? []).filter { $0.canInvite && $0.joinPolicy == "code_and_nearby" }) { circle in
                        Button("Add to " + circle.name) {
                            confirm("Codes match", "Only add \(request.name) to \(circle.name) if their device shows \(request.code).", requestID: request.id) {
                                respond(request, approve: true, circle: circle.id)
                            }
                        }
                    }
                    NewCircleApproval { newName in
                        confirm("Codes match", "Only add \(request.name) to \(newName) if their device shows \(request.code).", requestID: request.id) {
                            perform("respond", [
                                "id": request.teamId, "requestId": request.id, "code": request.code,
                                "chooseCircle": true, "approve": true, "newCircleName": newName
                            ], "Team created and device added")
                        }
                    }
                    .id(request.id)
                } else {
                    Button("Review request") {
                        confirm("Codes match", "Only admit \(request.name) to \(title) if their device shows \(request.code).", requestID: request.id) {
                            respond(request, approve: true)
                        }
                    }
                }
                Button("Decline", role: .destructive) { respond(request, approve: false) }
            } else {
                Button("Cancel request") {
                    perform("cancelRequest", ["requestId": request.id], "Request cancelled")
                }
                .disabled(store.teamJoin.cancelling)
            }
        } header: {
            if request.hostChooses {
                Text(request.incoming ? "Request to join a team" : "Waiting for \(request.device) to choose a team").foregroundStyle(.secondaryText)
            } else {
                Text(request.incoming ? "Join request · \(title)" : "Waiting for \(title)").foregroundStyle(.secondaryText)
            }
        }
        .listRowBackground(raised)
    }

    private func respond(_ request: TeamJoinState.Request, approve: Bool, circle: String? = nil) {
        perform("respond", [
            "id": circle ?? request.teamId, "chooseCircle": request.hostChooses,
            "requestId": request.id, "approve": approve, "code": request.code
        ], approve ? "Device added" : "Request declined")
    }

    @ViewBuilder
    private func details(_ team: TeamsSnapshot.Team, teams: [TeamsSnapshot.Team]) -> some View {
        Section {
            Picker("Current team", selection: Binding(get: { team.id }, set: { store.selectedTeamID = $0 })) {
                ForEach(teams) { item in
                    Text("\(item.monogram) · \(item.name)").tag(item.id)
                }
            }
            .accessibilityIdentifier("teams.current")
            VStack(alignment: .leading, spacing: 5) {
                Text("\(TeamRole.title(for: team.role)) · \(team.online) online")
                Text(teamExpiry(team.expiresAt))
                Text("\(team.access) · \(team.mesh ? "Nearby and private networks" : "Nearby only")")
                if team.stealth { Label("Names hidden on the network", systemImage: "eye.slash") }
            }
            .font(.subheadline).foregroundStyle(.secondaryText)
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
            .accessibilityIdentifier("teams.incomingPolicy")
        } header: {
            Text("Team inbox on this device").foregroundStyle(.secondaryText)
        } footer: {
            Text("Trusted senders bypass this rule. Flagged sensitive items always need approval.").foregroundStyle(.secondaryText)
        }
        .listRowBackground(raised)

        TitledSection("Members · \(team.members.count)") {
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
            if TeamRole(rawValue: team.role) == .owner {
                Button("Dissolve team", role: .destructive) { leave(team, dissolve: true) }
            }
        }
        .listRowBackground(raised)
    }

    private func leave(_ team: TeamsSnapshot.Team, dissolve: Bool) {
        let label = dissolve ? "Dissolve team" : "Leave on this device"
        let impact = dissolve ? "End \(team.name) for everyone on all devices?"
            : "Leave \(team.name) on this device? Other devices stay in the team."
        confirm(label, "\(impact) team inbox items you haven’t saved here will be deleted. Personal copies stay.", destructive: true) {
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
                        .font(.caption).foregroundStyle(.secondaryText)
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
                Text(TeamRole.title(for: person.role)).font(.caption).foregroundStyle(.secondaryText)
                let online = person.devices.filter(\.online).count
                Text("\(online)/\(person.devices.count) online\(person.trusted ? " · Trusted sender" : "")")
                    .font(.caption).foregroundStyle(.secondaryText)
            }
        }
    }

    private func revoke(_ person: TeamsSnapshot.Person, device: TeamsSnapshot.Device?, from team: TeamsSnapshot.Team) {
        let whom = device.map { "\($0.name) (\($0.platform)) belonging to \(person.name)" }
            ?? "\(person.name) and all their devices"
        let label = device == nil ? "Revoke member" : "Revoke device"
        confirm(label, "Remove \(whom) from \(team.name)? They will lose access to this team.", destructive: true) {
            var args = team.target
            args["userId"] = person.id
            args["scope"] = device == nil ? "person" : "device"
            if let device { args["deviceId"] = device.id }
            perform("revoke", args, device == nil ? "Member revoked" : "Device revoked")
        }
    }

    private func confirm(
        _ label: String, _ detail: String, destructive: Bool = false,
        requestID: String? = nil, deviceID: String? = nil, action: @escaping () -> Void
    ) {
        confirmation = TeamConfirmation(label: label, detail: detail, destructive: destructive,
                                        requestID: requestID, deviceID: deviceID, action: action)
    }

    private func perform(_ operation: String, _ args: [String: Any], _ message: String = "") {
        guard ready, !busy, !loadFailed else { return }
        revision += 1
        if ["nearby", "cancelRequest", "respond", "create", "join"].contains(operation) {
            if let id = args["requestId"] as? String {
                guard snapshot?.requests.contains(where: { $0.id == id }) == true else { return }
            }
            // Re-enable controls only after refreshing the post-action state.
            snapshot = nil
            store.performTeamAction(operation, args, message)
            return
        }
        localBusy = true
        let current = revision
        actionTask = Task { @MainActor in
            defer {
                if !Task.isCancelled {
                    actionTask = nil
                    localBusy = false
                    revision += 1
                }
            }
            do {
                let reply = try await MobileWorkspace.request("teams.\(operation)", args)
                guard !Task.isCancelled, current == revision, ready else { return }
                if operation == "invite" {
                    invite = try JSONDecoder().decode(TeamsSnapshot.Invite.self, from: JSONSerialization.data(withJSONObject: reply))
                } else if operation == "leave" {
                    store.selectedTeamID = ""
                }
                if !message.isEmpty { store.showToast(message, kind: .success) }
            } catch {
                guard !Task.isCancelled, current == revision, ready else { return }
                store.showToast(error.localizedDescription, kind: .warning)
            }
        }
    }

    private func closeForm() {
        cancelCamera()
        handoff = nil
        form = nil
        invite = nil
        credential = ""
        roomID = ""
        confirmation = nil
    }

    private func refresh() async {
        guard !Task.isCancelled, ready, !busy else { return }
        refreshSequence += 1
        let sequence = refreshSequence
        let current = revision
        do {
            let reply = try await MobileWorkspace.request("teams.state")
            guard !Task.isCancelled, current == revision, sequence == refreshSequence, ready, !busy else { return }
            var next = try JSONDecoder().decode(TeamsSnapshot.self, from: JSONSerialization.data(withJSONObject: reply))
            let cancelWasLate = store.teamJoin.cancelling
            let outcome = store.teamJoin.reconcile(
                requests: &next.requests, completion: next.lastJoinedRequest, activeTeams: next.teams.map(\.id)
            )
            store.teamPromptDeadline = next.requests.isEmpty ? nil : ContinuousClock.now.advanced(by: .seconds(15))
            if let id = confirmation?.requestID, !next.requests.contains(where: { $0.id == id }) {
                confirmation = nil
            }
            if let id = confirmation?.deviceID, !next.nearbyDevices.contains(where: { $0.id == id }) {
                confirmation = nil
            }
            if let invite, !next.teams.contains(where: { $0.id == invite.id && $0.canInvite }) {
                self.invite = nil
            }
            if waiting && form != nil { closeForm() }
            if let notice = store.teamNotice {
                store.teamNotice = nil
                if let id = notice.teamID {
                    closeForm()
                    if next.teams.contains(where: { $0.id == id }) {
                        store.selectedTeamID = id
                        store.showToast(notice.text, kind: .success)
                    } else {
                        store.showToast("That team is no longer available. Check with the team owner.", kind: .warning)
                    }
                } else {
                    store.showToast(notice.text, kind: notice.success ? .success : .warning)
                }
            }
            switch outcome {
            case .joined(let id):
                closeForm()
                store.selectedTeamID = id
                store.showToast(cancelWasLate ? "You joined the team before cancellation." : "Joined team", kind: .success)
            case .unconfirmed:
                store.showToast("Couldn’t confirm the join. Check with the team owner before trying again.", kind: .warning)
            case nil: break
            }
            if !next.teams.contains(where: { $0.id == store.selectedTeamID }) {
                store.selectedTeamID = next.teams.first?.id ?? ""
            }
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

// Native decisions can finish while the view is hidden or gone. Keep only their
// outcome and deliver it after a successful foreground state read.
private extension UniSyncStore {
    func performTeamAction(_ operation: String, _ args: [String: Any], _ message: String) {
        teamActionInProgress = true
        if operation == "respond" { teamPromptDeadline = nil }
        Task { @MainActor in
            defer { teamActionInProgress = false }
            do {
                let reply = try await MobileWorkspace.request("teams.\(operation)", args)
                switch operation {
                case "nearby":
                    guard let raw = reply["request"] as? [String: Any],
                          let prompt = try? JSONDecoder().decode(TeamJoinState.Request.self, from: JSONSerialization.data(withJSONObject: raw)),
                          prompt.matches(deviceID: args["deviceId"] as? String, roomID: args["id"] as? String) else {
                        teamNotice = ("Couldn’t verify the nearby request. Check with the team owner.", false, nil)
                        return
                    }
                    teamJoin.track(prompt.id)
                    teamPromptDeadline = ContinuousClock.now.advanced(by: .seconds(15))
                case "cancelRequest":
                    guard let id = args["requestId"] as? String else { return }
                    teamJoin.cancel(id, accepted: true)
                    teamPromptDeadline = nil
                    teamNotice = (message, true, nil)
                case "respond" where args["approve"] as? Bool == false:
                    teamNotice = (message, true, nil)
                default:
                    guard let id = reply["id"] as? String, !id.isEmpty, id != TeamJoinState.hostChooses else {
                        teamNotice = ("Couldn’t confirm the team. Check Team.", false, nil)
                        return
                    }
                    teamNotice = (message, true, id)
                }
            } catch {
                if operation == "cancelRequest", let id = args["requestId"] as? String {
                    teamJoin.cancel(id, accepted: false)
                } else {
                    teamNotice = (error.localizedDescription, false, nil)
                }
            }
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
                        Text(invite.name).font(.title2.weight(.semibold))
                        Text("\(String(invite.code.prefix(3))) \(String(invite.code.suffix(3)))")
                            .font(.system(.largeTitle, design: .monospaced).weight(.semibold))
                            .accessibilityLabel("Code " + invite.code.map(String.init).joined(separator: " "))
                        if let image {
                            Image(uiImage: image).interpolation(.none).resizable().scaledToFit()
                                .frame(maxWidth: 270)
                                .padding(18)
                                .background(.white, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
                                .accessibilityLabel("Team invitation QR code")
                        } else {
                            Text("Use the six-digit code if the QR is unavailable.").font(.footnote)
                        }
                        Text(teamExpiry(invite.expiresAt)).font(.subheadline)
                        ShareLink(item: invite.qr) {
                            Label("Share invite link", systemImage: "square.and.arrow.up")
                        }
                        .accessibilityIdentifier("teams.invite.share")
                        Button {
                            store.writeLocalText(
                                invite.qr,
                                expirationDate: Date(timeIntervalSince1970: Double(invite.expiresAt) / 1_000),
                                toastMessage: "Invite link copied")
                        } label: {
                            Label("Copy invite link", systemImage: "doc.on.doc")
                        }
                        .accessibilityIdentifier("teams.invite.copy")
                        Text("Only share this with people you trust. The code, QR and link each let someone join without approval.")
                            .font(.footnote).foregroundStyle(.secondaryText)
                    }
                    .multilineTextAlignment(.center)
                    .buttonStyle(UniSyncSecondaryButtonStyle(fullWidth: true))
                    .padding(24)
                    .privacySensitive()
                }
            }
            .themedForm()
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
