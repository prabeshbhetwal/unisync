//! Mobile transport for the desktop .unisync format. Only ciphertext crosses the
//! file picker boundary. No caller-supplied paths, URIs or file descriptors.
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};
use unisync_core::{
    import_encrypted_backup, BackupArchive, ShelfSearchFilter, UniSyncEngine, BACKUP_MAGIC,
    SPILLED_MANIFEST_MIME,
};
use unisync_protocol::{validate_relative_path, FileEntry};
use uuid::Uuid;
use zeroize::Zeroizing;

// v1 holds the archive, serialized CBOR, and ciphertext in memory during export.
// Keep the limit on the Rust side as well as on the native streaming readers.
const MAX_BYTES: u64 = 64 * 1024 * 1024;
const MAX_MANIFEST_BYTES: u64 = 8 * 1024 * 1024;
const TOO_LARGE: &str = "This backup exceeds the 64 MiB mobile limit. Use UniSync desktop.";
const INVALID: &str = "Choose a valid UniSync vault backup.";
const STORAGE: &str = "Cannot access private backup storage. Check available space.";
const BUSY: &str = "Another backup operation is in progress.";
const LOCKED: &str = "Work Safe is on. Turn it off in Spaces to use a full vault backup.";
static ACTIVE: Mutex<()> = Mutex::new(());

pub(crate) async fn handle(
    engine: Arc<UniSyncEngine>,
    op: &str,
    mut args: Value,
) -> Result<Value, String> {
    let secret = match args.get_mut("passphrase").map(Value::take) {
        Some(Value::String(secret)) => Zeroizing::new(secret),
        _ => Zeroizing::default(),
    };
    let op = op.to_owned();
    tokio::task::spawn_blocking(move || {
        let _guard = match ACTIVE.try_lock() {
            Ok(guard) => guard,
            Err(std::sync::TryLockError::Poisoned(err)) => err.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => return Err(BUSY),
        };
        let dir = staging_dir(&engine)?;
        run(&engine, &dir, &op, &args, &secret)
    })
    .await
    .map_err(|_| "Backup operation interrupted.".to_owned())?
    .map_err(str::to_owned)
}

// Use a sibling of the runtime's private clipboard import directory, outside
// the directories published by FileProvider or scanned as incoming clips.
fn staging_dir(engine: &Arc<UniSyncEngine>) -> Result<PathBuf, &'static str> {
    let root = {
        let slot = crate::lock_slot();
        let runtime = slot
            .as_ref()
            .filter(|rt| Arc::ptr_eq(&rt.engine, engine))
            .ok_or(STORAGE)?;
        let imports = runtime.ios_clipboard_imports.as_ref();
        #[cfg(any(target_os = "android", test))]
        let imports = imports.or(runtime.clipboard_imports.as_ref());
        imports
            .and_then(|p| p.parent())
            .ok_or(STORAGE)?
            .join("vault-backup-staging")
    };
    fs::create_dir_all(&root).map_err(|_| STORAGE)?;
    if !root.symlink_metadata().map_err(|_| STORAGE)?.is_dir() {
        return Err(STORAGE);
    }
    // Native views normally delete their files immediately. Reap interrupted
    // picker sessions after a crash without disturbing another active window.
    for entry in fs::read_dir(&root).map_err(|_| STORAGE)?.flatten() {
        if entry.file_type().is_ok_and(|t| t.is_file())
            && entry.path().extension().is_some_and(|s| s == "unisync")
            && entry
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.elapsed().ok())
                .is_some_and(|age| age > Duration::from_secs(86400))
        {
            let _ = fs::remove_file(entry.path());
        }
    }
    Ok(root)
}

fn staged_path(dir: &Path, id: Uuid) -> PathBuf {
    dir.join(format!("UniSync-{id}.unisync"))
}

