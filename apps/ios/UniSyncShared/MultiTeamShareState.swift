import Foundation
import Combine

typealias ShareRequest = @MainActor (String, [String: Any]) async throws -> [String: Any]

struct ShareTeam: Identifiable, Equatable, Decodable, Sendable {
    struct Member: Identifiable, Equatable, Decodable, Sendable {
        let id, name: String
        let isSelf: Bool
    }
    let id, name: String
    let members: [Member]
    var recipients: [Member] {
        guard members.filter(\.isSelf).count == 1 else { return [] }
        return members.filter { !$0.isSelf }
    }

    @MainActor static func load(using request: ShareRequest = MobileWorkspace.request) async throws -> [Self] {
        struct Directory: Decodable { let teams: [ShareTeam] }
        // teams.state includes the local identity. teams.list omits it.
        let data = try await request("teams.state", [:])
        return try JSONDecoder().decode(Directory.self, from: JSONSerialization.data(withJSONObject: data)).teams
    }
}

struct MultiTeamShareState {
    enum Destination: String, CaseIterable {
        case clipboard = "Clipboard", circle = "Circle", teams = "Teams"
    }
    var destination: Destination = .clipboard
    var clipboardDescription = ""
    var tagText = ""
    var circleNote = ""
    var teamMessage = ""
    /// The space the clips land in for the team. UniSync uses Work when this is not set.
    var teamSpace: String?
    static let appUndoDelays = [5, 10, 15]
    static let extensionUndoSeconds = 1
    var undoSeconds = 5
    var devices: Set<String> = []
    var expanded: Set<String> = []
    private(set) var selected: [String: Set<String>] = [:]
    private(set) var wholeTeams: Set<String> = []

    var tags: [String] {
        var seen = Set<String>()
        return tagText.split(separator: ",").map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { !$0.isEmpty && seen.insert($0).inserted }
    }

    var trimmedDescription: String { clipboardDescription.trimmingCharacters(in: .whitespacesAndNewlines) }

    @MainActor static func loadDescription(id: UUID, using request: ShareRequest = MobileWorkspace.request) async throws -> String {
        let data = try await request("share.metadata", ["item_id": id.uuidString])
        return data["description"] as? String ?? ""
    }

    var recipientCount: Int { selected.values.reduce(0) { $0 + $1.count } }
    var selectedTeamIDs: Set<String> { Set(selected.keys) }

    mutating func prune(against teams: [ShareTeam]) {
        expanded.formIntersection(teams.map(\.id))
        for (id, selection) in selected {
            let members = Set(teams.first { $0.id == id }?.recipients.map(\.id) ?? [])
            let retained = selection.intersection(members)
            selected[id] = retained.isEmpty ? nil : retained
            // Never opt newly joined members in without an explicit selection.
            if retained.isEmpty || retained != members { wholeTeams.remove(id) }
        }
    }

    mutating func toggleWhole(_ team: ShareTeam) {
        let ids = Set(team.recipients.map(\.id))
        guard !ids.isEmpty else { return }
        if wholeTeams.remove(team.id) != nil {
            selected[team.id] = nil
        } else {
            wholeTeams.insert(team.id)
            selected[team.id] = ids
        }
    }

    mutating func toggle(_ member: String, in team: ShareTeam) {
        guard team.recipients.contains(where: { $0.id == member }) else { return }
        wholeTeams.remove(team.id)
        var ids = selected[team.id] ?? []
        if !ids.insert(member).inserted { ids.remove(member) }
        selected[team.id] = ids.isEmpty ? nil : ids
    }

    func metadataArguments(id: UUID, ticket: UUID) -> [String: Any] {
        let body = trimmedDescription
        return ["item_id": id.uuidString, "ticket": ticket.uuidString, "description": body.isEmpty ? NSNull() : body as Any]
    }

    @MainActor func saveDescription(id: UUID, ticket: UUID, using request: ShareRequest = MobileWorkspace.request) async throws {
        let response = try await request("share.setMetadata", metadataArguments(id: id, ticket: ticket))
        guard response["updated"] as? Bool == true else {
            throw SharedBridgeError(message: "The description wasn’t updated.")
        }
    }

