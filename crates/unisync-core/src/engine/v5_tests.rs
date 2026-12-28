//! End-to-end runtime & security tests for UniSync Aether v5.1:
//! - Personal/Team QUIC firewall & Team Inbox quarantine
//! - Team Circle lifecycle (Room Code SPAKE2, QR invite, rate limit, revocation, leave/dissolve)
//! - Team Nearby Host Approval join (matching TLS EKM SAS + 4-tile visual motif, reject & approve)
//! - 6-layer Sensitive Item Shield, selective dispatch, consent guard, capability-gated blob pulls,
//!   idempotent promotion, and auto-accept sensitive-item invariant
//! - Team mDNS stealth/join-policy/blinded `ptag` rotation
//! - UniSync Spaces capture routing, Work-Only sync firewall, Bridge Once TTL, and Work-Safe mode
//! - Quick Shelf Device Tabs deterministic color assignment, ranking, archived devices, and unread counts

use super::*;
use crate::spaces::{SpaceRoutingRule, SpaceRuleMatchKind};
use crate::storage::{SearchFilter, ShelfSearchFilter, SortOrder};
use crate::team_storage::TeamDispatchStatus;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::Path;
use std::time::Duration;
use tempfile::tempdir;
use unisync_protocol::{
    PairingMode, PlatformKind, SpaceId, TeamAutoAcceptPolicy, TeamJoinPolicy, TeamTtlMode,
};

fn loopback_config(dir: &Path, name: &str) -> EngineConfig {
    let mut cfg = EngineConfig::default_for(dir.to_path_buf(), name.to_string(), PlatformKind::Linux);
    cfg.bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
    cfg.enable_mdns = false;
    cfg.enable_iroh = false;
    cfg
}

fn test_probe(app_id: Option<&str>, app_name: Option<&str>) -> ClipboardProbe {
    ClipboardProbe {
        source_app_id: app_id.map(ToString::to_string),
        source_app_name: app_name.map(ToString::to_string),
        ..Default::default()
    }
}

#[tokio::test]
async fn personal_mail_codes_never_follow_the_foreground_work_filter() {
    let dir = tempdir().unwrap();
    let engine = UniSyncEngine::start(loopback_config(dir.path(), "Mail fixture")).await.unwrap();
    let mut cfg = engine.otp_config();
    cfg.enabled = true;
    engine.set_otp_config(cfg).unwrap();
    let input = OtpCaptureInput {
        raw_text: "Your verification code is 651927".into(),
        title: None,
        sender: None,
        app_id: None,
        app_name: None,
        channel: OtpChannel::Imap,
        received_at_ms: now_unix_ms(),
    };
    engine.set_work_safe(true).unwrap();
    for channel in [OtpChannel::Imap, OtpChannel::Sms, OtpChannel::Notification, OtpChannel::Shortcut, OtpChannel::Email] {
        assert!(engine.capture_otp(OtpCaptureInput { channel, ..input.clone() }).await.unwrap().is_none());
    }
    engine.set_work_safe(false).unwrap();
    let item = engine.capture_otp(input).await.unwrap().expect("mail code");
    assert_eq!(engine.get_item_space_info(item.id).unwrap().space_id, SpaceId::Personal);
    assert!(!engine.item_in_active_space(item.id).unwrap());
    engine.shutdown();
}

pub(super) async fn pair_personal_engines(host: &Arc<UniSyncEngine>, joiner: &Arc<UniSyncEngine>) {
    let offer = host
        .start_pairing_acceptor(PairingMode::Pin6, 60)
        .expect("start personal pairing acceptor");
    let pin = offer.pin6.expect("pin6 present");
    joiner
        .pair_with_pin(host.local_quic_addr(), &pin)
        .await
        .expect("joiner pair_with_pin");
    joiner
        .connect_peer_quic(host.device_id(), host.local_quic_addr())
        .await
        .expect("connect personal peer quic");

    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let h_peers = host.connected_peers().await;
            let j_peers = joiner.connected_peers().await;
            if h_peers.iter().any(|(id, _)| *id == joiner.device_id())
                && j_peers.iter().any(|(id, _)| *id == host.device_id())
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("both personal engines should establish bidirectional link");
}

