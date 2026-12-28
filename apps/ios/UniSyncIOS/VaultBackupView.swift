import SwiftUI
import UIKit
import UniformTypeIdentifiers

struct VaultBackupView: View {
    @EnvironmentObject private var appearance: UniSyncAppearance
    @EnvironmentObject private var store: UniSyncStore
    @Environment(\.colorScheme) private var scheme
    @Environment(\.dockTabIsActive) private var active
    @Environment(\.scenePhase) private var scenePhase
    @State private var restoring = false
    @State private var passphrase = ""
    @State private var repeated = ""
    @State private var selected: VaultArchive?
    @State private var exporting: VaultArchive?
    @State private var choosing = false
    @State private var confirming = false
    @State private var progress: String?
    @State private var operation: Task<Void, Never>?
    @State private var failure: String?
    @State private var success: (text: String, complete: Bool)?
    private enum Field { case passphrase, repeated }
    @FocusState private var focused: Field?

    private var colors: ColorScheme { appearance.effectiveScheme(for: scheme) }
    private var busy: Bool { progress != nil || exporting != nil }
    private var workSafe: Bool { store.workspaceSummary?.work_safe == true }
    private var accessible: Bool { store.nativeReady && !workSafe }
    // Swift String equality normalizes Unicode. Argon2 uses the exact UTF-8 bytes.
    private var matches: Bool { passphrase.utf8.elementsEqual(repeated.utf8) }
    private var tooLong: Bool { passphrase.utf8.count > 4096 }
    private var ready: Bool {
        accessible && !busy && !tooLong &&
            !passphrase.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty &&
            (restoring ? selected != nil : matches)
    }

    var body: some View {
        List {
            if workSafe {
                Label("Work Safe is on. Turn it off in Spaces to back up everything.",
                      systemImage: "lock.shield")
                    .listRowBackground(UniSyncTokens.color("surface.raised", colors))
            }
            Picker("Backup action", selection: $restoring) {
                Text("Export").tag(false)
                Text("Restore").tag(true)
            }
            .pickerStyle(.segmented)
            .listRowInsets(EdgeInsets())
            .listRowBackground(Color.clear)
            .disabled(busy || !accessible)

            Section {
                Label {
                    Text(restoring
                        ? "Choose a .unisync backup from desktop or mobile. New clips go into Personal, even if they came from Work."
                        : "Save history from all Spaces and cached attachments in a .unisync file. Space assignments, pairings and device keys aren’t included.")
                        .font(.subheadline)
                        .foregroundStyle(.secondaryText)
                } icon: {
                    Image(systemName: "lock.shield")
                        .foregroundStyle(appearance.accent.fg(for: colors))
                        .accessibilityHidden(true)
                }
                if restoring {
                    Button { choosing = true } label: {
                        Label(selected.map { "Change backup · \($0.sizeLabel)" } ?? "Choose backup file",
                              systemImage: "folder")
                    }
                    .buttonStyle(UniSyncSecondaryButtonStyle(schemeOverride: colors, fullWidth: true))
                }
                if !restoring || selected != nil { secretFields }
            } header: {
                Text(restoring ? "Restore history" : "Encrypted archive").foregroundStyle(.secondaryText)
            } footer: {
                Text("For a backup over 64 MB, use UniSync on a computer.").foregroundStyle(.secondaryText)
            }
            .disabled(busy || !accessible)
            .listRowBackground(UniSyncTokens.color("surface.raised", colors))

            if let progress {
                ProgressView(progress)
                    .frame(maxWidth: .infinity)
                    .listRowBackground(Color.clear)
            } else if !store.nativeReady {
                Text("Wait for UniSync to finish opening before you back up or restore.")
                    .foregroundStyle(.secondaryText)
            } else if let failure {
                Label(failure, systemImage: "exclamationmark.triangle")
                    .foregroundStyle(UniSyncTokens.color("status.danger.fg", colors))
                    .listRowBackground(UniSyncTokens.color("surface.raised", colors))
            } else if let success {
                Label(success.text,
                      systemImage: success.complete ? "checkmark.circle.fill" : "exclamationmark.triangle")
                    .foregroundStyle(UniSyncTokens.color(
                        success.complete ? "status.success.fg" : "status.warning.fg", colors))
                    .listRowBackground(UniSyncTokens.color("surface.raised", colors))
            }
        }
        .listStyle(.insetGrouped)
        .scrollContentBackground(.hidden)
        .readableWidth()
        .background(UniSyncTokens.color("surface.canvas", colors))
        .scrollDismissesKeyboard(.interactively)
        .onChange(of: restoring) { _, _ in
            clearSecret()
            selected = nil
            failure = nil
            success = nil
        }
        .onChange(of: passphrase) { _, newValue in
            if !newValue.isEmpty {
                failure = nil
                success = nil
            }
        }
        .onChange(of: workSafe) { _, locked in
            if locked {
                clearSecret()
                operation?.cancel()
                confirming = false
                choosing = false
                selected = nil
                exporting = nil
            }
        }
        .onChange(of: active && scenePhase != .background) { _, visible in
            if !visible {
                clearSecret()
                confirming = false
            }
        }
        .onDisappear {
            clearSecret()
            confirming = false
            // Changing tabs also ends up here. Only leaving the page stops a backup or restore that is running.
            if active { operation?.cancel() }
        }
        .fileImporter(isPresented: $choosing, allowedContentTypes: [.data]) { result in
            switch result {
            case .success(let url): stage(url)
            case .failure:
                failure = "Couldn’t open the file picker."
                success = nil
            }
        }
        .sheet(item: $exporting) { archive in
            BackupSavePicker(archive: archive) { saved in
                if saved {
                    let text = "Encrypted backup saved · \(archive.sizeLabel)"
                    success = (archive.leftOut.map { "\(text). \($0)" } ?? text, archive.leftOut == nil)
                }
                exporting = nil
            }
        }
        .alert("Merge this backup into your history?", isPresented: $confirming) {
            Button("Cancel", role: .cancel) {}
            Button("Merge clips") { restore() }
        } message: {
            Text("\(BackupReport.restoreDestination) Newer versions of matching clips may update your history. Other clips and paired devices stay in place. Only restore a backup you trust.")
        }
    }

