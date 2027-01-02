import Combine
import Foundation

/// Main-actor async transport matching `@MainActor MobileWorkspace.request(_:_:)`.
///
/// Keeping `[String: Any]` isolated to `@MainActor` preserves strict Swift 6 concurrency
/// without cross-actor non-Sendable transfers while letting unit tests inject synthetic fakes.
public typealias CopiedStackTransport = @MainActor (_ operation: String, _ args: [String: Any]) async throws -> [String: Any]

/// Canonical `stack.*` operation identifiers shared across Rust, Android, and iOS.
public enum CopiedStackOperation: String, CaseIterable, Sendable {
    case state = "stack.state"
    case load = "stack.load"
    case enqueue = "stack.enqueue"
    case remove = "stack.remove"
    case reorder = "stack.reorder"
    case reverse = "stack.reverse"
    case setMode = "stack.set_mode"
    case pasteNext = "stack.paste_next"
    case validate = "stack.validate"
    case ack = "stack.ack"
    case peek = "stack.peek"
    case join = "stack.join"
    case undo = "stack.undo"
    case redo = "stack.redo"
    case clear = "stack.clear"
    case lock = "stack.lock"
    case prune = "stack.prune"
}

/// Queue consumption order for sequential paste.
public enum CopiedStackMode: String, CaseIterable, Codable, Identifiable, Equatable, Hashable, Sendable {
    case fifo = "fifo"
    case lifo = "lifo"

    public var id: String { rawValue }

    public var title: String {
        switch self {
        case .fifo: "Oldest first"
        case .lifo: "Newest first"
        }
    }

    public var subtitle: String {
        switch self {
        case .fifo: "Copies clips in the order you added them"
        case .lifo: "Copies the last clip you added first"
        }
    }

    public var flipped: CopiedStackMode {
        switch self {
        case .fifo: .lifo
        case .lifo: .fifo
        }
    }
}

/// Relative reorder targets accepted by `stack.reorder`.
public enum CopiedStackReorderDirection: String, CaseIterable, Codable, Equatable, Hashable, Sendable {
    case up = "up"
    case down = "down"
    case top = "top"
    case bottom = "bottom"
    case next = "next"
}

/// Action outcome emitted by `stack.enqueue`.
public enum CopiedStackEnqueueAction: String, Codable, Equatable, Hashable, Sendable {
    case enqueued = "enqueued"
    case dequeued = "dequeued"
    case alreadyQueued = "already_queued"
    case rejectedMissing = "rejected_missing"
    case rejectedExpiredOtp = "rejected_expired_otp"
    case rejectedWorkSafe = "rejected_work_safe"
}

/// Separators offered for `"Paste / Copy All Joined"` parity with desktop `CopiedStack.tsx`.
public enum CopiedStackJoinSeparator: String, CaseIterable, Identifiable, Sendable {
    case newline = "\n"
    case tab = "\t"
    case commaSpace = ", "
    case space = " "

    public var id: String { rawValue }

    public var title: String {
        switch self {
        case .newline: "New line (\\n)"
        case .tab: "Tab (\\t)"
        case .commaSpace: "Comma (, )"
        case .space: "Space"
        }
    }
}

/// Typed protocol and bridge errors surfaced by `CopiedStackController`.
public enum CopiedStackError: LocalizedError, Equatable, Sendable {
    case locked(String)
    case invalidOperation(String)
    case invalidArguments(String)
    case storage(String)
    case invalidResponse(String)
    case transport(String)

    public var isLocked: Bool {
        if case .locked = self { return true }
        return false
    }

    public var errorDescription: String? {
        switch self {
        case .locked(let message):
            return message.isEmpty ? "Copied Stack is locked." : message
        case .invalidOperation(let message):
            return message.isEmpty ? "Unsupported Copied Stack operation." : message
        case .invalidArguments(let message):
            return message.isEmpty ? "Invalid Copied Stack request." : message
        case .storage(let message):
            return message.isEmpty ? "Clipboard storage error." : message
        case .invalidResponse(let message):
            return message.isEmpty ? "Unexpected Copied Stack response." : message
        case .transport(let message):
            return message.isEmpty ? "Copied Stack request failed." : message
        }
    }

    /// Parses structured Rust FFI error strings (`"<code>: <message>"`) into typed errors.
    public static func from(_ error: Error) -> CopiedStackError {
        if let typed = error as? CopiedStackError {
            return typed
        }
        let raw = error.localizedDescription.trimmingCharacters(in: .whitespacesAndNewlines)
        if let parsed = parseWireMessage(raw) {
            return parsed
        }
        return .transport(raw.isEmpty ? "Copied Stack request failed." : raw)
    }

    public static func parseWireMessage(_ raw: String) -> CopiedStackError? {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }
        if let colonIndex = trimmed.firstIndex(of: ":") {
            let code = trimmed[..<colonIndex].trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            let detail = trimmed[trimmed.index(after: colonIndex)...].trimmingCharacters(in: .whitespacesAndNewlines)
            switch code {
            case "stack_locked":
                return .locked(detail)
            case "invalid_op":
                return .invalidOperation(detail)
            case "invalid_args":
                return .invalidArguments(detail)
            case "storage_error":
                return .storage(detail)
            default:
                break
            }
        }
        let lower = trimmed.lowercased()
        if lower.contains("stack_locked:") {
            let detail = trimmed.components(separatedBy: "stack_locked:").last?
                .trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            return .locked(detail)
        }
        return nil
    }
}

/// Ephemeral, live-resolved queue item matching `StackItem` in the shared `stack.*` contract.
///
/// The queue itself retains only clip IDs and ephemeral session-scoped entry IDs; display
/// previews are resolved live on demand by the engine and cleared immediately when locked.
public struct CopiedStackItem: Identifiable, Codable, Equatable, Hashable, Sendable {
    public let entryId: String
    public let clipId: String
    public let position: Int
    public let isNext: Bool
    public let enqueuedAtMs: Int64
    public let available: Bool
    public let stale: Bool
    public let workSafeHidden: Bool
    public let primaryType: String
    public let previewText: String
    public let fileName: String?
    public let originDeviceName: String
    public let sourceAppName: String?
    public let isCodeSnippet: Bool
    public let codeLanguage: String?
    public let isPinned: Bool
    public let isOtp: Bool
    public let isExpired: Bool
    public let expiresAtMs: Int64?
    public let totalSizeBytes: Int64

