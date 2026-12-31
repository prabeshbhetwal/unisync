import Foundation
import SwiftUI
#if canImport(UniformTypeIdentifiers)
import UniformTypeIdentifiers
#endif

public enum OtpChannel: String, CaseIterable, Codable, Identifiable, Hashable, Sendable {
    case sms
    case email
    case notification
    case clipboard
    case imap
    case shortcut

    public var id: String { rawValue }

    public var title: String {
        switch self {
        case .sms: "SMS"
        case .email: "Email"
        case .notification: "Notification"
        case .clipboard: "Clipboard"
        case .imap: "IMAP"
        case .shortcut: "Shortcut"
        }
    }

    public var symbol: String {
        switch self {
        case .sms: "message.fill"
        case .email: "envelope.fill"
        case .notification: "bell.badge.fill"
        case .clipboard: "doc.on.clipboard"
        case .imap: "tray.full.fill"
        case .shortcut: "bolt.horizontal.fill"
        }
    }
}

public struct OtpInfo: Codable, Hashable, Sendable {
    public var code: String
    public var normalizedCode: String
    public var serviceName: String?
    public var domainHint: String?
    public var channel: OtpChannel
    public var senderLabel: String?
    public var confidence: Int
    public var consumedAtMs: UInt64?

    enum CodingKeys: String, CodingKey {
        case code
        case normalizedCode = "normalized_code"
        case serviceName = "service_name"
        case domainHint = "domain_hint"
        case channel
        case senderLabel = "sender_label"
        case confidence
        case consumedAtMs = "consumed_at_ms"
    }

    public init(
        code: String,
        normalizedCode: String? = nil,
        serviceName: String? = nil,
        domainHint: String? = nil,
        channel: OtpChannel = .shortcut,
        senderLabel: String? = nil,
        confidence: Int = 90,
        consumedAtMs: UInt64? = nil
    ) {
        self.code = code
        self.normalizedCode = normalizedCode ?? code.filter { $0.isLetter || $0.isNumber }
        self.serviceName = serviceName
        self.domainHint = domainHint
        self.channel = channel
        self.senderLabel = senderLabel
        self.confidence = confidence
        self.consumedAtMs = consumedAtMs
    }

    /// Spoken one character at a time, so 482913 is never read as a number.
    public var spokenLabel: String {
        "Verification code " + normalizedCode.map(String.init).joined(separator: " ")
    }

    public var displayServiceName: String {
        if let serviceName, !serviceName.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            return serviceName
        }
        if let senderLabel, !senderLabel.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            return senderLabel
        }
        if let domainHint, !domainHint.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            return domainHint
        }
        return "Verification code"
    }

    public var formattedDisplayCode: String {
        let trimmed = code.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.count == 6 && trimmed.allSatisfy(\.isNumber) {
            let split = trimmed.index(trimmed.startIndex, offsetBy: 3)
            return "\(trimmed[..<split]) \(trimmed[split...])"
        }
        if trimmed.count == 8 && trimmed.allSatisfy(\.isNumber) {
            let split = trimmed.index(trimmed.startIndex, offsetBy: 4)
            return "\(trimmed[..<split]) \(trimmed[split...])"
        }
        return trimmed
    }

    public var maskedDisplayCode: String {
        let count = max(4, min(8, normalizedCode.count))
        if count == 6 {
            return "••• •••"
        }
        if count == 8 {
            return "•••• ••••"
        }
        return String(repeating: "•", count: count)
    }
}

public enum SmartLens: String, CaseIterable, Codable, Identifiable, Hashable, Sendable {
    case codes = "codes"
    case notes = "notes"
    case webContacts = "web_contacts"
    case devDesign = "dev_design"
    case media = "media"
    case files = "files"

    public var id: String { rawValue }

    public var title: String {
        switch self {
        case .codes: "Codes"
        case .notes: "Text"
        case .webContacts: "Links"
        case .devDesign: "Code and colors"
        case .media: "Media"
        case .files: "Files"
        }
    }

    public var symbol: String {
        switch self {
        case .codes: "key.fill"
        case .notes: "doc.richtext"
        case .webContacts: "globe"
        case .devDesign: "chevron.left.forwardslash.chevron.right"
        case .media: "photo"
        case .files: "doc"
        }
    }
}

public enum DetectedEntityKind: String, Codable, Hashable, Sendable {
    case otp
    case email
    case phone
    case trackingNumber = "tracking_number"
    case jwt
    case uuid
    case json
    case color
    case url
}

public struct DetectedEntity: Codable, Hashable, Identifiable, Sendable {
    public var kind: DetectedEntityKind
    public var value: String
    public var label: String
    public var actionUrl: String?
    public var metadata: String?

    public var id: String { "\(kind.rawValue):\(value)" }

    enum CodingKeys: String, CodingKey {
        case kind
        case value
        case label
        case actionUrl = "action_url"
        case metadata
    }

    public init(
        kind: DetectedEntityKind,
        value: String,
        label: String,
        actionUrl: String? = nil,
        metadata: String? = nil
    ) {
        self.kind = kind
        self.value = value
        self.label = label
        self.actionUrl = actionUrl
        self.metadata = metadata
    }
}

public struct CustomOtpRule: Codable, Hashable, Identifiable, Sendable {
    public var id: String
    public var name: String
    public var pattern: String
    public var serviceHint: String?
    public var enabled: Bool

    enum CodingKeys: String, CodingKey {
        case id
        case name
        case pattern
        case serviceHint = "service_hint"
        case enabled
    }

    public init(id: String = UUID().uuidString, name: String, pattern: String, serviceHint: String? = nil, enabled: Bool = true) {
        self.id = id
        self.name = name
        self.pattern = pattern
        self.serviceHint = serviceHint
        self.enabled = enabled
    }
}

public struct OtpConfig: Codable, Equatable, Sendable {
    public var enabled: Bool
    public var autoCopyIncoming: Bool
    public var autoClearClipboardOnExpiry: Bool
    public var burnAfterPaste: Bool
    public var maskByDefault: Bool
    public var defaultTtlSecs: UInt64
    public var dedupWindowSecs: UInt64
    public var suppressedSenders: [String]
    public var suppressedApps: [String]
    public var allowlistSenders: [String]
    public var customRules: [CustomOtpRule]

    public static let `default` = OtpConfig(
        enabled: true,
        autoCopyIncoming: true,
        autoClearClipboardOnExpiry: true,
        burnAfterPaste: false,
        maskByDefault: false,
        defaultTtlSecs: 300,
        dedupWindowSecs: 90,
        suppressedSenders: [],
        suppressedApps: [],
        allowlistSenders: [],
        customRules: []
    )

    public static let ttlPresetSeconds: [UInt64] = [60, 120, 180, 300, 600, 900]

    enum CodingKeys: String, CodingKey {
        case enabled
        case autoCopyIncoming = "auto_copy_incoming"
        case autoClearClipboardOnExpiry = "auto_clear_clipboard_on_expiry"
        case burnAfterPaste = "burn_after_paste"
        case maskByDefault = "mask_by_default"
        case defaultTtlSecs = "default_ttl_secs"
        case dedupWindowSecs = "dedup_window_secs"
        case suppressedSenders = "suppressed_senders"
        case suppressedApps = "suppressed_apps"
        case allowlistSenders = "allowlist_senders"
        case customRules = "custom_rules"
    }