async fn wait_for_condition<F, Fut>(timeout_dur: Duration, mut pred: F)
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    tokio::time::timeout(timeout_dur, async {
        loop {
            if pred().await {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("timed out waiting for expected runtime condition");
}

// Reproduce builds that persisted a replacement solo circle without
// separating the Teams signer shared by the two personal devices.
async fn legacy_solo_reset(host: &Arc<UniSyncEngine>, guest: &Arc<UniSyncEngine>) {
    pair_personal_engines(host, guest).await;
    host.set_user_display_name("Former owner".into()).await.unwrap();
    wait_for_condition(Duration::from_secs(5), || async {
        host.user_identity().user_id == guest.user_identity().user_id
    }).await;
    let solo = crate::circle::CircleManager::create(&guest.identity, guest.local_profile()).unwrap();
    {
        let mut guard = guest.circle.write().unwrap();
        guest.storage.save_circle_snapshot(solo.snapshot()).unwrap();
        *guard = Some(solo);
    }
}

#[tokio::test]
async fn legacy_solo_repairs_before_sharing_with_a_new_personal_device() {
    let (a, b, c) = (tempdir().unwrap(), tempdir().unwrap(), tempdir().unwrap());
    let other = UniSyncEngine::start(loopback_config(c.path(), "New personal device")).await.unwrap();
    let host = UniSyncEngine::start(loopback_config(a.path(), "Former owner")).await.unwrap();
    let guest = UniSyncEngine::start(loopback_config(b.path(), "Legacy guest")).await.unwrap();
    legacy_solo_reset(&host, &guest).await;
    let original = host.user_identity().user_id;
    host.shutdown();
    pair_personal_engines(&guest, &other).await;
    wait_for_condition(Duration::from_secs(5), || async {
        other.user_identity().user_id == guest.user_identity().user_id
    }).await;
    assert_ne!(other.user_identity().user_id, original);
    other.shutdown();
    guest.shutdown();
}

#[tokio::test]
async fn separated_profile_survives_device_rename_space_change_and_restart() {
    let (a, b) = (tempdir().unwrap(), tempdir().unwrap());
    let host = UniSyncEngine::start(loopback_config(a.path(), "Original host")).await.unwrap();
    let guest = UniSyncEngine::start(loopback_config(b.path(), "Guest")).await.unwrap();
    pair_personal_engines(&host, &guest).await;
    host.revoke_device(guest.device_id(), "Remove").await.unwrap();
    wait_for_condition(Duration::from_secs(5), || async { guest.active_members().len() == 1 }).await;
    guest.set_user_display_name("Custom profile".into()).await.unwrap();
    let distinct = guest.user_identity().user_id;
    guest.try_update_device_name("New Mac name".into()).unwrap();
    guest.set_device_space_role(guest.device_id(), DeviceSpaceRole::Work).await.unwrap();
    guest.shutdown();
    drop(guest);
    let guest = UniSyncEngine::start(loopback_config(b.path(), "Renamed again")).await.unwrap();
    guest.create_team_circle(CreateTeamCircleParams::default()).unwrap();
    assert_eq!(distinct, guest.user_identity().user_id);
    assert_eq!(guest.user_identity().display_name, "Custom profile");
    host.shutdown();
    guest.shutdown();
}

fn discover_team_host(source: &UniSyncEngine, target: &UniSyncEngine) {
    use crate::network::{DiscoveredPeer, DiscoveryUpdate};
    use unisync_protocol::EndpointAddr;
    let addr = target.local_quic_addr();
    source.observe(DiscoveryUpdate::Resolved(DiscoveredPeer {
        device_id: target.device_id(), device_name: target.local_profile().device_name,
        platform: PlatformKind::MacOs, iroh_node_id: None,
        endpoints: vec![EndpointAddr {
            ip: addr.ip().to_string(), port: addr.port(), prefix_len: 8,
            tier: TransportTier::Lan, interface_name: None, last_seen_ms: now_unix_ms(),
        }],
        protocol_version: PROTOCOL_VERSION, supports_nearby_pairing: true,
    }));
}

#[tokio::test]
async fn device_selection_creates_a_first_circle_and_tracks_the_exact_join() {
    let dir = tempdir().unwrap();
    let start = |name: &str| UniSyncEngine::start(loopback_config(&dir.path().join(name), name));
    let host = start("Phone A").await.unwrap();
    let guest = start("Phone B").await.unwrap();
    discover_team_host(&guest, &host);
    let candidate = guest.nearby_team_hosts().pop().unwrap();
    let request = guest.ask_to_join_team(candidate.device_id).await.unwrap();
    let incoming = host.pending_team_nearby_joins().pop().unwrap();
    assert_eq!(request.verification_code, incoming.verification_code);
    assert!(guest.last_joined_team_request().is_none());
    let tid = host.create_circle_for_team_join(incoming.request_id, "Studio".into()).await.unwrap();
    assert_eq!(guest.last_joined_team_request(), Some((request.request_id, tid)));
    assert_eq!(guest.active_members().len(), 1);
    assert_eq!(host.active_members().len(), 1);
    // mDNS is disabled in this fixture. Model a fresh scan for the second join.
    discover_team_host(&guest, &host);
    let another = guest.ask_to_join_team(candidate.device_id).await.unwrap();
    let incoming = host.pending_team_nearby_joins().pop().unwrap();
    assert!(host.approve_team_join_in(incoming.request_id, tid).await.is_err());
    let second = host.create_circle_for_team_join(incoming.request_id, "Second".into()).await.unwrap();
    assert_ne!(second, tid);
    assert_eq!(guest.last_joined_team_request(), Some((another.request_id, second)));
    assert_eq!(guest.list_team_circles().unwrap().len(), 2);
    guest.shutdown();
    host.shutdown();
}

#[tokio::test]
async fn legacy_solo_can_host_its_former_owner_without_personal_sync() {
    let (a, b) = (tempdir().unwrap(), tempdir().unwrap());
    let host = UniSyncEngine::start(loopback_config(a.path(), "Previous host")).await.unwrap();
    let guest = UniSyncEngine::start(loopback_config(b.path(), "Legacy guest")).await.unwrap();
    legacy_solo_reset(&host, &guest).await;
    discover_team_host(&host, &guest);
    let request = host.ask_to_join_team(guest.device_id()).await.unwrap();
    let incoming = guest.pending_team_nearby_joins().pop().unwrap();
    assert_eq!(request.peer_device_id, guest.device_id());
    assert_eq!(incoming.peer_device_id, host.device_id());
    assert_eq!(request.verification_code, incoming.verification_code);
    let tid = guest.create_circle_for_team_join(incoming.request_id, "Together".into()).await.unwrap();
    let joined = host.list_team_circles().unwrap().pop().unwrap();
    assert_eq!(tid, joined.team_circle_id);
    assert_eq!(joined.local_role, unisync_protocol::TeamRole::Member);
    assert_eq!(guest.active_members().len(), 1);
    assert_ne!(host.user_identity().user_id, guest.user_identity().user_id);
    host.shutdown();
    guest.shutdown();
}

#[tokio::test]
async fn a_confirmed_cancellation_cannot_become_an_existing_circle_admission() {
    let dir = tempdir().unwrap();
    let start = |name: &str| UniSyncEngine::start(loopback_config(&dir.path().join(name), name));
    let host = start("Host").await.unwrap();
    let guest = start("Guest").await.unwrap();
    let tid = host.create_team_circle(CreateTeamCircleParams::default()).unwrap().team_circle_id;
    let request = guest.request_team_nearby_join(tid, Some(host.local_quic_addr())).await.unwrap();
    let incoming = host.pending_team_nearby_joins().pop().unwrap();
    // Queue both responses on this runtime turn, before the network tasks run.
    let (approval, cancel) = tokio::join!(
        biased;
        host.approve_team_join_in(incoming.request_id, tid),
        async { guest.respond_team_nearby_join(request.request_id, false) },
    );
    assert!(cancel.is_ok());
    assert!(approval.is_err());
    assert!(guest.list_team_circles().unwrap().is_empty());
    assert_eq!(host.list_team_circles().unwrap()[0].members.len(), 1);
    guest.shutdown();
    host.shutdown();
}

#[tokio::test]
async fn changed_guest_signer_during_approval_leaves_no_provisional_circle() {
    let dir = tempdir().unwrap();
    let start = |name: &str| UniSyncEngine::start(loopback_config(&dir.path().join(name), name));
    let host = start("Host").await.unwrap();
    let guest = start("Guest").await.unwrap();
    let owner = start("Owner").await.unwrap();
    pair_personal_engines(&owner, &guest).await;
    discover_team_host(&guest, &host);
    guest.ask_to_join_team(host.device_id()).await.unwrap();
    let incoming = host.pending_team_nearby_joins().pop().unwrap();
    owner.revoke_device(guest.device_id(), "Remove").await.unwrap();
    wait_for_condition(Duration::from_secs(5), || async { guest.active_members().len() == 1 }).await;
    assert_ne!(guest.user_identity().user_id, incoming.user_id);
    assert!(host.create_circle_for_team_join(incoming.request_id, "Interrupted".into()).await.is_err());
    assert!(host.list_team_circles().unwrap().is_empty());
    assert!(host.team_circles_registry().read().unwrap().is_empty());
    assert!(guest.list_team_circles().unwrap().is_empty());
    guest.shutdown();
    host.shutdown();
    owner.shutdown();
}

#[tokio::test]
async fn cohost_can_approve_own_personal_companion() {
    use unisync_protocol::TeamRole;
    let dir = tempdir().unwrap();
    let start = |name: &str| UniSyncEngine::start(loopback_config(&dir.path().join(name), name));
    let owner = start("Owner").await.unwrap();
    let cohost = start("CoHost").await.unwrap();
    let phone = start("Phone").await.unwrap();
    pair_personal_engines(&cohost, &phone).await;
    wait_for_condition(Duration::from_secs(5), || async {
        cohost.user_identity().user_id == phone.user_identity().user_id
    }).await;
    let team = owner.create_team_circle(CreateTeamCircleParams::default()).unwrap();
    let tid = team.team_circle_id;
    cohost.join_team_circle_room_code(tid, owner.local_quic_addr(), &team.room_code.unwrap()).await.unwrap();
    let promoted = {
        let mut reg = owner.team_circles.write().unwrap();
        let mgr = reg.get_mut(&tid).unwrap();
        mgr.set_role(&owner.identity, cohost.user_identity().user_id, TeamRole::CoHost, now_unix_ms()).unwrap();
        mgr.clone()
    };
    cohost.team_circles.write().unwrap().insert(promoted);
    phone.request_team_nearby_join(tid, Some(cohost.local_quic_addr())).await.unwrap();
    let prompt = cohost.pending_team_nearby_joins().pop().unwrap();
    cohost.respond_team_nearby_join(prompt.request_id, true).unwrap();
    wait_for_condition(Duration::from_secs(6), || async {
        phone.list_team_circles().unwrap().iter().any(|c| c.team_circle_id == tid && c.local_role == TeamRole::CoHost)
    }).await;
    assert_eq!(phone.active_members().len(), 2);
    owner.shutdown();
    cohost.shutdown();
    phone.shutdown();
}

#[tokio::test]
async fn a_retained_membership_keeps_its_signer_private_until_the_last_circle_closes() {
    let dir = tempdir().unwrap();
    let start = |name: &str| UniSyncEngine::start(loopback_config(&dir.path().join(name), name));
    let other = start("Another device").await.unwrap();
    let host = start("Host").await.unwrap();
    let guest = start("Guest").await.unwrap();
    pair_personal_engines(&host, &guest).await;
    wait_for_condition(Duration::from_secs(5), || async {
        host.user_identity().user_id == guest.user_identity().user_id
    }).await;
    let shared = guest.user_identity().user_id;
    let active = guest.create_team_circle(CreateTeamCircleParams::default()).unwrap();
    host.revoke_device(guest.device_id(), "Separate").await.unwrap();
    wait_for_condition(Duration::from_secs(5), || async { guest.active_members().len() == 1 }).await;
    let other_user = other.user_identity().user_id;
    pair_personal_engines(&guest, &other).await;
    guest.set_user_display_name("Retained profile".into()).await.unwrap();
    let marker = guest.capture_manual_text("Sync barrier".into(), None, None, &test_probe(None, None))
        .await.unwrap().unwrap();
    wait_for_condition(Duration::from_secs(5), || async {
        other.storage.get_item(marker.id).unwrap().is_some()
    }).await;
    assert_eq!(guest.user_identity().user_id, shared);
    assert_eq!(other.user_identity().user_id, other_user);
    guest.leave_team_circle(active.team_circle_id, true).await.unwrap();
    assert_ne!(guest.user_identity().user_id, shared);
    guest.shutdown();
    other.shutdown();
    host.shutdown();
}

#[tokio::test]
async fn old_solo_installation_can_join_as_a_separate_person() {
    check_legacy_solo(false).await;
}

#[tokio::test]
async fn old_solo_installation_creating_first_keeps_its_new_identity() {
    check_legacy_solo(true).await;
}

async fn check_legacy_solo(create_first: bool) {
    let (a, b) = (tempdir().unwrap(), tempdir().unwrap());
    let host = UniSyncEngine::start(loopback_config(a.path(), "Host")).await.unwrap();
    let guest = UniSyncEngine::start(loopback_config(b.path(), "Guest")).await.unwrap();
    pair_personal_engines(&host, &guest).await;
    host.set_user_display_name("Owner".into()).await.unwrap();
    wait_for_condition(Duration::from_secs(5), || async {
        host.user_identity().user_id == guest.user_identity().user_id
    }).await;
    // Simulate an old self-revocation with a profile timestamp newer than the solo
    // epoch, as after an edit on the previous version or remote clock skew.
    let solo = crate::circle::CircleManager::create(&guest.identity, guest.local_profile()).unwrap();
    tokio::time::sleep(Duration::from_millis(25)).await;
    guest.set_user_display_name("Renamed".into()).await.unwrap();
    {
        let mut guard = guest.circle.write().unwrap();
        guest.storage.save_circle_snapshot(solo.snapshot()).unwrap();
        *guard = Some(solo);
    }
    if create_first {
        let mine = guest.create_team_circle(CreateTeamCircleParams {
            name: "Mine".into(), ..Default::default()
        }).unwrap();
        let distinct = guest.user_identity().user_id;
        assert_ne!(distinct, host.user_identity().user_id);
        guest.leave_team_circle(mine.team_circle_id, true).await.unwrap();
        guest.set_user_display_name("Guest name".into()).await.unwrap();
        assert_eq!(guest.user_identity().user_id, distinct);
    }
    let team = host.create_team_circle(CreateTeamCircleParams {
        name: "Shared".into(), ..Default::default()
    }).unwrap();
    let joined = guest.join_team_circle_room_code(team.team_circle_id, host.local_quic_addr(), &team.room_code.unwrap())
        .await.unwrap();
    assert_eq!(joined.members.len(), 2);
    assert_eq!(joined.local_role, unisync_protocol::TeamRole::Member);
    assert_ne!(guest.user_identity().user_id, host.user_identity().user_id);
    if create_first {
        assert_eq!(guest.user_identity().display_name, "Guest name");
    }
    host.shutdown();
    guest.shutdown();
}

#[tokio::test]
async fn personal_revocation_then_team_join_keeps_history_private_and_delivers() {
    let (a, b) = (tempdir().unwrap(), tempdir().unwrap());
    let host = UniSyncEngine::start(loopback_config(a.path(), "Host")).await.unwrap();
    let guest = UniSyncEngine::start(loopback_config(b.path(), "Guest")).await.unwrap();
    // Make the two personal devices converge on the owner's existing identity.
    pair_personal_engines(&host, &guest).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    host.set_user_display_name("Owner".into()).await.unwrap();
    wait_for_condition(Duration::from_secs(5), || async {
        host.user_identity().user_id == guest.user_identity().user_id
    }).await;
    let draft_path = a.path().join("draft.txt");
    std::fs::write(&draft_path, b"local draft").unwrap();
    let draft = host.stage_team_file(draft_path.clone()).await.unwrap().unwrap();
    let again = host.stage_team_file(draft_path).await.unwrap().unwrap();
    assert_ne!(draft.id, again.id);
    assert!(host.storage.item_replication_scope(draft.id).unwrap().is_none());
    let probe = test_probe(None, None);
    let earlier = host.capture_manual_text("before revocation".into(), None, None, &probe).await.unwrap().unwrap();
    wait_for_condition(Duration::from_secs(5), || async {
        guest.storage.get_item(earlier.id).unwrap().is_some()
    }).await;
    assert!(guest.storage.get_item(draft.id).unwrap().is_none());
    assert!(guest.storage.get_item(again.id).unwrap().is_none());
    host.revoke_device(guest.device_id(), "Separate users").await.unwrap();
    wait_for_condition(Duration::from_secs(5), || async {
        guest.active_members().len() == 1
    }).await;
    let team = host.create_team_circle(CreateTeamCircleParams {
        name: "Shared".into(), ..Default::default()
    }).unwrap();
    let tid = team.team_circle_id;
    let joined = guest.join_team_circle_room_code(tid, host.local_quic_addr(), &team.room_code.unwrap())
        .await.unwrap();
    assert_eq!(joined.members.len(), 2, "a former personal device must not inherit the host role");
    assert_eq!(joined.local_role, unisync_protocol::TeamRole::Member);
    let private = host.capture_manual_text("stays private".into(), None, None, &probe).await.unwrap().unwrap();
    let clip = host.capture_manual_text("selected text".into(), None, None, &probe).await.unwrap().unwrap();
    let path = a.path().join("report.txt");
    std::fs::write(&path, b"synthetic attachment").unwrap();
    let file = host.stage_team_file(path).await.unwrap().unwrap();
    let receipt = host.dispatch_team_batch(TeamDispatchPlan {
        team_circle_id: tid, ttl_secs: 600,
        routes: vec![TeamDispatchRoute {
            recipient_user_id: guest.user_identity().user_id,
            recipient_device_ids: vec![guest.device_id()],
            item_ids: vec![clip.id, file.id], note: None, overridden_secret_item_ids: vec![],
        }],
    }).await.unwrap();
    let id = receipt.device_receipts[0].dispatch_id;
    wait_for_condition(Duration::from_secs(5), || async {
        guest.list_pending_team_offers().iter().any(|o| o.dispatch_id == id)
    }).await;
    assert_eq!(guest.unread_team_deliveries().unwrap(), 0);
    guest.respond_team_offer(id, TeamOfferAction::AcceptAll, None, false).await.unwrap();
    wait_for_condition(Duration::from_secs(8), || async {
        guest.unread_team_deliveries().unwrap() > 0
            && host.storage.get_team_dispatch(id).unwrap().is_some_and(|r| r.status == TeamDispatchStatus::AcceptedVerified)
    }).await;
    let inbox = guest.list_team_inbox(Some(tid)).unwrap();
    assert_eq!(inbox.len(), 1);
    assert_eq!(inbox[0].items.len(), 2);
    assert!(inbox[0].items.iter().any(|item| item.row.title_preview == "selected text"));
    let received = inbox[0].items.iter().find(|item| item.row.primary_type == PasteType::File).unwrap();
    assert!(received.row.saved_file_dir.is_none());
    let copies = tempfile::tempdir().unwrap();
    for name in ["report.txt", "report (2).txt"] {
        let saved = guest.save_team_item_files(received.row.team_item_id, copies.path()).unwrap();
        assert_eq!(saved, [copies.path().join(name)]);
        assert_eq!(std::fs::read(&saved[0]).unwrap(), b"synthetic attachment");
    }
    let hash = *blake3::hash(b"synthetic attachment").as_bytes();
    assert_eq!(guest.get_team_inbox_blob(&hash).unwrap().unwrap(), b"synthetic attachment");
    assert!(!guest.blob_store().has_blob(&hash));
    for item in [private, clip, file] {
        assert!(guest.storage.get_item(item.id).unwrap().is_none());
    }
    assert_eq!(host.active_members().len(), 1);
    assert_eq!(guest.active_members().len(), 1);
    host.shutdown();
    guest.shutdown();
}

#[tokio::test]
async fn personal_team_firewall_blocks_cross_domain_and_isolates_inbox() {
    let d_alice = tempdir().unwrap();
    let d_alice_lap = tempdir().unwrap();
    let d_bob = tempdir().unwrap();

    let alice = UniSyncEngine::start(loopback_config(d_alice.path(), "AliceDesktop"))
        .await
        .unwrap();
    let alice_lap = UniSyncEngine::start(loopback_config(d_alice_lap.path(), "AliceLaptop"))
        .await
        .unwrap();
    let bob = UniSyncEngine::start(loopback_config(d_bob.path(), "BobWorkstation"))
        .await
        .unwrap();

    // 1. Pair Alice <-> AliceLaptop on Personal Circle.
    pair_personal_engines(&alice, &alice_lap).await;

    // 2. Create two Team Circles on Alice and have Bob join BOTH via 6-digit Room Code.
    let circle_a = alice
        .create_team_circle(CreateTeamCircleParams {
            name: "Design Sprint A".into(),
            ..Default::default()
        })
        .unwrap();
    let code_a = circle_a.room_code.clone().unwrap();
    bob.join_team_circle_room_code(circle_a.team_circle_id, alice.local_quic_addr(), &code_a)
        .await
        .unwrap();

    let circle_b = alice
        .create_team_circle(CreateTeamCircleParams {
            name: "Design Sprint B".into(),
            ..Default::default()
        })
        .unwrap();
    let code_b = circle_b.room_code.clone().unwrap();
    bob.join_team_circle_room_code(circle_b.team_circle_id, alice.local_quic_addr(), &code_b)
        .await
        .unwrap();

    // 3. Firewall check A: Team-only peer (Bob) dialing Alice on Personal `/unisync/sync/1`
    // MUST be rejected immediately with QUIC_ERR_UNTRUSTED_PERSONAL_PEER (4001).
    let bob_personal_attempt = bob
        .quic
        .connect_trusted_peer(alice.local_quic_addr(), alice.identity.ed25519_public_bytes())
        .await;
    if let Ok(conn) = bob_personal_attempt {
        let closed = tokio::time::timeout(Duration::from_secs(3), conn.closed())
            .await
            .expect("Alice must close untrusted personal connection from Team peer");
        assert!(
            matches!(
                closed,
                quinn::ConnectionError::ApplicationClosed(ref frame)
                    if frame.error_code.into_inner()
                        == u64::from(crate::network::QUIC_ERR_UNTRUSTED_PERSONAL_PEER)
            ),
            "expected QUIC_ERR_UNTRUSTED_PERSONAL_PEER (4001), got: {closed:?}"
        );
    }
    assert!(
        !alice
            .connected_peers()
            .await
            .iter()
            .any(|(id, _)| *id == bob.device_id()),
        "Team-only peer must NEVER enter Personal connected_peers"
    );

    // 4. Firewall check B: Personal-only peer (AliceLaptop) dialing Alice on `/unisync/team/1`
    // MUST be rejected immediately with QUIC_ERR_UNTRUSTED_TEAM_PEER (4003).
    let lap_team_attempt = alice_lap
        .quic
        .connect_team_peer(
            alice.local_quic_addr(),
            circle_a.team_circle_id,
            alice.identity.ed25519_public_bytes(),
        )
        .await;
    if let Ok(conn) = lap_team_attempt {
        let closed = tokio::time::timeout(Duration::from_secs(3), conn.closed())
            .await
            .expect("Alice must close untrusted team connection from Personal-only peer");
        assert!(
            matches!(
                closed,
                quinn::ConnectionError::ApplicationClosed(ref frame)
                    if frame.error_code.into_inner()
                        == u64::from(crate::network::QUIC_ERR_UNTRUSTED_TEAM_PEER)
            ),
            "expected QUIC_ERR_UNTRUSTED_TEAM_PEER (4003), got: {closed:?}"
        );
    }

    // 5. Firewall check C: Revoke Bob from Circle A only -> Circle A fails, Circle B stays authorized!
    let bob_user_id = bob.user_identity().user_id;
    alice
        .revoke_team_member(circle_a.team_circle_id, bob_user_id, None, None)
        .await
        .unwrap();
    {
        let reg = alice.team_circles_registry();
        let guard = reg.read().unwrap();
        assert_eq!(
            guard.verify_peer_for_circle(
                circle_a.team_circle_id,
                &bob.identity.ed25519_public_bytes()
            ),
            None,
            "Bob must be unauthorized on revoked Circle A"
        );
        assert_eq!(
            guard.verify_peer_for_circle(
                circle_b.team_circle_id,
                &bob.identity.ed25519_public_bytes()
            ),
            Some(bob.device_id()),
            "Bob must remain authorized on Circle B"
        );
    }

    // 6. Firewall check D: Bob dispatches a clip on Circle B -> Alice accepts -> strictly quarantined!
    let bob_clip = bob
        .capture_manual_text(
            "TEAM_QUARANTINE_CANARY_9911".into(),
            None,
            None,
            &test_probe(None, None),
        )
        .await
        .unwrap()
        .unwrap();

    let mut alice_events = alice.subscribe();
    let alice_uid = alice.user_identity().user_id;
    let receipt = bob
        .dispatch_team_batch(TeamDispatchPlan {
            team_circle_id: circle_b.team_circle_id,
            ttl_secs: 600,
            routes: vec![TeamDispatchRoute {
                recipient_user_id: alice_uid,
                recipient_device_ids: vec![alice.device_id()],
                item_ids: vec![bob_clip.id],
                note: None,
                overridden_secret_item_ids: Vec::new(),
            }],
        })
        .await
        .unwrap();
    assert_eq!(receipt.device_receipts.len(), 1);

    let offer = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(EngineEvent::TeamOfferArrived(snap)) = alice_events.recv().await {
                return snap;
            }
        }
    })
    .await
    .expect("Alice must receive TeamOfferArrived");

    // Simulate a lost offer ACK. Retransmitting the original manifest must
    // acknowledge the same pending decision without creating a second offer.
    use crate::network::{read_team_wire_message, write_team_wire_message};
    use unisync_protocol::TeamWireMessage;
    let id = offer.dispatch_id;
    let row = bob.storage().get_team_dispatch(id).unwrap().unwrap();
    let original = TeamWireMessage::TeamDispatchOffer {
        team_circle_id: row.team_circle_id,
        dispatch_id: id,
        sender_user_id: row.sender_user_id,
        sender_user_name: row.sender_user_name,
        sender_device_id: row.sender_device_id,
        sender_device_name: row.sender_device_name,
        items: bob
            .storage()
            .list_dispatch_items(id)
            .unwrap()
            .into_iter()
            .map(|item| item.summary)
            .collect(),
        total_bytes: row.total_bytes,
        note: row.note,
        expires_at_ms: row.expires_at_ms,
        created_at_ms: row.created_at_ms,
    };
    let conn = bob
        .ensure_team_connected(alice.device_id(), row.team_circle_id)
        .await
        .unwrap();
    let resend = |message: TeamWireMessage| {
        let conn = conn.clone();
        async move {
            tokio::time::timeout(Duration::from_secs(5), async {
                let (mut send, mut recv) = conn.open_bi().await.unwrap();
                write_team_wire_message(&mut send, &message).await.unwrap();
                send.finish().unwrap();
                read_team_wire_message(&mut recv).await.unwrap().unwrap()
            })
            .await
            .unwrap()
        }
    };
    assert!(matches!(resend(original.clone()).await,
        TeamWireMessage::TeamDispatchOfferAck { dispatch_id, .. } if dispatch_id == id));
    let mut changed = original.clone();
    if let TeamWireMessage::TeamDispatchOffer { items, .. } = &mut changed {
        items[0].content_hash[0] ^= 1;
    }
    assert!(matches!(resend(changed).await,
        TeamWireMessage::TeamDispatchCancel { dispatch_id, .. } if dispatch_id == id));
    assert_eq!(alice.list_pending_team_offers().len(), 1);

    alice
        .respond_team_offer(offer.dispatch_id, TeamOfferAction::AcceptAll, None, false)
        .await
        .unwrap();

    wait_for_condition(Duration::from_secs(5), || {
        let alice = alice.clone();
        async move {
            !alice
                .list_team_inbox(Some(circle_b.team_circle_id))
                .unwrap()
                .is_empty()
        }
    })
    .await;

    assert!(matches!(resend(original).await,
        TeamWireMessage::TeamDispatchCancel { dispatch_id, .. } if dispatch_id == id));
    assert!(alice.list_pending_team_offers().is_empty());
    let personal_hits = alice
        .search_extended(&ShelfSearchFilter {
            query: Some("TEAM_QUARANTINE_CANARY_9911".into()),
            limit: 20,
            ..Default::default()
        })
        .unwrap();
    assert!(
        personal_hits.is_empty(),
        "Team Inbox item MUST NEVER leak into Personal clipboard search_extended"
    );
    let visible_personal = alice
        .search(&SearchFilter {
            limit: 50,
            ..Default::default()
        })
        .unwrap();
    assert!(
        !visible_personal
            .iter()
            .any(|r| r.plain_text_preview().as_deref() == Some("TEAM_QUARANTINE_CANARY_9911")),
        "Team Inbox item MUST NEVER appear in Personal search"
    );

    alice.shutdown();
    alice_lap.shutdown();
    bob.shutdown();
}

