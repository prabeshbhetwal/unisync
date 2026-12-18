import SwiftUI

struct UpgradeGuideView: View {
    let guide: UpgradeGuide
    let openSettings: () -> Void
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 18) {
                    ForEach(guide.tips) { tip in
                        VStack(alignment: .leading, spacing: 6) {
                            Text(tip.title).font(.headline)
                            Text(tip.instruction).foregroundStyle(.secondary)
                        }
                        .accessibilityElement(children: .combine)
                    }
                    if guide.tips.contains(where: { $0.id == "attachment-limit" }) {
                        Button("Open Settings") {
                            dismiss()
                            openSettings()
                        }
                        .buttonStyle(.bordered)
                    }
                }
                .frame(maxWidth: 560, alignment: .leading)
                .padding(24)
            }
            .navigationTitle("What’s new in UniSync")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button("Done") { dismiss() }
                }
            }
        }
        .presentationDetents([.medium, .large])
        .presentationDragIndicator(.visible)
    }
}
