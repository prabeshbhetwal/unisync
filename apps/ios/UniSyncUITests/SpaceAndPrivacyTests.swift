import XCTest

final class SpaceAndPrivacyTests: XCTestCase {
    @MainActor
    func testAPasteIsNotSavedAfterTheSpaceChanges() {
        let fixture = "SlowClip" + UUID().uuidString.prefix(8)
        let app = UITestApp.launch(self, clipboardText: String(fixture), environment: ["UNISYNC_UI_TEST_PASTE_DELAY": "10"])
        let paste = app.buttons["clipboard.paste"]
        expectation(for: NSPredicate(format: "enabled == true"), evaluatedWith: paste)
        waitForExpectations(timeout: 15)
        paste.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5)).tap()

        app.buttons["dock.shelf"].tap()
        app.buttons.matching(NSPredicate(format: "label BEGINSWITH 'Spaces'")).firstMatch.tap()
        let spaces = app.switches["Use Spaces"].firstMatch
        XCTAssertTrue(spaces.waitForExistence(timeout: 5))
        spaces.switches.firstMatch.tap()

        let stopped = app.descendants(matching: .any).matching(NSPredicate(format: "label CONTAINS 'The space changed'")).firstMatch
        XCTAssertTrue(stopped.waitForExistence(timeout: 20))
        // Leave Spaces off for the other tests.
        if spaces.value as? String == "1" { spaces.switches.firstMatch.tap() }
        app.navigationBars["Spaces"].buttons.firstMatch.tap()
        app.navigationBars["More"].buttons["Close"].tap()
        XCTAssertTrue(paste.waitForExistence(timeout: 5))
        XCTAssertFalse(app.buttons.matching(NSPredicate(format: "label CONTAINS %@", fixture)).firstMatch.exists)
    }

    /// The sheet would open above the cover and show who sent what.
    @MainActor
    func testAShortcutWaitsWhileContentIsHidden() {
        let app = UITestApp.launch(self, environment: ["UNISYNC_UI_TEST_SHORTCUT_WHILE_HIDDEN": "inbox"])
        app.buttons["clipboard.actions"].tap()
        app.buttons["Hide content"].tap()
        let show = app.buttons["Show content"]
        XCTAssertTrue(show.waitForExistence(timeout: 5))
        XCUIDevice.shared.press(.home)
        app.activate()

        let inbox = app.navigationBars["Team inbox"]
        XCTAssertTrue(show.waitForExistence(timeout: 10))
        XCTAssertFalse(inbox.waitForExistence(timeout: 4))
        show.tap()
        XCTAssertTrue(inbox.waitForExistence(timeout: 10))
    }
}
