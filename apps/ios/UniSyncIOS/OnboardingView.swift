import SwiftUI

struct OnboardingView: View {
    enum Destination { case local, personal, teams }
    let complete: (Destination) -> Void
    @EnvironmentObject private var appearance: UniSyncAppearance
    @Environment(\.colorScheme) private var scheme
    @Environment(\.dynamicTypeSize) private var typeSize

    private var effectiveScheme: ColorScheme { appearance.effectiveScheme(for: scheme) }

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 24) {
                    UniSyncLogoMark()
                        .frame(width: 72, height: 72)

                    VStack(alignment: .leading, spacing: 8) {
                        Text("Your clipboard, everywhere. Encrypted.")
                            .font(.largeTitle.weight(.semibold))
                            .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                        Text("Sync clipboard history with devices you own. In a team, other people only get what you choose to send.")
                            .font(.body)
                            .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                    }

                    SectionCard {
                        VStack(alignment: .leading, spacing: 14) {
                            Label("End-to-end encrypted with keys only your devices hold.", systemImage: "checkmark.shield")
                                .font(.subheadline)
                            Label("iOS asks before reading your clipboard. Capture happens only when you choose it.", systemImage: "doc.on.clipboard")
                                .font(.subheadline)
                            Label("iOS will ask to find devices on your network. UniSync needs this to pair and sync nearby.", systemImage: "network")
                                .font(.subheadline)
                            Label("Sensitive items and unpaired devices are never synced.", systemImage: "lock")
                                .font(.subheadline)
                        }
                    }

                    // At the largest sizes three buttons fill the screen, so they scroll with the page.
                    if typeSize.isAccessibilitySize { choices }
                }
                .frame(maxWidth: 560, alignment: .leading)
                .padding(24)
            }
            .background(UniSyncTokens.color("surface.canvas", effectiveScheme))
            .safeAreaInset(edge: .bottom) {
                if !typeSize.isAccessibilitySize {
                    choices
                        .frame(maxWidth: 560)
                        .padding(.horizontal, 24)
                        .padding(.vertical, 12)
                        .frame(maxWidth: .infinity)
                        .background(UniSyncTokens.color("surface.base", effectiveScheme))
                        .overlay(alignment: .top) {
                            Rectangle()
                                .fill(UniSyncTokens.color("border.subtle", effectiveScheme))
                                .frame(height: 1)
                        }
                }
            }
        }
    }

    private var choices: some View {
        VStack(spacing: 10) {
            Button("Sync my own devices") { complete(.personal) }
                .buttonStyle(UniSyncProminentButtonStyle(accent: appearance.accent, schemeOverride: effectiveScheme, fullWidth: true))
            Button("Create or join a team") { complete(.teams) }
                .buttonStyle(UniSyncSecondaryButtonStyle(schemeOverride: effectiveScheme, fullWidth: true))
            Button("Use on this \(UIDevice.current.localizedModel) only") { complete(.local) }
                .buttonStyle(UniSyncSecondaryButtonStyle(schemeOverride: effectiveScheme, fullWidth: true))
                .accessibilityIdentifier("onboarding.local")
        }
    }
}