fn run(
    engine: &UniSyncEngine,
    dir: &Path,
    op: &str,
    args: &Value,
    passphrase: &str,
) -> Result<Value, &'static str> {
    // v1 backups span every Space, including the locked Personal history.
    if engine.get_spaces_state().work_safe {
        return Err(LOCKED);
    }
    if op == "prepare" {
        let id = Uuid::new_v4();
        return Ok(json!({"id": id, "path": staged_path(dir, id), "maxBytes": MAX_BYTES}));
    }
    // Never trim, normalize, or log the actual secret used by desktop.
    if passphrase.trim().is_empty() || passphrase.len() > 4096 {
        return Err("Enter a passphrase of up to 4096 bytes.");
    }
    match op {
        "export" => {
            check_export_size(engine)?;
            let sealed = engine
                .export_backup(passphrase)
                .map_err(|_| "Could not encrypt the vault.")?;
            if engine.get_spaces_state().work_safe {
                return Err(LOCKED);
            }
            let path = staged_path(dir, Uuid::new_v4());
            write_new(&path, &sealed)?;
            Ok(json!({"path": path, "bytes": sealed.len()}))
        }
        "restore" => {
            if args["confirmMerge"] != true {
                return Err("Confirm the merge before restoring.");
            }
            let id = args["id"]
                .as_str()
                .and_then(|s| Uuid::parse_str(s).ok())
                .ok_or(INVALID)?;
            let sealed = read_sealed(&staged_path(dir, id))?;
            // Check the immutable bytes before any put_bytes / insert_or_merge.
            // The engine's import API accepts only sealed bytes. Release the
            // preview before it reauthenticates and applies its merge rules.
            {
                let archive = import_encrypted_backup(&sealed, passphrase)
                    .map_err(|_| "Check the passphrase and backup file.")?;
                validate_archive(engine, &archive)?;
            }
            if engine.get_spaces_state().work_safe {
                return Err(LOCKED);
            }
            let imported = engine
                .import_backup(&sealed, passphrase)
                .map_err(|_| "Merge interrupted. Some clips may have been restored.")?;
            Ok(json!({"imported": imported}))
        }
        _ => Err("Unknown backup operation."),
    }
}

// Avoid asking the in-memory engine to collect an oversized local blob cache.
// Page through metadata only. The engine remains the sole archive producer.
fn check_export_size(engine: &UniSyncEngine) -> Result<(), &'static str> {
    let filter = ShelfSearchFilter {
        limit: 64,
        ..Default::default()
    };
    let mut cursor = None;
    let mut seen = HashSet::new();
    let mut bytes = 0u64;
    loop {
        let page = engine
            .storage()
            .search_items_page(&filter, cursor.as_ref(), false)
            .map_err(|_| STORAGE)?;
        for item in page.items {
            let spilled = item
                .representations
                .iter()
                .any(|r| r.mime_type == SPILLED_MANIFEST_MIME);
            for rep in &item.representations {
                if let Some(inline) = &rep.inline_data {
                    bytes = bytes.saturating_add(inline.len() as u64);
                }
                let Some(blob) = &rep.blob_ref else { continue };
                if let Some(thumbnail) = &blob.thumbnail_bytes {
                    bytes = bytes.saturating_add(thumbnail.len() as u64);
                }
                // A spilled bundle's primary hash is a manifest digest. Budget
                // its file bytes once, even if the children are not all cached.
                if seen.insert(blob.blob_hash)
                    && (spilled || engine.blob_store().has_blob(&blob.blob_hash))
                {
                    bytes = bytes.saturating_add(blob.total_size_bytes);
                }
                for entry in &blob.file_manifest {
                    if !entry.is_dir
                        && seen.insert(entry.blake3)
                        && engine.blob_store().has_blob(&entry.blake3)
                    {
                        bytes = bytes.saturating_add(entry.size_bytes);
                    }
                }
            }
            if bytes > MAX_BYTES {
                return Err(TOO_LARGE);
            }
        }
        cursor = page.next_cursor;
        if cursor.is_none() {
            return Ok(());
        }
    }
}

