use std::collections::{BTreeMap, HashMap};
use std::io::Read;

use unisync_protocol::{
    validate_clipboard_relative_path, FileEntry, PasteRecord, PasteType, SharingScope, SpaceId,
};

use crate::backup::{export_encrypted_backup, import_encrypted_backup, BackupArchive, BackupBlob};
use crate::storage::BackupRestoreRow;

use super::{now_unix_ms, EngineError, UniSyncEngine, SPILLED_MANIFEST_MIME};

fn missing_attachment() -> EngineError {
    EngineError::State("backup attachment is missing or has changed; download or restore its original bytes and try again".into())
}

/// A file bundle hash identifies its manifest; only the manifest itself and
/// the component files have payloads that must be backed up.
fn attachments(
    item: &PasteRecord,
    mut read_manifest: impl FnMut(&[u8; 32], u64) -> Result<Vec<FileEntry>, EngineError>,
) -> Result<Vec<([u8; 32], u64)>, EngineError> {
    let mut required = Vec::new();
    let spilled = item
        .representations
        .iter()
        .any(|rep| rep.mime_type == SPILLED_MANIFEST_MIME);
    for rep in &item.representations {
        let Some(blob) = &rep.blob_ref else { continue };
        let entries = if rep.mime_type == SPILLED_MANIFEST_MIME {
            required.push((blob.blob_hash, blob.total_size_bytes));
            read_manifest(&blob.blob_hash, blob.total_size_bytes)?
        } else if !blob.file_manifest.is_empty() {
            blob.file_manifest.clone()
        } else {
            if !spilled || rep.rep_type != PasteType::File {
                required.push((blob.blob_hash, blob.total_size_bytes));
            }
            continue;
        };
        for entry in entries {
            validate_clipboard_relative_path(&entry.relative_path).map_err(EngineError::State)?;
            if !entry.is_dir {
                required.push((entry.blake3, entry.size_bytes));
            }
        }
    }
    Ok(required)
}

fn decode_manifest(bytes: &[u8]) -> Result<Vec<FileEntry>, EngineError> {
    ciborium::from_reader(bytes)
        .map_err(|_| EngineError::State("invalid backup file manifest".into()))
}

impl UniSyncEngine {
    fn read_backup_attachment(&self, hash: &[u8; 32], size: u64) -> Result<Vec<u8>, EngineError> {
        if let Ok(bytes) = self.blob_store.get_bytes_bounded(hash, size) {
            if bytes.len() as u64 == size {
                return Ok(bytes);
            }
        }
        for path in self.storage.local_ref_paths(hash)? {
            let mut bytes = Vec::new();
            if std::fs::File::open(path)
                .and_then(|file| file.take(size.saturating_add(1)).read_to_end(&mut bytes))
                .is_ok()
                && bytes.len() as u64 == size
                && blake3::hash(&bytes).as_bytes() == hash
            {
                return Ok(bytes);
            }
        }
        Err(missing_attachment())
    }

    pub fn export_backup(&self, passphrase: &str) -> Result<Vec<u8>, EngineError> {
        let _guard = self.blob_lifecycle.try_read().map_err(|_| {
            EngineError::State("clipboard cleanup is running; retry the backup".into())
        })?;
        let mut items = Vec::new();
        let mut routes = BTreeMap::new();
        let mut payloads = HashMap::new();
        for (record, space, scope) in self.storage.backup_items()? {
            let hashes = attachments(&record, |hash, size| {
                let bytes = self.read_backup_attachment(hash, size)?;
                let entries = decode_manifest(&bytes)?;
                payloads.insert(*hash, bytes);
                Ok(entries)
            })?;
            for (hash, size) in hashes {
                if let std::collections::hash_map::Entry::Vacant(entry) = payloads.entry(hash) {
                    entry.insert(self.read_backup_attachment(&hash, size)?);
                }
            }
            routes.insert(record.id, (space, scope));
            items.push(record);
        }
        let blobs = payloads
            .into_iter()
            .map(|(blake3, bytes)| BackupBlob { blake3, bytes })
            .collect();
        Ok(export_encrypted_backup(
            &BackupArchive {
                schema_version: 2,
                exported_at_ms: now_unix_ms(),
                items,
                blobs,
                routes,
            },
            passphrase,
        )?)
    }

    pub fn import_backup(&self, sealed: &[u8], passphrase: &str) -> Result<usize, EngineError> {
        let _guard = self.blob_lifecycle.try_read().map_err(|_| {
            EngineError::State("clipboard cleanup is running; retry the restore".into())
        })?;
        let archive = import_encrypted_backup(sealed, passphrase)?;
        let payloads: HashMap<_, _> = archive
            .blobs
            .iter()
            .map(|blob| (blob.blake3, blob.bytes.as_slice()))
            .collect();
        let mut records = Vec::with_capacity(archive.items.len());
        for mut record in archive.items.into_iter().rev() {
            let source_id = record.id;
            let (space, scope) = archive
                .routes
                .get(&record.id)
                .copied()
                .unwrap_or((SpaceId::Personal, SharingScope::Local));
            let hashes = attachments(&record, |hash, _| {
                decode_manifest(payloads.get(hash).ok_or_else(missing_attachment)?)
            })?;
            for (hash, size) in &hashes {
                if !payloads
                    .get(hash)
                    .is_some_and(|bytes| bytes.len() as u64 == *size)
                {
                    return Err(missing_attachment());
                }
            }
            let hlc = self.clock.tick();
            record.id = uuid::Uuid::now_v7();
            record.origin_device_id = self.device_id();
            record.created_hlc = hlc;
            record.updated_hlc = hlc;
            record.relay_seen = vec![self.device_id()];
            record.expires_at_ms = None;
            record.is_deleted = false;
            records.push(BackupRestoreRow {
                source_id,
                record,
                space,
                scope,
                hashes: hashes.into_iter().map(|(hash, _)| hash).collect(),
            });
        }
        for blob in &archive.blobs {
            self.blob_store.put_bytes(&blob.bytes)?;
        }
        Ok(self.storage.restore_backup_rows(&records)?)
    }
}
