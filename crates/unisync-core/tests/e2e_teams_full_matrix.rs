//! Live Multi-Node LAN Team Circles Full Matrix E2E Test Suite.
//!
//! Exercises REAL `UniSyncEngine` instances over real QUIC TLS 1.3 mTLS transports
//! (zero mocks/stubs) covering 100% of the Teams feature & security matrix:
//! 1. 100% `TeamTtlMode` matrix: `EphemeralSession` (BOTH extension AND live expiry),
//!    `Today`, `Persistent`.
//! 2. 100% `TeamJoinPolicy` matrix: `CodeAndNearby`, `CodeOrQrOnly`, `Locked`
//!    (both created-locked and dynamically locked via `UpdatePolicy`, proving rejection).
//! 3. 100% `TeamAutoAcceptPolicy` matrix: `AskEveryTime`, `AutoAcceptUnder10Mb`
//!    (under-10MiB auto-accepts AND over-10MiB requires explicit accept!), `AutoAcceptAll`
//!    (plus sensitive-item never-auto-accept invariant).
//! 4. 100% `TeamRole` & Governance matrix: `Host`, `CoHost`, `Member`, `SetRole`,
//!    `TransferHost`, `UpdatePolicy`, `RevokeDevice`, `RevokeUser`, `LeaveDevice`,
//!    `LeaveUser`, `RotateKey`, `Dissolve`, plus unauthorized role rejections (both local
//!    and live forged-epoch wire rejections!).
//! 5. Multiple Concurrent Teams + Personal Circle on the SAME device (`Team A` + `Team B` +
//!    `Personal Circle` simultaneously): proving ZERO cross-leakage and strict Team Inbox
//!    quarantine until explicit promotion (`promote_team_item`).
//! 6. Split & Route multi-recipient batch dispatch containing text + images + files +
//!    sensitive-shielded items (`team_shield`) across multiple recipients, exercising
//!    accept all, accept subset, decline, cancel, capability-grant scoping, and exact
//!    independent BLAKE3-256 receipt verification.

use base64::engine::general_purpose::STANDARD as BASE64_STD;
use base64::Engine;
use std::collections::HashSet;
use std::future::Future;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::Duration;
use tempfile::tempdir;
use tokio::time::{sleep, timeout};
use unisync_core::{
    build_team_mdns_records, hkdf_sha256_32, now_unix_ms, read_team_wire_message,
    write_team_wire_message, xchacha_open, ClipboardProbe, CreateTeamCircleParams, CryptoError,
    DeviceIdentity, EngineConfig, EngineEvent, QuicTransport, SearchFilter, SecretVault,
    ShelfSearchFilter, ShieldRule, StoredSecrets, TeamCircleError, TeamCircleManager,
    TeamCircleRegistry, TeamCircleStatus, TeamDispatchItemDecision, TeamDispatchPlan,
    TeamDispatchRoute, TeamDispatchStatus, TeamOfferAction, UniSyncEngine, UserIdentityKeys,
    DEFAULT_OVERRIDDEN_SECRET_TTL_MS, QUIC_ERR_UNTRUSTED_PERSONAL_PEER,
    QUIC_ERR_UNTRUSTED_TEAM_PEER,
};
use unisync_protocol::{
    DeviceId, DispatchId, PairingMode, PasteType, PlatformKind, SpaceId, TeamAction,
    TeamAutoAcceptPolicy, TeamCircleId, TeamEpoch, TeamEpochBody, TeamJoinPolicy, TeamKeyGrant,
    TeamRole, TeamTtlMode, TeamWireMessage, PROTOCOL_VERSION,
};
use uuid::Uuid;

// ── Shared Live-Node Helpers ───────────────────────────────────────────────────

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

struct LiveNode {
    engine: Arc<UniSyncEngine>,
    vault: SharedMemoryVault,
    config: EngineConfig,
    /// Sends signed changes from outside the engine. Peers remember every address a device
    /// was seen at and try each one when they reconnect, so all changes share this one.
    governance: OnceLock<QuicTransport>,
}

impl LiveNode {
    async fn start(dir: &Path, name: &str, platform: PlatformKind) -> Self {
        let vault = SharedMemoryVault::default();
        let mut config = EngineConfig::default_for(dir.to_path_buf(), name.to_string(), platform);
        config.bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
        config.enable_mdns = false;
        config.enable_iroh = false;
        config.url_previews_enabled = false;
        config.secret_vault = Some(Arc::new(vault.clone()));
        let engine = UniSyncEngine::start(config.clone())
            .await
            .expect("UniSyncEngine::start");
        Self {
            engine,
            vault,
            config,
            governance: OnceLock::new(),
        }
    }

    fn identity(&self) -> DeviceIdentity {
        self.vault.identity()
    }

    /// Unwraps this live engine's persisted `UserIdentityKeys` from its SQLCipher `kv_config`
    /// using the engine's vault DB master key.
    fn user_keys(&self) -> UserIdentityKeys {
        let id = self.identity();
        let conn = rusqlite::Connection::open(self.config.data_dir.join("unisync.db"))
            .expect("open node SQLCipher db");
        #[cfg(feature = "sqlcipher")]
        {
            let pragma_val = format!("x'{}'", hex::encode(id.db_master_key()));
            conn.pragma_update(None, "key", pragma_val.as_str())
                .expect("unlock node SQLCipher db");
        }
        let b64: String = conn
            .query_row(
                "SELECT value FROM kv_config WHERE key = 'team_user_identity_secret_v1'",
                [],
                |row| row.get(0),
            )
            .expect("team_user_identity_secret_v1 must exist in kv_config");
        let wrap_key =
            hkdf_sha256_32(b"", id.db_master_key(), b"unisync-local-user-key-wrap-v1").unwrap();
        let raw = BASE64_STD.decode(b64).unwrap();
        let nonce: [u8; 24] = raw[..24].try_into().unwrap();
        let plain = xchacha_open(
            &wrap_key,
            &nonce,
            b"unisync-local-user-key-wrap-v1",
            &raw[24..],
        )
        .unwrap();
        let secret: [u8; 32] = plain.try_into().unwrap();
        let keys = UserIdentityKeys::from_secret_bytes(secret);
        assert_eq!(keys.user_id(), self.engine.user_identity().user_id);
        keys
    }

    fn shutdown(&self) {
        self.engine.shutdown();
    }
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
        sleep(Duration::from_millis(30)).await;
    }
}

fn probe() -> ClipboardProbe {
    ClipboardProbe::default()
}

async fn pair_personal(host: &Arc<UniSyncEngine>, joiner: &Arc<UniSyncEngine>) {
    let pin = host
        .start_pairing_acceptor(PairingMode::Pin6, 120)
        .unwrap()
        .pin6
        .unwrap();
    joiner
        .pair_with_pin(host.local_quic_addr(), &pin)
        .await
        .expect("pair personal engines");
    // A transport link can precede adoption of the paired user identity.
    // Wait for the binding used by Team admission before creating a Team.
    eventually("personal engines connected with a shared user identity", || async {
        host.connected_peers()
            .await
            .iter()
            .any(|(id, _)| *id == joiner.device_id())
            && joiner
                .connected_peers()
                .await
                .iter()
                .any(|(id, _)| *id == host.device_id())
            && host.user_identity().user_id == joiner.user_identity().user_id
    })
    .await;
}

/// Sends signed `TeamEpochUpdate` (and optional `TeamKeyGrant`) from `sender` to each live
/// `recipient` over a real `/unisync/team/1` QUIC TLS 1.3 mTLS session.
async fn send_team_governance_over_quic(
    sender: &LiveNode,
    tid: TeamCircleId,
    epoch: &TeamEpoch,
    key_grant: Option<&TeamKeyGrant>,
    recipients: &[&LiveNode],
) {
    let transport = sender.governance.get_or_init(|| {
        QuicTransport::bind_with_teams(
            SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
            sender.identity(),
            Arc::new(RwLock::new(None)),
            sender.engine.team_circles_registry(),
        )
        .expect("bind team governance sender transport")
    });

    let (hello_epoch, hello_hash) = {
        let reg = sender.engine.team_circles_registry();
        let guard = reg.read().unwrap();
        let mgr = guard.get(&tid).expect("sender has team circle");
        (mgr.current_epoch(), mgr.head_hash().unwrap())
    };
    let hello = TeamWireMessage::TeamHello {
        protocol_version: PROTOCOL_VERSION,
        team_circle_id: tid,
        team_epoch: hello_epoch,
        head_hash: hello_hash,
        sender_user_id: sender.engine.user_identity().user_id,
        sender_device: sender.engine.local_profile(),
        boot_id: Uuid::now_v7(),
    };

    for peer in recipients {
        let conn = transport
            .connect_team_peer(
                peer.engine.local_quic_addr(),
                tid,
                peer.identity().ed25519_public_bytes(),
            )
            .await
            .expect("connect_team_peer for governance update");

        // 1. Complete TeamHello handshake so receiver spawns its authenticated reader loop.
        let (mut hs_send, mut hs_recv) = conn.open_bi().await.unwrap();
        write_team_wire_message(&mut hs_send, &hello).await.unwrap();
        hs_send.finish().unwrap();
        let reply = timeout(Duration::from_secs(5), read_team_wire_message(&mut hs_recv))
            .await
            .unwrap()
            .unwrap();
        assert!(
            matches!(reply, Some(TeamWireMessage::TeamHello { team_circle_id, .. }) if team_circle_id == tid),
            "expected TeamHello reply"
        );

        // 2. Push signed TeamEpochUpdate and wait for receiver to finish processing the stream.
        let (mut ep_send, mut ep_recv) = conn.open_bi().await.unwrap();
        write_team_wire_message(
            &mut ep_send,
            &TeamWireMessage::TeamEpochUpdate(epoch.clone()),
        )
        .await
        .unwrap();
        ep_send.finish().unwrap();
        let finished = timeout(Duration::from_secs(5), ep_recv.read_to_end(64))
            .await
            .expect("recipient stalled processing TeamEpochUpdate");
        // A signed LeaveUser closes the departing member's connection during application.
        // Require the specific close code and the exact committed epoch in this case. The
        // host may already have added the key change that follows a departure.
        if matches!(epoch.body.action, TeamAction::LeaveUser { .. }) && finished.is_err() {
            assert!(matches!(
                conn.close_reason(),
                Some(quinn::ConnectionError::ApplicationClosed(ref close))
                    if close.error_code.into_inner() == u64::from(QUIC_ERR_UNTRUSTED_TEAM_PEER)
            ));
            assert!(peer
                .engine
                .storage()
                .load_team_circle_snapshot(tid)
                .unwrap()
                .unwrap()
                .epoch_chain
                .contains(epoch));
        } else {
            assert!(finished.expect("TeamEpochUpdate stream failed").is_empty());
        }

        // 3. Push optional hash-bound TeamKeyGrant.
        if let Some(grant) = key_grant {
            let (mut kg_send, mut kg_recv) = conn.open_bi().await.unwrap();
            write_team_wire_message(&mut kg_send, &TeamWireMessage::TeamKeyGrant(grant.clone()))
                .await
                .unwrap();
            kg_send.finish().unwrap();
            assert!(timeout(Duration::from_secs(5), kg_recv.read_to_end(64))
                .await
                .expect("recipient stalled processing TeamKeyGrant")
                .expect("TeamKeyGrant stream failed")
                .is_empty());
        }

        conn.close(0u32.into(), b"governance delivered");
    }
}

/// Sign on a detached manager and let the engines validate and persist the change over QUIC.
/// An active peer forwards the signed change to the author, exercising both directions.
async fn commit_and_broadcast_governance(
    author: &LiveNode,
    tid: TeamCircleId,
    peers: &[&LiveNode],
    mutate: impl FnOnce(&mut TeamCircleManager, &DeviceIdentity) -> (TeamEpoch, Option<TeamKeyGrant>),
) -> (TeamEpoch, Option<TeamKeyGrant>) {
    let mut signer = author
        .engine
        .team_circles_registry()
        .read()
        .unwrap()
        .get(&tid)
        .expect("author holds team circle")
        .clone();
    let (epoch, grant) = mutate(&mut signer, &author.identity());
    send_team_governance_over_quic(author, tid, &epoch, grant.as_ref(), peers).await;
    let active = signer.is_active_device(&author.engine.device_id());
    if active {
        send_team_governance_over_quic(peers[0], tid, &epoch, grant.as_ref(), &[author]).await;
    }
    for node in peers.iter().copied().chain(active.then_some(author)) {
        let saved = node
            .engine
            .storage()
            .load_team_circle_snapshot(tid)
            .unwrap()
            .unwrap();
        assert!(saved.epoch_chain.contains(&epoch), "signed epoch was not committed");
        if let Some(grant) = &grant {
            assert_eq!(saved.key_epoch_hash, grant.rotation_epoch_hash);
        }
    }
    (epoch, grant)
}

/// After a departure the host replaces the key. Waits for that at `epoch` and passes both
/// changes on to `peers`, which may have no live link to the host.
async fn share_departure(host: &LiveNode, tid: TeamCircleId, epoch: u64, peers: &[&LiveNode]) {
    let up_to_date = |node: &LiveNode| {
        node.engine
            .team_circles_registry()
            .read()
            .unwrap()
            .get(&tid)
            .is_some_and(|m| m.current_epoch() == epoch && m.is_key_current())
    };
    eventually("the host replaces the key after a departure", || async { up_to_date(host) }).await;
    let mgr = host.engine.team_circles_registry().read().unwrap().get(&tid).unwrap().clone();
    let chain = &mgr.snapshot().epoch_chain;
    let [left, rekeyed] = &chain[chain.len() - 2..] else {
        panic!("incomplete history");
    };
    assert!(matches!(rekeyed.body.action, TeamAction::RotateKey { .. }));
    let grant = mgr.current_key_grant().unwrap().unwrap();
    send_team_governance_over_quic(host, tid, left, None, peers).await;
    send_team_governance_over_quic(host, tid, rekeyed, Some(&grant), peers).await;
    eventually("the others have the new key", || async { peers.iter().all(|n| up_to_date(n)) }).await;
}

/// Ensures `host` holds an active `/unisync/team/1` engine link to every `peer` in `peers`
/// (re-establishing any link that was displaced when a temporary governance sender closed).
async fn ensure_live_team_links(host: &LiveNode, tid: TeamCircleId, peers: &[&LiveNode]) {
    let mut need = Vec::new();
    let teams = host.engine.list_dispatch_teams().await.unwrap();
    let view = teams
        .into_iter()
        .find(|c| c.team_circle_id == tid)
        .expect("host holds team circle");
    for peer in peers {
        let online = view
            .members
            .iter()
            .flat_map(|m| m.devices.iter())
            .any(|d| d.device_id == peer.engine.device_id() && d.online);
        if !online {
            need.push(*peer);
        }
    }
    if need.is_empty() {
        return;
    }
    let ping = host
        .engine
        .capture_manual_text(
            "warming up the link".into(),
            None,
            None,
            &probe(),
        )
        .await
        .unwrap()
        .unwrap();
    let routes = need
        .iter()
        .map(|p| TeamDispatchRoute {
            recipient_user_id: p.engine.user_identity().user_id,
            recipient_device_ids: vec![p.engine.device_id()],
            item_ids: vec![ping.id],
            note: None,
            overridden_secret_item_ids: vec![],
        })
        .collect();
    let batch = host
        .engine
        .dispatch_team_batch(TeamDispatchPlan {
            team_circle_id: tid,
            ttl_secs: 60,
            routes,
        })
        .await
        .expect("dispatch link-warm ping");
    eventually("host re-establishes live /unisync/team/1 links to peers", || async {
        let teams = host.engine.list_dispatch_teams().await.unwrap();
        let Some(v) = teams.into_iter().find(|c| c.team_circle_id == tid) else {
            return false;
        };
        need.iter().all(|p| {
            v.members
                .iter()
                .flat_map(|m| m.devices.iter())
                .any(|d| d.device_id == p.engine.device_id() && d.online)
        })
    })
    .await;
    for rcpt in batch.device_receipts {
        let _ = host.engine.cancel_team_dispatch(rcpt.dispatch_id).await;
    }
}

fn compute_expected_aggregate_blake3(verified_items: &[(u32, [u8; 32])]) -> [u8; 32] {
    let mut sorted = verified_items.to_vec();
    sorted.sort_by_key(|(idx, _)| *idx);
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"unisync-team-dispatch-aggregate-v1");
    for (idx, digest) in sorted {
        hasher.update(&idx.to_be_bytes());
        hasher.update(&digest);
    }
    *hasher.finalize().as_bytes()
}

