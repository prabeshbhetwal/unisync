import XCTest
import SwiftUI

final class MobileOverhaulTests: XCTestCase {
    private func team(_ id: String, count: Int = 3) -> ShareTeam {
        let members = (0..<count).map { ShareTeam.Member(id: "p\($0)", name: "Person \($0)", isSelf: false) }
        return ShareTeam(id: id, name: id, members: members + [.init(id: "me", name: "Me", isSelf: true)])
    }

    func testAll64MemberCombinationsWithOverlappingUserIDs() throws {
        let teams = [team("a"), team("b")]
        for mask in 0..<64 {
            var draft = MultiTeamShareState(destination: .teams)
            for bit in 0..<6 where mask & (1 << bit) != 0 {
                draft.toggle("p\(bit % 3)", in: teams[bit / 3])
            }
            XCTAssertEqual(draft.recipientCount, mask.nonzeroBitCount)
            let build = { try draft.dispatchArguments(teams: teams, ids: ["i"], versions: ["i": "v"]) }
            if mask == 0 {
                XCTAssertThrowsError(try build())
                continue
            }
            let args = try build()
            XCTAssertTrue(JSONSerialization.isValidJSONObject(args))
            let targets = try XCTUnwrap(args["team_targets"] as? [[String: Any]])
            XCTAssertEqual(targets.count, draft.selected.count)
            for index in 0..<2 {
                let expected = (0..<3).filter { mask & (1 << (index * 3 + $0)) != 0 }.map { "p\($0)" }
                let target = targets.first { $0["team_id"] as? String == teams[index].id }
                XCTAssertEqual(target?["recipient_user_ids"] as? [String] ?? [], expected)
                XCTAssertNil(target?["all_members"])
            }
        }
    }

    func testMixedWholeAndIndividualTargetsAndToggleOff() throws {
        let a = team("a"), b = team("b")
        var draft = MultiTeamShareState(destination: .teams)
        draft.toggleWhole(a)
        draft.toggle("p1", in: b)
        draft.toggle("me", in: b)
        XCTAssertEqual(draft.recipientCount, 4)
        let args = try draft.dispatchArguments(teams: [a, b], ids: ["i"], versions: ["i": "r"])
        let targets = try XCTUnwrap(args["team_targets"] as? [[String: Any]])
        XCTAssertEqual(targets[0]["all_members"] as? Bool, true)
        XCTAssertNil(targets[0]["recipient_user_ids"])
        XCTAssertEqual(targets[1]["recipient_user_ids"] as? [String], ["p1"])
        draft.toggle("p2", in: a)
        XCTAssertFalse(draft.wholeTeams.contains(a.id))
        XCTAssertEqual(draft.selected[a.id], ["p0", "p1"])
        draft.toggleWhole(b)
        draft.toggleWhole(b)
        XCTAssertNil(draft.selected[b.id])
        XCTAssertEqual(draft.recipientCount, 2)
    }

    func testRefreshPrunesUnavailableRecipientsWithoutAddingNewMembers() throws {
        var draft = MultiTeamShareState(destination: .teams)
        draft.expanded = ["removed", "changed"]
        draft.toggleWhole(team("removed"))
        draft.toggleWhole(team("changed", count: 1))
        draft.toggleWhole(team("unchanged"))
        draft.toggle("p0", in: team("partial"))
        draft.toggle("p2", in: team("partial"))
        draft.toggle("p2", in: team("empty"))
        let current = [team("changed"), team("unchanged"), team("partial", count: 2), team("empty", count: 1)]
        draft.prune(against: current)
        XCTAssertEqual(draft.expanded, ["changed"])
        XCTAssertEqual(draft.selected, ["changed": ["p0"], "unchanged": ["p0", "p1", "p2"], "partial": ["p0"]])
        XCTAssertEqual(draft.wholeTeams, ["unchanged"])
        XCTAssertNoThrow(try draft.dispatchArguments(teams: current, ids: ["i"], versions: ["i": "v"]))
        draft.prune(against: [])
        XCTAssertTrue(draft.selected.isEmpty)
        XCTAssertTrue(draft.wholeTeams.isEmpty)
    }

    func testRejectUnreviewedMissingOrChangedSelections() {
        let a = team("a")
        var draft = MultiTeamShareState(destination: .teams)
        draft.toggleWhole(a)
        XCTAssertThrowsError(try draft.dispatchArguments(teams: [a], ids: ["i"], versions: [:]))
        XCTAssertThrowsError(try draft.dispatchArguments(teams: [a], ids: ["i"], versions: ["i": ""]))
        XCTAssertThrowsError(try draft.dispatchArguments(teams: [a], ids: ["i", "i"], versions: ["i": "v"]))
        XCTAssertThrowsError(try draft.dispatchArguments(teams: [team("a", count: 4)], ids: ["i"], versions: ["i": "v"]))
        XCTAssertThrowsError(try draft.dispatchArguments(teams: [], ids: ["i"], versions: ["i": "v"]))
        draft.destination = .clipboard
        XCTAssertThrowsError(try draft.dispatchArguments(teams: [a], ids: ["i"], versions: ["i": "v"]))
    }

