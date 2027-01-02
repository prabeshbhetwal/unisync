import Foundation

/// Decides whether a request to pair may be on screen now. The request itself waits and is never answered here.
struct NearbyPairingHold {
    private(set) var heldID: String?

    /// The newest link wins, so a request that was already waiting stays behind the invite.
    mutating func teamInviteOpened(over waiting: NativeNearbyPairing?) { heldID = waiting?.request_id }
    mutating func panelClosed() { heldID = nil }

    /// The buttons do nothing while content is hidden, and the question names a device.
    func shown(_ request: NativeNearbyPairing?, contentHidden: Bool) -> NativeNearbyPairing? {
        contentHidden || request?.request_id == heldID ? nil : request
    }
}

extension NativeNearbyPairing {
    /// This device approved and the other one has not answered yet, whichever side asked first.
    var isWaitingForOtherDevice: Bool { approved == true }

    /// A request that came by PIN or QR has no six digits to name.
    var waitingText: String {
        verification_code.isEmpty
            ? "You approved \(device_name). Waiting for the other device."
            : "You approved code \(verification_code). Waiting for \(device_name) to approve too."
    }
}
