//! Circle membership recovery over real loopback QUIC TLS 1.3 mTLS sessions:
//! offline catch-up across multiple epochs + key rotations (with restart from disk),
//! revocation dropping live sessions, leaving a prior circle after pairing elsewhere,
//! and competing heads converging with newly unauthorized sessions revoked.

use std::future::Future;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;
use tempfile::tempdir;
use unisync_core::{
    ChainMerge, EngineConfig, EngineError, JoinConsent, KeyStatus, UniSyncEngine,
};
use unisync_protocol::{DeviceId, PairingMode, PlatformKind};

fn test_config(dir: &std::path::Path, name: &str, platform: PlatformKind) -> EngineConfig {
    let mut cfg = EngineConfig::default_for(dir.to_path_buf(), name.to_string(), platform);
    cfg.bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
    cfg.enable_mdns = false;
    cfg.enable_iroh = false;
    cfg
}

async fn start(dir: &std::path::Path, name: &str) -> Arc<UniSyncEngine> {
    UniSyncEngine::start(test_config(dir, name, PlatformKind::Linux))
        .await
        .expect("engine start")
}

async fn pair(acceptor: &Arc<UniSyncEngine>, joiner: &Arc<UniSyncEngine>) {
    let pin = acceptor
        .start_pairing_acceptor(PairingMode::Pin6, 120)
        .unwrap()
        .pin6
        .unwrap();
    let peer = joiner
        .pair_with_pin(acceptor.local_quic_addr(), &pin)
        .await
        .expect("pairing");
    assert_eq!(peer.device_id, acceptor.device_id());
}

