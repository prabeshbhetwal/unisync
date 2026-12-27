//! Cryptographically verified LAN Team Circle state machine, `UserIdentityKeys`,
//! `UserDeviceBinding` anti-impersonation verification, blinded mDNS `ptag` derivation,
//! deterministic fork choice, and multi-circle `TeamCircleRegistry`.
//!
//! Security invariants:
//! - Strictly isolated from Personal `CircleManager` (`b"unisync-team-epoch-v1"` signing domain).
//! - Every device in a Team Circle carries a `UserDeviceBinding` signed by its owner's
//!   long-term `user_ed25519` key, preventing cross-user device spoofing.
//! - Instant revocation (`RevokeDevice`, `RevokeUser`) and `RotateKey` immediately rotate
//!   the 256-bit `team_secret_epoch_key`, invalidating old blinded mDNS presence tags (`ptag`).
//! - Zero network calls; purely deterministic verification and state transitions.

use crate::crypto::{hkdf_sha256_32, verify_ed25519, xchacha_open, xchacha_seal, CryptoError, DeviceIdentity};
use ed25519_dalek::{Signer, SigningKey};
use rand::rngs::OsRng;
use rand::RngCore;
use std::collections::HashMap;
use std::fmt;
use thiserror::Error;
use unisync_protocol::{
    is_valid_wire_device_name, is_valid_wire_team_name, validate_team_monogram, validate_team_name,
    DeviceId, DeviceProfile, TeamAction, TeamCircleId, TeamCirclePolicy, TeamCircleSnapshot,
    TeamDeviceEntry, TeamEpoch, TeamEpochBody, TeamKeyGrant, TeamRole, TeamUserEntry,
    TeamUserProfile, UserDeviceBinding, UserId, WireMessage,
};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

/// Domain separation label for wrapping `user_ed25519_secret` inside Personal Circle sync.
pub const PERSONAL_USER_KEY_INFO: &[u8] = b"unisync-personal-user-key-v1";

/// Domain separation prefix for keyed BLAKE3 blinded mDNS presence tags (`ptag`).
pub const TEAM_PRESENCE_DOMAIN: &[u8] = b"unisync-team-presence-v1";

/// Domain separation prefix for `TeamAction::LeaveUser` user-key authorization signatures.
pub const TEAM_LEAVE_USER_DOMAIN: &[u8] = b"unisync-team-leave-user-v1";

/// Recorded when the host withdraws an admission that never completed.
const JOIN_UNFINISHED_REASON: &str = "Join did not finish";
/// Recorded when the host carries over somebody's own departure.
const LEFT_TEAM_REASON: &str = "Left the team";

/// The full history travels in one 16 MiB frame. Removals keep some room of
/// their own so that a busy team can always be managed.
const MAX_TEAM_HISTORY_BYTES: u64 = 14 * 1024 * 1024;
const ROUTINE_TEAM_HISTORY_BYTES: u64 = 12 * 1024 * 1024;

/// Changes that had to be signed again after a fork, ready to send to peers.
#[derive(Debug, Default)]
pub(crate) struct ReissuedChanges {
    pub epochs: Vec<TeamEpoch>,
    pub key_grant: Option<TeamKeyGrant>,
}

#[derive(Debug, Error)]
pub enum TeamCircleError {
    #[error("empty team circle epoch chain")]
    EmptyChain,
    #[error("team_circle_id mismatch")]
    TeamCircleIdMismatch,
    #[error("non-monotonic epoch: expected {expected}, got {got}")]
    NonMonotonicEpoch { expected: u64, got: u64 },
    #[error("broken epoch hash chain at epoch {epoch}")]
    BrokenHashChain { epoch: u64 },
    #[error("author device {0} is not an active member of the prior epoch")]
    UnauthorizedAuthor(DeviceId),
    #[error("insufficient role permission: {0}")]
    InsufficientPermission(String),
    #[error("invalid user-device binding: {0}")]
    InvalidBinding(String),
    #[error("team circle is dissolved")]
    Dissolved,
    #[error("this team's history is full; create a new team to make further changes")]
    HistoryFull,
    #[error("invalid team circle state: {0}")]
    InvalidState(String),
    #[error("crypto error: {0}")]
    Crypto(#[from] CryptoError),
    #[error("protocol error: {0}")]
    Protocol(#[from] unisync_protocol::ProtocolError),
}

/// Long-term human person Ed25519 identity keypair synced strictly across a user's own
/// Personal Circle and used to sign [`UserDeviceBinding`] certificates for Team Circles.
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct UserIdentityKeys {
    secret: [u8; 32],
    #[zeroize(skip)]
    public: [u8; 32],
    #[zeroize(skip)]
    user_id: UserId,
}

impl fmt::Debug for UserIdentityKeys {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UserIdentityKeys")
            .field("user_id", &self.user_id)
            .field("public", &hex::encode(self.public))
            .field("secret", &"[REDACTED]")
            .finish()
    }
}

impl UserIdentityKeys {
    /// Generates a fresh 256-bit Ed25519 human person keypair via `OsRng`.
    pub fn generate() -> Self {
        let mut secret = [0u8; 32];
        OsRng.fill_bytes(&mut secret);
        Self::from_secret_bytes(secret)
    }

    /// Reconstructs `UserIdentityKeys` from a 32-byte Ed25519 secret seed.
    pub fn from_secret_bytes(secret: [u8; 32]) -> Self {
        let signing = SigningKey::from_bytes(&secret);
        let public = signing.verifying_key().to_bytes();
        let user_id = UserId::from_ed25519_pub(&public);
        Self {
            secret,
            public,
            user_id,
        }
    }

    pub fn secret_bytes(&self) -> [u8; 32] {
        self.secret
    }

    pub fn public_bytes(&self) -> [u8; 32] {
        self.public
    }

    pub fn user_id(&self) -> UserId {
        self.user_id
    }

    pub fn sign(&self, message: &[u8]) -> [u8; 64] {
        let signing = SigningKey::from_bytes(&self.secret);
        signing.sign(message).to_bytes()
    }

    /// Builds a validated [`TeamUserProfile`] for this human identity.
    pub fn make_profile(
        &self,
        display_name: impl Into<String>,
        avatar_seed: u32,
    ) -> Result<TeamUserProfile, TeamCircleError> {
        let validated = validate_team_name(&display_name.into())?;
        Ok(TeamUserProfile {
            user_id: self.user_id,
            display_name: validated,
            avatar_seed,
            user_ed25519_pub: self.public,
        })
    }

    /// Signs a [`UserDeviceBinding`] proving this human owns `device_id` (`device_ed25519_pub`).
    pub fn sign_device_binding(
        &self,
        device_id: DeviceId,
        device_ed25519_pub: &[u8; 32],
        issued_at_ms: u64,
    ) -> UserDeviceBinding {
        let msg = UserDeviceBinding::signing_bytes(
            self.user_id,
            &self.public,
            device_id,
            device_ed25519_pub,
            issued_at_ms,
        );
        let sig = self.sign(&msg);
        UserDeviceBinding {
            user_id: self.user_id,
            device_id,
            issued_at_ms,
            signature: sig.to_vec(),
        }
    }

    /// Domain-separated bytes signed by `user_ed25519` to authorize `TeamAction::LeaveUser`.
    pub fn leave_user_signing_bytes(
        team_circle_id: TeamCircleId,
        user_id: UserId,
        epoch: u64,
        timestamp_ms: u64,
    ) -> Vec<u8> {
        let mut buf = Vec::with_capacity(TEAM_LEAVE_USER_DOMAIN.len() + 16 + 16 + 8 + 8);
        buf.extend_from_slice(TEAM_LEAVE_USER_DOMAIN);
        buf.extend_from_slice(&team_circle_id.0);
        buf.extend_from_slice(&user_id.0);
        buf.extend_from_slice(&epoch.to_be_bytes());
        buf.extend_from_slice(&timestamp_ms.to_be_bytes());
        buf
    }

    /// Signs a full-user voluntary departure from `team_circle_id` at `epoch`.
    pub fn sign_leave_user(
        &self,
        team_circle_id: TeamCircleId,
        epoch: u64,
        timestamp_ms: u64,
    ) -> Vec<u8> {
        let msg = Self::leave_user_signing_bytes(team_circle_id, self.user_id, epoch, timestamp_ms);
        self.sign(&msg).to_vec()
    }
}

/// Strictly verifies a [`UserDeviceBinding`] certificate against both `user_profile` and `device_profile`.
pub fn verify_user_device_binding(
    user_profile: &TeamUserProfile,
    device_profile: &DeviceProfile,
    binding: &UserDeviceBinding,
) -> Result<(), TeamCircleError> {
    if UserId::from_ed25519_pub(&user_profile.user_ed25519_pub) != user_profile.user_id {
        return Err(TeamCircleError::InvalidBinding(
            "user_id does not match user_ed25519_pub".into(),
        ));
    }
    if binding.user_id != user_profile.user_id {
        return Err(TeamCircleError::InvalidBinding(
            "binding user_id does not match user_profile".into(),
        ));
    }
    if DeviceId::from_ed25519_pub(&device_profile.ed25519_pub) != device_profile.device_id {
        return Err(TeamCircleError::InvalidBinding(
            "device_id does not match device ed25519_pub".into(),
        ));
    }
    if binding.device_id != device_profile.device_id {
        return Err(TeamCircleError::InvalidBinding(
            "binding device_id does not match device_profile".into(),
        ));
    }
    let msg = UserDeviceBinding::signing_bytes(
        user_profile.user_id,
        &user_profile.user_ed25519_pub,
        device_profile.device_id,
        &device_profile.ed25519_pub,
        binding.issued_at_ms,
    );
    verify_ed25519(&user_profile.user_ed25519_pub, &msg, &binding.signature)
        .map_err(|_| TeamCircleError::InvalidBinding("invalid Ed25519 binding signature".into()))
}

fn personal_user_sync_aad(
    user_id: UserId,
    user_ed25519_pub: &[u8; 32],
    updated_at_ms: u64,
) -> Vec<u8> {
    let mut aad = Vec::with_capacity(PERSONAL_USER_KEY_INFO.len() + 16 + 32 + 8);
    aad.extend_from_slice(PERSONAL_USER_KEY_INFO);
    aad.extend_from_slice(&user_id.0);
    aad.extend_from_slice(user_ed25519_pub);
    aad.extend_from_slice(&updated_at_ms.to_be_bytes());
    aad
}

/// Seals a user's `UserIdentityKeys` into a Personal Circle [`WireMessage::PersonalUserIdentitySync`]
/// using HKDF-SHA256 (`b"unisync-personal-user-key-v1"`) + XChaCha20-Poly1305.
pub fn seal_user_identity_sync(
    user_keys: &UserIdentityKeys,
    display_name: impl Into<String>,
    avatar_seed: u32,
    circle_secret_epoch_key: &[u8; 32],
    updated_at_ms: u64,
) -> Result<WireMessage, TeamCircleError> {
    let display_name = validate_team_name(&display_name.into())?;
    let user_id = user_keys.user_id();
    let user_ed25519_pub = user_keys.public_bytes();

    let wrap_key = Zeroizing::new(hkdf_sha256_32(
        &[],
        circle_secret_epoch_key,
        PERSONAL_USER_KEY_INFO,
    )?);
    let aad = personal_user_sync_aad(user_id, &user_ed25519_pub, updated_at_ms);
    let secret = Zeroizing::new(user_keys.secret_bytes());
    let (nonce, encrypted_user_secret) = xchacha_seal(&wrap_key, &aad, &*secret)?;

    Ok(WireMessage::PersonalUserIdentitySync {
        user_id,
        display_name,
        avatar_seed,
        user_ed25519_pub,
        nonce,
        encrypted_user_secret,
        updated_at_ms,
    })
}

/// Opens and verifies a Personal Circle [`WireMessage::PersonalUserIdentitySync`] envelope.
pub fn open_user_identity_sync(
    msg: &WireMessage,
    circle_secret_epoch_key: &[u8; 32],
) -> Result<(UserIdentityKeys, TeamUserProfile, u64), TeamCircleError> {
    let WireMessage::PersonalUserIdentitySync {
        user_id,
        display_name,
        avatar_seed,
        user_ed25519_pub,
        nonce,
        encrypted_user_secret,
        updated_at_ms,
    } = msg
    else {
        return Err(TeamCircleError::InvalidState(
            "expected WireMessage::PersonalUserIdentitySync".into(),
        ));
    };

    let validated_name = validate_team_name(display_name)?;
    if UserId::from_ed25519_pub(user_ed25519_pub) != *user_id {
        return Err(TeamCircleError::InvalidBinding(
            "PersonalUserIdentitySync user_id mismatch".into(),
        ));
    }

    let wrap_key = Zeroizing::new(hkdf_sha256_32(
        &[],
        circle_secret_epoch_key,
        PERSONAL_USER_KEY_INFO,
    )?);
    let aad = personal_user_sync_aad(*user_id, user_ed25519_pub, *updated_at_ms);
    let plain = Zeroizing::new(xchacha_open(
        &wrap_key,
        nonce,
        &aad,
        encrypted_user_secret,
    )?);
    if plain.len() != 32 {
        return Err(TeamCircleError::InvalidState(
            "decrypted user secret must be exactly 32 bytes".into(),
        ));
    }
    let mut secret_arr = Zeroizing::new([0u8; 32]);
    secret_arr.copy_from_slice(&plain);
    let keys = UserIdentityKeys::from_secret_bytes(*secret_arr);
    if keys.public_bytes() != *user_ed25519_pub || keys.user_id() != *user_id {
        return Err(TeamCircleError::InvalidBinding(
            "decrypted user secret does not match advertised public key".into(),
        ));
    }

    let profile = TeamUserProfile {
        user_id: *user_id,
        display_name: validated_name,
        avatar_seed: *avatar_seed,
        user_ed25519_pub: *user_ed25519_pub,
    };
    Ok((keys, profile, *updated_at_ms))
}

/// Computes the 96-bit blinded mDNS presence tag (`ptag`) for an active Team Circle device:
/// `BLAKE3_keyed(team_secret_epoch_key, b"unisync-team-presence-v1" || team_circle_id || key_rotation_epoch_be || device_id)[0..12]`.
pub fn compute_presence_tag(
    team_secret_epoch_key: &[u8; 32],
    team_circle_id: TeamCircleId,
    key_rotation_epoch: u64,
    device_id: DeviceId,
) -> [u8; 12] {
    let mut hasher = blake3::Hasher::new_keyed(team_secret_epoch_key);
    hasher.update(TEAM_PRESENCE_DOMAIN);
    hasher.update(&team_circle_id.0);
    hasher.update(&key_rotation_epoch.to_be_bytes());
    hasher.update(&device_id.0);
    let digest = hasher.finalize();
    let mut out = [0u8; 12];
    out.copy_from_slice(&digest.as_bytes()[..12]);
    out
}

/// Returned by [`TeamCircleManager::revoke_device`] and [`TeamCircleManager::revoke_user`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RevocationOutcome {
    /// Newly signed revocation epoch (`epoch + 1`).
    pub epoch: TeamEpoch,
    /// Hash-bound key grant for remaining active members containing the newly rotated secret.
    pub key_grant: TeamKeyGrant,
    /// Key-free signed epoch chain prefix up to and including `epoch` for `TeamRevocationNotice`.
    pub notice_prefix: Vec<TeamEpoch>,
}

