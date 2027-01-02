import Foundation
import SwiftUI

// MARK: - Team Dispatch Enums & Models (PRO-81 Wire Contract #6 / #9)

enum TeamDispatchWorkspaceTab: String, CaseIterable, Identifiable, Sendable {
    case teamSend = "team_send"
    case splitRoute = "split_route"
    case receipts = "receipts"

    var id: String { rawValue }

    var title: String {
        switch self {
        case .teamSend: "Same for everyone"
        case .splitRoute: "Different for each person"
        case .receipts: "Receipts"
        }
    }

    var symbol: String {
        switch self {
        case .teamSend: "paperplane.fill"
        case .splitRoute: "arrow.triangle.branch"
        case .receipts: "checkmark.seal.fill"
        }
    }
}

enum TeamSendRoutingScope: String, CaseIterable, Identifiable, Sendable {
    case wholeTeam = "whole_team"
    case individual = "individual"

    var id: String { rawValue }

    var title: String {
        switch self {
        case .wholeTeam: "Whole Team"
        case .individual: "Individual"
        }
    }
}

enum TeamDispatchShieldPolicy: String, CaseIterable, Identifiable, Sendable {
    case allowOverride = "allow_override"
    case strict = "strict"
    case excludeBlocked = "exclude_blocked"

    var id: String { rawValue }

    var title: String {
        switch self {
        case .allowOverride: "Ask me"
        case .strict: "Never send"
        case .excludeBlocked: "Leave out"
        }
    }

    var subtitle: String {
        switch self {
        case .allowOverride:
            "Holds back sensitive and personal clips. You can still send one; the send then expires after 15 minutes."
        case .strict:
            "Sensitive and personal clips can’t be sent."
        case .excludeBlocked:
            "Sends the other clips without the sensitive and personal ones."
        }
    }
}

enum TeamDispatchTargetSpace: String, CaseIterable, Identifiable, Sendable {
    case work = "work"
    case personal = "personal"

    var id: String { rawValue }

    var title: String {
        switch self {
        case .work: "Work"
        case .personal: "Personal"
        }
    }
}

enum TeamDispatchTTLOption: Int, CaseIterable, Identifiable, Sendable {
    case ephemeral15m = 900
    case session4h = 14_400
    case today = 57_600
    case persistent = 0

    var id: Int { rawValue }

    var label: String {
        switch self {
        case .ephemeral15m: "15 minutes"
        case .session4h: "4 hours"
        case .today: "Today"
        case .persistent: "Until deleted"
        }
    }

    static func label(forSeconds secs: Int) -> String {
        if let option = TeamDispatchTTLOption(rawValue: secs) {
            return option.label
        }
        if secs <= 0 { return "Until deleted" }
        if secs < 3600 { return "\(max(1, secs / 60))m" }
        return "\(secs / 3600)h"
    }
}

enum TeamDispatchPoolFilter: String, CaseIterable, Identifiable, Sendable {
    case unassigned
    case all
    case image
    case file
    case code
    case link
    case text

    var id: String { rawValue }

    var title: String {
        switch self {
        case .unassigned: "Unassigned"
        case .all: "All"
        case .image: "Images"
        case .file: "Files"
        case .code: "Code"
        case .link: "Links"
        case .text: "Text"
        }
    }
}

enum TeamDispatchHistoryDirection: String, CaseIterable, Identifiable, Sendable {
    case outgoing
    case incoming
    case all

    var id: String { rawValue }

    var title: String {
        switch self {
        case .outgoing: "Outgoing"
        case .incoming: "Incoming"
        case .all: "All"
        }
    }
}

enum TeamDispatchWireState: String, CaseIterable, Hashable, Sendable {
    case queuedOffline = "QueuedOffline"
    case offering = "Offering"
    case awaitingConsent = "AwaitingConsent"
    case streaming = "Streaming"
    case acceptedVerified = "AcceptedVerified"
    case declined = "Declined"
    case failed = "Failed"
    case cancelled = "Cancelled"

    var isTerminal: Bool {
        switch self {
        case .acceptedVerified, .declined, .failed, .cancelled: true
        case .queuedOffline, .offering, .awaitingConsent, .streaming: false
        }
    }

    var isCancellable: Bool { !isTerminal }

    var isRetryable: Bool {
        switch self {
        case .declined, .failed, .cancelled: true
        default: false
        }
    }

    var label: String {
        switch self {
        case .queuedOffline: "Queued · Offline"
        case .offering: "Offering"
        case .awaitingConsent: "Waiting for them to accept"
        case .streaming: "Streaming"
        case .acceptedVerified: "Delivered"
        case .declined: "Declined"
        case .failed: "Failed"
        case .cancelled: "Cancelled"
        }
    }

    var symbol: String {
        switch self {
        case .queuedOffline: "clock.fill"
        case .offering: "paperplane.circle.fill"
        case .awaitingConsent: "hand.raised.circle.fill"
        case .streaming: "arrow.up.circle.fill"
        case .acceptedVerified: "checkmark.seal.fill"
        case .declined: "nosign"
        case .failed: "exclamationmark.triangle.fill"
        case .cancelled: "xmark.circle.fill"
        }
    }

    /// Green only for a delivery the recipient accepted.
    var dotToken: String {
        switch self {
        case .acceptedVerified: "status.success.solid"
        case .failed, .declined: "status.danger.solid"
        case .offering, .awaitingConsent, .streaming: "signal.amber"
        case .queuedOffline, .cancelled: "text.disabled"
        }
    }
}

enum TeamDispatchBlobAvailability: String, Hashable, Sendable {
    case localCached = "local_cached"
    case remoteOnline = "remote_online"
    case remoteOffline = "remote_offline"
}

enum TeamDispatchOCRStatus: String, Hashable, Sendable {
    case notApplicable = "not_applicable"
    case pending = "pending"
    case completed = "completed"
}

struct TeamDispatchDevice: Identifiable, Hashable, Sendable {
    let id: String
    let name: String
    let online: Bool
    let platform: String?
    let latencyMs: Double?

    var platformSymbol: String {
        let lower = (platform ?? "").lowercased()
        if lower.contains("mac") || lower.contains("darwin") { return "laptopcomputer" }
        if lower.contains("ipad") { return "ipad" }
        if lower.contains("ios") || lower.contains("iphone") { return "iphone" }
        if lower.contains("android") || lower.contains("pixel") || lower.contains("galaxy") { return "iphone.gen3" }
        if lower.contains("win") || lower.contains("pc") { return "desktopcomputer" }
        if lower.contains("linux") { return "display" }
        return "desktopcomputer.and.iphone"
    }
}

struct TeamDispatchMember: Identifiable, Hashable, Sendable {
    let id: String
    let name: String
    let initials: String
    let role: String?
    let fingerprintShort: String?
    let colorSlot: Int
    let isSelf: Bool
    let devices: [TeamDispatchDevice]

    var onlineDeviceCount: Int {
        devices.filter(\.online).count
    }

    var firstName: String {
        name.split(separator: " ").first.map(String.init) ?? name
    }
}

struct TeamDispatchCircle: Identifiable, Hashable, Sendable {
    let id: String
    let name: String
    let monogram: String
    let members: [TeamDispatchMember]

    func recipients(excludingLocalUserID localUserID: String?) -> [TeamDispatchMember] {
        let normalizedSelf = localUserID?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard let normalizedSelf, !normalizedSelf.isEmpty,
              members.contains(where: { $0.id.lowercased() == normalizedSelf }) else { return [] }
        return members.filter { !$0.isSelf && $0.id.lowercased() != normalizedSelf }
    }

    func onlineMemberCount(excludingLocalUserID localUserID: String?) -> Int {
        recipients(excludingLocalUserID: localUserID).filter { $0.onlineDeviceCount > 0 }.count
    }

    func onlineDeviceCount(excludingLocalUserID localUserID: String?) -> Int {
        recipients(excludingLocalUserID: localUserID).reduce(0) { $0 + $1.onlineDeviceCount }
    }
}

struct TeamDispatchClip: Identifiable, Hashable, Sendable {
    let id: String
    let reviewVersion: String?
    let primaryType: String
    let previewText: String
    let fileName: String?
    let urlTitle: String?
    let isCodeSnippet: Bool
    let codeLanguage: String?
    let colorHex: String?
    let isOtp: Bool
    let otpService: String?
    let originDeviceID: String
    let originDeviceName: String
    let totalSizeBytes: Int64
    let createdMs: Int64
    let updatedMs: Int64
    let spaceID: String
    let blobCached: Bool
    let availability: TeamDispatchBlobAvailability
    let ocrStatus: TeamDispatchOCRStatus
    let isPinned: Bool
    let sourceAppName: String?
    var readyForDispatch: Bool { blobCached && availability == .localCached }

    var normalizedType: String {
        primaryType.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
    }

    var isImage: Bool { normalizedType == "image" }
    var isFile: Bool { normalizedType == "file" }
    var isURL: Bool { normalizedType == "url" }
    var isColor: Bool { normalizedType == "color" }
    var isCode: Bool { isCodeSnippet || normalizedType == "code" }
    var isPersonalSpace: Bool { spaceID.lowercased() == "personal" }

    var displayTitle: String {
        if isOtp {
            let service = otpService?.trimmingCharacters(in: .whitespacesAndNewlines)
            if let service, !service.isEmpty {
                return "\(service) · Verification code"
            }
            return "Verification code"
        }
        if let fileName, !fileName.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            return fileName
        }
        if let urlTitle, !urlTitle.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            return urlTitle
        }
        if isColor, let colorHex, !colorHex.isEmpty {
            return colorHex.uppercased()
        }
        let condensed = previewText
            .components(separatedBy: .whitespacesAndNewlines)
            .filter { !$0.isEmpty }
            .joined(separator: " ")
        if !condensed.isEmpty {
            return String(condensed.prefix(96))
        }
        return primaryType.isEmpty ? "Clip" : primaryType
    }

    var contentTypeSymbol: String {
        if isOtp { return "key.fill" }
        if isImage { return "photo" }
        if isFile { return "doc.fill" }
        if isColor { return "paintpalette" }
        if isCode { return "chevron.left.forwardslash.chevron.right" }
        if isURL { return "globe" }
        if normalizedType == "html" || normalizedType == "rtf" { return "textformat" }
        return "text.alignleft"
    }

    var contentTypeColorToken: String {
        if isOtp { return "contentType.otp" }
        if isImage { return "contentType.image" }
        if isFile { return "contentType.file" }
        if isColor { return "contentType.color" }
        if isCode { return "contentType.code" }
        if isURL { return "contentType.url" }
        if normalizedType == "html" || normalizedType == "rtf" { return "contentType.html" }
        return "contentType.text"
    }

    func matches(search rawQuery: String) -> Bool {
        let query = rawQuery.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !query.isEmpty else { return true }
        let fields: [String?] = [
            fileName,
            urlTitle,
            previewText,
            originDeviceName,
            codeLanguage,
            otpService,
            sourceAppName,
            colorHex
        ]
        return fields.compactMap { $0?.lowercased() }.contains { $0.contains(query) }
    }

    func matches(kindFilter: TeamDispatchPoolFilter) -> Bool {
        switch kindFilter {
        case .unassigned, .all: true
        case .image: isImage
        case .file: isFile
        case .code: isCode
        case .link: isURL
        case .text: !isImage && !isFile && !isCode && !isURL
        }
    }
}

struct TeamDispatchShieldFinding: Identifiable, Hashable, Sendable {
    let id: String
    let itemID: String
    let ruleID: String
    let layer: Int
    let severity: String
    let label: String
    let reason: String
    let maskedPreview: String
    let overridable: Bool

    var isBlock: Bool { severity.lowercased() == "block" }
    var isPersonalSpaceGuard: Bool { ruleID == "PersonalSpaceGuard" }
    var isPendingOcrAdvisory: Bool { ruleID == "PendingOcrAdvisory" }
}

struct TeamDispatchShieldVerdict: Identifiable, Hashable, Sendable {
    let itemID: String
    let excludedByDefault: Bool
    let pendingOcrAdvisory: Bool
    let recommendedTTLSecs: Int?
    let findings: [TeamDispatchShieldFinding]

    var id: String { itemID }

    var hasBlockingFinding: Bool {
        excludedByDefault || findings.contains(where: \.isBlock)
    }

    var primaryFinding: TeamDispatchShieldFinding? {
        findings.first(where: \.isBlock) ?? findings.first
    }
}

struct TeamDispatchDeviceReceipt: Identifiable, Hashable, Sendable {
    let dispatchID: String
    let recipientUserID: String
    let recipientUserName: String
    let recipientInitials: String
    let recipientDeviceID: String
    let recipientDeviceName: String
    let recipientPlatform: String
    let itemCount: Int
    let acceptedItemCount: Int
    let totalBytes: Int64
    let transferredBytes: Int64
    let state: TeamDispatchWireState
    let cancellable: Bool
    let retryable: Bool
    let blake3Receipt: String?
    let error: String?
    let updatedAtMs: Int64

    var id: String { dispatchID }

    var streamingPercent: Int {
        guard totalBytes > 0 else { return state == .acceptedVerified ? 100 : 0 }
        let clamped = min(totalBytes, max(0, transferredBytes))
        return Int((Double(clamped) / Double(totalBytes) * 100.0).rounded())
    }

    var platformSymbol: String {
        let lower = recipientPlatform.lowercased()
        if lower.contains("mac") || lower.contains("darwin") { return "laptopcomputer" }
        if lower.contains("ipad") { return "ipad" }
        if lower.contains("ios") || lower.contains("iphone") { return "iphone" }
        if lower.contains("android") { return "iphone.gen3" }
        if lower.contains("win") { return "desktopcomputer" }
        if lower.contains("linux") { return "display" }
        return "desktopcomputer.and.iphone"
    }
}

struct TeamDispatchBatchReceipt: Identifiable, Hashable, Sendable {
    let batchID: String
    let teamCircleID: String
    let teamCircleName: String
    let createdAtMs: Int64
    let ttlSecs: Int
    let activeDevices: Int
    let totalDevices: Int
    let progressPercent: Int
    let excludedItemIDs: [String]
    let deviceReceipts: [TeamDispatchDeviceReceipt]
    let retriedFromDispatchID: String?

    var id: String { batchID }

    var outcomeText: String {
        let delivered = deviceReceipts.count { $0.state == .acceptedVerified }
        let waiting = deviceReceipts.count { !$0.state.isTerminal }
        return TeamSendOutcome.text(
            delivered: delivered, waiting: waiting, failed: deviceReceipts.count - delivered - waiting,
            leftOut: excludedItemIDs.count
        )
    }
}

struct TeamDispatchHistoryItem: Identifiable, Hashable, Sendable {
    let itemIndex: Int
    let teamItemID: String
    let sourcePasteID: String?
    let primaryType: String
    let titlePreview: String
    let totalSizeBytes: Int64
    let senderOverriddenSecret: Bool
    let decision: String

    var id: String { "\(teamItemID)-\(itemIndex)" }
}

struct TeamDispatchHistoryEntry: Identifiable, Hashable, Sendable {
    let dispatchID: String
    let batchID: String?
    let teamCircleID: String
    let teamCircleName: String
    let direction: String
    let senderUserID: String
    let senderUserName: String
    let senderDeviceID: String
    let senderDeviceName: String
    let recipientUserID: String
    let recipientUserName: String
    let recipientInitials: String
    let recipientDeviceID: String
    let recipientDeviceName: String
    let state: TeamDispatchWireState
    let cancellable: Bool
    let retryable: Bool
    let note: String?
    let itemCount: Int
    let acceptedItemCount: Int
    let totalBytes: Int64
    let transferredBytes: Int64
    let blake3Receipt: String?
    let error: String?
    let expiresAtMs: Int64?
    let createdAtMs: Int64
    let updatedAtMs: Int64
    let items: [TeamDispatchHistoryItem]

    var id: String { dispatchID }
    var isOutgoing: Bool { direction.lowercased() == "outgoing" }
}

struct TeamDispatchSplitRouteEntry: Equatable, Sendable {
    let recipientUserID: String
    let recipientDeviceIDs: [String]
    let itemIDs: [String]
    let note: String?
    let overriddenSecretItemIDs: [String]
}

struct TeamDispatchCancelResult: Equatable, Sendable {
    let dispatchID: String
    let cancelled: Bool
    let state: TeamDispatchWireState
    let error: String?
    let updatedAtMs: Int64
}

struct TeamDispatchClipsResponse: Equatable, Sendable {
    let spacesEnabled: Bool
    let localUserID: String?
    let localDeviceID: String?
    let missingIDs: [String]
    let clips: [TeamDispatchClip]
}

struct TeamDispatchScreenResponse: Equatable, Sendable {
    let spacesEnabled: Bool
    let cleanCount: Int
    let excludedCount: Int
    let pendingOCRCount: Int
    let recommendedOverrideTTLSecs: Int
    let verdicts: [TeamDispatchShieldVerdict]
}

enum TeamDispatchWireError: LocalizedError, Equatable, Sendable {
    case invalidResponse(String)
    case validation(String)

    var errorDescription: String? {
        switch self {
        // The detail names internal fields, so it stays out of the message.
        case .invalidResponse: "UniSync couldn’t read the reply. Pull down to refresh, then try again."
        case .validation(let detail): detail
        }
    }
}

// MARK: - Pure Wire Codec & Request Builders

enum TeamDispatchWireCodec {
    static let assignmentSlots: [Int] = [0, 1, 2, 4, 5, 6]
    static let maxItemsPerSplitRoute = 256
    static let overrideMaxTTLSecs = 900

    static func normalizeClipID(_ raw: String) -> String {
        raw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
    }

    static func normalizeClipIDs(_ ids: [String]) -> [String] {
        var seen = Set<String>()
        var result: [String] = []
        for raw in ids {
            let normalized = normalizeClipID(raw)
            guard !normalized.isEmpty, !seen.contains(normalized) else { continue }
            seen.insert(normalized)
            result.append(normalized)
        }
        return result
    }

    static func effectiveTTLSecs(requested: Int, overriddenCount: Int) -> Int {
        guard overriddenCount > 0 else { return requested }
        if requested <= 0 { return overrideMaxTTLSecs }
        return min(requested, overrideMaxTTLSecs)
    }

    static func computeInitials(from name: String) -> String {
        let parts = name
            .trimmingCharacters(in: .whitespacesAndNewlines)
            .split(whereSeparator: \.isWhitespace)
        if parts.count >= 2, let a = parts[0].first, let b = parts[1].first {
            return "\(a)\(b)".uppercased()
        }
        let letters = name.filter { $0.isLetter || $0.isNumber }
        if letters.count >= 2 {
            return String(letters.prefix(2)).uppercased()
        }
        if let first = letters.first {
            return String(first).uppercased()
        }
        return "TM"
    }

    static func deterministicSlot(for id: String, fallbackIndex: Int) -> Int {
        var hash: UInt32 = 2_166_136_261
        for byte in id.utf8 {
            hash ^= UInt32(byte)
            hash = hash &* 16_777_619
        }
        let idx = id.isEmpty ? fallbackIndex : Int(hash % UInt32(assignmentSlots.count))
        return assignmentSlots[((idx % assignmentSlots.count) + assignmentSlots.count) % assignmentSlots.count]
    }

    static func slotTokenName(_ slot: Int) -> String {
        let clamped = ((slot % 8) + 8) % 8
        return "deviceTint.slot\(clamped)"
    }

    static func formatBytes(_ bytes: Int64) -> String {
        ByteCountFormatter.string(fromByteCount: max(0, bytes), countStyle: .file)
    }

    static func formatTimestampMs(_ ms: Int64) -> String {
        guard ms > 0 else { return "—" }
        let date = Date(timeIntervalSince1970: Double(ms) / 1000.0)
        return date.formatted(date: .abbreviated, time: .shortened)
    }

    // MARK: Request Builders

    static func clipsArgs(
        ids: [String]? = nil,
        query: String? = nil,
        kind: String? = nil,
        limit: Int = 100
    ) -> [String: Any] {
        var args: [String: Any] = [:]
        if let ids {
            args["ids"] = normalizeClipIDs(ids)
        } else {
            args["limit"] = min(200, max(1, limit))
        }
        if let query = query?.trimmingCharacters(in: .whitespacesAndNewlines), !query.isEmpty {
            args["query"] = query
        }
        if let kind, !kind.isEmpty, kind != "all" {
            args["kind"] = kind
        }
        return args
    }

    static func screenArgs(itemIDs: [String], targetSpace: TeamDispatchTargetSpace) -> [String: Any] {
        [
            "item_ids": normalizeClipIDs(itemIDs),
            "target_space": targetSpace.rawValue
        ]
    }

    static func sendArgs(
        teamCircleID: String,
        itemIDs: [String],
        reviewVersions: [String: String],
        recipientUserIDs: [String]? = nil,
        recipientDeviceIDs: [String]? = nil,
        onlineOnly: Bool = false,
        ttlSecs: Int,
        note: String? = nil,
        shieldPolicy: TeamDispatchShieldPolicy,
        targetSpace: TeamDispatchTargetSpace,
        overriddenSecretItemIDs: [String] = []
    ) -> [String: Any] {
        let normalizedItems = normalizeClipIDs(itemIDs)
        let allowedOverrides = shieldPolicy == .strict
            ? []
            : normalizeClipIDs(overriddenSecretItemIDs).filter { normalizedItems.contains($0) }
        let effectiveTTL = effectiveTTLSecs(requested: ttlSecs, overriddenCount: allowedOverrides.count)

        var args: [String: Any] = [
            "team_circle_id": teamCircleID.trimmingCharacters(in: .whitespacesAndNewlines),
            "item_ids": normalizedItems,
            "review_versions": reviewVersions,
            "online_only": onlineOnly,
            "ttl_secs": effectiveTTL,
            "shield_policy": shieldPolicy.rawValue,
            "target_space": targetSpace.rawValue
        ]
        if let recipientUserIDs {
            args["recipient_user_ids"] = recipientUserIDs
        }
        if let recipientDeviceIDs {
            args["recipient_device_ids"] = recipientDeviceIDs
        }
        if let trimmed = note?.trimmingCharacters(in: .whitespacesAndNewlines), !trimmed.isEmpty {
            args["note"] = trimmed
        }
        if !allowedOverrides.isEmpty {
            args["overridden_secret_item_ids"] = allowedOverrides
        }
        return args
    }

    static func splitRouteArgs(
        teamCircleID: String,
        reviewVersions: [String: String],
        ttlSecs: Int,
        shieldPolicy: TeamDispatchShieldPolicy,
        targetSpace: TeamDispatchTargetSpace,
        routes: [TeamDispatchSplitRouteEntry]
    ) -> [String: Any] {
        var allOverrides = Set<String>()
        let routeDicts: [[String: Any]] = routes.map { route in
            let overrides = shieldPolicy == .strict ? [] : normalizeClipIDs(route.overriddenSecretItemIDs)
            for id in overrides { allOverrides.insert(id) }
            var dict: [String: Any] = [
                "recipient_user_id": route.recipientUserID,
                "recipient_device_ids": route.recipientDeviceIDs,
                "item_ids": normalizeClipIDs(route.itemIDs)
            ]
            if let trimmed = route.note?.trimmingCharacters(in: .whitespacesAndNewlines), !trimmed.isEmpty {
                dict["note"] = trimmed
            }
            if !overrides.isEmpty {
                dict["overridden_secret_item_ids"] = overrides
            }
            return dict
        }

        let effectiveTTL = effectiveTTLSecs(requested: ttlSecs, overriddenCount: allOverrides.count)
        var args: [String: Any] = [
            "team_circle_id": teamCircleID.trimmingCharacters(in: .whitespacesAndNewlines),
            "ttl_secs": effectiveTTL,
            "shield_policy": shieldPolicy.rawValue,
            "target_space": targetSpace.rawValue,
            "routes": routeDicts,
            "review_versions": reviewVersions
        ]
        if !allOverrides.isEmpty {
            args["overridden_secret_item_ids"] = Array(allOverrides).sorted()
        }
        return args
    }

