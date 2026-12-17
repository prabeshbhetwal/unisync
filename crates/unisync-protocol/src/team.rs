//! Cryptographically quarantined LAN Team Circle & selective batch dispatch wire protocol.
//!
//! All Team Circle messages run strictly on dedicated QUIC ALPNs (`/unisync/team/*`)
//! and use [`TeamWireMessage`], which is structurally disjoint from Personal [`crate::WireMessage`].

use crate::circle::DeviceProfile;
use crate::types::{
    validate_relative_path, ColorInfo, DeviceId, EndpointAddr, PasteRepresentation, PasteType,
    TransferResumeOffset,
};
use crate::wire::ProtocolError;
use crate::{MAX_FRAME_SIZE, MAX_TEAM_NAME_BYTES, TEAM_QR_URI_PREFIX};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use serde::{Deserialize, Serialize};
use std::fmt;
use uuid::Uuid;

/// Domain separation prefix for deriving `UserId` from a person's Ed25519 public key.
pub const USER_ID_HASH_DOMAIN: &[u8] = b"unisync-user-id-v1";

/// Domain separation prefix for `UserDeviceBinding` signatures.
pub const USER_DEVICE_BINDING_DOMAIN: &[u8] = b"unisync-user-device-bind-v1";

/// Domain separation prefix for signed `TeamEpoch` payloads (distinct from Personal `CircleEpoch`).
pub const TEAM_EPOCH_SIGNING_DOMAIN: &[u8] = b"unisync-team-epoch-v1";

/// Stable 128-bit Team Circle identifier (strictly distinct newtype from Personal `CircleId`).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct TeamCircleId(pub [u8; 16]);

impl TeamCircleId {
    pub fn to_hex(&self) -> String {
        hex::encode(self.0)
    }

    pub fn from_hex(s: &str) -> Result<Self, hex::FromHexError> {
        let bytes = hex::decode(s)?;
        if bytes.len() != 16 {
            return Err(hex::FromHexError::InvalidStringLength);
        }
        let mut arr = [0u8; 16];
        arr.copy_from_slice(&bytes);
        Ok(Self(arr))
    }
}

impl fmt::Debug for TeamCircleId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "TeamCircleId({})", self.to_hex())
    }
}

impl fmt::Display for TeamCircleId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hex())
    }
}

/// Stable 128-bit cryptographic Person identifier:
/// `BLAKE3("unisync-user-id-v1" || user_ed25519_pub)[0..16]`.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct UserId(pub [u8; 16]);

impl UserId {
    pub fn from_ed25519_pub(user_pub: &[u8; 32]) -> Self {
        let mut h = blake3::Hasher::new();
        h.update(USER_ID_HASH_DOMAIN);
        h.update(user_pub);
        let mut out = [0u8; 16];
        out.copy_from_slice(&h.finalize().as_bytes()[..16]);
        Self(out)
    }

    pub fn to_hex(&self) -> String {
        hex::encode(self.0)
    }

    pub fn from_hex(s: &str) -> Result<Self, hex::FromHexError> {
        let bytes = hex::decode(s)?;
        if bytes.len() != 16 {
            return Err(hex::FromHexError::InvalidStringLength);
        }
        let mut arr = [0u8; 16];
        arr.copy_from_slice(&bytes);
        Ok(Self(arr))
    }
}

impl fmt::Debug for UserId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "UserId({})", self.to_hex())
    }
}

impl fmt::Display for UserId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hex())
    }
}

/// Sender-local grouping ID across a multi-recipient split batch (e.g., 10 + 6 + 2 = 18).
/// NEVER transmitted on the wire to recipients to preserve zero cross-recipient metadata leakage.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct BatchId(pub Uuid);

impl BatchId {
    pub fn new() -> Self {
        Self(Uuid::now_v7())
    }
}

impl Default for BatchId {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for BatchId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "BatchId({})", self.0)
    }
}

impl fmt::Display for BatchId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Per-recipient-device wire dispatch identifier. Unique per `(recipient_device, delivery)`.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct DispatchId(pub Uuid);

impl DispatchId {
    pub fn new() -> Self {
        Self(Uuid::now_v7())
    }
}

impl Default for DispatchId {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for DispatchId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "DispatchId({})", self.0)
    }
}

impl fmt::Display for DispatchId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Validates and normalizes a Team Circle name or user display name.
///
/// Trims surrounding whitespace and rejects empty names, control characters,
/// and names exceeding [`MAX_TEAM_NAME_BYTES`] (64) UTF-8 bytes.
pub fn validate_team_name(raw: &str) -> Result<String, ProtocolError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ProtocolError::InvalidMessage(
            "team_name must not be empty".into(),
        ));
    }
    if trimmed.len() > MAX_TEAM_NAME_BYTES {
        return Err(ProtocolError::InvalidMessage(format!(
            "team_name exceeds {MAX_TEAM_NAME_BYTES} bytes"
        )));
    }
    if trimmed.chars().any(char::is_control) {
        return Err(ProtocolError::InvalidMessage(
            "team_name must not contain control characters".into(),
        ));
    }
    Ok(trimmed.to_string())
}

/// Validates a wire-received Team Circle name or user display name without altering its signed bytes.
pub fn is_valid_wire_team_name(name: &str) -> bool {
    !name.trim().is_empty()
        && name.len() <= MAX_TEAM_NAME_BYTES
        && !name.chars().any(char::is_control)
}

/// Validates a 1–2 character uppercase ASCII alphanumeric Team Circle monogram (CD-13).
pub fn validate_team_monogram(raw: &str) -> Result<String, ProtocolError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 2 {
        return Err(ProtocolError::InvalidMessage(
            "team monogram must be 1-2 uppercase ASCII alphanumeric characters".into(),
        ));
    }
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
    {
        return Err(ProtocolError::InvalidMessage(
            "team monogram must contain only uppercase ASCII letters or digits".into(),
        ));
    }
    Ok(trimmed.to_string())
}

/// Deterministically derives a valid 1–2 character uppercase ASCII alphanumeric monogram
/// from a Team Circle name (e.g., `"Design Sprint"` -> `"DS"`, `"Studio"` -> `"ST"`, fallback `"TM"`).
pub fn derive_team_monogram(name: &str) -> String {
    let words: Vec<&str> = name
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let derived = if words.len() >= 2 {
        let mut s = String::with_capacity(2);
        if let Some(c0) = words[0].chars().next() {
            s.push(c0.to_ascii_uppercase());
        }
        if let Some(c1) = words[1].chars().next() {
            s.push(c1.to_ascii_uppercase());
        }
        s
    } else if let Some(word) = words.first() {
        word.chars()
            .take(2)
            .map(|c| c.to_ascii_uppercase())
            .collect()
    } else {
        String::new()
    };
    if derived.is_empty() {
        "TM".to_string()
    } else {
        derived
    }
}