    public var id: String { entryId }

    public var clipUUID: UUID? { UUID(uuidString: clipId) }

    public var normalizedClipId: String { CopiedStackCodec.normalizeClipID(clipId) }

    /// Only a live clip can tell us whether the user has revealed this particular code.
    public var fallbackTitle: String {
        if isOtp { return "••• •••" }
        if let fileName, !fileName.isEmpty { return fileName }
        let cleaned = previewText.replacingOccurrences(of: "\n", with: " ↵ ").trimmingCharacters(in: .whitespacesAndNewlines)
        return cleaned.isEmpty ? displayTypeTitle : cleaned
    }

    public var isTextLike: Bool {
        switch primaryType {
        case "Text", "Url", "Html", "Rtf", "Color":
            return true
        default:
            return false
        }
    }

    public var displayTypeTitle: String {
        if isOtp { return "Verification code" }
        if isCodeSnippet {
            if let lang = codeLanguage?.trimmingCharacters(in: .whitespacesAndNewlines), !lang.isEmpty {
                return lang.uppercased()
            }
            return "Code"
        }
        switch primaryType {
        case "Url": return "Link"
        case "Html", "Rtf": return "Rich text"
        case "Image": return "Image"
        case "File": return "File"
        case "Color": return "Color"
        case "Text": return "Text"
        default: return "Clip"
        }
    }

    public var symbolName: String {
        if stale { return "exclamationmark.triangle" }
        if workSafeHidden { return "lock.fill" }
        if isOtp { return "key.fill" }
        if isCodeSnippet { return "chevron.left.forwardslash.chevron.right" }
        switch primaryType {
        case "Url": return "globe"
        case "Html", "Rtf": return "textformat"
        case "Image": return "photo"
        case "File": return "doc"
        case "Color": return "paintpalette"
        default: return "text.alignleft"
        }
    }

    public var contentTypeColorToken: String {
        if isOtp { return "contentType.otp" }
        if isCodeSnippet { return "contentType.code" }
        switch primaryType {
        case "Url": return "contentType.url"
        case "Html": return "contentType.html"
        case "Rtf": return "contentType.rtf"
        case "Image": return "contentType.image"
        case "File": return "contentType.file"
        case "Color": return "contentType.color"
        default: return "contentType.text"
        }
    }

    enum CodingKeys: String, CodingKey {
        case entryId = "entry_id"
        case clipId = "clip_id"
        case position
        case isNext = "is_next"
        case enqueuedAtMs = "enqueued_at_ms"
        case available
        case stale
        case workSafeHidden = "work_safe_hidden"
        case primaryType = "primary_type"
        case previewText = "preview_text"
        case fileName = "file_name"
        case originDeviceName = "origin_device_name"
        case sourceAppName = "source_app_name"
        case isCodeSnippet = "is_code_snippet"
        case codeLanguage = "code_language"
        case isPinned = "is_pinned"
        case isOtp = "is_otp"
        case isExpired = "is_expired"
        case expiresAtMs = "expires_at_ms"
        case totalSizeBytes = "total_size_bytes"
    }

    public init(
        entryId: String,
        clipId: String,
        position: Int,
        isNext: Bool,
        enqueuedAtMs: Int64,
        available: Bool = true,
        stale: Bool = false,
        workSafeHidden: Bool = false,
        primaryType: String = "Text",
        previewText: String = "",
        fileName: String? = nil,
        originDeviceName: String = "This device",
        sourceAppName: String? = nil,
        isCodeSnippet: Bool = false,
        codeLanguage: String? = nil,
        isPinned: Bool = false,
        isOtp: Bool = false,
        isExpired: Bool = false,
        expiresAtMs: Int64? = nil,
        totalSizeBytes: Int64 = 0
    ) {
        self.entryId = entryId
        self.clipId = clipId
        self.position = position
        self.isNext = isNext
        self.enqueuedAtMs = enqueuedAtMs
        self.available = available
        self.stale = stale
        self.workSafeHidden = workSafeHidden
        self.primaryType = primaryType
        self.previewText = previewText
        self.fileName = fileName
        self.originDeviceName = originDeviceName
        self.sourceAppName = sourceAppName
        self.isCodeSnippet = isCodeSnippet
        self.codeLanguage = codeLanguage
        self.isPinned = isPinned
        self.isOtp = isOtp
        self.isExpired = isExpired
        self.expiresAtMs = expiresAtMs
        self.totalSizeBytes = totalSizeBytes
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        self.entryId = try c.decode(String.self, forKey: .entryId)
        self.clipId = try c.decode(String.self, forKey: .clipId)
        self.position = try c.decodeIfPresent(Int.self, forKey: .position) ?? 0
        self.isNext = try c.decodeIfPresent(Bool.self, forKey: .isNext) ?? false
        self.enqueuedAtMs = try c.decodeIfPresent(Int64.self, forKey: .enqueuedAtMs) ?? 0
        self.available = try c.decodeIfPresent(Bool.self, forKey: .available) ?? true
        self.stale = try c.decodeIfPresent(Bool.self, forKey: .stale) ?? false
        self.workSafeHidden = try c.decodeIfPresent(Bool.self, forKey: .workSafeHidden) ?? false
        self.primaryType = try c.decodeIfPresent(String.self, forKey: .primaryType) ?? "Unknown"
        self.previewText = try c.decodeIfPresent(String.self, forKey: .previewText) ?? ""
        self.fileName = try c.decodeIfPresent(String.self, forKey: .fileName)
        self.originDeviceName = try c.decodeIfPresent(String.self, forKey: .originDeviceName) ?? ""
        self.sourceAppName = try c.decodeIfPresent(String.self, forKey: .sourceAppName)
        self.isCodeSnippet = try c.decodeIfPresent(Bool.self, forKey: .isCodeSnippet) ?? false
        self.codeLanguage = try c.decodeIfPresent(String.self, forKey: .codeLanguage)
        self.isPinned = try c.decodeIfPresent(Bool.self, forKey: .isPinned) ?? false
        self.isOtp = try c.decodeIfPresent(Bool.self, forKey: .isOtp) ?? false
        self.isExpired = try c.decodeIfPresent(Bool.self, forKey: .isExpired) ?? false
        self.expiresAtMs = try c.decodeIfPresent(Int64.self, forKey: .expiresAtMs)
        self.totalSizeBytes = try c.decodeIfPresent(Int64.self, forKey: .totalSizeBytes) ?? 0
    }
}

