import SwiftUI

/// Keeps an approved nearby request on screen, with a way to take the approval back, until it finishes or expires.
struct NearbyApprovalNotice: View {
    @EnvironmentObject private var store: UniSyncStore
    let prompt: NativeNearbyPairing

    var body: some View {
        HStack(spacing: 12) {
            Text(prompt.waitingText)
                .font(.subheadline.monospacedDigit())
                .frame(maxWidth: .infinity, alignment: .leading)
            Button("Cancel", role: .destructive) { store.respondToNearbyPairing(prompt, approve: false) }
                .accessibilityIdentifier("pairing.approved.cancel")
        }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("pairing.approved.waiting")
    }
}