/// Public human profile shared inside Team Circles.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamUserProfile {
    pub user_id: UserId,
    /// Human display name (e.g., `"Maya Lin"`), validated `<= 64` UTF-8 bytes, no control chars.
    pub display_name: String,
    /// Deterministic avatar/monogram tint seed.
    pub avatar_seed: u32,
    /// Long-term person Ed25519 verifying key proving ownership of all devices under this Person card.
    pub user_ed25519_pub: [u8; 32],
}

/// Cryptographic proof that `user_ed25519_pub` owns `device_profile.device_id`.
/// Prevents any coworker from attaching their device under another teammate's Person card.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserDeviceBinding {
    pub user_id: UserId,
    pub device_id: DeviceId,
    pub issued_at_ms: u64,
    /// Ed25519 signature (64 bytes) by `user_ed25519_secret` over [`UserDeviceBinding::signing_bytes`].
    pub signature: Vec<u8>,
}

impl UserDeviceBinding {
    /// Returns the exact domain-separated bytes signed by `user_ed25519_secret`:
    /// `b"unisync-user-device-bind-v1" || user_id || user_ed25519_pub || device_id || device_ed25519_pub || issued_at_ms_be`.
    pub fn signing_bytes(
        user_id: UserId,
        user_ed25519_pub: &[u8; 32],
        device_id: DeviceId,
        device_ed25519_pub: &[u8; 32],
        issued_at_ms: u64,
    ) -> Vec<u8> {
        let mut buf = Vec::with_capacity(USER_DEVICE_BINDING_DOMAIN.len() + 16 + 32 + 16 + 32 + 8);
        buf.extend_from_slice(USER_DEVICE_BINDING_DOMAIN);
        buf.extend_from_slice(&user_id.0);
        buf.extend_from_slice(user_ed25519_pub);
        buf.extend_from_slice(&device_id.0);
        buf.extend_from_slice(device_ed25519_pub);
        buf.extend_from_slice(&issued_at_ms.to_be_bytes());
        buf
    }
}

/// Member role inside a Team Circle (lower discriminant = higher governance authority).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum TeamRole {
    Host = 0,
    CoHost = 1,
    Member = 2,
}

impl TeamRole {
    pub fn as_u8(self) -> u8 {
        self as u8
    }

    pub fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::Host),
            1 => Some(Self::CoHost),
            2 => Some(Self::Member),
            _ => None,
        }
    }
}

/// A verified teammate plus their bound devices inside a signed Team Circle epoch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamUserEntry {
    pub profile: TeamUserProfile,
    pub role: TeamRole,
    /// Active devices proven to belong to this user (sorted by `device_id`).
    pub devices: Vec<TeamDeviceEntry>,
}

/// A single verified device belonging to a [`TeamUserEntry`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamDeviceEntry {
    pub profile: DeviceProfile,
    pub binding: UserDeviceBinding,
    pub added_at_ms: u64,
}

/// Team Circle lifetime policy.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TeamTtlMode {
    /// Ad-hoc session (default 4h from creation/extension, or until Host dissolves).
    #[default]
    EphemeralSession,
    /// Expires at end of local workday (rolling 12h / local 23:59).
    Today,
    /// Persistent LAN team until explicitly dissolved or departed.
    Persistent,
}

impl TeamTtlMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::EphemeralSession => "ephemeral_session",
            Self::Today => "today",
            Self::Persistent => "persistent",
        }
    }

    pub fn from_str_loose(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "ephemeral_session" | "session" | "ephemeral" => Some(Self::EphemeralSession),
            "today" => Some(Self::Today),
            "persistent" => Some(Self::Persistent),
            _ => None,
        }
    }
}

/// How new devices/teammates are permitted to join a Team Circle.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TeamJoinPolicy {
    #[default]
    CodeAndNearby,
    CodeOrQrOnly,
    Locked,
}

impl TeamJoinPolicy {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::CodeAndNearby => "code_and_nearby",
            Self::CodeOrQrOnly => "code_or_qr_only",
            Self::Locked => "locked",
        }
    }

    pub fn from_str_loose(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "code_and_nearby" | "both" => Some(Self::CodeAndNearby),
            "code_or_qr_only" | "code" => Some(Self::CodeOrQrOnly),
            "locked" => Some(Self::Locked),
            _ => None,
        }
    }
}

/// Recipient local auto-accept policy for incoming Team Circle dispatches (always `AskEveryTime` by default).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TeamAutoAcceptPolicy {
    #[default]
    AskEveryTime,
    AutoAcceptUnder10Mb,
    AutoAcceptAll,
}

impl TeamAutoAcceptPolicy {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::AskEveryTime => "ask_every_time",
            Self::AutoAcceptUnder10Mb => "auto_accept_under_10mb",
            Self::AutoAcceptAll => "auto_accept_all",
        }
    }

    pub fn from_str_loose(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "ask_every_time" | "ask" => Some(Self::AskEveryTime),
            "auto_accept_under_10mb" | "under_10mb" => Some(Self::AutoAcceptUnder10Mb),
            "auto_accept_all" | "all" => Some(Self::AutoAcceptAll),
            _ => None,
        }
    }
}

/// Signed circle-wide security & lifecycle policy (invariant Aether Cyan visual plane per CD-13).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamCirclePolicy {
    pub name: String,
    /// 1–2 uppercase ASCII alphanumeric monogram differentiating multiple concurrent Team Circles.
    pub monogram: String,
    pub ttl_mode: TeamTtlMode,
    /// `None` only when `ttl_mode == TeamTtlMode::Persistent`.
    pub expires_at_ms: Option<u64>,
    pub join_policy: TeamJoinPolicy,
    /// Enforces `on_lan()` check for all connections (default: `true`).
    pub lan_only: bool,
    /// Opt-in allowance for Tailscale / WireGuard / ZeroTier mesh interfaces (default: `false`).
    pub allow_mesh_vpn: bool,
    /// Allows active members to self-admit their own additional devices via `UserDeviceBinding`.
    pub allow_self_device_addition: bool,
    /// Hides human-readable room name from unauthenticated `_unisync-team._tcp.local.` TXT records.
    pub stealth_mdns: bool,
}

