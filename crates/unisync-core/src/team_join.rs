//! Cryptographically isolated LAN Team Circle joining protocols:
//! - **Flow A / B:** RFC 9382 SPAKE2-Ed25519 Room Code (6-digit) & 128-bit QR Code joining
//!   over `/unisync/team/join/1`, domain-separated from Personal Circle pairing.
//! - **Flow C:** LAN-only Nearby Host Approval over `/unisync/team/nearby/1` with 8-byte TLS
//!   exported keying material (`TEAM_NEARBY_EKM_LABEL`).
//! - **Colorblind-Safe 4-Tile Visual Verification Motif** (`24`-bit visual + `20`-bit numeric SAS).
//!
//! Zero network calls; purely cryptographic state machines and validation helpers.

use crate::crypto::{
    chacha_open, chacha_seal, hkdf_sha256_32, verify_ed25519, CryptoError, DeviceIdentity,
};
use crate::team_circle::{
    verify_user_device_binding, TeamCircleError, TeamCircleManager, UserIdentityKeys,
};
use hmac::{Hmac, Mac};
use rand::rngs::OsRng;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use spake2::{Ed25519Group, Identity, Password, Spake2};
use std::collections::HashMap;
use subtle::ConstantTimeEq;
use thiserror::Error;
use unisync_protocol::{
    is_valid_wire_device_name, validate_team_name, DeviceId, DeviceProfile,
    EncryptedTeamHostBundle, EncryptedTeamJoinerBundle, EndpointAddr, TeamCircleId,
    TeamCircleSnapshot, TeamDeviceEntry, TeamEpoch, TeamJoinMode, TeamJoinPolicy,
    TeamQrInvitePayload, TeamRole, TeamUserProfile, TeamWireMessage, UserDeviceBinding, UserId,
    PROTOCOL_VERSION,
};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

type HmacSha256 = Hmac<Sha256>;

/// SPAKE2 Party A (joiner) identity domain for Team Circle joining (disjoint from Personal pairing).
pub const TEAM_SPAKE2_JOINER_ID: &[u8] = b"unisync-team-joiner-v1";

/// SPAKE2 Party B (host) identity domain for Team Circle joining (disjoint from Personal pairing).
pub const TEAM_SPAKE2_HOST_ID: &[u8] = b"unisync-team-host-v1";

/// Ciphersuite tag frozen into the Team Circle SPAKE2 transcript hash.
pub const TEAM_JOIN_CIPHERSUITE: &str = "SPAKE2-Ed25519-SHA256-HKDF-SHA256-CHACHA20POLY1305-TEAM-V1";

/// HKDF-SHA256 info labels for Team Circle SPAKE2 session key derivation.
pub const TEAM_HKDF_INFO_AEAD: &[u8] = b"unisync-team-v1-aead";
pub const TEAM_HKDF_INFO_CONFIRM_HOST: &[u8] = b"unisync-team-v1-confirm-host";
pub const TEAM_HKDF_INFO_CONFIRM_JOINER: &[u8] = b"unisync-team-v1-confirm-joiner";
pub const TEAM_HKDF_INFO_COMMIT: &[u8] = b"unisync-team-v1-commit";
pub const TEAM_HKDF_INFO_MOTIF: &[u8] = b"unisync-team-v1-motif";

/// Domain prefixes for Ed25519 transcript proofs inside Team SPAKE2 handshakes.
const HOST_TRANSCRIPT_SIG_DOMAIN: &[u8] = b"unisync-team-join-host-sig-v1";
const JOINER_TRANSCRIPT_SIG_DOMAIN: &[u8] = b"unisync-team-join-joiner-sig-v1";

/// TLS 1.3 RFC 5705 exported keying material label for LAN-only Nearby Host Approval.
pub const TEAM_NEARBY_EKM_LABEL: &[u8] = b"unisync-team-nearby-verify-v1";

/// Default maximum failed Team join attempts allowed per peer key within the sliding window.
pub const TEAM_JOIN_MAX_FAILURES_PER_WINDOW: usize = 3;

/// Default sliding rate-limit window duration in milliseconds (60 seconds).
pub const TEAM_JOIN_RATE_WINDOW_MS: u64 = 60_000;

/// Soft cap on tracked peer buckets in [`TeamJoinRateLimiter`] to bound memory under floods.
const MAX_RATE_LIMITER_PEERS: usize = 1024;

#[derive(Debug, Error)]
pub enum TeamJoinError {
    #[error("rate limited: too many failed Team join attempts for this peer")]
    RateLimited,
    #[error("Team Circle join policy does not allow this join flow")]
    JoinPolicyRejected,
    #[error("the host removed this device from the team; ask the host to approve it with a nearby request")]
    ApprovalRequired,
    #[error("Team Circle invite has expired")]
    Expired,
    #[error("protocol version mismatch: expected {expected}, got {got}")]
    VersionMismatch { expected: u32, got: u32 },
    #[error("team_circle_id mismatch")]
    TeamCircleIdMismatch,
    #[error("session ID mismatch")]
    SessionMismatch,
    #[error("join mode mismatch")]
    ModeMismatch,
    #[error("unexpected TeamWireMessage variant for this handshake step")]
    UnexpectedMessage,
    #[error("SPAKE2 exchange failed: {0}")]
    Spake2(String),
    #[error("key confirmation MAC mismatch (wrong room code or MITM)")]
    ConfirmMismatch,
    #[error("identity or binding verification failed: {0}")]
    IdentityMismatch(String),
    #[error("crypto error: {0}")]
    Crypto(#[from] CryptoError),
    #[error("team circle error: {0}")]
    TeamCircle(#[from] TeamCircleError),
    #[error("protocol error: {0}")]
    Protocol(#[from] unisync_protocol::ProtocolError),
    #[error("serialization error: {0}")]
    Serialization(String),
}

// ── Colorblind-Safe 4-Tile Visual Verification Motif ───────────────────────────

/// Eight high-contrast Aether tones encoded in bits `0..=2` of each motif tile byte.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
pub enum MotifColor {
    Emerald = 0, // #2FE39A
    Cyan = 1,    // #67E3F9
    Amber = 2,   // #F5B94E
    Rose = 3,    // #F47E96
    Violet = 4,  // #B49CFF
    Pearl = 5,   // #F2F5FA
    Coral = 6,   // #FF9366
    Cobalt = 7,  // #60A5FA
}

impl MotifColor {
    pub fn from_index(idx: u8) -> Self {
        match idx & 0x07 {
            0 => Self::Emerald,
            1 => Self::Cyan,
            2 => Self::Amber,
            3 => Self::Rose,
            4 => Self::Violet,
            5 => Self::Pearl,
            6 => Self::Coral,
            _ => Self::Cobalt,
        }
    }

    pub fn hex_dark(self) -> &'static str {
        match self {
            Self::Emerald => "#2FE39A",
            Self::Cyan => "#67E3F9",
            Self::Amber => "#F5B94E",
            Self::Rose => "#F47E96",
            Self::Violet => "#B49CFF",
            Self::Pearl => "#F2F5FA",
            Self::Coral => "#FF9366",
            Self::Cobalt => "#60A5FA",
        }
    }
}

/// Four distinct geometric inner shapes encoded in bits `3..=4` so verification never relies on color alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
pub enum MotifShape {
    SolidSquare = 0,
    InnerCircleDot = 1,
    HollowRing = 2,
    DiagonalSlash = 3,
}

impl MotifShape {
    pub fn from_index(idx: u8) -> Self {
        match idx & 0x03 {
            0 => Self::SolidSquare,
            1 => Self::InnerCircleDot,
            2 => Self::HollowRing,
            _ => Self::DiagonalSlash,
        }
    }
}

/// Single tile in the 2×2 colorblind-safe Visual Verification Motif.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct MotifTile {
    pub color: MotifColor,
    pub shape: MotifShape,
    pub translucent: bool,
}

/// Deterministic 6-digit SAS + 4-tile colorblind-safe visual verification proof (44 bits total).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VisualVerificationMotif {
    /// Compact 6-digit numeric SAS code (e.g. `"482910"`).
    pub sas_code: String,
    /// Human-grouped 6-digit SAS display (e.g. `"482 910"`).
    pub sas_display: String,
    /// 4 tiles in reading order: top-left, top-right, bottom-left, bottom-right.
    pub tiles: [MotifTile; 4],
}

