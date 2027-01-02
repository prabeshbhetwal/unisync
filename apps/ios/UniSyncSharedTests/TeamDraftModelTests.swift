import XCTest

/// Runs the real Send to team draft. Only the engine's replies are made up.
@MainActor
final class TeamDraftModelTests: XCTestCase {
    fileprivate static let clip = "aaaaaaaa-0000-0000-0000-00000000000a"

    @MainActor
    private final class Engine {
        var teams: [[String: Any]] = []
        var offline = false
        var clipReads = 0
        var stateReads = 0
        var completion: [String: Any]?
        var duringState: () -> Void = {}
        var slowList = false
        var listing = false

        func reply(_ operation: String, _ args: [String: Any]) throws -> [String: Any] {
            if offline { throw URLError(.notConnectedToInternet) }
            switch operation {
            case "teams.list": return ["teams": teams]
            case "teams.state":
                stateReads += 1
                duringState()
                var state: [String: Any] = ["teams": teams, "requests": []]
                state["lastJoinedRequest"] = completion
                return state
            case "dispatch.clips":
                clipReads += 1
                return ["clips": [["id": TeamDraftModelTests.clip, "review_version": "1", "preview_text": "hi",
                                   "availability": "local_cached", "blob_cached": true]],
                        "local_user_id": "me", "local_device_id": "d0"]
            case "dispatch.screen": return ["verdicts": [["item_id": TeamDraftModelTests.clip]]]
            case "dispatch.receipts": return ["batches": []]
            default: return ["entries": []]
            }
        }

        /// A team this device joined, so somebody else is already in it.
        static func joined(_ id: String) -> [String: Any] {
            ["id": id, "name": "Team \(id)", "members": [
                ["id": "me", "name": "Me", "is_self": true, "devices": [["id": "d0", "name": "Phone", "online": true]]],
                ["id": "sam", "name": "Sam", "devices": [["id": "d2", "name": "Sam Mac", "online": true]]]
            ]]
        }
    }

    private func draft(_ engine: Engine, initialIDs: [String] = []) -> TeamDispatchViewModel {
        TeamDispatchViewModel(initialIDs: initialIDs) { operation, args in
            if operation == "teams.list", engine.slowList {
                engine.listing = true
                try await Task.sleep(for: .milliseconds(100))
            }
            return try engine.reply(operation, args)
        }
    }

    private func assertNobodyPicked(_ model: TeamDispatchViewModel, line: UInt = #line) {
        XCTAssertEqual(model.recipients.map(\.id), ["sam"], line: line)
        XCTAssertEqual(model.sendRoutingScope, .individual, line: line)
        XCTAssertEqual(model.sendTargetDeviceCount, 0, line: line)
        XCTAssertTrue(model.sendSelectedDevicesByUser.values.allSatisfy(\.isEmpty), line: line)
        XCTAssertTrue(model.splitSelectedDevicesByUser.values.allSatisfy(\.isEmpty), "Split must not tick devices", line: line)
        XCTAssertFalse(model.canExecuteTeamSend, line: line)
    }

    func testJoiningAFirstTeamKeepsTheDraftAndPicksNobodyInEitherMode() async {
        let engine = Engine()
        let model = draft(engine)
        await model.refreshAll()
        model.toggleSendClip(Self.clip)
        model.sendNote = "For the launch"

        engine.teams = [Engine.joined("T1")]
        await model.refreshAll()
        model.selectTeam("T1")
        XCTAssertEqual(model.sendSelectedClipIDs, [Self.clip])
        XCTAssertEqual(model.sendNote, "For the launch")
        assertNobodyPicked(model)
        await model.refreshAll()
        assertNobodyPicked(model)
    }

    func testATeamJoinedBeforeTheFirstLoadIsNotChosenForThePerson() async {
        let engine = Engine()
        let model = draft(engine, initialIDs: [Self.clip])
        engine.offline = true
        await model.refreshAll()
        model.left()

        engine.offline = false
        engine.teams = [Engine.joined("T1")]
        model.appeared()
        await model.refreshAll()
        XCTAssertNil(model.activeTeam, "The person has to choose the new team")
        model.selectTeam("T1")
        XCTAssertEqual(model.sendSelectedClipIDs, [Self.clip])
        assertNobodyPicked(model)
    }

    private let request = "11111111-0000-0000-0000-000000000001"

    /// A store with a request to join that was sent from Team and has not been answered.
    private func waitingStore() -> UniSyncStore {
        ClipboardFixture.reply.withLock { $0 = { _, _ in nil } }
        let store = UniSyncStore()
        let name = store.copyBoard.name
        store.teamJoin.track(request)
        addTeardownBlock { @MainActor in
            store.teamJoin.cancel(self.request, accepted: true)
            ClipboardFixture.reply.withLock { $0 = nil }
            UniSyncIOSBridge.onEvent = nil
            UIPasteboard.remove(withName: name)
        }
        return store
    }

    func testAnApprovalAfterComingBackShowsTheNewTeamAndEndsTheRequest() async {
        let engine = Engine()
        let store = waitingStore()
        let model = draft(engine, initialIDs: [Self.clip])
        await model.refreshAll()
        let reads = engine.clipReads
        await model.checkPendingJoin(store) { false }
        XCTAssertEqual(engine.clipReads, reads, "Nothing changed, so the draft must not reload")
        XCTAssertEqual(store.teamJoin.requestID, request)

        engine.teams = [Engine.joined("T1")]
        engine.completion = ["requestId": request, "teamId": "T1"]
        await model.checkPendingJoin(store) { false }
        XCTAssertNil(store.teamJoin.requestID)
        XCTAssertEqual(store.selectedTeamID, "T1")
        XCTAssertEqual(model.teams.map(\.id), ["T1"])
        XCTAssertEqual(model.sendSelectedClipIDs, [Self.clip])
        XCTAssertNil(model.activeTeam, "The person has to choose the new team")
    }

