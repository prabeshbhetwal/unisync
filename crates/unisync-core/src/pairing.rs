use crate::circle::CircleManager;
use crate::crypto::{chacha_open, chacha_seal, hkdf_sha256_32, verify_ed25519, CryptoError, DeviceIdentity};
use hmac::{Hmac, Mac};
use rand::rngs::OsRng;
use rand::RngCore;
use sha2::{Digest, Sha256};
use spake2::{Ed25519Group, Identity, Password, Spake2};
use subtle::ConstantTimeEq;
use thiserror::Error;
use unisync_protocol::{
    CircleSnapshot, DeviceId, DeviceProfile, EncryptedAcceptorBundle, EncryptedCommitBundle,
    EncryptedInitiatorBundle, PairingCommit, PairingIntent, PairingMode, PairingOffer,
    PairingProof, PAIRING_CIPHERSUITE, PROTOCOL_VERSION,
};

type HmacSha256 = Hmac<Sha256>;

/// Maximum cumulative pairing failures before local lockout requires explicit user reset.
pub const MAX_PAIRING_FAILURES: u32 = 10;

#[derive(Debug, Error)]
pub enum PairingError {
    #[error("pairing is locked out after too many failed attempts; reset pairing locally")]
    LockedOut,
    #[error("pairing credential already consumed or expired")]
    CredentialConsumed,
    #[error("protocol version mismatch: expected {expected}, got {got}")]
    VersionMismatch { expected: u32, got: u32 },
    #[error("session ID mismatch")]
    SessionMismatch,
    #[error("SPAKE2 exchange failed: {0}")]
    Spake2(String),
    #[error("key confirmation MAC mismatch (wrong PIN or MITM)")]
    ConfirmMismatch,
    #[error("identity verification failed: {0}")]
    IdentityMismatch(String),
    #[error("crypto error: {0}")]
    Crypto(#[from] CryptoError),
    #[error("circle error: {0}")]
    Circle(#[from] crate::circle::CircleError),
    #[error("serialization error: {0}")]
    Serialization(String),
}

/// Cryptographically uniform 6-digit decimal PIN using rejection sampling (zero modulo bias).
pub fn generate_pin6() -> String {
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

/// Generates a 128-bit high-entropy ephemeral secret for QR-code SPAKE2 pairing.
pub fn generate_qr_secret() -> [u8; 16] {
    let mut secret = [0u8; 16];
    OsRng.fill_bytes(&mut secret);
    secret
}

/// Enforces 1 attempt per PIN generation and hard lockout at 10 cumulative failures.
#[derive(Debug, Clone)]
pub struct PairingGuard {
    cumulative_failures: u32,
    active_credential_consumed: bool,
}

impl Default for PairingGuard {
    fn default() -> Self {
        Self::new()
    }
}

impl PairingGuard {
    pub fn new() -> Self {
        Self {
            cumulative_failures: 0,
            active_credential_consumed: false,
        }
    }

    pub fn is_locked_out(&self) -> bool {
        self.cumulative_failures >= MAX_PAIRING_FAILURES
    }

    pub fn failures(&self) -> u32 {
        self.cumulative_failures
    }

    /// Rotates credential so a fresh PIN/QR allows exactly 1 attempt.
    pub fn issue_new_credential(&mut self) -> Result<(), PairingError> {
        if self.is_locked_out() {
            return Err(PairingError::LockedOut);
        }
        self.active_credential_consumed = false;
        Ok(())
    }

    /// Consumes the single allowed attempt for the current PIN generation.
    pub fn consume_attempt(&mut self) -> Result<(), PairingError> {
        if self.is_locked_out() {
            return Err(PairingError::LockedOut);
        }
        if self.active_credential_consumed {
            return Err(PairingError::CredentialConsumed);
        }
        self.active_credential_consumed = true;
        Ok(())
    }

    pub fn record_failure(&mut self) {
        self.cumulative_failures = self.cumulative_failures.saturating_add(1);
    }

    pub fn record_success(&mut self) {
        self.cumulative_failures = 0;
    }

    /// Local user gesture resets lockout.
    pub fn reset_lockout_locally(&mut self) {
        self.cumulative_failures = 0;
        self.active_credential_consumed = false;
    }
}

struct PairingSessionKeys {
    transcript_hash: [u8; 32],
    k_confirm_init: [u8; 32],
    k_confirm_acc: [u8; 32],
    k_handshake_aead: [u8; 32],
    k_receipt: [u8; 32],
}

fn compute_transcript_hash(
    mode: PairingMode,
    session_id: &[u8; 16],
    initiator_nonce: &[u8; 16],
    acceptor_nonce: &[u8; 16],
    initiator_device_id: DeviceId,
    acceptor_device_id: DeviceId,
    pake_msg_a: &[u8],
    pake_msg_b: &[u8],
) -> [u8; 32] {
    let mut h = Sha256::new();
    let write_lp = |hasher: &mut Sha256, bytes: &[u8]| {
        hasher.update((bytes.len() as u32).to_be_bytes());
        hasher.update(bytes);
    };
    write_lp(&mut h, PAIRING_CIPHERSUITE.as_bytes());
    h.update(PROTOCOL_VERSION.to_be_bytes());
    h.update([match mode {
        PairingMode::Pin6 => 1u8,
        PairingMode::QrSecret => 2u8,
    }]);
    write_lp(&mut h, session_id);
    write_lp(&mut h, initiator_nonce);
    write_lp(&mut h, acceptor_nonce);
    write_lp(&mut h, &initiator_device_id.0);
    write_lp(&mut h, &acceptor_device_id.0);
    write_lp(&mut h, pake_msg_a);
    write_lp(&mut h, pake_msg_b);
    let digest = h.finalize();
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}

fn derive_session_keys(
    shared_key: &[u8],
    transcript_hash: [u8; 32],
) -> Result<PairingSessionKeys, CryptoError> {
    let k_confirm_init = hkdf_sha256_32(&transcript_hash, shared_key, b"unisync-v1-confirm-init")?;
    let k_confirm_acc = hkdf_sha256_32(&transcript_hash, shared_key, b"unisync-v1-confirm-acc")?;
    let k_handshake_aead =
        hkdf_sha256_32(&transcript_hash, shared_key, b"unisync-v1-handshake-aead")?;
    let k_receipt = hkdf_sha256_32(&transcript_hash, shared_key, b"unisync-v1-commit-receipt")?;
    Ok(PairingSessionKeys {
        transcript_hash,
        k_confirm_init,
        k_confirm_acc,
        k_handshake_aead,
        k_receipt,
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

fn verify_hmac_ct(expected: &[u8; 32], actual: &[u8; 32]) -> Result<(), PairingError> {
    if bool::from(expected.ct_eq(actual)) {
        Ok(())
    } else {
        Err(PairingError::ConfirmMismatch)
    }
}

/// Initiator (new device joining an existing circle) SPAKE2 state machine.
pub struct PairingInitiator {
    identity: DeviceIdentity,
    profile: DeviceProfile,
    mode: PairingMode,
    session_id: [u8; 16],
    initiator_nonce: [u8; 16],
    pake_msg_a: Vec<u8>,
    spake: Option<Spake2<Ed25519Group>>,
    keys: Option<PairingSessionKeys>,
    acceptor_profile: Option<DeviceProfile>,
}

impl PairingInitiator {
    /// Step 1: Starts SPAKE2 Party A and returns `PairingIntent` to send to the acceptor.
    pub fn start(
        identity: DeviceIdentity,
        profile: DeviceProfile,
        mode: PairingMode,
        secret_bytes: &[u8],
    ) -> (Self, PairingIntent) {
        let mut session_id = [0u8; 16];
        let mut initiator_nonce = [0u8; 16];
        OsRng.fill_bytes(&mut session_id);
        OsRng.fill_bytes(&mut initiator_nonce);

        let (spake, pake_msg_a) = Spake2::<Ed25519Group>::start_a(
            &Password::new(secret_bytes),
            &Identity::new(b"unisync-initiator-v1"),
            &Identity::new(b"unisync-acceptor-v1"),
        );

        let intent = PairingIntent {
            protocol_version: PROTOCOL_VERSION,
            mode,
            session_id,
            initiator_nonce,
            initiator_device_id: identity.device_id(),
            pake_msg_a: pake_msg_a.clone(),
        };
        let state = Self {
            identity,
            profile,
            mode,
            session_id,
            initiator_nonce,
            pake_msg_a,
            spake: Some(spake),
            keys: None,
            acceptor_profile: None,
        };
        (state, intent)
    }

    /// Step 3: Verifies acceptor's `PairingOffer`, decrypts & verifies acceptor's identity bundle
    /// under `k_handshake_aead`, and produces an encrypted `PairingProof`.
    pub fn process_offer(&mut self, offer: &PairingOffer) -> Result<PairingProof, PairingError> {
        if offer.session_id != self.session_id {
            return Err(PairingError::SessionMismatch);
        }
        let spake = self
            .spake
            .take()
            .ok_or_else(|| PairingError::Spake2("already consumed".into()))?;
        let shared = spake
            .finish(&offer.pake_msg_b)
            .map_err(|e| PairingError::Spake2(format!("{e:?}")))?;

        let transcript_hash = compute_transcript_hash(
            self.mode,
            &self.session_id,
            &self.initiator_nonce,
            &offer.acceptor_nonce,
            self.identity.device_id(),
            offer.acceptor_device_id,
            &self.pake_msg_a,
            &offer.pake_msg_b,
        );
        let keys = derive_session_keys(&shared, transcript_hash)?;

        // 1. Verify acceptor's key confirmation HMAC before trusting anything
        let expected_acc_confirm =
            hmac_tag(&keys.k_confirm_acc, b"confirm-acceptor", &keys.transcript_hash);
        verify_hmac_ct(&expected_acc_confirm, &offer.confirm_acceptor)?;

        // 2. Decrypt acceptor identity bundle under `k_handshake_aead` (AAD = transcript_hash)
        let plain_bundle = chacha_open(
            &keys.k_handshake_aead,
            &keys.transcript_hash,
            &offer.encrypted_acceptor_bundle,
        )?;
        let bundle: EncryptedAcceptorBundle = ciborium::from_reader(plain_bundle.as_slice())
            .map_err(|e| PairingError::Serialization(e.to_string()))?;

        // 3. Verify acceptor DeviceId and Ed25519 signature over transcript
        if bundle.profile.device_id != offer.acceptor_device_id
            || DeviceId::from_ed25519_pub(&bundle.profile.ed25519_pub) != offer.acceptor_device_id
        {
            return Err(PairingError::IdentityMismatch(
                "acceptor device_id mismatch".into(),
            ));
        }
        let mut sign_msg = b"unisync-pair-acceptor-v1".to_vec();
        sign_msg.extend_from_slice(&keys.transcript_hash);
        verify_ed25519(
            &bundle.profile.ed25519_pub,
            &sign_msg,
            &bundle.identity_signature,
        )?;

        // 4. Sign initiator's own transcript proof & encrypt under `k_handshake_aead`
        let mut init_sign_msg = b"unisync-pair-initiator-v1".to_vec();
        init_sign_msg.extend_from_slice(&keys.transcript_hash);
        let init_bundle = EncryptedInitiatorBundle {
            profile: self.profile.clone(),
            identity_signature: self.identity.sign(&init_sign_msg).to_vec(),
        };
        let mut plain_init = Vec::new();
        ciborium::into_writer(&init_bundle, &mut plain_init)
            .map_err(|e| PairingError::Serialization(e.to_string()))?;
        let encrypted_initiator_bundle =
            chacha_seal(&keys.k_handshake_aead, &keys.transcript_hash, &plain_init)?;

        let confirm_initiator = hmac_tag(
            &keys.k_confirm_init,
            b"confirm-initiator",
            &keys.transcript_hash,
        );

        self.acceptor_profile = Some(bundle.profile);
        self.keys = Some(keys);

        Ok(PairingProof {
            session_id: self.session_id,
            confirm_initiator,
            encrypted_initiator_bundle,
        })
    }

    /// Step 5 (Final): Verifies `PairingCommit`, decrypts the Signed Device Circle snapshot,
    /// validates the entire epoch chain, and returns `(CircleManager, acceptor_profile)`.
    pub fn finish_commit(
        self,
        commit: &PairingCommit,
    ) -> Result<(CircleManager, DeviceProfile), PairingError> {
        if commit.session_id != self.session_id {
            return Err(PairingError::SessionMismatch);
        }
        let keys = self
            .keys
            .ok_or_else(|| PairingError::Spake2("missing session keys".into()))?;
        let acceptor_profile = self
            .acceptor_profile
            .ok_or_else(|| PairingError::IdentityMismatch("missing acceptor profile".into()))?;

        let expected_receipt = hmac_tag(&keys.k_receipt, b"commit-receipt", &keys.transcript_hash);
        verify_hmac_ct(&expected_receipt, &commit.commit_receipt)?;

        let plain_commit = chacha_open(
            &keys.k_handshake_aead,
            &keys.transcript_hash,
            &commit.encrypted_commit_bundle,
        )?;
        let bundle: EncryptedCommitBundle = ciborium::from_reader(plain_commit.as_slice())
            .map_err(|e| PairingError::Serialization(e.to_string()))?;

        let circle = CircleManager::from_verified_snapshot(bundle.circle_snapshot)?;
        if !circle.is_active_member(&self.identity.device_id()) {
            return Err(PairingError::IdentityMismatch(
                "joined circle does not include this device".into(),
            ));
        }
        if !circle.is_active_member(&acceptor_profile.device_id) {
            return Err(PairingError::IdentityMismatch(
                "joined circle does not include acceptor".into(),
            ));
        }
        Ok((circle, acceptor_profile))
    }
}

/// Acceptor (existing circle member displaying a PIN or QR code) SPAKE2 state machine.
pub struct PairingAcceptor {
    identity: DeviceIdentity,
    session_id: [u8; 16],
    initiator_device_id: DeviceId,
    keys: PairingSessionKeys,
}

impl PairingAcceptor {
    /// Step 2: Consumes 1 attempt from `guard`, runs SPAKE2 Party B, and returns `PairingOffer`.
    pub fn accept_intent(
        identity: DeviceIdentity,
        profile: DeviceProfile,
        expected_mode: PairingMode,
        secret_bytes: &[u8],
        guard: &mut PairingGuard,
        intent: &PairingIntent,
    ) -> Result<(Self, PairingOffer), PairingError> {
        if intent.protocol_version != PROTOCOL_VERSION {
            return Err(PairingError::VersionMismatch {
                expected: PROTOCOL_VERSION,
                got: intent.protocol_version,
            });
        }
        if intent.mode != expected_mode {
            return Err(PairingError::IdentityMismatch("pairing mode mismatch".into()));
        }
        guard.consume_attempt()?;

        let mut acceptor_nonce = [0u8; 16];
        OsRng.fill_bytes(&mut acceptor_nonce);

        let (spake, pake_msg_b) = Spake2::<Ed25519Group>::start_b(
            &Password::new(secret_bytes),
            &Identity::new(b"unisync-initiator-v1"),
            &Identity::new(b"unisync-acceptor-v1"),
        );
        let shared = match spake.finish(&intent.pake_msg_a) {
            Ok(s) => s,
            Err(e) => {
                guard.record_failure();
                return Err(PairingError::Spake2(format!("{e:?}")));
            }
        };

        let transcript_hash = compute_transcript_hash(
            intent.mode,
            &intent.session_id,
            &intent.initiator_nonce,
            &acceptor_nonce,
            intent.initiator_device_id,
            identity.device_id(),
            &intent.pake_msg_a,
            &pake_msg_b,
        );
        let keys = derive_session_keys(&shared, transcript_hash)?;

        let mut acc_sign_msg = b"unisync-pair-acceptor-v1".to_vec();
        acc_sign_msg.extend_from_slice(&keys.transcript_hash);
        let acc_bundle = EncryptedAcceptorBundle {
            profile,
            identity_signature: identity.sign(&acc_sign_msg).to_vec(),
        };
        let mut plain_acc = Vec::new();
        ciborium::into_writer(&acc_bundle, &mut plain_acc)
            .map_err(|e| PairingError::Serialization(e.to_string()))?;
        let encrypted_acceptor_bundle =
            chacha_seal(&keys.k_handshake_aead, &keys.transcript_hash, &plain_acc)?;

        let confirm_acceptor =
            hmac_tag(&keys.k_confirm_acc, b"confirm-acceptor", &keys.transcript_hash);

        let offer = PairingOffer {
            session_id: intent.session_id,
            acceptor_nonce,
            acceptor_device_id: identity.device_id(),
            pake_msg_b,
            confirm_acceptor,
            encrypted_acceptor_bundle,
        };

        Ok((
            Self {
                identity,
                session_id: intent.session_id,
                initiator_device_id: intent.initiator_device_id,
                keys,
            },
            offer,
        ))
    }

    /// Step 4: Verifies initiator's `PairingProof`, adds the new device to `circle` (signing
    /// `epoch + 1`), and returns `(PairingCommit, joined_profile)`.
    pub fn verify_and_commit(
        self,
        proof: &PairingProof,
        circle: &mut CircleManager,
        guard: &mut PairingGuard,
    ) -> Result<(PairingCommit, DeviceProfile), PairingError> {
        if proof.session_id != self.session_id {
            guard.record_failure();
            return Err(PairingError::SessionMismatch);
        }

        let expected_init_confirm = hmac_tag(
            &self.keys.k_confirm_init,
            b"confirm-initiator",
            &self.keys.transcript_hash,
        );
        if let Err(e) = verify_hmac_ct(&expected_init_confirm, &proof.confirm_initiator) {
            guard.record_failure();
            return Err(e);
        }

        let plain_init = match chacha_open(
            &self.keys.k_handshake_aead,
            &self.keys.transcript_hash,
            &proof.encrypted_initiator_bundle,
        ) {
            Ok(p) => p,
            Err(e) => {
                guard.record_failure();
                return Err(e.into());
            }
        };
        let bundle: EncryptedInitiatorBundle = ciborium::from_reader(plain_init.as_slice())
            .map_err(|e| PairingError::Serialization(e.to_string()))?;

        if bundle.profile.device_id != self.initiator_device_id
            || DeviceId::from_ed25519_pub(&bundle.profile.ed25519_pub) != self.initiator_device_id
        {
            guard.record_failure();
            return Err(PairingError::IdentityMismatch(
                "initiator device_id mismatch".into(),
            ));
        }

        let mut init_sign_msg = b"unisync-pair-initiator-v1".to_vec();
        init_sign_msg.extend_from_slice(&self.keys.transcript_hash);
        if let Err(e) = verify_ed25519(
            &bundle.profile.ed25519_pub,
            &init_sign_msg,
            &bundle.identity_signature,
        ) {
            guard.record_failure();
            return Err(e.into());
        }

        // Proof verified! Add new member to our Signed Device Circle.
        circle.add_member(&self.identity, bundle.profile.clone())?;
        guard.record_success();

        let commit_bundle = EncryptedCommitBundle {
            circle_snapshot: CircleSnapshot {
                latest_epoch: circle.snapshot().latest_epoch.clone(),
                epoch_chain: circle.snapshot().epoch_chain.clone(),
                circle_secret_epoch_key: *circle.epoch_secret_key(),
            },
        };
        let mut plain_commit = Vec::new();
        ciborium::into_writer(&commit_bundle, &mut plain_commit)
            .map_err(|e| PairingError::Serialization(e.to_string()))?;
        let encrypted_commit_bundle = chacha_seal(
            &self.keys.k_handshake_aead,
            &self.keys.transcript_hash,
            &plain_commit,
        )?;
        let commit_receipt = hmac_tag(
            &self.keys.k_receipt,
            b"commit-receipt",
            &self.keys.transcript_hash,
        );

        Ok((
            PairingCommit {
                session_id: self.session_id,
                commit_receipt,
                encrypted_commit_bundle,
            },
            bundle.profile,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use unisync_protocol::PlatformKind;

    fn profile(id: &DeviceIdentity, name: &str, platform: PlatformKind) -> DeviceProfile {
        DeviceProfile {
            device_id: id.device_id(),
            device_name: name.into(),
            platform,
            os_version: "test".into(),
            app_version: "0.1.0".into(),
            ed25519_pub: id.ed25519_public_bytes(),
            x25519_pub: id.x25519_public_bytes(),
            iroh_node_id: None,
            endpoints: vec![],
        }
    }

    #[test]
    fn spake2_pin6_pairing_full_handshake_and_circle_join() {
        let mac_id = DeviceIdentity::generate();
        let win_id = DeviceIdentity::generate();
        let mac_prof = profile(&mac_id, "PraBookPro", PlatformKind::MacOs);
        let win_prof = profile(&win_id, "PrabeshPC", PlatformKind::Windows);

        let mut mac_circle = CircleManager::create(&mac_id, mac_prof.clone()).unwrap();
        let mut guard = PairingGuard::new();
        let pin = generate_pin6();
        assert_eq!(pin.len(), 6);
        assert!(pin.chars().all(|c| c.is_ascii_digit()));

        // Step 1: Windows starts initiator with PIN
        let (mut initiator, intent) =
            PairingInitiator::start(win_id.clone(), win_prof, PairingMode::Pin6, pin.as_bytes());

        // Step 2: Mac accepts intent
        let (acceptor, offer) = PairingAcceptor::accept_intent(
            mac_id.clone(),
            mac_prof,
            PairingMode::Pin6,
            pin.as_bytes(),
            &mut guard,
            &intent,
        )
        .unwrap();

        // Step 3: Windows verifies offer and returns encrypted proof
        let proof = initiator.process_offer(&offer).unwrap();

        // Step 4: Mac verifies proof, signs epoch 1, returns encrypted commit
        let (commit, joined) = acceptor
            .verify_and_commit(&proof, &mut mac_circle, &mut guard)
            .unwrap();
        assert_eq!(joined.device_id, win_id.device_id());
        assert_eq!(mac_circle.current_epoch(), 1);

        // Step 5: Windows verifies commit and joins the exact same circle!
        let (win_circle, peer_prof) = initiator.finish_commit(&commit).unwrap();
        assert_eq!(peer_prof.device_id, mac_id.device_id());
        assert_eq!(win_circle.circle_id(), mac_circle.circle_id());
        assert_eq!(win_circle.epoch_secret_key(), mac_circle.epoch_secret_key());
        assert_eq!(win_circle.active_members().len(), 2);
    }

    #[test]
    fn wrong_pin_fails_and_lockout_triggers_after_10_attempts() {
        let mac_id = DeviceIdentity::generate();
        let win_id = DeviceIdentity::generate();
        let mac_prof = profile(&mac_id, "PraBookPro", PlatformKind::MacOs);
        let win_prof = profile(&win_id, "PrabeshPC", PlatformKind::Windows);
        let mut guard = PairingGuard::new();

        for attempt in 0..MAX_PAIRING_FAILURES {
            guard.issue_new_credential().unwrap();
            let (mut init, intent) = PairingInitiator::start(
                win_id.clone(),
                win_prof.clone(),
                PairingMode::Pin6,
                b"000000",
            );
            let (_acc, offer) = PairingAcceptor::accept_intent(
                mac_id.clone(),
                mac_prof.clone(),
                PairingMode::Pin6,
                b"999999",
                &mut guard,
                &intent,
            )
            .unwrap();
            // Wrong PIN fails confirmation check on initiator side
            assert!(matches!(
                init.process_offer(&offer),
                Err(PairingError::ConfirmMismatch)
            ));
            // Second attempt on the SAME PIN generation is rejected before rotating!
            assert!(matches!(
                PairingAcceptor::accept_intent(
                    mac_id.clone(),
                    mac_prof.clone(),
                    PairingMode::Pin6,
                    b"999999",
                    &mut guard,
                    &intent,
                ),
                Err(PairingError::CredentialConsumed)
            ));
            guard.record_failure();
            assert_eq!(guard.failures(), attempt + 1);
        }

        assert!(guard.is_locked_out());
        assert!(matches!(
            guard.issue_new_credential(),
            Err(PairingError::LockedOut)
        ));
    }
}