/// Signed membership or governance action in a Team Circle epoch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum TeamAction {
    Create {
        founder_user: TeamUserProfile,
        founder_device: TeamDeviceEntry,
        policy: TeamCirclePolicy,
    },
    AddDevice {
        user: TeamUserProfile,
        role: TeamRole,
        device: TeamDeviceEntry,
    },
    SetRole {
        target_user_id: UserId,
        new_role: TeamRole,
    },
    TransferHost {
        new_host_user_id: UserId,
    },
    UpdatePolicy {
        policy: TeamCirclePolicy,
    },
    UpdateDeviceProfile {
        device: TeamDeviceEntry,
    },
    UpdateUserProfile {
        profile: TeamUserProfile,
    },
    RevokeDevice {
        target_device_id: DeviceId,
        reason: String,
    },
    RevokeUser {
        target_user_id: UserId,
        reason: String,
    },
    LeaveDevice {
        leaving_device_id: DeviceId,
    },
    LeaveUser {
        leaving_user_id: UserId,
        /// Additional signature by `user_ed25519` authorizing full-user departure.
        user_signature: Vec<u8>,
    },
    /// Host-triggered key rotation (issued immediately after a voluntary Leave or manual rekey).
    RotateKey {
        reason: String,
    },
    /// Terminal epoch permanently ending the Team Circle.
    Dissolve {
        reason: String,
    },
}

/// Unsigned canonical payload signed by `author_device_id` to produce a [`TeamEpoch`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamEpochBody {
    pub team_circle_id: TeamCircleId,
    pub epoch: u64,
    pub prev_epoch_hash: [u8; 32],
    pub author_device_id: DeviceId,
    pub author_user_id: UserId,
    pub timestamp_ms: u64,
    pub action: TeamAction,
    pub policy: TeamCirclePolicy,
    /// Active users (sorted by `user_id`), each containing their active devices (sorted by `device_id`).
    pub users: Vec<TeamUserEntry>,
    pub revoked_user_ids: Vec<UserId>,
    pub revoked_device_ids: Vec<DeviceId>,
    pub dissolved: bool,
}

/// Tamper-evident, hash-chained membership epoch for a LAN Team Circle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamEpoch {
    pub body: TeamEpochBody,
    /// Ed25519 signature by `body.author_device_id` over
    /// `b"unisync-team-epoch-v1" || canonical_cbor(body)`.
    pub signature: Vec<u8>,
}

impl TeamEpoch {
    /// Returns the domain-separated bytes signed by the authorizing device's Ed25519 key.
    pub fn signing_bytes(&self) -> Result<Vec<u8>, ProtocolError> {
        Self::body_signing_bytes(&self.body)
    }

    /// Returns the domain-separated signing bytes directly from a [`TeamEpochBody`].
    pub fn body_signing_bytes(body: &TeamEpochBody) -> Result<Vec<u8>, ProtocolError> {
        let mut buf = TEAM_EPOCH_SIGNING_DOMAIN.to_vec();
        ciborium::into_writer(body, &mut buf)
            .map_err(|e| ProtocolError::Encode(e.to_string()))?;
        Ok(buf)
    }

    /// Computes the BLAKE3-256 hash of this signed epoch for hash-chaining to `epoch + 1`.
    pub fn epoch_hash(&self) -> Result<[u8; 32], ProtocolError> {
        let mut buf = Vec::new();
        ciborium::into_writer(self, &mut buf)
            .map_err(|e| ProtocolError::Encode(e.to_string()))?;
        Ok(*blake3::hash(&buf).as_bytes())
    }
}

/// Encrypted Team Circle state transferred ONLY during authenticated join or mTLS sync.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamCircleSnapshot {
    pub latest_epoch: TeamEpoch,
    pub epoch_chain: Vec<TeamEpoch>,
    /// 256-bit secret rotated on Create, Revoke*, RotateKey. Used ONLY for blinded mDNS `ptag`
    /// presence derivation & domain-separated Team MACs — NEVER for Personal Circle relay keys.
    pub team_secret_epoch_key: [u8; 32],
    pub key_epoch_hash: [u8; 32],
}

impl fmt::Debug for TeamCircleSnapshot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TeamCircleSnapshot")
            .field("latest_epoch", &self.latest_epoch)
            .field("epoch_chain_len", &self.epoch_chain.len())
            .field("team_secret_epoch_key", &"[REDACTED]")
            .field("key_epoch_hash", &self.key_epoch_hash)
            .finish()
    }
}

/// Authenticated delivery of the rotated Team Circle epoch secret over `/unisync/team/1`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamKeyGrant {
    pub team_circle_id: TeamCircleId,
    pub key_epoch: u64,
    pub rotation_epoch_hash: [u8; 32],
    pub team_secret_epoch_key: [u8; 32],
}

impl fmt::Debug for TeamKeyGrant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TeamKeyGrant")
            .field("team_circle_id", &self.team_circle_id)
            .field("key_epoch", &self.key_epoch)
            .field("rotation_epoch_hash", &self.rotation_epoch_hash)
            .field("team_secret_epoch_key", &"[REDACTED]")
            .finish()
    }
}

/// QR invite payload for Team Circles (`unisync://team/v1/<base64url-cbor>`).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamQrInvitePayload {
    pub protocol_version: u32,
    pub team_circle_id: TeamCircleId,
    pub team_name: String,
    pub host_device_id: DeviceId,
    pub host_user_name: String,
    pub endpoints: Vec<EndpointAddr>,
    /// 128-bit ephemeral SPAKE2 password.
    pub pake_secret: [u8; 16],
    pub expires_at_ms: u64,
}

impl fmt::Debug for TeamQrInvitePayload {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TeamQrInvitePayload")
            .field("protocol_version", &self.protocol_version)
            .field("team_circle_id", &self.team_circle_id)
            .field("team_name", &self.team_name)
            .field("host_device_id", &self.host_device_id)
            .field("host_user_name", &self.host_user_name)
            .field("endpoints", &self.endpoints)
            .field("pake_secret", &"[REDACTED]")
            .field("expires_at_ms", &self.expires_at_ms)
            .finish()
    }
}

impl TeamQrInvitePayload {
    pub fn to_uri(&self) -> Result<String, ProtocolError> {
        let mut raw = Vec::new();
        ciborium::into_writer(self, &mut raw)
            .map_err(|e| ProtocolError::Encode(e.to_string()))?;
        Ok(format!(
            "{TEAM_QR_URI_PREFIX}{}",
            URL_SAFE_NO_PAD.encode(raw)
        ))
    }

