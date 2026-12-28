import SwiftUI

/// The bar at the bottom of every tab: four places and More, each with its name.
struct FloatingDock: View {
    @EnvironmentObject private var appearance: UniSyncAppearance
    @EnvironmentObject private var store: UniSyncStore
    @Environment(\.colorScheme) private var scheme
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.displayScale) private var displayScale
    @Binding var navigation: DockNavigation

    private var colors: ColorScheme { appearance.effectiveScheme(for: scheme) }

    var body: some View {
        HStack(spacing: 2) {
            ForEach(DockTab.allCases) { tab in
                Button { navigation.tab = tab } label: {
                    label(tab.rawValue, symbol: tab.symbol, active: tab == navigation.tab, badge: badge(tab) > 0)
                }
                .keyboardShortcut(KeyEquivalent(Character("\((DockTab.allCases.firstIndex(of: tab) ?? 0) + 1)")), modifiers: .command)
                .accessibilityIdentifier("dock.\(tab.rawValue)")
                .accessibilityLabel(tab.rawValue)
                .accessibilityValue(badge(tab) > 0 ? "\(badge(tab)) pending" : "")
                .accessibilityAddTraits(tab == navigation.tab ? .isSelected : [])
            }
            Button { navigation.open(.shelf) } label: {
                label("More", symbol: "ellipsis", active: false, badge: pending > 0)
            }
            // Only this button starts the pull, so scrolling near the bar never opens the sheet.
            .simultaneousGesture(DragGesture(minimumDistance: 20).onEnded { navigation.pullUp($0.translation) })
            .accessibilityIdentifier("dock.shelf")
            .accessibilityLabel("More")
            .accessibilityValue(pending > 0 ? "\(pending) pending" : "")
        }
        .buttonStyle(.plain)
        // Five names have to fit across the narrowest phone. Hold a button to see its name at full size.
        .dynamicTypeSize(...DynamicTypeSize.xLarge)
        .padding(5)
        .floatingSurface(Capsule(), scheme: colors)
        .overlay { Capsule().strokeBorder(UniSyncTokens.color("border.default", colors), lineWidth: 1 / displayScale) }
        .shadow(color: .black.opacity(0.12), radius: 12, y: 4)
        .frame(maxWidth: 520)
        .padding(.horizontal, 12)
        .padding(.vertical, 6)
        .animation(reduceMotion ? nil : .snappy(duration: 0.23), value: navigation.tab)
    }

    private var pending: Int { store.workspaceSummary?.pending ?? 0 }

    private func badge(_ tab: DockTab) -> Int {
        switch tab {
        case .clips: store.pendingClipboardBadgeCount
        case .transfers: store.pendingTransferBadgeCount
        case .codes, .settings: 0
        }
    }

    private func label(_ title: String, symbol: String, active: Bool, badge: Bool) -> some View {
        let accent = appearance.accent
        return VStack(spacing: 3) {
            Image(systemName: symbol)
                .symbolVariant(active ? .fill : .none)
                .font(.body.weight(.medium))
                .frame(height: 20)
                .overlay(alignment: .topTrailing) {
                    if badge { Circle().fill(accent.fg(for: colors)).frame(width: 7, height: 7).offset(x: 6, y: -2) }
                }
            Text(title).font(.caption.weight(active ? .semibold : .medium)).lineLimit(1).fixedSize()
        }
        .foregroundStyle(active ? accent.fg(for: colors) : UniSyncTokens.color("text.secondary", colors))
        .frame(maxWidth: .infinity, minHeight: 48)
        .background(active ? accent.color("subtle", for: colors) : .clear, in: Capsule())
        .overlay { if active { Capsule().strokeBorder(accent.color("border", for: colors), lineWidth: 1) } }
        .contentShape(Capsule())
        .accessibilityShowsLargeContentViewer { Label(title, systemImage: symbol) }
    }
}

/// Lets every page scroll clear of the dock. A `NavigationStack` ignores a SwiftUI `safeAreaInset` set outside
/// it, so the room is added to the tab controller, which hands it to each page.
struct DockClearance: UIViewControllerRepresentable {
    let height: CGFloat

    func makeUIViewController(context: Context) -> Probe { Probe() }

    func updateUIViewController(_ probe: Probe, context: Context) {
        probe.height = height
        probe.apply()
    }

    final class Probe: UIViewController {
        var height: CGFloat = 0

        override func viewWillAppear(_ animated: Bool) {
            super.viewWillAppear(animated)
            apply()
        }

        func apply() {
            guard let tabs = tabBarController, tabs.additionalSafeAreaInsets.bottom != height else { return }
            tabs.additionalSafeAreaInsets.bottom = height
        }
    }
}