async fn eventually<F, Fut>(what: &str, mut check: F)
where
    F: FnMut() -> Fut,
    Fut: Future<Output = bool>,
{
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    loop {
        if check().await {
            return;
        }
        if tokio::time::Instant::now() > deadline {
            panic!("timed out waiting for: {what}");
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn connected(e: &Arc<UniSyncEngine>, peer: DeviceId) -> bool {
    e.connected_peers().await.iter().any(|(id, _)| *id == peer)
}

fn head(e: &Arc<UniSyncEngine>) -> (u64, unisync_protocol::CircleEpoch) {
    let s = e.circle_snapshot().unwrap();
    (s.latest_epoch.body.epoch, s.latest_epoch)
}

fn key(e: &Arc<UniSyncEngine>) -> [u8; 32] {
    e.circle_snapshot().unwrap().circle_secret_epoch_key
}

fn is_member(e: &Arc<UniSyncEngine>, id: DeviceId) -> bool {
    e.active_members().iter().any(|m| m.device_id == id)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn offline_member_catches_up_after_restart_and_sessions_follow_membership() {
    let (mac_dir, win_dir, lin_dir, android_dir, tablet_dir, nova_dir) = (
        tempdir().unwrap(),
        tempdir().unwrap(),
        tempdir().unwrap(),
        tempdir().unwrap(),
        tempdir().unwrap(),
        tempdir().unwrap(),
    );
    let mac = start(mac_dir.path(), "mac").await;
    let win = start(win_dir.path(), "win").await;
    let lin = start(lin_dir.path(), "lin").await;

    pair(&mac, &win).await; // epoch 1
    // Hostname PIN route: `localhost:<port>` resolves to every address; the IPv6 one is
    // filtered out because the local socket is IPv4-only.
    let pin = mac
        .start_pairing_acceptor(PairingMode::Pin6, 120)
        .unwrap()
        .pin6
        .unwrap();
    let target = format!("localhost:{}", mac.local_quic_addr().port());
    lin.pair_with_pin_auto(&target, &pin, None)
        .await
        .expect("hostname PIN pairing"); // epoch 2
    let lin_id = lin.device_id();
    assert_eq!(head(&lin).0, 2);

    // Linux goes offline (process gone; only its encrypted DB remains).
    lin.shutdown();
    drop(lin);

    // While offline: add -> revoke (rotation) -> add.
    let android = start(android_dir.path(), "android").await;
    pair(&mac, &android).await; // 3
    mac.revoke_device(android.device_id(), "lost").await.unwrap(); // 4 (rotate)
    let tablet = start(tablet_dir.path(), "tablet").await;
    pair(&mac, &tablet).await; // 5
    assert_eq!(head(&mac).0, 5);

    // Restart Linux from disk: persisted epoch 2 + stale key.
    let lin = start(lin_dir.path(), "lin").await;
    assert_eq!(lin.device_id(), lin_id);
    // Any active member can supply the new head and key. The explicit retry
    // below also needs the session with this particular peer to be ready.
    eventually(
        "automatic fast-forward, rotated key and Mac session after restart",
        || async {
            head(&lin) == head(&mac)
                && key(&lin) == key(&mac)
                && lin.circle_key_freshness() == Some(KeyStatus::Current)
                && connected(&lin, mac.device_id()).await
                && connected(&mac, lin_id).await
        },
    )
    .await;
    assert!(!is_member(&lin, android.device_id()));
    assert!(is_member(&lin, tablet.device_id()));
    // Retry is idempotent.
    let again = lin.reconcile_circle_with_peer(mac.device_id()).await.unwrap();
    assert!(matches!(again.merge, Some(ChainMerge::UpToDate) | None));

    // Revocation: win's live session is cut, remaining members get the rotated key live.
    let win_id = win.device_id();
    assert!(connected(&mac, win_id).await);
    mac.revoke_device(win_id, "sold").await.unwrap(); // 6 (rotate)
    eventually("mac drops win session", || async { !connected(&mac, win_id).await }).await;
    eventually("win resets to a solo circle", || async {
        win.active_members().len() == 1 && head(&win).0 == 0
    })
    .await;
    eventually("lin follows epoch 6 with the rotated key", || async {
        head(&lin) == head(&mac)
            && key(&lin) == key(&mac)
            && lin.circle_key_freshness() == Some(KeyStatus::Current)
    })
    .await;
    // Persisted before acknowledgment: a restart keeps epoch 6 + rotated key.
    let mac_key = key(&mac);
    lin.shutdown();
    drop(lin);
    let lin = start(lin_dir.path(), "lin").await;
    assert_eq!(head(&lin).0, 6);
    assert_eq!(key(&lin), mac_key);
    assert_eq!(lin.circle_key_freshness(), Some(KeyStatus::Current));

    // Switching circles: Linux pairs into Nova's circle; prior-circle sessions are revoked.
    lin.connect_peer_quic(mac.device_id(), mac.local_quic_addr())
        .await
        .unwrap();
    assert!(connected(&lin, mac.device_id()).await);
    let nova = start(nova_dir.path(), "nova").await;
    let new_pin = || {
        nova.start_pairing_acceptor(PairingMode::Pin6, 120)
            .unwrap()
            .pin6
            .unwrap()
    };
    let shared = lin.circle_snapshot();
    let refused = lin.pair_with_pin(nova.local_quic_addr(), &new_pin()).await;
    assert!(matches!(refused, Err(EngineError::LeavesCircle)));
    assert_eq!(lin.circle_snapshot(), shared, "a shared Circle is left only on request");
    let consent = JoinConsent {
        replace_circle: true,
        ..Default::default()
    };
    lin.join_with_pin(&nova.local_quic_addr().to_string(), &new_pin(), None, consent)
        .await
        .expect("join the other Circle");
    assert_eq!(
        lin.circle_snapshot().unwrap().latest_epoch.body.circle_id,
        nova.circle_snapshot().unwrap().latest_epoch.body.circle_id
    );
    assert!(!connected(&lin, mac.device_id()).await, "prior-circle session revoked");
    eventually("mac observes the closed session", || async {
        !connected(&mac, lin_id).await
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn disconnected_member_receives_only_its_revocation_before_readiness() {
    let (host_dir, guest_dir, other_dir) = (tempdir().unwrap(), tempdir().unwrap(), tempdir().unwrap());
    let host = start(host_dir.path(), "host").await;
    let guest = start(guest_dir.path(), "guest").await;
    pair(&host, &guest).await;
    let guest_id = guest.device_id();
    guest.shutdown();
    drop(guest);
    eventually("host observes disconnect", || async { !connected(&host, guest_id).await }).await;
    host.revoke_device(guest_id, "removed while offline").await.unwrap();
    let other = start(other_dir.path(), "later admission").await;
    pair(&host, &other).await;
    let guest = start(guest_dir.path(), "guest").await;
    eventually("persisted solo circle after missed revocation", || async {
        head(&guest).0 == 0 && guest.active_members().len() == 1
    }).await;
    assert!(!connected(&host, guest_id).await);
    assert!(!connected(&guest, host.device_id()).await);
    let solo = head(&guest);
    guest.shutdown();
    drop(guest);
    let guest = start(guest_dir.path(), "guest").await;
    assert_eq!(head(&guest), solo);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn competing_heads_converge_and_newly_unauthorized_sessions_are_revoked() {
    let (mac_dir, win_dir, lin_dir, tablet_dir) =
        (tempdir().unwrap(), tempdir().unwrap(), tempdir().unwrap(), tempdir().unwrap());
    let mac = start(mac_dir.path(), "mac").await;
    let win = start(win_dir.path(), "win").await;
    let lin = start(lin_dir.path(), "lin").await;
    pair(&mac, &win).await; // 1
    pair(&mac, &lin).await; // 2
    let (win_id, lin_id) = (win.device_id(), lin.device_id());

    eventually("all devices see both admissions before partition", || async {
        head(&win) == head(&mac) && head(&lin) == head(&mac)
    }).await;
    // Partition: win offline signs epoch 3 = revoke lin; mac concurrently signs 3' = add tablet.
    win.shutdown();
    eventually("mac notices win offline", || async { !connected(&mac, win_id).await }).await;
    win.revoke_device(lin_id, "stolen").await.unwrap();
    assert_eq!(head(&win).0, 3);
    let win_branch_head = head(&win);
    drop(win);

    let tablet = start(tablet_dir.path(), "tablet").await;
    pair(&mac, &tablet).await;
    let tablet_id = tablet.device_id();
    assert_eq!(head(&mac).0, 3);
    eventually("lin follows 3' live", || async { head(&lin) == head(&mac) }).await;
    assert_ne!(head(&mac), win_branch_head, "competing heads at equal epoch");

    // Win comes back and reconciles: its revoke beats mac's add at height 3.
    let win = start(win_dir.path(), "win").await;
    // Mac adopts win's branch, re-signs the tablet admission it authored (epoch 4), and
    // revokes the now-unauthorized Linux session (which learns it was revoked).
    eventually("mac, win and tablet converge on epoch 4", || async {
        head(&mac).0 == 4 && head(&win) == head(&mac) && head(&tablet) == head(&mac)
    })
    .await;
    assert!(!is_member(&mac, lin_id));
    assert!(is_member(&mac, tablet_id));
    eventually("mac drops the linux session", || async {
        !connected(&mac, lin_id).await
    })
    .await;
    eventually("linux learns it was revoked and resets", || async {
        lin.active_members().len() == 1 && head(&lin).0 == 0
    })
    .await;
    eventually("everyone holds the winning branch's key", || async {
        key(&mac) == key(&win)
            && key(&tablet) == key(&mac)
            && mac.circle_key_freshness() == Some(KeyStatus::Current)
            && tablet.circle_key_freshness() == Some(KeyStatus::Current)
    })
    .await;
}
