import SwiftUI

/// Covers an open clip as soon as the Space changes, and closes it unless it is still allowed there.
struct SpaceChangeCover: ViewModifier {
    @EnvironmentObject private var store: UniSyncStore
    @EnvironmentObject private var appearance: UniSyncAppearance
    @Environment(\.colorScheme) private var scheme
    let itemID: UUID
    /// Closes anything the clip opened on top of itself, which this cover cannot reach.
    let onCover: () -> Void
    let close: () -> Void

    /// The Space in which the clip was last known to be allowed.
    @State private var confirmed: WorkspaceSummary.Access?

    init(itemID: UUID, onCover: @escaping () -> Void = {}, close: @escaping () -> Void) {
        self.itemID = itemID
        self.onCover = onCover
        self.close = close
    }

    private var current: WorkspaceSummary.Access? { store.workspaceSummary?.access }
    private var covered: Bool { confirmed != nil && confirmed != current }

    func body(content: Content) -> some View {
        content
            .opacity(covered ? 0 : 1)
            .overlay {
                if covered {
                    VStack(spacing: 16) {
                        ProgressView("The Space changed. Checking this clip…")
                        Button("Close", action: close).buttonStyle(.bordered)
                    }
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .background(UniSyncTokens.color("surface.canvas", appearance.effectiveScheme(for: scheme)))
                    .accessibilityElement(children: .contain)
                    .accessibilityAddTraits(.isModal)
                }
            }
            .onChange(of: covered) { _, covered in
                if covered { onCover() }
            }
            .task(id: current) {
                guard store.nativeMode, let current else { return }
                guard confirmed != nil else {
                    confirmed = current
                    return
                }
                while !Task.isCancelled, confirmed != current {
                    switch await MobileWorkspace.visibility(of: itemID) {
                    case .visible: confirmed = current
                    case .hidden:
                        close()
                        return
                    case .unknown:
                        // Stay covered. A failed read is no permission to show the clip again.
                        try? await Task.sleep(for: .seconds(2))
                    }
                }
            }
    }
}
