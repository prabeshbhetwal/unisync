//! Live Multi-Node Personal Circle Lifecycle E2E Test Suite.
//!
//! Exercises REAL `UniSyncEngine` instances over real QUIC TLS 1.3 mTLS transports
//! (zero mocks/stubs) covering:
//! 1. 3-node Personal Circle lifecycle (Node A, Node B, Node C).
//! 2. All three pairing flows end-to-end:
//!    - 6-digit SPAKE2 PIN pairing (`pair_with_pin`) + wrong-PIN rejection
//!    - 128-bit QR URI pairing (`pair_with_qr_uri`)
//!    - LAN Nearby Approval pairing (`request_nearby_pairing` / `respond_to_nearby_pairing`),
//!      testing both denial and approval with matching TLS 1.3 EKM SAS codes
//! 3. Device rename sync propagating across all 3 nodes (live gossip & non-tokio thread call).
//! 4. Circle epoch propagation & transitive Signed Device Circle trust across all 3 nodes.
//! 5. Revocation + epoch key rotation: revoke Node C, verify remaining nodes rotate epoch key
//!    and keep syncing cleanly, AND explicitly prove revoked Node C is REJECTED immediately
//!    (cannot connect, cannot push clips even with a rogue raw QUIC client holding stale keys,
//!    and cannot decrypt post-revocation epoch envelopes or receive new clips).
//! 6. Reconnect causal catch-up: stop Node C, perform concurrent mutations on Node A & Node B
//!    (captures, edits, pins, tags, global deletes, delete+restore undo, and a device rename
//!    advancing the circle epoch), restart & reconnect Node C from persisted SQLCipher storage,
//!    and verify full causal catch-up and exact 3-node state convergence.

use std::future::Future;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::Path;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;
use tempfile::tempdir;
use tokio::time::{sleep, timeout};
use unisync_core::{
    open_relay_envelope, seal_relay_envelope, write_wire_message, CircleManager, ClipboardProbe,
    CryptoError, DeviceIdentity, EngineConfig, EngineEvent, KeyStatus, NearbyPairingPrompt,
    QuicTransport, SearchFilter, SecretVault, StoredSecrets, TeamCircleRegistry, UniSyncEngine,
    QUIC_ERR_UNTRUSTED_PERSONAL_PEER,
};
use unisync_protocol::{
    CircleEpoch, DeviceId, HlcTimestamp, PairingMode, PasteRecord, PasteRepresentation, PasteType,
    PlatformKind, TransportTier, WireMessage,
};
use uuid::Uuid;

// ── Shared Helpers ─────────────────────────────────────────────────────────────

#[derive(Default, Clone)]
struct SharedMemoryVault {
    secrets: Arc<Mutex<Option<StoredSecrets>>>,
}

impl SharedMemoryVault {
    fn identity(&self) -> DeviceIdentity {
        let secrets = self
            .secrets
            .lock()
            .expect("vault lock")
            .clone()
            .expect("vault must be initialized by UniSyncEngine::start");
        DeviceIdentity::from_secrets(secrets)
    }
}

impl SecretVault for SharedMemoryVault {
    fn load_secrets(&self) -> Result<Option<StoredSecrets>, CryptoError> {
        Ok(self.secrets.lock().expect("vault lock").clone())
    }

    fn save_secrets(&self, secrets: &StoredSecrets) -> Result<(), CryptoError> {
        *self.secrets.lock().expect("vault lock") = Some(secrets.clone());
        Ok(())
    }
}

fn loopback_config(dir: &Path, name: &str, platform: PlatformKind) -> EngineConfig {
    let mut cfg = EngineConfig::default_for(dir.to_path_buf(), name.to_string(), platform);
    cfg.bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
    cfg.enable_mdns = false;
    cfg.enable_iroh = false;
    cfg.url_previews_enabled = false;
    cfg
}

fn mdns_lan_config(dir: &Path, name: &str, platform: PlatformKind) -> EngineConfig {
    let mut cfg = EngineConfig::default_for(dir.to_path_buf(), name.to_string(), platform);
    cfg.bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0);
    cfg.enable_mdns = true;
    cfg.enable_iroh = false;
    cfg.url_previews_enabled = false;
    cfg
}

async fn start_with_vault(
    dir: &Path,
    name: &str,
    platform: PlatformKind,
) -> (Arc<UniSyncEngine>, SharedMemoryVault) {
    let vault = SharedMemoryVault::default();
    let mut cfg = loopback_config(dir, name, platform);
    cfg.secret_vault = Some(Arc::new(vault.clone()));
    let eng = UniSyncEngine::start(cfg)
        .await
        .expect("UniSyncEngine::start");
    (eng, vault)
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
        sleep(Duration::from_millis(35)).await;
    }
}

async fn connected(engine: &Arc<UniSyncEngine>, peer: DeviceId) -> bool {
    engine
        .connected_peers()
        .await
        .iter()
        .any(|(id, _)| *id == peer)
}

fn circle_head(engine: &Arc<UniSyncEngine>) -> (u64, CircleEpoch) {
    let snap = engine.circle_snapshot().expect("active circle snapshot");
    (snap.latest_epoch.body.epoch, snap.latest_epoch)
}