    static func receiptsArgs(teamCircleID: String? = nil, batchID: String? = nil, limit: Int = 20) -> [String: Any] {
        var args: [String: Any] = ["limit": min(100, max(1, limit))]
        if let teamCircleID, !teamCircleID.isEmpty {
            args["team_circle_id"] = teamCircleID
        }
        if let batchID, !batchID.isEmpty {
            args["batch_id"] = batchID
        }
        return args
    }

    static func historyArgs(
        teamCircleID: String? = nil,
        direction: TeamDispatchHistoryDirection = .outgoing,
        limit: Int = 50,
        includeItems: Bool = true
    ) -> [String: Any] {
        var args: [String: Any] = [
            "direction": direction.rawValue,
            "limit": min(200, max(1, limit)),
            "include_items": includeItems
        ]
        if let teamCircleID, !teamCircleID.isEmpty {
            args["team_circle_id"] = teamCircleID
        }
        return args
    }

    static func cancelArgs(dispatchID: String) -> [String: Any] {
        ["dispatch_id": dispatchID]
    }

    static func retryArgs(dispatchID: String, ttlSecs: Int? = nil) -> [String: Any] {
        var args: [String: Any] = ["dispatch_id": dispatchID]
        if let ttlSecs {
            args["ttl_secs"] = ttlSecs
        }
        return args
    }

    // MARK: Response Decoders

    static func decodeTeamsList(_ payload: [String: Any]) throws -> [TeamDispatchCircle] {
        guard let rawTeams = payload["teams"] as? [[String: Any]] else {
            if let anyArray = payload["teams"] as? [Any], anyArray.isEmpty {
                return []
            }
            throw TeamDispatchWireError.invalidResponse("teams.list response missing 'teams' array")
        }

        return rawTeams.enumerated().compactMap { _, teamDict in
            guard let id = nonEmptyString(teamDict["id"]),
                  let name = nonEmptyString(teamDict["name"]) else {
                return nil
            }
            let monogram = nonEmptyString(teamDict["monogram"]) ?? computeInitials(from: name)
            let rawMembers = teamDict["members"] as? [[String: Any]] ?? []
            let members: [TeamDispatchMember] = rawMembers.enumerated().compactMap { memberIdx, mDict in
                guard let mID = nonEmptyString(mDict["id"]),
                      let mName = nonEmptyString(mDict["name"]) else {
                    return nil
                }
                let rawDevices = mDict["devices"] as? [[String: Any]] ?? []
                let devices: [TeamDispatchDevice] = rawDevices.compactMap { dDict in
                    guard let dID = nonEmptyString(dDict["id"]),
                          let dName = nonEmptyString(dDict["name"]) else {
                        return nil
                    }
                    return TeamDispatchDevice(
                        id: dID,
                        name: dName,
                        online: boolValue(dDict["online"]) ?? false,
                        platform: nonEmptyString(dDict["platform"]),
                        latencyMs: doubleValue(dDict["latency_ms"])
                    )
                }
                let slot = intValue(mDict["color_slot"]) ?? deterministicSlot(for: mID, fallbackIndex: memberIdx)
                return TeamDispatchMember(
                    id: mID,
                    name: mName,
                    initials: nonEmptyString(mDict["initials"]) ?? computeInitials(from: mName),
                    role: nonEmptyString(mDict["role"]),
                    fingerprintShort: nonEmptyString(mDict["fingerprint_short"]),
                    colorSlot: slot,
                    isSelf: boolValue(mDict["is_self"]) ?? false,
                    devices: devices
                )
            }
            return TeamDispatchCircle(id: id, name: name, monogram: monogram, members: members)
        }
    }

    static func decodeClipsResponse(_ payload: [String: Any]) throws -> TeamDispatchClipsResponse {
        guard let rawClips = payload["clips"] as? [[String: Any]] ?? ((payload["clips"] as? [Any])?.isEmpty == true ? [] : nil) else {
            throw TeamDispatchWireError.invalidResponse("dispatch.clips response missing 'clips' array")
        }
        let spacesEnabled = boolValue(payload["spaces_enabled"]) ?? false
        let localUserID = nonEmptyString(payload["local_user_id"])
        let localDeviceID = nonEmptyString(payload["local_device_id"])
        let missingIDs = (payload["missing_ids"] as? [String] ?? []).map(normalizeClipID)

        let clips: [TeamDispatchClip] = rawClips.compactMap { dict in
            guard let rawID = nonEmptyString(dict["id"]) else { return nil }
            let availabilityRaw = nonEmptyString(dict["availability"])?.lowercased() ?? "remote_offline"
            let ocrRaw = nonEmptyString(dict["ocr_status"])?.lowercased() ?? "not_applicable"
            return TeamDispatchClip(
                id: normalizeClipID(rawID),
                reviewVersion: nonEmptyString(dict["review_version"]),
                primaryType: nonEmptyString(dict["primary_type"]) ?? "Text",
                previewText: stringValue(dict["preview_text"]) ?? "",
                fileName: nonEmptyString(dict["file_name"]),
                urlTitle: nonEmptyString(dict["url_title"]),
                isCodeSnippet: boolValue(dict["is_code_snippet"]) ?? false,
                codeLanguage: nonEmptyString(dict["code_language"]),
                colorHex: nonEmptyString(dict["color_hex"]),
                isOtp: boolValue(dict["is_otp"]) ?? false,
                otpService: nonEmptyString(dict["otp_service"]),
                originDeviceID: stringValue(dict["origin_device_id"]) ?? "",
                originDeviceName: nonEmptyString(dict["origin_device_name"]) ?? "This device",
                totalSizeBytes: int64Value(dict["total_size_bytes"]) ?? 0,
                createdMs: int64Value(dict["created_ms"]) ?? 0,
                updatedMs: int64Value(dict["updated_ms"]) ?? 0,
                spaceID: nonEmptyString(dict["space_id"]) ?? "personal",
                blobCached: boolValue(dict["blob_cached"]) ?? false,
                availability: TeamDispatchBlobAvailability(rawValue: availabilityRaw) ?? .remoteOffline,
                ocrStatus: TeamDispatchOCRStatus(rawValue: ocrRaw) ?? .notApplicable,
                isPinned: boolValue(dict["is_pinned"]) ?? false,
                sourceAppName: nonEmptyString(dict["source_app_name"])
            )
        }

        return TeamDispatchClipsResponse(
            spacesEnabled: spacesEnabled,
            localUserID: localUserID,
            localDeviceID: localDeviceID,
            missingIDs: missingIDs,
            clips: clips
        )
    }

    static func decodeScreenResponse(_ payload: [String: Any]) throws -> TeamDispatchScreenResponse {
        guard let rawVerdicts = payload["verdicts"] as? [[String: Any]] ?? ((payload["verdicts"] as? [Any])?.isEmpty == true ? [] : nil) else {
            throw TeamDispatchWireError.invalidResponse("dispatch.screen response missing 'verdicts' array")
        }

        let verdicts: [TeamDispatchShieldVerdict] = rawVerdicts.compactMap { vDict in
            guard let rawItemID = nonEmptyString(vDict["item_id"]) else { return nil }
            let itemID = normalizeClipID(rawItemID)
            let rawFindings = vDict["findings"] as? [[String: Any]] ?? []
            let findings: [TeamDispatchShieldFinding] = rawFindings.enumerated().map { idx, fDict in
                let ruleID = nonEmptyString(fDict["rule_id"]) ?? "SecretCredential"
                return TeamDispatchShieldFinding(
                    id: "\(itemID):\(ruleID):\(idx)",
                    itemID: itemID,
                    ruleID: ruleID,
                    layer: intValue(fDict["layer"]) ?? 1,
                    severity: nonEmptyString(fDict["severity"]) ?? "block",
                    label: nonEmptyString(fDict["label"]) ?? "Shielded",
                    reason: nonEmptyString(fDict["reason"]) ?? "Sensitive content detected",
                    maskedPreview: nonEmptyString(fDict["masked_preview"]) ?? "••••••",
                    overridable: boolValue(fDict["overridable"]) ?? true
                )
            }
            return TeamDispatchShieldVerdict(
                itemID: itemID,
                excludedByDefault: boolValue(vDict["excluded_by_default"]) ?? false,
                pendingOcrAdvisory: boolValue(vDict["pending_ocr_advisory"]) ?? false,
                recommendedTTLSecs: intValue(vDict["recommended_ttl_secs"]),
                findings: findings
            )
        }

        return TeamDispatchScreenResponse(
            spacesEnabled: boolValue(payload["spaces_enabled"]) ?? false,
            cleanCount: intValue(payload["clean_count"]) ?? 0,
            excludedCount: intValue(payload["excluded_count"]) ?? 0,
            pendingOCRCount: intValue(payload["pending_ocr_count"]) ?? 0,
            recommendedOverrideTTLSecs: intValue(payload["recommended_override_ttl_secs"]) ?? overrideMaxTTLSecs,
            verdicts: verdicts
        )
    }

    static func decodeBatchReceipt(_ payload: [String: Any]) throws -> TeamDispatchBatchReceipt {
        guard let batchID = nonEmptyString(payload["batch_id"]),
              let teamCircleID = nonEmptyString(payload["team_circle_id"]) else {
            throw TeamDispatchWireError.invalidResponse("Batch receipt missing 'batch_id' or 'team_circle_id'")
        }
        let rawReceipts = payload["device_receipts"] as? [[String: Any]] ?? []
        let deviceReceipts: [TeamDispatchDeviceReceipt] = try rawReceipts.map { rDict in
            guard let dispatchID = nonEmptyString(rDict["dispatch_id"]),
                  let stateRaw = nonEmptyString(rDict["state"]),
                  let state = TeamDispatchWireState(rawValue: stateRaw) else {
                throw TeamDispatchWireError.invalidResponse("Device receipt missing valid 'dispatch_id' or 'state'")
            }
            let userName = nonEmptyString(rDict["recipient_user_name"]) ?? "Teammate"
            return TeamDispatchDeviceReceipt(
                dispatchID: dispatchID,
                recipientUserID: stringValue(rDict["recipient_user_id"]) ?? "",
                recipientUserName: userName,
                recipientInitials: nonEmptyString(rDict["recipient_initials"]) ?? computeInitials(from: userName),
                recipientDeviceID: stringValue(rDict["recipient_device_id"]) ?? "",
                recipientDeviceName: nonEmptyString(rDict["recipient_device_name"]) ?? "Device",
                recipientPlatform: nonEmptyString(rDict["recipient_platform"]) ?? "Unknown",
                itemCount: intValue(rDict["item_count"]) ?? 0,
                acceptedItemCount: intValue(rDict["accepted_item_count"]) ?? 0,
                totalBytes: int64Value(rDict["total_bytes"]) ?? 0,
                transferredBytes: int64Value(rDict["transferred_bytes"]) ?? 0,
                state: state,
                cancellable: boolValue(rDict["cancellable"]) ?? state.isCancellable,
                retryable: boolValue(rDict["retryable"]) ?? state.isRetryable,
                blake3Receipt: nonEmptyString(rDict["blake3_receipt"]),
                error: nonEmptyString(rDict["error"]),
                updatedAtMs: int64Value(rDict["updated_at_ms"]) ?? 0
            )
        }

        let excludedIDs = (payload["excluded_item_ids"] as? [String] ?? []).map(normalizeClipID)
        let activeCount = intValue(payload["active_devices"]) ?? deviceReceipts.filter { !$0.state.isTerminal }.count
        let totalCount = intValue(payload["total_devices"]) ?? deviceReceipts.count
        let progress = min(100, max(0, intValue(payload["progress_percent"]) ?? (totalCount == 0 ? 100 : 0)))

        return TeamDispatchBatchReceipt(
            batchID: batchID,
            teamCircleID: teamCircleID,
            teamCircleName: nonEmptyString(payload["team_circle_name"]) ?? "Team",
            createdAtMs: int64Value(payload["created_at_ms"]) ?? 0,
            ttlSecs: intValue(payload["ttl_secs"]) ?? 0,
            activeDevices: activeCount,
            totalDevices: totalCount,
            progressPercent: progress,
            excludedItemIDs: excludedIDs,
            deviceReceipts: deviceReceipts,
            retriedFromDispatchID: nonEmptyString(payload["retried_from_dispatch_id"])
        )
    }

    static func decodeReceiptsList(_ payload: [String: Any]) throws -> [TeamDispatchBatchReceipt] {
        guard let rawBatches = payload["batches"] as? [[String: Any]] ?? ((payload["batches"] as? [Any])?.isEmpty == true ? [] : nil) else {
            throw TeamDispatchWireError.invalidResponse("dispatch.receipts response missing 'batches' array")
        }
        return try rawBatches.map(decodeBatchReceipt)
    }

    static func decodeHistoryList(_ payload: [String: Any]) throws -> [TeamDispatchHistoryEntry] {
        guard let rawDispatches = payload["dispatches"] as? [[String: Any]] ?? ((payload["dispatches"] as? [Any])?.isEmpty == true ? [] : nil) else {
            throw TeamDispatchWireError.invalidResponse("dispatch.history response missing 'dispatches' array")
        }
        return try rawDispatches.map { dict in
            guard let dispatchID = nonEmptyString(dict["dispatch_id"]),
                  let stateRaw = nonEmptyString(dict["state"]),
                  let state = TeamDispatchWireState(rawValue: stateRaw) else {
                throw TeamDispatchWireError.invalidResponse("dispatch.history entry missing valid 'dispatch_id' or 'state'")
            }
            let recipientName = nonEmptyString(dict["recipient_user_name"]) ?? "Teammate"
            let rawItems = dict["items"] as? [[String: Any]] ?? []
            let items: [TeamDispatchHistoryItem] = rawItems.enumerated().map { idx, iDict in
                TeamDispatchHistoryItem(
                    itemIndex: intValue(iDict["item_index"]) ?? idx,
                    teamItemID: nonEmptyString(iDict["team_item_id"]) ?? "\(dispatchID)-\(idx)",
                    sourcePasteID: nonEmptyString(iDict["source_paste_id"]).map(normalizeClipID),
                    primaryType: nonEmptyString(iDict["primary_type"]) ?? "Text",
                    titlePreview: nonEmptyString(iDict["title_preview"]) ?? "Clip",
                    totalSizeBytes: int64Value(iDict["total_size_bytes"]) ?? 0,
                    senderOverriddenSecret: boolValue(iDict["sender_overridden_secret"]) ?? false,
                    decision: nonEmptyString(iDict["decision"]) ?? "pending"
                )
            }
            return TeamDispatchHistoryEntry(
                dispatchID: dispatchID,
                batchID: nonEmptyString(dict["batch_id"]),
                teamCircleID: stringValue(dict["team_circle_id"]) ?? "",
                teamCircleName: nonEmptyString(dict["team_circle_name"]) ?? "Team",
                direction: nonEmptyString(dict["direction"]) ?? "outgoing",
                senderUserID: stringValue(dict["sender_user_id"]) ?? "",
                senderUserName: nonEmptyString(dict["sender_user_name"]) ?? "Sender",
                senderDeviceID: stringValue(dict["sender_device_id"]) ?? "",
                senderDeviceName: nonEmptyString(dict["sender_device_name"]) ?? "Device",
                recipientUserID: stringValue(dict["recipient_user_id"]) ?? "",
                recipientUserName: recipientName,
                recipientInitials: nonEmptyString(dict["recipient_initials"]) ?? computeInitials(from: recipientName),
                recipientDeviceID: stringValue(dict["recipient_device_id"]) ?? "",
                recipientDeviceName: nonEmptyString(dict["recipient_device_name"]) ?? "Device",
                state: state,
                cancellable: boolValue(dict["cancellable"]) ?? state.isCancellable,
                retryable: boolValue(dict["retryable"]) ?? state.isRetryable,
                note: nonEmptyString(dict["note"]),
                itemCount: intValue(dict["item_count"]) ?? items.count,
                acceptedItemCount: intValue(dict["accepted_item_count"]) ?? 0,
                totalBytes: int64Value(dict["total_bytes"]) ?? 0,
                transferredBytes: int64Value(dict["transferred_bytes"]) ?? 0,
                blake3Receipt: nonEmptyString(dict["blake3_receipt"]),
                error: nonEmptyString(dict["error"]),
                expiresAtMs: int64Value(dict["expires_at_ms"]),
                createdAtMs: int64Value(dict["created_at_ms"]) ?? 0,
                updatedAtMs: int64Value(dict["updated_at_ms"]) ?? 0,
                items: items
            )
        }
    }

    static func decodeCancelResult(_ payload: [String: Any]) throws -> TeamDispatchCancelResult {
        guard let dispatchID = nonEmptyString(payload["dispatch_id"]),
              let stateRaw = nonEmptyString(payload["state"]),
              let state = TeamDispatchWireState(rawValue: stateRaw) else {
            throw TeamDispatchWireError.invalidResponse("dispatch.cancel response missing valid 'dispatch_id' or 'state'")
        }
        return TeamDispatchCancelResult(
            dispatchID: dispatchID,
            cancelled: boolValue(payload["cancelled"]) ?? (state == .cancelled),
            state: state,
            error: nonEmptyString(payload["error"]),
            updatedAtMs: int64Value(payload["updated_at_ms"]) ?? 0
        )
    }

    // MARK: Safe JSON Primitives

    private static func stringValue(_ raw: Any?) -> String? {
        raw as? String
    }

    private static func nonEmptyString(_ raw: Any?) -> String? {
        guard let s = raw as? String else { return nil }
        return s.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? nil : s
    }

    private static func boolValue(_ raw: Any?) -> Bool? {
        if let b = raw as? Bool { return b }
        if let n = raw as? NSNumber { return n.boolValue }
        return nil
    }

    private static func intValue(_ raw: Any?) -> Int? {
        if let i = raw as? Int { return i }
        if let i64 = raw as? Int64 { return Int(clamping: i64) }
        if let u64 = raw as? UInt64 { return Int(clamping: u64) }
        if let d = raw as? Double { return Int(d) }
        if let n = raw as? NSNumber { return n.intValue }
        return nil
    }

    private static func int64Value(_ raw: Any?) -> Int64? {
        if let i64 = raw as? Int64 { return i64 }
        if let i = raw as? Int { return Int64(i) }
        if let u64 = raw as? UInt64 { return Int64(clamping: u64) }
        if let d = raw as? Double { return Int64(d) }
        if let n = raw as? NSNumber { return n.int64Value }
        return nil
    }

    private static func doubleValue(_ raw: Any?) -> Double? {
        if let d = raw as? Double { return d }
        if let i = raw as? Int { return Double(i) }
        if let n = raw as? NSNumber { return n.doubleValue }
        return nil
    }
}

// MARK: - ViewModel

@MainActor
final class TeamDispatchViewModel: ObservableObject {
    typealias WorkspaceTransport = @MainActor (_ operation: String, _ args: [String: Any]) async throws -> [String: Any]

    private let transport: WorkspaceTransport
    private var initialIDs: [String]
    private var hasLoadedOnce = false
    /// Team was opened before the first load ended, so the team found then may be new. The person chooses it.
    private var leftBeforeLoading = false
    private var onScreen = true
    private var preselectOnRefresh = false
    private var refreshPending = false
    private var draftStart = TeamDraftStart.switched
    private var reviewedVersions: [String: String] = [:]
    private var approvedVerdicts: [String: TeamDispatchShieldVerdict] = [:]
    /// Which Spaces the app may show now (set by the view), and which ones `clips` was read under.
    var clipAccess: WorkspaceSummary.Access?
    private var loadedAccess: WorkspaceSummary.Access?
    private var confirmOverrideTask: Task<Void, Never>?
    private var screenTask: Task<Void, Never>?
    private var workspaceRevision = 0
    private var screeningRevision = 0
    private var receiptsRevision = 0
    private var historyRevision = 0

    // Workspace & Team Circle State
    @Published var activeTab: TeamDispatchWorkspaceTab = .teamSend
    @Published var teams: [TeamDispatchCircle] = []
    @Published var selectedTeamID: String?
    @Published var localUserID: String?
    @Published var localDeviceID: String?
    @Published var spacesEnabled = false
    @Published var missingInitialIDs: [String] = []

    // Clips Pool
    @Published private(set) var clips: [TeamDispatchClip] = []
    @Published var loadingWorkspace = false
    /// False from the start of a reload until it succeeds. The draft stays visible, but nothing can be sent.
    @Published private(set) var workspaceVerified = false
    @Published var errorMessage: String?
    @Published var statusNotice: String?
    @Published var circleSwitchNotice: String?

    // Shield Policy & Screening State
    @Published var shieldPolicy: TeamDispatchShieldPolicy = .allowOverride
    @Published var targetSpace: TeamDispatchTargetSpace = .work
    @Published var ttlOption: TeamDispatchTTLOption = .session4h
    @Published var verdictsByItemID: [String: TeamDispatchShieldVerdict] = [:]
    @Published var screenedItemIDs: Set<String> = []
    @Published var screeningShield = false
    @Published var shieldError: String?
    @Published var shieldExpanded = false
    @Published var confirmOverrideID: String?
    @Published var overriddenSecretIDs: Set<String> = []
    @Published var offlineDrawerExpanded = true

    // Team Send State
    @Published var sendSelectedClipIDs: [String] = []
    @Published var sendSearch = ""
    @Published var sendKindFilter: TeamDispatchPoolFilter = .all
    @Published var sendRoutingScope: TeamSendRoutingScope = .wholeTeam
    @Published var sendOnlineOnly = false
    @Published var sendSelectedDevicesByUser: [String: Set<String>] = [:]
    @Published var sendNote = ""

    // Split & Route State (Desktop CD-11 Parity)
    @Published var splitStagedClipIDs: [String] = []
    @Published var splitPoolFilter: TeamDispatchPoolFilter = .unassigned
    @Published var splitPoolSearch = ""
    @Published var splitCheckedIDs: [String] = []
    @Published var splitRoutes: [String: [String]] = [:] // clipID -> [userID]
    @Published var splitDeviceOnlyRoutes: [String: [String: String]] = [:] // clipID -> [userID: deviceID]
    @Published var splitSelectedDevicesByUser: [String: Set<String>] = [:]
    @Published var splitNotesByUser: [String: String] = [:]
    @Published var peekUserID: String?
    @Published var openOverlapClipID: String?
    @Published var showingPoolPicker = false

    // Receipts & History State
    @Published var batches: [TeamDispatchBatchReceipt] = []
    @Published var selectedBatchID: String?
    @Published var historyEntries: [TeamDispatchHistoryEntry] = []
    @Published var historyDirection: TeamDispatchHistoryDirection = .outgoing
    @Published var historyAllTeams = false
    @Published var expandedHistoryIDs: Set<String> = []
    @Published var loadingReceipts = false
    @Published var loadingHistory = false
    @Published var sending = false
    @Published var cancellingDispatchIDs: Set<String> = []
    @Published var retryingDispatchIDs: Set<String> = []
    @Published var hapticSelectionTrigger = 0
    @Published var hapticSuccessTrigger = 0