/// Derives the deterministic 6-digit SAS and colorblind-safe 4-tile [`VisualVerificationMotif`]
/// from 8 bytes of TLS exported keying material or SPAKE2 HKDF output (`swarm-03` §1.4.3).
pub fn derive_visual_verification_motif(ekm: &[u8; 8]) -> VisualVerificationMotif {
    let sas_num = u32::from_be_bytes([ekm[0], ekm[1], ekm[2], ekm[3]]) % 1_000_000;
    let sas_code = format!("{sas_num:06}");
    let sas_display = format!("{} {}", &sas_code[..3], &sas_code[3..]);

    let make_tile = |b: u8| -> MotifTile {
        let color_idx = b & 0x07;
        let shape_idx = (b >> 3) & 0x03;
        let translucent = ((b >> 5) & 0x01) == 1;
        MotifTile {
            color: MotifColor::from_index(color_idx),
            shape: MotifShape::from_index(shape_idx),
            translucent,
        }
    };

    let tiles = [
        make_tile(ekm[4]),
        make_tile(ekm[5]),
        make_tile(ekm[6]),
        make_tile(ekm[7]),
    ];

    VisualVerificationMotif {
        sas_code,
        sas_display,
        tiles,
    }
}

// ── Room Code, QR Invites & Sliding-Window Rate Limiter ────────────────────────

/// Generates a cryptographically uniform 6-digit decimal Team Room Code via rejection sampling.
pub fn generate_team_room_code() -> String {
    const BOUND: u32 = (u32::MAX / 1_000_000) * 1_000_000;
    loop {
        let mut buf = [0u8; 4];
        OsRng.fill_bytes(&mut buf);
        let val = u32::from_be_bytes(buf);
        if val < BOUND {
            return format!("{:06}", val % 1_000_000);
        }
    }
}

/// Generates a fresh 128-bit high-entropy ephemeral secret for QR Team Circle invitations.
pub fn generate_team_qr_secret() -> [u8; 16] {
    let mut secret = [0u8; 16];
    OsRng.fill_bytes(&mut secret);
    secret
}

/// Creates a signed-circle-bound [`TeamQrInvitePayload`] and its `unisync://team/v1/...` URI.
pub fn create_team_qr_invite(
    circle: &TeamCircleManager,
    host_device_id: DeviceId,
    host_user_name: impl Into<String>,
    endpoints: Vec<EndpointAddr>,
    expires_at_ms: u64,
) -> Result<(TeamQrInvitePayload, String), TeamJoinError> {
    if circle.is_dissolved() {
        return Err(TeamJoinError::TeamCircle(TeamCircleError::Dissolved));
    }
    if circle.policy().join_policy == TeamJoinPolicy::Locked {
        return Err(TeamJoinError::JoinPolicyRejected);
    }
    let Some((host_user, _)) = circle.find_device(&host_device_id) else {
        return Err(TeamJoinError::TeamCircle(
            TeamCircleError::UnauthorizedAuthor(host_device_id),
        ));
    };
    if !matches!(host_user.role, TeamRole::Host | TeamRole::CoHost) {
        return Err(TeamJoinError::TeamCircle(
            TeamCircleError::InsufficientPermission(
                "only Host or CoHost may mint Team QR invites".into(),
            ),
        ));
    }

    let host_user_name = validate_team_name(&host_user_name.into())?;
    let payload = TeamQrInvitePayload {
        protocol_version: PROTOCOL_VERSION,
        team_circle_id: circle.team_circle_id(),
        team_name: circle.policy().name.clone(),
        host_device_id,
        host_user_name,
        endpoints,
        pake_secret: generate_team_qr_secret(),
        expires_at_ms,
    };
    let uri = payload.to_uri()?;
    Ok((payload, uri))
}

/// Parses and validates a `unisync://team/v1/...` Team Circle QR invite URI.
pub fn parse_team_qr_invite(uri: &str) -> Result<TeamQrInvitePayload, TeamJoinError> {
    let payload = TeamQrInvitePayload::from_uri(uri)?;
    if payload.protocol_version != PROTOCOL_VERSION {
        return Err(TeamJoinError::VersionMismatch {
            expected: PROTOCOL_VERSION,
            got: payload.protocol_version,
        });
    }
    validate_team_name(&payload.team_name)?;
    validate_team_name(&payload.host_user_name)?;
    Ok(payload)
}

/// Parses a Team QR invite URI and additionally enforces `now_ms <= expires_at_ms`.
pub fn parse_team_qr_invite_at(
    uri: &str,
    now_ms: u64,
) -> Result<TeamQrInvitePayload, TeamJoinError> {
    let payload = parse_team_qr_invite(uri)?;
    if now_ms > payload.expires_at_ms {
        return Err(TeamJoinError::Expired);
    }
    Ok(payload)
}

/// Sliding-window per-peer rate limiter (default: 3 failed attempts per 60-second window).
#[derive(Debug, Clone)]
pub struct TeamJoinRateLimiter {
    max_failures: usize,
    window_ms: u64,
    failures: HashMap<String, Vec<u64>>,
}

impl Default for TeamJoinRateLimiter {
    fn default() -> Self {
        Self::new()
    }
}

impl TeamJoinRateLimiter {
    pub fn new() -> Self {
        Self::with_limits(TEAM_JOIN_MAX_FAILURES_PER_WINDOW, TEAM_JOIN_RATE_WINDOW_MS)
    }

    pub fn with_limits(max_failures: usize, window_ms: u64) -> Self {
        Self {
            max_failures,
            window_ms,
            failures: HashMap::new(),
        }
    }

    fn prune_peer(&mut self, peer_key: &str, now_ms: u64) {
        let cutoff = now_ms.saturating_sub(self.window_ms);
        if let Some(entries) = self.failures.get_mut(peer_key) {
            entries.retain(|&ts| ts > cutoff);
            if entries.is_empty() {
                self.failures.remove(peer_key);
            }
        }
    }

