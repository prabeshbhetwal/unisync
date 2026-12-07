use crate::clock::now_unix_ms;
use crate::crypto::{verify_ed25519, CryptoError, DeviceIdentity};
use rand::rngs::OsRng;
use rand::RngCore;
use thiserror::Error;
use unisync_protocol::{
    CircleAction, CircleEpoch, CircleEpochBody, CircleId, CircleSnapshot, DeviceId, DeviceProfile,
};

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

/// Manages a cryptographically signed, hash-chained Device Circle.
///
/// Pairing any new device with ONE existing member signs `epoch + 1`, introducing
/// the new device securely to every other member of the circle. Revoking a device
/// rotates the 256-bit `circle_secret_epoch_key` immediately.
#[derive(Debug, Clone)]
pub struct CircleManager {
    snapshot: CircleSnapshot,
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
        let snapshot = CircleSnapshot {
            latest_epoch: epoch.clone(),
            epoch_chain: vec![epoch],
            circle_secret_epoch_key: epoch_secret,
        };
        Ok(Self { snapshot })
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
        Ok(Self { snapshot })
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
        let mut new_secret = [0u8; 32];
        OsRng.fill_bytes(&mut new_secret);

        self.snapshot.epoch_chain.push(signed.clone());
        self.snapshot.latest_epoch = signed.clone();
        self.snapshot.circle_secret_epoch_key = new_secret;
        Ok((signed, new_secret))
    }

    /// Verifies and applies a single incoming next epoch from a trusted peer.
    pub fn apply_remote_epoch(&mut self, next: CircleEpoch) -> Result<(), CircleError> {
        verify_next_epoch(&self.snapshot.latest_epoch, &next)?;
        self.snapshot.epoch_chain.push(next.clone());
        self.snapshot.latest_epoch = next;
        Ok(())
    }

    /// Updates the epoch secret key received over an authenticated mTLS stream after revocation.
    pub fn apply_rotated_secret(&mut self, epoch: u64, new_secret: [u8; 32]) -> Result<(), CircleError> {
        if epoch != self.current_epoch() {
            return Err(CircleError::NonMonotonicEpoch {
                expected: self.current_epoch(),
                got: epoch,
            });
        }
        self.snapshot.circle_secret_epoch_key = new_secret;
        Ok(())
    }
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

    // Validate deterministic state transition
    match &next.body.action {
        CircleAction::AddMember { member } => {
            if DeviceId::from_ed25519_pub(&member.ed25519_pub) != member.device_id {
                return Err(CircleError::InvalidState(
                    "added member device_id does not match ed25519_pub".into(),
                ));
            }
            if !next.body.members.iter().any(|m| m.device_id == member.device_id) {
                return Err(CircleError::InvalidState(
                    "added member missing from members list".into(),
                ));
            }
            if next.body.revoked_ids.contains(&member.device_id) {
                return Err(CircleError::InvalidState(
                    "re-admitted member still present in revoked_ids".into(),
                ));
            }
        }
        CircleAction::RevokeMember {
            revoked_device_id, ..
        } => {
            if next
                .body
                .members
                .iter()
                .any(|m| &m.device_id == revoked_device_id)
            {
                return Err(CircleError::InvalidState(
                    "revoked member still in active members".into(),
                ));
            }
            if !next.body.revoked_ids.contains(revoked_device_id) {
                return Err(CircleError::InvalidState(
                    "revoked member missing from revoked_ids".into(),
                ));
            }
        }
        CircleAction::UpdateProfile { profile } => {
            if profile.device_id != author.device_id || profile.ed25519_pub != author.ed25519_pub {
                return Err(CircleError::InvalidState(
                    "profile update can only modify author's own metadata".into(),
                ));
            }
        }
        CircleAction::Create { .. } => {
            return Err(CircleError::InvalidState(
                "Create action only permitted at epoch 0".into(),
            ));
        }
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
        }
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
        mac_circle.apply_rotated_secret(3, new_key).unwrap();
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
}
