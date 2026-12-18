import Foundation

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
        let reply = await Task.detached(priority: .userInitiated) {
            UniSyncIOSBridge.shared.workspace(operation, arguments)
        }.value
        guard let result = try? JSONSerialization.jsonObject(with: Data(reply.utf8)) as? [String: Any] else {
            throw RequestError(message: "Invalid workspace response")
        }
        guard result["ok"] as? Bool == true, let data = result["data"] as? [String: Any] else {
            throw RequestError(message: result["error"] as? String ?? "UniSync is unavailable")
        }
        return data
    }
}