/// Result of reconciling a remote full Team Circle epoch chain against local state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TeamChainMerge {
    UpToDate,
    RemoteBehind,
    FastForward {
        applied: usize,
    },
    SwitchedFork {
        fork_epoch: u64,
        orphaned: Vec<TeamEpoch>,
    },
    LocalForkWins {
        fork_epoch: u64,
    },
}

impl TeamChainMerge {
    pub fn changed_local(&self) -> bool {
        matches!(
            self,
            Self::FastForward { .. } | Self::SwitchedFork { .. }
        )
    }

    pub fn peer_needs_ours(&self) -> bool {
        matches!(self, Self::RemoteBehind | Self::LocalForkWins { .. })
    }
}

/// State machine managing a single cryptographically signed LAN Team Circle.
#[derive(Debug, Clone)]
pub struct TeamCircleManager {
    snapshot: TeamCircleSnapshot,
}

impl Drop for TeamCircleManager {
    fn drop(&mut self) {
        self.snapshot.team_secret_epoch_key.zeroize();
    }
}

impl TeamCircleManager {
    /// Creates a brand-new Team Circle (epoch 0) founded by `user_keys` + `device_identity`.
    pub fn create(
        user_keys: &UserIdentityKeys,
        user_profile: TeamUserProfile,
        device_identity: &DeviceIdentity,
        device_profile: DeviceProfile,
        policy: TeamCirclePolicy,
        now_ms: u64,
    ) -> Result<Self, TeamCircleError> {
        if user_profile.user_id != user_keys.user_id()
            || user_profile.user_ed25519_pub != user_keys.public_bytes()
        {
            return Err(TeamCircleError::InvalidBinding(
                "founder user_profile does not match user_keys".into(),
            ));
        }
        validate_team_name(&user_profile.display_name)?;
        validate_team_name(&policy.name)?;
        validate_team_monogram(&policy.monogram)?;

        if device_profile.device_id != device_identity.device_id()
            || device_profile.ed25519_pub != device_identity.ed25519_public_bytes()
        {
            return Err(TeamCircleError::InvalidState(
                "founder device_profile does not match device_identity".into(),
            ));
        }
        if !is_valid_wire_device_name(&device_profile.device_name) {
            return Err(TeamCircleError::InvalidState(
                "invalid founder device_name".into(),
            ));
        }

        let binding = user_keys.sign_device_binding(
            device_profile.device_id,
            &device_profile.ed25519_pub,
            now_ms,
        );
        let founder_device = TeamDeviceEntry {
            profile: device_profile,
            binding,
            added_at_ms: now_ms,
        };

        let mut circle_bytes = [0u8; 16];
        let mut team_secret = [0u8; 32];
        OsRng.fill_bytes(&mut circle_bytes);
        OsRng.fill_bytes(&mut team_secret);

        let founder_entry = TeamUserEntry {
            profile: user_profile.clone(),
            role: TeamRole::Host,
            devices: vec![founder_device.clone()],
        };

        let body = TeamEpochBody {
            team_circle_id: TeamCircleId(circle_bytes),
            epoch: 0,
            prev_epoch_hash: [0u8; 32],
            author_device_id: device_identity.device_id(),
            author_user_id: user_keys.user_id(),
            timestamp_ms: now_ms,
            action: TeamAction::Create {
                founder_user: user_profile,
                founder_device,
                policy: policy.clone(),
            },
            policy,
            users: vec![founder_entry],
            revoked_user_ids: Vec::new(),
            revoked_device_ids: Vec::new(),
            dissolved: false,
        };

        let epoch = sign_team_epoch(body, device_identity)?;
        let key_epoch_hash = epoch.epoch_hash()?;
        let snapshot = TeamCircleSnapshot {
            latest_epoch: epoch.clone(),
            epoch_chain: vec![epoch],
            team_secret_epoch_key: team_secret,
            key_epoch_hash,
        };
        Ok(Self { snapshot })
    }

    /// Reconstructs and strictly validates a `TeamCircleManager` from a snapshot.
    pub fn from_snapshot(snapshot: TeamCircleSnapshot) -> Result<Self, TeamCircleError> {
        verify_team_epoch_chain(&snapshot.epoch_chain)?;
        let last = snapshot
            .epoch_chain
            .last()
            .ok_or(TeamCircleError::EmptyChain)?;
        if last != &snapshot.latest_epoch {
            return Err(TeamCircleError::InvalidState(
                "latest_epoch does not match end of epoch_chain".into(),
            ));
        }
        Ok(Self { snapshot })
    }

    pub fn snapshot(&self) -> &TeamCircleSnapshot {
        &self.snapshot
    }

    pub fn team_circle_id(&self) -> TeamCircleId {
        self.snapshot.latest_epoch.body.team_circle_id
    }

    pub fn current_epoch(&self) -> u64 {
        self.snapshot.latest_epoch.body.epoch
    }

    pub fn head_hash(&self) -> Result<[u8; 32], TeamCircleError> {
        Ok(self.snapshot.latest_epoch.epoch_hash()?)
    }

    pub fn policy(&self) -> &TeamCirclePolicy {
        &self.snapshot.latest_epoch.body.policy
    }

    pub fn is_dissolved(&self) -> bool {
        self.snapshot.latest_epoch.body.dissolved
    }

    pub fn team_secret_epoch_key(&self) -> &[u8; 32] {
        &self.snapshot.team_secret_epoch_key
    }

    pub fn active_users(&self) -> &[TeamUserEntry] {
        &self.snapshot.latest_epoch.body.users
    }

    pub fn active_devices(&self) -> Vec<&TeamDeviceEntry> {
        self.snapshot
            .latest_epoch
            .body
            .users
            .iter()
            .flat_map(|u| u.devices.iter())
            .collect()
    }

    pub fn find_user(&self, user_id: &UserId) -> Option<&TeamUserEntry> {
        self.snapshot
            .latest_epoch
            .body
            .users
            .iter()
            .find(|u| &u.profile.user_id == user_id)
    }

    pub fn find_device(&self, device_id: &DeviceId) -> Option<(&TeamUserEntry, &TeamDeviceEntry)> {
        for user in &self.snapshot.latest_epoch.body.users {
            if let Some(dev) = user.devices.iter().find(|d| &d.profile.device_id == device_id) {
                return Some((user, dev));
            }
        }
        None
    }

    pub fn find_device_by_ed25519(
        &self,
        ed25519_pub: &[u8; 32],
    ) -> Option<(&TeamUserEntry, &TeamDeviceEntry)> {
        for user in &self.snapshot.latest_epoch.body.users {
            if let Some(dev) = user
                .devices
                .iter()
                .find(|d| &d.profile.ed25519_pub == ed25519_pub)
            {
                return Some((user, dev));
            }
        }
        None
    }

    pub fn is_active_user(&self, user_id: &UserId) -> bool {
        self.find_user(user_id).is_some()
    }

    pub fn is_active_device(&self, device_id: &DeviceId) -> bool {
        self.find_device(device_id).is_some()
    }

    pub fn is_revoked_user(&self, user_id: &UserId) -> bool {
        self.snapshot
            .latest_epoch
            .body
            .revoked_user_ids
            .contains(user_id)
    }

    pub fn is_revoked_device(&self, device_id: &DeviceId) -> bool {
        self.snapshot
            .latest_epoch
            .body
            .revoked_device_ids
            .contains(device_id)
    }

    pub fn role_of_user(&self, user_id: &UserId) -> Option<TeamRole> {
        self.find_user(user_id).map(|u| u.role)
    }

    pub fn role_of_device(&self, device_id: &DeviceId) -> Option<TeamRole> {
        self.find_device(device_id).map(|(u, _)| u.role)
    }

    /// Returns the latest epoch that rotated `team_secret_epoch_key` (`Create`, `Revoke*`, `RotateKey`).
    pub fn rotation_epoch(&self) -> &TeamEpoch {
        self.snapshot
            .epoch_chain
            .iter()
            .rev()
            .find(|e| is_team_rotation(e))
            .unwrap_or(&self.snapshot.epoch_chain[0])
    }

    /// Epoch number of the latest key rotation (`Create`, `RevokeDevice`, `RevokeUser`, or `RotateKey`).
    pub fn key_rotation_epoch(&self) -> u64 {
        self.rotation_epoch().body.epoch
    }

    /// True if the locally held `team_secret_epoch_key` matches the latest rotation epoch on the chain.
    pub fn is_key_current(&self) -> bool {
        self.rotation_epoch()
            .epoch_hash()
            .map(|h| h == self.snapshot.key_epoch_hash)
            .unwrap_or(false)
    }

    /// Returns a hash-bound [`TeamKeyGrant`] if the local key is current (`None` if stale).
    pub fn current_key_grant(&self) -> Result<Option<TeamKeyGrant>, TeamCircleError> {
        if !self.is_key_current() {
            return Ok(None);
        }
        let rot = self.rotation_epoch();
        Ok(Some(TeamKeyGrant {
            team_circle_id: self.team_circle_id(),
            key_epoch: rot.body.epoch,
            rotation_epoch_hash: rot.epoch_hash()?,
            team_secret_epoch_key: self.snapshot.team_secret_epoch_key,
        }))
    }

    /// Computes the blinded mDNS presence tag (`ptag`) for `device_id` under the current rotation epoch.
    pub fn presence_tag_for(&self, device_id: DeviceId) -> [u8; 12] {
        compute_presence_tag(
            &self.snapshot.team_secret_epoch_key,
            self.team_circle_id(),
            self.key_rotation_epoch(),
            device_id,
        )
    }

    /// Precomputes the `O(N)` lookup table mapping blinded `ptag -> DeviceId` for all active devices.
    pub fn build_ptag_lookup(&self) -> HashMap<[u8; 12], DeviceId> {
        let mut map = HashMap::new();
        if self.is_dissolved() {
            return map;
        }
        let tid = self.team_circle_id();
        let rot_epoch = self.key_rotation_epoch();
        for user in &self.snapshot.latest_epoch.body.users {
            for dev in &user.devices {
                let tag = compute_presence_tag(
                    &self.snapshot.team_secret_epoch_key,
                    tid,
                    rot_epoch,
                    dev.profile.device_id,
                );
                map.insert(tag, dev.profile.device_id);
            }
        }
        map
    }

    /// Resolves a 96-bit blinded mDNS presence tag (`ptag`) to an active member's `DeviceId`.
    pub fn resolve_ptag(&self, ptag: &[u8; 12]) -> Option<DeviceId> {
        if self.is_dissolved() {
            return None;
        }
        let tid = self.team_circle_id();
        let rot_epoch = self.key_rotation_epoch();
        for user in &self.snapshot.latest_epoch.body.users {
            for dev in &user.devices {
                let expected = compute_presence_tag(
                    &self.snapshot.team_secret_epoch_key,
                    tid,
                    rot_epoch,
                    dev.profile.device_id,
                );
                if &expected == ptag {
                    return Some(dev.profile.device_id);
                }
            }
        }
        None
    }

    /// Returns the key-free signed epoch prefix up to the latest revocation of `device_id`.
    pub fn revocation_notice_for_device(&self, device_id: DeviceId) -> Option<Vec<TeamEpoch>> {
        if !self.is_revoked_device(&device_id) || self.is_active_device(&device_id) {
            return None;
        }
        let chain = &self.snapshot.epoch_chain;
        let idx = chain.windows(2).rposition(|pair| {
            let had_dev = pair[0]
                .body
                .users
                .iter()
                .any(|u| u.devices.iter().any(|d| d.profile.device_id == device_id));
            let gone_now = !pair[1]
                .body
                .users
                .iter()
                .any(|u| u.devices.iter().any(|d| d.profile.device_id == device_id));
            had_dev
                && gone_now
                && matches!(
                    pair[1].body.action,
                    TeamAction::RevokeDevice { .. } | TeamAction::RevokeUser { .. }
                )
        })?;
        Some(chain[..=idx + 1].to_vec())
    }

    /// Returns the key-free signed epoch prefix up to the latest revocation of `user_id`.
    pub fn revocation_notice_for_user(&self, user_id: UserId) -> Option<Vec<TeamEpoch>> {
        if !self.is_revoked_user(&user_id) || self.is_active_user(&user_id) {
            return None;
        }
        let chain = &self.snapshot.epoch_chain;
        let idx = chain.windows(2).rposition(|pair| {
            matches!(pair[1].body.action, TeamAction::RevokeUser { target_user_id, .. } if target_user_id == user_id)
                && pair[0].body.users.iter().any(|u| u.profile.user_id == user_id)
        })?;
        Some(chain[..=idx + 1].to_vec())
    }