fn write_new(path: &Path, sealed: &[u8]) -> Result<(), &'static str> {
    if sealed.len() as u64 > MAX_BYTES {
        return Err(TOO_LARGE);
    }
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut output = options.open(path).map_err(|_| STORAGE)?;
    if output
        .write_all(sealed)
        .and_then(|_| output.sync_all())
        .is_err()
    {
        drop(output);
        let _ = fs::remove_file(path);
        return Err(STORAGE);
    }
    Ok(())
}

fn read_sealed(path: &Path) -> Result<Vec<u8>, &'static str> {
    let metadata = path.symlink_metadata().map_err(|_| STORAGE)?;
    if !metadata.is_file() || metadata.len() < 64 {
        return Err(INVALID);
    }
    if metadata.len() > MAX_BYTES {
        return Err(TOO_LARGE);
    }
    let mut sealed = Vec::with_capacity(metadata.len() as usize);
    File::open(path)
        .map_err(|_| STORAGE)?
        .take(MAX_BYTES + 1)
        .read_to_end(&mut sealed)
        .map_err(|_| STORAGE)?;
    if sealed.len() as u64 != metadata.len() || !sealed.starts_with(BACKUP_MAGIC) {
        return Err(INVALID);
    }
    Ok(sealed)
}

// Core authenticates the archive, verifies BLAKE3 digests and checks inline
// paths. Also check nested folder manifests before the engine indexes them.
fn validate_archive(engine: &UniSyncEngine, archive: &BackupArchive) -> Result<(), &'static str> {
    let blobs: HashMap<_, _> = archive
        .blobs
        .iter()
        .map(|b| (b.blake3, b.bytes.as_slice()))
        .collect();
    let mut ids = HashSet::new();
    let mut checked = HashSet::new();
    for item in &archive.items {
        if item.is_deleted || !ids.insert(item.id) {
            return Err(INVALID);
        }
        let mut found_manifest = false;
        for rep in &item.representations {
            if rep.mime_type != SPILLED_MANIFEST_MIME {
                continue;
            }
            let descriptor = rep.blob_ref.as_ref().ok_or(INVALID)?;
            if found_manifest || !(1..=MAX_MANIFEST_BYTES).contains(&descriptor.total_size_bytes) {
                return Err(INVALID);
            }
            found_manifest = true;
            // A desktop backup can legitimately omit an uncached attachment.
            // Check any local copy that import_backup would index in its place.
            let local;
            let bytes = if let Some(bytes) = blobs.get(&descriptor.blob_hash) {
                *bytes
            } else if engine.blob_store().has_blob(&descriptor.blob_hash) {
                local = engine
                    .read_local_blob(descriptor.blob_hash, descriptor.total_size_bytes)
                    .map_err(|_| INVALID)?
                    .ok_or(INVALID)?;
                local.as_slice()
            } else {
                continue;
            };
            if bytes.len() as u64 != descriptor.total_size_bytes {
                return Err(INVALID);
            }
            if checked.insert(descriptor.blob_hash) {
                let entries: Vec<FileEntry> = ciborium::from_reader(bytes).map_err(|_| INVALID)?;
                for entry in entries {
                    validate_relative_path(&entry.relative_path).map_err(|_| INVALID)?;
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;
    use unisync_core::{BackupBlob, ClipboardProbe, EngineConfig};
    use unisync_protocol::{PlatformKind, SpaceId};

    #[test]
    fn staging_refuses_overwrite_truncation_bad_magic_and_oversize() {
        let dir = tempdir().unwrap();
        let path = staged_path(dir.path(), Uuid::new_v4());
        write_new(&path, BACKUP_MAGIC).unwrap();
        assert!(write_new(&path, b"replacement").is_err());
        assert_eq!(fs::read(&path).unwrap(), BACKUP_MAGIC);
        assert_eq!(read_sealed(&path), Err(INVALID));
        fs::write(&path, [0; 128]).unwrap();
        assert_eq!(read_sealed(&path), Err(INVALID));
        OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_len(MAX_BYTES + 1)
            .unwrap();
        assert_eq!(read_sealed(&path), Err(TOO_LARGE));
    }

    async fn engine(dir: &Path) -> Arc<UniSyncEngine> {
        let mut cfg =
            EngineConfig::default_for(dir.to_owned(), "Backup test".into(), PlatformKind::Linux);
        cfg.bind_addr = "127.0.0.1:0".parse().unwrap();
        cfg.enable_mdns = false;
        cfg.enable_iroh = false;
        cfg.enable_clipboard_download_worker = false;
        UniSyncEngine::start(cfg).await.unwrap()
    }

    #[tokio::test]
    async fn mobile_backup_uses_desktop_format_and_requires_a_confirmed_merge() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        let src = engine(&root.join("source")).await;
        let dst = engine(&root.join("destination")).await;
        let source = root.join("fixture.txt");
        fs::write(&source, b"synthetic file").unwrap();
        let record = src
            .capture_local_files(vec![source], &ClipboardProbe::default())
            .await
            .unwrap()
            .unwrap();
        let local = dst
            .capture_local_text(
                "synthetic existing clip".into(),
                None,
                None,
                &ClipboardProbe::default(),
            )
            .await
            .unwrap()
            .unwrap();
        let secret = "  synthetic passphrase  ";
        assert!(run(&src, root, "export", &json!({}), "   ").is_err());
        src.set_work_safe(true).unwrap();
        assert_eq!(run(&src, root, "export", &json!({}), secret), Err(LOCKED));
        src.set_work_safe(false).unwrap();
        let exported = run(&src, root, "export", &json!({}), secret).unwrap();
        let sealed = fs::read(exported["path"].as_str().unwrap()).unwrap();
        assert_eq!(exported["bytes"], sealed.len());
        let mut decoded = import_encrypted_backup(&sealed, secret).unwrap();
        assert_eq!(decoded.items[0].id, record.id);
        let stage = run(&dst, root, "prepare", &json!({}), "").unwrap();
        let path = Path::new(stage["path"].as_str().unwrap());
        write_new(path, &sealed).unwrap();
        assert!(run(&dst, root, "restore", &stage, secret).is_err());
        let malicious = json!({"id": "../source/identity.vault", "confirmMerge": true});
        assert_eq!(run(&dst, root, "restore", &malicious, secret), Err(INVALID));
        let args = json!({"id":stage["id"], "confirmMerge":true});
        assert!(run(&dst, root, "restore", &args, secret.trim()).is_err());
        assert!(dst.storage().get_item(record.id).unwrap().is_none());
        assert_eq!(
            run(&dst, root, "restore", &args, secret).unwrap()["imported"],
            1
        );
        assert_eq!(
            dst.storage().get_item_space(record.id).unwrap(),
            Some((SpaceId::Personal, false))
        );
        assert!(dst.storage().get_item(local.id).unwrap().is_some());
        assert_eq!(
            dst.blob_store().get_bytes(&record.content_hash).unwrap(),
            b"synthetic file"
        );

        let mut bytes = Vec::new();
        ciborium::into_writer(
            &[FileEntry {
                relative_path: "../outside".into(),
                size_bytes: 0,
                blake3: [0; 32],
                is_dir: true,
                unix_mode: None,
            }],
            &mut bytes,
        )
        .unwrap();
        let digest = src.blob_store().put_bytes(&bytes).unwrap();
        let rep = &mut decoded.items[0].representations[0];
        rep.mime_type = SPILLED_MANIFEST_MIME.into();
        let blob = rep.blob_ref.as_mut().unwrap();
        blob.blob_hash = digest;
        blob.total_size_bytes = bytes.len() as u64;
        decoded.blobs.push(BackupBlob {
            blake3: digest,
            bytes,
        });
        assert_eq!(validate_archive(&dst, &decoded), Err(INVALID));
        decoded.blobs.pop();
        assert!(validate_archive(&dst, &decoded).is_ok());
        assert_eq!(validate_archive(&src, &decoded), Err(INVALID));
        src.shutdown();
        dst.shutdown();
    }
}