    func testDraftIsolationAndTicketedMetadata() throws {
        var draft = MultiTeamShareState()
        draft.clipboardDescription = "personal-only"
        draft.tagText = "private, docs"
        draft.destination = .circle
        draft.circleNote = "device-only"
        draft.devices = ["mac"]
        draft.destination = .teams
        draft.teamMessage = "  project  "
        draft.undoSeconds = 10
        draft.toggleWhole(team("a"))
        let args = try draft.dispatchArguments(teams: [team("a")], ids: ["1","2"], versions: ["1":"r","2":"s"])
        XCTAssertEqual(Set(args.keys), ["team_targets","item_ids","review_versions","message","undo_delay_secs","shield_policy"])
        draft.teamSpace = "personal"
        let personal = try draft.dispatchArguments(teams: [team("a")], ids: ["1"], versions: ["1":"r"])
        XCTAssertEqual(personal["target_space"] as? String, "personal")
        XCTAssertEqual(args["message"] as? String, "project")
        XCTAssertEqual(args["undo_delay_secs"] as? Int, 10)
        XCTAssertEqual(args["item_ids"] as? [String], ["1","2"])
        XCTAssertEqual(args["review_versions"] as? [String:String], ["1":"r","2":"s"])
        draft.destination = .circle
        XCTAssertEqual(draft.circleNote, "device-only")
        draft.destination = .clipboard
        XCTAssertEqual(draft.tags, ["private", "docs"])
        let item = UUID(), ticket = UUID()
        let metadata = draft.metadataArguments(id: item, ticket: ticket)
        XCTAssertEqual(metadata as? [String: String], [
            "item_id": item.uuidString, "ticket": ticket.uuidString, "description": "personal-only"])
        draft.clipboardDescription = " "
        XCTAssertTrue(draft.metadataArguments(id: item, ticket: ticket)["description"] is NSNull)
        XCTAssertEqual(draft.teamMessage, "  project  ")
    }