    func dispatchArguments(teams: [ShareTeam], ids: [String], versions: [String: String]) throws -> [String: Any] {
        guard destination == .teams, recipientCount > 0, !ids.isEmpty,
              Set(ids).count == ids.count, Set(ids) == Set(versions.keys),
              versions.values.allSatisfy({ !$0.isEmpty }),
              Self.appUndoDelays.contains(undoSeconds) || undoSeconds == Self.extensionUndoSeconds else {
            throw SharedBridgeError(message: "Review your clips and recipients again.")
        }
        let targets = try selected.keys.sorted().map { key -> [String: Any] in
            guard let team = teams.first(where: { $0.id == key }), let ids = selected[key] else {
                throw SharedBridgeError(message: "Team unavailable. Refresh your teams.")
            }
            let members = Set(team.recipients.map(\.id))
            guard ids.isSubset(of: members), !wholeTeams.contains(key) || members == ids else {
                throw SharedBridgeError(message: "Team membership changed. Review recipients again.")
            }
            if wholeTeams.contains(key) { return ["team_id": key, "all_members": true] }
            return ["team_id": key, "recipient_user_ids": ids.sorted()]
        }
        var args: [String: Any] = [
            "team_targets": targets, "item_ids": ids, "review_versions": versions,
            "undo_delay_secs": undoSeconds, "shield_policy": "strict"
        ]
        let message = teamMessage.trimmingCharacters(in: .whitespacesAndNewlines)
        if !message.isEmpty { args["message"] = message }
        if let teamSpace { args["target_space"] = teamSpace }
        return args
    }
}

enum MultiTeamSubmission: Equatable {
    case pending(String), submitting(String), cancelled, complete([Result])
    struct Result: Equatable, Decodable {
        let team_id: String
        let submitted: Bool
        private let rawError: String?
        private enum CodingKeys: String, CodingKey { case team_id, submitted, rawError = "error" }
        var error: String? {
            let message = rawError?.trimmingCharacters(in: .whitespacesAndNewlines)
            return message?.isEmpty == true ? nil : message
        }
    }

    init(_ data: [String: Any], expectedTeams: Set<String>, undoID: String? = nil) throws {
        let invalid = SharedBridgeError(message: "Send status unknown. Check team history before trying again.")
        if data["state"] as? String == "complete" {
            guard let rows = data["results"] as? [[String: Any]] else { throw invalid }
            let results = try JSONDecoder().decode([Result].self, from: JSONSerialization.data(withJSONObject: rows))
            guard !results.isEmpty, results.count == expectedTeams.count,
                  Set(results.map(\.team_id)) == expectedTeams else { throw invalid }
            self = .complete(results)
            return
        }
        if data["state"] as? String == "cancelled" {
            if let id = data["undo_id"] as? String, !id.isEmpty, let undoID, id != undoID { throw invalid }
            self = .cancelled
            return
        }
        guard let id = data["undo_id"] as? String, !id.isEmpty, undoID == nil || id == undoID else { throw invalid }
        switch data["state"] as? String {
        case "pending": self = .pending(id)
        case "submitting": self = .submitting(id)
        default: throw invalid
        }
    }
}

@MainActor
final class MultiTeamDelivery: ObservableObject {
    @Published private(set) var undoAvailable = false
    @Published private(set) var progress = ""
    private var cancelRequested = false
    private var sending = false
    private var pollSleep: Task<Void, Error>?
    private let request: ShareRequest

    init(request: @escaping ShareRequest = MobileWorkspace.request) {
        self.request = request
    }

    func undo() {
        guard sending else { return }
        guard !cancelRequested else { return }
        cancelRequested = true
        guard undoAvailable else { return }
        pollSleep?.cancel()
        undoAvailable = false
        progress = "Requesting cancellation…"
    }

    func review(_ ids: [String]) async throws -> [String: String] {
        let data = try await request("dispatch.clips", ["ids": ids])
        var versions = [String: String]()
        for row in data["clips"] as? [[String: Any]] ?? [] {
            guard let id = row["id"] as? String, let version = row["review_version"] as? String,
                  !version.isEmpty, row["is_otp"] as? Bool == false else { continue }
            guard row["blob_cached"] as? Bool == true, row["availability"] as? String == "local_cached" else {
                throw SharedBridgeError(message: "Download the attachment to this device, then refresh teams.")
            }
            versions[id] = version
        }
        guard !ids.isEmpty, Set(ids) == Set(versions.keys) else {
            throw SharedBridgeError(message: "A clip is protected or unavailable. Review your selection.")
        }
        return versions
    }