fn circle_key(engine: &Arc<UniSyncEngine>) -> [u8; 32] {
    engine
        .circle_snapshot()
        .expect("active circle snapshot")
        .circle_secret_epoch_key
}

fn member_name(engine: &Arc<UniSyncEngine>, device_id: DeviceId) -> Option<String> {
    engine
        .active_members()
        .into_iter()
        .find(|m| m.device_id == device_id)
        .map(|m| m.device_name)
}

fn probe(app: &str) -> ClipboardProbe {
    ClipboardProbe {
        source_app_name: Some(app.to_string()),
        ..Default::default()
    }
}

async fn wait_nearby_prompt(engine: &Arc<UniSyncEngine>) -> NearbyPairingPrompt {
    timeout(Duration::from_secs(10), async {
        loop {
            if let Some(p) = engine.nearby_pairing_prompt() {
                return p;
            }
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("timed out waiting for nearby pairing prompt")
}

// ── Test 1: 3-Node PIN + QR Pairing, Epoch Propagation & Device Rename Sync ────

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn three_node_pin_and_qr_pairing_epoch_and_rename_propagation() {
    let dir_a = tempdir().unwrap();
    let dir_b = tempdir().unwrap();
    let dir_c = tempdir().unwrap();

    let node_a = UniSyncEngine::start(loopback_config(dir_a.path(), "NodeA-Mac", PlatformKind::MacOs))
        .await
        .expect("start node A");
    let node_b = UniSyncEngine::start(loopback_config(
        dir_b.path(),
        "NodeB-Win",
        PlatformKind::Windows,
    ))
    .await
    .expect("start node B");
    let node_c = UniSyncEngine::start(loopback_config(
        dir_c.path(),
        "NodeC-Linux",
        PlatformKind::Linux,
    ))
    .await
    .expect("start node C");

    let mut events_a = node_a.subscribe();
    let mut events_b = node_b.subscribe();

    // 1. PIN Pairing (Node A <-> Node B), verifying wrong PIN rejection first.
    let pin_offer = node_a
        .start_pairing_acceptor(PairingMode::Pin6, 120)
        .expect("start PIN acceptor");
    let pin = pin_offer.pin6.expect("6-digit PIN");
    assert_eq!(pin.len(), 6);
    assert!(pin_offer.qr_uri.is_none());

    let wrong_pin = if pin == "000000" { "999999" } else { "000000" };
    assert!(
        node_b
            .pair_with_pin(node_a.local_quic_addr(), wrong_pin)
            .await
            .is_err(),
        "wrong 6-digit PIN must be rejected"
    );
    assert_eq!(node_a.active_members().len(), 1);
    assert_eq!(node_b.active_members().len(), 1);
    // Single-use PIN invariant: a failed attempt consumes the credential against brute-force retries.
    assert!(
        node_b
            .pair_with_pin(node_a.local_quic_addr(), &pin)
            .await
            .is_err(),
        "consumed single-use PIN must not be reusable after a failed attempt"
    );

    // Arm a fresh single-use 6-digit PIN and complete PIN pairing cleanly.
    let fresh_pin = node_a
        .start_pairing_acceptor(PairingMode::Pin6, 120)
        .expect("arm fresh PIN acceptor")
        .pin6
        .expect("fresh 6-digit PIN");
    let paired_a = node_b
        .pair_with_pin(node_a.local_quic_addr(), &fresh_pin)
        .await
        .expect("Node B pairs with Node A via 6-digit SPAKE2 PIN");
    assert_eq!(paired_a.device_id, node_a.device_id());
    assert_eq!(circle_head(&node_a).0, 1);
    assert_eq!(circle_head(&node_b), circle_head(&node_a));
    assert_eq!(circle_key(&node_b), circle_key(&node_a));
    assert_eq!(node_a.active_members().len(), 2);
    assert_eq!(node_b.active_members().len(), 2);

    eventually("A and B establish live bidirectional QUIC mTLS link", || async {
        connected(&node_a, node_b.device_id()).await && connected(&node_b, node_a.device_id()).await
    })
    .await;

    // 2. QR Pairing (Node A <-> Node C via unisync://pair/v1/... URI).
    let qr_offer = node_a
        .start_pairing_acceptor(PairingMode::QrSecret, 120)
        .expect("start QR acceptor");
    let qr_uri = qr_offer.qr_uri.expect("QR URI must be generated");
    assert!(
        qr_uri.starts_with("unisync://pair/v1/"),
        "unexpected QR URI prefix: {qr_uri}"
    );
    assert!(qr_offer.pin6.is_none());

    let paired_from_qr = node_c
        .pair_with_qr_uri(&qr_uri)
        .await
        .expect("Node C pairs with Node A via 128-bit QR URI");
    assert_eq!(paired_from_qr.device_id, node_a.device_id());

    // 3. Circle epoch propagation across all 3 nodes (epoch 2 + transitive trust C <-> B).
    eventually("all 3 nodes converge on epoch 2 with identical key and roster", || async {
        circle_head(&node_a).0 == 2
            && circle_head(&node_b) == circle_head(&node_a)
            && circle_head(&node_c) == circle_head(&node_a)
            && circle_key(&node_b) == circle_key(&node_a)
            && circle_key(&node_c) == circle_key(&node_a)
            && node_a.active_members().len() == 3
            && node_b.active_members().len() == 3
            && node_c.active_members().len() == 3
    })
    .await;

    // Node C connects directly to Node B using Signed Device Circle transitive trust
    // without ever performing a pairing handshake with Node B.
    node_c
        .connect_peer_quic(node_b.device_id(), node_b.local_quic_addr())
        .await
        .expect("Node C dials Node B directly via circle trust");
    eventually("full 3-node live mesh established", || async {
        connected(&node_a, node_b.device_id()).await
            && connected(&node_a, node_c.device_id()).await
            && connected(&node_b, node_c.device_id()).await
            && connected(&node_c, node_b.device_id()).await
    })
    .await;

    // Verify 3-way live clipboard sync from Node C to both Node A and Node B.
    let clip_c = node_c
        .capture_local_text(
            "Three-node QR circle live sync canary".into(),
            None,
            None,
            &probe("Terminal"),
        )
        .await
        .unwrap()
        .expect("clip captured on C");

    let recv_a = timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(EngineEvent::RemotePasteReceived(rec)) = events_a.recv().await {
                if rec.id == clip_c.id {
                    return rec;
                }
            }
        }
    })
    .await
    .expect("Node A receives Node C clip live");
    let recv_b = timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(EngineEvent::RemotePasteReceived(rec)) = events_b.recv().await {
                if rec.id == clip_c.id {
                    return rec;
                }
            }
        }
    })
    .await
    .expect("Node B receives Node C clip live");
    assert_eq!(
        recv_a.plain_text_preview().as_deref(),
        Some("Three-node QR circle live sync canary")
    );
    assert_eq!(
        recv_b.plain_text_preview().as_deref(),
        Some("Three-node QR circle live sync canary")
    );

    // 4. Device rename sync propagating across all 3 nodes.
    let renamed_c = node_c
        .update_device_name_async("LinuxWorkstation-C".into())
        .await
        .expect("rename Node C");
    assert_eq!(renamed_c, "LinuxWorkstation-C");

    eventually("Node C rename propagates to epoch 3 on all 3 nodes", || async {
        circle_head(&node_c).0 == 3
            && circle_head(&node_a) == circle_head(&node_c)
            && circle_head(&node_b) == circle_head(&node_c)
            && member_name(&node_a, node_c.device_id()).as_deref() == Some("LinuxWorkstation-C")
            && member_name(&node_b, node_c.device_id()).as_deref() == Some("LinuxWorkstation-C")
            && member_name(&node_c, node_c.device_id()).as_deref() == Some("LinuxWorkstation-C")
    })
    .await;

    // Also verify rename from a plain non-tokio OS thread propagates across all 3 nodes (epoch 4).
    let node_b_clone = node_b.clone();
    let renamed_b = std::thread::spawn(move || {
        assert!(tokio::runtime::Handle::try_current().is_err());
        node_b_clone
            .try_update_device_name("PrabeshWin-B".into())
            .expect("rename Node B from non-tokio thread")
    })
    .join()
    .unwrap();
    assert_eq!(renamed_b, "PrabeshWin-B");

    eventually("Node B rename propagates to epoch 4 on all 3 nodes", || async {
        circle_head(&node_b).0 == 4
            && circle_head(&node_a) == circle_head(&node_b)
            && circle_head(&node_c) == circle_head(&node_b)
            && member_name(&node_a, node_b.device_id()).as_deref() == Some("PrabeshWin-B")
            && member_name(&node_b, node_b.device_id()).as_deref() == Some("PrabeshWin-B")
            && member_name(&node_c, node_b.device_id()).as_deref() == Some("PrabeshWin-B")
    })
    .await;

    node_a.shutdown();
    node_b.shutdown();
    node_c.shutdown();
}

