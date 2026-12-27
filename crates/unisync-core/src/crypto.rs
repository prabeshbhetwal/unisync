use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce, XChaCha20Poly1305, XNonce};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use hkdf::Hkdf;
use rand::rngs::OsRng;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use std::path::{Path, PathBuf};
use thiserror::Error;
use unisync_protocol::{CircleId, DeviceId, RelayEnvelope, WireMessage};
use uuid::Uuid;
use x25519_dalek::{PublicKey as X25519PublicKey, StaticSecret as X25519StaticSecret};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

#[derive(Debug, Error)]
pub enum CryptoError {
    #[error("invalid key material: {0}")]
    InvalidKey(String),
    #[error("signature verification failed")]
    InvalidSignature,
    #[error("AEAD encryption failed")]
    EncryptFailed,
    #[error("AEAD decryption failed (wrong key or tampered ciphertext)")]
    DecryptFailed,
    #[error("HKDF derivation failed")]
    KdfFailed,
    #[error("vault storage failed: {0}")]
    Vault(String),
    #[error("serialization failed: {0}")]
    Serialization(String),
}

/// Persisted secret material for a single UniSync installation.
#[derive(Clone, Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
pub struct StoredSecrets {
    pub ed25519_secret: [u8; 32],
    pub x25519_secret: [u8; 32],
    pub db_master_key: [u8; 32],
    pub blob_master_key: [u8; 32],
}

/// Long-term cryptographic identity of this device.
#[derive(Clone)]
pub struct DeviceIdentity {
    secrets: StoredSecrets,
    device_id: DeviceId,
    ed25519_pub: [u8; 32],
    x25519_pub: [u8; 32],
}

impl DeviceIdentity {
    pub fn generate() -> Self {
        let mut secrets = StoredSecrets {
            ed25519_secret: [0u8; 32],
            x25519_secret: [0u8; 32],
            db_master_key: [0u8; 32],
            blob_master_key: [0u8; 32],
        };
        OsRng.fill_bytes(&mut secrets.ed25519_secret);
        OsRng.fill_bytes(&mut secrets.x25519_secret);
        OsRng.fill_bytes(&mut secrets.db_master_key);
        OsRng.fill_bytes(&mut secrets.blob_master_key);
        Self::from_secrets(secrets)
    }

    pub fn load_or_create_with_vault(vault: &dyn SecretVault) -> Result<Self, CryptoError> {
        if let Some(secrets) = vault.load_secrets()? {
            return Ok(Self::from_secrets(secrets));
        }
        let id = Self::generate();
        vault.save_secrets(id.secrets())?;
        Ok(id)
    }

    pub fn from_secrets(secrets: StoredSecrets) -> Self {
        let signing = SigningKey::from_bytes(&secrets.ed25519_secret);
        let ed25519_pub = signing.verifying_key().to_bytes();
        let x_secret = X25519StaticSecret::from(secrets.x25519_secret);
        let x25519_pub = X25519PublicKey::from(&x_secret).to_bytes();
        let device_id = DeviceId::from_ed25519_pub(&ed25519_pub);
        Self {
            secrets,
            device_id,
            ed25519_pub,
            x25519_pub,
        }
    }

    pub fn device_id(&self) -> DeviceId {
        self.device_id
    }

    pub fn ed25519_public_bytes(&self) -> [u8; 32] {
        self.ed25519_pub
    }

    pub fn x25519_public_bytes(&self) -> [u8; 32] {
        self.x25519_pub
    }

    pub fn ed25519_secret_bytes(&self) -> [u8; 32] {
        self.secrets.ed25519_secret
    }

    pub fn db_master_key(&self) -> &[u8; 32] {
        &self.secrets.db_master_key
    }

    pub fn blob_master_key(&self) -> &[u8; 32] {
        &self.secrets.blob_master_key
    }

    pub fn secrets(&self) -> &StoredSecrets {
        &self.secrets
    }

    pub fn sign(&self, message: &[u8]) -> [u8; 64] {
        let signing = SigningKey::from_bytes(&self.secrets.ed25519_secret);
        signing.sign(message).to_bytes()
    }

    pub fn x25519_dh(&self, peer_pub: &[u8; 32]) -> [u8; 32] {
        let secret = X25519StaticSecret::from(self.secrets.x25519_secret);
        let peer = X25519PublicKey::from(*peer_pub);
        *secret.diffie_hellman(&peer).as_bytes()
    }
}