    public init(
        enabled: Bool = true,
        autoCopyIncoming: Bool = true,
        autoClearClipboardOnExpiry: Bool = true,
        burnAfterPaste: Bool = false,
        maskByDefault: Bool = false,
        defaultTtlSecs: UInt64 = 300,
        dedupWindowSecs: UInt64 = 90,
        suppressedSenders: [String] = [],
        suppressedApps: [String] = [],
        allowlistSenders: [String] = [],
        customRules: [CustomOtpRule] = []
    ) {
        self.enabled = enabled
        self.autoCopyIncoming = autoCopyIncoming
        self.autoClearClipboardOnExpiry = autoClearClipboardOnExpiry
        self.burnAfterPaste = burnAfterPaste
        self.maskByDefault = maskByDefault
        self.defaultTtlSecs = min(3600, max(60, defaultTtlSecs))
        self.dedupWindowSecs = min(600, max(10, dedupWindowSecs))
        self.suppressedSenders = suppressedSenders
        self.suppressedApps = suppressedApps
        self.allowlistSenders = allowlistSenders
        self.customRules = customRules
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        self.enabled = try c.decodeIfPresent(Bool.self, forKey: .enabled) ?? true
        self.autoCopyIncoming = try c.decodeIfPresent(Bool.self, forKey: .autoCopyIncoming) ?? true
        self.autoClearClipboardOnExpiry = try c.decodeIfPresent(Bool.self, forKey: .autoClearClipboardOnExpiry) ?? true
        self.burnAfterPaste = try c.decodeIfPresent(Bool.self, forKey: .burnAfterPaste) ?? false
        self.maskByDefault = try c.decodeIfPresent(Bool.self, forKey: .maskByDefault) ?? false
        self.defaultTtlSecs = min(3600, max(60, try c.decodeIfPresent(UInt64.self, forKey: .defaultTtlSecs) ?? 300))
        self.dedupWindowSecs = min(600, max(10, try c.decodeIfPresent(UInt64.self, forKey: .dedupWindowSecs) ?? 90))
        self.suppressedSenders = try c.decodeIfPresent([String].self, forKey: .suppressedSenders) ?? []
        self.suppressedApps = try c.decodeIfPresent([String].self, forKey: .suppressedApps) ?? []
        self.allowlistSenders = try c.decodeIfPresent([String].self, forKey: .allowlistSenders) ?? []
        self.customRules = try c.decodeIfPresent([CustomOtpRule].self, forKey: .customRules) ?? []
    }
}

public struct OtpCaptureInput: Codable, Equatable, Sendable {
    public var rawText: String
    public var title: String?
    public var sender: String?
    public var appId: String?
    public var appName: String?
    public var channel: OtpChannel
    public var receivedAtMs: UInt64

    enum CodingKeys: String, CodingKey {
        case rawText = "raw_text"
        case title
        case sender
        case appId = "app_id"
        case appName = "app_name"
        case channel
        case receivedAtMs = "received_at_ms"
    }

    public init(
        rawText: String,
        title: String? = nil,
        sender: String? = nil,
        appId: String? = nil,
        appName: String? = nil,
        channel: OtpChannel = .shortcut,
        receivedAtMs: UInt64 = UInt64(Date().timeIntervalSince1970 * 1000)
    ) {
        self.rawText = rawText
        self.title = title
        self.sender = sender
        self.appId = appId
        self.appName = appName
        self.channel = channel
        self.receivedAtMs = receivedAtMs
    }
}

public struct SmartLensCounts: Codable, Equatable, Sendable {
    public var codes: Int
    public var notes: Int
    public var webContacts: Int
    public var devDesign: Int
    public var media: Int
    public var files: Int

    public static let empty = SmartLensCounts(codes: 0, notes: 0, webContacts: 0, devDesign: 0, media: 0, files: 0)

    enum CodingKeys: String, CodingKey {
        case codes
        case notes
        case webContacts = "web_contacts"
        case devDesign = "dev_design"
        case media
        case files
    }

    public init(codes: Int = 0, notes: Int = 0, webContacts: Int = 0, devDesign: Int = 0, media: Int = 0, files: Int = 0) {
        self.codes = codes
        self.notes = notes
        self.webContacts = webContacts
        self.devDesign = devDesign
        self.media = media
        self.files = files
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        self.codes = try c.decodeIfPresent(Int.self, forKey: .codes) ?? 0
        self.notes = try c.decodeIfPresent(Int.self, forKey: .notes) ?? 0
        self.webContacts = try c.decodeIfPresent(Int.self, forKey: .webContacts) ?? 0
        self.devDesign = try c.decodeIfPresent(Int.self, forKey: .devDesign) ?? 0
        self.media = try c.decodeIfPresent(Int.self, forKey: .media) ?? 0
        self.files = try c.decodeIfPresent(Int.self, forKey: .files) ?? 0
    }

    public func count(for lens: SmartLens) -> Int {
        switch lens {
        case .codes: codes
        case .notes: notes
        case .webContacts: webContacts
        case .devDesign: devDesign
        case .media: media
        case .files: files
        }
    }
}

public enum PasteContentType: String, CaseIterable, Codable, Identifiable, Sendable {
    case plainText, code, url, color, image, file, richHtml
    public var id: String { rawValue }
    public var title: String {
        switch self {
        case .plainText: "Text"
        case .code: "Code"
        case .url: "Link"
        case .color: "Color"
        case .image: "Image"
        case .file: "File"
        case .richHtml: "Rich text"
        }
    }
    public var symbol: String {
        switch self {
        case .plainText: "text.alignleft"
        case .code: "chevron.left.forwardslash.chevron.right"
        case .url: "globe"
        case .color: "paintpalette"
        case .image: "photo"
        case .file: "doc"
        case .richHtml: "textformat"
        }
    }
    public var token: String {
        switch self {
        case .plainText: "text"
        case .richHtml: "html"
        default: rawValue
        }
    }
}

public struct PasteItem: Identifiable, Codable, Hashable, Sendable {
    public var id = UUID()
    public var type: PasteContentType = .plainText
    public var text: String
    public var pinned = false
    public var tags: [String] = []
    public var originDeviceId: String? = nil
    public var updatedDeviceId: String? = nil
    public var copiedDeviceId: String? = nil
    public var sourceDevice = "This device"
    public var sourceApp: String? = nil
    public var createdAt = Date()
    public var updatedAt = Date()
    public var copiedAt = Date()
    public var copiedLogical: UInt32 = 0
    public var cached = true
    public var keptOffline = false
    public var ackedPeerIds: [String] = []
    public var gatedPeerIds: [String] = []
    public var byteSize: Int? = nil
    public var data: Data? = nil
    public var fileName: String? = nil
    public var mimeType: String? = nil
    public var codeLanguage: String? = nil
    public var ocrText: String? = nil
    public var urlTitle: String? = nil
    public var imageWidth: Int? = nil
    public var imageHeight: Int? = nil
    public var clipboardHTML: String? = nil
    public var clipboardRTF: Data? = nil
    public var otpInfo: OtpInfo? = nil
    public var expiresAtMs: UInt64? = nil
    public var smartLens: SmartLens? = nil
    public var detectedEntities: [DetectedEntity] = []

    enum CodingKeys: String, CodingKey {
        case id, type, text, pinned, tags, originDeviceId, updatedDeviceId, copiedDeviceId
        case sourceDevice, sourceApp, createdAt, updatedAt, copiedAt, copiedLogical, cached, keptOffline, ackedPeerIds, gatedPeerIds
        case byteSize, data, fileName, mimeType, codeLanguage, ocrText, urlTitle
        case imageWidth, imageHeight, clipboardHTML, clipboardRTF
        case otpInfo, expiresAtMs, smartLens, detectedEntities
    }

