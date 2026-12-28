import SwiftUI

/// Shows banners over a screen. A sheet covers the one behind it, so each sheet that can cause a banner hosts its own.
struct ToastOverlay: ViewModifier {
    /// Room kept free at the bottom, for the dock or a row of buttons.
    var clearance: CGFloat = 72
    var enabled = true
    @EnvironmentObject private var store: UniSyncStore
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @AppStorage("workspace.remoteArrivals") private var remoteArrivals = true

    private var transition: AnyTransition {
        reduceMotion ? .opacity : .move(edge: .bottom).combined(with: .opacity)
    }

    private var animation: Animation? { reduceMotion ? nil : .spring(duration: 0.28, bounce: 0.15) }

    func body(content: Content) -> some View {
        content.overlay(alignment: .bottom) {
            if enabled { VStack(spacing: 8) {
                if remoteArrivals, let arrival = store.arrival {
                    ToastBanner(
                        text: "From \(arrival.item.sourceDevice) · \(arrival.item.type.title)",
                        symbol: "arrow.down.circle.fill",
                        kind: .info,
                        actionTitle: "Copy",
                        action: {
                            store.copy(arrival.item)
                            store.dismissArrival()
                        },
                        onDismiss: { store.dismissArrival() }
                    )
                    .transition(transition)
                }
                if let deletion = store.visibleDeleteToast {
                    ToastBanner(
                        text: "Clip deleted",
                        symbol: "trash.slash",
                        kind: .warning,
                        actionTitle: "Undo",
                        action: { store.undo(deletion) },
                        onDismiss: { store.dismissDeleteToast() }
                    )
                    .transition(transition)
                }
                if let toast = store.statusToast {
                    ToastBanner(
                        text: toast.text,
                        symbol: toast.symbol,
                        kind: toast.kind,
                        actionTitle: nil,
                        action: nil,
                        onDismiss: { store.dismissStatusToast() }
                    )
                    .transition(transition)
                }
            }
            .padding(.bottom, clearance)
            .animation(animation, value: store.arrival?.id)
            .animation(animation, value: store.visibleDeleteToast?.id)
            .animation(animation, value: store.statusToast?.id) }
        }
    }
}
