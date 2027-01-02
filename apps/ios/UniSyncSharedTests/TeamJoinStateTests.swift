import XCTest

final class TeamJoinStateTests: XCTestCase {
    private let request = UUID().uuidString
    private let circle = String(repeating: "a", count: 32)
    private let peer = String(repeating: "b", count: 32)

    private func prompt(room: String? = nil, incoming: Bool = false) -> TeamJoinState.Request {
        .init(id: request, teamId: room ?? TeamJoinState.hostChooses, peerDeviceId: peer,
              name: "Guest", device: "Laptop", platform: "macOS", code: "123456",
              incoming: incoming, tiles: [])
    }

    func testDeviceAndRoomPromptsAreBoundToTheSelectedTarget() {
        XCTAssertTrue(prompt().matches(deviceID: peer, roomID: nil))
        XCTAssertFalse(prompt().matches(deviceID: "other", roomID: nil))
        XCTAssertFalse(prompt().matches(deviceID: peer, roomID: circle))
        XCTAssertFalse(prompt(incoming: true).matches(deviceID: peer, roomID: nil))
        XCTAssertTrue(prompt(room: circle).matches(deviceID: nil, roomID: circle))
        XCTAssertFalse(prompt(room: circle).matches(deviceID: peer, roomID: nil))
    }

    func testRestoredRequestRequiresExactReceiptAndActiveMembership() {
        var state = TeamJoinState(requestID: request)
        var requests: [TeamJoinState.Request] = []
        let receipt = TeamJoinState.Completion(requestId: request, teamId: circle)
        XCTAssertNil(state.reconcile(requests: &requests,
            completion: .init(requestId: "previous", teamId: circle), activeTeams: [circle]))
        XCTAssertNil(state.reconcile(requests: &requests,
            completion: .init(requestId: request, teamId: TeamJoinState.hostChooses),
            activeTeams: [TeamJoinState.hostChooses]))
        XCTAssertNil(state.reconcile(requests: &requests, completion: receipt, activeTeams: []))
        XCTAssertEqual(state.reconcile(requests: &requests, completion: receipt,
                                       activeTeams: [circle]), .joined(circle))
        XCTAssertNil(state.requestID)
        XCTAssertNil(state.reconcile(requests: &requests, completion: receipt, activeTeams: [circle]))
    }

    func testAcceptedCancellationSuppressesStalePromptWithoutHidingIncomingRequests() {
        let other = TeamJoinState.Request(id: UUID().uuidString, teamId: circle, peerDeviceId: peer,
            name: "Guest", device: "Phone", platform: "iOS", code: "123456", incoming: true, tiles: [])
        for pending in [prompt(), prompt(room: circle)] {
            var state = TeamJoinState(requestID: request)
            var requests = [pending, other]
            state.cancel(request, accepted: true)
            XCTAssertNil(state.reconcile(requests: &requests, completion: nil, activeTeams: [circle]))
            XCTAssertNil(state.requestID)
            XCTAssertEqual(requests.map(\.id), [other.id])
        }
    }

    func testLateCancellationWaitsForInstallationForBothDeviceAndRoom() {
        for pending in [prompt(), prompt(room: circle)] {
            var state = TeamJoinState()
            var requests = [pending]
            XCTAssertNil(state.reconcile(requests: &requests, completion: nil, activeTeams: []))
            state.cancel(request, accepted: false)
            requests = []
            XCTAssertNil(state.reconcile(requests: &requests, completion: nil, activeTeams: [circle]))
            XCTAssertTrue(state.cancelling)
            XCTAssertEqual(state.requestID, request)
            requests = [pending]
            XCTAssertEqual(state.reconcile(requests: &requests,
                completion: .init(requestId: request, teamId: circle), activeTeams: [circle]), .joined(circle))
            XCTAssertTrue(requests.isEmpty)
            XCTAssertNil(state.requestID)
            XCTAssertFalse(state.cancelling)
        }
    }

    func testInterruptedRequestUnblocksJoinAndCanStillReceiveLateConfirmation() {
        let now = Date()
        var state = TeamJoinState(requestID: request)
        var requests: [TeamJoinState.Request] = []
        XCTAssertNil(state.reconcile(requests: &requests, completion: nil, activeTeams: [], now: now))
        XCTAssertEqual(state.reconcile(requests: &requests, completion: nil,
            activeTeams: [circle], now: now.addingTimeInterval(6)), .unconfirmed)
        XCTAssertNil(state.requestID)
        XCTAssertNil(state.reconcile(requests: &requests, completion: nil, activeTeams: [circle]))
        XCTAssertEqual(state.reconcile(requests: &requests,
            completion: .init(requestId: request, teamId: circle), activeTeams: [circle]), .joined(circle))
    }

