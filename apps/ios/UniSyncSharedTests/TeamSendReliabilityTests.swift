import XCTest

final class TeamSendReliabilityTests: XCTestCase {
    func testReviewNamesTheClipsAndThePeople() {
        XCTAssertEqual(TeamSendReview.title(clips: 1, names: ["Asha"], team: "Studio"), "Send 1 clip to Asha in Studio?")
        let two = TeamSendReview.title(clips: 3, names: ["Asha", "Ben"], team: "Studio")
        XCTAssertTrue(two.hasPrefix("Send 3 clips to Asha"))
        XCTAssertTrue(two.contains("Ben"))
        let many = TeamSendReview.title(clips: 2, names: ["Asha", "Ben", "Chen", "Dee", "Eli"], team: "Studio")
        XCTAssertTrue(many.contains("3 more"))
        XCTAssertFalse(many.contains("Chen"))
    }

    @MainActor
    func testOneFailedStatusReadKeepsUndoAndTheResult() async throws {
        var reads = 0
        var undoDuringFailure: Bool?
        weak var current: MultiTeamDelivery?
        let delivery = MultiTeamDelivery { operation, _ in
            switch operation {
            case "teams.state":
                return ["teams": [["id": "a", "name": "Alpha", "members": [
                    ["id": "me", "name": "Local", "isSelf": true],
                    ["id": "p0", "name": "Other", "isSelf": false]]]]]
            case "dispatch.sendMultiTeam": return ["state": "pending", "undo_id": "u"]
            case "dispatch.multiTeamResult":
                reads += 1
                if reads == 1 { throw SharedBridgeError(message: "Temporary read failure") }
                if reads == 2 {
                    undoDuringFailure = current?.undoAvailable
                    return ["state": "pending", "undo_id": "u"]
                }
                return ["state": "complete", "results": [["team_id": "a", "submitted": true]]]
            default: throw SharedBridgeError(message: "Unexpected operation")
            }
        }
        current = delivery
        var draft = MultiTeamShareState(destination: .teams)
        draft.toggleWhole(ShareTeam(id: "a", name: "Alpha", members: [
            .init(id: "me", name: "Local", isSelf: true), .init(id: "p0", name: "Other", isSelf: false)]))
        let result = try await delivery.send(draft, ids: ["i"], versions: ["i": "v"])
        XCTAssertEqual(result, "Alpha · Submitted")
        XCTAssertEqual(reads, 3)
        XCTAssertEqual(undoDuringFailure, true)
    }
}