    public init(
        id: UUID = UUID(),
        type: PasteContentType = .plainText,
        text: String,
        pinned: Bool = false,
        tags: [String] = [],
        originDeviceId: String? = nil,
        updatedDeviceId: String? = nil,
        copiedDeviceId: String? = nil,
        sourceDevice: String = "This device",
        sourceApp: String? = nil,
        createdAt: Date = Date(),
        updatedAt: Date? = nil,
        copiedAt: Date? = nil,
        copiedLogical: UInt32 = 0,
        cached: Bool = true,
        keptOffline: Bool = false,
        ackedPeerIds: [String] = [],
        gatedPeerIds: [String] = [],
        byteSize: Int? = nil,
        data: Data? = nil,
        fileName: String? = nil,
        mimeType: String? = nil,
        codeLanguage: String? = nil,
        ocrText: String? = nil,
        urlTitle: String? = nil,
        imageWidth: Int? = nil,
        imageHeight: Int? = nil,
        clipboardHTML: String? = nil,
        clipboardRTF: Data? = nil,
        otpInfo: OtpInfo? = nil,
        expiresAtMs: UInt64? = nil,
        smartLens: SmartLens? = nil,
        detectedEntities: [DetectedEntity] = []
    ) {
        self.id = id
        self.type = type
        self.text = text
        self.pinned = pinned
        self.tags = tags
        self.originDeviceId = originDeviceId
        self.updatedDeviceId = updatedDeviceId
        self.copiedDeviceId = copiedDeviceId
        self.sourceDevice = sourceDevice
        self.sourceApp = sourceApp
        self.createdAt = createdAt
        self.updatedAt = updatedAt ?? createdAt
        self.copiedAt = copiedAt ?? createdAt
        self.copiedLogical = copiedLogical
        self.cached = cached
        self.keptOffline = keptOffline
        self.ackedPeerIds = ackedPeerIds
        self.gatedPeerIds = gatedPeerIds
        self.byteSize = byteSize
        self.data = data
        self.fileName = fileName
        self.mimeType = mimeType
        self.codeLanguage = codeLanguage
        self.ocrText = ocrText
        self.urlTitle = urlTitle
        self.imageWidth = imageWidth
        self.imageHeight = imageHeight
        self.clipboardHTML = clipboardHTML
        self.clipboardRTF = clipboardRTF
        self.otpInfo = otpInfo
        self.expiresAtMs = expiresAtMs
        self.smartLens = smartLens
        self.detectedEntities = detectedEntities
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        self.id = try c.decodeIfPresent(UUID.self, forKey: .id) ?? UUID()
        self.type = try c.decodeIfPresent(PasteContentType.self, forKey: .type) ?? .plainText
        self.text = try c.decode(String.self, forKey: .text)
        self.pinned = try c.decodeIfPresent(Bool.self, forKey: .pinned) ?? false
        self.tags = try c.decodeIfPresent([String].self, forKey: .tags) ?? []
        self.originDeviceId = try c.decodeIfPresent(String.self, forKey: .originDeviceId)
        self.updatedDeviceId = try c.decodeIfPresent(String.self, forKey: .updatedDeviceId)
        self.copiedDeviceId = try c.decodeIfPresent(String.self, forKey: .copiedDeviceId)
        self.sourceDevice = try c.decodeIfPresent(String.self, forKey: .sourceDevice) ?? "This device"
        self.sourceApp = try c.decodeIfPresent(String.self, forKey: .sourceApp)
        let created = try c.decodeIfPresent(Date.self, forKey: .createdAt) ?? Date()
        self.createdAt = created
        self.updatedAt = try c.decodeIfPresent(Date.self, forKey: .updatedAt) ?? created
        self.copiedAt = try c.decodeIfPresent(Date.self, forKey: .copiedAt) ?? created
        self.copiedLogical = try c.decodeIfPresent(UInt32.self, forKey: .copiedLogical) ?? 0
        self.cached = try c.decodeIfPresent(Bool.self, forKey: .cached) ?? true
        self.keptOffline = try c.decodeIfPresent(Bool.self, forKey: .keptOffline) ?? false
        self.gatedPeerIds = try c.decodeIfPresent([String].self, forKey: .gatedPeerIds) ?? []
        self.ackedPeerIds = try c.decodeIfPresent([String].self, forKey: .ackedPeerIds) ?? []
        self.byteSize = try c.decodeIfPresent(Int.self, forKey: .byteSize)
        self.data = try c.decodeIfPresent(Data.self, forKey: .data)
        self.fileName = try c.decodeIfPresent(String.self, forKey: .fileName)
        self.mimeType = try c.decodeIfPresent(String.self, forKey: .mimeType)
        self.codeLanguage = try c.decodeIfPresent(String.self, forKey: .codeLanguage)
        self.ocrText = try c.decodeIfPresent(String.self, forKey: .ocrText)
        self.urlTitle = try c.decodeIfPresent(String.self, forKey: .urlTitle)
        self.imageWidth = try c.decodeIfPresent(Int.self, forKey: .imageWidth)
        self.imageHeight = try c.decodeIfPresent(Int.self, forKey: .imageHeight)
        self.clipboardHTML = try c.decodeIfPresent(String.self, forKey: .clipboardHTML)
        self.clipboardRTF = try c.decodeIfPresent(Data.self, forKey: .clipboardRTF)
        self.otpInfo = try c.decodeIfPresent(OtpInfo.self, forKey: .otpInfo)
        self.expiresAtMs = try c.decodeIfPresent(UInt64.self, forKey: .expiresAtMs)
        self.smartLens = try c.decodeIfPresent(SmartLens.self, forKey: .smartLens)
        self.detectedEntities = try c.decodeIfPresent([DetectedEntity].self, forKey: .detectedEntities) ?? []
    }

    public var isOtp: Bool { otpInfo != nil }

    public var expiresAt: Date? {
        expiresAtMs.map { Date(timeIntervalSince1970: Double($0) / 1000.0) }
    }

    public func remainingOtpSeconds(at now: Date = Date()) -> Int? {
        guard let expiresAt else { return nil }
        return Int(ceil(expiresAt.timeIntervalSince(now)))
    }

    public func isOtpExpired(at now: Date = Date()) -> Bool {
        guard let remaining = remainingOtpSeconds(at: now) else { return false }
        return remaining <= 0
    }

    public func formattedOtpCountdown(at now: Date = Date()) -> String? {
        guard let remaining = remainingOtpSeconds(at: now) else { return nil }
        if remaining <= 0 { return "Expired" }
        let minutes = remaining / 60
        let seconds = remaining % 60
        return String(format: "%d:%02d", minutes, seconds)
    }

    public var resolvedSmartLens: SmartLens {
        if let smartLens { return smartLens }
        if otpInfo != nil { return .codes }
        switch type {
        case .image: return .media
        case .file: return .files
        case .code, .color: return .devDesign
        case .url: return .webContacts
        case .richHtml: return .notes
        case .plainText:
            let entities = resolvedDetectedEntities
            if entities.contains(where: { $0.kind == .jwt || $0.kind == .json || $0.kind == .uuid || $0.kind == .color }) {
                return .devDesign
            }
            if entities.contains(where: { $0.kind == .email || $0.kind == .phone || $0.kind == .url }) {
                return .webContacts
            }
            return .notes
        }
    }

    public var resolvedDetectedEntities: [DetectedEntity] {
        if !detectedEntities.isEmpty { return detectedEntities }
        return Self.detectFallbackEntities(for: text, type: type)
    }

