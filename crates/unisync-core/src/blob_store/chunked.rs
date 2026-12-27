//! Large captured blobs have no original file to reference. Keep them sealed
//! at rest while allowing the existing wire protocol to serve one chunk at a time.
use super::*;

const MAGIC: &[u8; 16] = b"UniSyncChunksV2!";
const HEADER: u64 = 24;
const OVERHEAD: u64 = 24 + 16; // nonce + authentication tag
const CHUNK: u64 = FILE_CHUNK_SIZE as u64;

// The per-blob key already binds the content hash. Bind the version, total
// length and position too, so a truncated or reordered file fails closed.
fn aad(size: u64, index: u64) -> [u8; 32] {
    let mut bytes = [0; 32];
    bytes[..16].copy_from_slice(MAGIC);
    bytes[16..24].copy_from_slice(&size.to_le_bytes());
    bytes[24..].copy_from_slice(&index.to_le_bytes());
    bytes
}

pub(super) fn write(file: &mut File, key: &[u8; 32], bytes: &[u8]) -> Result<(), BlobError> {
    let size = bytes.len() as u64;
    file.write_all(MAGIC)?;
    file.write_all(&size.to_le_bytes())?;
    for (index, plain) in bytes.chunks(FILE_CHUNK_SIZE).enumerate() {
        let (nonce, sealed) = xchacha_seal(key, &aad(size, index as u64), plain)?;
        file.write_all(&nonce)?;
        file.write_all(&sealed)?;
    }
    Ok(())
}

pub(super) struct Reader {
    file: File,
    pub size: u64,
}

impl Reader {
    pub fn open(path: &Path) -> Result<Option<Self>, BlobError> {
        let mut file = match File::open(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            result => result?,
        };
        let mut header = [0u8; HEADER as usize];
        file.read_exact(&mut header)?;
        if &header[..16] != MAGIC {
            return Ok(None);
        }
        let size = u64::from_le_bytes(header[16..].try_into().unwrap());
        let expected = size.checked_add(HEADER + size.div_ceil(CHUNK) * OVERHEAD);
        if size == 0 || expected != Some(file.metadata()?.len()) {
            return Err(BlobError::OutOfRange);
        }
        Ok(Some(Self { file, size }))
    }

    pub fn read(
        &mut self,
        key: &[u8; 32],
        offset: u64,
        length: usize,
    ) -> Result<Vec<u8>, BlobError> {
        if offset > self.size {
            return Err(BlobError::OutOfRange);
        }
        let mut pos = offset;
        let end = offset.saturating_add(length as u64).min(self.size);
        let mut out = Vec::with_capacity((end - pos) as usize);
        while pos < end {
            let index = pos / CHUNK;
            let start = index * CHUNK;
            let len = (self.size - start).min(CHUNK) as usize;
            self.file
                .seek(SeekFrom::Start(HEADER + index * (CHUNK + OVERHEAD)))?;
            let mut nonce = [0; 24];
            self.file.read_exact(&mut nonce)?;
            let mut ciphertext = vec![0; len + 16];
            self.file.read_exact(&mut ciphertext)?;
            let plain = xchacha_open(key, &nonce, &aad(self.size, index), &ciphertext)?;
            let next = end.min(start + len as u64);
            out.extend_from_slice(&plain[(pos - start) as usize..(next - start) as usize]);
            pos = next;
        }
        Ok(out)
    }
}

/// Seals an incoming file one chunk at a time. Neither the whole file nor any
/// plaintext reaches memory or disk, and nothing is stored under its hash until
/// size and BLAKE3 digest match.
pub(crate) struct SealedWriter {
    store: BlobStore,
    hash: [u8; 32],
    size: u64,
    key: Zeroizing<[u8; 32]>,
    tmp: PathBuf,
    file: Option<File>,
    pending: Zeroizing<Vec<u8>>,
    received: u64,
    index: u64,
    hasher: blake3::Hasher,
}

impl BlobStore {
    pub(crate) fn sealed_writer(&self, hash: [u8; 32], size: u64) -> Result<SealedWriter, BlobError> {
        let path = self.blob_path(&hash);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp = path.with_extension(uuid::Uuid::new_v4().to_string());
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let key = self.derive_blob_key(&hash)?;
        let mut file = options.open(&tmp)?;
        let header = file.write_all(MAGIC).and_then(|()| file.write_all(&size.to_le_bytes()));
        let writer = SealedWriter {
            store: self.clone(),
            hash,
            size,
            key,
            tmp,
            file: Some(file),
            pending: Zeroizing::new(Vec::with_capacity(size.min(CHUNK) as usize)),
            received: 0,
            index: 0,
            hasher: blake3::Hasher::new(),
        };
        header?;
        Ok(writer)
    }
}

