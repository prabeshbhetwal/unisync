use crate::crypto::{hkdf_sha256_32, xchacha_open, xchacha_seal, CryptoError};
use std::collections::HashMap;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};
use thiserror::Error;
use unisync_protocol::{DEFAULT_LOCAL_REF_THRESHOLD_BYTES, FILE_CHUNK_SIZE};
use zeroize::Zeroizing;

mod chunked;

pub(crate) const MAX_MEMORY_BLOB_BYTES: u64 = 64 * 1024 * 1024;
const MAX_VERIFIED_REFS: usize = 512;
const MAX_READ_CACHE_ENTRIES: usize = 4;
const MAX_READ_CACHE_BYTES: usize = 64 * 1024 * 1024;
const READ_CACHE_TTL: Duration = Duration::from_secs(30);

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

struct CachedBlob {
    bytes: Arc<Vec<u8>>,
    cached_at: Instant,
    last_used: u64,
}

#[derive(Default)]
struct DecryptedBlobCache {
    entries: HashMap<[u8; 32], CachedBlob>,
    total_bytes: usize,
    clock: u64,
}

impl DecryptedBlobCache {
    fn prune_expired(&mut self, now: Instant) {
        let mut removed_bytes = 0usize;
        self.entries.retain(|_, entry| {
            let keep = now.saturating_duration_since(entry.cached_at) < READ_CACHE_TTL;
            if !keep {
                removed_bytes = removed_bytes.saturating_add(entry.bytes.len());
            }
            keep
        });
        self.total_bytes = self.total_bytes.saturating_sub(removed_bytes);
    }

    fn get(&mut self, hash: &[u8; 32]) -> Option<Arc<Vec<u8>>> {
        let now = Instant::now();
        self.prune_expired(now);
        let entry = self.entries.get_mut(hash)?;
        self.clock = self.clock.wrapping_add(1);
        entry.last_used = self.clock;
        Some(Arc::clone(&entry.bytes))
    }

    fn insert(&mut self, hash: [u8; 32], bytes: Arc<Vec<u8>>) {
        let size = bytes.len();
        if size > MAX_READ_CACHE_BYTES {
            return;
        }
        let now = Instant::now();
        self.prune_expired(now);
        if let Some(prev) = self.entries.remove(&hash) {
            self.total_bytes = self.total_bytes.saturating_sub(prev.bytes.len());
        }
        while self.entries.len() >= MAX_READ_CACHE_ENTRIES
            || self.total_bytes.saturating_add(size) > MAX_READ_CACHE_BYTES
        {
            let Some(victim) = self
                .entries
                .iter()
                .min_by_key(|(_, v)| v.last_used)
                .map(|(k, _)| *k)
            else {
                break;
            };
            if let Some(evicted) = self.entries.remove(&victim) {
                self.total_bytes = self.total_bytes.saturating_sub(evicted.bytes.len());
            }
        }
        self.clock = self.clock.wrapping_add(1);
        self.total_bytes = self.total_bytes.saturating_add(size);
        self.entries.insert(
            hash,
            CachedBlob {
                bytes,
                cached_at: now,
                last_used: self.clock,
            },
        );
    }

    fn remove(&mut self, hash: &[u8; 32]) {
        if let Some(prev) = self.entries.remove(hash) {
            self.total_bytes = self.total_bytes.saturating_sub(prev.bytes.len());
        }
    }
}

/// Encrypted-at-rest local blob store with 1 MiB chunked streaming and BLAKE3 verification.
///
/// Local files larger than 32 MiB (`DEFAULT_LOCAL_REF_THRESHOLD_BYTES`) can be referenced
/// in place without copying them into UniSync's cache; smaller files and images are sealed
/// with `XChaCha20-Poly1305` on disk using keys derived from `blob_master_key`.
#[derive(Clone)]
pub struct BlobStore {
    root: PathBuf,
    master_key: Zeroizing<[u8; 32]>,
    ref_threshold: u64,
    verified_refs: Arc<Mutex<HashMap<PathBuf, VerifiedSource>>>,
    read_cache: Arc<Mutex<DecryptedBlobCache>>,
}

impl fmt::Debug for BlobStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BlobStore")
            .field("root", &self.root)
            .field("master_key", &"<redacted>")
            .field("ref_threshold", &self.ref_threshold)
            .finish()
    }
}

