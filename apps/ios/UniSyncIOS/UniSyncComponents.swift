import SwiftUI

struct UniSyncLogoMark: View {
    var body: some View {
        GeometryReader { geometry in
            let s = min(geometry.size.width, geometry.size.height)
            ZStack {
                RoundedRectangle(cornerRadius: s * 0.24, style: .continuous)
                    .fill(LinearGradient(colors: [Color(hex: "#14B8A6"), Color(hex: "#1C8FB8"), Color(hex: "#4F46E5")], startPoint: .topLeading, endPoint: .bottomTrailing))
                Canvas { context, size in
                    let scale = min(size.width, size.height) / 512
                    context.scaleBy(x: scale, y: scale)
                    let a = Path(roundedRect: CGRect(x: 128, y: 122, width: 176, height: 208), cornerRadius: 44)
                    let b = Path(roundedRect: CGRect(x: 208, y: 186, width: 176, height: 208), cornerRadius: 44)
                    context.stroke(a, with: .color(.white), lineWidth: 40)
                    context.stroke(b, with: .color(.white), lineWidth: 40)
                    context.fill(Path(roundedRect: CGRect(x: 172, y: 94, width: 88, height: 52), cornerRadius: 26), with: .color(.white))
                    context.fill(Path(ellipseIn: CGRect(x: 240, y: 232, width: 32, height: 32)), with: .color(.white))
                    var stem = Path(); stem.move(to: CGPoint(x: 250, y: 254)); stem.addLine(to: CGPoint(x: 246, y: 284)); stem.addLine(to: CGPoint(x: 266, y: 284)); stem.addLine(to: CGPoint(x: 262, y: 254)); stem.closeSubpath()
                    context.fill(stem, with: .color(.white))
                }
            }.frame(width: s, height: s)
        }.aspectRatio(1, contentMode: .fit).accessibilityLabel("UniSync")
    }
}
struct E2EEStatusChip: View {
    let status: CircleStatus
    @Environment(\.colorScheme) private var scheme
    @State private var showingHelp = false
    var body: some View {
        Button { showingHelp = true } label: {
            Label(status.label, systemImage: status.style == "online" ? "checkmark.shield" : "lock")
                .font(.caption.weight(.medium))
                .padding(.horizontal, 10).frame(minHeight: 32)
                .foregroundStyle(UniSyncTokens.color("e2ee.\(status.style).fg", scheme))
                .background(UniSyncTokens.color("e2ee.\(status.style).bg", scheme), in: Capsule())
                .overlay(Capsule().stroke(UniSyncTokens.color("e2ee.\(status.style).border", scheme)))
                .frame(minHeight: 44)
        }
        .buttonStyle(.plain)
        .accessibilityIdentifier("app.encryptionHelp")
        .accessibilityLabel("\(status.label). About end-to-end encryption")
        .popover(isPresented: $showingHelp) {
            ViewThatFits(in: .vertical) {
                explanation.fixedSize(horizontal: false, vertical: true)
                ScrollView { explanation }
            }
            .presentationCompactAdaptation(.popover)
        }
    }

    private var explanation: some View {
        VStack(alignment: .leading, spacing: 10) {
            Label("End-to-end encryption", systemImage: "lock.shield").font(.headline)
            Text("UniSync encrypts clipboard items and files on the sending device. Only paired devices in your Circle can decrypt them, even when the connection uses a relay.")
            Text(status.peers.isEmpty ? "This device has no paired devices." : "\(status.onlineCount) of \(status.peers.count) paired devices online.")
                .font(.footnote).foregroundStyle(.secondary)
            Button("Done") { showingHelp = false }.frame(minHeight: 44)
        }
        .padding().frame(idealWidth: 300, maxWidth: 360, alignment: .leading)
    }
}
struct TransportTierBadge: View {
    let tier: TransportTier
    @Environment(\.colorScheme) private var scheme
    var body: some View { Label(tier.title, systemImage: "circle.fill").font(.caption2.weight(.semibold)).foregroundStyle(UniSyncTokens.color("transport.\(tier.colorToken)", scheme)).padding(6).background(UniSyncTokens.color("surface.overlay", scheme), in: Capsule()) }
}
struct ContentTypeBadge: View {
    let type: PasteContentType
    @Environment(\.colorScheme) private var scheme
    var body: some View { Label(type.title, systemImage: type.symbol).font(.caption.weight(.medium)).foregroundStyle(UniSyncTokens.color("contentType.\(type.token)", scheme)) }
}
struct SectionCard<Content: View>: View {
    @Environment(\.colorScheme) private var scheme
    @ViewBuilder var content: Content
    var body: some View { content.padding(16).frame(maxWidth: .infinity, alignment: .leading).background(UniSyncTokens.color("surface.raised", scheme), in: RoundedRectangle(cornerRadius: 12, style: .continuous)).overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).stroke(UniSyncTokens.color("border.subtle", scheme))) }
}
struct ToastBanner: View {
    let text: String
    let actionTitle: String
    let action: () -> Void
    var body: some View { HStack { Text(text); Spacer(); Button(actionTitle, action: action).bold() }.padding().background(.regularMaterial, in: RoundedRectangle(cornerRadius: 12)).shadow(radius: 5).padding(.horizontal) }
}
struct AccentPicker: View {
    @EnvironmentObject private var appearance: UniSyncAppearance
    @Environment(\.colorScheme) private var scheme
    var body: some View {
        LazyVGrid(columns: [GridItem(.adaptive(minimum: 44), spacing: 4)], spacing: 4) { ForEach(AccentPalette.allCases) { accent in
            Button { appearance.accent = accent } label: {
                Circle().fill(accent.solid(for: scheme)).frame(width: 30, height: 30).overlay { if appearance.accent == accent { Image(systemName: "checkmark").font(.caption.bold()).foregroundStyle(accent.color("onSolid", for: scheme)) } }.frame(maxWidth: .infinity, minHeight: 44)
            }.buttonStyle(.plain).accessibilityLabel(accent.rawValue.capitalized).accessibilityAddTraits(appearance.accent == accent ? .isSelected : [])
        } }
    }
}
