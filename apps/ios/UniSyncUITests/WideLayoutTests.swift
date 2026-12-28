import XCTest

/// The clip list beside its open clip, on a window with room for both. An iPhone skips it.
final class WideLayoutTests: XCTestCase {
    @MainActor
    override func tearDown() async throws { XCUIDevice.shared.orientation = .portrait }

    @MainActor
    func testClipOpensBesideTheList() throws {
        let fixture = "WideClip" + UUID().uuidString.prefix(8)
        let app = UITestApp.launch(self, clipboardText: fixture)
        try XCTSkipUnless(UIDevice.current.userInterfaceIdiom == .pad, "Needs an iPad")
        XCUIDevice.shared.orientation = .landscapeLeft
        XCTAssertTrue(app.staticTexts["No clip open"].waitForExistence(timeout: 10))

        let paste = app.buttons["clipboard.paste"]
        expectation(for: NSPredicate(format: "enabled == true"), evaluatedWith: paste)
        waitForExpectations(timeout: 15)
        paste.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5)).tap()
        let clip = app.descendants(matching: .any).matching(NSPredicate(format: "label CONTAINS %@", fixture)).firstMatch
        XCTAssertTrue(clip.waitForExistence(timeout: 15))
        clip.tap()

        let detail = app.navigationBars["Text details"]
        XCTAssertTrue(detail.waitForExistence(timeout: 10))
        let search = app.searchFields.firstMatch
        XCTAssertTrue(search.isHittable, "The list stays usable beside the open clip")
        XCTAssertGreaterThanOrEqual(detail.frame.minX, search.frame.maxX)
        XCTAssertLessThanOrEqual(app.buttons["Copy text"].firstMatch.frame.maxY, app.buttons["dock.Clips"].frame.minY)
    }

    @MainActor
    func testChoosingAnotherClipAsksBeforeDroppingEdits() throws {
        try XCTSkipUnless(UIDevice.current.userInterfaceIdiom == .pad, "Needs an iPad")
        XCUIDevice.shared.orientation = .landscapeLeft
        let first = "FirstClip" + UUID().uuidString.prefix(8), second = "SecondClip" + UUID().uuidString.prefix(8)
        let earlier = UITestApp.launch(self, clipboardText: first)
        paste(first, in: earlier)
        earlier.terminate()
        let app = UITestApp.launch(self, clipboardText: second)
        paste(second, in: app)

        row(first, in: app).tap()
        let text = app.textViews.firstMatch
        XCTAssertTrue(text.waitForExistence(timeout: 10))
        text.tap()
        text.typeText("EDITED")
        // The field reports its value a moment after the last key.
        expectation(for: NSPredicate(format: "value CONTAINS 'EDITED'"), evaluatedWith: text)
        waitForExpectations(timeout: 5)
        let edited = text.value as? String

        row(second, in: app).tap()
        let discard = app.buttons["Discard changes"].firstMatch
        XCTAssertTrue(discard.waitForExistence(timeout: 5))
        // The iPad shows this as a popover, which closes without a choice when something else is tapped.
        let keep = app.buttons["Keep editing"].firstMatch
        if keep.exists { keep.tap() } else { app.otherElements["PopoverDismissRegion"].tap() }
        XCTAssertTrue(discard.waitForNonExistence(timeout: 5))
        XCTAssertEqual(text.value as? String, edited)

        // The first tap opened the row. Tapping it again closes it, and the next one asks for the clip once more.
        row(second, in: app).tap()
        row(second, in: app).tap()
        XCTAssertTrue(discard.waitForExistence(timeout: 5))
        discard.tap()
        expectation(for: NSPredicate(format: "value CONTAINS %@", second), evaluatedWith: text)
        waitForExpectations(timeout: 10)
    }

    @MainActor
    func testEditsSurviveWhenThePaneBecomesASheet() throws {
        try XCTSkipUnless(UIDevice.current.userInterfaceIdiom == .pad, "Needs an iPad")
        XCUIDevice.shared.orientation = .landscapeLeft
        let fixture = "SwapClip" + UUID().uuidString.prefix(8)
        let app = UITestApp.launch(self, clipboardText: fixture, environment: ["UNISYNC_UI_TEST_PANE_WIDTH": "1000"])
        paste(fixture, in: app)
        row(fixture, in: app).tap()
        let text = app.textViews.firstMatch
        XCTAssertTrue(text.waitForExistence(timeout: 10))
        text.tap()
        text.typeText("EDITED")
        // The field reports its value a moment after the last key.
        expectation(for: NSPredicate(format: "value CONTAINS 'EDITED'"), evaluatedWith: text)
        waitForExpectations(timeout: 5)
        let edited = text.value as? String

        XCUIDevice.shared.orientation = .portrait
        XCTAssertTrue(app.buttons["Sheet Grabber"].waitForExistence(timeout: 10))
        XCTAssertEqual(text.value as? String, edited)

        XCUIDevice.shared.orientation = .landscapeLeft
        XCTAssertTrue(app.buttons["Sheet Grabber"].waitForNonExistence(timeout: 10))
        XCTAssertEqual(text.value as? String, edited)
    }

    @MainActor
    private func row(_ text: String, in app: XCUIApplication) -> XCUIElement {
        app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'clipboard.row.' AND label CONTAINS %@", text)).firstMatch
    }

    @MainActor
    private func paste(_ text: String, in app: XCUIApplication) {
        let paste = app.buttons["clipboard.paste"]
        expectation(for: NSPredicate(format: "enabled == true"), evaluatedWith: paste)
        waitForExpectations(timeout: 15)
        paste.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5)).tap()
        XCTAssertTrue(row(text, in: app).waitForExistence(timeout: 15))
    }
}
