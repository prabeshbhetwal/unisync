import Foundation

/// Decides whether a request to pair may be on screen now. The request itself waits and is never answered here.
struct NearbyPairingHold: Equatable {
    private(set) var heldID: String?
    private var invites = 0

    /// The newest link wins, so a request that was already waiting stays behind the invite.
    mutating func teamInviteOpened(over waiting: NativeNearbyPairing?) {
        heldID = waiting?.request_id
        invites += 1
    }

    /// Ends the hold that `leaving` was read from. Another invite can have opened since, and that one still holds.
    mutating func release(_ leaving: Self) -> Bool {
        guard self == leaving, heldID != nil else { return false }
        heldID = nil
        return true
    }

    /// The buttons do nothing while content is hidden, and the question names a device.
    func shown(_ request: NativeNearbyPairing?, contentHidden: Bool, now: Date = Date()) -> NativeNearbyPairing? {
        guard let request, !contentHidden, request.request_id != heldID, request.needsAnswer(at: now) else { return nil }
        return request
    }
}

extension NativeNearbyPairing {
    /// The other device asked, and this device can still answer.
    func needsAnswer(at now: Date = Date()) -> Bool {
        incoming && approved != true && (expires_at_ms.map { Double($0) > now.timeIntervalSince1970 * 1000 } ?? true)
    }

    /// This device approved and the other one has not answered yet, whichever side asked first.
    var isWaitingForOtherDevice: Bool { approved == true }

    /// A request that came by PIN or QR has no six digits to name.
    var waitingText: String {
        verification_code.isEmpty
            ? "You approved \(device_name). Waiting for the other device."
            : "You approved code \(verification_code). Waiting for \(device_name) to approve too."
    }
}