    private static func detectFallbackEntities(for raw: String, type: PasteContentType) -> [DetectedEntity] {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, type != .image, type != .file else { return [] }
        var entities: [DetectedEntity] = []

        if let parsed = ParsedColor(trimmed) {
            entities.append(DetectedEntity(kind: .color, value: parsed.hex, label: parsed.hex, metadata: parsed.oklch))
        }

        // JWT detection (header.payload.signature)
        let jwtParts = trimmed.split(separator: ".")
        if jwtParts.count == 3 && trimmed.hasPrefix("eyJ") && !trimmed.contains(where: \.isWhitespace) {
            let summary = decodeJwtSummary(String(jwtParts[1]))
            entities.append(DetectedEntity(kind: .jwt, value: trimmed, label: "JWT", metadata: summary))
        }

        // JSON object/array detection
        if (trimmed.hasPrefix("{") && trimmed.hasSuffix("}")) || (trimmed.hasPrefix("[") && trimmed.hasSuffix("]")),
           let jsonData = trimmed.data(using: .utf8),
           let parsedObj = try? JSONSerialization.jsonObject(with: jsonData) {
            let summary: String
            if let dict = parsedObj as? [String: Any] {
                summary = "{ \(dict.count) \(dict.count == 1 ? "key" : "keys") }"
            } else if let arr = parsedObj as? [Any] {
                summary = "[ \(arr.count) \(arr.count == 1 ? "item" : "items") ]"
            } else {
                summary = "JSON"
            }
            entities.append(DetectedEntity(kind: .json, value: trimmed, label: "JSON", metadata: summary))
        }

        // Email detection
        if let emailRange = trimmed.range(of: #"[A-Za-z0-9._%+\-]+@[A-Za-z0-9.\-]+\.[A-Za-z]{2,}"#, options: .regularExpression) {
            let email = String(trimmed[emailRange])
            entities.append(DetectedEntity(kind: .email, value: email, label: email, actionUrl: "mailto:\(email)"))
        }

        // Phone detection (requires at least 7 digits and phone-like punctuation or leading +)
        if let phoneRange = trimmed.range(of: #"(?<!\d)(\+?\d{1,3}[\s.\-]?)?(\(?\d{3}\)?[\s.\-])\d{3}[\s.\-]\d{4}(?!\d)"#, options: .regularExpression) {
            let phone = String(trimmed[phoneRange]).trimmingCharacters(in: .whitespacesAndNewlines)
            let digits = phone.filter { $0.isNumber || $0 == "+" }
            if digits.count >= 7 {
                entities.append(DetectedEntity(kind: .phone, value: phone, label: phone, actionUrl: "tel:\(digits)"))
            }
        }

        return entities
    }

    private static func decodeJwtSummary(_ payloadSegment: String) -> String? {
        var padded = payloadSegment
            .replacingOccurrences(of: "-", with: "+")
            .replacingOccurrences(of: "_", with: "/")
        let remainder = padded.count % 4
        if remainder > 0 {
            padded += String(repeating: "=", count: 4 - remainder)
        }
        guard let data = Data(base64Encoded: padded),
              let json = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else {
            return nil
        }
        var parts: [String] = []
        if let sub = json["sub"] as? String { parts.append("sub: \(sub)") }
        if let iss = json["iss"] as? String { parts.append("iss: \(iss)") }
        if let exp = json["exp"] as? Double {
            let date = Date(timeIntervalSince1970: exp)
            parts.append(date > Date() ? "valid" : "expired")
        }
        return parts.isEmpty ? "Token contents" : parts.joined(separator: " · ")
    }

    public func wasCopiedAfter(_ other: PasteItem) -> Bool {
        if copiedAt != other.copiedAt { return copiedAt > other.copiedAt }
        if copiedLogical != other.copiedLogical { return copiedLogical > other.copiedLogical }
        return id.uuidString > other.id.uuidString
    }

    /// Puts a changed clip into canonical history order without duplicates.
    public static func promoteInList(_ items: [PasteItem], promoted: PasteItem) -> [PasteItem] {
        var next = items.filter { $0.id != promoted.id }
        next.insert(promoted, at: 0)
        return next.sorted { lhs, rhs in
            if lhs.pinned != rhs.pinned {
                return lhs.pinned && !rhs.pinned
            }
            return lhs.wasCopiedAfter(rhs)
        }
    }

    /// Advances a locally recopied item strictly past both `now` and the current
    /// maximum `copiedAt` in `items` (so identical or future timestamps still move
    /// the recopied clip to the top of its pinned partition without mutating `createdAt`).
    public static func promoteRecopied(
        in items: [PasteItem],
        itemID: UUID,
        pendingUndo: [PasteItem] = [],
        now: Date = Date()
    ) -> [PasteItem] {
        guard var promoted = items.first(where: { $0.id == itemID }) else {
            return items
        }
        let latest = (items + pendingUndo).max { lhs, rhs in
            if lhs.copiedAt != rhs.copiedAt { return lhs.copiedAt < rhs.copiedAt }
            return lhs.copiedLogical < rhs.copiedLogical
        }
        let latestCopiedAt = latest?.copiedAt ?? promoted.copiedAt
        let nextCopiedAt: Date
        let nextLogical: UInt32
        if now > latestCopiedAt {
            nextCopiedAt = now
            nextLogical = 0
        } else {
            let advanced = latestCopiedAt.addingTimeInterval(0.001)
            if advanced > latestCopiedAt {
                nextCopiedAt = advanced
                nextLogical = 0
            } else {
                nextCopiedAt = latestCopiedAt
                let baseLogical = latest?.copiedLogical ?? promoted.copiedLogical
                nextLogical = baseLogical < UInt32.max ? baseLogical + 1 : UInt32.max
            }
        }
        promoted.copiedAt = nextCopiedAt
        promoted.copiedLogical = nextLogical
        promoted.updatedAt = max(promoted.updatedAt, nextCopiedAt)
        return promoteInList(items, promoted: promoted)
    }
}

public enum TransportTier: String, Codable, Sendable {
    case lan, meshVpn, p2p, relay, offline, seenOnLan
    public var title: String {
        switch self {
        case .lan: "LAN"
        case .meshVpn: "Tailscale"
        case .p2p: "P2P"
        case .relay: "Relay"
        case .offline: "Offline"
        case .seenOnLan: "Seen on this network"
        }
    }
    public var statusTitle: String {
        switch self {
        case .lan, .meshVpn, .p2p, .relay: "Online"
        case .seenOnLan: "Nearby"
        case .offline: "Offline"
        }
    }
    public var statusColorToken: String {
        switch self {
        case .lan, .meshVpn, .p2p, .relay, .seenOnLan: "lan"
        case .offline: "offline"
        }
    }
    public var colorToken: String { self == .seenOnLan ? "lan" : rawValue }
}

public struct CirclePeer: Identifiable, Codable, Equatable, Sendable {
    public var deviceId: String
    public var name: String
    public var platform: String
    public var transportTier: TransportTier
    public var online: Bool
    public var seenOnLan = false
    public var lastError: String? = nil
    public var directLookupReady = false
    public var directCloseReason: String? = nil
    public var irohLookupReady = false
    public var irohCloseReason: String? = nil
    public var id: String { deviceId }
    public var badgeTier: TransportTier {
        if online { return transportTier }
        if seenOnLan { return .seenOnLan }
        return .offline
    }
    public var diagnosticsLine: String {
        let direct = "Direct " + (directLookupReady ? "ready" : "not ready") + (directCloseReason.map { " · \($0)" } ?? "")
        let iroh = "iroh " + (irohLookupReady ? "ready" : "not ready") + (irohCloseReason.map { " · \($0)" } ?? "")
        return direct + " · " + iroh
    }

