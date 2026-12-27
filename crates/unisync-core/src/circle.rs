use crate::clock::now_unix_ms;
use crate::crypto::{verify_ed25519, CryptoError, DeviceIdentity};
use rand::rngs::OsRng;
use rand::RngCore;
use std::fmt;
use thiserror::Error;
use unisync_protocol::{
    is_valid_wire_device_name, CircleAction, CircleEpoch, CircleEpochBody, CircleId,
    CircleKeyGrant, CircleSnapshot, DeviceId, DeviceProfile,
};
use zeroize::{Zeroize, ZeroizeOnDrop};

/// Maximum number of out-of-order key grants buffered while waiting for their rotation epoch.
const MAX_PENDING_KEY_GRANTS: usize = 32;

#[derive(Debug, Error)]
pub enum CircleError {
    #[error("empty circle epoch chain")]
    EmptyChain,
    #[error("circle_id mismatch")]
    CircleIdMismatch,
    #[error("non-monotonic epoch: expected {expected}, got {got}")]
    NonMonotonicEpoch { expected: u64, got: u64 },
    #[error("broken epoch hash chain at epoch {epoch}")]
    BrokenHashChain { epoch: u64 },
    #[error("author {0} is not an active member of the prior epoch")]
    UnauthorizedAuthor(DeviceId),
    #[error("revoked device {0} cannot be re-added without new identity")]
    RevokedDevice(DeviceId),
    #[error("invalid epoch signature: {0}")]
    Signature(#[from] CryptoError),
    #[error("protocol serialization error: {0}")]
    Protocol(#[from] unisync_protocol::ProtocolError),
    #[error("member state invariant failed: {0}")]
    InvalidState(String),
}

/// Freshness of the locally held `circle_secret_epoch_key` relative to the verified chain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyStatus {
    /// Key is bound (by hash) to the chain's current rotation epoch.
    Current,
    /// Key came from a v0.2.0 snapshot / legacy rotation frame; usable but replaceable.
    Legacy,
    /// A newer rotation (or a competing branch) superseded the key; a grant is required.
    Stale,
}

/// Result of offering a key grant to the circle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyApply {
    Installed,
    Unchanged,
    /// Grant is for a rotation epoch we have not verified yet; kept until the chain catches up.
    Buffered,
    Rejected(&'static str),
}

/// Outcome of merging a remote (suffix or full) epoch chain into the local chain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChainMerge {
    /// Both heads identical.
    UpToDate,
    /// Remote chain is a strict prefix of ours (peer is behind).
    RemoteBehind,
    /// Remote extended our head; `applied` epochs appended.
    FastForward { applied: usize },
    /// Competing heads: the remote branch won the deterministic fork choice at `fork_epoch`.
    /// `orphaned` are our former epochs from `fork_epoch` onward (candidates for replay).
    SwitchedFork {
        fork_epoch: u64,
        orphaned: Vec<CircleEpoch>,
    },
    /// Competing heads: our branch won at `fork_epoch`; the peer must adopt ours.
    LocalForkWins { fork_epoch: u64 },
}

impl ChainMerge {
    pub fn changed_local(&self) -> bool {
        matches!(
            self,
            ChainMerge::FastForward { .. } | ChainMerge::SwitchedFork { .. }
        )
    }
    pub fn peer_needs_ours(&self) -> bool {
        matches!(
            self,
            ChainMerge::RemoteBehind | ChainMerge::LocalForkWins { .. }
        )
    }
}

/// An orphaned-branch operation this device should re-sign on top of the adopted head.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReplayOp {
    /// Sticky revocation: a valid revoke seen on a losing branch is never silently undone.
    Revoke { target: DeviceId, reason: String },
    /// Re-admit a device this node itself paired on the losing branch.
    Add(DeviceProfile),
    /// Re-apply this node's latest profile update (e.g. device rename) from a losing branch.
    UpdateProfile(DeviceProfile),
}

#[derive(Clone, Zeroize, ZeroizeOnDrop)]
struct PendingKey {
    #[zeroize(skip)]
    key_epoch: u64,
    #[zeroize(skip)]
    rotation_hash: Option<[u8; 32]>,
    key: [u8; 32],
    #[zeroize(skip)]
    verified: bool,
    #[zeroize(skip)]
    granter: DeviceId,
}

impl fmt::Debug for PendingKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PendingKey")
            .field("key_epoch", &self.key_epoch)
            .field("rotation_hash", &self.rotation_hash)
            .field("key", &"<redacted>")
            .field("verified", &self.verified)
            .field("granter", &self.granter)
            .finish()
    }
}

/// Manages a cryptographically signed, hash-chained Device Circle.
///
/// Pairing any new device with ONE existing member signs `epoch + 1`, introducing
/// the new device securely to every other member of the circle. Revoking a device
/// rotates the 256-bit `circle_secret_epoch_key` immediately.
#[derive(Debug, Clone)]
pub struct CircleManager {
    snapshot: CircleSnapshot,
    pending_keys: Vec<PendingKey>,
}

impl CircleManager {
    /// Creates a brand-new Signed Device Circle (epoch 0) founded by `founder`.
    pub fn create(
        founder_identity: &DeviceIdentity,
        founder_profile: DeviceProfile,
    ) -> Result<Self, CircleError> {
        if founder_profile.device_id != founder_identity.device_id()
            || founder_profile.ed25519_pub != founder_identity.ed25519_public_bytes()
        {
            return Err(CircleError::InvalidState(
                "founder profile does not match identity".into(),
            ));
        }

        let mut circle_bytes = [0u8; 16];
        let mut epoch_secret = [0u8; 32];
        OsRng.fill_bytes(&mut circle_bytes);
        OsRng.fill_bytes(&mut epoch_secret);

        let body = CircleEpochBody {
            circle_id: CircleId(circle_bytes),
            epoch: 0,
            prev_epoch_hash: [0u8; 32],
            author_device_id: founder_identity.device_id(),
            timestamp_ms: now_unix_ms(),
            action: CircleAction::Create {
                founder: founder_profile.clone(),
            },
            members: vec![founder_profile],
            revoked_ids: vec![],
        };
        let epoch = sign_epoch(body, founder_identity)?;
        let key_hash = epoch.epoch_hash()?;
        let snapshot = CircleSnapshot {
            latest_epoch: epoch.clone(),
            epoch_chain: vec![epoch],
            circle_secret_epoch_key: epoch_secret,
            key_epoch_hash: Some(key_hash),
        };
        Ok(Self {
            snapshot,
            pending_keys: Vec::new(),
        })
    }

    /// Reconstructs and strictly verifies a `CircleManager` from a received or stored snapshot.
    pub fn from_verified_snapshot(snapshot: CircleSnapshot) -> Result<Self, CircleError> {
        verify_epoch_chain(&snapshot.epoch_chain)?;
        let last = snapshot
            .epoch_chain
            .last()
            .ok_or(CircleError::EmptyChain)?;
        if last != &snapshot.latest_epoch {
            return Err(CircleError::InvalidState(
                "latest_epoch does not match end of epoch_chain".into(),
            ));
        }
        Ok(Self {
            snapshot,
            pending_keys: Vec::new(),
        })
    }

    pub fn snapshot(&self) -> &CircleSnapshot {
        &self.snapshot
    }

    pub fn circle_id(&self) -> CircleId {
        self.snapshot.latest_epoch.body.circle_id
    }

    pub fn current_epoch(&self) -> u64 {
        self.snapshot.latest_epoch.body.epoch
    }

    pub fn epoch_secret_key(&self) -> &[u8; 32] {
        &self.snapshot.circle_secret_epoch_key
    }

    /// Identifies this Circle and its set of members. Renames and other profile changes keep it.
    pub fn membership_tag(&self) -> String {
        let mut ids: Vec<_> = self.active_members().iter().map(|m| m.device_id).collect();
        ids.sort_unstable();
        let mut hasher = blake3::Hasher::new();
        hasher.update(self.circle_id().to_hex().as_bytes());
        for id in ids {
            hasher.update(id.to_hex().as_bytes());
        }
        hasher.finalize().to_hex().to_string()
    }

    pub fn active_members(&self) -> &[DeviceProfile] {
        &self.snapshot.latest_epoch.body.members
    }

    pub fn is_active_member(&self, device_id: &DeviceId) -> bool {
        self.snapshot
            .latest_epoch
            .body
            .members
            .iter()
            .any(|m| &m.device_id == device_id)
    }

    pub fn find_member(&self, device_id: &DeviceId) -> Option<&DeviceProfile> {
        self.snapshot
            .latest_epoch
            .body
            .members
            .iter()
            .find(|m| &m.device_id == device_id)
    }

    pub fn find_member_by_ed25519(&self, ed25519_pub: &[u8; 32]) -> Option<&DeviceProfile> {
        self.snapshot
            .latest_epoch
            .body
            .members
            .iter()
            .find(|m| &m.ed25519_pub == ed25519_pub)
    }

    /// Return the historical identity and signed prefix up to its latest removal.
    /// Later admissions and key rotations are outside a former member's audience.
    pub(crate) fn revocation_for(&self, id: DeviceId) -> Option<(&DeviceProfile, &[CircleEpoch])> {
        if !self.is_revoked(&id) || self.is_active_member(&id) {
            return None;
        }
        let chain = &self.snapshot.epoch_chain;
        let index = chain.windows(2).rposition(|pair| {
            matches!(pair[1].body.action, CircleAction::RevokeMember { revoked_device_id, .. } if revoked_device_id == id)
                && pair[0].body.members.iter().any(|member| member.device_id == id)
        })?;
        let member = chain[index].body.members.iter().find(|member| member.device_id == id)?;
        Some((member, &chain[..=index + 1]))
    }