#[tokio::test]
async fn team_circle_lifecycle_qr_rate_limit_and_leave_cleanup() {
    let d_host = tempdir().unwrap();
    let d_joiner1 = tempdir().unwrap();
    let d_joiner2 = tempdir().unwrap();

    let host = UniSyncEngine::start(loopback_config(d_host.path(), "HostNode"))
        .await
        .unwrap();
    let joiner1 = UniSyncEngine::start(loopback_config(d_joiner1.path(), "JoinerQR"))
        .await
        .unwrap();
    let joiner2 = UniSyncEngine::start(loopback_config(d_joiner2.path(), "JoinerBrute"))
        .await
        .unwrap();

    let created = host
        .create_team_circle(CreateTeamCircleParams {
            name: "Backend Crew".into(),
            monogram: Some("BC".into()),
            ttl_mode: TeamTtlMode::EphemeralSession,
            join_policy: TeamJoinPolicy::CodeAndNearby,
            lan_only: true,
            allow_mesh_vpn: false,
            stealth_mdns: false,
        })
        .unwrap();
    let qr_uri = created.qr_uri.clone().expect("active QR URI");
    let old_code = created.room_code.clone().expect("active room code");

    // 1. Joiner1 joins via `unisync://team/v1/...` QR invite!
    let joined_view = joiner1.join_team_circle_code(&qr_uri).await.unwrap();
    assert_eq!(joined_view.team_circle_id, created.team_circle_id);
    assert_eq!(joined_view.name, "Backend Crew");

    // 2. Joiner2 fails 3 wrong room code attempts, then 4th attempt is rate-limited.
    let wrong_code = if old_code == "000000" { "999999" } else { "000000" };
    for _ in 0..3 {
        let err = joiner2
            .join_team_circle_room_code(
                created.team_circle_id,
                host.local_quic_addr(),
                wrong_code,
            )
            .await
            .expect_err("wrong room code must fail");
        assert!(!err.to_string().is_empty());
    }
    let fourth = joiner2
        .join_team_circle_room_code(
            created.team_circle_id,
            host.local_quic_addr(),
            &old_code,
        )
        .await
        .expect_err("4th attempt after 3 failures must be rate-limited even with real code");
    assert!(
        fourth.to_string().to_lowercase().contains("rate")
            || fourth.to_string().to_lowercase().contains("limit")
            || fourth.to_string().to_lowercase().contains("lock"),
        "expected rate-limit error, got: {fourth}"
    );

    // 3. Rotate join credentials produces a fresh room code & QR URI.
    let (rotated_code, rotated_qr) = host
        .rotate_team_join_credentials(created.team_circle_id, 3600)
        .unwrap();
    assert_eq!(rotated_code.len(), 6);
    assert_ne!(rotated_qr, qr_uri);

    // 4. Host sends two items to Joiner1; Joiner1 promotes one, leaves the circle ->
    // unpromoted item is wiped, promoted Personal item survives!
    let c1 = host
        .capture_manual_text("PROMOTE_ME_SURVIVOR".into(), None, None, &test_probe(None, None))
        .await
        .unwrap()
        .unwrap();
    let c2 = host
        .capture_manual_text("WIPE_ME_UNPROMOTED".into(), None, None, &test_probe(None, None))
        .await
        .unwrap()
        .unwrap();
    let mut j1_events = joiner1.subscribe();
    host.dispatch_team_batch(TeamDispatchPlan {
        team_circle_id: created.team_circle_id,
        ttl_secs: 600,
        routes: vec![TeamDispatchRoute {
            recipient_user_id: joiner1.user_identity().user_id,
            recipient_device_ids: vec![joiner1.device_id()],
            item_ids: vec![c1.id, c2.id],
            note: None,
            overridden_secret_item_ids: Vec::new(),
        }],
    })
    .await
    .unwrap();

    let offer = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(EngineEvent::TeamOfferArrived(snap)) = j1_events.recv().await {
                return snap;
            }
        }
    })
    .await
    .unwrap();
    joiner1
        .respond_team_offer(offer.dispatch_id, TeamOfferAction::AcceptAll, None, false)
        .await
        .unwrap();

    wait_for_condition(Duration::from_secs(5), || {
        let j1 = joiner1.clone();
        let tid = created.team_circle_id;
        async move {
            j1.list_team_inbox(Some(tid))
                .unwrap()
                .iter()
                .map(|b| b.items.len())
                .sum::<usize>()
                == 2
        }
    })
    .await;

    let bundles = joiner1.list_team_inbox(Some(created.team_circle_id)).unwrap();
    let survivor_team_item = bundles
        .iter()
        .flat_map(|b| b.items.iter())
        .find(|i| i.row.title_preview.contains("PROMOTE_ME_SURVIVOR"))
        .expect("survivor item in team inbox")
        .row
        .team_item_id;
    let promoted_id = joiner1.promote_team_item(survivor_team_item, None).unwrap();

    // Leave Team Circle on Joiner1
    joiner1
        .leave_team_circle(created.team_circle_id, false)
        .await
        .unwrap();
    assert!(
        joiner1.list_team_circles().unwrap().is_empty(),
        "Joiner1 must no longer list left Team Circle"
    );
    let remaining_inbox: Vec<_> = joiner1
        .list_team_inbox(Some(created.team_circle_id))
        .unwrap()
        .into_iter()
        .flat_map(|b| b.items)
        .collect();
    assert!(
        !remaining_inbox
            .iter()
            .any(|i| i.row.title_preview.contains("WIPE_ME_UNPROMOTED")),
        "Unpromoted Team Inbox item must be wiped on leave"
    );
    assert!(
        remaining_inbox
            .iter()
            .all(|i| i.row.promoted_paste_id.is_some()),
        "No unpromoted Team Inbox rows may remain after leave"
    );
    assert!(
        joiner1.storage().get_item(promoted_id).unwrap().is_some(),
        "Promoted Personal item must survive leaving the Team Circle"
    );

    // Dissolve Team Circle on Host
    host.leave_team_circle(created.team_circle_id, true)
        .await
        .unwrap();
    assert!(host.list_team_circles().unwrap().is_empty());

    host.shutdown();
    joiner1.shutdown();
    joiner2.shutdown();
}

