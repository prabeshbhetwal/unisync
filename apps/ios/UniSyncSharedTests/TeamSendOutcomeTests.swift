import XCTest

final class TeamSendOutcomeTests: XCTestCase {
    func testOnlyConfirmedReceiptsCountAsDelivered() {
        XCTAssertEqual(TeamSendOutcome.text(delivered: 0, waiting: 1), "Waiting for 1 device.")
        XCTAssertEqual(TeamSendOutcome.text(delivered: 2, waiting: 0), "Delivered to 2 devices.")
        XCTAssertEqual(
            TeamSendOutcome.text(delivered: 1, waiting: 2, failed: 1, leftOut: 1),
            "Delivered to 1 device · Waiting for 2 devices · Not delivered to 1 device · 1 sensitive clip left out."
        )
        XCTAssertEqual(TeamSendOutcome.text(delivered: 0, waiting: 0), "Check Sent for delivery.")
    }
}