/// Complete point-in-time snapshot matching `StackState` in the shared `stack.*` contract.
public struct CopiedStackState: Codable, Equatable, Sendable {
    public let sessionId: String
    public let armed: Bool
    public let locked: Bool
    public let lockReason: String?
    public let workSafe: Bool
    public let mode: CopiedStackMode
    public let keepItems: Bool
    public let count: Int
    public let cursorIndex: Int
    public let stagedCount: Int
    public let staleCount: Int
    public let items: [CopiedStackItem]
    public let nextItem: CopiedStackItem?
    public let lastStaged: CopiedStackItem?
    public let lastStagedAtMs: Int64?
    public let canUndo: Bool
    public let canRedo: Bool
    public let undoDepth: Int
    public let redoDepth: Int
    public let undoLabel: String?

    public static let empty = CopiedStackState(
        sessionId: "",
        armed: false,
        locked: false,
        lockReason: nil,
        workSafe: false,
        mode: .fifo,
        keepItems: false,
        count: 0,
        cursorIndex: 0,
        stagedCount: 0,
        staleCount: 0,
        items: [],
        nextItem: nil,
        lastStaged: nil,
        lastStagedAtMs: nil,
        canUndo: false,
        canRedo: false,
        undoDepth: 0,
        redoDepth: 0,
        undoLabel: nil
    )

    /// Defense-in-depth lock redaction: guarantees zero items, counts, previews, or undo state remain in memory while locked.
    public func redactedIfLocked() -> CopiedStackState {
        guard locked else { return self }
        return CopiedStackState(
            sessionId: sessionId,
            armed: false,
            locked: true,
            lockReason: lockReason,
            workSafe: workSafe,
            mode: mode,
            keepItems: keepItems,
            count: 0,
            cursorIndex: 0,
            stagedCount: 0,
            staleCount: 0,
            items: [],
            nextItem: nil,
            lastStaged: nil,
            lastStagedAtMs: nil,
            canUndo: false,
            canRedo: false,
            undoDepth: 0,
            redoDepth: 0,
            undoLabel: nil
        )
    }

    public static func lockedSnapshot(
        sessionId: String = "",
        reason: String? = nil,
        workSafe: Bool = false,
        mode: CopiedStackMode = .fifo,
        keepItems: Bool = false
    ) -> CopiedStackState {
        CopiedStackState(
            sessionId: sessionId,
            armed: false,
            locked: true,
            lockReason: reason,
            workSafe: workSafe,
            mode: mode,
            keepItems: keepItems,
            count: 0,
            cursorIndex: 0,
            stagedCount: 0,
            staleCount: 0,
            items: [],
            nextItem: nil,
            lastStaged: nil,
            lastStagedAtMs: nil,
            canUndo: false,
            canRedo: false,
            undoDepth: 0,
            redoDepth: 0,
            undoLabel: nil
        )
    }

    public var formattedUndoAction: String {
        switch undoLabel {
        case "enqueue": return "Undo add"
        case "load": return "Undo load"
        case "remove": return "Undo remove"
        case "reorder": return "Undo reorder"
        case "reverse": return "Undo reverse"
        case "set_mode": return "Undo mode"
        case "paste_next": return "Undo copy"
        case "clear": return "Undo clear"
        case "join": return "Undo join"
        case "prune": return "Undo clean-up"
        default: return "Undo"
        }
    }

    /// Progress fraction (`0...1`) for sequential paste sessions.
    public var progressFraction: Double {
        guard !locked else { return 0 }
        if keepItems {
            guard count > 0 else { return 0 }
            let clampedCursor = min(max(cursorIndex, 0), count - 1)
            return Double(clampedCursor + 1) / Double(count)
        }
        let total = stagedCount + count
        guard total > 0 else { return 0 }
        return min(1.0, max(0.0, Double(stagedCount) / Double(total)))
    }

    enum CodingKeys: String, CodingKey {
        case sessionId = "session_id"
        case armed
        case locked
        case lockReason = "lock_reason"
        case workSafe = "work_safe"
        case mode
        case keepItems = "keep_items"
        case count
        case cursorIndex = "cursor_index"
        case stagedCount = "staged_count"
        case staleCount = "stale_count"
        case items
        case nextItem = "next_item"
        case lastStaged = "last_staged"
        case lastStagedAtMs = "last_staged_at_ms"
        case canUndo = "can_undo"
        case canRedo = "can_redo"
        case undoDepth = "undo_depth"
        case redoDepth = "redo_depth"
        case undoLabel = "undo_label"
    }