// ── Test 1: 100% TeamTtlMode Matrix (EphemeralSession Ext+Expiry, Today, Persistent) ──

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn team_ttl_mode_full_matrix_ephemeral_extension_expiry_today_persistent() {
    let d_host = tempdir().unwrap();
    let d_member = tempdir().unwrap();

    let host = LiveNode::start(d_host.path(), "TtlHost", PlatformKind::MacOs).await;
    let member = LiveNode::start(d_member.path(), "TtlMember", PlatformKind::Windows).await;
    let member_uid = member.engine.user_identity().user_id;
    let member_did = member.engine.device_id();

    // ── 1A. EphemeralSession: Extension AND Live Expiry ────────────────────────
    let eph = host
        .engine
        .create_team_circle(CreateTeamCircleParams {
            name: "Sprint Ephemeral".into(),
            ttl_mode: TeamTtlMode::EphemeralSession,
            join_policy: TeamJoinPolicy::CodeAndNearby,
            ..Default::default()
        })
        .unwrap();
    let eph_id = eph.team_circle_id;
    assert_eq!(eph.ttl_mode, TeamTtlMode::EphemeralSession);
    let orig_eph_exp = eph
        .expires_at_ms
        .expect("EphemeralSession must carry expires_at_ms");

    member
        .engine
        .join_team_circle_room_code(
            eph_id,
            host.engine.local_quic_addr(),
            &eph.room_code.unwrap(),
        )
        .await
        .unwrap();

    // Dispatch 2 clips into EphemeralSession; Member promotes one and leaves one unpromoted.
    member
        .engine
        .set_team_auto_accept_policy(eph_id, TeamAutoAcceptPolicy::AutoAcceptAll)
        .unwrap();
    let clip_promote = host
        .engine
        .capture_manual_text("EPH_PROMOTED_SURVIVOR".into(), None, None, &probe())
        .await
        .unwrap()
        .unwrap();
    let clip_burn = host
        .engine
        .capture_manual_text("EPH_UNPROMOTED_BURNS".into(), None, None, &probe())
        .await
        .unwrap()
        .unwrap();
    host.engine
        .dispatch_team_batch(TeamDispatchPlan {
            team_circle_id: eph_id,
            ttl_secs: 0,
            routes: vec![TeamDispatchRoute {
                recipient_user_id: member_uid,
                recipient_device_ids: vec![member_did],
                item_ids: vec![clip_promote.id, clip_burn.id],
                note: None,
                overridden_secret_item_ids: vec![],
            }],
        })
        .await
        .unwrap();

    eventually("member receives both ephemeral inbox items", || async {
        member
            .engine
            .list_team_inbox(Some(eph_id))
            .unwrap()
            .iter()
            .map(|b| b.items.len())
            .sum::<usize>()
            == 2
    })
    .await;

    let survivor_team_item_id = member
        .engine
        .list_team_inbox(Some(eph_id))
        .unwrap()
        .into_iter()
        .flat_map(|b| b.items)
        .find(|i| i.row.title_preview.contains("EPH_PROMOTED_SURVIVOR"))
        .unwrap()
        .row
        .team_item_id;
    let promoted_personal_id = member
        .engine
        .promote_team_item(survivor_team_item_id, None)
        .unwrap();

    // EXTENSION: Host extends EphemeralSession TTL by +2 hours via signed UpdatePolicy!
    let extended_exp = orig_eph_exp + 2 * 3_600_000;
    commit_and_broadcast_governance(&host, eph_id, &[&member], |mgr, id| {
        let mut policy = mgr.policy().clone();
        policy.expires_at_ms = Some(extended_exp);
        let ep = mgr.update_policy(id, policy, now_unix_ms()).unwrap();
        (ep, None)
    })
    .await;

    eventually("member reflects extended EphemeralSession expires_at_ms", || async {
        member
            .engine
            .list_team_circles()
            .unwrap()
            .into_iter()
            .find(|c| c.team_circle_id == eph_id)
            .is_some_and(|c| c.expires_at_ms == Some(extended_exp))
    })
    .await;
    assert_eq!(
        host.engine
            .list_team_circles()
            .unwrap()
            .into_iter()
            .find(|c| c.team_circle_id == eph_id)
            .unwrap()
            .expires_at_ms,
        Some(extended_exp)
    );

    // Purging at `orig_eph_exp + 1_000` MUST NOT expire the extended session!
    let purge_mid = host
        .engine
        .storage()
        .purge_expired_team_data(orig_eph_exp + 1_000)
        .unwrap();
    assert_eq!(
        purge_mid.expired_circles, 0,
        "extended EphemeralSession must NOT expire at original deadline"
    );

    // Leave time for the two authenticated round trips before the real expiry sweep.
    let soon_exp = now_unix_ms() + 5_000;
    commit_and_broadcast_governance(&host, eph_id, &[&member], |mgr, id| {
        let mut policy = mgr.policy().clone();
        policy.expires_at_ms = Some(soon_exp);
        let ep = mgr.update_policy(id, policy, now_unix_ms()).unwrap();
        (ep, None)
    })
    .await;

    eventually("member adopts short expires_at_ms before expiry sweep", || async {
        member
            .engine
            .team_circles_registry()
            .read()
            .unwrap()
            .get(&eph_id)
            .is_some_and(|m| m.policy().expires_at_ms == Some(soon_exp))
            || member
                .engine
                .storage()
                .list_team_circles(false)
                .unwrap()
                .iter()
                .any(|r| r.team_circle_id == eph_id && r.status == TeamCircleStatus::Expired)
    })
    .await;

    // Wait for real wall-clock expiry + live background sweep on both Host and Member!
    eventually("live EphemeralSession expires and is swept on host and member", || async {
        let host_gone = host.engine.list_team_circles().unwrap().is_empty()
            && host.engine.team_circles_registry().read().unwrap().get(&eph_id).is_none()
            && host
                .engine
                .storage()
                .list_team_circles(false)
                .unwrap()
                .iter()
                .any(|r| r.team_circle_id == eph_id && r.status == TeamCircleStatus::Expired);
        let member_gone = member.engine.list_team_circles().unwrap().is_empty()
            && member.engine.team_circles_registry().read().unwrap().get(&eph_id).is_none()
            && member
                .engine
                .storage()
                .list_team_circles(false)
                .unwrap()
                .iter()
                .any(|r| r.team_circle_id == eph_id && r.status == TeamCircleStatus::Expired);
        host_gone && member_gone
    })
    .await;

    // Attempting to dispatch on expired EphemeralSession MUST FAIL!
    let post_exp_clip = host
        .engine
        .capture_manual_text("POST_EXPIRY_REJECTED".into(), None, None, &probe())
        .await
        .unwrap()
        .unwrap();
    assert!(
        host.engine
            .dispatch_team_batch(TeamDispatchPlan {
                team_circle_id: eph_id,
                ttl_secs: 600,
                routes: vec![TeamDispatchRoute {
                    recipient_user_id: member_uid,
                    recipient_device_ids: vec![member_did],
                    item_ids: vec![post_exp_clip.id],
                    note: None,
                    overridden_secret_item_ids: vec![],
                }],
            })
            .await
            .is_err(),
        "dispatch on expired EphemeralSession must fail"
    );

    // Unpromoted inbox item was purged, while promoted Personal item survived!
    let leftover_eph_inbox: Vec<_> = member
        .engine
        .list_team_inbox(Some(eph_id))
        .unwrap()
        .into_iter()
        .flat_map(|b| b.items)
        .collect();
    assert!(
        !leftover_eph_inbox
            .iter()
            .any(|i| i.row.title_preview.contains("EPH_UNPROMOTED_BURNS")),
        "unpromoted ephemeral item must be purged on expiry"
    );
    assert!(
        member
            .engine
            .storage()
            .get_item(promoted_personal_id)
            .unwrap()
            .is_some(),
        "promoted Personal item must survive EphemeralSession expiry"
    );

    // ── 1B. TeamTtlMode::Today ────────────────────────────────────────────────
    let today = host
        .engine
        .create_team_circle(CreateTeamCircleParams {
            name: "Today Standup".into(),
            ttl_mode: TeamTtlMode::Today,
            join_policy: TeamJoinPolicy::CodeAndNearby,
            ..Default::default()
        })
        .unwrap();
    let today_id = today.team_circle_id;
    assert_eq!(today.ttl_mode, TeamTtlMode::Today);
    let today_exp = today.expires_at_ms.expect("Today mode must set expires_at_ms");
    assert!(
        today_exp > orig_eph_exp,
        "Today TTL (12h) must exceed EphemeralSession default TTL (4h)"
    );

    member
        .engine
        .join_team_circle_room_code(
            today_id,
            host.engine.local_quic_addr(),
            &today.room_code.unwrap(),
        )
        .await
        .unwrap();
    member
        .engine
        .set_team_auto_accept_policy(today_id, TeamAutoAcceptPolicy::AutoAcceptAll)
        .unwrap();
    let today_clip = host
        .engine
        .capture_manual_text("TODAY_ROOM_CLIP".into(), None, None, &probe())
        .await
        .unwrap()
        .unwrap();
    host.engine
        .dispatch_team_batch(TeamDispatchPlan {
            team_circle_id: today_id,
            ttl_secs: 0,
            routes: vec![TeamDispatchRoute {
                recipient_user_id: member_uid,
                recipient_device_ids: vec![member_did],
                item_ids: vec![today_clip.id],
                note: None,
                overridden_secret_item_ids: vec![],
            }],
        })
        .await
        .unwrap();
    eventually("member receives Today clip", || async {
        !member.engine.list_team_inbox(Some(today_id)).unwrap().is_empty()
    })
    .await;

    // Still active just before `today_exp`, expires immediately at `today_exp`.
    assert_eq!(
        member
            .engine
            .storage()
            .purge_expired_team_data(today_exp - 5_000)
            .unwrap()
            .expired_circles,
        0
    );
    let today_purge = member
        .engine
        .storage()
        .purge_expired_team_data(today_exp + 1)
        .unwrap();
    assert_eq!(today_purge.expired_circles, 1);
    assert_eq!(today_purge.purged_inbox_items, 1);

    // ── 1C. TeamTtlMode::Persistent ───────────────────────────────────────────
    let persistent = host
        .engine
        .create_team_circle(CreateTeamCircleParams {
            name: "Core Persistent".into(),
            ttl_mode: TeamTtlMode::Persistent,
            join_policy: TeamJoinPolicy::CodeAndNearby,
            ..Default::default()
        })
        .unwrap();
    let pers_id = persistent.team_circle_id;
    assert_eq!(persistent.ttl_mode, TeamTtlMode::Persistent);
    assert!(
        persistent.expires_at_ms.is_none(),
        "Persistent Team Circle must have expires_at_ms == None"
    );

    member
        .engine
        .join_team_circle_room_code(
            pers_id,
            host.engine.local_quic_addr(),
            &persistent.room_code.unwrap(),
        )
        .await
        .unwrap();
    member
        .engine
        .set_team_auto_accept_policy(pers_id, TeamAutoAcceptPolicy::AutoAcceptAll)
        .unwrap();
    let pers_clip = host
        .engine
        .capture_manual_text("PERSISTENT_FOREVER_CLIP".into(), None, None, &probe())
        .await
        .unwrap()
        .unwrap();
    host.engine
        .dispatch_team_batch(TeamDispatchPlan {
            team_circle_id: pers_id,
            ttl_secs: 0,
            routes: vec![TeamDispatchRoute {
                recipient_user_id: member_uid,
                recipient_device_ids: vec![member_did],
                item_ids: vec![pers_clip.id],
                note: None,
                overridden_secret_item_ids: vec![],
            }],
        })
        .await
        .unwrap();
    eventually("member receives Persistent clip", || async {
        !member.engine.list_team_inbox(Some(pers_id)).unwrap().is_empty()
    })
    .await;

    // Even 1 year in the future, Persistent circle & its inbox item NEVER expire!
    let one_year_later = now_unix_ms() + 365 * 24 * 3_600_000;
    let pers_purge = member
        .engine
        .storage()
        .purge_expired_team_data(one_year_later)
        .unwrap();
    assert_eq!(pers_purge.expired_circles, 0);
    assert_eq!(pers_purge.purged_inbox_items, 0);
    assert!(
        member
            .engine
            .list_team_circles()
            .unwrap()
            .iter()
            .any(|c| c.team_circle_id == pers_id && c.ttl_mode == TeamTtlMode::Persistent)
    );

    // Restart Host from disk and verify Persistent circle reloads as Active with expires_at_ms == None!
    let host_cfg = host.config.clone();
    host.shutdown();
    drop(host);
    let restarted_host = UniSyncEngine::start(host_cfg).await.unwrap();
    let reloaded = restarted_host
        .list_team_circles()
        .unwrap()
        .into_iter()
        .find(|c| c.team_circle_id == pers_id)
        .expect("Persistent circle must survive engine restart");
    assert_eq!(reloaded.ttl_mode, TeamTtlMode::Persistent);
    assert_eq!(reloaded.expires_at_ms, None);
    assert_eq!(reloaded.status, TeamCircleStatus::Active);

    restarted_host.shutdown();
    member.shutdown();
}

// ── Test 2: 100% TeamJoinPolicy Matrix (CodeAndNearby, CodeOrQrOnly, Locked) ──

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn team_join_policy_full_matrix_code_and_nearby_code_or_qr_only_and_locked() {
    let d_host = tempdir().unwrap();
    let d_j1 = tempdir().unwrap();
    let d_j2 = tempdir().unwrap();
    let d_j3 = tempdir().unwrap();
    let d_j4 = tempdir().unwrap();

    let host = LiveNode::start(d_host.path(), "PolicyHost", PlatformKind::MacOs).await;
    let j_code = LiveNode::start(d_j1.path(), "JoinerCode", PlatformKind::Windows).await;
    let j_qr = LiveNode::start(d_j2.path(), "JoinerQR", PlatformKind::Linux).await;
    let j_nearby = LiveNode::start(d_j3.path(), "JoinerNearby", PlatformKind::MacOs).await;
    let j_locked = LiveNode::start(d_j4.path(), "JoinerBlocked", PlatformKind::Linux).await;

    let host_addr = host.engine.local_quic_addr();

    // ── 2A. CodeAndNearby: Room Code, QR URI, AND Nearby Approval ALL succeed ─
    let open = host
        .engine
        .create_team_circle(CreateTeamCircleParams {
            name: "Open Room".into(),
            ttl_mode: TeamTtlMode::Persistent,
            join_policy: TeamJoinPolicy::CodeAndNearby,
            ..Default::default()
        })
        .unwrap();
    let open_id = open.team_circle_id;
    let open_code = open.room_code.clone().expect("room_code armed");
    let open_qr = open.qr_uri.clone().expect("qr_uri armed");

    j_code
        .engine
        .join_team_circle_room_code(open_id, host_addr, &open_code)
        .await
        .expect("CodeAndNearby allows Room Code join");
    j_qr.engine
        .join_team_circle_qr(&open_qr)
        .await
        .expect("CodeAndNearby allows QR join");

    let nearby_prompt = j_nearby
        .engine
        .request_team_nearby_join(open_id, Some(host_addr))
        .await
        .expect("CodeAndNearby allows Nearby join request");
    eventually("host sees incoming nearby prompt", || async {
        host.engine
            .pending_team_nearby_joins()
            .iter()
            .any(|p| p.incoming && p.team_circle_id == open_id)
    })
    .await;
    let host_prompt = host
        .engine
        .pending_team_nearby_joins()
        .into_iter()
        .find(|p| p.incoming && p.team_circle_id == open_id)
        .unwrap();
    assert_eq!(host_prompt.verification_code, nearby_prompt.verification_code);
    assert_eq!(host_prompt.motif, nearby_prompt.motif);
    host.engine
        .approve_team_join_in(host_prompt.request_id, open_id)
        .await
        .expect("approve nearby join in CodeAndNearby");

    eventually("j_nearby admitted to CodeAndNearby circle", || async {
        j_nearby
            .engine
            .list_team_circles()
            .unwrap()
            .iter()
            .any(|c| c.team_circle_id == open_id)
    })
    .await;
    assert_eq!(
        host.engine
            .list_team_circles()
            .unwrap()
            .into_iter()
            .find(|c| c.team_circle_id == open_id)
            .unwrap()
            .members
            .len(),
        4
    );

    // ── 2B. CodeOrQrOnly: Nearby REJECTED, Room Code & QR SUCCEED ─────────────
    let qr_only = host
        .engine
        .create_team_circle(CreateTeamCircleParams {
            name: "Code QR Only".into(),
            ttl_mode: TeamTtlMode::Persistent,
            join_policy: TeamJoinPolicy::CodeOrQrOnly,
            ..Default::default()
        })
        .unwrap();
    let qr_only_id = qr_only.team_circle_id;
    let qr_only_code = qr_only.room_code.clone().expect("room_code armed");
    let qr_only_uri = qr_only.qr_uri.clone().expect("qr_uri armed");

    assert!(
        j_nearby
            .engine
            .request_team_nearby_join(qr_only_id, Some(host_addr))
            .await
            .is_err(),
        "CodeOrQrOnly MUST reject Nearby join requests"
    );
    assert!(
        host.engine
            .pending_team_nearby_joins()
            .iter()
            .all(|p| p.team_circle_id != qr_only_id),
        "CodeOrQrOnly must not enqueue any pending nearby prompt"
    );

    j_code
        .engine
        .join_team_circle_room_code(qr_only_id, host_addr, &qr_only_code)
        .await
        .expect("CodeOrQrOnly allows Room Code join");
    j_qr.engine
        .join_team_circle_qr(&qr_only_uri)
        .await
        .expect("CodeOrQrOnly allows QR join");

    // ── 2C. Locked: Created-Locked AND Dynamically-Locked REJECT ALL joins ────
    let locked = host
        .engine
        .create_team_circle(CreateTeamCircleParams {
            name: "Locked Vault".into(),
            ttl_mode: TeamTtlMode::Persistent,
            join_policy: TeamJoinPolicy::Locked,
            ..Default::default()
        })
        .unwrap();
    let locked_id = locked.team_circle_id;
    assert_eq!(locked.join_policy, TeamJoinPolicy::Locked);
    assert!(locked.room_code.is_none(), "Locked circle must not mint room_code");
    assert!(locked.qr_uri.is_none(), "Locked circle must not mint qr_uri");
    assert!(
        host.engine.rotate_team_join_credentials(locked_id, 3600).is_err(),
        "Locked circle must reject rotate_team_join_credentials"
    );
    assert!(
        j_locked
            .engine
            .join_team_circle_room_code(locked_id, host_addr, "123456")
            .await
            .is_err(),
        "Locked circle must reject Room Code join"
    );
    assert!(
        j_locked
            .engine
            .request_team_nearby_join(locked_id, Some(host_addr))
            .await
            .is_err(),
        "Locked circle must reject Nearby join"
    );

    // Dynamically transition `open_id` (which ALREADY had minted `open_code` & `open_qr`) to Locked!
    commit_and_broadcast_governance(&host, open_id, &[&j_code, &j_qr, &j_nearby], |mgr, id| {
        let mut p = mgr.policy().clone();
        p.join_policy = TeamJoinPolicy::Locked;
        let ep = mgr.update_policy(id, p, now_unix_ms()).unwrap();
        (ep, None)
    })
    .await;

    assert!(
        j_locked
            .engine
            .join_team_circle_room_code(open_id, host_addr, &open_code)
            .await
            .is_err(),
        "dynamically Locked circle must reject previously minted Room Code"
    );
    assert!(
        j_locked.engine.join_team_circle_qr(&open_qr).await.is_err(),
        "dynamically Locked circle must reject previously minted QR URI"
    );
    assert!(
        j_locked
            .engine
            .request_team_nearby_join(open_id, Some(host_addr))
            .await
            .is_err(),
        "dynamically Locked circle must reject Nearby join"
    );
    assert!(j_locked.engine.list_team_circles().unwrap().is_empty());

    // Locked circle suppresses mDNS room beacon (emits only opaque blinded `ptag` presence).
    let locked_mdns = {
        let reg = host.engine.team_circles_registry();
        let guard = reg.read().unwrap();
        let mut single = TeamCircleRegistry::new();
        single.insert(guard.get(&open_id).unwrap().clone());
        build_team_mdns_records(&single, host.engine.device_id(), "PolicyHost", now_unix_ms())
    };
    assert_eq!(locked_mdns.len(), 1);
    assert_eq!(
        locked_mdns[0].properties.get("kind").map(String::as_str),
        Some("presence")
    );

    // Existing members in the now-Locked circle still dispatch clips cleanly!
    j_code
        .engine
        .set_team_auto_accept_policy(open_id, TeamAutoAcceptPolicy::AutoAcceptAll)
        .unwrap();
    let locked_clip = host
        .engine
        .capture_manual_text("DISPATCH_STILL_WORKS_WHILE_LOCKED".into(), None, None, &probe())
        .await
        .unwrap()
        .unwrap();
    host.engine
        .dispatch_team_batch(TeamDispatchPlan {
            team_circle_id: open_id,
            ttl_secs: 600,
            routes: vec![TeamDispatchRoute {
                recipient_user_id: j_code.engine.user_identity().user_id,
                recipient_device_ids: vec![j_code.engine.device_id()],
                item_ids: vec![locked_clip.id],
                note: None,
                overridden_secret_item_ids: vec![],
            }],
        })
        .await
        .unwrap();
    eventually("existing member receives clip while circle is Locked", || async {
        !j_code.engine.list_team_inbox(Some(open_id)).unwrap().is_empty()
    })
    .await;

    host.shutdown();
    j_code.shutdown();
    j_qr.shutdown();
    j_nearby.shutdown();
    j_locked.shutdown();
}

// ── Test 3: 100% TeamAutoAcceptPolicy Matrix (Ask, Under10Mb, All) ────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn team_auto_accept_policy_full_matrix_ask_under_10mb_and_all() {
    let d_sender = tempdir().unwrap();
    let d_recv = tempdir().unwrap();

    let sender = LiveNode::start(d_sender.path(), "AutoSender", PlatformKind::MacOs).await;
    let recv = LiveNode::start(d_recv.path(), "AutoReceiver", PlatformKind::Windows).await;

    let circle = sender
        .engine
        .create_team_circle(CreateTeamCircleParams {
            name: "AutoAccept Lab".into(),
            ttl_mode: TeamTtlMode::Persistent,
            ..Default::default()
        })
        .unwrap();
    let tid = circle.team_circle_id;
    recv.engine
        .join_team_circle_room_code(
            tid,
            sender.engine.local_quic_addr(),
            &circle.room_code.unwrap(),
        )
        .await
        .unwrap();

    let recv_uid = recv.engine.user_identity().user_id;
    let recv_did = recv.engine.device_id();
    let mut recv_events = recv.engine.subscribe();

    // ── 3A. AskEveryTime: small clip MUST prompt and wait for explicit consent ─
    recv.engine
        .set_team_auto_accept_policy(tid, TeamAutoAcceptPolicy::AskEveryTime)
        .unwrap();
    let small_clip = sender
        .engine
        .capture_manual_text("ASK_EVERY_TIME_CLIP".into(), None, None, &probe())
        .await
        .unwrap()
        .unwrap();
    let rcpt_ask = sender
        .engine
        .dispatch_team_batch(TeamDispatchPlan {
            team_circle_id: tid,
            ttl_secs: 600,
            routes: vec![TeamDispatchRoute {
                recipient_user_id: recv_uid,
                recipient_device_ids: vec![recv_did],
                item_ids: vec![small_clip.id],
                note: None,
                overridden_secret_item_ids: vec![],
            }],
        })
        .await
        .unwrap();
    let did_ask = rcpt_ask.device_receipts[0].dispatch_id;

    let offer_ask = timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(EngineEvent::TeamOfferArrived(snap)) = recv_events.recv().await {
                if snap.dispatch_id == did_ask {
                    return snap;
                }
            }
        }
    })
    .await
    .expect("AskEveryTime MUST emit TeamOfferArrived");
    assert_eq!(offer_ask.items.len(), 1);
    assert!(
        recv.engine.list_team_inbox(Some(tid)).unwrap().is_empty(),
        "AskEveryTime must NOT auto-deliver before explicit consent"
    );

    recv.engine
        .respond_team_offer(did_ask, TeamOfferAction::AcceptAll, None, false)
        .await
        .unwrap();
    eventually("AskEveryTime clip lands after explicit accept", || async {
        sender
            .engine
            .storage()
            .get_team_dispatch(did_ask)
            .unwrap()
            .is_some_and(|r| r.status == TeamDispatchStatus::AcceptedVerified)
            && recv.engine.list_team_inbox(Some(tid)).unwrap().len() == 1
    })
    .await;

    // ── 3B. AutoAcceptUnder10Mb: under-10MiB auto-accepts; over-10MiB prompts ─
    recv.engine
        .set_team_auto_accept_policy(tid, TeamAutoAcceptPolicy::AutoAcceptUnder10Mb)
        .unwrap();

    // Under 10 MiB: 256 KiB binary file
    let under_path = d_sender.path().join("under_10mb.bin");
    let under_bytes: Vec<u8> = (0..(256 * 1024)).map(|i| (i % 251) as u8).collect();
    let under_hash = *blake3::hash(&under_bytes).as_bytes();
    std::fs::write(&under_path, &under_bytes).unwrap();
    let under_staged = sender
        .engine
        .stage_team_file(under_path)
        .await
        .unwrap()
        .unwrap();

    while recv_events.try_recv().is_ok() {}
    let rcpt_under = sender
        .engine
        .dispatch_team_batch(TeamDispatchPlan {
            team_circle_id: tid,
            ttl_secs: 600,
            routes: vec![TeamDispatchRoute {
                recipient_user_id: recv_uid,
                recipient_device_ids: vec![recv_did],
                item_ids: vec![under_staged.id],
                note: None,
                overridden_secret_item_ids: vec![],
            }],
        })
        .await
        .unwrap();
    let did_under = rcpt_under.device_receipts[0].dispatch_id;

    eventually("under-10MiB file auto-accepts and verifies without prompt", || async {
        sender
            .engine
            .storage()
            .get_team_dispatch(did_under)
            .unwrap()
            .is_some_and(|r| r.status == TeamDispatchStatus::AcceptedVerified)
            && recv
                .engine
                .get_team_inbox_blob(&under_hash)
                .unwrap()
                .is_some_and(|b| b == under_bytes)
    })
    .await;
    // Confirm NO TeamOfferArrived was emitted for the auto-accepted under-10MiB file.
    while let Ok(ev) = recv_events.try_recv() {
        if let EngineEvent::TeamOfferArrived(snap) = ev {
            assert_ne!(
                snap.dispatch_id, did_under,
                "under-10MiB dispatch must auto-accept without prompting"
            );
        }
    }

    // Over 10 MiB: 10 MiB + 64 KiB file (strictly > 10 * 1024 * 1024 bytes)
    let over1_path = d_sender.path().join("over_10mb_prompt.bin");
    let over1_len = 10 * 1024 * 1024 + 65_536;
    let over1_bytes: Vec<u8> = (0..over1_len).map(|i| ((i * 7 + 13) % 253) as u8).collect();
    let over1_hash = *blake3::hash(&over1_bytes).as_bytes();
    std::fs::write(&over1_path, &over1_bytes).unwrap();
    let over1_staged = sender
        .engine
        .stage_team_file(over1_path)
        .await
        .unwrap()
        .unwrap();

    let rcpt_over1 = sender
        .engine
        .dispatch_team_batch(TeamDispatchPlan {
            team_circle_id: tid,
            ttl_secs: 600,
            routes: vec![TeamDispatchRoute {
                recipient_user_id: recv_uid,
                recipient_device_ids: vec![recv_did],
                item_ids: vec![over1_staged.id],
                note: Some("Large build artifact".into()),
                overridden_secret_item_ids: vec![],
            }],
        })
        .await
        .unwrap();
    let did_over1 = rcpt_over1.device_receipts[0].dispatch_id;

    let offer_over1 = timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(EngineEvent::TeamOfferArrived(snap)) = recv_events.recv().await {
                if snap.dispatch_id == did_over1 {
                    return snap;
                }
            }
        }
    })
    .await
    .expect("over-10MiB file under AutoAcceptUnder10Mb MUST require explicit accept");
    assert!(offer_over1.total_bytes > 10 * 1024 * 1024);
    assert!(
        recv.engine.get_team_inbox_blob(&over1_hash).unwrap().is_none(),
        "over-10MiB blob must NOT stream before explicit accept"
    );

    recv.engine
        .respond_team_offer(did_over1, TeamOfferAction::AcceptAll, None, false)
        .await
        .unwrap();
    eventually("over-10MiB file transfers and passes BLAKE3 after explicit accept", || async {
        sender
            .engine
            .storage()
            .get_team_dispatch(did_over1)
            .unwrap()
            .is_some_and(|r| r.status == TeamDispatchStatus::AcceptedVerified)
            && recv
                .engine
                .get_team_inbox_blob(&over1_hash)
                .unwrap()
                .is_some_and(|b| b.len() == over1_len && *blake3::hash(&b).as_bytes() == over1_hash)
    })
    .await;

    // ── 3C. AutoAcceptAll: >10MiB auto-accepts; marked_sensitive STILL prompts ─
    recv.engine
        .set_team_auto_accept_policy(tid, TeamAutoAcceptPolicy::AutoAcceptAll)
        .unwrap();

    let over2_path = d_sender.path().join("over_10mb_auto_all.bin");
    let over2_len = 10 * 1024 * 1024 + 32_768;
    let over2_bytes: Vec<u8> = (0..over2_len).map(|i| ((i * 11 + 5) % 249) as u8).collect();
    let over2_hash = *blake3::hash(&over2_bytes).as_bytes();
    std::fs::write(&over2_path, &over2_bytes).unwrap();
    let over2_staged = sender
        .engine
        .stage_team_file(over2_path)
        .await
        .unwrap()
        .unwrap();

    while recv_events.try_recv().is_ok() {}
    let rcpt_over2 = sender
        .engine
        .dispatch_team_batch(TeamDispatchPlan {
            team_circle_id: tid,
            ttl_secs: 600,
            routes: vec![TeamDispatchRoute {
                recipient_user_id: recv_uid,
                recipient_device_ids: vec![recv_did],
                item_ids: vec![over2_staged.id],
                note: None,
                overridden_secret_item_ids: vec![],
            }],
        })
        .await
        .unwrap();
    let did_over2 = rcpt_over2.device_receipts[0].dispatch_id;

    eventually("over-10MiB file auto-accepts under AutoAcceptAll", || async {
        sender
            .engine
            .storage()
            .get_team_dispatch(did_over2)
            .unwrap()
            .is_some_and(|r| r.status == TeamDispatchStatus::AcceptedVerified)
            && recv
                .engine
                .get_team_inbox_blob(&over2_hash)
                .unwrap()
                .is_some_and(|b| b.len() == over2_len && *blake3::hash(&b).as_bytes() == over2_hash)
    })
    .await;
    while let Ok(ev) = recv_events.try_recv() {
        if let EngineEvent::TeamOfferArrived(snap) = ev {
            assert_ne!(
                snap.dispatch_id, did_over2,
                "AutoAcceptAll must auto-accept >10MiB non-sensitive file"
            );
        }
    }

    // Security invariant: sensitive-marked item NEVER auto-accepts even under AutoAcceptAll!
    let secret = sender
        .engine
        .capture_manual_text(
            "AWS_ACCESS_KEY_ID=AKIAIOSFODNN7EXAMPLE".into(),
            None,
            None,
            &probe(),
        )
        .await
        .unwrap()
        .unwrap();
    let rcpt_secret = sender
        .engine
        .dispatch_team_batch(TeamDispatchPlan {
            team_circle_id: tid,
            ttl_secs: 0,
            routes: vec![TeamDispatchRoute {
                recipient_user_id: recv_uid,
                recipient_device_ids: vec![recv_did],
                item_ids: vec![secret.id],
                note: None,
                overridden_secret_item_ids: vec![secret.id],
            }],
        })
        .await
        .unwrap();
    let did_secret = rcpt_secret.device_receipts[0].dispatch_id;
    let secret_offer = timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(EngineEvent::TeamOfferArrived(snap)) = recv_events.recv().await {
                if snap.dispatch_id == did_secret {
                    return snap;
                }
            }
        }
    })
    .await
    .expect("marked_sensitive item MUST still prompt under AutoAcceptAll");
    assert!(secret_offer.has_sensitive_items);
    recv.engine
        .respond_team_offer(did_secret, TeamOfferAction::Decline, None, false)
        .await
        .unwrap();

    sender.shutdown();
    recv.shutdown();
}

