//! Regression tests covering P0/P1 audit findings across `unisync-core`.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tempfile::tempdir;
use tokio::time::{sleep, timeout};
use unisync_core::{
    export_encrypted_backup, import_encrypted_backup, BackupArchive, BackupError,
    ClipboardDownloadMode, ClipboardDownloadPolicy, ClipboardProbe, CryptoError, EngineConfig,
    EngineEvent, PrivacyPolicyConfig, SearchFilter, SecretVault, StoredSecrets, TransferStatus,
    UniSyncEngine, SPILLED_MANIFEST_MIME,
};
use unisync_protocol::{OtpChannel, OtpInfo, PairingMode, PlatformKind};

fn test_config(dir: &Path, name: &str, platform: PlatformKind) -> EngineConfig {
    let mut cfg = EngineConfig::default_for(dir.to_path_buf(), name.to_string(), platform);
    cfg.bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
    cfg.enable_mdns = false;
    cfg.enable_iroh = false;
    cfg
}

async fn pair(host: &Arc<UniSyncEngine>, joiner: &Arc<UniSyncEngine>) {
    let pin = host
        .start_pairing_acceptor(PairingMode::Pin6, 120)
        .unwrap()
        .pin6
        .unwrap();
    joiner
        .pair_with_pin(host.local_quic_addr(), &pin)
        .await
        .expect("pair");
}