    public init(
        sessionId: String,
        armed: Bool,
        locked: Bool,
        lockReason: String?,
        workSafe: Bool,
        mode: CopiedStackMode,
        keepItems: Bool,
        count: Int,
        cursorIndex: Int,
        stagedCount: Int,
        staleCount: Int,
        items: [CopiedStackItem],
        nextItem: CopiedStackItem?,
        lastStaged: CopiedStackItem?,
        lastStagedAtMs: Int64?,
        canUndo: Bool,
        canRedo: Bool,
        undoDepth: Int,
        redoDepth: Int,
        undoLabel: String?
    ) {
        self.sessionId = sessionId
        self.armed = armed
        self.locked = locked
        self.lockReason = lockReason
        self.workSafe = workSafe
        self.mode = mode
        self.keepItems = keepItems
        self.count = count
        self.cursorIndex = cursorIndex
        self.stagedCount = stagedCount
        self.staleCount = staleCount
        self.items = items
        self.nextItem = nextItem
        self.lastStaged = lastStaged
        self.lastStagedAtMs = lastStagedAtMs
        self.canUndo = canUndo
        self.canRedo = canRedo
        self.undoDepth = undoDepth
        self.redoDepth = redoDepth
        self.undoLabel = undoLabel
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        self.sessionId = try c.decode(String.self, forKey: .sessionId)
        self.armed = try c.decodeIfPresent(Bool.self, forKey: .armed) ?? false
        self.locked = try c.decodeIfPresent(Bool.self, forKey: .locked) ?? false
        self.lockReason = try c.decodeIfPresent(String.self, forKey: .lockReason)
        self.workSafe = try c.decodeIfPresent(Bool.self, forKey: .workSafe) ?? false
        self.mode = try c.decodeIfPresent(CopiedStackMode.self, forKey: .mode) ?? .fifo
        self.keepItems = try c.decodeIfPresent(Bool.self, forKey: .keepItems) ?? false
        self.count = try c.decodeIfPresent(Int.self, forKey: .count) ?? 0
        self.cursorIndex = try c.decodeIfPresent(Int.self, forKey: .cursorIndex) ?? 0
        self.stagedCount = try c.decodeIfPresent(Int.self, forKey: .stagedCount) ?? 0
        self.staleCount = try c.decodeIfPresent(Int.self, forKey: .staleCount) ?? 0
        self.items = try c.decodeIfPresent([CopiedStackItem].self, forKey: .items) ?? []
        self.nextItem = try c.decodeIfPresent(CopiedStackItem.self, forKey: .nextItem)
        self.lastStaged = try c.decodeIfPresent(CopiedStackItem.self, forKey: .lastStaged)
        self.lastStagedAtMs = try c.decodeIfPresent(Int64.self, forKey: .lastStagedAtMs)
        self.canUndo = try c.decodeIfPresent(Bool.self, forKey: .canUndo) ?? false
        self.canRedo = try c.decodeIfPresent(Bool.self, forKey: .canRedo) ?? false
        self.undoDepth = try c.decodeIfPresent(Int.self, forKey: .undoDepth) ?? 0
        self.redoDepth = try c.decodeIfPresent(Int.self, forKey: .redoDepth) ?? 0
        self.undoLabel = try c.decodeIfPresent(String.self, forKey: .undoLabel)
    }
}

// MARK: - Operation Response Envelopes

public struct CopiedStackStateResponse: Codable, Equatable, Sendable {
    public let state: CopiedStackState
}

public struct CopiedStackLoadResponse: Codable, Equatable, Sendable {
    public let state: CopiedStackState
    public let loaded: Int
    public let skippedDuplicates: Int
    public let rejectedMissing: Int
    public let rejectedExpiredOtps: Int
    public let rejectedWorkSafe: Int

    enum CodingKeys: String, CodingKey {
        case state
        case loaded
        case skippedDuplicates = "skipped_duplicates"
        case rejectedMissing = "rejected_missing"
        case rejectedExpiredOtps = "rejected_expired_otps"
        case rejectedWorkSafe = "rejected_work_safe"
    }
}

public struct CopiedStackEnqueueResponse: Codable, Equatable, Sendable {
    public let state: CopiedStackState
    public let action: CopiedStackEnqueueAction
    public let entryId: String?

    enum CodingKeys: String, CodingKey {
        case state
        case action
        case entryId = "entry_id"
    }
}

public struct CopiedStackRemoveResponse: Codable, Equatable, Sendable {
    public let state: CopiedStackState
    public let removed: Bool
}

public struct CopiedStackReorderResponse: Codable, Equatable, Sendable {
    public let state: CopiedStackState
    public let moved: Bool
}

public struct CopiedStackReverseResponse: Codable, Equatable, Sendable {
    public let state: CopiedStackState
    public let reversed: Bool
}

public struct CopiedStackPasteNextResponse: Codable, Equatable, Sendable {
    public fileprivate(set) var state: CopiedStackState
    public let staged: CopiedStackItem?
    public let plainTextOnly: Bool
    public let skippedExpiredOtps: Int
    public let skippedStale: Int
    public let skippedWorkSafe: Int
    public let autoDisarmed: Bool
    public let wrapped: Bool

    enum CodingKeys: String, CodingKey {
        case state
        case staged
        case plainTextOnly = "plain_text_only"
        case skippedExpiredOtps = "skipped_expired_otps"
        case skippedStale = "skipped_stale"
        case skippedWorkSafe = "skipped_work_safe"
        case autoDisarmed = "auto_disarmed"
        case wrapped
    }
}

public struct CopiedStackPeekResponse: Codable, Equatable, Sendable {
    public let state: CopiedStackState
    public let nextItem: CopiedStackItem?

    enum CodingKeys: String, CodingKey {
        case state
        case nextItem = "next_item"
    }
}

public struct CopiedStackJoinResponse: Codable, Equatable, Sendable {
    public fileprivate(set) var state: CopiedStackState
    public let joinedText: String
    public let joinedCount: Int
    public let orderedClipIds: [String]
    public let skippedExpiredOtps: Int
    public let skippedStale: Int
    public let skippedNonText: Int
    public let skippedWorkSafe: Int

    enum CodingKeys: String, CodingKey {
        case state
        case joinedText = "joined_text"
        case joinedCount = "joined_count"
        case orderedClipIds = "ordered_clip_ids"
        case skippedExpiredOtps = "skipped_expired_otps"
        case skippedStale = "skipped_stale"
        case skippedNonText = "skipped_non_text"
        case skippedWorkSafe = "skipped_work_safe"
    }
}

public struct CopiedStackUndoResponse: Codable, Equatable, Sendable {
    public let state: CopiedStackState
    public let undone: Bool
    public let action: String?
}

public struct CopiedStackRedoResponse: Codable, Equatable, Sendable {
    public let state: CopiedStackState
    public let redone: Bool
    public let action: String?
}

public struct CopiedStackClearResponse: Codable, Equatable, Sendable {
    public let state: CopiedStackState
    public let clearedCount: Int

    enum CodingKeys: String, CodingKey {
        case state
        case clearedCount = "cleared_count"
    }
}

public struct CopiedStackPruneResponse: Codable, Equatable, Sendable {
    public let state: CopiedStackState
    public let prunedStale: Int
    public let prunedExpiredOtps: Int