    pub fn from_uri(uri: &str) -> Result<Self, ProtocolError> {
        let encoded = uri
            .strip_prefix(TEAM_QR_URI_PREFIX)
            .ok_or_else(|| ProtocolError::InvalidMessage("invalid Team QR URI prefix".into()))?;
        let raw = URL_SAFE_NO_PAD
            .decode(encoded)
            .map_err(|e| ProtocolError::Decode(e.to_string()))?;
        ciborium::from_reader(raw.as_slice())
            .map_err(|e| ProtocolError::Decode(e.to_string()))
    }
}

/// Ephemeral SPAKE2 Team Circle joining credential mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TeamJoinMode {
    RoomCode6,
    QrSecret,
}

/// Encrypted identity & room proof carried inside `TeamWireMessage::TeamJoinOffer` (Host -> Joiner).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EncryptedTeamHostBundle {
    pub host_user_profile: TeamUserProfile,
    pub host_device_profile: DeviceProfile,
    pub team_name: String,
    pub team_circle_id: TeamCircleId,
    /// Ed25519 signature by `host_device_profile.ed25519_pub` over the domain-separated join transcript.
    pub host_transcript_sig: Vec<u8>,
}

/// Encrypted identity & binding proof carried inside `TeamWireMessage::TeamJoinProof` (Joiner -> Host).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EncryptedTeamJoinerBundle {
    pub user_profile: TeamUserProfile,
    pub device_profile: DeviceProfile,
    pub binding: UserDeviceBinding,
    /// Ed25519 signature by `device_profile.ed25519_pub` over the domain-separated join transcript.
    pub joiner_transcript_sig: Vec<u8>,
}

/// Lightweight manifest entry sent in `TeamDispatchOffer` BEFORE any large blobs move.
/// Enables instant Edge Arrival Blade previews and `Pick Items…` selective acceptance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamOfferItemSummary {
    pub item_index: u32,
    /// Fresh per-dispatch item UUID (never leaks sender's internal Personal `PasteRecord::id`).
    pub team_item_id: Uuid,
    pub primary_type: PasteType,
    pub title_preview: String,
    pub content_hash: [u8; 32],
    pub total_size_bytes: u64,
    pub is_code_snippet: bool,
    pub code_language: Option<String>,
    pub color_info: Option<ColorInfo>,
    /// Optional small preview thumbnail (`<= 32 KiB` WebP/PNG) for instant arrival blade visuals.
    pub thumbnail_bytes: Option<Vec<u8>>,
    /// Relative filenames when `primary_type == PasteType::File` (validated against traversal!).
    pub file_names: Vec<String>,
    /// True if sender explicitly overrode Sensitive Item Shield (advisory badge for recipient).
    pub marked_sensitive: bool,
}

impl TeamOfferItemSummary {
    /// Validates every relative filename in `file_names` against path traversal and unsafe OS names.
    pub fn validate_file_paths(&self) -> Result<(), String> {
        for name in &self.file_names {
            validate_relative_path(name)?;
        }
        Ok(())
    }
}

/// Sanitized multi-representation payload delivered AFTER recipient consent.
/// Intentionally strips sender's private tags, Personal `relay_seen`, Personal `HlcTimestamp`,
/// and `source_app_id`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamItemPayload {
    pub item_index: u32,
    pub team_item_id: Uuid,
    pub primary_type: PasteType,
    pub content_hash: [u8; 32],
    /// Inline representations + `BlobRef` descriptors streamed over `/unisync/team/1`.
    pub representations: Vec<PasteRepresentation>,
    pub is_code_snippet: bool,
    pub code_language: Option<String>,
    pub color_info: Option<ColorInfo>,
    pub ocr_text: Option<String>,
    pub total_size_bytes: u64,
}

impl TeamItemPayload {
    /// Validates all file paths in any `FileEntry` manifest or `BlobRef::file_name` against traversal.
    pub fn validate_file_paths(&self) -> Result<(), String> {
        for rep in &self.representations {
            if let Some(blob) = &rep.blob_ref {
                for entry in &blob.file_manifest {
                    validate_relative_path(&entry.relative_path)?;
                }
                if let Some(name) = &blob.file_name {
                    if name.contains('/') {
                        return Err(format!("invalid file_name: {name}"));
                    }
                    validate_relative_path(name)
                        .map_err(|e| format!("invalid file_name ({name}): {e}"))?;
                }
            }
        }
        Ok(())
    }
}

/// Recipient consent decision for a `TeamDispatchOffer`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum TeamConsentDecision {
    AcceptAll,
    /// Recipient used `Pick Items…` to accept a subset of indices (unselected blobs never sent).
    AcceptSubset { accepted_indices: Vec<u32> },
    Declined { reason: Option<String> },
}

/// Top-level wire protocol enum strictly isolated to `/unisync/team/*` ALPNs.
/// Structurally CANNOT represent Personal Circle `PushPaste`, `ReplicaPush`, or `SyncSummary`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[allow(clippy::large_enum_variant)]
pub enum TeamWireMessage {
    // ── Control & Presence (/unisync/team/1) ───────────────────────────────────────────
    TeamHello {
        protocol_version: u32,
        team_circle_id: TeamCircleId,
        team_epoch: u64,
        head_hash: [u8; 32],
        sender_user_id: UserId,
        sender_device: DeviceProfile,
        boot_id: Uuid,
    },
    TeamHeartbeat {
        team_circle_id: TeamCircleId,
        timestamp_ms: u64,
    },
    TeamEpochSyncRequest {
        team_circle_id: TeamCircleId,
        head_epoch: u64,
        head_hash: [u8; 32],
        key_epoch_hash: [u8; 32],
    },
    TeamEpochSyncResponse {
        team_circle_id: TeamCircleId,
        full_chain: bool,
        epochs: Vec<TeamEpoch>,
        key_grant: Option<TeamKeyGrant>,
    },
    TeamEpochUpdate(TeamEpoch),
    TeamKeyGrant(TeamKeyGrant),
    /// Best-effort notice delivering the signed chain prefix up to revocation (no future keys).
    TeamRevocationNotice {
        team_circle_id: TeamCircleId,
        epochs_until_revocation: Vec<TeamEpoch>,
    },
    /// Active member asking Host to admit another of their own verified personal devices.
    TeamSelfDeviceAdmissionRequest {
        team_circle_id: TeamCircleId,
        device: TeamDeviceEntry,
    },

