import XCTest

final class TeamDraftTests: XCTestCase {
    /// Starts in an empty profile, so there is no team, picks a clip in Send to team and opens Team from there.
    @MainActor
    private func openTeamFromADraft() -> XCUIApplication {
        continueAfterFailure = false
        let profile = NSTemporaryDirectory() + "unisync-draft-" + UUID().uuidString
        // Plain words: a random ID can look like a secret, and the list then hides the text. The profile is empty anyway.
        let fixture = "Meeting notes for the team"
        let app = UITestApp.launch(self, clipboardText: fixture, environment: ["UNISYNC_TEST_APP_GROUP_DIR": profile])
        addTeardownBlock { try? FileManager.default.removeItem(atPath: profile) }

        let paste = app.buttons["clipboard.paste"]
        expectation(for: NSPredicate(format: "enabled == true"), evaluatedWith: paste)
        waitForExpectations(timeout: 15)
        paste.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5)).tap()
        let saved = app.descendants(matching: .any).matching(NSPredicate(format: "label CONTAINS %@", fixture)).firstMatch
        XCTAssertTrue(saved.waitForExistence(timeout: 15))

        app.buttons["dock.shelf"].tap()
        app.buttons["Send to team"].firstMatch.tap()
        let create = app.buttons["dispatch.createOrJoinTeam"].firstMatch
        XCTAssertTrue(create.waitForExistence(timeout: 15))
        // The same clip is also in the list behind the sheet.
        let row = app.buttons.matching(NSPredicate(
            format: "label CONTAINS %@ AND NOT (identifier BEGINSWITH 'clipboard.')", fixture)).firstMatch
        reveal(row, in: app)
        row.tap()
        XCTAssertTrue(app.staticTexts["Clips to send (1)"].waitForExistence(timeout: 5))

        for _ in 0..<5 where !create.isHittable { app.swipeDown() }
        create.tap()
        return app
    }

    @MainActor
    private func assertClipIsStillChosen(in app: XCUIApplication) {
        let count = app.staticTexts["Clips to send (1)"].firstMatch
        reveal(count, in: app)
        XCTAssertTrue(count.exists, "The clip chosen before the team existed must still be chosen")
    }

    @MainActor
    func testClipsChosenBeforeCreatingATeamAreStillChosenAfterwards() {
        let app = openTeamFromADraft()
        let toggle = app.buttons["teams.toggleCreate"].firstMatch
        XCTAssertTrue(toggle.waitForExistence(timeout: 15))
        expectation(for: NSPredicate(format: "enabled == true"), evaluatedWith: toggle)
        waitForExpectations(timeout: 15)
        toggle.tap()
        let name = app.textFields["Team name"].firstMatch
        reveal(name, in: app)
        name.tap()
        name.typeText("Draft QA\n")
        let submit = app.buttons["teams.submitCreate"].firstMatch
        reveal(submit, in: app)
        submit.tap()
        XCTAssertTrue(app.buttons["teams.current"].firstMatch.waitForExistence(timeout: 30))
        app.navigationBars["Team"].buttons.firstMatch.tap()

        let choose = app.buttons["Choose team"].firstMatch
        XCTAssertTrue(choose.waitForExistence(timeout: 20))
        expectation(for: NSPredicate(format: "enabled == true"), evaluatedWith: choose)
        waitForExpectations(timeout: 20)
        choose.tap()
        app.buttons["Draft QA"].firstMatch.tap()

        XCTAssertTrue(app.staticTexts["Your clips are still here. Choose who gets them."].waitForExistence(timeout: 10))
        assertClipIsStillChosen(in: app)
    }

    /// Goes as far as one device can. `TeamDraftModelTests` covers the draft once somebody lets this device in.
    @MainActor
    func testClipsChosenBeforeOpeningJoinAreStillChosenAfterwards() {
        let app = openTeamFromADraft()
        let toggle = app.buttons["teams.toggleJoin"].firstMatch
        XCTAssertTrue(toggle.waitForExistence(timeout: 15))
        expectation(for: NSPredicate(format: "enabled == true"), evaluatedWith: toggle)
        waitForExpectations(timeout: 15)
        toggle.tap()
        XCTAssertTrue(app.buttons["Scan team QR"].firstMatch.waitForExistence(timeout: 10))
        app.navigationBars["Team"].buttons.firstMatch.tap()
        XCTAssertTrue(app.buttons["dispatch.createOrJoinTeam"].firstMatch.waitForExistence(timeout: 20))
        assertClipIsStillChosen(in: app)
    }

    @MainActor
    private func reveal(_ element: XCUIElement, in app: XCUIApplication) {
        _ = element.waitForExistence(timeout: 5)
        for _ in 0..<8 where !(element.exists && element.isHittable) { app.swipeUp(velocity: .slow) }
    }
}
