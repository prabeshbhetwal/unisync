import Combine
import os
import UIKit
import XCTest

// Stub only the native transport. The store, its tasks and its pasteboard writes are real.
enum ClipboardFixture {
    typealias Reply = @Sendable (String, String) -> String?
    static let reply = OSAllocatedUnfairLock<Reply?>(initialState: nil)

    static func request(_ operation: String, _ arguments: String) -> String {
        guard let handler = reply.withLock({ $0 }) else { return #"{"ok":false,"error":"Native engine unavailable"}"# }
        if let response = handler(operation, arguments) { return response }
        switch operation {
        case "workspace.visible": return #"{"ok":true,"data":{"visible":true}}"#
        case "workspace.summary":
            return #"{"ok":true,"data":{"scope":"both","spaces":false,"work_safe":false,"work_only":false,"unread":0,"offers":0,"requests":0}}"#
        case "policy":
            return #"{"ok":true,"data":{"local":{"mode":"text_only","limit_bytes":0},"effective":{"mode":"text_only","limit_bytes":0},"uses_shared":false}}"#
        case "shelf.query": return page([])
        case "text": return #"{"ok":true,"data":{"text":"Fixture"}}"#
        case "burn": return #"{"ok":true,"data":{"consumed":true,"burned":true}}"#
        case "consume": return #"{"ok":true,"data":{"consumed":true,"burned":false}}"#
        default: return #"{"ok":false,"error":"Unavailable"}"#
        }
    }

    static func page(_ ids: [UUID], pinned: Bool = false, image: UUID? = nil) -> String {
        let rows: [[String: Any]] = ids.map { id in
            ["id": id.uuidString, "created_ms": 1000, "origin_device_name": "Synthetic",
             "primary_type": id == image ? "Image" : "Text", "preview_text": "Fixture", "tags": [], "is_code_snippet": false,
             "is_pinned": pinned, "total_size_bytes": 7, "blob_cached": true]
        }
        var data: [String: Any] = ["items": rows, "effective_space": "both", "spaces_enabled": false, "work_safe": false]
        if pinned { data["next_cursor"] = "next" }
        return String(decoding: try! JSONSerialization.data(withJSONObject: ["ok": true, "data": data]), as: UTF8.self)
    }
}

private final class PausedCall: Sendable {
    private let entered = XCTestExpectation(description: "Native request started")
    private let release = XCTestExpectation(description: "Native request can finish")

    func pause() {
        entered.fulfill()
        XCTAssertEqual(XCTWaiter.wait(for: [release], timeout: 15), .completed)
    }

    func wait() async {
        let result = await XCTWaiter.fulfillment(of: [entered], timeout: 10)
        XCTAssertEqual(result, .completed)
    }

    func resume() { release.fulfill() }
}

@MainActor
final class ClipboardStoreTests: XCTestCase {
    private let code = PasteItem(text: "123-456", otpInfo: OtpInfo(code: "123-456"), expiresAtMs: 4_000_000_000_000)

    private func store(reply: @escaping ClipboardFixture.Reply = { _, _ in nil }) -> UniSyncStore {
        ClipboardFixture.reply.withLock { $0 = reply }
        let store = UniSyncStore()
        let name = store.copyBoard.name
        addTeardownBlock { @MainActor in
            ClipboardFixture.reply.withLock { $0 = nil }
            UniSyncIOSBridge.onEvent = nil
            UIPasteboard.remove(withName: name)
        }
        store.otpConfig.burnAfterPaste = true
        return store
    }

    func testReadingTheOpenPairingRequestForgetsOneThatEnded() async {
        let ended = OSAllocatedUnfairLock(initialState: false)
        let store = store { operation, _ in
            guard operation == "status" else { return nil }
            let pairing = ended.withLock { $0 } ? "null" : """
            {"request_id":"a","device_name":"Mac","platform":"macOS","verification_code":"123456",\
            "incoming":true,"approved":false,"expires_at_ms":4000000000000}
            """
            return #"{"ok":true,"data":{"circle_epoch":0,"peers":[],"nearby_pairing":"# + pairing + "}}"
        }
        let open = await store.readNearbyPairing()
        XCTAssertEqual(open?.request_id, "a")
        XCTAssertEqual(open?.expires_at_ms, 4_000_000_000_000)
        ended.withLock { $0 = true }
        let after = await store.readNearbyPairing()
        XCTAssertNil(after)
        XCTAssertNil(store.nearbyPairing)
    }