    fn prune_all_stale(&mut self, now_ms: u64) {
        let cutoff = now_ms.saturating_sub(self.window_ms);
        self.failures.retain(|_, entries| {
            entries.retain(|&ts| ts > cutoff);
            !entries.is_empty()
        });
    }

    /// Returns `Ok(())` if `peer_key` has remaining attempts in the current sliding window.
    pub fn check_allowed(&mut self, peer_key: &str, now_ms: u64) -> Result<(), TeamJoinError> {
        self.prune_peer(peer_key, now_ms);
        let count = self.failures.get(peer_key).map_or(0, Vec::len);
        if count >= self.max_failures {
            return Err(TeamJoinError::RateLimited);
        }
        Ok(())
    }

    /// Records a failed join attempt for `peer_key` at `now_ms`.
    pub fn record_failure(&mut self, peer_key: &str, now_ms: u64) {
        if self.failures.len() >= MAX_RATE_LIMITER_PEERS && !self.failures.contains_key(peer_key) {
            self.prune_all_stale(now_ms);
            if self.failures.len() >= MAX_RATE_LIMITER_PEERS {
                if let Some(oldest_key) = self.failures.keys().next().cloned() {
                    self.failures.remove(&oldest_key);
                }
            }
        }
        self.prune_peer(peer_key, now_ms);
        self.failures
            .entry(peer_key.to_string())
            .or_default()
            .push(now_ms);
    }

    /// Clears recorded failures for `peer_key` after a successful handshake.
    pub fn record_success(&mut self, peer_key: &str) {
        self.failures.remove(peer_key);
    }

    /// Takes back the attempt that was counted before a handshake completed.
    pub fn forgive_latest(&mut self, peer_key: &str) {
        if let Some(entries) = self.failures.get_mut(peer_key) {
            entries.pop();
            if entries.is_empty() {
                self.failures.remove(peer_key);
            }
        }
    }

    /// Returns the number of recent failed attempts for `peer_key` in the active window.
    pub fn recent_failures(&mut self, peer_key: &str, now_ms: u64) -> usize {
        self.prune_peer(peer_key, now_ms);
        self.failures.get(peer_key).map_or(0, Vec::len)
    }
}

// ── Transcript Hash & HKDF Session Keys ────────────────────────────────────────

#[derive(Zeroize, ZeroizeOnDrop)]
struct TeamJoinSessionKeys {
    transcript_hash: [u8; 32],
    k_aead: [u8; 32],
    k_confirm_host: [u8; 32],
    k_confirm_joiner: [u8; 32],
    k_commit: [u8; 32],
    motif_ekm: [u8; 8],
}

struct TeamTranscriptInputs<'a> {
    team_circle_id: TeamCircleId,
    mode: TeamJoinMode,
    session_id: &'a [u8; 16],
    joiner_nonce: &'a [u8; 16],
    host_nonce: &'a [u8; 16],
    joiner_device_id: DeviceId,
    host_device_id: DeviceId,
    pake_msg_a: &'a [u8],
    pake_msg_b: &'a [u8],
}

fn compute_team_transcript_hash(inputs: TeamTranscriptInputs<'_>) -> [u8; 32] {
    let mut h = Sha256::new();
    let write_lp = |hasher: &mut Sha256, bytes: &[u8]| {
        hasher.update((bytes.len() as u32).to_be_bytes());
        hasher.update(bytes);
    };
    write_lp(&mut h, TEAM_JOIN_CIPHERSUITE.as_bytes());
    h.update(PROTOCOL_VERSION.to_be_bytes());
    write_lp(&mut h, &inputs.team_circle_id.0);
    h.update([match inputs.mode {
        TeamJoinMode::RoomCode6 => 1u8,
        TeamJoinMode::QrSecret => 2u8,
    }]);
    write_lp(&mut h, inputs.session_id);
    write_lp(&mut h, inputs.joiner_nonce);
    write_lp(&mut h, inputs.host_nonce);
    write_lp(&mut h, &inputs.joiner_device_id.0);
    write_lp(&mut h, &inputs.host_device_id.0);
    write_lp(&mut h, inputs.pake_msg_a);
    write_lp(&mut h, inputs.pake_msg_b);

    let digest = h.finalize();
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}

fn derive_team_session_keys(
    shared_key: &[u8],
    transcript_hash: [u8; 32],
) -> Result<TeamJoinSessionKeys, CryptoError> {
    let k_aead = hkdf_sha256_32(&transcript_hash, shared_key, TEAM_HKDF_INFO_AEAD)?;
    let k_confirm_host =
        hkdf_sha256_32(&transcript_hash, shared_key, TEAM_HKDF_INFO_CONFIRM_HOST)?;
    let k_confirm_joiner =
        hkdf_sha256_32(&transcript_hash, shared_key, TEAM_HKDF_INFO_CONFIRM_JOINER)?;
    let k_commit = hkdf_sha256_32(&transcript_hash, shared_key, TEAM_HKDF_INFO_COMMIT)?;
    let motif_full = Zeroizing::new(hkdf_sha256_32(
        &transcript_hash,
        shared_key,
        TEAM_HKDF_INFO_MOTIF,
    )?);
    let mut motif_ekm = [0u8; 8];
    motif_ekm.copy_from_slice(&motif_full[..8]);

    Ok(TeamJoinSessionKeys {
        transcript_hash,
        k_aead,
        k_confirm_host,
        k_confirm_joiner,
        k_commit,
        motif_ekm,
    })
}

fn hmac_tag(key: &[u8; 32], domain: &[u8], transcript_hash: &[u8; 32]) -> [u8; 32] {
    let mut mac = <HmacSha256 as Mac>::new_from_slice(key).expect("HMAC accepts any key len");
    mac.update(domain);
    mac.update(transcript_hash);
    let bytes = mac.finalize().into_bytes();
    let mut out = [0u8; 32];
    out.copy_from_slice(&bytes);
    out
}

fn verify_hmac_ct(expected: &[u8; 32], actual: &[u8; 32]) -> Result<(), TeamJoinError> {
    if bool::from(expected.ct_eq(actual)) {
        Ok(())
    } else {
        Err(TeamJoinError::ConfirmMismatch)
    }
}

// ── SPAKE2 Joiner & Host State Machines ────────────────────────────────────────

/// Joiner-side RFC 9382 SPAKE2 state machine for Room Code / QR Team Circle joining.
pub struct TeamJoinerSession {
    team_circle_id: TeamCircleId,
    mode: TeamJoinMode,
    session_id: [u8; 16],
    joiner_nonce: [u8; 16],
    pake_msg_a: Vec<u8>,
    device_identity: DeviceIdentity,
    device_profile: DeviceProfile,
    user_profile: TeamUserProfile,
    binding: UserDeviceBinding,
    spake: Option<Spake2<Ed25519Group>>,
    keys: Option<TeamJoinSessionKeys>,
    host_user_profile: Option<TeamUserProfile>,
    host_device_profile: Option<DeviceProfile>,
    motif: Option<VisualVerificationMotif>,
}

