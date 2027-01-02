import SwiftUI

struct VerificationCodesView: View {
    @EnvironmentObject private var appearance: UniSyncAppearance
    @Environment(\.colorScheme) private var scheme
    @EnvironmentObject private var store: UniSyncStore
    @State private var detail: PasteItem?

    var body: some View {
        NavigationStack {
            List {
                if store.activeOtps.isEmpty {
                    emptyState.listRowBackground(Color.clear).listRowSeparator(.hidden)
                }
                ForEach(store.activeOtps) { item in
                    OtpSmartCard(
                        item: item, masked: store.isOtpMasked(item),
                        receiptState: store.deliveryReceiptState(for: item),
                        receiptEntries: store.peerReceiptBreakdown(for: item),
                        onToggleMask: { store.toggleRevealOtp(item) },
                        onCopy: { store.copyOtp(item) }, onBurn: { store.burnOtp(item) },
                        onAutoFillAndBurn: { store.copyAndBurnOtp(item) },
                        onDismissNotOtp: { store.dismissOtp(item, suppressSender: $0) },
                        onInspectReceipt: { store.refreshDeliveryStatus(for: item.id) },
                        onOpenDetails: { detail = item })
                        .listRowBackground(Color.clear).listRowSeparator(.hidden)
                }
            }
            .accessibilityIdentifier("codes.list")
            .listStyle(.plain)
            .scrollContentBackground(.hidden)
            .readableWidth()
            .background(UniSyncTokens.color("surface.canvas", appearance.effectiveScheme(for: scheme)))
            .navigationTitle("Codes")
            .navigationBarTitleDisplayMode(.inline)
            .sheet(item: $detail) { PasteDetailSheet(item: $0) }
            .onChange(of: store.activeOtps.map(\.id)) { _, ids in
                guard let open = detail, !ids.contains(open.id) else { return }
                Task {
                    let gone = await store.isRemoved(open.id)
                    if gone, detail?.id == open.id { detail = nil }
                }
            }
        }
    }

    private var emptyState: some View {
        ContentUnavailableView {
            Label("No active codes", systemImage: "key")
        } description: {
            Text("Codes arrive from Shortcuts, your email or your other devices.").foregroundStyle(.secondaryText)
        } actions: {
            Button("Set up codes") {
                store.requestedSettingsSearch = IOSSetting.codesSearch
                store.requestedTab = .settings
            }
                .buttonStyle(UniSyncProminentButtonStyle(accent: appearance.accent, schemeOverride: appearance.effectiveScheme(for: scheme)))
                .accessibilityIdentifier("codes.setUp")
        }
    }
}
