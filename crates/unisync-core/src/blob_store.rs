use crate::crypto::{hkdf_sha256_32, xchacha_open, xchacha_seal, CryptoError};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;
use thiserror::Error;
use unisync_protocol::{DEFAULT_LOCAL_REF_THRESHOLD_BYTES, FILE_CHUNK_SIZE};

pub(crate) const MAX_MEMORY_BLOB_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Debug, Error)]
pub enum BlobError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("crypto error: {0}")]
    Crypto(#[from] CryptoError),
    #[error("blob not found: {0}")]
    NotFound(String),
    #[error("BLAKE3 hash mismatch: expected {expected}, actual {actual}")]
    HashMismatch { expected: String, actual: String },
    #[error("chunk out of range")]
    OutOfRange,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct VerifiedSource {
    hash: [u8; 32],
    size: u64,
    modified: SystemTime,
}

/// Encrypted-at-rest local blob store with 1 MiB chunked streaming and BLAKE3 verification.
///
/// Local files larger than 32 MiB (`DEFAULT_LOCAL_REF_THRESHOLD_BYTES`) can be referenced
/// in place without copying them into UniSync's cache; smaller files and images are sealed
/// with `XChaCha20-Poly1305` on disk using keys derived from `blob_master_key`.
#[derive(Debug, Clone)]
pub struct BlobStore {
    root: PathBuf,
    master_key: [u8; 32],
    ref_threshold: u64,
    verified_refs: Arc<Mutex<HashMap<PathBuf, VerifiedSource>>>,
}

impl BlobStore {
    pub fn new(root: impl AsRef<Path>, master_key: [u8; 32]) -> Result<Self, BlobError> {
        let root = root.as_ref().to_path_buf();
        fs::create_dir_all(&root)?;
        Ok(Self {
            verified_refs: Default::default(),
            root,
            master_key,
            ref_threshold: DEFAULT_LOCAL_REF_THRESHOLD_BYTES,
        })
    }

    pub fn with_ref_threshold(mut self, threshold: u64) -> Self {
        self.ref_threshold = threshold;
        self
    }

    pub fn ref_threshold(&self) -> u64 {
        self.ref_threshold
    }

    fn blob_path(&self, hash: &[u8; 32]) -> PathBuf {
        let hex_hash = hex::encode(hash);
        self.root.join(&hex_hash[..2]).join(format!("{hex_hash}.enc"))
    }

    fn derive_blob_key(&self, hash: &[u8; 32]) -> Result<[u8; 32], BlobError> {
        Ok(hkdf_sha256_32(hash, &self.master_key, b"unisync-local-blob-v1")?)
    }

    /// Encrypts and writes raw bytes into the content-addressed blob cache, returning its BLAKE3 hash.
    pub fn put_bytes(&self, plaintext: &[u8]) -> Result<[u8; 32], BlobError> {
        let hash = *blake3::hash(plaintext).as_bytes();
        let path = self.blob_path(&hash);
        if path.exists() {
            return Ok(hash);
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let key = self.derive_blob_key(&hash)?;
        let (nonce, ct) = xchacha_seal(&key, &hash, plaintext)?;

        let tmp = path.with_extension(uuid::Uuid::new_v4().to_string());
        let mut f = File::create(&tmp)?;
        // Format: 24-byte nonce || ciphertext
        f.write_all(&nonce)?;
        f.write_all(&ct)?;
        f.sync_all()?;
        fs::rename(&tmp, &path)?;
        Ok(hash)
    }

    /// Reads and decrypts a stored blob, verifying its BLAKE3 digest.
    pub fn get_bytes(&self, hash: &[u8; 32]) -> Result<Vec<u8>, BlobError> {
        self.get_bytes_bounded(hash, u64::MAX)
    }

    pub(crate) fn get_bytes_bounded(&self, hash: &[u8;32], max_plain: u64) -> Result<Vec<u8>, BlobError> {
        let path = self.blob_path(hash);
        if !path.exists() {
            return Err(BlobError::NotFound(hex::encode(hash)));
        }
        let mut raw = Vec::new();
        let limit = max_plain.saturating_add(40);
        File::open(&path)?.take(limit.saturating_add(1)).read_to_end(&mut raw)?;
        if raw.len() as u64 > limit {
            return Err(BlobError::OutOfRange);
        }
        if raw.len() < 24 + 16 {
            return Err(BlobError::Crypto(CryptoError::DecryptFailed));
        }
        let mut nonce = [0u8; 24];
        nonce.copy_from_slice(&raw[..24]);
        let key = self.derive_blob_key(hash)?;
        let plain = xchacha_open(&key, &nonce, hash, &raw[24..])?;
        let actual = *blake3::hash(&plain).as_bytes();
        if actual != *hash {
            return Err(BlobError::HashMismatch {
                expected: hex::encode(hash),
                actual: hex::encode(actual),
            });
        }
        Ok(plain)
    }

    /// Checks whether a blob exists in the encrypted local cache.
    pub fn has_blob(&self, hash: &[u8; 32]) -> bool {
        self.blob_path(hash).exists()
    }

    /// Deletes a blob from the encrypted local cache (no-op if already absent).
    pub fn delete_blob(&self, hash: &[u8; 32]) -> Result<(), BlobError> {
        let path = self.blob_path(hash);
        if path.exists() {
            fs::remove_file(path)?;
        }
        Ok(())
    }

    /// Computes streaming BLAKE3 digest and byte size of a local file without loading it all into RAM.
    pub fn hash_local_file(path: impl AsRef<Path>) -> Result<([u8; 32], u64), BlobError> {
        let mut f = File::open(path)?;
        let mut hasher = blake3::Hasher::new();
        let mut buf = vec![0u8; 256 * 1024];
        let mut total = 0u64;
        loop {
            let n = f.read(&mut buf)?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
            total += n as u64;
        }
        Ok((*hasher.finalize().as_bytes(), total))
    }

    /// Ingests a local file:
    /// - If `size <= ref_threshold` (default 32 MiB), copies into encrypted cache and returns `(hash, size, None)`.
    /// - If `size > ref_threshold`, hashes in place and returns `(hash, size, Some(canonical_path))` (zero disk duplication).
    pub fn ingest_local_file(
        &self,
        path: impl AsRef<Path>,
    ) -> Result<([u8; 32], u64, Option<PathBuf>), BlobError> {
        let path = path.as_ref();
        let before = fs::metadata(path)?;
        let (hash, size) = Self::hash_local_file(path)?;
        if size > self.ref_threshold {
            let canonical = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
            if let Ok(modified) = before.modified() {
                let after = fs::metadata(&canonical)?;
                if after.modified()? == modified && before.len() == size && after.len() == size {
                    self.verified_refs.lock().expect("verified refs").insert(
                        canonical.clone(),
                        VerifiedSource {
                            hash,
                            size,
                            modified,
                        },
                    );
                }
            }
            Ok((hash, size, Some(canonical)))
        } else {
            let mut bytes = Vec::new();
            File::open(path)?
                .take(self.ref_threshold.saturating_add(1))
                .read_to_end(&mut bytes)?;
            if bytes.len() as u64 > self.ref_threshold {
                return Err(BlobError::OutOfRange);
            }
            let stored_hash = self.put_bytes(&bytes)?;
            Ok((stored_hash, bytes.len() as u64, None))
        }
    }

    /// Reads a 1 MiB-aligned chunk either from an in-place referenced file or from the encrypted cache.
    pub fn read_chunk(
        &self,
        hash: &[u8; 32],
        local_ref_path: Option<&Path>,
        offset: u64,
        length: u32,
    ) -> Result<(Vec<u8>, u64, bool), BlobError> {
        let req_len = (length as usize).min(FILE_CHUNK_SIZE);

        if let Some(ref_path) = local_ref_path {
            if ref_path.exists() {
                let mut f = File::open(ref_path)?;
                let meta = f.metadata()?;
                let total_size = meta.len();
                let stamp = VerifiedSource {
                    hash: *hash,
                    size: total_size,
                    modified: meta.modified()?,
                };
                if self
                    .verified_refs
                    .lock()
                    .expect("verified refs")
                    .get(ref_path)
                    != Some(&stamp)
                {
                    let mut hasher = blake3::Hasher::new();
                    std::io::copy(&mut f, &mut hasher)?;
                    let actual = hasher.finalize();
                    if actual.as_bytes() != hash {
                        return Err(BlobError::HashMismatch {
                            expected: hex::encode(hash),
                            actual: actual.to_hex().to_string(),
                        });
                    }
                    self.verified_refs
                        .lock()
                        .expect("verified refs")
                        .insert(ref_path.to_owned(), stamp);
                }
                if offset > total_size {
                    return Err(BlobError::OutOfRange);
                }
                f.seek(SeekFrom::Start(offset))?;
                let to_read = (total_size - offset).min(req_len as u64) as usize;
                let mut buf = vec![0u8; to_read];
                f.read_exact(&mut buf)?;
                let eof = offset + (to_read as u64) >= total_size;
                return Ok((buf, total_size, eof));
            }
        }

        let plain = self.get_bytes_bounded(hash, MAX_MEMORY_BLOB_BYTES)?;
        let total_size = plain.len() as u64;
        if offset > total_size {
            return Err(BlobError::OutOfRange);
        }
        let start = offset as usize;
        let end = (start + req_len).min(plain.len());
        let eof = end >= plain.len();
        Ok((plain[start..end].to_vec(), total_size, eof))
    }

    /// Stages a verified blob to a temporary local path (for handing to OS `NSPasteboard` / `CF_HDROP`
    /// during lazy file paste) after verifying its BLAKE3 hash.
    pub fn materialize_to_path(
        &self,
        hash: &[u8; 32],
        dest_path: impl AsRef<Path>,
    ) -> Result<PathBuf, BlobError> {
        self.materialize_checked(hash, None, dest_path.as_ref())
    }

    pub fn materialize_sized(
        &self,
        hash: &[u8; 32],
        size: u64,
        dest: &Path,
    ) -> Result<PathBuf, BlobError> {
        self.materialize_checked(hash, Some(size), dest)
    }

    fn materialize_checked(
        &self,
        hash: &[u8; 32],
        size: Option<u64>,
        dest: &Path,
    ) -> Result<PathBuf, BlobError> {
        let plain = self.get_bytes_bounded(hash, size.unwrap_or(u64::MAX))?;
        if size.is_some_and(|n| n != plain.len() as u64) {
            return Err(BlobError::OutOfRange);
        }
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp = dest.with_extension(uuid::Uuid::new_v4().to_string());
        fs::write(&tmp, &plain)?;
        fs::rename(&tmp, dest)?;
        Ok(dest.to_path_buf())
    }
}

/// Streaming chunk assembler that verifies the final BLAKE3 hash before committing to `BlobStore`
/// or a target output file.
pub struct ChunkAssembler {
    expected_hash: [u8; 32],
    expected_size: u64,
    written: u64,
    hasher: blake3::Hasher,
    buffer: Vec<u8>,
}

impl ChunkAssembler {
    pub fn new(expected_hash: [u8; 32], expected_size: u64) -> Self {
        Self {
            expected_hash,
            expected_size,
            written: 0,
            hasher: blake3::Hasher::new(),
            buffer: Vec::with_capacity(expected_size.min(16 * 1024 * 1024) as usize),
        }
    }

    pub fn push_chunk(&mut self, offset: u64, data: &[u8]) -> Result<(), BlobError> {
        if offset != self.written || data.len() as u64 > self.expected_size - self.written {
            return Err(BlobError::OutOfRange);
        }
        self.hasher.update(data);
        self.buffer.extend_from_slice(data);
        self.written += data.len() as u64;
        Ok(())
    }

    pub fn finalize_and_verify(self) -> Result<Vec<u8>, BlobError> {
        if self.written != self.expected_size {
            return Err(BlobError::OutOfRange);
        }
        let actual = *self.hasher.finalize().as_bytes();
        if actual != self.expected_hash {
            return Err(BlobError::HashMismatch {
                expected: hex::encode(self.expected_hash),
                actual: hex::encode(actual),
            });
        }
        Ok(self.buffer)
    }
}

/// Constant-RAM streaming chunk assembler that writes chunks directly to a temporary file on disk
/// and atomically commits to `dest_path` ONLY after verifying the full BLAKE3-256 digest.
/// Supports unlimited file sizes (multi-GB+) without holding the payload in memory.
pub struct FileChunkAssembler {
    expected_hash: [u8; 32],
    expected_size: u64,
    written: u64,
    hasher: blake3::Hasher,
    tmp_path: PathBuf,
    dest_path: PathBuf,
    file: Option<File>,
}

impl FileChunkAssembler {
    pub fn new(
        expected_hash: [u8; 32],
        expected_size: u64,
        dest_path: impl AsRef<Path>,
    ) -> Result<Self, BlobError> {
        let dest = dest_path.as_ref().to_path_buf();
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp_path = dest.with_file_name(format!(".{}.unisync_part", uuid::Uuid::new_v4()));
        let file = File::create(&tmp_path)?;
        Ok(Self {
            expected_hash,
            expected_size,
            written: 0,
            hasher: blake3::Hasher::new(),
            tmp_path,
            dest_path: dest,
            file: Some(file),
        })
    }

    pub fn push_chunk(&mut self, offset: u64, data: &[u8]) -> Result<(), BlobError> {
        if offset != self.written || data.len() as u64 > self.expected_size - self.written {
            return Err(BlobError::OutOfRange);
        }
        self.hasher.update(data);
        if let Some(f) = self.file.as_mut() {
            f.write_all(data)?;
        }
        self.written += data.len() as u64;
        Ok(())
    }

    pub fn finalize_and_verify(mut self) -> Result<PathBuf, BlobError> {
        if let Some(f) = self.file.take() {
            f.sync_all()?;
        }
        if self.written != self.expected_size {
            let _ = fs::remove_file(&self.tmp_path);
            return Err(BlobError::OutOfRange);
        }
        let actual = *self.hasher.finalize().as_bytes();
        if actual != self.expected_hash {
            let _ = fs::remove_file(&self.tmp_path);
            return Err(BlobError::HashMismatch {
                expected: hex::encode(self.expected_hash),
                actual: hex::encode(actual),
            });
        }
        fs::rename(&self.tmp_path, &self.dest_path)?;
        Ok(self.dest_path.clone())
    }
}

impl Drop for FileChunkAssembler {
    fn drop(&mut self) {
        self.file = None;
        let _ = fs::remove_file(&self.tmp_path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn blob_store_encrypts_at_rest_and_verifies_chunks() {
        let dir = tempdir().unwrap();
        let key = [0x55u8; 32];
        let store = BlobStore::new(dir.path().join("blobs"), key).unwrap();

        let payload = vec![0xAB; 2 * 1024 * 1024 + 123]; // > 2 MiB (3 chunks)
        let hash = store.put_bytes(&payload).unwrap();

        // Raw file on disk must NOT contain the plaintext bytes
        let disk_raw = fs::read(store.blob_path(&hash)).unwrap();
        assert!(!disk_raw.windows(64).any(|w| w == [0xAB; 64]));

        // Stream out in 1 MiB chunks and reassemble with BLAKE3 check
        let mut assembler = ChunkAssembler::new(hash, payload.len() as u64);
        let mut offset = 0u64;
        loop {
            let (chunk, total, eof) = store
                .read_chunk(&hash, None, offset, FILE_CHUNK_SIZE as u32)
                .unwrap();
            assert_eq!(total, payload.len() as u64);
            assembler.push_chunk(offset, &chunk).unwrap();
            offset += chunk.len() as u64;
            if eof {
                break;
            }
        }
        let rebuilt = assembler.finalize_and_verify().unwrap();
        assert_eq!(rebuilt, payload);
    }

    #[test]
    fn large_file_referenced_in_place_without_copy() {
        let dir = tempdir().unwrap();
        let store = BlobStore::new(dir.path().join("blobs"), [0x77; 32])
            .unwrap()
            .with_ref_threshold(1024); // 1 KiB threshold for test

        let big_file = dir.path().join("video.bin");
        let content = vec![0xCD; 4096];
        fs::write(&big_file, &content).unwrap();

        let (hash, size, ref_path) = store.ingest_local_file(&big_file).unwrap();
        assert_eq!(size, 4096);
        assert!(ref_path.is_some());
        assert!(!store.has_blob(&hash));

        let (chunk, total, eof) = store
            .read_chunk(&hash, ref_path.as_deref(), 0, 4096)
            .unwrap();
        assert_eq!(total, 4096);
        assert!(eof);
        assert_eq!(chunk, content);
    }
}
