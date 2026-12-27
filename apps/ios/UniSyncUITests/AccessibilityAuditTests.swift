import XCTest

final class AccessibilityAuditTests: XCTestCase {
    @MainActor
    func testEveryTabDescribesItsControls() throws {
        continueAfterFailure = true
        let app = UITestApp.launch(self, clipboardText: "Audit clip")
        for tab in ["Clips", "Codes", "Transfers", "Settings"] {
            app.buttons["dock.\(tab)"].tap()
            try XCTContext.runActivity(named: tab) { _ in
                try app.performAccessibilityAudit(for: [.sufficientElementDescription, .trait])
            }
        }
    }
}