#[tokio::test]
async fn team_nearby_join_sas_motif_reject_and_approve() {
    let d_host = tempdir().unwrap();
    let d_joiner = tempdir().unwrap();

    let host = UniSyncEngine::start(loopback_config(d_host.path(), "NearbyHost"))
        .await
        .unwrap();
    let joiner = UniSyncEngine::start(loopback_config(d_joiner.path(), "NearbyJoiner"))
        .await
        .unwrap();
    joiner
        .set_user_display_name("Priya Patel".into())
        .await
        .unwrap();

    let circle = host
        .create_team_circle(CreateTeamCircleParams {
            name: "War Room".into(),
            join_policy: TeamJoinPolicy::CodeAndNearby,
            ..Default::default()
        })
        .unwrap();
    let host_addr = host.local_quic_addr();
    let tid = circle.team_circle_id;

    // 1. First nearby join request -> verify matching TLS 1.3 EKM SAS + 4-tile visual motif -> REJECT.
    let joiner_prompt_1 = joiner
        .request_team_nearby_join(tid, Some(host_addr))
        .await
        .expect("joiner nearby request 1");

    wait_for_condition(Duration::from_secs(5), || {
        let h = host.clone();
        async move {
            h.list_team_circles()
                .unwrap()
                .into_iter()
                .find(|c| c.team_circle_id == tid)
                .is_some_and(|c| !c.pending_join_requests.is_empty())
        }
    })
    .await;

    let host_prompt_1 = host
        .list_team_circles()
        .unwrap()
        .into_iter()
        .find(|c| c.team_circle_id == tid)
        .unwrap()
        .pending_join_requests
        .remove(0);
    assert_eq!(host_prompt_1.verification_code, joiner_prompt_1.verification_code);
    assert_eq!(host_prompt_1.motif, joiner_prompt_1.motif);
    assert_eq!(host_prompt_1.motif.tiles.len(), 4);
    assert_eq!(host_prompt_1.display_name, "Priya Patel");

    host.respond_team_nearby_join(host_prompt_1.request_id, false)
        .unwrap();
    // Wait until joiner's background nearby join finishes cleanly without admitting it.
    tokio::time::sleep(Duration::from_millis(250)).await;
    assert!(
        joiner.list_team_circles().unwrap().is_empty(),
        "rejected nearby join must NOT admit joiner"
    );

    // 2. Second nearby join request -> Host APPROVES -> Joiner installs verified snapshot!
    let joiner_prompt_2 = joiner
        .request_team_nearby_join(tid, Some(host_addr))
        .await
        .expect("joiner nearby request 2");

    wait_for_condition(Duration::from_secs(5), || {
        let h = host.clone();
        async move {
            h.list_team_circles()
                .unwrap()
                .into_iter()
                .find(|c| c.team_circle_id == tid)
                .is_some_and(|c| !c.pending_join_requests.is_empty())
        }
    })
    .await;

    let host_prompt_2 = host
        .list_team_circles()
        .unwrap()
        .into_iter()
        .find(|c| c.team_circle_id == tid)
        .unwrap()
        .pending_join_requests
        .remove(0);
    assert_eq!(host_prompt_2.verification_code, joiner_prompt_2.verification_code);
    let mut events = joiner.subscribe();
    let (approval, late_cancel) = tokio::join!(
        host.approve_team_join_in(host_prompt_2.request_id, tid),
        async {
            tokio::time::timeout(Duration::from_secs(6), async {
                while !matches!(events.recv().await.unwrap(), EngineEvent::TeamCirclesChanged) {}
            }).await.unwrap();
            joiner.respond_team_nearby_join(joiner_prompt_2.request_id, false)
        },
    );
    assert_eq!(approval.unwrap(), tid);
    assert!(late_cancel.is_err(), "an installed membership cannot report cancellation");

    wait_for_condition(Duration::from_secs(5), || {
        let j = joiner.clone();
        async move {
            j.list_team_circles()
                .unwrap()
                .iter()
                .any(|c| c.team_circle_id == tid && c.members.len() == 2)
        }
    })
    .await;

    assert_eq!(joiner.last_joined_team_request(), Some((joiner_prompt_2.request_id, tid)));
    joiner.storage.purge_expired_team_data(circle.expires_at_ms.unwrap()).unwrap();
    assert!(joiner.storage.read_config("team/last_join").unwrap().is_none());

    host.shutdown();
    joiner.shutdown();
}

