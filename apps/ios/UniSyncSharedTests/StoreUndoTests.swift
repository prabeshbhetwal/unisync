// The shared XCTest bundle compiles the app store when the store fixture is enabled.
#if UNISYNC_STORE_TESTS
import Combine
import os
import UIKit
import XCTest

@MainActor
final class StoreUndoTests: XCTestCase {
    func testCurrentDeletionRestoresTheClip() async throws {
        try await exercise(.current)
    }

    func testImmediateUndoWaitsForTheDeletionReceipt() async throws {
        try await exercise(.immediate)
    }

    func testNewerPeerDeletionIsNotRestoredOrReportedAsSuccessful() async throws {
        try await exercise(.superseded)
    }

    private enum Scenario { case current, immediate, superseded }

    func testShelfDetailUndoReturnsOnlyInTheOriginalSpace() async throws {
        try await changeAccess(to: "personal", workSafe: false)
    }

    func testWorkSafeHidesPersonalUndoUntilReturn() async throws {
        try await changeAccess(to: "work", workSafe: true)
    }

    func testHiddenUndoStillExpiresAtTheOriginalDeadline() async throws {
        try await changeAccess(to: "work", workSafe: true, expire: true)
    }

    func testDisabledSpacesIgnoreStaleWorkSafeOnShelfDetail() async throws {
        try await changeAccess(to: "work", workSafe: true, disabled: true)
    }

    func testShelfWorkSafeOverridesStalePersonalScope() async throws {
        try await changeAccess(to: "personal", workSafe: false, shelfWorkSafe: true)
    }

    private func changeAccess(
        to other: String, workSafe: Bool, expire: Bool = false,
        disabled: Bool = false, shelfWorkSafe: Bool = false
    ) async throws {
        let item = PasteItem(text: "Shelf detail")
        let id = item.id.uuidString.lowercased()
        let store = UniSyncStore()
        defer {
            ClipboardFixture.reply.withLock { $0 = nil }
            UniSyncIOSBridge.onEvent = nil
            UIPasteboard.remove(withName: store.copyBoard.name)
        }
        ClipboardFixture.reply.withLock { $0 = { _, _ in nil } }
        store.refresh()
        await store.waitForRefresh()
        XCTAssertEqual(store.workspaceSummary?.scope, "both")

        let start = Date()
        store.deletionTime = { start }
        let original = disabled ? "both" : (workSafe ? "personal" : "work")
        let state = OSAllocatedUnfairLock(initialState: (away: false, firstQuery: true, actions: [String]()))
        let reloaded = XCTestExpectation(description: "Deletion refresh")
        ClipboardFixture.reply.withLock { reply in
            reply = { operation, raw in
                let away = state.withLock { $0.away }
                let current = away ? other : original
                let safe = away ? workSafe : shelfWorkSafe
                let enabled = away || !disabled
                switch operation {
                case "shelf.clip.action":
                    let args = try? JSONSerialization.jsonObject(with: Data(raw.utf8)) as? [String: Any]
                    let action = args?["action"] as? String ?? ""
                    state.withLock { $0.actions.append(action) }
                    XCTAssertFalse(away, "Undo must never reach native code outside the original Space")
                    if action == "undo_delete" {
                        XCTAssertEqual((args?["undo_revision"] as? [String: Any])?["item_id"] as? String, id)
                        return #"{"ok":true,"data":{"action":"undo_delete","affected_count":1,"item_ids":["\#(id)"]}}"#
                    }
                    XCTAssertEqual(action, "delete_for_undo")
                    XCTAssertEqual(args?["expected_scope"] as? String, original)
                    return #"{"ok":true,"data":{"action":"delete_for_undo","affected_count":1,"item_ids":["\#(id)"],"undo_revisions":{"\#(id)":{"item_id":"\#(id)"}}}}"#
                case "workspace.summary":
                    return #"{"ok":true,"data":{"scope":"\#(current)","spaces":\#(enabled),"work_safe":\#(safe),"work_only":false,"unread":0,"offers":0,"requests":0}}"#
                case "shelf.query":
                    if state.withLock({ value in
                        defer { value.firstQuery = false }
                        return value.firstQuery
                    }) { reloaded.fulfill() }
                    return #"{"ok":true,"data":{"items":[],"effective_space":"\#(current)","spaces_enabled":\#(enabled),"work_safe":\#(safe)}}"#
                default:
                    return nil
                }
            }
        }
        let shelf = ShelfSpacesInfo(
            enabled: !disabled, activeScope: workSafe || shelfWorkSafe ? .personal : .work,
            effectiveScope: disabled ? .both : (workSafe || shelfWorkSafe ? .personal : .work),
            workSafe: disabled || shelfWorkSafe
        )
        store.delete(item, shelfSpaces: shelf)
        let result = await XCTWaiter.fulfillment(of: [reloaded], timeout: 10)
        XCTAssertEqual(result, .completed)
        await store.waitForRefresh()
        let deletion = try XCTUnwrap(store.visibleDeleteToast)
        XCTAssertEqual(deletion.expiresAt, start.addingTimeInterval(60))
        XCTAssertEqual(store.pendingDeletes.map(\.id), [item.id])

        state.withLock { $0.away = true }
        store.refresh()
        await store.waitForRefresh()
        XCTAssertEqual(store.workspaceSummary?.scope, other)
        XCTAssertEqual(store.workspaceSummary?.work_safe, workSafe)
        XCTAssertNil(store.visibleDeleteToast)
        XCTAssertTrue(store.pendingDeletes.isEmpty)
        store.undo(deletion)
        await Task.yield()
        XCTAssertNil(store.message)
        XCTAssertEqual(state.withLock { $0.actions }, ["delete_for_undo"])

        state.withLock { $0.away = false }
        if expire { store.deletionTime = { start.addingTimeInterval(60) } }
        store.refresh()
        await store.waitForRefresh()
        XCTAssertEqual(store.workspaceSummary?.scope, original)
        if expire {
            XCTAssertNil(store.visibleDeleteToast)
            XCTAssertTrue(store.pendingDeletes.isEmpty)
            store.undo(deletion)
            await Task.yield()
            XCTAssertEqual(state.withLock { $0.actions }, ["delete_for_undo"])
            return
        }
        XCTAssertEqual(store.visibleDeleteToast?.id, item.id)
        store.dismissDeleteToast()
        let menuAction = try XCTUnwrap(store.pendingDeletes.last)
        XCTAssertEqual(menuAction.expiresAt, deletion.expiresAt)
        let finished = XCTestExpectation(description: "Restored the original removal")
        let subscription = store.$pendingDeletes.first(where: { $0.isEmpty }).sink { _ in finished.fulfill() }
        defer { subscription.cancel() }
        store.undo(menuAction)
        let restored = await XCTWaiter.fulfillment(of: [finished], timeout: 10)
        XCTAssertEqual(restored, .completed)
        await store.waitForRefresh()
        XCTAssertEqual(state.withLock { $0.actions }, ["delete_for_undo", "undo_delete"])
        XCTAssertEqual(store.hapticSuccessCount, 1)
        XCTAssertNil(store.message)
    }