    @ViewBuilder private var secretFields: some View {
        SecureField(restoring ? "Backup passphrase" : "New passphrase", text: $passphrase)
            .textInputAutocapitalization(.never)
            .autocorrectionDisabled()
            .privacySensitive()
            .focused($focused, equals: .passphrase)
        if !restoring {
            SecureField("Confirm passphrase", text: $repeated)
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
                .privacySensitive()
                .focused($focused, equals: .repeated)
        }
        if tooLong || (!restoring && !repeated.isEmpty && !matches) {
            Text(tooLong ? "Use a passphrase of up to 4096 bytes." : "Passphrases don’t match.")
                .font(.footnote)
                .foregroundStyle(UniSyncTokens.color("status.danger.fg", colors))
        } else if !restoring {
            Text("Use several unrelated words or a password manager. UniSync can’t recover a lost passphrase.")
                .font(.footnote)
                .foregroundStyle(.secondaryText)
        }
        Button {
            focused = nil
            if restoring { confirming = true } else { export() }
        } label: {
            Label(restoring ? "Restore backup" : "Export encrypted backup",
                  systemImage: restoring ? "tray.and.arrow.down" : "square.and.arrow.up")
        }
        .buttonStyle(UniSyncProminentButtonStyle(accent: appearance.accent, schemeOverride: colors, fullWidth: true))
        .disabled(!ready)
    }

    private func clearSecret() {
        focused = nil
        passphrase = ""
        repeated = ""
    }

    private func perform(_ label: String, fallback: String, work: @escaping @MainActor () async throws -> Void) {
        guard accessible, !busy else { return }
        progress = label
        failure = nil
        success = nil
        operation = Task {
            defer {
                progress = nil
                operation = nil
            }
            do {
                try Task.checkCancellation()
                try await work()
            } catch is CancellationError {
                return
            } catch {
                guard !Task.isCancelled else { return }
                // Do not display URLs, provider errors, or any user-supplied values.
                if error as? VaultFileError == .tooLarge || error.localizedDescription.contains("64 MiB") {
                    failure = "This backup is over the 64 MB limit on phones and tablets. Use UniSync on a computer."
                } else if error.localizedDescription.contains("Work Safe") {
                    failure = "Work Safe is on. Turn it off in Spaces to back up everything."
                } else if error.localizedDescription.contains("Another backup") {
                    failure = "Another backup is in progress."
                } else {
                    failure = fallback
                }
            }
        }
    }

    private func export() {
        guard ready else { return }
        let secret = passphrase
        clearSecret()
        perform("Encrypting history…", fallback: "Couldn’t create a backup. Check available space and try again.") {
            let result = try await MobileWorkspace.request("backup.export", ["passphrase": secret])
            guard let path = result["path"] as? String, let bytes = result["bytes"] as? Int else {
                throw VaultFileError.invalid
            }
            let file = VaultArchive(url: URL(fileURLWithPath: path), bytes: bytes,
                                    leftOut: BackupReport.leftOut(result, during: .export))
            try Task.checkCancellation()
            try file.protect()
            exporting = file
        }
    }

    private func stage(_ source: URL) {
        clearSecret()
        selected = nil
        perform("Reading backup…", fallback: "Couldn’t open this file. Choose a UniSync backup.") {
            let slot = try await MobileWorkspace.request("backup.prepare")
            guard let id = slot["id"] as? String, let path = slot["path"] as? String,
                  let limit = slot["maxBytes"] as? Int else { throw VaultFileError.invalid }
            try Task.checkCancellation()
            let read = Task.detached(priority: .userInitiated) {
                try VaultArchive.stage(source, id: id, path: path, limit: limit)
            }
            let file = try await withTaskCancellationHandler {
                try await read.value
            } onCancel: {
                read.cancel()
            }
            try Task.checkCancellation()
            selected = file
        }
    }

