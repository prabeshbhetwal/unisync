import XCTest

final class PairingInvitationTests: XCTestCase {
    /// Built from placeholder values: the name "Studio Mac", device 11…11, and an all-zero secret.
    private let link = "unisync://pair/v1/p3Bwcm90b2NvbF92ZXJzaW9uAWlkZXZpY2VfaWSQEREREREREREREREREREREWtkZXZpY2VfbmFtZWpTdHVkaW8gTWFjbGlyb2hfbm9kZV9pZPZpZW5kcG9pbnRzgaNiaXBpMTI3LjAuMC4xZHBvcnQJbmludGVyZmFjZV9uYW1lY2xvMGtwYWtlX3NlY3JldJAAAAAAAAAAAAAAAAAAAAAAbWV4cGlyZXNfYXRfbXMbAAADuyzD2AA"
    private let host = String(repeating: "11", count: 16)

    private func circle(_ id: String? = "circle", _ members: [(String, String)] = []) -> PairingCircle {
        PairingCircle(id: id, members: members.map { .init(id: $0.0, name: $0.1) })
    }

    func testAnApprovedRequestKeepsWaitingInEitherDirection() throws {
        func request(code: String, incoming: Bool, approved: Bool?) throws -> NativeNearbyPairing {
            let json = #"{"request_id":"r","device_name":"Studio Mac","platform":"macOS","verification_code":"\#(code)","incoming":\#(incoming),"approved":\#(approved.map(String.init) ?? "null")}"#
            return try JSONDecoder().decode(NativeNearbyPairing.self, from: Data(json.utf8))
        }
        let incoming = try request(code: "123456", incoming: true, approved: true)
        XCTAssertTrue(incoming.isWaitingForOtherDevice)
        XCTAssertTrue(incoming.waitingText.contains("123456"))
        XCTAssertFalse(try request(code: "123456", incoming: true, approved: nil).isWaitingForOtherDevice)
        XCTAssertFalse(try request(code: "123456", incoming: false, approved: false).isWaitingForOtherDevice)
        let byPin = try request(code: "", incoming: true, approved: true)
        XCTAssertEqual(byPin.waitingText, "You approved Studio Mac. Waiting for the other device.")
    }

    func testTheEngineCanRefuseACircleThatChangedAfterItWasConfirmed() throws {
        var shown = circle("circle", [("a", "Mac")])
        shown.tag = "first"
        var current = shown
        XCTAssertTrue(shown.sameMembership(as: current))
        current.tag = "second"
        XCTAssertFalse(shown.sameMembership(as: current))

        let invitation = try XCTUnwrap(PairingInvitation(pin: "123456", address: "192.168.1.2:9"))
        let again = PairingRequest(invitation: invitation, circle: shown).askingAgain(for: current)
        XCTAssertTrue(again.circleChanged)
        XCTAssertEqual(again.circle.tag, "second")

        let refusal = SharedBridgeError(message: "Your Circle changed. Check it, then confirm pairing again.")
        XCTAssertTrue(PairingRequest.isCircleChange(refusal))
        XCTAssertFalse(PairingRequest.isCircleChange(SharedBridgeError(message: "Wrong PIN")))
    }

    func testLinkShowsWhoIsAsking() throws {
        let invitation = try XCTUnwrap(PairingInvitation(link: " \(link)\n"))
        XCTAssertEqual(invitation.host, "Studio Mac")
        XCTAssertEqual(invitation.deviceID, host)
        XCTAssertEqual(invitation.route, .link(link))
        XCTAssertEqual(PairingInvitation(link: "UNISYNC://PAIR/v1/" + link.dropFirst(18))?.route, .link(link))
    }

    func testPinInvitationShowsItsAddress() throws {
        let invitation = try XCTUnwrap(
            PairingInvitation(link: "unisync://pair/v1/pin?addr=192.168.1.5:14129&pin=012345"))
        XCTAssertEqual(invitation.host, "The device at 192.168.1.5:14129")
        XCTAssertEqual(invitation.route, .pin("012345", address: "192.168.1.5:14129"))
        XCTAssertNil(PairingInvitation(pin: "12345", address: "192.168.1.5:14129"))
        XCTAssertNil(PairingInvitation(pin: "١٢٣٤٥٦", address: "192.168.1.5:14129"))
        XCTAssertNil(PairingInvitation(pin: "123456", address: "  "))
        XCTAssertNil(PairingInvitation(pin: "123456", address: "192.168.1.5 is safe"))
    }

