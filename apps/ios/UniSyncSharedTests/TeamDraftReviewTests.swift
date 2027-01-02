import XCTest

final class TeamDraftReviewTests: XCTestCase {
    private func basis(
        team: String? = "T",
        roster: [String: Set<String>]? = ["me": ["d0"], "sam": ["d2"]],
        user: String? = "me",
        device: String? = "d0",
        versions: [String: String] = ["A": "1", "B": "1"]
    ) -> TeamDraftBasis {
        TeamDraftBasis(teamID: team, roster: roster, userID: user, deviceID: device, versions: versions)
    }

    private func change(_ new: TeamDraftBasis, draft: Set<String> = ["A"], available: Set<String> = ["A", "B"]) -> TeamDraftChange {
        .between(basis(), new, draft: draft, available: available)
    }

    func testUnchangedReadKeepsTheDraft() {
        XCTAssertEqual(change(basis()), .none)
        XCTAssertNil(TeamDraftChange.none.notice)
        XCTAssertFalse(TeamDraftChange.none.clearsResults)
    }

    func testClipsOutsideTheDraftDoNotClearIt() {
        XCTAssertEqual(change(basis(versions: ["A": "1", "B": "2", "C": "1"]), available: ["A", "C"]), .none)
    }

    func testMembershipChangesClearTheDraft() {
        XCTAssertEqual(change(basis(roster: ["me": ["d0"]])), .rosterChanged)
        XCTAssertEqual(change(basis(roster: ["me": ["d0"], "sam": ["d2", "d3"]])), .rosterChanged)
        XCTAssertEqual(change(basis(roster: nil)), .teamGone)
        XCTAssertEqual(change(basis(user: "other")), .identityChanged)
        XCTAssertEqual(change(basis(device: "d9")), .identityChanged)
    }

    func testStaleClipsClearTheDraft() {
        XCTAssertEqual(change(basis(), available: ["B"]), .clipUnavailable)
        XCTAssertEqual(change(basis(versions: ["A": "2", "B": "1"])), .clipChanged)
        XCTAssertEqual(change(basis(versions: ["B": "1"])), .clipChanged)
    }

    func testOnlyALostTeamOrAccountHidesSentReceipts() {
        XCTAssertTrue(TeamDraftChange.teamGone.clearsResults)
        XCTAssertTrue(TeamDraftChange.identityChanged.clearsResults)
        for change in [TeamDraftChange.rosterChanged, .clipUnavailable, .clipChanged] {
            XCTAssertFalse(change.clearsResults)
            XCTAssertNotNil(change.notice)
        }
    }

    func testNoSelectedTeamIsNotALostTeam() {
        let none = basis(team: nil, roster: nil)
        XCTAssertEqual(TeamDraftChange.between(none, none, draft: [], available: []), .none)
    }

    func testApprovalCoversOnlyTheFindingsThatWereSeen() {
        let kept = TeamDraftApproval.stillValid(
            ["same", "changed", "unseen", "unchecked"],
            seen: ["same": ["key"], "changed": ["key"], "unchecked": ["key"]],
            current: ["same": ["key"], "changed": ["key", "card"], "unseen": ["key"]]
        )
        XCTAssertEqual(kept, ["same", "unchecked"])
    }

    func testFirstTeamKeepsTheDraftAndPicksNobody() {
        let start = TeamDraftStart.choosing(after: nil)
        XCTAssertTrue(start.keepsClipsAndNote)
        XCTAssertEqual(start.devices(chosen: nil, valid: ["d2", "d3"], suggested: ["d2"]), [])
        // A later refresh keeps what the person ticked and still adds nobody.
        XCTAssertEqual(start.devices(chosen: ["d2", "gone"], valid: ["d2", "d3"], suggested: ["d3"]), ["d2"])
        XCTAssertEqual(start.devices(chosen: [], valid: ["d2"], suggested: ["d2"]), [])
    }

    func testSwitchingTeamsClearsTheDraft() {
        let start = TeamDraftStart.choosing(after: "T")
        XCTAssertFalse(start.keepsClipsAndNote)
        XCTAssertEqual(start.devices(chosen: nil, valid: ["d2", "d3"], suggested: ["d2"]), ["d2"])
    }

    func testFirstTeammateToJoinANewTeamKeepsTheDraft() {
        let alone = basis(roster: ["me": ["d0"]])
        func change(_ start: TeamDraftStart, _ old: TeamDraftBasis, _ now: TeamDraftBasis) -> TeamDraftChange {
            .between(start.reviewed(old, now: now), now, draft: ["A"], available: ["A", "B"])
        }
        XCTAssertEqual(change(.firstTeam, alone, basis()), .none)
        XCTAssertEqual(change(.switched, alone, basis()), .rosterChanged)
        // Once there is somebody to review, a roster change clears the draft as before.
        XCTAssertEqual(change(.firstTeam, basis(), basis(roster: ["me": ["d0"], "sam": ["d2"], "kim": ["d3"]])), .rosterChanged)
        // The other checks still run.
        XCTAssertEqual(change(.firstTeam, alone, basis(versions: ["A": "2", "B": "1"])), .clipChanged)
        XCTAssertEqual(change(.firstTeam, alone, basis(user: "other")), .identityChanged)
        XCTAssertEqual(change(.firstTeam, alone, basis(roster: nil)), .teamGone)
    }
}
