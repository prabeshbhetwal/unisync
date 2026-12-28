import XCTest

/// Opening an invitation must ask first. These tests never reach a real peer.
final class PairingConfirmationTests: XCTestCase {
    override func setUp() {
        super.setUp()
        continueAfterFailure = false
    }

    /// Placeholder values: the name "Studio Mac" at 127.0.0.1 with an all-zero secret.
    private func link(port: UInt16) throws -> URL {
        let sample = "p3Bwcm90b2NvbF92ZXJzaW9uAWlkZXZpY2VfaWSQEREREREREREREREREREREWtkZXZpY2VfbmFtZWpTdHVkaW8gTWFjbGlyb2hfbm9kZV9pZPZpZW5kcG9pbnRzgaZiaXBpMTI3LjAuMC4xZHBvcnQJanByZWZpeF9sZW4IZHRpZXJjTGFubmludGVyZmFjZV9uYW1lY2xvMGxsYXN0X3NlZW5fbXMAa3Bha2Vfc2VjcmV0kAAAAAAAAAAAAAAAAAAAAABtZXhwaXJlc19hdF9tcxsAAAO7LMPYAA"
        let padding = String(repeating: "=", count: (4 - sample.count % 4) % 4)
        var payload = try XCTUnwrap(Data(base64Encoded: sample + padding))
        // The sample names port 9. CBOR writes that as one byte, and a larger port as 0x19 and two bytes.
        let samplePort = try XCTUnwrap(payload.range(of: Data("port".utf8) + Data([9])))
        payload.replaceSubrange(
            samplePort, with: Data("port".utf8) + Data([0x19, UInt8(port >> 8), UInt8(port & 0xff)])
        )
        let body = payload.base64EncodedString()
            .replacingOccurrences(of: "+", with: "-")
            .replacingOccurrences(of: "/", with: "_")
            .replacingOccurrences(of: "=", with: "")
        return try XCTUnwrap(URL(string: "unisync://pair/v1/" + body))
    }

    @MainActor
    func testOpenedLinkAsksBeforeJoining() throws {
        let probe = try JoinProbe()
        let invitation = try link(port: probe.port)
        let app = UITestApp.launch(self)
        app.open(invitation)

        XCTAssertTrue(app.staticTexts["pairing.host"].waitForExistence(timeout: 10))
        XCTAssertEqual(app.staticTexts["pairing.host"].label, "Studio Mac")
        XCTAssertTrue(app.buttons["pairing.confirm"].isEnabled, "Nothing may start before the person confirms")
        XCTAssertFalse(app.navigationBars["Devices"].exists, "The Devices screen must not open behind the question")
        XCTAssertFalse(probe.received(within: 3), "No join may be attempted before the person confirms")

        app.buttons["pairing.cancel"].tap()
        XCTAssertTrue(app.buttons["pairing.confirm"].waitForNonExistence(timeout: 5))
        XCTAssertTrue(app.buttons["dock.Clips"].isHittable)
        XCTAssertFalse(probe.received(within: 3), "No join may be attempted after cancelling")

        // The same link reaches the probe once confirmed, so the silence above proves something.
        app.open(invitation)
        XCTAssertTrue(app.buttons["pairing.confirm"].waitForExistence(timeout: 10))
        app.buttons["pairing.confirm"].tap()
        XCTAssertTrue(probe.received(within: 30), "Confirming must start the join")
    }

    @MainActor
    func testPinLinkShowsTheAddressAndReportsAFailedJoinInPlace() throws {
        let probe = try JoinProbe()
        let address = "127.0.0.1:\(probe.port)"
        let app = UITestApp.launch(self)
        app.open(try XCTUnwrap(URL(string: "unisync://pair/v1/pin?addr=\(address)&pin=000000")))

        XCTAssertTrue(app.staticTexts["pairing.host"].waitForExistence(timeout: 10))
        XCTAssertEqual(app.staticTexts["pairing.host"].label, "The device at \(address)")
        XCTAssertFalse(probe.received(within: 3), "No join may be attempted before the person confirms")
        app.buttons["pairing.confirm"].tap()
        XCTAssertTrue(probe.received(within: 30), "Confirming must start the join")
        let error = app.descendants(matching: .any)["pairing.error"].firstMatch
        XCTAssertTrue(error.waitForExistence(timeout: 40))
        XCTAssertTrue(app.buttons["pairing.cancel"].isEnabled)
    }

    @MainActor
    func testUnreadableLinkIsRefused() throws {
        let app = UITestApp.launch(self)
        app.open(try XCTUnwrap(URL(string: "unisync://pair/v1/AAAA")))
        XCTAssertTrue(app.alerts["UniSync"].waitForExistence(timeout: 10))
        XCTAssertFalse(app.buttons["pairing.confirm"].exists)
        app.alerts["UniSync"].buttons["OK"].tap()
    }
}