impl TeamJoinerSession {
    /// Step 1: Starts SPAKE2 Party A, signs the joiner's `UserDeviceBinding`, and produces
    /// [`TeamWireMessage::TeamJoinIntent`].
    #[allow(clippy::too_many_arguments)]
    pub fn start(
        team_circle_id: TeamCircleId,
        mode: TeamJoinMode,
        secret_bytes: &[u8],
        user_keys: &UserIdentityKeys,
        user_profile: TeamUserProfile,
        device_identity: DeviceIdentity,
        device_profile: DeviceProfile,
        issued_at_ms: u64,
    ) -> Result<(Self, TeamWireMessage), TeamJoinError> {
        if user_profile.user_id != user_keys.user_id()
            || user_profile.user_ed25519_pub != user_keys.public_bytes()
        {
            return Err(TeamJoinError::IdentityMismatch(
                "joiner user_profile does not match user_keys".into(),
            ));
        }
        validate_team_name(&user_profile.display_name)?;

        if device_profile.device_id != device_identity.device_id()
            || device_profile.ed25519_pub != device_identity.ed25519_public_bytes()
        {
            return Err(TeamJoinError::IdentityMismatch(
                "joiner device_profile does not match device_identity".into(),
            ));
        }
        if !is_valid_wire_device_name(&device_profile.device_name) {
            return Err(TeamJoinError::IdentityMismatch(
                "invalid joiner device_name".into(),
            ));
        }

        let binding = user_keys.sign_device_binding(
            device_profile.device_id,
            &device_profile.ed25519_pub,
            issued_at_ms,
        );

        let mut session_id = [0u8; 16];
        let mut joiner_nonce = [0u8; 16];
        OsRng.fill_bytes(&mut session_id);
        OsRng.fill_bytes(&mut joiner_nonce);

        let (spake, pake_msg_a) = Spake2::<Ed25519Group>::start_a(
            &Password::new(secret_bytes),
            &Identity::new(TEAM_SPAKE2_JOINER_ID),
            &Identity::new(TEAM_SPAKE2_HOST_ID),
        );

        let intent = TeamWireMessage::TeamJoinIntent {
            protocol_version: PROTOCOL_VERSION,
            team_circle_id,
            mode,
            session_id,
            joiner_nonce,
            joiner_device_id: device_identity.device_id(),
            pake_msg_a: pake_msg_a.clone(),
        };

        let session = Self {
            team_circle_id,
            mode,
            session_id,
            joiner_nonce,
            pake_msg_a,
            device_identity,
            device_profile,
            user_profile,
            binding,
            spake: Some(spake),
            keys: None,
            host_user_profile: None,
            host_device_profile: None,
            motif: None,
        };
        Ok((session, intent))
    }

    pub fn session_id(&self) -> &[u8; 16] {
        &self.session_id
    }

    pub fn verification_motif(&self) -> Option<&VisualVerificationMotif> {
        self.motif.as_ref()
    }

    pub fn host_user_profile(&self) -> Option<&TeamUserProfile> {
        self.host_user_profile.as_ref()
    }

    pub fn host_device_profile(&self) -> Option<&DeviceProfile> {
        self.host_device_profile.as_ref()
    }

    /// Step 3: Verifies [`TeamWireMessage::TeamJoinOffer`], authenticates the Host's Ed25519
    /// transcript proof, derives the 4-tile [`VisualVerificationMotif`], and produces
    /// [`TeamWireMessage::TeamJoinProof`].
    pub fn handle_offer(
        &mut self,
        offer: &TeamWireMessage,
    ) -> Result<(TeamWireMessage, VisualVerificationMotif), TeamJoinError> {
        let TeamWireMessage::TeamJoinOffer {
            session_id,
            host_nonce,
            host_device_id,
            pake_msg_b,
            confirm_host,
            encrypted_host_bundle,
        } = offer
        else {
            return Err(TeamJoinError::UnexpectedMessage);
        };

        if session_id != &self.session_id {
            return Err(TeamJoinError::SessionMismatch);
        }
        let spake = self
            .spake
            .take()
            .ok_or_else(|| TeamJoinError::Spake2("joiner SPAKE2 state already consumed".into()))?;
        let shared = Zeroizing::new(
            spake
                .finish(pake_msg_b)
                .map_err(|e| TeamJoinError::Spake2(format!("{e:?}")))?,
        );

        let transcript_hash = compute_team_transcript_hash(TeamTranscriptInputs {
            team_circle_id: self.team_circle_id,
            mode: self.mode,
            session_id: &self.session_id,
            joiner_nonce: &self.joiner_nonce,
            host_nonce,
            joiner_device_id: self.device_identity.device_id(),
            host_device_id: *host_device_id,
            pake_msg_a: &self.pake_msg_a,
            pake_msg_b,
        });
        let keys = derive_team_session_keys(&shared, transcript_hash)?;

        // 1. Verify Host's constant-time confirmation MAC before decrypting anything.
        let expected_host_confirm =
            hmac_tag(&keys.k_confirm_host, b"confirm-host", &keys.transcript_hash);
        verify_hmac_ct(&expected_host_confirm, confirm_host)?;

        // 2. Decrypt and authenticate Host identity bundle.
        let plain_host = Zeroizing::new(chacha_open(
            &keys.k_aead,
            &keys.transcript_hash,
            encrypted_host_bundle,
        )?);
        let host_bundle: EncryptedTeamHostBundle = ciborium::from_reader(plain_host.as_slice())
            .map_err(|e| TeamJoinError::Serialization(e.to_string()))?;

        if host_bundle.team_circle_id != self.team_circle_id {
            return Err(TeamJoinError::TeamCircleIdMismatch);
        }
        if host_bundle.host_device_profile.device_id != *host_device_id
            || DeviceId::from_ed25519_pub(&host_bundle.host_device_profile.ed25519_pub)
                != *host_device_id
        {
            return Err(TeamJoinError::IdentityMismatch(
                "host device_id mismatch".into(),
            ));
        }
        if UserId::from_ed25519_pub(&host_bundle.host_user_profile.user_ed25519_pub)
            != host_bundle.host_user_profile.user_id
        {
            return Err(TeamJoinError::IdentityMismatch(
                "host user_id mismatch".into(),
            ));
        }

        let mut host_sig_msg = HOST_TRANSCRIPT_SIG_DOMAIN.to_vec();
        host_sig_msg.extend_from_slice(&keys.transcript_hash);
        verify_ed25519(
            &host_bundle.host_device_profile.ed25519_pub,
            &host_sig_msg,
            &host_bundle.host_transcript_sig,
        )?;

        // 3. Sign joiner transcript proof and seal joiner's identity + UserDeviceBinding.
        let mut joiner_sig_msg = JOINER_TRANSCRIPT_SIG_DOMAIN.to_vec();
        joiner_sig_msg.extend_from_slice(&keys.transcript_hash);
        let joiner_bundle = EncryptedTeamJoinerBundle {
            user_profile: self.user_profile.clone(),
            device_profile: self.device_profile.clone(),
            binding: self.binding.clone(),
            joiner_transcript_sig: self.device_identity.sign(&joiner_sig_msg).to_vec(),
        };
        let mut plain_joiner = Zeroizing::new(Vec::new());
        ciborium::into_writer(&joiner_bundle, &mut *plain_joiner)
            .map_err(|e| TeamJoinError::Serialization(e.to_string()))?;
        let encrypted_joiner_bundle =
            chacha_seal(&keys.k_aead, &keys.transcript_hash, &plain_joiner)?;

        let confirm_joiner = hmac_tag(
            &keys.k_confirm_joiner,
            b"confirm-joiner",
            &keys.transcript_hash,
        );

        let motif = derive_visual_verification_motif(&keys.motif_ekm);
        self.host_user_profile = Some(host_bundle.host_user_profile);
        self.host_device_profile = Some(host_bundle.host_device_profile);
        self.motif = Some(motif.clone());
        self.keys = Some(keys);

        let proof = TeamWireMessage::TeamJoinProof {
            session_id: self.session_id,
            confirm_joiner,
            encrypted_joiner_bundle,
        };
        Ok((proof, motif))
    }