    /// Signs `epoch + 1` adding `new_member` to the circle.
    pub fn add_member(
        &mut self,
        author_identity: &DeviceIdentity,
        new_member: DeviceProfile,
    ) -> Result<CircleEpoch, CircleError> {
        if !self.is_active_member(&author_identity.device_id()) {
            return Err(CircleError::UnauthorizedAuthor(author_identity.device_id()));
        }
        if DeviceId::from_ed25519_pub(&new_member.ed25519_pub) != new_member.device_id {
            return Err(CircleError::InvalidState(
                "member device_id does not match ed25519_pub".into(),
            ));
        }
        if self
            .find_member(&new_member.device_id)
            .is_some_and(|existing| existing.x25519_pub != new_member.x25519_pub)
        {
            return Err(CircleError::InvalidState(
                "an active member's keys cannot be replaced by another device".into(),
            ));
        }
        let prev = &self.snapshot.latest_epoch;
        let prev_hash = prev.epoch_hash()?;
        let mut members = prev.body.members.clone();
        members.retain(|m| m.device_id != new_member.device_id);
        members.push(new_member.clone());
        members.sort_by_key(|m| m.device_id);

        // If an active member explicitly re-pairs a previously revoked device via a fresh
        // authenticated SPAKE2 handshake, clear its prior revocation entry in the new epoch.
        let mut revoked_ids = prev.body.revoked_ids.clone();
        revoked_ids.retain(|id| *id != new_member.device_id);

        let body = CircleEpochBody {
            circle_id: prev.body.circle_id,
            epoch: prev.body.epoch + 1,
            prev_epoch_hash: prev_hash,
            author_device_id: author_identity.device_id(),
            timestamp_ms: now_unix_ms(),
            action: CircleAction::AddMember { member: new_member },
            members,
            revoked_ids,
        };
        let signed = sign_epoch(body, author_identity)?;
        self.snapshot.epoch_chain.push(signed.clone());
        self.snapshot.latest_epoch = signed.clone();
        Ok(signed)
    }

    /// Signs `epoch + 1` updating this device's own profile (name, endpoints, iroh node ID, etc.).
    pub fn update_profile(
        &mut self,
        author_identity: &DeviceIdentity,
        updated_profile: DeviceProfile,
    ) -> Result<CircleEpoch, CircleError> {
        if !self.is_active_member(&author_identity.device_id()) {
            return Err(CircleError::UnauthorizedAuthor(author_identity.device_id()));
        }
        if updated_profile.device_id != author_identity.device_id()
            || updated_profile.ed25519_pub != author_identity.ed25519_public_bytes()
            || updated_profile.x25519_pub != author_identity.x25519_public_bytes()
        {
            return Err(CircleError::InvalidState(
                "updated profile does not match author identity".into(),
            ));
        }
        if !is_valid_wire_device_name(&updated_profile.device_name) {
            return Err(CircleError::InvalidState(
                "invalid device_name in profile update".into(),
            ));
        }
        let prev = &self.snapshot.latest_epoch;
        let prev_hash = prev.epoch_hash()?;
        let mut members = prev.body.members.clone();
        members.retain(|m| m.device_id != updated_profile.device_id);
        members.push(updated_profile.clone());
        members.sort_by_key(|m| m.device_id);

        let body = CircleEpochBody {
            circle_id: prev.body.circle_id,
            epoch: prev.body.epoch + 1,
            prev_epoch_hash: prev_hash,
            author_device_id: author_identity.device_id(),
            timestamp_ms: now_unix_ms(),
            action: CircleAction::UpdateProfile {
                profile: updated_profile,
            },
            members,
            revoked_ids: prev.body.revoked_ids.clone(),
        };
        let signed = sign_epoch(body, author_identity)?;
        self.snapshot.epoch_chain.push(signed.clone());
        self.snapshot.latest_epoch = signed.clone();
        Ok(signed)
    }

    /// Signs `epoch + 1` revoking `target` AND rotates the 256-bit `circle_secret_epoch_key`.
    pub fn revoke_member(
        &mut self,
        author_identity: &DeviceIdentity,
        target: DeviceId,
        reason: impl Into<String>,
    ) -> Result<(CircleEpoch, [u8; 32]), CircleError> {
        if !self.is_active_member(&author_identity.device_id()) {
            return Err(CircleError::UnauthorizedAuthor(author_identity.device_id()));
        }
        if target == author_identity.device_id() {
            return Err(CircleError::InvalidState(
                "cannot revoke own device from circle".into(),
            ));
        }
        if !self.is_active_member(&target) {
            return Err(CircleError::InvalidState(
                "target device is not an active member of the circle".into(),
            ));
        }
        let prev = &self.snapshot.latest_epoch;
        let prev_hash = prev.epoch_hash()?;

        let mut members = prev.body.members.clone();
        members.retain(|m| m.device_id != target);
        members.sort_by_key(|m| m.device_id);

        let mut revoked = prev.body.revoked_ids.clone();
        if !revoked.contains(&target) {
            revoked.push(target);
            revoked.sort();
        }

        let body = CircleEpochBody {
            circle_id: prev.body.circle_id,
            epoch: prev.body.epoch + 1,
            prev_epoch_hash: prev_hash,
            author_device_id: author_identity.device_id(),
            timestamp_ms: now_unix_ms(),
            action: CircleAction::RevokeMember {
                revoked_device_id: target,
                reason: reason.into(),
            },
            members,
            revoked_ids: revoked,
        };
        let signed = sign_epoch(body, author_identity)?;
        let signed_hash = signed.epoch_hash()?;
        let mut new_secret = [0u8; 32];
        OsRng.fill_bytes(&mut new_secret);

        self.snapshot.epoch_chain.push(signed.clone());
        self.snapshot.latest_epoch = signed.clone();
        self.snapshot.circle_secret_epoch_key.zeroize();
        self.snapshot.circle_secret_epoch_key = new_secret;
        self.snapshot.key_epoch_hash = Some(signed_hash);
        Ok((signed, new_secret))
    }

    /// Verifies and applies a single incoming next epoch from a trusted peer.
    pub fn apply_remote_epoch(&mut self, next: CircleEpoch) -> Result<(), CircleError> {
        verify_next_epoch(&self.snapshot.latest_epoch, &next)?;
        check_received_epoch(&self.snapshot.latest_epoch, &next)?;
        let old_rotation = self.rotation_epoch_hash()?;
        self.snapshot.epoch_chain.push(next.clone());
        self.snapshot.latest_epoch = next;
        self.after_chain_change(old_rotation);
        Ok(())
    }

    // ---------------------------------------------------------------------
    // Key freshness, authenticated key grants and out-of-order rotation
    // ---------------------------------------------------------------------

    /// The latest epoch that minted the current circle key (`Create` or `RevokeMember`).
    pub fn rotation_epoch(&self) -> &CircleEpoch {
        self.snapshot
            .epoch_chain
            .iter()
            .rev()
            .find(|e| is_rotation(e))
            .unwrap_or(&self.snapshot.epoch_chain[0])
    }

    pub fn rotation_epoch_hash(&self) -> Result<[u8; 32], CircleError> {
        Ok(self.rotation_epoch().epoch_hash()?)
    }

    pub fn head_hash(&self) -> Result<[u8; 32], CircleError> {
        Ok(self.snapshot.latest_epoch.epoch_hash()?)
    }

    pub fn key_epoch_hash(&self) -> Option<[u8; 32]> {
        self.snapshot.key_epoch_hash
    }

    pub fn key_status(&self) -> KeyStatus {
        match self.snapshot.key_epoch_hash {
            None => KeyStatus::Legacy,
            Some(h) if self.rotation_epoch_hash().map(|r| r == h).unwrap_or(false) => {
                KeyStatus::Current
            }
            Some(_) => KeyStatus::Stale,
        }
    }

    /// Number of out-of-order grants waiting for their rotation epoch.
    pub fn pending_key_grants(&self) -> usize {
        self.pending_keys.len()
    }

    /// Builds a grant of our key for an authenticated active member (never hands out stale keys).
    pub fn key_grant(&self) -> Option<CircleKeyGrant> {
        let status = self.key_status();
        if status == KeyStatus::Stale {
            return None;
        }
        let rotation = self.rotation_epoch();
        Some(CircleKeyGrant {
            circle_id: self.circle_id(),
            key_epoch: rotation.body.epoch,
            rotation_epoch_hash: rotation.epoch_hash().ok()?,
            circle_secret_epoch_key: self.snapshot.circle_secret_epoch_key,
            verified: status == KeyStatus::Current,
        })
    }

    /// Offers a hash-bound key grant received from authenticated peer `granter`.
    pub fn apply_key_grant(&mut self, grant: &CircleKeyGrant, granter: DeviceId) -> KeyApply {
        if grant.circle_id != self.circle_id() {
            return KeyApply::Rejected("grant for a different circle");
        }
        self.offer_key(PendingKey {
            key_epoch: grant.key_epoch,
            rotation_hash: Some(grant.rotation_epoch_hash),
            key: grant.circle_secret_epoch_key,
            verified: grant.verified,
            granter,
        })
    }

    /// Offers a v0.2.0 `CircleKeyRotation { epoch, key }` frame from authenticated peer `granter`.
    /// Bound only by epoch number, so it is treated as verified solely when `granter` authored
    /// that rotation epoch on our chain.
    pub fn apply_legacy_rotation(
        &mut self,
        circle_id: CircleId,
        key_epoch: u64,
        key: [u8; 32],
        granter: DeviceId,
    ) -> KeyApply {
        if circle_id != self.circle_id() {
            return KeyApply::Rejected("rotation for a different circle");
        }
        self.offer_key(PendingKey {
            key_epoch,
            rotation_hash: None,
            key,
            verified: false,
            granter,
        })
    }

