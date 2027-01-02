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

    func testAPastedInviteIsSentInTheFormTheEngineAccepts() {
        XCTAssertEqual(TeamInviteLink.joinArguments(for: " UniSync://TEAM/v1/AbC-1\n", room: nil),
                       ["credential": "unisync://team/v1/AbC-1"])
        // A link already names its team, so a team picked for a code is not sent with it.
        XCTAssertEqual(TeamInviteLink.joinArguments(for: "unisync://team/v1/AbC", room: "r1"),
                       ["credential": "unisync://team/v1/AbC"])
        XCTAssertEqual(TeamInviteLink.joinArguments(for: " 123456 ", room: "r1"), ["credential": "123456", "id": "r1"])
        XCTAssertNil(TeamInviteLink.joinArguments(for: "123456", room: nil))
    }

    func testAPairingRequestWaitsBehindATeamInviteAndWhileContentIsHidden() {
        func request(_ id: String) -> NativeNearbyPairing {
            .init(request_id: id, device_name: "Mac", platform: "macOS", verification_code: "", incoming: true, approved: nil)
        }
        var hold = NearbyPairingHold()
        XCTAssertEqual(hold.shown(request("a"), contentHidden: false), request("a"))
        XCTAssertNil(hold.shown(request("a"), contentHidden: true))
        hold.teamInviteOpened(over: request("a"))
        XCTAssertNil(hold.shown(request("a"), contentHidden: false))
        XCTAssertEqual(hold.shown(request("b"), contentHidden: false), request("b"), "A newer request is still asked")
        let leaving = hold
        hold.teamInviteOpened(over: request("a"))
        XCTAssertFalse(hold.release(leaving), "A newer invite is open, and it still holds the request")
        XCTAssertNil(hold.shown(request("a"), contentHidden: false))
        XCTAssertTrue(hold.release(hold))
        XCTAssertEqual(hold.shown(request("a"), contentHidden: false), request("a"), "The request was not answered")
    }

    func testAnEndedPairingRequestIsNotAskedAgain() throws {
        func request(_ extra: String) throws -> NativeNearbyPairing {
            try JSONDecoder().decode(NativeNearbyPairing.self, from: Data("""
            {"request_id":"a","device_name":"Mac","platform":"macOS","verification_code":"123456","incoming":true\(extra)}
            """.utf8))
        }
        let now = Date(timeIntervalSince1970: 1_000)
        let hold = NearbyPairingHold()
        XCTAssertNotNil(hold.shown(try request(#","expires_at_ms":1000001"#), contentHidden: false, now: now))
        XCTAssertNil(hold.shown(try request(#","expires_at_ms":1000000"#), contentHidden: false, now: now))
        XCTAssertNil(hold.shown(try request(#","approved":true"#), contentHidden: false, now: now))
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
}
