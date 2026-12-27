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
    // A picker can outlive the screen or return after Work Safe is enabled.
    // Checking this flag must not create files or wait for another export.
    if op == "status" {
        return Ok(json!({"work_safe": engine.get_spaces_state().work_safe}));
    }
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
    prepare_directory(&root)?;
    Ok(root)
}

fn prepare_directory(root: &Path) -> Result<(), &'static str> {
    fs::create_dir_all(root).map_err(|_| STORAGE)?;
    if !root.symlink_metadata().map_err(|_| STORAGE)?.is_dir() {
        return Err(STORAGE);
    }
    // Native views normally delete their files immediately. Reap interrupted
    // picker sessions after a crash without disturbing another active window.
    for entry in fs::read_dir(root).map_err(|_| STORAGE)?.flatten() {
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
    Ok(())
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
            check_export_size(engine, MAX_BYTES)?;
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
            // A failed merge can still have changed history. Returning an explicit
            // outcome lets the Android bridge invalidate its feed in both cases.
            match engine.import_backup(&sealed, passphrase) {
                Ok(imported) => Ok(json!({"imported": imported})),
                Err(_) => Ok(json!({"mergeInterrupted": true})),
            }
        }
        _ => Err("Unknown backup operation."),
    }
}

// Match export_backup's hash deduplication and cache-only collection. A folder's
// primary digest can represent many GiB on a peer with no local payload at all.
fn check_export_size(engine: &UniSyncEngine, limit: u64) -> Result<(), &'static str> {
    let filter = ShelfSearchFilter {
        limit: 64,
        ..Default::default()
    };
    let mut cursor = None;
    let mut seen = HashSet::new();
    let mut manifests = HashSet::new();
    let mut remaining = limit;
    loop {
        let page = engine
            .storage()
            .search_items_page(&filter, cursor.as_ref(), false)
            .map_err(|_| STORAGE)?;
        for item in page.items {
            for rep in &item.representations {
                if let Some(inline) = &rep.inline_data {
                    remaining = remaining
                        .checked_sub(inline.len() as u64)
                        .ok_or(TOO_LARGE)?;
                }
                let Some(blob) = &rep.blob_ref else { continue };
                if let Some(thumbnail) = &blob.thumbnail_bytes {
                    remaining = remaining
                        .checked_sub(thumbnail.len() as u64)
                        .ok_or(TOO_LARGE)?;
                }
                let mut account = |hash, size| -> Result<(), &'static str> {
                    if seen.insert(hash) && engine.blob_store().has_blob(&hash) {
                        remaining = remaining.checked_sub(size).ok_or(TOO_LARGE)?;
                    }
                    Ok(())
                };
                account(blob.blob_hash, blob.total_size_bytes)?;
                let mut children = Vec::new();
                if rep.mime_type == SPILLED_MANIFEST_MIME
                    && engine.blob_store().has_blob(&blob.blob_hash)
                    && manifests.insert(blob.blob_hash)
                {
                    if blob.total_size_bytes > MAX_MANIFEST_BYTES {
                        return Err(TOO_LARGE);
                    }
                    let raw = engine
                        .read_local_blob(blob.blob_hash, blob.total_size_bytes)
                        .map_err(|_| INVALID)?
                        .ok_or(INVALID)?;
                    children = decode_manifest(&raw)?;
                }
                for entry in blob.file_manifest.iter().chain(&children) {
                    if !entry.is_dir {
                        account(entry.blake3, entry.size_bytes)?;
                    }
                }
            }
        }
        cursor = page.next_cursor;
        if cursor.is_none() {
            return Ok(());
        }
    }
}

