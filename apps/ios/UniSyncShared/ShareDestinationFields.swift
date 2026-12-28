import SwiftUI

/// Both surfaces use exactly the same controls and destination-specific bindings.
struct ShareDestinationFields: View {
    @Binding var draft: MultiTeamShareState
    let peers: [SharedPeerSummary]
    let teams: [ShareTeam]
    var canEditDescription = true
    var descriptionUnavailable = false
    var teamStatus: String?
    var reloadingTeams = false
    var reloadTeams: () -> Void
    var clipboardTitle = MultiTeamShareState.Destination.clipboard.rawValue
    /// Keeps tags and the description closed until the person asks for them.
    var collapsesDetails = false

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Picker("Destination", selection: $draft.destination) {
                ForEach(MultiTeamShareState.Destination.allCases, id: \.self) {
                    Text(title($0)).tag($0)
                }
            }
            .pickerStyle(.segmented)
            switch draft.destination {
            case .clipboard:
                if collapsesDetails {
                    DisclosureGroup("Add tags or a description") {
                        VStack(alignment: .leading, spacing: 12) { clipboardFields }.padding(.top, 8)
                    }
                } else {
                    clipboardFields
                }
            case .circle:
                if peers.isEmpty {
                    Text("Pair a device in UniSync first.").foregroundStyle(.secondaryText)
                } else {
                    let all = Set(peers.map(\.id))
                    Button(draft.devices == all ? "Clear selection" : "Select all") {
                        draft.devices = draft.devices == all ? [] : all
                    }
                    ForEach(peers) { peer in
                        check(peer.name, selected: draft.devices.contains(peer.id), detail: peer.online ? "Online" : "Offline") {
                            if !draft.devices.insert(peer.id).inserted { draft.devices.remove(peer.id) }
                        }
                    }
                }
                TextField("Note (optional)", text: $draft.circleNote, axis: .vertical)
            case .teams:
                if let teamStatus {
                    Text(teamStatus).font(.footnote).foregroundStyle(.secondaryText)
                } else if teams.isEmpty {
                    Text("No teams yet. Join a team in UniSync.").foregroundStyle(.secondaryText)
                }
                Button("Refresh teams", action: reloadTeams)
                    .disabled(reloadingTeams)
                ForEach(teams) { team in
                    let open = draft.expanded.contains(team.id)
                    HStack(spacing: 10) {
                        Button {
                            draft.toggleWhole(team)
                        } label: {
                            Image(systemName: draft.wholeTeams.contains(team.id) ? "checkmark.circle.fill" : "circle")
                                .frame(width: 44, height: 44).contentShape(Rectangle())
                        }
                        .accessibilityLabel("Whole team, \(team.name)")
                        .accessibilityAddTraits(draft.wholeTeams.contains(team.id) ? .isSelected : [])
                        .disabled(team.recipients.isEmpty)
                        Button {
                            if open { draft.expanded.remove(team.id) }
                            else { draft.expanded.insert(team.id) }
                        } label: {
                            HStack {
                                Text(team.name)
                                Spacer()
                                Text("\(draft.selected[team.id]?.count ?? 0)/\(team.recipients.count)")
                                    .monospacedDigit().foregroundStyle(.secondaryText)
                                Image(systemName: open ? "chevron.up" : "chevron.down").font(.caption)
                            }
                            .frame(minHeight: 44).contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .accessibilityHint(open ? "Hide members" : "Show members")
                    }
                    if open {
                        ForEach(team.recipients) { member in
                            check(member.name, selected: draft.selected[team.id]?.contains(member.id) == true) {
                                draft.toggle(member.id, in: team)
                            }.padding(.leading, 54)
                        }
                    }
                    Divider()
                }
                VStack(alignment: .leading, spacing: 4) {
                    Text("Members · \(draft.recipientCount)    Teams · \(draft.selected.count)")
                        .font(.subheadline.weight(.medium)).monospacedDigit()
                    Text("Each member gets it on all their eligible devices.")
                        .font(.footnote).foregroundStyle(.secondaryText)
                }
                TextField("Message (optional)", text: $draft.teamMessage, axis: .vertical)
                if draft.undoSeconds == MultiTeamShareState.extensionUndoSeconds {
                    LabeledContent("Undo delay", value: "\(draft.undoSeconds)s")
                } else {
                    Picker("Undo delay", selection: $draft.undoSeconds) {
                        ForEach(MultiTeamShareState.appUndoDelays, id: \.self) { Text("\($0)s").tag($0) }
                    }
                }
            }
        }
        .textFieldStyle(.roundedBorder)
    }

    @ViewBuilder
    private var clipboardFields: some View {
        TextField("Tags (comma separated)", text: $draft.tagText)
            .textInputAutocapitalization(.never)
        if canEditDescription {
            TextField("Description (optional)", text: $draft.clipboardDescription, axis: .vertical)
                .lineLimit(1...4)
        } else if !descriptionUnavailable {
            if !draft.clipboardDescription.isEmpty { Text(draft.clipboardDescription) }
            Text("Descriptions can only be edited just after capture.").font(.footnote).foregroundStyle(.secondaryText)
        }
    }

    private func title(_ destination: MultiTeamShareState.Destination) -> String {
        switch destination {
        case .clipboard: clipboardTitle
        case .circle: "Devices"
        case .teams: "Team"
        }
    }

    private func check(_ name: String, selected: Bool, detail: String? = nil, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            HStack {
                Image(systemName: selected ? "checkmark.circle.fill" : "circle")
                    .foregroundStyle(selected ? AnyShapeStyle(.tint) : AnyShapeStyle(.secondary))
                Text(name).foregroundStyle(.primary)
                Spacer()
                if let detail { Text(detail).font(.caption).foregroundStyle(.secondaryText) }
            }
            .frame(minHeight: 44).contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(selected ? .isSelected : [])
    }
}

struct ShareProgress: View {
    @ObservedObject var delivery: MultiTeamDelivery
    var fallback: String
    var body: some View {
        HStack {
            ProgressView()
            Text(delivery.progress.isEmpty ? fallback : delivery.progress)
            Spacer()
            if delivery.undoAvailable { Button("Undo") { delivery.undo() }.buttonStyle(.bordered) }
        }
        .padding()
    }
}
