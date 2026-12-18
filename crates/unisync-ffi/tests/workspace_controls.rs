#[path = "../src/workspace/controls.rs"]
mod controls;

use serde_json::{json, Value};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tokio::sync::Mutex as AsyncMutex;
use unisync_core::{
    now_unix_ms, ClipboardProbe, EngineConfig, TransferStatus, UniSyncEngine, MAX_PAIRING_FAILURES,
};
use unisync_protocol::{
    BlobRef, HlcTimestamp, PairingMode, PasteRecord, PasteRepresentation, PasteType, PlatformKind,
    SpaceId,
};
use uuid::Uuid;

fn global_registry_test_lock() -> &'static AsyncMutex<()> {
    static LOCK: OnceLock<AsyncMutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| AsyncMutex::new(()))
}

struct EngineGuard {
    engine: Arc<UniSyncEngine>,
}

impl EngineGuard {
    fn new(engine: Arc<UniSyncEngine>) -> Self {
        Self { engine }
    }
}

impl Drop for EngineGuard {
    fn drop(&mut self) {
        controls::unregister_engine(&self.engine);
        self.engine.shutdown();
    }
}

fn loopback_config(data_dir: PathBuf, name: &str) -> EngineConfig {
    let mut cfg = EngineConfig::default_for(data_dir, name.to_string(), PlatformKind::Android);
    cfg.bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
    cfg.enable_mdns = false;
    cfg.enable_iroh = false;
    cfg.url_previews_enabled = false;
    cfg
}

async fn start_registered_engine(
    data_dir: PathBuf,
    name: &str,
) -> (Arc<UniSyncEngine>, EngineGuard) {
    let mut cfg = loopback_config(data_dir.clone(), name);
    controls::apply_persisted_config(&mut cfg);
    let engine = UniSyncEngine::start(cfg).await.expect("start engine");
    controls::register_engine(&engine, data_dir, None);
    let guard = EngineGuard::new(Arc::clone(&engine));
    (engine, guard)
}

async fn capture_text(engine: &Arc<UniSyncEngine>, text: &str) -> PasteRecord {
    engine
        .capture_manual_text(text.to_string(), None, None, &ClipboardProbe::default())
        .await
        .expect("capture text")
        .expect("record captured")
}

