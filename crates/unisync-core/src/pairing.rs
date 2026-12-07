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
    CircleId, DeviceId, DeviceProfile, EncryptedAcceptorBundle, EncryptedCommitBundle,
    EncryptedInitiatorBundle, PairingCommit, PairingIntent, PairingMessage, PairingMode,
    PairingOffer, PairingProof, PAIRING_CIPHERSUITE, PROTOCOL_VERSION,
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

#[derive(Clone, serde::Deserialize, serde::Serialize, zeroize::ZeroizeOnDrop)]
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
            confirms_commit: true,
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
        self.verify_commit(commit)
    }

    /// Non-consuming variant of [`finish_commit`] so a commit re-delivered over a different
    /// transport (direct QUIC vs iroh) can be verified idempotently.
    pub fn verify_commit(
        &self,
        commit: &PairingCommit,
    ) -> Result<(CircleManager, DeviceProfile), PairingError> {
        if commit.session_id != self.session_id {
            return Err(PairingError::SessionMismatch);
        }
        let keys = self
            .keys
            .as_ref()
            .ok_or_else(|| PairingError::Spake2("missing session keys".into()))?;
        let acceptor_profile = self
            .acceptor_profile
            .clone()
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
        let profile = self.verify_proof(proof, guard)?.profile;
        circle.add_member(&self.identity, profile.clone())?;
        guard.record_success();
        let commit = self.build_commit(circle)?;
        Ok((commit, profile))
    }

    /// Step 4a: verifies the initiator's key confirmation and encrypted identity proof.
    /// Records a guard failure on any mismatch.
    pub fn verify_proof(
        &self,
        proof: &PairingProof,
        guard: &mut PairingGuard,
    ) -> Result<EncryptedInitiatorBundle, PairingError> {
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
        Ok(bundle)
    }

    /// Step 4b: seals the (already durably persisted) circle snapshot for the initiator.
    pub fn build_commit(&self, circle: &CircleManager) -> Result<PairingCommit, PairingError> {
        let commit_bundle = EncryptedCommitBundle {
            circle_snapshot: circle.snapshot().clone(),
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

        Ok(PairingCommit {
            session_id: self.session_id,
            commit_receipt,
            encrypted_commit_bundle,
        })
    }
}

/// How long after credential expiry a committed session can still be replayed (commit lost).
pub const PAIRING_REPLAY_GRACE_MS: u64 = 120_000;

fn frame_digest<T: serde::Serialize>(value: &T) -> Result<[u8; 32], PairingError> {
    let mut buf = Vec::new();
    ciborium::into_writer(value, &mut buf).map_err(|e| PairingError::Serialization(e.to_string()))?;
    let mut out = [0u8; 32];
    out.copy_from_slice(&Sha256::digest(&buf));
    Ok(out)
}

#[derive(Clone, serde::Deserialize, serde::Serialize)]
enum AcceptorSessionState {
    Offered(PairingSessionKeys),
    Committed {
        proof_digest: [u8; 32],
        commit: PairingCommit,
        admission_epoch: u64,
        admission_hash: [u8; 32],
        join_tag: Option<[u8; 32]>,
        confirmed: bool,
        commit_keys: PairingSessionKeys,
    },
    Failed,
}

#[derive(Clone, serde::Deserialize, serde::Serialize)]
pub(crate) struct AcceptorSessionEntry {
    pub(crate) circle_id: CircleId,
    pub(crate) initiator: DeviceId,
    intent_digest: [u8; 32],
    pub(crate) expires_at_ms: u64,
    offer: PairingOffer,
    state: AcceptorSessionState,
}

impl AcceptorSessionEntry {
    pub(crate) fn create(
        circle_id: CircleId,
        expires_at_ms: u64,
        identity: &DeviceIdentity,
        profile: DeviceProfile,
        mode: PairingMode,
        secret: &[u8],
        guard: &mut PairingGuard,
        intent: &PairingIntent,
    ) -> Result<Self, PairingError> {
        let (acceptor, offer) =
            PairingAcceptor::accept_intent(identity.clone(), profile, mode, secret, guard, intent)?;
        Ok(Self {
            circle_id,
            initiator: intent.initiator_device_id,
            intent_digest: frame_digest(intent)?,
            expires_at_ms,
            offer,
            state: AcceptorSessionState::Offered(acceptor.keys),
        })
    }