    enum CodingKeys: String, CodingKey {
        case state
        case prunedStale = "pruned_stale"
        case prunedExpiredOtps = "pruned_expired_otps"
    }
}

// MARK: - Wire Codec

/// Encodes `stack.*` request dictionaries and decodes JSON-object bridge responses strictly.
public enum CopiedStackCodec {
    /// Normalizes UUID-like clip identifiers to lowercase (matching Rust `uuid::Uuid::to_string()`).
    public static func normalizeClipID(_ raw: String) -> String {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        if let uuid = UUID(uuidString: trimmed) {
            return uuid.uuidString.lowercased()
        }
        return trimmed
    }

    /// Trims, removes empty entries, and deduplicates clip IDs while preserving caller order.
    public static func sanitizeClipIDs(_ rawIDs: [String]) -> [String] {
        var seen = Set<String>()
        var result: [String] = []
        result.reserveCapacity(rawIDs.count)
        for raw in rawIDs {
            let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !trimmed.isEmpty else { continue }
            let normalized = normalizeClipID(trimmed)
            if seen.insert(normalized).inserted {
                result.append(normalized)
            }
        }
        return result
    }

    /// Computes a non-reversible fingerprint for a sanitized clip ID list so idempotent seeding
    /// does not retain raw clip identifiers in controller memory outside the live engine snapshot.
    public static func signatureHash(for clipIDs: [String]) -> UInt64 {
        var hash: UInt64 = 0xcbf29ce484222325
        let prime: UInt64 = 0x100000001b3
        for id in clipIDs {
            for byte in id.utf8 {
                hash ^= UInt64(byte)
                hash = hash &* prime
            }
            hash ^= 0x1f
            hash = hash &* prime
        }
        return hash
    }

    /// Resolves the live `PasteItem` matching a `CopiedStackItem` without caching content inside stack state.
    public static func resolveLiveClip(
        for stackItem: CopiedStackItem,
        in items: [PasteItem],
        activeOtps: [PasteItem] = []
    ) -> PasteItem? {
        guard stackItem.available, !stackItem.stale, !stackItem.workSafeHidden, !stackItem.isExpired else { return nil }
        if let targetUUID = stackItem.clipUUID {
            if let match = items.first(where: { $0.id == targetUUID }) {
                return match
            }
            if let otpMatch = activeOtps.first(where: { $0.id == targetUUID }) {
                return otpMatch
            }
            return nil
        }
        let normalized = stackItem.normalizedClipId
        if let match = items.first(where: { $0.id.uuidString.lowercased() == normalized }) {
            return match
        }
        return activeOtps.first(where: { $0.id.uuidString.lowercased() == normalized })
    }

    public static func encodeStateArgs(pruneStale: Bool = false) -> [String: Any] {
        ["prune_stale": pruneStale]
    }

    public static func encodeLoadArgs(
        clipIDs: [String],
        mode: CopiedStackMode? = nil,
        replace: Bool = true
    ) -> [String: Any] {
        var args: [String: Any] = [
            "clip_ids": sanitizeClipIDs(clipIDs),
            "replace": replace,
        ]
        if let mode {
            args["mode"] = mode.rawValue
        }
        return args
    }

    public static func encodeEnqueueArgs(clipID: String, toggle: Bool = false) -> [String: Any] {
        [
            "clip_id": normalizeClipID(clipID),
            "toggle": toggle,
        ]
    }

    public static func encodeRemoveArgs(entryID: String? = nil, clipID: String? = nil) -> [String: Any] {
        var args: [String: Any] = [:]
        if let entryID, !entryID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            args["entry_id"] = entryID
        } else if let clipID, !clipID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            args["clip_id"] = normalizeClipID(clipID)
        }
        return args
    }

    public static func encodeReorderArgs(
        entryID: String,
        direction: CopiedStackReorderDirection
    ) -> [String: Any] {
        [
            "entry_id": entryID,
            "direction": direction.rawValue,
        ]
    }

    public static func encodeReorderArgs(entryID: String, toIndex: Int) -> [String: Any] {
        [
            "entry_id": entryID,
            "to_index": max(0, toIndex),
        ]
    }

    public static func encodeReorderArgs(fromIndex: Int, toIndex: Int) -> [String: Any] {
        [
            "from_index": max(0, fromIndex),
            "to_index": max(0, toIndex),
        ]
    }

    public static func encodeSetModeArgs(
        mode: CopiedStackMode? = nil,
        flipMode: Bool? = nil,
        keepItems: Bool? = nil,
        armed: Bool? = nil
    ) -> [String: Any] {
        var args: [String: Any] = [:]
        if let mode { args["mode"] = mode.rawValue }
        if let flipMode { args["flip_mode"] = flipMode }
        if let keepItems { args["keep_items"] = keepItems }
        if let armed { args["armed"] = armed }
        return args
    }

    public static func encodePasteNextArgs(
        plainTextOnly: Bool = false,
        entryID: String? = nil
    ) -> [String: Any] {
        var args: [String: Any] = ["plain_text_only": plainTextOnly]
        if let entryID { args["entry_id"] = entryID }
        return args
    }

    public static func encodeJoinArgs(
        separator: String = "\n",
        clear: Bool = true
    ) -> [String: Any] {
        [
            "separator": separator,
            "clear": clear,
        ]
    }

    public static func encodeClearArgs(resetSession: Bool = false) -> [String: Any] {
        ["reset_session": resetSession]
    }

    public static func encodeLockArgs(
        locked: Bool = true,
        clear: Bool = false,
        reason: String? = nil
    ) -> [String: Any] {
        var args: [String: Any] = [
            "locked": locked,
            "clear": clear,
        ]
        if let reason {
            let trimmed = reason.trimmingCharacters(in: .whitespacesAndNewlines)
            if !trimmed.isEmpty {
                args["reason"] = trimmed
            }
        }
        return args
    }

    public static func decode<T: Decodable>(_ type: T.Type, from object: [String: Any]) throws -> T {
        guard JSONSerialization.isValidJSONObject(object) else {
            throw CopiedStackError.invalidResponse("Couldn’t read Copied Stack. Try again.")
        }
        do {
            let data = try JSONSerialization.data(withJSONObject: object, options: [])
            return try JSONDecoder().decode(T.self, from: data)
        } catch let error as CopiedStackError {
            throw error
        } catch {
            throw CopiedStackError.invalidResponse("Failed to decode \(T.self): \(error.localizedDescription)")
        }
    }
}