    /// The older read answers last, with a request that the newer read already knows has ended.
    func testAnOutOfDateStatusNeverBringsAPairingRequestBack() async {
        let reads = OSAllocatedUnfairLock(initialState: 0)
        let newerIsDone = DispatchSemaphore(value: 0)
        let store = store { operation, _ in
            guard operation == "status" else { return nil }
            let read = reads.withLock { $0 += 1; return $0 }
            if read == 1 { newerIsDone.wait() }
            let pairing = read == 1 ? #"""
            {"request_id":"a","device_name":"Mac","platform":"macOS","verification_code":"123456",\#
            "incoming":true,"approved":false,"expires_at_ms":4000000000000}
            """# : "null"
            return #"{"ok":true,"data":{"circle_epoch":0,"peers":[],"nearby_pairing":"# + pairing + "}}"
        }
        var published: [String?] = []
        let watch = store.$nearbyPairing.sink { published.append($0?.request_id) }
        defer { watch.cancel() }
        let older = Task { await store.readNearbyPairing() }
        while reads.withLock({ $0 }) < 1 { await Task.yield() }
        let newer = await store.readNearbyPairing()
        XCTAssertNil(newer)
        newerIsDone.signal()
        let answer = await older.value
        XCTAssertNil(answer)
        XCTAssertNil(store.nearbyPairing)
        XCTAssertFalse(published.contains("a"))
    }

    func testOnlyTheLatestToolOpensAndOnlyOnceTheScreenIsStill() async throws {
        var changing = true
        let older = Task { await WorkspaceShortcuts.whenScreenSettles(.shelf) { changing } }
        try await Task.sleep(for: .milliseconds(60))
        older.cancel()
        let newer = Task { await WorkspaceShortcuts.whenScreenSettles(.members) { changing } }
        var opened: WorkspaceTool?
        let open = Task { opened = await newer.value }
        try await Task.sleep(for: .milliseconds(2500))
        XCTAssertNil(opened, "A long animation must not let the sheet open early")
        changing = false
        await open.value
        XCTAssertEqual(opened, .members)
        let dropped = await older.value
        XCTAssertNil(dropped)
    }

    func testSupersededShelfCopyBeforeDispatchIsSilent() async {
        let store = store()
        let clip = ShelfClip(id: code.id.uuidString, originDeviceId: "fixture", originDeviceName: "Fixture",
                             createdMs: 1, previewText: "123456", otpInfo: code.otpInfo)
        let controller = QuickShelfController { operation, args in
            store.copy(PasteItem(text: "Newer"))
            return try await MobileWorkspace.request(operation, args)
        }
        store.startCopy { _, _ in
            await controller.copyToClipboard(clip, mode: .default, burnOtp: true) { _ in
                XCTFail("Cancelled copy reached the clipboard")
                return false
            }
        }
        await store.pendingCopy?.value
        await store.pendingCopy?.value
        XCTAssertNil(controller.errorMessage)
        XCTAssertEqual(store.copyBoard.string, "Fixture")
    }

    func testSuccessfulShelfWriteStillBurnsAfterNewCopy() async {
        let store = store { operation, _ in
            if operation == "shelf.clip.action" {
                return #"{"ok":true,"data":{"ok":true,"action":"burn_otp","affected_count":1,"item_ids":[]}}"#
            }
            return nil
        }
        let clip = ShelfClip(id: code.id.uuidString, originDeviceId: "fixture", originDeviceName: "Fixture",
                             createdMs: 1, previewText: "123456", otpInfo: code.otpInfo)
        let controller = QuickShelfController { operation, args in
            if operation == "shelf.clip.copy" {
                return ["copied": true, "item_id": clip.id, "text": "123456", "sensitive": true]
            }
            return try await MobileWorkspace.request(operation, args)
        }
        store.startCopy { store, _ in
            let copied = await controller.copyToClipboard(clip, mode: .default, burnOtp: true) { response in
                guard store.writePreparedText(response.text) else { return false }
                store.copy(PasteItem(text: "Newer"))
                return true
            }
            XCTAssertTrue(copied)
        }
        await store.pendingCopy?.value
        await store.pendingCopy?.value
        XCTAssertNil(controller.errorMessage)
        XCTAssertNotNil(controller.noticeMessage)
        XCTAssertEqual(store.copyBoard.string, "Fixture")
    }

    func testInboxCopyCannotOvertakeNewerManualCopy() async {
        let store = store()
        let loading = PausedCall()
        var finished = false
        let inbox = TeamInboxView.startAction(in: store, copying: true, finish: { finished = true }) {
            await NativeCalls.run { loading.pause() }
            guard !Task.isCancelled else { return }
            store.writeInboxClipboard(Data("Older".utf8), typeIdentifier: "public.utf8-plain-text", sensitive: true)
        }
        await loading.wait()
        store.copy(PasteItem(text: "Newer"))
        await store.pendingCopy?.value
        loading.resume()
        await inbox.value
        XCTAssertTrue(inbox.isCancelled)
        XCTAssertTrue(finished)
        XCTAssertEqual(store.copyBoard.string, "Fixture")
        XCTAssertEqual(store.hapticSuccessCount, 1)
    }

    func testInboxWriteUsesTheStorePasteboardAndKeepsItsTaskAlive() async {
        let store = store()
        let inbox = TeamInboxView.startAction(in: store, copying: true) {
            store.writeInboxClipboard(Data("Inbox".utf8), typeIdentifier: "public.utf8-plain-text", sensitive: true)
            XCTAssertFalse(Task.isCancelled)
        }
        await inbox.value
        XCTAssertEqual(store.copyBoard.string, "Inbox")
        XCTAssertTrue(store.copyBoard.types.contains("org.nspasteboard.ConcealedType"))
    }

    func testForegroundClipboardChangeSupersedesSlowCopy() async {
        let loading = PausedCall()
        let store = store { operation, _ in
            if operation == "text" { loading.pause() }
            return nil
        }
        store.observePasteboardRevisionOnForeground()
        store.copy(PasteItem(text: "Older"))
        await loading.wait()
        store.copyBoard.string = "Other app"
        store.observePasteboardRevisionOnForeground()
        loading.resume()
        await store.pendingCopy?.value
        XCTAssertEqual(store.copyBoard.string, "Other app")
        XCTAssertEqual(store.hapticSuccessCount, 0)
    }

    func testSelectionCannotRecopyCodeDuringBurn() async {
        let burn = PausedCall()
        let deleted = OSAllocatedUnfairLock(initialState: false)
        let store = store { operation, _ in
            if operation == "burn" {
                deleted.withLock { $0 = true }
                burn.pause()
            }
            if operation == "workspace.visible", deleted.withLock({ $0 }) { return #"{"ok":true,"data":{"visible":false}}"# }
            return nil
        }
        store.items = [code]
        store.selected = [code.id]
        store.copyOtp(code)
        await burn.wait()
        let first = store.pendingCopy
        store.copySelected()
        XCTAssertEqual(store.pendingCopy, first)
        burn.resume()
        await first?.value
        await store.pendingCopy?.value
        await store.waitForRefresh()
        XCTAssertNil(store.message)
        XCTAssertEqual(store.hapticSuccessCount, 1)
    }

    func testSelectCopyConsumesCodeAfterWriting() async {
        let burn = PausedCall()
        let store = store { operation, _ in
            if operation == "burn" { burn.pause() }
            return nil
        }
        store.items = [code]
        store.selected = [code.id]
        store.copySelected()
        await burn.wait()
        XCTAssertEqual(store.copyBoard.string, "123456")
        XCTAssertTrue(store.selected.isEmpty)
        burn.resume()
        await store.pendingCopy?.value
        await store.waitForRefresh()
        XCTAssertTrue(store.items.isEmpty)
    }

    func testNewManualCopyCancelsCodeWaitingForVisibility() async {
        let visibility = PausedCall()
        let store = store { [id = code.id.uuidString] operation, args in
            if operation == "workspace.visible", args.contains(id) { visibility.pause() }
            return nil
        }
        store.copyOtp(code)
        await visibility.wait()
        let older = store.pendingCopy
        store.copy(PasteItem(text: "Fixture"))
        await store.pendingCopy?.value
        visibility.resume()
        await older?.value
        XCTAssertEqual(older?.isCancelled, true)
        XCTAssertEqual(store.copyBoard.string, "Fixture")
        XCTAssertEqual(store.hapticSuccessCount, 1)
    }

    func testDelayedDetailCopyCannotOverwriteBurnedCode() async {
        let loading = PausedCall()
        let store = store { operation, _ in
            if operation == "text" { loading.pause() }
            return nil
        }
        var closed = false
        store.copyDerivedText("Pretty JSON", from: PasteItem(text: "{}"), toast: "Copied", promote: true) {
            closed = true
        }
        await loading.wait()
        let older = store.pendingCopy
        store.copyOtp(code)
        await store.pendingCopy?.value
        loading.resume()
        await older?.value
        await store.waitForRefresh()
        XCTAssertEqual(older?.isCancelled, true)
        XCTAssertEqual(store.copyBoard.string, "123456")
        XCTAssertFalse(closed)
    }

    func testDetailCopyClosesSheetOnFailure() async {
        let store = store { operation, _ in
            operation == "workspace.visible" ? #"{"ok":true,"data":{"visible":false}}"# : nil
        }
        var closed = false
        store.copyDerivedText("OCR", from: PasteItem(type: .image, text: "Photo"), toast: "Copied", promote: false) {
            closed = true
        }
        await store.pendingCopy?.value
        XCTAssertTrue(closed)
        XCTAssertNil(store.copyBoard.string)
    }

    func testNativeArrivalBeyondFirstPageReachesPasteboard() async {
        let incoming = UUID()
        let pins = (0..<200).map { _ in UUID() }
        let store = store { operation, args in
            guard operation == "shelf.query" else { return nil }
            return args.contains("next") ? ClipboardFixture.page([incoming]) : ClipboardFixture.page(pins, pinned: true)
        }
        UniSyncIOSBridge.onEvent?(.remotePaste(incoming))
        await store.waitForRefresh()
        await store.pendingCopy?.value
        XCTAssertEqual(store.items.map(\.id), pins)
        XCTAssertEqual(store.arrival?.item.id, incoming)
        XCTAssertEqual(store.copyBoard.string, "Fixture")
    }

    func testSecondTapDuringBurnDoesNotReportUnavailableCode() async {
        let burn = PausedCall()
        let deleted = OSAllocatedUnfairLock(initialState: false)
        let store = store { operation, _ in
            if operation == "burn" {
                deleted.withLock { $0 = true }
                burn.pause()
            }
            if operation == "workspace.visible", deleted.withLock({ $0 }) {
                return #"{"ok":true,"data":{"visible":false}}"#
            }
            return nil
        }
        store.copyOtp(code)
        await burn.wait()
        let first = store.pendingCopy
        store.copyOtp(code)
        burn.resume()
        await first?.value
        await store.pendingCopy?.value
        await store.waitForRefresh()
        XCTAssertNil(store.message)
        XCTAssertEqual(store.copyBoard.string, "123456")
        XCTAssertEqual(store.hapticSuccessCount, 1)
    }

    func testImageArrivalDoesNotCancelTextAlreadyLoading() async {
        let text = UUID(), image = UUID()
        let loading = PausedCall()
        let store = store { operation, _ in
            if operation == "shelf.query" {
                return ClipboardFixture.page([text, image], image: image)
            }
            if operation == "text" { loading.pause() }
            return nil
        }
        UniSyncIOSBridge.onEvent?(.remotePaste(text))
        await loading.wait()
        let first = store.pendingCopy
        UniSyncIOSBridge.onEvent?(.remotePaste(image))
        loading.resume()
        await first?.value
        await store.waitForRefresh()
        XCTAssertEqual(store.arrival?.item.id, image)
        XCTAssertEqual(store.copyBoard.string, "Fixture")
    }

    func testNewerRemoteTextStillSupersedesOlderText() async {
        let first = UUID(), next = UUID()
        let loading = PausedCall()
        let store = store { operation, args in
            if operation == "shelf.query" { return ClipboardFixture.page([first, next]) }
            if operation == "text" {
                if args == first.uuidString { loading.pause() }
                else { return #"{"ok":true,"data":{"text":"Newer"}}"# }
            }
            return nil
        }
        UniSyncIOSBridge.onEvent?(.remotePaste(first))
        await loading.wait()
        let older = store.pendingCopy
        UniSyncIOSBridge.onEvent?(.remotePaste(next))
        await store.waitForRefresh()
        await store.pendingCopy?.value
        loading.resume()
        await older?.value
        XCTAssertEqual(older?.isCancelled, true)
        XCTAssertEqual(store.copyBoard.string, "Newer")
    }

    func testFailedCodeCopyRefreshesRemovedClip() async {
        let store = store { operation, _ in
            operation == "workspace.visible" ? #"{"ok":true,"data":{"visible":false}}"# : nil
        }
        store.items = [code]
        store.copyOtp(code)
        await store.pendingCopy?.value
        await store.waitForRefresh()
        XCTAssertTrue(store.items.isEmpty)
        XCTAssertNotNil(store.message)
        XCTAssertNil(store.copyBoard.string)
    }
}
