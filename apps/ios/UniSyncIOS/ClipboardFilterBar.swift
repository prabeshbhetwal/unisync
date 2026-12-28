import SwiftUI

/// One row above the clips: which device, pinned only, and the shared type filters.
struct ClipboardFilterBar: View {
    @EnvironmentObject private var appearance: UniSyncAppearance
    @EnvironmentObject private var store: UniSyncStore
    @Environment(\.colorScheme) private var scheme

    private var colors: ColorScheme { appearance.effectiveScheme(for: scheme) }

    var body: some View {
        // Whole chips only. Filters that do not fit move under More.
        ViewThatFits(in: .horizontal) {
            ForEach((0...ShelfTypeFilter.allCases.count).reversed(), id: \.self) { row(showing: $0) }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, 16)
        .padding(.bottom, 4)
        .dynamicTypeSize(...DynamicTypeSize.accessibility2)
        .background(UniSyncTokens.color("surface.canvas", colors))
        .overlay(alignment: .bottom) {
            Rectangle().fill(UniSyncTokens.color("border.subtle", colors)).frame(height: 0.5)
        }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("clipboard.smartViews")
    }

    private func row(showing count: Int) -> some View {
        HStack(spacing: 6) {
            deviceMenu
            Button { store.pinnedOnly.toggle() } label: {
                FilterChip(symbol: store.pinnedOnly ? "pin.fill" : "pin", selected: store.pinnedOnly)
            }
            .accessibilityIdentifier("smartView.Pinned")
            .accessibilityLabel("Pinned only")
            .accessibilityAddTraits(store.pinnedOnly ? .isSelected : [])
            ForEach(ShelfTypeFilter.allCases.prefix(count)) { filter in
                Button { store.filter = filter } label: {
                    FilterChip(title: filter.title, selected: store.filter == filter)
                }
                .accessibilityIdentifier("smartView.\(filter.title)")
                .accessibilityLabel(filter.title)
                .accessibilityValue(countLabel(filter))
                .accessibilityAddTraits(store.filter == filter ? .isSelected : [])
            }
            if count < ShelfTypeFilter.allCases.count { moreMenu(after: count) }
        }
        .buttonStyle(.plain)
    }

    private func moreMenu(after count: Int) -> some View {
        let hidden = Array(ShelfTypeFilter.allCases.dropFirst(count))
        let active = hidden.contains(store.filter)
        return Menu {
            ForEach(hidden) { filter in
                Button { store.filter = filter } label: {
                    Label(filter.title, systemImage: store.filter == filter ? "checkmark" : filter.symbol)
                }
                .accessibilityIdentifier("smartView.\(filter.title)")
            }
        } label: {
            FilterChip(title: active ? store.filter.title : "More", trailing: "chevron.down", selected: active)
        }
        .accessibilityIdentifier("smartView.more")
        .accessibilityLabel("More filters")
        .accessibilityValue(active ? store.filter.title : "")
    }

    private var deviceMenu: some View {
        let peer = store.circle.peers.first { $0.deviceId == store.selectedPeerFilterID }
        let own = store.selectedPeerFilterID == "local-self"
        return Menu {
            option(nil, "All devices", symbol: "laptopcomputer.and.iphone")
            option("local-self", store.deviceName, symbol: "iphone")
            ForEach(store.circle.peers) { peer in
                option(peer.deviceId, "\(peer.name) · \(peer.online ? "Online" : "Offline")", symbol: peer.platformSymbol)
            }
            Divider()
            Button("Pair a device", systemImage: "plus") { store.showCircle = true }
                .accessibilityIdentifier("clipboard.pairShortcut")
        } label: {
            FilterChip(symbol: peer?.platformSymbol ?? (own ? "iphone" : "laptopcomputer.and.iphone"),
                       trailing: "chevron.down", selected: store.selectedPeerFilterID != nil)
        }
        .accessibilityIdentifier("peerFilter")
        .accessibilityLabel("Show clips from")
        .accessibilityValue(peer?.name ?? (own ? store.deviceName : "All devices"))
    }

    private func option(_ id: String?, _ title: String, symbol: String) -> some View {
        Button { store.selectedPeerFilterID = id } label: {
            Label(title, systemImage: store.selectedPeerFilterID == id ? "checkmark" : symbol)
        }
        .accessibilityIdentifier("peerFilter.\(id ?? "all")")
    }

    private func countLabel(_ filter: ShelfTypeFilter) -> String {
        guard let count = store.clipCount(for: filter), count > 0 else { return "" }
        return "\(count) \(count == 1 ? "clip" : "clips")"
    }
}

/// The one selected style: accent tint, accent border.
struct FilterChip: View {
    var symbol: String?
    var title: String?
    var trailing: String?
    let selected: Bool
    @EnvironmentObject private var appearance: UniSyncAppearance
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        let colors = appearance.effectiveScheme(for: scheme)
        HStack(spacing: 4) {
            if let symbol { Image(systemName: symbol).font(.subheadline.weight(.medium)) }
            if let title { Text(title).font(.subheadline.weight(.medium)).lineLimit(1) }
            if let trailing { Image(systemName: trailing).font(.caption.weight(.medium)) }
        }
        .fixedSize()
        .padding(.horizontal, 10)
        .frame(minWidth: 40, minHeight: 34)
        .foregroundStyle(selected ? appearance.accent.fg(for: colors) : UniSyncTokens.color("text.primary", colors))
        .background(selected ? appearance.accent.color("subtle", for: colors) : UniSyncTokens.color("surface.raised", colors), in: Capsule())
        .overlay {
            Capsule().strokeBorder(
                selected ? appearance.accent.color("border", for: colors) : UniSyncTokens.color("border.default", colors), lineWidth: 1)
        }
        .frame(minWidth: 44, minHeight: 44)
        .contentShape(Rectangle())
    }
}
