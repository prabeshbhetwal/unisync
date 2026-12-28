import SwiftUI
import UIKit

/// iOS gives apps only "iPhone" or "iPad", so ask for a name people can recognise in a list of devices.
struct DeviceNameRow: View {
    @EnvironmentObject private var store: UniSyncStore
    @State private var name = ""
    @State private var asking = false

    private var clean: String { name.trimmingCharacters(in: .whitespacesAndNewlines) }

    var body: some View {
        Group {
            if asking {
                VStack(alignment: .leading, spacing: 6) {
                    HStack(spacing: 12) {
                        TextField("Name this \(UIDevice.current.model)", text: $name)
                            .textInputAutocapitalization(.words)
                            .submitLabel(.done)
                            .onSubmit(save)
                            .accessibilityIdentifier("circle.deviceName")
                        Button("Save", action: save).frame(minHeight: 44).disabled(clean.isEmpty)
                    }
                    Text("Your other devices see this one as “\(store.deviceName)”.")
                        .font(.footnote).foregroundStyle(.secondaryText)
                }
            }
        }
        .onAppear { asking = store.deviceName == UIDevice.current.model }
    }

    private func save() {
        guard !clean.isEmpty else { return }
        store.setDeviceName(clean)
        asking = false
    }
}
