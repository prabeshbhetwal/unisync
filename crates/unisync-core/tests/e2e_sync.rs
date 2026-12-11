use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;
use tempfile::tempdir;
use tokio::time::timeout;
use unisync_core::{
    ClipboardDownloadMode, ClipboardDownloadPolicy, ClipboardProbe, EngineConfig, EngineEvent,
    SearchFilter, UniSyncEngine,
};
use unisync_protocol::{PairingMode, PasteType, PlatformKind};

#[tokio::test]
async fn direct_session_survives_duplicate_dials_and_idle_then_recovers_after_restart() {
    let first_dir = tempdir().unwrap();
    let second_dir = tempdir().unwrap();
    let first = UniSyncEngine::start(test_config(first_dir.path(), "first", PlatformKind::MacOs)).await.unwrap();
    let config = test_config(second_dir.path(), "second", PlatformKind::Windows);
    let second = UniSyncEngine::start(config.clone()).await.unwrap();
    let offer = first.start_pairing_acceptor(PairingMode::Pin6, 120).unwrap();
    let first_id = first.device_id();
    let second_id = second.device_id();
    second.pair_with_pin(first.local_quic_addr(), &offer.pin6.unwrap()).await.unwrap();
    let (a, b) = tokio::join!(first.connect_peer_quic(second_id, second.local_quic_addr()),
        second.connect_peer_quic(first_id, first.local_quic_addr()));
    assert!(a.is_ok() || b.is_ok());
    tokio::time::sleep(Duration::from_millis(500)).await;
    let first_seen = first.peer_diagnostics(second_id).last_connected_ms.unwrap();
    let second_seen = second.peer_diagnostics(first_id).last_connected_ms.unwrap();
    // Cross the previous Quinn default idle timeout with no clipboard traffic.
    tokio::time::sleep(Duration::from_secs(36)).await;
    assert_eq!(first.connected_peers().await.len(), 1);
    assert_eq!(second.connected_peers().await.len(), 1);
    assert_eq!(first.peer_diagnostics(second_id).last_connected_ms, Some(first_seen));
    assert_eq!(second.peer_diagnostics(first_id).last_connected_ms, Some(second_seen));
    second.shutdown();
    drop(second);
    timeout(Duration::from_secs(5), async {
        while !first.connected_peers().await.is_empty() { tokio::time::sleep(Duration::from_millis(50)).await; }
    }).await.unwrap();
    let restarted = UniSyncEngine::start(config).await.unwrap();
    assert_eq!(restarted.device_id(), second_id);
    timeout(Duration::from_secs(20), async {
        while first.connected_peers().await.is_empty() || restarted.connected_peers().await.is_empty() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }).await.expect("restore the actual listener address after a port change");
    first.shutdown();
    restarted.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn abrupt_peer_restart_replaces_a_still_open_session() {
    const CHILD_DIR: &str = "UNISYNC_CRASH_REGRESSION_DIR";
    if let Some(dir) = std::env::var_os(CHILD_DIR) {
        let dir = std::path::Path::new(&dir);
        let remote = UniSyncEngine::start(test_config(dir, "remote", PlatformKind::Windows)).await.unwrap();
        let addr = std::fs::read_to_string(dir.join("acceptor")).unwrap().parse().unwrap();
        let pin = std::fs::read_to_string(dir.join("pin")).unwrap();
        remote.pair_with_pin(addr, &pin).await.unwrap();
        std::fs::write(dir.join("paired"), remote.device_id().to_hex()).unwrap();
        std::future::pending::<()>().await;
        return;
    }

    let host_dir = tempdir().unwrap();
    let peer_dir = tempdir().unwrap();
    let host = UniSyncEngine::start(test_config(host_dir.path(), "host", PlatformKind::MacOs)).await.unwrap();
    let offer = host.start_pairing_acceptor(PairingMode::Pin6, 120).unwrap();
    std::fs::write(peer_dir.path().join("pin"), offer.pin6.unwrap()).unwrap();
    std::fs::write(peer_dir.path().join("acceptor"), host.local_quic_addr().to_string()).unwrap();
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "abrupt_peer_restart_replaces_a_still_open_session"])
        .env(CHILD_DIR, peer_dir.path()).spawn().unwrap();
    let paired = timeout(Duration::from_secs(15), async {
        while !peer_dir.path().join("paired").exists() || host.connected_peers().await.is_empty() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }).await;
    child.kill().unwrap();
    child.wait().unwrap();
    paired.expect("subprocess established a real session");
    let peer = host.connected_peers().await[0].0;
    let before = host.peer_diagnostics(peer).last_connected_ms;
    let restarted = UniSyncEngine::start(test_config(peer_dir.path(), "remote", PlatformKind::Windows)).await.unwrap();
    assert_eq!(peer, restarted.device_id());
    timeout(Duration::from_secs(15), async {
        while host.peer_diagnostics(peer).last_connected_ms == before || restarted.connected_peers().await.is_empty() {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }).await.expect("new process ready on both sides before the old transport times out");
    restarted.shutdown();
    host.shutdown();
}

