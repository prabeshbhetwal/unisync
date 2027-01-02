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

/// What a draft keeps, and who it starts with, when a team is chosen for it.
enum TeamDraftStart {
    /// The draft was written while there was no team. Its clips and note stay, and nobody is picked yet.
    case firstTeam
    /// Nothing written for one team may reach another.
    case switched

    static func choosing(after previousTeamID: String?) -> Self { previousTeamID == nil ? .firstTeam : .switched }

    var keepsClipsAndNote: Bool { self == .firstTeam }

    /// The devices of one person that are ticked. A choice already made wins, minus devices that left.
    func devices(chosen: Set<String>?, valid: Set<String>, suggested: Set<String>) -> Set<String> {
        if let chosen { return chosen.intersection(valid) }
        return self == .firstTeam ? [] : suggested
    }

    /// What the person had reviewed before a refresh. A team they just created has nobody else in it, so the
    /// first teammates to join change no recipient they picked. They arrive unticked and the draft stays.
    func reviewed(_ old: TeamDraftBasis, now: TeamDraftBasis) -> TeamDraftBasis {
        guard self == .firstTeam, old.teamID == now.teamID, let roster = old.roster,
              roster.keys.allSatisfy({ $0 == old.userID }) else { return old }
        return TeamDraftBasis(teamID: old.teamID, roster: now.roster, userID: old.userID,
                              deviceID: old.deviceID, versions: old.versions)
    }

    func notice(hasClips: Bool) -> String {
        switch self {
        case .firstTeam where hasClips: "Your clips are still here. Choose who gets them."
        case .firstTeam: "Choose clips and who gets them."
        case .switched: "Team changed. Previous selections, notes and overrides were cleared."
        }
    }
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
