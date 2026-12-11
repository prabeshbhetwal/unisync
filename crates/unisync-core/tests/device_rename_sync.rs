//! End-to-end integration tests for live and offline device rename propagation across the Circle.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tempfile::tempdir;
use tokio::time::{sleep, timeout};
use unisync_core::{EngineConfig, EngineEvent, TransferStatus, UniSyncEngine};
use unisync_protocol::{PairingMode, PlatformKind};

fn test_config(dir: &Path, name: &str, platform: PlatformKind) -> EngineConfig {
    let mut cfg = EngineConfig::default_for(dir.to_path_buf(), name.to_string(), platform);
    cfg.bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
    cfg.enable_mdns = false;
    cfg.enable_iroh = false;
    cfg.url_previews_enabled = false;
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
    timeout(Duration::from_secs(15), async {
        while !ready() {
            sleep(Duration::from_millis(30)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for {what}"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn live_rename_from_non_tokio_thread_propagates_to_peer_and_updates_transfers() {
    let mac_dir = tempdir().unwrap();
    let android_dir = tempdir().unwrap();
    let mut mac_cfg = test_config(mac_dir.path(), "PraBookPro", PlatformKind::MacOs);
    mac_cfg.auto_accept_file_transfers = true;
    let mac = UniSyncEngine::start(mac_cfg).await.unwrap();
    let android = UniSyncEngine::start(test_config(
        android_dir.path(),
        "samsung SM-S928B",
        PlatformKind::Android,
    ))
    .await
    .unwrap();
    pair(&mac, &android).await;

    // Wait until both sides have an established live session.
    wait_for("live session on mac", || {
        mac.active_members()
            .iter()
            .any(|m| m.device_id == android.device_id() && m.device_name == "samsung SM-S928B")
    })
    .await;
    timeout(Duration::from_secs(10), async {
        while mac.connected_peers().await.is_empty() {
            sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("mac connected");

    // Send a file so Mac has a recorded transfer whose initial peer_device_name is "samsung SM-S928B".
    let sample_file = android_dir.path().join("photo.txt");
    std::fs::write(&sample_file, b"hello from s24 ultra").unwrap();
    let offer = android
        .send_files_to_peer(mac.device_id(), vec![sample_file], None)
        .await
        .expect("send file");
    wait_for("transfer completed on mac", || {
        mac.get_transfer(offer.transfer_id)
            .is_some_and(|t| t.status == TransferStatus::Completed)
    })
    .await;
    assert_eq!(
        mac.get_transfer(offer.transfer_id)
            .unwrap()
            .peer_device_name,
        "samsung SM-S928B"
    );

    // Subscribe to live events on Mac BEFORE Android renames itself.
    let mut mac_events = mac.subscribe();

    // Call rename from a plain OS thread with NO Tokio runtime context (exact Android JNI / iOS C-FFI bug).
    let android_for_thread = android.clone();
    let renamed = std::thread::spawn(move || {
        assert!(
            tokio::runtime::Handle::try_current().is_err(),
            "test thread must not be inside a Tokio runtime"
        );
        android_for_thread
            .try_update_device_name("  Prabesh24Ultra  ".into())
            .expect("rename from non-tokio thread")
    })
    .join()
    .unwrap();
    assert_eq!(renamed, "Prabesh24Ultra");

    // Mac must receive a live EngineEvent::CircleUpdated immediately.
    let received_event = timeout(Duration::from_secs(10), async {
        loop {
            if let Ok(EngineEvent::CircleUpdated { .. }) = mac_events.recv().await {
                if mac
                    .active_members()
                    .iter()
                    .any(|m| m.device_id == android.device_id() && m.device_name == "Prabesh24Ultra")
                {
                    return true;
                }
            }
        }
    })
    .await
    .expect("Mac must receive live CircleUpdated event on rename");
    assert!(received_event);

    // Both active_members() and historical transfers must immediately show "Prabesh24Ultra".
    let android_on_mac = mac
        .active_members()
        .into_iter()
        .find(|m| m.device_id == android.device_id())
        .unwrap();
    assert_eq!(android_on_mac.device_name, "Prabesh24Ultra");
    assert_eq!(
        mac.get_transfer(offer.transfer_id)
            .unwrap()
            .peer_device_name,
        "Prabesh24Ultra"
    );
    assert!(mac
        .list_transfers()
        .iter()
        .all(|t| t.peer_device_name == "Prabesh24Ultra"));

    android.shutdown();
    mac.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn offline_peer_catches_up_and_rename_persists_across_restarts() {
    let mac_dir = tempdir().unwrap();
    let android_dir = tempdir().unwrap();

    let mac = UniSyncEngine::start(test_config(
        mac_dir.path(),
        "PraBookPro",
        PlatformKind::MacOs,
    ))
    .await
    .unwrap();
    let android = UniSyncEngine::start(test_config(
        android_dir.path(),
        "samsung SM-S928B",
        PlatformKind::Android,
    ))
    .await
    .unwrap();
    let android_id = android.device_id();
    let mac_id = mac.device_id();
    pair(&mac, &android).await;

    // Shut down Mac so it is completely offline during Android's rename.
    mac.shutdown();
    drop(mac);

    let updated = android
        .update_device_name_async("Prabesh24Ultra".into())
        .await
        .unwrap();
    assert_eq!(updated, "Prabesh24Ultra");
    assert_eq!(android.local_profile().device_name, "Prabesh24Ultra");

    // Restart Android with the ORIGINAL default config name ("samsung SM-S928B") to verify
    // SQLCipher persistence keeps the renamed "Prabesh24Ultra" across restarts.
    android.shutdown();
    drop(android);

    let android_restarted = UniSyncEngine::start(test_config(
        android_dir.path(),
        "samsung SM-S928B",
        PlatformKind::Android,
    ))
    .await
    .unwrap();
    assert_eq!(
        android_restarted.local_profile().device_name,
        "Prabesh24Ultra",
        "renamed device name must persist across restarts"
    );

    // Bring Mac back online and reconnect -> Mac must automatically catch up to "Prabesh24Ultra".
    let mac_restarted = UniSyncEngine::start(test_config(
        mac_dir.path(),
        "PraBookPro",
        PlatformKind::MacOs,
    ))
    .await
    .unwrap();
    mac_restarted
        .connect_peer_quic(android_id, android_restarted.local_quic_addr())
        .await
        .expect("reconnect mac to android");

    wait_for("mac catches up to Prabesh24Ultra", || {
        mac_restarted
            .active_members()
            .iter()
            .any(|m| m.device_id == android_id && m.device_name == "Prabesh24Ultra")
    })
    .await;
    assert!(android_restarted
        .active_members()
        .iter()
        .any(|m| m.device_id == mac_id && m.device_name == "PraBookPro"));

    android_restarted.shutdown();
    mac_restarted.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn startup_reconciles_updated_config_name_and_syncs_to_peer() {
    // Simulates upgrading from an older Android APK where UniSyncPrefs saved "Prabesh24Ultra"
    // while unisync.db's circle_state still contained "samsung SM-S928B".
    let mac_dir = tempdir().unwrap();
    let android_dir = tempdir().unwrap();

    let mac = UniSyncEngine::start(test_config(
        mac_dir.path(),
        "PraBookPro",
        PlatformKind::MacOs,
    ))
    .await
    .unwrap();
    let android = UniSyncEngine::start(test_config(
        android_dir.path(),
        "samsung SM-S928B",
        PlatformKind::Android,
    ))
    .await
    .unwrap();
    let android_id = android.device_id();
    pair(&mac, &android).await;

    android.shutdown();
    drop(android);

    // Next boot passes the updated OS preference name "Prabesh24Ultra".
    let android_upgraded = UniSyncEngine::start(test_config(
        android_dir.path(),
        "Prabesh24Ultra",
        PlatformKind::Android,
    ))
    .await
    .unwrap();
    assert_eq!(
        android_upgraded.local_profile().device_name,
        "Prabesh24Ultra"
    );
    assert!(android_upgraded
        .active_members()
        .iter()
        .any(|m| m.device_id == android_id && m.device_name == "Prabesh24Ultra"));

    android_upgraded
        .connect_peer_quic(mac.device_id(), mac.local_quic_addr())
        .await
        .expect("reconnect upgraded android");

    wait_for("mac learns reconciled startup name", || {
        mac.active_members()
            .iter()
            .any(|m| m.device_id == android_id && m.device_name == "Prabesh24Ultra")
    })
    .await;

    android_upgraded.shutdown();
    mac.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_offline_renames_preserve_both_names_after_fork_reconcile() {
    let mac_dir = tempdir().unwrap();
    let android_dir = tempdir().unwrap();

    let mac = UniSyncEngine::start(test_config(mac_dir.path(), "OldMac", PlatformKind::MacOs))
        .await
        .unwrap();
    let android = UniSyncEngine::start(test_config(
        android_dir.path(),
        "samsung SM-S928B",
        PlatformKind::Android,
    ))
    .await
    .unwrap();
    let mac_id = mac.device_id();
    let android_id = android.device_id();
    pair(&mac, &android).await;

    // Shut down Mac first so Android renames while disconnected.
    mac.shutdown();
    drop(mac);

    android
        .update_device_name_async("Prabesh24Ultra".into())
        .await
        .unwrap();
    android.shutdown();
    drop(android);

    // Boot Mac alone (Android is offline) and rename Mac at the exact same epoch height (competing fork!).
    let mac = UniSyncEngine::start(test_config(mac_dir.path(), "OldMac", PlatformKind::MacOs))
        .await
        .unwrap();
    mac.update_device_name_async("PraBookPro".into())
        .await
        .unwrap();

    // Bring Android back online and reconnect -> founder Mac wins the fork, Android replays its
    // orphaned UpdateProfile on top, and BOTH nodes converge with BOTH renames preserved!
    let android = UniSyncEngine::start(test_config(
        android_dir.path(),
        "samsung SM-S928B",
        PlatformKind::Android,
    ))
    .await
    .unwrap();
    android
        .connect_peer_quic(mac_id, mac.local_quic_addr())
        .await
        .expect("reconnect after concurrent offline renames");

    wait_for("both devices converge with both renames", || {
        let mac_ok = mac
            .active_members()
            .iter()
            .any(|m| m.device_id == android_id && m.device_name == "Prabesh24Ultra")
            && mac
                .active_members()
                .iter()
                .any(|m| m.device_id == mac_id && m.device_name == "PraBookPro");
        let android_ok = android
            .active_members()
            .iter()
            .any(|m| m.device_id == android_id && m.device_name == "Prabesh24Ultra")
            && android
                .active_members()
                .iter()
                .any(|m| m.device_id == mac_id && m.device_name == "PraBookPro");
        mac_ok && android_ok
    })
    .await;

    android.shutdown();
    mac.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn invalid_names_rejected_without_mutating_state_or_epoch() {
    let dir = tempdir().unwrap();
    let engine = UniSyncEngine::start(test_config(
        dir.path(),
        "PraBookPro",
        PlatformKind::MacOs,
    ))
    .await
    .unwrap();
    let initial_epoch = engine.circle_snapshot().unwrap().latest_epoch.body.epoch;

    for invalid in [
        "".to_string(),
        "   \t ".to_string(),
        "Line\nBreak".to_string(),
        "Null\0Byte".to_string(),
        "Ansi\x1b[31mRed".to_string(),
        "x".repeat(257),
    ] {
        assert!(
            engine.try_update_device_name(invalid).is_err(),
            "invalid device name must be rejected"
        );
    }
    assert_eq!(engine.local_profile().device_name, "PraBookPro");
    assert_eq!(
        engine.circle_snapshot().unwrap().latest_epoch.body.epoch,
        initial_epoch
    );

    engine.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn live_rename_gossips_across_three_device_circle() {
    let dir_a = tempdir().unwrap();
    let dir_b = tempdir().unwrap();
    let dir_c = tempdir().unwrap();

    let node_a = UniSyncEngine::start(test_config(
        dir_a.path(),
        "samsung SM-S928B",
        PlatformKind::Android,
    ))
    .await
    .unwrap();
    let node_b = UniSyncEngine::start(test_config(
        dir_b.path(),
        "PraBookPro",
        PlatformKind::MacOs,
    ))
    .await
    .unwrap();
    let node_c = UniSyncEngine::start(test_config(
        dir_c.path(),
        "iPhone16Pro",
        PlatformKind::Ios,
    ))
    .await
    .unwrap();

    pair(&node_b, &node_a).await;
    pair(&node_b, &node_c).await;

    // Wait until B is connected to both A and C, and C knows A's original name.
    wait_for("node_c sees node_a in circle", || {
        node_c
            .active_members()
            .iter()
            .any(|m| m.device_id == node_a.device_id() && m.device_name == "samsung SM-S928B")
    })
    .await;

    // Rename A -> propagates to B and gossips through B to C even without a direct A<->C dial.
    node_a
        .update_device_name_async("Prabesh24Ultra".into())
        .await
        .unwrap();

    wait_for("node_b and node_c both see Prabesh24Ultra", || {
        node_b
            .active_members()
            .iter()
            .any(|m| m.device_id == node_a.device_id() && m.device_name == "Prabesh24Ultra")
            && node_c
                .active_members()
                .iter()
                .any(|m| m.device_id == node_a.device_id() && m.device_name == "Prabesh24Ultra")
    })
    .await;

    node_a.shutdown();
    node_b.shutdown();
    node_c.shutdown();
}