    /// Step 5 (Final): Verifies [`TeamWireMessage::TeamJoinCommit`], decrypts and strictly
    /// validates the returned [`TeamCircleSnapshot`], and confirms both this device and the
    /// authenticated host are active members.
    pub fn handle_commit(
        &self,
        commit: &TeamWireMessage,
    ) -> Result<TeamCircleSnapshot, TeamJoinError> {
        let TeamWireMessage::TeamJoinCommit {
            session_id,
            commit_receipt,
            encrypted_commit_bundle,
        } = commit
        else {
            return Err(TeamJoinError::UnexpectedMessage);
        };

        if session_id != &self.session_id {
            return Err(TeamJoinError::SessionMismatch);
        }
        let keys = self
            .keys
            .as_ref()
            .ok_or_else(|| TeamJoinError::Spake2("missing derived session keys".into()))?;
        let host_dev = self
            .host_device_profile
            .as_ref()
            .ok_or_else(|| TeamJoinError::IdentityMismatch("missing authenticated host".into()))?;

        let expected_receipt = hmac_tag(&keys.k_commit, b"commit-receipt", &keys.transcript_hash);
        verify_hmac_ct(&expected_receipt, commit_receipt)?;

        let plain_snap = Zeroizing::new(chacha_open(
            &keys.k_aead,
            &keys.transcript_hash,
            encrypted_commit_bundle,
        )?);
        let snapshot: TeamCircleSnapshot = ciborium::from_reader(plain_snap.as_slice())
            .map_err(|e| TeamJoinError::Serialization(e.to_string()))?;

        let mgr = TeamCircleManager::from_snapshot(snapshot.clone())?;
        if mgr.team_circle_id() != self.team_circle_id {
            return Err(TeamJoinError::TeamCircleIdMismatch);
        }
        if mgr.is_dissolved() {
            return Err(TeamJoinError::TeamCircle(TeamCircleError::Dissolved));
        }
        if !mgr.is_key_current() {
            return Err(TeamJoinError::IdentityMismatch(
                "joined TeamCircleSnapshot carries a stale key_epoch_hash".into(),
            ));
        }

        let Some((own_user, own_dev)) = mgr.find_device(&self.device_identity.device_id()) else {
            return Err(TeamJoinError::IdentityMismatch(
                "joined TeamCircleSnapshot does not contain this device".into(),
            ));
        };
        if own_user.profile.user_id != self.user_profile.user_id
            || own_dev.profile.ed25519_pub != self.device_identity.ed25519_public_bytes()
            || own_dev.profile.x25519_pub != self.device_identity.x25519_public_bytes()
        {
            return Err(TeamJoinError::IdentityMismatch(
                "joined TeamCircleSnapshot keys do not match this device".into(),
            ));
        }

        let Some((_, committed_host_dev)) = mgr.find_device(&host_dev.device_id) else {
            return Err(TeamJoinError::IdentityMismatch(
                "joined TeamCircleSnapshot does not contain authenticated host".into(),
            ));
        };
        if committed_host_dev.profile.ed25519_pub != host_dev.ed25519_pub {
            return Err(TeamJoinError::IdentityMismatch(
                "joined TeamCircleSnapshot host key mismatch".into(),
            ));
        }

        Ok(snapshot)
    }
}

/// Host/CoHost-side RFC 9382 SPAKE2 state machine for admitting joiners via Room Code or QR.
pub struct TeamJoinHostSession {
    team_circle_id: TeamCircleId,
    session_id: [u8; 16],
    joiner_device_id: DeviceId,
    host_identity: DeviceIdentity,
    keys: TeamJoinSessionKeys,
    motif: VisualVerificationMotif,
    committed: bool,
}

impl TeamJoinHostSession {
    /// Step 2: Rate-limits `peer_key`, runs SPAKE2 Party B against [`TeamWireMessage::TeamJoinIntent`],
    /// and returns `(session, TeamWireMessage::TeamJoinOffer)`.
    #[allow(clippy::too_many_arguments)]
    pub fn handle_intent(
        circle: &TeamCircleManager,
        host_identity: DeviceIdentity,
        expected_mode: TeamJoinMode,
        secret_bytes: &[u8],
        intent: &TeamWireMessage,
        rate_limiter: &mut TeamJoinRateLimiter,
        peer_key: &str,
        now_ms: u64,
    ) -> Result<(Self, TeamWireMessage), TeamJoinError> {
        rate_limiter.check_allowed(peer_key, now_ms)?;

        if circle.is_dissolved() {
            return Err(TeamJoinError::TeamCircle(TeamCircleError::Dissolved));
        }
        if circle.policy().join_policy == TeamJoinPolicy::Locked {
            return Err(TeamJoinError::JoinPolicyRejected);
        }

        let Some((host_user_entry, host_dev_entry)) = circle.find_device(&host_identity.device_id())
        else {
            return Err(TeamJoinError::TeamCircle(
                TeamCircleError::UnauthorizedAuthor(host_identity.device_id()),
            ));
        };
        if !matches!(host_user_entry.role, TeamRole::Host | TeamRole::CoHost) {
            return Err(TeamJoinError::TeamCircle(
                TeamCircleError::InsufficientPermission(
                    "only Host or CoHost may handle Team join intents".into(),
                ),
            ));
        }

        let TeamWireMessage::TeamJoinIntent {
            protocol_version,
            team_circle_id,
            mode,
            session_id,
            joiner_nonce,
            joiner_device_id,
            pake_msg_a,
        } = intent
        else {
            return Err(TeamJoinError::UnexpectedMessage);
        };

        if *protocol_version != PROTOCOL_VERSION {
            return Err(TeamJoinError::VersionMismatch {
                expected: PROTOCOL_VERSION,
                got: *protocol_version,
            });
        }
        if *team_circle_id != circle.team_circle_id() {
            return Err(TeamJoinError::TeamCircleIdMismatch);
        }
        if *mode != expected_mode {
            return Err(TeamJoinError::ModeMismatch);
        }

        if circle.requires_host_approval(None, joiner_device_id) {
            return Err(TeamJoinError::ApprovalRequired);
        }

        let mut host_nonce = [0u8; 16];
        OsRng.fill_bytes(&mut host_nonce);

        let (spake, pake_msg_b) = Spake2::<Ed25519Group>::start_b(
            &Password::new(secret_bytes),
            &Identity::new(TEAM_SPAKE2_JOINER_ID),
            &Identity::new(TEAM_SPAKE2_HOST_ID),
        );
        let shared = match spake.finish(pake_msg_a) {
            Ok(s) => Zeroizing::new(s),
            Err(e) => {
                rate_limiter.record_failure(peer_key, now_ms);
                return Err(TeamJoinError::Spake2(format!("{e:?}")));
            }
        };

        let transcript_hash = compute_team_transcript_hash(TeamTranscriptInputs {
            team_circle_id: *team_circle_id,
            mode: *mode,
            session_id,
            joiner_nonce,
            host_nonce: &host_nonce,
            joiner_device_id: *joiner_device_id,
            host_device_id: host_identity.device_id(),
            pake_msg_a,
            pake_msg_b: &pake_msg_b,
        });
        let keys = derive_team_session_keys(&shared, transcript_hash)?;
        let motif = derive_visual_verification_motif(&keys.motif_ekm);

        let mut host_sig_msg = HOST_TRANSCRIPT_SIG_DOMAIN.to_vec();
        host_sig_msg.extend_from_slice(&keys.transcript_hash);
        let host_bundle = EncryptedTeamHostBundle {
            host_user_profile: host_user_entry.profile.clone(),
            host_device_profile: host_dev_entry.profile.clone(),
            team_name: circle.policy().name.clone(),
            team_circle_id: *team_circle_id,
            host_transcript_sig: host_identity.sign(&host_sig_msg).to_vec(),
        };
        let mut plain_host = Zeroizing::new(Vec::new());
        ciborium::into_writer(&host_bundle, &mut *plain_host)
            .map_err(|e| TeamJoinError::Serialization(e.to_string()))?;
        let encrypted_host_bundle = chacha_seal(&keys.k_aead, &keys.transcript_hash, &plain_host)?;

        let confirm_host = hmac_tag(&keys.k_confirm_host, b"confirm-host", &keys.transcript_hash);

        let offer = TeamWireMessage::TeamJoinOffer {
            session_id: *session_id,
            host_nonce,
            host_device_id: host_identity.device_id(),
            pake_msg_b,
            confirm_host,
            encrypted_host_bundle,
        };

        Ok((
            Self {
                team_circle_id: *team_circle_id,
                session_id: *session_id,
                joiner_device_id: *joiner_device_id,
                host_identity,
                keys,
                motif,
                committed: false,
            },
            offer,
        ))
    }