#[tokio::test]
async fn team_selective_dispatch_shield_capability_blobs_promotion_and_auto_accept_guard() {
    let d_sender = tempdir().unwrap();
    let d_recv = tempdir().unwrap();

    let sender = UniSyncEngine::start(loopback_config(d_sender.path(), "SenderMac"))
        .await
        .unwrap();
    let recv = UniSyncEngine::start(loopback_config(d_recv.path(), "ReceiverWin"))
        .await
        .unwrap();

    let circle = sender
        .create_team_circle(CreateTeamCircleParams {
            name: "Release Squad".into(),
            ..Default::default()
        })
        .unwrap();
    let tid = circle.team_circle_id;
    let code = circle.room_code.clone().unwrap();
    recv.join_team_circle_room_code(tid, sender.local_quic_addr(), &code)
        .await
        .unwrap();

    // Capture 4 clips on sender: clean text, AWS secret text, image 1, image 2.
    let clean_text = sender
        .capture_manual_text(
            "Architecture doc link: https://example.org/spec".into(),
            None,
            None,
            &test_probe(None, None),
        )
        .await
        .unwrap()
        .unwrap();
    let secret_text = sender
        .capture_manual_text(
            "AWS_ACCESS_KEY_ID=AKIAIOSFODNN7EXAMPLE".into(),
            None,
            None,
            &test_probe(None, None),
        )
        .await
        .unwrap()
        .unwrap();
    let png1_bytes = b"\x89PNG\r\n\x1a\nIMAGE_ONE_PAYLOAD_BYTES_1234567890".to_vec();
    let img1 = sender
        .capture_manual_image(
            png1_bytes.clone(),
            "image/png".into(),
            Some(64),
            Some(64),
            None,
            &test_probe(None, None),
        )
        .await
        .unwrap()
        .unwrap();
    let png2_bytes = b"\x89PNG\r\n\x1a\nIMAGE_TWO_UNSELECTED_BYTES_9876543210".to_vec();
    let img2 = sender
        .capture_manual_image(
            png2_bytes.clone(),
            "image/png".into(),
            Some(64),
            Some(64),
            None,
            &test_probe(None, None),
        )
        .await
        .unwrap()
        .unwrap();

    let img1_hash = img1.representations[0].blob_ref.as_ref().unwrap().blob_hash;
    let img2_hash = img2.representations[0].blob_ref.as_ref().unwrap().blob_hash;

    // 1. 6-Layer Sensitive Item Shield screening check
    let shield_report = sender
        .screen_batch_shield(&[clean_text.id, secret_text.id, img1.id], Some(SpaceId::Work))
        .unwrap();
    assert_eq!(shield_report.verdicts.len(), 3);
    assert!(!shield_report.verdicts[0].excluded_by_default);
    assert!(
        shield_report.verdicts[1].excluded_by_default
            && !shield_report.verdicts[1].matches.is_empty(),
        "AWS access key must be excluded_by_default with a shield match"
    );
    assert!(
        shield_report.verdicts[2].pending_ocr_advisory,
        "Unscanned image without OCR text must trigger pending_ocr_advisory"
    );

    // 2. Dispatch [clean_text, img1, img2] to Receiver
    let mut recv_events = recv.subscribe();
    let mut sender_events = sender.subscribe();
    let recv_uid = recv.user_identity().user_id;
    let initial_receipt = sender
        .dispatch_team_batch(TeamDispatchPlan {
            team_circle_id: tid,
            ttl_secs: 600,
            routes: vec![TeamDispatchRoute {
                recipient_user_id: recv_uid,
                recipient_device_ids: vec![recv.device_id()],
                item_ids: vec![clean_text.id, img1.id, img2.id],
                note: Some("Release pack".into()),
                overridden_secret_item_ids: Vec::new(),
            }],
        })
        .await
        .unwrap();
    let dispatch_id = initial_receipt.device_receipts[0].dispatch_id;

    let offer = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(EngineEvent::TeamOfferArrived(snap)) = recv_events.recv().await {
                if snap.dispatch_id == dispatch_id {
                    return snap;
                }
            }
        }
    })
    .await
    .expect("Receiver must receive TeamOfferArrived");
    assert_eq!(offer.items.len(), 3);

    // 3. Capability-gated blob pull check BEFORE consent: NEITHER blob is authorized!
    assert!(
        !sender
            .check_team_blob_pull_authorized(dispatch_id, recv.device_id(), &img1_hash)
            .unwrap(),
        "img1 blob must NOT be authorized before recipient consents"
    );
    assert!(
        !sender
            .check_team_blob_pull_authorized(dispatch_id, recv.device_id(), &img2_hash)
            .unwrap(),
        "img2 blob must NOT be authorized before recipient consents"
    );

    // 4. Receiver accepts ONLY [clean_text, img1] (declining img2) AND sets auto_accept_sender = true!
    let accepted_ids = vec![offer.items[0].team_item_id, offer.items[1].team_item_id];
    recv.respond_team_offer(
        dispatch_id,
        TeamOfferAction::AcceptSubset,
        Some(accepted_ids),
        true,
    )
    .await
    .unwrap();

    // 5. Wait for sender to receive verified BLAKE3 receipt (`AcceptedVerified`)
    let verified_batch = tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            if let Ok(EngineEvent::TeamReceiptUpdated(batch)) = sender_events.recv().await {
                if batch.device_receipts.iter().any(|r| {
                    r.dispatch_id == dispatch_id && r.status == TeamDispatchStatus::AcceptedVerified
                }) {
                    return batch;
                }
            }
        }
    })
    .await
    .expect("Sender must receive AcceptedVerified receipt");
    let dev_rcpt = verified_batch
        .device_receipts
        .iter()
        .find(|r| r.dispatch_id == dispatch_id)
        .unwrap();
    assert_eq!(dev_rcpt.accepted_item_count, 2);
    assert!(dev_rcpt.blake3_receipt.is_some());

    // 6. Verify Receiver's Team Inbox has ONLY clean_text + img1, exact img1 blob bytes, NO img2 blob!
    let bundles = recv.list_team_inbox(Some(tid)).unwrap();
    assert_eq!(bundles.len(), 1);
    assert_eq!(bundles[0].items.len(), 2);
    let got_img1_bytes = recv
        .get_team_inbox_blob(&img1_hash)
        .unwrap()
        .expect("accepted img1 blob must be stored in isolated team-blobs");
    assert_eq!(got_img1_bytes, png1_bytes);
    assert!(
        recv.get_team_inbox_blob(&img2_hash).unwrap().is_none(),
        "unselected img2 blob must NEVER be sent or stored"
    );

    // 7. Post-completion capability revocation check: img1 blob is no longer authorized!
    wait_for_condition(Duration::from_secs(3), || {
        let s = sender.clone();
        let peer = recv.device_id();
        async move {
            !s.check_team_blob_pull_authorized(dispatch_id, peer, &img1_hash)
                .unwrap()
        }
    })
    .await;

    // 8. Idempotent promotion of image item copies blob into Personal BlobStore
    let team_img1_id = bundles[0]
        .items
        .iter()
        .find(|i| i.row.primary_type == PasteType::Image)
        .unwrap()
        .row
        .team_item_id;
    let promoted_1 = recv.promote_team_item(team_img1_id, None).unwrap();
    let promoted_2 = recv.promote_team_item(team_img1_id, None).unwrap();
    assert_eq!(promoted_1, promoted_2, "promote_team_item must be idempotent");
    let personal_blob = recv
        .blob_store()
        .get_bytes(&img1_hash)
        .expect("promoted image blob must exist in Personal BlobStore");
    assert_eq!(personal_blob, png1_bytes);

    // 9. Dismissing a Team Inbox item hides it from list_team_inbox
    let team_text_id = bundles[0]
        .items
        .iter()
        .find(|i| i.row.primary_type != PasteType::Image)
        .unwrap()
        .row
        .team_item_id;
    assert!(recv.dismiss_team_inbox_item(team_text_id).unwrap());

    // 10. Auto-accept guard invariant: even though `auto_accept_sender` was enabled on step 4,
    // an overridden-secret item (`marked_sensitive = true`) MUST STILL prompt (`TeamOfferArrived`)!
    let sensitive_receipt = sender
        .dispatch_team_batch(TeamDispatchPlan {
            team_circle_id: tid,
            ttl_secs: 0, // falls back to 5-minute DEFAULT_OVERRIDDEN_SECRET_TTL_MS
            routes: vec![TeamDispatchRoute {
                recipient_user_id: recv_uid,
                recipient_device_ids: vec![recv.device_id()],
                item_ids: vec![secret_text.id],
                note: None,
                overridden_secret_item_ids: vec![secret_text.id],
            }],
        })
        .await
        .unwrap();
    let sensitive_did = sensitive_receipt.device_receipts[0].dispatch_id;
    let sensitive_offer = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(EngineEvent::TeamOfferArrived(snap)) = recv_events.recv().await {
                if snap.dispatch_id == sensitive_did {
                    return snap;
                }
            }
        }
    })
    .await
    .expect("marked_sensitive item must NEVER auto-accept; must emit TeamOfferArrived");
    assert!(sensitive_offer.has_sensitive_items);
    assert!(sensitive_offer.expires_at_ms.is_some());

    // Decline the sensitive offer cleanly
    recv.respond_team_offer(sensitive_did, TeamOfferAction::Decline, None, false)
        .await
        .unwrap();
    wait_for_condition(Duration::from_secs(5), || {
        let s = sender.clone();
        async move {
            s.list_recent_team_receipts(Some(tid))
                .iter()
                .flat_map(|b| b.device_receipts.iter())
                .any(|r| r.dispatch_id == sensitive_did && r.status == TeamDispatchStatus::Declined)
        }
    })
    .await;

    sender.shutdown();
    recv.shutdown();
}

#[tokio::test]
async fn team_mdns_stealth_join_policy_and_ptag_rotation() {
    let d_host = tempdir().unwrap();
    let d_member = tempdir().unwrap();

    let host = UniSyncEngine::start(loopback_config(d_host.path(), "MdnsHost"))
        .await
        .unwrap();
    let member = UniSyncEngine::start(loopback_config(d_member.path(), "MdnsMember"))
        .await
        .unwrap();

    // 1. Public CodeAndNearby circle emits BOTH joinable room beacon (with plaintext name) & ptag presence.
    let public_circle = host
        .create_team_circle(CreateTeamCircleParams {
            name: "Design Ops".into(),
            monogram: Some("DO".into()),
            join_policy: TeamJoinPolicy::CodeAndNearby,
            stealth_mdns: false,
            ..Default::default()
        })
        .unwrap();
    let code = public_circle.room_code.clone().unwrap();
    member
        .join_team_circle_room_code(public_circle.team_circle_id, host.local_quic_addr(), &code)
        .await
        .unwrap();

    let records_before = {
        let reg = host.team_circles_registry();
        let guard = reg.read().unwrap();
        build_team_mdns_records(&guard, host.device_id(), "MdnsHost", now_unix_ms())
    };
    assert_eq!(records_before.len(), 2, "must emit room + presence records");
    let room_rec = records_before
        .iter()
        .find(|r| r.properties.get("kind").map(String::as_str) == Some("room"))
        .unwrap();
    assert_eq!(
        room_rec.properties.get("name").map(String::as_str),
        Some("Design Ops")
    );
    assert_eq!(
        room_rec.properties.get("monogram").map(String::as_str),
        Some("DO")
    );
    let ptag_before = records_before
        .iter()
        .find(|r| r.properties.get("kind").map(String::as_str) == Some("presence"))
        .unwrap()
        .properties
        .get("ptag")
        .unwrap()
        .clone();
    assert_eq!(
        ptag_before.len(),
        24,
        "96-bit blinded ptag must be 24 hex chars"
    );

    // 2. Revoking a member rotates `team_secret_epoch_key`, immediately changing `ptag`!
    host.revoke_team_member(
        public_circle.team_circle_id,
        member.user_identity().user_id,
        None,
        None,
    )
    .await
    .unwrap();
    let records_after = {
        let reg = host.team_circles_registry();
        let guard = reg.read().unwrap();
        build_team_mdns_records(&guard, host.device_id(), "MdnsHost", now_unix_ms())
    };
    let ptag_after = records_after
        .iter()
        .find(|r| r.properties.get("kind").map(String::as_str) == Some("presence"))
        .unwrap()
        .properties
        .get("ptag")
        .unwrap()
        .clone();
    assert_ne!(
        ptag_before, ptag_after,
        "revocation key rotation must immediately rotate blinded mDNS ptag"
    );

    // 3. Stealth + Locked circle emits ONLY opaque ptag presence (zero plaintext metadata, no room beacon).
    host.leave_team_circle(public_circle.team_circle_id, true)
        .await
        .unwrap();
    let _stealth_circle = host
        .create_team_circle(CreateTeamCircleParams {
            name: "Top Secret Project".into(),
            monogram: Some("TS".into()),
            join_policy: TeamJoinPolicy::Locked,
            stealth_mdns: true,
            ..Default::default()
        })
        .unwrap();
    let stealth_records = {
        let reg = host.team_circles_registry();
        let guard = reg.read().unwrap();
        build_team_mdns_records(&guard, host.device_id(), "MdnsHost", now_unix_ms())
    };
    assert_eq!(
        stealth_records.len(),
        1,
        "Locked/stealth circle must emit ONLY blinded ptag presence beacon"
    );
    assert_eq!(
        stealth_records[0].properties.get("kind").map(String::as_str),
        Some("presence")
    );
    assert!(!stealth_records[0].properties.contains_key("name"));
    assert!(!stealth_records[0].properties.contains_key("monogram"));
    assert!(!stealth_records[0].properties.contains_key("host"));
    assert!(stealth_records[0].properties.contains_key("ptag"));

    host.shutdown();
    member.shutdown();
}