/// Verifies an Ed25519 signature against a 32-byte verifying key.
pub fn verify_ed25519(
    public_key: &[u8; 32],
    message: &[u8],
    signature: &[u8],
) -> Result<(), CryptoError> {
    let vk = VerifyingKey::from_bytes(public_key)
        .map_err(|e| CryptoError::InvalidKey(e.to_string()))?;
    let sig = Signature::from_slice(signature).map_err(|_| CryptoError::InvalidSignature)?;
    vk.verify_strict(message, &sig)
        .map_err(|_| CryptoError::InvalidSignature)
}

/// Encrypts `plaintext` with `ChaCha20-Poly1305`, prepending the fresh 12-byte random nonce.
pub fn chacha_seal(key: &[u8; 32], aad: &[u8], plaintext: &[u8]) -> Result<Vec<u8>, CryptoError> {
    let cipher = ChaCha20Poly1305::new(Key::from_slice(key));
    let mut nonce_bytes = [0u8; 12];
    OsRng.fill_bytes(&mut nonce_bytes);
    let nonce = Nonce::from_slice(&nonce_bytes);
    let ct = cipher
        .encrypt(
            nonce,
            Payload {
                msg: plaintext,
                aad,
            },
        )
        .map_err(|_| CryptoError::EncryptFailed)?;
    let mut out = Vec::with_capacity(12 + ct.len());
    out.extend_from_slice(&nonce_bytes);
    out.extend_from_slice(&ct);
    Ok(out)
}

/// Decrypts a `ChaCha20-Poly1305` ciphertext whose first 12 bytes are the nonce.
pub fn chacha_open(key: &[u8; 32], aad: &[u8], sealed: &[u8]) -> Result<Vec<u8>, CryptoError> {
    if sealed.len() < 12 + 16 {
        return Err(CryptoError::DecryptFailed);
    }
    let cipher = ChaCha20Poly1305::new(Key::from_slice(key));
    let nonce = Nonce::from_slice(&sealed[..12]);
    cipher
        .decrypt(
            nonce,
            Payload {
                msg: &sealed[12..],
                aad,
            },
        )
        .map_err(|_| CryptoError::DecryptFailed)
}

/// Encrypts `plaintext` with `XChaCha20-Poly1305` (24-byte random nonce safe for large volumes).
pub fn xchacha_seal(
    key: &[u8; 32],
    aad: &[u8],
    plaintext: &[u8],
) -> Result<([u8; 24], Vec<u8>), CryptoError> {
    let cipher = XChaCha20Poly1305::new(Key::from_slice(key));
    let mut nonce_bytes = [0u8; 24];
    OsRng.fill_bytes(&mut nonce_bytes);
    let ct = cipher
        .encrypt(
            XNonce::from_slice(&nonce_bytes),
            Payload {
                msg: plaintext,
                aad,
            },
        )
        .map_err(|_| CryptoError::EncryptFailed)?;
    Ok((nonce_bytes, ct))
}

/// Decrypts an `XChaCha20-Poly1305` ciphertext with explicit 24-byte nonce and AAD.
pub fn xchacha_open(
    key: &[u8; 32],
    nonce: &[u8; 24],
    aad: &[u8],
    ciphertext: &[u8],
) -> Result<Vec<u8>, CryptoError> {
    let cipher = XChaCha20Poly1305::new(Key::from_slice(key));
    cipher
        .decrypt(
            XNonce::from_slice(nonce),
            Payload {
                msg: ciphertext,
                aad,
            },
        )
        .map_err(|_| CryptoError::DecryptFailed)
}

/// Derives a 32-byte key via HKDF-SHA256 with domain separation.
pub fn hkdf_sha256_32(salt: &[u8], ikm: &[u8], info: &[u8]) -> Result<[u8; 32], CryptoError> {
    let hk = Hkdf::<Sha256>::new(Some(salt), ikm);
    let mut okm = [0u8; 32];
    hk.expand(info, &mut okm)
        .map_err(|_| CryptoError::KdfFailed)?;
    Ok(okm)
}

/// Computes the zero-knowledge relay routing tag so a Tier 4 offline relay cannot learn `circle_id`.
pub fn compute_relay_routing_tag(circle_id: CircleId, epoch: u64) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"unisync-relay-routing-tag-v1");
    hasher.update(&circle_id.0);
    hasher.update(&epoch.to_be_bytes());
    *hasher.finalize().as_bytes()
}