fn decode_manifest(bytes: &[u8]) -> Result<Vec<FileEntry>, &'static str> {
    let entries: Vec<FileEntry> = ciborium::from_reader(bytes).map_err(|_| INVALID)?;
    for entry in &entries {
        validate_relative_path(&entry.relative_path).map_err(|_| INVALID)?;
    }
    Ok(entries)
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
                decode_manifest(bytes)?;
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

    #[test]
    fn staging_reaps_only_stale_archives_and_refuses_symlinks() {
        let dir = tempdir().unwrap();
        let root = dir.path().join("staging");
        prepare_directory(&root).unwrap();
        let old = staged_path(&root, Uuid::new_v4());
        let fresh = staged_path(&root, Uuid::new_v4());
        let unrelated = root.join("other.bin");
        for path in [&old, &unrelated] {
            File::create(path)
                .unwrap()
                .set_modified(std::time::SystemTime::now() - Duration::from_secs(90_000))
                .unwrap();
        }
        write_new(&fresh, BACKUP_MAGIC).unwrap();
        prepare_directory(&root).unwrap();
        assert!(!old.exists());
        assert!(fresh.exists() && unrelated.exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let link = dir.path().join("linked");
            symlink(&root, &link).unwrap();
            assert_eq!(prepare_directory(&link), Err(STORAGE));
            let mut fake = [0u8; 64];
            fake[..8].copy_from_slice(BACKUP_MAGIC);
            fs::write(&unrelated, fake).unwrap();
            symlink(&unrelated, &old).unwrap();
            assert_eq!(read_sealed(&old), Err(INVALID));
            assert!(write_new(&old, BACKUP_MAGIC).is_err());
            assert_eq!(fs::read(unrelated).unwrap(), fake);
        }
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
    async fn spilled_export_counts_only_cached_manifest_and_unique_local_children() {
        let dir = tempdir().unwrap();
        let src = engine(&dir.path().join("source")).await;
        let dst = engine(&dir.path().join("destination")).await;
        let source = dir.path().join("child.txt");
        let payload = b"synthetic child";
        fs::write(&source, payload).unwrap();
        let mut item = src
            .capture_manual_files(vec![source], &ClipboardProbe::default())
            .await
            .unwrap()
            .unwrap();
        let child = item.representations[0]
            .blob_ref
            .as_ref()
            .unwrap()
            .file_manifest[0]
            .clone();
        let mut duplicate = child.clone();
        duplicate.relative_path = "second.txt".into();
        let mut remote = child.clone();
        remote.relative_path = "uncached.bin".into();
        remote.blake3 = [23; 32];
        remote.size_bytes = MAX_BYTES + 1;
        let total = remote.size_bytes + 2 * child.size_bytes;
        let mut raw = Vec::new();
        ciborium::into_writer(&[child.clone(), duplicate, remote], &mut raw).unwrap();
        let hash = src.blob_store().put_bytes(&raw).unwrap();
        let len = raw.len() as u64;
        item.total_size_bytes = total;
        item.content_hash = [42; 32];
        let primary = &mut item.representations[0];
        primary.size_bytes = total;
        let folder = primary.blob_ref.as_mut().unwrap();
        folder.total_size_bytes = total;
        folder.blob_hash = item.content_hash;
        folder.file_manifest.clear();
        let mut manifest = primary.clone();
        manifest.mime_type = SPILLED_MANIFEST_MIME.into();
        manifest.size_bytes = len;
        let descriptor = manifest.blob_ref.as_mut().unwrap();
        descriptor.blob_hash = hash;
        descriptor.total_size_bytes = len;
        descriptor.file_name = Some("manifest.cbor".into());
        item.representations.push(manifest);
        dst.storage()
            .insert_or_merge_paste(&item, &[], false)
            .unwrap();

        assert_eq!(check_export_size(&dst, 0), Ok(()));
        assert_eq!(dst.blob_store().put_bytes(&raw).unwrap(), hash);
        assert_eq!(check_export_size(&dst, len), Ok(()));
        assert_eq!(check_export_size(&dst, len - 1), Err(TOO_LARGE));
        assert_eq!(dst.blob_store().put_bytes(payload).unwrap(), child.blake3);
        assert_eq!(check_export_size(&dst, len + child.size_bytes), Ok(()));
        assert_eq!(
            check_export_size(&dst, len + child.size_bytes - 1),
            Err(TOO_LARGE)
        );
        src.shutdown();
        dst.shutdown();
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
        dst.set_work_safe(true).unwrap();
        assert_eq!(
            handle(dst.clone(), "status", json!({})).await.unwrap()["work_safe"],
            true
        );
        assert_eq!(run(&dst, root, "prepare", &json!({}), ""), Err(LOCKED));
        assert_eq!(run(&dst, root, "restore", &args, secret), Err(LOCKED));
        dst.set_work_safe(false).unwrap();
        assert!(run(&dst, root, "restore", &args, secret.trim()).is_err());
        assert!(dst.storage().get_item(record.id).unwrap().is_none());
        assert_eq!(
            run(&dst, root, "restore", &args, secret).unwrap()["imported"],
            1
        );
        let restored = dst.storage().all_visible_items().unwrap().into_iter()
            .find(|item| item.content_hash == record.content_hash)
            .expect("restored file");
        assert_ne!(restored.id, record.id);
        assert_eq!(
            dst.storage().get_item_space(restored.id).unwrap(),
            Some((SpaceId::Personal, false))
        );
        assert_eq!(run(&dst, root, "restore", &args, secret).unwrap()["imported"], 0);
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