// ── Test 4: 100% TeamRole & Governance Matrix + Unauthorized Rejections ───────

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn team_role_and_governance_full_matrix_and_unauthorized_rejections() {
    let d_alice = tempdir().unwrap();
    let d_bob = tempdir().unwrap();
    let d_carol1 = tempdir().unwrap();
    let d_carol2 = tempdir().unwrap();
    let d_dave1 = tempdir().unwrap();
    let d_dave2 = tempdir().unwrap();

    let alice = LiveNode::start(d_alice.path(), "Alice-Host", PlatformKind::MacOs).await;
    let bob = LiveNode::start(d_bob.path(), "Bob-CoHost", PlatformKind::Windows).await;
    let carol1 = LiveNode::start(d_carol1.path(), "Carol-Mac", PlatformKind::MacOs).await;
    let carol2 = LiveNode::start(d_carol2.path(), "Carol-Phone", PlatformKind::Android).await;
    let dave1 = LiveNode::start(d_dave1.path(), "Dave-Mac", PlatformKind::MacOs).await;
    let dave2 = LiveNode::start(d_dave2.path(), "Dave-Linux", PlatformKind::Linux).await;

    alice.engine.set_user_display_name("Alice".into()).await.unwrap();
    bob.engine.set_user_display_name("Bob".into()).await.unwrap();
    carol1.engine.set_user_display_name("Carol".into()).await.unwrap();
    dave1.engine.set_user_display_name("Dave".into()).await.unwrap();

    // Pair Carol's two devices & Dave's two devices on their respective Personal Circles so
    // each person shares a single verified `UserId` across 2 devices!
    pair_personal(&carol1.engine, &carol2.engine).await;
    pair_personal(&dave1.engine, &dave2.engine).await;

    let alice_uid = alice.engine.user_identity().user_id;
    let bob_uid = bob.engine.user_identity().user_id;
    let carol_uid = carol1.engine.user_identity().user_id;
    let dave_uid = dave1.engine.user_identity().user_id;

    // Alice creates the Team Circle (Host) and admits Bob, Carol (2 devices), Dave (2 devices).
    let team = alice
        .engine
        .create_team_circle(CreateTeamCircleParams {
            name: "Governance Lab".into(),
            ttl_mode: TeamTtlMode::Persistent,
            join_policy: TeamJoinPolicy::CodeAndNearby,
            ..Default::default()
        })
        .unwrap();
    let tid = team.team_circle_id;
    let code = team.room_code.clone().unwrap();
    let alice_addr = alice.engine.local_quic_addr();

    for joiner in [&bob, &carol1, &carol2, &dave1, &dave2] {
        joiner
            .engine
            .join_team_circle_room_code(tid, alice_addr, &code)
            .await
            .expect("join governance team");
    }

    // Ensure every member converges to the 6-device epoch 5 snapshot.
    eventually("all 6 devices converge on epoch 5", || async {
        [&alice, &bob, &carol1, &carol2, &dave1, &dave2]
            .iter()
            .all(|n| {
                n.engine
                    .team_circles_registry()
                    .read()
                    .unwrap()
                    .get(&tid)
                    .is_some_and(|m| m.current_epoch() == 5 && m.active_devices().len() == 6)
            })
    })
    .await;

    // ── 1. Unauthorized MEMBER rejections (local + forged live wire epoch!) ───
    {
        let mut probe_mgr = {
            let reg = carol1.engine.team_circles_registry();
            let guard = reg.read().unwrap();
            guard.get(&tid).unwrap().clone()
        };
        let c1_id = carol1.identity();
        let now = now_unix_ms();

        assert!(matches!(
            probe_mgr.set_role(&c1_id, bob_uid, TeamRole::CoHost, now),
            Err(TeamCircleError::InsufficientPermission(_))
        ));
        assert!(matches!(
            probe_mgr.transfer_host(&c1_id, carol_uid, now),
            Err(TeamCircleError::InsufficientPermission(_))
        ));
        let mut new_pol = probe_mgr.policy().clone();
        new_pol.join_policy = TeamJoinPolicy::Locked;
        assert!(matches!(
            probe_mgr.update_policy(&c1_id, new_pol, now),
            Err(TeamCircleError::InsufficientPermission(_))
        ));
        assert!(matches!(
            probe_mgr.revoke_device(&c1_id, dave2.engine.device_id(), "unauth", now),
            Err(TeamCircleError::InsufficientPermission(_))
        ));
        assert!(matches!(
            probe_mgr.revoke_user(&c1_id, dave_uid, "unauth", now),
            Err(TeamCircleError::InsufficientPermission(_))
        ));
        assert!(matches!(
            probe_mgr.rotate_key(&c1_id, "unauth", now),
            Err(TeamCircleError::InsufficientPermission(_))
        ));
        assert!(matches!(
            probe_mgr.dissolve(&c1_id, "unauth", now),
            Err(TeamCircleError::InsufficientPermission(_))
        ));

        // Also craft a real Member-signed forged `TeamAction::SetRole` TeamEpoch and send it over
        // LIVE `/unisync/team/1` QUIC to Alice — Alice's live engine MUST reject it!
        let prev = probe_mgr.snapshot().latest_epoch.clone();
        let mut forged_users = prev.body.users.clone();
        for u in &mut forged_users {
            if u.profile.user_id == carol_uid {
                u.role = TeamRole::CoHost;
            }
        }
        let body = TeamEpochBody {
            team_circle_id: tid,
            epoch: prev.body.epoch + 1,
            prev_epoch_hash: prev.epoch_hash().unwrap(),
            author_device_id: c1_id.device_id(),
            author_user_id: carol_uid,
            timestamp_ms: now,
            action: TeamAction::SetRole {
                target_user_id: carol_uid,
                new_role: TeamRole::CoHost,
            },
            policy: prev.body.policy.clone(),
            users: forged_users,
            revoked_user_ids: prev.body.revoked_user_ids.clone(),
            revoked_device_ids: prev.body.revoked_device_ids.clone(),
            dissolved: false,
        };
        let mut forged = TeamEpoch {
            body,
            signature: Vec::new(),
        };
        let sig_bytes = forged.signing_bytes().unwrap();
        forged.signature = c1_id.sign(&sig_bytes).to_vec();

        send_team_governance_over_quic(&carol1, tid, &forged, None, &[&alice]).await;
        assert_eq!(
            alice
                .engine
                .storage()
                .load_team_circle_snapshot(tid)
                .unwrap()
                .unwrap()
                .latest_epoch,
            prev
        );
        let alice_mgr = alice.engine.team_circles_registry().read().unwrap().get(&tid).unwrap().clone();
        assert_eq!(
            alice_mgr.current_epoch(),
            5,
            "live Host engine MUST reject forged Member SetRole epoch"
        );
        assert_eq!(alice_mgr.role_of_user(&carol_uid), Some(TeamRole::Member));
    }

    // ── 2. SetRole (Host promotes Bob -> CoHost) ──────────────────────────────
    commit_and_broadcast_governance(
        &alice,
        tid,
        &[&bob, &carol1, &carol2, &dave1, &dave2],
        |mgr, id| {
            let ep = mgr
                .set_role(id, bob_uid, TeamRole::CoHost, now_unix_ms())
                .unwrap();
            (ep, None)
        },
    )
    .await;

    eventually("all nodes converge Bob == CoHost at epoch 6", || async {
        [&alice, &bob, &carol1, &carol2, &dave1, &dave2]
            .iter()
            .all(|n| {
                n.engine
                    .team_circles_registry()
                    .read()
                    .unwrap()
                    .get(&tid)
                    .is_some_and(|m| {
                        m.current_epoch() == 6 && m.role_of_user(&bob_uid) == Some(TeamRole::CoHost)
                    })
            })
    })
    .await;
    assert_eq!(
        bob.engine
            .list_team_circles()
            .unwrap()
            .into_iter()
            .find(|c| c.team_circle_id == tid)
            .unwrap()
            .local_role,
        TeamRole::CoHost
    );

    // ── 3. CoHost permission boundaries + CoHost UpdatePolicy (join_policy only) ─
    {
        let probe_mgr = bob
            .engine
            .team_circles_registry()
            .read()
            .unwrap()
            .get(&tid)
            .unwrap()
            .clone();
        let bob_id = bob.identity();
        let now = now_unix_ms();

        // CoHost CANNOT SetRole, TransferHost, Dissolve, revoke Host, or alter non-join_policy fields!
        assert!(matches!(
            probe_mgr.clone().set_role(&bob_id, carol_uid, TeamRole::CoHost, now),
            Err(TeamCircleError::InsufficientPermission(_))
        ));
        assert!(matches!(
            probe_mgr.clone().transfer_host(&bob_id, bob_uid, now),
            Err(TeamCircleError::InsufficientPermission(_))
        ));
        assert!(matches!(
            probe_mgr.clone().dissolve(&bob_id, "nope", now),
            Err(TeamCircleError::InsufficientPermission(_))
        ));
        assert!(matches!(
            probe_mgr.clone().revoke_user(&bob_id, alice_uid, "nope", now),
            Err(TeamCircleError::InsufficientPermission(_))
        ));
        assert!(matches!(
            probe_mgr
                .clone()
                .revoke_device(&bob_id, alice.engine.device_id(), "nope", now),
            Err(TeamCircleError::InsufficientPermission(_))
        ));
        let mut illegal_pol = probe_mgr.policy().clone();
        illegal_pol.lan_only = false;
        assert!(matches!(
            probe_mgr.clone().update_policy(&bob_id, illegal_pol, now),
            Err(TeamCircleError::InsufficientPermission(_))
        ));
    }

    // CoHost CAN update `join_policy` via UpdatePolicy!
    commit_and_broadcast_governance(
        &bob,
        tid,
        &[&alice, &carol1, &carol2, &dave1, &dave2],
        |mgr, id| {
            let mut p = mgr.policy().clone();
            p.join_policy = TeamJoinPolicy::CodeOrQrOnly;
            let ep = mgr.update_policy(id, p, now_unix_ms()).unwrap();
            (ep, None)
        },
    )
    .await;
    eventually("CoHost UpdatePolicy (CodeOrQrOnly) propagates to epoch 7", || async {
        alice
            .engine
            .list_team_circles()
            .unwrap()
            .into_iter()
            .find(|c| c.team_circle_id == tid)
            .is_some_and(|c| c.epoch == 7 && c.join_policy == TeamJoinPolicy::CodeOrQrOnly)
    })
    .await;

    // Host CAN update arbitrary policy fields via UpdatePolicy!
    commit_and_broadcast_governance(
        &alice,
        tid,
        &[&bob, &carol1, &carol2, &dave1, &dave2],
        |mgr, id| {
            let mut p = mgr.policy().clone();
            p.name = "Governance Lab Renamed".into();
            p.join_policy = TeamJoinPolicy::CodeAndNearby;
            let ep = mgr.update_policy(id, p, now_unix_ms()).unwrap();
            (ep, None)
        },
    )
    .await;
    eventually("Host UpdatePolicy propagates to epoch 8", || async {
        bob.engine
            .list_team_circles()
            .unwrap()
            .into_iter()
            .find(|c| c.team_circle_id == tid)
            .is_some_and(|c| c.epoch == 8 && c.name == "Governance Lab Renamed")
    })
    .await;

    // ── 4. RevokeDevice (CoHost revokes Carol's 2nd device via live engine API) ─
    let key_before_rev_dev = *alice
        .engine
        .team_circles_registry()
        .read()
        .unwrap()
        .get(&tid)
        .unwrap()
        .team_secret_epoch_key();

    // Ensure Alice has a live team connection with Carol2 & Bob, then Alice revokes Carol2's single device!
    // (Also verify CoHost Bob CAN sign RevokeDevice against Member device.)
    {
        let mut bob_probe = bob
            .engine
            .team_circles_registry()
            .read()
            .unwrap()
            .get(&tid)
            .unwrap()
            .clone();
        bob_probe
            .revoke_device(&bob.identity(), carol2.engine.device_id(), "cohost ok", now_unix_ms())
            .expect("CoHost must be authorized to RevokeDevice on a Member");
    }

    // Ensure Alice's real engine holds live `/unisync/team/1` links to all peers before revoking.
    ensure_live_team_links(&alice, tid, &[&bob, &carol1, &carol2, &dave1, &dave2]).await;

    alice
        .engine
        .revoke_team_member(
            tid,
            carol_uid,
            Some(carol2.engine.device_id()),
            Some("lost phone".into()),
        )
        .await
        .expect("Host RevokeDevice");

    let key_after_rev_dev = *alice
        .engine
        .team_circles_registry()
        .read()
        .unwrap()
        .get(&tid)
        .unwrap()
        .team_secret_epoch_key();
    assert_ne!(
        key_before_rev_dev, key_after_rev_dev,
        "RevokeDevice must rotate team_secret_epoch_key"
    );

    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let c2_gone = carol2.engine.list_team_circles().unwrap().is_empty();
        let active_ok = [&alice, &bob, &carol1, &dave1, &dave2].iter().all(|n| {
            n.engine
                .team_circles_registry()
                .read()
                .unwrap()
                .get(&tid)
                .is_some_and(|m| {
                    m.current_epoch() == 9
                        && m.is_active_device(&carol1.engine.device_id())
                        && !m.is_active_device(&carol2.engine.device_id())
                        && m.team_secret_epoch_key() == &key_after_rev_dev
                })
        });
        if c2_gone && active_ok {
            break;
        }
        if tokio::time::Instant::now() > deadline {
            let status: Vec<_> = [
                ("alice", &alice),
                ("bob", &bob),
                ("carol1", &carol1),
                ("carol2", &carol2),
                ("dave1", &dave1),
                ("dave2", &dave2),
            ]
            .into_iter()
            .map(|(name, n)| {
                let reg = n.engine.team_circles_registry();
                let guard = reg.read().unwrap();
                match guard.get(&tid) {
                    Some(m) => format!(
                        "{name}:epoch={},key_match={},key_cur={},c2_active={}",
                        m.current_epoch(),
                        m.team_secret_epoch_key() == &key_after_rev_dev,
                        m.is_key_current(),
                        m.is_active_device(&carol2.engine.device_id())
                    ),
                    None => format!("{name}:REMOVED"),
                }
            })
            .collect();
            panic!("timed out waiting for epoch 9 revocation propagation: {status:?}");
        }
        sleep(Duration::from_millis(30)).await;
    }

    // ── 5. RevokeUser (Host revokes Carol's entire user via live engine API) ──
    alice
        .engine
        .revoke_team_member(tid, carol_uid, None, Some("contract ended".into()))
        .await
        .expect("Host RevokeUser");

    let key_after_rev_user = *alice
        .engine
        .team_circles_registry()
        .read()
        .unwrap()
        .get(&tid)
        .unwrap()
        .team_secret_epoch_key();
    assert_ne!(
        key_after_rev_dev, key_after_rev_user,
        "RevokeUser must rotate team_secret_epoch_key"
    );

    eventually("carol1 wiped and remaining nodes rotate key at epoch 10", || async {
        let c1_gone = carol1.engine.list_team_circles().unwrap().is_empty();
        let active_ok = [&alice, &bob, &dave1, &dave2].iter().all(|n| {
            n.engine
                .team_circles_registry()
                .read()
                .unwrap()
                .get(&tid)
                .is_some_and(|m| {
                    m.current_epoch() == 10
                        && !m.is_active_user(&carol_uid)
                        && m.is_revoked_user(&carol_uid)
                        && m.team_secret_epoch_key() == &key_after_rev_user
                })
        });
        c1_gone && active_ok
    })
    .await;

    // Ensure Dave2 has a live link to Alice before LeaveDevice so Alice receives it live.
    ensure_live_team_links(&dave2, tid, &[&alice]).await;

    // ── 6. LeaveDevice (Dave's 2nd device voluntarily leaves via engine API) ──
    dave2
        .engine
        .leave_team_circle(tid, false)
        .await
        .expect("Dave2 LeaveDevice");
    assert!(dave2.engine.list_team_circles().unwrap().is_empty());

    eventually("Alice observes Dave2 LeaveDevice while Dave1 remains active", || async {
        alice
            .engine
            .team_circles_registry()
            .read()
            .unwrap()
            .get(&tid)
            .is_some_and(|m| {
                m.current_epoch() == 12
                    && !m.is_active_device(&dave2.engine.device_id())
                    && m.is_active_device(&dave1.engine.device_id())
            })
    })
    .await;
    share_departure(&alice, tid, 12, &[&bob, &dave1]).await;

    // ── 7. LeaveUser (Dave signs LeaveUser with UserIdentityKeys + device key) ─
    let dave_user_keys = dave1.user_keys();
    let (leave_user_ep, _) = commit_and_broadcast_governance(
        &dave1,
        tid,
        // Alice replaces the key, so she is the last to hear from Dave.
        &[&bob, &alice],
        |mgr, dev_id| {
            let ep = mgr
                .leave_user(dev_id, &dave_user_keys, now_unix_ms())
                .expect("Dave LeaveUser with UserIdentityKeys signature");
            (ep, None)
        },
    )
    .await;
    assert_eq!(leave_user_ep.body.epoch, 13);
    share_departure(&alice, tid, 14, &[&bob]).await;
    eventually("Alice and Bob accept Dave LeaveUser", || async {
        [&alice, &bob].iter().all(|n| {
            n.engine
                .team_circles_registry()
                .read()
                .unwrap()
                .get(&tid)
                .is_some_and(|m| m.current_epoch() == 14 && !m.is_active_user(&dave_uid))
        })
    })
    .await;

    // ── 8. RotateKey (CoHost Bob rotates key + broadcasts TeamKeyGrant) ───────
    let ptag_before_rekey = alice
        .engine
        .team_circles_registry()
        .read()
        .unwrap()
        .get(&tid)
        .unwrap()
        .presence_tag_for(alice.engine.device_id());

    let (_, grant) = commit_and_broadcast_governance(&bob, tid, &[&alice], |mgr, id| {
        let (ep, grant) = mgr
            .rotate_key(id, "post-leave forward secrecy", now_unix_ms())
            .expect("CoHost RotateKey");
        (ep, Some(grant))
    })
    .await;
    let rotated_key = grant.expect("RotateKey emits TeamKeyGrant").team_secret_epoch_key;
    assert_ne!(rotated_key, key_after_rev_user);

    eventually("Alice adopts RotateKey epoch 15 + rotated key + new ptag", || async {
        alice
            .engine
            .team_circles_registry()
            .read()
            .unwrap()
            .get(&tid)
            .is_some_and(|m| {
                m.current_epoch() == 15
                    && m.is_key_current()
                    && m.team_secret_epoch_key() == &rotated_key
                    && m.presence_tag_for(alice.engine.device_id()) != ptag_before_rekey
            })
    })
    .await;

    // ── 9. Host cannot LeaveDevice on last device or LeaveUser before Transfer ─
    {
        let alice_mgr = alice
            .engine
            .team_circles_registry()
            .read()
            .unwrap()
            .get(&tid)
            .unwrap()
            .clone();
        let alice_user_keys = alice.user_keys();
        assert!(
            alice_mgr
                .clone()
                .leave_device(&alice.identity(), now_unix_ms())
                .is_err(),
            "Host cannot LeaveDevice on last device"
        );
        assert!(
            alice_mgr
                .clone()
                .leave_user(&alice.identity(), &alice_user_keys, now_unix_ms())
                .is_err(),
            "Host cannot LeaveUser before TransferHost"
        );
    }

    // ── 10. TransferHost (Alice transfers Host -> Bob; Alice becomes CoHost) ──
    commit_and_broadcast_governance(&alice, tid, &[&bob], |mgr, id| {
        let ep = mgr
            .transfer_host(id, bob_uid, now_unix_ms())
            .expect("Alice TransferHost to Bob");
        (ep, None)
    })
    .await;

    eventually("Alice and Bob converge on Bob=Host, Alice=CoHost at epoch 16", || async {
        [&alice, &bob].iter().all(|n| {
            n.engine
                .team_circles_registry()
                .read()
                .unwrap()
                .get(&tid)
                .is_some_and(|m| {
                    m.current_epoch() == 16
                        && m.role_of_user(&bob_uid) == Some(TeamRole::Host)
                        && m.role_of_user(&alice_uid) == Some(TeamRole::CoHost)
                })
        })
    })
    .await;

    // Former Host (now CoHost) Alice can NO LONGER dissolve the circle!
    {
        let alice_mgr = alice
            .engine
            .team_circles_registry()
            .read()
            .unwrap()
            .get(&tid)
            .unwrap()
            .clone();
        assert!(matches!(
            alice_mgr.clone().dissolve(&alice.identity(), "former host", now_unix_ms()),
            Err(TeamCircleError::InsufficientPermission(_))
        ));
    }

    // ── 11. Dissolve (New Host Bob dissolves circle via live engine API) ──────
    // Ensure Bob holds a live link to Alice so leave_team_circle(tid, true) notifies Alice over wire!
    let pre_dissolve_clip = bob
        .engine
        .capture_manual_text("PRE_DISSOLVE_PING".into(), None, None, &probe())
        .await
        .unwrap()
        .unwrap();
    alice
        .engine
        .set_team_auto_accept_policy(tid, TeamAutoAcceptPolicy::AutoAcceptAll)
        .unwrap();
    bob.engine
        .dispatch_team_batch(TeamDispatchPlan {
            team_circle_id: tid,
            ttl_secs: 600,
            routes: vec![TeamDispatchRoute {
                recipient_user_id: alice_uid,
                recipient_device_ids: vec![alice.engine.device_id()],
                item_ids: vec![pre_dissolve_clip.id],
                note: None,
                overridden_secret_item_ids: vec![],
            }],
        })
        .await
        .unwrap();
    eventually("live Bob <-> Alice link active before Dissolve", || async {
        !alice.engine.list_team_inbox(Some(tid)).unwrap().is_empty()
    })
    .await;

    bob.engine
        .leave_team_circle(tid, true)
        .await
        .expect("new Host Bob dissolves Team Circle");

    eventually("Dissolve wipes circle on both Bob and Alice", || async {
        bob.engine.list_team_circles().unwrap().is_empty()
            && alice.engine.list_team_circles().unwrap().is_empty()
            && bob
                .engine
                .storage()
                .list_team_circles(false)
                .unwrap()
                .iter()
                .any(|r| r.team_circle_id == tid && r.status == TeamCircleStatus::Dissolved)
            && alice
                .engine
                .storage()
                .list_team_circles(false)
                .unwrap()
                .iter()
                .any(|r| r.team_circle_id == tid && r.status == TeamCircleStatus::Dissolved)
    })
    .await;

    alice.shutdown();
    bob.shutdown();
    carol1.shutdown();
    carol2.shutdown();
    dave1.shutdown();
    dave2.shutdown();
}