    func testUnreadableLinksAreRefused() {
        XCTAssertNil(PairingInvitation(link: "https://example.com"))
        XCTAssertNil(PairingInvitation(link: "unisync://pair/v1/"))
        XCTAssertNil(PairingInvitation(link: "unisync://pair/v1/not*base64"))
        XCTAssertNil(PairingInvitation(link: "unisync://pair/v1/pin?addr=192.168.1.5:14129"))
        // Every truncated payload fails instead of reading past its end.
        for length in 18..<link.count {
            XCTAssertNil(PairingInvitation(link: String(link.prefix(length))), "length \(length)")
        }
        // A declared length far beyond the payload.
        XCTAssertNil(PairingInvitation(link: "unisync://pair/v1/u___________"))
    }

    func testNameCannotHideOrReorderTheTextAroundIt() {
        XCTAssertEqual(PairingInvitation.displayName("Mac\u{202E}Book\n\n Pro\u{200B}"), "MacBook Pro")
        XCTAssertNil(PairingInvitation.displayName("\u{200F}\n"))
        XCTAssertEqual(PairingInvitation.displayName(String(repeating: "a", count: 300))?.count, 64)
        XCTAssertEqual(PairingInvitation(route: .link(link), name: "\u{2066}").host, "A device that did not give its name")
    }

    func testRequestNamesTheCircleItReplaces() throws {
        let invitation = try XCTUnwrap(PairingInvitation(link: link))
        let first = PairingRequest(invitation: invitation, circle: circle())
        XCTAssertFalse(first.replacesCircle)
        XCTAssertNil(first.consequence)
        XCTAssertEqual(first.confirmTitle, "Join")

        let paired = PairingRequest(invitation: invitation, circle: circle("circle", [("a", "MacBook"), ("b", "Pixel")]))
        XCTAssertTrue(paired.replacesCircle)
        XCTAssertEqual(paired.confirmTitle, "Replace and join")
        XCTAssertEqual(try XCTUnwrap(paired.consequence).hasPrefix("This replaces your paired devices: MacBook and Pixel."), true)

        let known = PairingRequest(invitation: invitation, circle: circle("circle", [(host, "Studio Mac")]))
        XCTAssertTrue(known.replacesCircle)
        XCTAssertEqual(try XCTUnwrap(known.consequence).hasPrefix("It is already one of your devices: Studio Mac."), true)
    }

    func testNearbyPairingKeepsTheCurrentCircle() throws {
        let invitation = PairingInvitation(route: .nearby(deviceID: host), name: "Pixel")
        let request = PairingRequest(invitation: invitation, circle: circle("circle", [("a", "MacBook")]))
        XCTAssertFalse(request.replacesCircle)
        XCTAssertEqual(try XCTUnwrap(request.consequence).hasSuffix("They stay paired."), true)
    }

    func testConfirmationExpiresWhenTheCircleChanges() throws {
        let invitation = try XCTUnwrap(PairingInvitation(link: link))
        let request = PairingRequest(invitation: invitation, circle: circle("circle", [("a", "MacBook"), ("b", "Pixel")]))
        XCTAssertNil(request.updated(for: circle("circle", [("b", "Pixel 9"), ("a", "MacBook")])), "A rename is not a change")

        for changed in [circle("other", [("a", "MacBook"), ("b", "Pixel")]), circle("circle", [("a", "MacBook")]), circle(nil)] {
            let updated = try XCTUnwrap(request.updated(for: changed))
            XCTAssertTrue(updated.circleChanged)
            XCTAssertNotEqual(updated.id, request.id, "The earlier confirmation must not apply to the new request")
            XCTAssertEqual(updated.circle, changed)
        }
    }
}