    /// Platform-native SF Symbol used in Blip-style peer strips, receipt popovers, and transfer selectors.
    public var platformSymbol: String {
        let lower = platform.lowercased()
        if lower.contains("mac") || lower.contains("darwin") { return "laptopcomputer" }
        if lower.contains("ipad") { return "ipad" }
        if lower.contains("ios") || lower.contains("iphone") { return "iphone" }
        if lower.contains("android") { return "iphone.gen3" }
        if lower.contains("win") { return "desktopcomputer" }
        if lower.contains("linux") { return "display" }
        return "laptopcomputer"
    }
}

// MARK: - Delivery Receipt State & Per-Device Breakdown (v2.0)

public enum DeliveryReceiptKind: String, CaseIterable, Codable, Equatable, Hashable, Sendable {
    case local
    case online
    case limit
    case all
}

public enum DeliveryReceiptState: Equatable, Hashable, Sendable {
    case local
    /// Nothing has confirmed the clip yet, although these devices should get it.
    case waiting([String])
    case online(acked: Int, total: Int)
    case sizeLimit
    case allDevices(total: Int)

    public var kind: DeliveryReceiptKind {
        switch self {
        case .local, .waiting: .local
        case .online: .online
        case .sizeLimit: .limit
        case .allDevices: .all
        }
    }

    public var shortCountLabel: String {
        switch self {
        case .local:
            return "Local"
        case .waiting:
            return "Waiting"
        case .online(let acked, let total):
            return "\(acked)/\(total)"
        case .sizeLimit:
            return "On demand"
        case .allDevices(let total):
            return "\(total)/\(total)"
        }
    }

    public var accessibilitySummary: String {
        switch self {
        case .local:
            return "Saved on this device"
        case .waiting(let names):
            guard let first = names.first else { return "Waiting for your devices" }
            return names.count == 1 ? "Waiting for \(first)" : "Waiting for \(first) and \(names.count - 1) more"
        case .online(let acked, let total):
            return "Confirmed on \(acked) of \(total) eligible devices"
        case .sizeLimit:
            return "Attachment available on demand"
        case .allDevices(let total):
            return "Confirmed on all \(total) eligible devices"
        }
    }
}

public enum PeerReceiptStatus: Equatable, Hashable, Sendable {
    case origin
    case cached
    case sleepingQueued
    case gated
    case unconfirmed
    case metadata
    case onDemand

    public var label: String {
        switch self {
        case .origin: "From"
        case .cached: "Delivered"
        case .sleepingQueued: "Offline · Unconfirmed"
        case .gated: "Not eligible"
        case .unconfirmed: "Online · Unconfirmed"
        case .metadata: "Details received"
        case .onDemand: "On demand"
        }
    }

    public var symbol: String {
        switch self {
        case .origin: "arrow.up.circle.fill"
        case .cached: "checkmark.circle.fill"
        case .sleepingQueued: "moon.zzz.fill"
        case .gated: "minus.circle"
        case .unconfirmed: "clock"
        case .metadata: "checkmark.circle"
        case .onDemand: "icloud.and.arrow.down"
        }
    }
}

public struct PeerReceiptEntry: Identifiable, Equatable, Hashable, Sendable {
    public let id: String
    public let name: String
    public let platform: String
    public let platformSymbol: String
    public let online: Bool
    public let transportTitle: String
    public let status: PeerReceiptStatus
    public let isSelf: Bool

    public init(
        id: String,
        name: String,
        platform: String,
        platformSymbol: String,
        online: Bool,
        transportTitle: String,
        status: PeerReceiptStatus,
        isSelf: Bool
    ) {
        self.id = id
        self.name = name
        self.platform = platform
        self.platformSymbol = platformSymbol
        self.online = online
        self.transportTitle = transportTitle
        self.status = status
        self.isSelf = isSelf
    }
}

public struct DecodedJWTInfo: Equatable, Sendable {
    public let headerJSON: String?
    public let payloadJSON: String
    public let summary: String
    public let isExpired: Bool?

    public init(headerJSON: String?, payloadJSON: String, summary: String, isExpired: Bool?) {
        self.headerJSON = headerJSON
        self.payloadJSON = payloadJSON
        self.summary = summary
        self.isExpired = isExpired
    }
}

/// Strips marketing/analytics tracking parameters (`?utm=`, `?utm_*=`, `fbclid`, `gclid`, etc.)
/// while keeping functional query parameters and fragments intact.
public enum UniSyncURLCleaner {
    private static let exactTrackingKeys: Set<String> = [
        "utm",
        "fbclid",
        "gclid",
        "dclid",
        "gbraid",
        "wbraid",
        "msclkid",
        "mc_cid",
        "mc_eid",
        "igshid",
        "yclid",
        "ref_src",
        "ref_url",
        "mkt_tok",
        "_hsenc",
        "_hsmi",
        "s_cid",
        "vero_id",
        "oly_anon_id",
        "oly_enc_id",
        "si",
    ]

    public static func isTrackingParameter(_ name: String) -> Bool {
        let lower = name.lowercased()
        return lower.hasPrefix("utm_") || exactTrackingKeys.contains(lower)
    }

    public static func cleanURLString(from raw: String) -> String? {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty,
              var components = URLComponents(string: trimmed),
              let scheme = components.scheme?.lowercased(),
              scheme == "http" || scheme == "https",
              let host = components.host, !host.isEmpty else {
            return nil
        }

        if let queryItems = components.queryItems {
            let kept = queryItems.filter { !isTrackingParameter($0.name) }
            components.queryItems = kept.isEmpty ? nil : kept
        }
        return components.string
    }

    public static func hasTrackingParameters(_ raw: String) -> Bool {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let components = URLComponents(string: trimmed),
              let scheme = components.scheme?.lowercased(),
              scheme == "http" || scheme == "https",
              let host = components.host, !host.isEmpty,
              let queryItems = components.queryItems else {
            return false
        }
        return queryItems.contains { isTrackingParameter($0.name) }
    }

    public static func displayDomain(from raw: String) -> String? {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let host = URLComponents(string: trimmed)?.host, !host.isEmpty else { return nil }
        return host.hasPrefix("www.") ? String(host.dropFirst(4)) : host
    }
}

public extension PasteItem {
    /// Whether this item is an uncached remote attachment held back by the receiving download policy / limit.
    func isHeldAboveSizeLimit(
        localDeviceId: String? = nil,
        downloadPolicy: ClipboardDownloadPolicy? = nil
    ) -> Bool {
        guard (type == .file || type == .image), !cached, !keptOffline else { return false }
        if let localDeviceId, let originDeviceId, originDeviceId == localDeviceId {
            return false
        }
        guard let downloadPolicy, downloadPolicy.mode == .sizeLimit, downloadPolicy.isValid,
              !downloadPolicy.isUnlimited, let byteSize, byteSize >= 0 else { return false }
        return UInt64(byteSize) > downloadPolicy.limitBytes
    }

    /// Computes the truthful v2.0 `12pt` circular delivery receipt state from real `ackedPeerIds`,
    /// paired Circle `peers`, local cache state, and active `downloadPolicy`.
    func deliveryReceiptState(
        peers: [CirclePeer],
        localDeviceId: String? = nil,
        downloadPolicy: ClipboardDownloadPolicy? = nil
    ) -> DeliveryReceiptState {
        if (type == .image || type == .file) && !cached && !keptOffline {
            return .sizeLimit
        }

        let remotePeers = peers.filter { peer in
            if gatedPeerIds.contains(peer.deviceId) { return false }
            guard let localDeviceId else { return true }
            return peer.deviceId != localDeviceId
        }
        guard !remotePeers.isEmpty else {
            return .local
        }

        let remoteIDs = Set(remotePeers.map(\.deviceId))
        let confirmed = Set(ackedPeerIds).intersection(remoteIDs)
        if confirmed.count >= remotePeers.count {
            return .allDevices(total: remotePeers.count + 1)
        }
        if !confirmed.isEmpty {
            return .online(acked: confirmed.count + 1, total: remotePeers.count + 1)
        }
        // The device a clip came from already has it, so there is nothing to wait for there.
        let waiting = remotePeers.filter { $0.deviceId != originDeviceId }.map(\.name)
        return waiting.isEmpty ? .local : .waiting(waiting)
    }

