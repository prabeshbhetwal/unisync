// Exercise the production dispatcher with synthetic, temporary loopback profiles.
#[path = "../src/workspace/controls.rs"]
mod controls;

use serde_json::{json, Value};
use std::{fs, path::Path, sync::Arc, time::Duration};
use tempfile::tempdir;
use unisync_core::{
    now_unix_ms, ClipboardProbe, EngineConfig, SpaceScope, TransferStatus, UniSyncEngine,
    MAX_PAIRING_FAILURES,
};
use unisync_protocol::{OtpChannel, OtpInfo, PairingMode, PlatformKind, SpaceId};
use uuid::Uuid;

fn config(dir: &Path) -> EngineConfig {
    let mut cfg = EngineConfig::default_for(
        dir.into(),
        "Synthetic controls".into(),
        PlatformKind::Android,
    );
    cfg.bind_addr = "127.0.0.1:0".parse().unwrap();
    cfg.enable_mdns = false;
    cfg.enable_iroh = false;
    cfg.enable_clipboard_download_worker = false;
    cfg.url_previews_enabled = false;
    controls::apply_persisted_config(&mut cfg);
    cfg
}

async fn call(engine: &Arc<UniSyncEngine>, op: &str, args: Value) -> Result<Value, String> {
    controls::handle(Arc::clone(engine), op, args).await
}

#[tokio::test]
async fn local_clear_requires_current_confirmed_preview_and_never_crosses_spaces() {
    const PREVIEW: &str = "preview_clear_unpinned_local";
    const CLEAR: &str = "clear_unpinned_local";
    let dir = tempdir().unwrap();
    let engine = UniSyncEngine::start(config(dir.path())).await.unwrap();
    async fn capture(engine: &Arc<UniSyncEngine>, text: &str) -> Uuid {
        engine
            .capture_manual_text(text.into(), None, None, &ClipboardProbe::default())
            .await
            .unwrap()
            .unwrap()
            .id
    }
    let personal = capture(&engine, "synthetic personal").await;
    let work = capture(&engine, "synthetic other space").await;
    engine
        .storage()
        .set_item_space(work, SpaceId::Work, true)
        .unwrap();
    let mut otp = engine.storage().get_item(personal).unwrap().unwrap();
    otp.id = Uuid::new_v4();
    otp.otp_info = Some(OtpInfo {
        code: "000000".into(),
        normalized_code: "000000".into(),
        service_name: None,
        domain_hint: None,
        channel: OtpChannel::Clipboard,
        sender_label: None,
        confidence: 100,
        consumed_at_ms: None,
        badge_expires_at_ms: None,
    });
    engine
        .storage()
        .insert_or_merge_paste(&otp, &[], false)
        .unwrap();
    let preview = call(&engine, PREVIEW, json!({})).await.unwrap();
    assert_eq!(preview["space"], "Personal");
    assert_eq!(preview["count"], 1);
    assert!(call(&engine, CLEAR, json!({"token":preview["token"]}))
        .await
        .is_err());
    assert!(call(&engine, CLEAR, json!({"confirm":true})).await.is_err());
    let old = json!({"confirm":true,"token":preview["token"]});
    engine.set_spaces_enabled(true).unwrap();
    assert!(call(&engine, PREVIEW, json!({})).await.is_err());
    engine.set_active_space_scope(SpaceScope::Personal).unwrap();
    assert!(call(&engine, CLEAR, old).await.is_err());
    async fn review(engine: &Arc<UniSyncEngine>) -> Value {
        let p = call(engine, PREVIEW, json!({})).await.unwrap();
        json!({"confirm":true,"token":p["token"]})
    }
    let before_change = review(&engine).await;
    engine.set_active_space_scope(SpaceScope::Work).unwrap();
    assert!(call(&engine, CLEAR, before_change).await.is_err());
    let before_lock = review(&engine).await;
    engine.set_work_safe(true).unwrap();
    assert!(call(&engine, PREVIEW, json!({})).await.is_err());
    assert!(call(&engine, CLEAR, before_lock).await.is_err());
    engine.set_work_safe(false).unwrap();
    engine.set_active_space_scope(SpaceScope::Personal).unwrap();

    let before_insert = review(&engine).await;
    let added = capture(&engine, "synthetic addition").await;
    assert!(call(&engine, CLEAR, before_insert).await.is_err());
    let before_edit = review(&engine).await;
    assert!(engine
        .edit_text(personal, "synthetic revision".into(), None)
        .await
        .unwrap());
    assert!(call(&engine, CLEAR, before_edit).await.is_err());
    let before_pin = review(&engine).await;
    assert!(engine.set_pinned(added, true).await.unwrap());
    assert!(call(&engine, CLEAR, before_pin).await.is_err());
    for id in [personal, work, otp.id, added] {
        assert!(engine.storage().is_clipboard_item_visible(id).unwrap());
    }
    let confirmed = review(&engine).await;
    let result = call(&engine, CLEAR, confirmed.clone()).await.unwrap();
    assert_eq!(result["cleared_count"], 1);
    assert!(!engine
        .storage()
        .is_clipboard_item_visible(personal)
        .unwrap());
    assert!(call(&engine, CLEAR, confirmed).await.is_err());
    for id in [work, otp.id, added] {
        assert!(engine.storage().is_clipboard_item_visible(id).unwrap());
    }
    engine.shutdown();
}