    fn offer_key(&mut self, pk: PendingKey) -> KeyApply {
        if pk.key_epoch > self.current_epoch() {
            // Out-of-order: the key arrived before its signed rotation epoch. Keep it (bounded)
            // and validate once the chain reaches that epoch. Retries are de-duplicated,
            // keeping the hash-bound variant over a legacy frame for the same key.
            if let Some(existing) = self.pending_keys.iter_mut().find(|p| {
                p.key_epoch == pk.key_epoch && p.granter == pk.granter && p.key == pk.key
            }) {
                if existing.rotation_hash.is_none() && pk.rotation_hash.is_some() {
                    *existing = pk;
                }
                return KeyApply::Buffered;
            }
            if self.pending_keys.len() >= MAX_PENDING_KEY_GRANTS {
                self.pending_keys.remove(0);
            }
            self.pending_keys.push(pk);
            return KeyApply::Buffered;
        }
        self.evaluate_key(&pk)
    }

    fn evaluate_key(&mut self, pk: &PendingKey) -> KeyApply {
        let rotation = self.rotation_epoch().clone();
        if rotation.body.epoch != pk.key_epoch {
            return match self.snapshot.epoch_chain.get(pk.key_epoch as usize) {
                Some(e) if is_rotation(e) => KeyApply::Rejected("superseded rotation"),
                _ => KeyApply::Rejected("epoch did not rotate the key"),
            };
        }
        let Ok(rot_hash) = rotation.epoch_hash() else {
            return KeyApply::Rejected("rotation hash unavailable");
        };
        if let Some(h) = pk.rotation_hash {
            if h != rot_hash {
                return KeyApply::Rejected("rotation hash mismatch (competing branch)");
            }
        }
        // A member admitted after rotation receives the current key through pairing.
        // It can relay that key if its grant names the verified rotation on our chain.
        let was_member = rotation.body.members.iter().any(|m| m.device_id == pk.granter);
        let verified_binding = pk.rotation_hash == Some(rot_hash) && pk.verified;
        let entitled = self.is_active_member(&pk.granter) && (was_member || verified_binding);
        if !entitled {
            return KeyApply::Rejected("granter not entitled to this key");
        }
        let is_author = rotation.body.author_device_id == pk.granter;
        let verified = verified_binding || is_author;
        let same_key = pk.key == self.snapshot.circle_secret_epoch_key;
        match self.key_status() {
            KeyStatus::Current => {
                if same_key {
                    KeyApply::Unchanged
                } else if verified && is_author {
                    self.install_key(pk.key, Some(rot_hash))
                } else {
                    KeyApply::Rejected("conflicting key for the current rotation")
                }
            }
            KeyStatus::Stale => self.install_key(pk.key, verified.then_some(rot_hash)),
            KeyStatus::Legacy => {
                if verified {
                    self.install_key(pk.key, Some(rot_hash))
                } else if same_key {
                    KeyApply::Unchanged
                } else {
                    KeyApply::Rejected("unverified key cannot replace a legacy key")
                }
            }
        }
    }

    fn install_key(&mut self, key: [u8; 32], bound: Option<[u8; 32]>) -> KeyApply {
        self.snapshot.circle_secret_epoch_key = key;
        self.snapshot.key_epoch_hash = bound;
        KeyApply::Installed
    }

    fn after_chain_change(&mut self, old_rotation_hash: [u8; 32]) {
        if let Ok(new_rotation) = self.rotation_epoch_hash() {
            if self.snapshot.key_epoch_hash.is_none() && new_rotation != old_rotation_hash {
                // A legacy key predates this rotation, so it is definitely stale now.
                self.snapshot.key_epoch_hash = Some(old_rotation_hash);
            }
        }
        let current = self.current_epoch();
        let (ready, waiting): (Vec<PendingKey>, Vec<PendingKey>) = std::mem::take(&mut self.pending_keys)
            .into_iter()
            .partition(|p| p.key_epoch <= current);
        self.pending_keys = waiting;
        for pk in ready {
            let _ = self.evaluate_key(&pk);
        }
    }

    // ---------------------------------------------------------------------
    // Missed-epoch catch-up and competing-head reconciliation
    // ---------------------------------------------------------------------

    /// Returns what a peer at (`head_epoch`, `head_hash`) needs: the suffix after its head when
    /// that head is on our chain, otherwise our full chain (gap below a fork, or peer ahead).
    pub fn sync_payload_for(&self, head_epoch: u64, head_hash: &[u8; 32]) -> (bool, Vec<CircleEpoch>) {
        let chain = &self.snapshot.epoch_chain;
        if let Some(ep) = chain.get(head_epoch as usize) {
            if ep.epoch_hash().ok().as_ref() == Some(head_hash) {
                return (false, chain[head_epoch as usize + 1..].to_vec());
            }
        }
        (true, chain.clone())
    }

    /// Whether `(epoch, hash)` is an epoch on our verified chain.
    pub fn contains_epoch(&self, epoch: u64, hash: &[u8; 32]) -> bool {
        self.snapshot
            .epoch_chain
            .get(epoch as usize)
            .and_then(|e| e.epoch_hash().ok())
            .as_ref()
            == Some(hash)
    }

    /// Strictly verifies a remote chain (a suffix linking to our chain, or a full chain from
    /// genesis) and merges it, resolving competing heads with a deterministic fork choice.
    ///
    /// A branch never wins on the strength of epochs signed by a device the other branch has
    /// revoked, wherever on the branch that revocation sits (see [`revocation_verdict`]).
    ///
    /// Otherwise the choice is made at the first divergent height `d` (both candidates are
    /// validly signed by members of the shared epoch `d-1`): a `RevokeMember` epoch beats any
    /// non-revocation, then the more senior author (added earliest on the shared prefix) wins,
    /// then the lower `epoch_hash`. Branch length is deliberately ignored.
    pub fn merge_remote_chain(
        &mut self,
        epochs: &[CircleEpoch],
        full_chain: bool,
    ) -> Result<ChainMerge, CircleError> {
        let local = self.snapshot.epoch_chain.clone();
        let remote: Vec<CircleEpoch> = if full_chain {
            verify_epoch_chain(epochs)?;
            if epochs[0] != local[0] {
                if epochs[0].body.circle_id != local[0].body.circle_id {
                    return Err(CircleError::CircleIdMismatch);
                }
                return Err(CircleError::InvalidState(
                    "competing genesis for the same circle_id".into(),
                ));
            }
            epochs.to_vec()
        } else {
            let Some(first) = epochs.first() else {
                return Ok(ChainMerge::UpToDate);
            };
            if first.body.circle_id != self.circle_id() {
                return Err(CircleError::CircleIdMismatch);
            }
            let start = first.body.epoch as usize;
            if start == 0 || start > local.len() {
                return Err(CircleError::NonMonotonicEpoch {
                    expected: local.len() as u64,
                    got: first.body.epoch,
                });
            }
            verify_next_epoch(&local[start - 1], first)?;
            for w in epochs.windows(2) {
                verify_next_epoch(&w[0], &w[1])?;
            }
            let mut full = local[..start].to_vec();
            full.extend_from_slice(epochs);
            full
        };

        let n = local.len().min(remote.len());
        let d = (0..n).find(|&i| local[i] != remote[i]).unwrap_or(n);
        if d == remote.len() {
            return Ok(if remote.len() == local.len() {
                ChainMerge::UpToDate
            } else {
                ChainMerge::RemoteBehind
            });
        }
        for pair in remote[d - 1..].windows(2) {
            check_received_epoch(&pair[0], &pair[1])?;
        }
        if d == local.len() {
            let applied = remote.len() - local.len();
            self.replace_chain(remote)?;
            return Ok(ChainMerge::FastForward { applied });
        }
        let prefix = &local[..d];
        let remote_wins = match revocation_verdict(prefix, &local[d..], &remote[d..]) {
            Some(remote_wins) => remote_wins,
            None => fork_rank(prefix, &remote[d])? < fork_rank(prefix, &local[d])?,
        };
        if remote_wins {
            let orphaned = local[d..].to_vec();
            self.replace_chain(remote)?;
            Ok(ChainMerge::SwitchedFork {
                fork_epoch: d as u64,
                orphaned,
            })
        } else {
            Ok(ChainMerge::LocalForkWins {
                fork_epoch: d as u64,
            })
        }
    }

    fn replace_chain(&mut self, chain: Vec<CircleEpoch>) -> Result<(), CircleError> {
        let old_rotation = self.rotation_epoch_hash()?;
        let last = chain.last().cloned().ok_or(CircleError::EmptyChain)?;
        self.snapshot.epoch_chain = chain;
        self.snapshot.latest_epoch = last;
        self.after_chain_change(old_rotation);
        Ok(())
    }

