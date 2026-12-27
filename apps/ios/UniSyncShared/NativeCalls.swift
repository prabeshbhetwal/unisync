import Foundation

/// Engine calls block until the engine answers. They run on their own threads, because a few slow
/// ones on Swift's shared task threads would hold up unrelated work.
enum NativeCalls {
    private static let queue = DispatchQueue(
        label: "org.unisync.ios.native-calls", qos: .userInitiated, attributes: .concurrent
    )

    static func run<Value: Sendable>(_ work: @escaping @Sendable () throws -> Value) async throws -> Value {
        try await withCheckedThrowingContinuation { continuation in
            queue.async { continuation.resume(with: Result(catching: work)) }
        }
    }

    static func run<Value: Sendable>(_ work: @escaping @Sendable () -> Value) async -> Value {
        await withCheckedContinuation { continuation in
            queue.async { continuation.resume(returning: work()) }
        }
    }
}
