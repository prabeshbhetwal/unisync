use crate::crypto::{xchacha_open, xchacha_seal, CryptoError};
use argon2::{Algorithm, Argon2, Params, Version};
use rand::rngs::OsRng;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use unisync_protocol::{PasteRecord, SharingScope, SpaceId};
use zeroize::Zeroizing;

/// Magic header for encrypted UniSync backup files (`.unisync-backup`).
pub const BACKUP_MAGIC: &[u8; 8] = b"UNISYNC1";

pub const DEFAULT_BACKUP_PAYLOAD_LIMIT: u64 = u64::MAX;
pub(crate) const MAX_BACKUP_ATTACHMENT_BYTES: u64 = 32 * 1024 * 1024;

/// One clip omitted from an otherwise usable export or restore.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupSkippedItem {
    pub item_id: uuid::Uuid,
    pub file_name: Option<String>,
    pub reason: &'static str,
}

#[derive(Debug)]
pub struct BackupOutcome<T> {
    pub value: T,
    pub skipped: Vec<BackupSkippedItem>,
}

#[derive(Debug, Error)]
pub enum BackupError {
    #[error("invalid backup magic or truncated header")]
    InvalidFormat,
    #[error("key derivation failed: {0}")]
    Kdf(String),
    #[error("crypto error (wrong passphrase or corrupted backup): {0}")]
    Crypto(#[from] CryptoError),
    #[error("serialization error: {0}")]
    Serialization(String),
    #[error("unsafe file path inside archive: {0}")]
    UnsafePath(String),
}

/// Binary blob bundled inside an encrypted backup archive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupBlob {
    pub blake3: [u8; 32],
    #[serde(with = "compact_bytes")]
    pub bytes: Vec<u8>,
}

mod compact_bytes {
    use serde::de::{SeqAccess, Visitor};
    use serde::{Deserializer, Serializer};

    pub(super) fn serialize<S: Serializer>(bytes: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_bytes(bytes)
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<u8>, D::Error> {
        struct BackupBytes;
        impl<'de> Visitor<'de> for BackupBytes {
            type Value = Vec<u8>;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("backup attachment bytes")
            }

            fn visit_byte_buf<E: serde::de::Error>(self, bytes: Vec<u8>) -> Result<Self::Value, E> {
                Ok(bytes)
            }

            fn visit_bytes<E: serde::de::Error>(self, bytes: &[u8]) -> Result<Self::Value, E> {
                Ok(bytes.to_vec())
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut sequence: A) -> Result<Self::Value, A::Error> {
                // Backups from older builds stored one CBOR integer per byte.
                let mut bytes = Vec::new();
                while let Some(byte) = sequence.next_element()? {
                    bytes.push(byte);
                }
                Ok(bytes)
            }
        }
        deserializer.deserialize_byte_buf(BackupBytes)
    }
}

/// Plaintext payload sealed inside `.unisync-backup`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupArchive {
    pub schema_version: u32,
    pub exported_at_ms: u64,
    pub items: Vec<PasteRecord>,
    pub blobs: Vec<BackupBlob>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub routes: std::collections::BTreeMap<uuid::Uuid, (SpaceId, SharingScope)>,
}

fn derive_backup_key(
    passphrase: &str,
    salt: &[u8; 16],
) -> Result<Zeroizing<[u8; 32]>, BackupError> {
    // OWASP-aligned Argon2id parameters (64 MiB, 3 iterations, 1 lane) — fast (~120 ms) yet strong.
    let params = Params::new(64 * 1024, 3, 1, Some(32))
        .map_err(|e| BackupError::Kdf(e.to_string()))?;
    let argon2 = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
    let mut key = Zeroizing::new([0u8; 32]);
    argon2
        .hash_password_into(passphrase.as_bytes(), salt, key.as_mut())
        .map_err(|e| BackupError::Kdf(e.to_string()))?;
    Ok(key)
}

