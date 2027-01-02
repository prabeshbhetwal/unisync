import XCTest

final class TransferNoteTests: XCTestCase {
    @MainActor
    private func launchOffer(_ offer: String) throws -> XCUIApplication {
        func transfer(_ status: String, note: String) -> [String: Any] {
            ["transfer_id": status, "direction": "incoming", "peer_device_id": "peer",
             "peer_device_name": "Mac", "status": status, "total_files": 1, "completed_files": 0,
             "total_bytes": 10, "transferred_bytes": 0, "bytes_per_sec": 0, "note": note]
        }
        let fixtures = [transfer("offered", note: offer), transfer("completed", note: "Final\u{202E} draft")]
        let data = try JSONSerialization.data(withJSONObject: fixtures)
        let app = UITestApp.launch(self, environment: ["UNISYNC_UI_TEST_TRANSFERS": String(decoding: data, as: UTF8.self)])
        app.buttons["dock.Transfers"].tap()
        let cell = app.cells.containing(.button, identifier: "Accept").firstMatch
        XCTAssertTrue(cell.waitForExistence(timeout: 5))
        let bounds = cell.frame
        for element in [cell.staticTexts["From Mac"], cell.buttons["Accept"], cell.buttons["Decline"]] {
            XCTAssertTrue(element.isHittable)
            XCTAssertTrue(bounds.contains(element.frame), "\(element.label) \(element.frame) outside cell \(bounds)")
        }
        return app
    }

    @MainActor
    func testShortNoteAndWrappingNoticeFitInsideOfferCell() throws {
        let renamed = "Renamed paths include: Quarterly budget.txt → Quarterly budget (2).txt"
        let app = try launchOffer("Hi\n" + renamed)
        let note = app.staticTexts["Note: Hi"].firstMatch
        let notice = app.staticTexts["Note: " + renamed].firstMatch
        XCTAssertTrue(note.isHittable)
        XCTAssertTrue(notice.isHittable)
        XCTAssertGreaterThan(notice.frame.height, note.frame.height)
    }

    @MainActor
    func testLongPathNoticeScrollsWithinTheCard() throws {
        let renamed = "Renamed paths include: " + (1...30).map { "Quarterly budget (\($0)).txt" }.joined(separator: ", ")
        let app = try launchOffer("Hi\n" + renamed)
        let label = NSPredicate(format: "label == %@", "Note: " + renamed)
        let scroll = app.scrollViews.containing(label).firstMatch
        XCTAssertTrue(scroll.exists)
        let viewport = scroll.frame
        XCTAssertLessThanOrEqual(viewport.height, 96)
        let notice = scroll.staticTexts.matching(label).firstMatch
        let start = notice.frame.minY
        scroll.swipeUp()
        XCTAssertEqual(scroll.frame, viewport)
        XCTAssertLessThan(notice.frame.minY, start)
        XCTAssertTrue(app.buttons["Accept"].firstMatch.isHittable)
    }

    @MainActor
    func testOfferAndReceiptRenderNotesWithoutHidingDecisionsOrPathNotices() throws {
        let renamed = "Renamed paths include: draft.txt"
        let folders = "Created separate folders: Docs"
        let sender = "Review" + String(repeating: "\n", count: 2042)
        let app = try launchOffer(sender + "\n" + renamed + "\n" + folders)
        for notice in [renamed, folders] {
            XCTAssertTrue(app.staticTexts["Note: " + notice].firstMatch.isHittable)
        }
        let received = app.staticTexts["Note: Final draft"].firstMatch
        for _ in 0..<5 where !received.isHittable { app.swipeUp() }
        XCTAssertTrue(received.isHittable)
    }
}
