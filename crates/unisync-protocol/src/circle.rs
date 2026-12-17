use crate::types::{
    CircleId, DeviceId, EndpointAddr, PlatformKind, SpaceId, SpaceRole, SPACE_MASK_DUAL,
};
use crate::wire::ProtocolError;
use serde::{Deserialize, Serialize};

fn default_allowed_spaces() -> u8 {
    SPACE_MASK_DUAL
}

fn is_default_allowed_spaces(mask: &u8) -> bool {
    *mask == SPACE_MASK_DUAL
}

/// Maximum UTF-8 byte length permitted for a device display name across wire frames and storage.
pub const MAX_DEVICE_NAME_BYTES: usize = 256;

/// Validates and normalizes a local or user-supplied device display name.
///
/// Trims surrounding whitespace and rejects empty names, control characters,
/// and names exceeding [`MAX_DEVICE_NAME_BYTES`] UTF-8 bytes.
pub fn validate_device_name(raw: &str) -> Result<String, ProtocolError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ProtocolError::InvalidMessage(
            "device_name must not be empty".into(),
        ));
    }
    if trimmed.len() > MAX_DEVICE_NAME_BYTES {
        return Err(ProtocolError::InvalidMessage(format!(
            "device_name exceeds {MAX_DEVICE_NAME_BYTES} bytes"
        )));
    }
    if trimmed.chars().any(char::is_control) {
        return Err(ProtocolError::InvalidMessage(
            "device_name must not contain control characters".into(),
        ));
    }
    Ok(trimmed.to_string())
}

/// Validates a wire-received `DeviceProfile::device_name` without altering its exact signed bytes.
pub fn is_valid_wire_device_name(name: &str) -> bool {
    !name.trim().is_empty()
        && name.len() <= MAX_DEVICE_NAME_BYTES
        && !name.chars().any(char::is_control)
}

/// Public identity and connectivity descriptor for a device in the Signed Device Circle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceProfile {
    pub device_id: DeviceId,
    pub device_name: String,
    pub platform: PlatformKind,
    pub os_version: String,
    pub app_version: String,
    /// Long-term Ed25519 verifying key (32 bytes).
    pub ed25519_pub: [u8; 32],
    /// Long-term X25519 static public key (32 bytes).
    pub x25519_pub: [u8; 32],
    /// Optional iroh NodeId (base32/hex string) for Tier 3 internet P2P QUIC traversal.
    pub iroh_node_id: Option<String>,
    /// Recently observed LAN / Mesh VPN endpoints (LRU capped at 8).
    pub endpoints: Vec<EndpointAddr>,
    /// Bitmask of Spaces this device is authorized to sync (`0b01` Personal, `0b10` Work, `0b11` Dual).
    /// Omitted on wire when equal to `SPACE_MASK_DUAL` so legacy v1 CBOR round-trips byte-for-byte.
    #[serde(
        default = "default_allowed_spaces",
        skip_serializing_if = "is_default_allowed_spaces"
    )]
    pub allowed_spaces: u8,
}

impl DeviceProfile {
    pub fn allows_space(&self, space: SpaceId) -> bool {
        (self.allowed_spaces & space.bit_mask()) != 0
    }

    pub fn space_role(&self) -> SpaceRole {
        SpaceRole::from_mask(self.allowed_spaces)
    }

    pub fn with_allowed_spaces(mut self, mask: u8) -> Self {
        self.allowed_spaces = mask;
        self
    }
}

/// Alias matching Master Blueprint §8.4 terminology (`MemberCert.allowed_spaces`).
pub type MemberCert = DeviceProfile;

/// Cryptographically signed membership action inside a circle epoch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum CircleAction {
    Create {
        founder: DeviceProfile,
    },
    AddMember {
        member: DeviceProfile,
    },
    RevokeMember {
        revoked_device_id: DeviceId,
        reason: String,
    },
    UpdateProfile {
        profile: DeviceProfile,
    },
}