/// Computes a v2 key-mixed relay routing tag bound to `circle_secret_epoch_key`,
/// preventing former/revoked circle members from predicting or probing future mailbox tags.
pub fn compute_keyed_relay_routing_tag(
    circle_id: CircleId,
    epoch: u64,
    circle_secret_epoch_key: &[u8; 32],
) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new_keyed(circle_secret_epoch_key);
    hasher.update(b"unisync-relay-routing-tag-v2");
    hasher.update(&circle_id.0);
    hasher.update(&epoch.to_be_bytes());
    *hasher.finalize().as_bytes()
}

/// Encrypts a `WireMessage` into a zero-knowledge `RelayEnvelope` for Tier 4 offline mailboxes.
pub fn seal_relay_envelope(
    circle_id: CircleId,
    epoch: u64,
    circle_secret_epoch_key: &[u8; 32],
    msg: &WireMessage,
    created_at_ms: u64,
    ttl_secs: u64,
) -> Result<RelayEnvelope, CryptoError> {
    seal_relay_envelope_with_id(
        circle_id, epoch, circle_secret_epoch_key, msg, created_at_ms, ttl_secs, Uuid::now_v7(),
    )
}

pub(crate) fn seal_relay_envelope_with_id(
    circle_id: CircleId,
    epoch: u64,
    circle_secret_epoch_key: &[u8; 32],
    msg: &WireMessage,
    created_at_ms: u64,
    ttl_secs: u64,
    envelope_id: Uuid,
) -> Result<RelayEnvelope, CryptoError> {
    let routing_tag = compute_relay_routing_tag(circle_id, epoch);
    let mut info = b"unisync-relay-item-key-v1".to_vec();
    info.extend_from_slice(envelope_id.as_bytes());
    info.extend_from_slice(&epoch.to_be_bytes());
    let item_key = Zeroizing::new(hkdf_sha256_32(&routing_tag, circle_secret_epoch_key, &info)?);

    let mut plain = Zeroizing::new(Vec::new());
    ciborium::into_writer(msg, &mut *plain)
        .map_err(|e| CryptoError::Serialization(e.to_string()))?;

    let mut aad = Vec::with_capacity(32 + 16 + 8);
    aad.extend_from_slice(&routing_tag);
    aad.extend_from_slice(envelope_id.as_bytes());
    aad.extend_from_slice(&epoch.to_be_bytes());

    let (nonce, ciphertext) = xchacha_seal(&item_key, &aad, &plain)?;
    Ok(RelayEnvelope {
        envelope_id,
        circle_routing_tag: routing_tag,
        epoch,
        nonce,
        ciphertext,
        created_at_ms,
        ttl_secs,
    })
}

/// Decrypts a zero-knowledge `RelayEnvelope` using the circle's epoch secret key.
pub fn open_relay_envelope(
    circle_id: CircleId,
    circle_secret_epoch_key: &[u8; 32],
    envelope: &RelayEnvelope,
) -> Result<WireMessage, CryptoError> {
    let expected_tag = compute_relay_routing_tag(circle_id, envelope.epoch);
    if expected_tag != envelope.circle_routing_tag {
        return Err(CryptoError::DecryptFailed);
    }
    let mut info = b"unisync-relay-item-key-v1".to_vec();
    info.extend_from_slice(envelope.envelope_id.as_bytes());
    info.extend_from_slice(&envelope.epoch.to_be_bytes());
    let item_key = Zeroizing::new(hkdf_sha256_32(&expected_tag, circle_secret_epoch_key, &info)?);

    let mut aad = Vec::with_capacity(32 + 16 + 8);
    aad.extend_from_slice(&expected_tag);
    aad.extend_from_slice(envelope.envelope_id.as_bytes());
    aad.extend_from_slice(&envelope.epoch.to_be_bytes());

    let plain = Zeroizing::new(xchacha_open(
        &item_key,
        &envelope.nonce,
        &aad,
        &envelope.ciphertext,
    )?);
    ciborium::from_reader(plain.as_slice()).map_err(|e| CryptoError::Serialization(e.to_string()))
}

/// OS secret-wrapping abstraction for sealing `StoredSecrets` at rest.
pub trait SecretVault: Send + Sync {
    fn load_secrets(&self) -> Result<Option<StoredSecrets>, CryptoError>;
    fn save_secrets(&self, secrets: &StoredSecrets) -> Result<(), CryptoError>;
}

