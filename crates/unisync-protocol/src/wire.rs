use crate::circle::{CircleEpoch, CircleKeyGrant, DeviceProfile};
use crate::pairing::PairingMessage;
use crate::types::{
    CircleId, DeviceId, HlcTimestamp, PasteMutation, PasteRecord, TransferFileEntry,
    TransferResumeOffset,
};
use crate::MAX_FRAME_SIZE;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

#[derive(Debug, Error)]
pub enum ProtocolError {
    #[error("CBOR encoding failed: {0}")]
    Encode(String),
    #[error("CBOR decoding failed: {0}")]
    Decode(String),
    #[error("frame exceeds maximum size ({size} > {max})")]
    FrameTooLarge { size: usize, max: usize },
    #[error("invalid protocol message: {0}")]
    InvalidMessage(String),
}

/// Zero-knowledge encrypted envelope uploaded to an optional Tier 4 offline mailbox relay.
/// The relay server sees ONLY `circle_routing_tag`, `sender_hint`, `envelope_id`, `ttl_secs`,
/// and opaque `ciphertext` — never clipboard text, filenames, or device names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelayEnvelope {
    pub envelope_id: Uuid,
    /// `BLAKE3("unisync-relay-tag" || circle_id || epoch)` — lets relay route without knowing `circle_id`.
    pub circle_routing_tag: [u8; 32],
    pub epoch: u64,
    pub nonce: [u8; 24],
    /// XChaCha20-Poly1305 ciphertext of CBOR(`WireMessage`).
    pub ciphertext: Vec<u8>,
    pub created_at_ms: u64,
    pub ttl_secs: u64,
}

