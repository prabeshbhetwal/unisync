import LocalAuthentication

/// Confirms that the person holding the device owns it, before Personal clips come back into view.
enum OwnerCheck {
    static func passes() async -> Bool {
        let context = LAContext()
        // Without a passcode there is nothing to check against, and refusing would lock the owner out.
        guard context.canEvaluatePolicy(.deviceOwnerAuthentication, error: nil) else { return true }
        return (try? await context.evaluatePolicy(
            .deviceOwnerAuthentication, localizedReason: "Show your Personal clips")) ?? false
    }

    @MainActor
    static func setWorkSafe(_ enabled: Bool, on controller: QuickShelfController) async {
        if !enabled, controller.spaces.requireBiometricPersonalUnlock, await !passes() { return }
        await controller.setWorkSafe(enabled)
    }
}