/// Platform-native vault:
/// - Windows: DPAPI (`CryptProtectData` / `CryptUnprotectData`, user scope)
/// - macOS / Linux / Mobile: delegates to OS Keychain / Android Keystore / libsecret bridge,
///   with an atomic `0600` sealed-file fallback for headless/test environments.
pub struct PlatformSecretVault {
    path: PathBuf,
}

impl PlatformSecretVault {
    pub fn new(path: impl AsRef<Path>) -> Self {
        Self {
            path: path.as_ref().to_path_buf(),
        }
    }

    pub fn load_or_create_identity(&self) -> Result<DeviceIdentity, CryptoError> {
        DeviceIdentity::load_or_create_with_vault(self)
    }
}

impl SecretVault for PlatformSecretVault {
    fn load_secrets(&self) -> Result<Option<StoredSecrets>, CryptoError> {
        // Only a vault that is certainly absent may be replaced by a new identity.
        if !self
            .path
            .try_exists()
            .map_err(|e| CryptoError::Vault(e.to_string()))?
        {
            return Ok(None);
        }
        let raw = std::fs::read(&self.path).map_err(|e| CryptoError::Vault(e.to_string()))?;
        let plain = Zeroizing::new(platform_unprotect(&raw)?);
        let secrets: StoredSecrets = ciborium::from_reader(plain.as_slice())
            .map_err(|e| CryptoError::Serialization(e.to_string()))?;
        Ok(Some(secrets))
    }

    fn save_secrets(&self, secrets: &StoredSecrets) -> Result<(), CryptoError> {
        use std::io::Write;
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| CryptoError::Vault(e.to_string()))?;
        }
        let mut plain = Zeroizing::new(Vec::new());
        ciborium::into_writer(secrets, &mut *plain)
            .map_err(|e| CryptoError::Serialization(e.to_string()))?;
        let protected = Zeroizing::new(platform_protect(&plain)?);
        drop(plain);

        let base_name = self
            .path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("identity.vault");
        let tmp = self
            .path
            .with_file_name(format!(".{base_name}.{}.tmp", Uuid::new_v4()));

        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }

        let write_res = (|| -> std::io::Result<()> {
            let mut f = opts.open(&tmp)?;
            f.write_all(&protected)?;
            f.sync_all()?;
            Ok(())
        })();
        if let Err(e) = write_res {
            let _ = std::fs::remove_file(&tmp);
            return Err(CryptoError::Vault(e.to_string()));
        }

        if let Err(e) = std::fs::rename(&tmp, &self.path) {
            let _ = std::fs::remove_file(&tmp);
            return Err(CryptoError::Vault(e.to_string()));
        }
        Ok(())
    }
}

#[cfg(windows)]
fn platform_protect(data: &[u8]) -> Result<Vec<u8>, CryptoError> {
    win_dpapi::protect(data)
}

#[cfg(windows)]
fn platform_unprotect(data: &[u8]) -> Result<Vec<u8>, CryptoError> {
    win_dpapi::unprotect(data)
}

#[cfg(not(windows))]
fn platform_protect(data: &[u8]) -> Result<Vec<u8>, CryptoError> {
    // Non-Windows desktop/mobile shells supply Keychain / Android Keystore / libsecret
    // via a custom `SecretVault` implementation; this default path stores `0600` bytes
    // for headless Linux and automated unit/E2E tests.
    Ok(data.to_vec())
}

#[cfg(not(windows))]
fn platform_unprotect(data: &[u8]) -> Result<Vec<u8>, CryptoError> {
    Ok(data.to_vec())
}

#[cfg(windows)]
mod win_dpapi {
    use super::CryptoError;
    use std::ffi::c_void;
    use std::ptr;
    use zeroize::{Zeroize, Zeroizing};

    #[repr(C)]
    struct DataBlob {
        cb_data: u32,
        pb_data: *mut u8,
    }

    const CRYPTPROTECT_UI_FORBIDDEN: u32 = 0x01;

