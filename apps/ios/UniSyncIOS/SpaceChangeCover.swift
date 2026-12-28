import SwiftUI

/// Covers an open clip until UniSync confirms that it may be shown in the current Space, and again
/// each time the Space changes. Closes the clip when it is not allowed there.
struct SpaceChangeCover: ViewModifier {
    @EnvironmentObject private var store: UniSyncStore
    @EnvironmentObject private var appearance: UniSyncAppearance
    @Environment(\.colorScheme) private var scheme
    let itemID: UUID
    /// Closes anything the clip opened on top of itself, which this cover cannot reach.
    var onCover: () -> Void = {}
    let close: () -> Void

    @State private var gate = ClipVisibilityGate<WorkspaceSummary.Access?>()

    private var space: WorkspaceSummary.Access? { store.workspaceSummary?.access }
    private var covered: Bool { store.nativeMode && !gate.shows(in: space) }

    func body(content: Content) -> some View {
        content
            .opacity(covered ? 0 : 1)
            .hiddenFromAccessibility(while: covered)
            .overlay {
                if covered {
                    VStack(spacing: 16) {
                        ProgressView("Checking this clip…")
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
            .task(id: space) { await check(in: space) }
    }

    private func check(in space: WorkspaceSummary.Access?) async {
        guard store.nativeMode else { return }
        let question = gate.ask()
        while !Task.isCancelled {
            let answer = await MobileWorkspace.visibility(of: itemID)
            // The Space can change while the read is under way. Its reply is then no answer for the new Space.
            guard !Task.isCancelled, gate.answer(answer, to: question, in: space) else { return }
            switch answer {
            case .visible: return
            case .hidden:
                store.showToast("Clip unavailable in this space", symbol: "lock.fill", kind: .warning)
                close()
                return
            case .unknown:
                // Stay covered. A failed read is no permission to show the clip.
                try? await Task.sleep(for: .seconds(2))
            }
        }
    }
}

private extension View {
    /// Leaves the content's own accessibility settings alone while `hidden` is false. A plain
    /// `accessibilityHidden(false)` on the outside can override them, and iOS 17 has no other choice.
    @ViewBuilder
    func hiddenFromAccessibility(while hidden: Bool) -> some View {
        if #available(iOS 18, *) {
            accessibilityHidden(true, isEnabled: hidden)
        } else {
            accessibilityHidden(hidden)
        }
    }
}
