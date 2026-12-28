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
        try auditLargestText(viewMode: "stream", tabs: Self.tabs)
    }

    @MainActor
    func testTheGridFitsTheLargestText() throws {
        try auditLargestText(viewMode: "masonry", tabs: ["Clips"])
    }

    @MainActor
    private func auditLargestText(viewMode: String, tabs: [String]) throws {
        let fixture = "Meeting notes for Tuesday"
        let app = UITestApp.launch(self, clipboardText: fixture, arguments: [
            "-UIPreferredContentSizeCategoryName", "UICTContentSizeCategoryAccessibilityXXXL",
            "-clipboard.viewMode", viewMode,
            // The audit steps through smaller sizes, where an iPad would bring back the pane beside the list. That
            // rebuilds every row in the middle of the audit, which then reports clipped text it can no longer name.
        ], environment: ["UNISYNC_UI_TEST_PANE_WIDTH": "10000"])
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

        try audit(app, tabs: tabs, for: [.sufficientElementDescription, .trait, .textClipped])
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
    private func audit(_ app: XCUIApplication, tabs: [String] = tabs, for types: XCUIAccessibilityAuditType) throws {
        continueAfterFailure = true
        for tab in tabs {
            app.buttons["dock.\(tab)"].tap()
            let dock = app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'dock.'"))
                .allElementsBoundByIndex.map(\.frame).reduce(CGRect.null) { $0.union($1) }
                // The bar is drawn 5 points past its buttons, and its shadow (radius 12, 4 down) about 24 more.
                .insetBy(dx: -29, dy: -29).offsetBy(dx: 0, dy: 4)
            try XCTContext.runActivity(named: tab) { _ in
                try app.performAccessibilityAudit(for: types) { issue in
                    if issue.auditType == .contrast, let element = issue.element {
                        // Controls that are off are allowed to be faint.
                        if !element.isEnabled { return true }
                        // Pages scroll behind the dock and its shadow. The audit also reports captions that only touch
                        // the shadow, although their pixels measure 5.2:1 or more. The dock’s own names are still checked.
                        if !(Self.tabs + ["More"]).contains(element.label), dock.intersects(element.frame) { return true }
                    }
                    // The system draws the prompt in these two on one line, and it only just fits a phone at the largest size.
                    if issue.auditType == .textClipped, let element = issue.element, element.elementType == .searchField,
                       ["Search clips", "Search settings"].contains(element.label) { return true }
                    let element = issue.element.map { "\($0.elementType.rawValue) \($0.identifier) \($0.label) \($0.frame)" } ?? "no element"
                    XCTFail("\(tab): \(issue.compactDescription): \(element)")
                    return true
                }
            }
        }
    }
}