    func send(_ draft: MultiTeamShareState, ids: [String], versions: [String: String],
              engineDeadline: ContinuousClock.Instant? = nil) async throws -> String {
        guard !sending else { throw SharedBridgeError(message: "A team send is already in progress.") }
        sending = true
        cancelRequested = false
        progress = "Checking recipients…"
        defer { sending = false; undoAvailable = false; progress = "" }
        func requireSendBudget() throws {
            try Task.checkCancellation()
            if let engineDeadline, ContinuousClock.now + .seconds(draft.undoSeconds) + .milliseconds(200) >= engineDeadline {
                throw SharedBridgeError(message: "Not enough time to send. Open UniSync to share the saved clips.")
            }
        }
        try requireSendBudget()
        let teams = try await ShareTeam.load(using: request)
        guard !cancelRequested, !Task.isCancelled else { return "Team send cancelled." }
        try requireSendBudget()
        let args = try draft.dispatchArguments(teams: teams, ids: ids, versions: versions)
        let result = try await request("dispatch.sendMultiTeam", args)
        var submission = try MultiTeamSubmission(result, expectedTeams: draft.selectedTeamIDs)
        let undoDeadline = ContinuousClock.now + .seconds(draft.undoSeconds)
        let deadline = engineDeadline ?? undoDeadline + .seconds(30)
        let interval: Duration = engineDeadline == nil ? .milliseconds(300) : .milliseconds(80)
        var attemptedUndo = false
        while true {
            switch submission {
            case .cancelled:
                return "Team send cancelled."
            case .complete(let results):
                return results.map { row in
                    let name = teams.first { $0.id == row.team_id }?.name ?? "Team"
                    return row.submitted && row.error == nil
                        ? "\(name) · Submitted"
                        : "\(name) · \(row.error ?? "Not submitted")"
                }.joined(separator: "\n")
            case .pending(let id), .submitting(let id):
                let pending = submission == .pending(id)
                undoAvailable = pending && !attemptedUndo && !cancelRequested
                let remaining = max(0, ContinuousClock.now.duration(to: undoDeadline).components.seconds + 1)
                progress = undoAvailable && remaining > 0 ? "Sending in \(remaining)s…" : "Checking send status…"
                do {
                    if !(pending && cancelRequested && !attemptedUndo) {
                        let wake = min(deadline, .now + interval)
                        let sleep = Task { try await Task.sleep(until: wake, clock: .continuous) }
                        pollSleep = sleep
                        defer { pollSleep = nil }
                        try await withTaskCancellationHandler {
                            try await sleep.value
                        } onCancel: {
                            sleep.cancel()
                        }
                    }
                    try Task.checkCancellation()
                    if ContinuousClock.now >= deadline || (pending && cancelRequested && !attemptedUndo) {
                        throw CancellationError()
                    }
                    let reply = try await request("dispatch.multiTeamResult", ["undo_id": id])
                    submission = try MultiTeamSubmission(reply, expectedTeams: draft.selectedTeamIDs, undoID: id)
                } catch {
                    // Backgrounding can also coincide with a failed status read.
                    guard error is CancellationError || Task.isCancelled || cancelRequested else {
                        // One failed read says nothing about the send. Keep Undo and ask again; the
                        // deadline above ends the wait.
                        continue
                    }
                    guard pending, !attemptedUndo else {
                        throw SharedBridgeError(message: "Send status unknown. Check team history before trying again.")
                    }
                    attemptedUndo = true
                    undoAvailable = false
                    // MobileWorkspace rejects cancelled callers. Await an independent cleanup
                    // task before the extension stops the engine and releases instance.lock.
                    submission = try await Task { @MainActor [request] in
                        let reply = try await request("dispatch.undoMultiTeam", ["undo_id": id])
                        return try MultiTeamSubmission(reply, expectedTeams: draft.selectedTeamIDs, undoID: id)
                    }.value
                }
            }
        }
    }
}