// ── Test 2: Nearby Pairing End-to-End (Denial + Approval into 3-Node Circle) ──

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires a LAN that supports IPv4 multicast discovery and peer-to-peer connections"]
async fn nearby_pairing_end_to_end_denial_and_approval_into_three_node_circle() {
    let dir_a = tempdir().unwrap();
    let dir_b = tempdir().unwrap();
    let dir_c = tempdir().unwrap();

    // Start 3 live engines with real LAN mDNS enabled (`0.0.0.0:0`) so `request_nearby_pairing`
    // discovers peers organically via `_unisync._tcp.local.` with `nearby-pair=1`.
    let node_a = UniSyncEngine::start(mdns_lan_config(
        dir_a.path(),
        "NearbyHost-A",
        PlatformKind::MacOs,
    ))
    .await
    .expect("start node A with mDNS");
    let node_b = UniSyncEngine::start(mdns_lan_config(
        dir_b.path(),
        "NearbyPeer-B",
        PlatformKind::Windows,
    ))
    .await
    .expect("start node B with mDNS");
    let node_c = UniSyncEngine::start(mdns_lan_config(
        dir_c.path(),
        "NearbyJoiner-C",
        PlatformKind::Linux,
    ))
    .await
    .expect("start node C with mDNS");

    // First form a 2-node circle (Node A + Node B) via PIN on the bound LAN address.
    let pin = node_a
        .start_pairing_acceptor(PairingMode::Pin6, 120)
        .unwrap()
        .pin6
        .unwrap();
    let a_dial = node_a
        .local_profile()
        .endpoints
        .iter()
        .find_map(|ep| {
            ep.ip
                .parse::<IpAddr>()
                .ok()
                .map(|ip| SocketAddr::new(ip, ep.port))
        })
        .unwrap_or_else(|| SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), node_a.local_quic_addr().port()));
    node_b
        .pair_with_pin(a_dial, &pin)
        .await
        .expect("pair A and B");
    assert_eq!(circle_head(&node_a).0, 1);

    // Wait for real mDNS discovery so Node A sees Node C with at least one LAN endpoint.
    eventually("Node A discovers Node C over real LAN mDNS with a LAN endpoint", || async {
        node_a.discovered_peers().iter().any(|p| {
            p.device_id == node_c.device_id()
                && p.supports_nearby_pairing
                && p.endpoints.iter().any(|ep| ep.tier == TransportTier::Lan)
        })
    })
    .await;

    let circle_a_before = node_a.circle_snapshot().unwrap();
    let circle_c_before = node_c.circle_snapshot().unwrap();

    // Helper: run `request_nearby_pairing` while concurrently asserting matching 6-digit SAS
    // prompts on both sides and sending `approve` on Node C, without deadlocking if the dial fails.
    let run_nearby_decision = |approve: bool| {
        let a = node_a.clone();
        let c = node_c.clone();
        async move {
            let mut req = Box::pin(a.request_nearby_pairing(c.device_id()));
            let responder = async {
                let (out_prompt, in_prompt) =
                    tokio::join!(wait_nearby_prompt(&a), wait_nearby_prompt(&c));
                assert!(!out_prompt.incoming);
                assert!(in_prompt.incoming);
                assert_eq!(out_prompt.verification_code.len(), 6);
                assert_eq!(out_prompt.verification_code, in_prompt.verification_code);
                a.respond_to_nearby_pairing(out_prompt.request_id, true)
                    .expect("approve on the requesting device");
                c.respond_to_nearby_pairing(in_prompt.request_id, approve)
                    .expect("respond to nearby pairing");
            };
            tokio::pin!(responder);
            tokio::select! {
                res = &mut req => {
                    panic!("request_nearby_pairing exited before prompts appeared: {res:?}");
                }
                () = &mut responder => req.await,
            }
        }
    };

    // 1. Nearby pairing DENIAL: matching 6-digit SAS verified on both sides, then denied.
    let deny_res = run_nearby_decision(false).await;
    assert!(
        deny_res.is_err(),
        "denied nearby pairing must return Err, got: {deny_res:?}"
    );
    assert_eq!(node_a.circle_snapshot().unwrap(), circle_a_before);
    assert_eq!(node_c.circle_snapshot().unwrap(), circle_c_before);
    assert!(node_a.nearby_pairing_prompt().is_none());
    assert!(node_c.nearby_pairing_prompt().is_none());

    // 2. Nearby pairing APPROVAL: Node A (2-node circle) invites solo Node C ->
    //    Node A's existing circle is preserved and advances to epoch 2 across A, B, and C!
    let admitted = run_nearby_decision(true)
        .await
        .expect("approved nearby pairing must succeed");
    assert_eq!(admitted.device_id, node_c.device_id());

    eventually("A, B, and C converge on epoch 2 after Nearby pairing approval", || async {
        circle_head(&node_a).0 == 2
            && circle_head(&node_b) == circle_head(&node_a)
            && circle_head(&node_c) == circle_head(&node_a)
            && node_a.active_members().len() == 3
            && node_b.active_members().len() == 3
            && node_c.active_members().len() == 3
    })
    .await;
    assert_eq!(
        circle_head(&node_c).1.body.circle_id,
        circle_a_before.latest_epoch.body.circle_id,
        "approving solo peer must join existing multi-member circle"
    );

    // Live clipboard sync from newly Nearby-paired Node C reaches Node A and Node B!
    let nearby_clip = node_c
        .capture_manual_text(
            "Nearby paired node C live clip".into(),
            None,
            None,
            &probe("Notes"),
        )
        .await
        .unwrap()
        .expect("captured nearby clip");

    eventually("Node A and Node B receive clip from Nearby-paired Node C", || async {
        node_a.storage().get_item(nearby_clip.id).unwrap().is_some()
            && node_b.storage().get_item(nearby_clip.id).unwrap().is_some()
    })
    .await;

    node_a.shutdown();
    node_b.shutdown();
    node_c.shutdown();
}