    /// A person or device that was removed on purpose needs a new decision by
    /// the host. Withdrawing an unfinished join, or recording a departure on
    /// behalf of someone who left, is not a removal in that sense.
    pub fn requires_host_approval(&self, user_id: Option<&UserId>, device_id: &DeviceId) -> bool {
        if !user_id.is_some_and(|id| self.is_revoked_user(id)) && !self.is_revoked_device(device_id) {
            return false;
        }
        let chain = &self.snapshot.epoch_chain;
        for index in (1..chain.len()).rev() {
            let reason = match &chain[index].body.action {
                TeamAction::RevokeDevice { target_device_id, reason }
                    if target_device_id == device_id => reason,
                TeamAction::RevokeUser { target_user_id, reason }
                    if Some(target_user_id) == user_id
                        || chain[index - 1].body.users.iter().any(|u| {
                            u.profile.user_id == *target_user_id
                                && u.devices.iter().any(|d| d.profile.device_id == *device_id)
                        }) => reason,
                _ => continue,
            };
            return reason != JOIN_UNFINISHED_REASON && reason != LEFT_TEAM_REASON;
        }
        true
    }

    // ── Governance & Membership Actions ─────────────────────────────────────────

    /// Admits a verified user/device into the Team Circle (Host or CoHost action).
    pub fn add_device(
        &mut self,
        author_identity: &DeviceIdentity,
        user: TeamUserProfile,
        role: TeamRole,
        device: TeamDeviceEntry,
        now_ms: u64,
    ) -> Result<TeamEpoch, TeamCircleError> {
        self.ensure_not_dissolved()?;
        let (author_user, _) = self.require_active_author(author_identity)?;
        let author_user_id = author_user.profile.user_id;
        let author_role = author_user.role;
        if !matches!(author_role, TeamRole::Host | TeamRole::CoHost) {
            return Err(TeamCircleError::InsufficientPermission(
                "only Host or CoHost may admit other devices".into(),
            ));
        }

        let action = TeamAction::AddDevice { user, role, device };
        self.sign_and_commit(author_identity, author_user_id, action, now_ms)
    }

    /// Allows an active member to self-admit another of their own verified personal devices
    /// when `policy.allow_self_device_addition == true` and `UserDeviceBinding` verifies.
    pub fn admit_self_device(
        &mut self,
        author_identity: &DeviceIdentity,
        new_device: TeamDeviceEntry,
        now_ms: u64,
    ) -> Result<TeamEpoch, TeamCircleError> {
        self.ensure_not_dissolved()?;
        if !self.policy().allow_self_device_addition {
            return Err(TeamCircleError::InsufficientPermission(
                "self-device addition is disabled by TeamCirclePolicy".into(),
            ));
        }
        let (author_user, _) = self.require_active_author(author_identity)?;
        let user_profile = author_user.profile.clone();
        let user_role = author_user.role;
        verify_user_device_binding(&user_profile, &new_device.profile, &new_device.binding)?;
        if user_role == TeamRole::Member && self.is_revoked_device(&new_device.profile.device_id) {
            return Err(TeamCircleError::InsufficientPermission(
                "member cannot self-admit a previously revoked device".into(),
            ));
        }

        let action = TeamAction::AddDevice {
            user: user_profile.clone(),
            role: user_role,
            device: new_device,
        };
        self.sign_and_commit(author_identity, user_profile.user_id, action, now_ms)
    }

    /// Promotes/demotes an active teammate between `CoHost` and `Member` (Host only).
    pub fn set_role(
        &mut self,
        author_identity: &DeviceIdentity,
        target_user_id: UserId,
        new_role: TeamRole,
        now_ms: u64,
    ) -> Result<TeamEpoch, TeamCircleError> {
        self.ensure_not_dissolved()?;
        let (author_user, _) = self.require_active_author(author_identity)?;
        let author_user_id = author_user.profile.user_id;
        let action = TeamAction::SetRole {
            target_user_id,
            new_role,
        };
        self.sign_and_commit(author_identity, author_user_id, action, now_ms)
    }

    /// Transfers `Host` authority to another active user (current Host becomes `CoHost`).
    pub fn transfer_host(
        &mut self,
        author_identity: &DeviceIdentity,
        new_host_user_id: UserId,
        now_ms: u64,
    ) -> Result<TeamEpoch, TeamCircleError> {
        self.ensure_not_dissolved()?;
        let (author_user, _) = self.require_active_author(author_identity)?;
        let author_user_id = author_user.profile.user_id;
        let action = TeamAction::TransferHost { new_host_user_id };
        self.sign_and_commit(author_identity, author_user_id, action, now_ms)
    }

    /// Updates `TeamCirclePolicy` (Host may change any field; CoHost may only update `join_policy`).
    pub fn update_policy(
        &mut self,
        author_identity: &DeviceIdentity,
        policy: TeamCirclePolicy,
        now_ms: u64,
    ) -> Result<TeamEpoch, TeamCircleError> {
        self.ensure_not_dissolved()?;
        let (author_user, _) = self.require_active_author(author_identity)?;
        let author_user_id = author_user.profile.user_id;
        let action = TeamAction::UpdatePolicy { policy };
        self.sign_and_commit(author_identity, author_user_id, action, now_ms)
    }

    /// Updates this device's own signed `TeamDeviceEntry` (endpoints, device name, etc.).
    pub fn update_device_profile(
        &mut self,
        author_identity: &DeviceIdentity,
        device: TeamDeviceEntry,
        now_ms: u64,
    ) -> Result<TeamEpoch, TeamCircleError> {
        self.ensure_not_dissolved()?;
        let (author_user, _) = self.require_active_author(author_identity)?;
        let author_user_id = author_user.profile.user_id;
        let action = TeamAction::UpdateDeviceProfile { device };
        self.sign_and_commit(author_identity, author_user_id, action, now_ms)
    }

    /// Updates the authoring user's own display name / avatar seed.
    pub fn update_user_profile(
        &mut self,
        author_identity: &DeviceIdentity,
        profile: TeamUserProfile,
        now_ms: u64,
    ) -> Result<TeamEpoch, TeamCircleError> {
        self.ensure_not_dissolved()?;
        let (author_user, _) = self.require_active_author(author_identity)?;
        let author_user_id = author_user.profile.user_id;
        let action = TeamAction::UpdateUserProfile { profile };
        self.sign_and_commit(author_identity, author_user_id, action, now_ms)
    }

    /// Revokes a single device, rotates `team_secret_epoch_key`, and returns [`RevocationOutcome`].
    pub fn revoke_device(
        &mut self,
        author_identity: &DeviceIdentity,
        target_device_id: DeviceId,
        reason: impl Into<String>,
        now_ms: u64,
    ) -> Result<RevocationOutcome, TeamCircleError> {
        // The public management action never grants a co-host permission to
        // remove privileged devices. A failed join has a separate exact receipt.
        if self.role_of_device(&author_identity.device_id()) == Some(TeamRole::CoHost)
            && self.role_of_device(&target_device_id) != Some(TeamRole::Member)
        {
            return Err(TeamCircleError::InsufficientPermission(
                "CoHost may only revoke Member devices".into(),
            ));
        }
        self.commit_device_revocation(author_identity, target_device_id, reason.into(), now_ms)
    }

    pub(crate) fn is_current_admission(&self, target: DeviceId, admission: &TeamEpoch) -> bool {
        self.is_active_device(&target)
            && latest_device_admission(&self.snapshot.epoch_chain, target) == Some(admission)
    }

    /// Only the outstanding handshake owns this receipt. A delayed timeout
    /// cannot revoke a replacement admission of the same physical device.
    pub(crate) fn abort_admission(
        &mut self,
        author: &DeviceIdentity,
        target: DeviceId,
        admission: &TeamEpoch,
        now_ms: u64,
    ) -> Result<RevocationOutcome, TeamCircleError> {
        if admission.body.author_device_id != author.device_id()
            || !self.is_current_admission(target, admission)
        {
            return Err(TeamCircleError::InvalidState("admission has changed".into()));
        }
        self.commit_device_revocation(author, target, JOIN_UNFINISHED_REASON.into(), now_ms)
    }

    fn commit_device_revocation(
        &mut self,
        author_identity: &DeviceIdentity,
        target_device_id: DeviceId,
        reason: String,
        now_ms: u64,
    ) -> Result<RevocationOutcome, TeamCircleError> {
        self.ensure_not_dissolved()?;
        let (author_user, _) = self.require_active_author(author_identity)?;
        let author_user_id = author_user.profile.user_id;
        let action = TeamAction::RevokeDevice {
            target_device_id,
            reason,
        };
        let epoch = self.sign_and_commit(author_identity, author_user_id, action, now_ms)?;
        let key_grant = self.rotate_secret_for_latest_epoch()?;
        let notice_prefix = self.snapshot.epoch_chain.clone();
        Ok(RevocationOutcome {
            epoch,
            key_grant,
            notice_prefix,
        })
    }

    /// Revokes an entire user (and all their bound devices), rotates `team_secret_epoch_key`,
    /// and returns [`RevocationOutcome`].
    pub fn revoke_user(
        &mut self,
        author_identity: &DeviceIdentity,
        target_user_id: UserId,
        reason: impl Into<String>,
        now_ms: u64,
    ) -> Result<RevocationOutcome, TeamCircleError> {
        self.ensure_not_dissolved()?;
        let (author_user, _) = self.require_active_author(author_identity)?;
        let author_user_id = author_user.profile.user_id;
        let action = TeamAction::RevokeUser {
            target_user_id,
            reason: reason.into(),
        };
        let epoch = self.sign_and_commit(author_identity, author_user_id, action, now_ms)?;
        let key_grant = self.rotate_secret_for_latest_epoch()?;
        let notice_prefix = self.snapshot.epoch_chain.clone();
        Ok(RevocationOutcome {
            epoch,
            key_grant,
            notice_prefix,
        })
    }

    /// Voluntarily removes the authoring device from the Team Circle.
    pub fn leave_device(
        &mut self,
        author_identity: &DeviceIdentity,
        now_ms: u64,
    ) -> Result<TeamEpoch, TeamCircleError> {
        self.ensure_not_dissolved()?;
        let (author_user, _) = self.require_active_author(author_identity)?;
        let author_user_id = author_user.profile.user_id;
        let action = TeamAction::LeaveDevice {
            leaving_device_id: author_identity.device_id(),
        };
        self.sign_and_commit(author_identity, author_user_id, action, now_ms)
    }

    /// Voluntarily removes the authoring user (all their devices), signed by both device & `user_keys`.
    pub fn leave_user(
        &mut self,
        author_identity: &DeviceIdentity,
        user_keys: &UserIdentityKeys,
        now_ms: u64,
    ) -> Result<TeamEpoch, TeamCircleError> {
        self.ensure_not_dissolved()?;
        let (author_user, _) = self.require_active_author(author_identity)?;
        let author_user_id = author_user.profile.user_id;
        if user_keys.user_id() != author_user_id
            || user_keys.public_bytes() != author_user.profile.user_ed25519_pub
        {
            return Err(TeamCircleError::InvalidBinding(
                "user_keys do not match authoring user".into(),
            ));
        }
        let next_epoch = self.current_epoch() + 1;
        let user_signature = user_keys.sign_leave_user(self.team_circle_id(), next_epoch, now_ms);
        let action = TeamAction::LeaveUser {
            leaving_user_id: author_user_id,
            user_signature,
        };
        self.sign_and_commit(author_identity, author_user_id, action, now_ms)
    }

    /// Rotates `team_secret_epoch_key` (e.g. immediately after a voluntary Leave or manual rekey).
    pub fn rotate_key(
        &mut self,
        author_identity: &DeviceIdentity,
        reason: impl Into<String>,
        now_ms: u64,
    ) -> Result<(TeamEpoch, TeamKeyGrant), TeamCircleError> {
        self.ensure_not_dissolved()?;
        let (author_user, _) = self.require_active_author(author_identity)?;
        let author_user_id = author_user.profile.user_id;
        let action = TeamAction::RotateKey {
            reason: reason.into(),
        };
        let epoch = self.sign_and_commit(author_identity, author_user_id, action, now_ms)?;
        let grant = self.rotate_secret_for_latest_epoch()?;
        Ok((epoch, grant))
    }

    /// Permanently dissolves the Team Circle (Host only; terminal epoch).
    pub fn dissolve(
        &mut self,
        author_identity: &DeviceIdentity,
        reason: impl Into<String>,
        now_ms: u64,
    ) -> Result<TeamEpoch, TeamCircleError> {
        self.ensure_not_dissolved()?;
        let (author_user, _) = self.require_active_author(author_identity)?;
        let author_user_id = author_user.profile.user_id;
        let action = TeamAction::Dissolve {
            reason: reason.into(),
        };
        self.sign_and_commit(author_identity, author_user_id, action, now_ms)
    }

    // ── Remote Sync, Fork Choice & Key Grants ───────────────────────────────────

    /// Verifies and appends a single next epoch (`current_epoch + 1`).
    pub fn apply_remote_epoch(&mut self, epoch: TeamEpoch) -> Result<(), TeamCircleError> {
        verify_team_successor(&self.snapshot.epoch_chain, &epoch)?;
        ensure_history_fits(&self.snapshot.epoch_chain, std::slice::from_ref(&epoch))?;
        self.snapshot.epoch_chain.push(epoch.clone());
        self.snapshot.latest_epoch = epoch;
        Ok(())
    }

