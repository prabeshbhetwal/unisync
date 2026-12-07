import SwiftUI

struct OnboardingView: View {
    let complete: (Bool) -> Void
    @EnvironmentObject private var appearance: UniSyncAppearance
    @Environment(\.colorScheme) private var scheme
    var body: some View {
        NavigationStack { ScrollView { VStack(alignment: .leading, spacing: 24) {
            UniSyncLogoMark().frame(width: 76)
            Text("Your clipboard, everywhere. Encrypted.").font(.largeTitle.bold())
            Text("Keep what you copy close, and share it only with devices you connect to your Circle.").foregroundStyle(.secondary)
            Label("Your Circle uses end-to-end encryption when devices are paired.", systemImage: "checkmark.shield")
            Label("iOS may ask before UniSync reads your pasteboard. Capture happens when you choose it.", systemImage: "doc.on.clipboard")
            VStack(alignment: .leading) { Text("Make it yours").font(.headline); Picker("Appearance", selection: $appearance.mode) { ForEach(ThemeMode.allCases) { Text($0.rawValue.capitalized).tag($0) } }.pickerStyle(.segmented); AccentPicker() }
            Button("Start Local") { complete(false) }.buttonStyle(.borderedProminent).controlSize(.large)
            Button("Pair Device") { complete(true) }.buttonStyle(.bordered).controlSize(.large)
        }.frame(maxWidth: 560, alignment: .leading).padding(24) }.background(UniSyncTokens.color("surface.canvas", scheme)) }
    }
}