    /// Builds the per-device breakdown shown in the delivery receipt popover (`Origin`, `Cached`,
    /// `Sleeping · Queued`, `On demand`).
    func peerReceiptBreakdown(
        peers: [CirclePeer],
        localDeviceId: String? = nil,
        localDeviceName: String = "This device",
        downloadPolicy: ClipboardDownloadPolicy? = nil
    ) -> [PeerReceiptEntry] {
        var entries: [PeerReceiptEntry] = []

        let selfIsOrigin: Bool = {
            if let localDeviceId, let originDeviceId {
                return originDeviceId == localDeviceId
            }
            return originDeviceId == nil || sourceDevice == "This device" || sourceDevice == localDeviceName
        }()

        let selfStatus: PeerReceiptStatus
        if selfIsOrigin {
            selfStatus = .origin
        } else if (type == .file || type == .image) && !cached && !keptOffline {
            selfStatus = .onDemand
        } else {
            selfStatus = .cached
        }

        entries.append(
            PeerReceiptEntry(
                id: localDeviceId ?? "local-self",
                name: localDeviceName,
                platform: "This device",
                platformSymbol: "iphone",
                online: true,
                transportTitle: "Local",
                status: selfStatus,
                isSelf: true
            )
        )

        let ackedSet = Set(ackedPeerIds)
        let isAttachment = type == .file || type == .image
        for peer in peers where peer.deviceId != localDeviceId {
            let status: PeerReceiptStatus
            if gatedPeerIds.contains(peer.deviceId) {
                status = .gated
            } else if ackedSet.contains(peer.deviceId) {
                status = isAttachment ? .metadata : (peer.deviceId == originDeviceId ? .origin : .cached)
            } else {
                status = peer.online ? .unconfirmed : .sleepingQueued
            }

            entries.append(
                PeerReceiptEntry(
                    id: peer.deviceId,
                    name: peer.name,
                    platform: peer.platform,
                    platformSymbol: peer.platformSymbol,
                    online: peer.online,
                    transportTitle: peer.badgeTier.title,
                    status: status,
                    isSelf: false
                )
            )
        }

        return entries
    }

    var cleanURLString: String? {
        UniSyncURLCleaner.cleanURLString(from: text)
    }

    var hasCleanableTrackingURL: Bool {
        UniSyncURLCleaner.hasTrackingParameters(text)
    }

    var markdownCodeFence: String {
        let lang = (codeLanguage ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return "```\(lang)\n\(text)\n```"
    }

    func prettyPrintedJSON() -> String? {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard (trimmed.hasPrefix("{") && trimmed.hasSuffix("}"))
            || (trimmed.hasPrefix("[") && trimmed.hasSuffix("]")),
            let rawData = trimmed.data(using: .utf8),
            let obj = try? JSONSerialization.jsonObject(with: rawData),
            let prettyData = try? JSONSerialization.data(withJSONObject: obj, options: [.prettyPrinted, .sortedKeys]) else {
            return nil
        }
        return String(data: prettyData, encoding: .utf8)
    }

    func jsonStructureSummary() -> String? {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard (trimmed.hasPrefix("{") && trimmed.hasSuffix("}"))
            || (trimmed.hasPrefix("[") && trimmed.hasSuffix("]")),
            let rawData = trimmed.data(using: .utf8),
            let obj = try? JSONSerialization.jsonObject(with: rawData) else {
            return nil
        }
        if let dict = obj as? [String: Any] {
            return "{ \(dict.count) \(dict.count == 1 ? "key" : "keys") }"
        }
        if let arr = obj as? [Any] {
            return "[ \(arr.count) \(arr.count == 1 ? "item" : "items") ]"
        }
        return nil
    }

    func decodedJWT(now: Date = Date()) -> DecodedJWTInfo? {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard trimmed.hasPrefix("eyJ") else { return nil }
        let parts = trimmed.split(separator: ".")
        guard parts.count == 3, !trimmed.contains(where: \.isWhitespace) else {
            return nil
        }

        func decodeSegment(_ segment: Substring) -> (raw: [String: Any], pretty: String)? {
            var padded = String(segment)
                .replacingOccurrences(of: "-", with: "+")
                .replacingOccurrences(of: "_", with: "/")
            let remainder = padded.count % 4
            if remainder > 0 {
                padded += String(repeating: "=", count: 4 - remainder)
            }
            guard let data = Data(base64Encoded: padded),
                  let dict = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
                  let prettyData = try? JSONSerialization.data(withJSONObject: dict, options: [.prettyPrinted, .sortedKeys]),
                  let pretty = String(data: prettyData, encoding: .utf8) else {
                return nil
            }
            return (dict, pretty)
        }

        guard let payload = decodeSegment(parts[1]) else { return nil }
        let header = decodeSegment(parts[0])
        var summaryParts: [String] = []
        if let alg = header?.raw["alg"] as? String { summaryParts.append(alg) }
        if let sub = payload.raw["sub"] as? String { summaryParts.append("sub: \(sub)") }
        if let iss = payload.raw["iss"] as? String { summaryParts.append("iss: \(iss)") }
        var isExpired: Bool? = nil
        if let exp = payload.raw["exp"] as? Double {
            let expired = Date(timeIntervalSince1970: exp) <= now
            isExpired = expired
            summaryParts.append(expired ? "expired" : "valid")
        }
        return DecodedJWTInfo(
            headerJSON: header?.pretty,
            payloadJSON: payload.pretty,
            summary: summaryParts.isEmpty ? "Token contents" : summaryParts.joined(separator: " · "),
            isExpired: isExpired
        )
    }

    /// Dynamic, content-aware primary verb displayed across Inline Stream, Masonry tiles, and Keyboard Extension.
    func primarySmartActionTitle(
        localDeviceId: String? = nil,
        downloadPolicy: ClipboardDownloadPolicy? = nil
    ) -> String {
        if isOtp {
            return "Copy and delete"
        }
        switch type {
        case .file:
            if isHeldAboveSizeLimit(localDeviceId: localDeviceId, downloadPolicy: downloadPolicy) || !cached {
                if let byteSize, byteSize > 0 {
                    return "Download \(ByteCountFormatter.string(fromByteCount: Int64(byteSize), countStyle: .file))"
                }
                return "Download"
            }
            return keptOffline ? "Copy file" : "Keep offline"
        case .color:
            return "Copy HEX"
        case .image:
            if let ocr = ocrText, !ocr.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                return "Copy text"
            }
            return "Extract text"
        case .url:
            return hasCleanableTrackingURL ? "Copy clean URL" : "Copy link"
        case .code:
            if let lang = codeLanguage, !lang.isEmpty {
                return "Copy \(lang.capitalized)"
            }
            return "Copy code"
        case .richHtml:
            return "Copy formatted"
        case .plainText:
            if decodedJWT() != nil { return "Decode JWT" }
            if prettyPrintedJSON() != nil { return "Prettify JSON" }
            return "Copy text"
        }
    }