    // ── Selective Push-Only Batch Dispatch (/unisync/team/1) ───────────────────────────
    /// Step 1 (Sender -> Recipient Device): Manifest-only offer (zero large blobs yet).
    TeamDispatchOffer {
        team_circle_id: TeamCircleId,
        dispatch_id: DispatchId,
        sender_user_id: UserId,
        sender_user_name: String,
        sender_device_id: DeviceId,
        sender_device_name: String,
        items: Vec<TeamOfferItemSummary>,
        total_bytes: u64,
        /// Private per-recipient note (never shared with other teammates in the sender's batch).
        note: Option<String>,
        /// Optional item retention hint (e.g. session end or 15m for overridden sensitive items).
        expires_at_ms: Option<u64>,
        created_at_ms: u64,
    },
    /// Step 2 (Recipient -> Sender): Immediate receipt proving Edge Arrival Blade was queued.
    TeamDispatchOfferAck {
        dispatch_id: DispatchId,
        received_at_ms: u64,
    },
    /// Step 3 (Recipient -> Sender): Consent Guard decision plus optional resume offsets.
    TeamDispatchResponse {
        dispatch_id: DispatchId,
        decision: TeamConsentDecision,
        resume_offsets: Vec<TransferResumeOffset>,
    },
    /// Step 4 (Sender -> Recipient): Inline clipboard payloads for accepted items.
    TeamDispatchInlineBatch {
        dispatch_id: DispatchId,
        payloads: Vec<TeamItemPayload>,
    },
    /// Step 5 (Sender -> Recipient, dedicated bidi QUIC stream per large blob/file).
    TeamDispatchStreamOpen {
        dispatch_id: DispatchId,
        item_index: u32,
        file_index: u32,
        blob_hash: [u8; 32],
        start_offset: u64,
        expected_remaining_bytes: u64,
    },
    TeamDispatchStreamComplete {
        dispatch_id: DispatchId,
        item_index: u32,
        file_index: u32,
        blake3_hash: [u8; 32],
        full_blob_hash: bool,
    },
    /// Step 6 (Recipient -> Sender): Cryptographic BLAKE3-256 verification receipt.
    TeamDispatchCompleteAck {
        dispatch_id: DispatchId,
        /// Per-item verification status `(item_index, verified_blake3)`.
        verified_items: Vec<(u32, [u8; 32])>,
        /// Aggregate BLAKE3-256 digest over sorted `(item_index || verified_blake3)` pairs.
        aggregate_blake3: [u8; 32],
        ok: bool,
        error: Option<String>,
    },
    /// Instant cancellation from either sender or recipient at any stage.
    TeamDispatchCancel {
        dispatch_id: DispatchId,
        reason: Option<String>,
    },

    // ── SPAKE2 Room Code / QR Join (/unisync/team/join/1) ──────────────────────────────
    TeamJoinIntent {
        protocol_version: u32,
        team_circle_id: TeamCircleId,
        mode: TeamJoinMode,
        session_id: [u8; 16],
        joiner_nonce: [u8; 16],
        joiner_device_id: DeviceId,
        pake_msg_a: Vec<u8>,
    },
    TeamJoinOffer {
        session_id: [u8; 16],
        host_nonce: [u8; 16],
        host_device_id: DeviceId,
        pake_msg_b: Vec<u8>,
        confirm_host: [u8; 32],
        /// ChaCha20-Poly1305 ciphertext of `EncryptedTeamHostBundle` (AAD = team_transcript_hash).
        encrypted_host_bundle: Vec<u8>,
    },
    TeamJoinProof {
        session_id: [u8; 16],
        confirm_joiner: [u8; 32],
        /// ChaCha20-Poly1305 ciphertext of `EncryptedTeamJoinerBundle` (AAD = team_transcript_hash).
        encrypted_joiner_bundle: Vec<u8>,
    },
    TeamJoinCommit {
        session_id: [u8; 16],
        commit_receipt: [u8; 32],
        /// ChaCha20-Poly1305 ciphertext of `TeamCircleSnapshot` (AAD = team_transcript_hash).
        encrypted_commit_bundle: Vec<u8>,
    },
    TeamJoinCancel {
        session_id: [u8; 16],
        reason: String,
    },

    // ── Nearby Host Approval Join (/unisync/team/nearby/1, LAN-only) ───────────────────
    TeamNearbyJoinRequest {
        team_circle_id: TeamCircleId,
        user_profile: TeamUserProfile,
        device: TeamDeviceEntry,
    },
    TeamNearbyWaiting {
        team_circle_id: TeamCircleId,
        team_name: String,
        host_user_name: String,
        host_device: DeviceProfile,
    },
    TeamNearbyApproved(Box<TeamCircleSnapshot>),
    TeamNearbyRejected(String),
    TeamNearbyJoined,
}