#[tokio::test]
async fn status_defaults_disk_metrics_no_double_count_and_unregistered_graceful_degrade() {
    let _serial = global_registry_test_lock().lock().await;

    // 1. Unregistered engine degrades gracefully without panicking.
    let unreg_dir = tempfile::tempdir().unwrap();
    let unreg_engine = UniSyncEngine::start(loopback_config(
        unreg_dir.path().to_path_buf(),
        "Synthetic Unregistered",
    ))
    .await
    .unwrap();
    let _unreg_guard = EngineGuard::new(Arc::clone(&unreg_engine));

    let unreg_status = controls::handle(Arc::clone(&unreg_engine), "status", json!({}))
        .await
        .expect("status on unregistered engine");
    assert!(unreg_status.is_object());
    assert_eq!(unreg_status["policy"]["media_ttl_days"], 7);
    assert_eq!(unreg_status["policy"]["max_storage_mb"], 2048);
    assert_eq!(unreg_status["policy"]["min_media_ttl_days"], 1);
    assert_eq!(unreg_status["policy"]["max_media_ttl_days"], 365);
    assert_eq!(unreg_status["policy"]["min_storage_mb"], 128);
    assert_eq!(unreg_status["policy"]["max_storage_mb_limit"], 102400);
    assert_eq!(unreg_status["policy"]["default_media_ttl_days"], 7);
    assert_eq!(unreg_status["policy"]["default_storage_mb"], 2048);
    assert_eq!(unreg_status["policy"]["persisted"], false);
    assert_eq!(unreg_status["policy"]["updated_at_ms"], 0);
    assert_eq!(unreg_status["storage"]["data_dir_known"], false);
    assert_eq!(unreg_status["storage"]["total_bytes"], 0);
    assert_eq!(unreg_status["storage"]["database_bytes"], 0);
    assert_eq!(unreg_status["storage"]["blobs_bytes"], 0);
    assert_eq!(unreg_status["storage"]["blob_file_count"], 0);
    assert_eq!(unreg_status["storage"]["clipboard_cache_bytes"], 0);
    assert_eq!(unreg_status["storage"]["received_transfers_bytes"], 0);
    assert_eq!(
        unreg_status["storage"]["max_storage_bytes"],
        2_147_483_648u64
    );
    assert_eq!(unreg_status["storage"]["usage_percent"], 0.0);
    assert_eq!(unreg_status["pairing_lockout"]["reset_supported"], true);
    assert_eq!(unreg_status["pairing_lockout"]["status_readable"], false);
    assert_eq!(
        unreg_status["pairing_lockout"]["max_failed_attempts"],
        MAX_PAIRING_FAILURES
    );

    // In-memory set_policy still works on an unregistered engine with persisted=false.
    let mem_saved = controls::handle(
        Arc::clone(&unreg_engine),
        "set_policy",
        json!({ "media_ttl_days": 14, "max_storage_mb": 512 }),
    )
    .await
    .expect("in-memory set_policy");
    assert_eq!(mem_saved["saved"], true);
    assert_eq!(mem_saved["persisted"], false);
    assert_eq!(mem_saved["policy"]["media_ttl_days"], 14);
    assert_eq!(mem_saved["policy"]["max_storage_mb"], 512);
    assert_eq!(mem_saved["policy"]["persisted"], false);
    drop(_unreg_guard);

    // 2. Registered engine reports accurate disk breakdown without double-counting download_dir.
    let dir = tempfile::tempdir().unwrap();
    let data_dir = dir.path().join("data");
    let (engine, _guard) = start_registered_engine(data_dir.clone(), "Synthetic Metrics").await;

    let blobs_dir = data_dir.join("blobs").join("aa");
    let cache_dir = data_dir.join("clipboard-downloads").join("clip-1");
    let recv_dir = data_dir.join("received-files");
    std::fs::create_dir_all(&blobs_dir).unwrap();
    std::fs::create_dir_all(&cache_dir).unwrap();
    std::fs::create_dir_all(&recv_dir).unwrap();

    std::fs::write(blobs_dir.join("synthetic.blob"), vec![0xAB; 4096]).unwrap();
    std::fs::write(cache_dir.join("cached.bin"), vec![0xCD; 2048]).unwrap();
    std::fs::write(recv_dir.join("received.bin"), vec![0xEF; 1024]).unwrap();

    // Symlink inside blobs pointing back to data_dir must be skipped (no infinite loop / inflation).
    #[cfg(unix)]
    {
        let _ = std::os::unix::fs::symlink(&data_dir, blobs_dir.join("loop-link"));
    }
    #[cfg(windows)]
    {
        let _ = std::os::windows::fs::symlink_dir(&data_dir, blobs_dir.join("loop-link"));
    }

    let status_in_data = controls::handle(Arc::clone(&engine), "status", json!({}))
        .await
        .expect("registered status");
    assert_eq!(status_in_data["policy"]["persisted"], true);
    assert_eq!(status_in_data["storage"]["data_dir_known"], true);
    let db_bytes = status_in_data["storage"]["database_bytes"]
        .as_u64()
        .unwrap();
    let blobs_bytes = status_in_data["storage"]["blobs_bytes"].as_u64().unwrap();
    let blob_count = status_in_data["storage"]["blob_file_count"]
        .as_u64()
        .unwrap();
    let cache_bytes = status_in_data["storage"]["clipboard_cache_bytes"]
        .as_u64()
        .unwrap();
    let recv_bytes = status_in_data["storage"]["received_transfers_bytes"]
        .as_u64()
        .unwrap();
    let total_inside = status_in_data["storage"]["total_bytes"].as_u64().unwrap();

    assert!(db_bytes > 0);
    assert_eq!(blobs_bytes, 4096);
    assert_eq!(blob_count, 1);
    assert_eq!(cache_bytes, 2048);
    assert_eq!(recv_bytes, 1024);

    // Setting download_dir equal to data_dir itself must NOT double-count data_dir.
    controls::update_download_dir(&engine, data_dir.clone());
    let status_same_dir = controls::handle(Arc::clone(&engine), "status", json!({}))
        .await
        .expect("status with download_dir == data_dir");
    assert_eq!(
        status_same_dir["storage"]["total_bytes"].as_u64().unwrap(),
        total_inside
    );
    assert_eq!(
        status_same_dir["storage"]["received_transfers_bytes"]
            .as_u64()
            .unwrap(),
        total_inside
    );

    // Moving download_dir outside data_dir adds ONLY the external directory bytes.
    let external_dl = dir.path().join("external-downloads");
    std::fs::create_dir_all(&external_dl).unwrap();
    std::fs::write(external_dl.join("external.bin"), vec![0x55; 3072]).unwrap();
    controls::update_download_dir(&engine, external_dl);

    let status_ext = controls::handle(Arc::clone(&engine), "status", json!({}))
        .await
        .expect("status with external download dir");
    assert_eq!(status_ext["storage"]["received_transfers_bytes"], 3072);
    let total_ext = status_ext["storage"]["total_bytes"].as_u64().unwrap();
    // Inside total did NOT double-count received-files (1024); external total adds exactly 3072.
    assert_eq!(total_ext, total_inside + 3072);
    assert!(status_ext["storage"]["usage_percent"].as_f64().unwrap() > 0.0);
}