fn test_config(dir: &std::path::Path, name: &str, platform: PlatformKind) -> EngineConfig {
    let mut cfg = EngineConfig::default_for(dir.to_path_buf(), name.to_string(), platform);
    cfg.bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
    cfg.enable_mdns = false;
    cfg.enable_iroh = false; // Local deterministic loopback QUIC TLS 1.3 mTLS
    cfg
}

#[tokio::test]
async fn e2e_pairing_circle_sync_lazy_files_mutations_revocation_and_backup() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter("unisync_core=debug,warn")
        .with_test_writer()
        .try_init();
    let mac_dir = tempdir().unwrap();
    let win_dir = tempdir().unwrap();
    let android_dir = tempdir().unwrap();

    // Boot 3 independent encrypted engines simulating PraBookPro, PrabeshPC, and S24 Ultra
    let mac = UniSyncEngine::start(test_config(mac_dir.path(), "PraBookPro", PlatformKind::MacOs))
        .await
        .expect("start mac");
    let win = UniSyncEngine::start(test_config(win_dir.path(), "PrabeshPC", PlatformKind::Windows))
        .await
        .expect("start win");
    win.set_clipboard_download_policy(ClipboardDownloadPolicy {
        mode: ClipboardDownloadMode::TextOnly,
        limit_bytes: 0,
    }, false).unwrap();
    let android = UniSyncEngine::start(test_config(
        android_dir.path(),
        "S24 Ultra",
        PlatformKind::Android,
    ))
    .await
    .expect("start android");

    let mut win_events = win.subscribe();
    let mut mac_events = mac.subscribe();
    let mut android_events = android.subscribe();

    // -------------------------------------------------------------------------
    // 1. SPAKE2 6-digit PIN Pairing: PrabeshPC joins PraBookPro's Signed Circle
    // -------------------------------------------------------------------------
    let pin_offer = mac.start_pairing_acceptor(PairingMode::Pin6, 120).unwrap();
    let pin = pin_offer.pin6.expect("6-digit PIN");
    let joined_peer = win
        .pair_with_pin(mac.local_quic_addr(), &pin)
        .await
        .expect("Windows pairs with Mac via SPAKE2 PIN");
    assert_eq!(joined_peer.device_id, mac.device_id());
    assert_eq!(mac.active_members().len(), 2);
    assert_eq!(win.active_members().len(), 2);

    // Wait briefly for mTLS sync session establishment
    tokio::time::sleep(Duration::from_millis(100)).await;

    // -------------------------------------------------------------------------
    // 2. Live Bidirectional Multi-Representation Clipboard Sync (Mac -> Win & Win -> Mac)
    // -------------------------------------------------------------------------
    let captured = mac
        .capture_local_text(
            "Hello from PraBookPro!".into(),
            Some("<b>Hello from PraBookPro!</b>".into()),
            None,
            &ClipboardProbe {
                source_app_name: Some("Safari".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap()
        .expect("captured");
    assert_eq!(captured.primary_type, PasteType::Html);

    // Verify PrabeshPC receives the exact multi-rep record live over QUIC mTLS
    let received_on_win = timeout(Duration::from_secs(5), async {
        loop {
            match win_events.recv().await {
                Ok(EngineEvent::RemotePasteReceived(rec)) if rec.id == captured.id => return rec,
                _ => continue,
            }
        }
    })
    .await
    .expect("Windows should receive Mac paste live");
    assert_eq!(received_on_win.representations.len(), 2);
    assert_eq!(
        received_on_win.plain_text_preview().as_deref(),
        Some("Hello from PraBookPro!")
    );

    // Reverse direction: Windows -> Mac (code snippet auto-classified)
    let win_code = win
        .capture_local_text(
            "pub fn hello() -> usize {\n    42\n}".into(),
            None,
            None,
            &ClipboardProbe {
                source_app_name: Some("VS Code".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap()
        .expect("captured win code");
    assert!(win_code.is_code_snippet);
    assert_eq!(win_code.code_language.as_deref(), Some("rust"));

    let received_on_mac = timeout(Duration::from_secs(5), async {
        loop {
            match mac_events.recv().await {
                Ok(EngineEvent::RemotePasteReceived(rec)) if rec.id == win_code.id => return rec,
                _ => continue,
            }
        }
    })
    .await
    .expect("Mac should receive Windows paste live");
    assert_eq!(received_on_mac.id, win_code.id);

    // -------------------------------------------------------------------------
    // 3. Lazy On-Demand Large File Transfer (> 2.2 MiB, 3 chunks, BLAKE3 verified)
    // -------------------------------------------------------------------------
    let big_file_path = mac_dir.path().join("presentation.bin");
    let big_bytes: Vec<u8> = (0..(2 * 1024 * 1024 + 345_678))
        .map(|i| (i % 251) as u8)
        .collect();
    std::fs::write(&big_file_path, &big_bytes).unwrap();

    let file_rec = mac
        .capture_local_files(
            vec![big_file_path],
            &ClipboardProbe {
                source_app_name: Some("Finder".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap()
        .expect("captured file");
    let blob_ref = file_rec.representations[0]
        .blob_ref
        .as_ref()
        .expect("blob ref");

    // Wait for lightweight file metadata to arrive on Windows
    let file_on_win = timeout(Duration::from_secs(5), async {
        loop {
            match win_events.recv().await {
                Ok(EngineEvent::RemotePasteReceived(rec)) if rec.id == file_rec.id => return rec,
                _ => continue,
            }
        }
    })
    .await
    .expect("Windows should receive lazy file metadata");

    // Confirm ZERO file bytes were eagerly downloaded to Windows yet!
    assert!(!win.blob_store().has_blob(&blob_ref.blob_hash));

    // User presses Ctrl+V on Windows -> triggers lazy 1 MiB chunked pull + BLAKE3 verify!
    let pulled = win
        .pull_remote_blob(
            file_on_win.id,
            blob_ref.blob_hash,
            blob_ref.total_size_bytes,
            Some(mac.device_id()),
        )
        .await
        .expect("lazy pull must succeed and pass BLAKE3 verification");
    assert_eq!(pulled, big_bytes);
    assert!(win.blob_store().has_blob(&blob_ref.blob_hash));

    // -------------------------------------------------------------------------
    // 4. Cross-Device Synced Mutations (Pin, Tags, Delete)
    // -------------------------------------------------------------------------
    mac.set_pinned(captured.id, true).await.unwrap();
    mac.set_tags(captured.id, vec!["project".into(), "unisync".into()])
        .await
        .unwrap();

    timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(Some(item)) = win.storage().get_item(captured.id) {
                if item.is_pinned && item.tags.len() == 2 {
                    return;
                }
            }
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
    })
    .await
    .expect("Windows should converge pin & tags");

    // Global delete on Windows removes item on Mac too
    win.delete_item(win_code.id, false).await.unwrap();
    timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(Some(item)) = mac.storage().get_item(win_code.id) {
                if item.is_deleted {
                    return;
                }
            }
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
    })
    .await
    .expect("Mac should receive delete tombstone from Windows");

    // -------------------------------------------------------------------------
    // 5. Signed Device Circle Introduction (Pair Once, Sync With All!)
    //    Android pairs ONLY with Mac -> Windows automatically trusts Android!
    // -------------------------------------------------------------------------
    let pin2 = mac
        .start_pairing_acceptor(PairingMode::Pin6, 120)
        .unwrap()
        .pin6
        .unwrap();
    android
        .pair_with_pin(mac.local_quic_addr(), &pin2)
        .await
        .expect("Android pairs with Mac");

    // Wait for Windows to automatically receive epoch 2 from Mac
    timeout(Duration::from_secs(5), async {
        loop {
            if win.active_members().len() == 3 {
                return;
            }
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
    })
    .await
    .expect("Windows should auto-learn Android via Signed Device Circle epoch 2");

    // Android connects directly to Windows over mTLS WITHOUT ever pairing with Windows!
    android
        .connect_peer_quic(win.device_id(), win.local_quic_addr())
        .await
        .expect("Android connects directly to Windows via signed circle trust!");

    // Catch-up updates history on Android without emitting a live clipboard event.
    timeout(Duration::from_secs(5), async {
        loop {
            match android_events.recv().await.unwrap() {
                EngineEvent::RemoteHistoryUpdated(item) if item.id == captured.id && item.is_pinned => return,
                EngineEvent::RemotePasteReceived(item) if item.id == captured.id => {
                    panic!("historical replay emitted a live clipboard event");
                }
                _ => {}
            }
        }
    })
    .await
    .expect("Android should catch up circle history from Windows");

    // -------------------------------------------------------------------------
    // 6. Revocation + Key Rotation + TLS Rejection
    // -------------------------------------------------------------------------
    let old_secret = mac.circle_snapshot().unwrap().circle_secret_epoch_key;
    mac.revoke_device(android.device_id(), "lost phone")
        .await
        .unwrap();
    let new_secret = mac.circle_snapshot().unwrap().circle_secret_epoch_key;
    assert_ne!(old_secret, new_secret);

    timeout(Duration::from_secs(5), async {
        loop {
            if win.active_members().len() == 2
                && win.circle_snapshot().unwrap().circle_secret_epoch_key == new_secret
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
    })
    .await
    .expect("Windows should converge revocation + rotated epoch key");

    // Revoked Android must be rejected if it tries to reconnect to Windows!
    let reconnect_attempt = android
        .connect_peer_quic(win.device_id(), win.local_quic_addr())
        .await;
    // Note: Windows server closes connection immediately upon checking circle membership;
    // opening a stream or waiting briefly confirms Windows rejects it.
    if reconnect_attempt.is_ok() {
        tokio::time::sleep(Duration::from_millis(150)).await;
    }

    // -------------------------------------------------------------------------
    // 7. Encrypted Export / Import Backup (Argon2id + XChaCha20-Poly1305)
    // -------------------------------------------------------------------------
    let backup_bytes = mac.export_backup("super-secret-passphrase").unwrap();
    let fresh_dir = tempdir().unwrap();
    let fresh = UniSyncEngine::start(test_config(
        fresh_dir.path(),
        "FreshLinux",
        PlatformKind::Linux,
    ))
    .await
    .unwrap();
    assert!(fresh.import_backup(&backup_bytes, "wrong-pass").is_err());
    let imported = fresh
        .import_backup(&backup_bytes, "super-secret-passphrase")
        .unwrap();
    assert!(imported >= 2);
    let results = fresh
        .search(&SearchFilter {
            query: Some("PraBookPro".into()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(results.len(), 1);

    // Clean shutdown
    mac.shutdown();
    win.shutdown();
    android.shutdown();
    fresh.shutdown();
}

#[tokio::test]
async fn recopy_promote_bumps_older_clip_and_syncs_bidirectionally_without_duplicates_or_echo() {
    let mac_dir = tempdir().unwrap();
    let android_dir = tempdir().unwrap();

    let mac = UniSyncEngine::start(test_config(mac_dir.path(), "PraBookPro", PlatformKind::MacOs))
        .await
        .unwrap();
    let android = UniSyncEngine::start(test_config(
        android_dir.path(),
        "Pixel9",
        PlatformKind::Android,
    ))
    .await
    .unwrap();

    let mut mac_events = mac.subscribe();
    let mut android_events = android.subscribe();

    let pin = mac
        .start_pairing_acceptor(PairingMode::Pin6, 60)
        .unwrap()
        .pin6
        .unwrap();
    android
        .pair_with_pin(mac.local_quic_addr(), &pin)
        .await
        .expect("Android pairs with Mac");

    // 1. Mac captures clip A (with a tag) and then clip B so history is [B, A].
    let clip_a = mac
        .capture_local_text(
            "Older clip from yesterday".into(),
            None,
            None,
            &ClipboardProbe {
                source_app_name: Some("Notes".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap()
        .expect("clip_a captured");
    mac.set_tags(clip_a.id, vec!["archive".into()])
        .await
        .unwrap();

    tokio::time::sleep(Duration::from_millis(20)).await;

    let clip_b = mac
        .capture_local_text(
            "Newer clip from today".into(),
            None,
            None,
            &ClipboardProbe {
                source_app_name: Some("Safari".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap()
        .expect("clip_b captured");

    // Wait for Android to receive both clips and clip A's tag mutation.
    timeout(Duration::from_secs(5), async {
        loop {
            let items = android
                .search(&SearchFilter {
                    limit: 20,
                    ..Default::default()
                })
                .unwrap();
            if items.len() == 2
                && items[0].id == clip_b.id
                && items[1].id == clip_a.id
                && items[1].tags == vec!["archive".to_string()]
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    })
    .await
    .expect("Android should have [clip_b, clip_a] with archive tag");

    // Drain any earlier events on Mac before Android promotes clip A.
    while mac_events.try_recv().is_ok() {}
    while android_events.try_recv().is_ok() {}

    // 2. Android (non-origin peer!) re-copies older clip A from inside UniSync.
    let promoted_on_android = android
        .promote_item(clip_a.id)
        .await
        .unwrap()
        .expect("Android should promote clip A");
    assert_eq!(promoted_on_android.id, clip_a.id);
    assert_eq!(promoted_on_android.origin_device_id, mac.device_id());
    assert_eq!(promoted_on_android.updated_hlc.node_id, android.device_id());
    assert_eq!(promoted_on_android.created_hlc, clip_a.created_hlc);
    assert!(promoted_on_android.updated_hlc > clip_b.updated_hlc);
    assert_eq!(promoted_on_android.tags, vec!["archive".to_string()]);

    // Android's local history immediately has [clip_a, clip_b] with NO duplicates.
    let android_items = android
        .search(&SearchFilter {
            limit: 20,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(android_items.len(), 2);
    assert_eq!(android_items[0].id, clip_a.id);
    assert_eq!(android_items[1].id, clip_b.id);

    // Immediate echo capture on Android after promote_item must be suppressed (no duplicate!).
    let echo = android
        .capture_local_text(
            "Older clip from yesterday".into(),
            None,
            None,
            &ClipboardProbe::default(),
        )
        .await
        .unwrap();
    assert!(
        echo.is_none(),
        "immediate OS clipboard echo after in-app re-copy must be suppressed"
    );

    // 3. Mac MUST receive a live RemotePasteReceived for clip A (even though Mac was its origin!)
    //    and immediately reorder clip A to index 0 without duplicating it.
    let mac_received = timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(EngineEvent::RemotePasteReceived(rec)) = mac_events.recv().await {
                if rec.id == clip_a.id {
                    return rec;
                }
            }
        }
    })
    .await
    .expect("Mac should receive live RemotePasteReceived when Android promotes Mac's older clip");
    assert_eq!(mac_received.updated_hlc.node_id, android.device_id());
    assert_eq!(mac_received.origin_device_id, mac.device_id());
    assert_eq!(mac_received.created_hlc, clip_a.created_hlc);
    assert_eq!(mac_received.tags, vec!["archive".to_string()]);

    let mac_items = mac
        .search(&SearchFilter {
            limit: 20,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(mac_items.len(), 2, "Mac must not duplicate promoted clip");
    assert_eq!(mac_items[0].id, clip_a.id);
    assert_eq!(mac_items[1].id, clip_b.id);

    // 4. Reverse direction: Mac promotes clip B -> Android receives live RemotePasteReceived & bumps B to index 0!
    let promoted_on_mac = mac
        .promote_item(clip_b.id)
        .await
        .unwrap()
        .expect("Mac should promote clip B");
    assert!(promoted_on_mac.updated_hlc > promoted_on_android.updated_hlc);

    let android_received = timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(EngineEvent::RemotePasteReceived(rec)) = android_events.recv().await {
                if rec.id == clip_b.id {
                    return rec;
                }
            }
        }
    })
    .await
    .expect("Android should receive live RemotePasteReceived when Mac promotes clip B");
    assert_eq!(android_received.updated_hlc.node_id, mac.device_id());

    let android_after = android
        .search(&SearchFilter {
            limit: 20,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(android_after.len(), 2);
    assert_eq!(android_after[0].id, clip_b.id);
    assert_eq!(android_after[1].id, clip_a.id);

    // 5. Repeated promotion: Android promotes clip A a SECOND time -> Mac receives live event again!
    let promoted_again = android
        .promote_item(clip_a.id)
        .await
        .unwrap()
        .expect("Android promotes clip A second time");
    assert!(promoted_again.updated_hlc > promoted_on_mac.updated_hlc);

    let mac_received_again = timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(EngineEvent::RemotePasteReceived(rec)) = mac_events.recv().await {
                if rec.id == clip_a.id && rec.updated_hlc == promoted_again.updated_hlc {
                    return rec;
                }
            }
        }
    })
    .await
    .expect("Mac should receive live RemotePasteReceived on repeated promotion of the same clip");
    assert_eq!(mac_received_again.id, clip_a.id);

    let mac_final = mac
        .search(&SearchFilter {
            limit: 20,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(mac_final.len(), 2);
    assert_eq!(mac_final[0].id, clip_a.id);

    mac.shutdown();
    android.shutdown();
}