    init(initialIDs: [String] = [], transport: WorkspaceTransport? = nil) {
        self.initialIDs = TeamDispatchWireCodec.normalizeClipIDs(initialIDs)
        self.transport = transport ?? { operation, args in
            try await MobileWorkspace.request(operation, args)
        }
    }

    // MARK: Computed Properties

    var activeTeam: TeamDispatchCircle? {
        teams.first { $0.id == selectedTeamID }
    }

    var recipients: [TeamDispatchMember] {
        activeTeam?.recipients(excludingLocalUserID: localUserID) ?? []
    }

    var clipByID: [String: TeamDispatchClip] {
        var map: [String: TeamDispatchClip] = [:]
        for clip in clips { map[clip.id] = clip }
        return map
    }

    var activeCandidateIDs: [String] {
        switch activeTab {
        case .teamSend: sendSelectedClipIDs
        case .splitRoute: splitStagedClipIDs
        case .receipts: sendSelectedClipIDs.isEmpty ? splitStagedClipIDs : sendSelectedClipIDs
        }
    }

    var activeCandidateClips: [TeamDispatchClip] {
        let lookup = clipByID
        return activeCandidateIDs.compactMap { lookup[$0] }
    }

    var activeOverriddenIDs: [String] {
        guard shieldPolicy != .strict else { return [] }
        let candidates = Set(activeCandidateIDs)
        return overriddenSecretIDs.filter { candidates.contains($0) }.sorted()
    }

    var hasActiveSecretOverride: Bool {
        !activeOverriddenIDs.isEmpty
    }

    var effectiveTTLSecs: Int {
        TeamDispatchWireCodec.effectiveTTLSecs(
            requested: ttlOption.rawValue,
            overriddenCount: activeOverriddenIDs.count
        )
    }

    var pendingOCRClips: [TeamDispatchClip] {
        activeCandidateClips.filter { clip in
            clip.ocrStatus == .pending || (verdictsByItemID[clip.id]?.pendingOcrAdvisory == true)
        }
    }

    var quarantinedOfflineClips: [TeamDispatchClip] {
        activeCandidateClips.filter { !$0.readyForDispatch }
    }

    var quarantinedShieldClips: [TeamDispatchClip] {
        activeCandidateClips.filter { clip in
            guard clip.readyForDispatch else { return false }
            guard let verdict = verdictsByItemID[clip.id], verdict.hasBlockingFinding else { return false }
            if shieldPolicy == .strict { return true }
            return !overriddenSecretIDs.contains(clip.id)
        }
    }

    var shieldSummaryBreakdown: String {
        var secrets = 0
        var personal = 0
        for clip in quarantinedShieldClips {
            let findings = verdictsByItemID[clip.id]?.findings ?? []
            if findings.contains(where: { $0.layer <= 5 && $0.isBlock }) {
                secrets += 1
            } else if findings.contains(where: \.isPersonalSpaceGuard) {
                personal += 1
            } else {
                secrets += 1
            }
        }
        var parts: [String] = []
        if secrets > 0 { parts.append("\(secrets) \(secrets == 1 ? "Secret" : "Secrets")") }
        if personal > 0 { parts.append("\(personal) Personal") }
        return parts.joined(separator: " + ")
    }

    // Team Send computed views

    var filteredSendPool: [TeamDispatchClip] {
        clips.filter { clip in
            clip.matches(kindFilter: sendKindFilter) && clip.matches(search: sendSearch)
        }
    }

    /// Selected clips the current filter does not show. They are still sent.
    var hiddenSelectedSendCount: Int {
        let visible = Set(filteredSendPool.map(\.id))
        return sendSelectedClipIDs.filter { !visible.contains($0) }.count
    }

    /// What the confirmation names: how many clips leave this device, and who receives them.
    var reviewSummary: (clips: Int, names: [String]) {
        if activeTab == .splitRoute {
            let entries = buildSplitRouteEntries()
            let users = Set(entries.map(\.recipientUserID))
            return (Set(entries.flatMap(\.itemIDs)).count, recipients.filter { users.contains($0.id) }.map(\.name))
        }
        let targets = recipients.filter { member in
            switch sendRoutingScope {
            case .wholeTeam: sendOnlineOnly ? member.onlineDeviceCount > 0 : !member.devices.isEmpty
            case .individual: !(sendSelectedDevicesByUser[member.id] ?? []).isEmpty
            }
        }
        return (sendEligibleClipCount, targets.map(\.name))
    }

    var selectableSendIDs: [String] {
        filteredSendPool.filter(\.readyForDispatch).map(\.id)
    }

    var sendTargetDeviceCount: Int {
        switch sendRoutingScope {
        case .wholeTeam:
            if sendOnlineOnly {
                return recipients.reduce(0) { $0 + $1.onlineDeviceCount }
            }
            return recipients.reduce(0) { $0 + $1.devices.count }
        case .individual:
            return selectedIndividualDeviceIDs.count
        }
    }

    var sendTargetMemberCount: Int {
        switch sendRoutingScope {
        case .wholeTeam:
            return recipients.filter { member in
                sendOnlineOnly ? member.onlineDeviceCount > 0 : !member.devices.isEmpty
            }.count
        case .individual:
            return recipients.filter { !(sendSelectedDevicesByUser[$0.id] ?? []).isEmpty }.count
        }
    }

    var selectedIndividualDeviceIDs: [String] {
        var result: [String] = []
        for member in recipients {
            let chosen = sendSelectedDevicesByUser[member.id] ?? []
            for dev in member.devices where chosen.contains(dev.id) {
                result.append(dev.id)
            }
        }
        return result
    }

    var sendEligibleClipCount: Int {
        let lookup = clipByID
        return sendSelectedClipIDs.filter { id in
            guard lookup[id]?.readyForDispatch == true else { return false }
            return shieldPolicy != .excludeBlocked || verdictsByItemID[id]?.hasBlockingFinding != true
                || overriddenSecretIDs.contains(id)
        }.count
    }

    private var unverifiedMessage: String? {
        if workspaceVerified { return nil }
        return loadingWorkspace
            ? "Checking your team and clips…"
            : "Refresh to check the team and clips before sending."
    }

    var sendValidationMessage: String? {
        if let unverifiedMessage { return unverifiedMessage }
        if activeTeam == nil {
            return "Create or join a team to send clips."
        }
        if recipients.isEmpty {
            return "Nobody else is in this team yet."
        }
        if sendSelectedClipIDs.isEmpty {
            return "Select at least one clip to send."
        }
        let lookup = clipByID
        if sendSelectedClipIDs.contains(where: { lookup[$0]?.readyForDispatch != true }) {
            return "Some clips aren’t on this device. Download them in Clips or remove them from the selection."
        }
        if sendSelectedClipIDs.contains(where: { reviewedVersions[$0] == nil }) {
            return "Refresh to check the selected clips before sending."
        }
        if loadingWorkspace || screeningShield || !screenedItemIDs.isSuperset(of: sendSelectedClipIDs) {
            return "Wait for the clip check to finish, or refresh."
        }
        if sendRoutingScope == .individual {
            let validIDs = Set(selectedIndividualDeviceIDs)
            if sendSelectedDevicesByUser.values.contains(where: { !$0.isSubset(of: validIDs) }) {
                return "A recipient device changed. Review the selected devices."
            }
        }
        if sendEligibleClipCount == 0 {
            return "There is nothing left to send. Review the clips that were held back."
        }
        if sendSelectedClipIDs.count > TeamDispatchWireCodec.maxItemsPerSplitRoute {
            return "You can send up to \(TeamDispatchWireCodec.maxItemsPerSplitRoute) clips at once."
        }
        if sendTargetDeviceCount == 0 {
            return sendRoutingScope == .wholeTeam && sendOnlineOnly
                ? "No online teammate devices right now. Turn off Online only to send later."
                : "Select at least one recipient device."
        }
        if shieldPolicy != .excludeBlocked && !quarantinedShieldClips.isEmpty {
            let count = quarantinedShieldClips.count
            return shieldPolicy == .strict
                ? "\(count) sensitive \(count == 1 ? "clip" : "clips") can’t be sent. Remove \(count == 1 ? "it" : "them") first."
                : "\(count) sensitive \(count == 1 ? "clip needs" : "clips need") your answer: send anyway, remove, or leave out."
        }
        return nil
    }

    var canExecuteTeamSend: Bool {
        !sending && retryingDispatchIDs.isEmpty && sendValidationMessage == nil
    }

    // Split & Route computed views

    var splitRoutableClips: [TeamDispatchClip] {
        let lookup = clipByID
        return splitStagedClipIDs.compactMap { lookup[$0] }.filter { clip in
            guard clip.readyForDispatch else { return false }
            if let verdict = verdictsByItemID[clip.id], verdict.hasBlockingFinding {
                if shieldPolicy == .strict { return false }
                if !overriddenSecretIDs.contains(clip.id) { return false }
            }
            return true
        }
    }

    var splitUnassignedClips: [TeamDispatchClip] {
        splitRoutableClips.filter { (splitRoutes[$0.id] ?? []).isEmpty }
    }

    var splitRoutedCount: Int {
        splitRoutableClips.count - splitUnassignedClips.count
    }

    var hasSplitAssignments: Bool {
        splitRoutes.values.contains { !$0.isEmpty }
    }

    var splitOverlapCount: Int {
        splitRoutableClips.filter { (splitRoutes[$0.id] ?? []).count > 1 }.count
    }

    var visibleSplitPool: [TeamDispatchClip] {
        splitRoutableClips.filter { clip in
            if splitPoolFilter == .unassigned && !(splitRoutes[clip.id] ?? []).isEmpty {
                return false
            }
            if !clip.matches(kindFilter: splitPoolFilter) { return false }
            return clip.matches(search: splitPoolSearch)
        }
    }

    var splitDispatchTotals: (activeMembers: Int, totalDevices: Int) {
        var activeMembers = 0
        var totalDevices = 0
        for member in recipients {
            let assigned = splitRoutableClips.filter { (splitRoutes[$0.id] ?? []).contains(member.id) }
            if assigned.isEmpty { continue }
            var deviceSet = Set<String>()
            for clip in assigned {
                if let pinned = splitDeviceOnlyRoutes[clip.id]?[member.id] {
                    deviceSet.insert(pinned)
                } else {
                    for devID in splitSelectedDevicesByUser[member.id] ?? [] {
                        deviceSet.insert(devID)
                    }
                }
            }
            if !deviceSet.isEmpty {
                activeMembers += 1
                totalDevices += deviceSet.count
            }
        }
        return (activeMembers, totalDevices)
    }

    // Validate *every* requested pair before grouping. An invalid pin or an
    // empty device set must never turn a mixed plan into a partial dispatch.
    private var splitAssignmentProblem: String? {
        let lookup = clipByID
        let staged = Set(splitStagedClipIDs)
        let members = recipients
        for (id, users) in splitRoutes where !users.isEmpty {
            guard staged.contains(id), lookup[id]?.readyForDispatch == true else {
                return "An assigned clip isn’t on this device. Download it in Clips or clear its route."
            }
            guard screenedItemIDs.contains(id), let verdict = verdictsByItemID[id] else {
                return "Wait for the clip check to finish, or refresh."
            }
            if verdict.hasBlockingFinding && (shieldPolicy == .strict || !overriddenSecretIDs.contains(id)) {
                if shieldPolicy == .excludeBlocked { continue }
                return "Review the clips that were held back, or remove their assignments."
            }
            guard reviewedVersions[id] != nil else {
                return "Refresh to check the assigned clips before sending."
            }
            for user in users {
                guard let member = members.first(where: { $0.id == user }) else {
                    return "A teammate left. Clear the routes and review recipients."
                }
                let valid = Set(member.devices.map(\.id))
                let targets: Set<String>
                if let pinned = splitDeviceOnlyRoutes[id]?[user] {
                    targets = [pinned]
                } else {
                    targets = splitSelectedDevicesByUser[user] ?? []
                }
                if targets.isEmpty || !targets.isSubset(of: valid) {
                    return "Review the target devices for \(member.name). Every clip needs a valid destination."
                }
            }
        }
        return nil
    }

    var splitValidationMessage: String? {
        if let unverifiedMessage { return unverifiedMessage }
        if activeTeam == nil {
            return "Create or join a team to send clips."
        }
        if recipients.isEmpty {
            return "Nobody else is in this team yet."
        }
        if loadingWorkspace || screeningShield { return "Checking clips and recipients…" }
        if let problem = splitAssignmentProblem { return problem }
        if shieldPolicy == .excludeBlocked && hasSplitAssignments && splitRoutedCount == 0 {
            return "Auto-Exclude leaves no assigned clips to send. Review or clear the routes."
        }
        if splitRoutableClips.isEmpty {
            return "Stage at least one clean clip in the pool."
        }
        if splitRoutedCount == 0 {
            return "Assign clips to one or more teammates below."
        }
        let routes = buildSplitRouteEntries()
        if routes.isEmpty {
            return "Select at least one target device on each assigned teammate."
        }
        if routes.contains(where: { $0.itemIDs.count > TeamDispatchWireCodec.maxItemsPerSplitRoute }) {
            return "Each person can get up to \(TeamDispatchWireCodec.maxItemsPerSplitRoute) clips at once."
        }
        return nil
    }

    var canExecuteSplitRoute: Bool {
        !sending && retryingDispatchIDs.isEmpty && splitValidationMessage == nil
    }

    // Receipts computed views

    var activeBatch: TeamDispatchBatchReceipt? {
        if let selectedBatchID, let found = batches.first(where: { $0.batchID == selectedBatchID }) {
            return found
        }
        return batches.first
    }

    var hasActiveReceipts: Bool {
        batches.contains { $0.activeDevices > 0 }
    }

    // MARK: Lifecycle & Workspace Loading

    func applyInitialIDs(_ ids: [String]) async {
        let normalized = TeamDispatchWireCodec.normalizeClipIDs(ids)
        guard normalized != initialIDs else { return }
        initialIDs = normalized
        preselectOnRefresh = true
        await refreshAll()
    }

    private var draftBasis: TeamDraftBasis {
        TeamDraftBasis(
            teamID: selectedTeamID,
            roster: activeTeam.map { team in
                Dictionary(team.members.map { ($0.id, Set($0.devices.map(\.id))) }, uniquingKeysWith: { $1 })
            },
            userID: localUserID,
            deviceID: localDeviceID,
            versions: reviewedVersions
        )
    }

    func appeared() {
        onScreen = true
    }

    /// Ends every reload, whichever task runs it. Coming back always reloads.
    func left() {
        if !hasLoadedOnce { leftBeforeLoading = true }
        onScreen = false
        workspaceRevision += 1
        loadingWorkspace = false
    }

    private struct JoinSnapshot: Decodable {
        struct Team: Decodable { let id: String }
        let teams: [Team]
        var requests: [TeamJoinState.Request]
        let lastJoinedRequest: TeamJoinState.Completion?
    }

    /// Checks once on a request to join that was sent from Team, and clears it when it has ended. Reloads only when
    /// a team was added or removed, so that an open draft is not checked again for nothing.
    func checkPendingJoin(_ store: UniSyncStore, now: Date = Date(), reviewing: @escaping @MainActor () -> Bool) async {
        guard let pending = store.teamJoin.requestID, !store.teamActionInProgress,
              let payload = try? await transport("teams.state", [:]),
              !Task.isCancelled, !store.teamActionInProgress, store.teamJoin.requestID == pending,
              let data = try? JSONSerialization.data(withJSONObject: payload),
              var state = try? JSONDecoder().decode(JoinSnapshot.self, from: data) else { return }
        let active = state.teams.map(\.id)
        let cancelWasLate = store.teamJoin.cancelling
        let outcome = store.settleTeamJoin(requests: &state.requests, completion: state.lastJoinedRequest,
                                           activeTeams: active, now: now)
        store.announceTeamJoin(outcome, cancelWasLate: cancelWasLate)
        guard Set(active) != Set(teams.map(\.id)) else { return }
        // Settling the request ends the task that called this, so the reload needs a task of its own.
        await Task {
            // A review or send can have started while the engine was answering. It keeps the draft it was shown.
            if reviewing() || sending || !retryingDispatchIDs.isEmpty { deferPoolRefresh() } else { await refreshAll() }
        }.value
    }

    func deferPoolRefresh() {
        refreshPending = true
    }

    func refreshAfterReview() async {
        guard refreshPending, !sending, retryingDispatchIDs.isEmpty else { return }
        // An early validation failure can return without starting a dispatch.
        let failure = errorMessage
        await refreshAll()
        if errorMessage == nil { errorMessage = failure }
    }

    func refreshAll() async {
        workspaceVerified = false
        cancelPendingConfirmations()
        // Previews from another Space must not stay on screen while the reload runs.
        if clipAccess != loadedAccess { hideClips() }
        // The request in flight already owns its arguments, so reload only after it returns.
        guard onScreen, !sending, retryingDispatchIDs.isEmpty else {
            refreshPending = true
            return
        }
        refreshPending = false
        if preselectOnRefresh { resetDraft() }
        workspaceRevision += 1
        let revision = workspaceRevision
        let firstLoad = !hasLoadedOnce
        loadingWorkspace = true
        errorMessage = nil
        let access = clipAccess
        let oldBasis = draftBasis
        defer {
            if revision == workspaceRevision { loadingWorkspace = false }
        }
        do {
            let teamsPayload = try await transport("teams.list", [:])
            guard revision == workspaceRevision else { return }
            let parsedTeams = try TeamDispatchWireCodec.decodeTeamsList(teamsPayload)
            let poolPayload = try await transport("dispatch.clips", TeamDispatchWireCodec.clipsArgs(limit: 100))
            guard revision == workspaceRevision else { return }
            let pool = try TeamDispatchWireCodec.decodeClipsResponse(poolPayload)
            guard pool.localUserID != nil, pool.localDeviceID != nil else {
                throw TeamDispatchWireError.invalidResponse("Missing local workspace identity")
            }
            var workspaceClips = pool.clips
            var seen = Set(workspaceClips.map(\.id))
            let unresolved = initialIDs.filter { !seen.contains($0) }
            if !unresolved.isEmpty {
                let payload = try await transport("dispatch.clips", TeamDispatchWireCodec.clipsArgs(ids: unresolved))
                let extra = try TeamDispatchWireCodec.decodeClipsResponse(payload)
                guard extra.localUserID == pool.localUserID, extra.localDeviceID == pool.localDeviceID else {
                    throw TeamDispatchWireError.invalidResponse("Workspace identity changed")
                }
                for clip in extra.clips where seen.insert(clip.id).inserted {
                    workspaceClips.append(clip)
                }
            }
            guard revision == workspaceRevision else { return }
            teams = parsedTeams
            spacesEnabled = pool.spacesEnabled
            localUserID = pool.localUserID
            localDeviceID = pool.localDeviceID
            clips = workspaceClips
            loadedAccess = access
            missingInitialIDs = initialIDs.filter { !seen.contains($0) }
            let available = Set(clips.filter(\.readyForDispatch).map(\.id))
            let draftIDs = Set(sendSelectedClipIDs + splitStagedClipIDs + Array(splitRoutes.keys))
            let versions = clipByID.compactMapValues(\.reviewVersion)
            overriddenSecretIDs = overriddenSecretIDs.filter { reviewedVersions[$0] == versions[$0] }
            reviewedVersions = versions
            if firstLoad {
                selectedTeamID = leftBeforeLoading ? nil : teams.first?.id
                hasLoadedOnce = true
            } else {
                let change = TeamDraftChange.between(draftStart.reviewed(oldBasis, now: draftBasis), draftBasis,
                                                     draft: draftIDs, available: available)
                if change == .teamGone { selectedTeamID = nil }
                if change != .none {
                    resetDraft(clearingResults: change.clearsResults)
                    circleSwitchNotice = change.notice
                }
            }
            // Also without a team, so a draft opened from a clip is still here once one is joined.
            if firstLoad || preselectOnRefresh {
                let valid = initialIDs.filter { available.contains($0) }
                sendSelectedClipIDs = valid
                splitStagedClipIDs = valid
                if valid.count > 1 { activeTab = .splitRoute }
                if valid.count + missingInitialIDs.count < initialIDs.count {
                    circleSwitchNotice = "Some attachments aren’t on this device. Download them in Clips, then refresh."
                }
            }
            preselectOnRefresh = false
            initializeDefaultDeviceSelections()
            workspaceVerified = true
            await runShieldScreenNow()
            guard revision == workspaceRevision else { return }
            await refreshReceipts(silent: true)
            guard revision == workspaceRevision else { return }
            await refreshHistory(silent: true)
        } catch {
            guard revision == workspaceRevision else { return }
            // Keep the draft and the last receipts. `workspaceVerified` stays false, so nothing can be sent.
            refreshPending = true
            if Task.isCancelled {
                // The caller ended, not the need to reload. A newer reload clears the flag first, and `left()` ends this.
                Task { await refreshAfterReview() }
                return
            }
            guard !(error is CancellationError) else { return }
            errorMessage = "Couldn’t check your team and clips. Refresh to try again."
        }
    }

    private func hideClips() {
        clips = []
        invalidateClipReview()
        invalidateHistory()
    }

    private func invalidateClipReview() {
        cancelPendingConfirmations()
        screeningRevision += 1
        screeningShield = false
        shieldError = nil
        verdictsByItemID = [:]
        screenedItemIDs = []
        overriddenSecretIDs = []
    }

    private func invalidateHistory() {
        historyRevision += 1
        loadingHistory = false
        historyEntries = []
        expandedHistoryIDs = []
    }

    private func invalidateResults() {
        invalidateHistory()
        receiptsRevision += 1
        loadingReceipts = false
        selectedBatchID = nil
        batches = []
        historyAllTeams = false
    }

    private func resetDraft(clearingResults: Bool = true) {
        invalidateClipReview()
        if clearingResults { invalidateResults() }
        statusNotice = nil
        errorMessage = nil
        sendSelectedClipIDs = []
        sendNote = ""
        sendSearch = ""
        splitPoolSearch = ""
        splitStagedClipIDs = []
        splitRoutes = [:]
        splitDeviceOnlyRoutes = [:]
        splitNotesByUser = [:]
        splitCheckedIDs = []
        peekUserID = nil
        openOverlapClipID = nil
        sendSelectedDevicesByUser = [:]
        splitSelectedDevicesByUser = [:]
        showingPoolPicker = false
    }

    func selectTeam(_ nextTeamID: String) {
        guard !loadingWorkspace, !sending, retryingDispatchIDs.isEmpty, cancellingDispatchIDs.isEmpty,
              nextTeamID != activeTeam?.id, teams.contains(where: { $0.id == nextTeamID }) else { return }
        draftStart = .choosing(after: activeTeam?.id)
        if draftStart.keepsClipsAndNote {
            // Approvals to send a sensitive clip were given before there was a team, so ask again.
            invalidateClipReview()
            invalidateResults()
            sendRoutingScope = .individual
            sendSelectedDevicesByUser = [:]
            splitSelectedDevicesByUser = [:]
        } else {
            resetDraft()
        }
        selectedTeamID = nextTeamID
        initializeDefaultDeviceSelections()
        hapticSelectionTrigger += 1
        circleSwitchNotice = draftStart.notice(hasClips: !activeCandidateIDs.isEmpty)
        if draftStart.keepsClipsAndNote { scheduleShieldScreen() }
        Task {
            await refreshReceipts(silent: true)
            await refreshHistory(silent: true)
        }
    }