    /// Next suggested auto-sync size preset (in bytes) above this attachment's byte size.
    var nextSuggestedSizeLimitBytes: UInt64 {
        let bytes = UInt64(max(0, byteSize ?? 0))
        for mb in ClipboardDownloadPolicy.presetMiBValues {
            let candidate = UInt64(mb) * ClipboardDownloadPolicy.mib
            if candidate >= bytes {
                return candidate
            }
        }
        let mib = ClipboardDownloadPolicy.mib
        let rounded = ((bytes + mib - 1) / mib) * mib
        return min(rounded, ClipboardDownloadPolicy.unlimitedBytes - 1)
    }
}

public struct CircleStatus: Equatable, Sendable {
    public var peers: [CirclePeer] = []
    public var epoch: Int? = nil
    public var syncing = false
    public var viaRelay = false
    public var onlineCount: Int { peers.filter(\.online).count }
    public var label: String {
        if peers.isEmpty { return "Local only" }
        if syncing { return "Encrypted · syncing" }
        if onlineCount == 0 && viaRelay { return "Encrypted · via relay" }
        return "Encrypted · \(onlineCount) online"
    }
    public var style: String { syncing || (onlineCount == 0 && viaRelay) ? "syncing" : onlineCount > 0 ? "online" : "localOnly" }
    public var glyph: String {
        if peers.isEmpty { return "lock" }
        if syncing { return "arrow.triangle.2.circlepath" }
        if onlineCount == 0 && viaRelay { return "lock.icloud" }
        return onlineCount > 0 ? "checkmark.shield" : "shield"
    }
}

public struct PairingSession: Sendable {
    public var pin: String
    public var uri: String
    public var expiresAt: Date
    public var address: String? = nil

    /// Returns a QR-encodable payload when a `unisync://` URI or valid address+PIN is available.
    public var qrPayload: String? {
        if !uri.isEmpty { return uri }
        guard let address, !address.isEmpty, !pin.isEmpty else { return nil }
        var components = URLComponents()
        components.scheme = "unisync"
        components.host = "pair"
        components.path = "/v1/pin"
        components.queryItems = [
            URLQueryItem(name: "addr", value: address),
            URLQueryItem(name: "pin", value: pin),
        ]
        return components.string
    }
}

public struct PendingDeleteToast: Identifiable, Sendable {
    public var id: UUID { item.id }
    public var item: PasteItem
    public var index: Int
    public var expiresAt: Date
}

public struct ArrivalToast: Equatable, Sendable {
    public var id: UUID { item.id }
    public var item: PasteItem
}

public enum StatusToastKind: Equatable, Sendable {
    case info
    case success
    case warning
}

public struct StatusToast: Identifiable, Equatable, Sendable {
    public let id = UUID()
    public let text: String
    public let symbol: String
    public let kind: StatusToastKind
    public let actionTitle: String?

    public init(text: String, symbol: String = "checkmark.circle.fill", kind: StatusToastKind = .info, actionTitle: String? = nil) {
        self.text = text
        self.symbol = symbol
        self.kind = kind
        self.actionTitle = actionTitle
    }
}

/// Parses `#RGB`, `#RGBA`, `#RRGGBB`, `#RRGGBBAA`, `rgb(...)`, `rgba(...)`, `hsl(...)`, and `hsla(...)`
/// color strings into normalized sRGB + alpha values with WCAG contrast helpers.
public struct ParsedColor: Equatable, Sendable {
    public let red: Int
    public let green: Int
    public let blue: Int
    public let alpha: Double

    public init(red: Int, green: Int, blue: Int, alpha: Double = 1.0) {
        self.red = min(255, max(0, red))
        self.green = min(255, max(0, green))
        self.blue = min(255, max(0, blue))
        self.alpha = min(1.0, max(0.0, alpha))
    }

    private init(r: Int, g: Int, b: Int, a: Double) {
        self.red = min(255, max(0, r))
        self.green = min(255, max(0, g))
        self.blue = min(255, max(0, b))
        self.alpha = min(1.0, max(0.0, a))
    }

    public init?(_ text: String) {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }

        if let hexParsed = Self.parseHex(trimmed) {
            self = hexParsed
            return
        }
        if let rgbParsed = Self.parseRGB(trimmed) {
            self = rgbParsed
            return
        }
        if let hslParsed = Self.parseHSL(trimmed) {
            self = hslParsed
            return
        }
        return nil
    }

    public var color: Color {
        Color(.sRGB, red: Double(red) / 255.0, green: Double(green) / 255.0, blue: Double(blue) / 255.0, opacity: alpha)
    }

    public var hex: String {
        if alpha < 0.999 {
            let a = Int((alpha * 255.0).rounded())
            return String(format: "#%02X%02X%02X%02X", red, green, blue, a)
        }
        return String(format: "#%02X%02X%02X", red, green, blue)
    }

    public var rgb: String {
        if alpha < 0.999 {
            return String(format: "rgba(%d, %d, %d, %.2f)", red, green, blue, alpha)
        }
        return "rgb(\(red), \(green), \(blue))"
    }

    public var hsl: String {
        let r = Double(red) / 255.0
        let g = Double(green) / 255.0
        let b = Double(blue) / 255.0
        let maxVal = max(r, g, b)
        let minVal = min(r, g, b)
        let delta = maxVal - minVal
        let lightness = (maxVal + minVal) / 2.0
        var hue = 0.0
        if delta != 0 {
            if maxVal == r {
                hue = ((g - b) / delta).truncatingRemainder(dividingBy: 6)
            } else if maxVal == g {
                hue = (b - r) / delta + 2
            } else {
                hue = (r - g) / delta + 4
            }
            hue *= 60
            if hue < 0 { hue += 360 }
        }
        let saturation = delta == 0 ? 0 : delta / (1 - abs(2 * lightness - 1))
        let h = Int(hue.rounded())
        let s = Int((saturation * 100).rounded())
        let l = Int((lightness * 100).rounded())
        if alpha < 0.999 {
            return String(format: "hsla(%d, %d%%, %d%%, %.2f)", h, s, l, alpha)
        }
        return "hsl(\(h), \(s)%, \(l)%)"
    }

    public var oklch: String {
        func srgbToLinear(_ channel: Int) -> Double {
            let c = Double(channel) / 255.0
            return c <= 0.04045 ? c / 12.92 : pow((c + 0.055) / 1.055, 2.4)
        }
        let r = srgbToLinear(red)
        let g = srgbToLinear(green)
        let b = srgbToLinear(blue)
        let l = cbrt(0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b)
        let m = cbrt(0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b)
        let s = cbrt(0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b)
        let okL = 0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s
        let okA = 1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s
        let okB = 0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s
        let chroma = sqrt(okA * okA + okB * okB)
        var hue = atan2(okB, okA) * 180.0 / .pi
        if hue < 0 { hue += 360.0 }
        let lPct = max(0.0, min(100.0, okL * 100.0))
        if alpha < 0.999 {
            return String(format: "oklch(%.1f%% %.3f %.1f / %.2f)", lPct, chroma, hue, alpha)
        }
        return String(format: "oklch(%.1f%% %.3f %.1f)", lPct, chroma, hue)
    }

    public var relativeLuminance: Double {
        func linear(_ channel: Int) -> Double {
            let c = Double(channel) / 255.0
            return c <= 0.03928 ? c / 12.92 : pow((c + 0.055) / 1.055, 2.4)
        }
        return 0.2126 * linear(red) + 0.7152 * linear(green) + 0.0722 * linear(blue)
    }

    public func contrastRatio(againstWhite: Bool) -> Double {
        let l1 = againstWhite ? 1.0 : relativeLuminance
        let l2 = againstWhite ? relativeLuminance : 0.0
        return (max(l1, l2) + 0.05) / (min(l1, l2) + 0.05)
    }

    // MARK: - Parsers

    private static func make(r: Int, g: Int, b: Int, a: Double = 1.0) -> ParsedColor {
        ParsedColor(r: r, g: g, b: b, a: a)
    }

    private static func parseHex(_ text: String) -> ParsedColor? {
        // Without the "#", words and numbers such as "facade" and "123456" would count as colours.
        guard text.hasPrefix("#") else { return nil }
        let raw = String(text.dropFirst())
        guard raw.allSatisfy(\.isHexDigit) else { return nil }
        switch raw.count {
        case 3:
            let chars = Array(raw)
            guard let r = Int(String([chars[0], chars[0]]), radix: 16),
                  let g = Int(String([chars[1], chars[1]]), radix: 16),
                  let b = Int(String([chars[2], chars[2]]), radix: 16) else { return nil }
            return make(r: r, g: g, b: b, a: 1.0)
        case 4:
            let chars = Array(raw)
            guard let r = Int(String([chars[0], chars[0]]), radix: 16),
                  let g = Int(String([chars[1], chars[1]]), radix: 16),
                  let b = Int(String([chars[2], chars[2]]), radix: 16),
                  let a = Int(String([chars[3], chars[3]]), radix: 16) else { return nil }
            return make(r: r, g: g, b: b, a: Double(a) / 255.0)
        case 6:
            guard let number = Int(raw, radix: 16) else { return nil }
            return make(r: (number >> 16) & 255, g: (number >> 8) & 255, b: number & 255, a: 1.0)
        case 8:
            guard let number = UInt64(raw, radix: 16) else { return nil }
            let r = Int((number >> 24) & 255)
            let g = Int((number >> 16) & 255)
            let b = Int((number >> 8) & 255)
            let a = Double(number & 255) / 255.0
            return make(r: r, g: g, b: b, a: a)
        default:
            return nil
        }
    }

    private static func parseRGB(_ text: String) -> ParsedColor? {
        let lower = text.lowercased()
        let prefix: String
        if lower.hasPrefix("rgba(") && lower.hasSuffix(")") {
            prefix = "rgba("
        } else if lower.hasPrefix("rgb(") && lower.hasSuffix(")") {
            prefix = "rgb("
        } else {
            return nil
        }
        let inner = String(lower.dropFirst(prefix.count).dropLast())
        let parts = tokenizeFunctionalArgs(inner)
        guard parts.count == 3 || parts.count == 4 else { return nil }

        func parseChannel(_ token: String) -> Int? {
            if token.hasSuffix("%"), let pct = Double(token.dropLast()) {
                guard pct >= 0 && pct <= 100 else { return nil }
                return Int((pct * 2.55).rounded())
            }
            guard let v = Double(token), v >= 0 && v <= 255 else { return nil }
            return Int(v.rounded())
        }

        guard let r = parseChannel(parts[0]),
              let g = parseChannel(parts[1]),
              let b = parseChannel(parts[2]) else { return nil }
        let a: Double
        if parts.count == 4 {
            guard let parsedA = parseAlpha(parts[3]) else { return nil }
            a = parsedA
        } else {
            a = 1.0
        }
        return make(r: r, g: g, b: b, a: a)
    }

    private static func parseHSL(_ text: String) -> ParsedColor? {
        let lower = text.lowercased()
        let prefix: String
        if lower.hasPrefix("hsla(") && lower.hasSuffix(")") {
            prefix = "hsla("
        } else if lower.hasPrefix("hsl(") && lower.hasSuffix(")") {
            prefix = "hsl("
        } else {
            return nil
        }
        let inner = String(lower.dropFirst(prefix.count).dropLast())
        let parts = tokenizeFunctionalArgs(inner)
        guard parts.count == 3 || parts.count == 4 else { return nil }

        var hueToken = parts[0]
        if hueToken.hasSuffix("deg") { hueToken = String(hueToken.dropLast(3)) }
        guard let rawH = Double(hueToken),
              parts[1].hasSuffix("%"), let rawS = Double(parts[1].dropLast()), rawS >= 0 && rawS <= 100,
              parts[2].hasSuffix("%"), let rawL = Double(parts[2].dropLast()), rawL >= 0 && rawL <= 100 else {
            return nil
        }
        let a: Double
        if parts.count == 4 {
            guard let parsedA = parseAlpha(parts[3]) else { return nil }
            a = parsedA
        } else {
            a = 1.0
        }

        let h = ((rawH.truncatingRemainder(dividingBy: 360)) + 360).truncatingRemainder(dividingBy: 360)
        let s = rawS / 100.0
        let l = rawL / 100.0
        let c = (1.0 - abs(2.0 * l - 1.0)) * s
        let x = c * (1.0 - abs((h / 60.0).truncatingRemainder(dividingBy: 2.0) - 1.0))
        let m = l - c / 2.0
        let (r1, g1, b1): (Double, Double, Double)
        switch h {
        case 0..<60: (r1, g1, b1) = (c, x, 0)
        case 60..<120: (r1, g1, b1) = (x, c, 0)
        case 120..<180: (r1, g1, b1) = (0, c, x)
        case 180..<240: (r1, g1, b1) = (0, x, c)
        case 240..<300: (r1, g1, b1) = (x, 0, c)
        default: (r1, g1, b1) = (c, 0, x)
        }
        return make(
            r: Int(((r1 + m) * 255.0).rounded()),
            g: Int(((g1 + m) * 255.0).rounded()),
            b: Int(((b1 + m) * 255.0).rounded()),
            a: a
        )
    }

    private static func parseAlpha(_ token: String) -> Double? {
        if token.hasSuffix("%"), let pct = Double(token.dropLast()), pct >= 0 && pct <= 100 {
            return pct / 100.0
        }
        guard let v = Double(token), v >= 0 && v <= 1 else { return nil }
        return v
    }

    private static func tokenizeFunctionalArgs(_ inner: String) -> [String] {
        let normalized = inner
            .replacingOccurrences(of: ",", with: " ")
            .replacingOccurrences(of: "/", with: " ")
        return normalized.split(whereSeparator: \.isWhitespace).map(String.init)
    }
}

public enum UniSyncSanitizer {
    /// Produces a safe non-dotfile filename for a materialized image attachment.
    public static func imageFilename(fileName: String?, mimeType: String?) -> String {
        let rawSegment = (fileName ?? "")
            .replacingOccurrences(of: "\\", with: "/")
            .split(separator: "/")
            .last
            .map(String.init) ?? ""
        let cleaned = rawSegment
            .replacingOccurrences(of: "\0", with: "")
            .trimmingCharacters(in: .whitespacesAndNewlines)

        // Strip leading dots before removing extension so dotfiles (`.hidden.png`, `..`, `.`)
        // cannot hide files or traverse parent directories.
        let withoutLeadingDots = String(cleaned.drop(while: { $0 == "." }))
        let stem = (withoutLeadingDots as NSString).deletingPathExtension
            .trimmingCharacters(in: .whitespacesAndNewlines)
        let strippedStem = String(stem.drop(while: { $0 == "." }))
        let safeBase = strippedStem.isEmpty ? "Image" : strippedStem

        #if canImport(UniformTypeIdentifiers)
        let ext = mimeType.flatMap { UTType(mimeType: $0)?.preferredFilenameExtension } ?? "png"
        #else
        let ext = "png"
        #endif
        return "\(safeBase).\(ext)"
    }
}