#[test]
fn startup_never_replaces_existing_limits_with_guessed_values() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("storage_controls.json");
    let mut cfg = config(dir.path());
    cfg.media_ttl_ms = 37 * 86_400_000;
    cfg.max_storage_bytes = 987 * 1_048_576;
    let original = (cfg.media_ttl_ms, cfg.max_storage_bytes);
    controls::apply_persisted_config(&mut cfg);
    assert_eq!((cfg.media_ttl_ms, cfg.max_storage_bytes), original);
    for raw in [
        "{",
        r#"{"version":1,"media_ttl_days":2}"#,
        r#"{"version":1,"media_ttl_days":0,"max_storage_mb":128}"#,
        r#"{"version":1,"media_ttl_days":7,"max_storage_mb":-1}"#,
        r#"{"version":2,"media_ttl_days":7,"max_storage_mb":2048}"#,
    ] {
        fs::write(&file, raw).unwrap();
        controls::apply_persisted_config(&mut cfg);
        assert_eq!((cfg.media_ttl_ms, cfg.max_storage_bytes), original);
        assert_eq!(fs::read_to_string(&file).unwrap(), raw);
    }
}

#[tokio::test]
async fn policy_round_trips_and_work_safe_hides_usage_and_guards_global_actions() {
    let dir = tempdir().unwrap();
    let profile = dir.path().join("vault");
    let mut cfg = config(&profile);
    cfg.download_dir = dir.path().join("custom-downloads");
    let engine = UniSyncEngine::start(cfg).await.unwrap();
    let status = call(&engine, "status", json!({})).await.unwrap();
    assert_eq!(status["policy"]["media_ttl_days"], 7);
    assert_eq!(status["policy"]["max_storage_mb"], 2048);
    assert!(status["storage"]["database_bytes"].as_u64().unwrap() > 0);
    assert!(status["storage"]["received_transfers_bytes"].is_null());
    assert!(status["storage"].get("usage_percent").is_none());
    assert!(status["storage"].get("active_otps").is_none());
    assert_eq!(status["max_pairing_failures"], MAX_PAIRING_FAILURES);
    for op in [
        "set_policy",
        "run_gc",
        "clear_finished_transfers",
        "reset_pairing_lockout",
    ] {
        assert!(call(&engine, op, json!({"confirm":false})).await.is_err());
    }
    assert!(call(&engine, "unknown", json!({"confirm":true}))
        .await
        .is_err());
    for (days, limit) in [(0, 128), (366, 128), (7, 127), (7, 102401)] {
        let args = json!({"confirm":true,"media_ttl_days":days,"max_storage_mb":limit});
        assert!(call(&engine, "set_policy", args).await.is_err());
    }
    let file = profile.join("storage_controls.json");
    assert!(!file.exists());
    let args = json!({"confirm":true,"media_ttl_days":365,"max_storage_mb":102400});
    let saved = call(&engine, "set_policy", args.clone()).await.unwrap();
    assert_eq!(saved["status"]["policy"]["media_ttl_days"], 365);
    let restarted = config(&profile);
    assert_eq!(restarted.media_ttl_ms, 365u64 * 86_400_000);
    assert_eq!(restarted.max_storage_bytes, 102_400u64 * 1_048_576);
    engine.set_work_safe(true).unwrap();
    let locked = call(&engine, "status", json!({})).await.unwrap();
    assert_eq!(locked["work_safe"], true);
    assert!(locked["storage"].is_null());
    assert!(call(&engine, "set_policy", args.clone()).await.is_err());
    assert!(call(&engine, "run_gc", json!({"confirm":true}))
        .await
        .is_err());
    engine.set_work_safe(false).unwrap();
    fs::write(&file, b"unreadable").unwrap();
    assert!(call(&engine, "set_policy", args).await.is_err());
    assert_eq!(fs::read(&file).unwrap(), b"unreadable");
    engine.shutdown();
}