    private func initializeDefaultDeviceSelections() {
        var nextSplit: [String: Set<String>] = [:]
        var nextSend: [String: Set<String>] = [:]
        for member in recipients {
            let validIDs = Set(member.devices.map(\.id))
            let defaultOnline = Set(member.devices.filter(\.online).map(\.id))
            let fallbackFirst = Set(member.devices.prefix(1).map(\.id))
            let defaults = defaultOnline.isEmpty ? fallbackFirst : defaultOnline

            nextSplit[member.id] = draftStart.devices(
                chosen: splitSelectedDevicesByUser[member.id], valid: validIDs, suggested: defaults)
            nextSend[member.id] = draftStart.devices(
                chosen: sendSelectedDevicesByUser[member.id], valid: validIDs, suggested: defaults)
        }
        splitSelectedDevicesByUser = nextSplit
        sendSelectedDevicesByUser = nextSend
    }

    // MARK: Shield Screening & 4-Second 2-Step Override

    func scheduleShieldScreen() {
        screenTask?.cancel()
        screeningRevision += 1
        screenedItemIDs = []
        screeningShield = true
        screenTask = Task { [weak self] in
            try? await Task.sleep(for: .milliseconds(120))
            guard !Task.isCancelled, let self else { return }
            await self.runShieldScreenNow()
        }
    }

    func runShieldScreenNow() async {
        screeningRevision += 1
        let revision = screeningRevision
        screenedItemIDs = []
        let lookup = clipByID
        let screenableIDs = TeamDispatchWireCodec.normalizeClipIDs(
            activeCandidateIDs.filter { lookup[$0]?.readyForDispatch == true }
        )
        guard !screenableIDs.isEmpty else {
            screeningShield = false
            verdictsByItemID = [:]
            screenedItemIDs = []
            shieldError = nil
            return
        }

        screeningShield = true
        shieldError = nil
        defer { if revision == screeningRevision { screeningShield = false } }

        do {
            let payload = try await transport(
                "dispatch.screen",
                TeamDispatchWireCodec.screenArgs(itemIDs: screenableIDs, targetSpace: targetSpace)
            )
            guard revision == screeningRevision else { return }
            let response = try TeamDispatchWireCodec.decodeScreenResponse(payload)
            spacesEnabled = response.spacesEnabled
            var nextMap: [String: TeamDispatchShieldVerdict] = [:]
            for verdict in response.verdicts {
                nextMap[verdict.itemID] = verdict
            }
            guard Set(nextMap.keys) == Set(screenableIDs) else {
                verdictsByItemID = [:]
                shieldError = "Couldn’t check every clip. Refresh and try again."
                return
            }
            verdictsByItemID = nextMap
            screenedItemIDs = Set(screenableIDs)
            let approved = TeamDraftApproval.stillValid(overriddenSecretIDs, seen: approvedVerdicts, current: nextMap)
            if overriddenSecretIDs.subtracting(approved).contains(where: { nextMap[$0]?.hasBlockingFinding == true }) {
                statusNotice = "A sensitive clip changed. Review it again before sending."
            }
            overriddenSecretIDs = approved
            if quarantinedShieldClips.isEmpty {
                shieldExpanded = false
            }
        } catch {
            guard revision == screeningRevision else { return }
            verdictsByItemID = [:]
            shieldError = "Couldn’t check the clips: \(error.localizedDescription)"
        }
    }

    func handleOverrideTap(for clipID: String) {
        guard screenedItemIDs.contains(clipID), let verdict = verdictsByItemID[clipID],
              verdict.hasBlockingFinding else { return }
        guard shieldPolicy != .strict else {
            statusNotice = "Sensitive clips are set to Never send. Choose Ask me to send this one."
            return
        }
        if confirmOverrideID != clipID {
            confirmOverrideID = clipID
            confirmOverrideTask?.cancel()
            confirmOverrideTask = Task { [weak self] in
                try? await Task.sleep(for: .seconds(4))
                guard !Task.isCancelled, let self else { return }
                if self.confirmOverrideID == clipID {
                    self.confirmOverrideID = nil
                }
            }
            hapticSelectionTrigger += 1
            return
        }

        confirmOverrideTask?.cancel()
        confirmOverrideTask = nil
        confirmOverrideID = nil
        overriddenSecretIDs.insert(clipID)
        approvedVerdicts[clipID] = verdict
        // `effectiveTTLSecs` limits the send to 15 minutes while an override is active.
        // The chosen expiry stays, so it applies again when the override is removed.
        hapticSuccessTrigger += 1
        statusNotice = "Included. This send now expires after 15 minutes."
    }

    func revokeOverride(for clipID: String) {
        overriddenSecretIDs.remove(clipID)
        splitRoutes[clipID] = nil
        splitDeviceOnlyRoutes[clipID] = nil
        hapticSelectionTrigger += 1
    }

    func cancelPendingConfirmations() {
        confirmOverrideTask?.cancel()
        confirmOverrideTask = nil
        confirmOverrideID = nil
        screenTask?.cancel()
        screenTask = nil
    }

    // MARK: Team Send Actions

    func toggleSendClip(_ clipID: String) {
        if let idx = sendSelectedClipIDs.firstIndex(of: clipID) {
            sendSelectedClipIDs.remove(at: idx)
        } else {
            sendSelectedClipIDs.append(clipID)
        }
        hapticSelectionTrigger += 1
        scheduleShieldScreen()
    }

    func toggleSelectAllVisibleSendClips() {
        let visibleIDs = selectableSendIDs
        let allSelected = !visibleIDs.isEmpty && visibleIDs.allSatisfy { sendSelectedClipIDs.contains($0) }
        if allSelected {
            sendSelectedClipIDs.removeAll { visibleIDs.contains($0) }
        } else {
            for id in visibleIDs where !sendSelectedClipIDs.contains(id) {
                sendSelectedClipIDs.append(id)
            }
        }
        hapticSelectionTrigger += 1
        scheduleShieldScreen()
    }

    func removeOfflineClip(_ clipID: String) {
        sendSelectedClipIDs.removeAll { $0 == clipID }
        splitStagedClipIDs.removeAll { $0 == clipID }
        splitCheckedIDs.removeAll { $0 == clipID }
        splitRoutes[clipID] = nil
        splitDeviceOnlyRoutes[clipID] = nil
        scheduleShieldScreen()
    }

    func toggleIndividualMember(_ member: TeamDispatchMember) {
        let current = sendSelectedDevicesByUser[member.id] ?? []
        let allIDs = Set(member.devices.map(\.id))
        if current == allIDs && !allIDs.isEmpty {
            sendSelectedDevicesByUser[member.id] = []
        } else {
            sendSelectedDevicesByUser[member.id] = allIDs
        }
        hapticSelectionTrigger += 1
    }

    func toggleIndividualDevice(memberID: String, deviceID: String) {
        var current = sendSelectedDevicesByUser[memberID] ?? []
        if current.contains(deviceID) {
            current.remove(deviceID)
        } else {
            current.insert(deviceID)
        }
        sendSelectedDevicesByUser[memberID] = current
        hapticSelectionTrigger += 1
    }

    func selectAllIndividualDevices(onlineOnly: Bool) {
        var next: [String: Set<String>] = [:]
        for member in recipients {
            let devs = onlineOnly ? member.devices.filter(\.online) : member.devices
            next[member.id] = Set(devs.map(\.id))
        }
        sendSelectedDevicesByUser = next
        hapticSelectionTrigger += 1
    }

    func clearAllIndividualDevices() {
        var next: [String: Set<String>] = [:]
        for member in recipients {
            next[member.id] = []
        }
        sendSelectedDevicesByUser = next
        hapticSelectionTrigger += 1
    }

    func executeTeamSend() async {
        guard let team = activeTeam, canExecuteTeamSend else { return }
        let itemIDs = sendSelectedClipIDs
        let onlineOnly = sendRoutingScope == .wholeTeam && sendOnlineOnly
        let deviceIDs = sendRoutingScope == .wholeTeam
            ? recipients.flatMap { member in member.devices.filter { !onlineOnly || $0.online }.map(\.id) }
            : selectedIndividualDeviceIDs
        guard !deviceIDs.isEmpty else {
            errorMessage = "Select at least one recipient device."
            return
        }

        let overrides = shieldPolicy == .strict
            ? []
            : itemIDs.filter { overriddenSecretIDs.contains($0) }

        let args = TeamDispatchWireCodec.sendArgs(
            teamCircleID: team.id,
            itemIDs: itemIDs,
            reviewVersions: reviewedVersions.filter { itemIDs.contains($0.key) },
            recipientUserIDs: nil,
            recipientDeviceIDs: deviceIDs,
            onlineOnly: onlineOnly,
            ttlSecs: ttlOption.rawValue,
            note: sendNote,
            shieldPolicy: shieldPolicy,
            targetSpace: targetSpace,
            overriddenSecretItemIDs: overrides
        )
        await submitDispatch("dispatch.send", args: args, teamID: team.id)
    }

    private func submitDispatch(_ operation: String, args: [String: Any], teamID: String) async {
        let user = localUserID
        let device = localDeviceID
        let split = operation == "dispatch.split_route"
        sending = true
        errorMessage = nil
        statusNotice = nil
        let payload: [String: Any]
        do {
            payload = try await transport(operation, args)
        } catch {
            sending = false
            // Never replay a rejected request. Re-read the pool and re-screen
            // the surviving draft before the next manual attempt.
            await refreshAll()
            errorMessage = "Nothing was sent. \(error.localizedDescription)"
            return
        }

        sending = false
        // The engine took the batch. Clear the draft so a second tap cannot send it again.
        clearSentDraft(split: split)
        // Finish a queued reload before publishing the authoritative receipt.
        if refreshPending { await refreshAll() }
        guard let receipt = try? TeamDispatchWireCodec.decodeBatchReceipt(payload) else {
            activeTab = .receipts
            await refreshReceipts(silent: true)
            statusNotice = "UniSync couldn’t confirm delivery. Check Sent before sending again."
            return
        }
        guard teamID == activeTeam?.id, user == localUserID, device == localDeviceID else {
            statusNotice = "Check Sent for delivery before sending again."
            return
        }
        receiptsRevision += 1
        loadingReceipts = false
        upsertBatchReceipt(receipt)
        selectedBatchID = receipt.batchID
        activeTab = .receipts
        hapticSuccessTrigger += 1
        statusNotice = receipt.outcomeText
        await refreshHistory(silent: true)
    }

    private func clearSentDraft(split: Bool) {
        if split {
            splitStagedClipIDs = []
            splitRoutes = [:]
            splitDeviceOnlyRoutes = [:]
            splitNotesByUser = [:]
            splitCheckedIDs = []
            peekUserID = nil
            openOverlapClipID = nil
        } else {
            sendSelectedClipIDs = []
            sendNote = ""
        }
        overriddenSecretIDs = []
    }

    // MARK: Split & Route Actions

    func toggleStagedClip(_ clipID: String) {
        if let idx = splitStagedClipIDs.firstIndex(of: clipID) {
            splitStagedClipIDs.remove(at: idx)
            splitCheckedIDs.removeAll { $0 == clipID }
            splitRoutes[clipID] = nil
            splitDeviceOnlyRoutes[clipID] = nil
        } else {
            splitStagedClipIDs.append(clipID)
        }
        hapticSelectionTrigger += 1
        scheduleShieldScreen()
    }

    func toggleSplitChecked(_ clipID: String) {
        if let idx = splitCheckedIDs.firstIndex(of: clipID) {
            splitCheckedIDs.remove(at: idx)
        } else {
            splitCheckedIDs.append(clipID)
        }
        hapticSelectionTrigger += 1
    }

    func toggleSelectAllVisibleSplitPool() {
        let visibleIDs = visibleSplitPool.map(\.id)
        let allChecked = !visibleIDs.isEmpty && visibleIDs.allSatisfy { splitCheckedIDs.contains($0) }
        splitCheckedIDs = allChecked ? [] : visibleIDs
        hapticSelectionTrigger += 1
    }

    func assignCheckedClips(to memberID: String, pinnedDeviceID: String? = nil) {
        guard !splitCheckedIDs.isEmpty else { return }
        let count = splitCheckedIDs.count
        for clipID in splitCheckedIDs {
            var list = splitRoutes[clipID] ?? []
            if !list.contains(memberID) {
                list.append(memberID)
                splitRoutes[clipID] = list
            }
            if let pinnedDeviceID {
                var perUser = splitDeviceOnlyRoutes[clipID] ?? [:]
                perUser[memberID] = pinnedDeviceID
                splitDeviceOnlyRoutes[clipID] = perUser
            }
        }
        let member = recipients.first { $0.id == memberID }
        let devName = pinnedDeviceID.flatMap { did in
            member?.devices.first { $0.id == did }?.name
        }
        statusNotice = "Assigned \(count) \(count == 1 ? "clip" : "clips") → \(member?.name ?? "Teammate")\(devName.map { " (\($0))" } ?? "")"
        splitCheckedIDs = []
        hapticSelectionTrigger += 1
    }

    func assignRemainingUnassigned(to memberID: String) {
        guard splitCheckedIDs.isEmpty, !splitUnassignedClips.isEmpty else { return }
        let remaining = splitUnassignedClips
        for clip in remaining {
            splitRoutes[clip.id] = [memberID]
        }
        let member = recipients.first { $0.id == memberID }
        statusNotice = "Assigned remaining \(remaining.count) \(remaining.count == 1 ? "clip" : "clips") → \(member?.name ?? "Teammate")"
        hapticSelectionTrigger += 1
    }

    func toggleClipRoute(clipID: String, memberID: String) {
        var list = splitRoutes[clipID] ?? []
        if let idx = list.firstIndex(of: memberID) {
            list.remove(at: idx)
        } else {
            list.append(memberID)
        }
        splitRoutes[clipID] = list
        splitDeviceOnlyRoutes[clipID]?[memberID] = nil
        hapticSelectionTrigger += 1
    }

    func unrouteClip(clipID: String, memberID: String) {
        splitRoutes[clipID] = (splitRoutes[clipID] ?? []).filter { $0 != memberID }
        splitDeviceOnlyRoutes[clipID]?[memberID] = nil
        hapticSelectionTrigger += 1
    }

    func toggleSplitDevice(memberID: String, deviceID: String) {
        var current = splitSelectedDevicesByUser[memberID] ?? []
        if current.contains(deviceID) {
            current.remove(deviceID)
        } else {
            current.insert(deviceID)
        }
        splitSelectedDevicesByUser[memberID] = current
        hapticSelectionTrigger += 1
    }

    func clearSplitRoutes() {
        splitRoutes = [:]
        splitDeviceOnlyRoutes = [:]
        splitCheckedIDs = []
        peekUserID = nil
        openOverlapClipID = nil
        hapticSelectionTrigger += 1
    }

    func buildSplitRouteEntries() -> [TeamDispatchSplitRouteEntry] {
        guard splitAssignmentProblem == nil else { return [] }
        var planRoutes: [TeamDispatchSplitRouteEntry] = []
        let routable = splitRoutableClips

        for member in recipients {
            let assigned = routable.filter { (splitRoutes[$0.id] ?? []).contains(member.id) }
            if assigned.isEmpty { continue }

            var bucketOrder: [String] = []
            var byDeviceSet: [String: (deviceIDs: [String], itemIDs: [String])] = [:]
            let memberDevices = member.devices
                .map(\.id)
                .filter { (splitSelectedDevicesByUser[member.id] ?? []).contains($0) }

            for clip in assigned {
                let targetDevs: [String]
                if let singleDev = splitDeviceOnlyRoutes[clip.id]?[member.id] {
                    targetDevs = [singleDev]
                } else {
                    targetDevs = memberDevices
                }
                guard !targetDevs.isEmpty else { return [] }
                let key = targetDevs.sorted().joined(separator: "|")
                if var existing = byDeviceSet[key] {
                    existing.itemIDs.append(clip.id)
                    byDeviceSet[key] = existing
                } else {
                    bucketOrder.append(key)
                    byDeviceSet[key] = (deviceIDs: targetDevs, itemIDs: [clip.id])
                }
            }

            let trimmedNote = splitNotesByUser[member.id]?.trimmingCharacters(in: .whitespacesAndNewlines)
            let note = (trimmedNote?.isEmpty == false) ? trimmedNote : nil

            for key in bucketOrder {
                guard let bucket = byDeviceSet[key], !bucket.itemIDs.isEmpty else { continue }
                let overridden = shieldPolicy == .strict
                    ? []
                    : bucket.itemIDs.filter { overriddenSecretIDs.contains($0) }
                planRoutes.append(
                    TeamDispatchSplitRouteEntry(
                        recipientUserID: member.id,
                        recipientDeviceIDs: bucket.deviceIDs,
                        itemIDs: bucket.itemIDs,
                        note: note,
                        overriddenSecretItemIDs: overridden
                    )
                )
            }
        }
        return planRoutes
    }

    func executeSplitRoute() async {
        guard let team = activeTeam, canExecuteSplitRoute else { return }
        let entries = buildSplitRouteEntries()
        guard !entries.isEmpty else {
            errorMessage = "Assign clips and select at least one recipient device before beaming."
            return
        }

        let itemIDs = Set(entries.flatMap(\.itemIDs))
        let args = TeamDispatchWireCodec.splitRouteArgs(
            teamCircleID: team.id,
            reviewVersions: reviewedVersions.filter { itemIDs.contains($0.key) },
            ttlSecs: ttlOption.rawValue,
            shieldPolicy: shieldPolicy,
            targetSpace: targetSpace,
            routes: entries
        )
        await submitDispatch("dispatch.split_route", args: args, teamID: team.id)
    }

    // MARK: Receipts, History, Cancel & Retry (Strictly Real State — Never Optimistic/Fake)

    func refreshReceipts(silent: Bool = false) async {
        receiptsRevision += 1
        let revision = receiptsRevision
        loadingReceipts = !silent
        guard historyAllTeams || activeTeam != nil else {
            loadingReceipts = false
            batches = []
            selectedBatchID = nil
            return
        }
        defer { if revision == receiptsRevision { loadingReceipts = false } }

        do {
            let args = TeamDispatchWireCodec.receiptsArgs(
                teamCircleID: historyAllTeams ? nil : activeTeam?.id,
                limit: 20
            )
            let payload = try await transport("dispatch.receipts", args)
            guard revision == receiptsRevision else { return }
            let decoded = try TeamDispatchWireCodec.decodeReceiptsList(payload)
            batches = decoded
            if let current = selectedBatchID, decoded.contains(where: { $0.batchID == current }) {
                // Keep active batch selected
            } else {
                selectedBatchID = decoded.first?.batchID
            }
        } catch {
            guard revision == receiptsRevision else { return }
            // Keep the last receipts, so one failed read does not hide them or stop the polling.
            if !silent {
                errorMessage = "Couldn’t load sent clips: \(error.localizedDescription)"
            }
        }
    }

    func refreshHistory(silent: Bool = false) async {
        historyRevision += 1
        let revision = historyRevision
        loadingHistory = !silent
        guard historyAllTeams || activeTeam != nil else {
            loadingHistory = false
            historyEntries = []
            return
        }
        defer { if revision == historyRevision { loadingHistory = false } }

        do {
            let args = TeamDispatchWireCodec.historyArgs(
                teamCircleID: historyAllTeams ? nil : activeTeam?.id,
                direction: historyDirection,
                limit: 50,
                includeItems: true
            )
            let payload = try await transport("dispatch.history", args)
            guard revision == historyRevision else { return }
            historyEntries = try TeamDispatchWireCodec.decodeHistoryList(payload)
        } catch {
            guard revision == historyRevision else { return }
            if !silent {
                errorMessage = "Couldn’t load history: \(error.localizedDescription)"
            }
        }
    }

    func cancelDispatch(_ dispatchID: String) async {
        guard !cancellingDispatchIDs.contains(dispatchID) else { return }
        cancellingDispatchIDs.insert(dispatchID)
        errorMessage = nil
        defer { cancellingDispatchIDs.remove(dispatchID) }

        do {
            let payload = try await transport("dispatch.cancel", TeamDispatchWireCodec.cancelArgs(dispatchID: dispatchID))
            let result = try TeamDispatchWireCodec.decodeCancelResult(payload)
            // Apply ONLY the real engine-returned state, then refresh authoritative receipts & history.
            applyCancelResult(result)
            statusNotice = result.cancelled ? "Send cancelled." : "Too late to cancel. It’s now: \(result.state.label)."
            hapticSelectionTrigger += 1
            await refreshReceipts(silent: true)
            await refreshHistory(silent: true)
        } catch {
            errorMessage = "Cancel failed: \(error.localizedDescription)"
        }
    }

    private func applyCancelResult(_ result: TeamDispatchCancelResult) {
        batches = batches.map { batch in
            guard batch.deviceReceipts.contains(where: { $0.dispatchID == result.dispatchID }) else {
                return batch
            }
            let updatedReceipts = batch.deviceReceipts.map { dv -> TeamDispatchDeviceReceipt in
                guard dv.dispatchID == result.dispatchID else { return dv }
                return TeamDispatchDeviceReceipt(
                    dispatchID: dv.dispatchID,
                    recipientUserID: dv.recipientUserID,
                    recipientUserName: dv.recipientUserName,
                    recipientInitials: dv.recipientInitials,
                    recipientDeviceID: dv.recipientDeviceID,
                    recipientDeviceName: dv.recipientDeviceName,
                    recipientPlatform: dv.recipientPlatform,
                    itemCount: dv.itemCount,
                    acceptedItemCount: dv.acceptedItemCount,
                    totalBytes: dv.totalBytes,
                    transferredBytes: dv.transferredBytes,
                    state: result.state,
                    cancellable: result.state.isCancellable,
                    retryable: result.state.isRetryable,
                    blake3Receipt: dv.blake3Receipt,
                    error: result.error ?? dv.error,
                    updatedAtMs: result.updatedAtMs > 0 ? result.updatedAtMs : dv.updatedAtMs
                )
            }
            let activeDevices = updatedReceipts.filter { !$0.state.isTerminal }.count
            return TeamDispatchBatchReceipt(
                batchID: batch.batchID,
                teamCircleID: batch.teamCircleID,
                teamCircleName: batch.teamCircleName,
                createdAtMs: batch.createdAtMs,
                ttlSecs: batch.ttlSecs,
                activeDevices: activeDevices,
                totalDevices: updatedReceipts.count,
                progressPercent: activeDevices == 0 ? 100 : batch.progressPercent,
                excludedItemIDs: batch.excludedItemIDs,
                deviceReceipts: updatedReceipts,
                retriedFromDispatchID: batch.retriedFromDispatchID
            )
        }
        historyEntries = historyEntries.map { entry in
            guard entry.dispatchID == result.dispatchID else { return entry }
            return TeamDispatchHistoryEntry(
                dispatchID: entry.dispatchID,
                batchID: entry.batchID,
                teamCircleID: entry.teamCircleID,
                teamCircleName: entry.teamCircleName,
                direction: entry.direction,
                senderUserID: entry.senderUserID,
                senderUserName: entry.senderUserName,
                senderDeviceID: entry.senderDeviceID,
                senderDeviceName: entry.senderDeviceName,
                recipientUserID: entry.recipientUserID,
                recipientUserName: entry.recipientUserName,
                recipientInitials: entry.recipientInitials,
                recipientDeviceID: entry.recipientDeviceID,
                recipientDeviceName: entry.recipientDeviceName,
                state: result.state,
                cancellable: result.state.isCancellable,
                retryable: result.state.isRetryable,
                note: entry.note,
                itemCount: entry.itemCount,
                acceptedItemCount: entry.acceptedItemCount,
                totalBytes: entry.totalBytes,
                transferredBytes: entry.transferredBytes,
                blake3Receipt: entry.blake3Receipt,
                error: result.error ?? entry.error,
                expiresAtMs: entry.expiresAtMs,
                createdAtMs: entry.createdAtMs,
                updatedAtMs: result.updatedAtMs > 0 ? result.updatedAtMs : entry.updatedAtMs,
                items: entry.items
            )
        }
    }

