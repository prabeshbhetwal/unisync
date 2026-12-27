import LocalAuthentication

/// Confirms that the person holding the device owns it, before Personal clips come back into view.
enum OwnerCheck {
    enum Outcome: Equatable {
        case confirmed
        case declined
        /// iOS could not ask at all. Carries what the person can do about it.
        case unavailable(String)
    }

    static func ask() async -> Outcome {
        let context = LAContext()
        var problem: NSError?
        guard context.canEvaluatePolicy(.deviceOwnerAuthentication, error: &problem) else {
            // The owner asked for this check, so a check that cannot run must not count as passed.
            if problem?.code == LAError.Code.passcodeNotSet.rawValue {
                return .unavailable(
                    "Work Safe stays on because this device has no passcode. Set one in iOS Settings, then try again."
                )
            }
            let detail = problem?.localizedDescription ?? "iOS can’t confirm it’s you right now."
            return .unavailable("Work Safe stays on. \(detail)")
        }
        let passed = try? await context.evaluatePolicy(
            .deviceOwnerAuthentication, localizedReason: "Show your Personal clips"
        )
        return passed == true ? .confirmed : .declined
    }

    @MainActor
    static func setWorkSafe(_ enabled: Bool, on controller: QuickShelfController) async {
        if !enabled, controller.spaces.requireBiometricPersonalUnlock {
            switch await ask() {
            case .confirmed: break
            case .declined: return
            case .unavailable(let explanation):
                controller.errorMessage = explanation
                return
            }
        }
        await controller.setWorkSafe(enabled)
    }
}
