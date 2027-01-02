import Foundation

// JSON envelopes and records emitted by crates/unisync-ffi's C ABI.
public struct NativeResult<Value: Decodable & Sendable>: Decodable, Sendable {
    public let ok: Bool
    public let data: Value?
    public let error: String?
    public let unconfirmed: Bool?
    public let attempt_id: String?

    public init(
        ok: Bool,
        data: Value? = nil,
        error: String? = nil,
        unconfirmed: Bool? = nil,
        attempt_id: String? = nil
    ) {
        self.ok = ok
        self.data = data
        self.error = error
        self.unconfirmed = unconfirmed
        self.attempt_id = attempt_id
    }
}

struct NativeRecord: Decodable, Sendable {
    let id: UUID
    let origin_device_id: String?
    let origin_device_name: String
    let created_ms: Double
    let updated_ms: Double?
    let copied_ms: Double?
    let copied_logical: UInt32?
    let copied_device_id: String?
    let updated_device_id: String?
    let primary_type: String
    let preview_text: String
    let source_app_name: String?
    let is_code_snippet: Bool
    let code_language: String?
    let is_pinned: Bool
    let tags: [String]
    let total_size_bytes: Int
    let file_name: String?
    let thumbnail_b64: String?
    let blob_cached: Bool
    let kept_offline: Bool?
    let acked_peer_ids: [String]?
    let gated_peer_ids: [String]?
    let mime_type: String?
    let ocr_text: String?
    var url_title: String? = nil
    let image_width: Int?
    let image_height: Int?
    let expires_at_ms: UInt64?
    let otp_info: OtpInfo?
    let smart_lens: SmartLens?
    let detected_entities: [DetectedEntity]?

    var item: PasteItem {
        let type: PasteContentType
        switch primary_type {
        case "Text": type = is_code_snippet ? .code : .plainText
        case "Url": type = .url
        case "Html", "Rtf": type = .richHtml
        case "Color": type = .color
        case "Image": type = .image
        case "File": type = .file
        default: type = .plainText
        }
        let createdDate = Date(timeIntervalSince1970: created_ms / 1000)
        let updatedDate = Date(timeIntervalSince1970: (updated_ms ?? created_ms) / 1000)
        return PasteItem(
            id: id,
            type: type,
            text: preview_text.isEmpty ? (file_name ?? "") : preview_text,
            pinned: is_pinned,
            tags: tags,
            originDeviceId: origin_device_id,
            updatedDeviceId: updated_device_id,
            copiedDeviceId: copied_device_id,
            sourceDevice: origin_device_name,
            sourceApp: source_app_name,
            createdAt: createdDate,
            updatedAt: updatedDate,
            copiedAt: Date(timeIntervalSince1970: (copied_ms ?? created_ms) / 1000),
            copiedLogical: copied_logical ?? 0,
            cached: blob_cached,
            keptOffline: kept_offline ?? false,
            ackedPeerIds: acked_peer_ids ?? [],
            gatedPeerIds: gated_peer_ids ?? [],
            byteSize: total_size_bytes,
            data: thumbnail_b64.flatMap { Data(base64Encoded: $0) },
            fileName: file_name,
            mimeType: mime_type,
            codeLanguage: code_language,
            ocrText: ocr_text,
            urlTitle: url_title,
            imageWidth: image_width,
            imageHeight: image_height,
            otpInfo: otp_info,
            expiresAtMs: expires_at_ms,
            smartLens: smart_lens,
            detectedEntities: detected_entities ?? []
        )
    }
}

struct NativePeer: Decodable, Sendable {
    let device_id: String
    let device_name: String
    let platform: String
    let is_self: Bool
    let connected: Bool
    let transport_tier: String?
    let seen_on_lan: Bool?
    let last_error: String?
    let direct_lookup_ready: Bool?
    let direct_close_reason: String?
    let iroh_lookup_ready: Bool?
    let iroh_close_reason: String?
    var peer: CirclePeer {
        let tier: TransportTier
        switch transport_tier {
        case "Lan": tier = .lan
        case "MeshVpn": tier = .meshVpn
        case "P2pIroh": tier = .p2p
        case "OfflineRelay": tier = .relay
        default: tier = .offline
        }
        return CirclePeer(
            deviceId: device_id,
            name: device_name,
            platform: platform,
            transportTier: tier,
            online: connected,
            seenOnLan: seen_on_lan ?? false,
            lastError: last_error,
            directLookupReady: direct_lookup_ready ?? false,
            directCloseReason: direct_close_reason,
            irohLookupReady: iroh_lookup_ready ?? false,
            irohCloseReason: iroh_close_reason
        )
    }
}