    /// Reconciles a full remote chain (from epoch 0) against our local chain.
    ///
    /// A branch never displaces another branch that removes its author. If both
    /// remove each other's author, the more senior author decides. Every other
    /// fork uses the order that earlier releases also use:
    /// `Dissolve (0) > RevokeUser/RevokeDevice (1) > Other (2)`, then
    /// `Role (Host=0 < CoHost=1 < Member=2)`, then author seniority (earliest admission epoch on
    /// the shared prefix), then lexicographically smaller `epoch_hash()`.
    ///
    /// After [`TeamChainMerge::SwitchedFork`] the caller must pass the displaced
    /// changes to [`Self::reissue_orphaned`] so that no membership change is lost.
    pub fn reconcile_chain(
        &mut self,
        remote_chain: Vec<TeamEpoch>,
    ) -> Result<TeamChainMerge, TeamCircleError> {
        verify_team_epoch_chain(&remote_chain)?;
        let local = &self.snapshot.epoch_chain;
        if remote_chain[0].body.team_circle_id != local[0].body.team_circle_id {
            return Err(TeamCircleError::TeamCircleIdMismatch);
        }
        if remote_chain[0] != local[0] {
            return Err(TeamCircleError::InvalidState(
                "competing genesis for the same team_circle_id".into(),
            ));
        }

        let min_len = local.len().min(remote_chain.len());
        let divergence = (0..min_len)
            .find(|&i| local[i] != remote_chain[i])
            .unwrap_or(min_len);

        if divergence == remote_chain.len() {
            return Ok(if remote_chain.len() == local.len() {
                TeamChainMerge::UpToDate
            } else {
                TeamChainMerge::RemoteBehind
            });
        }

        ensure_history_fits(&remote_chain[..divergence], &remote_chain[divergence..])?;
        if divergence == local.len() {
            let applied = remote_chain.len() - local.len();
            let last = remote_chain.last().cloned().ok_or(TeamCircleError::EmptyChain)?;
            self.snapshot.epoch_chain = remote_chain;
            self.snapshot.latest_epoch = last;
            return Ok(TeamChainMerge::FastForward { applied });
        }

        let shared_prefix = &local[..divergence];
        if remote_branch_wins(shared_prefix, &local[divergence..], &remote_chain[divergence..])? {
            let orphaned = local[divergence..].to_vec();
            let last = remote_chain.last().cloned().ok_or(TeamCircleError::EmptyChain)?;
            self.snapshot.epoch_chain = remote_chain;
            self.snapshot.latest_epoch = last;
            Ok(TeamChainMerge::SwitchedFork {
                fork_epoch: divergence as u64,
                orphaned,
            })
        } else {
            Ok(TeamChainMerge::LocalForkWins {
                fork_epoch: divergence as u64,
            })
        }
    }

    /// Signs changes from a displaced branch again on top of the adopted one.
    ///
    /// Only changes whose author is still a member are carried over, and never
    /// against a decision the adopted branch made about the same subject. A
    /// Host or CoHost carries over membership and policy changes. Any device
    /// carries over its own profile. The result is an ordinary extension of the
    /// adopted chain, so earlier releases accept it too.
    ///
    /// `own_history` is false for a branch that this device never followed. A
    /// peer may offer such a branch repeatedly, so only arrivals and departures
    /// the adopted branch says nothing about are taken from it.
    pub(crate) fn reissue_orphaned(
        &mut self,
        me: &DeviceIdentity,
        fork_epoch: u64,
        orphaned: &[TeamEpoch],
        own_history: bool,
        now_ms: u64,
    ) -> ReissuedChanges {
        let adopted_len = self.snapshot.epoch_chain.len();
        let adopted: Vec<TeamAction> = self.snapshot.epoch_chain[fork_epoch as usize..]
            .iter()
            .map(|e| e.body.action.clone())
            .collect();
        let mut key_grant = None;
        for old in orphaned {
            let Some(role) = self.role_of_device(&me.device_id()) else { break };
            if self.is_dissolved() {
                break;
            }
            let author = old.body.author_device_id;
            let own = author == me.device_id();
            let manages = matches!(role, TeamRole::Host | TeamRole::CoHost);
            if !self.is_active_device(&author) || !(own || manages) {
                continue;
            }
            if !own_history && !matches!(old.body.action, TeamAction::AddDevice { .. }
                | TeamAction::LeaveDevice { .. } | TeamAction::LeaveUser { .. })
            {
                continue;
            }
            let readmitted = |device: Option<DeviceId>, user: Option<UserId>| {
                adopted.iter().any(|a| matches!(a, TeamAction::AddDevice { user: u, device: d, .. }
                    if device == Some(d.profile.device_id) || user == Some(u.user_id)))
            };
            let result = match &old.body.action {
                TeamAction::AddDevice { user, role: old_role, device } => {
                    let id = device.profile.device_id;
                    let removed = adopted.iter().any(|a| match a {
                        TeamAction::RevokeDevice { target_device_id, .. } => *target_device_id == id,
                        TeamAction::RevokeUser { target_user_id, .. } => *target_user_id == user.user_id,
                        TeamAction::LeaveDevice { leaving_device_id } => *leaving_device_id == id,
                        TeamAction::LeaveUser { leaving_user_id, .. } => *leaving_user_id == user.user_id,
                        _ => false,
                    });
                    let self_added = self.role_of_device(&author) == Some(TeamRole::Member);
                    if removed || self.is_active_device(&id)
                        || (self_added && !self.policy().allow_self_device_addition)
                    {
                        continue;
                    }
                    if manages {
                        let assigned = self.role_of_user(&user.user_id).unwrap_or(
                            if role == TeamRole::Host && *old_role == TeamRole::CoHost {
                                TeamRole::CoHost
                            } else {
                                TeamRole::Member
                            },
                        );
                        self.add_device(me, user.clone(), assigned, device.clone(), now_ms)
                    } else {
                        self.admit_self_device(me, device.clone(), now_ms)
                    }
                }
                TeamAction::RevokeDevice { target_device_id, reason } => {
                    if !self.is_active_device(target_device_id) {
                        continue;
                    }
                    self.revoke_device(me, *target_device_id, reason.clone(), now_ms)
                        .map(|out| { key_grant = Some(out.key_grant); out.epoch })
                }
                TeamAction::RevokeUser { target_user_id, reason } => {
                    if !self.is_active_user(target_user_id) {
                        continue;
                    }
                    self.revoke_user(me, *target_user_id, reason.clone(), now_ms)
                        .map(|out| { key_grant = Some(out.key_grant); out.epoch })
                }
                // Nobody else can repeat a departure signature. Take the
                // departed device off the roster in the host's name instead.
                TeamAction::LeaveDevice { leaving_device_id }
                    if !own && !readmitted(Some(*leaving_device_id), None) => self
                    .revoke_device(me, *leaving_device_id, LEFT_TEAM_REASON, now_ms)
                    .map(|out| { key_grant = Some(out.key_grant); out.epoch }),
                TeamAction::LeaveUser { leaving_user_id, .. }
                    if !own && !readmitted(None, Some(*leaving_user_id)) => self
                    .revoke_user(me, *leaving_user_id, LEFT_TEAM_REASON, now_ms)
                    .map(|out| { key_grant = Some(out.key_grant); out.epoch }),
                TeamAction::SetRole { target_user_id, new_role } => {
                    let decided = adopted.iter().any(|a| matches!(a,
                        TeamAction::SetRole { target_user_id: t, .. } if t == target_user_id));
                    if decided || role != TeamRole::Host
                        || self.role_of_user(target_user_id).is_none_or(|r| r == *new_role)
                    {
                        continue;
                    }
                    self.set_role(me, *target_user_id, *new_role, now_ms)
                }
                TeamAction::TransferHost { new_host_user_id } if own && role == TeamRole::Host => {
                    if adopted.iter().any(|a| matches!(a, TeamAction::TransferHost { .. })) {
                        continue;
                    }
                    self.transfer_host(me, *new_host_user_id, now_ms)
                }
                TeamAction::UpdatePolicy { policy } => {
                    if adopted.iter().any(|a| matches!(a, TeamAction::UpdatePolicy { .. })) {
                        continue;
                    }
                    let mut wanted = policy.clone();
                    if role != TeamRole::Host {
                        wanted = self.policy().clone();
                        wanted.join_policy = policy.join_policy;
                    }
                    if &wanted == self.policy() {
                        continue;
                    }
                    self.update_policy(me, wanted, now_ms)
                }
                TeamAction::UpdateDeviceProfile { device } if own => {
                    self.update_device_profile(me, device.clone(), now_ms)
                }
                TeamAction::UpdateUserProfile { profile } if own => {
                    self.update_user_profile(me, profile.clone(), now_ms)
                }
                TeamAction::RotateKey { reason } if own => self
                    .rotate_key(me, reason.clone(), now_ms)
                    .map(|(epoch, grant)| { key_grant = Some(grant); epoch }),
                _ => continue,
            };
            if let Err(err) = result {
                tracing::warn!(epoch = old.body.epoch, "Could not carry over a Team change: {err}");
            }
        }
        ReissuedChanges {
            epochs: self.snapshot.epoch_chain[adopted_len..].to_vec(),
            key_grant,
        }
    }

    /// Returns `(full_chain, epochs)` needed to catch up a peer at `(head_epoch, head_hash)`.
    pub fn sync_payload_for(&self, head_epoch: u64, head_hash: &[u8; 32]) -> (bool, Vec<TeamEpoch>) {
        let chain = &self.snapshot.epoch_chain;
        if let Some(ep) = chain.get(head_epoch as usize) {
            if ep.epoch_hash().ok().as_ref() == Some(head_hash) {
                return (false, chain[head_epoch as usize + 1..].to_vec());
            }
        }
        (true, chain.clone())
    }

    /// Installs a hash-bound [`TeamKeyGrant`] after verifying that its `team_circle_id`,
    /// `key_epoch`, and `rotation_epoch_hash` match our chain's latest rotation epoch.
    ///
    /// The secret for one rotation never changes. A second, different value for
    /// a rotation whose key is already installed is refused.
    pub fn apply_key_grant(&mut self, grant: TeamKeyGrant) -> Result<(), TeamCircleError> {
        if grant.team_circle_id != self.team_circle_id() {
            return Err(TeamCircleError::TeamCircleIdMismatch);
        }
        let rot = self.rotation_epoch();
        let expected_hash = rot.epoch_hash()?;
        if grant.key_epoch != rot.body.epoch || grant.rotation_epoch_hash != expected_hash {
            return Err(TeamCircleError::InvalidState(
                "key grant does not match latest rotation epoch hash".into(),
            ));
        }
        if self.is_key_current() {
            return if self.snapshot.team_secret_epoch_key == grant.team_secret_epoch_key {
                Ok(())
            } else {
                Err(TeamCircleError::InvalidState(
                    "a different team key is already installed for this rotation".into(),
                ))
            };
        }
        self.snapshot.team_secret_epoch_key.zeroize();
        self.snapshot.team_secret_epoch_key = grant.team_secret_epoch_key;
        self.snapshot.key_epoch_hash = grant.rotation_epoch_hash;
        Ok(())
    }

    /// Whether this device should replace the key because somebody left since
    /// the last rotation. Only the longest-serving Host device answers yes, so
    /// that several host devices do not compete.
    pub(crate) fn key_rotation_due(&self, me: &DeviceId) -> bool {
        let chain = &self.snapshot.epoch_chain;
        let departed = chain.iter().rev().take_while(|e| !is_team_rotation(e)).any(|e| {
            matches!(e.body.action, TeamAction::LeaveDevice { .. } | TeamAction::LeaveUser { .. })
        });
        departed
            && !self.is_dissolved()
            && self.active_users().iter()
                .filter(|u| u.role == TeamRole::Host)
                .flat_map(|u| &u.devices)
                .map(|d| d.profile.device_id)
                .min_by_key(|id| (author_seniority(chain, id), *id))
                == Some(*me)
    }

    // ── Internal helpers ────────────────────────────────────────────────────────

    fn ensure_not_dissolved(&self) -> Result<(), TeamCircleError> {
        if self.is_dissolved() {
            Err(TeamCircleError::Dissolved)
        } else {
            Ok(())
        }
    }

    fn require_active_author(
        &self,
        author_identity: &DeviceIdentity,
    ) -> Result<(&TeamUserEntry, &TeamDeviceEntry), TeamCircleError> {
        self.find_device(&author_identity.device_id())
            .filter(|(_, d)| d.profile.ed25519_pub == author_identity.ed25519_public_bytes())
            .ok_or_else(|| TeamCircleError::UnauthorizedAuthor(author_identity.device_id()))
    }

    fn sign_and_commit(
        &mut self,
        author_identity: &DeviceIdentity,
        author_user_id: UserId,
        action: TeamAction,
        now_ms: u64,
    ) -> Result<TeamEpoch, TeamCircleError> {
        let prev = &self.snapshot.latest_epoch;
        let next_epoch_num = prev.body.epoch + 1;
        let prev_epoch_hash = prev.epoch_hash()?;
        let next_state = compute_next_team_state(
            &self.snapshot.epoch_chain,
            author_identity.device_id(),
            author_user_id,
            next_epoch_num,
            now_ms,
            &action,
        )?;

        let body = TeamEpochBody {
            team_circle_id: prev.body.team_circle_id,
            epoch: next_epoch_num,
            prev_epoch_hash,
            author_device_id: author_identity.device_id(),
            author_user_id,
            timestamp_ms: now_ms,
            action,
            policy: next_state.policy,
            users: next_state.users,
            revoked_user_ids: next_state.revoked_user_ids,
            revoked_device_ids: next_state.revoked_device_ids,
            dissolved: next_state.dissolved,
        };
        let signed = sign_team_epoch(body, author_identity)?;
        // Self-check against wire verifier to guarantee local commits always pass remote validation.
        verify_team_successor(&self.snapshot.epoch_chain, &signed)?;
        ensure_history_fits(&self.snapshot.epoch_chain, std::slice::from_ref(&signed))?;
        self.snapshot.epoch_chain.push(signed.clone());
        self.snapshot.latest_epoch = signed.clone();
        Ok(signed)
    }