/// Unsigned canonical payload signed by `author_device_id` to produce a `CircleEpoch`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CircleEpochBody {
    pub circle_id: CircleId,
    pub epoch: u64,
    /// BLAKE3-256 hash of the previous canonical `CircleEpoch` CBOR bytes (all zeros for epoch 0).
    pub prev_epoch_hash: [u8; 32],
    pub author_device_id: DeviceId,
    pub timestamp_ms: u64,
    pub action: CircleAction,
    /// Full active member set after applying `action` (sorted by `device_id` for determinism).
    pub members: Vec<DeviceProfile>,
    /// Cumulative set of revoked device IDs (sorted by `device_id`).
    pub revoked_ids: Vec<DeviceId>,
}

/// Tamper-evident, hash-chained membership epoch for a Signed Device Circle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CircleEpoch {
    pub body: CircleEpochBody,
    /// Ed25519 signature (64 bytes) by `body.author_device_id` over
    /// `b"unisync-circle-epoch-v1" || canonical_cbor(body)`.
    pub signature: Vec<u8>,
}

impl CircleEpoch {
    /// Returns the domain-separated message bytes signed by the authorizing member's Ed25519 key.
    pub fn signing_bytes(&self) -> Result<Vec<u8>, crate::wire::ProtocolError> {
        let mut buf = b"unisync-circle-epoch-v1".to_vec();
        ciborium::into_writer(&self.body, &mut buf)
            .map_err(|e| crate::wire::ProtocolError::Encode(e.to_string()))?;
        Ok(buf)
    }

    /// Computes the BLAKE3-256 hash of this signed epoch for hash-chaining to `epoch + 1`.
    pub fn epoch_hash(&self) -> Result<[u8; 32], crate::wire::ProtocolError> {
        let mut buf = Vec::new();
        ciborium::into_writer(self, &mut buf)
            .map_err(|e| crate::wire::ProtocolError::Encode(e.to_string()))?;
        Ok(*blake3::hash(&buf).as_bytes())
    }
}

/// Full circle state transferred ONLY over an authenticated & encrypted channel
/// (SPAKE2 `k_handshake_aead` during pairing or mTLS during live sync).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CircleSnapshot {
    pub latest_epoch: CircleEpoch,
    pub epoch_chain: Vec<CircleEpoch>,
    /// Current 256-bit circle epoch secret (rotated on every device revocation).
    /// Used to derive offline relay AEAD keys and circle routing tags.
    pub circle_secret_epoch_key: [u8; 32],
    /// `epoch_hash()` of the rotation epoch (the latest `Create` / `RevokeMember` epoch) that
    /// `circle_secret_epoch_key` belongs to. `None` for snapshots written by v0.2.0 and older
    /// (legacy key: still used, but replaceable by a verified grant). A value that does not match
    /// the current chain's rotation epoch marks the key as stale (a rotation was missed).
    #[serde(default)]
    pub key_epoch_hash: Option<[u8; 32]>,
}

impl std::fmt::Debug for CircleSnapshot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CircleSnapshot")
            .field("latest_epoch", &self.latest_epoch)
            .field("epoch_chain_len", &self.epoch_chain.len())
            .field("circle_secret_epoch_key", &"[REDACTED]")
            .field("key_epoch_hash", &self.key_epoch_hash)
            .finish()
    }
}

/// Authenticated delivery of the circle epoch secret over an mTLS session to an active member.
///
/// Bound to a specific rotation epoch by both number and hash so a grant minted on a competing
/// branch, or for a superseded rotation, can never be installed.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CircleKeyGrant {
    pub circle_id: CircleId,
    /// Epoch number of the `Create` / `RevokeMember` epoch that minted this key.
    pub key_epoch: u64,
    /// `epoch_hash()` of that rotation epoch.
    pub rotation_epoch_hash: [u8; 32],
    pub circle_secret_epoch_key: [u8; 32],
    /// `false` when the granter itself only holds a legacy (unverified) key.
    pub verified: bool,
}