struct NativeStatus: Decodable, Sendable {
    let device_id: String?
    let device_name: String?
    let circle_id: String?
    let circle_epoch: Int
    let peers: [NativePeer]
    let nearby_unpaired: [NativeNearbyDevice]?
    let nearby_pairing: NativeNearbyPairing?
    let relay_configured: Bool?
}

struct NativeNearbyDevice: Decodable, Equatable, Identifiable, Sendable {
    let device_id: String
    let device_name: String
    let platform: String
    let supports_nearby_pairing: Bool
    var id: String { device_id }
}

struct NativeNearbyPairing: Decodable, Equatable, Identifiable, Sendable {
    let request_id: String
    let device_name: String
    let platform: String
    /// Six digits to compare on both screens. Empty when a PIN or QR code was used.
    let verification_code: String
    let incoming: Bool
    /// This device approved and the other one has not answered yet.
    let approved: Bool?
    var expires_at_ms: UInt64?
    var id: String { request_id }
}

/// For replies where only success matters. Any payload is accepted.
struct NativeAcknowledgement: Decodable, Sendable {}
struct NativeNearbyPairingResult: Decodable, Sendable { let peer_name: String }
struct NativeNearbyPairingDecision: Decodable, Sendable { let responded: Bool }
struct NativeCapture: Decodable, Sendable {
    let id: UUID?
    let capture_ticket: UUID?
    let suppressed: Bool?
}
struct NativePair: Decodable, Sendable { let peer_name: String; let peer_id: String }
struct NativeStart: Decodable, Sendable { let already_running: Bool? }
struct NativeKeepOfflineResult: Decodable, Sendable {
    let kept_offline: Bool
}
struct NativeRebasePathsResult: Decodable, Sendable {
    let rebased: Int
}
struct NativeClipboardDeliveryStatus: Decodable, Sendable {
    let acknowledged_device_ids: [String]
    let gated_peer_ids: [String]?
}
struct NativePromoteResult: Decodable, Sendable {
    let promoted: Bool
    let item: NativeRecord?
}

struct NativeTextInput: Encodable, Sendable {
    let text: String
    let html: String?
    let rtf: Data?
    let formats: [String]
}

struct NativeImageInput: Encodable, Sendable {
    let mime_type: String
    let thumbnail: Data?
    let formats: [String]
}

struct NativeFilesInput: Encodable, Sendable {
    let paths: [String]
    let formats: [String]
}

struct NativeItemText: Decodable, Sendable {
    let text: String?
    let html: String?
    let rtf_b64: Data?
}

struct NativeAttachments: Decodable, Sendable {
    let path: String?
    let paths: [String]?
}

struct NativePinUpdate: Decodable, Sendable {
    let pinned: Bool
    let changed: Bool
}

struct NativeDeleteResult: Decodable, Sendable {
    let deleted: Bool
}

struct NativeRestoreResult: Decodable, Sendable {
    let restored: Bool
}

struct NativeEditTextResult: Decodable, Sendable {
    let edited: Bool
}

/// What joining would change. `circle` identifies the Circle these details describe.
struct NativePairingJoinDetails: Decodable, Sendable {
    let circle: String
}

struct NativeUpdatedResult: Decodable, Sendable {
    let updated: Bool
    let warning: String?
}

struct NativeDeviceNameResult: Decodable, Sendable {
    let device_name: String
}

struct NativeRevokeResult: Decodable, Sendable {
    let revoked: String
}

struct NativeStartPairingResult: Decodable, Sendable {
    let pin6: String?
    let qr_uri: String?
    let expires_at_ms: Double
    let listen_addr: String?
    let iroh_node_id: String?

    var session: PairingSession {
        PairingSession(
            pin: pin6 ?? "",
            uri: qr_uri ?? "",
            expiresAt: Date(timeIntervalSince1970: expires_at_ms / 1000),
            address: listen_addr ?? iroh_node_id
        )
    }
}

struct NativePinOffer: Decodable, Sendable {
    let pin: String
    let address: String
    let expires_at_ms: Double
    let qr_uri: String?

    var session: PairingSession {
        PairingSession(
            pin: pin,
            uri: qr_uri ?? "",
            expiresAt: Date(timeIntervalSince1970: expires_at_ms / 1000),
            address: address
        )
    }
}

public struct NativeFileTransfer: Decodable, Identifiable, Equatable, Sendable {
    public static let terminalStatuses: Set<String> = ["completed", "failed", "cancelled", "declined"]

    public let transfer_id: String
    public let direction: String
    public let peer_device_id: String
    public let peer_device_name: String
    public let total_files: Int
    public let completed_files: Int
    public let total_bytes: Int64
    public let transferred_bytes: Int64
    public let bytes_per_sec: Int64
    public let status: String
    public let current_file: String?
    public let note: String?
    public let error: String?
    public let needs_sources: Bool?
    public let eta_secs: Int64?
    public let save_dir: String?
    public let saved_paths: [String]?
    public let created_at_ms: UInt64?
    public let updated_at_ms: UInt64?