/// Top-level wire message exchanged over QUIC / iroh streams (always inside TLS 1.3 mTLS
/// except `Pairing` which runs its own authenticated & encrypted SPAKE2 handshake).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum WireMessage {
    /// Initial handshake on every authenticated sync stream.
    Hello {
        protocol_version: u32,
        device: DeviceProfile,
        circle_id: CircleId,
        circle_epoch: u64,
    },
    /// Liveness keepalive.
    Heartbeat {
        timestamp_ms: u64,
    },
    /// SPAKE2 pairing protocol frame.
    Pairing(PairingMessage),
    /// Broadcast a newer signed Signed Device Circle epoch to existing peers.
    CircleUpdate(CircleEpoch),
    /// Direct mTLS delivery of a newly rotated `circle_secret_epoch_key` after revocation.
    CircleKeyRotation {
        circle_id: CircleId,
        epoch: u64,
        circle_secret_epoch_key: [u8; 32],
    },
    /// Vector-clock causal catch-up summary exchanged on reconnect.
    SyncSummary {
        /// For each known `origin_device_id`, the highest `updated_hlc` observed locally.
        cursors: Vec<(DeviceId, HlcTimestamp)>,
        /// Highest circle epoch known locally.
        circle_epoch: u64,
    },
    /// Live or catch-up clipboard item push (metadata + inline representations; blobs pulled lazily).
    PushPaste(PasteRecord),
    /// Cross-device synced state mutation (delete tombstone, pin, tags, text edit, OCR text).
    StateMutation(PasteMutation),
    /// On-demand lazy chunked pull for a remote image or file blob.
    PullBlobRequest {
        item_id: Uuid,
        blob_hash: [u8; 32],
        /// Optional relative path when pulling a specific file from a directory manifest.
        relative_path: Option<String>,
        offset: u64,
        length: u32,
    },
    /// Response chunk for `PullBlobRequest` (typically 1 MiB).
    PullBlobChunk {
        item_id: Uuid,
        blob_hash: [u8; 32],
        offset: u64,
        total_size: u64,
        data: Vec<u8>,
        eof: bool,
    },
    /// Peer no longer holds the requested blob (expired or deleted).
    BlobNotFound {
        item_id: Uuid,
        blob_hash: [u8; 32],
    },
    /// Direct any-size file/folder transfer offer sent to a connected circle peer.
    FileTransferOffer {
        transfer_id: Uuid,
        sender_device_id: DeviceId,
        sender_device_name: String,
        entries: Vec<TransferFileEntry>,
        total_bytes: u64,
        note: Option<String>,
        created_at_ms: u64,
    },
    /// Recipient accepts (with optional per-file resume offsets) or declines a direct transfer.
    FileTransferResponse {
        transfer_id: Uuid,
        accepted: bool,
        reason: Option<String>,
        resume_offsets: Vec<TransferResumeOffset>,
    },
    /// Header on a dedicated long-lived QUIC/iroh bidirectional stream carrying a single file
    /// of unlimited size in constant RAM (`[u32_be chunk_len][bytes]...` terminated by `0u32`,
    /// followed by `FileTransferFileComplete`).
    FileTransferStreamOpen {
        transfer_id: Uuid,
        file_index: u32,
        start_offset: u64,
        expected_remaining_bytes: u64,
    },
    /// Sent immediately after the `0u32` stream terminator with the BLAKE3-256 digest computed
    /// incrementally during streaming (zero pre-send hashing delay!).
    FileTransferFileComplete {
        transfer_id: Uuid,
        file_index: u32,
        blake3_hash: [u8; 32],
        full_file_hash: bool,
    },
    /// Receiver verification acknowledgment for a streamed file or completed transfer.
    FileTransferAck {
        transfer_id: Uuid,
        file_index: Option<u32>,
        ok: bool,
        error: Option<String>,
    },
    /// Instant transfer cancellation from either sender or receiver.
    FileTransferCancel {
        transfer_id: Uuid,
        reason: Option<String>,
    },
    // ---------------------------------------------------------------------------------
    // v0.2.1+ circle reconciliation (appended; never reorder variants above this line).
    // ---------------------------------------------------------------------------------
    /// Authenticated circle catch-up request sent on its own bidirectional stream right after
    /// a trusted session becomes ready (or when a gap / competing head is detected).
    CircleSyncRequest {
        circle_id: CircleId,
        /// Requester's head epoch number.
        head_epoch: u64,
        /// `epoch_hash()` of the requester's head epoch.
        head_hash: [u8; 32],
        /// Rotation-epoch hash the requester's current key is bound to (`None` = legacy key).
        key_epoch_hash: Option<[u8; 32]>,
    },
    /// Reply to `CircleSyncRequest` (also pushed unsolicited to a peer on a losing branch).
    CircleSyncResponse {
        circle_id: CircleId,
        /// `true` when `epochs` is the full chain from epoch 0 (requester head not on our
        /// chain), `false` when it is the suffix after the requester's head.
        full_chain: bool,
        epochs: Vec<CircleEpoch>,
        /// Present only when the requester is an active member of the responder's head.
        key_grant: Option<CircleKeyGrant>,
    },
    /// Live delivery of a rotated circle key bound to its rotation epoch hash.
    CircleKeyGrant(CircleKeyGrant),
}

/// Serializes a `WireMessage` into a 4-byte big-endian length-prefixed CBOR frame.
pub fn encode_frame(msg: &WireMessage) -> Result<Vec<u8>, ProtocolError> {
    let mut payload = Vec::new();
    ciborium::into_writer(msg, &mut payload).map_err(|e| ProtocolError::Encode(e.to_string()))?;
    if payload.len() > MAX_FRAME_SIZE {
        return Err(ProtocolError::FrameTooLarge {
            size: payload.len(),
            max: MAX_FRAME_SIZE,
        });
    }
    let len = payload.len() as u32;
    let mut framed = Vec::with_capacity(4 + payload.len());
    framed.extend_from_slice(&len.to_be_bytes());
    framed.extend_from_slice(&payload);
    Ok(framed)
}

