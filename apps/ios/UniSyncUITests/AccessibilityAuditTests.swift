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
        let app = UITestApp.launch(self, arguments: [
            "-UIPreferredContentSizeCategoryName", "UICTContentSizeCategoryAccessibilityXXXL",
        ])
        for title in Self.tabs {
            XCTAssertTrue(app.buttons["dock.\(title)"].isHittable, title)
        }
        XCTAssertTrue(app.buttons["dock.shelf"].isHittable)
        try audit(app, for: [.sufficientElementDescription, .trait, .textClipped])
    }

    /// Every tab stays loaded, so a hidden one could still be reached by VoiceOver, Switch Control or the keyboard.
    @MainActor
    func testOnlyTheVisibleTabIsReachable() {
        let app = UITestApp.launch(self)
        for title in Self.tabs { app.buttons["dock.\(title)"].tap() }
        for title in Self.tabs {
            app.buttons["dock.\(title)"].tap()
            XCTAssertTrue(app.navigationBars.firstMatch.waitForExistence(timeout: 5))
            XCTAssertEqual(app.navigationBars.count, 1, "\(title) shares the screen with a hidden tab")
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
                    guard let element = issue.element else { return false }
                    // The system draws these and shortens what does not fit in one line.
                    if issue.auditType == .textClipped, [.searchField, .textField].contains(element.elementType) { return true }
                    if issue.auditType == .contrast {
                        // Controls that are off are allowed to be faint, and rows pass behind the dock while scrolling.
                        let inDock = element.frame.minY >= dock.minY && element.frame.maxY <= dock.maxY
                        return !element.isEnabled || (element.frame.maxY > dock.minY && !inDock)
                    }
                    return false
                }
            }
        }
    }
}
