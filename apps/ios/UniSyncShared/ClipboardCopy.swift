import Foundation

extension PasteItem {
    var isDedicatedCode: Bool { isOtp && !burningKeepsClip }
}

@MainActor
enum ClipboardCopy {
    enum Failure: LocalizedError {
        case unavailableCode, unconfirmedWrite, incompleteConsumption

        var errorDescription: String? {
            switch self {
            case .unavailableCode: "This verification code is empty or expired."
            case .unconfirmedWrite: "Couldn’t confirm the clipboard write."
            case .incompleteConsumption: "Copied, but couldn’t mark every verification code as used."
            }
        }
    }

    static func selection(
        _ items: [PasteItem], burn: Bool,
        write: () async throws -> Void,
        consume: (PasteItem, Bool) async throws -> Void,
        promote: (UUID) async -> Void
    ) async throws {
        try await write()
        // Once written, finish every code even if another copy starts or one consume fails.
        var failed = false
        for item in items where item.isDedicatedCode {
            do { try await consume(item, burn) }
            catch { failed = true }
        }
        for item in items where !item.isDedicatedCode { await promote(item.id) }
        if failed { throw Failure.incompleteConsumption }
    }

    static func code(_ item: PasteItem) throws -> String {
        let code = item.otpInfo?.normalizedCode ?? item.text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !code.isEmpty, !item.isOtpExpired() else { throw Failure.unavailableCode }
        return code
    }

    static func writeCode(
        _ item: PasteItem,
        requireVisible: (UUID) async throws -> Void,
        write: (String, Date?) -> Bool
    ) async throws {
        try await requireVisible(item.id)
        try Task.checkCancellation()
        guard try write(code(item), item.clipboardExpiration(fullText: nil)) else { throw Failure.unconfirmedWrite }
    }
}