    fn rotate_secret_for_latest_epoch(&mut self) -> Result<TeamKeyGrant, TeamCircleError> {
        let latest = &self.snapshot.latest_epoch;
        let rot_hash = latest.epoch_hash()?;
        let mut fresh_secret = [0u8; 32];
        OsRng.fill_bytes(&mut fresh_secret);
        self.snapshot.team_secret_epoch_key.zeroize();
        self.snapshot.team_secret_epoch_key = fresh_secret;
        self.snapshot.key_epoch_hash = rot_hash;
        Ok(TeamKeyGrant {
            team_circle_id: latest.body.team_circle_id,
            key_epoch: latest.body.epoch,
            rotation_epoch_hash: rot_hash,
            team_secret_epoch_key: fresh_secret,
        })
    }
}

/// Manages multiple concurrent LAN Team Circles (strictly isolated from Personal Circle).
#[derive(Debug, Default, Clone)]
pub struct TeamCircleRegistry {
    circles: HashMap<TeamCircleId, TeamCircleManager>,
}

impl TeamCircleRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert(&mut self, manager: TeamCircleManager) -> Option<TeamCircleManager> {
        self.circles.insert(manager.team_circle_id(), manager)
    }

    pub fn remove(&mut self, team_circle_id: &TeamCircleId) -> Option<TeamCircleManager> {
        self.circles.remove(team_circle_id)
    }

    pub fn get(&self, team_circle_id: &TeamCircleId) -> Option<&TeamCircleManager> {
        self.circles.get(team_circle_id)
    }

    pub fn get_mut(&mut self, team_circle_id: &TeamCircleId) -> Option<&mut TeamCircleManager> {
        self.circles.get_mut(team_circle_id)
    }

    pub fn len(&self) -> usize {
        self.circles.len()
    }

    pub fn is_empty(&self) -> bool {
        self.circles.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = (&TeamCircleId, &TeamCircleManager)> {
        self.circles.iter()
    }

    pub fn circle_ids(&self) -> Vec<TeamCircleId> {
        let mut ids: Vec<TeamCircleId> = self.circles.keys().copied().collect();
        ids.sort();
        ids
    }

    /// Verifies that `peer_ed25519_pub` is an active member of a specific non-dissolved Team Circle.
    pub fn verify_peer_for_circle(
        &self,
        team_circle_id: TeamCircleId,
        peer_ed25519_pub: &[u8; 32],
    ) -> Option<DeviceId> {
        let mgr = self.circles.get(&team_circle_id)?;
        if mgr.is_dissolved() {
            return None;
        }
        mgr.find_device_by_ed25519(peer_ed25519_pub)
            .map(|(_, dev)| dev.profile.device_id)
    }

    /// Verifies whether `peer_ed25519_pub` is an active member of ANY non-dissolved Team Circle.
    pub fn verify_any_circle_peer(
        &self,
        peer_ed25519_pub: &[u8; 32],
    ) -> Option<(TeamCircleId, DeviceId)> {
        for tid in self.circle_ids() {
            if let Some(dev_id) = self.verify_peer_for_circle(tid, peer_ed25519_pub) {
                return Some((tid, dev_id));
            }
        }
        None
    }

    /// Returns all non-dissolved `TeamCircleId`s in which `peer_ed25519_pub` is an active device.
    pub fn circles_for_peer(&self, peer_ed25519_pub: &[u8; 32]) -> Vec<TeamCircleId> {
        let mut matching: Vec<TeamCircleId> = self
            .circles
            .iter()
            .filter_map(|(&tid, mgr)| {
                if !mgr.is_dissolved() && mgr.find_device_by_ed25519(peer_ed25519_pub).is_some() {
                    Some(tid)
                } else {
                    None
                }
            })
            .collect();
        matching.sort();
        matching
    }

    /// Resolves a blinded mDNS `ptag` across all active Team Circles in deterministic order.
    pub fn resolve_ptag_across_circles(&self, ptag: &[u8; 12]) -> Option<(TeamCircleId, DeviceId)> {
        for tid in self.circle_ids() {
            if let Some(mgr) = self.circles.get(&tid) {
                if let Some(dev_id) = mgr.resolve_ptag(ptag) {
                    return Some((tid, dev_id));
                }
            }
        }
        None
    }
}

// ── Chain Verification & Fork Choice Helpers ────────────────────────────────────

fn is_team_rotation(epoch: &TeamEpoch) -> bool {
    matches!(
        epoch.body.action,
        TeamAction::Create { .. }
            | TeamAction::RevokeDevice { .. }
            | TeamAction::RevokeUser { .. }
            | TeamAction::RotateKey { .. }
    )
}

fn author_seniority(prefix: &[TeamEpoch], author_device_id: &DeviceId) -> u64 {
    prefix
        .iter()
        .find(|e| match &e.body.action {
            TeamAction::Create { founder_device, .. } => {
                &founder_device.profile.device_id == author_device_id
            }
            TeamAction::AddDevice { device, .. } => &device.profile.device_id == author_device_id,
            _ => false,
        })
        .map(|e| e.body.epoch)
        .unwrap_or(u64::MAX)
}

fn author_role_rank(prefix: &[TeamEpoch], epoch: &TeamEpoch) -> u8 {
    prefix
        .last()
        .and_then(|prev| {
            prev.body
                .users
                .iter()
                .find(|u| u.profile.user_id == epoch.body.author_user_id)
        })
        .map(|u| u.role.as_u8())
        .unwrap_or(u8::MAX)
}

/// Deterministic total order over competing epochs at the same height (lower tuple wins):
/// `(action_class, role_rank, author_seniority, epoch_hash)`.
fn team_fork_rank(
    prefix: &[TeamEpoch],
    epoch: &TeamEpoch,
) -> Result<(u8, u8, u64, [u8; 32]), TeamCircleError> {
    let action_class = match epoch.body.action {
        TeamAction::Dissolve { .. } => 0u8,
        TeamAction::RevokeUser { .. } | TeamAction::RevokeDevice { .. } => 1u8,
        _ => 2u8,
    };
    let role_rank = author_role_rank(prefix, epoch);
    let seniority = author_seniority(prefix, &epoch.body.author_device_id);
    Ok((action_class, role_rank, seniority, epoch.epoch_hash()?))
}

/// Whether the remote branch replaces the local one after `prefix`.
fn remote_branch_wins(
    prefix: &[TeamEpoch],
    local: &[TeamEpoch],
    remote: &[TeamEpoch],
) -> Result<bool, TeamCircleError> {
    let local_removal = removal_of_other_author(prefix, local, remote);
    let remote_removal = removal_of_other_author(prefix, remote, local);
    match (local_removal, remote_removal) {
        (Some(_), None) => return Ok(false),
        (None, Some(_)) => return Ok(true),
        (Some(ours), Some(theirs)) if ours != theirs => return Ok(theirs < ours),
        _ => {}
    }
    Ok(team_fork_rank(prefix, &remote[0])? < team_fork_rank(prefix, &local[0])?)
}

/// The `(role, seniority)` on the shared prefix of the most senior author in
/// `branch` who ended the membership of somebody that signed part of `other`.
/// Dissolving a team ends every membership.
fn removal_of_other_author(
    prefix: &[TeamEpoch],
    branch: &[TeamEpoch],
    other: &[TeamEpoch],
) -> Option<(u8, u64)> {
    let head = branch.last()?;
    branch
        .iter()
        .filter(|epoch| match &epoch.body.action {
            TeamAction::Dissolve { .. } => true,
            TeamAction::RevokeDevice { target_device_id, .. } => {
                !head.body.users.iter().any(|u| {
                    u.devices.iter().any(|d| d.profile.device_id == *target_device_id)
                }) && other.iter().any(|e| e.body.author_device_id == *target_device_id)
            }
            TeamAction::RevokeUser { target_user_id, .. } => {
                !head.body.users.iter().any(|u| u.profile.user_id == *target_user_id)
                    && other.iter().any(|e| e.body.author_user_id == *target_user_id)
            }
            _ => false,
        })
        .map(|epoch| {
            (
                author_role_rank(prefix, epoch),
                author_seniority(prefix, &epoch.body.author_device_id),
            )
        })
        .min()
}

/// Keeps the history small enough to be sent in one sync frame. Routine member
/// changes stop first, so that managing the team still works after that.
/// A history that is already larger stays readable.
fn ensure_history_fits(prefix: &[TeamEpoch], added: &[TeamEpoch]) -> Result<(), TeamCircleError> {
    let mut total = 0u64;
    for epoch in prefix {
        total = total.saturating_add(encoded_len(epoch)?);
    }
    for epoch in added {
        total = total.saturating_add(encoded_len(epoch)?);
        let removes = matches!(epoch.body.action,
            TeamAction::RevokeDevice { .. } | TeamAction::RevokeUser { .. }
                | TeamAction::LeaveDevice { .. } | TeamAction::LeaveUser { .. }
                | TeamAction::Dissolve { .. });
        let limit = if removes { MAX_TEAM_HISTORY_BYTES } else { ROUTINE_TEAM_HISTORY_BYTES };
        if total > limit {
            return Err(TeamCircleError::HistoryFull);
        }
    }
    Ok(())
}