/// Exports clipboard history + blobs into an Argon2id + XChaCha20-Poly1305 authenticated binary blob.
/// Layout: `MAGIC (8 B) || SALT (16 B) || NONCE (24 B) || CIPHERTEXT`.
pub fn export_encrypted_backup(
    archive: &BackupArchive,
    passphrase: &str,
) -> Result<Vec<u8>, BackupError> {
    for item in &archive.items {
        item.validate_file_paths().map_err(BackupError::UnsafePath)?;
    }

    let mut salt = [0u8; 16];
    OsRng.fill_bytes(&mut salt);
    let key = derive_backup_key(passphrase, &salt)?;

    let mut plain = Zeroizing::new(Vec::new());
    ciborium::into_writer(archive, &mut *plain)
        .map_err(|e| BackupError::Serialization(e.to_string()))?;

    let mut aad = Vec::with_capacity(8 + 16);
    aad.extend_from_slice(BACKUP_MAGIC);
    aad.extend_from_slice(&salt);

    let (nonce, ct) = xchacha_seal(&key, &aad, &plain)?;
    let mut out = Vec::with_capacity(8 + 16 + 24 + ct.len());
    out.extend_from_slice(BACKUP_MAGIC);
    out.extend_from_slice(&salt);
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&ct);
    Ok(out)
}

/// Decrypts, authenticates, and path-validates an encrypted `.unisync-backup` archive.
pub fn import_encrypted_backup(
    data: &[u8],
    passphrase: &str,
) -> Result<BackupArchive, BackupError> {
    if data.len() < 8 + 16 + 24 + 16 || &data[..8] != BACKUP_MAGIC {
        return Err(BackupError::InvalidFormat);
    }
    let mut salt = [0u8; 16];
    salt.copy_from_slice(&data[8..24]);
    let mut nonce = [0u8; 24];
    nonce.copy_from_slice(&data[24..48]);
    let ct = &data[48..];

    let key = derive_backup_key(passphrase, &salt)?;
    let mut aad = Vec::with_capacity(8 + 16);
    aad.extend_from_slice(BACKUP_MAGIC);
    aad.extend_from_slice(&salt);

    let plain = Zeroizing::new(xchacha_open(&key, &nonce, &aad, ct)?);
    let archive: BackupArchive = ciborium::from_reader(plain.as_slice())
        .map_err(|e| BackupError::Serialization(e.to_string()))?;

    if !matches!(archive.schema_version, 1 | 2) {
        return Err(BackupError::InvalidFormat);
    }

    // Validate all item paths and blob BLAKE3 digests
    for item in &archive.items {
        item.validate_file_paths().map_err(BackupError::UnsafePath)?;
    }
    for blob in &archive.blobs {
        let actual = *blake3::hash(&blob.bytes).as_bytes();
        if actual != blob.blake3 {
            return Err(BackupError::Crypto(CryptoError::DecryptFailed));
        }
    }
    Ok(archive)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attachment_decoder_accepts_legacy_integer_arrays() {
        #[derive(Serialize)]
        struct LegacyBlob {
            blake3: [u8; 32],
            bytes: Vec<u8>,
        }
        let bytes = vec![16, 150, 255];
        let legacy = LegacyBlob { blake3: *blake3::hash(&bytes).as_bytes(), bytes };
        let mut encoded = Vec::new();
        ciborium::into_writer(&legacy, &mut encoded).unwrap();
        let decoded: BackupBlob = ciborium::from_reader(encoded.as_slice()).unwrap();
        assert_eq!(decoded.bytes, legacy.bytes);
    }

    #[test]
    fn encrypted_backup_roundtrip_and_wrong_passphrase() {
        let bytes = b"hello encrypted backup blob".to_vec();
        let archive = BackupArchive {
            schema_version: 1,
            exported_at_ms: 1_733_500_000_000,
            items: vec![],
            routes: Default::default(),
            blobs: vec![BackupBlob {
                blake3: *blake3::hash(&bytes).as_bytes(),
                bytes,
            }],
        };
        let sealed = export_encrypted_backup(&archive, "correct-horse-battery-staple").unwrap();
        let restored = import_encrypted_backup(&sealed, "correct-horse-battery-staple").unwrap();
        assert_eq!(restored, archive);

        assert!(import_encrypted_backup(&sealed, "wrong-passphrase").is_err());
    }
}