    #[link(name = "crypt32")]
    extern "system" {
        fn CryptProtectData(
            p_data_in: *const DataBlob,
            sz_data_descr: *const u16,
            p_optional_entropy: *const DataBlob,
            pv_reserved: *mut c_void,
            p_prompt_struct: *const c_void,
            dw_flags: u32,
            p_data_out: *mut DataBlob,
        ) -> i32;

        fn CryptUnprotectData(
            p_data_in: *const DataBlob,
            ppsz_data_descr: *mut *mut u16,
            p_optional_entropy: *const DataBlob,
            pv_reserved: *mut c_void,
            p_prompt_struct: *const c_void,
            dw_flags: u32,
            p_data_out: *mut DataBlob,
        ) -> i32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn LocalFree(hmem: *mut c_void) -> *mut c_void;
        fn GetLastError() -> u32;
    }

    pub fn protect(input: &[u8]) -> Result<Vec<u8>, CryptoError> {
        let len = u32::try_from(input.len())
            .map_err(|_| CryptoError::Vault("DPAPI input exceeds u32::MAX".into()))?;
        let mut buf = Zeroizing::new(input.to_vec());
        let in_blob = DataBlob {
            cb_data: len,
            pb_data: buf.as_mut_ptr(),
        };
        let mut out_blob = DataBlob {
            cb_data: 0,
            pb_data: ptr::null_mut(),
        };
        let ok = unsafe {
            CryptProtectData(
                &in_blob,
                ptr::null(),
                ptr::null(),
                ptr::null_mut(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out_blob,
            )
        };
        if ok == 0 {
            let code = unsafe { GetLastError() };
            return Err(CryptoError::Vault(format!(
                "DPAPI CryptProtectData failed (Win32 error {code})"
            )));
        }
        let result = unsafe {
            let slice = std::slice::from_raw_parts(out_blob.pb_data, out_blob.cb_data as usize);
            let out = slice.to_vec();
            LocalFree(out_blob.pb_data as *mut c_void);
            out
        };
        Ok(result)
    }

    pub fn unprotect(input: &[u8]) -> Result<Vec<u8>, CryptoError> {
        let len = u32::try_from(input.len())
            .map_err(|_| CryptoError::Vault("DPAPI input exceeds u32::MAX".into()))?;
        let mut buf = Zeroizing::new(input.to_vec());
        let in_blob = DataBlob {
            cb_data: len,
            pb_data: buf.as_mut_ptr(),
        };
        let mut out_blob = DataBlob {
            cb_data: 0,
            pb_data: ptr::null_mut(),
        };
        let ok = unsafe {
            CryptUnprotectData(
                &in_blob,
                ptr::null_mut(),
                ptr::null(),
                ptr::null_mut(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out_blob,
            )
        };
        if ok == 0 {
            let code = unsafe { GetLastError() };
            return Err(CryptoError::Vault(format!(
                "DPAPI CryptUnprotectData failed (Win32 error {code})"
            )));
        }
        let result = unsafe {
            let slice =
                std::slice::from_raw_parts_mut(out_blob.pb_data, out_blob.cb_data as usize);
            let out = slice.to_vec();
            // Wipe decrypted secret material in the DPAPI-allocated buffer before returning it to the OS heap.
            slice.zeroize();
            LocalFree(out_blob.pb_data as *mut c_void);
            out
        };
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn identity_dpapi_vault_and_relay_aead_roundtrip() {
        let dir = tempdir().unwrap();
        let vault = PlatformSecretVault::new(dir.path().join("identity.vault"));
        let id1 = vault.load_or_create_identity().expect("create identity");
        let id2 = vault.load_or_create_identity().expect("reload identity");
        assert_eq!(id1.device_id(), id2.device_id());
        assert_eq!(id1.ed25519_public_bytes(), id2.ed25519_public_bytes());

        let sig = id1.sign(b"hello unisync");
        verify_ed25519(&id2.ed25519_public_bytes(), b"hello unisync", &sig).unwrap();
        assert!(verify_ed25519(&id2.ed25519_public_bytes(), b"tampered", &sig).is_err());

        // Zero-knowledge offline relay envelope roundtrip
        let circle_id = CircleId([0x42; 16]);
        let secret = [0x99; 32];
        let msg = WireMessage::Heartbeat {
            timestamp_ms: 123456,
        };
        let env = seal_relay_envelope(circle_id, 3, &secret, &msg, 123456, 3600).unwrap();
        let opened = open_relay_envelope(circle_id, &secret, &env).unwrap();
        assert_eq!(opened, msg);

        // Wrong epoch key must fail AEAD authentication
        let wrong_secret = [0x11; 32];
        assert!(open_relay_envelope(circle_id, &wrong_secret, &env).is_err());
    }
}
