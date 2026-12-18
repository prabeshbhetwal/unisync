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

#[cfg(test)]
mod tests {
    use super::*;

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
