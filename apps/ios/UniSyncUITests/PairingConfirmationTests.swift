import XCTest

/// Opening an invitation must ask first. These tests never reach a real peer.
final class PairingConfirmationTests: XCTestCase {
    /// Placeholder values: the name "Studio Mac" at 127.0.0.1:9 with an all-zero secret.
    private let link = "unisync://pair/v1/p3Bwcm90b2NvbF92ZXJzaW9uAWlkZXZpY2VfaWSQEREREREREREREREREREREWtkZXZpY2VfbmFtZWpTdHVkaW8gTWFjbGlyb2hfbm9kZV9pZPZpZW5kcG9pbnRzgaNiaXBpMTI3LjAuMC4xZHBvcnQJbmludGVyZmFjZV9uYW1lY2xvMGtwYWtlX3NlY3JldJAAAAAAAAAAAAAAAAAAAAAAbWV4cGlyZXNfYXRfbXMbAAADuyzD2AA"

    override func setUp() {
        super.setUp()
        continueAfterFailure = false
    }

    @MainActor
    func testOpenedLinkAsksBeforeJoining() throws {
        let app = UITestApp.launch(self)
        app.open(try XCTUnwrap(URL(string: link)))

        XCTAssertTrue(app.staticTexts["pairing.host"].waitForExistence(timeout: 10))
        XCTAssertEqual(app.staticTexts["pairing.host"].label, "Studio Mac")
        XCTAssertTrue(app.buttons["pairing.confirm"].isEnabled, "Nothing may start before the person confirms")
        XCTAssertFalse(app.navigationBars["Circle"].exists, "The Circle screen must not open behind the question")

        app.buttons["pairing.cancel"].tap()
        XCTAssertTrue(app.buttons["pairing.confirm"].waitForNonExistence(timeout: 5))
        XCTAssertTrue(app.buttons["dock.Clips"].isHittable)
    }

    @MainActor
    func testPinLinkShowsTheAddressAndReportsAFailedJoinInPlace() throws {
        let app = UITestApp.launch(self)
        app.open(try XCTUnwrap(URL(string: "unisync://pair/v1/pin?addr=127.0.0.1:9&pin=000000")))

        XCTAssertTrue(app.staticTexts["pairing.host"].waitForExistence(timeout: 10))
        XCTAssertEqual(app.staticTexts["pairing.host"].label, "The device at 127.0.0.1:9")
        app.buttons["pairing.confirm"].tap()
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