    pub(crate) fn deadline(&self) -> u64 {
        match self.state {
            AcceptorSessionState::Offered(_) | AcceptorSessionState::Failed => self.expires_at_ms,
            AcceptorSessionState::Committed { .. } => {
                self.expires_at_ms.saturating_add(PAIRING_REPLAY_GRACE_MS)
            }
        }
    }

    pub(crate) fn is_current(&self, circle: &CircleManager) -> bool {
        if self.circle_id != circle.circle_id() {
            return false;
        }
        match &self.state {
            AcceptorSessionState::Committed {
                admission_epoch,
                admission_hash,
                ..
            } => {
                circle.contains_epoch(*admission_epoch, admission_hash)
                    && circle.is_active_member(&self.initiator)
                    && circle
                        .latest_admission(&self.initiator)
                        .is_some_and(|e| e.body.epoch == *admission_epoch)
            }
            AcceptorSessionState::Offered(_) => true,
            AcceptorSessionState::Failed => false,
        }
    }

    pub(crate) fn offer(
        &self,
        now: u64,
        circle: &CircleManager,
        intent: &PairingIntent,
    ) -> Result<PairingOffer, PairingError> {
        self.check_live(now, circle)?;
        if self.intent_digest != frame_digest(intent)? {
            return Err(PairingError::SessionMismatch);
        }
        Ok(self.offer.clone())
    }

    fn check_live(&self, now: u64, circle: &CircleManager) -> Result<(), PairingError> {
        if now >= self.deadline() || !self.is_current(circle) {
            return Err(PairingError::CredentialConsumed);
        }
        Ok(())
    }

    pub(crate) fn proof(
        &mut self,
        now: u64,
        identity: &DeviceIdentity,
        circle: &CircleManager,
        proof: &PairingProof,
        guard: &mut PairingGuard,
    ) -> Result<(PairingCommit, Option<(CircleManager, DeviceProfile)>), PairingError> {
        self.check_live(now, circle)?;
        let digest = frame_digest(proof)?;
        let keys = match &self.state {
            AcceptorSessionState::Committed {
                proof_digest,
                commit,
                ..
            } => {
                if *proof_digest != digest {
                    return Err(PairingError::SessionMismatch);
                }
                return Ok((commit.clone(), None));
            }
            AcceptorSessionState::Failed => return Err(PairingError::CredentialConsumed),
            AcceptorSessionState::Offered(keys) => keys.clone(),
        };
        let acceptor = PairingAcceptor {
            identity: identity.clone(),
            session_id: self.offer.session_id,
            initiator_device_id: self.initiator,
            keys,
        };
        let bundle = match acceptor.verify_proof(proof, guard) {
            Ok(bundle) => bundle,
            Err(e) => {
                self.state = AcceptorSessionState::Failed;
                return Err(e);
            }
        };
        let profile = bundle.profile;
        let previously_active = circle.is_active_member(&profile.device_id);
        let mut next = circle.clone();
        let admission = next.add_member(identity, profile.clone())?;
        let commit = acceptor.build_commit(&next)?;
        self.state = AcceptorSessionState::Committed {
            proof_digest: digest,
            commit: commit.clone(),
            admission_epoch: admission.body.epoch,
            admission_hash: admission
                .epoch_hash()
                .map_err(crate::circle::CircleError::from)?,
            join_tag: bundle.confirms_commit.then(|| joined_tag(&acceptor.keys)),
            confirmed: previously_active || !bundle.confirms_commit,
            commit_keys: acceptor.keys,
        };
        Ok((commit, Some((next, profile))))
    }

