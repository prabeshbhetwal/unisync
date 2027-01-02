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

        func reply(_ operation: String, _ args: [String: Any]) throws -> [String: Any] {
            if offline { throw URLError(.notConnectedToInternet) }
            switch operation {
            case "teams.list": return ["teams": teams]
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
        TeamDispatchViewModel(initialIDs: initialIDs) { try engine.reply($0, $1) }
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
        await model.refreshAll()
        XCTAssertNil(model.activeTeam, "The person has to choose the new team")
        model.selectTeam("T1")
        XCTAssertEqual(model.sendSelectedClipIDs, [Self.clip])
        assertNobodyPicked(model)
    }

    func testAnApprovalAfterComingBackShowsTheNewTeam() async {
        let engine = Engine()
        let model = draft(engine, initialIDs: [Self.clip])
        await model.refreshAll()
        let reads = engine.clipReads
        await model.refreshIfTeamsChanged()
        XCTAssertEqual(engine.clipReads, reads, "Nothing changed, so the draft must not reload")

        engine.teams = [Engine.joined("T1")]
        await model.refreshIfTeamsChanged()
        XCTAssertEqual(model.teams.map(\.id), ["T1"])
        XCTAssertEqual(model.sendSelectedClipIDs, [Self.clip])
    }

    func testAToolOpenedFromOutsideGoesOnTopOfADraft() {
        XCTAssertEqual(WorkspacePage.opening(.members, from: []), [.tool(.members)])
        XCTAssertEqual(WorkspacePage.opening(.members, from: [.tool(.inbox)]), [.tool(.members)])
        XCTAssertEqual(WorkspacePage.opening(.members, from: [.send]), [.send, .tool(.members)])
        XCTAssertEqual(WorkspacePage.opening(.members, from: [.send, .tool(.members)]), [.send, .tool(.members)])
    }
}