#[tokio::test]
async fn spaces_capture_routing_work_only_isolation_bridge_once_and_work_safe() {
    let d_dual = tempdir().unwrap();
    let d_work = tempdir().unwrap();

    let dual = UniSyncEngine::start(loopback_config(d_dual.path(), "PersonalDualMac"))
        .await
        .unwrap();
    let work = UniSyncEngine::start(loopback_config(d_work.path(), "CorpWorkLaptop"))
        .await
        .unwrap();

    pair_personal_engines(&dual, &work).await;

    // Enable Spaces on both devices and lock `work` to `DeviceSpaceRole::Work` (`WorkOnly`).
    dual.set_spaces_enabled(true).unwrap();
    work.set_spaces_enabled(true).unwrap();
    work.set_device_space_role(work.device_id(), DeviceSpaceRole::Work)
        .await
        .unwrap();

    // Wait until `dual` learns `work`'s signed `allowed_spaces = WorkOnly` profile epoch.
    wait_for_condition(Duration::from_secs(5), || {
        let d = dual.clone();
        let w_id = work.device_id();
        async move { d.device_space_role(w_id) == DeviceSpaceRole::Work }
    })
    .await;

    // Configure explicit Space routing rules on `dual`.
    dual.upsert_space_routing_rule(SpaceRoutingRule {
        rule_id: "rule-vscode-work".into(),
        match_kind: SpaceRuleMatchKind::AppId,
        pattern: "Code.exe".into(),
        target_space: SpaceId::Work,
        priority: 100,
        enabled: true,
    })
    .unwrap();
    dual.upsert_space_routing_rule(SpaceRoutingRule {
        rule_id: "rule-whatsapp-personal".into(),
        match_kind: SpaceRuleMatchKind::AppId,
        pattern: "WhatsApp.exe".into(),
        target_space: SpaceId::Personal,
        priority: 100,
        enabled: true,
    })
    .unwrap();

    // Capture a Work clip and two Personal clips on `dual`.
    let work_clip = dual
        .capture_manual_text(
            "WORK_JIRA_TICKET_42".into(),
            None,
            None,
            &test_probe(Some("Code.exe"), Some("VS Code")),
        )
        .await
        .unwrap()
        .unwrap();
    let personal_clip_bridge = dual
        .capture_manual_text(
            "PERSONAL_BRIDGED_ADDRESS".into(),
            None,
            None,
            &test_probe(Some("WhatsApp.exe"), Some("WhatsApp")),
        )
        .await
        .unwrap()
        .unwrap();
    let personal_clip_private = dual
        .capture_manual_text(
            "PERSONAL_PRIVATE_DIARY".into(),
            None,
            None,
            &test_probe(Some("WhatsApp.exe"), Some("WhatsApp")),
        )
        .await
        .unwrap()
        .unwrap();

    assert_eq!(
        dual.get_item_space_info(work_clip.id).unwrap().space_id,
        SpaceId::Work
    );
    assert_eq!(
        dual.get_item_space_info(personal_clip_bridge.id)
            .unwrap()
            .space_id,
        SpaceId::Personal
    );

    // Wait for `work` to receive `work_clip`.
    wait_for_condition(Duration::from_secs(5), || {
        let w = work.clone();
        let id = work_clip.id;
        async move { w.storage().get_item(id).unwrap().is_some() }
    })
    .await;
    assert_eq!(
        work.get_item_space_info(work_clip.id).unwrap().space_id,
        SpaceId::Work
    );
    // Wait briefly and verify Personal clips NEVER leaked to `work`!
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        work.storage()
            .get_item(personal_clip_bridge.id)
            .unwrap()
            .is_none(),
        "Personal clip must NEVER sync to a WorkOnly device before bridging"
    );
    assert!(
        work.storage()
            .get_item(personal_clip_private.id)
            .unwrap()
            .is_none(),
        "Private Personal clip must NEVER sync to a WorkOnly device"
    );

    // Bridge ONLY `personal_clip_bridge` once to Work with 900s TTL (`CD-19`)!
    let envelope = dual
        .bridge_clip_once(personal_clip_bridge.id, SpaceId::Work, 900)
        .await
        .unwrap();
    assert_eq!(envelope.target_space, SpaceId::Work);
    assert!(envelope.expires_at_ms.is_some());

    // Wait for `work` to receive ONLY the bridged clip (with ephemeral TTL)!
    wait_for_condition(Duration::from_secs(5), || {
        let w = work.clone();
        let id = personal_clip_bridge.id;
        async move { w.storage().get_item(id).unwrap().is_some() }
    })
    .await;
    let bridged_on_work = work
        .storage()
        .get_item(personal_clip_bridge.id)
        .unwrap()
        .unwrap();
    assert!(
        bridged_on_work.expires_at_ms.is_some(),
        "bridged clip on WorkOnly peer must carry ephemeral auto-burn expires_at_ms"
    );
    assert!(
        work.storage()
            .get_item(personal_clip_private.id)
            .unwrap()
            .is_none(),
        "bridging one clip must NEVER leak sibling Personal clips"
    );

    // Work-Safe mode on `dual`: hides Personal clips from `search_extended` & forces Work capture!
    let ws_state = dual.set_work_safe(true).unwrap();
    assert!(ws_state.work_safe);
    assert_eq!(ws_state.active_scope, SpaceScope::Work);

    let visible_in_work_safe = dual
        .search_extended(&ShelfSearchFilter {
            limit: 50,
            sort_order: SortOrder::ChronologicalOnly,
            ..Default::default()
        })
        .unwrap();
    assert!(
        visible_in_work_safe.iter().any(|r| r.id == work_clip.id),
        "Work clip must stay visible in Work-Safe mode"
    );
    assert!(
        !visible_in_work_safe
            .iter()
            .any(|r| r.id == personal_clip_private.id),
        "Private Personal clip must be hidden in Work-Safe mode"
    );

    // Capture from WhatsApp while Work-Safe is active -> Tier 1 FocusLock forces Work!
    let forced_work = dual
        .capture_manual_text(
            "CAPTURED_DURING_SCREENSHARE".into(),
            None,
            None,
            &test_probe(Some("WhatsApp.exe"), Some("WhatsApp")),
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        dual.get_item_space_info(forced_work.id).unwrap().space_id,
        SpaceId::Work
    );

    dual.shutdown();
    work.shutdown();
}

#[tokio::test]
async fn shelf_tabs_deterministic_colors_ranking_prefs_archived_and_unread_team_count() {
    let d_a = tempdir().unwrap();
    let d_b = tempdir().unwrap();
    let d_c = tempdir().unwrap();

    let eng_a = UniSyncEngine::start(loopback_config(d_a.path(), "PraBookPro"))
        .await
        .unwrap();
    let eng_b = UniSyncEngine::start(loopback_config(d_b.path(), "PrabeshPC"))
        .await
        .unwrap();
    let eng_c = UniSyncEngine::start(loopback_config(d_c.path(), "TeammateNode"))
        .await
        .unwrap();

    pair_personal_engines(&eng_a, &eng_b).await;

    // Capture items on both A and B so both have clips and hit counts.
    let _a1 = eng_a
        .capture_manual_text("deploy checklist alpha".into(), None, None, &test_probe(None, None))
        .await
        .unwrap()
        .unwrap();
    let b1 = eng_b
        .capture_manual_text("deploy checklist beta".into(), None, None, &test_probe(None, None))
        .await
        .unwrap()
        .unwrap();
    let _b2 = eng_b
        .capture_manual_text("prabeshpc unique note".into(), None, None, &test_probe(None, None))
        .await
        .unwrap()
        .unwrap();

    wait_for_condition(Duration::from_secs(5), || {
        let a = eng_a.clone();
        let id = b1.id;
        async move { a.storage().get_item(id).unwrap().is_some() }
    })
    .await;

    // Receive an unread Team Inbox clip from C on A.
    let team = eng_a
        .create_team_circle(CreateTeamCircleParams {
            name: "Mobile Sync".into(),
            ..Default::default()
        })
        .unwrap();
    let tid = team.team_circle_id;
    let code = team.room_code.clone().unwrap();
    eng_c
        .join_team_circle_room_code(tid, eng_a.local_quic_addr(), &code)
        .await
        .unwrap();
    eng_a
        .set_team_auto_accept_policy(tid, TeamAutoAcceptPolicy::AutoAcceptAll)
        .unwrap();
    let c_clip = eng_c
        .capture_manual_text("unread team payload".into(), None, None, &test_probe(None, None))
        .await
        .unwrap()
        .unwrap();
    eng_c
        .dispatch_team_batch(TeamDispatchPlan {
            team_circle_id: tid,
            ttl_secs: 600,
            routes: vec![TeamDispatchRoute {
                recipient_user_id: eng_a.user_identity().user_id,
                recipient_device_ids: vec![eng_a.device_id()],
                item_ids: vec![c_clip.id],
                note: None,
                overridden_secret_item_ids: Vec::new(),
            }],
        })
        .await
        .unwrap();

    wait_for_condition(Duration::from_secs(5), || {
        let a = eng_a.clone();
        async move {
            a.get_shelf_tab_state(None)
                .await
                .unwrap()
                .unread_team_inbox_count
                == 1
        }
    })
    .await;

    // Check deterministic non-colliding color slots and per-device hit counts.
    let tab_state = eng_a.get_shelf_tab_state(None).await.unwrap();
    assert_eq!(tab_state.unread_team_inbox_count, 1);
    assert_eq!(tab_state.devices.len(), 2);
    let slot_a = tab_state
        .devices
        .iter()
        .find(|d| d.device_id == eng_a.device_id())
        .unwrap()
        .color_slot;
    let slot_b = tab_state
        .devices
        .iter()
        .find(|d| d.device_id == eng_b.device_id())
        .unwrap()
        .color_slot;
    assert_ne!(slot_a, slot_b, "8-slot color allocator must avoid collisions");
    assert!(slot_a < 8 && slot_b < 8);

    let hits = eng_a.search_device_hit_counts("deploy", None).unwrap();
    assert!(hits
        .iter()
        .any(|h| h.device_id == eng_a.device_id() && h.hit_count == 1));
    assert!(hits
        .iter()
        .any(|h| h.device_id == eng_b.device_id() && h.hit_count == 1));

    // Set custom tab prefs on B: pin tab, alias, custom color slot -> B sorts first!
    eng_a
        .set_device_tab_pref(DeviceTabPrefUpdate {
            device_id: eng_b.device_id(),
            local_alias: Some(Some("Workstation".into())),
            color_slot: Some(Some(5)),
            is_pinned_tab: Some(true),
            pin_order: Some(Some(1)),
        })
        .unwrap();
    let updated_tabs = eng_a.get_shelf_tab_state(None).await.unwrap();
    assert_eq!(updated_tabs.devices[0].device_id, eng_b.device_id());
    assert_eq!(updated_tabs.devices[0].display_name, "Workstation");
    assert_eq!(updated_tabs.devices[0].color_slot, 5);
    assert!(updated_tabs.devices[0].is_pinned_tab);

    // Revoke B from Personal Circle -> B moves to `archived_devices` while keeping its human name!
    eng_a.revoke_device(eng_b.device_id(), "retired").await.unwrap();
    let post_revoke_tabs = eng_a.get_shelf_tab_state(None).await.unwrap();
    assert_eq!(post_revoke_tabs.devices.len(), 1);
    let archived_b = post_revoke_tabs
        .archived_devices
        .iter()
        .find(|d| d.device_id == eng_b.device_id())
        .expect("revoked device with retained clips must appear in archived_devices");
    assert!(archived_b.is_revoked);
    assert_eq!(archived_b.display_name, "Workstation");
    assert!(archived_b.total_clips >= 1);

    // Mark Team Inbox item read -> unread count drops to 0.
    let team_item_id = eng_a.list_team_inbox(Some(tid)).unwrap()[0].items[0]
        .row
        .team_item_id;
    assert!(eng_a.mark_team_inbox_read(team_item_id).unwrap());
    assert_eq!(
        eng_a
            .get_shelf_tab_state(None)
            .await
            .unwrap()
            .unread_team_inbox_count,
        0
    );

    eng_a.shutdown();
    eng_b.shutdown();
    eng_c.shutdown();
}

