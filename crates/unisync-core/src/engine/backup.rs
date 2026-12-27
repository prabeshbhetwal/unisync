use std::collections::{BTreeMap, HashMap};
use std::io::Read;

use unisync_protocol::{
    validate_clipboard_relative_path, FileEntry, PasteRecord, PasteType, SharingScope, SpaceId,
};

use crate::backup::{
    export_encrypted_backup, import_encrypted_backup, BackupArchive, BackupBlob, BackupOutcome,
    BackupSkippedItem, DEFAULT_BACKUP_PAYLOAD_LIMIT, MAX_BACKUP_ATTACHMENT_BYTES,
};
use crate::storage::BackupRestoreRow;

use super::{now_unix_ms, EngineError, UniSyncEngine, SPILLED_MANIFEST_MIME};

fn missing_attachment() -> EngineError {
    EngineError::State("backup attachment is missing or has changed; download or restore its original bytes and try again".into())
}

fn skipped(item: &PasteRecord, reason: &'static str) -> BackupSkippedItem {
    BackupSkippedItem {
        item_id: item.id,
        file_name: item
            .representations
            .iter()
            .filter_map(|rep| rep.blob_ref.as_ref())
            .find_map(|blob| {
                blob.file_name.clone().or_else(|| {
                    blob.file_manifest
                        .first()
                        .map(|file| file.relative_path.clone())
                })
            }),
        reason,
    }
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
        let result = self.export_backup_with_report(passphrase, DEFAULT_BACKUP_PAYLOAD_LIMIT)?;
        if !result.skipped.is_empty() {
            tracing::warn!(
                skipped = result.skipped.len(),
                "clipboard backup omitted unavailable or oversized clips"
            );
        }
        Ok(result.value)
    }

    /// Keeps the clean-up from removing files a backup or restore is using.
    /// A clean-up that is already running gets up to 5 seconds to end.
    fn read_files_after_cleanup(&self) -> Result<tokio::sync::RwLockReadGuard<'_, ()>, EngineError> {
        for _ in 0..200 {
            if let Ok(guard) = self.blob_lifecycle.try_read() {
                return Ok(guard);
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        Err(EngineError::State("clipboard cleanup is running; try again in a moment".into()))
    }

    pub fn export_backup_with_report(
        &self,
        passphrase: &str,
        limit: u64,
    ) -> Result<BackupOutcome<Vec<u8>>, EngineError> {
        let _guard = self.read_files_after_cleanup()?;
        let mut items = Vec::new();
        let mut routes = BTreeMap::new();
        let mut payloads: HashMap<[u8; 32], Vec<u8>> = HashMap::new();
        let mut omitted = Vec::new();
        // Reserve space for the archive envelope. Budget each record and its
        // deduplicated attachments before opening an in-place file.
        let mut remaining = limit.saturating_sub(1024);
        let mut candidates = self.storage.backup_items()?;
        candidates.sort_by_key(|(record, _, _)| record.primary_type.is_media_or_file());
        for (record, space, scope) in candidates {
            let mut encoded = Vec::new();
            ciborium::into_writer(&record, &mut encoded)
                .map_err(|error| EngineError::State(error.to_string()))?;
            let mut item_remaining = remaining;
            let mut staged: HashMap<[u8; 32], Vec<u8>> = HashMap::new();
            let mut over_limit = false;
            let accounting = (|| {
                item_remaining = item_remaining
                    .checked_sub(encoded.len() as u64 + 128)
                    .ok_or_else(|| {
                        over_limit = true;
                        missing_attachment()
                    })?;
                let mut load = |hash: &[u8; 32], size: u64, manifest: bool| {
                    if size > MAX_BACKUP_ATTACHMENT_BYTES {
                        over_limit = true;
                        return Err(missing_attachment());
                    }
                    let bytes = if let Some(bytes) = payloads.get(hash) {
                        bytes
                    } else {
                        match staged.entry(*hash) {
                            std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
                            std::collections::hash_map::Entry::Vacant(entry) => {
                                item_remaining = item_remaining
                                    .checked_sub(size.saturating_add(128))
                                    .ok_or_else(|| {
                                        over_limit = true;
                                        missing_attachment()
                                    })?;
                                entry.insert(self.read_backup_attachment(hash, size)?)
                            }
                        }
                    };
                    if bytes.len() as u64 != size {
                        return Err(missing_attachment());
                    }
                    if manifest {
                        decode_manifest(bytes)
                    } else {
                        Ok(Vec::new())
                    }
                };
                let hashes = attachments(&record, |hash, size| load(hash, size, true))?;
                for (hash, size) in hashes {
                    load(&hash, size, false)?;
                }
                Ok::<_, EngineError>(())
            })();
            if accounting.is_err() {
                omitted.push(skipped(
                    &record,
                    if over_limit {
                        "sizeLimit"
                    } else {
                        "attachmentUnavailable"
                    },
                ));
                continue;
            }
            remaining = item_remaining;
            payloads.extend(staged);
            routes.insert(record.id, (space, scope));
            items.push(record);
        }
        let blobs = payloads
            .into_iter()
            .map(|(blake3, bytes)| BackupBlob { blake3, bytes })
            .collect();
        let value = export_encrypted_backup(
            &BackupArchive {
                schema_version: 2,
                exported_at_ms: now_unix_ms(),
                items,
                blobs,
                routes,
            },
            passphrase,
        )?;
        Ok(BackupOutcome {
            value,
            skipped: omitted,
        })
    }

    pub fn import_backup(&self, sealed: &[u8], passphrase: &str) -> Result<usize, EngineError> {
        let result = self.import_backup_with_report(sealed, passphrase)?;
        if !result.skipped.is_empty() {
            tracing::warn!(
                skipped = result.skipped.len(),
                "clipboard restore omitted clips with unavailable attachments"
            );
        }
        Ok(result.value)
    }

    pub fn import_backup_with_report(
        &self,
        sealed: &[u8],
        passphrase: &str,
    ) -> Result<BackupOutcome<usize>, EngineError> {
        let _guard = self.read_files_after_cleanup()?;
        let archive = import_encrypted_backup(sealed, passphrase)?;
        let legacy = archive.schema_version == 1;
        let payloads: HashMap<_, _> = archive
            .blobs
            .iter()
            .map(|blob| (blob.blake3, blob.bytes.as_slice()))
            .collect();
        let mut records = Vec::with_capacity(archive.items.len());
        let mut omitted = Vec::new();
        let mut required_payloads = std::collections::HashSet::new();
        for mut record in archive.items.into_iter().rev() {
            let source_id = record.id;
            let (space, scope) = archive
                .routes
                .get(&record.id)
                .copied()
                .unwrap_or((SpaceId::Personal, SharingScope::Local));
            let hashes = attachments(&record, |hash, _| {
                decode_manifest(payloads.get(hash).ok_or_else(missing_attachment)?)
            });
            let Ok(hashes) = hashes else {
                omitted.push(skipped(&record, "attachmentUnavailable"));
                continue;
            };
            if hashes.iter().any(|(hash, size)| {
                payloads
                    .get(hash)
                    .is_none_or(|bytes| bytes.len() as u64 != *size)
            }) {
                omitted.push(skipped(&record, "attachmentUnavailable"));
                continue;
            }
            required_payloads.extend(hashes.iter().map(|(hash, _)| *hash));
            let hlc = self.clock.tick();
            record.id = uuid::Uuid::now_v7();
            record.origin_device_id = self.device_id();
            record.created_hlc = hlc;
            record.updated_hlc = hlc;
            record.relay_seen = vec![self.device_id()];
            let original_expiry = record.expires_at_ms.take();
            if let Some(otp) = record.otp_info.as_mut() {
                otp.badge_expires_at_ms = otp.badge_expires_at_ms.or(original_expiry);
            }
            record.is_deleted = false;
            records.push(BackupRestoreRow {
                source_id,
                record,
                space,
                scope,
                hashes: hashes.into_iter().map(|(hash, _)| hash).collect(),
                legacy,
            });
        }
        for blob in &archive.blobs {
            if required_payloads.contains(&blob.blake3) {
                self.blob_store.put_bytes(&blob.bytes)?;
            }
        }
        records.sort_by_key(|row| row.record.primary_type.is_media_or_file());
        let (value, out_of_space) = self.storage.restore_backup_rows(&records)?;
        for row in records
            .iter()
            .filter(|row| out_of_space.contains(&row.source_id))
        {
            omitted.push(BackupSkippedItem {
                item_id: row.source_id,
                ..skipped(&row.record, "storageLimit")
            });
        }
        Ok(BackupOutcome {
            value,
            skipped: omitted,
        })
    }
}
