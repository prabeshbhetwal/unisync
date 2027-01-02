import XCTest

final class TransferNoteTests: XCTestCase {
    @MainActor
    func testOfferAndReceiptRenderNotesWithoutHidingDecisionsOrPathNotices() throws {
        let renamed = "Renamed paths include: draft.txt"
        let folders = "Created separate folders: Docs"
        let sender = "Review" + String(repeating: "\n", count: 2042)
        let offer = sender + "\n" + renamed + "\n" + folders
        func transfer(_ status: String, note: String) -> [String: Any] {
            ["transfer_id": status, "direction": "incoming", "peer_device_id": "peer",
             "peer_device_name": "Mac", "status": status, "total_files": 1, "completed_files": 0,
             "total_bytes": 10, "transferred_bytes": 0, "bytes_per_sec": 0, "note": note]
        }
        let fixtures = [transfer("offered", note: offer), transfer("completed", note: "Final\u{202E} draft")]
        let data = try JSONSerialization.data(withJSONObject: fixtures)
        let app = UITestApp.launch(self, environment: ["UNISYNC_UI_TEST_TRANSFERS": String(decoding: data, as: UTF8.self)])
        app.buttons["dock.Transfers"].tap()
        let accept = app.buttons["Accept"].firstMatch
        XCTAssertTrue(accept.waitForExistence(timeout: 5))
        XCTAssertTrue(accept.isHittable)
        XCTAssertTrue(app.buttons["Decline"].firstMatch.isHittable)
        for notice in [renamed, folders] {
            XCTAssertTrue(app.staticTexts["Note: " + notice].firstMatch.isHittable)
        }
        let received = app.staticTexts["Note: Final draft"].firstMatch
        for _ in 0..<5 where !received.isHittable { app.swipeUp() }
        XCTAssertTrue(received.isHittable)
    }
}
