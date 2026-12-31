use crate::circle::{CircleEpoch, CircleKeyGrant, DeviceProfile};
use crate::clipboard_download::SignedClipboardDownloadPolicy;
use crate::pairing::{NearbyPairingMessage, PairingMessage};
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

/// Encrypted envelope uploaded to an optional Tier 4 offline mailbox relay.
/// The relay sees every field here (routing tag, epoch number, creation time, lifetime) and the
/// size of `ciphertext` — never clipboard text, filenames, or device names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelayEnvelope {
    pub envelope_id: Uuid,
    /// `BLAKE3("unisync-relay-tag" || circle_id || epoch)` — lets the relay route without being
    /// told `circle_id`. It is not keyed: whoever knows the circle ID and epoch can compute it.
    pub circle_routing_tag: [u8; 32],
    pub epoch: u64,
    pub nonce: [u8; 24],
    /// XChaCha20-Poly1305 ciphertext of CBOR(`WireMessage`).
    pub ciphertext: Vec<u8>,
    pub created_at_ms: u64,
    pub ttl_secs: u64,
}

/// Persistent audience for an item and its mutations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SharingScope {
    Local,
    NonApple,
    Circle,
}

impl SharingScope {
    pub fn allows(self, platform: crate::PlatformKind) -> bool {
        match self {
            Self::Local => false,
            Self::NonApple => !platform.is_apple(),
            Self::Circle => true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplicaState {
    pub scope: SharingScope,
    pub base: PasteRecord,
    pub mutations: Vec<PasteMutation>,
}

/// An incoming clip may have been committed just before its receipt was lost.
/// Only the identity and deletion travel on this path, never the Undo payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplicaDeleteNotice {
    pub item_id: Uuid,
    pub origin: DeviceId,
    pub created: HlcTimestamp,
    pub deleted: HlcTimestamp,
    pub scope: SharingScope,
    pub space: crate::SpaceId,
}

/// Top-level wire message exchanged over QUIC / iroh streams (always inside TLS 1.3 mTLS
/// except `Pairing` which runs its own authenticated & encrypted SPAKE2 handshake).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum WireMessage {
    /// Initial handshake on every authenticated sync stream.
    Hello {
        protocol_version: u32,
        device: DeviceProfile,
        /// Echoed by the accepting peer before either side publishes a ready session.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session: Option<Uuid>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        head_hash: Option<[u8; 32]>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        route: Option<crate::types::TransportTier>,
        /// Authenticated iroh endpoint and relay hints, independent of the direct QUIC port.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        iroh_contact: Option<String>,
        /// Session this peer currently serves. Nil means none; absent means legacy negotiation.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        incumbent: Option<Uuid>,
        /// Per-process ephemeral boot ID so parallel dials from the same process are never
        /// mistaken for an abrupt restart abandoning an incumbent session.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        boot_id: Option<Uuid>,
        /// Absent on legacy peers. Never send a remote request without negotiation.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        remote_control: bool,
        /// Direct delete repair for an interrupted clipboard acknowledgement.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        delete_notices: bool,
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
    ReplicaHello,
    ReplicaRevisionHello,
    /// Applies only to existing matching records. Never grants delivery credit.
    ReplicaDeleteNotices(Vec<ReplicaDeleteNotice>),
    /// Exchange the latest signed receiving-device rule on a separate stream.
    ClipboardDownloadPolicyExchange {
        circle_id: CircleId,
        update: Option<SignedClipboardDownloadPolicy>,
    },
    ReplicaPush {
        state: Box<ReplicaState>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        revision_digest: Option<[u8; 32]>,
        live: bool,
        /// Temporary cross-Space copies terminate at the recipient. Outside
        /// ReplicaState so v1 revision digests and ordinary frames stay stable.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bridge_source: Option<crate::SpaceId>,
    },
    ReplicaAck {
        item_id: Uuid,
        digest: [u8; 32],
    },
    ReplicaDeclined {
        item_id: Uuid,
        digest: [u8; 32],
        reason: crate::ReplicaDeclineReason,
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
    /// Query a retained decision or the durable prefix of an interrupted file.
    FileTransferQuery {
        transfer_id: Uuid,
        file_index: Option<u32>,
    },
    FileTransferCheckpoint {
        transfer_id: Uuid,
        file_index: u32,
        offset: u64,
        completed: bool,
        /// The receiver supports announcing prefix verification progress before resumed data.
        #[serde(default)]
        resume_ready: bool,
    },
    /// Header on a dedicated long-lived QUIC/iroh bidirectional stream carrying a single file
    /// of unlimited size in constant RAM (`[u32_be chunk_len][bytes]...` terminated by `0u32`,
    /// followed by `FileTransferFileComplete`).
    FileTransferStreamOpen {
        transfer_id: Uuid,
        file_index: u32,
        start_offset: u64,
        expected_remaining_bytes: u64,
        /// Wait for a verified prefix before sending chunks. Only request after negotiation.
        #[serde(default)]
        wait_for_resume_ready: bool,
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
    /// Both peers selected this authenticated link for application traffic.
    SessionReady { session: Uuid },
    NearbyPairing(Box<NearbyPairingMessage>),
    FileTransferResumeReady {
        transfer_id: Uuid,
        file_index: u32,
        verified_bytes: u64,
        ready: bool,
    },
    /// Appended Personal-Circle-only variant syncing the user's own `UserIdentity` signing key
    /// (wrapped under Personal `circle_secret_epoch_key`) across their own Personal Circle devices
    /// so Team Circles group all their devices cleanly under one verified Person card.
    PersonalUserIdentitySync {
        user_id: crate::team::UserId,
        display_name: String,
        avatar_seed: u32,
        user_ed25519_pub: [u8; 32],
        nonce: [u8; 24],
        encrypted_user_secret: Vec<u8>,
        updated_at_ms: u64,
    },
    /// Only on a dedicated bidirectional stream over an authenticated personal link.
    RemoteControlRequest(crate::RemoteControlRequest),
    RemoteControlResponse(Box<crate::RemoteControlResponse>),
}

/// Serializes a `WireMessage` into a 4-byte big-endian length-prefixed CBOR frame.
pub fn encode_frame(msg: &WireMessage) -> Result<Vec<u8>, ProtocolError> {
    // Encode into the final frame. Large directory manifests must not allocate
    // a second payload buffer or grow without limit before the size check.
    struct FrameWriter {
        bytes: Vec<u8>,
        payload_size: usize,
    }
    impl std::io::Write for FrameWriter {
        fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
            self.payload_size = self.payload_size.saturating_add(data.len());
            if self.payload_size > MAX_FRAME_SIZE {
                return Err(std::io::Error::other("wire frame size exceeded"));
            }
            self.bytes.extend_from_slice(data);
            Ok(data.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut writer = FrameWriter {
        bytes: vec![0; 4],
        payload_size: 0,
    };
    if let Err(e) = ciborium::into_writer(msg, &mut writer) {
        if writer.payload_size > MAX_FRAME_SIZE {
            return Err(ProtocolError::FrameTooLarge {
                size: writer.payload_size,
                max: MAX_FRAME_SIZE,
            });
        }
        return Err(ProtocolError::Encode(e.to_string()));
    }
    let mut framed = writer.bytes;
    framed[..4].copy_from_slice(&(writer.payload_size as u32).to_be_bytes());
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
    fn replication_keeps_the_legacy_summary_wire_shape() {
        #[derive(Debug, PartialEq, Serialize, Deserialize)]
        enum LegacyMessage {
            SyncSummary {
                cursors: Vec<(DeviceId, HlcTimestamp)>,
                circle_epoch: u64,
            },
        }

        let legacy = LegacyMessage::SyncSummary { cursors: Vec::new(), circle_epoch: 2 };
        let mut payload = Vec::new();
        ciborium::into_writer(&legacy, &mut payload).unwrap();
        assert_eq!(decode_payload(&payload).unwrap(), WireMessage::SyncSummary {
            cursors: Vec::new(),
            circle_epoch: 2,
        });
        let hello = encode_frame(&WireMessage::ReplicaHello).unwrap();
        assert!(ciborium::from_reader::<LegacyMessage, _>(&hello[4..]).is_err());
        assert_eq!(decode_payload(&hello[4..]).unwrap(), WireMessage::ReplicaHello);
    }

    #[test]
    fn resumed_transfer_headers_negotiate_with_older_clients() {
        #[derive(Debug, PartialEq, Serialize, Deserialize)]
        enum LegacyMessage {
            FileTransferCheckpoint {
                transfer_id: Uuid,
                file_index: u32,
                offset: u64,
                completed: bool,
            },
            FileTransferStreamOpen {
                transfer_id: Uuid,
                file_index: u32,
                start_offset: u64,
                expected_remaining_bytes: u64,
            },
        }

        let transfer_id = Uuid::now_v7();
        let mut old = Vec::new();
        ciborium::into_writer(
            &LegacyMessage::FileTransferCheckpoint {
                transfer_id,
                file_index: 0,
                offset: 42,
                completed: false,
            },
            &mut old,
        ).unwrap();
        assert!(matches!(
            decode_payload(&old).unwrap(),
            WireMessage::FileTransferCheckpoint { resume_ready: false, .. }
        ));

        let new = encode_frame(&WireMessage::FileTransferStreamOpen {
            transfer_id,
            file_index: 0,
            start_offset: 42,
            expected_remaining_bytes: 17,
            wait_for_resume_ready: false,
        }).unwrap();
        assert_eq!(
            ciborium::from_reader::<LegacyMessage, _>(&new[4..]).unwrap(),
            LegacyMessage::FileTransferStreamOpen {
                transfer_id,
                file_index: 0,
                start_offset: 42,
                expected_remaining_bytes: 17,
            }
        );
    }

    #[test]
    fn roundtrip_wire_frame_and_qr_uri() {
        let dev = DeviceId::from_ed25519_pub(&[7u8; 32]);
        let item_id = Uuid::now_v7();
        let rec = PasteRecord {
            id: item_id,
            origin_device_id: dev,
            created_hlc: HlcTimestamp::new(1_733_500_000_000, 1, dev),
            updated_hlc: HlcTimestamp::new(1_733_500_000_000, 1, dev),
            copied_hlc: None,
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
            otp_info: None,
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

    #[test]
    fn personal_user_identity_sync_roundtrips_and_team_wire_is_disjoint() {
        let user_pub = [0x5Au8; 32];
        let user_id = crate::team::UserId::from_ed25519_pub(&user_pub);
        let msg = WireMessage::PersonalUserIdentitySync {
            user_id,
            display_name: "Maya Lin".into(),
            avatar_seed: 0xDEAD_BEEF,
            user_ed25519_pub: user_pub,
            nonce: [0x33u8; 24],
            encrypted_user_secret: vec![0x77; 48],
            updated_at_ms: 1_750_000_000_000,
        };
        let framed = encode_frame(&msg).expect("encode PersonalUserIdentitySync");
        let decoded = decode_payload(&framed[4..]).expect("decode PersonalUserIdentitySync");
        assert_eq!(decoded, msg);

        // TeamWireMessage payloads must NOT decode as Personal WireMessage and vice versa
        let team_msg = crate::team::TeamWireMessage::TeamHeartbeat {
            team_circle_id: crate::team::TeamCircleId([0x44; 16]),
            timestamp_ms: 1_750_000_000_001,
        };
        let team_frame = crate::team::encode_team_frame(&team_msg).expect("encode team frame");
        assert!(decode_payload(&team_frame[4..]).is_err());
        assert!(crate::team::decode_team_payload(&framed[4..]).is_err());
    }
}