    func testOnlyTeamInviteLinksReachTheJoinForm() {
        let token = "AbC-123_x"
        XCTAssertEqual(TeamInviteLink.credential(from: " unisync://team/v1/\(token)\n"), "unisync://team/v1/\(token)")
        // iOS may hand back the scheme and host in another case. The token keeps its case.
        XCTAssertEqual(TeamInviteLink.credential(from: "UniSync://Team/v1/\(token)"), "unisync://team/v1/\(token)")
        XCTAssertNil(TeamInviteLink.credential(from: "unisync://pair/v1/\(token)"))
        XCTAssertNil(TeamInviteLink.credential(from: "unisync://team/v1/"))
        XCTAssertNil(TeamInviteLink.credential(from: "123456"))
        XCTAssertNil(TeamInviteLink.credential(from: "unisync://team/v1/" + String(repeating: "a", count: TeamInviteLink.maxBytes)))
        for altered in ["?from=mail", "#top", "/more", "%20", "é"] {
            XCTAssertNil(TeamInviteLink.credential(from: "unisync://team/v1/\(token)\(altered)"), altered)
        }
    }

    func testUnreadableLinksNeverOpenAScreen() throws {
        func route(_ link: String) throws -> IncomingLink { IncomingLink(try XCTUnwrap(URL(string: link))) }
        XCTAssertEqual(try route("unisync://team/v1/AbC"), .team("unisync://team/v1/AbC"))
        XCTAssertEqual(try route("UNISYNC://PAIR/v1/AbC"), .pairing)
        for link in ["unisync://team/v1/", "unisync://team/v1/AbC?from=mail", "unisync://team/v2/AbC",
                     "unisync://elsewhere/v1/AbC", "unisync://teams/v1/AbC", "unisync:team/v1/AbC"] {
            XCTAssertEqual(try route(link), .unreadable, link)
        }
    }

    func testRoleWordsComeFromTheReportedRoleNotTheOtherWayRound() {
        XCTAssertEqual(TeamRole(rawValue: "Host"), .owner)
        XCTAssertEqual(TeamRole.title(for: "Host"), "Owner")
        XCTAssertEqual(TeamRole.title(for: "Co-host"), "Co-owner")
        XCTAssertEqual(TeamRole.title(for: "Member"), "Member")
        XCTAssertNil(TeamRole(rawValue: "Owner"))
        XCTAssertEqual(TeamRole.title(for: "Auditor"), "Auditor")
    }

    func testPairingHandoffFindsTheSameNearbyDevice() {
        typealias Device = (name: String, platform: String)
        let handoff = TeamNearbyHandoff(name: "Maya’s Mac", platform: "macOS")
        func pick(_ devices: [Device]) -> Device? { handoff.pick(from: devices, name: { $0.name }, platform: { $0.platform }) }
        XCTAssertEqual(pick([("Pixel", "Android"), (" maya’s mac ", "macOS")])?.name, " maya’s mac ")
        XCTAssertNil(pick([("Pixel", "Android")]))
        // Two devices with one name: only the platform can tell them apart.
        XCTAssertEqual(pick([("Maya’s Mac", "Windows"), ("Maya’s Mac", "macOS")])?.platform, "macOS")
        XCTAssertNil(pick([("Maya’s Mac", "macOS"), ("Maya’s Mac", "macOS")]))
    }

    func testJoinAlwaysHasAReasonWhenItCannotBeTapped() {
        func blocker(_ input: String, link: Bool = false, found: Int = 1, chosen: Bool = true, waiting: Bool = false) -> String? {
            TeamJoinForm.blocker(input: input, isLink: link, teamsFound: found, teamChosen: chosen, waiting: waiting)
        }
        XCTAssertNil(blocker("123456"))
        XCTAssertNil(blocker("unisync://team/v1/x", link: true, found: 0, chosen: false))
        XCTAssertEqual(blocker(""), "Enter all 6 digits of the code.")
        XCTAssertEqual(blocker("12345"), "Enter all 6 digits of the code.")
        XCTAssertNotNil(blocker("123456", found: 0, chosen: false))
        XCTAssertEqual(blocker("123456", found: 2, chosen: false), "Choose the team this code is for.")
        XCTAssertNotNil(blocker("unisync://team/v1/x", link: true, waiting: true))
    }

    func testCodeFieldKeepsSixDigitsOrAWholeInviteLink() {
        XCTAssertEqual(TeamJoinForm.credential(from: "12 34-567"), "123456")
        XCTAssertEqual(TeamJoinForm.credential(from: "abc"), "")
        XCTAssertEqual(TeamJoinForm.credential(from: "unisync://team/v1/Ab1"), "unisync://team/v1/Ab1")
        // The digits inside a damaged link are not a code.
        XCTAssertEqual(TeamJoinForm.credential(from: "unisync://team/v1/Ab123456?from=mail"), "")
    }
}
