import Foundation

// JSON envelopes and records emitted by crates/unisync-ffi's C ABI.
struct NativeResult<Value: Decodable & Sendable>: Decodable, Sendable {
    let ok: Bool
    let data: Value?
    let error: String?
}

struct NativeRecord: Decodable, Sendable {
    let id: UUID
    let origin_device_id: String?
    let origin_device_name: String
    let created_ms: Double
    let updated_ms: Double?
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
            sourceDevice: origin_device_name,
            sourceApp: source_app_name,
            createdAt: createdDate,
            updatedAt: updatedDate,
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

struct NativeNearbyDevice: Decodable, Identifiable, Sendable {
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
    let verification_code: String
    let incoming: Bool
    var id: String { request_id }
}

struct NativeNearbyPairingResult: Decodable, Sendable { let peer_name: String }
struct NativeNearbyPairingDecision: Decodable, Sendable { let responded: Bool }
struct NativeCapture: Decodable, Sendable {
    let id: UUID?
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

struct NativeUpdatedResult: Decodable, Sendable {
    let updated: Bool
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

struct NativeFileTransfer: Decodable, Identifiable, Equatable, Sendable {
    let transfer_id: String
    let direction: String
    let peer_device_id: String
    let peer_device_name: String
    let total_files: Int
    let completed_files: Int
    let total_bytes: Int64
    let transferred_bytes: Int64
    let bytes_per_sec: Int64
    let status: String
    let current_file: String?
    let note: String?
    let error: String?
    var id: String { transfer_id }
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
    let burned: Bool
}

struct NativeOtpDismissResult: Decodable, Sendable {
    let dismissed: Bool
    let suppressed: Bool
}
