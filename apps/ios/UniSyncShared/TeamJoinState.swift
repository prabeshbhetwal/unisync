import Foundation

/// Only the outgoing request UUID needs to survive suspension or a relaunch.
/// The code, peer details and invitation stay in the foreground view.
struct TeamJoinState {
    static let hostChooses = String(repeating: "0", count: 32)

    struct Request: Decodable, Identifiable {
        struct Tile: Decodable {
            let background, glyph, description: String
            let lightInk: Bool
        }
        let id, teamId, peerDeviceId, name, device, platform, code: String
        let incoming: Bool
        let tiles: [Tile]

        var hostChooses: Bool { teamId == TeamJoinState.hostChooses }

        func matches(deviceID: String?, roomID: String?) -> Bool {
            guard !incoming, UUID(uuidString: id) != nil else { return false }
            if let deviceID {
                return roomID == nil && hostChooses && peerDeviceId == deviceID
            }
            return !hostChooses && teamId == roomID
        }
    }

    struct Completion: Decodable {
        let requestId, teamId: String
    }

    enum Outcome: Equatable {
        case joined(String)
        case unconfirmed
    }

    private(set) var requestID: String?
    private(set) var cancelling = false
    private var missingSince: Date?
    private var unconfirmedID: String?
    private var dismissedID: String?

    init(requestID: String? = nil) {
        self.requestID = requestID
    }

    mutating func track(_ id: String) {
        if unconfirmedID == id { unconfirmedID = nil }
        requestID = id
        missingSince = nil
        cancelling = false
    }

    mutating func cancel(_ id: String, accepted: Bool) {
        guard requestID == id else { return }
        if accepted {
            dismissedID = id
            requestID = nil
            missingSince = nil
        }
        // A late cancellation can race installation. Keep the UUID until state settles.
        cancelling = !accepted
    }

    mutating func reconcile(
        requests: inout [Request], completion: Completion?, activeTeams: [String], now: Date = Date()
    ) -> Outcome? {
        requests.removeAll { $0.id == dismissedID }
        if let live = requests.first(where: { !$0.incoming }), live.id != requestID {
            if let requestID { unconfirmedID = requestID }
            track(live.id)
        }
        if let completion, completion.teamId != Self.hostChooses,
           activeTeams.contains(completion.teamId),
           completion.requestId == requestID || completion.requestId == unconfirmedID {
            dismissedID = completion.requestId
            requests.removeAll { $0.id == completion.requestId }
            if requestID == completion.requestId {
                requestID = nil
                missingSince = nil
                cancelling = false
            }
            unconfirmedID = nil
            return .joined(completion.teamId)
        }
        guard let requestID else { return nil }
        if requests.contains(where: { !$0.incoming && $0.id == requestID }) {
            missingSince = nil
            return nil
        }
        // Native may have consumed the prompt while it commits membership.
        // Allow several state reads, then unblock Join without claiming a refusal.
        guard let missingSince else {
            self.missingSince = now
            return nil
        }
        guard now.timeIntervalSince(missingSince) >= 5 else { return nil }
        unconfirmedID = requestID
        self.requestID = nil
        cancelling = false
        return .unconfirmed
    }
}

/// A team invite as a link: what the invite QR holds and what Share sends.
enum TeamInviteLink {
    static let prefix = "unisync://team/v1/"
    static let maxBytes = 8192

    /// The invite to put in the Join form, or nil when the text is not a team invite.
    /// The system may change the case of the scheme and host, so those are matched loosely.
    /// The rest is one base64url value. A query, fragment or extra path means the link was altered.
    static func credential(from text: String) -> String? {
        let link = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard link.lowercased().hasPrefix(prefix), link.utf8.count <= maxBytes else { return nil }
        let token = link.dropFirst(prefix.count)
        let allowed = token.utf8.allSatisfy { byte in
            switch byte {
            case UInt8(ascii: "A")...UInt8(ascii: "Z"), UInt8(ascii: "a")...UInt8(ascii: "z"),
                 UInt8(ascii: "0")...UInt8(ascii: "9"), UInt8(ascii: "-"), UInt8(ascii: "_"): true
            default: false
            }
        }
        return token.isEmpty || !allowed ? nil : prefix + token
    }
}

/// What a unisync:// link opened from another app asks for.
enum IncomingLink: Equatable {
    case pairing
    case team(String)
    /// Opens no screen. Devices would show who is nearby, even while content is hidden.
    case unreadable

    init(_ url: URL) {
        if let invite = TeamInviteLink.credential(from: url.absoluteString) {
            self = .team(invite)
        } else {
            self = url.host?.lowercased() == "pair" ? .pairing : .unreadable
        }
    }
}

/// A member's role as the engine reports it, and the word the app shows for it.
enum TeamRole: String {
    case owner = "Host", coOwner = "Co-host", member = "Member"

    var title: String {
        switch self {
        case .owner: "Owner"
        case .coOwner: "Co-owner"
        case .member: "Member"
        }
    }

    /// A role this version does not know is shown as it arrived.
    static func title(for reported: String) -> String { TeamRole(rawValue: reported)?.title ?? reported }
}

/// A nearby device carried from a declined pairing request into the Join form.
struct TeamNearbyHandoff: Equatable {
    let name: String
    let platform: String

    /// Pairing and Team number devices differently, so the name decides. The platform only
    /// separates two devices that share a name.
    func pick<Device>(from devices: [Device], name: (Device) -> String, platform: (Device) -> String) -> Device? {
        func same(_ a: String, _ b: String) -> Bool {
            a.trimmingCharacters(in: .whitespacesAndNewlines)
                .caseInsensitiveCompare(b.trimmingCharacters(in: .whitespacesAndNewlines)) == .orderedSame
        }
        let named = devices.filter { same(name($0), self.name) }
        if named.count <= 1 { return named.first }
        let exact = named.filter { same(platform($0), self.platform) }
        return exact.count == 1 ? exact.first : nil
    }
}

enum TeamJoinForm {
    /// Why Join cannot be tapped, in words for the form. Nil when it can.
    static func blocker(input: String, isLink: Bool, teamsFound: Int, teamChosen: Bool, waiting: Bool) -> String? {
        if waiting { return "You already have a request waiting. Cancel it to join another way." }
        if isLink { return nil }
        if input.count < 6 { return "Enter all 6 digits of the code." }
        if teamsFound == 0 {
            return "No team found on this network yet. Join the same network as the team, or scan its QR code."
        }
        return teamChosen ? nil : "Choose the team this code is for."
    }

    /// What the code field keeps from typed or pasted text: a whole invite link, or up to six digits.
    static func credential(from raw: String) -> String {
        if let invite = TeamInviteLink.credential(from: raw) { return invite }
        // The digits inside a damaged link are not a code.
        if raw.contains("://") { return "" }
        return String(raw.filter { $0.isASCII && $0.isNumber }.prefix(6))
    }
}