async fn wait_for(what: &str, mut ready: impl FnMut() -> bool) {
    timeout(Duration::from_secs(20), async {
        while !ready() {
            sleep(Duration::from_millis(40)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for {what}"));
}

#[derive(Default)]
struct MemoryVault {
    secrets: Mutex<Option<StoredSecrets>>,
    loads: AtomicUsize,
    saves: AtomicUsize,
}

impl SecretVault for MemoryVault {
    fn load_secrets(&self) -> Result<Option<StoredSecrets>, CryptoError> {
        self.loads.fetch_add(1, Ordering::SeqCst);
        Ok(self.secrets.lock().unwrap().clone())
    }

    fn save_secrets(&self, secrets: &StoredSecrets) -> Result<(), CryptoError> {
        self.saves.fetch_add(1, Ordering::SeqCst);
        *self.secrets.lock().unwrap() = Some(secrets.clone());
        Ok(())
    }
}

#[tokio::test]
async fn default_config_disables_url_previews_and_custom_secret_vault_isolates_keys() {
    let dir = tempdir().unwrap();
    let mut cfg = test_config(dir.path(), "VaultNode", PlatformKind::Linux);
    assert!(
        !cfg.url_previews_enabled,
        "url_previews_enabled must default to false (opt-in)"
    );

    let vault = Arc::new(MemoryVault::default());
    cfg.secret_vault = Some(vault.clone());

    let engine = UniSyncEngine::start(cfg.clone()).await.unwrap();
    let first_id = engine.device_id();
    assert_eq!(vault.loads.load(Ordering::SeqCst), 1);
    assert_eq!(vault.saves.load(Ordering::SeqCst), 1);
    assert!(
        !dir.path().join("identity.vault").exists(),
        "custom SecretVault must prevent writing on-disk identity.vault fallback"
    );
    engine.checkpoint_wal().unwrap();
    engine.shutdown();
    drop(engine);

    // Restart with the same custom vault recovers the identical DeviceId without re-saving.
    let restarted = UniSyncEngine::start(cfg).await.unwrap();
    assert_eq!(restarted.device_id(), first_id);
    assert_eq!(vault.loads.load(Ordering::SeqCst), 2);
    assert_eq!(vault.saves.load(Ordering::SeqCst), 1);
    restarted.shutdown();
}

#[tokio::test]
async fn manual_capture_bypasses_paused_capture_but_blocks_concealed_and_excluded_apps() {
    let dir = tempdir().unwrap();
    let engine = UniSyncEngine::start(test_config(dir.path(), "PrivacyNode", PlatformKind::MacOs))
        .await
        .unwrap();

    let privacy = PrivacyPolicyConfig {
        capture_enabled: false,
        excluded_app_ids: vec!["1Password.exe".into()],
        ..Default::default()
    };
    engine.update_privacy_config(privacy);
    assert!(!engine.privacy_config().capture_enabled);

    // Automatic capture is paused.
    assert!(engine
        .capture_local_text("auto-blocked".into(), None, None, &ClipboardProbe::default())
        .await
        .unwrap()
        .is_none());

    // Manual capture still respects concealed/password flags and case-insensitive excluded apps.
    let concealed = ClipboardProbe {
        advertised_formats: vec!["org.nspasteboard.ConcealedType".into()],
        ..Default::default()
    };
    assert!(engine
        .capture_manual_text("secret-pw".into(), None, None, &concealed)
        .await
        .unwrap()
        .is_none());

    let excluded = ClipboardProbe {
        source_app_id: Some("1password.exe".into()),
        ..Default::default()
    };
    assert!(engine
        .capture_manual_text("secret-pw2".into(), None, None, &excluded)
        .await
        .unwrap()
        .is_none());

    // Manual capture with normal probe succeeds even while capture_enabled == false.
    let captured = engine
        .capture_manual_text("manual-ok".into(), None, None, &ClipboardProbe::default())
        .await
        .unwrap()
        .expect("manual capture must succeed while paused");
    assert_eq!(captured.plain_text_preview().as_deref(), Some("manual-ok"));

    engine.shutdown();
}

#[tokio::test]
async fn large_text_html_and_large_folder_manifest_spill_to_blobs_and_sync_cleanly() {
    let mac_dir = tempdir().unwrap();
    let win_dir = tempdir().unwrap();
    let mac = UniSyncEngine::start(test_config(mac_dir.path(), "Mac", PlatformKind::MacOs))
        .await
        .unwrap();
    let win = UniSyncEngine::start(test_config(win_dir.path(), "Win", PlatformKind::Windows))
        .await
        .unwrap();
    win.set_clipboard_download_policy(
        ClipboardDownloadPolicy {
            mode: ClipboardDownloadMode::SizeLimit,
            limit_bytes: 50 * 1024 * 1024,
        },
        false,
    )
    .unwrap();
    pair(&mac, &win).await;

    // 1. Oversized text (180 KiB) + HTML (100 KiB) exceed MAX_BASE_BYTES (128 KiB) if kept inline.
    let big_text = format!(
        "unisync-spilled-marker-alpha {}",
        "Lorem ipsum dolor sit amet, consectetur adipiscing elit. ".repeat(3400)
    );
    let big_html = format!("<article>{}</article>", "<p>rich-block</p>".repeat(6500));
    assert!(big_text.len() > 160 * 1024);
    assert!(big_html.len() > 96 * 1024);

    let saved = mac
        .capture_local_text(
            big_text.clone(),
            Some(big_html.clone()),
            None,
            &ClipboardProbe::default(),
        )
        .await
        .expect("spilled capture must not abort")
        .expect("record saved");
    // Both representations spilled into verified BlobRefs while retaining a UTF-8 preview inline.
    assert!(saved.representations.iter().all(|r| r.blob_ref.is_some()));

    wait_for("spilled text record synced to win", || {
        win.search(&SearchFilter {
            query: Some("unisync-spilled-marker-alpha".into()),
            limit: 10,
            ..Default::default()
        })
        .unwrap()
        .iter()
        .any(|r| r.id == saved.id)
    })
    .await;

    let remote_rec = win
        .search(&SearchFilter {
            query: Some("unisync-spilled-marker-alpha".into()),
            limit: 10,
            ..Default::default()
        })
        .unwrap()
        .into_iter()
        .find(|r| r.id == saved.id)
        .unwrap();
    let text_rep = remote_rec
        .representations
        .iter()
        .find(|r| r.mime_type.starts_with("text/plain"))
        .unwrap();
    let html_rep = remote_rec
        .representations
        .iter()
        .find(|r| r.mime_type == "text/html")
        .unwrap();

    let fetched_text = win
        .load_representation_bytes(remote_rec.id, text_rep, Some(mac.device_id()))
        .await
        .expect("fetch spilled plain text");
    let fetched_html = win
        .load_representation_bytes(remote_rec.id, html_rep, Some(mac.device_id()))
        .await
        .expect("fetch spilled html");
    assert_eq!(fetched_text, big_text.as_bytes());
    assert_eq!(fetched_html, big_html.as_bytes());

    // 2. Large folder (>1,500 files -> CBOR manifest > 96 KiB) spills manifest to SPILLED_MANIFEST_MIME.
    let big_folder = mac_dir.path().join("BigFolder");
    std::fs::create_dir_all(&big_folder).unwrap();
    for i in 0..1500u32 {
        let p = big_folder.join(format!("nested_long_component_filename_entry_{i:04}.txt"));
        std::fs::write(&p, format!("file-{i}")).unwrap();
    }
    let folder_rec = mac
        .capture_local_files(vec![big_folder], &ClipboardProbe::default())
        .await
        .expect("large folder capture must not exceed replica limit")
        .expect("folder record");
    assert!(
        folder_rec
            .representations
            .iter()
            .any(|r| r.mime_type == SPILLED_MANIFEST_MIME),
        "expected spilled manifest representation for 1500-file folder"
    );

    wait_for("large spilled-manifest folder synced to win", || {
        win.search(&SearchFilter {
            limit: 20,
            ..Default::default()
        })
        .unwrap()
        .iter()
        .any(|r| r.id == folder_rec.id)
    })
    .await;

    let remote_folder = win
        .search(&SearchFilter {
            limit: 20,
            ..Default::default()
        })
        .unwrap()
        .into_iter()
        .find(|r| r.id == folder_rec.id)
        .unwrap();
    let stage_root = win_dir.path().join("staged-big");
    let staged = win
        .stage_file_bundle(&remote_folder, &stage_root)
        .await
        .expect("stage spilled-manifest bundle");
    assert_eq!(staged.len(), 1);
    assert!(staged[0].join("nested_long_component_filename_entry_0000.txt").exists());
    assert!(staged[0].join("nested_long_component_filename_entry_1499.txt").exists());
    assert_eq!(
        std::fs::read_to_string(staged[0].join("nested_long_component_filename_entry_1499.txt"))
            .unwrap(),
        "file-1499"
    );

    win.shutdown();
    mac.shutdown();
}

#[tokio::test]
async fn restore_item_and_update_device_name_propagate_across_circle() {
    let mac_dir = tempdir().unwrap();
    let win_dir = tempdir().unwrap();
    let mac = UniSyncEngine::start(test_config(mac_dir.path(), "OldMacName", PlatformKind::MacOs))
        .await
        .unwrap();
    let win = UniSyncEngine::start(test_config(win_dir.path(), "WinBox", PlatformKind::Windows))
        .await
        .unwrap();
    pair(&mac, &win).await;

    // Rename Mac -> signed UpdateProfile propagates live to Win.
    mac.update_device_name("FreshMacName".into());
    wait_for("renamed device visible on peer", || {
        win.active_members()
            .iter()
            .any(|m| m.device_id == mac.device_id() && m.device_name == "FreshMacName")
    })
    .await;

    // Delete (both local-only and circle-wide) then restore within Undo grace window.
    let rec = mac
        .capture_local_text("undo-me".into(), None, None, &ClipboardProbe::default())
        .await
        .unwrap()
        .unwrap();
    wait_for("item on win", || {
        win.search(&SearchFilter {
            limit: 20,
            ..Default::default()
        })
        .unwrap()
        .iter()
        .any(|r| r.id == rec.id)
    })
    .await;

    assert!(mac.delete_item(rec.id, true).await.unwrap());
    assert!(mac.delete_item(rec.id, false).await.unwrap());
    assert!(mac
        .search(&SearchFilter {
            limit: 20,
            ..Default::default()
        })
        .unwrap()
        .iter()
        .all(|r| r.id != rec.id));

    assert!(mac.restore_item(rec.id).await.unwrap());
    assert!(mac
        .search(&SearchFilter {
            limit: 20,
            ..Default::default()
        })
        .unwrap()
        .iter()
        .any(|r| r.id == rec.id));

    win.shutdown();
    mac.shutdown();
}

#[tokio::test]
async fn backup_exports_over_500_items_with_multi_file_folders_and_rejects_unknown_schema() {
    let src_dir = tempdir().unwrap();
    let dst_dir = tempdir().unwrap();
    let src = UniSyncEngine::start(test_config(src_dir.path(), "Src", PlatformKind::Linux))
        .await
        .unwrap();

    // Insert 505 distinct text items (> old 500 cap).
    for i in 0..505u32 {
        src.capture_local_text(
            format!("backup-entry-{i:04}"),
            None,
            None,
            &ClipboardProbe::default(),
        )
        .await
        .unwrap();
    }

    // Plus a multi-file folder item (3 child blobs in file_manifest).
    let folder = src_dir.path().join("BackupFolder");
    std::fs::create_dir_all(folder.join("sub")).unwrap();
    std::fs::write(folder.join("a.txt"), b"alpha-content").unwrap();
    std::fs::write(folder.join("b.txt"), b"beta-content").unwrap();
    std::fs::write(folder.join("sub/c.txt"), b"gamma-content").unwrap();
    let folder_rec = src
        .capture_local_files(vec![folder], &ClipboardProbe::default())
        .await
        .unwrap()
        .unwrap();
    let folder_rec = src.promote_item(folder_rec.id).await.unwrap().unwrap();
    assert!(folder_rec.last_copied_hlc() > folder_rec.created_hlc);

    let sealed = src.export_backup("StrongPassphrase!42").unwrap();
    let decoded = import_encrypted_backup(&sealed, "StrongPassphrase!42").unwrap();
    assert_eq!(decoded.items.len(), 506, "export_backup must not truncate at 500 items");

    // Unknown schema_version must be rejected.
    let mut bad_schema = decoded.clone();
    bad_schema.schema_version = 99;
    let bad_sealed = export_encrypted_backup(&bad_schema, "StrongPassphrase!42").unwrap();
    assert!(matches!(
        import_encrypted_backup(&bad_sealed, "StrongPassphrase!42"),
        Err(BackupError::InvalidFormat)
    ));

    // Import into a brand-new engine and verify all 506 items + all 3 folder files materialize.
    let dst = UniSyncEngine::start(test_config(dst_dir.path(), "Dst", PlatformKind::Windows))
        .await
        .unwrap();
    let imported = dst.import_backup(&sealed, "StrongPassphrase!42").unwrap();
    assert_eq!(imported, 506);

    let page1 = dst
        .search(&SearchFilter {
            limit: 500,
            offset: 0,
            ..Default::default()
        })
        .unwrap();
    let page2 = dst
        .search(&SearchFilter {
            limit: 500,
            offset: 500,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(page1.len() + page2.len(), 506);

    let restored_folder = page1
        .into_iter()
        .chain(page2)
        .find(|r| r.content_hash == folder_rec.content_hash)
        .expect("folder item restored from backup");
    assert_ne!(restored_folder.id, folder_rec.id);
    assert_ne!(restored_folder.origin_device_id, folder_rec.origin_device_id);
    assert_eq!(restored_folder.created_hlc.physical_ms, folder_rec.created_hlc.physical_ms);
    assert_eq!(restored_folder.last_copied_hlc().logical, folder_rec.last_copied_hlc().logical);
    assert_eq!(
        restored_folder.last_copied_hlc().physical_ms,
        folder_rec.last_copied_hlc().physical_ms
    );
    let stage_dir = dst_dir.path().join("restored-stage");
    let staged = dst
        .stage_file_bundle(&restored_folder, &stage_dir)
        .await
        .expect("multi-file folder blobs restored from backup");
    assert_eq!(std::fs::read_to_string(staged[0].join("a.txt")).unwrap(), "alpha-content");
    assert_eq!(std::fs::read_to_string(staged[0].join("b.txt")).unwrap(), "beta-content");
    assert_eq!(std::fs::read_to_string(staged[0].join("sub/c.txt")).unwrap(), "gamma-content");

    // Sanity check BackupArchive directly constructed with wrong version.
    let empty_bad = BackupArchive {
        routes: Default::default(),
        schema_version: 99,
        exported_at_ms: 1,
        items: vec![],
        blobs: vec![],
    };
    let s2 = export_encrypted_backup(&empty_bad, "pw").unwrap();
    assert!(matches!(
        import_encrypted_backup(&s2, "pw"),
        Err(BackupError::InvalidFormat)
    ));

    dst.shutdown();
    src.shutdown();
}

#[tokio::test]
async fn backup_reports_missing_attachments_and_restores_available_legacy_clips() {
    let source = tempdir().unwrap();
    let target = tempdir().unwrap();
    let src = UniSyncEngine::start(test_config(source.path(), "Src", PlatformKind::Linux))
        .await.unwrap();
    let text = src.capture_local_text(
        "available clipboard text".into(), None, None, &ClipboardProbe::default(),
    ).await.unwrap().unwrap();
    let path = source.path().join("sample.bin");
    std::fs::write(&path, vec![42; 8_192]).unwrap();
    let file = src.capture_local_files(vec![path.clone()], &ClipboardProbe::default())
        .await.unwrap().unwrap();
    let pass = "synthetic-backup-passphrase";
    let complete = src.export_backup(pass).unwrap();
    let mut legacy = import_encrypted_backup(&complete, pass).unwrap();
    assert_eq!(legacy.items.len(), 2);
    legacy.schema_version = 1;
    legacy.routes.clear();
    legacy.blobs.clear();
    let original_badge_deadline = unisync_core::now_unix_ms() + 300_000;
    let legacy_text = legacy.items.iter_mut().find(|record| record.id == text.id).unwrap();
    legacy_text.expires_at_ms = Some(original_badge_deadline);
    legacy_text.otp_info = Some(OtpInfo {
        code: "482910".into(),
        normalized_code: "482910".into(),
        service_name: None,
        domain_hint: None,
        channel: OtpChannel::Sms,
        sender_label: None,
        confidence: 95,
        consumed_at_ms: None,
        badge_expires_at_ms: None,
    });
    let sealed = export_encrypted_backup(&legacy, pass).unwrap();

    let limited_dir = tempdir().unwrap();
    let limited = UniSyncEngine::start(test_config(limited_dir.path(), "Limited", PlatformKind::Linux))
        .await.unwrap();
    let existing = limited_dir.path().join("existing.bin");
    std::fs::write(&existing, vec![24; 4_096]).unwrap();
    limited.capture_local_files(vec![existing], &ClipboardProbe::default()).await.unwrap().unwrap();
    limited.set_retention_policy(u64::MAX, 5_120);
    let near_full = limited.import_backup_with_report(&complete, pass).unwrap();
    assert_eq!(near_full.value, 1);
    assert_eq!(near_full.skipped[0].item_id, file.id);
    assert_eq!(near_full.skipped[0].reason, "storageLimit");

    let dst = UniSyncEngine::start(test_config(target.path(), "Dst", PlatformKind::Linux))
        .await.unwrap();
    let restored = dst.import_backup_with_report(&sealed, pass).unwrap();
    assert_eq!(restored.value, 1);
    assert_eq!(restored.skipped[0].item_id, file.id);
    assert_eq!(restored.skipped[0].file_name.as_deref(), Some("sample.bin"));
    let restored_text = dst.search(&SearchFilter::default()).unwrap().pop().unwrap();
    assert_eq!(restored_text.expires_at_ms, None);
    assert_eq!(restored_text.otp_info.unwrap().badge_expires_at_ms, Some(original_badge_deadline));
    assert_eq!(dst.import_backup_with_report(&sealed, pass).unwrap().value, 0);
    assert_eq!(src.import_backup_with_report(&sealed, pass).unwrap().value, 0);

    let capped = src.export_backup_with_report(pass, 4_096).unwrap();
    assert_eq!(capped.skipped[0].reason, "sizeLimit");
    let blob = file.representations.iter().find_map(|rep| rep.blob_ref.as_ref()).unwrap();
    let hash = blob.file_manifest.iter().find(|entry| !entry.is_dir)
        .map_or(blob.blob_hash, |entry| entry.blake3);
    src.blob_store().delete_blob(&hash).unwrap();
    std::fs::remove_file(path).unwrap();
    let report = src.export_backup_with_report(pass, 2 * 1024 * 1024).unwrap();
    assert_eq!(report.skipped[0].item_id, file.id);
    let exported = import_encrypted_backup(&report.value, pass).unwrap();
    assert_eq!(exported.items.iter().map(|record| record.id).collect::<Vec<_>>(), vec![text.id]);
}

#[tokio::test]
async fn send_files_with_colliding_root_basenames_delivers_all_files_distinctly() {
    let sender_dir = tempdir().unwrap();
    let recv_dir = tempdir().unwrap();
    let download_dir = tempdir().unwrap();

    let mut recv_cfg = test_config(recv_dir.path(), "Receiver", PlatformKind::Windows);
    recv_cfg.download_dir = download_dir.path().to_path_buf();
    recv_cfg.auto_accept_file_transfers = true;

    let sender = UniSyncEngine::start(test_config(sender_dir.path(), "Sender", PlatformKind::MacOs))
        .await
        .unwrap();
    let receiver = UniSyncEngine::start(recv_cfg).await.unwrap();
    pair(&sender, &receiver).await;

    let dir_a = sender_dir.path().join("dir_a");
    let dir_b = sender_dir.path().join("dir_b");
    std::fs::create_dir_all(&dir_a).unwrap();
    std::fs::create_dir_all(&dir_b).unwrap();
    let f1 = dir_a.join("notes.txt");
    let f2 = dir_b.join("notes.txt");
    std::fs::write(&f1, b"from-dir-a").unwrap();
    std::fs::write(&f2, b"from-dir-b").unwrap();

    let mut rx_events = receiver.subscribe();
    let offer = sender
        .send_files_to_peer(receiver.device_id(), vec![f1, f2], None)
        .await
        .unwrap();
    assert_eq!(offer.total_files, 2);

    let done = timeout(Duration::from_secs(15), async {
        loop {
            if let Ok(EngineEvent::FileTransferUpdated(snap)) = rx_events.recv().await {
                if snap.transfer_id == offer.transfer_id && snap.status == TransferStatus::Completed
                {
                    return snap;
                }
            }
        }
    })
    .await
    .expect("transfer completed");

    assert_eq!(done.saved_paths.len(), 2);
    let mut contents: Vec<String> = done
        .saved_paths
        .iter()
        .map(|p| std::fs::read_to_string(p).unwrap())
        .collect();
    contents.sort();
    assert_eq!(contents, vec!["from-dir-a", "from-dir-b"]);

    receiver.shutdown();
    sender.shutdown();
}

