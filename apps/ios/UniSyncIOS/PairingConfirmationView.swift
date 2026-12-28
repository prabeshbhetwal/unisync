import SwiftUI
import UIKit

/// Presents the invitation that is waiting for a decision. Swiping the sheet away means Cancel.
struct PairingConfirmation: ViewModifier {
    @EnvironmentObject private var store: UniSyncStore
    let request: PairingRequest?

    func body(content: Content) -> some View {
        content.sheet(isPresented: Binding(
            get: { request != nil },
            // The owner can change while the sheet is up. Only a real dismissal cancels the invitation.
            set: { if !$0, request != nil { store.dismissPairingRequest() } }
        )) {
            PairingConfirmationView()
                .presentationDragIndicator(.visible)
                .presentationDetents([.medium, .large])
        }
    }
}

private struct PairingConfirmationView: View {
    @EnvironmentObject private var appearance: UniSyncAppearance
    @EnvironmentObject private var store: UniSyncStore
    @Environment(\.colorScheme) private var scheme

    private var effectiveScheme: ColorScheme { appearance.effectiveScheme(for: scheme) }

    var body: some View {
        NavigationStack {
            if let request = store.pairingRequest { content(request) }
        }
        .interactiveDismissDisabled(store.joiningPairing)
    }

    private func content(_ request: PairingRequest) -> some View {
        List {
            Section {
                if request.circleChanged {
                    Label("Your devices changed. Check this again before you continue.",
                          systemImage: "exclamationmark.triangle")
                        .font(.subheadline)
                }
                VStack(alignment: .leading, spacing: 4) {
                    Text(request.invitation.host)
                        .font(.headline)
                        .accessibilityIdentifier("pairing.host")
                    if request.invitation.name != nil {
                        Text("This is the name the invitation gives.")
                            .font(.footnote)
                            .foregroundStyle(.secondaryText)
                    }
                }
                Text(request.sharing(on: UIDevice.current.localizedModel))
                    .font(.subheadline)
                if let consequence = request.consequence {
                    Text(consequence)
                        .font(.subheadline.weight(request.replacesCircle ? .semibold : .regular))
                        .accessibilityIdentifier("pairing.consequence")
                }
            }
            .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))

            Section {
                if let error = store.pairingRequestError {
                    Label(error, systemImage: "exclamationmark.circle")
                        .font(.subheadline)
                        .foregroundStyle(UniSyncTokens.color("status.danger.fg", effectiveScheme))
                        .accessibilityIdentifier("pairing.error")
                }
                Button(store.joiningPairing ? "Joining…" : request.confirmTitle) { store.confirmPairing(request) }
                    .buttonStyle(UniSyncProminentButtonStyle(
                        accent: appearance.accent, schemeOverride: effectiveScheme, fullWidth: true))
                    .accessibilityIdentifier("pairing.confirm")
                Button("Cancel") { store.dismissPairingRequest() }
                    .buttonStyle(UniSyncSecondaryButtonStyle(schemeOverride: effectiveScheme, fullWidth: true))
                    .accessibilityIdentifier("pairing.cancel")
            }
            .disabled(store.joiningPairing)
            .listRowBackground(Color.clear)
            .listRowSeparator(.hidden)
        }
        .scrollContentBackground(.hidden)
        .background(UniSyncTokens.color("surface.canvas", effectiveScheme))
        .navigationTitle(request.title)
        .navigationBarTitleDisplayMode(.inline)
        .onChange(of: store.pairingRequestError) { _, error in
            if let error { AccessibilityNotification.Announcement(error).post() }
        }
    }
}