    func retryDispatch(_ dispatchID: String, ttlSecs: Int? = nil) async {
        guard !sending, !loadingWorkspace, workspaceVerified, !retryingDispatchIDs.contains(dispatchID) else { return }
        let user = localUserID
        let device = localDeviceID
        retryingDispatchIDs.insert(dispatchID)
        errorMessage = nil

        let retriedBatch: TeamDispatchBatchReceipt
        do {
            let payload = try await transport(
                "dispatch.retry",
                TeamDispatchWireCodec.retryArgs(dispatchID: dispatchID, ttlSecs: ttlSecs)
            )
            retriedBatch = try TeamDispatchWireCodec.decodeBatchReceipt(payload)
        } catch {
            retryingDispatchIDs.remove(dispatchID)
            await refreshAll()
            errorMessage = "Retry failed: \(error.localizedDescription)"
            return
        }
        retryingDispatchIDs.remove(dispatchID)
        if refreshPending && retryingDispatchIDs.isEmpty { await refreshAll() }
        guard user == localUserID, device == localDeviceID,
              teams.contains(where: { $0.id == retriedBatch.teamCircleID }) else {
            statusNotice = "Check Sent for delivery before retrying."
            return
        }
        upsertBatchReceipt(retriedBatch)
        selectedBatchID = retriedBatch.batchID
        statusNotice = retriedBatch.outcomeText
        hapticSuccessTrigger += 1
        await refreshReceipts(silent: true)
        await refreshHistory(silent: true)
    }

    private func upsertBatchReceipt(_ receipt: TeamDispatchBatchReceipt) {
        if let idx = batches.firstIndex(where: { $0.batchID == receipt.batchID }) {
            batches[idx] = receipt
        } else {
            batches.insert(receipt, at: 0)
        }
    }
}

// MARK: - Main View (Scrollable Content Hosted by Outer Navigation)

@MainActor
struct TeamDispatchView: View {
    var initialIDs: [String]

