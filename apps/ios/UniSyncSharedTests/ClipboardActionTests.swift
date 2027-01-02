import XCTest

@MainActor
final class ClipboardActionTests: XCTestCase {
    private func code(_ digits: String) -> PasteItem {
        PasteItem(text: digits, otpInfo: OtpInfo(code: digits), expiresAtMs: 4_000_000_000_000)
    }

    func testCopyOneConsumesDedicatedCodeWithEitherPreference() async throws {
        let item = code("123-456")
        for burn in [true, false] {
            var events: [String] = []
            try await ClipboardCopy.selection([item], burn: burn) {
                try await ClipboardCopy.writeCode(item, requireVisible: { _ in }) { text, expiration in
                    XCTAssertEqual(text, "123456")
                    XCTAssertEqual(expiration, item.expiresAt)
                    events.append("write")
                    return true
                }
            } consume: { clip, requested in
                XCTAssertEqual(clip.id, item.id)
                XCTAssertEqual(requested, burn)
                events.append("consume")
            } promote: { _ in XCTFail("A consumed code must not be promoted") }
            XCTAssertEqual(events, ["write", "consume"])
        }
    }

    func testMixedCopyKeepsIncidentalCodeAndFinishesOtherCodesAfterAFailure() async {
        let first = code("123456"), last = code("654321")
        let note = PasteItem(text: "Your code is 123456", otpInfo: OtpInfo(code: "123456", channel: .clipboard))
        let image = PasteItem(type: .image, text: "Picture")
        var consumed: [UUID] = [], promoted: [UUID] = []
        var writes = 0
        do {
            try await ClipboardCopy.selection([first, image, note, last], burn: true) {
                writes += 1
            } consume: { clip, _ in
                XCTAssertEqual(writes, 1)
                consumed.append(clip.id)
                if clip.id == first.id { throw CocoaError(.fileWriteUnknown) }
            } promote: { promoted.append($0) }
            XCTFail("The failed code action must be reported")
        } catch ClipboardCopy.Failure.incompleteConsumption {
        } catch { XCTFail("Unexpected error: \(error)") }
        XCTAssertEqual(writes, 1)
        XCTAssertEqual(consumed, [first.id, last.id])
        XCTAssertEqual(promoted, [image.id, note.id])
    }

    func testUnconfirmedWriteNeverConsumesOrPromotes() async {
        let item = code("123456")
        do {
            try await ClipboardCopy.selection([item], burn: true) {
                try await ClipboardCopy.writeCode(item, requireVisible: { _ in }) { _, _ in false }
            } consume: { _, _ in XCTFail("No code was copied") }
              promote: { _ in XCTFail("No clip was copied") }
            XCTFail("Expected an unconfirmed write to fail")
        } catch ClipboardCopy.Failure.unconfirmedWrite {
        } catch { XCTFail("Unexpected error: \(error)") }
    }

    func testEmptyOrExpiredCodeNeverWrites() async throws {
        var expired = code("123456")
        expired.expiresAtMs = 1
        for item in [expired, code("")] {
            do {
                try await ClipboardCopy.writeCode(item, requireVisible: { _ in }) { _, _ in
                    XCTFail("Invalid code reached the clipboard")
                    return true
                }
                XCTFail("Expected unavailable code")
            } catch ClipboardCopy.Failure.unavailableCode {}
        }
    }

    func testOlderCodeCannotWriteAfterNewerManualCopy() async throws {
        var clipboard = ""
        let old = Task {
            try await ClipboardCopy.writeCode(code("123456")) { _ in
                // A visibility request already in flight can still return success after cancellation.
                withUnsafeCurrentTask { $0?.cancel() }
                clipboard = "newer copy"
            } write: { text, _ in
                clipboard = text
                return true
            }
        }
        do {
            try await old.value
            XCTFail("Expected cancellation")
        } catch is CancellationError {}
        XCTAssertEqual(clipboard, "newer copy")
    }

    private func page(_ ids: [UUID], next: String? = nil, space: String = "work") throws -> ClipboardHistoryPage {
        let rows: [[String: Any]] = ids.map { id in
            ["id": id.uuidString, "created_ms": 1000, "origin_device_name": "Synthetic",
             "primary_type": "Text", "preview_text": "Sample", "tags": [], "is_code_snippet": false,
             "is_pinned": next != nil, "total_size_bytes": 6, "blob_cached": true]
        }
        return try ShelfCodec.decode(ClipboardHistoryPage.self, from: [
            "items": rows, "effective_space": space, "spaces_enabled": true, "work_safe": false,
            "next_cursor": next as Any? ?? NSNull()
        ])
    }

    func testArrivalBeyondTwoHundredPinsDoesNotAlterTheFeed() async throws {
        let incoming = UUID()
        let head = try page((0..<200).map { _ in UUID() }, next: "more")
        let found = try await head.arrival(incoming, isCurrent: { true }) { cursor in
            XCTAssertEqual(cursor, "more")
            return try self.page([UUID(), incoming])
        }
        XCTAssertEqual(found?.id, incoming)
        XCTAssertEqual(head.items.count, 200)
        XCTAssertEqual(head.cursor, "more")
    }

    func testArrivalCannotCrossSpacesOrOutliveANewerRequest() async throws {
        let incoming = UUID()
        let head = try page([UUID()], next: "more")
        let hidden = try await head.arrival(incoming, isCurrent: { true }) { _ in
            try self.page([incoming], space: "personal")
        }
        XCTAssertNil(hidden)
        var pending = incoming
        let stale = try await head.arrival(incoming, isCurrent: { pending == incoming }) { _ in
            pending = UUID()
            return try self.page([incoming])
        }
        XCTAssertNil(stale)
    }
}
