import Foundation
import Combine

typealias ShareRequest = @MainActor (String, [String: Any]) async throws -> [String: Any]

struct ShareTeam: Identifiable, Equatable, Decodable {
    struct Member: Identifiable, Equatable, Decodable {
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
    var undoSeconds = 5
    var devices: Set<String> = []
    var expanded: Set<String> = []
    private(set) var selected: [String: Set<String>] = [:]
    private(set) var wholeTeams: Set<String> = []

    var tags: [String] {
        tagText.split(separator: ",").map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }
    }
    var recipientCount: Int { selected.values.reduce(0) { $0 + $1.count } }
    var selectedTeamIDs: Set<String> { Set(selected.keys) }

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
        let body = clipboardDescription.trimmingCharacters(in: .whitespacesAndNewlines)
        return ["item_id": id.uuidString, "ticket": ticket.uuidString, "description": body.isEmpty ? NSNull() : body as Any]
    }

    @MainActor func saveDescription(id: UUID, ticket: UUID) async throws {
        let response = try await MobileWorkspace.request("share.setMetadata", metadataArguments(id: id, ticket: ticket))
        guard response["updated"] as? Bool == true else {
            throw SharedBridgeError(message: "The description wasn’t updated.")
        }
    }

    func dispatchArguments(teams: [ShareTeam], ids: [String], versions: [String: String]) throws -> [String: Any] {
        guard destination == .teams, recipientCount > 0, !ids.isEmpty,
              Set(ids).count == ids.count, Set(ids) == Set(versions.keys),
              versions.values.allSatisfy({ !$0.isEmpty }), [5, 10, 15].contains(undoSeconds) else {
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
        return args
    }
}

enum MultiTeamSubmission: Equatable {
    case pending(String), submitting(String), cancelled, complete([Result])
    struct Result: Equatable, Decodable {
        let team_id: String
        let submitted: Bool
        let error: String?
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
        guard let id = data["undo_id"] as? String, !id.isEmpty, undoID == nil || id == undoID else { throw invalid }
        switch data["state"] as? String {
        case "pending": self = .pending(id)
        case "submitting": self = .submitting(id)
        case "cancelled": self = .cancelled
        default: throw invalid
        }
    }
}

@MainActor
final class MultiTeamDelivery: ObservableObject {
    @Published private(set) var undoAvailable = false
    @Published private(set) var progress = ""
    private var undoRequested = false
    private let request: ShareRequest

    init(request: @escaping ShareRequest = MobileWorkspace.request) {
        self.request = request
    }

    func undo() {
        guard undoAvailable else { return }
        undoRequested = true
        undoAvailable = false
        progress = "Requesting cancellation…"
    }

    func review(_ ids: [String]) async throws -> [String: String] {
        let data = try await request("dispatch.clips", ["ids": ids])
        var versions = [String: String]()
        for row in data["clips"] as? [[String: Any]] ?? [] {
            guard let id = row["id"] as? String, let version = row["review_version"] as? String,
                  !version.isEmpty, row["is_otp"] as? Bool == false else { continue }
            versions[id] = version
        }
        guard !ids.isEmpty, Set(ids) == Set(versions.keys) else {
            throw SharedBridgeError(message: "A clip is protected or unavailable. Review your selection.")
        }
        return versions
    }

    func send(_ draft: MultiTeamShareState, ids: [String], versions: [String: String]) async throws -> String {
        undoRequested = false
        progress = "Checking recipients…"
        defer { undoAvailable = false; progress = "" }
        let teams = try await ShareTeam.load(using: request)
        let args = try draft.dispatchArguments(teams: teams, ids: ids, versions: versions)
        let result = try await request("dispatch.sendMultiTeam", args)
        var submission = try MultiTeamSubmission(result, expectedTeams: draft.selectedTeamIDs)
        let undoDeadline = ContinuousClock.now + .seconds(draft.undoSeconds)
        let deadline = undoDeadline + .seconds(30)
        var attemptedUndo = false
        while ContinuousClock.now < deadline {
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
                undoAvailable = pending && !attemptedUndo && !undoRequested
                let remaining = max(0, ContinuousClock.now.duration(to: undoDeadline).components.seconds + 1)
                progress = undoAvailable && remaining > 0 ? "Sending in \(remaining)s…" : "Checking send status…"
                if !undoRequested { try await Task.sleep(for: .milliseconds(300)) }
                let cancel = undoRequested && pending && !attemptedUndo
                undoRequested = false
                attemptedUndo = attemptedUndo || cancel
                let reply = try await request(
                    cancel ? "dispatch.undoMultiTeam" : "dispatch.multiTeamResult", ["undo_id": id])
                submission = try MultiTeamSubmission(reply, expectedTeams: draft.selectedTeamIDs, undoID: id)
            }
        }
        throw SharedBridgeError(message: "Send status unknown. Check team history before trying again.")
    }
}
