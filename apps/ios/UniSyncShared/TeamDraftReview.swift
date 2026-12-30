/// The team, account and clip versions an unsent Team draft was built against.
struct TeamDraftBasis {
    let teamID: String?
    /// Device ids by member. Nil when the selected team is not in the list.
    let roster: [String: Set<String>]?
    let userID: String?
    let deviceID: String?
    let versions: [String: String]
}

/// Why a draft can't survive a fresh read. `none` keeps it.
enum TeamDraftChange: Equatable {
    case none, teamGone, identityChanged, rosterChanged, clipUnavailable, clipChanged

    static func between(
        _ old: TeamDraftBasis,
        _ new: TeamDraftBasis,
        draft: Set<String>,
        available: Set<String>
    ) -> TeamDraftChange {
        if new.teamID != nil && new.roster == nil { return .teamGone }
        if old.userID != new.userID || old.deviceID != new.deviceID { return .identityChanged }
        if old.roster != new.roster { return .rosterChanged }
        if !draft.isSubset(of: available) { return .clipUnavailable }
        if draft.contains(where: { old.versions[$0] != new.versions[$0] }) { return .clipChanged }
        return .none
    }

    var notice: String? {
        switch self {
        case .none: nil
        case .teamGone: "This team is no longer available. Draft cleared. Choose a team to continue."
        case .identityChanged, .rosterChanged: "Team devices changed. Draft cleared. Review recipients before sending."
        case .clipUnavailable: "A clip is no longer available. Draft cleared. Review your selection."
        case .clipChanged: "A selected clip changed. Review the updated clips and select them again."
        }
    }

    /// Sent receipts belong to the team and account, so a roster or clip change keeps them.
    var clearsResults: Bool { self == .teamGone || self == .identityChanged }
}

enum TeamDraftApproval {
    /// "Send anyway" covers only the findings the person saw. A clip that was not
    /// checked this time keeps its approval, because it can't be sent unchecked.
    static func stillValid<Finding: Equatable>(
        _ approved: Set<String>,
        seen: [String: Finding],
        current: [String: Finding]
    ) -> Set<String> {
        approved.filter { id in
            guard let now = current[id] else { return true }
            return seen[id] == now
        }
    }
}