// ── Test 5: Multiple Concurrent Teams (A & B) + Personal Circle Isolation ─────

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_teams_a_and_b_plus_personal_circle_zero_cross_leakage_and_inbox_isolation() {
    let d_hub = tempdir().unwrap();
    let d_personal = tempdir().unwrap();
    let d_team_a = tempdir().unwrap();
    let d_team_b = tempdir().unwrap();

    let hub = LiveNode::start(d_hub.path(), "HubDevice", PlatformKind::MacOs).await;
    let personal_peer = LiveNode::start(d_personal.path(), "PersonalLaptop", PlatformKind::Windows).await;
    let team_a_peer = LiveNode::start(d_team_a.path(), "TeamACoworker", PlatformKind::Linux).await;
    let team_b_peer = LiveNode::start(d_team_b.path(), "TeamBCoworker", PlatformKind::MacOs).await;

    // 1. Pair Hub <-> PersonalPeer on Personal Circle.
    pair_personal(&hub.engine, &personal_peer.engine).await;

    // 2. Hub simultaneously hosts Team A ("Alpha Squad") with TeamAPeer AND Team B ("Beta Crew") with TeamBPeer.
    let team_a = hub
        .engine
        .create_team_circle(CreateTeamCircleParams {
            name: "Alpha Squad".into(),
            ttl_mode: TeamTtlMode::Persistent,
            ..Default::default()
        })
        .unwrap();
    let tid_a = team_a.team_circle_id;
    team_a_peer
        .engine
        .join_team_circle_room_code(
            tid_a,
            hub.engine.local_quic_addr(),
            &team_a.room_code.unwrap(),
        )
        .await
        .unwrap();

    let team_b = hub
        .engine
        .create_team_circle(CreateTeamCircleParams {
            name: "Beta Crew".into(),
            ttl_mode: TeamTtlMode::Persistent,
            ..Default::default()
        })
        .unwrap();
    let tid_b = team_b.team_circle_id;
    team_b_peer
        .engine
        .join_team_circle_room_code(
            tid_b,
            hub.engine.local_quic_addr(),
            &team_b.room_code.unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(hub.engine.active_members().len(), 2);
    assert_eq!(hub.engine.list_team_circles().unwrap().len(), 2);

    // 3. Cryptographic QUIC ALPN cross-domain & cross-team firewall verification!
    //    - Team A peer dialing Hub on Personal /unisync/sync/1 -> rejected with 4001!
    let team_a_personal_probe = QuicTransport::bind_with_teams(
        SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
        team_a_peer.identity(),
        Arc::new(RwLock::new(None)),
        team_a_peer.engine.team_circles_registry(),
    )
    .unwrap();
    if let Ok(conn) = team_a_personal_probe
        .connect_trusted_peer(
            hub.engine.local_quic_addr(),
            hub.identity().ed25519_public_bytes(),
        )
        .await
    {
        let closed = timeout(Duration::from_secs(3), conn.closed()).await.unwrap();
        assert!(
            matches!(
                closed,
                quinn::ConnectionError::ApplicationClosed(ref ac)
                    if ac.error_code.into_inner() == u64::from(QUIC_ERR_UNTRUSTED_PERSONAL_PEER)
            ),
            "Team A peer must be closed with 4001 on Personal ALPN, got: {closed:?}"
        );
    }

    //    - Personal-only peer dialing Hub on Team /unisync/team/1 -> rejected (TLS verifier or 4003)!
    let personal_team_probe = QuicTransport::bind_with_teams(
        SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
        personal_peer.identity(),
        Arc::new(RwLock::new(None)),
        personal_peer.engine.team_circles_registry(),
    )
    .unwrap();
    if let Ok(conn) = personal_team_probe
        .connect_team_peer(
            hub.engine.local_quic_addr(),
            tid_a,
            hub.identity().ed25519_public_bytes(),
        )
        .await
    {
        let closed = timeout(Duration::from_secs(3), conn.closed()).await.unwrap();
        assert!(
            matches!(
                closed,
                quinn::ConnectionError::ApplicationClosed(ref ac)
                    if ac.error_code.into_inner() == u64::from(QUIC_ERR_UNTRUSTED_TEAM_PEER)
            ),
            "Personal peer must be closed with 4003 on Team ALPN, got: {closed:?}"
        );
    }

    //    - Team A peer trying to connect to Team B on Hub -> rejected!
    assert!(
        team_a_personal_probe
            .connect_team_peer(
                hub.engine.local_quic_addr(),
                tid_b,
                hub.identity().ed25519_public_bytes(),
            )
            .await
            .is_err(),
        "Team A peer must be rejected from Team B"
    );

    // 4. Simultaneous traffic across Personal Circle, Team A, and Team B!
    let personal_from_hub = hub
        .engine
        .capture_manual_text("PERSONAL_SECRET_HUB_TO_LAPTOP".into(), None, None, &probe())
        .await
        .unwrap()
        .unwrap();
    let personal_from_peer = personal_peer
        .engine
        .capture_manual_text("PERSONAL_SECRET_LAPTOP_TO_HUB".into(), None, None, &probe())
        .await
        .unwrap()
        .unwrap();

    eventually("Personal Circle syncs bidirectionally between Hub and PersonalLaptop", || async {
        personal_peer
            .engine
            .storage()
            .get_item(personal_from_hub.id)
            .unwrap()
            .is_some()
            && hub
                .engine
                .storage()
                .get_item(personal_from_peer.id)
                .unwrap()
                .is_some()
    })
    .await;

    hub.engine
        .set_team_auto_accept_policy(tid_a, TeamAutoAcceptPolicy::AutoAcceptAll)
        .unwrap();
    hub.engine
        .set_team_auto_accept_policy(tid_b, TeamAutoAcceptPolicy::AutoAcceptAll)
        .unwrap();

    let team_a_text = team_a_peer
        .engine
        .capture_manual_text("TEAM_A_EXCLUSIVE_ALPHA_777".into(), None, None, &probe())
        .await
        .unwrap()
        .unwrap();
    let img_a_bytes = b"\x89PNG\r\n\x1a\nTEAM_A_ISOLATED_IMAGE_PAYLOAD".to_vec();
    let img_a = team_a_peer
        .engine
        .capture_manual_image(
            img_a_bytes.clone(),
            "image/png".into(),
            Some(32),
            Some(32),
            None,
            &probe(),
        )
        .await
        .unwrap()
        .unwrap();
    let img_a_hash = img_a.representations[0].blob_ref.as_ref().unwrap().blob_hash;

    let team_b_text = team_b_peer
        .engine
        .capture_manual_text("TEAM_B_EXCLUSIVE_BETA_888".into(), None, None, &probe())
        .await
        .unwrap()
        .unwrap();

    let hub_uid = hub.engine.user_identity().user_id;
    let hub_did = hub.engine.device_id();

    team_a_peer
        .engine
        .dispatch_team_batch(TeamDispatchPlan {
            team_circle_id: tid_a,
            ttl_secs: 600,
            routes: vec![TeamDispatchRoute {
                recipient_user_id: hub_uid,
                recipient_device_ids: vec![hub_did],
                item_ids: vec![team_a_text.id, img_a.id],
                note: Some("Alpha only".into()),
                overridden_secret_item_ids: vec![],
            }],
        })
        .await
        .unwrap();
    team_b_peer
        .engine
        .dispatch_team_batch(TeamDispatchPlan {
            team_circle_id: tid_b,
            ttl_secs: 600,
            routes: vec![TeamDispatchRoute {
                recipient_user_id: hub_uid,
                recipient_device_ids: vec![hub_did],
                item_ids: vec![team_b_text.id],
                note: Some("Beta only".into()),
                overridden_secret_item_ids: vec![],
            }],
        })
        .await
        .unwrap();

    eventually("Hub receives isolated Team A and Team B inbox bundles", || async {
        hub.engine.list_team_inbox(Some(tid_a)).unwrap().len() == 1
            && hub.engine.list_team_inbox(Some(tid_b)).unwrap().len() == 1
    })
    .await;

    // 5. ZERO CROSS-LEAKAGE assertions across all 3 domains!
    let inbox_a = hub.engine.list_team_inbox(Some(tid_a)).unwrap();
    let inbox_b = hub.engine.list_team_inbox(Some(tid_b)).unwrap();
    assert_eq!(inbox_a[0].items.len(), 2);
    assert_eq!(inbox_b[0].items.len(), 1);
    assert!(inbox_a[0]
        .items
        .iter()
        .all(|i| i.row.team_circle_id == tid_a && !i.row.title_preview.contains("TEAM_B")));
    assert!(inbox_b[0]
        .items
        .iter()
        .all(|i| i.row.team_circle_id == tid_b && !i.row.title_preview.contains("TEAM_A")));

    // Neither Team A nor Team B leaked into Hub's Personal history or Personal BlobStore!
    for canary in ["TEAM_A_EXCLUSIVE_ALPHA_777", "TEAM_B_EXCLUSIVE_BETA_888"] {
        assert!(
            hub.engine
                .search(&SearchFilter {
                    query: Some(canary.into()),
                    ..Default::default()
                })
                .unwrap()
                .is_empty(),
            "{canary} MUST NOT leak into Hub Personal search"
        );
        assert!(
            hub.engine
                .search_extended(&ShelfSearchFilter {
                    query: Some(canary.into()),
                    ..Default::default()
                })
                .unwrap()
                .is_empty(),
            "{canary} MUST NOT leak into Hub Personal search_extended"
        );
        assert!(
            personal_peer
                .engine
                .search(&SearchFilter {
                    query: Some(canary.into()),
                    ..Default::default()
                })
                .unwrap()
                .is_empty(),
            "{canary} MUST NOT leak to PersonalLaptop"
        );
    }
    assert!(
        !hub.engine.blob_store().has_blob(&img_a_hash),
        "quarantined Team A image blob MUST NOT enter Hub Personal BlobStore before promotion"
    );
    assert_eq!(
        hub.engine.get_team_inbox_blob(&img_a_hash).unwrap().as_deref(),
        Some(img_a_bytes.as_slice())
    );

    // Personal clips NEVER leaked to Team A peer or Team B peer!
    eventually(
        "both personal deliveries acknowledged by the intended device",
        || async {
            hub.engine
                .clipboard_delivery_acks(personal_from_hub.id)
                .unwrap()
                == vec![personal_peer.engine.device_id()]
                && personal_peer
                    .engine
                    .clipboard_delivery_acks(personal_from_peer.id)
                    .unwrap()
                    == vec![hub.engine.device_id()]
        },
    )
    .await;
    for peer in [&team_a_peer, &team_b_peer] {
        assert!(peer
            .engine
            .storage()
            .get_item(personal_from_hub.id)
            .unwrap()
            .is_none());
        assert!(peer
            .engine
            .storage()
            .get_item(personal_from_peer.id)
            .unwrap()
            .is_none());
        assert!(peer.engine.list_team_inbox(None).unwrap().is_empty());
    }
    // Team A item never leaked to Team B peer, and Team B item never leaked to Team A peer!
    assert!(team_b_peer
        .engine
        .storage()
        .get_item(team_a_text.id)
        .unwrap()
        .is_none());
    assert!(team_a_peer
        .engine
        .storage()
        .get_item(team_b_text.id)
        .unwrap()
        .is_none());

    // 6. Explicit promotion (`promote_team_item`): ONLY promoted Team A items enter Personal!
    let team_a_text_inbox_id = inbox_a[0]
        .items
        .iter()
        .find(|i| i.row.primary_type == PasteType::Text)
        .unwrap()
        .row
        .team_item_id;
    let team_a_img_inbox_id = inbox_a[0]
        .items
        .iter()
        .find(|i| i.row.primary_type == PasteType::Image)
        .unwrap()
        .row
        .team_item_id;

    let promoted_text_id = hub.engine.promote_team_item(team_a_text_inbox_id, None).unwrap();
    let promoted_text_id_2 = hub.engine.promote_team_item(team_a_text_inbox_id, None).unwrap();
    assert_eq!(
        promoted_text_id, promoted_text_id_2,
        "promote_team_item must be idempotent"
    );
    let promoted_img_id = hub.engine.promote_team_item(team_a_img_inbox_id, None).unwrap();

    // Promoted items now live in Hub Personal history + Personal BlobStore!
    assert_eq!(
        hub.engine
            .storage()
            .get_item(promoted_text_id)
            .unwrap()
            .unwrap()
            .plain_text_preview()
            .as_deref(),
        Some("TEAM_A_EXCLUSIVE_ALPHA_777")
    );
    assert!(hub.engine.storage().get_item(promoted_img_id).unwrap().is_some());
    assert_eq!(
        hub.engine.blob_store().get_bytes(&img_a_hash).unwrap(),
        img_a_bytes
    );

    // Unpromoted Team B item STILL stays strictly quarantined in Team B Inbox!
    assert!(hub
        .engine
        .search(&SearchFilter {
            query: Some("TEAM_B_EXCLUSIVE_BETA_888".into()),
            ..Default::default()
        })
        .unwrap()
        .is_empty());

    // Dissolving Team A does NOT affect Team B or Personal Circle, and promoted items survive!
    hub.engine.leave_team_circle(tid_a, true).await.unwrap();
    assert_eq!(hub.engine.list_team_circles().unwrap().len(), 1);
    assert_eq!(hub.engine.list_team_circles().unwrap()[0].team_circle_id, tid_b);
    assert_eq!(hub.engine.active_members().len(), 2);
    assert!(hub.engine.storage().get_item(promoted_text_id).unwrap().is_some());
    assert_eq!(hub.engine.list_team_inbox(Some(tid_b)).unwrap().len(), 1);

    hub.shutdown();
    personal_peer.shutdown();
    team_a_peer.shutdown();
    team_b_peer.shutdown();
}

// ── Test 6: Split & Route Multi-Recipient Batch (Text+Image+File+Shield) ──────

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn split_and_route_multi_recipient_batch_mixed_types_shield_outcomes_and_blake3_receipts() {
    let d_sender = tempdir().unwrap();
    let d_all = tempdir().unwrap();
    let d_subset = tempdir().unwrap();
    let d_decline = tempdir().unwrap();
    let d_cancel = tempdir().unwrap();

    let sender = LiveNode::start(d_sender.path(), "DispatchLead", PlatformKind::MacOs).await;
    let r_all = LiveNode::start(d_all.path(), "RecipAcceptAll", PlatformKind::Windows).await;
    let r_subset = LiveNode::start(d_subset.path(), "RecipAcceptSubset", PlatformKind::Linux).await;
    let r_decline = LiveNode::start(d_decline.path(), "RecipDecline", PlatformKind::MacOs).await;
    let r_cancel = LiveNode::start(d_cancel.path(), "RecipCancel", PlatformKind::Windows).await;

    let circle = sender
        .engine
        .create_team_circle(CreateTeamCircleParams {
            name: "Launch War Room".into(),
            ttl_mode: TeamTtlMode::Persistent,
            ..Default::default()
        })
        .unwrap();
    let tid = circle.team_circle_id;
    let code = circle.room_code.clone().unwrap();
    let sender_addr = sender.engine.local_quic_addr();

    for recipient in [&r_all, &r_subset, &r_decline, &r_cancel] {
        recipient
            .engine
            .join_team_circle_room_code(tid, sender_addr, &code)
            .await
            .unwrap();
    }

    // 1. Stage mixed-type clips on Sender: Text + Image + File + 2 Sensitive Shield items.
    let text_item = sender
        .engine
        .capture_manual_text(
            "Launch checklist v2: greenlight all regions".into(),
            None,
            None,
            &probe(),
        )
        .await
        .unwrap()
        .unwrap();

    let img_bytes = b"\x89PNG\r\n\x1a\nLAUNCH_HERO_BANNER_BYTES_2026_VERIFIED".to_vec();
    let img_item = sender
        .engine
        .capture_manual_image(
            img_bytes.clone(),
            "image/png".into(),
            Some(128),
            Some(64),
            None,
            &probe(),
        )
        .await
        .unwrap()
        .unwrap();
    let img_hash = img_item.representations[0].blob_ref.as_ref().unwrap().blob_hash;

    let file_path = d_sender.path().join("release_notes.txt");
    let file_bytes = b"UniSync Aether v5.1 release manifest\nLine 2: BLAKE3 verified payload\n"
        .repeat(64);
    let file_hash = *blake3::hash(&file_bytes).as_bytes();
    std::fs::write(&file_path, &file_bytes).unwrap();
    let file_item = sender
        .engine
        .stage_team_file(file_path)
        .await
        .unwrap()
        .unwrap();

    let secret_item = sender
        .engine
        .capture_manual_text(
            concat!("STRIPE_SECRET_KEY=sk_", "live_", "51NabcdefGHIJKLMNOPQRSTUV123456").into(),
            None,
            None,
            &probe(),
        )
        .await
        .unwrap()
        .unwrap();

    let jwt_excluded_item = sender
        .engine
        .capture_manual_text(
            "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIiwibmFtZSI6IlRlYW0ifQ.SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c".into(),
            None,
            None,
            &probe(),
        )
        .await
        .unwrap()
        .unwrap();

    // 2. Run 6-layer `team_shield` screening before dispatch!
    let shield_report = sender
        .engine
        .screen_batch_shield(
            &[
                text_item.id,
                img_item.id,
                file_item.id,
                secret_item.id,
                jwt_excluded_item.id,
            ],
            Some(SpaceId::Work),
        )
        .unwrap();
    assert_eq!(shield_report.verdicts.len(), 5);
    assert_eq!(shield_report.excluded_count, 2);
    assert_eq!(shield_report.pending_ocr_count, 1);

    let verdicts = sender
        .engine
        .screen_items_shield(
            &[
                text_item.id,
                img_item.id,
                file_item.id,
                secret_item.id,
                jwt_excluded_item.id,
            ],
            Some(SpaceId::Work),
        )
        .unwrap();
    assert!(!verdicts[&text_item.id].excluded_by_default);
    assert!(!verdicts[&file_item.id].excluded_by_default);
    assert!(verdicts[&img_item.id].pending_ocr_advisory);
    assert!(verdicts[&secret_item.id].excluded_by_default);
    assert!(verdicts[&secret_item.id]
        .matches
        .iter()
        .any(|m| m.rule == ShieldRule::SecretCredential));
    assert_eq!(
        verdicts[&secret_item.id].recommended_ttl_ms,
        Some(DEFAULT_OVERRIDDEN_SECRET_TTL_MS)
    );
    assert!(verdicts[&jwt_excluded_item.id].excluded_by_default);
    assert!(verdicts[&jwt_excluded_item.id]
        .matches
        .iter()
        .any(|m| m.rule == ShieldRule::JwtOrBearer));

    // Subscribe to events on all 4 recipients before issuing the split-route batch.
    let ev_all = r_all.engine.subscribe();
    let ev_subset = r_subset.engine.subscribe();
    let ev_decline = r_decline.engine.subscribe();
    let ev_cancel = r_cancel.engine.subscribe();

    // 3. Dispatch ONE Split & Route batch across all 4 recipients (honoring shield by dropping
    //    `jwt_excluded_item` and explicitly overriding `secret_item` ONLY for `r_all`).
    let batch_receipt = sender
        .engine
        .dispatch_team_batch(TeamDispatchPlan {
            team_circle_id: tid,
            ttl_secs: 600,
            routes: vec![
                TeamDispatchRoute {
                    recipient_user_id: r_all.engine.user_identity().user_id,
                    recipient_device_ids: vec![r_all.engine.device_id()],
                    item_ids: vec![text_item.id, img_item.id, file_item.id, secret_item.id],
                    note: Some("Full pack + overridden Stripe key".into()),
                    overridden_secret_item_ids: vec![secret_item.id],
                },
                TeamDispatchRoute {
                    recipient_user_id: r_subset.engine.user_identity().user_id,
                    recipient_device_ids: vec![r_subset.engine.device_id()],
                    item_ids: vec![text_item.id, img_item.id, file_item.id],
                    note: Some("Pick text + file".into()),
                    overridden_secret_item_ids: vec![],
                },
                TeamDispatchRoute {
                    recipient_user_id: r_decline.engine.user_identity().user_id,
                    recipient_device_ids: vec![r_decline.engine.device_id()],
                    item_ids: vec![text_item.id, file_item.id],
                    note: Some("Optional docs".into()),
                    overridden_secret_item_ids: vec![],
                },
                TeamDispatchRoute {
                    recipient_user_id: r_cancel.engine.user_identity().user_id,
                    recipient_device_ids: vec![r_cancel.engine.device_id()],
                    item_ids: vec![text_item.id, img_item.id],
                    note: Some("Will be cancelled".into()),
                    overridden_secret_item_ids: vec![],
                },
            ],
        })
        .await
        .expect("dispatch split-route batch");

    assert_eq!(batch_receipt.device_receipts.len(), 4);
    let unique_dids: HashSet<DispatchId> = batch_receipt
        .device_receipts
        .iter()
        .map(|r| r.dispatch_id)
        .collect();
    assert_eq!(unique_dids.len(), 4);

    let find_did = |dev: DeviceId| -> DispatchId {
        batch_receipt
            .device_receipts
            .iter()
            .find(|r| r.recipient_device_id == dev)
            .unwrap()
            .dispatch_id
    };
    let did_all = find_did(r_all.engine.device_id());
    let did_subset = find_did(r_subset.engine.device_id());
    let did_decline = find_did(r_decline.engine.device_id());
    let did_cancel = find_did(r_cancel.engine.device_id());

    // Wait for all 4 recipients to receive their isolated offers.
    let wait_offer = |mut rx: tokio::sync::broadcast::Receiver<EngineEvent>, target: DispatchId| async move {
        timeout(Duration::from_secs(6), async {
            loop {
                if let Ok(EngineEvent::TeamOfferArrived(snap)) = rx.recv().await {
                    if snap.dispatch_id == target {
                        return snap;
                    }
                }
            }
        })
        .await
        .expect("recipient must receive TeamOfferArrived")
    };
    let (offer_all, offer_subset, offer_decline, offer_cancel) = tokio::join!(
        wait_offer(ev_all, did_all),
        wait_offer(ev_subset, did_subset),
        wait_offer(ev_decline, did_decline),
        wait_offer(ev_cancel, did_cancel),
    );

    assert_eq!(offer_all.items.len(), 4);
    assert!(offer_all.has_sensitive_items);
    assert!(!offer_all.items[0].marked_sensitive);
    assert!(!offer_all.items[1].marked_sensitive);
    assert!(!offer_all.items[2].marked_sensitive);
    assert!(offer_all.items[3].marked_sensitive);

    assert_eq!(offer_subset.items.len(), 3);
    assert!(!offer_subset.has_sensitive_items);
    assert_eq!(offer_decline.items.len(), 2);
    assert_eq!(offer_cancel.items.len(), 2);

    // Pre-consent capability-grant check: NO recipient may pull blobs before consenting!
    assert!(!sender
        .engine
        .check_team_blob_pull_authorized(did_all, r_all.engine.device_id(), &img_hash)
        .unwrap());
    assert!(!sender
        .engine
        .check_team_blob_pull_authorized(did_subset, r_subset.engine.device_id(), &file_hash)
        .unwrap());

    // 4A. CANCEL (`r_cancel`): Sender cancels before recipient consents!
    sender
        .engine
        .cancel_team_dispatch(did_cancel)
        .await
        .expect("cancel active dispatch");
    eventually("cancel propagates cleanly to sender receipt and recipient", || async {
        sender
            .engine
            .storage()
            .get_team_dispatch(did_cancel)
            .unwrap()
            .is_some_and(|r| r.status == TeamDispatchStatus::Cancelled)
            && r_cancel.engine.list_pending_team_offers().is_empty()
            && r_cancel
                .engine
                .storage()
                .get_team_dispatch(did_cancel)
                .unwrap()
                .is_some_and(|r| r.status == TeamDispatchStatus::Cancelled)
    })
    .await;
    assert!(r_cancel.engine.list_team_inbox(Some(tid)).unwrap().is_empty());

    // 4B. DECLINE (`r_decline`): Recipient declines offer cleanly!
    r_decline
        .engine
        .respond_team_offer(did_decline, TeamOfferAction::Decline, None, false)
        .await
        .expect("decline offer");
    eventually("decline recorded on sender and recipient", || async {
        sender
            .engine
            .storage()
            .get_team_dispatch(did_decline)
            .unwrap()
            .is_some_and(|r| r.status == TeamDispatchStatus::Declined)
    })
    .await;
    assert!(r_decline.engine.list_team_inbox(Some(tid)).unwrap().is_empty());
    assert!(r_decline.engine.get_team_inbox_blob(&file_hash).unwrap().is_none());

    // 4C. ACCEPT SUBSET (`r_subset`): accepts ONLY text (index 0) + file (index 2), skips image (index 1)!
    let subset_ids = vec![
        offer_subset.items[0].team_item_id,
        offer_subset.items[2].team_item_id,
    ];
    r_subset
        .engine
        .respond_team_offer(did_subset, TeamOfferAction::AcceptSubset, Some(subset_ids), false)
        .await
        .expect("accept subset");

    // 4D. ACCEPT ALL (`r_all`): accepts all 4 items (text + image + file + overridden secret)!
    r_all
        .engine
        .respond_team_offer(did_all, TeamOfferAction::AcceptAll, None, false)
        .await
        .expect("accept all");

    eventually("AcceptSubset and AcceptAll complete with BLAKE3 receipts", || async {
        let all_ok = sender
            .engine
            .storage()
            .get_team_dispatch(did_all)
            .unwrap()
            .is_some_and(|r| {
                r.status == TeamDispatchStatus::AcceptedVerified && r.aggregate_blake3.is_some()
            });
        let sub_ok = sender
            .engine
            .storage()
            .get_team_dispatch(did_subset)
            .unwrap()
            .is_some_and(|r| {
                r.status == TeamDispatchStatus::AcceptedVerified && r.aggregate_blake3.is_some()
            });
        all_ok && sub_ok
    })
    .await;

    // 5. Verify exact contents & isolation on `r_subset`!
    let subset_bundles = r_subset.engine.list_team_inbox(Some(tid)).unwrap();
    assert_eq!(subset_bundles.len(), 1);
    assert_eq!(subset_bundles[0].items.len(), 2);
    assert!(subset_bundles[0]
        .items
        .iter()
        .any(|i| i.row.primary_type == PasteType::Text));
    let sub_file = subset_bundles[0]
        .items
        .iter()
        .find(|i| i.row.primary_type == PasteType::File)
        .expect("accepted file in subset inbox");
    let copies = tempfile::tempdir().unwrap();
    let saved = r_subset.engine.save_team_item_files(sub_file.row.team_item_id, copies.path()).unwrap();
    assert_eq!(saved, [copies.path().join("release_notes.txt")]);
    assert_eq!(
        std::fs::read(&saved[0]).unwrap(),
        file_bytes
    );
    assert_eq!(
        r_subset.engine.get_team_inbox_blob(&file_hash).unwrap().as_deref(),
        Some(file_bytes.as_slice())
    );
    assert!(
        r_subset.engine.get_team_inbox_blob(&img_hash).unwrap().is_none(),
        "skipped image blob MUST NEVER be transferred to AcceptSubset recipient"
    );

    // 6. Verify exact contents on `r_all` (text + image + file + marked_sensitive secret)!
    let all_bundles = r_all.engine.list_team_inbox(Some(tid)).unwrap();
    assert_eq!(all_bundles.len(), 1);
    assert!(all_bundles[0].has_sensitive_items);
    assert_eq!(all_bundles[0].items.len(), 4);
    assert_eq!(
        all_bundles[0]
            .items
            .iter()
            .filter(|i| i.row.marked_sensitive)
            .count(),
        1
    );
    assert_eq!(
        r_all.engine.get_team_inbox_blob(&img_hash).unwrap().as_deref(),
        Some(img_bytes.as_slice())
    );
    assert_eq!(
        r_all.engine.get_team_inbox_blob(&file_hash).unwrap().as_deref(),
        Some(file_bytes.as_slice())
    );
    let all_file = all_bundles[0]
        .items
        .iter()
        .find(|i| i.row.primary_type == PasteType::File)
        .unwrap();
    let copies = tempfile::tempdir().unwrap();
    let saved = r_all.engine.save_team_item_files(all_file.row.team_item_id, copies.path()).unwrap();
    assert_eq!(saved, [copies.path().join("release_notes.txt")]);
    assert_eq!(
        std::fs::read(&saved[0]).unwrap(),
        file_bytes
    );

    // 7. Independent cryptographic BLAKE3-256 receipt verification (AcceptAll & AcceptSubset)!
    let expected_all_blake3 = compute_expected_aggregate_blake3(&[
        (0, text_item.content_hash),
        (1, img_item.content_hash),
        (2, file_item.content_hash),
        (3, secret_item.content_hash),
    ]);
    let expected_subset_blake3 = compute_expected_aggregate_blake3(&[
        (0, text_item.content_hash),
        (2, file_item.content_hash),
    ]);

    let sender_all_row = sender.engine.storage().get_team_dispatch(did_all).unwrap().unwrap();
    let recv_all_row = r_all.engine.storage().get_team_dispatch(did_all).unwrap().unwrap();
    assert_eq!(sender_all_row.aggregate_blake3, Some(expected_all_blake3));
    assert_eq!(recv_all_row.aggregate_blake3, Some(expected_all_blake3));
    assert_eq!(sender_all_row.accepted_items, 4);

    let sender_sub_row = sender.engine.storage().get_team_dispatch(did_subset).unwrap().unwrap();
    let recv_sub_row = r_subset.engine.storage().get_team_dispatch(did_subset).unwrap().unwrap();
    assert_eq!(sender_sub_row.aggregate_blake3, Some(expected_subset_blake3));
    assert_eq!(recv_sub_row.aggregate_blake3, Some(expected_subset_blake3));
    assert_eq!(sender_sub_row.accepted_items, 2);

    // Verify per-item receipts in sender ledger for AcceptSubset:
    // indices 0 & 2 Verified with exact content_hash; index 1 Skipped with None!
    let sub_items = sender.engine.storage().list_dispatch_items(did_subset).unwrap();
    assert_eq!(sub_items[0].decision, TeamDispatchItemDecision::Verified);
    assert_eq!(sub_items[0].verified_blake3, Some(text_item.content_hash));
    assert_eq!(sub_items[1].decision, TeamDispatchItemDecision::Skipped);
    assert_eq!(sub_items[1].verified_blake3, None);
    assert_eq!(sub_items[2].decision, TeamDispatchItemDecision::Verified);
    assert_eq!(sub_items[2].verified_blake3, Some(file_item.content_hash));

    // Verify live batch receipt matrix reflects all 4 final states & hex BLAKE3 receipts!
    let recent = sender.engine.list_recent_team_receipts(Some(tid));
    let matrix = recent
        .iter()
        .find(|b| b.batch_id == batch_receipt.batch_id)
        .expect("batch receipt matrix present");
    let receipt_for = |id: DispatchId| {
        matrix
            .device_receipts
            .iter()
            .find(|r| r.dispatch_id == id)
            .unwrap()
    };
    assert_eq!(receipt_for(did_all).status, TeamDispatchStatus::AcceptedVerified);
    assert_eq!(
        receipt_for(did_all).blake3_receipt.as_deref(),
        Some(hex::encode(expected_all_blake3).as_str())
    );
    assert_eq!(
        receipt_for(did_subset).status,
        TeamDispatchStatus::AcceptedVerified
    );
    assert_eq!(
        receipt_for(did_subset).blake3_receipt.as_deref(),
        Some(hex::encode(expected_subset_blake3).as_str())
    );
    assert_eq!(receipt_for(did_decline).status, TeamDispatchStatus::Declined);
    assert_eq!(receipt_for(did_cancel).status, TeamDispatchStatus::Cancelled);

    // Post-completion capability revocation check: blob pulls are revoked after verification.
    assert!(!sender
        .engine
        .check_team_blob_pull_authorized(did_all, r_all.engine.device_id(), &img_hash)
        .unwrap());
    assert!(!sender
        .engine
        .check_team_blob_pull_authorized(did_subset, r_subset.engine.device_id(), &file_hash)
        .unwrap());

    sender.shutdown();
    r_all.shutdown();
    r_subset.shutdown();
    r_decline.shutdown();
    r_cancel.shutdown();
}

// ── Test 7: PRO-124 Full Live Multi-Node Regression Suite ─────────────────────

async fn restart_live_node(
    mut cfg: EngineConfig,
    vault: SharedMemoryVault,
    bind_addr: SocketAddr,
) -> LiveNode {
    cfg.bind_addr = bind_addr;
    cfg.secret_vault = Some(Arc::new(vault.clone()));
    // Wait for Quinn's RFC 9000 draining period to release the previous UDP socket if rebinding
    // the exact same port.
    if bind_addr.port() != 0 {
        for _ in 0..300 {
            if std::net::UdpSocket::bind(bind_addr).is_ok() {
                break;
            }
            sleep(Duration::from_millis(25)).await;
        }
    }
    let engine = UniSyncEngine::start(cfg.clone())
        .await
        .expect("UniSyncEngine::start on restart");
    LiveNode {
        engine,
        vault,
        config: cfg,
        governance: OnceLock::new(),
    }
}

fn build_offer_wire_from_host_db(host: &LiveNode, dispatch_id: DispatchId) -> TeamWireMessage {
    let row = host
        .engine
        .storage()
        .get_team_dispatch(dispatch_id)
        .unwrap()
        .expect("host persisted dispatch row");
    let items = host
        .engine
        .storage()
        .list_dispatch_items(dispatch_id)
        .unwrap()
        .into_iter()
        .map(|i| i.summary)
        .collect();
    TeamWireMessage::TeamDispatchOffer {
        team_circle_id: row.team_circle_id,
        dispatch_id,
        sender_user_id: row.sender_user_id,
        sender_user_name: row.sender_user_name,
        sender_device_id: row.sender_device_id,
        sender_device_name: row.sender_device_name,
        items,
        total_bytes: row.total_bytes,
        note: row.note,
        expires_at_ms: row.expires_at_ms,
        created_at_ms: row.created_at_ms,
    }
}

async fn connect_team_wire_peer(
    sender: &LiveNode,
    recipient: &LiveNode,
    tid: TeamCircleId,
) -> (QuicTransport, quinn::Connection) {
    let transport = QuicTransport::bind_with_teams(
        SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
        sender.identity(),
        Arc::new(RwLock::new(None)),
        sender.engine.team_circles_registry(),
    )
    .expect("bind raw offer sender transport");

    let (hello_epoch, hello_hash) = {
        let reg = sender.engine.team_circles_registry();
        let guard = reg.read().unwrap();
        let mgr = guard.get(&tid).expect("sender holds circle");
        (mgr.current_epoch(), mgr.head_hash().unwrap())
    };
    let conn = transport
        .connect_team_peer(
            recipient.engine.local_quic_addr(),
            tid,
            recipient.identity().ed25519_public_bytes(),
        )
        .await
        .expect("connect_team_peer for raw offer");

    let (mut hs_s, mut hs_r) = conn.open_bi().await.unwrap();
    write_team_wire_message(
        &mut hs_s,
        &TeamWireMessage::TeamHello {
            protocol_version: PROTOCOL_VERSION,
            team_circle_id: tid,
            team_epoch: hello_epoch,
            head_hash: hello_hash,
            sender_user_id: sender.engine.user_identity().user_id,
            sender_device: sender.engine.local_profile(),
            boot_id: Uuid::now_v7(),
        },
    )
    .await
    .unwrap();
    hs_s.finish().unwrap();
    let hello = timeout(Duration::from_secs(5), read_team_wire_message(&mut hs_r))
        .await
        .unwrap()
        .unwrap();
    assert!(
        matches!(hello, Some(TeamWireMessage::TeamHello { team_circle_id, .. }) if team_circle_id == tid)
    );
    (transport, conn)
}

// The hello reply precedes registration. A heartbeat FIN proves the reader is active.
async fn confirm_team_reader(conn: &quinn::Connection, tid: TeamCircleId) {
    let (mut ping, mut pong) = conn.open_bi().await.unwrap();
    write_team_wire_message(
        &mut ping,
        &TeamWireMessage::TeamHeartbeat {
            team_circle_id: tid,
            timestamp_ms: now_unix_ms(),
        },
    )
    .await
    .unwrap();
    ping.finish().unwrap();
    assert!(pong.read_to_end(64).await.unwrap().is_empty());
}

/// Hold the receiver's flow-control window after the first chunk. A successful cancellation
/// must reach the peer on a separate stream before the receiver drains any more blob data.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn team_cancel_reaches_peer_during_a_backpressured_blob() {
    exercise_backpressured_blob(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn remote_leave_cancels_blob_on_superseded_connection() {
    exercise_backpressured_blob(true).await;
}

async fn exercise_backpressured_blob(leave: bool) {
    let host_dir = tempdir().unwrap();
    let guest_dir = tempdir().unwrap();
    let host = LiveNode::start(host_dir.path(), "Sender", PlatformKind::MacOs).await;
    let guest = LiveNode::start(guest_dir.path(), "Receiver", PlatformKind::Ios).await;
    let circle = host
        .engine
        .create_team_circle(CreateTeamCircleParams {
            name: "Cancellation".into(),
            ttl_mode: TeamTtlMode::Persistent,
            join_policy: TeamJoinPolicy::CodeAndNearby,
            ..Default::default()
        })
        .unwrap();
    let tid = circle.team_circle_id;
    guest
        .engine
        .join_team_circle_room_code(
            tid,
            host.engine.local_quic_addr(),
            &circle.room_code.unwrap(),
        )
        .await
        .unwrap();
    let path = host_dir.path().join("backpressure.bin");
    const SIZE: usize = 16 * 1024 * 1024;
    std::fs::write(&path, vec![0x5a; SIZE]).unwrap();
    let item = host.engine.stage_team_file(path).await.unwrap().unwrap();
    guest.shutdown();
    let (_transport, conn) = connect_team_wire_peer(&guest, &host, tid).await;
    timeout(Duration::from_secs(20), async {
        confirm_team_reader(&conn, tid).await;
        let batch = host.engine.dispatch_team_batch(TeamDispatchPlan {
            team_circle_id: tid,
            ttl_secs: 600,
            routes: vec![TeamDispatchRoute {
                recipient_user_id: guest.engine.user_identity().user_id,
                recipient_device_ids: vec![guest.engine.device_id()],
                item_ids: vec![item.id],
                note: None,
                overridden_secret_item_ids: vec![],
            }],
        }).await.unwrap();
        let id = batch.device_receipts[0].dispatch_id;
        let (mut ack, mut offer) = conn.accept_bi().await.unwrap();
        assert!(matches!(read_team_wire_message(&mut offer).await.unwrap(),
            Some(TeamWireMessage::TeamDispatchOffer { dispatch_id, .. }) if dispatch_id == id));
        write_team_wire_message(&mut ack, &TeamWireMessage::TeamDispatchOfferAck {
            dispatch_id: id,
            received_at_ms: now_unix_ms(),
        }).await.unwrap();
        ack.finish().unwrap();
        let (mut response, mut accepted) = conn.open_bi().await.unwrap();
        write_team_wire_message(&mut response, &TeamWireMessage::TeamDispatchResponse {
            dispatch_id: id,
            decision: unisync_protocol::TeamConsentDecision::AcceptAll,
            resume_offsets: Vec::new(),
        }).await.unwrap();
        response.finish().unwrap();
        assert!(accepted.read_to_end(64).await.unwrap().is_empty());
        let (mut inline_ack, mut inline) = conn.accept_bi().await.unwrap();
        assert!(matches!(read_team_wire_message(&mut inline).await.unwrap(),
            Some(TeamWireMessage::TeamDispatchInlineBatch { dispatch_id, .. }) if dispatch_id == id));
        inline_ack.finish().unwrap();
        let (_blob_ack, mut blob) = conn.accept_bi().await.unwrap();
        assert!(matches!(read_team_wire_message(&mut blob).await.unwrap(),
            Some(TeamWireMessage::TeamDispatchStreamOpen { dispatch_id, expected_remaining_bytes, .. })
                if dispatch_id == id && expected_remaining_bytes == SIZE as u64));
        let mut len = [0; 4];
        blob.read_exact(&mut len).await.unwrap();
        let n = u32::from_be_bytes(len) as usize;
        assert!((1..SIZE).contains(&n));
        let mut first = vec![0; n];
        blob.read_exact(&mut first).await.unwrap();
        assert!(first.iter().all(|b| *b == 0x5a));
        let status = || host.engine.storage().get_team_dispatch(id).unwrap().unwrap().status;
        assert_eq!(status(), TeamDispatchStatus::Streaming);
        if leave {
            // Deliver a signed departure on a second connection while the original
            // blob is blocked. Both connections must lose access to the transfer.
            let hash = host.engine.storage().list_dispatch_items(id).unwrap()[0].blob_hash.unwrap();
            let authorized = || host.engine.storage().authorize_team_blob_pull(
                id, guest.engine.device_id(), &hash, now_unix_ms(),
            ).unwrap();
            assert!(authorized());
            let keys = guest.user_keys();
            commit_and_broadcast_governance(&guest, tid, &[&host], |mgr, identity| {
                (mgr.leave_user(identity, &keys, now_unix_ms()).unwrap(), None)
            }).await;
            assert_eq!(status(), TeamDispatchStatus::Cancelled);
            assert!(!authorized());
            match blob.read_to_end(SIZE).await {
                Ok(rest) => assert!(rest.len() + n < SIZE, "blob completed after departure"),
                Err(quinn::ReadToEndError::Read(quinn::ReadError::ConnectionLost(
                    quinn::ConnectionError::ApplicationClosed(close),
                ))) => assert_eq!(close.error_code.into_inner(), u64::from(QUIC_ERR_UNTRUSTED_TEAM_PEER)),
                Err(e) => panic!("unexpected blob error after departure: {e}"),
            }
            return;
        }
        timeout(Duration::from_secs(5), async {
            tokio::join!(async { host.engine.cancel_team_dispatch(id).await.unwrap() }, async {
                let (mut ack, mut cancel) = conn.accept_bi().await.unwrap();
                assert!(matches!(read_team_wire_message(&mut cancel).await.unwrap(),
                    Some(TeamWireMessage::TeamDispatchCancel { dispatch_id, .. }) if dispatch_id == id));
                ack.finish().unwrap();
            });
        }).await.expect("cancellation blocked behind the blob");
        // Register a replacement before draining the old stream. A redial must
        // not reset an unrelated reader still holding the old connection.
        let (_new_transport, replacement) = connect_team_wire_peer(&guest, &host, tid).await;
        confirm_team_reader(&replacement, tid).await;
        let remaining = blob.read_to_end(SIZE).await.unwrap();
        assert!(remaining.len() + n < SIZE, "sender continued through EOF");
        assert_eq!(status(), TeamDispatchStatus::Cancelled);
        assert!(conn.close_reason().is_none());
    }).await.expect("backpressured dispatch stalled");
    conn.close(0u32.into(), b"cancel verified");
    host.shutdown();
}

/// Drop the stream without reading its ACK when simulating a lost reply.
async fn send_raw_team_offer_over_quic(
    sender: &LiveNode,
    recipient: &LiveNode,
    tid: TeamCircleId,
    offer: &TeamWireMessage,
    read_reply: bool,
) -> Option<TeamWireMessage> {
    let (transport, conn) = connect_team_wire_peer(sender, recipient, tid).await;

    let (mut send, mut recv) = conn.open_bi().await.unwrap();
    write_team_wire_message(&mut send, offer).await.unwrap();
    send.finish().unwrap();

    let reply = if read_reply {
        timeout(Duration::from_secs(5), read_team_wire_message(&mut recv))
            .await
            .unwrap()
            .unwrap()
    } else {
        // Wait briefly for the receiver to persist to SQLite before dropping without reading ACK.
        if let TeamWireMessage::TeamDispatchOffer { dispatch_id, .. } = offer {
            eventually("receiver persists incoming dispatch before lost-ACK drop", || async {
                recipient
                    .engine
                    .storage()
                    .get_team_dispatch(*dispatch_id)
                    .unwrap()
                    .is_some()
            })
            .await;
        }
        None
    };
    conn.close(0u32.into(), b"raw offer done");
    transport.endpoint().close(0u32.into(), b"raw offer done");
    reply
}

fn update_node_dispatch_status_raw(node: &LiveNode, dispatch_id: DispatchId, status: &str) {
    let id = node.identity();
    let conn = rusqlite::Connection::open(node.config.data_dir.join("unisync.db"))
        .expect("open node SQLCipher db");
    #[cfg(feature = "sqlcipher")]
    {
        let pragma_val = format!("x'{}'", hex::encode(id.db_master_key()));
        conn.pragma_update(None, "key", pragma_val.as_str())
            .expect("unlock node SQLCipher db");
    }
    let changed = conn
        .execute(
            "UPDATE team_dispatches SET status = ?2 WHERE dispatch_id = ?1",
            rusqlite::params![dispatch_id.0.to_string(), status],
        )
        .expect("update team_dispatches.status");
    assert_eq!(changed, 1);
}

async fn offer_for_consent_deadline(host: &LiveNode, guest: &LiveNode, tid: TeamCircleId, text: &str) -> DispatchId {
    let item = host.engine.capture_manual_text(text.into(), None, None, &probe())
        .await.unwrap().unwrap();
    let batch = host.engine.dispatch_team_batch(TeamDispatchPlan {
        team_circle_id: tid,
        ttl_secs: 4 * 60 * 60,
        routes: vec![TeamDispatchRoute {
            recipient_user_id: guest.engine.user_identity().user_id,
            recipient_device_ids: vec![guest.engine.device_id()],
            item_ids: vec![item.id],
            note: None,
            overridden_secret_item_ids: vec![],
        }],
    }).await.unwrap();
    let id = batch.device_receipts[0].dispatch_id;
    eventually("both peers await consent", || async {
        host.engine.storage().get_team_dispatch(id).unwrap().is_some_and(|row| {
            row.status == TeamDispatchStatus::AwaitingConsent
                && row.expires_at_ms == Some(row.created_at_ms + 4 * 60 * 60 * 1_000)
        }) && guest.engine.list_pending_team_offers().iter().any(|offer| offer.dispatch_id == id)
    }).await;
    id
}

async fn join_consent_team(host: &LiveNode, guest: &LiveNode) -> TeamCircleId {
    let team = host.engine.create_team_circle(CreateTeamCircleParams {
        ttl_mode: TeamTtlMode::Persistent,
        ..Default::default()
    }).unwrap();
    guest.engine.join_team_circle_room_code(
        team.team_circle_id, host.engine.local_quic_addr(), &team.room_code.unwrap(),
    ).await.unwrap();
    team.team_circle_id
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "exercises the former ten-minute cutoff in real time"]
async fn pro124_four_hour_offer_accepts_after_ten_minutes() {
    let host_dir = tempdir().unwrap();
    let guest_dir = tempdir().unwrap();
    let host = LiveNode::start(host_dir.path(), "Sender", PlatformKind::MacOs).await;
    let guest = LiveNode::start(guest_dir.path(), "Receiver", PlatformKind::Ios).await;
    let tid = join_consent_team(&host, &guest).await;
    let id = offer_for_consent_deadline(&host, &guest, tid, "valid late acceptance").await;
    // The old sender timed out ten minutes after the offer ACK. Wait from
    // observed ACK, then verify both ends and the original delivery receipt.
    let after_cutoff = tokio::time::Instant::now() + Duration::from_secs(605);
    tokio::time::sleep_until(after_cutoff).await;
    let row = host.engine.storage().get_team_dispatch(id).unwrap().unwrap();
    assert_eq!(row.status, TeamDispatchStatus::AwaitingConsent);
    assert!(row.expires_at_ms.unwrap() > now_unix_ms());
    guest.engine.respond_team_offer(id, TeamOfferAction::AcceptAll, None, false).await.unwrap();
    eventually("late selection verified on both peers", || async {
        [&host, &guest].iter().all(|node| {
            node.engine.storage().get_team_dispatch(id).unwrap().is_some_and(|row| {
                row.status == TeamDispatchStatus::AcceptedVerified && row.aggregate_blake3.is_some()
            })
        })
    }).await;
    assert_eq!(guest.engine.list_team_inbox(Some(tid)).unwrap().len(), 1);
    host.shutdown();
    guest.shutdown();
}

// The receiver stays running without user interaction. This covers the core
// route change, not the OS keeping a background app or its UDP socket alive.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pro124_restarted_sender_announces_new_port_before_second_offer_without_mdns() {
    let host_dir = tempdir().unwrap();
    let guest_dir = tempdir().unwrap();
    let host = LiveNode::start(host_dir.path(), "Sender", PlatformKind::MacOs).await;
    let guest = LiveNode::start(guest_dir.path(), "Receiver", PlatformKind::Android).await;
    let tid = join_consent_team(&host, &guest).await;
    let first = offer_for_consent_deadline(&host, &guest, tid, "first delivery").await;
    guest.engine.respond_team_offer(first, TeamOfferAction::AcceptAll, None, false).await.unwrap();
    eventually("first delivery verified before sender restart", || async {
        host.engine.storage().get_team_dispatch(first).unwrap().unwrap().status
            == TeamDispatchStatus::AcceptedVerified
    }).await;
    let sender = host.engine.device_id();
    let old_addr = host.engine.local_quic_addr();
    let guest_addr = guest.engine.local_quic_addr();
    let (config, vault) = (host.config.clone(), host.vault.clone());
    assert!(!config.enable_mdns && !guest.config.enable_mdns);
    host.shutdown();
    drop(host);
    let _old_socket = timeout(Duration::from_secs(10), async {
        loop {
            if let Ok(socket) = std::net::UdpSocket::bind(old_addr) {
                break socket;
            }
            sleep(Duration::from_millis(25)).await;
        }
    }).await.expect("previous sender port drained");
    let host = restart_live_node(config, vault, SocketAddr::new(old_addr.ip(), 0)).await;
    assert_eq!(host.engine.device_id(), sender);
    assert_ne!(host.engine.local_quic_addr().port(), old_addr.port());
    // No outbound work yet. A live route here requires a new Team hello.
    eventually("sender dials the unchanged receiver from the new port", || async {
        host.engine.list_dispatch_teams().await.unwrap().iter()
            .flat_map(|team| &team.members).flat_map(|member| &member.devices)
            .any(|d| d.device_id == guest.engine.device_id() && d.online)
    }).await;
    assert_eq!(guest.engine.local_quic_addr(), guest_addr);
    let mut ids = Vec::new();
    for text in ["second offer alpha", "second offer beta"] {
        ids.push(host.engine.capture_manual_text(text.into(), None, None, &probe()).await.unwrap().unwrap().id);
    }
    let batch = host.engine.dispatch_team_batch(TeamDispatchPlan {
        team_circle_id: tid,
        ttl_secs: 14_400,
        routes: vec![TeamDispatchRoute {
            recipient_user_id: guest.engine.user_identity().user_id,
            recipient_device_ids: vec![guest.engine.device_id()],
            item_ids: ids,
            note: None,
            overridden_secret_item_ids: vec![],
        }],
    }).await.unwrap();
    let id = batch.device_receipts[0].dispatch_id;
    eventually("two-item offer reaches the unchanged guest", || async {
        guest.engine.list_pending_team_offers().iter().any(|o| o.dispatch_id == id && o.items.len() == 2)
    }).await;
    guest.engine.respond_team_offer(id, TeamOfferAction::AcceptAll, None, false).await.unwrap();
    eventually("both peers verify the second offer", || async {
        [&host, &guest].iter().all(|node| node.engine.storage().get_team_dispatch(id)
            .unwrap().is_some_and(|row| row.status == TeamDispatchStatus::AcceptedVerified && row.accepted_items == 2))
    }).await;
    let inbox = guest.engine.list_team_inbox(Some(tid)).unwrap();
    assert_eq!(inbox.len(), 2);
    assert_eq!(inbox.iter().find(|b| b.dispatch_id == first).unwrap().items.len(), 1);
    let second = inbox.iter().find(|b| b.dispatch_id == id).unwrap();
    assert_eq!(second.items.len(), 2);
    let expected = host.engine.storage().get_team_dispatch(id).unwrap().unwrap().aggregate_blake3.unwrap();
    assert!(second.items.iter().all(|item| item.blake3_receipt == Some(hex::encode(expected))));
    host.shutdown();
    guest.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pro124_queued_offer_reaches_restarted_receiver_on_a_fresh_port_without_mdns() {
    exercise_fresh_port(false, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pro124_restarted_receiver_retries_fresh_port_when_sender_returns_later() {
    exercise_fresh_port(true, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pro124_successive_port_changes_reuse_only_the_authenticated_team_route() {
    exercise_fresh_port(true, true).await;
}

async fn exercise_fresh_port(sender_returns_later: bool, change_sender_port: bool) {
    let host_dir = tempdir().unwrap();
    let guest_dir = tempdir().unwrap();
    let host = LiveNode::start(host_dir.path(), "Sender", PlatformKind::MacOs).await;
    let guest = LiveNode::start(guest_dir.path(), "Receiver", PlatformKind::Android).await;
    let tid = join_consent_team(&host, &guest).await;
    let old_addr = guest.engine.local_quic_addr();
    let user = guest.engine.user_identity().user_id;
    let device = guest.engine.device_id();
    let (cfg, vault) = (guest.config.clone(), guest.vault.clone());
    assert!(!cfg.enable_mdns && !host.config.enable_mdns);
    guest.shutdown();
    drop(guest);
    // Keep the old endpoint occupied so the receiver must use a fresh port.
    let _old_socket = timeout(Duration::from_secs(10), async {
        loop {
            if let Ok(socket) = std::net::UdpSocket::bind(old_addr) {
                break socket;
            }
            sleep(Duration::from_millis(25)).await;
        }
    }).await.expect("old receiver socket drained");
    let clip = host.engine.capture_manual_text("queued while offline".into(), None, None, &probe())
        .await.unwrap().unwrap();
    let batch = host.engine.dispatch_team_batch(TeamDispatchPlan {
        team_circle_id: tid,
        ttl_secs: 14_400,
        routes: vec![TeamDispatchRoute {
            recipient_user_id: user,
            recipient_device_ids: vec![device],
            item_ids: vec![clip.id],
            note: None,
            overridden_secret_item_ids: vec![],
        }],
    }).await.unwrap();
    let id = batch.device_receipts[0].dispatch_id;
    eventually("queued with old port unreachable", || async {
        host.engine.storage().get_team_dispatch(id).unwrap().unwrap().status == TeamDispatchStatus::QueuedOffline
    }).await;
    let fresh = SocketAddr::new(old_addr.ip(), 0);
    let (host, guest) = if sender_returns_later {
        let sender_addr = host.engine.local_quic_addr();
        let (sender_cfg, sender_vault) = (host.config.clone(), host.vault.clone());
        host.shutdown();
        drop(host);
        let offline = timeout(Duration::from_secs(10), async {
            loop {
                if let Ok(socket) = tokio::net::UdpSocket::bind(sender_addr).await {
                    break socket;
                }
                sleep(Duration::from_millis(25)).await;
            }
        }).await.expect("old sender socket drained");
        let guest = restart_live_node(cfg, vault, fresh).await;
        // Drop the entire first connection attempt. Wait for a second QUIC
        // connection ID instead of guessing when the first dial timed out.
        timeout(Duration::from_secs(20), async {
            let mut first = None;
            let mut datagram = [0u8; 2048];
            loop {
                let (n, from) = offline.recv_from(&mut datagram).await.unwrap();
                if from.port() != guest.engine.local_quic_addr().port() || n < 6
                    || datagram[0] & 0xc0 != 0xc0
                {
                    continue;
                }
                // RFC 9000 long header, version, destination ID length and ID.
                let len = datagram[5] as usize;
                if len == 0 || n < 6 + len {
                    continue;
                }
                let id = &datagram[6..6 + len];
                if first.get_or_insert_with(|| id.to_vec()).as_slice() != id {
                    break;
                }
            }
        }).await.expect("receiver tried again after the first dial failed");
        drop(offline);
        (restart_live_node(sender_cfg, sender_vault, sender_addr).await, guest)
    } else {
        (host, restart_live_node(cfg, vault, fresh).await)
    };
    assert_eq!(guest.engine.device_id(), device);
    assert_ne!(guest.engine.local_quic_addr().port(), old_addr.port());
    eventually("restarted receiver reconnects without an outbound dispatch", || async {
        guest.engine.list_pending_team_offers().iter().any(|offer| offer.dispatch_id == id)
    }).await;
    guest.engine.respond_team_offer(id, TeamOfferAction::AcceptAll, None, false).await.unwrap();
    eventually("queued offer is verified on both peers", || async {
        [&host, &guest].iter().all(|node| node.engine.storage().get_team_dispatch(id)
            .unwrap().is_some_and(|row| row.status == TeamDispatchStatus::AcceptedVerified))
    }).await;
    assert_eq!(guest.engine.list_team_inbox(Some(tid)).unwrap().len(), 1);
    if sender_returns_later {
        // Drop the in-memory routes. In the two-port case both signed
        // admission endpoints stay occupied and cannot establish a link.
        let sender_addr = host.engine.local_quic_addr();
        let (sender_cfg, sender_vault) = (host.config.clone(), host.vault.clone());
        host.shutdown();
        drop(host);
        let _previous_sender = if change_sender_port {
            Some(timeout(Duration::from_secs(10), async {
                loop {
                    if let Ok(socket) = std::net::UdpSocket::bind(sender_addr) {
                        break socket;
                    }
                    sleep(Duration::from_millis(25)).await;
                }
            }).await.expect("previous sender socket drained"))
        } else {
            None
        };
        let target = if change_sender_port { SocketAddr::new(sender_addr.ip(), 0) } else { sender_addr };
        let host = restart_live_node(sender_cfg, sender_vault, target).await;
        assert_eq!(host.engine.local_quic_addr().port() != sender_addr.port(), change_sender_port);
        let next = host.engine.capture_manual_text("after a second boot".into(), None, None, &probe())
            .await.unwrap().unwrap();
        let batch = host.engine.dispatch_team_batch(TeamDispatchPlan {
            team_circle_id: tid,
            ttl_secs: 14_400,
            routes: vec![TeamDispatchRoute {
                recipient_user_id: user,
                recipient_device_ids: vec![device],
                item_ids: vec![next.id],
                note: None,
                overridden_secret_item_ids: vec![],
            }],
        }).await.unwrap();
        let second = batch.device_receipts[0].dispatch_id;
        eventually("delivery reaches the new receiver port after the sender restarts", || async {
            guest.engine.list_pending_team_offers().iter().any(|offer| offer.dispatch_id == second)
        }).await;
        if let Err(err) = guest.engine.respond_team_offer(second, TeamOfferAction::AcceptAll, None, false).await {
            let row = host.engine.storage().get_team_dispatch(second).unwrap().unwrap();
            panic!("second offer acceptance failed: {err}; sender status {:?}, reason {:?}", row.status, row.error_reason);
        }
        eventually("second delivery verified by both peers", || async {
            [&host, &guest].iter().all(|node| node.engine.storage().get_team_dispatch(second)
                .unwrap().is_some_and(|row| row.status == TeamDispatchStatus::AcceptedVerified))
        }).await;
        assert_eq!(guest.engine.list_team_inbox(Some(tid)).unwrap().len(), 2);
        host.shutdown();
    } else {
        host.shutdown();
    }
    guest.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pro124_stale_accept_closes_after_sender_expiry_or_offline_cancellation() {
    let host_dir = tempdir().unwrap();
    let guest_dir = tempdir().unwrap();
    let host = LiveNode::start(host_dir.path(), "Sender", PlatformKind::MacOs).await;
    let guest = LiveNode::start(guest_dir.path(), "Receiver", PlatformKind::Ios).await;
    let tid = join_consent_team(&host, &guest).await;
    let expired = offer_for_consent_deadline(&host, &guest, tid, "expired offer").await;
    let deadline = host.engine.storage().get_team_dispatch(expired).unwrap().unwrap().expires_at_ms.unwrap();
    // Advance only the sender's actual storage sweep. The receiver still
    // shows a pending offer and must reconcile the stale action over QUIC.
    host.engine.storage().purge_expired_team_data(deadline + 1).unwrap();
    assert_eq!(host.engine.storage().get_team_dispatch(expired).unwrap().unwrap().status, TeamDispatchStatus::Expired);
    assert!(guest.engine.respond_team_offer(expired, TeamOfferAction::AcceptAll, None, false).await.is_err());
    assert_eq!(guest.engine.storage().get_team_dispatch(expired).unwrap().unwrap().status, TeamDispatchStatus::Cancelled);

    let cancelled = offer_for_consent_deadline(&host, &guest, tid, "cancelled offer").await;
    let (cfg, vault, addr) = (guest.config.clone(), guest.vault.clone(), guest.engine.local_quic_addr());
    guest.shutdown();
    drop(guest);
    host.engine.cancel_team_dispatch(cancelled).await.unwrap();
    let guest = restart_live_node(cfg, vault, addr).await;
    assert!(guest.engine.list_pending_team_offers().iter().any(|offer| offer.dispatch_id == cancelled));
    assert!(guest.engine.respond_team_offer(cancelled, TeamOfferAction::AcceptAll, None, false).await.is_err());
    for node in [&host, &guest] {
        assert_eq!(node.engine.storage().get_team_dispatch(cancelled).unwrap().unwrap().status, TeamDispatchStatus::Cancelled);
    }
    assert!(guest.engine.list_pending_team_offers().is_empty());
    assert!(guest.engine.list_team_inbox(Some(tid)).unwrap().is_empty());
    host.shutdown();
    guest.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pro124_team_dispatch_survives_receiver_restart_lost_ack_and_new_quic_link() {
    let d_host = tempdir().unwrap();
    let d_guest = tempdir().unwrap();

    let host = LiveNode::start(d_host.path(), "PRO124-Host", PlatformKind::MacOs).await;
    let guest = LiveNode::start(d_guest.path(), "PRO124-Guest-iOS", PlatformKind::Ios).await;

    let guest_uid = guest.engine.user_identity().user_id;
    let guest_did = guest.engine.device_id();
    let guest_cfg = guest.config.clone();
    let guest_vault = guest.vault.clone();
    let guest_addr = guest.engine.local_quic_addr();

    let circle = host
        .engine
        .create_team_circle(CreateTeamCircleParams {
            name: "PRO-124 Reconnect Lab".into(),
            ttl_mode: TeamTtlMode::Persistent,
            join_policy: TeamJoinPolicy::CodeAndNearby,
            ..Default::default()
        })
        .unwrap();
    let tid = circle.team_circle_id;
    guest
        .engine
        .join_team_circle_room_code(tid, host.engine.local_quic_addr(), &circle.room_code.unwrap())
        .await
        .unwrap();

    // ── Phase A: Exact PRO-124 lost-ACK + Guest restart + Host retry on NEW QUIC link ──
    let file_path = d_host.path().join("pro124_design_spec.bin");
    let file_bytes: Vec<u8> = (0..(512 * 1024))
        .map(|i| ((i * 19 + 7) % 251) as u8)
        .collect();
    let file_hash = *blake3::hash(&file_bytes).as_bytes();
    std::fs::write(&file_path, &file_bytes).unwrap();
    let staged_file = host
        .engine
        .stage_team_file(file_path)
        .await
        .unwrap()
        .unwrap();
    let text_clip = host
        .engine
        .capture_manual_text(
            "PRO124_RECONNECT_TEXT_CANARY".into(),
            None,
            None,
            &probe(),
        )
        .await
        .unwrap()
        .unwrap();

    // Briefly pause Guest so Host's initial dispatch lands cleanly in `QueuedOffline`
    // while preserving the real persisted dispatch + manifest on Host.
    guest.shutdown();
    drop(guest);

    let batch = host
        .engine
        .dispatch_team_batch(TeamDispatchPlan {
            team_circle_id: tid,
            ttl_secs: 600,
            routes: vec![TeamDispatchRoute {
                recipient_user_id: guest_uid,
                recipient_device_ids: vec![guest_did],
                item_ids: vec![text_clip.id, staged_file.id],
                note: Some("PRO-124 reconnect bundle".into()),
                overridden_secret_item_ids: vec![],
            }],
        })
        .await
        .unwrap();
    let did = batch.device_receipts[0].dispatch_id;

    eventually("host queues offer while guest is momentarily offline", || async {
        host.engine
            .storage()
            .get_team_dispatch(did)
            .unwrap()
            .is_some_and(|r| r.status == TeamDispatchStatus::QueuedOffline)
    })
    .await;

    // Isolate the lost ACK. A fresh-port receiver announces itself to the
    // real sender, which can otherwise retry and receive a second ACK in
    // parallel with the raw stream. Only the independent QUIC sender runs
    // until we have verified both durable states and the rehydrated prompt.
    let wire_offer = build_offer_wire_from_host_db(&host, did);
    let host_addr = host.engine.local_quic_addr();
    let (host_cfg, host_vault) = (host.config.clone(), host.vault.clone());
    host.shutdown();
    let guest_mid = restart_live_node(
        guest_cfg.clone(),
        guest_vault.clone(),
        SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
    )
    .await;
    send_raw_team_offer_over_quic(&host, &guest_mid, tid, &wire_offer, false).await;

    assert_eq!(
        guest_mid
            .engine
            .storage()
            .get_team_dispatch(did)
            .unwrap()
            .unwrap()
            .status,
        TeamDispatchStatus::AwaitingConsent
    );
    assert_eq!(
        guest_mid
            .engine
            .storage()
            .list_dispatch_items(did)
            .unwrap()
            .len(),
        2,
        "atomic insert must persist dispatch and all items together"
    );
    // Simulate iOS suspend / process restart clearing all in-memory state!
    guest_mid.shutdown();
    drop(guest_mid);

    // Host still has `QueuedOffline` because TeamDispatchOfferAck was lost.
    assert_eq!(
        host.engine
            .storage()
            .get_team_dispatch(did)
            .unwrap()
            .unwrap()
            .status,
        TeamDispatchStatus::QueuedOffline
    );

    drop(host);
    // Restore the receiver on its original endpoint before enabling retries.
    let guest_restarted =
        restart_live_node(guest_cfg.clone(), guest_vault.clone(), guest_addr).await;

    // PRO-124 Item 1: `TeamRuntime::load_or_init()` MUST immediately rehydrate the pending offer!
    let hydrated = guest_restarted.engine.list_pending_team_offers();
    assert_eq!(hydrated.len(), 1);
    assert_eq!(hydrated[0].dispatch_id, did);
    assert_eq!(hydrated[0].items.len(), 2);

    let host = restart_live_node(host_cfg, host_vault, host_addr).await;
    // Wait for Host's retry loop to resend `TeamDispatchOffer` on the NEW QUIC link.
    // Guest MUST re-ACK cleanly (NEVER reply `TeamDispatchCancel`!), moving Host to `AwaitingConsent`.
    eventually("host retries offer on new QUIC link and receives re-ACK (not Cancel)", || async {
        let status = host
            .engine
            .storage()
            .get_team_dispatch(did)
            .unwrap()
            .unwrap()
            .status;
        assert_ne!(
            status,
            TeamDispatchStatus::Failed,
            "Guest MUST NOT reply TeamDispatchCancel on retried offer after restart"
        );
        assert_ne!(status, TeamDispatchStatus::Cancelled);
        status == TeamDispatchStatus::AwaitingConsent
    })
    .await;

    // Guest accepts on the new QUIC link and receives ALL items + 512 KiB file with BLAKE3-256 verification!
    guest_restarted
        .engine
        .respond_team_offer(did, TeamOfferAction::AcceptAll, None, false)
        .await
        .expect("restarted guest accepts rehydrated offer");

    eventually("PRO-124 retried dispatch completes with 100% BLAKE3 verification", || async {
        host.engine
            .storage()
            .get_team_dispatch(did)
            .unwrap()
            .is_some_and(|r| r.status == TeamDispatchStatus::AcceptedVerified)
            && guest_restarted
                .engine
                .storage()
                .get_team_dispatch(did)
                .unwrap()
                .is_some_and(|r| r.status == TeamDispatchStatus::AcceptedVerified)
    })
    .await;

    let expected_agg = compute_expected_aggregate_blake3(&[
        (0, text_clip.content_hash),
        (1, staged_file.content_hash),
    ]);
    assert_eq!(
        host.engine
            .storage()
            .get_team_dispatch(did)
            .unwrap()
            .unwrap()
            .aggregate_blake3,
        Some(expected_agg)
    );
    assert_eq!(
        guest_restarted
            .engine
            .storage()
            .get_team_dispatch(did)
            .unwrap()
            .unwrap()
            .aggregate_blake3,
        Some(expected_agg)
    );
    assert_eq!(
        guest_restarted
            .engine
            .get_team_inbox_blob(&file_hash)
            .unwrap()
            .as_deref(),
        Some(file_bytes.as_slice())
    );
    let bundles = guest_restarted.engine.list_team_inbox(Some(tid)).unwrap();
    assert_eq!(bundles.len(), 1);
    assert_eq!(bundles[0].items.len(), 2);
    let file_item = bundles[0]
        .items
        .iter()
        .find(|i| i.row.primary_type == PasteType::File)
        .unwrap();
    let copies = tempfile::tempdir().unwrap();
    let saved = guest_restarted.engine.save_team_item_files(file_item.row.team_item_id, copies.path()).unwrap();
    assert_eq!(saved, [copies.path().join("pro124_design_spec.bin")]);
    assert_eq!(
        std::fs::read(&saved[0]).unwrap(),
        file_bytes
    );

    // ── Phase B: PRO-124 Item 2 — Stale pre-consent QUIC `conn` reuse after receiver restart ──
    let file2_path = d_host.path().join("pro124_post_consent_file.bin");
    let file2_bytes: Vec<u8> = (0..(256 * 1024))
        .map(|i| ((i * 31 + 3) % 247) as u8)
        .collect();
    let file2_hash = *blake3::hash(&file2_bytes).as_bytes();
    std::fs::write(&file2_path, &file2_bytes).unwrap();
    let staged_file2 = host
        .engine
        .stage_team_file(file2_path)
        .await
        .unwrap()
        .unwrap();

    let batch2 = host
        .engine
        .dispatch_team_batch(TeamDispatchPlan {
            team_circle_id: tid,
            ttl_secs: 600,
            routes: vec![TeamDispatchRoute {
                recipient_user_id: guest_uid,
                recipient_device_ids: vec![guest_did],
                item_ids: vec![staged_file2.id],
                note: Some("Pre-consent conn drop test".into()),
                overridden_secret_item_ids: vec![],
            }],
        })
        .await
        .unwrap();
    let did2 = batch2.device_receipts[0].dispatch_id;

    // Wait until Host has received TeamDispatchOfferAck (Host is now awaiting consent_rx
    // while holding the OLD pre-consent QUIC connection!).
    eventually("host enters AwaitingConsent holding pre-consent QUIC connection", || async {
        host.engine
            .storage()
            .get_team_dispatch(did2)
            .unwrap()
            .is_some_and(|r| r.status == TeamDispatchStatus::AwaitingConsent)
            && guest_restarted
                .engine
                .list_pending_team_offers()
                .iter()
                .any(|o| o.dispatch_id == did2)
    })
    .await;

    // Restart Guest on a BRAND-NEW ephemeral port — closing the pre-consent QUIC connection!
    guest_restarted.shutdown();
    drop(guest_restarted);
    let guest_new_link = restart_live_node(
        guest_cfg,
        guest_vault,
        SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
    )
    .await;
    assert_ne!(guest_new_link.engine.local_quic_addr(), guest_addr);
    assert!(guest_new_link
        .engine
        .list_pending_team_offers()
        .iter()
        .any(|o| o.dispatch_id == did2));

    // Guest accepts from the brand-new QUIC link! Host MUST re-acquire the live connection via
    // `ensure_team_connected` (NOT reuse the dead pre-consent `conn`) and stream the file cleanly!
    guest_new_link
        .engine
        .respond_team_offer(did2, TeamOfferAction::AcceptAll, None, false)
        .await
        .expect("guest accepts offer on brand-new QUIC link");

    eventually("host streams blob over fresh post-consent QUIC link with BLAKE3 receipt", || async {
        host.engine
            .storage()
            .get_team_dispatch(did2)
            .unwrap()
            .is_some_and(|r| r.status == TeamDispatchStatus::AcceptedVerified)
            && guest_new_link
                .engine
                .get_team_inbox_blob(&file2_hash)
                .unwrap()
                .is_some_and(|b| b == file2_bytes)
    })
    .await;

    let expected_agg2 = compute_expected_aggregate_blake3(&[(0, staged_file2.content_hash)]);
    assert_eq!(
        host.engine
            .storage()
            .get_team_dispatch(did2)
            .unwrap()
            .unwrap()
            .aggregate_blake3,
        Some(expected_agg2)
    );
    assert_eq!(
        guest_new_link
            .engine
            .storage()
            .get_team_dispatch(did2)
            .unwrap()
            .unwrap()
            .aggregate_blake3,
        Some(expected_agg2)
    );

    host.shutdown();
    guest_new_link.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pro124_auto_accept_lost_ack_idempotency_and_sender_restart_offering_recovery() {
    let d_host = tempdir().unwrap();
    let d_guest = tempdir().unwrap();

    let host = LiveNode::start(d_host.path(), "PRO124-AutoHost", PlatformKind::MacOs).await;
    let guest = LiveNode::start(d_guest.path(), "PRO124-AutoGuest", PlatformKind::Ios).await;

    let guest_uid = guest.engine.user_identity().user_id;
    let guest_did = guest.engine.device_id();
    let guest_cfg = guest.config.clone();
    let guest_vault = guest.vault.clone();
    let guest_addr = guest.engine.local_quic_addr();
    let host_cfg = host.config.clone();
    let host_vault = host.vault.clone();
    let host_addr = host.engine.local_quic_addr();

    let circle = host
        .engine
        .create_team_circle(CreateTeamCircleParams {
            name: "PRO-124 Auto & Sender Recovery".into(),
            ttl_mode: TeamTtlMode::Persistent,
            join_policy: TeamJoinPolicy::CodeAndNearby,
            ..Default::default()
        })
        .unwrap();
    let tid = circle.team_circle_id;
    guest
        .engine
        .join_team_circle_room_code(tid, host_addr, &circle.room_code.unwrap())
        .await
        .unwrap();

    // ── Part 1: PRO-124 Item 6 — Auto-accept vs lost-ACK idempotency ──────────
    guest
        .engine
        .set_team_auto_accept_policy(tid, TeamAutoAcceptPolicy::AutoAcceptAll)
        .unwrap();

    let auto_file_path = d_host.path().join("auto_accept_lost_ack.bin");
    let auto_file_bytes: Vec<u8> = (0..(128 * 1024))
        .map(|i| ((i * 17 + 11) % 253) as u8)
        .collect();
    let auto_file_hash = *blake3::hash(&auto_file_bytes).as_bytes();
    std::fs::write(&auto_file_path, &auto_file_bytes).unwrap();
    let staged_auto = host
        .engine
        .stage_team_file(auto_file_path)
        .await
        .unwrap()
        .unwrap();

    // Pause Guest so Host queues the dispatch as `QueuedOffline`.
    guest.shutdown();
    drop(guest);

    let batch_auto = host
        .engine
        .dispatch_team_batch(TeamDispatchPlan {
            team_circle_id: tid,
            ttl_secs: 600,
            routes: vec![TeamDispatchRoute {
                recipient_user_id: guest_uid,
                recipient_device_ids: vec![guest_did],
                item_ids: vec![staged_auto.id],
                note: Some("AutoAccept lost-ACK test".into()),
                overridden_secret_item_ids: vec![],
            }],
        })
        .await
        .unwrap();
    let did_auto = batch_auto.device_receipts[0].dispatch_id;
    eventually("host queues auto-accept dispatch offline", || async {
        host.engine
            .storage()
            .get_team_dispatch(did_auto)
            .unwrap()
            .is_some_and(|r| r.status == TeamDispatchStatus::QueuedOffline)
    })
    .await;

    // Quiesce the real sender so neither a fast response nor its periodic
    // queue can complete delivery before the duplicate reaches Streaming.
    let wire_auto_offer = build_offer_wire_from_host_db(&host, did_auto);
    host.shutdown();
    let guest = restart_live_node(guest_cfg.clone(), guest_vault.clone(), guest_addr).await;
    send_raw_team_offer_over_quic(&host, &guest, tid, &wire_auto_offer, false).await;
    eventually("automatic decision committed before replay", || async {
        guest.engine.storage().get_team_dispatch(did_auto).unwrap()
            .is_some_and(|r| r.status == TeamDispatchStatus::Streaming)
    }).await;
    guest.engine.set_team_auto_accept_policy(tid, TeamAutoAcceptPolicy::AskEveryTime).unwrap();
    let replay = send_raw_team_offer_over_quic(&host, &guest, tid, &wire_auto_offer, true).await;
    assert!(matches!(replay,
        Some(TeamWireMessage::TeamDispatchOfferAck { dispatch_id, .. }) if dispatch_id == did_auto
    ));
    assert_eq!(guest.engine.storage().get_team_dispatch(did_auto).unwrap().unwrap().status,
               TeamDispatchStatus::Streaming);
    drop(host);
    let host = restart_live_node(host_cfg.clone(), host_vault.clone(), host_addr).await;
    eventually("AutoAccept lost-ACK retry completes cleanly to AcceptedVerified", || async {
        let h_status = host
            .engine
            .storage()
            .get_team_dispatch(did_auto)
            .unwrap()
            .unwrap()
            .status;
        assert_ne!(h_status, TeamDispatchStatus::Failed);
        assert_ne!(h_status, TeamDispatchStatus::Cancelled);
        h_status == TeamDispatchStatus::AcceptedVerified
            && guest
                .engine
                .storage()
                .get_team_dispatch(did_auto)
                .unwrap()
                .is_some_and(|r| r.status == TeamDispatchStatus::AcceptedVerified)
    })
    .await;
    assert_eq!(
        guest
            .engine
            .get_team_inbox_blob(&auto_file_hash)
            .unwrap()
            .as_deref(),
        Some(auto_file_bytes.as_slice())
    );

    // The changed policy must not reclassify the original automatic choice.
    // Duplicate retry AFTER AutoAccept already reached `AcceptedVerified` MUST still re-ACK
    // idempotently (NEVER `TeamDispatchCancel`!) and MUST NOT duplicate Team Inbox entries.
    let replay_completed =
        send_raw_team_offer_over_quic(&host, &guest, tid, &wire_auto_offer, true)
            .await
            .expect("expected reply on completed auto-accept duplicate offer");
    assert!(
        matches!(
            replay_completed,
            TeamWireMessage::TeamDispatchOfferAck { dispatch_id, .. } if dispatch_id == did_auto
        ),
        "duplicate matching offer after AutoAccept completion must re-ACK, got {replay_completed:?}"
    );
    assert_eq!(guest.engine.list_team_inbox(Some(tid)).unwrap().len(), 1);
    assert_eq!(
        guest
            .engine
            .storage()
            .get_team_dispatch(did_auto)
            .unwrap()
            .unwrap()
            .status,
        TeamDispatchStatus::AcceptedVerified
    );

    // Tampered duplicate with colliding `dispatch_id` MUST STILL be rejected with `TeamDispatchCancel`!
    let mut tampered = wire_auto_offer.clone();
    if let TeamWireMessage::TeamDispatchOffer { note, .. } = &mut tampered {
        *note = Some("TAMPERED_NOTE".into());
    }
    let tampered_reply = send_raw_team_offer_over_quic(&host, &guest, tid, &tampered, true)
        .await
        .expect("expected reply on tampered duplicate offer");
    assert!(matches!(
        tampered_reply,
        TeamWireMessage::TeamDispatchCancel { dispatch_id, .. } if dispatch_id == did_auto
    ));

    // ── Part 2: PRO-124 Item 5 — Sender-side restart recovery of `'offering'` dispatches ──
    // Part 1 impersonated the sender on multiple throwaway UDP ports. Start
    // this phase with a real receiver whose route cache contains no test
    // transports. Keep it running throughout the actual sender restart.
    guest.shutdown();
    drop(guest);
    let guest = restart_live_node(guest_cfg.clone(), guest_vault.clone(), guest_addr).await;
    guest
        .engine
        .set_team_auto_accept_policy(tid, TeamAutoAcceptPolicy::AskEveryTime)
        .unwrap();

    let rec_file_path = d_host.path().join("sender_restart_recovery.bin");
    let rec_file_bytes: Vec<u8> = (0..(192 * 1024))
        .map(|i| ((i * 23 + 1) % 241) as u8)
        .collect();
    let rec_file_hash = *blake3::hash(&rec_file_bytes).as_bytes();
    std::fs::write(&rec_file_path, &rec_file_bytes).unwrap();
    let staged_rec = host
        .engine
        .stage_team_file(rec_file_path)
        .await
        .unwrap()
        .unwrap();

    // 2A: Host dispatches to Guest -> Guest receives and persists `AwaitingConsent`.
    // Then Host restarts while Host's persisted dispatch row is `'offering'` (simulating a
    // sender crash right after sending `TeamDispatchOffer` before receiving `TeamDispatchOfferAck`!).
    let batch_sender_restart = host
        .engine
        .dispatch_team_batch(TeamDispatchPlan {
            team_circle_id: tid,
            ttl_secs: 600,
            routes: vec![TeamDispatchRoute {
                recipient_user_id: guest_uid,
                recipient_device_ids: vec![guest_did],
                item_ids: vec![staged_rec.id],
                note: Some("Sender restart offering recovery".into()),
                overridden_secret_item_ids: vec![],
            }],
        })
        .await
        .unwrap();
    let did_sr = batch_sender_restart.device_receipts[0].dispatch_id;

    eventually("guest receives offer before sender restarts", || async {
        guest
            .engine
            .list_pending_team_offers()
            .iter()
            .any(|o| o.dispatch_id == did_sr)
    })
    .await;

    // Shut down Host, leave persisted dispatch in `'offering'` state, and restart Host at `host_addr`!
    host.shutdown();
    update_node_dispatch_status_raw(&host, did_sr, "offering");
    drop(host);

    let host_restarted = restart_live_node(host_cfg.clone(), host_vault.clone(), host_addr).await;

    // Guest accepts and sends `TeamDispatchResponse` to the restarted Host!
    // Restarted Host MUST NOT silently drop `TeamDispatchResponse` — it must recover the `'offering'`
    // dispatch, stream the 192 KiB file, and complete with 100% BLAKE3 verification!
    guest
        .engine
        .respond_team_offer(did_sr, TeamOfferAction::AcceptAll, None, false)
        .await
        .expect("guest responds to restarted host");

    eventually("restarted sender recovers 'offering' dispatch and delivers file with BLAKE3 receipt", || async {
        host_restarted
            .engine
            .storage()
            .get_team_dispatch(did_sr)
            .unwrap()
            .is_some_and(|r| r.status == TeamDispatchStatus::AcceptedVerified)
            && guest
                .engine
                .storage()
                .get_team_dispatch(did_sr)
                .unwrap()
                .is_some_and(|r| r.status == TeamDispatchStatus::AcceptedVerified)
    })
    .await;

    let expected_sr_agg = compute_expected_aggregate_blake3(&[(0, staged_rec.content_hash)]);
    assert_eq!(
        host_restarted
            .engine
            .storage()
            .get_team_dispatch(did_sr)
            .unwrap()
            .unwrap()
            .aggregate_blake3,
        Some(expected_sr_agg)
    );
    assert_eq!(
        guest
            .engine
            .get_team_inbox_blob(&rec_file_hash)
            .unwrap()
            .as_deref(),
        Some(rec_file_bytes.as_slice())
    );

    // 2B: Unexpired `'offering'` dispatch that NEVER reached Guest before sender restart MUST ALSO
    // be automatically retried by the restarted Host once Guest is reachable!
    guest.shutdown();
    drop(guest);

    let retry_text = host_restarted
        .engine
        .capture_manual_text("SENDER_RESTART_OFFERING_RETRY_CANARY".into(), None, None, &probe())
        .await
        .unwrap()
        .unwrap();
    let batch_sr2 = host_restarted
        .engine
        .dispatch_team_batch(TeamDispatchPlan {
            team_circle_id: tid,
            ttl_secs: 600,
            routes: vec![TeamDispatchRoute {
                recipient_user_id: guest_uid,
                recipient_device_ids: vec![guest_did],
                item_ids: vec![retry_text.id],
                note: Some("Unreached offering retry".into()),
                overridden_secret_item_ids: vec![],
            }],
        })
        .await
        .unwrap();
    let did_sr2 = batch_sr2.device_receipts[0].dispatch_id;
    eventually("host settles unreached dispatch before shutdown", || async {
        host_restarted
            .engine
            .storage()
            .get_team_dispatch(did_sr2)
            .unwrap()
            .is_some_and(|r| r.status == TeamDispatchStatus::QueuedOffline)
    })
    .await;

    host_restarted.shutdown();
    update_node_dispatch_status_raw(&host_restarted, did_sr2, "offering");
    drop(host_restarted);

    let guest_final = restart_live_node(guest_cfg, guest_vault, guest_addr).await;
    assert_eq!(
        guest_final.engine.local_quic_addr(),
        guest_addr,
        "guest_final must rebind original guest_addr so host_final can dial it"
    );
    let host_final = restart_live_node(host_cfg, host_vault, host_addr).await;
    assert_eq!(
        host_final.engine.local_quic_addr(),
        host_addr,
        "host_final must rebind original host_addr"
    );
    let sr2_on_restart = host_final
        .engine
        .storage()
        .get_team_dispatch(did_sr2)
        .unwrap()
        .expect("did_sr2 must exist after host restart");
    assert!(
        matches!(
            sr2_on_restart.status,
            TeamDispatchStatus::Offering | TeamDispatchStatus::QueuedOffline | TeamDispatchStatus::AwaitingConsent
        ),
        "unexpected did_sr2 status right after host_final restart: {:?}",
        sr2_on_restart
    );

    // Restarted Host automatically picks up the unexpired `'offering'` row and delivers it to Guest!
    eventually("restarted host automatically retries unexpired 'offering' dispatch", || async {
        guest_final
            .engine
            .list_pending_team_offers()
            .iter()
            .any(|o| o.dispatch_id == did_sr2)
    })
    .await;
    guest_final
        .engine
        .respond_team_offer(did_sr2, TeamOfferAction::AcceptAll, None, false)
        .await
        .unwrap();
    eventually("retried 'offering' dispatch completes cleanly", || async {
        host_final
            .engine
            .storage()
            .get_team_dispatch(did_sr2)
            .unwrap()
            .is_some_and(|r| r.status == TeamDispatchStatus::AcceptedVerified)
            && guest_final
                .engine
                .storage()
                .get_team_dispatch(did_sr2)
                .unwrap()
                .is_some_and(|r| r.status == TeamDispatchStatus::AcceptedVerified)
    })
    .await;

    host_final.shutdown();
    guest_final.shutdown();
}

/// The sender has already received the offer ACK, so its offline queue cannot
/// rescue the response. Only the receiver's persisted choice can finish this.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pro124_offline_subset_survives_both_restarts_and_future_sender_trust() {
    let host_dir = tempdir().unwrap();
    let guest_dir = tempdir().unwrap();
    let host = LiveNode::start(host_dir.path(), "Sender", PlatformKind::MacOs).await;
    let guest = LiveNode::start(guest_dir.path(), "Receiver", PlatformKind::Ios).await;
    let host_addr = host.engine.local_quic_addr();
    let guest_addr = guest.engine.local_quic_addr();
    let circle = host
        .engine
        .create_team_circle(CreateTeamCircleParams {
            name: "Durable selection".into(),
            ttl_mode: TeamTtlMode::Persistent,
            join_policy: TeamJoinPolicy::CodeAndNearby,
            ..Default::default()
        })
        .unwrap();
    let tid = circle.team_circle_id;
    guest
        .engine
        .join_team_circle_room_code(tid, host_addr, &circle.room_code.unwrap())
        .await
        .unwrap();
    let mut item_ids = Vec::new();
    for text in ["selected example", "excluded example"] {
        item_ids.push(
            host.engine
                .capture_manual_text(text.into(), None, None, &probe())
                .await
                .unwrap()
                .unwrap()
                .id,
        );
    }
    let batch = host
        .engine
        .dispatch_team_batch(TeamDispatchPlan {
            team_circle_id: tid,
            ttl_secs: 600,
            routes: vec![TeamDispatchRoute {
                recipient_user_id: guest.engine.user_identity().user_id,
                recipient_device_ids: vec![guest.engine.device_id()],
                item_ids,
                note: None,
                overridden_secret_item_ids: vec![],
            }],
        })
        .await
        .unwrap();
    let id = batch.device_receipts[0].dispatch_id;
    eventually("offer already acknowledged", || async {
        host.engine
            .storage()
            .get_team_dispatch(id)
            .unwrap()
            .unwrap()
            .status
            == TeamDispatchStatus::AwaitingConsent
    })
    .await;
    let wire = build_offer_wire_from_host_db(&host, id);
    let selected = guest.engine.list_pending_team_offers()[0].items[0].team_item_id;
    host.shutdown();
    let err = guest
        .engine
        .respond_team_offer(
            id,
            TeamOfferAction::AcceptSubset,
            Some(vec![selected]),
            true,
        )
        .await
        .unwrap_err();
    assert!(err.to_string().contains("saved for retry"), "{err}");
    assert!(guest.engine.list_pending_team_offers().is_empty());
    let guest_cfg = guest.config.clone();
    let guest_vault = guest.vault.clone();
    guest.shutdown();
    drop(guest);
    let guest = restart_live_node(guest_cfg, guest_vault, guest_addr).await;
    assert!(guest.engine.list_pending_team_offers().is_empty());
    // An identical duplicate on a separate real link must preserve the manual
    // subset, even though future offers from this sender are now trusted.
    assert!(
        matches!(send_raw_team_offer_over_quic(&host, &guest, tid, &wire, true).await,
        Some(TeamWireMessage::TeamDispatchOfferAck { dispatch_id, .. }) if dispatch_id == id)
    );
    assert!(guest
        .engine
        .respond_team_offer(id, TeamOfferAction::AcceptAll, None, false)
        .await
        .is_err());
    let host_cfg = host.config.clone();
    let host_vault = host.vault.clone();
    drop(host);
    let host = restart_live_node(host_cfg, host_vault, host_addr).await;
    eventually(
        "persisted response completes with a visible receipt",
        || async {
            host.engine
                .list_recent_team_receipts(Some(tid))
                .iter()
                .flat_map(|batch| &batch.device_receipts)
                .any(|r| {
                    r.dispatch_id == id
                        && r.status == TeamDispatchStatus::AcceptedVerified
                        && r.accepted_item_count == 1
                        && r.blake3_receipt.is_some()
                })
        },
    )
    .await;
    let inbox = guest.engine.list_team_inbox(Some(tid)).unwrap();
    assert_eq!(inbox.len(), 1);
    assert_eq!(inbox[0].items.len(), 1);
    assert_eq!(inbox[0].items[0].row.team_item_id, selected);
    let items = host.engine.storage().list_dispatch_items(id).unwrap();
    assert_eq!(items[1].decision, TeamDispatchItemDecision::Skipped);
    assert!(
        matches!(send_raw_team_offer_over_quic(&host, &guest, tid, &wire, true).await,
        Some(TeamWireMessage::TeamDispatchCancel { dispatch_id, .. }) if dispatch_id == id)
    );
    host.shutdown();
    guest.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pro124_sender_restart_resumes_streaming_subset() {
    exercise_streaming_restart(RestartCase::BeforeInline).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pro124_sender_restart_recovers_lost_verified_receipt() {
    exercise_streaming_restart(RestartCase::LostReceipt).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pro124_late_completion_precedes_a_legacy_offer_ack() {
    exercise_streaming_restart(RestartCase::DelayedReceipt).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pro124_legacy_reply_before_completion_keeps_receipt_eligible() {
    exercise_streaming_restart(RestartCase::LegacyAckFirst).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pro124_no_expiry_reconciles_receiver_cancellation_while_sender_offline() {
    exercise_streaming_restart(RestartCase::CancelledOffline).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pro124_receiver_restart_after_inline_ack_replays_blob_manifest() {
    exercise_streaming_restart(RestartCase::AfterInline).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pro124_incompatible_inline_replay_gets_a_terminal_reset() {
    exercise_streaming_restart(RestartCase::EditedMetadata).await;
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RestartCase {
    BeforeInline,
    LostReceipt,
    DelayedReceipt,
    LegacyAckFirst,
    CancelledOffline,
    AfterInline,
    EditedMetadata,
}

// Split the connection at the inline batch. Both engines write their own
// ledgers, but the test controls exactly which frames cross the crash boundary.
async fn exercise_streaming_restart(case: RestartCase) {
    use unisync_protocol::TeamConsentDecision;
    let file = matches!(case, RestartCase::AfterInline | RestartCase::EditedMetadata);
    let lose_receipt = matches!(case, RestartCase::LostReceipt | RestartCase::DelayedReceipt | RestartCase::LegacyAckFirst);

    let host_dir = tempdir().unwrap();
    let guest_dir = tempdir().unwrap();
    let host = LiveNode::start(host_dir.path(), "Sender", PlatformKind::MacOs).await;
    let guest = LiveNode::start(guest_dir.path(), "Receiver", PlatformKind::Ios).await;
    let host_addr = host.engine.local_quic_addr();
    let guest_addr = guest.engine.local_quic_addr();
    let circle = host
        .engine
        .create_team_circle(CreateTeamCircleParams {
            name: "Stream recovery".into(),
            ttl_mode: TeamTtlMode::Persistent,
            join_policy: TeamJoinPolicy::CodeAndNearby,
            ..Default::default()
        })
        .unwrap();
    let tid = circle.team_circle_id;
    guest
        .engine
        .join_team_circle_room_code(tid, host_addr, &circle.room_code.unwrap())
        .await
        .unwrap();
    let mut item_ids = Vec::new();
    for text in ["keep private", "send only this one"] {
        if file && !item_ids.is_empty() {
            let path = host_dir.path().join("resume.bin");
            std::fs::write(&path, vec![0x43; 128 * 1024]).unwrap();
            item_ids.push(host.engine.stage_team_file(path).await.unwrap().unwrap().id);
            break;
        }
        item_ids.push(
            host.engine
                .capture_manual_text(text.into(), None, None, &probe())
                .await
                .unwrap()
                .unwrap()
                .id,
        );
    }
    let batch = host
        .engine
        .dispatch_team_batch(TeamDispatchPlan {
            team_circle_id: tid,
            ttl_secs: if case == RestartCase::CancelledOffline { 0 } else { 600 },
            routes: vec![TeamDispatchRoute {
                recipient_user_id: guest.engine.user_identity().user_id,
                recipient_device_ids: vec![guest.engine.device_id()],
                item_ids: item_ids.clone(),
                note: None,
                overridden_secret_item_ids: vec![],
            }],
        })
        .await
        .unwrap();
    let id = batch.device_receipts[0].dispatch_id;
    eventually("sender received offer ACK", || async {
        host.engine
            .storage()
            .get_team_dispatch(id)
            .unwrap()
            .unwrap()
            .status
            == TeamDispatchStatus::AwaitingConsent
    })
    .await;
    let offer = build_offer_wire_from_host_db(&host, id);
    let items = host.engine.storage().list_dispatch_items(id).unwrap();
    let selected = items[1].team_item_id;
    let response = TeamWireMessage::TeamDispatchResponse {
        dispatch_id: id,
        decision: TeamConsentDecision::AcceptSubset {
            accepted_indices: vec![1],
        },
        resume_offsets: Vec::new(),
    };

    guest.shutdown();
    let inline = timeout(Duration::from_secs(10), async {
        let (_transport, conn) = connect_team_wire_peer(&guest, &host, tid).await;
        confirm_team_reader(&conn, tid).await;
        let (mut send, mut recv) = conn.open_bi().await.unwrap();
        write_team_wire_message(&mut send, &response).await.unwrap();
        send.finish().unwrap();
        assert!(recv.read_to_end(64).await.unwrap().is_empty());
        let (mut ack, mut incoming) = conn.accept_bi().await.unwrap();
        let inline = read_team_wire_message(&mut incoming)
            .await
            .unwrap()
            .unwrap();
        assert!(
            matches!(&inline, TeamWireMessage::TeamDispatchInlineBatch { dispatch_id, payloads }
            if *dispatch_id == id && payloads.len() == 1 && payloads[0].team_item_id == selected)
        );
        ack.finish().unwrap();
        let _ = ack.stopped().await;
        assert_eq!(
            host.engine
                .storage()
                .get_team_dispatch(id)
                .unwrap()
                .unwrap()
                .status,
            TeamDispatchStatus::Streaming
        );
        if lose_receipt {
            // Simulate clearing both the selected and the excluded source
            // after the receiver consumed this payload but before restart.
            for &item in &item_ids {
                assert!(host.engine.delete_item(item, true).await.unwrap());
            }
        }
        host.shutdown();
        inline
    })
    .await
    .expect("intercept inline frame while the sender is streaming");

    let guest_cfg = guest.config.clone();
    let guest_vault = guest.vault.clone();
    drop(guest);
    let guest = restart_live_node(guest_cfg.clone(), guest_vault.clone(), guest_addr).await;
    let before_restart = timeout(Duration::from_secs(12), async {
        let (_transport, conn) = connect_team_wire_peer(&host, &guest, tid).await;
        confirm_team_reader(&conn, tid).await;
        // This copy arrives before the collector exists. It must not receive FIN.
        let (mut premature, mut rejected) = conn.open_bi().await.unwrap();
        write_team_wire_message(&mut premature, &inline).await.unwrap();
        premature.finish().unwrap();
        assert!(matches!(rejected.read_to_end(64).await,
            Err(quinn::ReadToEndError::Read(quinn::ReadError::Reset(_)))));
        // Commit exactly the same manual subset, including trust for FUTURE offers.
        let (accepted, ()) = tokio::join!(
            guest.engine.respond_team_offer(id, TeamOfferAction::AcceptSubset, Some(vec![selected]), true),
            async {
                let (mut ack, mut recv) = conn.accept_bi().await.unwrap();
                assert_eq!(read_team_wire_message(&mut recv).await.unwrap().as_ref(), Some(&response));
                ack.finish().unwrap();
            }
        );
        accepted.unwrap();
        if !lose_receipt && !file {
            return None;
        }
        let (mut send, mut recv) = conn.open_bi().await.unwrap();
        write_team_wire_message(&mut send, &inline).await.unwrap();
        send.finish().unwrap();
        assert!(recv.read_to_end(64).await.unwrap().is_empty());
        if file {
            // The inline manifest was consumed, but no blob crossed this link.
            if case == RestartCase::EditedMetadata {
                let mut changed = inline.clone();
                if let TeamWireMessage::TeamDispatchInlineBatch { payloads, .. } = &mut changed {
                    payloads[0].ocr_text = Some("new OCR result".into());
                }
                let (mut send, mut recv) = conn.open_bi().await.unwrap();
                write_team_wire_message(&mut send, &changed).await.unwrap();
                send.finish().unwrap();
                assert!(matches!(recv.read_to_end(64).await,
                    Err(quinn::ReadToEndError::Read(quinn::ReadError::Reset(code)))
                    if code.into_inner() == 0x5444));
            }
            return None;
        }
        let (mut ack, mut incoming) = conn.accept_bi().await.unwrap();
        let receipt = read_team_wire_message(&mut incoming).await.unwrap().unwrap();
        assert!(matches!(&receipt, TeamWireMessage::TeamDispatchCompleteAck {
            dispatch_id, verified_items, ok: true, ..
        } if *dispatch_id == id && verified_items == &vec![(1, items[1].content_hash)]));
        // Even transport FIN is insufficient evidence of a sender-side commit.
        ack.finish().unwrap();
        let committed = guest.engine.storage().get_team_dispatch(id).unwrap().unwrap();
        assert_eq!(committed.status, TeamDispatchStatus::AcceptedVerified);

        let mut changed = offer.clone();
        if let TeamWireMessage::TeamDispatchOffer { items, .. } = &mut changed {
            items[0].content_hash[0] ^= 1; // Even an excluded item is immutable.
        }
        let widened = TeamWireMessage::TeamDispatchResponse {
            dispatch_id: id,
            decision: TeamConsentDecision::AcceptAll,
            resume_offsets: Vec::new(),
        };
        for (manifest, selection) in [(&changed, &response), (&offer, &widened), (&offer, &response)] {
            let (mut send, mut recv) = conn.open_bi().await.unwrap();
            write_team_wire_message(&mut send, manifest).await.unwrap();
            write_team_wire_message(&mut send, selection).await.unwrap();
            send.finish().unwrap();
            let reply = read_team_wire_message(&mut recv).await.unwrap().unwrap();
            if manifest == &offer && selection == &response {
                assert_eq!(reply, receipt);
            } else {
                assert!(matches!(reply, TeamWireMessage::TeamDispatchCancel { dispatch_id, .. } if dispatch_id == id));
            }
        }
        Some(committed)
    }).await.expect("control receipt delivery on the authenticated receiver link");
    assert!(guest.engine.list_pending_team_offers().is_empty());
    if case == RestartCase::CancelledOffline {
        // The sender persisted a grant, but the receiver never got the
        // payload. Its cancellation cannot reach the stopped sender.
        let granted = host.engine.storage().get_team_dispatch(id).unwrap().unwrap();
        assert_eq!(granted.status, TeamDispatchStatus::Streaming);
        assert_eq!(granted.accepted_items, 1);
        assert!(granted.expires_at_ms.is_none());
        guest.engine.cancel_team_dispatch(id).await.unwrap();
        assert_eq!(guest.engine.storage().get_team_dispatch(id).unwrap().unwrap().status,
                   TeamDispatchStatus::Cancelled);
        let (cfg, vault) = (host.config.clone(), host.vault.clone());
        drop(host);
        let host = restart_live_node(cfg, vault, host_addr).await;
        eventually("sender honours the durable cancellation on recovery", || async {
            let row = host.engine.storage().get_team_dispatch(id).unwrap().unwrap();
            assert_ne!(row.status, TeamDispatchStatus::Failed);
            row.status == TeamDispatchStatus::Cancelled
        }).await;
        assert!(host.engine.storage().list_all_queued_offline_dispatches(now_unix_ms())
            .unwrap().iter().all(|row| row.dispatch_id != id));
        assert!(guest.engine.list_team_inbox(Some(tid)).unwrap().is_empty());
        assert!(guest.engine.list_pending_team_offers().is_empty());
        host.shutdown();
        guest.shutdown();
        return;
    }
    if case == RestartCase::EditedMetadata {
        assert_eq!(guest.engine.storage().get_team_dispatch(id).unwrap().unwrap().status, TeamDispatchStatus::Failed);
        assert!(guest.engine.list_team_inbox(Some(tid)).unwrap().is_empty());
        guest.shutdown();
        return;
    }
    guest.shutdown();
    let host_cfg = host.config.clone();
    let host_vault = host.vault.clone();
    if matches!(case, RestartCase::DelayedReceipt | RestartCase::LegacyAckFirst) {
        // Keep the real receiver offline. Reproduce both possible orderings
        // between a legacy reply and a completion on a different stream.
        drop(host);
        let host = restart_live_node(host_cfg, host_vault, host_addr).await;
        timeout(Duration::from_secs(20), async {
            let (_transport, conn) = connect_team_wire_peer(&guest, &host, tid).await;
            confirm_team_reader(&conn, tid).await;
            let (mut reply, mut incoming) = conn.accept_bi().await.unwrap();
            assert_eq!(read_team_wire_message(&mut incoming).await.unwrap().as_ref(), Some(&offer));
            assert_eq!(read_team_wire_message(&mut incoming).await.unwrap().as_ref(), Some(&response));
            let aggregate = before_restart.as_ref().unwrap().aggregate_blake3.unwrap();
            let legacy_reply = TeamWireMessage::TeamDispatchOfferAck {
                dispatch_id: id, received_at_ms: now_unix_ms(),
            };
            if case == RestartCase::LegacyAckFirst {
                write_team_wire_message(&mut reply, &legacy_reply).await.unwrap();
                reply.finish().unwrap();
                eventually("sender processed the legacy ACK without resending", || async {
                    let row = host.engine.storage().get_team_dispatch(id).unwrap().unwrap();
                    assert_ne!(row.status, TeamDispatchStatus::Failed);
                    row.status == TeamDispatchStatus::QueuedOffline
                        && row.error_reason.as_deref() == Some("Awaiting delivery confirmation")
                }).await;
                // Cooldown belongs to the durable queue, independent of
                // active transfers. A late receipt must bypass it below.
                let now = host.engine.storage().get_team_dispatch(id).unwrap().unwrap().updated_at_ms;
                let due = |time| host.engine.storage().list_all_queued_offline_dispatches(time)
                    .unwrap().iter().any(|row| row.dispatch_id == id);
                assert!(!due(now));
                assert!(due(now + 30_000));
            }
            let (mut send, mut fin) = conn.open_bi().await.unwrap();
            write_team_wire_message(&mut send, &TeamWireMessage::TeamDispatchCompleteAck {
                dispatch_id: id,
                verified_items: vec![(1, items[1].content_hash)],
                aggregate_blake3: aggregate,
                ok: true,
                error: None,
            }).await.unwrap();
            send.finish().unwrap();
            assert!(fin.read_to_end(64).await.unwrap().is_empty());
            if case == RestartCase::DelayedReceipt {
                write_team_wire_message(&mut reply, &legacy_reply).await.unwrap();
                reply.finish().unwrap();
            }
            eventually("completion wins over legacy offer ACK", || async {
                let row = host.engine.storage().get_team_dispatch(id).unwrap().unwrap();
                assert_ne!(row.status, TeamDispatchStatus::Failed);
                row.status == TeamDispatchStatus::AcceptedVerified
                    && row.aggregate_blake3 == Some(aggregate)
                    && row.accepted_items == 1
            }).await;
            assert_eq!(guest.engine.list_team_inbox(Some(tid)).unwrap().len(), 1);
        }).await.expect("mixed-version receipt reconciliation");
        host.shutdown();
        return;
    }
    drop(guest);
    assert_eq!(
        host.engine
            .storage()
            .get_team_dispatch(id)
            .unwrap()
            .unwrap()
            .status,
        TeamDispatchStatus::Streaming
    );
    let mut guest = restart_live_node(guest_cfg.clone(), guest_vault.clone(), guest_addr).await;
    if file {
        // The restored consent has no live manifest yet. A resumed sender
        // must observe a reset and re-offer before it can send this blob.
        let (_transport, conn) = connect_team_wire_peer(&host, &guest, tid).await;
        confirm_team_reader(&conn, tid).await;
        let (mut send, mut recv) = conn.open_bi().await.unwrap();
        write_team_wire_message(&mut send, &TeamWireMessage::TeamDispatchStreamOpen {
            dispatch_id: id, item_index: 1, file_index: 0, start_offset: 0,
            blob_hash: items[1].blob_hash.unwrap(), expected_remaining_bytes: 128 * 1024,
        }).await.unwrap();
        send.finish().unwrap();
        assert!(matches!(timeout(Duration::from_secs(5), recv.read_to_end(64)).await.unwrap(),
            Err(quinn::ReadToEndError::Read(quinn::ReadError::Reset(_)))));
        conn.close(0u32.into(), b"reconnect real sender");
        // Make the original address discoverable after the temporary wire peer.
        guest.shutdown();
        drop(guest);
        drop(conn);
        drop(_transport);
        guest = restart_live_node(guest_cfg, guest_vault, guest_addr).await;
    }
    drop(host);
    let host = restart_live_node(host_cfg, host_vault, host_addr).await;
    eventually("sender recovers the original verified subset", || async {
        host.engine
            .list_recent_team_receipts(Some(tid))
            .iter()
            .flat_map(|b| &b.device_receipts)
            .any(|r| {
                r.dispatch_id == id
                    && r.status == TeamDispatchStatus::AcceptedVerified
                    && r.accepted_item_count == 1
                    && r.blake3_receipt.is_some()
            })
    })
    .await;
    let delivered = guest
        .engine
        .storage()
        .get_team_dispatch(id)
        .unwrap()
        .unwrap();
    if let Some(original) = before_restart {
        assert_eq!(original, delivered, "receipt replay must be read-only");
    }
    assert_eq!(
        host.engine
            .storage()
            .get_team_dispatch(id)
            .unwrap()
            .unwrap()
            .aggregate_blake3,
        delivered.aggregate_blake3
    );
    let ledger = host.engine.storage().list_dispatch_items(id).unwrap();
    assert_eq!(
        host.engine.storage().get_team_dispatch(id).unwrap().unwrap().transferred_bytes,
        items[1].total_size_bytes,
    );
    assert_eq!(ledger[0].decision, TeamDispatchItemDecision::Skipped);
    assert_eq!(ledger[1].verified_blake3, Some(items[1].content_hash));
    assert!(guest.engine.list_pending_team_offers().is_empty());
    let inbox = guest.engine.list_team_inbox(Some(tid)).unwrap();
    assert_eq!(inbox.len(), 1);
    assert_eq!(inbox[0].items.len(), 1);
    assert_eq!(inbox[0].items[0].row.team_item_id, selected);
    host.shutdown();
    guest.shutdown();
}