    @EnvironmentObject private var appearance: UniSyncAppearance
    @EnvironmentObject private var store: UniSyncStore
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.colorScheme) private var scheme
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @StateObject private var viewModel: TeamDispatchViewModel
    @AppStorage("teams.undoSeconds") private var undoSeconds = 10
    @State private var pendingSend: (@MainActor () async -> Void)?
    @State private var countdown: Task<Void, Never>?
    @State private var remaining = 0
    @State private var confirming = false
    @State private var reviewTitle = ""
    @State private var sharingWithSeveralTeams = false

    /// Leaving ends a send that is counting down. Say so, because the person already confirmed it.
    private func cancelForLeaving() {
        if countdown != nil {
            let text = "You left before sending, so nothing was sent."
            viewModel.circleSwitchNotice = text
            store.showToast(text, symbol: "xmark.circle", kind: .warning, duration: .seconds(8))
        }
        cancelPending()
    }

    private func cancelPending() {
        countdown?.cancel()
        countdown = nil
        pendingSend = nil
        remaining = 0
        confirming = false
        if scenePhase == .active {
            Task { await viewModel.refreshAfterReview() }
        }
    }

    private func reviewSend(retry: Bool = false, _ send: @escaping @MainActor () async -> Void) {
        guard pendingSend == nil, scenePhase == .active, !viewModel.loadingWorkspace, viewModel.workspaceVerified,
              !viewModel.sending, viewModel.retryingDispatchIDs.isEmpty else { return }
        let tab = viewModel.activeTab
        let scope = viewModel.sendRoutingScope
        let onlineOnly = viewModel.sendOnlineOnly
        let expiry = viewModel.ttlOption
        let policy = viewModel.shieldPolicy
        let space = viewModel.targetSpace
        let screened = viewModel.screenedItemIDs
        let findings = viewModel.verdictsByItemID
        let team = viewModel.activeTeam
        let user = viewModel.localUserID
        let device = viewModel.localDeviceID
        let clips = viewModel.clips
        let selected = viewModel.activeCandidateIDs
        let overrides = viewModel.overriddenSecretIDs
        let routes = viewModel.splitRoutes
        let targets = viewModel.sendSelectedDevicesByUser
        let splitTargets = viewModel.splitSelectedDevicesByUser
        let pins = viewModel.splitDeviceOnlyRoutes
        let note = viewModel.sendNote
        let notes = viewModel.splitNotesByUser
        pendingSend = {
            guard !viewModel.loadingWorkspace, viewModel.workspaceVerified, viewModel.activeTab == tab,
                  viewModel.sendRoutingScope == scope, viewModel.sendOnlineOnly == onlineOnly,
                  viewModel.ttlOption == expiry, viewModel.shieldPolicy == policy, viewModel.targetSpace == space,
                  retry || (!viewModel.screeningShield && viewModel.screenedItemIDs == screened && viewModel.verdictsByItemID == findings),
                  viewModel.activeTeam == team, viewModel.localUserID == user, viewModel.localDeviceID == device,
                  viewModel.clips == clips, viewModel.activeCandidateIDs == selected, viewModel.overriddenSecretIDs == overrides,
                  viewModel.splitRoutes == routes, viewModel.splitDeviceOnlyRoutes == pins,
                  viewModel.sendSelectedDevicesByUser == targets, viewModel.splitSelectedDevicesByUser == splitTargets,
                  viewModel.sendNote == note, viewModel.splitNotesByUser == notes else {
                viewModel.errorMessage = "Selection changed. Review your items and recipients again."
                return
            }
            await send()
        }
        // A short preview can omit a key. Confirm all sends, including retries.
        let name = team?.name ?? "this team"
        if retry {
            reviewTitle = "Retry for the original recipient?"
        } else {
            let summary = viewModel.reviewSummary
            reviewTitle = TeamSendReview.title(clips: summary.clips, names: summary.names, team: name)
        }
        confirming = true
    }

    private func startCountdown() {
        guard pendingSend != nil, countdown == nil else { return }
        confirming = false
        remaining = [5, 10, 15].contains(undoSeconds) ? undoSeconds : 10
        countdown = Task { @MainActor in
            while remaining > 0 {
                do { try await Task.sleep(for: .seconds(1)) } catch { return }
                guard !Task.isCancelled else { return }
                remaining -= 1
            }
            guard !Task.isCancelled else { return }
            guard scenePhase != .background, let send = pendingSend else {
                cancelPending()
                return
            }
            pendingSend = nil
            countdown = nil
            await send()
            await viewModel.refreshAfterReview()
        }
    }

    // Watch clip metadata without keeping another copy of clipboard contents.
    private struct PoolRevision: Equatable {
        struct Clip: Equatable {
            let id: UUID
            let updated: Date
            let cached: Bool
            let expiry: UInt64?

            init(_ item: PasteItem) {
                id = item.id
                updated = item.updatedAt
                cached = item.cached
                expiry = item.expiresAtMs
            }
        }

        let ready: Bool
        let access: WorkspaceSummary.Access?
        let clips: [Clip]
        let codes: [Clip]
    }

    private var poolRevision: PoolRevision {
        PoolRevision(
            ready: store.nativeReady,
            access: store.workspaceSummary?.access,
            clips: store.items.map(PoolRevision.Clip.init),
            codes: store.activeOtps.map(PoolRevision.Clip.init)
        )
    }

    @State private var showingTeam = false

    /// Opens Team in the stack that holds this view. Nil where that stack has no path of its own.
    private let openTeam: (() -> Void)?

    init(initialIDs: [String] = [], openTeam: (() -> Void)? = nil) {
        self.initialIDs = initialIDs
        self.openTeam = openTeam
        _viewModel = StateObject(wrappedValue: TeamDispatchViewModel(initialIDs: initialIDs))
    }

    private var effectiveScheme: ColorScheme {
        appearance.effectiveScheme(for: scheme)
    }

    var body: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 14) {
                headerAndModeCard
                if !viewModel.activeCandidateIDs.isEmpty {
                    Button("Send to several teams", systemImage: "person.3") {
                        sharingWithSeveralTeams = true
                    }
                    .disabled(viewModel.sending || pendingSend != nil || countdown != nil)
                }
                Picker("Undo send", selection: $undoSeconds) {
                    ForEach([5, 10, 15], id: \.self) { seconds in
                        Text("Undo · \(seconds)s").tag(seconds)
                    }
                }
                .pickerStyle(.segmented)

                if let error = viewModel.errorMessage {
                    bannerCard(
                        text: error,
                        symbol: "exclamationmark.triangle.fill",
                        fgToken: "status.danger.fg",
                        bgToken: "signal.roseSub",
                        borderToken: "signal.roseBdr",
                        onDismiss: { viewModel.errorMessage = nil }
                    )
                }

                if let shieldError = viewModel.shieldError {
                    bannerCard(
                        text: shieldError,
                        symbol: "shield.slash.fill",
                        fgToken: "status.danger.fg",
                        bgToken: "signal.roseSub",
                        borderToken: "signal.roseBdr",
                        onDismiss: { viewModel.shieldError = nil }
                    )
                }

                if let notice = viewModel.circleSwitchNotice {
                    bannerCard(
                        text: notice,
                        symbol: "lock.shield.fill",
                        fgToken: "signal.team",
                        bgToken: "signal.teamSub",
                        borderToken: "signal.teamBdr",
                        onDismiss: { viewModel.circleSwitchNotice = nil }
                    )
                }

                if !viewModel.missingInitialIDs.isEmpty {
                    bannerCard(
                        text: "\(viewModel.missingInitialIDs.count) \(viewModel.missingInitialIDs.count == 1 ? "chosen clip is" : "chosen clips are") no longer in your history.",
                        symbol: "info.circle.fill",
                        fgToken: "status.warning.fg",
                        bgToken: "signal.amberSub",
                        borderToken: "signal.amberBdr",
                        onDismiss: { viewModel.missingInitialIDs = [] }
                    )
                }

                if let statusNotice = viewModel.statusNotice {
                    bannerCard(
                        text: statusNotice,
                        symbol: "checkmark.circle.fill",
                        fgToken: "signal.team",
                        bgToken: "signal.teamSub",
                        borderToken: "signal.teamBdr",
                        onDismiss: { viewModel.statusNotice = nil }
                    )
                }

                if viewModel.activeTab != .receipts {
                    shieldAndPolicyCard
                }

                switch viewModel.activeTab {
                case .teamSend:
                    teamSendContent
                case .splitRoute:
                    splitRouteContent
                case .receipts:
                    receiptsAndHistoryContent
                }
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 12)
        }
        .background(UniSyncTokens.color("surface.canvas", effectiveScheme))
        .disabled(pendingSend != nil)
        .safeAreaInset(edge: .bottom) {
            if confirming {
                VStack(spacing: 8) {
                    Text(reviewTitle).font(.headline)
                    Text("Check for codes, keys or private details before sending.").font(.footnote)
                    HStack {
                        Button("Cancel", role: .cancel) { cancelPending() }
                        Spacer()
                        Button("Confirm send") { startCountdown() }
                            .buttonStyle(UniSyncProminentButtonStyle(accent: appearance.accent, schemeOverride: effectiveScheme))
                    }
                }
                .padding()
                .floatingSurface(Rectangle(), scheme: effectiveScheme)
            } else if remaining > 0 {
                HStack {
                    Text("Sending in \(remaining) seconds")
                    Spacer()
                    Button("Undo", role: .cancel) { cancelPending() }
                }
                .padding()
                .floatingSurface(Rectangle(), scheme: effectiveScheme)
            }
        }
        .refreshable {
            if pendingSend == nil { await viewModel.refreshAll() }
        }
        .navigationDestination(isPresented: $showingTeam) { TeamsView().navigationTitle("Team") }
        .task(id: store.teamJoin.requestID) {
            // Someone nearby can answer a request after the person has come back here from Team.
            while store.teamJoin.requestID != nil {
                do { try await Task.sleep(for: .seconds(3)) } catch { return }
                if store.nativeReady { await viewModel.checkPendingJoin(store) { pendingSend != nil } }
            }
        }
        .sheet(isPresented: $sharingWithSeveralTeams) {
            NavigationStack {
                ShareSheetView(ids: viewModel.activeCandidateIDs.compactMap(UUID.init(uuidString:)), destination: .teams,
                               teamSpace: viewModel.targetSpace.rawValue)
            }
                .presentationDetents([.medium, .large])
                .presentationDragIndicator(.visible)
        }
        // Runs again on return from Team, which also picks up a team created or joined there.
        .task(id: poolRevision) {
            viewModel.appeared()
            viewModel.clipAccess = store.nativeReady ? store.workspaceSummary?.access : nil
            // Keep the reviewed draft in place. Native dispatch checks current
            // versions, safety findings and the roster when the timer ends.
            if pendingSend != nil { viewModel.deferPoolRefresh() }
            else { await viewModel.refreshAll() }
        }
        .onChange(of: scenePhase) { _, phase in
            if phase == .active {
                // Coming back from Control Centre must not reload under a running countdown.
                if pendingSend != nil { viewModel.deferPoolRefresh() }
                else { Task { await viewModel.refreshAll() } }
            }
            // Control Centre and alerts only make the app inactive. The countdown keeps running.
            else if phase == .background { cancelForLeaving() }
        }
        .task(id: "\(viewModel.activeTab.rawValue)-\(viewModel.hasActiveReceipts)") {
            guard viewModel.activeTab == .receipts && viewModel.hasActiveReceipts else { return }
            while !Task.isCancelled && viewModel.hasActiveReceipts {
                try? await Task.sleep(for: .seconds(2.5))
                guard !Task.isCancelled else { break }
                await viewModel.refreshReceipts(silent: true)
            }
        }
        .onChange(of: initialIDs) { _, updated in
            Task {
                await viewModel.applyInitialIDs(updated)
            }
        }
        .onChange(of: viewModel.targetSpace) { _, _ in
            viewModel.cancelPendingConfirmations()
            viewModel.overriddenSecretIDs = []
            viewModel.scheduleShieldScreen()
        }
        .onChange(of: viewModel.shieldPolicy) { _, policy in
            if policy == .strict {
                viewModel.overriddenSecretIDs = []
                viewModel.confirmOverrideID = nil
            }
        }
        .onChange(of: viewModel.activeTab) { _, tab in
            if tab == .receipts {
                Task {
                    await viewModel.refreshReceipts(silent: false)
                    await viewModel.refreshHistory(silent: false)
                }
            } else {
                viewModel.scheduleShieldScreen()
            }
        }
        .onChange(of: viewModel.historyDirection) { _, _ in
            viewModel.historyEntries = []
            Task { await viewModel.refreshHistory(silent: false) }
        }
        .onChange(of: viewModel.historyAllTeams) { _, _ in
            viewModel.batches = []
            viewModel.historyEntries = []
            Task {
                await viewModel.refreshReceipts(silent: false)
                await viewModel.refreshHistory(silent: false)
            }
        }
        .onDisappear {
            viewModel.left()
            cancelForLeaving()
            viewModel.cancelPendingConfirmations()
        }
        .sheet(isPresented: $viewModel.showingPoolPicker) {
            splitPoolPickerSheet
        }
        .sensoryFeedback(.selection, trigger: viewModel.hapticSelectionTrigger)
        .sensoryFeedback(.success, trigger: viewModel.hapticSuccessTrigger)
    }

    // MARK: - Header, Team Switcher & Mode Picker

    private var headerAndModeCard: some View {
        SectionCard {
            VStack(alignment: .leading, spacing: 12) {
                HStack(alignment: .center, spacing: 10) {
                    teamCircleSwitcher
                    Spacer(minLength: 8)
                    Button {
                        Task { await viewModel.refreshAll() }
                    } label: {
                        if viewModel.loadingWorkspace {
                            ProgressView()
                                .controlSize(.small)
                                .minimumTouchTarget()
                        } else {
                            Image(systemName: "arrow.clockwise")
                                .font(.subheadline.weight(.semibold))
                                .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                                .frame(minWidth: 36, minHeight: 36)
                                .background(UniSyncTokens.color("surface.overlay", effectiveScheme), in: Circle())
                                .minimumTouchTarget()
                        }
                    }
                    .buttonStyle(.plain)
                    .disabled(viewModel.loadingWorkspace)
                    .accessibilityLabel("Refresh")
                }

                Picker("View", selection: $viewModel.activeTab) {
                    ForEach(TeamDispatchWorkspaceTab.allCases) { tab in
                        Text(tab.title).tag(tab)
                    }
                }
                .pickerStyle(.segmented)
                .accessibilityIdentifier("dispatch.modePicker")

                if !viewModel.pendingOCRClips.isEmpty && viewModel.activeTab != .receipts {
                    HStack(spacing: 8) {
                        Image(systemName: "text.viewfinder")
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(UniSyncTokens.color("signal.amber", effectiveScheme))
                            .accessibilityHidden(true)
                        Text("Still reading text in \(viewModel.pendingOCRClips.count) \(viewModel.pendingOCRClips.count == 1 ? "image" : "images"). Check them yourself before sending.")
                            .font(.caption)
                            .foregroundStyle(UniSyncTokens.color("signal.amber", effectiveScheme))
                    }
                    .padding(.horizontal, 10)
                    .padding(.vertical, 7)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(UniSyncTokens.color("signal.amberSub", effectiveScheme), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                    .overlay(
                        RoundedRectangle(cornerRadius: 8, style: .continuous)
                            .stroke(UniSyncTokens.color("signal.amberBdr", effectiveScheme), lineWidth: 1)
                    )
                }
            }
        }
    }

    @ViewBuilder
    private var teamCircleSwitcher: some View {
        if let activeTeam = viewModel.activeTeam {
            let onlineCount = activeTeam.onlineMemberCount(excludingLocalUserID: viewModel.localUserID)
            Menu {
                ForEach(viewModel.teams) { team in
                    Button {
                        viewModel.selectTeam(team.id)
                    } label: {
                        let memberOnline = team.onlineMemberCount(excludingLocalUserID: viewModel.localUserID)
                        Label(
                            "\(team.monogram) · \(team.name) (\(memberOnline) online)",
                            systemImage: team.id == activeTeam.id ? "checkmark" : "person.3"
                        )
                    }
                }
            } label: {
                HStack(spacing: 8) {
                    Text(activeTeam.monogram)
                        .font(.system(.caption, design: .monospaced).weight(.semibold))
                        .foregroundStyle(UniSyncTokens.color("signal.teamInk", effectiveScheme))
                        .padding(.horizontal, 7)
                        .padding(.vertical, 4)
                        .background(UniSyncTokens.color("signal.team", effectiveScheme), in: RoundedRectangle(cornerRadius: 8, style: .continuous))

                    VStack(alignment: .leading, spacing: 1) {
                        Text(activeTeam.name)
                            .font(.subheadline.weight(.semibold))
                            .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                            .lineLimit(1)
                        Text("\(viewModel.recipients.count) \(viewModel.recipients.count == 1 ? "teammate" : "teammates") · \(onlineCount) online")
                            .font(.caption.monospacedDigit())
                            .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                    }

                    Image(systemName: "chevron.up.chevron.down")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(UniSyncTokens.color("signal.team", effectiveScheme))
                }
                .padding(.horizontal, 10)
                .padding(.vertical, 7)
                .frame(minHeight: 44)
                .background(UniSyncTokens.color("signal.teamSub", effectiveScheme), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                .overlay(
                    RoundedRectangle(cornerRadius: 8, style: .continuous)
                        .stroke(UniSyncTokens.color("signal.teamBdr", effectiveScheme), lineWidth: 1)
                )
            }
            .accessibilityLabel("Team \(activeTeam.name), \(onlineCount) teammates online")
        } else if !viewModel.teams.isEmpty {
            Menu("Choose team") {
                ForEach(viewModel.teams) { team in
                    Button(team.name) { viewModel.selectTeam(team.id) }
                }
            }
            .disabled(viewModel.loadingWorkspace || viewModel.sending)
        } else {
            HStack(spacing: 8) {
                Image(systemName: "person.3.sequence")
                    .foregroundStyle(UniSyncTokens.color("status.warning.fg", effectiveScheme))
                VStack(alignment: .leading, spacing: 2) {
                    Text("No team yet")
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                    Text("Create or join a team to send clips.")
                        .font(.caption)
                        .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                    // Pushed on this stack, so Back returns to the clips already chosen.
                    Button("Create or join a team") {
                        if let openTeam { openTeam() } else { showingTeam = true }
                    }
                        .font(.subheadline.weight(.semibold))
                        .frame(minHeight: 44)
                        .accessibilityIdentifier("dispatch.createOrJoinTeam")
                }
            }
        }
    }

    // MARK: - 6-Layer Shield Policy & Quarantine Controls

    private var shieldAndPolicyCard: some View {
        SectionCard {
            VStack(alignment: .leading, spacing: 12) {
                HStack(alignment: .center, spacing: 8) {
                    shieldStatusHeaderButton
                    Spacer(minLength: 6)
                    if viewModel.screeningShield {
                        ProgressView()
                            .controlSize(.small)
                    }
                }

                if viewModel.shieldExpanded && !viewModel.quarantinedShieldClips.isEmpty {
                    shieldQuarantineDrawer
                }

                if viewModel.hasActiveSecretOverride {
                    activeOverridesStrip
                }

                Divider()
                    .overlay(UniSyncTokens.color("border.subtle", effectiveScheme))

                VStack(alignment: .leading, spacing: 8) {
                    HStack {
                        Text("Sensitive clips")
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                        Spacer()
                        Picker("Sensitive clips", selection: $viewModel.shieldPolicy) {
                            ForEach(TeamDispatchShieldPolicy.allCases) { policy in
                                Text(policy.title).tag(policy)
                            }
                        }
                        .pickerStyle(.menu)
                        .tint(appearance.accent.fg(for: effectiveScheme))
                        .accessibilityIdentifier("dispatch.shieldPolicyPicker")
                    }

                    Text(viewModel.shieldPolicy.subtitle)
                        .font(.caption)
                        .foregroundStyle(UniSyncTokens.color("text.tertiary", effectiveScheme))

                    HStack(spacing: 12) {
                        HStack(spacing: 4) {
                            Text("Space")
                                .font(.caption.weight(.semibold))
                                .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                            Picker("Space", selection: $viewModel.targetSpace) {
                                ForEach(TeamDispatchTargetSpace.allCases) { space in
                                    Text(space.title).tag(space)
                                }
                            }
                            .pickerStyle(.menu)
                            .tint(appearance.accent.fg(for: effectiveScheme))
                            .accessibilityIdentifier("dispatch.targetSpacePicker")
                        }

                        Spacer(minLength: 4)

                        HStack(spacing: 4) {
                            Text("Expires")
                                .font(.caption.weight(.semibold))
                                .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                            if viewModel.hasActiveSecretOverride {
                                UniSyncPill(text: "15 minutes", symbol: "lock.fill", variant: .status("attention"))
                            } else {
                                Picker("Expires", selection: $viewModel.ttlOption) {
                                    ForEach(TeamDispatchTTLOption.allCases) { opt in
                                        Text(opt.label).tag(opt)
                                    }
                                }
                                .pickerStyle(.menu)
                                .tint(appearance.accent.fg(for: effectiveScheme))
                                .accessibilityIdentifier("dispatch.ttlPicker")
                            }
                        }
                    }
                }
            }
        }
    }

    @ViewBuilder
    private var shieldStatusHeaderButton: some View {
        let quarantinedCount = viewModel.quarantinedShieldClips.count
        if quarantinedCount > 0 {
            Button {
                withAnimation(USMotion.accordion(reduceMotion: reduceMotion)) {
                    viewModel.shieldExpanded.toggle()
                    viewModel.confirmOverrideID = nil
                }
            } label: {
                HStack(spacing: 6) {
                    Image(systemName: "exclamationmark.shield.fill")
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(UniSyncTokens.color("signal.amber", effectiveScheme))
                    VStack(alignment: .leading, spacing: 1) {
                        Text("\(viewModel.shieldSummaryBreakdown.isEmpty ? "\(quarantinedCount) Sensitive" : viewModel.shieldSummaryBreakdown) held back")
                            .font(.subheadline.weight(.semibold))
                            .foregroundStyle(UniSyncTokens.color("signal.amber", effectiveScheme))
                        Text(viewModel.shieldExpanded ? "Tap to hide details" : "Tap to review")
                            .font(.caption)
                            .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                    }
                    Spacer(minLength: 4)
                    Image(systemName: viewModel.shieldExpanded ? "chevron.up" : "chevron.down")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(UniSyncTokens.color("signal.amber", effectiveScheme))
                }
                .padding(10)
                .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                .background(UniSyncTokens.color("signal.amberSub", effectiveScheme), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                .overlay(
                    RoundedRectangle(cornerRadius: 8, style: .continuous)
                        .stroke(UniSyncTokens.color("signal.amberBdr", effectiveScheme), lineWidth: 1)
                )
            }
            .buttonStyle(.plain)
            .accessibilityIdentifier("dispatch.shieldToggle")
        } else {
            HStack(spacing: 8) {
                Image(systemName: viewModel.shieldError != nil ? "shield.slash.fill" : "checkmark.shield.fill")
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(
                        viewModel.shieldError != nil
                            ? UniSyncTokens.color("status.danger.fg", effectiveScheme)
                            : UniSyncTokens.color("status.success.fg", effectiveScheme)
                    )
                VStack(alignment: .leading, spacing: 1) {
                    Text(
                        viewModel.activeCandidateIDs.isEmpty
                            ? "Clips are checked before they are sent"
                            : "\(viewModel.screenedItemIDs.count) of \(viewModel.activeCandidateIDs.count) checked"
                    )
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                    if viewModel.hasActiveSecretOverride {
                        Text("\(viewModel.activeOverriddenIDs.count) sensitive included · expires after 15 minutes")
                            .font(.caption)
                            .foregroundStyle(UniSyncTokens.color("signal.amber", effectiveScheme))
                    }
                }
            }
        }
    }

    private var shieldQuarantineDrawer: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text("Check before sending")
                .font(.caption.weight(.semibold))
                .foregroundStyle(UniSyncTokens.color("signal.amber", effectiveScheme))

            ForEach(viewModel.quarantinedShieldClips) { clip in
                let verdict = viewModel.verdictsByItemID[clip.id]
                let primary = verdict?.primaryFinding
                let isPersonal = primary?.isPersonalSpaceGuard == true
                let confirming = viewModel.confirmOverrideID == clip.id
                let canOverride = viewModel.shieldPolicy != .strict && (primary?.overridable ?? true)

                VStack(alignment: .leading, spacing: 6) {
                    HStack(alignment: .top, spacing: 8) {
                        Image(systemName: isPersonal ? "lock.fill" : "exclamationmark.shield.fill")
                            .font(.subheadline)
                            .foregroundStyle(
                                isPersonal
                                    ? UniSyncTokens.color("signal.personal", effectiveScheme)
                                    : UniSyncTokens.color("signal.amber", effectiveScheme)
                            )
                            .accessibilityHidden(true)

                        VStack(alignment: .leading, spacing: 2) {
                            Text(primary?.maskedPreview ?? clip.displayTitle)
                                .font(.system(.footnote, design: .monospaced).weight(.semibold))
                                .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                                .lineLimit(1)
                            Text(primary?.reason ?? "This looks sensitive.")
                                .font(.caption)
                                .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                            HStack(spacing: 6) {
                                UniSyncPill(
                                    text: primary?.label ?? "Sensitive",
                                    variant: isPersonal ? .status("online") : .status("attention")
                                )
                                Text("from \(clip.originDeviceName)")
                                    .font(.caption)
                                    .foregroundStyle(UniSyncTokens.color("text.tertiary", effectiveScheme))
                            }
                        }
                    }

                    HStack(spacing: 8) {
                        if canOverride {
                            Button {
                                viewModel.handleOverrideTap(for: clip.id)
                            } label: {
                                Text(
                                    confirming
                                        ? (isPersonal ? "Yes, share Personal clip" : "Yes, send sensitive clip")
                                        : "Send anyway"
                                )
                                .font(.caption.weight(.semibold))
                                .padding(.horizontal, 10)
                                .frame(minHeight: 44)
                                .foregroundStyle(
                                    confirming
                                        ? UniSyncTokens.color("status.danger.onSolid", effectiveScheme)
                                        : UniSyncTokens.color("signal.amber", effectiveScheme)
                                )
                                .background(
                                    confirming
                                        ? UniSyncTokens.color("status.danger.solid", effectiveScheme)
                                        : UniSyncTokens.color("signal.amberSub", effectiveScheme),
                                    in: RoundedRectangle(cornerRadius: 8, style: .continuous)
                                )
                                .overlay(
                                    RoundedRectangle(cornerRadius: 8, style: .continuous)
                                        .stroke(
                                            confirming
                                                ? UniSyncTokens.color("status.danger.solid", effectiveScheme)
                                                : UniSyncTokens.color("signal.amberBdr", effectiveScheme),
                                            lineWidth: 1
                                        )
                                )
                            }
                            .buttonStyle(.plain)
                        } else {
                            Text("Set to Never send")
                                .font(.caption.weight(.semibold))
                                .foregroundStyle(UniSyncTokens.color("status.danger.fg", effectiveScheme))
                        }

                        Spacer()

                        Button("Remove") {
                            viewModel.removeOfflineClip(clip.id)
                        }
                        .font(.caption.weight(.medium))
                        .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                        .frame(minHeight: 44)
                    }
                }
                .padding(10)
                .background(UniSyncTokens.color("surface.overlay", effectiveScheme), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                .overlay(
                    RoundedRectangle(cornerRadius: 8, style: .continuous)
                        .stroke(UniSyncTokens.color("signal.amberBdr", effectiveScheme), lineWidth: 1)
                )
            }
        }
    }

    // MARK: - Mode 1: Team Send

    private var teamSendContent: some View {
        Group {
            teamSendClipsCard
            if !viewModel.quarantinedOfflineClips.isEmpty {
                offlineQuarantineCard
            }
            teamSendRecipientsCard
            teamSendExecuteCard
        }
    }

    private var teamSendClipsCard: some View {
        SectionCard {
            VStack(alignment: .leading, spacing: 10) {
                HStack {
                    Text("Clips to send (\(viewModel.sendSelectedClipIDs.count))")
                        .font(.headline)
                        .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                    Spacer()
                    Button(
                        viewModel.selectableSendIDs.allSatisfy({ viewModel.sendSelectedClipIDs.contains($0) }) && !viewModel.selectableSendIDs.isEmpty
                            ? "Deselect all"
                            : "Select all (\(viewModel.selectableSendIDs.count))"
                    ) {
                        viewModel.toggleSelectAllVisibleSendClips()
                    }
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(appearance.accent.fg(for: effectiveScheme))
                    .disabled(viewModel.selectableSendIDs.isEmpty)
                }
                if viewModel.hiddenSelectedSendCount > 0 {
                    Text("\(viewModel.sendSelectedClipIDs.count) selected, \(viewModel.hiddenSelectedSendCount) hidden by filter")
                        .font(.caption)
                        .foregroundStyle(UniSyncTokens.color("signal.amber", effectiveScheme))
                        .accessibilityIdentifier("dispatch.hiddenSelection")
                }

                searchField(placeholder: "Filter clips…", text: $viewModel.sendSearch)

                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 6) {
                        ForEach([TeamDispatchPoolFilter.all, .image, .file, .code, .link, .text]) { filter in
                            filterChip(
                                title: filter.title,
                                active: viewModel.sendKindFilter == filter
                            ) {
                                viewModel.sendKindFilter = filter
                            }
                        }
                    }
                }

                if viewModel.clips.isEmpty && !viewModel.workspaceVerified {
                    emptyHintView(
                        symbol: "doc.on.clipboard",
                        title: viewModel.loadingWorkspace ? "Loading clips…" : "Clips couldn’t be checked",
                        subtitle: viewModel.loadingWorkspace ? "Checking your team and clips." : "Refresh to try again."
                    )
                } else if viewModel.filteredSendPool.isEmpty {
                    emptyHintView(
                        symbol: "doc.on.clipboard",
                        title: viewModel.clips.isEmpty ? "No clips available yet" : "No clips match this filter",
                        subtitle: viewModel.clips.isEmpty
                            ? "Copy text, links, images or files in UniSync to send them to your team."
                            : "Try clearing the search query or switching content filter."
                    )
                } else {
                    VStack(spacing: 8) {
                        ForEach(viewModel.filteredSendPool) { clip in
                            let selected = viewModel.sendSelectedClipIDs.contains(clip.id)
                            let verdict = viewModel.verdictsByItemID[clip.id]
                            let isOverridden = viewModel.overriddenSecretIDs.contains(clip.id) && viewModel.shieldPolicy != .strict
                            let isShielded = (verdict?.hasBlockingFinding == true) && !isOverridden

                            Button {
                                viewModel.toggleSendClip(clip.id)
                            } label: {
                                clipSelectionRowContent(
                                    clip: clip,
                                    checked: selected,
                                    isOverridden: isOverridden,
                                    isShielded: isShielded,
                                    showPersonalTag: viewModel.spacesEnabled && clip.isPersonalSpace
                                )
                            }
                            .buttonStyle(.plain)
                            .disabled(!selected && !clip.readyForDispatch)
                            .accessibilityAddTraits(selected ? .isSelected : [])
                        }
                    }
                }
            }
        }
    }

    private var teamSendRecipientsCard: some View {
        SectionCard {
            VStack(alignment: .leading, spacing: 12) {
                HStack {
                    Text("Recipients")
                        .font(.headline)
                        .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                    Spacer()
                    UniSyncPill(
                        text: "\(viewModel.sendTargetMemberCount) \(viewModel.sendTargetMemberCount == 1 ? "member" : "members") · \(viewModel.sendTargetDeviceCount) \(viewModel.sendTargetDeviceCount == 1 ? "device" : "devices")",
                        variant: .accent
                    )
                }

                Picker("Show", selection: $viewModel.sendRoutingScope) {
                    ForEach(TeamSendRoutingScope.allCases) { scope in
                        Text(scope.title).tag(scope)
                    }
                }
                .pickerStyle(.segmented)
                .accessibilityIdentifier("dispatch.sendScopePicker")

                if viewModel.recipients.isEmpty {
                    emptyHintView(
                        symbol: "person.2.slash",
                        title: "No one to send to yet",
                        subtitle: "Invite people to \(viewModel.activeTeam?.name ?? "a team"), or choose another team above."
                    )
                    NavigationLink("Open Team") { TeamsView().navigationTitle("Team") }
                        .buttonStyle(UniSyncProminentButtonStyle(accent: appearance.accent, schemeOverride: effectiveScheme, fullWidth: true))
                        .accessibilityIdentifier("dispatch.openTeam")
                } else if viewModel.sendRoutingScope == .wholeTeam {
                    VStack(alignment: .leading, spacing: 8) {
                        Toggle(isOn: $viewModel.sendOnlineOnly) {
                            VStack(alignment: .leading, spacing: 2) {
                                Text("Online devices only")
                                    .font(.subheadline.weight(.medium))
                                    .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                                Text("When off, offline devices queue and auto-offer on reconnect.")
                                    .font(.caption)
                                    .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                            }
                        }
                        .tint(appearance.accent.solid(for: effectiveScheme))

                        ForEach(viewModel.recipients) { member in
                            let targetCount = viewModel.sendOnlineOnly ? member.onlineDeviceCount : member.devices.count
                            HStack(spacing: 10) {
                                memberAvatar(initials: member.initials, slot: member.colorSlot)
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(member.name)
                                        .font(.subheadline.weight(.semibold))
                                        .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                                    Text("\(member.onlineDeviceCount)/\(member.devices.count) devices online")
                                        .font(.caption.monospacedDigit())
                                        .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                                }
                                Spacer()
                                UniSyncPill(
                                    text: targetCount > 0 ? "\(targetCount) target" : "Skipped",
                                    variant: targetCount > 0 ? .status("online") : .neutral
                                )
                            }
                            .padding(8)
                            .background(UniSyncTokens.color("surface.overlay", effectiveScheme), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                        }
                    }
                } else {
                    VStack(alignment: .leading, spacing: 10) {
                        HStack(spacing: 8) {
                            quickActionPill("All Devices") { viewModel.selectAllIndividualDevices(onlineOnly: false) }
                            quickActionPill("Online only") { viewModel.selectAllIndividualDevices(onlineOnly: true) }
                            quickActionPill("Clear") { viewModel.clearAllIndividualDevices() }
                        }

                        ForEach(viewModel.recipients) { member in
                            let chosen = viewModel.sendSelectedDevicesByUser[member.id] ?? []
                            let allChosen = !member.devices.isEmpty && chosen.count == member.devices.count

                            VStack(alignment: .leading, spacing: 8) {
                                Button {
                                    viewModel.toggleIndividualMember(member)
                                } label: {
                                    HStack(spacing: 10) {
                                        memberAvatar(initials: member.initials, slot: member.colorSlot)
                                        VStack(alignment: .leading, spacing: 2) {
                                            Text(member.name)
                                                .font(.subheadline.weight(.semibold))
                                                .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                                            Text("\(chosen.count)/\(member.devices.count) selected · \(member.onlineDeviceCount) online")
                                                .font(.caption.monospacedDigit())
                                                .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                                        }
                                        Spacer()
                                        Image(systemName: allChosen ? "checkmark.circle.fill" : (chosen.isEmpty ? "circle" : "minus.circle.fill"))
                                            .foregroundStyle(
                                                chosen.isEmpty
                                                    ? UniSyncTokens.color("text.tertiary", effectiveScheme)
                                                    : UniSyncTokens.color("signal.team", effectiveScheme)
                                            )
                                    }
                                    .frame(minHeight: 40)
                                    .contentShape(Rectangle())
                                }
                                .buttonStyle(.plain)

                                if member.devices.isEmpty {
                                    Text("No registered devices")
                                        .font(.caption)
                                        .foregroundStyle(UniSyncTokens.color("text.tertiary", effectiveScheme))
                                } else {
                                    deviceChipsRow(
                                        devices: member.devices,
                                        selectedDeviceIDs: chosen,
                                        onToggle: { devID in
                                            viewModel.toggleIndividualDevice(memberID: member.id, deviceID: devID)
                                        },
                                        onPinChecked: nil
                                    )
                                }
                            }
                            .padding(10)
                            .background(UniSyncTokens.color("surface.overlay", effectiveScheme), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                            .overlay(
                                RoundedRectangle(cornerRadius: 8, style: .continuous)
                                    .stroke(UniSyncTokens.color("border.subtle", effectiveScheme), lineWidth: 1)
                            )
                        }
                    }
                }
            }
        }
    }

    private var teamSendExecuteCard: some View {
        SectionCard {
            VStack(alignment: .leading, spacing: 10) {
                TextField("Optional private note for recipients…", text: $viewModel.sendNote, axis: .vertical)
                    .font(.subheadline)
                    .padding(10)
                    .background(UniSyncTokens.color("surface.overlay", effectiveScheme), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                    .overlay(
                        RoundedRectangle(cornerRadius: 8, style: .continuous)
                            .stroke(UniSyncTokens.color("border.subtle", effectiveScheme), lineWidth: 1)
                    )
                    .disabled(viewModel.sending)

                if let validation = viewModel.sendValidationMessage {
                    Label(validation, systemImage: "info.circle")
                        .font(.caption)
                        .foregroundStyle(UniSyncTokens.color("status.warning.fg", effectiveScheme))
                }

                Button {
                    reviewSend { await viewModel.executeTeamSend() }
                } label: {
                    if viewModel.sending {
                        HStack(spacing: 8) {
                            ProgressView()
                                .tint(appearance.accent.onSolid(for: effectiveScheme))
                            Text("Sending…")
                        }
                        .frame(maxWidth: .infinity)
                    } else {
                        Label(
                            "Send \(viewModel.sendEligibleClipCount) \(viewModel.sendEligibleClipCount == 1 ? "Clip" : "Clips") to \(viewModel.sendTargetDeviceCount) \(viewModel.sendTargetDeviceCount == 1 ? "Device" : "Devices")",
                            systemImage: "paperplane.fill"
                        )
                        .frame(maxWidth: .infinity)
                    }
                }
                .buttonStyle(UniSyncProminentButtonStyle(accent: appearance.accent, schemeOverride: effectiveScheme, fullWidth: true))
                .disabled(!viewModel.canExecuteTeamSend)
                .accessibilityIdentifier("dispatch.sendButton")
            }
        }
    }

    // MARK: - Mode 2: Split & Route (Desktop CD-11 Parity)

    private var splitRouteContent: some View {
        Group {
            splitPoolCard
            if !viewModel.quarantinedOfflineClips.isEmpty {
                offlineQuarantineCard
            }
            splitTeammatesCard
            splitSummaryFooterCard
        }
    }

    private var splitPoolCard: some View {
        SectionCard {
            VStack(alignment: .leading, spacing: 10) {
                HStack {
                    Text("Clips to share out (\(viewModel.splitRoutableClips.count))")
                        .font(.headline)
                        .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                    Spacer()
                    Button {
                        viewModel.showingPoolPicker = true
                    } label: {
                        Label("Choose clips", systemImage: "plus.circle")
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(appearance.accent.fg(for: effectiveScheme))
                    }
                    .buttonStyle(.plain)
                }

                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 6) {
                        filterChip(
                            title: "Unassigned (\(viewModel.splitUnassignedClips.count))",
                            active: viewModel.splitPoolFilter == .unassigned
                        ) { viewModel.splitPoolFilter = .unassigned }
                        filterChip(
                            title: "All (\(viewModel.splitRoutableClips.count))",
                            active: viewModel.splitPoolFilter == .all
                        ) { viewModel.splitPoolFilter = .all }
                        ForEach([TeamDispatchPoolFilter.image, .file, .code, .link, .text]) { filter in
                            filterChip(
                                title: filter.title,
                                active: viewModel.splitPoolFilter == filter
                            ) { viewModel.splitPoolFilter = filter }
                        }
                    }
                }

                HStack(spacing: 8) {
                    searchField(placeholder: "Filter staged clips…", text: $viewModel.splitPoolSearch)
                    Button(
                        viewModel.visibleSplitPool.allSatisfy({ viewModel.splitCheckedIDs.contains($0.id) }) && !viewModel.visibleSplitPool.isEmpty
                            ? "Clear"
                            : "Select (\(viewModel.visibleSplitPool.count))"
                    ) {
                        viewModel.toggleSelectAllVisibleSplitPool()
                    }
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(appearance.accent.fg(for: effectiveScheme))
                    .buttonStyle(MinimumTargetButtonStyle())
                    .disabled(viewModel.visibleSplitPool.isEmpty)
                }

                if let peekID = viewModel.peekUserID,
                   let peekMember = viewModel.recipients.first(where: { $0.id == peekID }) {
                    let count = viewModel.splitRoutableClips.filter { (viewModel.splitRoutes[$0.id] ?? []).contains(peekID) }.count
                    HStack(spacing: 8) {
                        Text("Peeking \(peekMember.name)'s \(count) assigned \(count == 1 ? "clip" : "clips") (selection unchanged)")
                            .font(.caption)
                            .foregroundStyle(UniSyncTokens.color("signal.team", effectiveScheme))
                        Spacer()
                        Button("Show all") {
                            viewModel.peekUserID = nil
                        }
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                    }
                    .padding(.horizontal, 10)
                    .padding(.vertical, 7)
                    .background(UniSyncTokens.color("signal.teamSub", effectiveScheme), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                    .overlay(
                        RoundedRectangle(cornerRadius: 8, style: .continuous)
                            .stroke(UniSyncTokens.color("signal.teamBdr", effectiveScheme), lineWidth: 1)
                    )
                }

                if viewModel.visibleSplitPool.isEmpty {
                    if viewModel.splitPoolFilter == .unassigned && viewModel.splitUnassignedClips.isEmpty && !viewModel.splitRoutableClips.isEmpty {
                        HStack(spacing: 8) {
                            Image(systemName: "checkmark.circle.fill")
                                .foregroundStyle(UniSyncTokens.color("status.success.fg", effectiveScheme))
                            Text("All \(viewModel.splitRoutableClips.count) clips have a recipient. Choose Show all to review them, or tap Send all below.")
                                .font(.caption)
                                .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                        }
                        .padding(.vertical, 6)
                    } else {
                        emptyHintView(
                            symbol: "tray",
                            title: "No clips in this view",
                            subtitle: "Tap Choose clips to add some, or clear your filter."
                        )
                    }
                } else {
                    VStack(spacing: 8) {
                        ForEach(viewModel.visibleSplitPool) { clip in
                            splitPoolClipRow(clip)
                        }
                    }
                }
            }
        }
    }

    private func splitPoolClipRow(_ clip: TeamDispatchClip) -> some View {
        let checked = viewModel.splitCheckedIDs.contains(clip.id)
        let assignedUsers = viewModel.splitRoutes[clip.id] ?? []
        let isOverridden = viewModel.overriddenSecretIDs.contains(clip.id) && viewModel.shieldPolicy != .strict
        let isPeeked = viewModel.peekUserID.map { assignedUsers.contains($0) } ?? false
        let isDimmed = viewModel.peekUserID != nil && !isPeeked

        return VStack(alignment: .leading, spacing: 6) {
            Button {
                viewModel.toggleSplitChecked(clip.id)
            } label: {
                clipSelectionRowContent(
                    clip: clip,
                    checked: checked,
                    isOverridden: isOverridden,
                    isShielded: false,
                    showPersonalTag: viewModel.spacesEnabled && clip.isPersonalSpace
                )
            }
            .buttonStyle(.plain)

            HStack(spacing: 6) {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 5) {
                        ForEach(assignedUsers, id: \.self) { userID in
                            if let member = viewModel.recipients.first(where: { $0.id == userID }) {
                                let pinnedDevID = viewModel.splitDeviceOnlyRoutes[clip.id]?[userID]
                                let pinnedDev = pinnedDevID.flatMap { did in member.devices.first { $0.id == did } }
                                let tint = UniSyncTokens.color(TeamDispatchWireCodec.slotTokenName(member.colorSlot), effectiveScheme)
                                HStack(spacing: 4) {
                                    Text(
                                        pinnedDev.map { "\(member.initials)·\($0.name.split(separator: " ").first.map(String.init) ?? $0.name)" }
                                            ?? member.initials
                                    )
                                    .font(.system(.caption, design: .monospaced).weight(.semibold))
                                    Button {
                                        viewModel.unrouteClip(clipID: clip.id, memberID: userID)
                                    } label: {
                                        Image(systemName: "xmark")
                                            .font(.caption.weight(.semibold))
                                    }
                                    .buttonStyle(.plain)
                                    .accessibilityLabel("Remove \(member.name)")
                                }
                                .foregroundStyle(tint)
                                .padding(.horizontal, 7)
                                .padding(.vertical, 3)
                                .background(tint.opacity(0.14), in: Capsule())
                                .overlay(Capsule().stroke(tint.opacity(0.45), lineWidth: 1))
                            }
                        }

                        Button {
                            withAnimation(USMotion.spring(reduceMotion: reduceMotion)) {
                                viewModel.openOverlapClipID = viewModel.openOverlapClipID == clip.id ? nil : clip.id
                            }
                        } label: {
                            HStack(spacing: 3) {
                                Image(systemName: viewModel.openOverlapClipID == clip.id ? "xmark" : "plus")
                                    .font(.caption.weight(.semibold))
                                if assignedUsers.isEmpty {
                                    Text("Route")
                                        .font(.caption.weight(.semibold))
                                }
                            }
                            .foregroundStyle(UniSyncTokens.color("signal.team", effectiveScheme))
                            .padding(.horizontal, 8)
                            .padding(.vertical, 4)
                            .background(UniSyncTokens.color("signal.teamSub", effectiveScheme), in: Capsule())
                        }
                        .buttonStyle(.plain)
                        .accessibilityLabel("Toggle recipients for \(clip.displayTitle)")
                    }
                }
            }

            if viewModel.openOverlapClipID == clip.id && !viewModel.recipients.isEmpty {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 6) {
                        ForEach(viewModel.recipients) { member in
                            let active = assignedUsers.contains(member.id)
                            Button {
                                viewModel.toggleClipRoute(clipID: clip.id, memberID: member.id)
                            } label: {
                                HStack(spacing: 4) {
                                    if active {
                                        Image(systemName: "checkmark")
                                            .font(.caption.weight(.semibold))
                                    }
                                    Text(member.initials)
                                        .font(.system(.caption, design: .monospaced).weight(.semibold))
                                    Text(member.firstName)
                                        .font(.caption)
                                }
                                .foregroundStyle(
                                    active
                                        ? UniSyncTokens.color("signal.teamInk", effectiveScheme)
                                        : UniSyncTokens.color("text.primary", effectiveScheme)
                                )
                                .padding(.horizontal, 9)
                                .padding(.vertical, 5)
                                .background(
                                    active
                                        ? UniSyncTokens.color("signal.team", effectiveScheme)
                                        : UniSyncTokens.color("surface.overlay", effectiveScheme),
                                    in: Capsule()
                                )
                                .overlay(
                                    Capsule().stroke(
                                        active
                                            ? UniSyncTokens.color("signal.team", effectiveScheme)
                                            : UniSyncTokens.color("border.default", effectiveScheme),
                                        lineWidth: 1
                                    )
                                )
                            }
                            .buttonStyle(.plain)
                        }
                    }
                }
                .padding(.top, 2)
            }
        }
        .padding(8)
        .background(
            isPeeked
                ? UniSyncTokens.color("signal.teamSub", effectiveScheme)
                : UniSyncTokens.color("surface.overlay", effectiveScheme),
            in: RoundedRectangle(cornerRadius: 8, style: .continuous)
        )
        .overlay(
            RoundedRectangle(cornerRadius: 8, style: .continuous)
                .stroke(
                    isPeeked
                        ? UniSyncTokens.color("signal.teamBdr", effectiveScheme)
                        : (checked ? appearance.accent.color("border", for: effectiveScheme) : UniSyncTokens.color("border.subtle", effectiveScheme)),
                    lineWidth: isPeeked || checked ? 1.5 : 1
                )
        )
        .opacity(isDimmed ? 0.42 : 1.0)
    }

    private var splitTeammatesCard: some View {
        SectionCard {
            VStack(alignment: .leading, spacing: 10) {
                HStack {
                    Text("Teammates (\(viewModel.recipients.count))")
                        .font(.headline)
                        .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                    Spacer()
                    Text("Tap name to peek")
                        .font(.caption)
                        .foregroundStyle(UniSyncTokens.color("text.tertiary", effectiveScheme))
                }

                if viewModel.recipients.isEmpty {
                    emptyHintView(
                        symbol: "person.3",
                        title: "No teammates available",
                        subtitle: "Create or join a team to send different clips to each person."
                    )
                } else {
                    ForEach(viewModel.recipients) { member in
                        splitTeammateRowCard(member)
                    }
                }
            }
        }
    }

    private func splitTeammateRowCard(_ member: TeamDispatchMember) -> some View {
        let assigned = viewModel.splitRoutableClips.filter { (viewModel.splitRoutes[$0.id] ?? []).contains(member.id) }
        let totalBytes = assigned.reduce(Int64(0)) { $0 + $1.totalSizeBytes }
        let isPeeking = viewModel.peekUserID == member.id
        let selectedDevs = viewModel.splitSelectedDevicesByUser[member.id] ?? []
        let noteBinding = Binding<String>(
            get: { viewModel.splitNotesByUser[member.id] ?? "" },
            set: { viewModel.splitNotesByUser[member.id] = $0 }
        )

        return VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 10) {
                Button {
                    viewModel.peekUserID = isPeeking ? nil : member.id
                } label: {
                    HStack(spacing: 8) {
                        memberAvatar(initials: member.initials, slot: member.colorSlot)
                        VStack(alignment: .leading, spacing: 2) {
                            HStack(spacing: 5) {
                                Text(member.name)
                                    .font(.subheadline.weight(.semibold))
                                    .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                                    .lineLimit(1)
                                if let role = member.role {
                                    Text(role.uppercased())
                                        .font(.system(.caption, design: .monospaced))
                                        .foregroundStyle(UniSyncTokens.color("text.tertiary", effectiveScheme))
                                }
                            }
                            Text(
                                "\(assigned.count) \(assigned.count == 1 ? "clip" : "clips")"
                                    + (totalBytes > 0 ? " · \(TeamDispatchWireCodec.formatBytes(totalBytes))" : "")
                                    + (member.fingerprintShort.map { " · \($0)" } ?? "")
                            )
                            .font(.caption.monospacedDigit())
                            .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                        }
                    }
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)

                Spacer(minLength: 6)

                if !viewModel.splitCheckedIDs.isEmpty {
                    Button {
                        viewModel.assignCheckedClips(to: member.id)
                    } label: {
                        Text("+ Add \(viewModel.splitCheckedIDs.count)")
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(UniSyncTokens.color("signal.teamInk", effectiveScheme))
                            .padding(.horizontal, 10)
                            .frame(minHeight: 44)
                            .background(UniSyncTokens.color("signal.team", effectiveScheme), in: Capsule())
                    }
                    .buttonStyle(.plain)
                } else if !viewModel.splitUnassignedClips.isEmpty {
                    Button {
                        viewModel.assignRemainingUnassigned(to: member.id)
                    } label: {
                        Text("+ Rest (\(viewModel.splitUnassignedClips.count))")
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                            .padding(.horizontal, 10)
                            .frame(minHeight: 44)
                            .background(UniSyncTokens.color("surface.raised", effectiveScheme), in: Capsule())
                            .overlay(Capsule().stroke(UniSyncTokens.color("border.default", effectiveScheme), lineWidth: 1))
                    }
                    .buttonStyle(.plain)
                } else if !assigned.isEmpty {
                    UniSyncPill(text: "Ready", symbol: "checkmark", variant: .status("online"))
                }
            }

            if !member.devices.isEmpty {
                deviceChipsRow(
                    devices: member.devices,
                    selectedDeviceIDs: selectedDevs,
                    onToggle: { devID in
                        viewModel.toggleSplitDevice(memberID: member.id, deviceID: devID)
                    },
                    onPinChecked: viewModel.splitCheckedIDs.isEmpty ? nil : { devID in
                        viewModel.assignCheckedClips(to: member.id, pinnedDeviceID: devID)
                    }
                )
            }

            if selectedDevs.isEmpty && assigned.contains(where: { viewModel.splitDeviceOnlyRoutes[$0.id]?[member.id] == nil }) {
                Label("Select at least one device to deliver \(member.firstName)'s assigned clips.", systemImage: "exclamationmark.triangle")
                    .font(.caption)
                    .foregroundStyle(UniSyncTokens.color("status.warning.fg", effectiveScheme))
            }

            TextField("Private note for \(member.firstName)…", text: noteBinding)
                .font(.caption)
                .padding(.horizontal, 10)
                .padding(.vertical, 8)
                .background(UniSyncTokens.color("surface.raised", effectiveScheme), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                .overlay(
                    RoundedRectangle(cornerRadius: 8, style: .continuous)
                        .stroke(UniSyncTokens.color("border.subtle", effectiveScheme), lineWidth: 1)
                )
                .disabled(viewModel.sending)
        }
        .padding(10)
        .background(
            isPeeking
                ? UniSyncTokens.color("signal.teamSub", effectiveScheme)
                : UniSyncTokens.color("surface.overlay", effectiveScheme),
            in: RoundedRectangle(cornerRadius: 12, style: .continuous)
        )
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .stroke(
                    isPeeking
                        ? UniSyncTokens.color("signal.teamBdr", effectiveScheme)
                        : UniSyncTokens.color("border.subtle", effectiveScheme),
                    lineWidth: isPeeking ? 1.5 : 1
                )
        )
    }

    private var splitSummaryFooterCard: some View {
        let totals = viewModel.splitDispatchTotals
        return SectionCard {
            VStack(alignment: .leading, spacing: 10) {
                Text(
                    "\(viewModel.splitRoutedCount)/\(viewModel.splitRoutableClips.count) routed"
                        + (viewModel.splitOverlapCount > 0 ? " (\(viewModel.splitOverlapCount) overlapping)" : "")
                        + " · \(totals.activeMembers) \(totals.activeMembers == 1 ? "teammate" : "teammates")"
                        + " · \(totals.totalDevices) \(totals.totalDevices == 1 ? "device" : "devices")"
                )
                .font(.system(.caption, design: .monospaced))
                .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))

                if let validation = viewModel.splitValidationMessage {
                    Label(validation, systemImage: "info.circle")
                        .font(.caption)
                        .foregroundStyle(UniSyncTokens.color("status.warning.fg", effectiveScheme))
                }

                HStack(spacing: 10) {
                    Button("Clear choices") {
                        viewModel.clearSplitRoutes()
                    }
                    .buttonStyle(UniSyncSecondaryButtonStyle(schemeOverride: effectiveScheme))
                    .disabled(!viewModel.hasSplitAssignments || viewModel.sending)

                    Button {
                        reviewSend { await viewModel.executeSplitRoute() }
                    } label: {
                        if viewModel.sending {
                            HStack(spacing: 8) {
                                ProgressView()
                                    .tint(appearance.accent.onSolid(for: effectiveScheme))
                                Text("Sending…")
                            }
                            .frame(maxWidth: .infinity)
                        } else {
                            Label(
                                "Send all (\(totals.totalDevices) \(totals.totalDevices == 1 ? "Device" : "Devices"))",
                                systemImage: "arrow.triangle.branch"
                            )
                            .frame(maxWidth: .infinity)
                        }
                    }
                    .buttonStyle(UniSyncProminentButtonStyle(accent: appearance.accent, schemeOverride: effectiveScheme, fullWidth: true))
                    .disabled(!viewModel.canExecuteSplitRoute)
                    .accessibilityIdentifier("dispatch.beamAllButton")
                }
            }
        }
    }

    // MARK: - Mode 3: Real Receipts Matrix & Dispatch History

    private var receiptsAndHistoryContent: some View {
        Group {
            liveBatchReceiptsSection
            dispatchHistoryLedgerSection
        }
    }

    private var liveBatchReceiptsSection: some View {
        SectionCard {
            VStack(alignment: .leading, spacing: 12) {
                HStack {
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Delivery status")
                            .font(.headline)
                            .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                        Text("Each person sees only the clips you send to them.")
                            .font(.caption)
                            .foregroundStyle(UniSyncTokens.color("text.tertiary", effectiveScheme))
                    }
                    Spacer()
                    Button {
                        Task { await viewModel.refreshReceipts(silent: false) }
                    } label: {
                        if viewModel.loadingReceipts {
                            ProgressView().controlSize(.small)
                        } else {
                            Image(systemName: "arrow.clockwise")
                                .font(.caption.weight(.semibold))
                                .foregroundStyle(appearance.accent.fg(for: effectiveScheme))
                        }
                    }
                    .buttonStyle(MinimumTargetButtonStyle())
                    .accessibilityLabel("Refresh")
                }

                if viewModel.batches.count > 1 {
                    ScrollView(.horizontal, showsIndicators: false) {
                        HStack(spacing: 6) {
                            ForEach(viewModel.batches) { batch in
                                let selected = batch.batchID == viewModel.activeBatch?.batchID
                                filterChip(
                                    title: "\(String(batch.batchID.prefix(6))) · \(batch.progressPercent)%",
                                    active: selected
                                ) {
                                    viewModel.selectedBatchID = batch.batchID
                                }
                            }
                        }
                    }
                }

                if let batch = viewModel.activeBatch {
                    VStack(alignment: .leading, spacing: 10) {
                        HStack(spacing: 8) {
                            Text(batch.teamCircleName)
                                .font(.subheadline.weight(.semibold))
                                .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                            UniSyncPill(
                                text: "Keep for \(TeamDispatchTTLOption.label(forSeconds: batch.ttlSecs))",
                                variant: .neutral
                            )
                            Spacer()
                            Text("\(batch.progressPercent)%")
                                .font(.system(.caption, design: .monospaced).weight(.semibold))
                                .foregroundStyle(UniSyncTokens.color("signal.team", effectiveScheme))
                        }

                        ProgressView(value: Double(batch.progressPercent), total: 100.0)
                            .tint(UniSyncTokens.color("signal.team", effectiveScheme))

                        HStack {
                            Text("\(batch.activeDevices) of \(batch.totalDevices) \(batch.totalDevices == 1 ? "device" : "devices") active")
                                .font(.caption.monospacedDigit())
                                .foregroundStyle(UniSyncTokens.color("text.tertiary", effectiveScheme))
                            Spacer()
                            Text(TeamDispatchWireCodec.formatTimestampMs(batch.createdAtMs))
                                .font(.caption)
                                .foregroundStyle(UniSyncTokens.color("text.tertiary", effectiveScheme))
                        }

                        if !batch.excludedItemIDs.isEmpty {
                            HStack(spacing: 6) {
                                Image(systemName: "exclamationmark.shield.fill")
                                    .font(.caption)
                                    .foregroundStyle(UniSyncTokens.color("signal.amber", effectiveScheme))
                                Text("\(batch.excludedItemIDs.count) sensitive \(batch.excludedItemIDs.count == 1 ? "clip was" : "clips were") left out.")
                                    .font(.caption)
                                    .foregroundStyle(UniSyncTokens.color("signal.amber", effectiveScheme))
                            }
                        }

                        ForEach(groupedDeviceReceipts(for: batch)) { group in
                            VStack(alignment: .leading, spacing: 8) {
                                HStack(spacing: 8) {
                                    memberAvatar(initials: group.initials, slot: group.slot)
                                    VStack(alignment: .leading, spacing: 1) {
                                        Text(group.name)
                                            .font(.subheadline.weight(.semibold))
                                            .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                                        Text("\(group.devices.count) target \(group.devices.count == 1 ? "device" : "devices")")
                                            .font(.caption)
                                            .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                                    }
                                }

                                ForEach(group.devices) { dv in
                                    deviceReceiptRow(dv, batchTTLSecs: batch.ttlSecs)
                                }
                            }
                            .padding(10)
                            .background(UniSyncTokens.color("surface.overlay", effectiveScheme), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                            .overlay(
                                RoundedRectangle(cornerRadius: 8, style: .continuous)
                                    .stroke(UniSyncTokens.color("border.subtle", effectiveScheme), lineWidth: 1)
                            )
                        }
                    }
                } else {
                    emptyHintView(
                        symbol: "checkmark.seal",
                        title: "Nothing sent yet",
                        subtitle: "Clips you send to your team appear here with their delivery status."
                    )
                }
            }
        }
    }

    private func deviceReceiptRow(_ dv: TeamDispatchDeviceReceipt, batchTTLSecs: Int) -> some View {
        let isCancelling = viewModel.cancellingDispatchIDs.contains(dv.dispatchID)
        let isRetrying = viewModel.retryingDispatchIDs.contains(dv.dispatchID)

        return VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 8) {
                Circle()
                    .fill(UniSyncTokens.color(dv.state.dotToken, effectiveScheme))
                    .frame(width: 6, height: 6)
                    .accessibilityHidden(true)
                Image(systemName: dv.platformSymbol)
                    .font(.caption)
                    .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                Text(dv.recipientDeviceName)
                    .font(.footnote.weight(.semibold))
                    .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                    .lineLimit(1)
                Spacer()
                Text("\(dv.itemCount) \(dv.itemCount == 1 ? "item" : "items")")
                    .font(.caption.monospacedDigit())
                    .foregroundStyle(UniSyncTokens.color("text.tertiary", effectiveScheme))
            }

            wireStateSummary(
                state: dv.state,
                itemCount: dv.itemCount,
                acceptedItemCount: dv.acceptedItemCount,
                transferredBytes: dv.transferredBytes,
                totalBytes: dv.totalBytes,
                blake3Receipt: dv.blake3Receipt,
                error: dv.error
            )

            HStack(spacing: 8) {
                Text("Updated \(TeamDispatchWireCodec.formatTimestampMs(dv.updatedAtMs))")
                    .font(.caption)
                    .foregroundStyle(UniSyncTokens.color("text.tertiary", effectiveScheme))

                Spacer()

                if dv.cancellable {
                    Button {
                        Task { await viewModel.cancelDispatch(dv.dispatchID) }
                    } label: {
                        if isCancelling {
                            ProgressView().controlSize(.mini)
                        } else {
                            Text("Cancel")
                                .font(.caption.weight(.semibold))
                        }
                    }
                    .foregroundStyle(UniSyncTokens.color("status.danger.fg", effectiveScheme))
                    .padding(.horizontal, 10)
                    .background(UniSyncTokens.color("signal.roseSub", effectiveScheme), in: Capsule())
                    .overlay(Capsule().stroke(UniSyncTokens.color("signal.roseBdr", effectiveScheme), lineWidth: 1))
                    .buttonStyle(MinimumTargetButtonStyle())
                    .disabled(isCancelling)
                    .accessibilityIdentifier("dispatch.cancel.\(dv.dispatchID)")
                }

                if dv.retryable {
                    Button {
                        reviewSend(retry: true) { await viewModel.retryDispatch(dv.dispatchID, ttlSecs: batchTTLSecs) }
                    } label: {
                        if isRetrying {
                            ProgressView().controlSize(.mini)
                        } else {
                            Label("Retry", systemImage: "arrow.clockwise")
                                .font(.caption.weight(.semibold))
                        }
                    }
                    .foregroundStyle(UniSyncTokens.color("signal.team", effectiveScheme))
                    .padding(.horizontal, 10)
                    .background(UniSyncTokens.color("signal.teamSub", effectiveScheme), in: Capsule())
                    .overlay(Capsule().stroke(UniSyncTokens.color("signal.teamBdr", effectiveScheme), lineWidth: 1))
                    .buttonStyle(MinimumTargetButtonStyle())
                    .disabled(isRetrying || viewModel.sending || viewModel.loadingWorkspace || !viewModel.workspaceVerified)
                    .accessibilityIdentifier("dispatch.retry.\(dv.dispatchID)")
                }
            }
        }
        .padding(9)
        .background(UniSyncTokens.color("surface.raised", effectiveScheme), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 8, style: .continuous)
                .stroke(UniSyncTokens.color("border.subtle", effectiveScheme), lineWidth: 1)
        )
    }

    private var dispatchHistoryLedgerSection: some View {
        SectionCard {
            VStack(alignment: .leading, spacing: 10) {
                HStack {
                    Text("History")
                        .font(.headline)
                        .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                    Spacer()
                    Toggle("All teams", isOn: $viewModel.historyAllTeams)
                        .labelsHidden()
                        .tint(appearance.accent.solid(for: effectiveScheme))
                        .accessibilityLabel("Show history across all teams")
                    Text("All teams")
                        .font(.caption)
                        .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                }

                Picker("Show", selection: $viewModel.historyDirection) {
                    ForEach(TeamDispatchHistoryDirection.allCases) { dir in
                        Text(dir.title).tag(dir)
                    }
                }
                .pickerStyle(.segmented)

                if viewModel.loadingHistory && viewModel.historyEntries.isEmpty {
                    HStack(spacing: 8) {
                        ProgressView()
                        Text("Loading history…")
                            .font(.caption)
                            .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                    }
                    .padding(.vertical, 8)
                } else if viewModel.historyEntries.isEmpty {
                    emptyHintView(
                        symbol: "clock.arrow.circlepath",
                        title: "No history yet",
                        subtitle: "Everything you send or receive with a team appears here."
                    )
                } else {
                    VStack(spacing: 8) {
                        ForEach(viewModel.historyEntries) { entry in
                            historyEntryRow(entry)
                        }
                    }
                }
            }
        }
    }

    private func historyEntryRow(_ entry: TeamDispatchHistoryEntry) -> some View {
        let expanded = viewModel.expandedHistoryIDs.contains(entry.dispatchID)
        let isCancelling = viewModel.cancellingDispatchIDs.contains(entry.dispatchID)
        let isRetrying = viewModel.retryingDispatchIDs.contains(entry.dispatchID)

        return VStack(alignment: .leading, spacing: 6) {
            HStack(alignment: .top, spacing: 8) {
                VStack(alignment: .leading, spacing: 2) {
                    HStack(spacing: 6) {
                        UniSyncPill(
                            text: entry.isOutgoing ? "Sent" : "Received",
                            symbol: entry.isOutgoing ? "arrow.up.right" : "arrow.down.left",
                            variant: entry.isOutgoing ? .accent : .neutral
                        )
                        Text(entry.isOutgoing ? entry.recipientUserName : entry.senderUserName)
                            .font(.subheadline.weight(.semibold))
                            .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                            .lineLimit(1)
                    }
                    Text(
                        "\(entry.teamCircleName) · "
                            + (entry.isOutgoing ? entry.recipientDeviceName : entry.senderDeviceName)
                            + " · \(entry.itemCount) \(entry.itemCount == 1 ? "item" : "items")"
                            + (entry.totalBytes > 0 ? " · \(TeamDispatchWireCodec.formatBytes(entry.totalBytes))" : "")
                    )
                    .font(.caption)
                    .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                }
                Spacer()
                Text(TeamDispatchWireCodec.formatTimestampMs(entry.createdAtMs))
                    .font(.caption)
                    .foregroundStyle(UniSyncTokens.color("text.tertiary", effectiveScheme))
            }

            wireStateSummary(
                state: entry.state,
                itemCount: entry.itemCount,
                acceptedItemCount: entry.acceptedItemCount,
                transferredBytes: entry.transferredBytes,
                totalBytes: entry.totalBytes,
                blake3Receipt: entry.blake3Receipt,
                error: entry.error
            )

            if let note = entry.note, !note.isEmpty {
                Text("Note: \"\(note)\"")
                    .font(.caption)
                    .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
            }

            HStack(spacing: 8) {
                if !entry.items.isEmpty {
                    Button {
                        if expanded {
                            viewModel.expandedHistoryIDs.remove(entry.dispatchID)
                        } else {
                            viewModel.expandedHistoryIDs.insert(entry.dispatchID)
                        }
                    } label: {
                        Label(
                            expanded ? "Hide items" : "Items (\(entry.items.count))",
                            systemImage: expanded ? "chevron.up" : "chevron.down"
                        )
                        .font(.caption.weight(.medium))
                        .foregroundStyle(appearance.accent.fg(for: effectiveScheme))
                    }
                    .buttonStyle(MinimumTargetButtonStyle())
                }

                Spacer()

                if entry.cancellable {
                    Button {
                        Task { await viewModel.cancelDispatch(entry.dispatchID) }
                    } label: {
                        if isCancelling {
                            ProgressView().controlSize(.mini)
                        } else {
                            Text("Cancel")
                                .font(.caption.weight(.semibold))
                        }
                    }
                    .foregroundStyle(UniSyncTokens.color("status.danger.fg", effectiveScheme))
                    .padding(.horizontal, 10)
                    .background(UniSyncTokens.color("signal.roseSub", effectiveScheme), in: Capsule())
                    .buttonStyle(MinimumTargetButtonStyle())
                    .disabled(isCancelling)
                }

                if entry.retryable && entry.isOutgoing {
                    Button {
                        reviewSend(retry: true) { await viewModel.retryDispatch(entry.dispatchID) }
                    } label: {
                        if isRetrying {
                            ProgressView().controlSize(.mini)
                        } else {
                            Label("Retry", systemImage: "arrow.clockwise")
                                .font(.caption.weight(.semibold))
                        }
                    }
                    .foregroundStyle(UniSyncTokens.color("signal.team", effectiveScheme))
                    .padding(.horizontal, 10)
                    .background(UniSyncTokens.color("signal.teamSub", effectiveScheme), in: Capsule())
                    .buttonStyle(MinimumTargetButtonStyle())
                    .disabled(isRetrying || viewModel.sending || viewModel.loadingWorkspace || !viewModel.workspaceVerified)
                }
            }

            if expanded && !entry.items.isEmpty {
                VStack(alignment: .leading, spacing: 4) {
                    ForEach(entry.items) { item in
                        HStack(spacing: 6) {
                            Text(item.senderOverriddenSecret ? "Sensitive item" : item.titlePreview)
                                .font(.caption)
                                .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                                .lineLimit(1)
                            if item.senderOverriddenSecret {
                                UniSyncPill(text: "SECRET", variant: .status("attention"))
                            }
                            Spacer()
                            Text(item.decision.capitalized)
                                .font(.caption.monospacedDigit())
                                .foregroundStyle(UniSyncTokens.color("text.tertiary", effectiveScheme))
                        }
                    }
                }
                .padding(8)
                .background(UniSyncTokens.color("surface.raised", effectiveScheme), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
            }
        }
        .padding(10)
        .background(UniSyncTokens.color("surface.overlay", effectiveScheme), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 8, style: .continuous)
                .stroke(UniSyncTokens.color("border.subtle", effectiveScheme), lineWidth: 1)
        )
    }

    // MARK: - Offline Quarantine Drawer & Pool Picker Sheet

    private var offlineQuarantineCard: some View {
        SectionCard {
            VStack(alignment: .leading, spacing: 8) {
                Button {
                    withAnimation(USMotion.accordion(reduceMotion: reduceMotion)) {
                        viewModel.offlineDrawerExpanded.toggle()
                    }
                } label: {
                    HStack {
                        Image(systemName: "wifi.slash")
                            .foregroundStyle(UniSyncTokens.color("signal.amber", effectiveScheme))
                        Text("\(viewModel.quarantinedOfflineClips.count) \(viewModel.quarantinedOfflineClips.count == 1 ? "clip" : "clips") requiring download")
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(UniSyncTokens.color("signal.amber", effectiveScheme))
                        Spacer()
                        Image(systemName: viewModel.offlineDrawerExpanded ? "chevron.up" : "chevron.down")
                            .font(.caption)
                            .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                    }
                    .minimumTouchTarget()
                }
                .buttonStyle(.plain)

                if viewModel.offlineDrawerExpanded {
                    Text("Download it in Clips, then refresh.")
                        .font(.caption)
                    ForEach(viewModel.quarantinedOfflineClips) { clip in
                        HStack(spacing: 8) {
                            VStack(alignment: .leading, spacing: 1) {
                                Text(clip.displayTitle)
                                    .font(.caption.weight(.medium))
                                    .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                                    .lineLimit(1)
                                Text("\(clip.originDeviceName) · \(TeamDispatchWireCodec.formatBytes(clip.totalSizeBytes))")
                                    .font(.caption)
                                    .foregroundStyle(UniSyncTokens.color("text.tertiary", effectiveScheme))
                            }
                            Spacer()
                            Button("Remove") {
                                viewModel.removeOfflineClip(clip.id)
                            }
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(UniSyncTokens.color("status.danger.fg", effectiveScheme))
                            .buttonStyle(MinimumTargetButtonStyle())
                        }
                    }
                }
            }
        }
    }

    private var splitPoolPickerSheet: some View {
        VStack(spacing: 0) {
            HStack {
                Text("Choose clips")
                    .font(.headline)
                    .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                Spacer()
                Button("Done") {
                    viewModel.showingPoolPicker = false
                }
                .font(.subheadline.weight(.semibold))
                .foregroundStyle(appearance.accent.fg(for: effectiveScheme))
                .frame(minWidth: 44, minHeight: 44)
            }
            .padding(.horizontal, 16)
            .padding(.top, 12)
            .padding(.bottom, 6)

            Divider()
                .overlay(UniSyncTokens.color("border.subtle", effectiveScheme))

            List {
                ForEach(viewModel.clips) { clip in
                    let staged = viewModel.splitStagedClipIDs.contains(clip.id)
                    Button {
                        viewModel.toggleStagedClip(clip.id)
                    } label: {
                        HStack(spacing: 10) {
                            Image(systemName: staged ? "checkmark.circle.fill" : "circle")
                                .foregroundStyle(
                                    staged
                                        ? appearance.accent.solid(for: effectiveScheme)
                                        : UniSyncTokens.color("text.tertiary", effectiveScheme)
                                )
                            VStack(alignment: .leading, spacing: 2) {
                                Text(clip.displayTitle)
                                    .font(.subheadline.weight(.medium))
                                    .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                                    .lineLimit(2)
                                if !clip.readyForDispatch {
                                    Text("Download it in Clips first").font(.caption)
                                }
                                Text("\(clip.originDeviceName) · \(clip.totalSizeBytes > 0 ? TeamDispatchWireCodec.formatBytes(clip.totalSizeBytes) : clip.primaryType)")
                                    .font(.caption)
                                    .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                            }
                            Spacer()
                        }
                    }
                    .disabled(!staged && !clip.readyForDispatch)
                    .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))
                }
            }
            .scrollContentBackground(.hidden)
        }
        .background(UniSyncTokens.color("surface.canvas", effectiveScheme))
        .presentationDetents([.medium, .large])
        .presentationDragIndicator(.visible)
    }

    private var activeOverridesStrip: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text("Sensitive clips included · this send expires after 15 minutes")
                .font(.caption.weight(.semibold))
                .foregroundStyle(UniSyncTokens.color("signal.amber", effectiveScheme))

            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 6) {
                    ForEach(viewModel.activeOverriddenIDs, id: \.self) { clipID in
                        let title = viewModel.clipByID[clipID]?.displayTitle ?? String(clipID.prefix(8))
                        HStack(spacing: 5) {
                            Text(String(title.prefix(24)))
                                .font(.caption.weight(.medium))
                                .lineLimit(1)
                            Button {
                                viewModel.revokeOverride(for: clipID)
                            } label: {
                                Image(systemName: "xmark.circle.fill")
                                    .font(.caption)
                            }
                            .buttonStyle(.plain)
                            .accessibilityLabel("Don’t send \(title)")
                        }
                        .foregroundStyle(UniSyncTokens.color("signal.amber", effectiveScheme))
                        .padding(.horizontal, 9)
                        .padding(.vertical, 5)
                        .background(UniSyncTokens.color("signal.amberSub", effectiveScheme), in: Capsule())
                        .overlay(Capsule().stroke(UniSyncTokens.color("signal.amberBdr", effectiveScheme), lineWidth: 1))
                    }
                }
            }
        }
    }

    // MARK: - Reusable Building Blocks

    private func clipSelectionRowContent(
        clip: TeamDispatchClip,
        checked: Bool,
        isOverridden: Bool,
        isShielded: Bool,
        showPersonalTag: Bool
    ) -> some View {
        HStack(alignment: .top, spacing: 10) {
            Image(systemName: checked ? "checkmark.circle.fill" : "circle")
                .font(.title3)
                .foregroundStyle(
                    checked
                        ? appearance.accent.solid(for: effectiveScheme)
                        : UniSyncTokens.color("text.tertiary", effectiveScheme)
                )
                .padding(.top, 2)

            clipKindBadge(clip)

            VStack(alignment: .leading, spacing: 3) {
                HStack(spacing: 5) {
                    Text(clip.displayTitle)
                        .font(.subheadline.weight(.medium))
                        .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                        .lineLimit(2)
                        .multilineTextAlignment(.leading)
                    Spacer(minLength: 0)
                }

                HStack(spacing: 5) {
                    Text(
                        (clip.totalSizeBytes > 0 ? TeamDispatchWireCodec.formatBytes(clip.totalSizeBytes) : clip.primaryType)
                            + " · \(clip.originDeviceName)"
                    )
                    .font(.caption.monospacedDigit())
                    .foregroundStyle(UniSyncTokens.color("text.tertiary", effectiveScheme))
                    .lineLimit(1)

                    if !clip.readyForDispatch {
                        UniSyncPill(text: "Download required", symbol: "icloud.and.arrow.down", variant: .status("attention"))
                    }
                }

                if isOverridden || isShielded || showPersonalTag {
                    HStack(spacing: 5) {
                        if isOverridden {
                            UniSyncPill(text: "Sensitive · 15 min", symbol: "exclamationmark.shield", variant: .status("attention"))
                        } else if isShielded {
                            UniSyncPill(text: "Held back", symbol: "lock.shield", variant: .status("attention"))
                        }
                        if showPersonalTag {
                            UniSyncPill(text: "Personal", symbol: "lock.fill", variant: .status("online"))
                        }
                    }
                }
            }
        }
        .padding(10)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(
            checked
                ? appearance.accent.color("subtle", for: effectiveScheme)
                : UniSyncTokens.color("surface.overlay", effectiveScheme),
            in: RoundedRectangle(cornerRadius: 8, style: .continuous)
        )
        .overlay(
            RoundedRectangle(cornerRadius: 8, style: .continuous)
                .stroke(
                    checked
                        ? appearance.accent.color("border", for: effectiveScheme)
                        : UniSyncTokens.color("border.subtle", effectiveScheme),
                    lineWidth: checked ? 1.5 : 1
                )
        )
    }

    @ViewBuilder
    private func clipKindBadge(_ clip: TeamDispatchClip) -> some View {
        if clip.isColor, let hex = clip.colorHex {
            RoundedRectangle(cornerRadius: 8, style: .continuous)
                .fill(Color(hex: hex))
                .frame(width: 28, height: 28)
                .overlay(
                    RoundedRectangle(cornerRadius: 8, style: .continuous)
                        .stroke(UniSyncTokens.color("border.default", effectiveScheme), lineWidth: 1)
                )
        } else {
            Image(systemName: clip.contentTypeSymbol)
                .font(.caption.weight(.semibold))
                .foregroundStyle(UniSyncTokens.color(clip.contentTypeColorToken, effectiveScheme))
                .frame(width: 28, height: 28)
                .background(UniSyncTokens.color("surface.raised", effectiveScheme), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                .overlay(
                    RoundedRectangle(cornerRadius: 8, style: .continuous)
                        .stroke(UniSyncTokens.color("border.subtle", effectiveScheme), lineWidth: 1)
                )
        }
    }

    private func deviceChipsRow(
        devices: [TeamDispatchDevice],
        selectedDeviceIDs: Set<String>,
        onToggle: @escaping (String) -> Void,
        onPinChecked: ((String) -> Void)?
    ) -> some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 6) {
                ForEach(devices) { device in
                    let isSelected = selectedDeviceIDs.contains(device.id)
                    HStack(spacing: 4) {
                        Button {
                            onToggle(device.id)
                        } label: {
                            HStack(spacing: 5) {
                                Image(systemName: isSelected ? "checkmark" : device.platformSymbol)
                                    .font(.caption.weight(.semibold))
                                    .foregroundStyle(
                                        isSelected
                                            ? UniSyncTokens.color("signal.team", effectiveScheme)
                                            : UniSyncTokens.color("text.secondary", effectiveScheme)
                                    )
                                Circle()
                                    .fill(
                                        device.online
                                            ? UniSyncTokens.color("status.success.solid", effectiveScheme)
                                            : UniSyncTokens.color("text.disabled", effectiveScheme)
                                    )
                                    .frame(width: 6, height: 6)
                                Text(device.name)
                                    .font(.caption.weight(isSelected ? .semibold : .regular))
                                    .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                                    .lineLimit(1)
                                Text(device.online ? "Online" : "Offline")
                                    .font(.system(.caption, design: .monospaced))
                                    .foregroundStyle(
                                        device.online
                                            ? UniSyncTokens.color("status.success.fg", effectiveScheme)
                                            : UniSyncTokens.color("text.tertiary", effectiveScheme)
                                    )
                            }
                            .padding(.horizontal, 9)
                            .padding(.vertical, 6)
                            .frame(minHeight: 44)
                        }
                        .buttonStyle(.plain)

                        if let onPinChecked {
                            Button {
                                onPinChecked(device.id)
                            } label: {
                                Image(systemName: "pin.fill")
                                    .font(.caption)
                                    .foregroundStyle(UniSyncTokens.color("signal.team", effectiveScheme))
                                    .padding(.trailing, 8)
                                    .frame(minHeight: 44)
                            }
                            .buttonStyle(.plain)
                            .accessibilityLabel("Route checked clips exclusively to \(device.name)")
                        }
                    }
                    .background(
                        isSelected
                            ? UniSyncTokens.color("signal.teamSub", effectiveScheme)
                            : UniSyncTokens.color("surface.raised", effectiveScheme),
                        in: Capsule()
                    )
                    .overlay(
                        Capsule().stroke(
                            isSelected
                                ? UniSyncTokens.color("signal.teamBdr", effectiveScheme)
                                : UniSyncTokens.color("border.subtle", effectiveScheme),
                            lineWidth: 1
                        )
                    )
                }
            }
        }
    }

    @ViewBuilder
    private func wireStateSummary(
        state: TeamDispatchWireState,
        itemCount: Int,
        acceptedItemCount: Int,
        transferredBytes: Int64,
        totalBytes: Int64,
        blake3Receipt: String?,
        error: String?
    ) -> some View {
        switch state {
        case .queuedOffline:
            Label("Waiting · sends when they’re online", systemImage: state.symbol)
                .font(.system(.caption, design: .monospaced))
                .foregroundStyle(UniSyncTokens.color("signal.amber", effectiveScheme))
        case .offering:
            Label("Asking them to accept \(itemCount) \(itemCount == 1 ? "item" : "items")…", systemImage: state.symbol)
                .font(.system(.caption, design: .monospaced))
                .foregroundStyle(UniSyncTokens.color("signal.team", effectiveScheme))
        case .awaitingConsent:
            Label("Waiting for them to accept · \(itemCount) \(itemCount == 1 ? "item" : "items")", systemImage: state.symbol)
                .font(.system(.caption, design: .monospaced))
                .foregroundStyle(UniSyncTokens.color("signal.amber", effectiveScheme))
        case .streaming:
            let ratio = totalBytes > 0 ? min(1.0, max(0.0, Double(transferredBytes) / Double(totalBytes))) : 0.0
            VStack(alignment: .leading, spacing: 4) {
                ProgressView(value: ratio)
                    .tint(UniSyncTokens.color("signal.team", effectiveScheme))
                Text(
                    "\(Int((ratio * 100).rounded()))% · \(TeamDispatchWireCodec.formatBytes(transferredBytes)) / \(TeamDispatchWireCodec.formatBytes(totalBytes))"
                )
                .font(.system(.caption, design: .monospaced))
                .foregroundStyle(UniSyncTokens.color("signal.team", effectiveScheme))
            }
        case .acceptedVerified:
            let blakeSuffix = blake3Receipt == nil ? "" : " · Verified"
            Label("Accepted \(acceptedItemCount)/\(itemCount)\(blakeSuffix)", systemImage: state.symbol)
                .font(.system(.caption, design: .monospaced).weight(.semibold))
                .foregroundStyle(UniSyncTokens.color("status.success.fg", effectiveScheme))
        case .declined:
            Label("Declined by recipient", systemImage: state.symbol)
                .font(.system(.caption, design: .monospaced))
                .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
        case .failed:
            Label("Failed\(error.map { " · \($0)" } ?? "")", systemImage: state.symbol)
                .font(.system(.caption, design: .monospaced))
                .foregroundStyle(UniSyncTokens.color("status.danger.fg", effectiveScheme))
        case .cancelled:
            Label("Cancelled\(error.map { " · \($0)" } ?? "")", systemImage: state.symbol)
                .font(.system(.caption, design: .monospaced))
                .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
        }
    }

    private struct ReceiptUserGroup: Identifiable {
        let userID: String
        let name: String
        let initials: String
        let slot: Int
        let devices: [TeamDispatchDeviceReceipt]
        var id: String { userID }
    }

    private func groupedDeviceReceipts(for batch: TeamDispatchBatchReceipt) -> [ReceiptUserGroup] {
        var order: [String] = []
        var grouped: [String: (name: String, initials: String, slot: Int, devices: [TeamDispatchDeviceReceipt])] = [:]
        for dv in batch.deviceReceipts {
            if var existing = grouped[dv.recipientUserID] {
                existing.devices.append(dv)
                grouped[dv.recipientUserID] = existing
            } else {
                let member = viewModel.recipients.first { $0.id == dv.recipientUserID }
                let slot = member?.colorSlot ?? TeamDispatchWireCodec.deterministicSlot(for: dv.recipientUserID, fallbackIndex: order.count)
                order.append(dv.recipientUserID)
                grouped[dv.recipientUserID] = (
                    name: dv.recipientUserName,
                    initials: dv.recipientInitials,
                    slot: slot,
                    devices: [dv]
                )
            }
        }
        return order.compactMap { uid in
            guard let item = grouped[uid] else { return nil }
            return ReceiptUserGroup(userID: uid, name: item.name, initials: item.initials, slot: item.slot, devices: item.devices)
        }
    }

    private func memberAvatar(initials: String, slot: Int) -> some View {
        let tint = UniSyncTokens.color(TeamDispatchWireCodec.slotTokenName(slot), effectiveScheme)
        return Text(initials)
            .font(.system(.caption, design: .monospaced).weight(.semibold))
            .foregroundStyle(tint)
            .frame(width: 32, height: 32)
            .background(tint.opacity(0.16), in: Circle())
            .overlay(Circle().stroke(tint.opacity(0.45), lineWidth: 1))
    }

    private func searchField(placeholder: String, text: Binding<String>) -> some View {
        HStack(spacing: 6) {
            Image(systemName: "magnifyingglass")
                .font(.caption)
                .foregroundStyle(UniSyncTokens.color("text.tertiary", effectiveScheme))
            TextField(placeholder, text: text)
                .font(.subheadline)
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
            if !text.wrappedValue.isEmpty {
                Button {
                    text.wrappedValue = ""
                } label: {
                    Image(systemName: "xmark.circle.fill")
                        .font(.caption)
                        .foregroundStyle(UniSyncTokens.color("text.tertiary", effectiveScheme))
                }
                .buttonStyle(MinimumTargetButtonStyle())
                .accessibilityLabel("Clear search")
            }
        }
        .padding(.horizontal, 10)
        .frame(minHeight: 44)
        .background(UniSyncTokens.color("surface.overlay", effectiveScheme), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 8, style: .continuous)
                .stroke(UniSyncTokens.color("border.subtle", effectiveScheme), lineWidth: 1)
        )
    }

    private func filterChip(title: String, active: Bool, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Text(title)
                .font(.caption.weight(active ? .semibold : .medium))
                .foregroundStyle(
                    active
                        ? appearance.accent.onSolid(for: effectiveScheme)
                        : UniSyncTokens.color("text.secondary", effectiveScheme)
                )
                .padding(.horizontal, 10)
                .padding(.vertical, 6)
                .background(
                    active
                        ? appearance.accent.solid(for: effectiveScheme)
                        : UniSyncTokens.color("surface.overlay", effectiveScheme),
                    in: Capsule()
                )
                .overlay(
                    Capsule().stroke(
                        active
                            ? appearance.accent.solid(for: effectiveScheme)
                            : UniSyncTokens.color("border.subtle", effectiveScheme),
                        lineWidth: 1
                    )
                )
        }
        .buttonStyle(.plain)
    }

    private func quickActionPill(_ title: String, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Text(title)
                .font(.caption.weight(.semibold))
                .foregroundStyle(appearance.accent.fg(for: effectiveScheme))
                .padding(.horizontal, 10)
                .padding(.vertical, 6)
                .background(appearance.accent.color("subtle", for: effectiveScheme), in: Capsule())
                .overlay(Capsule().stroke(appearance.accent.color("border", for: effectiveScheme), lineWidth: 1))
        }
        .buttonStyle(.plain)
    }

    private func bannerCard(
        text: String,
        symbol: String,
        fgToken: String,
        bgToken: String,
        borderToken: String,
        onDismiss: @escaping () -> Void
    ) -> some View {
        HStack(alignment: .top, spacing: 8) {
            Image(systemName: symbol)
                .font(.subheadline.weight(.semibold))
                .foregroundStyle(UniSyncTokens.color(fgToken, effectiveScheme))
            Text(text)
                .font(.caption)
                .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                .frame(maxWidth: .infinity, alignment: .leading)
            Button(action: onDismiss) {
                Image(systemName: "xmark")
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                    .minimumTouchTarget()
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Dismiss message")
        }
        .padding(12)
        .background(UniSyncTokens.color(bgToken, effectiveScheme), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .stroke(UniSyncTokens.color(borderToken, effectiveScheme), lineWidth: 1)
        )
    }

    private func emptyHintView(symbol: String, title: String, subtitle: String) -> some View {
        VStack(spacing: 6) {
            Image(systemName: symbol)
                .font(.title3)
                .foregroundStyle(UniSyncTokens.color("text.tertiary", effectiveScheme))
            Text(title)
                .font(.subheadline.weight(.semibold))
                .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
            Text(subtitle)
                .font(.caption)
                .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                .multilineTextAlignment(.center)
        }
        .frame(maxWidth: .infinity)
        .padding(.vertical, 16)
        .padding(.horizontal, 10)
    }
}