impl BlobStore {
    pub fn new(root: impl AsRef<Path>, master_key: [u8; 32]) -> Result<Self, BlobError> {
        let root = root.as_ref().to_path_buf();
        fs::create_dir_all(&root)?;
        Ok(Self {
            verified_refs: Default::default(),
            read_cache: Default::default(),
            root,
            master_key: Zeroizing::new(master_key),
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

    fn derive_blob_key(&self, hash: &[u8; 32]) -> Result<Zeroizing<[u8; 32]>, BlobError> {
        Ok(Zeroizing::new(hkdf_sha256_32(
            hash,
            self.master_key.as_slice(),
            b"unisync-local-blob-v1",
        )?))
    }

    fn cache_verified_ref(&self, path: PathBuf, stamp: VerifiedSource) {
        let mut refs = self.verified_refs.lock().expect("verified refs");
        if !refs.contains_key(&path) && refs.len() >= MAX_VERIFIED_REFS {
            refs.clear();
        }
        refs.insert(path, stamp);
    }

    /// Encrypts and writes raw bytes into the content-addressed blob cache, returning its BLAKE3 hash.
    pub fn put_bytes(&self, plaintext: &[u8]) -> Result<[u8; 32], BlobError> {
        let hash = *blake3::hash(plaintext).as_bytes();
        let path = self.blob_path(&hash);
        let chunked = plaintext.len() as u64 > self.ref_threshold.min(DEFAULT_LOCAL_REF_THRESHOLD_BYTES);
        let existing_valid = if chunked {
            chunked::Reader::open(&path).is_ok_and(|reader| reader.is_some())
        } else {
            self.get_bytes_bounded(&hash, plaintext.len() as u64).is_ok()
        };
        if existing_valid {
            return Ok(hash);
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let key = self.derive_blob_key(&hash)?;
        let tmp = path.with_extension(uuid::Uuid::new_v4().to_string());
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let write_res = (|| -> Result<(), BlobError> {
            let mut f = opts.open(&tmp)?;
            if chunked {
                chunked::write(&mut f, &key, plaintext)?;
            } else {
                // Legacy format: 24-byte nonce || ciphertext
                let (nonce, ct) = xchacha_seal(&key, &hash, plaintext)?;
                f.write_all(&nonce)?;
                f.write_all(&ct)?;
            }
            f.sync_all()?;
            Ok(())
        })();
        if let Err(e) = write_res {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
        if let Err(e) = fs::rename(&tmp, &path) {
            let _ = fs::remove_file(&tmp);
            // Content-addressed: if a concurrent writer just committed the same BLAKE3 file, succeed.
            if self.get_bytes_bounded(&hash, plaintext.len() as u64).is_ok() {
                return Ok(hash);
            }
            return Err(BlobError::Io(e));
        }
        Ok(hash)
    }

    /// Reads and decrypts a stored blob, verifying its BLAKE3 digest.
    pub fn get_bytes(&self, hash: &[u8; 32]) -> Result<Vec<u8>, BlobError> {
        self.get_bytes_bounded(hash, u64::MAX)
    }

    pub(crate) fn get_bytes_bounded(
        &self,
        hash: &[u8; 32],
        max_plain: u64,
    ) -> Result<Vec<u8>, BlobError> {
        let path = self.blob_path(hash);
        if !path.exists() {
            return Err(BlobError::NotFound(hex::encode(hash)));
        }
        if let Some(mut reader) = chunked::Reader::open(&path)? {
            if reader.size > max_plain {
                return Err(BlobError::OutOfRange);
            }
            let key = self.derive_blob_key(hash)?;
            let mut out = Vec::new();
            while (out.len() as u64) < reader.size {
                out.extend(reader.read(&key, out.len() as u64, FILE_CHUNK_SIZE)?);
            }
            if blake3::hash(&out).as_bytes() != hash {
                return Err(BlobError::Crypto(CryptoError::DecryptFailed));
            }
            return Ok(out);
        }
        let mut raw = Vec::new();
        let limit = max_plain.saturating_add(40);
        File::open(&path)?
            .take(limit.saturating_add(1))
            .read_to_end(&mut raw)?;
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
        self.read_cache.lock().expect("blob read cache").remove(hash);
        let path = self.blob_path(hash);
        if path.exists() {
            fs::remove_file(path)?;
        }
        Ok(())
    }

    pub(crate) fn stale_blob_candidates(&self) -> Result<Vec<[u8; 32]>, BlobError> {
        let mut hashes = Vec::new();
        for shard in fs::read_dir(&self.root)? {
            let shard = shard?;
            if !shard.file_type()?.is_dir() {
                continue;
            }
            for entry in fs::read_dir(shard.path())? {
                let entry = entry?;
                if !entry.file_type()?.is_file() || !entry.metadata()?.modified()?.elapsed()
                    .is_ok_and(|age| age >= Duration::from_secs(3600))
                {
                    continue;
                }
                let path = entry.path();
                let Some(stem) = path.file_stem().and_then(|name| name.to_str()) else { continue };
                let mut hash = [0; 32];
                if hex::decode_to_slice(stem, &mut hash).is_err() {
                    continue;
                }
                if path == self.blob_path(&hash) {
                    hashes.push(hash);
                } else if path.extension().and_then(|ext| ext.to_str()).is_some_and(|ext| uuid::Uuid::parse_str(ext).is_ok()) {
                    fs::remove_file(path)?;
                }
            }
        }
        Ok(hashes)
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

    /// Ingests a local file in a single pass:
    /// - If `size <= ref_threshold` (default 32 MiB), copies into encrypted cache and returns `(hash, size, None)`.
    /// - If `size > ref_threshold`, hashes in place and returns `(hash, size, Some(canonical_path))` (zero disk duplication).
    pub fn ingest_local_file(
        &self,
        path: impl AsRef<Path>,
    ) -> Result<([u8; 32], u64, Option<PathBuf>), BlobError> {
        let path = path.as_ref();
        let before = fs::metadata(path)?;
        if before.len() <= self.ref_threshold {
            let mut bytes = Vec::with_capacity(before.len().min(4 * 1024 * 1024) as usize);
            File::open(path)?
                .take(self.ref_threshold.saturating_add(1))
                .read_to_end(&mut bytes)?;
            if bytes.len() as u64 <= self.ref_threshold {
                let stored_hash = self.put_bytes(&bytes)?;
                return Ok((stored_hash, bytes.len() as u64, None));
            }
            // File grew past `ref_threshold` concurrently; fall through to streaming in-place ref.
        }

        let (hash, size) = Self::hash_local_file(path)?;
        if size <= self.ref_threshold {
            let mut bytes = Vec::with_capacity(size as usize);
            File::open(path)?
                .take(self.ref_threshold.saturating_add(1))
                .read_to_end(&mut bytes)?;
            if bytes.len() as u64 > self.ref_threshold {
                return Err(BlobError::OutOfRange);
            }
            let stored_hash = self.put_bytes(&bytes)?;
            return Ok((stored_hash, bytes.len() as u64, None));
        }

        let canonical = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        if let Ok(modified) = before.modified() {
            let after = fs::metadata(&canonical)?;
            if after.modified()? == modified && before.len() == size && after.len() == size {
                self.cache_verified_ref(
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
                    self.cache_verified_ref(ref_path.to_owned(), stamp);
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

        if let Some(mut reader) = chunked::Reader::open(&self.blob_path(hash))? {
            let key = self.derive_blob_key(hash)?;
            let bytes = reader.read(&key, offset, req_len)?;
            let eof = offset + bytes.len() as u64 == reader.size;
            return Ok((bytes, reader.size, eof));
        }
        let cached = self.read_cache.lock().expect("blob read cache").get(hash);
        let plain = match cached {
            Some(bytes) => bytes,
            None => {
                let decrypted = Arc::new(self.get_bytes_bounded(hash, MAX_MEMORY_BLOB_BYTES)?);
                self.read_cache
                    .lock()
                    .expect("blob read cache")
                    .insert(*hash, Arc::clone(&decrypted));
                decrypted
            }
        };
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
        if let Some(mut reader) = chunked::Reader::open(&self.blob_path(hash))? {
            if size.is_some_and(|expected| reader.size != expected) {
                return Err(BlobError::OutOfRange);
            }
            let key = self.derive_blob_key(hash)?;
            let mut output = FileChunkAssembler::new(*hash, reader.size, dest)?;
            let mut offset = 0;
            while offset < reader.size {
                let chunk = reader.read(&key, offset, FILE_CHUNK_SIZE)?;
                output.push_chunk(offset, &chunk)?;
                offset += chunk.len() as u64;
            }
            return output.finalize_and_verify();
        }
        let plain = self.get_bytes_bounded(hash, size.unwrap_or(u64::MAX))?;
        if size.is_some_and(|n| n != plain.len() as u64) {
            return Err(BlobError::OutOfRange);
        }
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp = dest.with_extension(uuid::Uuid::new_v4().to_string());
        if let Err(e) = fs::write(&tmp, &plain) {
            let _ = fs::remove_file(&tmp);
            return Err(BlobError::Io(e));
        }
        if let Err(e) = fs::rename(&tmp, dest) {
            let _ = fs::remove_file(&tmp);
            return Err(BlobError::Io(e));
        }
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
    resumable: bool,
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
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let file = options.open(&tmp_path)?;
        Ok(Self {
            expected_hash,
            expected_size,
            written: 0,
            hasher: blake3::Hasher::new(),
            tmp_path,
            dest_path: dest,
            file: Some(file),
            resumable: false,
        })
    }

    pub(crate) fn resume(
        expected_hash: [u8; 32], expected_size: u64, dest_path: PathBuf, tmp_path: PathBuf,
    ) -> Result<Self, BlobError> {
        if let Some(parent) = dest_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&tmp_path)?;
        if file.metadata()?.len() > expected_size {
            file.set_len(0)?;
        }
        let mut hasher = blake3::Hasher::new();
        let written = std::io::copy(&mut file, &mut hasher)?;
        Ok(Self { expected_hash, expected_size, written, hasher, tmp_path, dest_path,
            file: Some(file), resumable: true })
    }

    pub(crate) fn written(&self) -> u64 {
        self.written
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
        if let Err(error) = fs::rename(&self.tmp_path, &self.dest_path) {
            if !self.resumable || error.kind() != std::io::ErrorKind::CrossesDevices {
                return Err(error.into());
            }
            let parent = self.dest_path.parent().unwrap_or_else(|| Path::new("."));
            let mut output = tempfile::NamedTempFile::new_in(parent)?;
            std::io::copy(&mut File::open(&self.tmp_path)?, output.as_file_mut())?;
            output.as_file().sync_all()?;
            output.persist(&self.dest_path).map_err(|error| error.error)?;
            fs::remove_file(&self.tmp_path)?;
        }
        Ok(self.dest_path.clone())
    }
}

impl Drop for FileChunkAssembler {
    fn drop(&mut self) {
        self.file = None;
        if !self.resumable {
            let _ = fs::remove_file(&self.tmp_path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn recapture_repairs_a_damaged_cached_blob() {
        let dir = tempdir().unwrap();
        let store = BlobStore::new(dir.path(), [3; 32]).unwrap();
        let bytes = b"synthetic image bytes";
        let hash = store.put_bytes(bytes).unwrap();
        fs::write(store.blob_path(&hash), b"incomplete cached copy").unwrap();
        assert!(store.get_bytes(&hash).is_err());
        assert_eq!(store.put_bytes(bytes).unwrap(), hash);
        assert_eq!(store.get_bytes(&hash).unwrap(), bytes);
    }

    #[test]
    fn interrupted_attachment_resume_verifies_the_prefix_and_tail() {
        let dir = tempdir().unwrap();
        let bytes = b"synthetic attachment";
        let hash = *blake3::hash(bytes).as_bytes();
        let partial = dir.path().join("download.part");
        let destination = dir.path().join("complete");
        let open = || FileChunkAssembler::resume(hash, bytes.len() as u64, destination.clone(), partial.clone()).unwrap();
        let mut first = open();
        first.push_chunk(0, &bytes[..8]).unwrap();
        drop(first);
        let mut second = open();
        assert_eq!(second.written(), 8);
        second.push_chunk(8, &bytes[8..]).unwrap();
        second.finalize_and_verify().unwrap();
        assert_eq!(fs::read(destination).unwrap(), bytes);
        assert!(!partial.exists());
    }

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
