import XCTest

/// Team links opened from another app. The links are made up and never reach a real peer.
final class TeamInviteLinkTests: XCTestCase {
    private let invite = URL(string: "unisync://team/v1/AAAA-_09")!

    override func setUp() {
        super.setUp()
        continueAfterFailure = false
    }

    /// Opens a link in the running app, as a message or web page would. `XCUIApplication.open` starts the
    /// app again, which closes the very screens these tests are about.
    @MainActor
    private func openFromOutside(_ url: URL, in app: XCUIApplication) {
        XCUIDevice.shared.system.open(url)
        let ask = XCUIApplication(bundleIdentifier: "com.apple.springboard").buttons["Open"]
        if ask.waitForExistence(timeout: 3) { ask.tap() }
        XCTAssertTrue(app.wait(for: .runningForeground, timeout: 10))
    }

    /// Sheets animate here, because the order in which they close and open is what these tests check.
    @MainActor
    private func launchAnimated() -> XCUIApplication {
        UITestApp.launch(self, environment: ["UNISYNC_UI_TEST_SKIP_ANIMATIONS": "0"])
    }

    @MainActor
    private func assertInviteIsReady(in app: XCUIApplication) {
        XCTAssertTrue(app.navigationBars["Team"].waitForExistence(timeout: 15), "The link must open Team")
        XCTAssertTrue(app.buttons["Scan team QR"].firstMatch.waitForExistence(timeout: 15), "Join must be open")
        // An outgoing sheet or a pairing question can still change the screen once it has finished closing.
        RunLoop.current.run(until: Date().addingTimeInterval(3))
        XCTAssertTrue(app.navigationBars["Team"].exists, "Team must stay open")
        XCTAssertFalse(app.navigationBars["Devices"].exists)
        XCTAssertFalse(app.buttons["pairing.confirm"].exists, "An older pairing question must not stay in front")
        XCTAssertTrue(app.buttons["Scan team QR"].firstMatch.isHittable)
    }

    @MainActor
    func testTeamLinkReplacesTheOpenDevicesSheet() {
        let app = launchAnimated()
        app.buttons["dock.shelf"].tap()
        app.buttons["Devices"].firstMatch.tap()
        XCTAssertTrue(app.navigationBars["Devices"].waitForExistence(timeout: 10))
        openFromOutside(invite, in: app)
        assertInviteIsReady(in: app)
    }

    @MainActor
    func testTeamLinkReplacesAnEarlierPairingPrompt() throws {
        let app = launchAnimated()
        openFromOutside(try XCTUnwrap(URL(string: "unisync://pair/v1/pin?addr=127.0.0.1:9&pin=000000")), in: app)
        XCTAssertTrue(app.buttons["pairing.confirm"].waitForExistence(timeout: 15))
        openFromOutside(invite, in: app)
        assertInviteIsReady(in: app)
    }

    @MainActor
    func testUnreadableLinksOpenNothing() throws {
        let app = UITestApp.launch(self)
        // The setting is saved, so a failure here would keep every later test behind the cover.
        addTeardownBlock { @MainActor in
            app.activate()
            let show = app.buttons["Show content"]
            if show.waitForExistence(timeout: 2) { show.tap() }
        }
        let alert = app.alerts["UniSync"]
        for link in ["unisync://team/v1/", "unisync://elsewhere/v1/AAAA", "unisync://team/v1/AAAA?from=mail"] {
            openFromOutside(try XCTUnwrap(URL(string: link)), in: app)
            XCTAssertTrue(alert.waitForExistence(timeout: 10), "\(link) must be refused")
            alert.buttons["OK"].tap()
            XCTAssertTrue(alert.waitForNonExistence(timeout: 5))
            XCTAssertFalse(app.navigationBars["Devices"].exists, "\(link) must not open Devices")
        }

        app.buttons["clipboard.actions"].tap()
        app.buttons["Hide content"].tap()
        let show = app.buttons["Show content"]
        XCTAssertTrue(show.waitForExistence(timeout: 5))
        openFromOutside(try XCTUnwrap(URL(string: "unisync://team/v1/")), in: app)
        XCTAssertFalse(app.navigationBars["Devices"].waitForExistence(timeout: 3), "Devices must not open over the cover")
        XCTAssertFalse(alert.exists, "OK does nothing while content is hidden, so the message has to wait")
        XCTAssertTrue(show.isHittable)
        show.tap()
        XCTAssertTrue(alert.waitForExistence(timeout: 10))
        alert.buttons["OK"].tap()
        XCTAssertTrue(alert.waitForNonExistence(timeout: 5))
        XCTAssertFalse(app.navigationBars["Team"].waitForExistence(timeout: 2), "A refused link must not open Team later")
    }
}
