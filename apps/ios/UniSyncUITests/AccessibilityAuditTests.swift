import XCTest

final class AccessibilityAuditTests: XCTestCase {
    private static let tabs = ["Clips", "Codes", "Transfers", "Settings"]

    /// `.dynamicType` stays off. It asks again at larger sizes and reports every row that has moved off the screen
    /// by then. `testEveryTabFitsTheLargestText` opens the app at the largest size instead.
    @MainActor
    func testEveryTabPassesTheAudit() throws {
        try audit(UITestApp.launch(self, clipboardText: "Audit clip"),
                  for: [.sufficientElementDescription, .trait, .contrast, .hitRegion])
    }

    @MainActor
    func testEveryTabFitsTheLargestText() throws {
        let fixture = "Meeting notes for Tuesday"
        let app = UITestApp.launch(self, clipboardText: fixture, arguments: [
            "-UIPreferredContentSizeCategoryName", "UICTContentSizeCategoryAccessibilityXXXL",
        ])
        for title in Self.tabs {
            XCTAssertTrue(app.buttons["dock.\(title)"].isHittable, title)
        }
        XCTAssertTrue(app.buttons["dock.shelf"].isHittable)

        app.buttons["dock.Clips"].tap()
        let paste = app.buttons["clipboard.paste"]
        expectation(for: NSPredicate(format: "enabled == true"), evaluatedWith: paste)
        waitForExpectations(timeout: 15)
        paste.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5)).tap()
        let name = app.staticTexts[fixture].firstMatch
        XCTAssertTrue(name.waitForExistence(timeout: 15))
        // The audit cannot see this: with less room, the name breaks in the middle of a word.
        XCTAssertGreaterThan(name.frame.width, app.windows.firstMatch.frame.width * 0.45)

        try audit(app, for: [.sufficientElementDescription, .trait, .textClipped])
    }

    /// Every tab stays loaded, so a hidden one could still be reached by VoiceOver, Switch Control or the keyboard.
    @MainActor
    func testOnlyTheVisibleTabIsReachable() {
        let app = UITestApp.launch(self)
        for title in Self.tabs { app.buttons["dock.\(title)"].tap() }
        for title in Self.tabs {
            app.buttons["dock.\(title)"].tap()
            XCTAssertTrue(app.navigationBars[title].waitForExistence(timeout: 5), title)
            // Counted by name: a wide iPad also has a title bar for the clip beside the list.
            for hidden in Self.tabs where hidden != title {
                XCTAssertFalse(app.navigationBars[hidden].exists, "\(hidden) is reachable from \(title)")
            }
        }
    }

    @MainActor
    private func audit(_ app: XCUIApplication, for types: XCUIAccessibilityAuditType) throws {
        continueAfterFailure = true
        for tab in Self.tabs {
            app.buttons["dock.\(tab)"].tap()
            let dock = app.buttons["dock.\(tab)"].frame
            try XCTContext.runActivity(named: tab) { _ in
                try app.performAccessibilityAudit(for: types) { issue in
                    guard let element = issue.element else {
                        // On Clips this is the three-line limit of a clip row that has already been replaced.
                        return tab == "Clips" && issue.auditType == .textClipped
                    }
                    // The system draws these and shortens what does not fit in one line.
                    if issue.auditType == .textClipped, [.searchField, .textField].contains(element.elementType) { return true }
                    // A clip row is a preview of up to three lines by design, and opening it shows everything.
                    if issue.auditType == .textClipped, Self.clipRows(in: app).contains(where: { $0.contains(element.frame) }) { return true }
                    if issue.auditType == .contrast {
                        // Controls that are off are allowed to be faint. Rows pass behind the dock and its shadow
                        // while scrolling, so only the dock's own names are checked there.
                        let behindDock = element.frame.maxY > dock.minY - 24 && !(Self.tabs + ["More"]).contains(element.label)
                        if !element.isEnabled || behindDock { return true }
                    }
                    XCTFail("\(tab): \(issue.compactDescription): \(element.label) \(element.frame)")
                    return true
                }
            }
        }
    }

    @MainActor
    private static func clipRows(in app: XCUIApplication) -> [CGRect] {
        app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH %@", "clipboard.row."))
            .allElementsBoundByIndex.map(\.frame)
    }
}