impl std::fmt::Debug for CircleKeyGrant {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CircleKeyGrant")
            .field("circle_id", &self.circle_id)
            .field("key_epoch", &self.key_epoch)
            .field("rotation_epoch_hash", &self.rotation_epoch_hash)
            .field("circle_secret_epoch_key", &"[REDACTED]")
            .field("verified", &self.verified)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_device_name_trims_and_rejects_invalid_inputs() {
        assert_eq!(
            validate_device_name("  Prabesh24Ultra  ").unwrap(),
            "Prabesh24Ultra"
        );
        assert_eq!(
            validate_device_name("PraBookPro — M4").unwrap(),
            "PraBookPro — M4"
        );
        assert!(validate_device_name("").is_err());
        assert!(validate_device_name("   \t ").is_err());
        assert!(validate_device_name("Bad\nName").is_err());
        assert!(validate_device_name("Bad\x00Name").is_err());
        assert!(validate_device_name("Bad\x1b[31mName").is_err());
        assert!(validate_device_name(&"a".repeat(MAX_DEVICE_NAME_BYTES)).is_ok());
        assert!(validate_device_name(&"a".repeat(MAX_DEVICE_NAME_BYTES + 1)).is_err());

        assert!(is_valid_wire_device_name("Prabesh24Ultra"));
        assert!(!is_valid_wire_device_name(""));
        assert!(!is_valid_wire_device_name("   "));
        assert!(!is_valid_wire_device_name("bad\rname"));
        assert!(!is_valid_wire_device_name(&"x".repeat(MAX_DEVICE_NAME_BYTES + 1)));
    }

    #[test]
    fn device_profile_legacy_cbor_compat_and_space_roles() {
        use crate::types::{SPACE_MASK_PERSONAL, SPACE_MASK_WORK};

        #[derive(Serialize)]
        struct LegacyDeviceProfile {
            device_id: DeviceId,
            device_name: String,
            platform: PlatformKind,
            os_version: String,
            app_version: String,
            ed25519_pub: [u8; 32],
            x25519_pub: [u8; 32],
            iroh_node_id: Option<String>,
            endpoints: Vec<EndpointAddr>,
        }

        let dev_id = DeviceId::from_ed25519_pub(&[0x11; 32]);
        let legacy = LegacyDeviceProfile {
            device_id: dev_id,
            device_name: "PraBookPro".into(),
            platform: PlatformKind::MacOs,
            os_version: "15.2".into(),
            app_version: "0.7.1".into(),
            ed25519_pub: [0x11; 32],
            x25519_pub: [0x22; 32],
            iroh_node_id: Some("node-abc".into()),
            endpoints: vec![],
        };

        let mut legacy_cbor = Vec::new();
        ciborium::into_writer(&legacy, &mut legacy_cbor).expect("encode legacy profile");

        // Legacy CBOR decodes cleanly with allowed_spaces defaulted to SPACE_MASK_DUAL
        let decoded: MemberCert =
            ciborium::from_reader(legacy_cbor.as_slice()).expect("decode legacy profile");
        assert_eq!(decoded.allowed_spaces, SPACE_MASK_DUAL);
        assert_eq!(decoded.space_role(), SpaceRole::Dual);
        assert!(decoded.allows_space(SpaceId::Personal));
        assert!(decoded.allows_space(SpaceId::Work));

        // Re-encoding with default SPACE_MASK_DUAL matches legacy CBOR byte-for-byte
        let mut reencoded = Vec::new();
        ciborium::into_writer(&decoded, &mut reencoded).expect("re-encode profile");
        assert_eq!(reencoded, legacy_cbor);

        // Non-default space masks serialize explicitly and preserve access semantics
        let work_only = decoded.clone().with_allowed_spaces(SPACE_MASK_WORK);
        assert_eq!(work_only.space_role(), SpaceRole::WorkOnly);
        assert!(!work_only.allows_space(SpaceId::Personal));
        assert!(work_only.allows_space(SpaceId::Work));

        let mut work_cbor = Vec::new();
        ciborium::into_writer(&work_only, &mut work_cbor).expect("encode work_only");
        assert_ne!(work_cbor, legacy_cbor);
        let work_decoded: DeviceProfile =
            ciborium::from_reader(work_cbor.as_slice()).expect("decode work_only");
        assert_eq!(work_decoded, work_only);

        let personal_only = decoded.with_allowed_spaces(SPACE_MASK_PERSONAL);
        assert_eq!(personal_only.space_role(), SpaceRole::PersonalOnly);
        assert!(personal_only.allows_space(SpaceId::Personal));
        assert!(!personal_only.allows_space(SpaceId::Work));
    }
}