    func testARequestThatEndedWithoutAnAnswerIsClearedAndNotReadAgain() async {
        let engine = Engine()
        let store = waitingStore()
        let model = draft(engine)
        await model.refreshAll()
        let start = Date()
        await model.checkPendingJoin(store, now: start) { false }
        XCTAssertEqual(store.teamJoin.requestID, request, "One missing read can be a join that is being saved")
        await model.checkPendingJoin(store, now: start.addingTimeInterval(6)) { false }
        XCTAssertNil(store.teamJoin.requestID)

        let reads = engine.stateReads
        await model.checkPendingJoin(store, now: start.addingTimeInterval(9)) { false }
        XCTAssertEqual(engine.stateReads, reads, "An ended request must not be looked up again")
    }

    func testAReviewThatStartsDuringTheCheckIsNotInterrupted() async {
        let engine = Engine()
        let store = waitingStore()
        let model = draft(engine, initialIDs: [Self.clip])
        await model.refreshAll()
        let reads = engine.clipReads
        var reviewing = false
        engine.teams = [Engine.joined("T1")]
        engine.completion = ["requestId": request, "teamId": "T1"]
        engine.duringState = { reviewing = true }
        await model.checkPendingJoin(store) { reviewing }
        XCTAssertNil(store.teamJoin.requestID)
        XCTAssertTrue(model.workspaceVerified, "The reviewed send needs the workspace it was checked against")
        XCTAssertEqual(engine.clipReads, reads)
        XCTAssertTrue(model.teams.isEmpty)

        await model.refreshAfterReview()
        XCTAssertEqual(model.teams.map(\.id), ["T1"], "The new team appears once the review is over")
    }

    /// Clearing the request ends the view's polling task while the reload it asked for is still being read.
    func testTheReloadAfterAnApprovalSurvivesTheEndOfPolling() async {
        let engine = Engine()
        let store = waitingStore()
        let model = draft(engine, initialIDs: [Self.clip])
        await model.refreshAll()
        engine.teams = [Engine.joined("T1")]
        engine.completion = ["requestId": request, "teamId": "T1"]
        engine.slowList = true

        let polling = Task { await model.checkPendingJoin(store) { false } }
        while !engine.listing { await Task.yield() }
        XCTAssertNil(store.teamJoin.requestID)
        polling.cancel()
        await polling.value
        XCTAssertEqual(model.teams.map(\.id), ["T1"])
        XCTAssertTrue(model.workspaceVerified)
        XCTAssertEqual(model.sendSelectedClipIDs, [Self.clip])
    }

    func testACancelledReloadIsTriedAgain() async throws {
        let engine = Engine()
        let model = draft(engine, initialIDs: [Self.clip])
        await model.refreshAll()
        engine.teams = [Engine.joined("T1")]
        engine.slowList = true
        let reload = Task { await model.refreshAll() }
        while !engine.listing { await Task.yield() }
        reload.cancel()
        await reload.value
        for _ in 0..<100 where !model.workspaceVerified { try await Task.sleep(for: .milliseconds(20)) }
        XCTAssertTrue(model.workspaceVerified)
        XCTAssertEqual(model.teams.map(\.id), ["T1"])
        XCTAssertNil(model.errorMessage)
    }

    func testLeavingEndsAReloadAndItsRetryUntilThePersonIsBack() async throws {
        for cancelled in [false, true] {
            let engine = Engine()
            let store = waitingStore()
            let model = draft(engine, initialIDs: [Self.clip])
            await model.refreshAll()
            let reads = engine.clipReads
            engine.teams = [Engine.joined("T1")]
            engine.completion = ["requestId": request, "teamId": "T1"]
            engine.slowList = true

            // Once in the reload that the approval started, and once in the retry of a cancelled reload.
            let work = Task {
                if cancelled { await model.refreshAll() } else { await model.checkPendingJoin(store) { false } }
            }
            while !engine.listing { await Task.yield() }
            if cancelled {
                engine.listing = false
                work.cancel()
                while !engine.listing { await Task.yield() }
            }
            model.left()
            await work.value
            try await Task.sleep(for: .milliseconds(300))
            XCTAssertEqual(engine.clipReads, reads, "Nothing may be read after leaving")
            XCTAssertFalse(model.loadingWorkspace)
            XCTAssertFalse(model.workspaceVerified)

            model.appeared()
            await model.refreshAll()
            XCTAssertEqual(model.teams.map(\.id), ["T1"])
            XCTAssertTrue(model.workspaceVerified)
            XCTAssertEqual(model.sendSelectedClipIDs, [Self.clip])
        }
    }

    func testAToolOpenedFromOutsideGoesOnTopOfADraft() {
        XCTAssertEqual(WorkspacePage.opening(.members, from: []), [.tool(.members)])
        XCTAssertEqual(WorkspacePage.opening(.members, from: [.tool(.inbox)]), [.tool(.members)])
        XCTAssertEqual(WorkspacePage.opening(.members, from: [.send]), [.send, .tool(.members)])
        XCTAssertEqual(WorkspacePage.opening(.members, from: [.send, .tool(.members)]), [.send, .tool(.members)])
    }
}