    private func exercise(_ scenario: Scenario) async throws {
        let item = PasteItem(text: "Undo fixture")
        let id = item.id.uuidString.lowercased()
        let store = UniSyncStore()
        let name = store.copyBoard.name
        defer {
            ClipboardFixture.reply.withLock { $0 = nil }
            UniSyncIOSBridge.onEvent = nil
            UIPasteboard.remove(withName: name)
        }
        ClipboardFixture.reply.withLock { $0 = { _, _ in nil } }
        store.refresh()
        await store.waitForRefresh()
        XCTAssertEqual(store.workspaceSummary?.scope, "both")
        store.items = [item]
        store.selected = [item.id]
        store.localOnlyDeletes = true

        let deletionRead = XCTestExpectation(description: "History reload after delete")
        let peer = OSAllocatedUnfairLock(initialState: (actions: [String](), revision: 0))
        ClipboardFixture.reply.withLock { reply in
            reply = { operation, raw in
                if operation == "shelf.query" {
                    let revision = peer.withLock { $0.revision }
                    if revision == 1 { deletionRead.fulfill() }
                    return ClipboardFixture.page(revision == 0 ? [item.id] : [])
                }
                guard operation == "shelf.clip.action",
                      let args = try? JSONSerialization.jsonObject(with: Data(raw.utf8)) as? [String: Any],
                      let action = args["action"] as? String else { return nil }
                let receipt: [String: Any] = [
                    "item_id": id, "space": NSNull(), "change": ["Local": ["deleted_at_ms": 12345]]
                ]
                var data: [String: Any] = ["action": action, "item_ids": [id], "affected_count": 1]
                switch action {
                case "delete_for_undo":
                    XCTAssertEqual(args["item_ids"] as? [String], [id])
                    XCTAssertEqual(args["expected_scope"] as? String, "both")
                    XCTAssertEqual(args["local_only"] as? Bool, true)
                    peer.withLock { $0.actions.append(action); $0.revision = 1 }
                    data["undo_revisions"] = [id: receipt]
                case "undo_delete":
                    XCTAssertEqual(args["item_id"] as? String, id)
                    XCTAssertEqual(args["undo_revision"] as? NSDictionary, receipt as NSDictionary)
                    let restored = peer.withLock { state in
                        state.actions.append(action)
                        guard state.revision == 1 else { return false }
                        state.revision = 0
                        return true
                    }
                    if !restored { data["affected_count"] = 0; data["item_ids"] = [String]() }
                default:
                    XCTFail("Unexpected action \(action)")
                    return nil
                }
                let response = try! JSONSerialization.data(withJSONObject: ["ok": true, "data": data])
                return String(decoding: response, as: UTF8.self)
            }
        }

        store.delete(item)
        let deletion = try XCTUnwrap(store.visibleDeleteToast)
        let finished = XCTestExpectation(description: "Undo resolves the pending deletion")
        let subscription = store.$pendingDeletes.first(where: { $0.isEmpty }).sink { _ in finished.fulfill() }
        defer { subscription.cancel() }

        // No suspension before immediate Undo. The main-actor delete task cannot have started yet.
        if scenario != .immediate {
            let read = await XCTWaiter.fulfillment(of: [deletionRead], timeout: 10)
            XCTAssertEqual(read, .completed)
            await store.waitForRefresh()
            if scenario == .superseded { peer.withLock { $0.revision = 2 } }
        }
        store.undo(deletion)
        let result = await XCTWaiter.fulfillment(of: [finished], timeout: 10)
        XCTAssertEqual(result, .completed)
        await store.waitForRefresh()
        XCTAssertEqual(peer.withLock { $0.actions }, ["delete_for_undo", "undo_delete"])
        XCTAssertNil(store.visibleDeleteToast)
        if scenario == .superseded {
            XCTAssertEqual(peer.withLock { $0.revision }, 2)
            XCTAssertTrue(store.items.isEmpty)
            XCTAssertNotNil(store.message)
            XCTAssertNil(store.statusToast)
            XCTAssertEqual(store.hapticSuccessCount, 0)
        } else {
            XCTAssertEqual(store.items.map(\.id), [item.id])
            XCTAssertNil(store.message)
            XCTAssertEqual(store.hapticSuccessCount, 1)
        }
    }
}
#endif