// ── Test 3: Revocation + Epoch Key Rotation + Immediate Rejection Proof ───────

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn three_node_revocation_epoch_key_rotation_and_immediate_rejection() {
    let dir_a = tempdir().unwrap();
    let dir_b = tempdir().unwrap();
    let dir_c = tempdir().unwrap();

    let (node_a, _vault_a) = start_with_vault(dir_a.path(), "RevokeHost-A", PlatformKind::MacOs).await;
    let (node_b, _vault_b) = start_with_vault(dir_b.path(), "RevokeKeep-B", PlatformKind::Windows).await;
    let (node_c, vault_c) = start_with_vault(dir_c.path(), "RevokeTarget-C", PlatformKind::Linux).await;

    // Pair A <-> B via PIN, A <-> C via QR, and connect C <-> B.
    let pin = node_a
        .start_pairing_acceptor(PairingMode::Pin6, 120)
        .unwrap()
        .pin6
        .unwrap();
    node_b
        .pair_with_pin(node_a.local_quic_addr(), &pin)
        .await
        .unwrap();
    let qr_uri = node_a
        .start_pairing_acceptor(PairingMode::QrSecret, 120)
        .unwrap()
        .qr_uri
        .unwrap();
    node_c.pair_with_qr_uri(&qr_uri).await.unwrap();

    eventually("all 3 nodes converge at epoch 2", || async {
        circle_head(&node_a).0 == 2
            && circle_head(&node_b) == circle_head(&node_a)
            && circle_head(&node_c) == circle_head(&node_a)
    })
    .await;

    node_c
        .connect_peer_quic(node_b.device_id(), node_b.local_quic_addr())
        .await
        .expect("C connects to B");
    eventually("full 3-node connected mesh before revocation", || async {
        connected(&node_a, node_b.device_id()).await
            && connected(&node_a, node_c.device_id()).await
            && connected(&node_b, node_c.device_id()).await
            && connected(&node_c, node_b.device_id()).await
    })
    .await;

    // Snapshot Node C's pre-revocation credentials to simulate a rogue revoked client later.
    let c_id = node_c.device_id();
    let c_identity = vault_c.identity();
    let stale_circle_snap = node_c.circle_snapshot().unwrap();
    let old_epoch_key = stale_circle_snap.circle_secret_epoch_key;
    let circle_id = stale_circle_snap.latest_epoch.body.circle_id;

    // Baseline pre-revocation clip reaches both B and C.
    let pre_clip = node_a
        .capture_manual_text("PRE_REVOCATION_SHARED".into(), None, None, &probe("Editor"))
        .await
        .unwrap()
        .unwrap();
    eventually("B and C receive pre-revocation clip", || async {
        node_b.storage().get_item(pre_clip.id).unwrap().is_some()
            && node_c.storage().get_item(pre_clip.id).unwrap().is_some()
    })
    .await;

    // REVOKE Node C from Node A -> rotates epoch key immediately!
    node_a
        .revoke_device(c_id, "compromised workstation")
        .await
        .expect("revoke Node C");

    let new_epoch_key = circle_key(&node_a);
    let revoked_epoch = circle_head(&node_a).0;
    assert_eq!(revoked_epoch, 3);
    assert_ne!(
        old_epoch_key, new_epoch_key,
        "revocation must rotate circle_secret_epoch_key"
    );
    assert_eq!(node_a.active_members().len(), 2);
    assert!(
        !node_a.active_members().iter().any(|m| m.device_id == c_id),
        "Node C must be removed from Node A's active members"
    );

    // Remaining peer Node B converges to epoch 3 + rotated key and drops its live session with C.
    eventually("Node B converges revocation + rotated key and drops C", || async {
        circle_head(&node_b) == circle_head(&node_a)
            && circle_key(&node_b) == new_epoch_key
            && node_b.circle_key_freshness() == Some(KeyStatus::Current)
            && node_b.active_members().len() == 2
            && !connected(&node_a, c_id).await
            && !connected(&node_b, c_id).await
    })
    .await;

    // Revoked Node C learns of its revocation and resets to an isolated solo circle.
    eventually("revoked Node C resets to isolated solo circle", || async {
        node_c.active_members().len() == 1
            && circle_head(&node_c).0 == 0
            && circle_head(&node_c).1.body.circle_id != circle_id
            && circle_key(&node_c) != new_epoch_key
    })
    .await;

    // 1. Live revoked Node C cannot reconnect to Node A or Node B.
    assert!(
        node_c
            .connect_peer_quic(node_a.device_id(), node_a.local_quic_addr())
            .await
            .is_err(),
        "revoked Node C must be rejected when dialing Node A"
    );
    assert!(
        node_c
            .connect_peer_quic(node_b.device_id(), node_b.local_quic_addr())
            .await
            .is_err(),
        "revoked Node C must be rejected when dialing Node B"
    );
    assert!(!connected(&node_a, c_id).await);
    assert!(!connected(&node_b, c_id).await);

    // 2. Even a ROGUE raw QUIC client holding C's revoked DeviceIdentity + stale pre-revocation
    //    CircleSnapshot MUST be rejected immediately by BOTH Node A and Node B and CANNOT push clips!
    let rogue_circle = CircleManager::from_verified_snapshot(stale_circle_snap).unwrap();
    let rogue_quic = QuicTransport::bind_with_teams(
        SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
        c_identity,
        Arc::new(RwLock::new(Some(rogue_circle))),
        Arc::new(RwLock::new(TeamCircleRegistry::new())),
    )
    .expect("bind rogue raw QUIC transport");

    let spoofed_id = Uuid::now_v7();
    let spoofed_hlc = HlcTimestamp::new(unisync_core::now_unix_ms(), 1, c_id);
    let spoofed_bytes = b"ROGUE_REVOKED_INJECTION_CANARY".to_vec();
    let spoofed_record = PasteRecord {
        id: spoofed_id,
        origin_device_id: c_id,
        created_hlc: spoofed_hlc,
        updated_hlc: spoofed_hlc,
        copied_hlc: None,
        primary_type: PasteType::Text,
        content_hash: *blake3::hash(&spoofed_bytes).as_bytes(),
        representations: vec![PasteRepresentation {
            rep_type: PasteType::Text,
            mime_type: "text/plain; charset=utf-8".into(),
            inline_data: Some(spoofed_bytes.clone()),
            blob_ref: None,
            size_bytes: spoofed_bytes.len() as u64,
        }],
        source_app_id: None,
        source_app_name: Some("Rogue".into()),
        is_code_snippet: false,
        code_language: None,
        color_info: None,
        is_pinned: false,
        is_deleted: false,
        tags: Vec::new(),
        ocr_text: None,
        url_title: None,
        total_size_bytes: spoofed_bytes.len() as u64,
        expires_at_ms: None,
        relay_seen: vec![c_id],
        otp_info: None,
    };

    for (label, target) in [("Node A", &node_a), ("Node B", &node_b)] {
        let conn_res = rogue_quic
            .connect_trusted_peer(
                target.local_quic_addr(),
                target.local_profile().ed25519_pub,
            )
            .await;
        if let Ok(conn) = conn_res {
            // Note: Node A/B may accept the transport briefly ONLY to deliver the signed
            // revocation notice (`CircleUpdate`) and then immediately close the session — it
            // MUST NEVER accept a PasteSync from the revoked peer or retain a live session!
            if let Ok((mut send, _recv)) = conn.open_bi().await {
                let _ = write_wire_message(
                    &mut send,
                    &WireMessage::PushPaste(spoofed_record.clone()),
                )
                .await;
                let _ = send.finish();
            }
            let closed = timeout(Duration::from_secs(5), conn.closed())
                .await
                .unwrap_or_else(|_| panic!("{label} must immediately close revoked rogue peer"));
            if let quinn::ConnectionError::ApplicationClosed(ac) = closed {
                // Either explicit untrusted rejection (4001) or revocation shutdown (0/4001)
                let code = ac.error_code.into_inner();
                assert!(
                    code == u64::from(QUIC_ERR_UNTRUSTED_PERSONAL_PEER) || code == 0,
                    "unexpected close code from {label}: {code}"
                );
            }
        }
        assert!(
            target.storage().get_item(spoofed_id).unwrap().is_none(),
            "{label} MUST NOT store clip pushed by revoked peer"
        );
        assert!(
            !connected(target, c_id).await,
            "{label} MUST NOT list revoked peer as connected"
        );
    }

    // 3. Remaining nodes A <-> B continue syncing cleanly on rotated epoch 3; C sees NOTHING.
    let post_a = node_a
        .capture_manual_text(
            "POST_REVOKE_SECRET_FROM_A".into(),
            None,
            None,
            &probe("Notes"),
        )
        .await
        .unwrap()
        .unwrap();
    let post_b = node_b
        .capture_manual_text(
            "POST_REVOKE_SECRET_FROM_B".into(),
            None,
            None,
            &probe("Notes"),
        )
        .await
        .unwrap()
        .unwrap();
    let c_local = node_c
        .capture_manual_text(
            "REVOKED_C_LOCAL_CLIP_MUST_NOT_LEAK".into(),
            None,
            None,
            &probe("Notes"),
        )
        .await
        .unwrap()
        .unwrap();

    eventually("A and B continue bidirectional sync on rotated epoch", || async {
        node_b.storage().get_item(post_a.id).unwrap().is_some()
            && node_a.storage().get_item(post_b.id).unwrap().is_some()
    })
    .await;

    sleep(Duration::from_millis(300)).await;
    assert!(
        node_c.storage().get_item(post_a.id).unwrap().is_none(),
        "revoked Node C must never receive post-revocation clips from A"
    );
    assert!(
        node_c.storage().get_item(post_b.id).unwrap().is_none(),
        "revoked Node C must never receive post-revocation clips from B"
    );
    assert!(
        node_a.storage().get_item(c_local.id).unwrap().is_none(),
        "revoked Node C must never push clips to A"
    );
    assert!(
        node_b.storage().get_item(c_local.id).unwrap().is_none(),
        "revoked Node C must never push clips to B"
    );

    // 4. Cryptographic forward-secrecy check: an envelope sealed under the rotated epoch key
    //    is readable by Node B's key and REJECTED by revoked Node C's stale epoch key.
    let sealed_post_revoke = seal_relay_envelope(
        circle_id,
        revoked_epoch,
        &new_epoch_key,
        &WireMessage::PushPaste(post_a.clone()),
        unisync_core::now_unix_ms(),
        3600,
    )
    .expect("seal post-revocation envelope");
    assert!(
        open_relay_envelope(circle_id, &circle_key(&node_b), &sealed_post_revoke).is_ok(),
        "active member B must decrypt new epoch envelope"
    );
    assert!(
        open_relay_envelope(circle_id, &old_epoch_key, &sealed_post_revoke).is_err(),
        "revoked member C's stale epoch key must fail to decrypt new epoch envelope"
    );

    node_a.shutdown();
    node_b.shutdown();
    node_c.shutdown();
}