    private func restore() {
        guard ready, let source = selected else { return }
        let secret = passphrase
        clearSecret()
        perform("Verifying and merging…", fallback: "Couldn’t restore. Check the passphrase and backup file.") {
            defer { store.refresh() }
            let result = try await MobileWorkspace.request("backup.restore", [
                "id": source.id, "passphrase": secret, "confirmMerge": true
            ])
            try Task.checkCancellation()
            if result["mergeInterrupted"] as? Bool == true {
                failure = "Merge interrupted. Some clips may have been restored."
                return
            }
            guard let count = result["imported"] as? Int else { throw VaultFileError.invalid }
            selected = nil
            let leftOut = BackupReport.leftOut(result, during: .restore)
            success = (BackupReport.restored(count, leftOut: leftOut), leftOut == nil)
        }
    }
}

private enum VaultFileError: Error { case tooLarge, invalid }

// Only generated private files are owned here. Never delete a picker URL.
private final class VaultArchive: Identifiable, Sendable {
    let id: String
    let url: URL
    let bytes: Int
    let leftOut: String?
    var sizeLabel: String { ByteCountFormatter.string(fromByteCount: Int64(bytes), countStyle: .file) }

    init(id: String = UUID().uuidString, url: URL, bytes: Int, leftOut: String? = nil) {
        self.id = id
        self.url = url
        self.bytes = bytes
        self.leftOut = leftOut
    }

    deinit {
        let staged = url
        DispatchQueue.global(qos: .utility).async {
            try? FileManager.default.removeItem(at: staged)
        }
    }

    func protect() throws {
        try FileManager.default.setAttributes([.protectionKey: FileProtectionType.complete],
                                              ofItemAtPath: url.path)
        var privateURL = url
        var values = URLResourceValues()
        values.isExcludedFromBackup = true
        try privateURL.setResourceValues(values)
    }

    static func stage(_ source: URL, id: String, path: String, limit: Int) throws -> VaultArchive {
        try Task.checkCancellation()
        guard source.isFileURL else { throw VaultFileError.invalid }
        let access = source.startAccessingSecurityScopedResource()
        defer { if access { source.stopAccessingSecurityScopedResource() } }
        let destination = URL(fileURLWithPath: path)
        var coordinationError: NSError?
        var result: Result<VaultArchive, Error>?
        NSFileCoordinator().coordinate(readingItemAt: source, options: [], error: &coordinationError) { file in
            result = Result {
                try Task.checkCancellation()
                let properties = try file.resourceValues(forKeys: [.isRegularFileKey, .isSymbolicLinkKey, .fileSizeKey])
                guard properties.isRegularFile == true, properties.isSymbolicLink != true else {
                    throw VaultFileError.invalid
                }
                if let size = properties.fileSize, size > limit { throw VaultFileError.tooLarge }
                let input = try FileHandle(forReadingFrom: file)
                defer { try? input.close() }
                try Data().write(to: destination, options: [.withoutOverwriting, .completeFileProtection])
                do {
                    let output = try FileHandle(forWritingTo: destination)
                    defer { try? output.close() }
                    var count = 0
                    var header = Data()
                    while let block = try input.read(upToCount: 64 * 1024), !block.isEmpty {
                        try Task.checkCancellation()
                        count += block.count
                        guard count <= limit else { throw VaultFileError.tooLarge }
                        if header.count < 8 {
                            header.append(block.prefix(8 - header.count))
                            if header.count == 8 && header != Data("UNISYNC1".utf8) { throw VaultFileError.invalid }
                        }
                        try output.write(contentsOf: block)
                    }
                    try output.synchronize()
                    guard count >= 64 else { throw VaultFileError.invalid }
                    let archive = VaultArchive(id: id, url: destination, bytes: count)
                    try archive.protect()
                    return archive
                } catch {
                    try? FileManager.default.removeItem(at: destination)
                    throw error
                }
            }
        }
        if let coordinationError { throw coordinationError }
        guard let result else { throw VaultFileError.invalid }
        return try result.get()
    }
}

// Export a copy with the original .unisync extension. Files handles collision
// prompts, and the private original stays alive through the delegate callback.
private struct BackupSavePicker: UIViewControllerRepresentable {
    let archive: VaultArchive
    let completion: (Bool) -> Void

    func makeCoordinator() -> Coordinator { Coordinator(completion) }
    func makeUIViewController(context: Context) -> UIDocumentPickerViewController {
        let picker = UIDocumentPickerViewController(forExporting: [archive.url], asCopy: true)
        picker.delegate = context.coordinator
        return picker
    }
    func updateUIViewController(_ picker: UIDocumentPickerViewController, context: Context) {}

    @MainActor final class Coordinator: NSObject, UIDocumentPickerDelegate {
        let completion: (Bool) -> Void
        init(_ completion: @escaping (Bool) -> Void) { self.completion = completion }
        func documentPickerWasCancelled(_ controller: UIDocumentPickerViewController) { completion(false) }
        func documentPicker(_ controller: UIDocumentPickerViewController, didPickDocumentsAt urls: [URL]) {
            completion(!urls.isEmpty)
        }
    }
}