    pub fn session_id(&self) -> &[u8; 16] {
        &self.session_id
    }

    pub fn verification_motif(&self) -> &VisualVerificationMotif {
        &self.motif
    }

    /// Step 4: Verifies [`TeamWireMessage::TeamJoinProof`], validates `UserDeviceBinding` and
    /// transcript signature, admits the device to `circle`, and returns
    /// `(TeamWireMessage::TeamJoinCommit, new_epoch)`.
    pub fn handle_proof(
        &mut self,
        proof: &TeamWireMessage,
        circle: &mut TeamCircleManager,
        rate_limiter: &mut TeamJoinRateLimiter,
        peer_key: &str,
        now_ms: u64,
    ) -> Result<(TeamWireMessage, TeamEpoch), TeamJoinError> {
        if self.committed {
            return Err(TeamJoinError::SessionMismatch);
        }
        if circle.team_circle_id() != self.team_circle_id {
            return Err(TeamJoinError::TeamCircleIdMismatch);
        }

        let bundle = match self.verify_proof_inner(proof) {
            Ok(b) => b,
            Err(err) => {
                if !matches!(err, TeamJoinError::Serialization(_)) {
                    rate_limiter.record_failure(peer_key, now_ms);
                }
                return Err(err);
            }
        };

        // Knowing a code is not enough after a removal, whichever device the
        // same person uses.
        if circle.requires_host_approval(Some(&bundle.user_profile.user_id), &self.joiner_device_id) {
            return Err(TeamJoinError::ApprovalRequired);
        }

        let assigned_role = circle
            .role_of_user(&bundle.user_profile.user_id)
            .unwrap_or(TeamRole::Member);
        let device_entry = TeamDeviceEntry {
            profile: bundle.device_profile,
            binding: bundle.binding,
            added_at_ms: now_ms,
        };

        let new_epoch = circle.add_device(
            &self.host_identity,
            bundle.user_profile,
            assigned_role,
            device_entry,
            now_ms,
        )?;

        self.committed = true;
        rate_limiter.record_success(peer_key);

        let mut plain_snap = Zeroizing::new(Vec::new());
        ciborium::into_writer(circle.snapshot(), &mut *plain_snap)
            .map_err(|e| TeamJoinError::Serialization(e.to_string()))?;
        let encrypted_commit_bundle =
            chacha_seal(&self.keys.k_aead, &self.keys.transcript_hash, &plain_snap)?;
        let commit_receipt = hmac_tag(
            &self.keys.k_commit,
            b"commit-receipt",
            &self.keys.transcript_hash,
        );

        let commit = TeamWireMessage::TeamJoinCommit {
            session_id: self.session_id,
            commit_receipt,
            encrypted_commit_bundle,
        };
        Ok((commit, new_epoch))
    }

    fn verify_proof_inner(
        &self,
        proof: &TeamWireMessage,
    ) -> Result<EncryptedTeamJoinerBundle, TeamJoinError> {
        let TeamWireMessage::TeamJoinProof {
            session_id,
            confirm_joiner,
            encrypted_joiner_bundle,
        } = proof
        else {
            return Err(TeamJoinError::UnexpectedMessage);
        };

        if session_id != &self.session_id {
            return Err(TeamJoinError::SessionMismatch);
        }

        let expected_joiner_confirm = hmac_tag(
            &self.keys.k_confirm_joiner,
            b"confirm-joiner",
            &self.keys.transcript_hash,
        );
        verify_hmac_ct(&expected_joiner_confirm, confirm_joiner)?;

        let plain_joiner = Zeroizing::new(chacha_open(
            &self.keys.k_aead,
            &self.keys.transcript_hash,
            encrypted_joiner_bundle,
        )?);
        let bundle: EncryptedTeamJoinerBundle = ciborium::from_reader(plain_joiner.as_slice())
            .map_err(|e| TeamJoinError::Serialization(e.to_string()))?;

        if bundle.device_profile.device_id != self.joiner_device_id
            || DeviceId::from_ed25519_pub(&bundle.device_profile.ed25519_pub)
                != self.joiner_device_id
        {
            return Err(TeamJoinError::IdentityMismatch(
                "joiner device_id mismatch".into(),
            ));
        }

        validate_team_name(&bundle.user_profile.display_name)?;
        if !is_valid_wire_device_name(&bundle.device_profile.device_name) {
            return Err(TeamJoinError::IdentityMismatch(
                "invalid joiner device_name".into(),
            ));
        }

        verify_user_device_binding(&bundle.user_profile, &bundle.device_profile, &bundle.binding)?;

        let mut joiner_sig_msg = JOINER_TRANSCRIPT_SIG_DOMAIN.to_vec();
        joiner_sig_msg.extend_from_slice(&self.keys.transcript_hash);
        verify_ed25519(
            &bundle.device_profile.ed25519_pub,
            &joiner_sig_msg,
            &bundle.joiner_transcript_sig,
        )?;

        Ok(bundle)
    }
}