/// Decodes a single CBOR payload (without the 4-byte length prefix).
pub fn decode_payload(payload: &[u8]) -> Result<WireMessage, ProtocolError> {
    if payload.len() > MAX_FRAME_SIZE {
        return Err(ProtocolError::FrameTooLarge {
            size: payload.len(),
            max: MAX_FRAME_SIZE,
        });
    }
    ciborium::from_reader(payload).map_err(|e| ProtocolError::Decode(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{PasteRepresentation, PasteType, PlatformKind, TransportTier};
    use crate::PROTOCOL_VERSION;

    #[test]
    fn roundtrip_wire_frame_and_qr_uri() {
        let dev = DeviceId::from_ed25519_pub(&[7u8; 32]);
        let item_id = Uuid::now_v7();
        let rec = PasteRecord {
            id: item_id,
            origin_device_id: dev,
            created_hlc: HlcTimestamp::new(1_733_500_000_000, 1, dev),
            updated_hlc: HlcTimestamp::new(1_733_500_000_000, 1, dev),
            primary_type: PasteType::Html,
            content_hash: *blake3::hash(b"<b>hello</b>").as_bytes(),
            representations: vec![
                PasteRepresentation {
                    rep_type: PasteType::Html,
                    mime_type: "text/html".into(),
                    inline_data: Some(b"<b>hello</b>".to_vec()),
                    blob_ref: None,
                    size_bytes: 12,
                },
                PasteRepresentation {
                    rep_type: PasteType::Text,
                    mime_type: "text/plain".into(),
                    inline_data: Some(b"hello".to_vec()),
                    blob_ref: None,
                    size_bytes: 5,
                },
            ],
            source_app_id: Some("com.apple.Safari".into()),
            source_app_name: Some("Safari".into()),
            is_code_snippet: false,
            code_language: None,
            color_info: None,
            is_pinned: false,
            is_deleted: false,
            tags: vec!["work".into()],
            ocr_text: None,
            url_title: None,
            total_size_bytes: 17,
            expires_at_ms: None,
            relay_seen: vec![dev],
        };

        let msg = WireMessage::PushPaste(rec.clone());
        let framed = encode_frame(&msg).expect("encode");
        let len = u32::from_be_bytes(framed[..4].try_into().unwrap()) as usize;
        assert_eq!(len, framed.len() - 4);
        let decoded = decode_payload(&framed[4..]).expect("decode");
        assert_eq!(decoded, msg);
        assert_eq!(rec.plain_text_preview().as_deref(), Some("hello"));

        let qr = crate::pairing::QrPairingPayload {
            protocol_version: PROTOCOL_VERSION,
            device_id: dev,
            device_name: "PraBookPro".into(),
            iroh_node_id: Some("node123".into()),
            endpoints: vec![crate::types::EndpointAddr {
                ip: "100.121.82.75".into(),
                port: 14129,
                prefix_len: 32,
                tier: TransportTier::MeshVpn,
                interface_name: Some("utun4".into()),
                last_seen_ms: 0,
            }],
            pake_secret: [0xAB; 16],
            expires_at_ms: 1_800_000_000_000,
        };
        let uri = qr.to_uri().expect("qr encode");
        assert!(uri.starts_with(crate::pairing::QR_URI_PREFIX));
        let parsed = crate::pairing::QrPairingPayload::from_uri(&uri).expect("qr decode");
        assert_eq!(parsed, qr);
        assert_eq!(PlatformKind::MacOs.display_name(), "macOS");
    }

    #[test]
    fn circle_reconciliation_frames_roundtrip_and_legacy_variants_unchanged() {
        let cid = CircleId([3u8; 16]);
        let grant = CircleKeyGrant {
            circle_id: cid,
            key_epoch: 4,
            rotation_epoch_hash: [5u8; 32],
            circle_secret_epoch_key: [6u8; 32],
            verified: true,
        };
        for msg in [
            WireMessage::CircleSyncRequest {
                circle_id: cid,
                head_epoch: 2,
                head_hash: [1u8; 32],
                key_epoch_hash: None,
            },
            WireMessage::CircleSyncResponse {
                circle_id: cid,
                full_chain: false,
                epochs: vec![],
                key_grant: Some(grant.clone()),
            },
            WireMessage::CircleKeyGrant(grant),
            WireMessage::CircleKeyRotation {
                circle_id: cid,
                epoch: 4,
                circle_secret_epoch_key: [6u8; 32],
            },
        ] {
            let framed = encode_frame(&msg).unwrap();
            assert_eq!(decode_payload(&framed[4..]).unwrap(), msg);
        }
    }

    #[test]
    fn rejects_path_traversal_entries() {
        assert!(crate::types::validate_relative_path("docs/report.pdf").is_ok());
        assert!(crate::types::validate_relative_path("../secret.txt").is_err());
        assert!(crate::types::validate_relative_path("/etc/passwd").is_err());
        assert!(crate::types::validate_relative_path("C:foo.txt").is_err());
        assert!(crate::types::validate_relative_path("a\\b.txt").is_err());
    }
}