#[tokio::test]
async fn set_policy_validation_and_persistence_across_restart() {
    let _serial = global_registry_test_lock().lock().await;

    let dir = tempfile::tempdir().unwrap();
    let data_dir = dir.path().join("vault");
    let (engine, guard) = start_registered_engine(data_dir.clone(), "Synthetic Policy").await;

    // Invalid payloads must all be rejected cleanly.
    let invalid_cases = vec![
        json!({}),
        json!({ "media_ttl_days": 7 }),
        json!({ "max_storage_mb": 2048 }),
        json!({ "media_ttl_days": 0, "max_storage_mb": 2048 }),
        json!({ "media_ttl_days": -1, "max_storage_mb": 2048 }),
        json!({ "media_ttl_days": 366, "max_storage_mb": 2048 }),
        json!({ "media_ttl_days": 7.5, "max_storage_mb": 2048 }),
        json!({ "media_ttl_days": 7.0, "max_storage_mb": 2048 }),
        json!({ "media_ttl_days": "7", "max_storage_mb": 2048 }),
        json!({ "media_ttl_days": true, "max_storage_mb": 2048 }),
        json!({ "media_ttl_days": false, "max_storage_mb": 2048 }),
        json!({ "media_ttl_days": null, "max_storage_mb": 2048 }),
        json!({ "media_ttl_days": 7, "max_storage_mb": 127 }),
        json!({ "media_ttl_days": 7, "max_storage_mb": 102401 }),
        json!({ "media_ttl_days": 7, "max_storage_mb": 512.25 }),
        json!({ "media_ttl_days": 7, "max_storage_mb": 2048.0 }),
        json!({ "media_ttl_days": 7, "max_storage_mb": "512" }),
        json!({ "media_ttl_days": 7, "max_storage_mb": true }),
        json!({ "media_ttl_days": 7, "max_storage_mb": false }),
        json!({ "media_ttl_days": 7, "max_storage_mb": null }),
        json!(null),
    ];
    for payload in invalid_cases {
        let res = controls::handle(Arc::clone(&engine), "set_policy", payload.clone()).await;
        assert!(res.is_err(), "expected validation error for {payload}");
    }

    // Valid policy save persists atomically to <data_dir>/storage_controls.json.
    let saved = controls::handle(
        Arc::clone(&engine),
        "set_policy",
        json!({ "media_ttl_days": 30, "max_storage_mb": 4096 }),
    )
    .await
    .expect("valid set_policy");
    assert_eq!(saved["saved"], true);
    assert_eq!(saved["persisted"], true);
    assert_eq!(saved["policy"]["media_ttl_days"], 30);
    assert_eq!(saved["policy"]["max_storage_mb"], 4096);
    let first_updated_at = saved["policy"]["updated_at_ms"].as_u64().unwrap();
    assert!(first_updated_at > 0);
    assert_eq!(
        saved["status"]["storage"]["max_storage_bytes"],
        4096u64 * 1_048_576
    );

    let file_path = data_dir.join("storage_controls.json");
    assert!(file_path.is_file());
    let disk_json: Value =
        serde_json::from_slice(&std::fs::read(&file_path).unwrap()).expect("valid JSON on disk");
    assert_eq!(disk_json["version"], 1);
    assert_eq!(disk_json["media_ttl_days"], 30);
    assert_eq!(disk_json["max_storage_mb"], 4096);

    // Second set_policy call proves atomic overwrite of an existing storage_controls.json
    // on Windows and Unix with zero leftover .tmp files.
    let overwritten = controls::handle(
        Arc::clone(&engine),
        "set_policy",
        json!({ "media_ttl_days": 90, "max_storage_mb": 8192 }),
    )
    .await
    .expect("second set_policy overwrite");
    assert_eq!(overwritten["saved"], true);
    assert_eq!(overwritten["persisted"], true);
    assert_eq!(overwritten["policy"]["media_ttl_days"], 90);
    assert_eq!(overwritten["policy"]["max_storage_mb"], 8192);
    assert!(overwritten["policy"]["updated_at_ms"].as_u64().unwrap() >= first_updated_at);
    assert_eq!(
        overwritten["status"]["storage"]["max_storage_bytes"],
        8192u64 * 1_048_576
    );

    let disk_json_after: Value = serde_json::from_slice(&std::fs::read(&file_path).unwrap())
        .expect("valid overwritten JSON on disk");
    assert_eq!(disk_json_after["version"], 1);
    assert_eq!(disk_json_after["media_ttl_days"], 90);
    assert_eq!(disk_json_after["max_storage_mb"], 8192);

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&file_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    // Ensure no temp files were left behind.
    let leftover_tmps: Vec<_> = std::fs::read_dir(&data_dir)
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
        .collect();
    assert!(leftover_tmps.is_empty());

    // Shut down & restart engine from scratch; overwritten policy must survive restart.
    drop(guard);
    drop(engine);

    let mut fresh_cfg = loopback_config(data_dir.clone(), "Synthetic Policy Restart");
    let loaded = controls::apply_persisted_config(&mut fresh_cfg);
    assert_eq!(loaded.media_ttl_days, 90);
    assert_eq!(loaded.max_storage_mb, 8192);
    assert_eq!(fresh_cfg.media_ttl_ms, 90u64 * 86_400_000);
    assert_eq!(fresh_cfg.max_storage_bytes, 8192u64 * 1_048_576);

    let restarted = UniSyncEngine::start(fresh_cfg)
        .await
        .expect("restart engine");
    controls::register_engine(&restarted, data_dir, None);
    let _restarted_guard = EngineGuard::new(Arc::clone(&restarted));

    let status = controls::handle(Arc::clone(&restarted), "status", json!({}))
        .await
        .expect("status after restart");
    assert_eq!(status["policy"]["media_ttl_days"], 90);
    assert_eq!(status["policy"]["max_storage_mb"], 8192);
    assert_eq!(status["policy"]["persisted"], true);
    assert_eq!(status["storage"]["max_storage_bytes"], 8192u64 * 1_048_576);
}

