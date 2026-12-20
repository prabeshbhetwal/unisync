import Foundation

public enum ClipboardDownloadMode: String, CaseIterable, Codable, Identifiable, Sendable {
    case off = "off"
    case textOnly = "text_only"
    case sizeLimit = "size_limit"

    public var id: String { rawValue }

    public var title: String {
        switch self {
        case .off:
            return "Off (history only)"
        case .textOnly:
            return "Text and links only"
        case .sizeLimit:
            return "Text + attachments"
        }
    }

    public var shortTitle: String {
        switch self {
        case .off:
            return "Off"
        case .textOnly:
            return "Text & links"
        case .sizeLimit:
            return "Attachments"
        }
    }

    public func descriptionText(automaticClipboardSync: Bool) -> String {
        switch self {
        case .off:
            return "Syncs clipboard history only. Nothing is auto-downloaded or applied to this device's clipboard."
        case .textOnly:
            return automaticClipboardSync
                ? "Prepares incoming text and links for Paste when there is no newer local copy. Attachments stay manual."
                : "Attachments stay manual. Use the history to copy incoming items."
        case .sizeLimit:
            return automaticClipboardSync
                ? "Auto-downloads attachments and prepares incoming text for Paste when there is no newer local copy."
                : "Auto-downloads attachments. Use the history to copy incoming items."
        }
    }

    public var symbol: String {
        switch self {
        case .off:
            return "clock.arrow.circlepath"
        case .textOnly:
            return "text.alignleft"
        case .sizeLimit:
            return "arrow.down.circle"
        }
    }
}

public struct ClipboardDownloadPolicy: Codable, Equatable, Sendable {
    public static let mib: UInt64 = 1_048_576
    public static let defaultIOSLimitBytes: UInt64 = 100 * mib
    // The signed v1 size_limit field is also read by JavaScript peers.
    public static let unlimitedBytes: UInt64 = 9_007_199_254_740_991
    public static let presetMiBValues: [Int] = [1, 5, 10, 25, 50, 100]

    public var mode: ClipboardDownloadMode
    public var limitBytes: UInt64

    enum CodingKeys: String, CodingKey {
        case mode
        case limitBytes = "limit_bytes"
    }

    public init(mode: ClipboardDownloadMode, limitBytes: UInt64) {
        self.mode = mode
        self.limitBytes = limitBytes
    }

    public static let iosDefault = ClipboardDownloadPolicy(
        mode: .sizeLimit,
        limitBytes: defaultIOSLimitBytes
    )

    public var normalized: ClipboardDownloadPolicy {
        switch mode {
        case .off, .textOnly:
            return ClipboardDownloadPolicy(mode: mode, limitBytes: 0)
        case .sizeLimit:
            return self
        }
    }

    public var isUnlimited: Bool {
        mode == .sizeLimit && limitBytes == Self.unlimitedBytes
    }

    public var isValid: Bool {
        mode == .sizeLimit ? (1...Self.unlimitedBytes).contains(limitBytes) : limitBytes == 0
    }

    public var allowsAutoTextPaste: Bool {
        isValid && mode != .off
    }

    public static func limitInput(_ bytes: UInt64) -> String {
        NSDecimalNumber(decimal: Decimal(bytes) / Decimal(mib)).stringValue
    }

    public static func parseLimitMiB(_ input: String) -> UInt64? {
        let text = input.trimmingCharacters(in: .whitespacesAndNewlines).replacingOccurrences(of: ",", with: ".")
        guard text.range(of: #"^(?:[0-9]{1,10}(?:\.[0-9]{1,20})?|\.[0-9]{1,20})$"#, options: .regularExpression) != nil,
              let value = Decimal(string: text, locale: Locale(identifier: "en_US_POSIX")) else { return nil }
        var bytes = value * Decimal(mib)
        guard bytes >= 1, bytes < Decimal(unlimitedBytes) else { return nil }
        var wholeBytes = Decimal()
        NSDecimalRound(&wholeBytes, &bytes, 0, .down)
        return NSDecimalNumber(decimal: wholeBytes).uint64Value
    }

    /// Receiving-device eligibility check against a copied item's total attachment byte count.
    public func allowsAutoDownload(totalAttachmentBytes: UInt64?) -> Bool {
        guard mode == .sizeLimit, isValid, let totalAttachmentBytes,
              totalAttachmentBytes <= UInt64(Int64.max) else { return false }
        return isUnlimited || totalAttachmentBytes <= limitBytes
    }

    public var summaryText: String {
        switch mode {
        case .off:
            return "Off · history only"
        case .textOnly:
            return "Text and links only"
        case .sizeLimit:
            if isUnlimited { return "Text + attachments · Unlimited" }
            return "Text + attachments up to \(Self.formatLimit(limitBytes))"
        }
    }

    public static func formatLimit(_ bytes: UInt64) -> String {
        guard bytes > 0 else { return "0 B" }
        let gib: UInt64 = 1_073_741_824
        let kib: UInt64 = 1_024
        if bytes >= gib && bytes % gib == 0 {
            return "\(bytes / gib) GB"
        }
        if bytes >= mib {
            if bytes % mib == 0 {
                return "\(bytes / mib) MB"
            }
            let value = Double(bytes) / Double(mib)
            return String(format: "%.1f MB", value)
        }
        if bytes >= kib {
            if bytes % kib == 0 {
                return "\(bytes / kib) KB"
            }
            let value = Double(bytes) / Double(kib)
            return String(format: "%.1f KB", value)
        }
        return "\(bytes) B"
    }
}

public struct ClipboardDownloadPolicyState: Codable, Equatable, Sendable {
    public var local: ClipboardDownloadPolicy
    public var shared: ClipboardDownloadPolicy?
    public var effective: ClipboardDownloadPolicy
    public var usesShared: Bool

    enum CodingKeys: String, CodingKey {
        case local
        case shared
        case effective
        case usesShared = "uses_shared"
    }

    public init(
        local: ClipboardDownloadPolicy,
        shared: ClipboardDownloadPolicy?,
        effective: ClipboardDownloadPolicy,
        usesShared: Bool
    ) {
        self.local = local
        self.shared = shared
        self.effective = effective
        self.usesShared = usesShared
    }

    public static let iosDefault = ClipboardDownloadPolicyState(
        local: .iosDefault,
        shared: nil,
        effective: .iosDefault,
        usesShared: false
    )
}
