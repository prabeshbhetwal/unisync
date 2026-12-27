import Foundation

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