#[tokio::test]
async fn apply_persisted_config_clamps_corrupted_on_disk_json() {
    let _serial = global_registry_test_lock().lock().await;
    let dir = tempfile::tempdir().unwrap();
    let data_dir = dir.path().join("corrupt-vault");
    std::fs::create_dir_all(&data_dir).unwrap();
    let file_path = data_dir.join("storage_controls.json");

    // 1. Out-of-bounds low values clamp up to minimum bounds.
    std::fs::write(
        &file_path,
        r#"{"version":1,"media_ttl_days":0,"max_storage_mb":16,"updated_at_ms":123}"#,
    )
    .unwrap();
    let mut cfg = loopback_config(data_dir.clone(), "Clamp Low");
    let low = controls::apply_persisted_config(&mut cfg);
    assert_eq!(low.media_ttl_days, 1);
    assert_eq!(low.max_storage_mb, 128);
    assert_eq!(cfg.media_ttl_ms, 86_400_000);
    assert_eq!(cfg.max_storage_bytes, 128 * 1_048_576);

    // 2. Negative and oversized values clamp to [min, max].
    std::fs::write(
        &file_path,
        r#"{"version":1,"media_ttl_days":-50,"max_storage_mb":999999999,"updated_at_ms":456}"#,
    )
    .unwrap();
    let mut cfg = loopback_config(data_dir.clone(), "Clamp Mixed");
    let mixed = controls::apply_persisted_config(&mut cfg);
    assert_eq!(mixed.media_ttl_days, 1);
    assert_eq!(mixed.max_storage_mb, 102_400);

    // 3. Above-max TTL clamps to 365.
    std::fs::write(
        &file_path,
        r#"{"version":1,"media_ttl_days":9999,"max_storage_mb":500000}"#,
    )
    .unwrap();
    let mut cfg = loopback_config(data_dir.clone(), "Clamp High");
    let high = controls::apply_persisted_config(&mut cfg);
    assert_eq!(high.media_ttl_days, 365);
    assert_eq!(high.max_storage_mb, 102_400);

    // 4. Invalid field types fall back to defaults safely.
    std::fs::write(
        &file_path,
        r#"{"version":1,"media_ttl_days":"corrupt","max_storage_mb":null}"#,
    )
    .unwrap();
    let mut cfg = loopback_config(data_dir.clone(), "Clamp Types");
    let bad_types = controls::apply_persisted_config(&mut cfg);
    assert_eq!(bad_types.media_ttl_days, 7);
    assert_eq!(bad_types.max_storage_mb, 2048);

    // 5. Syntactically corrupted JSON falls back to defaults without panicking.
    std::fs::write(&file_path, "{not-valid-json").unwrap();
    let mut cfg = loopback_config(data_dir.clone(), "Clamp Syntax");
    let syntax = controls::apply_persisted_config(&mut cfg);
    assert_eq!(syntax.media_ttl_days, 7);
    assert_eq!(syntax.max_storage_mb, 2048);
}

