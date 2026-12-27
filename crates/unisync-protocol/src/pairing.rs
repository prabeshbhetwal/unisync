use crate::circle::{is_valid_wire_device_name, CircleSnapshot, DeviceProfile};
use crate::types::{CircleId, DeviceId, EndpointAddr, PlatformKind};
use crate::wire::ProtocolError;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use serde::{Deserialize, Serialize};

/// Pairing ciphersuite identifier frozen into the SPAKE2 transcript.
///
/// This is SPAKE2 over Ed25519 as implemented by the `spake2` crate (compatible with
/// python-spake2) with an additional transcript hash and key confirmation. It is not the
/// RFC 9382 encoding.
pub const PAIRING_CIPHERSUITE: &str = "SPAKE2-Ed25519-SHA256-HKDF-SHA256-CHACHA20POLY1305";

/// QR URI prefix (`unisync://pair/v1/<base64url-cbor>`).
pub const QR_URI_PREFIX: &str = "unisync://pair/v1/";

/// Ephemeral pairing credential mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PairingMode {
    /// 6-digit uniform decimal PIN (`000000`–`999999`), 1 attempt per generation.
    Pin6,
    /// High-entropy 128-bit secret scanned from QR code (still runs full SPAKE2!).
    QrSecret,
}

/// QR payload rendered by an existing circle member for zero-typing mobile/desktop pairing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QrPairingPayload {
    pub protocol_version: u32,
    pub device_id: DeviceId,
    pub device_name: String,
    pub iroh_node_id: Option<String>,
    pub endpoints: Vec<EndpointAddr>,
    /// 16 random bytes (128-bit secret fed into SPAKE2 as password).
    pub pake_secret: [u8; 16],
    pub expires_at_ms: u64,
}

impl QrPairingPayload {
    pub fn to_uri(&self) -> Result<String, ProtocolError> {
        let mut raw = Vec::new();
        ciborium::into_writer(self, &mut raw)
            .map_err(|e| ProtocolError::Encode(e.to_string()))?;
        Ok(format!("{QR_URI_PREFIX}{}", URL_SAFE_NO_PAD.encode(raw)))
    }

    pub fn from_uri(uri: &str) -> Result<Self, ProtocolError> {
        let encoded = uri
            .strip_prefix(QR_URI_PREFIX)
            .ok_or_else(|| ProtocolError::InvalidMessage("invalid QR URI prefix".into()))?;
        let raw = URL_SAFE_NO_PAD
            .decode(encoded)
            .map_err(|e| ProtocolError::Decode(e.to_string()))?;
        ciborium::from_reader(raw.as_slice()).map_err(|e| ProtocolError::Decode(e.to_string()))
    }

    /// The device name in the code, if it can safely be shown in a confirmation. The name is
    /// chosen by whoever created the code; the joined device must also prove `device_id`.
    pub fn display_name(&self) -> Option<&str> {
        let name = self.device_name.trim();
        is_valid_wire_device_name(name).then_some(name)
    }
}

/// Encrypted identity proof carried inside `PairingOffer` (Acceptor -> Initiator).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EncryptedAcceptorBundle {
    pub profile: DeviceProfile,
    /// Ed25519 signature over `b"unisync-pair-acceptor-v1" || transcript_hash`.
    pub identity_signature: Vec<u8>,
}

/// Encrypted identity proof carried inside `PairingProof` (Initiator -> Acceptor).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EncryptedInitiatorBundle {
    pub profile: DeviceProfile,
    /// Ed25519 signature over `b"unisync-pair-initiator-v1" || transcript_hash`.
    pub identity_signature: Vec<u8>,
}

/// Encrypted commit payload (Acceptor -> Initiator) delivering the newly signed circle epoch + epoch key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EncryptedCommitBundle {
    pub circle_snapshot: CircleSnapshot,
}

/// Step 1: Initiator -> Acceptor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingIntent {
    pub protocol_version: u32,
    pub mode: PairingMode,
    pub session_id: [u8; 16],
    pub initiator_nonce: [u8; 16],
    pub initiator_device_id: DeviceId,
    pub pake_msg_a: Vec<u8>,
}

/// Step 2: Acceptor -> Initiator (identity bundle encrypted under `k_handshake_aead`!).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingOffer {
    pub session_id: [u8; 16],
    pub acceptor_nonce: [u8; 16],
    pub acceptor_device_id: DeviceId,
    pub pake_msg_b: Vec<u8>,
    pub confirm_acceptor: [u8; 32],
    /// ChaCha20-Poly1305 ciphertext of `EncryptedAcceptorBundle` (AAD = transcript_hash).
    pub encrypted_acceptor_bundle: Vec<u8>,
}

/// Step 3: Initiator -> Acceptor (identity bundle encrypted under `k_handshake_aead`!).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingProof {
    pub session_id: [u8; 16],
    pub confirm_initiator: [u8; 32],
    /// ChaCha20-Poly1305 ciphertext of `EncryptedInitiatorBundle` (AAD = transcript_hash).
    pub encrypted_initiator_bundle: Vec<u8>,
}

/// Step 4: Acceptor -> Initiator (delivers signed CircleEpoch + epoch key encrypted under `k_handshake_aead`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingCommit {
    pub session_id: [u8; 16],
    pub commit_receipt: [u8; 32],
    /// ChaCha20-Poly1305 ciphertext of `EncryptedCommitBundle` (AAD = transcript_hash).
    pub encrypted_commit_bundle: Vec<u8>,
}

/// Abort / rejection frame with non-oracle error reason.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingCancel {
    pub session_id: [u8; 16],
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PairingMessage {
    Intent(PairingIntent),
    Offer(PairingOffer),
    Proof(PairingProof),
    Commit(PairingCommit),
    Cancel(PairingCancel),
}

/// Device and circle information shared over a dedicated, mutually authenticated LAN connection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NearbyPairingDevice {
    pub profile: DeviceProfile,
    pub circle_id: CircleId,
    pub has_other_members: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum NearbyPairingMessage {
    Request(NearbyPairingDevice),
    Waiting(NearbyPairingDevice),
    Approved,
    Rejected(String),
    Circle(Box<CircleSnapshot>),
    Joined,
    /// Opens an exchange in which both people compare a code and approve. Carries only what the
    /// other person needs in order to recognise this device.
    Hello(NearbyPairingHello),
    /// The receiver's introduction and its nonce, sent after it holds the requester's commitment.
    Challenge(NearbyPairingChallenge),
    /// The requester's nonce, which must match the commitment in `Hello`.
    Reveal([u8; 32]),
    /// Sent by each side once its own user approved. Full details are shared only here.
    Confirmed(NearbyPairingDevice),
}

/// First message of a nearby pairing request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NearbyPairingHello {
    pub device_name: String,
    pub platform: PlatformKind,
    pub has_other_members: bool,
    /// Commitment to the nonce sent later in `Reveal`.
    pub commitment: [u8; 32],
}

/// Reply to [`NearbyPairingHello`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NearbyPairingChallenge {
    pub device_name: String,
    pub platform: PlatformKind,
    pub nonce: [u8; 32],
}
