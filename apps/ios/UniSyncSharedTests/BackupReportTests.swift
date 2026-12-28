import XCTest

final class BackupReportTests: XCTestCase {
    private func result(_ json: String) throws -> [String: Any] {
        try XCTUnwrap(JSONSerialization.jsonObject(with: Data(json.utf8)) as? [String: Any])
    }

    func testACompleteOrOlderReplyReportsNothingLeftOut() throws {
        XCTAssertNil(BackupReport.leftOut(try result(#"{"imported":2}"#), during: .restore))
        XCTAssertNil(BackupReport.leftOut(try result(#"{"skippedCount":0,"skipped":[]}"#), during: .export))
        XCTAssertEqual(BackupReport.restored(0, leftOut: nil), "No clips needed to be added or updated.")
        XCTAssertEqual(BackupReport.restored(2, leftOut: nil), "Restored 2 clips.")
        XCTAssertEqual(BackupReport.restored(1, leftOut: nil), "Restored 1 clip.")
    }

    func testRestoreSaysWhereClipsGo() {
        XCTAssertEqual(
            BackupReport.restoreDestination,
            "Clips go back to the space they came from. Older backups don’t record it, so those clips go into Personal."
        )
    }

    func testLeftOutClipsAreCountedWithTheirReasons() throws {
        let reply = try result(#"""
        {"skippedCount":4,"skipped":[
          {"itemId":"a","fileName":null,"reason":"attachmentUnavailable"},
          {"itemId":"b","fileName":"b.mov","reason":"sizeLimit"},
          {"itemId":"c","fileName":null,"reason":"attachmentUnavailable"},
          {"itemId":"d","fileName":null,"reason":"laterReason"}]}
        """#)
        XCTAssertEqual(
            BackupReport.leftOut(reply, during: .export),
            "4 clips were left out: attachment not available on this device (2), "
                + "too large for the backup (1), unknown reason (1)."
        )
    }

    func testARestoreThatAddsNothingDoesNotSayNothingWasNeeded() throws {
        let leftOut = BackupReport.leftOut(
            try result(#"{"skippedCount":1,"skipped":[{"itemId":"a","reason":"storageLimit"}]}"#), during: .restore
        )
        XCTAssertEqual(
            BackupReport.restored(0, leftOut: leftOut),
            "No clips were added or updated. 1 clip was left out: not enough UniSync storage (1)."
        )
    }

    func testARelayWarningIsOptional() throws {
        let decode = { (json: String) in try JSONDecoder().decode(NativeUpdatedResult.self, from: Data(json.utf8)) }
        XCTAssertNil(try decode(#"{"updated":true}"#).warning)
        XCTAssertNil(try decode(#"{"updated":true,"warning":null}"#).warning)
        XCTAssertEqual(try decode(#"{"updated":true,"warning":"Not encrypted."}"#).warning, "Not encrypted.")
    }
}