    pub(crate) fn rebind(
        &mut self,
        identity: &DeviceIdentity,
        circle: &CircleManager,
        epoch: &unisync_protocol::CircleEpoch,
    ) -> Result<(), PairingError> {
        if let AcceptorSessionState::Committed {
            commit,
            admission_epoch,
            admission_hash,
            commit_keys,
            ..
        } = &mut self.state
        {
            let acceptor = PairingAcceptor {
                identity: identity.clone(),
                session_id: self.offer.session_id,
                initiator_device_id: self.initiator,
                keys: commit_keys.clone(),
            };
            *commit = acceptor.build_commit(circle)?;
            *admission_epoch = epoch.body.epoch;
            *admission_hash = epoch
                .epoch_hash()
                .map_err(crate::circle::CircleError::from)?;
        }
        Ok(())
    }

    pub(crate) fn is_committed(&self) -> bool {
        matches!(self.state, AcceptorSessionState::Committed { .. })
    }

    pub(crate) fn awaiting_join(&self) -> bool {
        matches!(
            &self.state,
            AcceptorSessionState::Committed {
                confirmed: false,
                ..
            }
        )
    }

    pub(crate) fn failed(&self) -> bool {
        matches!(self.state, AcceptorSessionState::Failed)
    }

    pub(crate) fn confirm(&mut self, now: u64, circle: &CircleManager, tag: &[u8; 32]) -> bool {
        if self.check_live(now, circle).is_err() {
            return false;
        }
        if let AcceptorSessionState::Committed {
            join_tag,
            confirmed,
            ..
        } = &mut self.state
        {
            if join_tag.is_some_and(|expected| bool::from(expected.ct_eq(tag))) {
                *confirmed = true;
                return true;
            }
        }
        false
    }
}

fn joined_tag(keys: &PairingSessionKeys) -> [u8; 32] {
    hmac_tag(
        &keys.k_receipt,
        b"joined-durable-circle",
        &keys.transcript_hash,
    )
}

/// Initiator-side session that survives transport changes: the same `Intent` / `Proof`
/// frames are re-sent over every candidate (direct addresses, hostnames, iroh), so a lost
/// `Commit` is recovered from the acceptor's cache instead of burning a new credential.
pub struct PairingInitiatorSession {
    initiator: PairingInitiator,
    intent: PairingIntent,
    offer: Option<PairingOffer>,
    proof: Option<PairingProof>,
}

impl PairingInitiatorSession {
    pub fn start(
        identity: DeviceIdentity,
        profile: DeviceProfile,
        mode: PairingMode,
        secret_bytes: &[u8],
    ) -> Self {
        let (initiator, intent) = PairingInitiator::start(identity, profile, mode, secret_bytes);
        Self {
            initiator,
            intent,
            offer: None,
            proof: None,
        }
    }

    pub fn intent(&self) -> &PairingIntent {
        &self.intent
    }

    pub fn session_id(&self) -> [u8; 16] {
        self.intent.session_id
    }

    /// True once the acceptor has answered (its single credential attempt is consumed).
    pub fn credential_engaged(&self) -> bool {
        self.offer.is_some()
    }

    pub fn handle_offer(&mut self, offer: &PairingOffer) -> Result<PairingProof, PairingError> {
        if let Some(prev) = &self.offer {
            if prev == offer {
                return self
                    .proof
                    .clone()
                    .ok_or_else(|| PairingError::Spake2("missing cached proof".into()));
            }
            return Err(PairingError::IdentityMismatch(
                "acceptor answered the same session with a different offer".into(),
            ));
        }
        let proof = self.initiator.process_offer(offer)?;
        self.offer = Some(offer.clone());
        self.proof = Some(proof.clone());
        Ok(proof)
    }

    pub(crate) fn joined_message(&self) -> Result<PairingMessage, PairingError> {
        let keys = self
            .initiator
            .keys
            .as_ref()
            .ok_or(PairingError::SessionMismatch)?;
        Ok(PairingMessage::Joined {
            session_id: self.session_id(),
            tag: joined_tag(keys),
        })
    }