// ── Nearby Host Approval Validation Helper ─────────────────────────────────────

/// Validates a [`TeamWireMessage::TeamNearbyJoinRequest`] against `circle`'s join policy,
/// anti-impersonation `UserDeviceBinding`, and existing roster before prompting the Host to
/// compare the 4-tile Visual Verification Motif.
pub fn validate_nearby_join_request(
    circle: &TeamCircleManager,
    msg: &TeamWireMessage,
) -> Result<(TeamUserProfile, TeamDeviceEntry), TeamJoinError> {
    if circle.is_dissolved() {
        return Err(TeamJoinError::TeamCircle(TeamCircleError::Dissolved));
    }
    if circle.policy().join_policy != TeamJoinPolicy::CodeAndNearby {
        return Err(TeamJoinError::JoinPolicyRejected);
    }

    let TeamWireMessage::TeamNearbyJoinRequest {
        team_circle_id,
        user_profile,
        device,
    } = msg
    else {
        return Err(TeamJoinError::UnexpectedMessage);
    };

    if *team_circle_id != circle.team_circle_id() {
        return Err(TeamJoinError::TeamCircleIdMismatch);
    }

    validate_team_name(&user_profile.display_name)?;
    if !is_valid_wire_device_name(&device.profile.device_name) {
        return Err(TeamJoinError::IdentityMismatch(
            "invalid nearby joiner device_name".into(),
        ));
    }

    verify_user_device_binding(user_profile, &device.profile, &device.binding)?;

    // Reject attempts to impersonate an existing UserId with a different public key
    // or hijack a device already bound to another user.
    if let Some(existing_user) = circle.find_user(&user_profile.user_id) {
        if existing_user.profile.user_ed25519_pub != user_profile.user_ed25519_pub {
            return Err(TeamJoinError::IdentityMismatch(
                "user_ed25519_pub mismatch for existing UserId".into(),
            ));
        }
    }
    if let Some((owner, _)) = circle.find_device(&device.profile.device_id) {
        if owner.profile.user_id != user_profile.user_id {
            return Err(TeamJoinError::IdentityMismatch(
                "device_id is already bound to a different user".into(),
            ));
        }
    }

    Ok((user_profile.clone(), device.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use unisync_protocol::{PlatformKind, TeamCirclePolicy, TeamTtlMode, TransportTier, SPACE_MASK_DUAL};

    fn make_dev(name: &str) -> (DeviceIdentity, DeviceProfile) {
        let id = DeviceIdentity::generate();
        let prof = DeviceProfile {
            device_id: id.device_id(),
            device_name: name.into(),
            platform: PlatformKind::MacOs,
            os_version: "15.0".into(),
            app_version: "0.7.1".into(),
            ed25519_pub: id.ed25519_public_bytes(),
            x25519_pub: id.x25519_public_bytes(),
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
        };
        (id, prof)
    }

    fn make_host_circle() -> (UserIdentityKeys, DeviceIdentity, DeviceProfile, TeamCircleManager) {
        let host_user = UserIdentityKeys::generate();
        let (host_dev, host_prof) = make_dev("PraBookPro");
        let policy = TeamCirclePolicy {
            name: "Design Sprint".into(),
            monogram: "DS".into(),
            ttl_mode: TeamTtlMode::EphemeralSession,
            expires_at_ms: Some(1_900_000_000_000),
            join_policy: TeamJoinPolicy::CodeAndNearby,
            lan_only: true,
            allow_mesh_vpn: false,
            allow_self_device_addition: true,
            stealth_mdns: false,
        };
        let mgr = TeamCircleManager::create(
            &host_user,
            host_user.make_profile("Prabesh", 1).unwrap(),
            &host_dev,
            host_prof.clone(),
            policy,
            1_000,
        )
        .unwrap();
        (host_user, host_dev, host_prof, mgr)
    }

    #[test]
    fn visual_verification_motif_bit_extraction_matches_spec() {
        // ekm[0..4] = 482_910 = 0x00075E5E
        // ekm[4] = 0b00_1_10_011 = 0x33 -> color 3 (Rose), shape 2 (HollowRing), translucent = true
        // ekm[5] = 0b00_0_01_000 = 0x08 -> color 0 (Emerald), shape 1 (InnerCircleDot), translucent = false
        // ekm[6] = 0b00_1_11_111 = 0x3F -> color 7 (Cobalt), shape 3 (DiagonalSlash), translucent = true
        // ekm[7] = 0b00_0_00_001 = 0x01 -> color 1 (Cyan), shape 0 (SolidSquare), translucent = false
        let ekm = [0x00, 0x07, 0x5E, 0x5E, 0x33, 0x08, 0x3F, 0x01];
        let m = derive_visual_verification_motif(&ekm);
        assert_eq!(m.sas_code, "482910");
        assert_eq!(m.sas_display, "482 910");
        assert_eq!(
            m.tiles[0],
            MotifTile {
                color: MotifColor::Rose,
                shape: MotifShape::HollowRing,
                translucent: true,
            }
        );
        assert_eq!(
            m.tiles[1],
            MotifTile {
                color: MotifColor::Emerald,
                shape: MotifShape::InnerCircleDot,
                translucent: false,
            }
        );
        assert_eq!(
            m.tiles[2],
            MotifTile {
                color: MotifColor::Cobalt,
                shape: MotifShape::DiagonalSlash,
                translucent: true,
            }
        );
        assert_eq!(
            m.tiles[3],
            MotifTile {
                color: MotifColor::Cyan,
                shape: MotifShape::SolidSquare,
                translucent: false,
            }
        );
    }

    #[test]
    fn spake2_room_code_and_qr_join_end_to_end_and_wrong_code_rate_limit() {
        let (_host_user, host_dev, host_prof, mut circle) = make_host_circle();
        let mut limiter = TeamJoinRateLimiter::new();

        // 1. Room Code 6-digit SPAKE2 flow
        let code = generate_team_room_code();
        assert_eq!(code.len(), 6);
        assert!(code.chars().all(|c| c.is_ascii_digit()));

        let maya_user = UserIdentityKeys::generate();
        let maya_prof = maya_user.make_profile("Maya Lin", 2).unwrap();
        let (maya_dev, maya_dev_prof) = make_dev("Maya MacBook");

        let (mut joiner, intent) = TeamJoinerSession::start(
            circle.team_circle_id(),
            TeamJoinMode::RoomCode6,
            code.as_bytes(),
            &maya_user,
            maya_prof.clone(),
            maya_dev.clone(),
            maya_dev_prof.clone(),
            2_000,
        )
        .unwrap();

        let (mut host_sess, offer) = TeamJoinHostSession::handle_intent(
            &circle,
            host_dev.clone(),
            TeamJoinMode::RoomCode6,
            code.as_bytes(),
            &intent,
            &mut limiter,
            "192.168.1.50",
            2_001,
        )
        .unwrap();

        let (proof, joiner_motif) = joiner.handle_offer(&offer).unwrap();
        assert_eq!(&joiner_motif, host_sess.verification_motif());

        let (commit, new_epoch) = host_sess
            .handle_proof(&proof, &mut circle, &mut limiter, "192.168.1.50", 2_002)
            .unwrap();
        assert_eq!(new_epoch.body.epoch, 1);

        let snap = joiner.handle_commit(&commit).unwrap();
        let maya_circle = TeamCircleManager::from_snapshot(snap).unwrap();
        assert!(maya_circle.is_active_device(&maya_dev.device_id()));
        assert_eq!(maya_circle.team_secret_epoch_key(), circle.team_secret_epoch_key());

        // 2. QR Invite URI roundtrip + SPAKE2 QrSecret flow
        let (qr_payload, qr_uri) = create_team_qr_invite(
            &circle,
            host_dev.device_id(),
            "Prabesh",
            host_prof.endpoints.clone(),
            9_000_000,
        )
        .unwrap();
        let parsed_qr = parse_team_qr_invite(&qr_uri).unwrap();
        assert_eq!(parsed_qr, qr_payload);

        let alex_user = UserIdentityKeys::generate();
        let (alex_dev, alex_dev_prof) = make_dev("Alex ThinkPad");
        let (mut alex_joiner, qr_intent) = TeamJoinerSession::start(
            parsed_qr.team_circle_id,
            TeamJoinMode::QrSecret,
            &parsed_qr.pake_secret,
            &alex_user,
            alex_user.make_profile("Alex Rivera", 3).unwrap(),
            alex_dev.clone(),
            alex_dev_prof,
            3_000,
        )
        .unwrap();
        let (mut qr_host, qr_offer) = TeamJoinHostSession::handle_intent(
            &circle,
            host_dev.clone(),
            TeamJoinMode::QrSecret,
            &qr_payload.pake_secret,
            &qr_intent,
            &mut limiter,
            "192.168.1.51",
            3_001,
        )
        .unwrap();
        let (qr_proof, _) = alex_joiner.handle_offer(&qr_offer).unwrap();
        let (qr_commit, _) = qr_host
            .handle_proof(&qr_proof, &mut circle, &mut limiter, "192.168.1.51", 3_002)
            .unwrap();
        let alex_snap = alex_joiner.handle_commit(&qr_commit).unwrap();
        assert!(TeamCircleManager::from_snapshot(alex_snap)
            .unwrap()
            .is_active_device(&alex_dev.device_id()));

        // 3. Wrong room code fails + RateLimiter locks out after 3 failed attempts within 60s
        let bad_user = UserIdentityKeys::generate();
        let (bad_dev, bad_prof) = make_dev("Attacker");
        for attempt in 0..3u64 {
            let (mut bad_joiner, bad_intent) = TeamJoinerSession::start(
                circle.team_circle_id(),
                TeamJoinMode::RoomCode6,
                b"000000",
                &bad_user,
                bad_user.make_profile("Mallory", 9).unwrap(),
                bad_dev.clone(),
                bad_prof.clone(),
                5_000 + attempt,
            )
            .unwrap();
            let (mut h_sess, h_offer) = TeamJoinHostSession::handle_intent(
                &circle,
                host_dev.clone(),
                TeamJoinMode::RoomCode6,
                b"999999",
                &bad_intent,
                &mut limiter,
                "attacker-ip",
                5_000 + attempt,
            )
            .unwrap();
            // Joiner immediately detects confirm_host mismatch
            assert!(matches!(
                bad_joiner.handle_offer(&h_offer),
                Err(TeamJoinError::ConfirmMismatch)
            ));
            // Even if attacker crafts a bogus proof, Host rejects and records failure
            let bogus_proof = TeamWireMessage::TeamJoinProof {
                session_id: *h_sess.session_id(),
                confirm_joiner: [0xEE; 32],
                encrypted_joiner_bundle: vec![0; 48],
            };
            assert!(matches!(
                h_sess.handle_proof(&bogus_proof, &mut circle, &mut limiter, "attacker-ip", 5_000 + attempt),
                Err(TeamJoinError::ConfirmMismatch)
            ));
        }

        // 4th attempt within 60s is immediately rate-limited!
        let (_, fourth_intent) = TeamJoinerSession::start(
            circle.team_circle_id(),
            TeamJoinMode::RoomCode6,
            b"999999",
            &bad_user,
            bad_user.make_profile("Mallory", 9).unwrap(),
            bad_dev,
            bad_prof,
            10_000,
        )
        .unwrap();
        assert!(matches!(
            TeamJoinHostSession::handle_intent(
                &circle,
                host_dev.clone(),
                TeamJoinMode::RoomCode6,
                b"999999",
                &fourth_intent,
                &mut limiter,
                "attacker-ip",
                10_000,
            ),
            Err(TeamJoinError::RateLimited)
        ));

        // After 60s window passes, rate limiter recovers cleanly.
        assert!(limiter.check_allowed("attacker-ip", 70_000).is_ok());
    }

    #[test]
    fn nearby_join_request_validates_binding_and_enforces_join_policy() {
        let (_host_user, host_dev, _host_prof, mut circle) = make_host_circle();
        let priya_user = UserIdentityKeys::generate();
        let priya_prof = priya_user.make_profile("Priya Nair", 5).unwrap();
        let (_priya_dev, priya_dev_prof) = make_dev("Priya Mac Studio");

        let good_req = TeamWireMessage::TeamNearbyJoinRequest {
            team_circle_id: circle.team_circle_id(),
            user_profile: priya_prof.clone(),
            device: TeamDeviceEntry {
                profile: priya_dev_prof.clone(),
                binding: priya_user.sign_device_binding(
                    priya_dev_prof.device_id,
                    &priya_dev_prof.ed25519_pub,
                    1_500,
                ),
                added_at_ms: 1_500,
            },
        };
        let (validated_user, validated_dev) =
            validate_nearby_join_request(&circle, &good_req).unwrap();
        assert_eq!(validated_user, priya_prof);
        assert_eq!(validated_dev.profile.device_id, priya_dev_prof.device_id);

        // Forged binding rejected
        let attacker = UserIdentityKeys::generate();
        let mut bad_binding = attacker.sign_device_binding(
            priya_dev_prof.device_id,
            &priya_dev_prof.ed25519_pub,
            1_500,
        );
        bad_binding.user_id = priya_prof.user_id;
        let bad_req = TeamWireMessage::TeamNearbyJoinRequest {
            team_circle_id: circle.team_circle_id(),
            user_profile: priya_prof,
            device: TeamDeviceEntry {
                profile: priya_dev_prof,
                binding: bad_binding,
                added_at_ms: 1_500,
            },
        };
        assert!(validate_nearby_join_request(&circle, &bad_req).is_err());

        // Switching policy to CodeOrQrOnly rejects nearby join requests
        let mut locked_policy = circle.policy().clone();
        locked_policy.join_policy = TeamJoinPolicy::CodeOrQrOnly;
        circle.update_policy(&host_dev, locked_policy, 2_000).unwrap();
        assert!(matches!(
            validate_nearby_join_request(&circle, &good_req),
            Err(TeamJoinError::JoinPolicyRejected)
        ));
    }
}
