import Foundation
import os

/// One answer from another app’s item provider. The first answer counts, and later ones are ignored,
/// so an app that answers twice cannot crash UniSync and one that never answers cannot block it.
final class ProviderReply<Value: Sendable>: Sendable {
    private let waiting: OSAllocatedUnfairLock<CheckedContinuation<Value?, Never>?>

    private init(_ continuation: CheckedContinuation<Value?, Never>) {
        waiting = OSAllocatedUnfairLock(initialState: continuation)
    }

    /// False once an answer arrived or the time ran out. Check it before doing work nobody will use.
    var isWanted: Bool { waiting.withLock { $0 != nil } }

    func send(_ value: Value?) {
        let continuation = waiting.withLock { waiting in
            defer { waiting = nil }
            return waiting
        }
        continuation?.resume(returning: value)
    }

    /// Returns nil when the provider has nothing or misses the deadline.
    @MainActor
    static func wait(
        until deadline: ContinuousClock.Instant, _ start: (ProviderReply<Value>) -> Progress?
    ) async -> Value? {
        var progress: Progress?
        var timer: Task<Void, Never>?
        let value = await withCheckedContinuation { continuation in
            let reply = ProviderReply(continuation)
            progress = start(reply)
            timer = Task.detached {
                try? await Task.sleep(until: deadline, clock: .continuous)
                reply.send(nil)
            }
        }
        timer?.cancel()
        if value == nil { progress?.cancel() }
        return value
    }
}