#[tokio::test]
async fn mixed_version_android_reconnect_preserves_personal_and_gates_spaces() {
    // The receiver supports new features so an accidental identity/Work send is observable.
    // It announces the 0.7.1 Android profile until its in-place upgrade below.
    let desktop_dir = tempdir().unwrap();
    let phone_dir = tempdir().unwrap();
    let desktop = UniSyncEngine::start(loopback_config(desktop_dir.path(), "Desktop"))
        .await
        .unwrap();
    let mut cfg = loopback_config(phone_dir.path(), "Android");
    cfg.platform = PlatformKind::Android;
    cfg.app_version = "0.7.1".into();
    let phone = UniSyncEngine::start(cfg.clone()).await.unwrap();
    let id = phone.device_id();
    let original = phone.user_identity().display_name;
    desktop
        .set_user_display_name("Before pairing".into())
        .await
        .unwrap();
    pair_personal_engines(&desktop, &phone).await;
    assert!(!desktop.peer_links.read().await[&id].supports_spaces);
    desktop
        .set_user_display_name("After pairing".into())
        .await
        .unwrap();

    desktop.set_spaces_enabled(true).unwrap();
    desktop
        .upsert_space_routing_rule(SpaceRoutingRule {
            rule_id: "work".into(),
            match_kind: SpaceRuleMatchKind::AppId,
            pattern: "work.exe".into(),
            target_space: SpaceId::Work,
            priority: 100,
            enabled: true,
        })
        .unwrap();
    let work = desktop
        .capture_manual_text(
            "private".into(),
            None,
            None,
            &test_probe(Some("work.exe"), None),
        )
        .await
        .unwrap()
        .unwrap();
    assert!(desktop.sync_clip_to_peer(work.id, id).await.is_err());
    let before = desktop.circle_snapshot().unwrap().latest_epoch;
    let error = desktop
        .set_device_space_role(desktop.device_id(), DeviceSpaceRole::Personal)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("Update Android"));
    assert_eq!(
        desktop.local_allowed_spaces(),
        unisync_protocol::SPACE_MASK_DUAL
    );
    assert_eq!(desktop.circle_snapshot().unwrap().latest_epoch, before);
    let personal = desktop
        .capture_manual_text("shared".into(), None, None, &ClipboardProbe::default())
        .await
        .unwrap()
        .unwrap();
    wait_for_condition(Duration::from_secs(5), || async {
        desktop
            .clipboard_delivery_acks(personal.id)
            .unwrap()
            .contains(&id)
    })
    .await;
    assert_eq!(phone.user_identity().display_name, original);
    assert!(phone.storage.get_item(work.id).unwrap().is_none());
    assert!(phone.storage.get_item(personal.id).unwrap().is_some());
    assert!(desktop.sync_clip_to_peer(personal.id, id).await.unwrap());

    // A Personal revision with a SetSpace mutation must still get a matching legacy ACK.
    desktop
        .set_clip_space(personal.id, SpaceId::Personal)
        .await
        .unwrap();
    wait_for_condition(Duration::from_secs(5), || async {
        desktop
            .clipboard_delivery_acks(personal.id)
            .unwrap()
            .contains(&id)
    })
    .await;
    let (circle, _) = desktop.circle_id_and_epoch().unwrap();
    assert!(phone
        .storage
        .replica_for_delivery(circle, personal.id)
        .unwrap()
        .unwrap()
        .mutations
        .is_empty());
    phone.shutdown();
    drop(phone);
    wait_for_condition(Duration::from_secs(5), || async {
        desktop.connected_peers().await.is_empty()
    })
    .await;
    let pending = desktop
        .capture_manual_text("offline".into(), None, None, &ClipboardProbe::default())
        .await
        .unwrap()
        .unwrap();
    assert!(!desktop.sync_clip_to_peer(pending.id, id).await.unwrap());
    assert!(desktop
        .clipboard_delivery_acks(pending.id)
        .unwrap()
        .is_empty());
    let page = desktop
        .storage
        .pending_mailbox_replicas(
            circle,
            id,
            PlatformKind::Android,
            "test",
            &desktop.replica_audience(&desktop.member_profile(id).unwrap(), false),
            1,
        )
        .unwrap();
    assert_eq!(page[0].base.id, pending.id);

    cfg.app_version = "0.8.0".into();
    let upgraded = UniSyncEngine::start(cfg).await.unwrap();
    assert_eq!(upgraded.device_id(), id);
    upgraded
        .connect_peer_quic(desktop.device_id(), desktop.local_quic_addr())
        .await
        .unwrap();
    wait_for_condition(Duration::from_secs(6), || async {
        desktop
            .clipboard_delivery_acks(pending.id)
            .unwrap()
            .contains(&id)
            && desktop
                .clipboard_delivery_acks(work.id)
                .unwrap()
                .contains(&id)
    })
    .await;
    assert_eq!(desktop.member_profile(id).unwrap().app_version, "0.7.1");
    assert_eq!(
        upgraded.storage.get_item_space(work.id).unwrap(),
        Some((SpaceId::Work, false))
    );
    desktop
        .set_user_display_name("Updated desktop".into())
        .await
        .unwrap();
    wait_for_condition(Duration::from_secs(5), || async {
        upgraded.user_identity().display_name == "Updated desktop"
    })
    .await;
    desktop
        .set_device_space_role(desktop.device_id(), DeviceSpaceRole::Personal)
        .await
        .unwrap();
    upgraded.shutdown();
    desktop.shutdown();
}

#[tokio::test]
async fn mixed_version_pairing_and_startup_cannot_sign_incompatible_profiles() {
    let dir = tempdir().unwrap();
    let cfg = loopback_config(&dir.path().join("desktop"), "Desktop");
    let desktop = UniSyncEngine::start(cfg.clone()).await.unwrap();
    let mut old = loopback_config(&dir.path().join("old"), "Old Android");
    old.app_version = "0.7.1".into();
    old.platform = PlatformKind::Android;
    let old = UniSyncEngine::start(old).await.unwrap();
    let solo = UniSyncEngine::start(loopback_config(&dir.path().join("solo"), "Solo"))
        .await
        .unwrap();
    solo.set_device_space_role(solo.device_id(), DeviceSpaceRole::Work)
        .await
        .unwrap();

    // Old joiner would reject the signed snapshot after admission.
    let before = solo.circle_snapshot().unwrap();
    let pin = solo
        .start_pairing_acceptor(PairingMode::Pin6, 60)
        .unwrap()
        .pin6
        .unwrap();
    assert!(old
        .pair_with_pin(solo.local_quic_addr(), &pin)
        .await
        .is_err());
    assert_eq!(
        solo.storage.load_circle_snapshot().unwrap().unwrap(),
        before
    );
    assert_eq!(solo.circle_snapshot().unwrap(), before);

    pair_personal_engines(&desktop, &old).await;
    let mixed = desktop.circle_snapshot().unwrap();
    let pin = desktop
        .start_pairing_acceptor(PairingMode::Pin6, 60)
        .unwrap()
        .pin6
        .unwrap();
    assert!(solo
        .pair_with_pin(desktop.local_quic_addr(), &pin)
        .await
        .is_err());
    assert_eq!(desktop.circle_snapshot().unwrap(), mixed);
    assert_eq!(
        desktop.storage.load_circle_snapshot().unwrap().unwrap(),
        mixed
    );

    // Simulate a preference written by the old implementation before a crash.
    desktop.set_spaces_enabled(true).unwrap();
    let key = "spaces_state_v1";
    let mut prefs: serde_json::Value =
        serde_json::from_str(&desktop.storage.read_config(key).unwrap().unwrap()).unwrap();
    prefs["device_roles"][desktop.device_id().to_hex()] = "work".into();
    desktop
        .storage
        .write_config(key, &prefs.to_string())
        .unwrap();
    old.shutdown();
    solo.shutdown();
    desktop.shutdown();
    drop(desktop);
    let restarted = UniSyncEngine::start(cfg).await.unwrap();
    assert_eq!(
        restarted.local_allowed_spaces(),
        unisync_protocol::SPACE_MASK_WORK
    );
    assert_eq!(restarted.circle_snapshot().unwrap(), mixed);
    assert!(restarted.try_update_device_name("Renamed".into()).is_err());
    assert_eq!(restarted.circle_snapshot().unwrap(), mixed);
    restarted.shutdown();
}

#[tokio::test]
async fn mixed_version_bridges_and_manual_retry_do_not_leak_work() {
    let dir = tempdir().unwrap();
    let cfg = loopback_config(&dir.path().join("sender"), "Sender");
    let sender = UniSyncEngine::start(cfg.clone()).await.unwrap();
    let other_cfg = loopback_config(&dir.path().join("other"), "Other");
    let other = UniSyncEngine::start(other_cfg.clone()).await.unwrap();
    let mut legacy = loopback_config(&dir.path().join("phone"), "Phone");
    legacy.platform = PlatformKind::Android;
    legacy.app_version = "0.7.1".into();
    let phone = UniSyncEngine::start(legacy).await.unwrap();
    let id = phone.device_id();
    pair_personal_engines(&sender, &phone).await;
    pair_personal_engines(&sender, &other).await;
    // A local recipient override restricts routing without creating a signed role.
    sender
        .set_device_space_role(other.device_id(), DeviceSpaceRole::Personal)
        .await
        .unwrap();
    let personal = sender
        .capture_manual_text("native".into(), None, None, &ClipboardProbe::default())
        .await
        .unwrap()
        .unwrap();
    sender
        .bridge_clip_once(personal.id, SpaceId::Work, 1)
        .await
        .unwrap();
    assert!(sender
        .clipboard_delivery_audience(personal.id)
        .unwrap()
        .0
        .contains(&id));

    // Consume a live claim without transmitting, then explicitly Beam during cooldown.
    let (circle, _) = sender.circle_id_and_epoch().unwrap();
    sender
        .storage
        .promote_item_with_offers(
            personal.id,
            sender.clock.tick(),
            Uuid::now_v7(),
            &[id],
            None,
        )
        .unwrap();
    let now = now_unix_ms() as i64;
    assert!(sender
        .storage
        .claim_live_offer(circle, id, PlatformKind::Android, personal.id, now)
        .unwrap()
        .is_some());
    assert!(sender
        .storage
        .claim_live_offer(circle, id, PlatformKind::Android, personal.id, now)
        .unwrap()
        .is_none());
    assert!(sender.sync_clip_to_peer(personal.id, id).await.unwrap());

    sender.set_work_safe(true).unwrap();
    let work = sender
        .capture_manual_text(
            "private bridge".into(),
            None,
            None,
            &ClipboardProbe::default(),
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        sender.storage.outbound_space(work.id).unwrap(),
        Some(SpaceId::Work)
    );
    assert!(sender
        .clipboard_delivery_audience(work.id)
        .unwrap()
        .0
        .is_empty());
    sender
        .bridge_clip_once(work.id, SpaceId::Personal, 900)
        .await
        .unwrap();
    assert_eq!(
        sender.clipboard_delivery_audience(work.id).unwrap().0,
        vec![other.device_id()]
    );
    wait_for_condition(Duration::from_secs(5), || async {
        other.storage.get_item(work.id).unwrap().is_some()
    })
    .await;
    assert_eq!(
        other.storage.get_item_space(work.id).unwrap(),
        Some((SpaceId::Personal, true))
    );
    // A local copy of a received bridge must create neither kind of offer.
    *other.relay.write().unwrap() = Some(RelayClient::new("http://127.0.0.1:1", None));
    let promoted = other.promote_item(work.id).await.unwrap().unwrap();
    *other.relay.write().unwrap() = None;
    assert!(promoted.updated_hlc > work.updated_hlc);
    let offers: i64 = other.storage.with_conn(|conn| {
        Ok(conn.query_row(
            "SELECT (SELECT COUNT(*) FROM replica_live_offer WHERE item_id = ?1)
                  + (SELECT COUNT(*) FROM browser_relay_offer WHERE item_id = ?1)",
            [work.id.to_string()], |row| row.get(0),
        )?)
    }).unwrap();
    assert_eq!(offers, 0);
    assert!(other.sync_clip_to_peer(work.id, id).await.is_err());
    assert!(other
        .clipboard_delivery_audience(work.id)
        .unwrap()
        .1
        .contains(&id));
    assert!(phone.storage.get_item(work.id).unwrap().is_none());
    sender.shutdown();
    other.shutdown();
    phone.shutdown();
    drop(sender);
    drop(other);
    tokio::time::sleep(Duration::from_millis(1050)).await;
    let restarted = UniSyncEngine::start(cfg).await.unwrap();
    let other = UniSyncEngine::start(other_cfg).await.unwrap();
    assert_eq!(
        restarted.storage.get_item_space(personal.id).unwrap(),
        Some((SpaceId::Personal, false))
    );
    assert_eq!(other.storage.outbound_space(work.id).unwrap(), None);
    assert!(other.sync_clip_to_peer(work.id, id).await.is_err());
    restarted.shutdown();
    other.shutdown();
}