    func testQueueIsolationAndTextTransferBytes() throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: root) }
        let content = [SharedAttachmentItem(kind: .text, text: "Résumé 🌱")]
        let circle = SharedQueueEntry(destination: .directTransfer, note: "note", clipboardDescription: "private", items: content)
        let clipboard = SharedQueueEntry(note: "note", clipboardDescription: "private", items: content)
        let encoded = try JSONEncoder().encode(clipboard)
        XCTAssertNil(clipboard.note)
        XCTAssertEqual(try JSONDecoder().decode(SharedQueueEntry.self, from: encoded).clipboardDescription, "private")
        XCTAssertNil(circle.clipboardDescription)
        XCTAssertFalse(String(decoding: try JSONEncoder().encode(circle), as: UTF8.self).contains("private"))
        var staged = circle
        staged.items = try SharedImportQueue.stageTextTransfers(circle, overrideRoot: root)
        let urls = try SharedNativeCapture.resolveDirectTransferFiles(for: staged, overrideRoot: root)
        XCTAssertEqual(try Data(contentsOf: XCTUnwrap(urls.first)), Data("Résumé 🌱".utf8))
        XCTAssertEqual(try SharedImportQueue.stageTextTransfers(clipboard, overrideRoot: root), content)
    }

    func testPendingUndoAndPartialResultsAreNotDelivery() throws {
        for (state, expected) in [("pending", MultiTeamSubmission.pending("u")), ("submitting", .submitting("u")), ("cancelled", .cancelled)] {
            XCTAssertEqual(try MultiTeamSubmission(["state": state, "undo_id": "u"], expectedTeams: ["a"], undoID: "u"), expected)
        }
        XCTAssertThrowsError(try MultiTeamSubmission(["state": "pending", "undo_id": "x"], expectedTeams: ["a"], undoID: "u"))
        let completed: [String: Any] = ["state": "complete", "results": [
            ["team_id":"a", "submitted":true, "receipt":["id": "receipt"], "error":NSNull()],
            ["team_id":"b", "submitted":false, "receipt":NSNull(), "error":"declined"]
        ]]
        guard case .complete(let results) = try MultiTeamSubmission(completed, expectedTeams: ["a","b"]) else {
            return XCTFail("Missing results")
        }
        XCTAssertTrue(results[0].submitted)
        XCTAssertFalse(results[1].submitted)
        XCTAssertEqual(results[1].error, "declined")
        XCTAssertThrowsError(try MultiTeamSubmission(completed, expectedTeams: ["a","b","c"]))
    }

    @MainActor
    func testBridgeSequenceReviewSubmitPollAndConfirmCancellation() async throws {
        let directory: [String: Any] = ["teams": [
            ["id": "a", "name": "A", "members": [
                ["id": "me", "name": "Local", "isSelf": true],
                ["id": "p0", "name": "Remote", "isSelf": false]
            ]]
        ]]
        let (polls, signal) = AsyncStream.makeStream(of: Void.self)
        var calls: [String] = []
        let delivery = MultiTeamDelivery { operation, args in
            calls.append(operation)
            switch operation {
            case "dispatch.clips":
                XCTAssertEqual(args["ids"] as? [String], ["i"])
                return ["clips": [["id": "i", "review_version": "version1", "is_otp": false,
                                    "blob_cached": true, "availability": "local_cached"]]]
            case "teams.state": return directory
            case "dispatch.sendMultiTeam":
                XCTAssertEqual(args["review_versions"] as? [String: String], ["i": "version1"])
                return ["state": "pending", "undo_id": "ticket"]
            case "dispatch.multiTeamResult":
                signal.yield(())
                XCTAssertEqual(args as? [String: String], ["undo_id": "ticket"])
                return ["state": "pending", "undo_id": "ticket"]
            case "dispatch.undoMultiTeam":
                XCTAssertEqual(args as? [String: String], ["undo_id": "ticket"])
                return ["state": "cancelled", "undo_id": "ticket"]
            default: throw SharedBridgeError(message: "Unexpected operation")
            }
        }
        let versions = try await delivery.review(["i"])
        var draft = MultiTeamShareState(destination: .teams)
        draft.toggleWhole(team("a", count: 1))
        let task = Task {
            defer { signal.finish() }
            return try await delivery.send(draft, ids: ["i"], versions: versions)
        }
        defer { task.cancel() }
        var iterator = polls.makeAsyncIterator()
        guard await iterator.next() != nil else { return XCTFail("Send ended before polling") }
        XCTAssertTrue(delivery.undoAvailable)
        delivery.undo()
        delivery.undo()
        let result = try await task.value
        XCTAssertEqual(result, "Team send cancelled.")
        XCTAssertEqual(calls.filter { $0 == "dispatch.undoMultiTeam" }.count, 1)
        XCTAssertEqual(calls.filter { $0 == "dispatch.sendMultiTeam" }.count, 1)
        XCTAssertFalse(delivery.undoAvailable)
    }

    @MainActor
    func testSubmittingIsNotCancellableAndCompletionDoesNotClaimDelivery() async throws {
        let (polling, signal) = AsyncStream.makeStream(of: CheckedContinuation<Void, Never>.self)
        let delivery = MultiTeamDelivery { operation, _ in
            switch operation {
            case "teams.state":
                return ["teams":[["id":"a", "name":"Alpha", "members":[
                    ["id":"me", "name":"Local", "isSelf":true],
                    ["id":"p0", "name":"Other", "isSelf":false]]]]]
            case "dispatch.sendMultiTeam": return ["state":"submitting", "undo_id":"u"]
            case "dispatch.multiTeamResult":
                await withCheckedContinuation { signal.yield($0) }
                return ["state":"complete", "results":[["team_id":"a", "submitted":true, "error":" \n "]]]
            default: throw SharedBridgeError(message: "Unexpected operation")
            }
        }
        var draft = MultiTeamShareState(destination: .teams)
        draft.toggleWhole(team("a", count: 1))
        let task = Task {
            defer { signal.finish() }
            return try await delivery.send(draft, ids: ["i"], versions: ["i":"v"])
        }
        var iterator = polling.makeAsyncIterator()
        guard let resume = await iterator.next() else { return XCTFail("Never polled a submitting send") }
        XCTAssertFalse(delivery.undoAvailable)
        delivery.undo()
        resume.resume()
        let result = try await task.value
        XCTAssertEqual(result, "Alpha · Submitted")
    }

    @MainActor
    func testProtectedClipFailsBeforeSending() async {
        let delivery = MultiTeamDelivery { _, _ in
            ["clips":[["id":"i", "review_version":"sensitive", "is_otp":true]]]
        }
        do {
            _ = try await delivery.review(["i"])
            XCTFail("An OTP must not be shared as a normal clip.")
        } catch { XCTAssertTrue(error is SharedBridgeError) }
    }

    private func snapshot(scopes: [String] = ["startup", "hotkeys", "work_safe", "sync_policy"],
                          online: Bool = true, seen: Int = 123, platform: String = "linux") -> [String: Any] {
        ["host_device_id":"d", "host_name":"Desk", "platform":platform, "display_session":"wayland",
         "online":online, "last_seen_ms":seen, "authorized":true, "granted_scopes":scopes,
         "startup_enabled":false, "hotkey_preset":"default", "available_hotkey_presets":["default","vim"],
         "work_safe":true, "auto_sync":false, "incoming_mode":"size_limit", "limit_bytes":2048,
         "local_only_statuses":[["capability":"os_accessibility", "enabled":true],
                                ["capability":"backup_passphrase", "enabled":NSNull()]]]
    }

    private func host(_ value: Any, online: Bool = true, authorized: Bool = true) throws -> RemoteComputer {
        let json: [String: Any] = ["hosts":[["device_id":"d", "host_name":"Desk", "platform":"linux",
            "online":online, "authorized":authorized, "last_seen_ms":123, "snapshot":value]]]
        let list = try JSONDecoder().decode(RemoteComputer.ListResponse.self, from: JSONSerialization.data(withJSONObject: json))
        return try XCTUnwrap(list.hosts.first)
    }

    private func response(_ value: Any, status: String = "confirmed", id: String = "d") throws -> RemoteComputer.Response {
        let json: [String:Any] = ["request_id":"r", "host_device_id":id, "snapshot":value, "message":"Response", "status":status]
        return try JSONDecoder().decode(RemoteComputer.Response.self, from: JSONSerialization.data(withJSONObject: json))
    }

    func testUnknownHostLastSeenDoesNotDiscardOtherComputers() throws {
        let hosts: [[String: Any]] = [
            ["device_id":"unseen", "host_name":"New", "platform":"macos", "online":false,
             "authorized":false, "last_seen_ms":NSNull(), "snapshot":NSNull()],
            ["device_id":"known", "host_name":"Known", "platform":"windows", "online":false,
             "authorized":false, "last_seen_ms":12000, "snapshot":NSNull()],
            ["device_id":"d", "host_name":"Desk", "platform":"linux", "online":true,
             "authorized":true, "last_seen_ms":NSNull(), "snapshot":snapshot(seen: 34000)]
        ]
        let list = try JSONDecoder().decode(RemoteComputer.ListResponse.self,
            from: JSONSerialization.data(withJSONObject: ["hosts": hosts]))
        XCTAssertEqual(list.hosts.map(\.id), ["unseen", "known", "d"])
        XCTAssertEqual(list.hosts.map(\.lastSeenDate), [nil, Date(timeIntervalSince1970: 12), Date(timeIntervalSince1970: 34)])
        XCTAssertFalse(list.hosts[0].canEdit)
    }

    func testCustomHotkeysAllowOnlyGrantedAdvertisedReplacements() throws {
        var data = snapshot(scopes: ["hotkeys"])
        data["hotkey_preset"] = NSNull()
        let custom = try host(data)
        let settings = try XCTUnwrap(custom.validSnapshot)
        XCTAssertNil(settings.selectedHotkeyPreset)
        XCTAssertEqual(settings.selectableHotkeyPresets, ["default", "vim"])
        XCTAssertEqual(ComputerChange.hotkey("vim").arguments(for: custom)?["value"] as? String, "vim")
        XCTAssertNil(ComputerChange.hotkey("custom").arguments(for: custom))
        data["hotkey_preset"] = "obsolete"
        XCTAssertNil(try host(data).validSnapshot?.selectedHotkeyPreset)
        data["available_hotkey_presets"] = [String]()
        XCTAssertEqual(try host(data).validSnapshot?.selectableHotkeyPresets, [])
        let denied = try host(snapshot(scopes: ["startup"]))
        XCTAssertEqual(denied.validSnapshot?.selectableHotkeyPresets, [])
        XCTAssertNil(ComputerChange.hotkey("vim").arguments(for: denied))
        XCTAssertEqual(try host(snapshot()).validSnapshot?.selectedHotkeyPreset, "default")
    }

    func testIncomingPolicyWireBoundaries() throws {
        let computer = try host(snapshot())
        let maxBytes: UInt64 = 9_007_199_254_740_991
        func value(_ mode: ClipboardDownloadMode, _ bytes: UInt64) -> [String: Any]? {
            ComputerChange.incoming(mode, bytes).arguments(for: computer)?["value"] as? [String: Any]
        }
        for mode in [ClipboardDownloadMode.off, .textOnly] {
            for bytes in [0, maxBytes] {
                let policy = try XCTUnwrap(value(mode, bytes))
                XCTAssertEqual(policy["mode"] as? String, mode.rawValue)
                XCTAssertEqual(policy["limit_bytes"] as? UInt64, 0)
            }
        }
        XCTAssertNil(value(.sizeLimit, 0))
        XCTAssertNil(value(.sizeLimit, maxBytes + 1))
        for bytes in [1, maxBytes] {
            XCTAssertEqual(value(.sizeLimit, bytes)?["limit_bytes"] as? UInt64, bytes)
        }
        XCTAssertFalse(ClipboardDownloadPolicy(mode: .sizeLimit, limitBytes: maxBytes + 1).isValid)
        XCTAssertTrue(ClipboardDownloadPolicy(mode: .sizeLimit, limitBytes: maxBytes).isUnlimited)
    }

    func testOmittedDisplaySessionKeepsSnapshotReadable() throws {
        var state = snapshot()
        state.removeValue(forKey: "display_session")
        let decoded = try XCTUnwrap(host(state).validSnapshot)
        XCTAssertNil(decoded.display_session)
        XCTAssertEqual(decoded.host_name, "Desk")
    }

    func testUnknownPlatformsAndSessionsKeepTheDirectoryReadable() throws {
        for session: Any in [NSNull(), "future"] as [Any] {
            var state = snapshot()
            state["display_session"] = session
            XCTAssertEqual(try host(state).validSnapshot?.display_session, .unknown)
        }
        let hosts: [[String: Any]] = ["future", "linux"].map { platform in
            ["device_id": "d", "host_name": "Desk", "platform": platform, "online": true,
             "authorized": true, "last_seen_ms": 123, "snapshot": snapshot(platform: platform)]
        }
        let list = try JSONDecoder().decode(RemoteComputer.ListResponse.self,
                                            from: JSONSerialization.data(withJSONObject: ["hosts": hosts]))
        XCTAssertEqual(list.hosts.map(\.platform), [.unknown, .linux])
        XCTAssertFalse(list.hosts[0].canEdit)
        var computer = list.hosts[1]
        for fields: [String: Any] in [[:], ["request_id": NSNull(), "message": NSNull()]] {
            var data = fields
            data["host_device_id"] = "d"
            data["status"] = "confirmed"
            data["snapshot"] = snapshot(seen: 200)
            let reply = try JSONDecoder().decode(RemoteComputer.Response.self,
                                                 from: JSONSerialization.data(withJSONObject: data))
            XCTAssertNil(reply.request_id)
            XCTAssertNil(reply.message)
            XCTAssertFalse(computer.accept(reply))
        }
    }

    func testCancelledWithoutIDAndEmptyResultError() throws {
        for data in [["state": "cancelled"], ["state": "cancelled", "undo_id": ""]] {
            XCTAssertEqual(try MultiTeamSubmission(data, expectedTeams: ["a"], undoID: "u"), .cancelled)
        }
        XCTAssertThrowsError(try MultiTeamSubmission(["state": "cancelled", "undo_id": "other"],
                                                      expectedTeams: ["a"], undoID: "u"))
        for error in ["", " \t\n"] {
            let data: [String: Any] = ["state": "complete", "results": [
                ["team_id": "a", "submitted": true, "error": error]
            ]]
            guard case .complete(let rows) = try MultiTeamSubmission(data, expectedTeams: ["a"]) else {
                return XCTFail("Expected completion")
            }
            XCTAssertNil(rows[0].error)
        }
    }

    @MainActor
    func testMetadataReadAndTicketedWrite() async throws {
        let item = UUID(), ticket = UUID()
        var calls: [String] = []
        let request: ShareRequest = { op, args in
            calls.append(op)
            XCTAssertEqual(args["item_id"] as? String, item.uuidString)
            if op == "share.metadata" {
                XCTAssertEqual(args.count, 1)
                return ["description": "Initial"]
            }
            XCTAssertEqual(args["ticket"] as? String, ticket.uuidString)
            XCTAssertEqual(args["description"] as? String, "Edited")
            return ["updated": true]
        }
        let description = try await MultiTeamShareState.loadDescription(id: item, using: request)
        XCTAssertEqual(description, "Initial")
        var draft = MultiTeamShareState()
        draft.clipboardDescription = "  Edited\n"
        draft.tagText = "one, two , one,  "
        XCTAssertEqual(draft.tags, ["one", "two"])
        try await draft.saveDescription(id: item, ticket: ticket, using: request)
        XCTAssertEqual(calls, ["share.metadata", "share.setMetadata"])
    }

    @MainActor
    func testUncachedClipFailsReview() async {
        for (cached, availability) in [(false, "local_cached"), (true, "remote_online"), (false, "remote_offline")] {
            let delivery = MultiTeamDelivery { _, _ in
                ["clips": [["id": "i", "review_version": "v", "is_otp": false,
                            "blob_cached": cached, "availability": availability]]]
            }
            do {
                _ = try await delivery.review(["i"])
                XCTFail("Must download first")
            } catch { XCTAssertTrue(error.localizedDescription.contains("Download")) }
        }
    }

    @MainActor
    func testBackgroundBeforeUndoAvailableAndTaskCancellation() async throws {
        for interrupt in ["teams.state", "dispatch.sendMultiTeam", "dispatch.multiTeamResult"] {
            var calls: [String] = []
            weak var current: MultiTeamDelivery?
            let delivery = MultiTeamDelivery { operation, args in
                calls.append(operation)
                if operation == interrupt {
                    if operation == "dispatch.multiTeamResult" {
                        withUnsafeCurrentTask { $0?.cancel() }
                        try Task.checkCancellation()
                    } else {
                        XCTAssertFalse(current?.undoAvailable ?? true)
                        current?.undo()
                    }
                }
                switch operation {
                case "teams.state":
                    return ["teams": [["id": "a", "name": "Alpha", "members": [
                        ["id": "me", "name": "Local", "isSelf": true],
                        ["id": "p0", "name": "Other", "isSelf": false]]]]]
                case "dispatch.sendMultiTeam":
                    XCTAssertEqual(args["undo_delay_secs"] as? Int, 1)
                    return ["state": "pending", "undo_id": "u"]
                case "dispatch.undoMultiTeam":
                    try Task.checkCancellation()
                    XCTAssertEqual(args["undo_id"] as? String, "u")
                    return ["state": "cancelled"]
                default: throw SharedBridgeError(message: "Unexpected operation")
                }
            }
            current = delivery
            var draft = MultiTeamShareState(destination: .teams, undoSeconds: MultiTeamShareState.extensionUndoSeconds)
            draft.toggleWhole(team("a", count: 1))
            let task = Task { [draft] in
                try await delivery.send(draft, ids: ["i"], versions: ["i": "v"], engineDeadline: .now + .seconds(2))
            }
            let result = try await task.value
            XCTAssertEqual(result, "Team send cancelled.")
            switch interrupt {
            case "teams.state": XCTAssertEqual(calls, ["teams.state"])
            case "dispatch.sendMultiTeam": XCTAssertEqual(calls, ["teams.state", interrupt, "dispatch.undoMultiTeam"])
            default: XCTAssertEqual(calls, ["teams.state", "dispatch.sendMultiTeam", interrupt, "dispatch.undoMultiTeam"])
            }
            XCTAssertFalse(delivery.undoAvailable)
        }
    }

    @MainActor
    func testExtensionCannotStartTeamSendWithoutUndoHeadroom() async {
        let delivery = MultiTeamDelivery { operation, _ in
            XCTFail("Unexpected request \(operation) after the engine budget expired")
            return [:]
        }
        var draft = MultiTeamShareState(destination: .teams, undoSeconds: MultiTeamShareState.extensionUndoSeconds)
        draft.toggleWhole(team("a", count: 1))
        do {
            _ = try await delivery.send(draft, ids: ["i"], versions: ["i": "v"], engineDeadline: .now)
            XCTFail("Must not start a team send after the deadline")
        } catch {
            XCTAssertTrue(error.localizedDescription.contains("Not enough time"))
        }
    }

    private func ratio(_ lhs: Color, _ rhs: Color) -> Double {
        func luminance(_ color: Color) -> Double {
            let rgb = color.resolve(in: EnvironmentValues())
            func linear(_ component: Float) -> Double {
                let value = Double(component)
                return value <= 0.04045 ? value / 12.92 : pow((value + 0.055) / 1.055, 2.4)
            }
            return 0.2126 * linear(rgb.red) + 0.7152 * linear(rgb.green) + 0.0722 * linear(rgb.blue)
        }
        let a = luminance(lhs), b = luminance(rhs)
        return (max(a, b) + 0.05) / (min(a, b) + 0.05)
    }

    func testSelectedStyleAndPrimaryButtonMeetAAForEveryAccentAndScheme() {
        XCTAssertEqual(AccentPalette.allCases.count, 6)
        for scheme in [ColorScheme.light, .dark] {
            for accent in AccentPalette.allCases {
                // The tint is see-through, so measure it over the page and the bar it sits on.
                for surface in ["surface.canvas", "surface.raised"] {
                    let tint = accent.color("subtle", for: scheme).resolve(in: EnvironmentValues())
                    let base = UniSyncTokens.color(surface, scheme).resolve(in: EnvironmentValues())
                    func mix(_ top: Float, _ bottom: Float) -> Double { Double(top * tint.opacity + bottom * (1 - tint.opacity)) }
                    let selected = Color(red: mix(tint.red, base.red), green: mix(tint.green, base.green), blue: mix(tint.blue, base.blue))
                    XCTAssertGreaterThanOrEqual(ratio(accent.fg(for: scheme), selected), 4.5, "\(scheme) \(accent) \(surface)")
                }
                XCTAssertGreaterThanOrEqual(ratio(accent.onSolid(for: scheme), accent.solid(for: scheme)), 4.5, "\(scheme) \(accent)")
                // The system draws white text on swipe actions and the Paste button.
                XCTAssertGreaterThanOrEqual(ratio(.white, accent.whiteTextFill(for: scheme)), 4.5, "\(scheme) \(accent)")
            }
        }
    }

    func testPaletteMeetsAAOnBothSurfacesAndAllAccents() {
        for scheme in [ColorScheme.light, .dark] {
            for surface in ["surface.raised", "surface.recess"] {
                XCTAssertGreaterThanOrEqual(ratio(UniSyncTokens.color("text.tertiary", scheme),
                                                  UniSyncTokens.color(surface, scheme)), 4.5, "\(scheme) \(surface)")
            }
            for accent in AccentPalette.allCases {
                XCTAssertGreaterThanOrEqual(ratio(.white, accent.whiteTextFill(for: scheme)), 4.5, "\(scheme) \(accent)")
                XCTAssertGreaterThanOrEqual(ratio(accent.onSolid(for: scheme), accent.solid(for: scheme)),
                                            4.5, "\(scheme) \(accent)")
            }
        }
    }

    func testLinuxStatusAndLocalOnlyScopeNeverAuthorisesChanges() throws {
        let computer = try host(snapshot(scopes: ["diagnostics_read", "os_accessibility", "backup_passphrase"]))
        let state = try XCTUnwrap(computer.validSnapshot)
        XCTAssertEqual(state.display_session?.label, "Wayland")
        XCTAssertEqual(ComputerSnapshot.Session.x11.label, "X11")
        XCTAssertEqual(state.local_only_statuses.first?.enabled, true)
        XCTAssertNil(state.local_only_statuses.last?.enabled)
        XCTAssertEqual(computer.platform.badge, "On Linux")
        XCTAssertEqual(ComputerPlatform.macos.badge, "On Mac")
        XCTAssertEqual(ComputerPlatform.windows.badge, "On PC")
        for change in changes { XCTAssertNil(change.arguments(for: computer)) }
    }

    private var changes: [ComputerChange] {
        [.startup(true), .workSafe(false), .automatic(true), .hotkey("vim"), .incoming(.sizeLimit, 4096)]
    }

    func testOnlyGrantedControlsHaveExactChangePayloads() throws {
        let actions = ["set_startup","set_work_safe","set_auto_sync","set_hotkey_preset","set_incoming_policy"]
        for (index, change) in changes.enumerated() {
            let computer = try host(snapshot(scopes: [change.scope]))
            let args = try XCTUnwrap(change.arguments(for: computer))
            XCTAssertEqual(args["device_id"] as? String, "d")
            XCTAssertEqual(args["action"] as? String, actions[index])
            XCTAssertTrue(JSONSerialization.isValidJSONObject(args))
            for other in changes where change.scope != other.scope { XCTAssertNil(other.arguments(for: computer)) }
        }
        let computer = try host(snapshot())
        XCTAssertNil(ComputerChange.hotkey("unknown").arguments(for: computer))
        let policy = try XCTUnwrap(changes.last?.arguments(for: computer)?["value"] as? [String:Any])
        XCTAssertEqual(policy["mode"] as? String, "size_limit")
        XCTAssertEqual(policy["limit_bytes"] as? UInt64, 4096)
    }

    func testOfflineUnauthorizedMissingOrMismatchedSnapshotIsReadOnly() throws {
        for computer in try [host(snapshot(), online:false), host(snapshot(online:false)), host(snapshot(), authorized:false),
                             host(NSNull()), host(snapshot(platform:"windows"))] {
            XCTAssertFalse(computer.canEdit)
            for change in changes { XCTAssertNil(change.arguments(for: computer)) }
        }
    }

    func testOnlyConfirmedMatchingFreshSnapshotReplacesState() throws {
        var computer = try host(snapshot())
        XCTAssertFalse(computer.accept(try response(NSNull())))
        XCTAssertFalse(computer.accept(try response(snapshot(seen: 124), id:"other")))
        XCTAssertFalse(computer.accept(try response(snapshot(seen: 120))))
        for status in ["declined", "unauthorized", "team_peer_forbidden", "local_approval_required",
                       "unsupported_on_platform", "host_offline", "invalid_request"] {
            XCTAssertFalse(computer.accept(try response(snapshot(seen: 200), status: status)))
            XCTAssertEqual(computer.validSnapshot?.last_seen_ms, 123)
        }
        XCTAssertFalse(computer.canEdit)
        XCTAssertTrue(computer.accept(try response(snapshot(seen: 201))))
        XCTAssertTrue(computer.canEdit)
        XCTAssertEqual(computer.validSnapshot?.last_seen_ms, 201)
    }

    func testTimelineSidesOnlyWhileMovingOrScrubbing() {
        let now = ContinuousClock.now
        var timeline = EdgeTimelineState()
        XCTAssertFalse(timeline.visible(at: now))
        timeline.moved(at: now)
        XCTAssertTrue(timeline.visible(at: now + .milliseconds(900)))
        XCTAssertFalse(timeline.visible(at: now + .seconds(1)))
        timeline.scrolling = true
        XCTAssertTrue(timeline.visible(at: now + .seconds(12)))
        timeline.scrolling = false
        timeline.scrubbing = true
        XCTAssertTrue(timeline.visible(at: now + .seconds(10)))
        XCTAssertNil(EdgeTimelineState.index(fraction: 0, count: 0))
        XCTAssertEqual(EdgeTimelineState.index(fraction: -1, count: 10), 0)
        XCTAssertEqual(EdgeTimelineState.index(fraction: 1.2, count: 10), 9)
        for side in TimelineSide.allCases { XCTAssertEqual(TimelineSide(rawValue: side.rawValue), side) }
    }

    func testDockAndShelfDoNotChangeSelectedTab() {
        var state = DockNavigation()
        XCTAssertEqual(DockTab.allCases.map(\.rawValue), ["Clips","Codes","Transfers","Settings"])
        state.tab = .transfers
        state.pullUp(CGSize(width: 0, height: -10))
        XCTAssertNil(state.panel)
        state.pullUp(CGSize(width: 60, height: -60))
        XCTAssertNil(state.panel, "A sideways or diagonal scroll is not a pull")
        state.pullUp(CGSize(width: 0, height: 60))
        XCTAssertNil(state.panel)
        state.pullUp(CGSize(width: 4, height: -40))
        XCTAssertEqual(state.panel, .shelf)
        state.open(.circle)
        XCTAssertEqual(state.panel, .circle)
        XCTAssertEqual(state.tab, .transfers)
    }

    func testDragCancellationPreservesSelectionAndDropRequiresTarget() throws {
        let selected = [UUID(), UUID()]
        XCTAssertNil(ClipDrag(source: UUID(), selection: selected, location: .zero))
        var drag = try XCTUnwrap(ClipDrag(source: selected[1], selection: selected, location: .zero))
        let targets: [ClipDrag.Target:CGRect] = [.queue: CGRect(x:10,y:10,width:40,height:40),
                                                  .device("id"): CGRect(x:60,y:10,width:40,height:40)]
        XCTAssertNil(drag.target(in: targets))
        XCTAssertEqual(drag.ids, selected)
        drag.location = CGPoint(x: 15,y: 25)
        XCTAssertEqual(drag.target(in: targets), .queue)
        drag.location = CGPoint(x: 75,y: 25)
        XCTAssertEqual(drag.target(in: targets), .device("id"))
    }

    func testIOSSearchIsLimitedToImplementedSettings() {
        func find(_ query: String) -> [IOSSetting] { IOSSetting.allCases.filter { $0.matches(query) } }
        XCTAssertEqual(find("   "), IOSSetting.allCases)
        XCTAssertEqual(find("AUTOMATION"), [.shortcuts])
        XCTAssertEqual(find("IMAP"), [.codes])
        XCTAssertEqual(find("work safe"), [.privacy])
        XCTAssertEqual(find("graphite"), [.appearance])
        XCTAssertEqual(find("paired computers"), [.computers])
        XCTAssertEqual(find("download limit"), [.clipboard])
        XCTAssertEqual(find("Blue"), [.appearance])
        XCTAssertEqual(find("Unlimited MB"), [.clipboard])
        XCTAssertEqual(find("E2EE"), [.privacy])
        XCTAssertEqual(find("Retention"), [.storage])
        XCTAssertEqual(find("Vault Passphrase"), [.storage])
        XCTAssertTrue(IOSSetting.computers.matches("office mac", hostnames: ["Office Mac"]))
        XCTAssertFalse(IOSSetting.clipboard.matches("Office", hostnames: ["Office Mac"]))
        for unsupported in ["Shizuku","Quick Tile","Auto-copy OTP","Clear-on-expiry","Team Inbox","Copied Stack"] {
            XCTAssertTrue(find(unsupported).isEmpty)
        }
    }
}
