import Foundation
import SwiftUI

struct OtpRuleSettings: View {
    @EnvironmentObject private var store: UniSyncStore
    @EnvironmentObject private var appearance: UniSyncAppearance
    @Environment(\.colorScheme) private var scheme
    @State private var editing: CustomOtpRule?

    var body: some View {
        NavigationLink("Custom rules and blocked senders") {
            Form {
                TitledSection("Custom code rules") {
                    ForEach(store.otpConfig.customRules) { rule in
                        HStack {
                            Toggle(isOn: Binding(
                                get: { rule.enabled },
                                set: { enabled in
                                    var updated = rule
                                    updated.enabled = enabled
                                    save(updated)
                                }
                            )) {
                                VStack(alignment: .leading, spacing: 3) {
                                    Text(rule.name)
                                    if let hint = rule.serviceHint { Text(hint).font(.caption) }
                                    Text(rule.pattern).font(.caption.monospaced()).foregroundStyle(.secondaryText)
                                }
                            }
                            Menu {
                                Button("Edit", systemImage: "pencil") { editing = rule }
                                Button("Delete", systemImage: "trash", role: .destructive) {
                                    var next = store.otpConfig
                                    next.customRules.removeAll { $0.id == rule.id }
                                    store.updateOtpConfig(next)
                                }
                            } label: {
                                Image(systemName: "ellipsis.circle").frame(width: 44, height: 44)
                            }
                            .accessibilityLabel("Manage rule \(rule.name)")
                        }
                    }
                    Button("Add rule", systemImage: "plus") {
                        editing = CustomOtpRule(name: "", pattern: "")
                    }
                    .disabled(store.otpConfig.customRules.count >= 64)
                    .accessibilityIdentifier("settings.otp.addRule")
                }
                .listRowBackground(rowColor)
                suppressed("Blocked senders", \.suppressedSenders)
                suppressed("Blocked apps", \.suppressedApps)
            }
            .themedForm()
            .navigationTitle("Code rules")
            .sheet(item: $editing) { rule in
                OtpRuleEditor(rule: rule, onSave: save)
            }
        }
        .accessibilityIdentifier("settings.otp.rules")
    }

    private func save(_ rule: CustomOtpRule) {
        var next = store.otpConfig
        if let index = next.customRules.firstIndex(where: { $0.id == rule.id }) {
            next.customRules[index] = rule
        } else {
            next.customRules.append(rule)
        }
        store.updateOtpConfig(next)
    }

    @ViewBuilder
    private func suppressed(_ title: String, _ key: WritableKeyPath<OtpConfig, [String]>) -> some View {
        let entries = store.otpConfig[keyPath: key]
        if !entries.isEmpty {
            TitledSection(title) {
                ForEach(entries, id: \.self) { entry in
                    LabeledContent(entry) {
                        Button("Allow") {
                            var next = store.otpConfig
                            next[keyPath: key].removeAll { $0 == entry }
                            store.updateOtpConfig(next)
                        }
                        .accessibilityLabel("Allow \(entry)")
                    }
                }
            }
            .listRowBackground(rowColor)
        }
    }

    private var rowColor: Color { UniSyncTokens.color("surface.raised", appearance.effectiveScheme(for: scheme)) }
}

private struct OtpRuleEditor: View {
    @EnvironmentObject private var appearance: UniSyncAppearance
    @Environment(\.colorScheme) private var scheme
    @Environment(\.dismiss) private var dismiss
    @State var rule: CustomOtpRule
    let onSave: (CustomOtpRule) -> Void

    var body: some View {
        let name = rule.name.trimmingCharacters(in: .whitespacesAndNewlines)
        let pattern = rule.pattern.trimmingCharacters(in: .whitespacesAndNewlines)
        let hint = (rule.serviceHint ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        let tooLong = pattern.utf8.count > 512
        let invalid = !pattern.isEmpty && (tooLong || (try? NSRegularExpression(pattern: pattern)) == nil)
        NavigationStack {
            Form {
                Section {
                    TextField("Rule name", text: $rule.name)
                    TextField("Pattern (regular expression)", text: $rule.pattern)
                        .font(.body.monospaced())
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                    TextField("Service label (optional)", text: Binding(
                        get: { rule.serviceHint ?? "" }, set: { rule.serviceHint = $0 }
                    ))
                } footer: {
                    if invalid {
                        Text(tooLong ? "Use at most 512 bytes." : "Check the regular expression.")
                            .foregroundStyle(UniSyncTokens.color("status.danger.fg", appearance.effectiveScheme(for: scheme)))
                    } else {
                        Text("Put the code in the first capture group, for example ACME-(\\d{6}).").foregroundStyle(.secondaryText)
                    }
                }
                .listRowBackground(UniSyncTokens.color("surface.raised", appearance.effectiveScheme(for: scheme)))
            }
            .themedForm()
            .navigationTitle("Custom code rule")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } }
                ToolbarItem(placement: .confirmationAction) {
                    Button("Save") {
                        onSave(CustomOtpRule(id: rule.id, name: name, pattern: pattern,
                                             serviceHint: hint.isEmpty ? nil : hint, enabled: rule.enabled))
                        dismiss()
                    }
                    .disabled(name.isEmpty || pattern.isEmpty || invalid)
                }
            }
        }
    }
}