#[tokio::test]
async fn spaces_search_page_work_safe_and_bridged_clips_multi_page() {
    let dir = tempdir().unwrap();
    let engine = UniSyncEngine::start(loopback_config(dir.path(), "Dual-Paging"))
        .await
        .unwrap();
    engine.set_spaces_enabled(true).unwrap();

    // Capture 6 chronological clips with explicit spaces so ordering spans 3 pages (limit = 2):
    // Oldest -> Newest:
    //   1. p_bridged_old (Personal, bridged into Work -> MUST appear on page 2!)
    //   2. w1 (Work)
    //   3. p_private (Personal, NOT bridged -> MUST NEVER appear in Work / WorkSafe)
    //   4. w2 (Work)
    //   5. p_bridged_mid (Personal, bridged into Work -> appears between w2 and w3!)
    //   6. w3 (Work)
    let capture_in_space = |text: String, space: SpaceId| {
        let eng = Arc::clone(&engine);
        async move {
            let rec = eng
                .capture_manual_text(text, None, None, &test_probe(None, None))
                .await
                .unwrap()
                .unwrap();
            eng.set_clip_space(rec.id, space).await.unwrap();
            // Brief sleep so physical_ms/logical strictly advance deterministically
            tokio::time::sleep(Duration::from_millis(5)).await;
            rec
        }
    };

    let p_bridged_old = capture_in_space("bridge_canary alpha old".into(), SpaceId::Personal).await;
    let w1 = capture_in_space("work_canary alpha one".into(), SpaceId::Work).await;
    let p_private = capture_in_space("private_secret alpha hidden".into(), SpaceId::Personal).await;
    let w2 = capture_in_space("work_canary alpha two".into(), SpaceId::Work).await;
    let p_bridged_mid = capture_in_space("bridge_canary alpha mid".into(), SpaceId::Personal).await;
    let w3 = capture_in_space("work_canary alpha three".into(), SpaceId::Work).await;

    engine
        .bridge_clip_once(p_bridged_old.id, SpaceId::Work, 900)
        .await
        .unwrap();
    engine
        .bridge_clip_once(p_bridged_mid.id, SpaceId::Work, 900)
        .await
        .unwrap();

    // Multi-page traversal of Work Space (limit = 2): expects all 5 visible clips in exact order
    // [w3, p_bridged_mid, w2, w1, p_bridged_old] across 3 pages with total_count == 5!
    let work_filter = ShelfSearchFilter::default()
        .with_space(SpaceId::Work)
        .with_limit(2);
    let mut cursor = None;
    let mut collected = Vec::new();
    let mut pages = 0;
    loop {
        let page = engine
            .search_page(&work_filter, cursor.as_ref(), true)
            .unwrap();
        assert_eq!(page.total_count, Some(5));
        collected.extend(page.items.iter().map(|r| r.id));
        pages += 1;
        if !page.has_more {
            assert!(page.next_cursor.is_none());
            break;
        }
        cursor = page.next_cursor;
        assert!(cursor.is_some());
    }
    assert_eq!(pages, 3);
    assert_eq!(
        collected,
        vec![w3.id, p_bridged_mid.id, w2.id, w1.id, p_bridged_old.id]
    );
    assert!(!collected.contains(&p_private.id));

    // FTS query matches bridged clips consistently across pages too
    let fts_page = engine
        .search_page(
            &ShelfSearchFilter::default()
                .with_space(SpaceId::Work)
                .with_query("bridge_canary")
                .with_limit(1),
            None,
            true,
        )
        .unwrap();
    assert_eq!(fts_page.total_count, Some(2));
    assert!(fts_page.has_more);
    assert_eq!(fts_page.items[0].id, p_bridged_mid.id);
    let fts_page2 = engine
        .search_page(
            &ShelfSearchFilter::default()
                .with_space(SpaceId::Work)
                .with_query("bridge_canary")
                .with_limit(1),
            fts_page.next_cursor.as_ref(),
            true,
        )
        .unwrap();
    assert_eq!(fts_page2.total_count, Some(2));
    assert!(!fts_page2.has_more);
    assert_eq!(fts_page2.items[0].id, p_bridged_old.id);

    // WorkSafe clamps `space_id = None` AND `space_id = Some(Personal)` to Work Space across pages!
    engine.set_work_safe(true).unwrap();
    let ws_page = engine
        .search_page(
            &ShelfSearchFilter::default()
                .with_space(SpaceId::Personal)
                .with_limit(10),
            None,
            true,
        )
        .unwrap();
    assert_eq!(ws_page.total_count, Some(5));
    assert!(!ws_page.items.iter().any(|r| r.id == p_private.id));
    assert_eq!(
        ws_page.items.iter().map(|r| r.id).collect::<Vec<_>>(),
        vec![w3.id, p_bridged_mid.id, w2.id, w1.id, p_bridged_old.id]
    );

    // Locally deleting a bridged clip removes it immediately from Work pages and total_count
    engine.delete_item(p_bridged_old.id, true).await.unwrap();
    let after_del = engine
        .search_page(&ShelfSearchFilter::default().with_limit(10), None, true)
        .unwrap();
    assert_eq!(after_del.total_count, Some(4));
    assert!(!after_del.items.iter().any(|r| r.id == p_bridged_old.id));

    engine.shutdown();
}

#[tokio::test]
async fn mixed_version_indirect_upgrade_uses_latest_signed_profile_without_hello() {
    let dir = tempdir().unwrap();
    let desktop = UniSyncEngine::start(loopback_config(dir.path(), "Desktop")).await.unwrap();
    let phone = DeviceIdentity::generate();
    let id = phone.device_id();
    let mut profile = build_local_profile(&phone, &loopback_config(dir.path(), "Phone"),
        "127.0.0.1:1".parse().unwrap(), None, unisync_protocol::SPACE_MASK_DUAL);
    profile.endpoints.clear();
    profile.platform = PlatformKind::Android;
    profile.app_version = "0.7.1".into();
    let mut signed = desktop.circle.read().unwrap().as_ref().unwrap().clone();
    let circle = signed.circle_id();
    let add = signed.add_member(&desktop.identity, profile.clone()).unwrap();
    desktop.apply_circle_sync(id, circle, false, vec![add], None, CircleSyncMode::Push).await.unwrap();
    assert!(!desktop.last_known_spaces_support(&profile));
    let mut upgraded = profile.clone().with_allowed_spaces(unisync_protocol::SPACE_MASK_WORK);
    upgraded.app_version = "0.8.0".into();
    // An authenticated replacement must not be vetoed by its own prior profile.
    assert!(desktop.connectivity.validate_profile(&desktop.storage, &signed, desktop.device_id(), &upgraded).is_ok());
    let update = signed.update_profile(&phone, upgraded).unwrap();
    desktop.apply_circle_sync(id, circle, false, vec![update], None, CircleSyncMode::Push).await.unwrap();
    assert!(desktop.storage.peer_contact(circle, id).unwrap().is_none());
    let current = desktop.member_profile(id).unwrap();
    assert!(desktop.last_known_spaces_support(&current));
    desktop.set_work_safe(true).unwrap();
    let item = desktop.capture_manual_text("work after upgrade".into(), None, None,
        &ClipboardProbe::default()).await.unwrap().unwrap();
    assert_eq!(desktop.clipboard_delivery_audience(item.id).unwrap().0, vec![id]);
    desktop.set_device_space_role(desktop.device_id(), DeviceSpaceRole::Work).await.unwrap();
    desktop.shutdown();
}

#[tokio::test]
async fn mixed_version_revocation_forgets_hello_before_same_key_readmission() {
    let dir = tempdir().unwrap();
    let cfg = loopback_config(&dir.path().join("desktop"), "Desktop");
    let desktop = UniSyncEngine::start(cfg.clone()).await.unwrap();
    let phone = UniSyncEngine::start(loopback_config(&dir.path().join("phone"), "Phone")).await.unwrap();
    pair_personal_engines(&desktop, &phone).await;
    let id = phone.device_id();
    let circle = desktop.circle_id_and_epoch().unwrap().0;
    let mut older = phone.local_profile();
    older.app_version = "0.7.1".into();
    older.endpoints.clear();
    let observed = || {
        let raw = desktop.storage.peer_contact(circle, id).unwrap().unwrap();
        serde_json::from_str::<serde_json::Value>(&raw).unwrap()["supports_spaces"].as_bool()
    };
    assert_eq!(observed(), Some(true));
    phone.shutdown();
    desktop.revoke_device(id, "fixture").await.unwrap();
    assert_eq!(observed(), None);
    let mut signed = desktop.circle.read().unwrap().as_ref().unwrap().clone();
    let admission = signed.add_member(&desktop.identity, older.clone()).unwrap();
    desktop.apply_circle_sync(id, circle, false, vec![admission], None, CircleSyncMode::Push).await.unwrap();
    assert!(!desktop.last_known_spaces_support(&older));
    assert!(desktop.set_device_space_role(desktop.device_id(), DeviceSpaceRole::Personal).await.is_err());
    desktop.shutdown();
    drop(desktop);
    let restarted = UniSyncEngine::start(cfg).await.unwrap();
    assert!(!restarted.last_known_spaces_support(&older));
    restarted.shutdown();
}

/// Windows drop a state older than the one they show, so every change must be numbered higher.
#[tokio::test]
async fn every_spaces_change_is_numbered_higher_than_the_last() {
    let dir = tempdir().unwrap();
    let engine = UniSyncEngine::start(loopback_config(dir.path(), "Desktop")).await.unwrap();
    let mut last = engine.get_spaces_state().revision;
    let mut check = |name: &str, state: SpacesState| {
        assert!(state.revision > last, "{name}");
        last = state.revision;
        assert_eq!(engine.get_spaces_state().revision, last, "{name}");
    };
    check("spaces on", engine.set_spaces_enabled(true).unwrap());
    check("scope", engine.set_active_space_scope(SpaceScope::Both).unwrap());
    check("work safe on", engine.set_work_safe(true).unwrap());
    check("work safe off", engine.set_work_safe(false).unwrap());
    check("preferences", engine.update_spaces_preferences(Some(false), None).unwrap());
    check("role", engine.set_device_space_role(engine.device_id(), DeviceSpaceRole::Dual).await.unwrap());
    let rule = SpaceRoutingRule {
        rule_id: "a".into(),
        match_kind: SpaceRuleMatchKind::AppId,
        pattern: "a.exe".into(),
        target_space: SpaceId::Work,
        priority: 100,
        enabled: true,
    };
    check("rule saved", engine.upsert_space_routing_rule(rule).unwrap());
    check("rule deleted", engine.delete_space_routing_rule("a").unwrap());
    engine.shutdown();
}

/// A deleted rule must stop sorting clips even when other rules change at the same moment.
#[tokio::test]
async fn rule_changes_at_the_same_moment_leave_memory_matching_storage() {
    let dir = tempdir().unwrap();
    let engine = UniSyncEngine::start(loopback_config(dir.path(), "Desktop")).await.unwrap();
    let rule = |id: &str| SpaceRoutingRule {
        rule_id: id.into(),
        match_kind: SpaceRuleMatchKind::AppId,
        pattern: format!("{id}.exe"),
        target_space: SpaceId::Work,
        priority: 100,
        enabled: true,
    };
    for round in 0..50 {
        for id in ["a", "b", "c"] {
            engine.upsert_space_routing_rule(rule(id)).unwrap();
        }
        let start = std::sync::Barrier::new(4);
        std::thread::scope(|scope| {
            for id in ["a", "b", "c"] {
                let (engine, start) = (&engine, &start);
                scope.spawn(move || {
                    start.wait();
                    engine.delete_space_routing_rule(id).unwrap();
                });
            }
            start.wait();
            engine.upsert_space_routing_rule(rule("d")).unwrap();
        });
        let saved = engine.storage.list_space_routing_rules().unwrap();
        assert_eq!(engine.get_spaces_state().routing_rules, saved, "round {round}");
        assert_eq!(saved.len(), 1);
    }
    engine.shutdown();
}
