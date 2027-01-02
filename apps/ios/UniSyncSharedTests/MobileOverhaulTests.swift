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
        // “Set up codes” relies on this search showing the codes section and nothing else.
        XCTAssertEqual(find(IOSSetting.codesSearch), [.codes])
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

    func testCircleSharePlanRoutesAttachmentsToDirectFileTransferWithoutNote() throws {
        let imageID = UUID()
        let fileID = UUID()
        let imageClip = PasteItem(id: imageID, type: .image, text: "photo.png")
        let fileClip = PasteItem(id: fileID, type: .file, text: "report.pdf")

        var draft = MultiTeamShareState(destination: .circle)
        draft.devices = ["mac-2", "ipad-1"]

        // Single image with empty note uses direct file transfer with nil note.
        let singleImage = try draft.circleSharePlan(for: [imageClip], expectedIDs: [imageID])
        XCTAssertEqual(
            singleImage,
            .directFileTransfer(
                peerIDs: ["ipad-1", "mac-2"],
                entries: [.attachment(imageID)],
                note: nil
            )
        )

        // Single image with whitespace-only note normalizes note to nil and still uses direct file transfer.
        draft.circleNote = "   \n\t  "
        let whitespaceImage = try draft.circleSharePlan(for: [imageClip], expectedIDs: [imageID])
        XCTAssertEqual(whitespaceImage, singleImage)

        // Single image with a non-empty note trims and preserves the note.
        draft.circleNote = "  Original photo  "
        let notedImage = try draft.circleSharePlan(for: [imageClip], expectedIDs: [imageID])
        XCTAssertEqual(
            notedImage,
            .directFileTransfer(
                peerIDs: ["ipad-1", "mac-2"],
                entries: [.attachment(imageID)],
                note: "Original photo"
            )
        )

        // Single file and multi-select image + file without a note also use direct file transfer.
        draft.circleNote = ""
        XCTAssertEqual(
            try draft.circleSharePlan(for: [fileClip], expectedIDs: [fileID]),
            .directFileTransfer(
                peerIDs: ["ipad-1", "mac-2"],
                entries: [.attachment(fileID)],
                note: nil
            )
        )
        XCTAssertEqual(
            try draft.circleSharePlan(for: [imageClip, fileClip], expectedIDs: [imageID, fileID]),
            .directFileTransfer(
                peerIDs: ["ipad-1", "mac-2"],
                entries: [.attachment(imageID), .attachment(fileID)],
                note: nil
            )
        )
    }

    func testCircleSharePlanRoutesMixedAndTextClipsCorrectly() throws {
        let imageID = UUID()
        let textID = UUID()
        let urlID = UUID()
        let codeID = UUID()
        let colorID = UUID()
        let htmlID = UUID()
        let imageClip = PasteItem(id: imageID, type: .image, text: "shot.png")
        let textClip = PasteItem(id: textID, type: .plainText, text: "Hello")
        let urlClip = PasteItem(id: urlID, type: .url, text: "https://example.com")
        let codeClip = PasteItem(id: codeID, type: .code, text: "let x = 1")
        let colorClip = PasteItem(id: colorID, type: .color, text: "#112233")
        let htmlClip = PasteItem(id: htmlID, type: .richHtml, text: "<b>Hi</b>")

        var draft = MultiTeamShareState(destination: .circle)
        draft.devices = ["mac-1"]

        // Pure non-attachment clips with empty or whitespace note continue using workspace.sync.
        let nonAttachments = [textClip, urlClip, codeClip, colorClip, htmlClip]
        let nonAttachmentIDs = [textID, urlID, codeID, colorID, htmlID]
        XCTAssertEqual(
            try draft.circleSharePlan(for: nonAttachments, expectedIDs: nonAttachmentIDs),
            .workspaceSync(peerIDs: ["mac-1"], itemIDs: nonAttachmentIDs)
        )
        draft.circleNote = "   "
        XCTAssertEqual(
            try draft.circleSharePlan(for: [textClip], expectedIDs: [textID]),
            .workspaceSync(peerIDs: ["mac-1"], itemIDs: [textID])
        )

        // Text clip with a note routes through direct file transfer as Clip-1.txt.
        draft.circleNote = "Read this"
        XCTAssertEqual(
            try draft.circleSharePlan(for: [textClip], expectedIDs: [textID]),
            .directFileTransfer(
                peerIDs: ["mac-1"],
                entries: [.textFile(textID, fileName: "Clip-1.txt")],
                note: "Read this"
            )
        )

        // Mixed attachment + text selection WITHOUT a note keeps text as text (workspace sync)
        // and sends attachments as full originals with only attachment item IDs.
        draft.circleNote = ""
        let mixedNoNote = try draft.circleSharePlan(for: [imageClip, textClip], expectedIDs: [imageID, textID])
        XCTAssertEqual(
            mixedNoNote,
            .mixed(
                peerIDs: ["mac-1"],
                transferEntries: [.attachment(imageID)],
                syncItemIDs: [textID]
            )
        )
        XCTAssertEqual(mixedNoNote.transferSourceItemIDs, [imageID])
        XCTAssertEqual(mixedNoNote.syncItemIDs, [textID])
        XCTAssertNil(mixedNoNote.note)

        // Whitespace-only note on a mixed selection also preserves no-note mixed semantics.
        draft.circleNote = "  \n\t "
        XCTAssertEqual(
            try draft.circleSharePlan(for: [imageClip, textClip], expectedIDs: [imageID, textID]),
            mixedNoNote
        )

        // Mixed attachment + text selection WITH a note routes through direct file transfer with all source IDs.
        draft.circleNote = "  With context  "
        let mixedWithNote = try draft.circleSharePlan(for: [imageClip, textClip], expectedIDs: [imageID, textID])
        XCTAssertEqual(
            mixedWithNote,
            .directFileTransfer(
                peerIDs: ["mac-1"],
                entries: [.attachment(imageID), .textFile(textID, fileName: "Clip-2.txt")],
                note: "With context"
            )
        )
        XCTAssertEqual(mixedWithNote.transferSourceItemIDs, [imageID, textID])
        XCTAssertEqual(mixedWithNote.syncItemIDs, [])
    }

    func testCircleSharePlanEnforcesRestrictionsAndAvailability() {
        let imageID = UUID()
        let otherID = UUID()
        let imageClip = PasteItem(id: imageID, type: .image, text: "photo.png")
        let otpClip = PasteItem(id: otherID, type: .plainText, text: "123456", otpInfo: OtpInfo(code: "123456"))

        var draft = MultiTeamShareState(destination: .circle)
        draft.devices = ["mac-1"]

        // OTP clips are rejected.
        XCTAssertThrowsError(try draft.circleSharePlan(for: [otpClip], expectedIDs: [otherID]))
        // Missing or mismatched clips are rejected.
        XCTAssertThrowsError(try draft.circleSharePlan(for: [], expectedIDs: []))
        XCTAssertThrowsError(try draft.circleSharePlan(for: [], expectedIDs: [imageID]))
        XCTAssertThrowsError(try draft.circleSharePlan(for: [imageClip], expectedIDs: [otherID]))
        XCTAssertThrowsError(try draft.circleSharePlan(for: [imageClip, imageClip], expectedIDs: [imageID, imageID]))
        // Empty or whitespace-only peer list is rejected.
        draft.devices = []
        XCTAssertThrowsError(try draft.circleSharePlan(for: [imageClip], expectedIDs: [imageID]))
        draft.devices = [""]
        XCTAssertThrowsError(try draft.circleSharePlan(for: [imageClip], expectedIDs: [imageID]))
        draft.devices = ["   \t "]
        XCTAssertThrowsError(try draft.circleSharePlan(for: [imageClip], expectedIDs: [imageID]))
        // Non-circle destination is rejected.
        draft.devices = ["mac-1"]
        draft.destination = .clipboard
        XCTAssertThrowsError(try draft.circleSharePlan(for: [imageClip], expectedIDs: [imageID]))
        draft.destination = .teams
        XCTAssertThrowsError(try draft.circleSharePlan(for: [imageClip], expectedIDs: [imageID]))
    }

    @MainActor
    func testCircleShareExecutorMixedNoNoteKeepsTextAsTextAndForwardsAttachmentItemIDs() async throws {
        let root = FileManager.default.temporaryDirectory.appending(path: "circle-exec-\(UUID().uuidString)", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }

        let imageFile = root.appending(path: "photo.png")
        try Data("png-bytes".utf8).write(to: imageFile)

        let imageID = UUID()
        let textID = UUID()
        let imageClip = PasteItem(id: imageID, type: .image, text: "photo.png")
        let textClip = PasteItem(id: textID, type: .plainText, text: "Keep as text")

        var draft = MultiTeamShareState(destination: .circle)
        draft.devices = ["mac-1"]
        let plan = try draft.circleSharePlan(for: [imageClip, textClip], expectedIDs: [imageID, textID])

        @MainActor
        final class Probe {
            var offeredURLs: [URL] = []
            var offeredItemIDs: [UUID] = []
            var offeredNote: String? = "sentinel"
            var syncedPairs: [(String, UUID)] = []
            var fullTextCalled = false
        }
        let probe = Probe()

        let result = try await CircleShareExecutor.execute(
            plan: plan,
            clips: [imageClip, textClip],
            requireVisible: { _ in },
            prepareAttachments: { clip in
                XCTAssertEqual(clip.id, imageID)
                return [imageFile]
            },
            textRepresentations: { _ in
                probe.fullTextCalled = true
                return NativeItemText(text: "should not become .txt", html: nil, rtf_b64: nil)
            },
            offerFiles: { peerIDs, urls, note, sourceItemIDs, onStart in
                onStart?()
                probe.offeredURLs = urls
                probe.offeredItemIDs = sourceItemIDs
                probe.offeredNote = note
                let batch = SendBatchState(
                    stagedPaths: urls.map(\.path),
                    sourceItemIDs: sourceItemIDs,
                    recipients: peerIDs.map {
                        SendRecipientState(peerId: $0, peerName: "Mac", transferId: "t-1", phase: .offered)
                    }
                )
                return SendBatchOfferResult(
                    batch: batch, startedCount: peerIDs.count, failedPeerIds: [],
                    unconfirmedCount: 0, feedbackMessage: "Started sending to 1 device"
                )
            },
            syncClip: { peerID, itemID in
                probe.syncedPairs.append((peerID, itemID))
                return true
            },
            temporaryRoot: root
        )

        XCTAssertFalse(probe.fullTextCalled, "Mixed no-note text must stay text, never become a .txt file")
        XCTAssertEqual(probe.offeredURLs, [imageFile])
        XCTAssertEqual(probe.offeredItemIDs, [imageID])
        XCTAssertNil(probe.offeredNote)
        XCTAssertEqual(probe.syncedPairs.count, 1)
        XCTAssertEqual(probe.syncedPairs.first?.0, "mac-1")
        XCTAssertEqual(probe.syncedPairs.first?.1, textID)
        XCTAssertTrue(result.fullyConfirmed)
    }

    @MainActor
    func testMixedShareRetriesOnlyTheMissingTextForTheFailedDevice() async throws {
        let image = PasteItem(id: UUID(), type: .image, text: "photo.png")
        let text = PasteItem(id: UUID(), type: .plainText, text: "First")
        let other = PasteItem(id: UUID(), type: .plainText, text: "Second")
        let ids = [text.id, other.id]
        let clips = [image, text, other]
        var draft = MultiTeamShareState(destination: .circle)
        draft.devices = ["mac", "pc"]
        let plan = try draft.circleSharePlan(for: clips, expectedIDs: clips.map(\.id))
        let batch = SendBatchState(
            sourceItemIDs: [image.id],
            recipients: [
                SendRecipientState(peerId: "mac", peerName: "Mac", phase: .failed("Offline")),
                SendRecipientState(peerId: "pc", peerName: "PC", transferId: "t-1", phase: .offered)
            ]
        )
        let offer = SendBatchOfferResult(
            batch: batch, startedCount: 1, failedPeerIds: ["mac"], unconfirmedCount: 0,
            feedbackMessage: "Started sending to 1 device"
        )
        var initial: [UUID] = []
        let result = try await CircleShareExecutor.execute(
            plan: plan, clips: clips, requireVisible: { _ in },
            prepareAttachments: { _ in [URL.temporaryDirectory.appending(path: "photo.png")] },
            textRepresentations: { _ in throw CancellationError() },
            offerFiles: { _, _, _, _, _ in offer },
            syncClip: { peer, id in
                XCTAssertEqual(peer, "pc")
                initial.append(id)
                return true
            }
        )
        XCTAssertFalse(result.fullyConfirmed)
        XCTAssertEqual(initial, ids)
        XCTAssertTrue(result.message.contains("2 of 4 text clips"))
        XCTAssertEqual(result.pendingTextByPeer, ["mac": ids])
        // Pre-sync retention keeps pending text on every paired recipient so nothing is
        // dropped before companion text sync runs.
        let preSync = offer.batchRetainingUnsentText(plan.syncItemIDs)
        XCTAssertEqual(preSync.recipients[0].pendingTextItemIDs, ids)
        XCTAssertEqual(preSync.recipients[1].pendingTextItemIDs, ids)
        // Post-sync retention clears confirmed peers whose text all succeeded while
        // keeping pending text blocked on the failed peer.
        let encoded = try JSONEncoder().encode(
            offer.batchRetainingUnsentText(plan.syncItemIDs, remainingByPeer: result.pendingTextByPeer)
        )
        let restored = try JSONDecoder().decode(SendBatchState.self, from: encoded)
        XCTAssertEqual(restored.sourceItemIDs, [image.id])
        XCTAssertNil(restored.recipients[1].pendingTextItemIDs)
        let pending = try XCTUnwrap(restored.recipients[0].pendingTextItemIDs)
        XCTAssertEqual(pending, ids)
        let remainder = await CircleShareExecutor.sendPendingText(peerID: "mac", itemIDs: pending) { peer, id in
            XCTAssertEqual(peer, "mac")
            return id == text.id
        }
        XCTAssertEqual(remainder, [other.id])
        let retried = await CircleShareExecutor.sendPendingText(peerID: "mac", itemIDs: remainder) { peer, id in
            XCTAssertEqual(peer, "mac")
            XCTAssertEqual(id, other.id)
            return true
        }
        XCTAssertTrue(retried.isEmpty)
    }

    @MainActor
    func testMixedShareTracksMissingTextForInitiallyOfferedPeerBlocksFailedAndUnconfirmedAndRetriesWithoutStage() async throws {
        let image = PasteItem(id: UUID(), type: .image, text: "photo.png")
        let text1 = PasteItem(id: UUID(), type: .plainText, text: "First")
        let text2 = PasteItem(id: UUID(), type: .plainText, text: "Second")
        let text3 = PasteItem(id: UUID(), type: .plainText, text: "Third")
        let textIDs = [text1.id, text2.id, text3.id]
        let clips = [image, text1, text2, text3]

        var draft = MultiTeamShareState(destination: .circle)
        draft.devices = ["ipad", "mac", "pc"]
        let plan = try draft.circleSharePlan(for: clips, expectedIDs: clips.map(\.id))

        let batch = SendBatchState(
            stageDir: URL.temporaryDirectory.appending(path: "stage-dir"),
            retainToken: UUID(),
            stagedPaths: ["/tmp/photo.png"],
            sourceItemIDs: [image.id],
            recipients: [
                SendRecipientState(peerId: "ipad", peerName: "iPad", phase: .unconfirmed("Interrupted")),
                SendRecipientState(peerId: "mac", peerName: "Mac", phase: .failed("Offline")),
                SendRecipientState(peerId: "pc", peerName: "PC", transferId: "t-pc", phase: .offered)
            ]
        )
        let offer = SendBatchOfferResult(
            batch: batch, startedCount: 1, failedPeerIds: ["mac"], unconfirmedCount: 1,
            feedbackMessage: "Started sending to 1 device"
        )

        @MainActor
        final class Probe {
            var syncedPairs: [(String, UUID)] = []
            var liveBatch: SendBatchState
            var syncingEvents: [(String, Bool)] = []
            init(batch: SendBatchState) { self.liveBatch = batch }
        }
        let probe = Probe(batch: offer.batchRetainingUnsentText(plan.syncItemIDs))

        let result = try await CircleShareExecutor.execute(
            plan: plan,
            clips: clips,
            requireVisible: { _ in },
            prepareAttachments: { _ in [URL.temporaryDirectory.appending(path: "photo.png")] },
            textRepresentations: { _ in throw CancellationError() },
            offerFiles: { _, _, _, _, _ in offer },
            syncClip: { peer, id in
                probe.syncedPairs.append((peer, id))
                return peer == "pc" && id == text1.id
            },
            onPendingTextUpdate: { batchID, peerID, transferID, remaining in
                XCTAssertEqual(batchID, batch.id)
                probe.liveBatch.setPendingTextItemIDs(remaining, forPeer: peerID, expectedTransferId: transferID)
            },
            onPendingTextSyncingChange: { _, peerID, active in
                probe.syncingEvents.append((peerID, active))
            }
        )

        XCTAssertFalse(result.fullyConfirmed)
        // Only the confirmed peer ("pc") had companion text attempted; failed ("mac") and
        // unconfirmed ("ipad") were strictly blocked.
        XCTAssertEqual(probe.syncedPairs.map(\.0), ["pc", "pc", "pc"])
        XCTAssertEqual(probe.syncedPairs.map(\.1), textIDs)
        XCTAssertEqual(probe.syncingEvents.count, 2)
        XCTAssertEqual(probe.syncingEvents.map(\.0), ["pc", "pc"])
        XCTAssertEqual(probe.syncingEvents.map(\.1), [true, false])

        // Only missing IDs [text2, text3] remain on "pc"; all 3 stay blocked on "mac" and "ipad".
        XCTAssertEqual(result.pendingTextByPeer["pc"], [text2.id, text3.id])
        XCTAssertEqual(result.pendingTextByPeer["mac"], textIDs)
        XCTAssertEqual(result.pendingTextByPeer["ipad"], textIDs)
        XCTAssertEqual(probe.liveBatch.recipients.first { $0.peerId == "pc" }?.pendingTextItemIDs, [text2.id, text3.id])
        XCTAssertEqual(probe.liveBatch.recipients.first { $0.peerId == "mac" }?.pendingTextItemIDs, textIDs)
        XCTAssertEqual(probe.liveBatch.recipients.first { $0.peerId == "ipad" }?.pendingTextItemIDs, textIDs)

        // Transfers eligibility: "pc" can retry ONLY text (never resending files), "mac" retries files
        // first (text blocked), "ipad" is blocked from both file and text retries.
        XCTAssertFalse(probe.liveBatch.canRetry(peerId: "pc"))
        XCTAssertTrue(probe.liveBatch.canRetryPendingText(peerId: "pc"))
        XCTAssertTrue(probe.liveBatch.canRetry(peerId: "mac"))
        XCTAssertFalse(probe.liveBatch.canRetryPendingText(peerId: "mac"))
        XCTAssertFalse(probe.liveBatch.canRetry(peerId: "ipad"))
        XCTAssertFalse(probe.liveBatch.canRetryPendingText(peerId: "ipad"))

        // Even once "pc" completes and the file stage is cleared/deleted, Transfers can retry
        // ONLY the missing text without resending files or requiring retained staged files.
        let completedTransfer = NativeFileTransfer(
            transfer_id: "t-pc", direction: "outgoing",
            peer_device_id: "pc", peer_device_name: "PC",
            total_files: 1, completed_files: 1, total_bytes: 100, transferred_bytes: 100,
            bytes_per_sec: 0, status: "completed"
        )
        probe.liveBatch.reconcile(with: [completedTransfer], pairedPeerIds: ["ipad", "mac", "pc"])
        probe.liveBatch.stageDir = nil
        probe.liveBatch.retainToken = nil
        probe.liveBatch.stagedPaths = []
        XCTAssertFalse(probe.liveBatch.hasRetainedStage)
        XCTAssertTrue(probe.liveBatch.canRetryPendingText(peerId: "pc"))
        XCTAssertFalse(probe.liveBatch.canRetryPendingText(peerId: "mac"))
        XCTAssertFalse(probe.liveBatch.canRetryPendingText(peerId: "ipad"))

        // First text-only retry confirms text2 and leaves only text3.
        let firstRetryProbe = Probe(batch: probe.liveBatch)
        let retry1 = await CircleShareExecutor.retryMissingCompanionText(
            batch: probe.liveBatch,
            peerIDs: ["ipad", "mac", "pc"],
            latestTransfers: [completedTransfer],
            pairedPeerIDs: ["ipad", "mac", "pc"],
            syncClip: { peer, id in
                firstRetryProbe.syncedPairs.append((peer, id))
                return id == text2.id
            }
        )
        XCTAssertEqual(firstRetryProbe.syncedPairs.map(\.0), ["pc", "pc"])
        XCTAssertEqual(firstRetryProbe.syncedPairs.map(\.1), [text2.id, text3.id])
        XCTAssertEqual(retry1.attemptedCount, 2)
        XCTAssertEqual(retry1.confirmedCount, 1)
        XCTAssertEqual(retry1.missingCount, 1)
        XCTAssertEqual(retry1.batch.recipients.first { $0.peerId == "pc" }?.pendingTextItemIDs, [text3.id])

        // Second text-only retry sends ONLY text3 and clears pendingTextItemIDs on "pc".
        let secondRetryProbe = Probe(batch: retry1.batch)
        let retry2 = await CircleShareExecutor.retryMissingCompanionText(
            batch: retry1.batch,
            peerIDs: ["pc"],
            latestTransfers: [completedTransfer],
            pairedPeerIDs: ["ipad", "mac", "pc"],
            syncClip: { peer, id in
                secondRetryProbe.syncedPairs.append((peer, id))
                return true
            }
        )
        XCTAssertEqual(secondRetryProbe.syncedPairs.map(\.0), ["pc"])
        XCTAssertEqual(secondRetryProbe.syncedPairs.map(\.1), [text3.id])
        XCTAssertEqual(retry2.confirmedCount, 1)
        XCTAssertEqual(retry2.missingCount, 0)
        XCTAssertNil(retry2.batch.recipients.first { $0.peerId == "pc" }?.pendingTextItemIDs)
        XCTAssertFalse(retry2.batch.canRetryPendingText(peerId: "pc"))
    }

    @MainActor
    func testCompanionTextRetryRemainsBlockedUntilFileOfferIsSafelyConfirmed() async throws {
        let missingText = UUID()
        let batch = SendBatchState(
            stageDir: nil,
            retainToken: nil,
            stagedPaths: [],
            sourceItemIDs: [UUID()],
            recipients: [
                SendRecipientState(peerId: "unconfirmed", peerName: "Unconfirmed", phase: .unconfirmed("Interrupted"), pendingTextItemIDs: [missingText]),
                SendRecipientState(peerId: "declined-live", peerName: "Declined", transferId: "t-dec", phase: .offered, pendingTextItemIDs: [missingText]),
                SendRecipientState(peerId: "revoked", peerName: "Revoked", transferId: "t-rev", phase: .completed, pendingTextItemIDs: [missingText]),
                SendRecipientState(peerId: "resuming", peerName: "Resuming", transferId: "t-res", phase: .failed("Disconnected"), needsSources: true, pendingTextItemIDs: [missingText])
            ]
        )

        @MainActor
        final class SyncCounter {
            var calls: [(String, UUID)] = []
        }
        let counter = SyncCounter()

        let blockedTransfers = [
            NativeFileTransfer(
                transfer_id: "t-dec", direction: "outgoing", peer_device_id: "declined-live", peer_device_name: "Declined",
                total_files: 1, completed_files: 0, total_bytes: 50, transferred_bytes: 0, bytes_per_sec: 0, status: "declined"
            ),
            NativeFileTransfer(
                transfer_id: "t-res", direction: "outgoing", peer_device_id: "resuming", peer_device_name: "Resuming",
                total_files: 1, completed_files: 0, total_bytes: 50, transferred_bytes: 10, bytes_per_sec: 0, status: "failed", needs_sources: true
            )
        ]
        let blocked = await CircleShareExecutor.retryMissingCompanionText(
            batch: batch,
            peerIDs: ["unconfirmed", "declined-live", "revoked", "resuming"],
            latestTransfers: blockedTransfers,
            pairedPeerIDs: ["unconfirmed", "declined-live", "resuming"],
            syncClip: { peer, id in
                counter.calls.append((peer, id))
                return true
            }
        )
        XCTAssertTrue(counter.calls.isEmpty, "Unconfirmed, declined, revoked, and failed/needsSources offers must block companion text")
        XCTAssertEqual(blocked.attemptedCount, 0)

        // Once the auto-resuming transfer transitions to active transferring, companion text unlocks.
        let resumedTransfer = NativeFileTransfer(
            transfer_id: "t-res", direction: "outgoing", peer_device_id: "resuming", peer_device_name: "Resuming",
            total_files: 1, completed_files: 0, total_bytes: 50, transferred_bytes: 25, bytes_per_sec: 10, status: "transferring", needs_sources: false
        )
        let resumed = await CircleShareExecutor.retryMissingCompanionText(
            batch: blocked.batch,
            peerIDs: ["unconfirmed", "declined-live", "revoked", "resuming"],
            latestTransfers: [resumedTransfer],
            pairedPeerIDs: ["unconfirmed", "declined-live", "resuming"],
            syncClip: { peer, id in
                counter.calls.append((peer, id))
                return true
            }
        )
        XCTAssertEqual(counter.calls.map(\.0), ["resuming"])
        XCTAssertEqual(counter.calls.map(\.1), [missingText])
        XCTAssertEqual(resumed.confirmedCount, 1)
        XCTAssertNil(resumed.batch.recipients.first { $0.peerId == "resuming" }?.pendingTextItemIDs)

        // Fresh offer immediately declined in a post-offer snapshot must be reconciled out of
        // confirmedRecipients so companion text is never sent.
        let freshOffer = SendBatchOfferResult(
            batch: SendBatchState(
                sourceItemIDs: [UUID()],
                recipients: [
                    SendRecipientState(peerId: "mac", peerName: "Mac", transferId: "t-fast-dec", phase: .offered)
                ]
            ),
            startedCount: 1,
            failedPeerIds: [],
            unconfirmedCount: 0,
            feedbackMessage: "Started sending to 1 device"
        )
        let immediatelyDeclined = NativeFileTransfer(
            transfer_id: "t-fast-dec", direction: "outgoing", peer_device_id: "mac", peer_device_name: "Mac",
            total_files: 1, completed_files: 0, total_bytes: 50, transferred_bytes: 0, bytes_per_sec: 0,
            status: "declined", error: "Recipient declined"
        )
        let reconciledOffer = freshOffer.reconciling(with: [immediatelyDeclined], pairedPeerIds: ["mac"])
        XCTAssertTrue(reconciledOffer.isAllFailed)
        XCTAssertTrue(reconciledOffer.confirmedRecipients.isEmpty)
        XCTAssertEqual(reconciledOffer.failedPeerIds, ["mac"])
        XCTAssertEqual(reconciledOffer.primaryFailureMessage, "Recipient declined")
    }

    @MainActor
    func testMixedSharePreservesPendingTextWhenEnclosingTaskCancelsAfterConfirmation() async throws {
        let image = PasteItem(id: UUID(), type: .image, text: "photo.png")
        let text1 = PasteItem(id: UUID(), type: .plainText, text: "One")
        let text2 = PasteItem(id: UUID(), type: .plainText, text: "Two")
        let clips = [image, text1, text2]

        var draft = MultiTeamShareState(destination: .circle)
        draft.devices = ["pc"]
        let plan = try draft.circleSharePlan(for: clips, expectedIDs: clips.map(\.id))

        let batch = SendBatchState(
            sourceItemIDs: [image.id],
            recipients: [
                SendRecipientState(peerId: "pc", peerName: "PC", transferId: "t-pc", phase: .offered)
            ]
        )
        let offer = SendBatchOfferResult(
            batch: batch, startedCount: 1, failedPeerIds: [], unconfirmedCount: 0,
            feedbackMessage: "Started sending to 1 device"
        )

        @MainActor
        final class DisappearProbe {
            var liveBatch: SendBatchState?
            var activeCount = 0
        }
        let probe = DisappearProbe()
        let (offerEntered, signalOffer) = AsyncStream.makeStream(of: CheckedContinuation<Void, Never>.self)

        let task = Task { @MainActor in
            defer { signalOffer.finish() }
            return try await CircleShareExecutor.execute(
                plan: plan,
                clips: clips,
                requireVisible: { _ in },
                prepareAttachments: { _ in [URL.temporaryDirectory.appending(path: "photo.png")] },
                textRepresentations: { _ in throw CancellationError() },
                offerFiles: { _, _, _, _, onStart in
                    onStart?()
                    await withCheckedContinuation { signalOffer.yield($0) }
                    probe.liveBatch = offer.batchRetainingUnsentText(plan.syncItemIDs)
                    return offer
                },
                syncClip: { _, id in
                    if id == text1.id { return true }
                    // Simulate caller-cancelled sync throwing on second clip.
                    try Task.checkCancellation()
                    return true
                },
                onPendingTextUpdate: { _, peerID, transferID, remaining in
                    probe.liveBatch?.setPendingTextItemIDs(remaining, forPeer: peerID, expectedTransferId: transferID)
                },
                onPendingTextSyncingChange: { _, _, active in
                    probe.activeCount += active ? 1 : -1
                }
            )
        }

        var iterator = offerEntered.makeAsyncIterator()
        guard let resumeOffer = await iterator.next() else {
            return XCTFail("Expected offerFiles to start")
        }
        // Simulate view disappearing right after offers started.
        task.cancel()
        resumeOffer.resume()

        let result = try await task.value
        XCTAssertFalse(result.fullyConfirmed)
        XCTAssertEqual(result.pendingTextByPeer, ["pc": [text2.id]])
        XCTAssertEqual(probe.liveBatch?.recipients.first?.pendingTextItemIDs, [text2.id])
        XCTAssertEqual(probe.liveBatch?.canRetryPendingText(peerId: "pc"), true)
        XCTAssertEqual(probe.activeCount, 0, "Syncing state must always unwind cleanly")
    }

    func testTextFileShareKeepsExactRepresentationsForTheNativeSourceCheck() throws {
        let root = URL.temporaryDirectory.appending(path: UUID().uuidString, directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }
        let target = root.appending(path: "Clip-1.txt")
        let plain = "Açai 🍊"
        let html = "<p>HTML</p>"
        let rtf = Data([123, 92, 114, 116, 102, 49, 32, 0xff, 125])
        let originals: [(NativeItemText, String, Data)] = [
            (NativeItemText(text: plain, html: html, rtf_b64: rtf), "txt", Data(plain.utf8)),
            (NativeItemText(text: nil, html: html, rtf_b64: rtf), "html", Data(html.utf8)),
            (NativeItemText(text: nil, html: nil, rtf_b64: rtf), "rtf", rtf)
        ]
        for (content, suffix, expected) in originals {
            let url = try content.writeShareFile(to: target)
            XCTAssertEqual(url.pathExtension, suffix)
            XCTAssertEqual(try Data(contentsOf: url), expected)
        }
        XCTAssertThrowsError(try NativeItemText(text: nil, html: nil, rtf_b64: nil).writeShareFile(to: target))
    }

    @MainActor
    func testCircleShareExecutorAbortsAllOrNothingOnPreparationFailureAndCleansTempFiles() async throws {
        let root = FileManager.default.temporaryDirectory.appending(path: "circle-abort-\(UUID().uuidString)", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }

        let imageID = UUID()
        let textID = UUID()
        let imageClip = PasteItem(id: imageID, type: .image, text: "photo.png")
        let textClip = PasteItem(id: textID, type: .plainText, text: "Hello")

        // 1. Mixed no-note: empty attachment list aborts before ANY offer or workspace.sync call.
        var draft = MultiTeamShareState(destination: .circle)
        draft.devices = ["mac-1"]
        let mixedPlan = try draft.circleSharePlan(for: [imageClip, textClip], expectedIDs: [imageID, textID])
        @MainActor
        final class AbortProbe {
            var offered = false
            var synced = false
        }
        let probe = AbortProbe()

        do {
            _ = try await CircleShareExecutor.execute(
                plan: mixedPlan,
                clips: [imageClip, textClip],
                requireVisible: { _ in },
                prepareAttachments: { _ in [] },
                textRepresentations: { NativeItemText(text: $0.text, html: nil, rtf_b64: nil) },
                offerFiles: { _, _, _, _, _ in
                    probe.offered = true
                    throw SharedBridgeError(message: "Should not offer")
                },
                syncClip: { _, _ in
                    probe.synced = true
                    return true
                },
                temporaryRoot: root
            )
            XCTFail("Missing attachment must abort the entire send")
        } catch {
            XCTAssertFalse(probe.offered)
            XCTAssertFalse(probe.synced)
        }

        // 2. Note-bearing batch: failure during second clip cleans up temporary .txt directory.
        draft.circleNote = "See attached"
        let notedPlan = try draft.circleSharePlan(for: [textClip, imageClip], expectedIDs: [textID, imageID])
        do {
            _ = try await CircleShareExecutor.execute(
                plan: notedPlan,
                clips: [textClip, imageClip],
                requireVisible: { _ in },
                prepareAttachments: { _ in throw SharedBridgeError(message: "Attachment missing") },
                textRepresentations: { NativeItemText(text: $0.text, html: nil, rtf_b64: nil) },
                offerFiles: { _, _, _, _, _ in
                    probe.offered = true
                    throw SharedBridgeError(message: "Should not offer")
                },
                syncClip: { _, _ in true },
                temporaryRoot: root
            )
            XCTFail("Preparation error must abort note-bearing send")
        } catch {
            XCTAssertFalse(probe.offered)
            let remaining = try FileManager.default.contentsOfDirectory(atPath: root.path)
            XCTAssertTrue(remaining.isEmpty, "Temporary .txt directory must be cleaned up on failure")
        }
    }

    @MainActor
    func testCircleShareExecutorRespectsCancellationAfterEveryAwaitBeforeOffersStart() async throws {
        let root = FileManager.default.temporaryDirectory.appending(path: "circle-cancel-\(UUID().uuidString)", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }

        let imageFile = root.appending(path: "big.png")
        try Data("large-image".utf8).write(to: imageFile)

        let imageID = UUID()
        let textID = UUID()
        let imageClip = PasteItem(id: imageID, type: .image, text: "big.png")
        let textClip = PasteItem(id: textID, type: .plainText, text: "Context")

        var draft = MultiTeamShareState(destination: .circle)
        draft.devices = ["mac-1"]
        draft.circleNote = "Note"
        let plan = try draft.circleSharePlan(for: [textClip, imageClip], expectedIDs: [textID, imageID])

        @MainActor
        final class Probe {
            var offersStarted = false
            var offerCalled = false
            var syncCalled = false
        }
        let probe = Probe()
        let (enteredPrep, signalPrep) = AsyncStream.makeStream(of: CheckedContinuation<Void, Never>.self)

        let task = Task { @MainActor in
            defer { signalPrep.finish() }
            return try await CircleShareExecutor.execute(
                plan: plan,
                clips: [textClip, imageClip],
                requireVisible: { _ in },
                prepareAttachments: { _ in
                    await withCheckedContinuation { signalPrep.yield($0) }
                    return [imageFile]
                },
                textRepresentations: { NativeItemText(text: $0.text, html: nil, rtf_b64: nil) },
                offerFiles: { _, _, _, _, onStart in
                    onStart?()
                    probe.offerCalled = true
                    throw SharedBridgeError(message: "Should never start offers after cancellation")
                },
                syncClip: { _, _ in
                    probe.syncCalled = true
                    return true
                },
                onOffersStarting: { probe.offersStarted = true },
                temporaryRoot: root
            )
        }

        var iterator = enteredPrep.makeAsyncIterator()
        guard let resumePrep = await iterator.next() else {
            return XCTFail("Expected prepareAttachments to start")
        }
        task.cancel()
        resumePrep.resume()

        do {
            _ = try await task.value
            XCTFail("Expected CancellationError")
        } catch is CancellationError {
            XCTAssertFalse(probe.offersStarted)
            XCTAssertFalse(probe.offerCalled)
            XCTAssertFalse(probe.syncCalled)
            let remaining = try FileManager.default.contentsOfDirectory(atPath: root.path)
            XCTAssertEqual(remaining, ["big.png"], "Only fixture file should remain; temp share dir must be removed")
        }
    }

    @MainActor
    func testCircleShareExecutorNeverReportsFalseSuccessOnFailedOrUnconfirmedOffersOrZeroSyncs() async throws {
        let root = FileManager.default.temporaryDirectory.appending(path: "circle-fail-\(UUID().uuidString)", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }

        let imageFile = root.appending(path: "shot.png")
        try Data("png".utf8).write(to: imageFile)

        let imageID = UUID()
        let textID = UUID()
        let imageClip = PasteItem(id: imageID, type: .image, text: "shot.png")
        let textClip = PasteItem(id: textID, type: .plainText, text: "Note")

        var draft = MultiTeamShareState(destination: .circle)
        draft.devices = ["mac-1"]

        // 1. All offers failed (even when retryablePeerIds is non-empty!) MUST throw, never succeed.
        let imagePlan = try draft.circleSharePlan(for: [imageClip], expectedIDs: [imageID])
        let failedBatch = SendBatchState(
            stageDir: root,
            retainToken: UUID(),
            stagedPaths: [imageFile.path],
            sourceItemIDs: [imageID],
            recipients: [
                SendRecipientState(
                    peerId: "mac-1", peerName: "Mac",
                    phase: .failed("Clip is not allowed in this Space."),
                    errorMessage: "Clip is not allowed in this Space."
                )
            ]
        )
        XCTAssertEqual(failedBatch.retryablePeerIds, ["mac-1"])
        let failedOffer = SendBatchOfferResult(
            batch: failedBatch, startedCount: 0, failedPeerIds: ["mac-1"],
            unconfirmedCount: 0, feedbackMessage: "Couldn't send to Mac"
        )
        XCTAssertTrue(failedOffer.isAllFailed)
        XCTAssertEqual(failedOffer.primaryFailureMessage, "Clip is not allowed in this Space.")

        do {
            _ = try await CircleShareExecutor.execute(
                plan: imagePlan,
                clips: [imageClip],
                requireVisible: { _ in },
                prepareAttachments: { _ in [imageFile] },
                textRepresentations: { NativeItemText(text: $0.text, html: nil, rtf_b64: nil) },
                offerFiles: { _, _, _, _, _ in failedOffer },
                syncClip: { _, _ in true },
                temporaryRoot: root
            )
            XCTFail("All-failed offer must throw instead of reporting success")
        } catch {
            XCTAssertEqual(error.localizedDescription, "Clip is not allowed in this Space.")
        }

        // 2. Mixed batch: failed attachment offer aborts BEFORE syncing text clips.
        let mixedPlan = try draft.circleSharePlan(for: [imageClip, textClip], expectedIDs: [imageID, textID])
        @MainActor
        final class SyncProbe {
            var called = false
        }
        let syncProbe = SyncProbe()
        do {
            _ = try await CircleShareExecutor.execute(
                plan: mixedPlan,
                clips: [imageClip, textClip],
                requireVisible: { _ in },
                prepareAttachments: { _ in [imageFile] },
                textRepresentations: { NativeItemText(text: $0.text, html: nil, rtf_b64: nil) },
                offerFiles: { _, _, _, _, _ in failedOffer },
                syncClip: { _, _ in
                    syncProbe.called = true
                    return true
                },
                temporaryRoot: root
            )
            XCTFail("Failed attachment offer in mixed batch must throw")
        } catch {
            XCTAssertFalse(syncProbe.called)
        }

        // 3. Unconfirmed-only offer must NOT report fullyConfirmed success.
        let unconfirmedBatch = SendBatchState(
            stagedPaths: [imageFile.path],
            sourceItemIDs: [imageID],
            recipients: [
                SendRecipientState(peerId: "mac-1", peerName: "Mac", phase: .unconfirmed("Interrupted"))
            ]
        )
        let unconfirmedOffer = SendBatchOfferResult(
            batch: unconfirmedBatch, startedCount: 0, failedPeerIds: [],
            unconfirmedCount: 1, feedbackMessage: "Check active transfers before retrying"
        )
        let unconfirmedResult = try CircleShareExecutor.evaluateOfferResult(unconfirmedOffer, totalPeers: 1)
        XCTAssertFalse(unconfirmedResult.fullyConfirmed)
        XCTAssertTrue(unconfirmedResult.message.contains("couldn’t be confirmed"))

        // 4. Workspace sync with 0 acknowledged MUST throw, never report success.
        let textPlan = try draft.circleSharePlan(for: [textClip], expectedIDs: [textID])
        do {
            _ = try await CircleShareExecutor.execute(
                plan: textPlan,
                clips: [textClip],
                requireVisible: { _ in },
                prepareAttachments: { _ in [] },
                textRepresentations: { NativeItemText(text: $0.text, html: nil, rtf_b64: nil) },
                offerFiles: { _, _, _, _, _ in failedOffer },
                syncClip: { _, _ in false },
                temporaryRoot: root
            )
            XCTFail("Zero acknowledged workspace.sync must throw instead of reporting success")
        } catch {
            XCTAssertTrue(error is SharedBridgeError)
        }
    }
}