    /// Operations from an orphaned branch that `self_id` must re-sign on the adopted head:
    /// sticky revocations (by authors still active, of targets still active, never self) and
    /// re-admission of devices `self_id` itself paired (unless revoked at or after the fork).
    pub fn replay_plan(&self, orphaned: &[CircleEpoch], self_id: DeviceId) -> Vec<ReplayOp> {
        let Some(first_orphan) = orphaned.first() else {
            return Vec::new();
        };
        let fork_epoch = first_orphan.body.epoch;
        let revoked_on_winning_since_fork: Vec<DeviceId> = self
            .snapshot
            .epoch_chain
            .iter()
            .filter(|e| e.body.epoch >= fork_epoch)
            .filter_map(|e| match &e.body.action {
                CircleAction::RevokeMember {
                    revoked_device_id, ..
                } => Some(*revoked_device_id),
                _ => None,
            })
            .collect();
        let mut ops: Vec<ReplayOp> = Vec::new();
        for ep in orphaned {
            match &ep.body.action {
                CircleAction::RevokeMember {
                    revoked_device_id,
                    reason,
                } => {
                    let dup = ops.iter().any(
                        |o| matches!(o, ReplayOp::Revoke { target, .. } if target == revoked_device_id),
                    );
                    if !dup
                        && *revoked_device_id != self_id
                        && self.is_active_member(revoked_device_id)
                        && self.is_active_member(&ep.body.author_device_id)
                    {
                        ops.push(ReplayOp::Revoke {
                            target: *revoked_device_id,
                            reason: reason.clone(),
                        });
                    }
                }
                CircleAction::AddMember { member } => {
                    let revoked_later_on_orphan = orphaned.iter().any(|later| {
                        later.body.epoch >= ep.body.epoch
                            && matches!(
                                &later.body.action,
                                CircleAction::RevokeMember { revoked_device_id, .. }
                                if *revoked_device_id == member.device_id
                            )
                    });
                    let dup = ops
                        .iter()
                        .any(|o| matches!(o, ReplayOp::Add(m) if m.device_id == member.device_id));
                    if !dup
                        && ep.body.author_device_id == self_id
                        && !self.is_active_member(&member.device_id)
                        && !revoked_on_winning_since_fork.contains(&member.device_id)
                        && !revoked_later_on_orphan
                    {
                        ops.push(ReplayOp::Add(member.clone()));
                    }
                }
                _ => {}
            }
        }
        // Preserve this device's latest self-authored profile update (e.g. an offline rename)
        // if our branch lost a concurrent fork while we remain an active circle member.
        if self.is_active_member(&self_id) {
            if let Some(latest_self_profile) = orphaned.iter().rev().find_map(|ep| {
                if ep.body.author_device_id != self_id {
                    return None;
                }
                match &ep.body.action {
                    CircleAction::UpdateProfile { profile } if profile.device_id == self_id => {
                        Some(profile)
                    }
                    _ => None,
                }
            }) {
                if self.find_member(&self_id) != Some(latest_self_profile) {
                    ops.push(ReplayOp::UpdateProfile(latest_self_profile.clone()));
                }
            }
        }
        ops
    }

    /// True when the head explicitly revokes `device_id` (as opposed to merely not listing it,
    /// e.g. because its admission was orphaned by a competing branch).
    pub fn is_revoked(&self, device_id: &DeviceId) -> bool {
        self.snapshot
            .latest_epoch
            .body
            .revoked_ids
            .contains(device_id)
    }
}

fn is_rotation(e: &CircleEpoch) -> bool {
    matches!(
        e.body.action,
        CircleAction::Create { .. } | CircleAction::RevokeMember { .. }
    )
}

/// Epoch at which `author` was (most recently) admitted on `prefix` (`u64::MAX` if never).
fn author_seniority(prefix: &[CircleEpoch], author: &DeviceId) -> u64 {
    prefix
        .iter()
        .rev()
        .find(|e| match &e.body.action {
            CircleAction::Create { founder } => &founder.device_id == author,
            CircleAction::AddMember { member } => &member.device_id == author,
            _ => false,
        })
        .map(|e| e.body.epoch)
        .unwrap_or(u64::MAX)
}

/// Devices that signed epochs on `other` although `branch` ends with them revoked, reduced to
/// the seniority of the most senior device that revoked one of them.
fn overriding_revoker(
    prefix: &[CircleEpoch],
    branch: &[CircleEpoch],
    other: &[CircleEpoch],
) -> Option<u64> {
    let revoked = &branch.last()?.body.revoked_ids;
    branch
        .iter()
        .filter(|epoch| match &epoch.body.action {
            CircleAction::RevokeMember {
                revoked_device_id, ..
            } => {
                revoked.contains(revoked_device_id)
                    && other
                        .iter()
                        .any(|o| o.body.author_device_id == *revoked_device_id)
            }
            _ => false,
        })
        .map(|epoch| author_seniority(prefix, &epoch.body.author_device_id))
        .min()
}

/// Decides a fork by revocations that apply to the authors of the competing branch.
/// `Some(true)` means `remote` wins, `None` means no such revocation settles it.
///
/// When only one branch revokes an author of the other, that branch wins. When each does, the
/// more senior revoker wins, so moving the fork to an earlier epoch gains nothing. The rule is
/// symmetric, so two devices holding the same two branches reach the same result.
fn revocation_verdict(
    prefix: &[CircleEpoch],
    local: &[CircleEpoch],
    remote: &[CircleEpoch],
) -> Option<bool> {
    match (
        overriding_revoker(prefix, local, remote),
        overriding_revoker(prefix, remote, local),
    ) {
        (None, None) => None,
        (Some(_), None) => Some(false),
        (None, Some(_)) => Some(true),
        (Some(ours), Some(theirs)) if ours == theirs => None,
        (Some(ours), Some(theirs)) => Some(theirs < ours),
    }
}

/// Limits on epochs newly received from another member. Chains already stored on this device
/// are not re-judged by these rules, so an existing Circle always loads.
fn check_received_epoch(prev: &CircleEpoch, next: &CircleEpoch) -> Result<(), CircleError> {
    match &next.body.action {
        CircleAction::AddMember { member }
            if prev.body.members.iter().any(|existing| {
                existing.device_id == member.device_id && existing.x25519_pub != member.x25519_pub
            }) =>
        {
            Err(CircleError::InvalidState(
                "an active member's keys cannot be replaced by another device".into(),
            ))
        }
        CircleAction::RevokeMember {
            revoked_device_id, ..
        } if !prev
            .body
            .members
            .iter()
            .any(|existing| existing.device_id == *revoked_device_id) =>
        {
            Err(CircleError::InvalidState(
                "revocation names a device that is not a member".into(),
            ))
        }
        _ => Ok(()),
    }
}

/// Total order over competing epochs at the same height (lower wins).
fn fork_rank(prefix: &[CircleEpoch], e: &CircleEpoch) -> Result<(u8, u64, [u8; 32]), CircleError> {
    let class = match e.body.action {
        CircleAction::RevokeMember { .. } => 0u8,
        _ => 1u8,
    };
    Ok((
        class,
        author_seniority(prefix, &e.body.author_device_id),
        e.epoch_hash()?,
    ))
}

fn sign_epoch(
    body: CircleEpochBody,
    author: &DeviceIdentity,
) -> Result<CircleEpoch, CircleError> {
    let mut epoch = CircleEpoch {
        body,
        signature: Vec::new(),
    };
    let msg = epoch.signing_bytes()?;
    epoch.signature = author.sign(&msg).to_vec();
    Ok(epoch)
}

/// Strictly validates a full circle epoch chain from epoch 0 through `N`.
pub fn verify_epoch_chain(chain: &[CircleEpoch]) -> Result<(), CircleError> {
    let first = chain.first().ok_or(CircleError::EmptyChain)?;
    if first.body.epoch != 0 || first.body.prev_epoch_hash != [0u8; 32] {
        return Err(CircleError::NonMonotonicEpoch {
            expected: 0,
            got: first.body.epoch,
        });
    }
    let founder = match &first.body.action {
        CircleAction::Create { founder } => founder,
        _ => {
            return Err(CircleError::InvalidState(
                "epoch 0 action must be Create".into(),
            ))
        }
    };
    if founder.device_id != first.body.author_device_id
        || DeviceId::from_ed25519_pub(&founder.ed25519_pub) != founder.device_id
        || first.body.members.as_slice() != std::slice::from_ref(founder)
        || !first.body.revoked_ids.is_empty()
    {
        return Err(CircleError::InvalidState("invalid founder identity".into()));
    }
    let msg = first.signing_bytes()?;
    verify_ed25519(&founder.ed25519_pub, &msg, &first.signature)?;

    for window in chain.windows(2) {
        verify_next_epoch(&window[0], &window[1])?;
    }
    Ok(())
}