#[tokio::test]
async fn cleanup_uses_the_saved_live_policy_and_preserves_protected_items() {
    let dir = tempdir().unwrap();
    let engine = UniSyncEngine::start(config(&dir.path().join("vault")))
        .await
        .unwrap();
    let file = dir.path().join("fixture.txt");
    fs::write(&file, b"synthetic file content").unwrap();
    let recent = engine
        .capture_manual_files(vec![file], &ClipboardProbe::default())
        .await
        .unwrap()
        .unwrap();
    let mut old = recent.clone();
    old.id = Uuid::new_v4();
    old.created_hlc.physical_ms = now_unix_ms() - 3 * 86_400_000;
    old.updated_hlc = old.created_hlc;
    let mut owned = old.clone();
    owned.id = Uuid::new_v4();
    old.origin_device_id = unisync_protocol::DeviceId([21; 16]);
    old.created_hlc.node_id = old.origin_device_id;
    old.updated_hlc = old.created_hlc;
    let mut pinned = old.clone();
    pinned.id = Uuid::new_v4();
    pinned.is_pinned = true;
    let mut tagged = old.clone();
    tagged.id = Uuid::new_v4();
    tagged.tags = vec!["synthetic".into()];
    for item in [&old, &owned, &pinned, &tagged] {
        engine
            .storage()
            .insert_or_merge_paste(item, &[], false)
            .unwrap();
    }
    call(
        &engine,
        "set_policy",
        json!({"confirm":true,"media_ttl_days":1,"max_storage_mb":128}),
    )
    .await
    .unwrap();
    assert!(call(&engine, "run_gc", json!({})).await.is_err());
    assert!(engine.storage().get_item(old.id).unwrap().is_some());
    let result = call(&engine, "run_gc", json!({"confirm":true}))
        .await
        .unwrap();
    assert!(result["wal_checkpointed"].is_boolean());
    assert!(engine.storage().get_item(old.id).unwrap().is_none());
    for item in [&recent, &owned, &pinned, &tagged] {
        assert!(engine.storage().get_item(item.id).unwrap().is_some());
    }
    assert!(engine.blob_store().has_blob(&recent.content_hash));
    engine.shutdown();
}

#[tokio::test]
async fn clearing_requires_resume_warning_and_preserves_offers_and_saved_files() {
    let dir = tempdir().unwrap();
    let sender = UniSyncEngine::start(config(&dir.path().join("sender")))
        .await
        .unwrap();
    let mut cfg = config(&dir.path().join("receiver"));
    cfg.auto_accept_file_transfers = true;
    let receiver = UniSyncEngine::start(cfg).await.unwrap();
    let offer = sender
        .start_pairing_acceptor(PairingMode::Pin6, 60)
        .unwrap();
    receiver
        .pair_with_pin(sender.local_quic_addr(), &offer.pin6.unwrap())
        .await
        .unwrap();

    let source = |name: &str| {
        let path = dir.path().join(name);
        fs::write(&path, b"synthetic transfer").unwrap();
        path
    };
    let wait_for = |id, expected| {
        let engine = Arc::clone(&receiver);
        tokio::time::timeout(Duration::from_secs(15), async move {
            loop {
                if let Some(item) = engine.get_transfer(id) {
                    if item.status == expected {
                        break item;
                    }
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
    };
    let first = sender
        .send_files_to_peer(receiver.device_id(), vec![source("finished.txt")], None)
        .await
        .unwrap();
    let completed = wait_for(first.transfer_id, TransferStatus::Completed)
        .await
        .unwrap();
    receiver.set_transfer_config(false, None);
    let second = sender
        .send_files_to_peer(receiver.device_id(), vec![source("pending.txt")], None)
        .await
        .unwrap();
    wait_for(second.transfer_id, TransferStatus::Offered)
        .await
        .unwrap();
    let op = "clear_finished_transfers";
    assert!(call(&receiver, op, json!({"confirm":true})).await.is_err());
    assert!(receiver.get_transfer(first.transfer_id).is_some());
    let result = call(&receiver, op, json!({"confirm":true,"discard_failed":true}))
        .await
        .unwrap();
    assert_eq!(result["cleared_count"], 1);
    assert_eq!(result["uncleared_count"], 0);
    assert_eq!(result["status"]["transfers"]["active_count"], 1);
    assert_eq!(result["status"]["transfers"]["finished_count"], 0);
    assert_eq!(
        fs::read(&completed.saved_paths[0]).unwrap(),
        b"synthetic transfer"
    );
    sender.shutdown();
    receiver.shutdown();
}

#[tokio::test]
async fn confirmed_reset_reenables_pairing_after_lockout() {
    let dir = tempdir().unwrap();
    let acceptor = UniSyncEngine::start(config(&dir.path().join("acceptor")))
        .await
        .unwrap();
    let initiator = UniSyncEngine::start(config(&dir.path().join("initiator")))
        .await
        .unwrap();
    for _ in 0..MAX_PAIRING_FAILURES {
        let offer = acceptor
            .start_pairing_acceptor(PairingMode::Pin6, 60)
            .unwrap();
        let wrong_pin = if offer.pin6.as_deref() == Some("000000") {
            "999999"
        } else {
            "000000"
        };
        assert!(initiator
            .pair_with_pin(acceptor.local_quic_addr(), wrong_pin)
            .await
            .is_err());
    }
    assert!(acceptor
        .start_pairing_acceptor(PairingMode::Pin6, 60)
        .is_err());
    let result = call(&acceptor, "reset_pairing_lockout", json!({"confirm":true}))
        .await
        .unwrap();
    assert_eq!(result["reset"], true);
    assert!(acceptor
        .start_pairing_acceptor(PairingMode::Pin6, 60)
        .is_ok());
    acceptor.shutdown();
    initiator.shutdown();
}
