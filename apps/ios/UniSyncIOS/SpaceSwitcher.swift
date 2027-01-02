import SwiftUI

/// The Clips title while Spaces is on. Tap it to choose which space the history shows.
struct SpaceSwitcher: View {
    @EnvironmentObject private var store: UniSyncStore
    @EnvironmentObject private var appearance: UniSyncAppearance
    @Environment(\.colorScheme) private var scheme
    let summary: WorkspaceSummary
    @State private var switching = false

    var body: some View {
        Menu {
            Picker("Show in history", selection: Binding(get: { summary.scope }, set: choose)) {
                Text("Personal").tag("personal")
                Text("Work").tag("work")
                Text("Both").tag("both")
            }
        } label: {
            HStack(spacing: 4) {
                Text(summary.spaceTitle ?? "Clips").font(.headline)
                Image(systemName: "chevron.down").font(.caption.weight(.semibold))
            }
            .foregroundStyle(UniSyncTokens.color("text.primary", appearance.effectiveScheme(for: scheme)))
            .frame(minHeight: 44)
            .contentShape(Rectangle())
        }
        .disabled(switching)
        .accessibilityIdentifier("clipboard.spaceSwitcher")
        .accessibilityLabel("Space")
        .accessibilityValue(summary.spaceTitle ?? "")
        .accessibilityHint("Chooses which space the history shows")
    }

    private func choose(_ scope: String) {
        guard scope != summary.scope, !switching else { return }
        switching = true
        Task {
            defer { switching = false }
            do {
                _ = try await MobileWorkspace.request("spaces.scope", ["scope": scope])
                store.refresh()
            } catch {
                store.showToast("Couldn’t switch space. Try again.", kind: .warning)
            }
        }
    }
}