// MARK: - Ephemeral Lock-Safe Controller

/// Strictly in-memory `@MainActor` controller for `CopiedStackView`.
///
/// - Never persists stack state, clip IDs, session IDs, or clip content to `UserDefaults` or disk.
/// - Redacts and clears transient in-memory state immediately whenever locked or reset.
/// - Uses ephemeral session-scoped `entry_id` values for item mutations.
@MainActor
public final class CopiedStackController: ObservableObject {
    @Published public private(set) var state: CopiedStackState = .empty
    @Published public private(set) var isLoading = false
    @Published public private(set) var isMutating = false
    @Published public private(set) var hasLoadedOnce = false
    @Published public private(set) var lastError: CopiedStackError?
    @Published public private(set) var notice: String?

    private let transport: CopiedStackTransport
    private var seededInitialSignature: UInt64?
    private var generation: UInt64 = 0

    // Keep only the initial-selection signature across suspension. Rust owns the queue.
    public func suspend() {
        generation &+= 1
        state = .empty
        isLoading = false
        isMutating = false
        hasLoadedOnce = false
        notice = nil
        lastError = nil
    }

    public init(transport: @escaping CopiedStackTransport) {
        self.transport = transport
    }

    public var errorMessage: String? { lastError?.localizedDescription }

    public func clearError() {
        lastError = nil
    }

    public func clearNotice() {
        notice = nil
    }

    /// Loads current `stack.state` and idempotently seeds any non-empty `initialIDs` once (using `replace: false`).
    @discardableResult
    public func bootstrap(initialIDs: [String] = [], pruneStale: Bool = false) async -> CopiedStackState {
        let sanitized = CopiedStackCodec.sanitizeClipIDs(initialIDs)
        let refreshed = await refresh(pruneStale: pruneStale)
        guard !Task.isCancelled, hasLoadedOnce, lastError == nil, !isLoading, !isMutating,
              !refreshed.locked, !sanitized.isEmpty else {
            return refreshed
        }

        let signature = CopiedStackCodec.signatureHash(for: sanitized)
        guard seededInitialSignature != signature else {
            return refreshed
        }

        if let response = await load(clipIDs: sanitized, mode: nil, replace: false) {
            seededInitialSignature = signature
            return response.state
        }
        return state
    }

    @discardableResult
    public func refresh(pruneStale: Bool = false) async -> CopiedStackState {
        guard !isMutating else { return state }
        generation &+= 1
        let current = generation
        isLoading = true
        defer { if current == generation { isLoading = false } }
        do {
            let response: CopiedStackStateResponse = try await invoke(
                .state,
                args: CopiedStackCodec.encodeStateArgs(pruneStale: pruneStale)
            )
            apply(response.state)
            hasLoadedOnce = true
            lastError = nil
            return state
        } catch {
            guard current == generation else { return state }
            handleError(error)
            return state
        }
    }

    @discardableResult
    public func load(
        clipIDs: [String],
        mode: CopiedStackMode? = nil,
        replace: Bool = true
    ) async -> CopiedStackLoadResponse? {
        let sanitized = CopiedStackCodec.sanitizeClipIDs(clipIDs)
        guard !sanitized.isEmpty || replace else { return nil }
        return await mutate {
            let response: CopiedStackLoadResponse = try await self.invoke(
                .load,
                args: CopiedStackCodec.encodeLoadArgs(clipIDs: sanitized, mode: mode, replace: replace)
            )
            self.apply(response.state)
            self.notice = Self.loadSummary(response)
            return response
        }
    }

    @discardableResult
    public func enqueue(clipID: String, toggle: Bool = false) async -> CopiedStackEnqueueResponse? {
        let normalized = CopiedStackCodec.normalizeClipID(clipID)
        guard !normalized.isEmpty else { return nil }
        return await mutate {
            let response: CopiedStackEnqueueResponse = try await self.invoke(
                .enqueue,
                args: CopiedStackCodec.encodeEnqueueArgs(clipID: normalized, toggle: toggle)
            )
            self.apply(response.state)
            self.notice = Self.enqueueSummary(response.action)
            return response
        }
    }