    pub fn handle_commit(
        &self,
        commit: &PairingCommit,
    ) -> Result<(CircleManager, DeviceProfile), PairingError> {
        if self.proof.is_none() {
            return Err(PairingError::Spake2("commit before proof".into()));
        }
        self.initiator.verify_commit(commit)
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

    const NOW: u64 = 1_000_000;
    const EXPIRES: u64 = NOW + 60_000;

    struct AcceptorSide {
        id: DeviceIdentity,
        prof: DeviceProfile,
        circle: CircleManager,
        guard: PairingGuard,
        entry: Option<AcceptorSessionEntry>,
        commits_signed: u32,
    }

    impl AcceptorSide {
        fn new() -> Self {
            let id = DeviceIdentity::generate();
            let prof = profile(&id, "PraBookPro", PlatformKind::MacOs);
            let circle = CircleManager::create(&id, prof.clone()).unwrap();
            let mut guard = PairingGuard::new();
            guard.issue_new_credential().unwrap();
            Self {
                id,
                prof,
                circle,
                guard,
                entry: None,
                commits_signed: 0,
            }
        }

        fn intent(
            &mut self,
            intent: &PairingIntent,
            pin: &[u8],
        ) -> Result<PairingOffer, PairingError> {
            if let Some(entry) = &self.entry {
                if entry.offer.session_id == intent.session_id {
                    return entry.offer(NOW, &self.circle, intent);
                }
            }
            let entry = AcceptorSessionEntry::create(
                self.circle.circle_id(),
                EXPIRES,
                &self.id,
                self.prof.clone(),
                PairingMode::Pin6,
                pin,
                &mut self.guard,
                intent,
            )?;
            let offer = entry.offer(NOW, &self.circle, intent)?;
            self.entry = Some(entry);
            Ok(offer)
        }

        fn proof(
            &mut self,
            proof: &PairingProof,
            fail_persist: bool,
        ) -> Result<ProofOutcome, PairingError> {
            let mut entry = self.entry.clone().ok_or(PairingError::SessionMismatch)?;
            let (commit, next) =
                match entry.proof(NOW, &self.id, &self.circle, proof, &mut self.guard) {
                    Ok(outcome) => outcome,
                    Err(e) => {
                        self.entry = Some(entry);
                        return Err(e);
                    }
                };
            if fail_persist {
                return Err(PairingError::Serialization("disk full".into()));
            }
            self.entry = Some(entry);
            let newly_joined = next.map(|(circle, profile)| {
                self.circle = circle;
                self.commits_signed += 1;
                profile
            });
            Ok(ProofOutcome {
                commit,
                newly_joined,
            })
        }
    }

    struct ProofOutcome {
        commit: PairingCommit,
        newly_joined: Option<DeviceProfile>,
    }

    #[test]
    fn lost_commit_is_recovered_over_another_transport_without_a_second_credential() {
        let mut acc = AcceptorSide::new();
        let win_id = DeviceIdentity::generate();
        let win_prof = profile(&win_id, "PrabeshPC", PlatformKind::Windows);
        let mut session =
            PairingInitiatorSession::start(win_id.clone(), win_prof, PairingMode::Pin6, b"123456");

        // Attempt 1 (direct QUIC): full handshake, but the Commit frame is lost.
        let offer = acc.intent(session.intent(), b"123456").unwrap();
        assert!(!session.credential_engaged());
        let proof = session.handle_offer(&offer).unwrap();
        assert!(session.credential_engaged());
        let first = acc.proof(&proof, false).unwrap();
        assert!(first.newly_joined.is_some());
        assert_eq!(acc.circle.current_epoch(), 1);

        // Attempt 2 (iroh): identical Intent -> cached Offer, credential NOT consumed again.
        let replay_offer = acc.intent(session.intent(), b"123456").unwrap();
        assert_eq!(replay_offer, offer);
        let replay_proof = session.handle_offer(&replay_offer).unwrap();
        assert_eq!(replay_proof, proof);
        let second = acc.proof(&replay_proof, false).unwrap();
        assert!(second.newly_joined.is_none(), "replay must not re-join");
        assert_eq!(second.commit, first.commit, "same commit bytes re-sent");
        assert_eq!(acc.commits_signed, 1, "no second epoch signed");
        assert_eq!(acc.circle.current_epoch(), 1);
        assert_eq!(acc.guard.failures(), 0);

        // Initiator verifies the recovered commit (idempotently, any number of times).
        let (joined, peer) = session.handle_commit(&second.commit).unwrap();
        let (joined_again, _) = session.handle_commit(&first.commit).unwrap();
        assert_eq!(peer.device_id, acc.id.device_id());
        assert_eq!(joined.circle_id(), acc.circle.circle_id());
        assert_eq!(joined.snapshot(), joined_again.snapshot());
        assert_eq!(joined.key_status(), crate::circle::KeyStatus::Current);

        // Single credential limit intact: a NEW session with the right PIN is refused.
        let fresh = PairingInitiatorSession::start(
            win_id.clone(),
            profile(&win_id, "PrabeshPC", PlatformKind::Windows),
            PairingMode::Pin6,
            b"123456",
        );
        assert!(matches!(
            acc.intent(fresh.intent(), b"123456"),
            Err(PairingError::CredentialConsumed)
        ));
        assert!(fresh.handle_commit(&first.commit).is_err());
    }

    #[test]
    fn tampered_replays_and_failed_sessions_are_rejected() {
        let mut acc = AcceptorSide::new();
        let win_id = DeviceIdentity::generate();
        let win_prof = profile(&win_id, "PrabeshPC", PlatformKind::Windows);
        let mut session =
            PairingInitiatorSession::start(win_id.clone(), win_prof, PairingMode::Pin6, b"000000");

        // Wrong PIN: acceptor's single attempt consumed, initiator fails confirmation.
        let offer = acc.intent(session.intent(), b"999999").unwrap();
        assert!(matches!(
            session.handle_offer(&offer),
            Err(PairingError::ConfirmMismatch)
        ));

        // Same session_id with altered content is a mismatch (no credential effect).
        let mut altered = session.intent().clone();
        altered.initiator_nonce[0] ^= 1;
        assert!(matches!(
            acc.intent(&altered, b"999999"),
            Err(PairingError::SessionMismatch)
        ));

        // A forged proof for the session marks it failed; later replays stay rejected.
        let forged = PairingProof {
            session_id: session.session_id(),
            confirm_initiator: [0u8; 32],
            encrypted_initiator_bundle: vec![1, 2, 3],
        };
        assert!(matches!(
            acc.proof(&forged, false),
            Err(PairingError::ConfirmMismatch)
        ));
        assert_eq!(acc.guard.failures(), 1);
        assert!(matches!(
            acc.intent(session.intent(), b"999999"),
            Err(PairingError::CredentialConsumed)
        ));
        assert!(matches!(
            acc.proof(&forged, false),
            Err(PairingError::CredentialConsumed)
        ));
        assert_eq!(acc.commits_signed, 0);

        assert_eq!(acc.entry.as_ref().unwrap().deadline(), EXPIRES);
    }

    #[test]
    fn persistence_failure_before_commit_allows_identical_retry_once() {
        let mut acc = AcceptorSide::new();
        let win_id = DeviceIdentity::generate();
        let mut session = PairingInitiatorSession::start(
            win_id.clone(),
            profile(&win_id, "PrabeshPC", PlatformKind::Windows),
            PairingMode::Pin6,
            b"424242",
        );
        let offer = acc.intent(session.intent(), b"424242").unwrap();
        let proof = session.handle_offer(&offer).unwrap();

        // Durable write fails: no commit is produced or acknowledged, nothing installed.
        assert!(acc.proof(&proof, true).is_err());
        assert_eq!(acc.circle.current_epoch(), 0);
        assert_eq!(acc.commits_signed, 0);

        // Identical retry succeeds exactly once; a further replay returns the cached commit.
        let ok = acc.proof(&proof, false).unwrap();
        assert!(ok.newly_joined.is_some());
        let again = acc.proof(&proof, false).unwrap();
        assert!(again.newly_joined.is_none());
        assert_eq!(acc.commits_signed, 1);
        assert_eq!(acc.circle.current_epoch(), 1);
        assert!(session.handle_commit(&ok.commit).is_ok());
    }
}