#[tokio::test]
async fn run_gc_requires_confirm_purges_expired_and_orphaned_blob_and_preserves_pinned() {
    let _serial = global_registry_test_lock().lock().await;
    let dir = tempfile::tempdir().unwrap();
    let data_dir = dir.path().join("gc-vault");
    let (engine, _guard) = start_registered_engine(data_dir, "Synthetic GC").await;

    // Missing or false confirm is rejected with the exact contract error.
    let err_missing = controls::handle(Arc::clone(&engine), "run_gc", json!({}))
        .await
        .unwrap_err();
    assert_eq!(
        err_missing,
        "Explicit confirmation is required to run storage cleanup."
    );
    let err_false = controls::handle(Arc::clone(&engine), "run_gc", json!({ "confirm": false }))
        .await
        .unwrap_err();
    assert_eq!(
        err_false,
        "Explicit confirmation is required to run storage cleanup."
    );

    // Capture a pinned synthetic clip that MUST survive GC.
    let pinned = capture_text(&engine, "synthetic pinned clip preserved by gc").await;
    assert!(engine.set_pinned(pinned.id, true).await.unwrap());

    // Insert an already-expired synthetic item so purge_expired_items reclaims it.
    let now = now_unix_ms();
    let expired_bytes = b"synthetic expired ephemeral text".to_vec();
    let expired_record = PasteRecord {
        id: Uuid::now_v7(),
        origin_device_id: engine.device_id(),
        created_hlc: HlcTimestamp::new(now.saturating_sub(10_000), 0, engine.device_id()),
        updated_hlc: HlcTimestamp::new(now.saturating_sub(10_000), 0, engine.device_id()),
        primary_type: PasteType::Text,
        content_hash: [0x11; 32],
        representations: vec![PasteRepresentation {
            rep_type: PasteType::Text,
            mime_type: "text/plain; charset=utf-8".into(),
            inline_data: Some(expired_bytes.clone()),
            blob_ref: None,
            size_bytes: expired_bytes.len() as u64,
        }],
        source_app_id: None,
        source_app_name: Some("SyntheticTest".into()),
        is_code_snippet: false,
        code_language: None,
        color_info: None,
        is_pinned: false,
        is_deleted: false,
        tags: Vec::new(),
        ocr_text: None,
        url_title: None,
        total_size_bytes: expired_bytes.len() as u64,
        expires_at_ms: Some(1),
        relay_seen: vec![engine.device_id()],
        otp_info: None,
    };
    engine
        .storage()
        .insert_paste_in_space(&expired_record, SpaceId::Personal, false, &[], true)
        .unwrap();

    // Insert an old unpinned media item backed by a real encrypted blob older than 7-day TTL.
    let synthetic_blob_payload = vec![0x42u8; 32 * 1024];
    let blob_hash = engine
        .blob_store()
        .put_bytes(&synthetic_blob_payload)
        .expect("put synthetic blob");
    let old_ts = now.saturating_sub(30 * 86_400_000);
    let old_media = PasteRecord {
        id: Uuid::now_v7(),
        origin_device_id: engine.device_id(),
        created_hlc: HlcTimestamp::new(old_ts, 0, engine.device_id()),
        updated_hlc: HlcTimestamp::new(old_ts, 0, engine.device_id()),
        primary_type: PasteType::Image,
        content_hash: blob_hash,
        representations: vec![PasteRepresentation {
            rep_type: PasteType::Image,
            mime_type: "image/png".into(),
            inline_data: None,
            blob_ref: Some(BlobRef {
                blob_hash,
                total_size_bytes: synthetic_blob_payload.len() as u64,
                file_name: Some("synthetic-old.png".into()),
                image_width: Some(64),
                image_height: Some(64),
                thumbnail_bytes: None,
                file_manifest: Vec::new(),
            }),
            size_bytes: synthetic_blob_payload.len() as u64,
        }],
        source_app_id: None,
        source_app_name: Some("SyntheticTest".into()),
        is_code_snippet: false,
        code_language: None,
        color_info: None,
        is_pinned: false,
        is_deleted: false,
        tags: Vec::new(),
        ocr_text: None,
        url_title: None,
        total_size_bytes: synthetic_blob_payload.len() as u64,
        expires_at_ms: None,
        relay_seen: vec![engine.device_id()],
        otp_info: None,
    };
    engine
        .storage()
        .insert_paste_in_space(&old_media, SpaceId::Personal, false, &[], true)
        .unwrap();

    let gc = controls::handle(Arc::clone(&engine), "run_gc", json!({ "confirm": true }))
        .await
        .expect("run_gc succeeds");
    assert_eq!(gc["expired_items_purged"], 1);
    assert!(gc["removed_blobs"].as_u64().unwrap() >= 1);
    assert_eq!(gc["wal_checkpointed"], true);
    let before = gc["before_bytes"].as_u64().unwrap();
    let after = gc["after_bytes"].as_u64().unwrap();
    let reclaimed = gc["reclaimed_bytes"].as_u64().unwrap();
    assert_eq!(reclaimed, before.saturating_sub(after));
    assert!(reclaimed > 0);
    assert_eq!(gc["status"]["storage"]["pinned_items"], 1);
    assert_eq!(gc["status"]["storage"]["total_items"], 1);
    assert!(engine
        .storage()
        .get_item(pinned.id)
        .unwrap()
        .is_some_and(|r| !r.is_deleted && r.is_pinned));
}