impl SealedWriter {
    pub fn push(&mut self, mut data: &[u8]) -> Result<(), BlobError> {
        if data.len() as u64 > self.size - self.received {
            return Err(BlobError::OutOfRange);
        }
        self.hasher.update(data);
        self.received += data.len() as u64;
        while !data.is_empty() {
            let take = data.len().min(FILE_CHUNK_SIZE - self.pending.len());
            self.pending.extend_from_slice(&data[..take]);
            data = &data[take..];
            if self.pending.len() == FILE_CHUNK_SIZE {
                self.seal_pending()?;
            }
        }
        Ok(())
    }

    fn seal_pending(&mut self) -> Result<(), BlobError> {
        let (nonce, sealed) = xchacha_seal(&self.key, &aad(self.size, self.index), &self.pending)?;
        let file = self.file.as_mut().ok_or(BlobError::OutOfRange)?;
        file.write_all(&nonce)?;
        file.write_all(&sealed)?;
        self.index += 1;
        self.pending.clear();
        Ok(())
    }

    pub fn finish(mut self) -> Result<(), BlobError> {
        if self.received != self.size {
            return Err(BlobError::OutOfRange);
        }
        let actual = *self.hasher.finalize().as_bytes();
        if actual != self.hash {
            return Err(BlobError::HashMismatch {
                expected: hex::encode(self.hash),
                actual: hex::encode(actual),
            });
        }
        if self.size == 0 {
            // The chunked format has no empty form.
            return self.store.put_bytes(&[]).map(drop);
        }
        if !self.pending.is_empty() {
            self.seal_pending()?;
        }
        if let Some(file) = self.file.take() {
            file.sync_all()?;
        }
        let path = self.store.blob_path(&self.hash);
        match fs::rename(&self.tmp, &path) {
            // Another writer, or a reader on Windows, already holds the same content.
            Err(_) if path.exists() => Ok(()),
            result => Ok(result?),
        }
    }
}

impl Drop for SealedWriter {
    fn drop(&mut self) {
        self.file = None;
        let _ = fs::remove_file(&self.tmp);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sealed_writer_stores_only_a_complete_matching_file() {
        let dir = tempfile::tempdir().unwrap();
        let store = BlobStore::new(dir.path(), [7; 32]).unwrap();
        let files = || {
            fs::read_dir(dir.path()).unwrap()
                .flat_map(|d| fs::read_dir(d.unwrap().path()).unwrap()).count()
        };
        for size in [0, 1, FILE_CHUNK_SIZE, 2 * FILE_CHUNK_SIZE + 3] {
            let bytes: Vec<u8> = (0..size).map(|i| (i % 251) as u8).collect();
            let hash = *blake3::hash(&bytes).as_bytes();
            let mut writer = store.sealed_writer(hash, size as u64).unwrap();
            for part in bytes.chunks(300_000) {
                writer.push(part).unwrap();
            }
            assert!(!store.has_blob(&hash));
            writer.finish().unwrap();
            assert_eq!(store.get_bytes(&hash).unwrap(), bytes);
        }
        let stored = files();
        let hash = *blake3::hash(b"expected").as_bytes();
        let mut wrong = store.sealed_writer(hash, 8).unwrap();
        wrong.push(b"imposter").unwrap();
        assert!(wrong.push(b"!").is_err());
        assert!(wrong.finish().is_err());
        let mut short = store.sealed_writer(hash, 8).unwrap();
        short.push(b"expect").unwrap();
        assert!(short.finish().is_err());
        assert!(!store.has_blob(&hash));
        assert_eq!(files(), stored, "no partial file remains");
    }

    #[test]
    fn sealed_chunks_are_seekable_bounded_and_authenticated() {
        let dir = tempfile::tempdir().unwrap();
        let store = BlobStore::new(dir.path(), [7; 32])
            .unwrap()
            .with_ref_threshold(1024);
        let bytes = vec![42; FILE_CHUNK_SIZE + 3];
        let hash = store.put_bytes(&bytes).unwrap();
        assert_eq!(
            store.read_chunk(&hash, None, CHUNK - 2, 8).unwrap(),
            (vec![42; 5], CHUNK + 3, true)
        );
        assert!(store.get_bytes_bounded(&hash, CHUNK).is_err());
        assert_eq!(store.get_bytes(&hash).unwrap(), bytes);
        let dest = dir.path().join("copy");
        store.materialize_sized(&hash, CHUNK + 3, &dest).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), bytes);

        let path = store.blob_path(&hash);
        let mut disk = fs::read(&path).unwrap();
        assert!(!disk.windows(64).any(|window| window == [42; 64]));
        *disk.last_mut().unwrap() ^= 1;
        fs::write(path, disk).unwrap();
        assert!(store.read_chunk(&hash, None, CHUNK, 3).is_err());
        assert!(store.materialize_sized(&hash, CHUNK + 3, &dest).is_err());
        assert_eq!(fs::read(dest).unwrap(), bytes);
    }
}