    public var id: String { transfer_id }
    public var needsSources: Bool { needs_sources ?? false }
    public var isTerminal: Bool { Self.terminalStatuses.contains(status) }
    public var isActive: Bool { status == "offered" || status == "transferring" }
    public var retainsStagedSources: Bool { direction == "outgoing" && (!isTerminal || needsSources) }
    public var resolvedSavedPaths: [String] { saved_paths ?? [] }

    private static func isVisibleNoteScalar(_ scalar: Unicode.Scalar) -> Bool {
        !scalar.properties.isWhitespace && !scalar.properties.isDefaultIgnorableCodePoint
    }

    public var incomingNote: String? {
        guard direction == "incoming", let note else { return nil }
        let normalized = note.replacingOccurrences(of: "\r\n", with: "\n")
            .replacingOccurrences(of: "\r", with: "\n")
            .replacingOccurrences(of: "\t", with: " ")
        let text = normalized.unicodeScalars.filter { scalar in
            switch scalar.properties.generalCategory {
            case .control: return scalar == "\n"
            case .format:
                // Preserve the Arabic end-of-ayah mark, joiners and emoji tag sequences.
                return scalar == "\u{06DD}" || scalar == "\u{200C}" || scalar == "\u{200D}"
                    || (0xE0020...0xE007F).contains(scalar.value)
            default: return true
            }
        }
        guard text.contains(where: Self.isVisibleNoteScalar) else { return nil }
        return String(text)
    }

    var incomingNoteParts: [String] {
        guard var body = incomingNote else { return [] }
        var parts: [String] = []
        // The engine appends these lines in order. Keep each visible independently of the sender's text.
        for prefix in ["Created separate folders: ", "Renamed paths include: "] {
            let newline = body.lastIndex(of: "\n")
            let last = body[(newline.map { body.index(after: $0) } ?? body.startIndex)...]
            if last.hasPrefix(prefix) {
                parts.insert(String(last), at: 0)
                body.removeSubrange((newline ?? body.startIndex)...)
            }
        }
        if body.unicodeScalars.contains(where: Self.isVisibleNoteScalar) {
            parts.insert(body, at: 0)
        }
        return parts
    }
    public var updatedAt: Date? { updated_at_ms.map { Date(timeIntervalSince1970: Double($0) / 1_000) } }

    public var progressFraction: Double {
        if total_bytes > 0 {
            return min(max(Double(transferred_bytes) / Double(total_bytes), 0.0), 1.0)
        }
        return status == "completed" ? 1.0 : 0.0
    }

    public init(
        transfer_id: String,
        direction: String,
        peer_device_id: String,
        peer_device_name: String,
        total_files: Int,
        completed_files: Int,
        total_bytes: Int64,
        transferred_bytes: Int64,
        bytes_per_sec: Int64,
        status: String,
        current_file: String? = nil,
        note: String? = nil,
        error: String? = nil,
        needs_sources: Bool? = nil,
        eta_secs: Int64? = nil,
        save_dir: String? = nil,
        saved_paths: [String]? = nil,
        created_at_ms: UInt64? = nil,
        updated_at_ms: UInt64? = nil
    ) {
        self.transfer_id = transfer_id
        self.direction = direction
        self.peer_device_id = peer_device_id
        self.peer_device_name = peer_device_name
        self.total_files = total_files
        self.completed_files = completed_files
        self.total_bytes = total_bytes
        self.transferred_bytes = transferred_bytes
        self.bytes_per_sec = bytes_per_sec
        self.status = status
        self.current_file = current_file
        self.note = note
        self.error = error
        self.needs_sources = needs_sources
        self.eta_secs = eta_secs
        self.save_dir = save_dir
        self.saved_paths = saved_paths
        self.created_at_ms = created_at_ms
        self.updated_at_ms = updated_at_ms
    }
}

struct NativeUpdateCheck: Decodable, Sendable {
    let current_version: String
    let latest_version: String
    let update_available: Bool
    let signature_verification_ready: Bool
    let release_notes: String?
    let download_url: String?
}

struct NativeOtpConsumeResult: Decodable, Sendable {
    let consumed: Bool
    /// Whether the clip was really deleted. Missing from replies that don't report it.
    let burned: Bool?

    func deleted(_ item: PasteItem, burn: Bool) -> Bool { burned ?? (burn && !item.burningKeepsClip) }
}

struct NativeOtpDismissResult: Decodable, Sendable {
    let dismissed: Bool
    let suppressed: Bool
}
