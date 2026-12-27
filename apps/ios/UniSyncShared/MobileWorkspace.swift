import Foundation

/// Lets a clip show only after a positive answer for the Space it is shown in.
struct ClipVisibilityGate<Space: Equatable> {
    private var question = 0
    private var allowed: Space?

    /// Starts a new question and withdraws the last answer.
    mutating func ask() -> Int {
        allowed = nil
        question += 1
        return question
    }

    /// Returns `false` for a late reply to an older question, which changes nothing.
    mutating func answer(_ visibility: MobileWorkspace.Visibility, to question: Int, in space: Space) -> Bool {
        guard question == self.question else { return false }
        allowed = visibility == .visible ? .some(space) : nil
        return true
    }

    func shows(in space: Space) -> Bool { allowed.map { $0 == space } ?? false }
}

/// Only the encoded request and reply cross the actor boundary. Native operations
/// can wait for peer responses and must never block SwiftUI's main actor.
@MainActor
enum MobileWorkspace {
    private struct RequestError: LocalizedError {
        let message: String
        var errorDescription: String? { message }
    }

    static func request(_ operation: String, _ args: [String: Any] = [:]) async throws -> [String: Any] {
        guard !operation.utf8.contains(0), JSONSerialization.isValidJSONObject(args) else {
            throw RequestError(message: "Invalid workspace request")
        }
        let arguments = String(decoding: try JSONSerialization.data(withJSONObject: args), as: UTF8.self)
        try Task.checkCancellation()
        let reply = await NativeCalls.run {
            UniSyncIOSBridge.shared.workspace(operation, arguments)
        }
        return try decode(reply)
    }

    enum Visibility: Equatable, Sendable { case visible, hidden, unknown }

    /// Whether a clip exists and belongs to the current Space. `unknown` means the question was not answered.
    static func visibility(of id: UUID) async -> Visibility {
        let reply = await NativeCalls.run {
            UniSyncIOSBridge.shared.workspace("workspace.visible", "{\"item_id\":\"\(id.uuidString)\"}")
        }
        return visibility(reply: reply)
    }

    nonisolated static func visibility(reply: String) -> Visibility {
        do {
            return try decode(reply)["visible"] as? Bool == true ? .visible : .hidden
        } catch {
            // UniSync reports a deleted, expired or other-Space clip as this error, not as `visible: false`.
            return error.localizedDescription == "Item unavailable in the current Space" ? .hidden : .unknown
        }
    }

    private nonisolated static func decode(_ reply: String) throws -> [String: Any] {
        guard let result = try? JSONSerialization.jsonObject(with: Data(reply.utf8)) as? [String: Any] else {
            throw RequestError(message: "Invalid workspace response")
        }
        guard result["ok"] as? Bool == true, let data = result["data"] as? [String: Any] else {
            throw RequestError(message: result["error"] as? String ?? "UniSync is unavailable")
        }
        return data
    }
}
