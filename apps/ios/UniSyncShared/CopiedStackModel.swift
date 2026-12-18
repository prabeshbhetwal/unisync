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
        case .fifo: "FIFO"
        case .lifo: "LIFO"
        }
    }

    public var subtitle: String {
        switch self {
        case .fifo: "First in, first out"
        case .lifo: "Last in, first out"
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
        case .newline: "New Line (\\n)"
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

/// Availability classification for a queue item enforced by FFI `require_visible`.
public enum CopiedStackItemAvailability: Equatable, Hashable, Sendable {
    case available
    case hiddenByWorkSafe
    case hiddenBySpaceScope
    case expired
    case unavailableOrDeleted
}

/// Ephemeral, live-resolved queue item matching `StackItem` in the shared `stack.*` contract.
///
/// The queue itself retains only clip IDs and ephemeral session-scoped entry IDs; display
/// previews are resolved live on demand by the engine and cleared immediately when locked
/// or hidden by `require_visible`.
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

    /// Whether this item passed `require_visible` and may be copied or staged to the clipboard.
    public var isStageable: Bool {
        available && !stale && !workSafeHidden && !isExpired
    }

    /// Classifies why an item is unavailable (deleted/tombstoned, expired, Work Safe, or Space scope).
    public func availability(workSafe: Bool) -> CopiedStackItemAvailability {
        if stale { return .unavailableOrDeleted }
        if isExpired { return .expired }
        if workSafeHidden {
            return workSafe ? .hiddenByWorkSafe : .hiddenBySpaceScope
        }
        if !available {
            return workSafe ? .hiddenByWorkSafe : .hiddenBySpaceScope
        }
        return .available
    }

    /// Defense-in-depth redaction for any item failing `require_visible`.
    public func redactedIfUnavailable() -> CopiedStackItem {
        guard !isStageable else { return self }
        return CopiedStackItem(
            entryId: entryId,
            clipId: clipId,
            position: position,
            isNext: false,
            enqueuedAtMs: enqueuedAtMs,
            available: false,
            stale: stale,
            workSafeHidden: workSafeHidden,
            primaryType: stale || workSafeHidden || !available ? "Unknown" : primaryType,
            previewText: "",
            fileName: nil,
            originDeviceName: stale || workSafeHidden || !available ? "" : originDeviceName,
            sourceAppName: nil,
            isCodeSnippet: false,
            codeLanguage: nil,
            isPinned: false,
            isOtp: isOtp,
            isExpired: isExpired,
            expiresAtMs: nil,
            totalSizeBytes: 0
        )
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
        if isOtp { return "2FA Code" }
        if isCodeSnippet {
            if let lang = codeLanguage?.trimmingCharacters(in: .whitespacesAndNewlines), !lang.isEmpty {
                return lang.uppercased()
            }
            return "Code"
        }
        switch primaryType {
        case "Url": return "Link"
        case "Html", "Rtf": return "Rich Text"
        case "Image": return "Image"
        case "File": return "File"
        case "Color": return "Color"
        case "Text": return "Text"
        default: return "Clip"
        }
    }

    public var symbolName: String {
        if stale { return "exclamationmark.triangle" }
        if isExpired { return "clock.badge.exclamationmark" }
        if workSafeHidden { return "lock.fill" }
        if !available { return "eye.slash.fill" }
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

    /// Defense-in-depth visibility & lock redaction: wipes all items/counts when locked and
    /// strips preview metadata from any item that failed FFI `require_visible`.
    public func sanitizedForVisibility() -> CopiedStackState {
        if locked {
            return redactedIfLocked()
        }
        let sanitizedItems = items.map { $0.redactedIfUnavailable() }
        let sanitizedNext = nextItem.flatMap { candidate -> CopiedStackItem? in
            let cleaned = candidate.redactedIfUnavailable()
            return cleaned.isStageable ? cleaned : nil
        }
        let sanitizedLastStaged = lastStaged?.redactedIfUnavailable()
        return CopiedStackState(
            sessionId: sessionId,
            armed: armed,
            locked: false,
            lockReason: nil,
            workSafe: workSafe,
            mode: mode,
            keepItems: keepItems,
            count: count,
            cursorIndex: cursorIndex,
            stagedCount: stagedCount,
            staleCount: staleCount,
            items: sanitizedItems,
            nextItem: sanitizedNext,
            lastStaged: sanitizedLastStaged,
            lastStagedAtMs: lastStagedAtMs,
            canUndo: canUndo,
            canRedo: canRedo,
            undoDepth: undoDepth,
            redoDepth: redoDepth,
            undoLabel: undoLabel
        )
    }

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
        case "enqueue": return "Undo Add"
        case "load": return "Undo Load"
        case "remove": return "Undo Remove"
        case "reorder": return "Undo Reorder"
        case "reverse": return "Undo Reverse"
        case "set_mode": return "Undo Mode"
        case "paste_next": return "Undo Pop"
        case "clear": return "Undo Clear"
        case "join": return "Undo Join"
        case "prune": return "Undo Prune"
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
    public let state: CopiedStackState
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
    public let state: CopiedStackState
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

    /// Computes a lightweight metadata-only fingerprint over live `UniSyncStore` history so
    /// `CopiedStackView` can trigger a guarded `stack.state` refresh on Spaces changes,
    /// `backup.restore`, inbox mutations, or deletions without retaining clip content.
    public static func storeSyncFingerprint(
        items: [PasteItem],
        activeOtps: [PasteItem]
    ) -> UInt64 {
        var hash: UInt64 = 0xcbf29ce484222325
        let prime: UInt64 = 0x100000001b3

        func mix(_ value: UInt64) {
            var v = value
            for _ in 0..<8 {
                hash ^= (v & 0xff)
                hash = hash &* prime
                v >>= 8
            }
        }

        func mixUUID(_ uuid: UUID) {
            withUnsafeBytes(of: uuid.uuid) { raw in
                for byte in raw {
                    hash ^= UInt64(byte)
                    hash = hash &* prime
                }
            }
        }

        mix(UInt64(items.count))
        for item in items {
            mixUUID(item.id)
            mix(item.updatedAt.timeIntervalSince1970.bitPattern)
            mix(UInt64(item.text.utf8.count))
            mix(UInt64(item.fileName?.utf8.count ?? 0))
            mix(item.expiresAtMs ?? 0)
            let flags: UInt64 = (item.pinned ? 1 : 0) | (item.cached ? 2 : 0) | (item.isOtp ? 4 : 0)
            mix(flags)
        }
        mix(0xa5a5_a5a5_a5a5_a5a5)
        mix(UInt64(activeOtps.count))
        for otp in activeOtps {
            mixUUID(otp.id)
            mix(otp.updatedAt.timeIntervalSince1970.bitPattern)
            mix(otp.expiresAtMs ?? 0)
        }
        return hash
    }

    /// Resolves the live `PasteItem` matching a visible, stageable `CopiedStackItem`
    /// without caching content inside stack state. Never resolves hidden/stale/expired items.
    public static func resolveLiveClip(
        for stackItem: CopiedStackItem,
        in items: [PasteItem],
        activeOtps: [PasteItem] = []
    ) -> PasteItem? {
        guard stackItem.isStageable else {
            return nil
        }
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
        consumeOtp: Bool = false
    ) -> [String: Any] {
        [
            "plain_text_only": plainTextOnly,
            "consume_otp": consumeOtp,
        ]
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
            throw CopiedStackError.invalidResponse("Response payload is not a valid JSON object.")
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
    private var isBootstrapping = false
    private var stateEpoch: UInt64 = 0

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
        isBootstrapping = true
        defer { isBootstrapping = false }

        let sanitized = CopiedStackCodec.sanitizeClipIDs(initialIDs)
        let refreshed = await refresh(pruneStale: pruneStale)
        guard !refreshed.locked, !sanitized.isEmpty else {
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
        let startEpoch = stateEpoch
        isLoading = true
        defer { isLoading = false }
        do {
            let response: CopiedStackStateResponse = try await invoke(
                .state,
                args: CopiedStackCodec.encodeStateArgs(pruneStale: pruneStale)
            )
            guard stateEpoch == startEpoch else {
                return state
            }
            apply(response.state)
            hasLoadedOnce = true
            lastError = nil
            return state
        } catch {
            guard stateEpoch == startEpoch else {
                return state
            }
            handleError(error)
            return state
        }
    }

    /// Lightweight refresh triggered when live `UniSyncStore` history changes (Spaces switch,
    /// Work Safe toggle, `backup.restore`, inbox mutations, or deletion).
    ///
    /// Guarded so it never races initial `bootstrap(initialIDs:)`, never overlaps an active
    /// mutation, and drops stale responses if `stateEpoch` advances while in flight.
    @discardableResult
    public func refreshForStoreSync() async -> Bool {
        guard hasLoadedOnce, !isBootstrapping, !isLoading, !isMutating else {
            return false
        }
        let startEpoch = stateEpoch
        isLoading = true
        defer { isLoading = false }
        do {
            let response: CopiedStackStateResponse = try await invoke(
                .state,
                args: CopiedStackCodec.encodeStateArgs(pruneStale: false)
            )
            guard stateEpoch == startEpoch else {
                return false
            }
            apply(response.state)
            lastError = nil
            return true
        } catch {
            guard stateEpoch == startEpoch else {
                return false
            }
            handleError(error)
            return false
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
            self.notice = Self.loadSummary(response, workSafe: self.state.workSafe)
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
            self.notice = Self.enqueueSummary(response.action, workSafe: self.state.workSafe)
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
        consumeOtp: Bool = false
    ) async -> CopiedStackPasteNextResponse? {
        return await mutate {
            let response: CopiedStackPasteNextResponse = try await self.invoke(
                .pasteNext,
                args: CopiedStackCodec.encodePasteNextArgs(
                    plainTextOnly: plainTextOnly,
                    consumeOtp: consumeOtp
                )
            )
            self.apply(response.state)
            if response.staged == nil {
                if response.skippedWorkSafe > 0 {
                    self.notice = self.state.workSafe
                        ? "Remaining items are hidden by Work Safe"
                        : "Remaining items are hidden in the current Space"
                } else if response.skippedExpiredOtps > 0 || response.skippedStale > 0 {
                    self.notice = "Skipped unavailable clips · Queue is now empty"
                } else {
                    self.notice = "Copied Stack is empty"
                }
            } else if response.wrapped {
                self.notice = "Staged next clip · Looped back to start"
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
        clear: Bool = true
    ) async -> CopiedStackJoinResponse? {
        return await mutate {
            let response: CopiedStackJoinResponse = try await self.invoke(
                .join,
                args: CopiedStackCodec.encodeJoinArgs(separator: separator, clear: clear)
            )
            self.apply(response.state)
            if response.joinedCount > 0 {
                self.notice = "Joined \(response.joinedCount) clips"
            } else if response.skippedWorkSafe > 0 {
                self.notice = self.state.workSafe
                    ? "No Work-Safe text clips available to join"
                    : "No visible text clips in the current Space to join"
            } else {
                self.notice = "No text clips available to join"
            }
            return response
        }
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
            if resetSession {
                self.seededInitialSignature = nil
            }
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
            if locked && clear {
                self.seededInitialSignature = nil
            }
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
        stateEpoch &+= 1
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

    private func invoke<T: Decodable>(
        _ operation: CopiedStackOperation,
        args: [String: Any]
    ) async throws -> T {
        let raw = try await transport(operation.rawValue, args)
        return try CopiedStackCodec.decode(T.self, from: raw)
    }

    private func mutate<T>(_ work: @MainActor () async throws -> T) async -> T? {
        stateEpoch &+= 1
        isMutating = true
        defer { isMutating = false }
        do {
            let value = try await work()
            hasLoadedOnce = true
            lastError = nil
            return value
        } catch {
            handleError(error)
            return nil
        }
    }

    private func apply(_ next: CopiedStackState) {
        let sanitized = next.sanitizedForVisibility()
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

    private static func loadSummary(_ response: CopiedStackLoadResponse, workSafe: Bool) -> String? {
        if response.loaded > 0 {
            return "Queued \(response.loaded) \(response.loaded == 1 ? "clip" : "clips")"
        }
        if response.rejectedWorkSafe > 0 {
            return workSafe ? "Blocked by Work Safe" : "Hidden in current Space"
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

    private static func enqueueSummary(_ action: CopiedStackEnqueueAction, workSafe: Bool) -> String? {
        switch action {
        case .enqueued: return "Added to Copied Stack"
        case .dequeued: return "Removed from Copied Stack"
        case .alreadyQueued: return "Already in Copied Stack"
        case .rejectedMissing: return "Clip is no longer available"
        case .rejectedExpiredOtp: return "Verification code has expired"
        case .rejectedWorkSafe: return workSafe ? "Hidden while Work Safe is active" : "Hidden in current Space"
        }
    }
}
