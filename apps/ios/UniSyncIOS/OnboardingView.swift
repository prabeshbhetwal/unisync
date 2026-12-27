import SwiftUI

struct OnboardingView: View {
    enum Destination { case local, personal, teams }
    let complete: (Destination) -> Void
    @EnvironmentObject private var appearance: UniSyncAppearance
    @Environment(\.colorScheme) private var scheme

    private var effectiveScheme: ColorScheme { appearance.effectiveScheme(for: scheme) }

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 24) {
                    UniSyncLogoMark()
                        .frame(width: 72, height: 72)

                    VStack(alignment: .leading, spacing: 8) {
                        Text("Your clipboard, everywhere. Encrypted.")
                            .font(.largeTitle.bold())
                            .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                        Text("Sync clipboard history with devices you own. In Teams, other people only receive items you choose to send.")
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

                    SectionCard {
                        VStack(alignment: .leading, spacing: 12) {
                            Text("Make it yours")
                                .font(.headline)
                            Picker("Appearance", selection: $appearance.mode) {
                                ForEach(ThemeMode.allCases) { Text($0.displayName).tag($0) }
                            }
                            .pickerStyle(.segmented)
                            AccentPicker()
                        }
                    }
                }
                .frame(maxWidth: 560, alignment: .leading)
                .padding(24)
            }
            .background(UniSyncTokens.color("surface.canvas", effectiveScheme))
            .safeAreaInset(edge: .bottom) {
                VStack(spacing: 10) {
                    Button("Start Local") { complete(.local) }
                        .buttonStyle(UniSyncProminentButtonStyle(accent: appearance.accent, schemeOverride: effectiveScheme, fullWidth: true))
                    Button("Join or create a team") { complete(.teams) }
                        .buttonStyle(UniSyncSecondaryButtonStyle(schemeOverride: effectiveScheme, fullWidth: true))
                    Button("Sync my own devices") { complete(.personal) }
                        .buttonStyle(UniSyncSecondaryButtonStyle(schemeOverride: effectiveScheme, fullWidth: true))
                }
                .frame(maxWidth: 560)
                .padding(.horizontal, 24)
                .padding(.vertical, 12)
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