/// Validates that `next` is a legitimate successor to `prev`.
pub fn verify_next_epoch(prev: &CircleEpoch, next: &CircleEpoch) -> Result<(), CircleError> {
    if next.body.circle_id != prev.body.circle_id {
        return Err(CircleError::CircleIdMismatch);
    }
    if next.body.epoch != prev.body.epoch + 1 {
        return Err(CircleError::NonMonotonicEpoch {
            expected: prev.body.epoch + 1,
            got: next.body.epoch,
        });
    }
    let expected_prev_hash = prev.epoch_hash()?;
    if next.body.prev_epoch_hash != expected_prev_hash {
        return Err(CircleError::BrokenHashChain {
            epoch: next.body.epoch,
        });
    }

    // Author MUST be an active member of `prev` (cannot be revoked or external!)
    let author = prev
        .body
        .members
        .iter()
        .find(|m| m.device_id == next.body.author_device_id)
        .ok_or(CircleError::UnauthorizedAuthor(next.body.author_device_id))?;

    let msg = next.signing_bytes()?;
    verify_ed25519(&author.ed25519_pub, &msg, &next.signature)?;

    // Reconstruct the state authorized by the signed action. The summaries in
    // the epoch must not add or remove any unrelated identity.
    let mut members = prev.body.members.clone();
    let mut revoked = prev.body.revoked_ids.clone();
    match &next.body.action {
        CircleAction::AddMember { member } => {
            if DeviceId::from_ed25519_pub(&member.ed25519_pub) != member.device_id {
                return Err(CircleError::InvalidState("invalid admitted identity".into()));
            }
            members.retain(|m| m.device_id != member.device_id);
            members.push(member.clone());
            revoked.retain(|id| *id != member.device_id);
        }
        CircleAction::RevokeMember { revoked_device_id, .. } => {
            members.retain(|m| m.device_id != *revoked_device_id);
            if !revoked.contains(revoked_device_id) {
                revoked.push(*revoked_device_id);
            }
        }
        CircleAction::UpdateProfile { profile } => {
            if profile.device_id != author.device_id
                || profile.ed25519_pub != author.ed25519_pub
                || profile.x25519_pub != author.x25519_pub
            {
                return Err(CircleError::InvalidState("invalid profile update author".into()));
            }
            if !is_valid_wire_device_name(&profile.device_name) {
                return Err(CircleError::InvalidState(
                    "invalid device_name in profile update".into(),
                ));
            }
            members.retain(|m| m.device_id != author.device_id);
            members.push(profile.clone());
        }
        CircleAction::Create { .. } => {
            return Err(CircleError::InvalidState("Create action only permitted at epoch 0".into()));
        }
    }
    members.sort_by_key(|m| m.device_id);
    revoked.sort();
    if members != next.body.members || revoked != next.body.revoked_ids {
        return Err(CircleError::InvalidState("signed action disagrees with membership state".into()));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use unisync_protocol::PlatformKind;

    fn make_profile(id: &DeviceIdentity, name: &str, platform: PlatformKind) -> DeviceProfile {
        DeviceProfile {
            device_id: id.device_id(),
            device_name: name.into(),
            platform,
            os_version: "1.0".into(),
            app_version: "0.1.0".into(),
            ed25519_pub: id.ed25519_public_bytes(),
            x25519_pub: id.x25519_public_bytes(),
            iroh_node_id: None,
            endpoints: vec![],
            allowed_spaces: unisync_protocol::SPACE_MASK_DUAL,
        }
    }

    #[test]
    fn stale_member_recovers_a_rotated_key_from_a_member_paired_after_rotation() {
        let owner = DeviceIdentity::generate();
        let lagging = DeviceIdentity::generate();
        let revoked = DeviceIdentity::generate();
        let newcomer = DeviceIdentity::generate();
        let mut circle = CircleManager::create(&owner, make_profile(&owner, "Owner", PlatformKind::MacOs)).unwrap();
        circle.add_member(&owner, make_profile(&lagging, "Lagging", PlatformKind::Windows)).unwrap();
        circle.add_member(&owner, make_profile(&revoked, "Revoked", PlatformKind::Linux)).unwrap();
        let mut recovered = CircleManager::from_verified_snapshot(circle.snapshot().clone()).unwrap();
        let (rotation, key) = circle.revoke_member(&owner, revoked.device_id(), "removed").unwrap();
        let admission = circle.add_member(&owner, make_profile(&newcomer, "New", PlatformKind::Android)).unwrap();
        recovered.apply_remote_epoch(rotation).unwrap();
        recovered.apply_remote_epoch(admission).unwrap();
        assert_eq!(recovered.key_status(), KeyStatus::Stale);

        let joined = CircleManager::from_verified_snapshot(circle.snapshot().clone()).unwrap();
        let grant = joined.key_grant().unwrap();
        let mut unverified = grant.clone();
        unverified.verified = false;
        assert!(matches!(recovered.apply_key_grant(&unverified, newcomer.device_id()), KeyApply::Rejected(_)));
        assert_eq!(recovered.apply_key_grant(&grant, newcomer.device_id()), KeyApply::Installed);
        assert_eq!(recovered.epoch_secret_key(), &key);
        assert_eq!(recovered.key_status(), KeyStatus::Current);
    }

    #[test]
    fn circle_introduction_and_revocation_chain() {
        let mac_id = DeviceIdentity::generate();
        let win_id = DeviceIdentity::generate();
        let android_id = DeviceIdentity::generate();

        let mac_prof = make_profile(&mac_id, "PraBookPro", PlatformKind::MacOs);
        let win_prof = make_profile(&win_id, "PrabeshPC", PlatformKind::Windows);
        let android_prof = make_profile(&android_id, "S24 Ultra", PlatformKind::Android);

        // 1. Mac creates circle (epoch 0) and adds Windows (epoch 1)
        let mut mac_circle = CircleManager::create(&mac_id, mac_prof).unwrap();
        let _ep1 = mac_circle.add_member(&mac_id, win_prof).unwrap();

        // 2. Windows joins via verified snapshot
        let mut win_circle =
            CircleManager::from_verified_snapshot(mac_circle.snapshot().clone()).unwrap();
        assert_eq!(win_circle.active_members().len(), 2);

        // 3. Mac pairs Android (epoch 2) -> Windows verifies and auto-trusts Android!
        let ep2 = mac_circle.add_member(&mac_id, android_prof).unwrap();
        win_circle.apply_remote_epoch(ep2).unwrap();
        assert!(win_circle.is_active_member(&android_id.device_id()));
        assert_eq!(win_circle.current_epoch(), 2);

        // 4. Windows revokes Android (epoch 3) -> key rotates, Android cannot sign epoch 4!
        let old_key = *win_circle.epoch_secret_key();
        let (ep3, new_key) = win_circle
            .revoke_member(&win_id, android_id.device_id(), "lost phone")
            .unwrap();
        assert_ne!(old_key, new_key);
        mac_circle.apply_remote_epoch(ep3).unwrap();
        assert_eq!(mac_circle.key_status(), KeyStatus::Stale);
        let grant = win_circle.key_grant().unwrap();
        assert_eq!(
            mac_circle.apply_key_grant(&grant, win_id.device_id()),
            KeyApply::Installed
        );
        assert_eq!(mac_circle.key_status(), KeyStatus::Current);
        assert_eq!(mac_circle.epoch_secret_key(), &new_key);
        assert!(!mac_circle.is_active_member(&android_id.device_id()));

        // Forged epoch signed by revoked Android must be rejected!
        let rogue_id = DeviceIdentity::generate();
        let rogue_prof = make_profile(&rogue_id, "Rogue", PlatformKind::Linux);
        assert!(mac_circle.add_member(&android_id, rogue_prof).is_err());

        // 5. Active member explicitly re-pairs previously revoked Android -> cleanly re-admitted!
        let android_rejoin = make_profile(&android_id, "S24 Ultra", PlatformKind::Android);
        let ep4 = mac_circle.add_member(&mac_id, android_rejoin).unwrap();
        win_circle.apply_remote_epoch(ep4).unwrap();
        assert!(win_circle.is_active_member(&android_id.device_id()));
        assert!(!win_circle
            .snapshot()
            .latest_epoch
            .body
            .revoked_ids
            .contains(&android_id.device_id()));
    }

    struct Dev {
        id: DeviceIdentity,
        prof: DeviceProfile,
    }

    fn dev(name: &str) -> Dev {
        let id = DeviceIdentity::generate();
        let prof = make_profile(&id, name, PlatformKind::Linux);
        Dev { id, prof }
    }

    fn did(d: &Dev) -> DeviceId {
        d.id.device_id()
    }

    /// Simulates the wire round trip: `local` asks `remote` and merges the answer.
    fn pull(local: &mut CircleManager, remote: &CircleManager, remote_id: DeviceId) -> ChainMerge {
        let (full, epochs) =
            remote.sync_payload_for(local.current_epoch(), &local.head_hash().unwrap());
        let merge = local.merge_remote_chain(&epochs, full).unwrap();
        if let Some(grant) = remote.key_grant() {
            let _ = local.apply_key_grant(&grant, remote_id);
        }
        merge
    }

    #[test]
    fn offline_member_catches_up_across_multiple_epochs_and_rotations() {
        let (mac, win, lin, android, tablet) =
            (dev("mac"), dev("win"), dev("lin"), dev("android"), dev("tablet"));
        let mut mac_c = CircleManager::create(&mac.id, mac.prof.clone()).unwrap();
        mac_c.add_member(&mac.id, win.prof.clone()).unwrap();
        mac_c.add_member(&mac.id, lin.prof.clone()).unwrap();
        // Linux goes offline at epoch 2.
        let mut lin_c = CircleManager::from_verified_snapshot(mac_c.snapshot().clone()).unwrap();
        let superseded = mac_c.key_grant().unwrap();

        mac_c.add_member(&mac.id, android.prof.clone()).unwrap(); // 3
        mac_c.revoke_member(&mac.id, did(&android), "lost").unwrap(); // 4 (rotate)
        let stale_rotation_grant = mac_c.key_grant().unwrap();
        mac_c.add_member(&mac.id, tablet.prof.clone()).unwrap(); // 5
        mac_c.revoke_member(&mac.id, did(&win), "sold").unwrap(); // 6 (rotate)

        let merge = pull(&mut lin_c, &mac_c, did(&mac));
        assert_eq!(merge, ChainMerge::FastForward { applied: 4 });
        assert_eq!(lin_c.current_epoch(), 6);
        assert_eq!(lin_c.head_hash().unwrap(), mac_c.head_hash().unwrap());
        assert_eq!(lin_c.key_status(), KeyStatus::Current);
        assert_eq!(lin_c.epoch_secret_key(), mac_c.epoch_secret_key());
        assert!(lin_c.is_active_member(&did(&tablet)));
        assert!(!lin_c.is_active_member(&did(&win)));

        // Superseded rotations and grants from revoked devices can never be installed.
        assert_eq!(
            lin_c.apply_key_grant(&stale_rotation_grant, did(&mac)),
            KeyApply::Rejected("superseded rotation")
        );
        assert!(matches!(
            lin_c.apply_key_grant(&superseded, did(&mac)),
            KeyApply::Rejected(_)
        ));
        let mut forged = mac_c.key_grant().unwrap();
        forged.circle_secret_epoch_key = [9u8; 32];
        assert_eq!(
            lin_c.apply_key_grant(&forged, did(&win)),
            KeyApply::Rejected("granter not entitled to this key")
        );
        // Retry of the same grant is idempotent.
        assert_eq!(
            lin_c.apply_key_grant(&mac_c.key_grant().unwrap(), did(&mac)),
            KeyApply::Unchanged
        );
        // Second pull is a no-op.
        assert_eq!(pull(&mut lin_c, &mac_c, did(&mac)), ChainMerge::UpToDate);
        // Peer that is behind is detected from our side.
        let mut old = CircleManager::from_verified_snapshot(mac_c.snapshot().clone()).unwrap();
        mac_c.add_member(&mac.id, win.prof.clone()).unwrap();
        assert_eq!(pull(&mut mac_c, &old, did(&lin)), ChainMerge::RemoteBehind);
        assert_eq!(
            pull(&mut old, &mac_c, did(&mac)),
            ChainMerge::FastForward { applied: 1 }
        );
    }

    #[test]
    fn out_of_order_rotation_is_buffered_until_epoch_arrives_and_retries_are_idempotent() {
        let (mac, win, lin) = (dev("mac"), dev("win"), dev("lin"));
        let mut mac_c = CircleManager::create(&mac.id, mac.prof.clone()).unwrap();
        mac_c.add_member(&mac.id, win.prof.clone()).unwrap();
        mac_c.add_member(&mac.id, lin.prof.clone()).unwrap();
        let mut win_c = CircleManager::from_verified_snapshot(mac_c.snapshot().clone()).unwrap();

        let (ep3, new_key) = mac_c.revoke_member(&mac.id, did(&lin), "gone").unwrap();
        let grant = mac_c.key_grant().unwrap();

        // Key arrives BEFORE the signed rotation epoch: buffered, nothing installed yet.
        assert_eq!(win_c.apply_key_grant(&grant, did(&mac)), KeyApply::Buffered);
        // Revoked device tries to slip in its own key for the same rotation: buffered too...
        let mut rogue = grant.clone();
        rogue.circle_secret_epoch_key = [7u8; 32];
        assert_eq!(win_c.apply_key_grant(&rogue, did(&lin)), KeyApply::Buffered);
        // Legacy v0.2.0 retry of the same key from the rotation author.
        assert_eq!(
            win_c.apply_legacy_rotation(win_c.circle_id(), 3, new_key, did(&mac)),
            KeyApply::Buffered
        );
        assert_eq!(win_c.pending_key_grants(), 2, "identical retry de-duplicated");
        assert_ne!(win_c.epoch_secret_key(), &new_key);

        win_c.apply_remote_epoch(ep3).unwrap();
        // ...but only the entitled granter's key is installed once the epoch is verified.
        assert_eq!(win_c.pending_key_grants(), 0);
        assert_eq!(win_c.epoch_secret_key(), &new_key);
        assert_eq!(win_c.key_status(), KeyStatus::Current);
        assert_eq!(win_c.apply_key_grant(&grant, did(&mac)), KeyApply::Unchanged);
        assert_eq!(
            win_c.apply_legacy_rotation(win_c.circle_id(), 3, new_key, did(&mac)),
            KeyApply::Unchanged
        );

        // Without any grant, applying a rotation epoch marks the key stale (delivery pending).
        let mut lagging = CircleManager::from_verified_snapshot(win_c.snapshot().clone()).unwrap();
        let (ep4, _) = mac_c.revoke_member(&mac.id, did(&win), "sold").unwrap();
        lagging.apply_remote_epoch(ep4).unwrap();
        assert_eq!(lagging.key_status(), KeyStatus::Stale);
        assert!(lagging.key_grant().is_none(), "stale keys are never handed out");
    }

    #[test]
    fn competing_heads_revoke_beats_add_and_author_replays_orphaned_add() {
        let (mac, win, lin, android) = (dev("mac"), dev("win"), dev("lin"), dev("android"));
        let mut mac_c = CircleManager::create(&mac.id, mac.prof.clone()).unwrap();
        mac_c.add_member(&mac.id, win.prof.clone()).unwrap();
        mac_c.add_member(&mac.id, lin.prof.clone()).unwrap();
        let mut win_c = CircleManager::from_verified_snapshot(mac_c.snapshot().clone()).unwrap();

        // Concurrent epoch 3 on both sides.
        mac_c.add_member(&mac.id, android.prof.clone()).unwrap();
        win_c.revoke_member(&win.id, did(&lin), "stolen").unwrap();
        assert_eq!(mac_c.current_epoch(), win_c.current_epoch());
        assert_ne!(mac_c.head_hash().unwrap(), win_c.head_hash().unwrap());

        // Win pulls mac's head: its own revoke wins, mac must adopt win's branch.
        let win_view = pull(&mut win_c, &mac_c, did(&mac));
        assert_eq!(win_view, ChainMerge::LocalForkWins { fork_epoch: 3 });
        // Mac pulls win's head: switches, orphaning its add.
        let mac_view = pull(&mut mac_c, &win_c, did(&win));
        let ChainMerge::SwitchedFork { fork_epoch, orphaned } = mac_view else {
            panic!("expected fork switch, got {mac_view:?}");
        };
        assert_eq!(fork_epoch, 3);
        assert!(!mac_c.is_active_member(&did(&lin)));
        assert!(!mac_c.is_active_member(&did(&android)));
        assert_eq!(mac_c.key_status(), KeyStatus::Current, "grant from win installed");

        // Only the original author re-admits the device it paired.
        assert!(win_c.replay_plan(&orphaned, did(&win)).is_empty());
        let plan = mac_c.replay_plan(&orphaned, did(&mac));
        assert_eq!(plan, vec![ReplayOp::Add(android.prof.clone())]);
        mac_c.add_member(&mac.id, android.prof.clone()).unwrap();

        assert_eq!(
            pull(&mut win_c, &mac_c, did(&mac)),
            ChainMerge::FastForward { applied: 1 }
        );
        assert_eq!(win_c.head_hash().unwrap(), mac_c.head_hash().unwrap());
        assert!(win_c.is_active_member(&did(&android)));
        assert!(win_c.is_revoked(&did(&lin)));
        assert_eq!(win_c.epoch_secret_key(), mac_c.epoch_secret_key());
    }

    #[test]
    fn junior_device_cannot_outvote_its_revocation_with_a_longer_branch() {
        let (mac, win, lin, rogue) = (dev("mac"), dev("win"), dev("lin"), dev("rogue"));
        let mut mac_c = CircleManager::create(&mac.id, mac.prof.clone()).unwrap();
        mac_c.add_member(&mac.id, win.prof.clone()).unwrap();
        mac_c.add_member(&mac.id, lin.prof.clone()).unwrap();
        let mut lin_c = CircleManager::from_verified_snapshot(mac_c.snapshot().clone()).unwrap();
        let mut win_c = CircleManager::from_verified_snapshot(mac_c.snapshot().clone()).unwrap();

        // Mutual revocation at epoch 3; compromised Linux also piles on extra epochs.
        mac_c.revoke_member(&mac.id, did(&lin), "compromised").unwrap();
        lin_c.revoke_member(&lin.id, did(&mac), "takeover").unwrap();
        lin_c.add_member(&lin.id, rogue.prof.clone()).unwrap();
        lin_c.revoke_member(&lin.id, did(&win), "takeover").unwrap();
        assert!(lin_c.current_epoch() > mac_c.current_epoch());

        // Win hears Linux first, then the founder: converges on the founder's branch.
        assert!(matches!(
            pull(&mut win_c, &lin_c, did(&lin)),
            ChainMerge::FastForward { .. }
        ));
        assert!(matches!(
            pull(&mut win_c, &mac_c, did(&mac)),
            ChainMerge::SwitchedFork { fork_epoch: 3, .. }
        ));
        assert_eq!(win_c.head_hash().unwrap(), mac_c.head_hash().unwrap());
        assert!(win_c.is_revoked(&did(&lin)));
        assert!(!win_c.is_active_member(&did(&rogue)));
        // The founder never adopts the junior's branch.
        assert!(matches!(
            pull(&mut mac_c, &lin_c, did(&lin)),
            ChainMerge::LocalForkWins { fork_epoch: 3 }
        ));
        // A revoked device's orphaned operations are never replayed.
        let ChainMerge::SwitchedFork { orphaned, .. } = pull(&mut lin_c, &mac_c, did(&mac)) else {
            panic!("linux must switch");
        };
        assert!(lin_c.is_revoked(&did(&lin)));
        assert!(mac_c.replay_plan(&orphaned, did(&mac)).is_empty());
        assert!(win_c.replay_plan(&orphaned, did(&win)).is_empty());
    }

    #[test]
    fn revocation_holds_against_an_earlier_competing_branch() {
        let (mac, win, phone, extra) = (dev("mac"), dev("win"), dev("phone"), dev("extra"));
        let mut mac_c = CircleManager::create(&mac.id, mac.prof.clone()).unwrap();
        mac_c.add_member(&mac.id, win.prof.clone()).unwrap(); // 1
        mac_c.add_member(&mac.id, phone.prof.clone()).unwrap(); // 2
        let shared = mac_c.snapshot().clone();
        let mut win_c = CircleManager::from_verified_snapshot(shared.clone()).unwrap();

        // The owner renames a device (3) and then revokes win (4).
        let mut renamed = mac.prof.clone();
        renamed.device_name = "Renamed".into();
        mac_c.update_profile(&mac.id, renamed).unwrap();
        // The phone has seen the rename but not the revocation.
        let mut phone_c = CircleManager::from_verified_snapshot(mac_c.snapshot().clone()).unwrap();
        mac_c.revoke_member(&mac.id, did(&win), "lost").unwrap();

        // A competing branch from epoch 3, signed by the revoked device.
        win_c.revoke_member(&win.id, did(&mac), "other").unwrap();
        win_c.add_member(&win.id, extra.prof.clone()).unwrap();

        assert!(matches!(
            pull(&mut mac_c, &win_c, did(&win)),
            ChainMerge::LocalForkWins { fork_epoch: 3 }
        ));
        assert!(mac_c.is_active_member(&did(&mac)) && mac_c.is_revoked(&did(&win)));

        // A member that heard the other branch first returns to the owner's as soon as it
        // learns of the revocation, and then stays there.
        pull(&mut phone_c, &win_c, did(&win));
        assert!(matches!(
            pull(&mut phone_c, &mac_c, did(&mac)),
            ChainMerge::SwitchedFork { fork_epoch: 3, .. }
        ));
        assert_eq!(phone_c.head_hash().unwrap(), mac_c.head_hash().unwrap());
        assert!(matches!(
            pull(&mut phone_c, &win_c, did(&win)),
            ChainMerge::LocalForkWins { fork_epoch: 3 }
        ));
        assert!(!phone_c.is_active_member(&did(&extra)));

        // An ordinary epoch from the revoked device cannot displace the revocation either,
        // even when that device is senior to the one that revoked it.
        let mut founder_c = CircleManager::from_verified_snapshot(shared.clone()).unwrap();
        let mut win_c = CircleManager::from_verified_snapshot(shared).unwrap();
        let mut renamed = win.prof.clone();
        renamed.device_name = "Win 2".into();
        win_c.update_profile(&win.id, renamed).unwrap();
        win_c.revoke_member(&win.id, did(&mac), "stolen").unwrap();
        founder_c.add_member(&mac.id, extra.prof.clone()).unwrap();
        assert!(matches!(
            pull(&mut win_c, &founder_c, did(&mac)),
            ChainMerge::LocalForkWins { fork_epoch: 3 }
        ));
        assert!(matches!(
            pull(&mut founder_c, &win_c, did(&win)),
            ChainMerge::SwitchedFork { fork_epoch: 3, .. }
        ));
    }

    #[test]
    fn revoked_device_can_be_paired_again_after_a_fork() {
        let (mac, win, phone) = (dev("mac"), dev("win"), dev("phone"));
        let mut mac_c = CircleManager::create(&mac.id, mac.prof.clone()).unwrap();
        mac_c.add_member(&mac.id, win.prof.clone()).unwrap();
        mac_c.add_member(&mac.id, phone.prof.clone()).unwrap();
        let mut phone_c = CircleManager::from_verified_snapshot(mac_c.snapshot().clone()).unwrap();
        mac_c.revoke_member(&mac.id, did(&win), "reset").unwrap();
        mac_c.add_member(&mac.id, win.prof.clone()).unwrap();
        assert!(matches!(
            pull(&mut phone_c, &mac_c, did(&mac)),
            ChainMerge::FastForward { applied: 2 }
        ));
        assert!(phone_c.is_active_member(&did(&win)));
        let mut win_c = CircleManager::from_verified_snapshot(mac_c.snapshot().clone()).unwrap();
        let mut renamed = win.prof.clone();
        renamed.device_name = "Win again".into();
        win_c.update_profile(&win.id, renamed).unwrap();
        assert!(matches!(
            pull(&mut phone_c, &win_c, did(&win)),
            ChainMerge::FastForward { applied: 1 }
        ));
    }

    #[test]
    fn received_epochs_cannot_replace_member_keys_or_revoke_strangers() {
        let (mac, win, phone, stranger) = (dev("mac"), dev("win"), dev("phone"), dev("stranger"));
        let mut mac_c = CircleManager::create(&mac.id, mac.prof.clone()).unwrap();
        mac_c.add_member(&mac.id, win.prof.clone()).unwrap();
        mac_c.add_member(&mac.id, phone.prof.clone()).unwrap();
        let mut phone_c = CircleManager::from_verified_snapshot(mac_c.snapshot().clone()).unwrap();
        let prev = mac_c.snapshot().latest_epoch.clone();

        let mut rewritten = phone.prof.clone();
        rewritten.x25519_pub = stranger.prof.x25519_pub;
        assert!(mac_c.add_member(&mac.id, rewritten.clone()).is_err());

        let sign = |action: CircleAction, members: Vec<DeviceProfile>, revoked_ids| {
            sign_epoch(
                CircleEpochBody {
                    circle_id: prev.body.circle_id,
                    epoch: prev.body.epoch + 1,
                    prev_epoch_hash: prev.epoch_hash().unwrap(),
                    author_device_id: did(&win),
                    timestamp_ms: now_unix_ms(),
                    action,
                    members,
                    revoked_ids,
                },
                &win.id,
            )
            .unwrap()
        };
        let mut members = prev.body.members.clone();
        members.retain(|m| m.device_id != did(&phone));
        members.push(rewritten.clone());
        members.sort_by_key(|m| m.device_id);
        let rewrite = sign(CircleAction::AddMember { member: rewritten }, members, vec![]);
        let stranger_revoked = sign(
            CircleAction::RevokeMember {
                revoked_device_id: did(&stranger),
                reason: String::new(),
            },
            prev.body.members.clone(),
            vec![did(&stranger)],
        );
        for epoch in [rewrite, stranger_revoked] {
            assert!(phone_c
                .merge_remote_chain(std::slice::from_ref(&epoch), false)
                .is_err());
            assert!(phone_c.apply_remote_epoch(epoch).is_err());
        }
        // Pairing an existing member again with its own keys still works.
        let again = mac_c.add_member(&mac.id, phone.prof.clone()).unwrap();
        phone_c.apply_remote_epoch(again).unwrap();
    }

    #[test]
    fn sticky_revocation_from_losing_branch_is_re_signed() {
        let (mac, win, lin, android) = (dev("mac"), dev("win"), dev("lin"), dev("android"));
        let mut mac_c = CircleManager::create(&mac.id, mac.prof.clone()).unwrap();
        mac_c.add_member(&mac.id, win.prof.clone()).unwrap();
        mac_c.add_member(&mac.id, lin.prof.clone()).unwrap();
        mac_c.add_member(&mac.id, android.prof.clone()).unwrap();
        let mut win_c = CircleManager::from_verified_snapshot(mac_c.snapshot().clone()).unwrap();

        // Epoch 4: win revokes android while the (more senior) founder revokes linux.
        win_c.revoke_member(&win.id, did(&android), "lost").unwrap();
        mac_c.revoke_member(&mac.id, did(&lin), "sold").unwrap();

        let ChainMerge::SwitchedFork { orphaned, .. } = pull(&mut win_c, &mac_c, did(&mac)) else {
            panic!("founder's revoke wins on seniority");
        };
        assert!(win_c.is_active_member(&did(&android)), "losing revoke undone by switch");
        let plan = win_c.replay_plan(&orphaned, did(&win));
        assert_eq!(
            plan,
            vec![ReplayOp::Revoke {
                target: did(&android),
                reason: "lost".into()
            }]
        );
        win_c.revoke_member(&win.id, did(&android), "lost").unwrap();
        assert!(matches!(
            pull(&mut mac_c, &win_c, did(&win)),
            ChainMerge::FastForward { applied: 1 }
        ));
        assert!(mac_c.is_revoked(&did(&android)) && mac_c.is_revoked(&did(&lin)));
        assert_eq!(mac_c.key_status(), KeyStatus::Current);
        assert_eq!(mac_c.epoch_secret_key(), win_c.epoch_secret_key());
    }

    #[test]
    fn rejects_tampered_gapped_and_foreign_chains() {
        let (mac, win, other) = (dev("mac"), dev("win"), dev("other"));
        let mut mac_c = CircleManager::create(&mac.id, mac.prof.clone()).unwrap();
        mac_c.add_member(&mac.id, win.prof.clone()).unwrap();
        let mut win_c = CircleManager::from_verified_snapshot(mac_c.snapshot().clone()).unwrap();
        let ep2 = mac_c.add_member(&mac.id, other.prof.clone()).unwrap();
        let ep3 = mac_c.revoke_member(&mac.id, did(&other), "x").unwrap().0;

        let mut tampered = ep2.clone();
        tampered.body.timestamp_ms += 1;
        assert!(win_c.merge_remote_chain(&[tampered], false).is_err());
        assert!(matches!(
            win_c.merge_remote_chain(std::slice::from_ref(&ep3), false),
            Err(CircleError::NonMonotonicEpoch { .. })
        ));
        let foreign = CircleManager::create(&other.id, other.prof.clone()).unwrap();
        assert!(matches!(
            win_c.merge_remote_chain(&foreign.snapshot().epoch_chain, true),
            Err(CircleError::CircleIdMismatch)
        ));
        assert_eq!(win_c.current_epoch(), 1, "failed merges leave state untouched");
        assert_eq!(
            win_c.merge_remote_chain(&[ep2, ep3], false).unwrap(),
            ChainMerge::FastForward { applied: 2 }
        );
    }

    #[test]
    fn v0_2_0_snapshot_without_key_binding_still_loads_and_recovers() {
        #[derive(serde::Serialize)]
        struct LegacySnapshot {
            latest_epoch: CircleEpoch,
            epoch_chain: Vec<CircleEpoch>,
            circle_secret_epoch_key: [u8; 32],
        }
        let (mac, win) = (dev("mac"), dev("win"));
        let mut mac_c = CircleManager::create(&mac.id, mac.prof.clone()).unwrap();
        mac_c.add_member(&mac.id, win.prof.clone()).unwrap();
        let snap = mac_c.snapshot();
        let mut bytes = Vec::new();
        ciborium::into_writer(
            &LegacySnapshot {
                latest_epoch: snap.latest_epoch.clone(),
                epoch_chain: snap.epoch_chain.clone(),
                circle_secret_epoch_key: snap.circle_secret_epoch_key,
            },
            &mut bytes,
        )
        .unwrap();
        let decoded: CircleSnapshot = ciborium::from_reader(bytes.as_slice()).unwrap();
        assert_eq!(decoded.key_epoch_hash, None);
        let mut legacy = CircleManager::from_verified_snapshot(decoded).unwrap();
        assert_eq!(legacy.key_status(), KeyStatus::Legacy);
        assert_eq!(legacy.epoch_secret_key(), mac_c.epoch_secret_key());
        // Legacy grants are handed out but flagged unverified.
        assert!(!legacy.key_grant().unwrap().verified);
        // A verified grant upgrades the binding without changing the key.
        assert_eq!(
            legacy.apply_key_grant(&mac_c.key_grant().unwrap(), did(&mac)),
            KeyApply::Installed
        );
        assert_eq!(legacy.key_status(), KeyStatus::Current);

        // A legacy key followed by a missed rotation becomes stale, then recovers.
        let mut legacy2 = CircleManager::from_verified_snapshot(
            ciborium::from_reader(bytes.as_slice()).unwrap(),
        )
        .unwrap();
        let (ep, _) = mac_c.revoke_member(&mac.id, did(&win), "x").unwrap();
        legacy2.apply_remote_epoch(ep).unwrap();
        assert_eq!(legacy2.key_status(), KeyStatus::Stale);
    }

    #[test]
    fn revoke_member_blocks_self_and_non_member_and_update_profile_signs_epoch() {
        let (mac, win, outsider) = (dev("mac"), dev("win"), dev("outsider"));
        let mut mac_c = CircleManager::create(&mac.id, mac.prof.clone()).unwrap();
        mac_c.add_member(&mac.id, win.prof.clone()).unwrap();

        // Self-revocation and revoking a non-member must fail cleanly.
        assert!(matches!(
            mac_c.revoke_member(&mac.id, did(&mac), "oops"),
            Err(CircleError::InvalidState(_))
        ));
        assert!(matches!(
            mac_c.revoke_member(&mac.id, did(&outsider), "unknown"),
            Err(CircleError::InvalidState(_))
        ));

        // UpdateProfile signs a valid epoch and updates active member display name.
        let mut renamed = mac.prof.clone();
        renamed.device_name = "PraBookPro-Renamed".into();
        let ep = mac_c.update_profile(&mac.id, renamed).unwrap();
        assert_eq!(
            mac_c
                .active_members()
                .iter()
                .find(|m| m.device_id == did(&mac))
                .unwrap()
                .device_name,
            "PraBookPro-Renamed"
        );
        let win_c = CircleManager::from_verified_snapshot(mac_c.snapshot().clone()).unwrap();
        assert_eq!(win_c.current_epoch(), ep.body.epoch);
        assert_eq!(
            win_c
                .active_members()
                .iter()
                .find(|m| m.device_id == did(&mac))
                .unwrap()
                .device_name,
            "PraBookPro-Renamed"
        );
    }

    #[test]
    fn replay_plan_replays_orphaned_repair_after_prior_revocation() {
        let (mac, win, phone, tablet) = (dev("mac"), dev("win"), dev("phone"), dev("tablet"));
        let mut mac_c = CircleManager::create(&mac.id, mac.prof.clone()).unwrap();
        mac_c.add_member(&mac.id, win.prof.clone()).unwrap(); // 1
        mac_c.add_member(&mac.id, phone.prof.clone()).unwrap(); // 2
        mac_c.revoke_member(&mac.id, did(&phone), "factory reset").unwrap(); // 3
        let mut win_c = CircleManager::from_verified_snapshot(mac_c.snapshot().clone()).unwrap();

        // Fork at epoch 4: win re-pairs phone while founder adds tablet (founder wins seniority).
        win_c.add_member(&win.id, phone.prof.clone()).unwrap(); // 4 (losing branch)
        mac_c.add_member(&mac.id, tablet.prof.clone()).unwrap(); // 4' (winning branch)

        let ChainMerge::SwitchedFork {
            fork_epoch,
            orphaned,
        } = pull(&mut win_c, &mac_c, did(&mac))
        else {
            panic!("founder's branch must win");
        };
        assert_eq!(fork_epoch, 4);
        assert!(!win_c.is_active_member(&did(&phone)));

        // Because phone's revocation happened at epoch 3 (< fork_epoch 4) and the winning branch
        // did NOT re-revoke phone at/after fork_epoch, win's orphaned re-pair MUST be replayed!
        let plan = win_c.replay_plan(&orphaned, did(&win));
        assert_eq!(plan, vec![ReplayOp::Add(phone.prof.clone())]);
    }

    #[test]
    fn update_profile_rejects_spoofing_and_invalid_names() {
        let (mac, win) = (dev("mac"), dev("win"));
        let mut mac_c = CircleManager::create(&mac.id, mac.prof.clone()).unwrap();
        mac_c.add_member(&mac.id, win.prof.clone()).unwrap();
        let prev = mac_c.snapshot().latest_epoch.clone();

        // Local validation rejects empty, control characters, >256 bytes, and identity mismatch.
        for bad in ["", "   ", "Bad\nName", "Bad\0Name", &"x".repeat(257)] {
            let mut p = mac.prof.clone();
            p.device_name = bad.into();
            assert!(matches!(
                mac_c.update_profile(&mac.id, p),
                Err(CircleError::InvalidState(_))
            ));
        }

        // Spoofed UpdateProfile: win attempts to sign an UpdateProfile targeting mac's device_id.
        let mut spoofed_profile = mac.prof.clone();
        spoofed_profile.device_name = "HijackedMac".into();
        let mut members = prev.body.members.clone();
        members.retain(|m| m.device_id != did(&mac));
        members.push(spoofed_profile.clone());
        members.sort_by_key(|m| m.device_id);
        let spoofed_epoch = sign_epoch(
            CircleEpochBody {
                circle_id: prev.body.circle_id,
                epoch: prev.body.epoch + 1,
                prev_epoch_hash: prev.epoch_hash().unwrap(),
                author_device_id: did(&win),
                timestamp_ms: now_unix_ms(),
                action: CircleAction::UpdateProfile {
                    profile: spoofed_profile,
                },
                members,
                revoked_ids: prev.body.revoked_ids.clone(),
            },
            &win.id,
        )
        .unwrap();
        assert!(matches!(
            verify_next_epoch(&prev, &spoofed_epoch),
            Err(CircleError::InvalidState(_))
        ));

        // Wire epoch with control chars in device_name signed by legitimate author is also rejected.
        let mut ctrl_profile = win.prof.clone();
        ctrl_profile.device_name = "Win\x1b[31mEvil".into();
        let mut members2 = prev.body.members.clone();
        members2.retain(|m| m.device_id != did(&win));
        members2.push(ctrl_profile.clone());
        members2.sort_by_key(|m| m.device_id);
        let ctrl_epoch = sign_epoch(
            CircleEpochBody {
                circle_id: prev.body.circle_id,
                epoch: prev.body.epoch + 1,
                prev_epoch_hash: prev.epoch_hash().unwrap(),
                author_device_id: did(&win),
                timestamp_ms: now_unix_ms(),
                action: CircleAction::UpdateProfile {
                    profile: ctrl_profile,
                },
                members: members2,
                revoked_ids: prev.body.revoked_ids.clone(),
            },
            &win.id,
        )
        .unwrap();
        assert!(matches!(
            verify_next_epoch(&prev, &ctrl_epoch),
            Err(CircleError::InvalidState(_))
        ));
    }

    #[test]
    fn replay_plan_preserves_latest_orphaned_self_rename_across_concurrent_fork() {
        let (mac, phone) = (dev("mac"), dev("samsung SM-S928B"));
        let mut mac_c = CircleManager::create(&mac.id, mac.prof.clone()).unwrap();
        mac_c.add_member(&mac.id, phone.prof.clone()).unwrap();
        let mut phone_c = CircleManager::from_verified_snapshot(mac_c.snapshot().clone()).unwrap();

        // Both rename concurrently while disconnected: phone renames twice, founder renames once.
        let mut intermediate = phone.prof.clone();
        intermediate.device_name = "GalaxyS24".into();
        phone_c.update_profile(&phone.id, intermediate).unwrap();
        let mut final_phone = phone.prof.clone();
        final_phone.device_name = "Prabesh24Ultra".into();
        phone_c.update_profile(&phone.id, final_phone.clone()).unwrap();

        let mut renamed_mac = mac.prof.clone();
        renamed_mac.device_name = "PraBookPro".into();
        mac_c.update_profile(&mac.id, renamed_mac).unwrap();

        let ChainMerge::SwitchedFork { orphaned, .. } = pull(&mut phone_c, &mac_c, did(&mac))
        else {
            panic!("founder's branch must win");
        };
        let plan = phone_c.replay_plan(&orphaned, did(&phone));
        assert_eq!(plan, vec![ReplayOp::UpdateProfile(final_phone)]);
    }
}