    @discardableResult
    public func remove(entryID: String) async -> CopiedStackRemoveResponse? {
        guard !entryID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return nil }
        return await mutate {
            let response: CopiedStackRemoveResponse = try await self.invoke(
                .remove,
                args: CopiedStackCodec.encodeRemoveArgs(entryID: entryID)
            )
            self.apply(response.state)
            if response.removed {
                self.notice = "Removed from Copied Stack"
            }
            return response
        }
    }

    @discardableResult
    public func remove(clipID: String) async -> CopiedStackRemoveResponse? {
        let normalized = CopiedStackCodec.normalizeClipID(clipID)
        guard !normalized.isEmpty else { return nil }
        return await mutate {
            let response: CopiedStackRemoveResponse = try await self.invoke(
                .remove,
                args: CopiedStackCodec.encodeRemoveArgs(clipID: normalized)
            )
            self.apply(response.state)
            if response.removed {
                self.notice = "Removed from Copied Stack"
            }
            return response
        }
    }

    @discardableResult
    public func reorder(
        entryID: String,
        direction: CopiedStackReorderDirection
    ) async -> CopiedStackReorderResponse? {
        guard !entryID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return nil }
        return await mutate {
            let response: CopiedStackReorderResponse = try await self.invoke(
                .reorder,
                args: CopiedStackCodec.encodeReorderArgs(entryID: entryID, direction: direction)
            )
            self.apply(response.state)
            return response
        }
    }

    @discardableResult
    public func reorder(entryID: String, toIndex: Int) async -> CopiedStackReorderResponse? {
        guard !entryID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return nil }
        return await mutate {
            let response: CopiedStackReorderResponse = try await self.invoke(
                .reorder,
                args: CopiedStackCodec.encodeReorderArgs(entryID: entryID, toIndex: toIndex)
            )
            self.apply(response.state)
            return response
        }
    }

    @discardableResult
    public func reorder(fromIndex: Int, toIndex: Int) async -> CopiedStackReorderResponse? {
        return await mutate {
            let response: CopiedStackReorderResponse = try await self.invoke(
                .reorder,
                args: CopiedStackCodec.encodeReorderArgs(fromIndex: fromIndex, toIndex: toIndex)
            )
            self.apply(response.state)
            return response
        }
    }

    @discardableResult
    public func reverseOrder() async -> CopiedStackReverseResponse? {
        return await mutate {
            let response: CopiedStackReverseResponse = try await self.invoke(.reverse, args: [:])
            self.apply(response.state)
            if response.reversed {
                self.notice = "Reversed queue order"
            }
            return response
        }
    }

    @discardableResult
    public func setMode(
        mode: CopiedStackMode? = nil,
        flipMode: Bool? = nil,
        keepItems: Bool? = nil,
        armed: Bool? = nil
    ) async -> CopiedStackState? {
        let args = CopiedStackCodec.encodeSetModeArgs(
            mode: mode,
            flipMode: flipMode,
            keepItems: keepItems,
            armed: armed
        )
        guard !args.isEmpty else { return state }
        return await mutate {
            let response: CopiedStackStateResponse = try await self.invoke(.setMode, args: args)
            self.apply(response.state)
            return self.state
        }
    }

    @discardableResult
    public func pasteNext(
        plainTextOnly: Bool = false,
        entryID: String? = nil,
        write: @MainActor (_ record: [String: Any], _ beforeWrite: @MainActor () async throws -> Void) async throws -> Void
    ) async -> CopiedStackPasteNextResponse? {
        await mutate {
            let raw = try await self.request(
                .pasteNext,
                args: CopiedStackCodec.encodePasteNextArgs(plainTextOnly: plainTextOnly, entryID: entryID)
            )
            var response = try CopiedStackCodec.decode(CopiedStackPasteNextResponse.self, from: raw)
            self.apply(response.state)
            guard let staged = response.staged else {
                self.notice = response.skippedWorkSafe > 0
                    ? "Remaining items are hidden in this space"
                    : (response.state.count == 0 ? "Copied Stack is empty" : "No available clips. Prune to remove stale entries.")
                return response
            }
            guard !self.state.locked, staged.available, !staged.stale, !staged.workSafeHidden, !staged.isExpired,
                  let ticket = raw["ticket"] as? String,
                  let record = raw["record"] as? [String: Any],
                  let id = record["id"] as? String,
                  id.lowercased() == staged.normalizedClipId,
                  (record["otp_info"] is [String: Any]) == staged.isOtp else {
                throw CopiedStackError.invalidResponse("The selected clip is unavailable.")
            }
            let generation = self.generation
            var validated = false
            try await write(record) {
                try await self.validate(ticket, generation: generation)
                validated = true
            }
            guard validated else { throw CopiedStackError.transport("Clipboard write was not validated.") }
            let warning = try await self.acknowledge(ticket)
            response.state = self.state
            if let warning {
                self.notice = warning
            } else if entryID != nil {
                self.notice = "Copied again"
            } else if response.wrapped {
                self.notice = "Copied the last clip · Starting again from the top"
            } else if response.autoDisarmed {
                self.notice = "Staged final clip · Stack complete"
            } else {
                self.notice = plainTextOnly ? "Staged plain text" : "Staged next clip"
            }
            return response
        }
    }

    @discardableResult
    public func peek() async -> CopiedStackPeekResponse? {
        return await mutate {
            let response: CopiedStackPeekResponse = try await self.invoke(.peek, args: [:])
            self.apply(response.state)
            return response
        }
    }

    @discardableResult
    public func joinAll(
        separator: String = "\n",
        clear: Bool = true,
        write: @MainActor (
            _ text: String, _ clipIDs: [String], _ beforeWrite: @MainActor () async throws -> Void
        ) async throws -> Void
    ) async -> CopiedStackJoinResponse? {
        await mutate {
            let raw = try await self.request(
                .join,
                args: CopiedStackCodec.encodeJoinArgs(separator: separator, clear: clear)
            )
            var response = try CopiedStackCodec.decode(CopiedStackJoinResponse.self, from: raw)
            self.apply(response.state)
            guard response.joinedCount > 0 else {
                self.notice = "No text clips available to join"
                return response
            }
            guard !self.state.locked, !response.joinedText.isEmpty, let ticket = raw["ticket"] as? String else {
                throw CopiedStackError.invalidResponse("The joined clips are unavailable.")
            }
            let generation = self.generation
            var validated = false
            try await write(response.joinedText, response.orderedClipIds) {
                try await self.validate(ticket, generation: generation)
                validated = true
            }
            guard validated else { throw CopiedStackError.transport("Clipboard write was not validated.") }
            let warning = try await self.acknowledge(ticket)
            response.state = self.state
            self.notice = warning ?? "Joined \(response.joinedCount) clips"
            return response
        }
    }

    private func validate(_ ticket: String, generation: UInt64) async throws {
        guard generation == self.generation, !state.locked else { throw CancellationError() }
        let raw = try await request(.validate, args: ["ticket": ticket])
        try Task.checkCancellation()
        guard raw["valid"] as? Bool == true else {
            throw CopiedStackError.transport("The clip changed. Try again.")
        }
    }

    /// Returns what went wrong after the copy, if anything. The stack has moved on by then, so this must
    /// not fail: the person would copy again and get the next clip.
    private func acknowledge(_ ticket: String) async throws -> String? {
        // A newer copy must not cancel the acknowledgement of an already written ticket.
        let current = generation
        return try await Task {
            let raw = try await self.request(.ack, args: ["ticket": ticket])
            guard current == self.generation else { throw CancellationError() }
            if raw["committed"] as? Bool == true, raw["state"] == nil {
                if let fresh: CopiedStackStateResponse = try? await self.invoke(.state, args: [:]) { self.apply(fresh.state) }
            } else {
                self.apply(try CopiedStackCodec.decode(CopiedStackStateResponse.self, from: raw).state)
            }
            return raw["warning"] as? String
        }.value
    }

    @discardableResult
    public func undo() async -> CopiedStackUndoResponse? {
        return await mutate {
            let response: CopiedStackUndoResponse = try await self.invoke(.undo, args: [:])
            self.apply(response.state)
            if response.undone {
                self.notice = "Undid \(response.action?.replacingOccurrences(of: "_", with: " ") ?? "last action")"
            }
            return response
        }
    }

    @discardableResult
    public func redo() async -> CopiedStackRedoResponse? {
        return await mutate {
            let response: CopiedStackRedoResponse = try await self.invoke(.redo, args: [:])
            self.apply(response.state)
            if response.redone {
                self.notice = "Redid \(response.action?.replacingOccurrences(of: "_", with: " ") ?? "action")"
            }
            return response
        }
    }

    @discardableResult
    public func clear(resetSession: Bool = false) async -> CopiedStackClearResponse? {
        return await mutate {
            let response: CopiedStackClearResponse = try await self.invoke(
                .clear,
                args: CopiedStackCodec.encodeClearArgs(resetSession: resetSession)
            )
            self.apply(response.state)
            if !self.state.locked {
                self.notice = resetSession
                    ? "Session reset · Queue cleared"
                    : (response.clearedCount > 0 ? "Cleared \(response.clearedCount) items" : "Queue cleared")
            }
            return response
        }
    }

    @discardableResult
    public func setLocked(
        _ locked: Bool,
        clear: Bool = false,
        reason: String? = nil
    ) async -> CopiedStackState? {
        return await mutate {
            let response: CopiedStackStateResponse = try await self.invoke(
                .lock,
                args: CopiedStackCodec.encodeLockArgs(locked: locked, clear: clear, reason: reason)
            )
            self.apply(response.state)
            if !locked {
                self.notice = "Copied Stack unlocked"
            }
            return self.state
        }
    }

    @discardableResult
    public func prune() async -> CopiedStackPruneResponse? {
        return await mutate {
            let response: CopiedStackPruneResponse = try await self.invoke(.prune, args: [:])
            self.apply(response.state)
            let total = response.prunedStale + response.prunedExpiredOtps
            self.notice = total > 0 ? "Removed \(total) unavailable \(total == 1 ? "item" : "items")" : "Queue is up to date"
            return response
        }
    }

    /// Immediately clears transient UI-side notices/errors and applies a redacted lock snapshot in memory.
    public func applyLocalLockRedaction(reason: String? = nil) {
        generation &+= 1
        isMutating = false
        isLoading = false
        notice = nil
        lastError = nil
        state = CopiedStackState.lockedSnapshot(
            sessionId: state.sessionId,
            reason: reason ?? state.lockReason,
            workSafe: state.workSafe,
            mode: state.mode,
            keepItems: state.keepItems
        )
    }

    // MARK: - Helpers

    public func queuePosition(for clipUUID: UUID) -> Int? {
        guard !state.locked else { return nil }
        let normalized = clipUUID.uuidString.lowercased()
        return state.items.first(where: { $0.normalizedClipId == normalized })?.position
    }

    public func entryID(for clipUUID: UUID) -> String? {
        guard !state.locked else { return nil }
        let normalized = clipUUID.uuidString.lowercased()
        return state.items.first(where: { $0.normalizedClipId == normalized })?.entryId
    }

    private func request(
        _ operation: CopiedStackOperation,
        args: [String: Any]
    ) async throws -> [String: Any] {
        let current = generation
        let raw = try await transport(operation.rawValue, args)
        guard current == generation else { throw CancellationError() }
        return raw
    }

    private func invoke<T: Decodable>(
        _ operation: CopiedStackOperation,
        args: [String: Any]
    ) async throws -> T {
        let raw = try await request(operation, args: args)
        return try CopiedStackCodec.decode(T.self, from: raw)
    }

    private func mutate<T>(_ work: @MainActor () async throws -> T) async -> T? {
        guard !isMutating else { return nil }
        generation &+= 1
        let current = generation
        isLoading = false
        isMutating = true
        notice = nil
        defer { if current == generation { isMutating = false } }
        do {
            let value = try await work()
            guard current == generation else { return nil }
            hasLoadedOnce = true
            lastError = nil
            return value
        } catch is CancellationError where Task.isCancelled {
            return nil
        } catch {
            guard current == generation else { return nil }
            if !CopiedStackError.from(error).isLocked,
               let fresh: CopiedStackStateResponse = try? await invoke(.state, args: [:]) {
                apply(fresh.state)
            }
            guard current == generation else { return nil }
            handleError(error)
            return nil
        }
    }

    private func apply(_ next: CopiedStackState) {
        let sanitized = next.redactedIfLocked()
        state = sanitized
        if sanitized.locked {
            // Never retain transient content notices across a locked boundary.
            notice = nil
        }
    }

    private func handleError(_ error: Error) {
        let typed = CopiedStackError.from(error)
        if case .locked(let detail) = typed {
            applyLocalLockRedaction(reason: detail.isEmpty ? nil : detail)
        }
        lastError = typed
    }

    private static func loadSummary(_ response: CopiedStackLoadResponse) -> String? {
        if response.loaded > 0 {
            return "Queued \(response.loaded) \(response.loaded == 1 ? "clip" : "clips")"
        }
        if response.rejectedWorkSafe > 0 {
            return "Unavailable in this space"
        }
        if response.rejectedExpiredOtps > 0 {
            return "Skipped expired verification codes"
        }
        if response.skippedDuplicates > 0 {
            return "Selected clips are already queued"
        }
        if response.rejectedMissing > 0 {
            return "Selected clips are no longer available"
        }
        return nil
    }

    private static func enqueueSummary(_ action: CopiedStackEnqueueAction) -> String? {
        switch action {
        case .enqueued: return "Added to Copied Stack"
        case .dequeued: return "Removed from Copied Stack"
        case .alreadyQueued: return "Already in Copied Stack"
        case .rejectedMissing: return "Clip is no longer available"
        case .rejectedExpiredOtp: return "Verification code has expired"
        case .rejectedWorkSafe: return "Hidden while Work Safe is active"
        }
    }
}