// ── Test 4: Reconnect Causal Catch-Up & Concurrent Mutations Convergence ──────

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn three_node_reconnect_causal_catch_up_and_concurrent_mutations_convergence() {
    let dir_a = tempdir().unwrap();
    let dir_b = tempdir().unwrap();
    let dir_c = tempdir().unwrap();

    let node_a = UniSyncEngine::start(loopback_config(dir_a.path(), "Catchup-A", PlatformKind::MacOs))
        .await
        .expect("start A");
    let node_b = UniSyncEngine::start(loopback_config(
        dir_b.path(),
        "Catchup-B",
        PlatformKind::Windows,
    ))
    .await
    .expect("start B");
    let cfg_c = loopback_config(dir_c.path(), "Catchup-C", PlatformKind::Linux);
    let node_c = UniSyncEngine::start(cfg_c.clone()).await.expect("start C");
    let c_id = node_c.device_id();

    // Form 3-node circle: A <-> B (PIN), A <-> C (QR), C <-> B (direct).
    let pin = node_a
        .start_pairing_acceptor(PairingMode::Pin6, 120)
        .unwrap()
        .pin6
        .unwrap();
    node_b
        .pair_with_pin(node_a.local_quic_addr(), &pin)
        .await
        .unwrap();
    let qr_uri = node_a
        .start_pairing_acceptor(PairingMode::QrSecret, 120)
        .unwrap()
        .qr_uri
        .unwrap();
    node_c.pair_with_qr_uri(&qr_uri).await.unwrap();
    eventually("all 3 nodes at epoch 2", || async {
        circle_head(&node_a).0 == 2
            && circle_head(&node_b) == circle_head(&node_a)
            && circle_head(&node_c) == circle_head(&node_a)
    })
    .await;
    node_c
        .connect_peer_quic(node_b.device_id(), node_b.local_quic_addr())
        .await
        .unwrap();

    // Seed baseline items visible on all 3 nodes before partition.
    let base_edit_target = node_a
        .capture_manual_text("Initial baseline text".into(), None, None, &probe("Notes"))
        .await
        .unwrap()
        .unwrap();
    let base_delete_target = node_b
        .capture_manual_text("Baseline clip to delete".into(), None, None, &probe("Notes"))
        .await
        .unwrap()
        .unwrap();

    eventually("all 3 nodes hold both baseline clips", || async {
        node_a.storage().get_item(base_delete_target.id).unwrap().is_some()
            && node_b.storage().get_item(base_edit_target.id).unwrap().is_some()
            && node_c.storage().get_item(base_edit_target.id).unwrap().is_some()
            && node_c.storage().get_item(base_delete_target.id).unwrap().is_some()
    })
    .await;

    // Disconnect / stop Node C completely (process shut down, only SQLCipher DB persists).
    node_c.shutdown();
    drop(node_c);
    eventually("A and B observe Node C disconnected", || async {
        !connected(&node_a, c_id).await && !connected(&node_b, c_id).await
    })
    .await;

    // Concurrent mutations on active peers Node A and Node B while Node C is offline!
    let (a_offline_1, a_offline_2, b_offline_1, b_restored) = tokio::join!(
        async {
            let c1 = node_a
                .capture_manual_text("Offline clip A1".into(), None, None, &probe("IDE"))
                .await
                .unwrap()
                .unwrap();
            let c2 = node_a
                .capture_manual_text("Offline clip A2".into(), None, None, &probe("IDE"))
                .await
                .unwrap()
                .unwrap();
            node_a.set_pinned(base_edit_target.id, true).await.unwrap();
            node_a
                .edit_text(
                    base_edit_target.id,
                    "Edited on A while C was offline".into(),
                    None,
                )
                .await
                .unwrap();
            node_a
                .set_tags(
                    base_edit_target.id,
                    vec!["causal".into(), "offline-edit".into()],
                )
                .await
                .unwrap();
            node_a
                .delete_item(base_delete_target.id, false)
                .await
                .unwrap();
            (c1, c2)
        },
        async {
            let b1 = node_b
                .capture_manual_text("Offline clip B1".into(), None, None, &probe("Browser"))
                .await
                .unwrap()
                .unwrap();
            node_b.set_pinned(b1.id, true).await.unwrap();
            node_b
                .set_tags(b1.id, vec!["from-b".into()])
                .await
                .unwrap();
            // Delete then restore (60s undo) while C is offline.
            let b_undo = node_b
                .capture_manual_text(
                    "Deleted then restored while C offline".into(),
                    None,
                    None,
                    &probe("Browser"),
                )
                .await
                .unwrap()
                .unwrap();
            node_b.delete_item(b_undo.id, false).await.unwrap();
            node_b.restore_item(b_undo.id).await.unwrap();
            // Also advance the circle epoch via device rename while C is offline!
            node_b
                .update_device_name_async("Catchup-B-Renamed".into())
                .await
                .unwrap();
            (b1, b_undo)
        }
    )
    .pipe(|((a1, a2), (b1, b_undo))| (a1, a2, b1, b_undo));

    // Wait for A and B to converge with each other before restarting C.
    eventually("active peers A and B converge all concurrent offline mutations", || async {
        let a_ok = node_a.storage().get_item(b_offline_1.id).unwrap().is_some_and(|r| {
            r.is_pinned && r.tags == vec!["from-b".to_string()]
        }) && node_a
            .storage()
            .get_item(b_restored.id)
            .unwrap()
            .is_some_and(|r| !r.is_deleted)
            && member_name(&node_a, node_b.device_id()).as_deref() == Some("Catchup-B-Renamed");
        let b_ok = node_b
            .storage()
            .get_item(base_edit_target.id)
            .unwrap()
            .is_some_and(|r| {
                r.is_pinned
                    && r.plain_text_preview().as_deref() == Some("Edited on A while C was offline")
                    && r.tags.len() == 2
            })
            && node_b
                .storage()
                .get_item(base_delete_target.id)
                .unwrap()
                .is_some_and(|r| r.is_deleted)
            && node_b.storage().get_item(a_offline_1.id).unwrap().is_some()
            && node_b.storage().get_item(a_offline_2.id).unwrap().is_some();
        a_ok && b_ok && circle_head(&node_a) == circle_head(&node_b)
    })
    .await;

    // Restart Node C from its persisted data directory!
    let node_c = UniSyncEngine::start(cfg_c)
        .await
        .expect("restart Node C from persisted SQLCipher DB");
    assert_eq!(node_c.device_id(), c_id);

    // Wait for automatic reconnect + full causal catch-up of circle epochs and all clipboard items!
    eventually("restarted Node C reconnects and catches up all circle & causal clipboard state", || async {
        let circle_ok = circle_head(&node_c) == circle_head(&node_a)
            && member_name(&node_c, node_b.device_id()).as_deref() == Some("Catchup-B-Renamed");
        let edit_ok = node_c
            .storage()
            .get_item(base_edit_target.id)
            .unwrap()
            .is_some_and(|r| {
                r.is_pinned
                    && !r.is_deleted
                    && r.plain_text_preview().as_deref() == Some("Edited on A while C was offline")
                    && r.tags.contains(&"causal".to_string())
                    && r.tags.contains(&"offline-edit".to_string())
            });
        let del_ok = node_c
            .storage()
            .get_item(base_delete_target.id)
            .unwrap()
            .is_some_and(|r| r.is_deleted);
        let new_items_ok = node_c.storage().get_item(a_offline_1.id).unwrap().is_some()
            && node_c.storage().get_item(a_offline_2.id).unwrap().is_some()
            && node_c
                .storage()
                .get_item(b_offline_1.id)
                .unwrap()
                .is_some_and(|r| r.is_pinned && r.tags == vec!["from-b".to_string()])
            && node_c
                .storage()
                .get_item(b_restored.id)
                .unwrap()
                .is_some_and(|r| !r.is_deleted);
        circle_ok && edit_ok && del_ok && new_items_ok
    })
    .await;

    // Post-reconnect mutation from Node C propagates back to both Node A and Node B.
    let c_back_online = node_c
        .capture_manual_text("Node C is back online!".into(), None, None, &probe("Shell"))
        .await
        .unwrap()
        .unwrap();
    node_c
        .set_tags(a_offline_2.id, vec!["acked-by-c".into()])
        .await
        .unwrap();

    eventually("A and B converge post-reconnect mutations from C", || async {
        node_a.storage().get_item(c_back_online.id).unwrap().is_some()
            && node_b.storage().get_item(c_back_online.id).unwrap().is_some()
            && node_a
                .storage()
                .get_item(a_offline_2.id)
                .unwrap()
                .is_some_and(|r| r.tags == vec!["acked-by-c".to_string()])
            && node_b
                .storage()
                .get_item(a_offline_2.id)
                .unwrap()
                .is_some_and(|r| r.tags == vec!["acked-by-c".to_string()])
    })
    .await;

    // Assert exact state convergence across all 3 nodes (same active items, pins, tags, text).
    let snapshot_visible = |eng: &Arc<UniSyncEngine>| -> Vec<(Uuid, Option<String>, bool, Vec<String>)> {
        let mut items = eng
            .search(&SearchFilter {
                limit: 100,
                ..Default::default()
            })
            .unwrap()
            .into_iter()
            .map(|r| {
                let mut tags = r.tags.clone();
                tags.sort();
                (r.id, r.plain_text_preview(), r.is_pinned, tags)
            })
            .collect::<Vec<_>>();
        items.sort_by_key(|(id, _, _, _)| *id);
        items
    };

    let state_a = snapshot_visible(&node_a);
    let state_b = snapshot_visible(&node_b);
    let state_c = snapshot_visible(&node_c);
    assert_eq!(state_a.len(), 6, "expected 6 live non-deleted clips across 3 nodes");
    assert_eq!(state_a, state_b, "Node A and Node B must have identical converged state");
    assert_eq!(state_a, state_c, "Node A and Node C must have identical converged state");
    assert_eq!(circle_head(&node_a), circle_head(&node_b));
    assert_eq!(circle_head(&node_a), circle_head(&node_c));

    // Verify all connected links remain live LAN sessions.
    assert!(
        node_c
            .connected_peers()
            .await
            .iter()
            .any(|(_, tier)| *tier == TransportTier::Lan)
    );

    node_a.shutdown();
    node_b.shutdown();
    node_c.shutdown();
}

trait PipeExt: Sized {
    fn pipe<R>(self, f: impl FnOnce(Self) -> R) -> R {
        f(self)
    }
}
impl<T> PipeExt for T {}