#[tokio::test]
async fn clear_unpinned_preserves_pinned_and_restore_items_undoes_and_rejects_bad_uuids() {
    let _serial = global_registry_test_lock().lock().await;
    let dir = tempfile::tempdir().unwrap();
    let data_dir = dir.path().join("clear-unpinned");
    let (engine, _guard) = start_registered_engine(data_dir, "Synthetic Clear").await;

    // Missing / false confirm is rejected.
    let err = controls::handle(Arc::clone(&engine), "clear_unpinned", json!({}))
        .await
        .unwrap_err();
    assert_eq!(
        err,
        "Explicit confirmation is required to clear unpinned clipboard history."
    );
    let err_type = controls::handle(
        Arc::clone(&engine),
        "clear_unpinned",
        json!({ "confirm": true, "local_only": "yes" }),
    )
    .await
    .unwrap_err();
    assert!(err_type.contains("local_only"));

    let p1 = capture_text(&engine, "synthetic pinned alpha").await;
    let p2 = capture_text(&engine, "synthetic pinned beta").await;
    assert!(engine.set_pinned(p1.id, true).await.unwrap());
    assert!(engine.set_pinned(p2.id, true).await.unwrap());

    let u1 = capture_text(&engine, "synthetic unpinned one").await;
    let u2 = capture_text(&engine, "synthetic unpinned two").await;
    let u3 = capture_text(&engine, "synthetic unpinned three").await;

    let cleared = controls::handle(
        Arc::clone(&engine),
        "clear_unpinned",
        json!({ "confirm": true, "local_only": false }),
    )
    .await
    .expect("clear_unpinned");

    assert_eq!(cleared["cleared_count"], 3);
    assert_eq!(cleared["preserved_pinned_count"], 2);
    assert_eq!(cleared["local_only"], false);
    assert_eq!(cleared["undo_window_seconds"], 120);
    assert_eq!(cleared["status"]["storage"]["total_items"], 2);
    assert_eq!(cleared["status"]["storage"]["pinned_items"], 2);
    assert_eq!(cleared["status"]["storage"]["unpinned_items"], 0);

    let deleted_ids: Vec<String> = cleared["deleted_ids"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect();
    assert_eq!(deleted_ids.len(), 3);
    assert!(deleted_ids.contains(&u1.id.to_string()));
    assert!(deleted_ids.contains(&u2.id.to_string()));
    assert!(deleted_ids.contains(&u3.id.to_string()));
    assert!(!deleted_ids.contains(&p1.id.to_string()));
    assert!(!deleted_ids.contains(&p2.id.to_string()));

    // Malformed UUID in restore_items must fail cleanly BEFORE restoring anything.
    let bad_restore = controls::handle(
        Arc::clone(&engine),
        "restore_items",
        json!({ "item_ids": [deleted_ids[0], "not-a-valid-uuid"] }),
    )
    .await;
    assert!(bad_restore.is_err());
    let still_cleared = controls::handle(Arc::clone(&engine), "status", json!({}))
        .await
        .unwrap();
    assert_eq!(still_cleared["storage"]["unpinned_items"], 0);

    // Valid restore_items restores all 3 deleted items and counts unknown UUID as not_restored.
    let missing_uuid = Uuid::now_v7().to_string();
    let mut restore_batch = deleted_ids.clone();
    restore_batch.push(missing_uuid);

    let restored = controls::handle(
        Arc::clone(&engine),
        "restore_items",
        json!({ "item_ids": restore_batch }),
    )
    .await
    .expect("restore_items");
    assert_eq!(restored["restored_count"], 3);
    assert_eq!(restored["not_restored_count"], 1);
    assert_eq!(restored["status"]["storage"]["total_items"], 5);
    assert_eq!(restored["status"]["storage"]["pinned_items"], 2);
    assert_eq!(restored["status"]["storage"]["unpinned_items"], 3);

    // local_only=true delete + restore also works cleanly.
    let local_cleared = controls::handle(
        Arc::clone(&engine),
        "clear_unpinned",
        json!({ "confirm": true, "local_only": true }),
    )
    .await
    .expect("local_only clear_unpinned");
    assert_eq!(local_cleared["cleared_count"], 3);
    assert_eq!(local_cleared["local_only"], true);
    let local_restored = controls::handle(
        Arc::clone(&engine),
        "restore_items",
        json!({ "item_ids": local_cleared["deleted_ids"] }),
    )
    .await
    .expect("restore local_only deleted items");
    assert_eq!(local_restored["restored_count"], 3);
    assert_eq!(local_restored["status"]["storage"]["total_items"], 5);
}

#[tokio::test]
async fn clear_unpinned_paginates_beyond_250_items_without_offset_shift() {
    let _serial = global_registry_test_lock().lock().await;
    let dir = tempfile::tempdir().unwrap();
    let data_dir = dir.path().join("clear-unpinned-multipage");
    let (engine, _guard) = start_registered_engine(data_dir, "Synthetic Multipage").await;

    let pinned_count = 5usize;
    let unpinned_count = 260usize;
    let base_ts = now_unix_ms().saturating_sub(10_000);
    let mut pinned_ids = Vec::with_capacity(pinned_count);

    for i in 0..(pinned_count + unpinned_count) {
        let is_pinned = i % 53 == 0 && pinned_ids.len() < pinned_count;
        let text = format!("synthetic multipage clip #{i:03}");
        let bytes = text.into_bytes();
        let mut content_hash = [0u8; 32];
        content_hash[0..8].copy_from_slice(&(i as u64).to_le_bytes());
        content_hash[8] = if is_pinned { 1 } else { 2 };
        let hlc = HlcTimestamp::new(base_ts + i as u64, 0, engine.device_id());
        let id = Uuid::now_v7();
        if is_pinned {
            pinned_ids.push(id);
        }
        let rec = PasteRecord {
            id,
            origin_device_id: engine.device_id(),
            created_hlc: hlc,
            updated_hlc: hlc,
            primary_type: PasteType::Text,
            content_hash,
            representations: vec![PasteRepresentation {
                rep_type: PasteType::Text,
                mime_type: "text/plain; charset=utf-8".into(),
                inline_data: Some(bytes.clone()),
                blob_ref: None,
                size_bytes: bytes.len() as u64,
            }],
            source_app_id: None,
            source_app_name: Some("SyntheticPagination".into()),
            is_code_snippet: false,
            code_language: None,
            color_info: None,
            is_pinned,
            is_deleted: false,
            tags: Vec::new(),
            ocr_text: None,
            url_title: None,
            total_size_bytes: bytes.len() as u64,
            expires_at_ms: None,
            relay_seen: vec![engine.device_id()],
            otp_info: None,
        };
        engine
            .storage()
            .insert_paste_in_space(&rec, SpaceId::Personal, false, &[], true)
            .expect("insert synthetic item");
    }
    assert_eq!(pinned_ids.len(), pinned_count);

    let before = controls::handle(Arc::clone(&engine), "status", json!({}))
        .await
        .unwrap();
    assert_eq!(
        before["storage"]["total_items"],
        (pinned_count + unpinned_count) as u64
    );
    assert_eq!(before["storage"]["pinned_items"], pinned_count as u64);
    assert_eq!(before["storage"]["unpinned_items"], unpinned_count as u64);

    // Must page across offset=0 (250) and offset=250 (15) collecting ALL 260 unpinned IDs before deleting.
    let cleared = controls::handle(
        Arc::clone(&engine),
        "clear_unpinned",
        json!({ "confirm": true, "local_only": false }),
    )
    .await
    .expect("multipage clear_unpinned");

    assert_eq!(cleared["cleared_count"], unpinned_count as u64);
    assert_eq!(cleared["preserved_pinned_count"], pinned_count as u64);
    let deleted_ids = cleared["deleted_ids"].as_array().unwrap();
    assert_eq!(deleted_ids.len(), unpinned_count);
    assert_eq!(
        cleared["status"]["storage"]["total_items"],
        pinned_count as u64
    );
    assert_eq!(
        cleared["status"]["storage"]["pinned_items"],
        pinned_count as u64
    );
    assert_eq!(cleared["status"]["storage"]["unpinned_items"], 0);

    for pid in &pinned_ids {
        assert!(
            engine
                .storage()
                .get_item(*pid)
                .unwrap()
                .is_some_and(|r| !r.is_deleted && r.is_pinned),
            "pinned item {pid} must survive multipage clear_unpinned"
        );
        assert!(!deleted_ids
            .iter()
            .any(|v| v.as_str() == Some(&pid.to_string())));
    }
}

#[tokio::test]
async fn clear_finished_transfers_requires_confirm_and_preserves_active_and_saved_files() {
    let _serial = global_registry_test_lock().lock().await;
    let dir = tempfile::tempdir().unwrap();
    let dir_a = dir.path().join("peer-a");
    let dir_b = dir.path().join("peer-b");
    let dl_b = dir.path().join("peer-b-downloads");
    std::fs::create_dir_all(&dl_b).unwrap();

    let (engine_a, _guard_a) = start_registered_engine(dir_a, "Synthetic Peer A").await;
    let mut cfg_b = loopback_config(dir_b.clone(), "Synthetic Peer B");
    cfg_b.download_dir = dl_b.clone();
    cfg_b.auto_accept_file_transfers = true;
    controls::apply_persisted_config(&mut cfg_b);
    let engine_b = UniSyncEngine::start(cfg_b).await.unwrap();
    controls::register_engine(&engine_b, dir_b, Some(dl_b.clone()));
    let _guard_b = EngineGuard::new(Arc::clone(&engine_b));

    // Confirm guard check.
    let err = controls::handle(Arc::clone(&engine_b), "clear_finished_transfers", json!({}))
        .await
        .unwrap_err();
    assert_eq!(
        err,
        "Explicit confirmation is required to clear finished transfers."
    );

    // Pair the two synthetic loopback engines using a single PIN.
    let offer = engine_a
        .start_pairing_acceptor(PairingMode::Pin6, 60)
        .expect("start pairing");
    let pin = offer.pin6.expect("pin6");
    engine_b
        .pair_with_pin(engine_a.local_quic_addr(), &pin)
        .await
        .expect("pair engines");

    // Send synthetic file #1 -> auto-accepted & completed on engine_b.
    let src_dir = dir.path().join("sources");
    std::fs::create_dir_all(&src_dir).unwrap();
    let file1 = src_dir.join("synthetic-finished.txt");
    let file2 = src_dir.join("synthetic-pending.txt");
    std::fs::write(&file1, b"synthetic completed payload").unwrap();
    std::fs::write(&file2, b"synthetic pending payload").unwrap();

    let t1 = engine_a
        .send_files_to_peer(engine_b.device_id(), vec![file1], Some("done".into()))
        .await
        .expect("send transfer 1");

    // Wait up to 5s for transfer #1 to complete on engine_b.
    let mut saved_path: Option<PathBuf> = None;
    for _ in 0..100 {
        if let Some(snap) = engine_b.get_transfer(t1.transfer_id) {
            if snap.status == TransferStatus::Completed {
                saved_path = snap.saved_paths.first().cloned();
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let saved_path = saved_path.expect("transfer 1 completed and saved file on disk");
    assert!(Path::new(&saved_path).is_file());

    // Disable auto-accept on engine_b and send synthetic file #2 -> stays Offered (active).
    engine_b.set_transfer_config(false, Some(dl_b));
    let t2 = engine_a
        .send_files_to_peer(engine_b.device_id(), vec![file2], Some("pending".into()))
        .await
        .expect("send transfer 2");

    let mut saw_offered = false;
    for _ in 0..100 {
        if let Some(snap) = engine_b.get_transfer(t2.transfer_id) {
            if snap.status == TransferStatus::Offered {
                saw_offered = true;
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(saw_offered, "transfer 2 must remain active/offered");

    let before = controls::handle(Arc::clone(&engine_b), "status", json!({}))
        .await
        .unwrap();
    assert_eq!(before["transfers"]["completed_count"], 1);
    assert_eq!(before["transfers"]["finished_count"], 1);
    assert_eq!(before["transfers"]["active_count"], 1);
    assert_eq!(before["transfers"]["total_count"], 2);

    let cleared = controls::handle(
        Arc::clone(&engine_b),
        "clear_finished_transfers",
        json!({ "confirm": true }),
    )
    .await
    .expect("clear_finished_transfers");
    assert_eq!(cleared["cleared_count"], 1);
    assert_eq!(cleared["remaining_active_count"], 1);
    assert_eq!(cleared["status"]["transfers"]["finished_count"], 0);
    assert_eq!(cleared["status"]["transfers"]["active_count"], 1);
    assert_eq!(cleared["status"]["transfers"]["total_count"], 1);
    assert!(
        saved_path.is_file(),
        "clearing finished transfer history must never delete saved files"
    );
}

#[tokio::test]
async fn reset_pairing_lockout_requires_confirm_and_clears_real_lockout() {
    let _serial = global_registry_test_lock().lock().await;
    let dir = tempfile::tempdir().unwrap();
    let (acceptor, _guard_a) =
        start_registered_engine(dir.path().join("acceptor"), "Synthetic Acceptor").await;
    let (initiator, _guard_b) =
        start_registered_engine(dir.path().join("initiator"), "Synthetic Initiator").await;

    // Missing / false confirm is rejected with the exact contract error.
    let err = controls::handle(Arc::clone(&acceptor), "reset_pairing_lockout", json!({}))
        .await
        .unwrap_err();
    assert_eq!(
        err,
        "Explicit confirmation is required to reset the pairing lockout."
    );

    // Trigger real pairing lockout after MAX_PAIRING_FAILURES wrong PIN attempts.
    for _ in 0..MAX_PAIRING_FAILURES {
        let offer = acceptor
            .start_pairing_acceptor(PairingMode::Pin6, 60)
            .expect("issue fresh PIN before lockout");
        let real_pin = offer.pin6.expect("pin6");
        let wrong_pin = if real_pin == "000000" {
            "999999"
        } else {
            "000000"
        };
        let attempt = initiator
            .pair_with_pin(acceptor.local_quic_addr(), wrong_pin)
            .await;
        assert!(attempt.is_err(), "wrong PIN must fail");
    }

    let locked_err = acceptor
        .start_pairing_acceptor(PairingMode::Pin6, 60)
        .unwrap_err()
        .to_string();
    assert!(
        locked_err.to_ascii_lowercase().contains("locked out"),
        "expected lockout error, got: {locked_err}"
    );

    // Reset lockout via controls handler with confirm=true.
    let reset = controls::handle(
        Arc::clone(&acceptor),
        "reset_pairing_lockout",
        json!({ "confirm": true }),
    )
    .await
    .expect("reset_pairing_lockout");
    assert_eq!(reset["reset"], true);
    assert_eq!(reset["status"]["pairing_lockout"]["reset_supported"], true);

    // Pairing acceptor immediately works again after reset.
    let fresh = acceptor.start_pairing_acceptor(PairingMode::Pin6, 60);
    assert!(
        fresh.is_ok(),
        "pairing acceptor should issue a fresh PIN after reset"
    );
}

#[tokio::test]
async fn unknown_operation_and_unregister_engine_cleanup() {
    let _serial = global_registry_test_lock().lock().await;
    let dir = tempfile::tempdir().unwrap();
    let data_dir = dir.path().join("cleanup-vault");
    let (engine, _guard) = start_registered_engine(data_dir, "Synthetic Cleanup").await;

    let err = controls::handle(Arc::clone(&engine), "does_not_exist", json!({}))
        .await
        .unwrap_err();
    assert_eq!(err, "Unsupported controls operation: does_not_exist");

    let before = controls::handle(Arc::clone(&engine), "status", json!({}))
        .await
        .unwrap();
    assert_eq!(before["storage"]["data_dir_known"], true);
    assert_eq!(before["policy"]["persisted"], true);

    controls::unregister_engine(&engine);

    let after = controls::handle(Arc::clone(&engine), "status", json!({}))
        .await
        .unwrap();
    assert_eq!(after["storage"]["data_dir_known"], false);
    assert_eq!(after["policy"]["persisted"], false);
    assert_eq!(after["storage"]["total_bytes"], 0);
}