fn encoded_len(epoch: &TeamEpoch) -> Result<u64, TeamCircleError> {
    struct Count(u64);
    impl std::io::Write for Count {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0 += bytes.len() as u64;
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut count = Count(0);
    ciborium::into_writer(epoch, &mut count)
        .map_err(|e| TeamCircleError::InvalidState(e.to_string()))?;
    Ok(count.0)
}

fn sign_team_epoch(
    body: TeamEpochBody,
    author: &DeviceIdentity,
) -> Result<TeamEpoch, TeamCircleError> {
    let mut epoch = TeamEpoch {
        body,
        signature: Vec::new(),
    };
    let msg = epoch.signing_bytes()?;
    epoch.signature = author.sign(&msg).to_vec();
    Ok(epoch)
}

struct ComputedTeamState {
    policy: TeamCirclePolicy,
    users: Vec<TeamUserEntry>,
    revoked_user_ids: Vec<UserId>,
    revoked_device_ids: Vec<DeviceId>,
    dissolved: bool,
}

fn canonicalize_users(users: &mut [TeamUserEntry]) {
    for user in users.iter_mut() {
        user.devices.sort_by_key(|d| d.profile.device_id);
    }
    users.sort_by_key(|u| u.profile.user_id);
}

// Look through unrelated changes, but never cross a later admission. Replacing
// a previously active device entry is not proof of a new device joining.
fn latest_device_admission(chain: &[TeamEpoch], target: DeviceId) -> Option<&TeamEpoch> {
    let index = chain.iter().rposition(|epoch| matches!(&epoch.body.action,
        TeamAction::AddDevice { device, .. } if device.profile.device_id == target
    ))?;
    if index > 0 && chain[index - 1].body.users.iter().any(|user|
        user.devices.iter().any(|device| device.profile.device_id == target))
    {
        return None;
    }
    Some(&chain[index])
}

fn compute_next_team_state(
    chain: &[TeamEpoch],
    author_device_id: DeviceId,
    author_user_id: UserId,
    next_epoch: u64,
    timestamp_ms: u64,
    action: &TeamAction,
) -> Result<ComputedTeamState, TeamCircleError> {
    let prev = chain.last().ok_or(TeamCircleError::EmptyChain)?;
    if prev.body.dissolved {
        return Err(TeamCircleError::Dissolved);
    }

    let (author_user, author_device) = prev
        .body
        .users
        .iter()
        .find_map(|u| {
            u.devices
                .iter()
                .find(|d| d.profile.device_id == author_device_id)
                .map(|d| (u, d))
        })
        .ok_or(TeamCircleError::UnauthorizedAuthor(author_device_id))?;

    if author_user.profile.user_id != author_user_id {
        return Err(TeamCircleError::InvalidState(
            "author_user_id does not match author_device_id owner".into(),
        ));
    }

    let mut policy = prev.body.policy.clone();
    let mut users = prev.body.users.clone();
    let mut revoked_user_ids = prev.body.revoked_user_ids.clone();
    let mut revoked_device_ids = prev.body.revoked_device_ids.clone();
    let mut dissolved = prev.body.dissolved;

    match action {
        TeamAction::Create { .. } => {
            return Err(TeamCircleError::InvalidState(
                "Create action is only permitted at epoch 0".into(),
            ));
        }
        TeamAction::AddDevice { user, role, device } => {
            if !is_valid_wire_team_name(&user.display_name) {
                return Err(TeamCircleError::InvalidState(
                    "invalid user display_name".into(),
                ));
            }
            if !is_valid_wire_device_name(&device.profile.device_name) {
                return Err(TeamCircleError::InvalidState(
                    "invalid device_name".into(),
                ));
            }
            verify_user_device_binding(user, &device.profile, &device.binding)?;

            // Check that device_id is not already owned by a different active user.
            if let Some(other_owner) = users.iter().find(|u| {
                u.profile.user_id != user.user_id
                    && u.devices
                        .iter()
                        .any(|d| d.profile.device_id == device.profile.device_id)
            }) {
                return Err(TeamCircleError::InvalidBinding(format!(
                    "device {} is already bound to user {}",
                    device.profile.device_id, other_owner.profile.user_id
                )));
            }

            let existing_user = users.iter().find(|u| u.profile.user_id == user.user_id);

            match author_user.role {
                TeamRole::Host => {
                    if let Some(existing) = existing_user {
                        if existing.profile.user_ed25519_pub != user.user_ed25519_pub {
                            return Err(TeamCircleError::InvalidBinding(
                                "cannot change user_ed25519_pub for existing user_id".into(),
                            ));
                        }
                        if *role != existing.role {
                            return Err(TeamCircleError::InvalidState(
                                "AddDevice cannot change existing user role; use SetRole".into(),
                            ));
                        }
                    } else if *role == TeamRole::Host {
                        return Err(TeamCircleError::InvalidState(
                            "cannot admit a second Host; use TransferHost".into(),
                        ));
                    }
                }
                TeamRole::CoHost => {
                    if let Some(existing) = existing_user {
                        if existing.profile.user_ed25519_pub != user.user_ed25519_pub {
                            return Err(TeamCircleError::InvalidBinding(
                                "cannot change user_ed25519_pub for existing user_id".into(),
                            ));
                        }
                        if *role != existing.role {
                            return Err(TeamCircleError::InsufficientPermission(
                                "CoHost cannot alter existing user role".into(),
                            ));
                        }
                    } else if *role != TeamRole::Member {
                        return Err(TeamCircleError::InsufficientPermission(
                            "CoHost may only admit new users as Member".into(),
                        ));
                    }
                }
                TeamRole::Member => {
                    if !prev.body.policy.allow_self_device_addition {
                        return Err(TeamCircleError::InsufficientPermission(
                            "self-device addition is disabled by policy".into(),
                        ));
                    }
                    if user.user_id != author_user_id
                        || user.user_ed25519_pub != author_user.profile.user_ed25519_pub
                        || *role != author_user.role
                    {
                        return Err(TeamCircleError::InsufficientPermission(
                            "Member may only self-admit devices under their own UserId".into(),
                        ));
                    }
                    if prev
                        .body
                        .revoked_device_ids
                        .contains(&device.profile.device_id)
                    {
                        return Err(TeamCircleError::InsufficientPermission(
                            "Member cannot self-admit a previously revoked device".into(),
                        ));
                    }
                }
            }

            if let Some(entry) = users.iter_mut().find(|u| u.profile.user_id == user.user_id) {
                entry.profile = user.clone();
                entry
                    .devices
                    .retain(|d| d.profile.device_id != device.profile.device_id);
                entry.devices.push(device.clone());
            } else {
                users.push(TeamUserEntry {
                    profile: user.clone(),
                    role: *role,
                    devices: vec![device.clone()],
                });
            }

            revoked_user_ids.retain(|id| *id != user.user_id);
            revoked_device_ids.retain(|id| *id != device.profile.device_id);
        }
        TeamAction::SetRole {
            target_user_id,
            new_role,
        } => {
            if author_user.role != TeamRole::Host {
                return Err(TeamCircleError::InsufficientPermission(
                    "only Host may change roles".into(),
                ));
            }
            if *target_user_id == author_user_id {
                return Err(TeamCircleError::InvalidState(
                    "Host cannot change own role via SetRole; use TransferHost".into(),
                ));
            }
            if *new_role == TeamRole::Host {
                return Err(TeamCircleError::InvalidState(
                    "use TransferHost to assign Host role".into(),
                ));
            }
            let target = users
                .iter_mut()
                .find(|u| u.profile.user_id == *target_user_id)
                .ok_or_else(|| {
                    TeamCircleError::InvalidState("target user is not active".into())
                })?;
            target.role = *new_role;
        }
        TeamAction::TransferHost { new_host_user_id } => {
            if author_user.role != TeamRole::Host {
                return Err(TeamCircleError::InsufficientPermission(
                    "only Host may transfer Host role".into(),
                ));
            }
            if *new_host_user_id == author_user_id {
                return Err(TeamCircleError::InvalidState(
                    "new_host_user_id must be a different active user".into(),
                ));
            }
            if !users.iter().any(|u| u.profile.user_id == *new_host_user_id) {
                return Err(TeamCircleError::InvalidState(
                    "new_host_user_id is not an active user".into(),
                ));
            }
            for u in &mut users {
                if u.profile.user_id == author_user_id {
                    u.role = TeamRole::CoHost;
                } else if u.profile.user_id == *new_host_user_id {
                    u.role = TeamRole::Host;
                }
            }
        }
        TeamAction::UpdatePolicy { policy: new_policy } => {
            if !is_valid_wire_team_name(&new_policy.name) {
                return Err(TeamCircleError::InvalidState("invalid team name".into()));
            }
            validate_team_monogram(&new_policy.monogram)?;
            match author_user.role {
                TeamRole::Host => {}
                TeamRole::CoHost => {
                    let mut check = prev.body.policy.clone();
                    check.join_policy = new_policy.join_policy;
                    if &check != new_policy {
                        return Err(TeamCircleError::InsufficientPermission(
                            "CoHost may only update join_policy".into(),
                        ));
                    }
                }
                TeamRole::Member => {
                    return Err(TeamCircleError::InsufficientPermission(
                        "Member cannot update TeamCirclePolicy".into(),
                    ));
                }
            }
            policy = new_policy.clone();
        }
        TeamAction::UpdateDeviceProfile { device } => {
            if device.profile.device_id != author_device.profile.device_id
                || device.profile.ed25519_pub != author_device.profile.ed25519_pub
                || device.profile.x25519_pub != author_device.profile.x25519_pub
            {
                return Err(TeamCircleError::InvalidState(
                    "UpdateDeviceProfile must match authoring device identity".into(),
                ));
            }
            if !is_valid_wire_device_name(&device.profile.device_name) {
                return Err(TeamCircleError::InvalidState(
                    "invalid device_name in UpdateDeviceProfile".into(),
                ));
            }
            verify_user_device_binding(&author_user.profile, &device.profile, &device.binding)?;
            let entry = users
                .iter_mut()
                .find(|u| u.profile.user_id == author_user_id)
                .ok_or_else(|| TeamCircleError::InvalidState("author user missing".into()))?;
            entry
                .devices
                .retain(|d| d.profile.device_id != author_device_id);
            entry.devices.push(device.clone());
        }
        TeamAction::UpdateUserProfile { profile } => {
            if profile.user_id != author_user_id
                || profile.user_ed25519_pub != author_user.profile.user_ed25519_pub
            {
                return Err(TeamCircleError::InvalidState(
                    "UpdateUserProfile must match authoring user identity".into(),
                ));
            }
            if !is_valid_wire_team_name(&profile.display_name) {
                return Err(TeamCircleError::InvalidState(
                    "invalid display_name in UpdateUserProfile".into(),
                ));
            }
            let entry = users
                .iter_mut()
                .find(|u| u.profile.user_id == author_user_id)
                .ok_or_else(|| TeamCircleError::InvalidState("author user missing".into()))?;
            entry.profile = profile.clone();
        }
        TeamAction::RevokeDevice {
            target_device_id, ..
        } => {
            if *target_device_id == author_device_id {
                return Err(TeamCircleError::InvalidState(
                    "cannot revoke own device; use LeaveDevice".into(),
                ));
            }
            let target_owner = prev
                .body
                .users
                .iter()
                .find(|u| {
                    u.devices
                        .iter()
                        .any(|d| d.profile.device_id == *target_device_id)
                })
                .ok_or_else(|| {
                    TeamCircleError::InvalidState("target device is not active".into())
                })?;
            match author_user.role {
                TeamRole::Host => {}
                TeamRole::CoHost => {
                    // Check the signed history, not the reason string or just
                    // the preceding policy change. Only the original admitting
                    // device may withdraw its own co-host companion.
                    let undo_own_add = target_owner.profile.user_id == author_user_id
                        && latest_device_admission(chain, *target_device_id).is_some_and(|add|
                            add.body.author_device_id == author_device_id
                                && add.body.author_user_id == author_user_id
                                && matches!(&add.body.action, TeamAction::AddDevice {
                                    user, role: TeamRole::CoHost, ..
                                } if user.user_id == author_user_id));
                    if target_owner.role != TeamRole::Member && !undo_own_add {
                        return Err(TeamCircleError::InsufficientPermission(
                            "CoHost may only revoke Member devices".into(),
                        ));
                    }
                }
                TeamRole::Member => {
                    return Err(TeamCircleError::InsufficientPermission(
                        "Member cannot revoke devices".into(),
                    ));
                }
            }
            for u in &mut users {
                u.devices
                    .retain(|d| d.profile.device_id != *target_device_id);
            }
            users.retain(|u| !u.devices.is_empty());
            if !revoked_device_ids.contains(target_device_id) {
                revoked_device_ids.push(*target_device_id);
            }
        }
        TeamAction::RevokeUser { target_user_id, .. } => {
            if *target_user_id == author_user_id {
                return Err(TeamCircleError::InvalidState(
                    "cannot revoke own user; use LeaveUser".into(),
                ));
            }
            let target_user = prev
                .body
                .users
                .iter()
                .find(|u| u.profile.user_id == *target_user_id)
                .ok_or_else(|| {
                    TeamCircleError::InvalidState("target user is not active".into())
                })?;
            match author_user.role {
                TeamRole::Host => {}
                TeamRole::CoHost => {
                    if target_user.role != TeamRole::Member {
                        return Err(TeamCircleError::InsufficientPermission(
                            "CoHost may only revoke Member users".into(),
                        ));
                    }
                }
                TeamRole::Member => {
                    return Err(TeamCircleError::InsufficientPermission(
                        "Member cannot revoke users".into(),
                    ));
                }
            }
            for dev in &target_user.devices {
                if !revoked_device_ids.contains(&dev.profile.device_id) {
                    revoked_device_ids.push(dev.profile.device_id);
                }
            }
            if !revoked_user_ids.contains(target_user_id) {
                revoked_user_ids.push(*target_user_id);
            }
            users.retain(|u| u.profile.user_id != *target_user_id);
        }
        TeamAction::LeaveDevice { leaving_device_id } => {
            if *leaving_device_id != author_device_id {
                return Err(TeamCircleError::InvalidState(
                    "LeaveDevice must target authoring device".into(),
                ));
            }
            if author_user.role == TeamRole::Host && author_user.devices.len() <= 1 {
                return Err(TeamCircleError::InvalidState(
                    "Host cannot leave on their last device; transfer Host or dissolve".into(),
                ));
            }
            for u in &mut users {
                u.devices
                    .retain(|d| d.profile.device_id != *leaving_device_id);
            }
            users.retain(|u| !u.devices.is_empty());
        }
        TeamAction::LeaveUser {
            leaving_user_id,
            user_signature,
        } => {
            if *leaving_user_id != author_user_id {
                return Err(TeamCircleError::InvalidState(
                    "LeaveUser must target authoring user".into(),
                ));
            }
            if author_user.role == TeamRole::Host {
                return Err(TeamCircleError::InvalidState(
                    "Host cannot LeaveUser; transfer Host or dissolve".into(),
                ));
            }
            let sig_msg = UserIdentityKeys::leave_user_signing_bytes(
                prev.body.team_circle_id,
                *leaving_user_id,
                next_epoch,
                timestamp_ms,
            );
            verify_ed25519(&author_user.profile.user_ed25519_pub, &sig_msg, user_signature)
                .map_err(|_| {
                    TeamCircleError::InvalidBinding("invalid user_signature on LeaveUser".into())
                })?;
            users.retain(|u| u.profile.user_id != *leaving_user_id);
        }
        TeamAction::RotateKey { .. } => {
            if !matches!(author_user.role, TeamRole::Host | TeamRole::CoHost) {
                return Err(TeamCircleError::InsufficientPermission(
                    "only Host or CoHost may rotate the team key".into(),
                ));
            }
        }
        TeamAction::Dissolve { .. } => {
            if author_user.role != TeamRole::Host {
                return Err(TeamCircleError::InsufficientPermission(
                    "only Host may dissolve the Team Circle".into(),
                ));
            }
            dissolved = true;
        }
    }

    canonicalize_users(&mut users);
    revoked_user_ids.sort();
    revoked_user_ids.dedup();
    revoked_device_ids.sort();
    revoked_device_ids.dedup();

    Ok(ComputedTeamState {
        policy,
        users,
        revoked_user_ids,
        revoked_device_ids,
        dissolved,
    })
}

/// Strictly validates a full Team Circle epoch chain from epoch 0 through `N`.
pub fn verify_team_epoch_chain(chain: &[TeamEpoch]) -> Result<(), TeamCircleError> {
    let first = chain.first().ok_or(TeamCircleError::EmptyChain)?;
    if first.body.epoch != 0 || first.body.prev_epoch_hash != [0u8; 32] {
        return Err(TeamCircleError::NonMonotonicEpoch {
            expected: 0,
            got: first.body.epoch,
        });
    }
    let (founder_user, founder_device, policy) = match &first.body.action {
        TeamAction::Create {
            founder_user,
            founder_device,
            policy,
        } => (founder_user, founder_device, policy),
        _ => {
            return Err(TeamCircleError::InvalidState(
                "epoch 0 action must be TeamAction::Create".into(),
            ));
        }
    };

    if !is_valid_wire_team_name(&founder_user.display_name)
        || !is_valid_wire_team_name(&policy.name)
        || validate_team_monogram(&policy.monogram).is_err()
        || !is_valid_wire_device_name(&founder_device.profile.device_name)
    {
        return Err(TeamCircleError::InvalidState(
            "invalid founder or policy names at epoch 0".into(),
        ));
    }

    verify_user_device_binding(founder_user, &founder_device.profile, &founder_device.binding)?;

    if first.body.author_device_id != founder_device.profile.device_id
        || first.body.author_user_id != founder_user.user_id
        || &first.body.policy != policy
        || first.body.dissolved
        || !first.body.revoked_user_ids.is_empty()
        || !first.body.revoked_device_ids.is_empty()
    {
        return Err(TeamCircleError::InvalidState(
            "invalid epoch 0 body invariants".into(),
        ));
    }

    let expected_users = vec![TeamUserEntry {
        profile: founder_user.clone(),
        role: TeamRole::Host,
        devices: vec![founder_device.clone()],
    }];
    if first.body.users != expected_users {
        return Err(TeamCircleError::InvalidState(
            "epoch 0 users roster must contain only the founder Host".into(),
        ));
    }

    let msg = first.signing_bytes()?;
    verify_ed25519(&founder_device.profile.ed25519_pub, &msg, &first.signature)?;

    for (index, next) in chain.iter().enumerate().skip(1) {
        verify_team_successor(&chain[..index], next)?;
    }
    Ok(())
}

/// Checks a direct successor. Operations requiring older admission evidence
/// must be verified with the full chain or TeamCircleManager::apply_remote_epoch.
pub fn verify_next_team_epoch(prev: &TeamEpoch, next: &TeamEpoch) -> Result<(), TeamCircleError> {
    verify_team_successor(std::slice::from_ref(prev), next)
}

fn verify_team_successor(chain: &[TeamEpoch], next: &TeamEpoch) -> Result<(), TeamCircleError> {
    let prev = chain.last().ok_or(TeamCircleError::EmptyChain)?;
    if next.body.team_circle_id != prev.body.team_circle_id {
        return Err(TeamCircleError::TeamCircleIdMismatch);
    }
    if next.body.epoch != prev.body.epoch + 1 {
        return Err(TeamCircleError::NonMonotonicEpoch {
            expected: prev.body.epoch + 1,
            got: next.body.epoch,
        });
    }
    let expected_prev_hash = prev.epoch_hash()?;
    if next.body.prev_epoch_hash != expected_prev_hash {
        return Err(TeamCircleError::BrokenHashChain {
            epoch: next.body.epoch,
        });
    }

    let author_device = prev
        .body
        .users
        .iter()
        .find_map(|u| {
            u.devices
                .iter()
                .find(|d| d.profile.device_id == next.body.author_device_id)
        })
        .ok_or(TeamCircleError::UnauthorizedAuthor(
            next.body.author_device_id,
        ))?;

    let msg = next.signing_bytes()?;
    verify_ed25519(&author_device.profile.ed25519_pub, &msg, &next.signature)?;

    let expected = compute_next_team_state(
        chain,
        next.body.author_device_id,
        next.body.author_user_id,
        next.body.epoch,
        next.body.timestamp_ms,
        &next.body.action,
    )?;

    if expected.policy != next.body.policy
        || expected.users != next.body.users
        || expected.revoked_user_ids != next.body.revoked_user_ids
        || expected.revoked_device_ids != next.body.revoked_device_ids
        || expected.dissolved != next.body.dissolved
    {
        return Err(TeamCircleError::InvalidState(
            "signed TeamAction disagrees with resulting epoch state".into(),
        ));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use unisync_protocol::{PlatformKind, TeamJoinPolicy, TeamTtlMode, SPACE_MASK_DUAL};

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
            endpoints: vec![],
            allowed_spaces: SPACE_MASK_DUAL,
        };
        (id, prof)
    }

    fn default_policy() -> TeamCirclePolicy {
        TeamCirclePolicy {
            name: "Design Sprint".into(),
            monogram: "DS".into(),
            ttl_mode: TeamTtlMode::EphemeralSession,
            expires_at_ms: Some(1_800_000_000_000),
            join_policy: TeamJoinPolicy::CodeAndNearby,
            lan_only: true,
            allow_mesh_vpn: false,
            allow_self_device_addition: true,
            stealth_mdns: false,
        }
    }

    #[test]
    fn user_device_binding_verifies_and_rejects_forgery_and_sync_envelope_roundtrips() {
        let maya_keys = UserIdentityKeys::generate();
        let bob_keys = UserIdentityKeys::generate();
        let maya_prof = maya_keys.make_profile("Maya Lin", 7).unwrap();
        let (_dev_id, dev_prof) = make_dev("Maya MacBook");

        let valid_binding =
            maya_keys.sign_device_binding(dev_prof.device_id, &dev_prof.ed25519_pub, 1000);
        verify_user_device_binding(&maya_prof, &dev_prof, &valid_binding).unwrap();

        // Bob tries to bind his signature under Maya's user_id -> rejected
        let mut forged =
            bob_keys.sign_device_binding(dev_prof.device_id, &dev_prof.ed25519_pub, 1000);
        forged.user_id = maya_prof.user_id;
        assert!(verify_user_device_binding(&maya_prof, &dev_prof, &forged).is_err());

        // PersonalUserIdentitySync AEAD roundtrip + wrong circle key rejection
        let circle_key = [0xAB; 32];
        let msg = seal_user_identity_sync(&maya_keys, "Maya Lin", 7, &circle_key, 2000).unwrap();
        let (opened_keys, opened_prof, ts) = open_user_identity_sync(&msg, &circle_key).unwrap();
        assert_eq!(opened_keys.user_id(), maya_keys.user_id());
        assert_eq!(opened_keys.public_bytes(), maya_keys.public_bytes());
        assert_eq!(opened_prof, maya_prof);
        assert_eq!(ts, 2000);

        assert!(open_user_identity_sync(&msg, &[0x11; 32]).is_err());
    }

    #[test]
    fn team_lifecycle_self_device_admission_revocation_ptag_rotation_and_registry() {
        let host_user = UserIdentityKeys::generate();
        let maya_user = UserIdentityKeys::generate();
        let (host_dev, host_prof) = make_dev("PraBookPro");
        let (maya_mac, maya_mac_prof) = make_dev("Maya MacBook");
        let (_maya_phone, maya_phone_prof) = make_dev("Maya iPhone");

        let host_user_prof = host_user.make_profile("Prabesh", 1).unwrap();
        let maya_user_prof = maya_user.make_profile("Maya Lin", 2).unwrap();

        let mut mgr = TeamCircleManager::create(
            &host_user,
            host_user_prof,
            &host_dev,
            host_prof.clone(),
            default_policy(),
            1000,
        )
        .unwrap();

        // Host admits Maya's MacBook
        let maya_mac_entry = TeamDeviceEntry {
            profile: maya_mac_prof.clone(),
            binding: maya_user.sign_device_binding(
                maya_mac_prof.device_id,
                &maya_mac_prof.ed25519_pub,
                1001,
            ),
            added_at_ms: 1001,
        };
        mgr.add_device(
            &host_dev,
            maya_user_prof.clone(),
            TeamRole::Member,
            maya_mac_entry,
            1001,
        )
        .unwrap();

        // Maya self-admits her iPhone using her MacBook + valid UserDeviceBinding
        let mut maya_mgr = TeamCircleManager::from_snapshot(mgr.snapshot().clone()).unwrap();
        let maya_phone_entry = TeamDeviceEntry {
            profile: maya_phone_prof.clone(),
            binding: maya_user.sign_device_binding(
                maya_phone_prof.device_id,
                &maya_phone_prof.ed25519_pub,
                1002,
            ),
            added_at_ms: 1002,
        };
        let ep2 = maya_mgr
            .admit_self_device(&maya_mac, maya_phone_entry, 1002)
            .unwrap();
        mgr.apply_remote_epoch(ep2).unwrap();
        assert_eq!(mgr.find_user(&maya_user.user_id()).unwrap().devices.len(), 2);

        // Blinded ptag resolves before revocation and rotates after revocation!
        let old_ptag_host = mgr.presence_tag_for(host_dev.device_id());
        assert_eq!(mgr.resolve_ptag(&old_ptag_host), Some(host_dev.device_id()));

        let outcome = mgr
            .revoke_user(&host_dev, maya_user.user_id(), "session over", 1003)
            .unwrap();
        assert!(!mgr.is_active_user(&maya_user.user_id()));
        assert!(mgr.is_revoked_user(&maya_user.user_id()));
        assert!(mgr.is_revoked_device(&maya_mac_prof.device_id));
        assert!(mgr.is_revoked_device(&maya_phone_prof.device_id));
        assert_eq!(outcome.notice_prefix.len(), 4);
        assert_eq!(mgr.key_rotation_epoch(), 3);

        let new_ptag_host = mgr.presence_tag_for(host_dev.device_id());
        assert_ne!(old_ptag_host, new_ptag_host);
        assert_eq!(mgr.resolve_ptag(&old_ptag_host), None);
        assert_eq!(mgr.resolve_ptag(&new_ptag_host), Some(host_dev.device_id()));

        // Registry multi-circle lookup & ptag resolution
        let mut reg = TeamCircleRegistry::new();
        let tid = mgr.team_circle_id();
        reg.insert(mgr);
        assert_eq!(
            reg.verify_peer_for_circle(tid, &host_prof.ed25519_pub),
            Some(host_prof.device_id)
        );
        assert_eq!(
            reg.verify_peer_for_circle(tid, &maya_mac_prof.ed25519_pub),
            None
        );
        assert_eq!(
            reg.resolve_ptag_across_circles(&new_ptag_host),
            Some((tid, host_prof.device_id))
        );
    }

    #[test]
    fn deterministic_fork_choice_dissolve_beats_revoke_beats_role_and_seniority() {
        let host_user = UserIdentityKeys::generate();
        let cohost_user = UserIdentityKeys::generate();
        let member_user = UserIdentityKeys::generate();
        let extra_user = UserIdentityKeys::generate();
        let (host_dev, host_prof) = make_dev("HostMac");
        let (cohost_dev, cohost_prof) = make_dev("CoHostWin");
        let (member_dev, member_prof) = make_dev("MemberLin");
        let (_extra_dev, extra_prof) = make_dev("ExtraDev");

        let mut host_mgr = TeamCircleManager::create(
            &host_user,
            host_user.make_profile("Host", 1).unwrap(),
            &host_dev,
            host_prof,
            default_policy(),
            1000,
        )
        .unwrap();

        let cohost_entry = TeamDeviceEntry {
            profile: cohost_prof.clone(),
            binding: cohost_user.sign_device_binding(
                cohost_prof.device_id,
                &cohost_prof.ed25519_pub,
                1001,
            ),
            added_at_ms: 1001,
        };
        host_mgr
            .add_device(
                &host_dev,
                cohost_user.make_profile("CoHost", 2).unwrap(),
                TeamRole::CoHost,
                cohost_entry,
                1001,
            )
            .unwrap();

        let member_entry = TeamDeviceEntry {
            profile: member_prof.clone(),
            binding: member_user.sign_device_binding(
                member_prof.device_id,
                &member_prof.ed25519_pub,
                1002,
            ),
            added_at_ms: 1002,
        };
        host_mgr
            .add_device(
                &host_dev,
                member_user.make_profile("Member", 3).unwrap(),
                TeamRole::Member,
                member_entry,
                1002,
            )
            .unwrap();

        // Fork 1: CoHost revokes Member while Host adds Extra -> Revoke (class 1) beats Add (class 2)!
        let mut branch_cohost = TeamCircleManager::from_snapshot(host_mgr.snapshot().clone()).unwrap();
        let mut branch_host_add = TeamCircleManager::from_snapshot(host_mgr.snapshot().clone()).unwrap();
        let mut branch_host_dissolve =
            TeamCircleManager::from_snapshot(host_mgr.snapshot().clone()).unwrap();

        branch_cohost
            .revoke_user(&cohost_dev, member_user.user_id(), "revoked", 2000)
            .unwrap();
        let extra_entry = TeamDeviceEntry {
            profile: extra_prof.clone(),
            binding: extra_user.sign_device_binding(
                extra_prof.device_id,
                &extra_prof.ed25519_pub,
                2000,
            ),
            added_at_ms: 2000,
        };
        branch_host_add
            .add_device(
                &host_dev,
                extra_user.make_profile("Extra", 4).unwrap(),
                TeamRole::Member,
                extra_entry,
                2000,
            )
            .unwrap();
        branch_host_dissolve
            .dissolve(&host_dev, "ended", 2000)
            .unwrap();

        // Revoke beats Add even though Host > CoHost
        let res1 = branch_host_add
            .reconcile_chain(branch_cohost.snapshot().epoch_chain.clone())
            .unwrap();
        assert!(matches!(res1, TeamChainMerge::SwitchedFork { fork_epoch: 3, .. }));
        assert!(branch_host_add.is_revoked_user(&member_user.user_id()));

        // Dissolve (class 0) beats Revoke (class 1)
        let res2 = branch_cohost
            .reconcile_chain(branch_host_dissolve.snapshot().epoch_chain.clone())
            .unwrap();
        assert!(matches!(res2, TeamChainMerge::SwitchedFork { fork_epoch: 3, .. }));
        assert!(branch_cohost.is_dissolved());

        // Member leave_user verifies user_signature
        let mut leave_branch = TeamCircleManager::from_snapshot(host_mgr.snapshot().clone()).unwrap();
        leave_branch
            .leave_user(&member_dev, &member_user, 2005)
            .unwrap();
        assert!(!leave_branch.is_active_user(&member_user.user_id()));
        // Host rotates key after leave, and grant installs cleanly on a syncing peer
        let (rot_ep, grant) = leave_branch
            .rotate_key(&host_dev, "post-leave forward secrecy", 2006)
            .unwrap();
        let mut peer_mgr = TeamCircleManager::from_snapshot(host_mgr.snapshot().clone()).unwrap();
        peer_mgr
            .reconcile_chain(leave_branch.snapshot().epoch_chain.clone())
            .unwrap();
        assert!(!peer_mgr.is_key_current());
        peer_mgr.apply_key_grant(grant).unwrap();
        assert!(peer_mgr.is_key_current());
        assert_eq!(peer_mgr.key_rotation_epoch(), rot_ep.body.epoch);
    }

    #[test]
    fn governance_permissions_role_transfer_and_device_revocation() {
        let host_user = UserIdentityKeys::generate();
        let alice_user = UserIdentityKeys::generate();
        let bob_user = UserIdentityKeys::generate();
        let (host_dev, host_prof) = make_dev("HostMac");
        let (alice_dev1, alice_prof1) = make_dev("AliceMac");
        let (alice_dev2, alice_prof2) = make_dev("AlicePhone");
        let (bob_dev, bob_prof) = make_dev("BobWin");

        let mut mgr = TeamCircleManager::create(
            &host_user,
            host_user.make_profile("Host", 1).unwrap(),
            &host_dev,
            host_prof,
            default_policy(),
            1000,
        )
        .unwrap();

        let alice_entry1 = TeamDeviceEntry {
            profile: alice_prof1.clone(),
            binding: alice_user.sign_device_binding(
                alice_prof1.device_id,
                &alice_prof1.ed25519_pub,
                1001,
            ),
            added_at_ms: 1001,
        };
        mgr.add_device(
            &host_dev,
            alice_user.make_profile("Alice", 2).unwrap(),
            TeamRole::Member,
            alice_entry1,
            1001,
        )
        .unwrap();

        let alice_entry2 = TeamDeviceEntry {
            profile: alice_prof2.clone(),
            binding: alice_user.sign_device_binding(
                alice_prof2.device_id,
                &alice_prof2.ed25519_pub,
                1002,
            ),
            added_at_ms: 1002,
        };
        mgr.admit_self_device(&alice_dev1, alice_entry2, 1002)
            .unwrap();

        let bob_entry = TeamDeviceEntry {
            profile: bob_prof.clone(),
            binding: bob_user.sign_device_binding(bob_prof.device_id, &bob_prof.ed25519_pub, 1003),
            added_at_ms: 1003,
        };
        mgr.add_device(
            &host_dev,
            bob_user.make_profile("Bob", 3).unwrap(),
            TeamRole::Member,
            bob_entry,
            1003,
        )
        .unwrap();

        // Member cannot promote, revoke, or dissolve
        assert!(matches!(
            mgr.set_role(&alice_dev1, bob_user.user_id(), TeamRole::CoHost, 1004),
            Err(TeamCircleError::InsufficientPermission(_))
        ));
        assert!(matches!(
            mgr.dissolve(&alice_dev1, "nope", 1004),
            Err(TeamCircleError::InsufficientPermission(_))
        ));

        // Host promotes Alice to CoHost
        mgr.set_role(&host_dev, alice_user.user_id(), TeamRole::CoHost, 1005)
            .unwrap();
        assert_eq!(mgr.role_of_user(&alice_user.user_id()), Some(TeamRole::CoHost));

        // Only the author of a just-added personal companion can undo that
        // admission. An existing device or a host remains outside this grant.
        let mut interrupted = mgr.clone();
        let (tablet, tablet_profile) = make_dev("AliceTablet");
        let binding = alice_user.sign_device_binding(
            tablet_profile.device_id, &tablet_profile.ed25519_pub, 1006,
        );
        let admission = interrupted.add_device(
            &alice_dev1, alice_user.make_profile("Alice", 2).unwrap(), TeamRole::CoHost,
            TeamDeviceEntry { profile: tablet_profile.clone(), binding: binding.clone(), added_at_ms: 1006 }, 1006,
        ).unwrap();
        for (author, target) in [
            (&alice_dev2, tablet.device_id()),
            (&alice_dev1, alice_dev2.device_id()),
            (&alice_dev1, host_dev.device_id()),
        ] {
            assert!(matches!(
                interrupted.revoke_device(author, target, "unauthorized", 1007),
                Err(TeamCircleError::InsufficientPermission(_))
            ));
        }
        let mut intervening = interrupted.clone();
        let mut policy = intervening.policy().clone();
        policy.join_policy = TeamJoinPolicy::Locked;
        let change = intervening.update_policy(&host_dev, policy.clone(), 1007).unwrap();
        assert!(intervening.abort_admission(&alice_dev2, tablet.device_id(), &admission, 1008).is_err());
        assert!(intervening.revoke_device(&alice_dev1, tablet.device_id(), "Join did not finish", 1008).is_err());
        let rollback = intervening.abort_admission(&alice_dev1, tablet.device_id(), &admission, 1008).unwrap();
        let after = TeamCircleManager::from_snapshot(intervening.snapshot().clone()).unwrap();
        assert!(!after.is_active_device(&tablet.device_id()));
        assert_eq!(after.policy(), &policy);
        assert_ne!(after.team_secret_epoch_key(), mgr.team_secret_epoch_key());
        let mut observer = mgr.clone();
        observer.apply_remote_epoch(admission.clone()).unwrap();
        observer.apply_remote_epoch(change).unwrap();
        observer.apply_remote_epoch(rollback.epoch).unwrap();
        observer.apply_key_grant(rollback.key_grant).unwrap();
        assert_eq!(observer.snapshot(), after.snapshot());

        interrupted.abort_admission(&alice_dev1, tablet.device_id(), &admission, 1007).unwrap();
        let restored = TeamCircleManager::from_snapshot(interrupted.snapshot().clone()).unwrap();
        assert!(!restored.is_active_device(&tablet.device_id()));
        assert!(restored.is_active_device(&alice_dev2.device_id()));
        interrupted.add_device(
            &alice_dev1, alice_user.make_profile("Alice", 2).unwrap(), TeamRole::CoHost,
            TeamDeviceEntry { profile: tablet_profile, binding, added_at_ms: 1009 }, 1009,
        ).unwrap();
        assert!(interrupted.abort_admission(&alice_dev1, tablet.device_id(), &admission, 1010).is_err());
        assert!(interrupted.is_active_device(&tablet.device_id()));

        // CoHost can lock join_policy, but cannot alter lan_only or revoke Host
        let mut lock_policy = mgr.policy().clone();
        lock_policy.join_policy = TeamJoinPolicy::Locked;
        mgr.update_policy(&alice_dev1, lock_policy, 1006).unwrap();

        let mut bad_policy = mgr.policy().clone();
        bad_policy.lan_only = false;
        assert!(matches!(
            mgr.update_policy(&alice_dev1, bad_policy, 1007),
            Err(TeamCircleError::InsufficientPermission(_))
        ));
        assert!(matches!(
            mgr.revoke_user(&alice_dev1, host_user.user_id(), "coup", 1007),
            Err(TeamCircleError::InsufficientPermission(_))
        ));

        // User & Device profile self-update
        let mut renamed_bob_prof = bob_prof.clone();
        renamed_bob_prof.device_name = "BobWorkstation".into();
        let renamed_bob_entry = TeamDeviceEntry {
            profile: renamed_bob_prof.clone(),
            binding: bob_user.sign_device_binding(
                renamed_bob_prof.device_id,
                &renamed_bob_prof.ed25519_pub,
                1008,
            ),
            added_at_ms: 1008,
        };
        mgr.update_device_profile(&bob_dev, renamed_bob_entry, 1008)
            .unwrap();
        mgr.update_user_profile(
            &bob_dev,
            bob_user.make_profile("Bob Updated", 9).unwrap(),
            1009,
        )
        .unwrap();
        assert_eq!(
            mgr.find_user(&bob_user.user_id()).unwrap().profile.display_name,
            "Bob Updated"
        );

        // Revoking one of Alice's two devices keeps Alice active with the other device
        let rev_out = mgr
            .revoke_device(&host_dev, alice_dev2.device_id(), "lost phone", 1010)
            .unwrap();
        assert!(mgr.is_active_user(&alice_user.user_id()));
        assert!(mgr.is_active_device(&alice_dev1.device_id()));
        assert!(!mgr.is_active_device(&alice_dev2.device_id()));
        assert_eq!(
            mgr.revocation_notice_for_device(alice_dev2.device_id())
                .unwrap()
                .len(),
            rev_out.notice_prefix.len()
        );

        // Host cannot leave on last device, so transfers Host to Alice first
        assert!(mgr.leave_device(&host_dev, 1011).is_err());
        mgr.transfer_host(&host_dev, alice_user.user_id(), 1012)
            .unwrap();
        assert_eq!(mgr.role_of_user(&alice_user.user_id()), Some(TeamRole::Host));
        assert_eq!(mgr.role_of_user(&host_user.user_id()), Some(TeamRole::CoHost));

        // Former Host (now CoHost) can cleanly leave_device, and new Host (Alice) can dissolve
        mgr.leave_device(&host_dev, 1013).unwrap();
        assert!(!mgr.is_active_device(&host_dev.device_id()));
        mgr.dissolve(&alice_dev1, "all done", 1014).unwrap();
        assert!(mgr.is_dissolved());
        assert!(matches!(
            mgr.rotate_key(&alice_dev1, "after dissolve", 1015),
            Err(TeamCircleError::Dissolved)
        ));
    }

    struct Person(UserIdentityKeys, DeviceIdentity, DeviceProfile);

    impl Person {
        fn new(name: &str) -> Self {
            let (id, profile) = make_dev(name);
            Self(UserIdentityKeys::generate(), id, profile)
        }

        fn join(&self, team: &mut TeamCircleManager, by: &Person, role: TeamRole, now: u64) {
            let device = TeamDeviceEntry {
                profile: self.2.clone(),
                binding: self.0.sign_device_binding(self.2.device_id, &self.2.ed25519_pub, now),
                added_at_ms: now,
            };
            team.add_device(&by.1, self.0.make_profile("Somebody", 1).unwrap(), role, device, now).unwrap();
        }
    }

    fn team_of(host: &Person) -> TeamCircleManager {
        TeamCircleManager::create(
            &host.0, host.0.make_profile("Host", 1).unwrap(), &host.1, host.2.clone(), default_policy(), 1000,
        ).unwrap()
    }

    /// Follows `from` the way the engine does: adopt, then carry changes over.
    fn follow(team: &mut TeamCircleManager, me: &Person, from: &TeamCircleManager) {
        let offered = from.snapshot().epoch_chain.clone();
        let (fork, orphaned, own) = match team.reconcile_chain(offered.clone()).unwrap() {
            TeamChainMerge::SwitchedFork { fork_epoch, orphaned } => (fork_epoch, orphaned, true),
            TeamChainMerge::LocalForkWins { fork_epoch } => {
                (fork_epoch, offered[fork_epoch as usize..].to_vec(), false)
            }
            _ => return,
        };
        team.reissue_orphaned(&me.1, fork, &orphaned, own, 5000);
    }

    #[test]
    fn a_competing_removal_keeps_later_members() {
        let [host, cohost, member, extra] = ["H", "C", "M", "E"].map(Person::new);
        let mut at_host = team_of(&host);
        cohost.join(&mut at_host, &host, TeamRole::CoHost, 1001);
        member.join(&mut at_host, &host, TeamRole::Member, 1002);
        let mut at_cohost = at_host.clone();

        extra.join(&mut at_host, &host, TeamRole::Member, 2000);
        at_cohost.revoke_user(&cohost.1, member.0.user_id(), "gone", 2000).unwrap();

        follow(&mut at_host, &host, &at_cohost);
        assert!(!at_host.is_active_user(&member.0.user_id()));
        assert!(at_host.is_active_user(&extra.0.user_id()));
        // The result extends the adopted branch, so everybody ends up with it.
        follow(&mut at_cohost, &cohost, &at_host);
        assert_eq!(at_host.head_hash().unwrap(), at_cohost.head_hash().unwrap());
    }

    #[test]
    fn a_removed_manager_cannot_displace_the_removal() {
        let [host, cohost, member] = ["H", "C", "M"].map(Person::new);
        let mut at_host = team_of(&host);
        cohost.join(&mut at_host, &host, TeamRole::CoHost, 1001);
        member.join(&mut at_host, &host, TeamRole::Member, 1002);
        let before = at_host.clone();
        at_host.revoke_user(&host.1, cohost.0.user_id(), "gone", 2000).unwrap();

        // Whatever the hashes are, the outcome is the same.
        for now in 2000..2020 {
            let mut other = before.clone();
            other.revoke_user(&cohost.1, member.0.user_id(), "gone", now).unwrap();
            let mut team = at_host.clone();
            follow(&mut team, &host, &other);
            assert!(!team.is_active_user(&cohost.0.user_id()));
            assert!(team.is_active_user(&member.0.user_id()));
            let mut late = other;
            assert!(matches!(late.reconcile_chain(at_host.snapshot().epoch_chain.clone()).unwrap(),
                TeamChainMerge::SwitchedFork { .. }));
        }
    }

    #[test]
    fn only_a_deliberate_removal_asks_for_approval() {
        let [host, member] = ["H", "M"].map(Person::new);
        let mut team = team_of(&host);
        member.join(&mut team, &host, TeamRole::Member, 1001);
        let (user, device) = (member.0.user_id(), member.2.device_id);
        assert!(!team.requires_host_approval(Some(&user), &device));

        let mut left = team.clone();
        left.leave_user(&member.1, &member.0, 1002).unwrap();
        assert!(!left.requires_host_approval(Some(&user), &device));

        team.revoke_user(&host.1, user, "gone", 1002).unwrap();
        assert!(team.requires_host_approval(None, &device));
        // The same person on another device.
        assert!(team.requires_host_approval(Some(&user), &make_dev("New").1.device_id));
        assert!(!team.requires_host_approval(None, &make_dev("New").1.device_id));
    }

    #[test]
    fn the_key_changes_after_a_departure_and_never_twice_for_one_rotation() {
        let [host, member] = ["H", "M"].map(Person::new);
        let mut team = team_of(&host);
        member.join(&mut team, &host, TeamRole::Member, 1001);
        assert!(!team.key_rotation_due(&host.1.device_id()));
        team.leave_user(&member.1, &member.0, 1002).unwrap();
        assert!(team.key_rotation_due(&host.1.device_id()));
        assert!(!team.key_rotation_due(&member.1.device_id()));
        let (_, grant) = team.rotate_key(&host.1, "a member left", 1003).unwrap();
        assert!(!team.key_rotation_due(&host.1.device_id()));

        let mut other = grant.clone();
        other.team_secret_epoch_key = [7; 32];
        assert!(team.apply_key_grant(other).is_err());
        team.apply_key_grant(grant).unwrap();
    }

    #[test]
    fn a_full_history_still_allows_removals() {
        let [host, member] = ["H", "M"].map(Person::new);
        let mut team = team_of(&host);
        member.join(&mut team, &host, TeamRole::Member, 1001);
        let routine = team.snapshot().latest_epoch.clone();
        let removal = team.revoke_user(&host.1, member.0.user_id(), "gone", 1002).unwrap().epoch;
        let filled = |limit: u64| {
            let each = encoded_len(&routine).unwrap();
            vec![routine.clone(); (limit / each) as usize]
        };
        let routine_full = filled(ROUTINE_TEAM_HISTORY_BYTES);
        assert!(matches!(ensure_history_fits(&routine_full, std::slice::from_ref(&routine)),
            Err(TeamCircleError::HistoryFull)));
        ensure_history_fits(&routine_full, std::slice::from_ref(&removal)).unwrap();
        assert!(ensure_history_fits(&filled(MAX_TEAM_HISTORY_BYTES), &[removal.clone(), removal]).is_err());
    }
}
