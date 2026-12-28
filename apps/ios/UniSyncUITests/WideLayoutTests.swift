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
}