/// Serializes a [`TeamWireMessage`] into a 4-byte big-endian length-prefixed CBOR frame,
/// enforcing [`MAX_FRAME_SIZE`] without allocating an unbounded intermediate buffer.
pub fn encode_team_frame(msg: &TeamWireMessage) -> Result<Vec<u8>, ProtocolError> {
    struct FrameWriter {
        bytes: Vec<u8>,
        payload_size: usize,
    }
    impl std::io::Write for FrameWriter {
        fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
            self.payload_size = self.payload_size.saturating_add(data.len());
            if self.payload_size > MAX_FRAME_SIZE {
                return Err(std::io::Error::other("team wire frame size exceeded"));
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

/// Decodes a single Team CBOR payload (without the 4-byte length prefix), enforcing [`MAX_FRAME_SIZE`].
pub fn decode_team_payload(payload: &[u8]) -> Result<TeamWireMessage, ProtocolError> {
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
    use crate::circle::{CircleAction, CircleEpoch, CircleEpochBody};
    use crate::types::{
        BlobRef, CircleId, FileEntry, PlatformKind, TransportTier, SPACE_MASK_DUAL,
    };
    use crate::PROTOCOL_VERSION;

    fn sample_device(seed: u8, name: &str) -> DeviceProfile {
        let ed = [seed; 32];
        DeviceProfile {
            device_id: DeviceId::from_ed25519_pub(&ed),
            device_name: name.into(),
            platform: PlatformKind::MacOs,
            os_version: "15.2".into(),
            app_version: "0.7.1".into(),
            ed25519_pub: ed,
            x25519_pub: [seed.wrapping_add(1); 32],
            iroh_node_id: None,
            endpoints: vec![EndpointAddr {
                ip: "192.168.1.42".into(),
                port: 14129,
                prefix_len: 24,
                tier: TransportTier::Lan,
                interface_name: Some("en0".into()),
                last_seen_ms: 0,
            }],
            allowed_spaces: SPACE_MASK_DUAL,
        }
    }

    fn sample_user(seed: u8, name: &str) -> TeamUserProfile {
        let pub_key = [seed; 32];
        TeamUserProfile {
            user_id: UserId::from_ed25519_pub(&pub_key),
            display_name: name.into(),
            avatar_seed: seed as u32,
            user_ed25519_pub: pub_key,
        }
    }

    fn sample_policy() -> TeamCirclePolicy {
        TeamCirclePolicy {
            name: "Design Sprint".into(),
            monogram: derive_team_monogram("Design Sprint"),
            ttl_mode: TeamTtlMode::EphemeralSession,
            expires_at_ms: Some(1_760_000_000_000),
            join_policy: TeamJoinPolicy::CodeAndNearby,
            lan_only: true,
            allow_mesh_vpn: false,
            allow_self_device_addition: true,
            stealth_mdns: false,
        }
    }

    fn sample_epoch() -> TeamEpoch {
        let dev = sample_device(0x10, "PraBookPro");
        let user = sample_user(0x20, "Prabesh");
        let binding = UserDeviceBinding {
            user_id: user.user_id,
            device_id: dev.device_id,
            issued_at_ms: 1_750_000_000_000,
            signature: vec![0xAA; 64],
        };
        let entry = TeamDeviceEntry {
            profile: dev.clone(),
            binding,
            added_at_ms: 1_750_000_000_000,
        };
        let policy = sample_policy();
        TeamEpoch {
            body: TeamEpochBody {
                team_circle_id: TeamCircleId([0x99; 16]),
                epoch: 0,
                prev_epoch_hash: [0; 32],
                author_device_id: dev.device_id,
                author_user_id: user.user_id,
                timestamp_ms: 1_750_000_000_000,
                action: TeamAction::Create {
                    founder_user: user.clone(),
                    founder_device: entry.clone(),
                    policy: policy.clone(),
                },
                policy,
                users: vec![TeamUserEntry {
                    profile: user,
                    role: TeamRole::Host,
                    devices: vec![entry],
                }],
                revoked_user_ids: vec![],
                revoked_device_ids: vec![],
                dissolved: false,
            },
            signature: vec![0xBB; 64],
        }
    }

    #[test]
    fn ids_hex_and_user_id_domain_separation() {
        let tid = TeamCircleId([0xAB; 16]);
        assert_eq!(TeamCircleId::from_hex(&tid.to_hex()).unwrap(), tid);
        assert_eq!(format!("{tid}"), tid.to_hex());
        assert!(format!("{tid:?}").contains(&tid.to_hex()));
        assert!(TeamCircleId::from_hex("abcd").is_err());

        let pub_key = [0x42; 32];
        let uid = UserId::from_ed25519_pub(&pub_key);
        let did = DeviceId::from_ed25519_pub(&pub_key);
        // Domain-separated UserId must differ from plain BLAKE3(pub) DeviceId
        assert_ne!(uid.0, did.0);
        assert_eq!(UserId::from_hex(&uid.to_hex()).unwrap(), uid);
        assert_eq!(format!("{uid}"), uid.to_hex());
        assert!(format!("{uid:?}").contains(&uid.to_hex()));
        assert!(UserId::from_hex("zz").is_err());

        let bid = BatchId::new();
        let dpid = DispatchId::new();
        assert_eq!(format!("{bid}"), bid.0.to_string());
        assert_eq!(format!("{dpid}"), dpid.0.to_string());
    }

    #[test]
    fn validate_team_name_monogram_and_derivation() {
        assert_eq!(validate_team_name("  Design Sprint  ").unwrap(), "Design Sprint");
        assert!(validate_team_name("").is_err());
        assert!(validate_team_name("   ").is_err());
        assert!(validate_team_name("Bad\nName").is_err());
        assert!(validate_team_name(&"a".repeat(MAX_TEAM_NAME_BYTES)).is_ok());
        assert!(validate_team_name(&"a".repeat(MAX_TEAM_NAME_BYTES + 1)).is_err());

        assert_eq!(validate_team_monogram("DS").unwrap(), "DS");
        assert_eq!(validate_team_monogram("A").unwrap(), "A");
        assert_eq!(validate_team_monogram("4B").unwrap(), "4B");
        assert!(validate_team_monogram("").is_err());
        assert!(validate_team_monogram("ds").is_err());
        assert!(validate_team_monogram("ABC").is_err());
        assert!(validate_team_monogram("D!").is_err());

        assert_eq!(derive_team_monogram("Design Sprint"), "DS");
        assert_eq!(derive_team_monogram("Eng Standup · Room 4B"), "ES");
        assert_eq!(derive_team_monogram("Studio"), "ST");
        assert_eq!(derive_team_monogram("X"), "X");
        assert_eq!(derive_team_monogram("!!!"), "TM");
        for sample in ["Design Sprint", "Eng", "x", "123 456", ""] {
            assert!(validate_team_monogram(&derive_team_monogram(sample)).is_ok());
        }
    }

    #[test]
    fn user_device_binding_signing_bytes_exact_layout() {
        let uid = UserId([0x11; 16]);
        let user_pub = [0x22; 32];
        let did = DeviceId([0x33; 16]);
        let dev_pub = [0x44; 32];
        let ts = 0x0102_0304_0506_0708u64;
        let bytes = UserDeviceBinding::signing_bytes(uid, &user_pub, did, &dev_pub, ts);
        assert!(bytes.starts_with(b"unisync-user-device-bind-v1"));
        assert_eq!(
            bytes.len(),
            b"unisync-user-device-bind-v1".len() + 16 + 32 + 16 + 32 + 8
        );
        assert_eq!(&bytes[bytes.len() - 8..], &ts.to_be_bytes());
    }

    #[test]
    fn team_epoch_signing_bytes_domain_separated_from_circle_epoch() {
        let team_epoch = sample_epoch();
        let dev = sample_device(0x10, "PraBookPro");
        let personal_epoch = CircleEpoch {
            body: CircleEpochBody {
                circle_id: CircleId([0x99; 16]),
                epoch: 0,
                prev_epoch_hash: [0; 32],
                author_device_id: dev.device_id,
                timestamp_ms: 1_750_000_000_000,
                action: CircleAction::Create {
                    founder: dev.clone(),
                },
                members: vec![dev],
                revoked_ids: vec![],
            },
            signature: vec![0xBB; 64],
        };

        let team_bytes = team_epoch.signing_bytes().unwrap();
        let personal_bytes = personal_epoch.signing_bytes().unwrap();
        assert!(team_bytes.starts_with(b"unisync-team-epoch-v1"));
        assert!(personal_bytes.starts_with(b"unisync-circle-epoch-v1"));
        assert_ne!(team_bytes, personal_bytes);
        assert_eq!(team_epoch.epoch_hash().unwrap().len(), 32);
    }

    #[test]
    fn secrets_are_redacted_in_debug_output() {
        let epoch = sample_epoch();
        let snap = TeamCircleSnapshot {
            latest_epoch: epoch.clone(),
            epoch_chain: vec![epoch],
            team_secret_epoch_key: [0xFE; 32],
            key_epoch_hash: [0x12; 32],
        };
        let snap_dbg = format!("{snap:?}");
        assert!(snap_dbg.contains("[REDACTED]"));
        assert!(!snap_dbg.contains("254, 254"));

        let grant = TeamKeyGrant {
            team_circle_id: TeamCircleId([0x99; 16]),
            key_epoch: 1,
            rotation_epoch_hash: [0x12; 32],
            team_secret_epoch_key: [0xED; 32],
        };
        let grant_dbg = format!("{grant:?}");
        assert!(grant_dbg.contains("[REDACTED]"));
        assert!(!grant_dbg.contains("237, 237"));
    }

    #[test]
    fn team_qr_invite_payload_uri_roundtrip() {
        let dev = sample_device(0x10, "PraBookPro");
        let qr = TeamQrInvitePayload {
            protocol_version: PROTOCOL_VERSION,
            team_circle_id: TeamCircleId([0x7A; 16]),
            team_name: "Design Sprint".into(),
            host_device_id: dev.device_id,
            host_user_name: "Prabesh".into(),
            endpoints: dev.endpoints,
            pake_secret: [0xCD; 16],
            expires_at_ms: 1_800_000_000_000,
        };
        let uri = qr.to_uri().expect("encode team qr");
        assert!(uri.starts_with(TEAM_QR_URI_PREFIX));
        let parsed = TeamQrInvitePayload::from_uri(&uri).expect("decode team qr");
        assert_eq!(parsed, qr);
        assert!(TeamQrInvitePayload::from_uri("unisync://pair/v1/abc").is_err());
    }

    #[test]
    fn offer_and_payload_validate_file_paths() {
        let mut offer = TeamOfferItemSummary {
            item_index: 0,
            team_item_id: Uuid::now_v7(),
            primary_type: PasteType::File,
            title_preview: "report.pdf".into(),
            content_hash: [1; 32],
            total_size_bytes: 128,
            is_code_snippet: false,
            code_language: None,
            color_info: None,
            thumbnail_bytes: None,
            file_names: vec!["docs/report.pdf".into()],
            marked_sensitive: true,
        };
        assert!(offer.validate_file_paths().is_ok());
        offer.file_names.push("../escape.txt".into());
        assert!(offer.validate_file_paths().is_err());

        let mut payload = TeamItemPayload {
            item_index: 0,
            team_item_id: offer.team_item_id,
            primary_type: PasteType::File,
            content_hash: [1; 32],
            representations: vec![PasteRepresentation {
                rep_type: PasteType::File,
                mime_type: "application/pdf".into(),
                inline_data: None,
                blob_ref: Some(BlobRef {
                    blob_hash: [2; 32],
                    total_size_bytes: 128,
                    file_name: Some("report.pdf".into()),
                    image_width: None,
                    image_height: None,
                    thumbnail_bytes: None,
                    file_manifest: vec![FileEntry {
                        relative_path: "docs/report.pdf".into(),
                        size_bytes: 128,
                        blake3: [3; 32],
                        is_dir: false,
                        unix_mode: None,
                    }],
                }),
                size_bytes: 128,
            }],
            is_code_snippet: false,
            code_language: None,
            color_info: None,
            ocr_text: None,
            total_size_bytes: 128,
        };
        assert!(payload.validate_file_paths().is_ok());
        payload.representations[0]
            .blob_ref
            .as_mut()
            .unwrap()
            .file_name = Some("sub/evil.pdf".into());
        assert!(payload.validate_file_paths().is_err());
    }

    #[test]
    fn team_wire_messages_all_groups_roundtrip_and_enforce_frame_limit() {
        let epoch = sample_epoch();
        let dev = sample_device(0x10, "PraBookPro");
        let user = sample_user(0x20, "Prabesh");
        let tid = TeamCircleId([0x99; 16]);
        let dispatch_id = DispatchId::new();
        let entry = TeamDeviceEntry {
            profile: dev.clone(),
            binding: UserDeviceBinding {
                user_id: user.user_id,
                device_id: dev.device_id,
                issued_at_ms: 1_750_000_000_000,
                signature: vec![0xAA; 64],
            },
            added_at_ms: 1_750_000_000_000,
        };
        let snapshot = TeamCircleSnapshot {
            latest_epoch: epoch.clone(),
            epoch_chain: vec![epoch.clone()],
            team_secret_epoch_key: [0x55; 32],
            key_epoch_hash: [0x66; 32],
        };
        let grant = TeamKeyGrant {
            team_circle_id: tid,
            key_epoch: 0,
            rotation_epoch_hash: [0x66; 32],
            team_secret_epoch_key: [0x55; 32],
        };

        let messages = vec![
            TeamWireMessage::TeamHello {
                protocol_version: PROTOCOL_VERSION,
                team_circle_id: tid,
                team_epoch: 0,
                head_hash: [1; 32],
                sender_user_id: user.user_id,
                sender_device: dev.clone(),
                boot_id: Uuid::now_v7(),
            },
            TeamWireMessage::TeamHeartbeat {
                team_circle_id: tid,
                timestamp_ms: 1_750_000_000_000,
            },
            TeamWireMessage::TeamEpochSyncRequest {
                team_circle_id: tid,
                head_epoch: 0,
                head_hash: [1; 32],
                key_epoch_hash: [2; 32],
            },
            TeamWireMessage::TeamEpochSyncResponse {
                team_circle_id: tid,
                full_chain: true,
                epochs: vec![epoch.clone()],
                key_grant: Some(grant.clone()),
            },
            TeamWireMessage::TeamEpochUpdate(epoch.clone()),
            TeamWireMessage::TeamKeyGrant(grant),
            TeamWireMessage::TeamRevocationNotice {
                team_circle_id: tid,
                epochs_until_revocation: vec![epoch],
            },
            TeamWireMessage::TeamSelfDeviceAdmissionRequest {
                team_circle_id: tid,
                device: entry.clone(),
            },
            TeamWireMessage::TeamDispatchOffer {
                team_circle_id: tid,
                dispatch_id,
                sender_user_id: user.user_id,
                sender_user_name: "Prabesh".into(),
                sender_device_id: dev.device_id,
                sender_device_name: "PraBookPro".into(),
                items: vec![TeamOfferItemSummary {
                    item_index: 0,
                    team_item_id: Uuid::now_v7(),
                    primary_type: PasteType::Text,
                    title_preview: "Hello team".into(),
                    content_hash: [9; 32],
                    total_size_bytes: 10,
                    is_code_snippet: false,
                    code_language: None,
                    color_info: None,
                    thumbnail_bytes: None,
                    file_names: vec![],
                    marked_sensitive: false,
                }],
                total_bytes: 10,
                note: Some("For sprint review".into()),
                expires_at_ms: Some(1_750_014_400_000),
                created_at_ms: 1_750_000_000_000,
            },
            TeamWireMessage::TeamDispatchOfferAck {
                dispatch_id,
                received_at_ms: 1_750_000_000_100,
            },
            TeamWireMessage::TeamDispatchResponse {
                dispatch_id,
                decision: TeamConsentDecision::AcceptSubset {
                    accepted_indices: vec![0],
                },
                resume_offsets: vec![TransferResumeOffset {
                    file_index: 0,
                    byte_offset: 0,
                }],
            },
            TeamWireMessage::TeamDispatchInlineBatch {
                dispatch_id,
                payloads: vec![TeamItemPayload {
                    item_index: 0,
                    team_item_id: Uuid::now_v7(),
                    primary_type: PasteType::Text,
                    content_hash: [9; 32],
                    representations: vec![PasteRepresentation {
                        rep_type: PasteType::Text,
                        mime_type: "text/plain".into(),
                        inline_data: Some(b"Hello team".to_vec()),
                        blob_ref: None,
                        size_bytes: 10,
                    }],
                    is_code_snippet: false,
                    code_language: None,
                    color_info: None,
                    ocr_text: None,
                    total_size_bytes: 10,
                }],
            },
            TeamWireMessage::TeamDispatchStreamOpen {
                dispatch_id,
                item_index: 0,
                file_index: 0,
                blob_hash: [7; 32],
                start_offset: 0,
                expected_remaining_bytes: 4096,
            },
            TeamWireMessage::TeamDispatchStreamComplete {
                dispatch_id,
                item_index: 0,
                file_index: 0,
                blake3_hash: [7; 32],
                full_blob_hash: true,
            },
            TeamWireMessage::TeamDispatchCompleteAck {
                dispatch_id,
                verified_items: vec![(0, [9; 32])],
                aggregate_blake3: [8; 32],
                ok: true,
                error: None,
            },
            TeamWireMessage::TeamDispatchCancel {
                dispatch_id,
                reason: Some("user cancelled".into()),
            },
            TeamWireMessage::TeamJoinIntent {
                protocol_version: PROTOCOL_VERSION,
                team_circle_id: tid,
                mode: TeamJoinMode::RoomCode6,
                session_id: [1; 16],
                joiner_nonce: [2; 16],
                joiner_device_id: dev.device_id,
                pake_msg_a: vec![3; 33],
            },
            TeamWireMessage::TeamJoinOffer {
                session_id: [1; 16],
                host_nonce: [4; 16],
                host_device_id: dev.device_id,
                pake_msg_b: vec![5; 33],
                confirm_host: [6; 32],
                encrypted_host_bundle: vec![7; 64],
            },
            TeamWireMessage::TeamJoinProof {
                session_id: [1; 16],
                confirm_joiner: [8; 32],
                encrypted_joiner_bundle: vec![9; 64],
            },
            TeamWireMessage::TeamJoinCommit {
                session_id: [1; 16],
                commit_receipt: [10; 32],
                encrypted_commit_bundle: vec![11; 64],
            },
            TeamWireMessage::TeamJoinCancel {
                session_id: [1; 16],
                reason: "cancelled".into(),
            },
            TeamWireMessage::TeamNearbyJoinRequest {
                team_circle_id: tid,
                user_profile: user,
                device: entry,
            },
            TeamWireMessage::TeamNearbyWaiting {
                team_circle_id: tid,
                team_name: "Design Sprint".into(),
                host_user_name: "Prabesh".into(),
                host_device: dev,
            },
            TeamWireMessage::TeamNearbyApproved(Box::new(snapshot)),
            TeamWireMessage::TeamNearbyRejected("declined".into()),
            TeamWireMessage::TeamNearbyJoined,
        ];

        for msg in messages {
            let framed = encode_team_frame(&msg).expect("encode team msg");
            let len = u32::from_be_bytes(framed[..4].try_into().unwrap()) as usize;
            assert_eq!(len, framed.len() - 4);
            let decoded = decode_team_payload(&framed[4..]).expect("decode team msg");
            assert_eq!(decoded, msg);
        }

        // Encrypted join bundles round-trip
        let host_bundle = EncryptedTeamHostBundle {
            host_user_profile: sample_user(0x20, "Prabesh"),
            host_device_profile: sample_device(0x10, "PraBookPro"),
            team_name: "Design Sprint".into(),
            team_circle_id: tid,
            host_transcript_sig: vec![0xCC; 64],
        };
        let mut hb_cbor = Vec::new();
        ciborium::into_writer(&host_bundle, &mut hb_cbor).unwrap();
        let hb_dec: EncryptedTeamHostBundle = ciborium::from_reader(hb_cbor.as_slice()).unwrap();
        assert_eq!(hb_dec, host_bundle);

        let joiner_bundle = EncryptedTeamJoinerBundle {
            user_profile: sample_user(0x30, "Maya Lin"),
            device_profile: sample_device(0x31, "Maya MacBook"),
            binding: UserDeviceBinding {
                user_id: sample_user(0x30, "Maya Lin").user_id,
                device_id: sample_device(0x31, "Maya MacBook").device_id,
                issued_at_ms: 1_750_000_000_000,
                signature: vec![0xDD; 64],
            },
            joiner_transcript_sig: vec![0xEE; 64],
        };
        let mut jb_cbor = Vec::new();
        ciborium::into_writer(&joiner_bundle, &mut jb_cbor).unwrap();
        let jb_dec: EncryptedTeamJoinerBundle = ciborium::from_reader(jb_cbor.as_slice()).unwrap();
        assert_eq!(jb_dec, joiner_bundle);

        // Oversized payload is rejected cleanly
        let huge = vec![0u8; MAX_FRAME_SIZE + 1];
        assert!(matches!(
            decode_team_payload(&huge),
            Err(ProtocolError::FrameTooLarge { .. })
        ));
    }
}
