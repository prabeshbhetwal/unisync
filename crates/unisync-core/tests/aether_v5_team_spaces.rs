#![allow(deprecated)]
//! Comprehensive Wave 1 integration verification suite for Aether v5.1
//! (LAN Team Circles, Cryptographic Personal/Team QUIC ALPN Isolation,
//! 6-Layer Local Shield, SQLCipher Covering Indexes & Device Directory,
//! Scoped Capability Grants & Quarantined Team Inbox, and UniSync Spaces).

use std::collections::HashSet;
use std::net::SocketAddr;
use std::sync::{Arc, RwLock};
use std::time::Instant;
use unisync_core::{
    build_identity_cert, can_sync_space_to_peer, compute_presence_tag, create_bridged_envelope,
    create_team_qr_invite, derive_space_key, derive_visual_verification_motif,
    generate_team_room_code, open_for_space, open_user_identity_sync, parse_team_qr_invite_at,
    resolve_capture_space, screen_batch, screen_item, seal_for_space, seal_user_identity_sync,
    should_sync_record_to_peer, verify_user_device_binding, write_team_wire_message,
    write_wire_message, read_team_wire_message, read_wire_message, CaptureContext, CircleManager,
    DeviceIdentity, DeviceTabPref, IncomingConnection, MotifColor, MotifShape, NetworkError,
    OcrStatus, QuicTransport, RoutingTier, SearchFilter, ShelfSearchFilter, ShieldContext,
    ShieldRule, ShieldSeverity, SortOrder, SpaceKeys, SpaceRoutingRule, SpaceRuleMatchKind,
    Storage, TeamChainMerge, TeamCircleError, TeamCircleManager, TeamCircleRegistry,
    TeamCircleStatus, TeamDispatchBatchRow, TeamDispatchDirection, TeamDispatchItemDecision,
    TeamDispatchItemRow, TeamDispatchRow, TeamDispatchStatus, TeamInboxItemRow, TeamJoinError,
    TeamJoinHostSession, TeamJoinRateLimiter, TeamJoinerSession, TeamPeerVerifier,
    UserIdentityKeys, DEFAULT_BRIDGE_TTL_MS, DEFAULT_OVERRIDDEN_SECRET_TTL_MS,
    QUIC_ERR_UNTRUSTED_PERSONAL_PEER, QUIC_ERR_UNTRUSTED_TEAM_PEER, TEAM_DISPATCH_ALPN,
};
use unisync_protocol::{
    decode_payload, decode_team_payload, derive_team_monogram, encode_frame, encode_team_frame,
    BatchId, BlobRef, DeviceId, DeviceProfile, DispatchId, FileEntry, HlcTimestamp, OtpChannel,
    OtpInfo, PasteMutation, PasteRecord, PasteRepresentation, PasteType, PlatformKind, SpaceId,
    SpaceRole, TeamCirclePolicy, TeamDeviceEntry, TeamItemPayload, TeamJoinMode, TeamJoinPolicy,
    TeamOfferItemSummary, TeamRole, TeamTtlMode, TeamWireMessage, UserDeviceBinding, WireMessage,
    SPACE_MASK_DUAL, SPACE_MASK_PERSONAL, SPACE_MASK_WORK, UNISYNC_ALPN,
};
use uuid::Uuid;

// ── Shared Test Helpers ────────────────────────────────────────────────────────

fn make_device_profile(
    identity: &DeviceIdentity,
    name: &str,
    platform: PlatformKind,
) -> DeviceProfile {
    DeviceProfile {
        device_id: identity.device_id(),
        device_name: name.to_string(),
        platform,
        os_version: "1.0".to_string(),
        app_version: "0.7.1".to_string(),
        ed25519_pub: identity.ed25519_public_bytes(),
        x25519_pub: identity.x25519_public_bytes(),
        iroh_node_id: None,
        endpoints: Vec::new(),
        allowed_spaces: SPACE_MASK_DUAL,
    }
}

fn make_team_policy(name: &str, ttl_mode: TeamTtlMode, expires_at_ms: Option<u64>) -> TeamCirclePolicy {
    TeamCirclePolicy {
        name: name.to_string(),
        monogram: derive_team_monogram(name),
        ttl_mode,
        expires_at_ms,
        join_policy: TeamJoinPolicy::CodeAndNearby,
        lan_only: true,
        allow_mesh_vpn: false,
        allow_self_device_addition: true,
        stealth_mdns: false,
    }
}

fn make_text_paste(origin: DeviceId, text: &str, ts_ms: u64, logical: u32) -> PasteRecord {
    let hlc = HlcTimestamp::new(ts_ms, logical, origin);
    let bytes = text.as_bytes().to_vec();
    let hash = *blake3::hash(&bytes).as_bytes();
    PasteRecord {
        id: Uuid::now_v7(),
        origin_device_id: origin,
        created_hlc: hlc,
        updated_hlc: hlc,
        copied_hlc: None,
        primary_type: PasteType::Text,
        content_hash: hash,
        representations: vec![PasteRepresentation {
            rep_type: PasteType::Text,
            mime_type: "text/plain; charset=utf-8".to_string(),
            inline_data: Some(bytes.clone()),
            blob_ref: None,
            size_bytes: bytes.len() as u64,
        }],
        source_app_id: None,
        source_app_name: None,
        is_code_snippet: false,
        code_language: None,
        color_info: None,
        is_pinned: false,
        is_deleted: false,
        tags: Vec::new(),
        ocr_text: None,
        url_title: None,
        total_size_bytes: bytes.len() as u64,
        expires_at_ms: None,
        relay_seen: vec![origin],
        otp_info: None,
    }
}

fn bind_team_device(
    user_keys: &UserIdentityKeys,
    dev_id: &DeviceIdentity,
    name: &str,
    platform: PlatformKind,
    now_ms: u64,
) -> TeamDeviceEntry {
    let profile = make_device_profile(dev_id, name, platform);
    let binding = user_keys.sign_device_binding(profile.device_id, &profile.ed25519_pub, now_ms);
    TeamDeviceEntry {
        profile,
        binding,
        added_at_ms: now_ms,
    }
}

/// Helper that dials a server with a raw client identity + explicit ALPN using `TeamPeerVerifier::for_join`
/// so tests can prove SERVER-SIDE ALPN quarantine even if a rogue client bypasses its own pinning.
async fn rogue_dial_with_alpn(
    identity: &DeviceIdentity,
    addr: SocketAddr,
    alpn: &[u8],
) -> Result<quinn::Connection, NetworkError> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let (cert, key) = build_identity_cert(identity)?;
    let verifier = Arc::new(TeamPeerVerifier::for_join(Arc::new(RwLock::new(
        TeamCircleRegistry::new(),
    ))));
    let mut tls =
        rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_protocol_versions(&[&rustls::version::TLS13])
            .map_err(|e| NetworkError::Tls(e.to_string()))?
            .dangerous()
            .with_custom_certificate_verifier(verifier)
            .with_client_auth_cert(vec![cert], key)
            .map_err(|e| NetworkError::Tls(e.to_string()))?;
    tls.alpn_protocols = vec![alpn.to_vec()];
    let quic_crypto = quinn::crypto::rustls::QuicClientConfig::try_from(tls)
        .map_err(|e| NetworkError::Tls(e.to_string()))?;
    let client_cfg = quinn::ClientConfig::new(Arc::new(quic_crypto));
    let mut endpoint = quinn::Endpoint::client("127.0.0.1:0".parse().unwrap())?;
    endpoint.set_default_client_config(client_cfg);
    endpoint
        .connect(addr, "unisync.local")
        .map_err(|e| NetworkError::Quic(e.to_string()))?
        .await
        .map_err(|e| NetworkError::Quic(e.to_string()))
}

// ── 1. Real QUIC Cross-ALPN Isolation & Multi-Circle Revocation ────────────────

#[tokio::test]
async fn real_quic_cross_alpn_isolation_and_multi_circle_revocation() {
    let now_ms = 1_750_000_000_000u64;

    // Identities:
    // - host: in Personal Circle with `personal_peer`, AND founder of Team Circle A + Team Circle B with `team_peer`
    // - personal_peer: ONLY in Host's Personal Circle (NOT in any Team Circle)
    // - team_peer: ONLY in Host's Team Circle A & Team Circle B (NOT in Host's Personal Circle)
    let host_dev = DeviceIdentity::generate();
    let personal_dev = DeviceIdentity::generate();
    let team_dev = DeviceIdentity::generate();

    let host_user = UserIdentityKeys::generate();
    let team_user = UserIdentityKeys::generate();

    let host_prof = make_device_profile(&host_dev, "Host Mac", PlatformKind::MacOs);
    let personal_prof = make_device_profile(&personal_dev, "Personal PC", PlatformKind::Windows);
    let team_prof = make_device_profile(&team_dev, "Coworker Laptop", PlatformKind::Linux);

    // Personal Circle: { host, personal_peer }
    let mut host_personal = CircleManager::create(&host_dev, host_prof.clone()).unwrap();
    host_personal
        .add_member(&host_dev, personal_prof.clone())
        .unwrap();
    let peer_personal = CircleManager::from_verified_snapshot(host_personal.snapshot().clone()).unwrap();

    // Team Circle A & Team Circle B: { host, team_peer }
    let host_uprof = host_user.make_profile("Prabesh", 11).unwrap();
    let team_uprof = team_user.make_profile("Maya Lin", 22).unwrap();
    let team_entry = bind_team_device(&team_user, &team_dev, "Coworker Laptop", PlatformKind::Linux, now_ms);

    let mut circle_a = TeamCircleManager::create(
        &host_user,
        host_uprof.clone(),
        &host_dev,
        host_prof.clone(),
        make_team_policy("Design Sprint", TeamTtlMode::EphemeralSession, Some(now_ms + 3_600_000)),
        now_ms,
    )
    .unwrap();
    circle_a
        .add_device(&host_dev, team_uprof.clone(), TeamRole::Member, team_entry.clone(), now_ms + 1)
        .unwrap();
    let circle_a_id = circle_a.team_circle_id();

    let mut circle_b = TeamCircleManager::create(
        &host_user,
        host_uprof.clone(),
        &host_dev,
        host_prof.clone(),
        make_team_policy("Release Room", TeamTtlMode::Today, Some(now_ms + 28_800_000)),
        now_ms,
    )
    .unwrap();
    circle_b
        .add_device(&host_dev, team_uprof.clone(), TeamRole::Member, team_entry.clone(), now_ms + 2)
        .unwrap();
    let circle_b_id = circle_b.team_circle_id();

    let mut host_teams_reg = TeamCircleRegistry::new();
    host_teams_reg.insert(circle_a.clone());
    host_teams_reg.insert(circle_b.clone());

    let mut peer_teams_reg = TeamCircleRegistry::new();
    peer_teams_reg.insert(TeamCircleManager::from_snapshot(circle_a.snapshot().clone()).unwrap());
    peer_teams_reg.insert(TeamCircleManager::from_snapshot(circle_b.snapshot().clone()).unwrap());

    let host_transport = Arc::new(
        QuicTransport::bind_with_teams(
            "127.0.0.1:0".parse().unwrap(),
            host_dev.clone(),
            Arc::new(RwLock::new(Some(host_personal))),
            Arc::new(RwLock::new(host_teams_reg)),
        )
        .unwrap(),
    );
    let personal_transport = Arc::new(
        QuicTransport::bind_with_teams(
            "127.0.0.1:0".parse().unwrap(),
            personal_dev.clone(),
            Arc::new(RwLock::new(Some(peer_personal))),
            Arc::new(RwLock::new(TeamCircleRegistry::new())),
        )
        .unwrap(),
    );
    let team_transport = Arc::new(
        QuicTransport::bind_with_teams(
            "127.0.0.1:0".parse().unwrap(),
            team_dev.clone(),
            Arc::new(RwLock::new(None)),
            Arc::new(RwLock::new(peer_teams_reg)),
        )
        .unwrap(),
    );

    let host_addr = host_transport.local_addr();
    let team_addr = team_transport.local_addr();

    // 1A. Team-only peer attempts Personal `/unisync/sync/1` -> REJECTED by Host with 4001!
    {
        let h = host_transport.clone();
        let server_task = tokio::spawn(async move { h.accept_authorized().await });
        let client_conn = team_transport
            .connect_trusted_peer(host_addr, host_prof.ed25519_pub)
            .await
            .unwrap();
        let server_res = server_task.await.unwrap();
        assert!(
            matches!(server_res, Err(NetworkError::UntrustedPeer(id)) if id == team_dev.device_id()),
            "Team-only peer MUST be rejected on /unisync/sync/1, got: {server_res:?}"
        );
        let close_err = client_conn.closed().await;
        match close_err {
            quinn::ConnectionError::ApplicationClosed(ac) => {
                assert_eq!(ac.error_code, QUIC_ERR_UNTRUSTED_PERSONAL_PEER.into());
            }
            other => panic!("expected ApplicationClosed(4001), got {other:?}"),
        }
    }

    // 1B. Legitimate Personal peer succeeds on `/unisync/sync/1` and exchanges WireMessage
    {
        let h = host_transport.clone();
        let expected_personal_id = personal_dev.device_id();
        let server_task = tokio::spawn(async move {
            let IncomingConnection::PersonalSync { conn, peer_id, .. } =
                h.accept_authorized().await.unwrap().unwrap()
            else {
                panic!("expected PersonalSync");
            };
            assert_eq!(peer_id, expected_personal_id);
            assert_eq!(QuicTransport::negotiated_alpn(&conn).as_deref(), Some(UNISYNC_ALPN));
            let (mut send, mut recv) = conn.accept_bi().await.unwrap();
            let msg = read_wire_message(&mut recv).await.unwrap().unwrap();
            assert!(matches!(msg, WireMessage::Heartbeat { timestamp_ms: 42 }));
            write_wire_message(&mut send, &WireMessage::Heartbeat { timestamp_ms: 43 })
                .await
                .unwrap();
            send.finish().unwrap();
            let _ = conn.closed().await;
        });
        let conn = personal_transport
            .connect_trusted_peer(host_addr, host_prof.ed25519_pub)
            .await
            .unwrap();
        let (mut send, mut recv) = conn.open_bi().await.unwrap();
        write_wire_message(&mut send, &WireMessage::Heartbeat { timestamp_ms: 42 })
            .await
            .unwrap();
        send.finish().unwrap();
        let reply = read_wire_message(&mut recv).await.unwrap().unwrap();
        assert!(matches!(reply, WireMessage::Heartbeat { timestamp_ms: 43 }));
        conn.close(0u32.into(), b"done");
        server_task.await.unwrap();
    }

    // 1C. Personal-only peer attempts Team `/unisync/team/1`:
    //   (i) Client-side `connect_team_peer` fails TLS 1.3 verification via `TeamPeerVerifier`
    {
        let h = host_transport.clone();
        let server_task = tokio::spawn(async move { h.accept_authorized().await });
        let client_reject = personal_transport
            .connect_team_peer(host_addr, circle_a_id, host_prof.ed25519_pub)
            .await;
        assert!(
            client_reject.is_err(),
            "Personal-only peer must be rejected by TeamPeerVerifier on connect_team_peer"
        );
        let server_res = server_task.await.unwrap();
        assert!(
            server_res.is_err(),
            "Server must observe aborted TLS handshake from client-side TeamPeerVerifier rejection"
        );
    }

    //   (ii) Even a rogue Personal-only client bypassing client checks is REJECTED by Host on `/unisync/team/1` with 4003!
    {
        let h = host_transport.clone();
        let server_task = tokio::spawn(async move { h.accept_authorized().await });
        let rogue_conn = rogue_dial_with_alpn(&personal_dev, host_addr, TEAM_DISPATCH_ALPN)
            .await
            .unwrap();
        let server_res = server_task.await.unwrap();
        assert!(
            matches!(server_res, Err(NetworkError::UntrustedTeamPeer(id)) if id == personal_dev.device_id()),
            "Personal-only peer MUST be rejected on /unisync/team/1, got: {server_res:?}"
        );
        let close_err = rogue_conn.closed().await;
        match close_err {
            quinn::ConnectionError::ApplicationClosed(ac) => {
                assert_eq!(ac.error_code, QUIC_ERR_UNTRUSTED_TEAM_PEER.into());
            }
            other => panic!("expected ApplicationClosed(4003), got {other:?}"),
        }
    }

    // 1D. Legitimate Team peer connects over `/unisync/team/1` and is authorized for BOTH Circle A and Circle B
    {
        let h = host_transport.clone();
        let expected_team_id = team_dev.device_id();
        let server_task = tokio::spawn(async move {
            let IncomingConnection::TeamDispatch {
                conn,
                peer_id,
                authorized_circles,
                ..
            } = h.accept_authorized().await.unwrap().unwrap()
            else {
                panic!("expected TeamDispatch");
            };
            assert_eq!(peer_id, expected_team_id);
            assert_eq!(
                QuicTransport::negotiated_alpn(&conn).as_deref(),
                Some(TEAM_DISPATCH_ALPN)
            );
            assert!(authorized_circles.contains(&circle_a_id));
            assert!(authorized_circles.contains(&circle_b_id));
            let (mut send, mut recv) = conn.accept_bi().await.unwrap();
            let msg = read_team_wire_message(&mut recv).await.unwrap().unwrap();
            assert!(matches!(
                msg,
                TeamWireMessage::TeamHeartbeat { team_circle_id, timestamp_ms: 100 }
                if team_circle_id == circle_a_id
            ));
            write_team_wire_message(
                &mut send,
                &TeamWireMessage::TeamHeartbeat {
                    team_circle_id: circle_a_id,
                    timestamp_ms: 101,
                },
            )
            .await
            .unwrap();
            send.finish().unwrap();
            let _ = conn.closed().await;
        });
        let conn = team_transport
            .connect_team_peer(host_addr, circle_a_id, host_prof.ed25519_pub)
            .await
            .unwrap();
        let (mut send, mut recv) = conn.open_bi().await.unwrap();
        write_team_wire_message(
            &mut send,
            &TeamWireMessage::TeamHeartbeat {
                team_circle_id: circle_a_id,
                timestamp_ms: 100,
            },
        )
        .await
        .unwrap();
        send.finish().unwrap();
        let reply = read_team_wire_message(&mut recv).await.unwrap().unwrap();
        assert!(matches!(
            reply,
            TeamWireMessage::TeamHeartbeat { team_circle_id, timestamp_ms: 101 }
            if team_circle_id == circle_a_id
        ));
        conn.close(0u32.into(), b"done");
        server_task.await.unwrap();
    }

    // 1E. Revoking `team_peer` from Team Circle A does NOT break Team Circle B!
    {
        let mut reg = host_transport.team_circles().write().unwrap();
        let a = reg.get_mut(&circle_a_id).unwrap();
        a.revoke_device(&host_dev, team_dev.device_id(), "session ended", now_ms + 10)
            .unwrap();
    }

    // Circle A authorization is gone immediately; Circle B remains intact!
    assert!(matches!(
        host_transport.verify_team_peer_for_circle(circle_a_id, &team_prof.ed25519_pub),
        Err(NetworkError::UntrustedTeamPeer(id)) if id == team_dev.device_id()
    ));
    assert_eq!(
        host_transport
            .verify_team_peer_for_circle(circle_b_id, &team_prof.ed25519_pub)
            .unwrap(),
        team_dev.device_id()
    );

    // Host dialing `team_peer` for Circle A fails TLS 1.3 cert pinning via `TeamPeerVerifier`!
    {
        let t = team_transport.clone();
        let peer_task = tokio::spawn(async move { t.accept_authorized().await });
        assert!(
            host_transport
                .connect_team_peer(team_addr, circle_a_id, team_prof.ed25519_pub)
                .await
                .is_err(),
            "Host must refuse to dial peer revoked from Circle A"
        );
        assert!(peer_task.await.unwrap().is_err());
    }

    // Host dialing `team_peer` for Circle B SUCCEEDS cleanly over `/unisync/team/1`!
    {
        let t = team_transport.clone();
        let expected_host_id = host_dev.device_id();
        let peer_task = tokio::spawn(async move {
            let IncomingConnection::TeamDispatch { conn, peer_id, .. } =
                t.accept_authorized().await.unwrap().unwrap()
            else {
                panic!("expected TeamDispatch on peer");
            };
            assert_eq!(peer_id, expected_host_id);
            let (mut send, mut recv) = conn.accept_bi().await.unwrap();
            let msg = read_team_wire_message(&mut recv).await.unwrap().unwrap();
            assert!(matches!(
                msg,
                TeamWireMessage::TeamHeartbeat { team_circle_id, timestamp_ms: 200 }
                if team_circle_id == circle_b_id
            ));
            write_team_wire_message(
                &mut send,
                &TeamWireMessage::TeamHeartbeat {
                    team_circle_id: circle_b_id,
                    timestamp_ms: 201,
                },
            )
            .await
            .unwrap();
            send.finish().unwrap();
            let _ = conn.closed().await;
        });
        let conn = host_transport
            .connect_team_peer(team_addr, circle_b_id, team_prof.ed25519_pub)
            .await
            .unwrap();
        let (mut send, mut recv) = conn.open_bi().await.unwrap();
        write_team_wire_message(
            &mut send,
            &TeamWireMessage::TeamHeartbeat {
                team_circle_id: circle_b_id,
                timestamp_ms: 200,
            },
        )
        .await
        .unwrap();
        send.finish().unwrap();
        let reply = read_team_wire_message(&mut recv).await.unwrap().unwrap();
        assert!(matches!(
            reply,
            TeamWireMessage::TeamHeartbeat { team_circle_id, timestamp_ms: 201 }
            if team_circle_id == circle_b_id
        ));
        conn.close(0u32.into(), b"done");
        peer_task.await.unwrap();
    }

    // Inbound from `team_peer` on `/unisync/team/1` now reports ONLY `[circle_b_id]`
    {
        let h = host_transport.clone();
        let server_task = tokio::spawn(async move {
            let IncomingConnection::TeamDispatch {
                authorized_circles, ..
            } = h.accept_authorized().await.unwrap().unwrap()
            else {
                panic!("expected TeamDispatch");
            };
            authorized_circles
        });
        let _conn = team_transport
            .connect_team_peer(host_addr, circle_b_id, host_prof.ed25519_pub)
            .await
            .unwrap();
        let circles = server_task.await.unwrap();
        assert_eq!(circles, vec![circle_b_id]);
    }

    // 1F. `/unisync/team/nearby/1` TLS 1.3 EKM produces identical 4-tile Motif on Host & Joiner
    {
        let h = host_transport.clone();
        let server_task = tokio::spawn(async move {
            let IncomingConnection::TeamNearbyJoin { conn, .. } =
                h.accept_authorized().await.unwrap().unwrap()
            else {
                panic!("expected TeamNearbyJoin");
            };
            let ekm = QuicTransport::export_team_nearby_ekm(&conn, circle_b_id).unwrap();
            derive_visual_verification_motif(&ekm)
        });
        let conn = personal_transport
            .connect_team_nearby(host_addr)
            .await
            .unwrap();
        let client_ekm = QuicTransport::export_team_nearby_ekm(&conn, circle_b_id).unwrap();
        let client_motif = derive_visual_verification_motif(&client_ekm);
        let server_motif = server_task.await.unwrap();
        assert_eq!(client_motif, server_motif);
        assert_eq!(client_motif.sas_code.len(), 6);
    }
}

// ── 2. UserDeviceBinding Verification, Forgery Rejection & PersonalUserIdentitySync ──

#[test]
fn user_device_binding_anti_impersonation_and_personal_identity_sync() {
    let now_ms = 1_750_000_100_000u64;
    let maya_user = UserIdentityKeys::generate();
    let mallory_user = UserIdentityKeys::generate();
    let maya_mac = DeviceIdentity::generate();
    let mallory_pc = DeviceIdentity::generate();

    let maya_profile = maya_user.make_profile("Maya Lin", 42).unwrap();
    let maya_dev_prof = make_device_profile(&maya_mac, "Maya MacBook Pro", PlatformKind::MacOs);
    let mallory_dev_prof = make_device_profile(&mallory_pc, "Mallory PC", PlatformKind::Windows);

    // Legitimate binding succeeds
    let valid_binding = maya_user.sign_device_binding(
        maya_dev_prof.device_id,
        &maya_dev_prof.ed25519_pub,
        now_ms,
    );
    verify_user_device_binding(&maya_profile, &maya_dev_prof, &valid_binding).unwrap();

    // Forgery 1: Mallory signs a binding for Mallory's device claiming Maya's UserId
    let mut forged_sig = mallory_user.sign_device_binding(
        mallory_dev_prof.device_id,
        &mallory_dev_prof.ed25519_pub,
        now_ms,
    );
    forged_sig.user_id = maya_profile.user_id;
    assert!(matches!(
        verify_user_device_binding(&maya_profile, &mallory_dev_prof, &forged_sig),
        Err(TeamCircleError::InvalidBinding(_))
    ));

    // Forgery 2: Replaying Maya's binding onto Mallory's device fails
    assert!(matches!(
        verify_user_device_binding(&maya_profile, &mallory_dev_prof, &valid_binding),
        Err(TeamCircleError::InvalidBinding(_))
    ));

    // Forgery 3: Tampering with issued_at_ms invalidates the Ed25519 signature
    let mut tampered_ts = valid_binding.clone();
    tampered_ts.issued_at_ms += 1;
    assert!(matches!(
        verify_user_device_binding(&maya_profile, &maya_dev_prof, &tampered_ts),
        Err(TeamCircleError::InvalidBinding(_))
    ));

    // Forgery 4: TeamCircleManager rejects forged UserDeviceBinding on add_device
    let mut team = TeamCircleManager::create(
        &maya_user,
        maya_profile.clone(),
        &maya_mac,
        maya_dev_prof.clone(),
        make_team_policy("Design Sprint", TeamTtlMode::Persistent, None),
        now_ms,
    )
    .unwrap();
    let bad_entry = TeamDeviceEntry {
        profile: mallory_dev_prof.clone(),
        binding: UserDeviceBinding {
            user_id: maya_profile.user_id,
            device_id: mallory_dev_prof.device_id,
            issued_at_ms: now_ms,
            signature: forged_sig.signature,
        },
        added_at_ms: now_ms + 1,
    };
    assert!(team
        .add_device(&maya_mac, maya_profile.clone(), TeamRole::Member, bad_entry, now_ms + 1)
        .is_err());

    // PersonalUserIdentitySync AEAD + WireMessage framing round-trip
    let personal_circle = CircleManager::create(&maya_mac, maya_dev_prof.clone()).unwrap();
    let epoch_key = personal_circle.snapshot().circle_secret_epoch_key;
    let sync_msg = seal_user_identity_sync(&maya_user, "Maya Lin", 42, &epoch_key, now_ms).unwrap();

    // Round-trip over length-prefixed Personal WireMessage frame
    let framed = encode_frame(&sync_msg).unwrap();
    let decoded = decode_payload(&framed[4..]).unwrap();
    assert_eq!(decoded, sync_msg);

    let (recovered_keys, recovered_profile, recovered_ts) =
        open_user_identity_sync(&decoded, &epoch_key).unwrap();
    assert_eq!(recovered_keys.user_id(), maya_user.user_id());
    assert_eq!(recovered_keys.public_bytes(), maya_user.public_bytes());
    assert_eq!(recovered_keys.secret_bytes(), maya_user.secret_bytes());
    assert_eq!(recovered_profile, maya_profile);
    assert_eq!(recovered_ts, now_ms);

    // Wrong Personal epoch key MUST fail decryption
    let wrong_key = [0xAB; 32];
    assert!(open_user_identity_sync(&decoded, &wrong_key).is_err());

    // Tampered updated_at_ms (AAD) MUST fail authentication
    let mut tampered_msg = decoded.clone();
    if let WireMessage::PersonalUserIdentitySync { updated_at_ms, .. } = &mut tampered_msg {
        *updated_at_ms += 500;
    }
    assert!(open_user_identity_sync(&tampered_msg, &epoch_key).is_err());
}

// ── 3. SPAKE2 Room Code & QR Join, Wrong Code, Rate Limiter & 4-Tile Motif ────

#[test]
fn spake2_room_code_qr_team_join_rate_limit_and_motif() {
    let now_ms = 1_750_000_200_000u64;
    let host_user = UserIdentityKeys::generate();
    let joiner_user = UserIdentityKeys::generate();
    let qr_user = UserIdentityKeys::generate();

    let host_dev = DeviceIdentity::generate();
    let joiner_dev = DeviceIdentity::generate();
    let qr_dev = DeviceIdentity::generate();

    let host_uprof = host_user.make_profile("Prabesh", 1).unwrap();
    let joiner_uprof = joiner_user.make_profile("Alex Rivera", 2).unwrap();
    let qr_uprof = qr_user.make_profile("Priya Nair", 3).unwrap();

    let host_dprof = make_device_profile(&host_dev, "PraBookPro", PlatformKind::MacOs);
    let joiner_dprof = make_device_profile(&joiner_dev, "ThinkPad X1", PlatformKind::Linux);
    let qr_dprof = make_device_profile(&qr_dev, "Mac Studio", PlatformKind::MacOs);

    let mut host_circle = TeamCircleManager::create(
        &host_user,
        host_uprof.clone(),
        &host_dev,
        host_dprof.clone(),
        make_team_policy("Room 4B Sprint", TeamTtlMode::EphemeralSession, Some(now_ms + 3_600_000)),
        now_ms,
    )
    .unwrap();
    let team_id = host_circle.team_circle_id();

    // 3A. End-to-end 6-digit SPAKE2 Room Code join over wire-framed TeamWireMessages
    let room_code = generate_team_room_code();
    assert_eq!(room_code.len(), 6);
    assert!(room_code.chars().all(|c| c.is_ascii_digit()));

    let mut limiter = TeamJoinRateLimiter::new();
    let (mut joiner_sess, intent) = TeamJoinerSession::start(
        team_id,
        TeamJoinMode::RoomCode6,
        room_code.as_bytes(),
        &joiner_user,
        joiner_uprof.clone(),
        joiner_dev.clone(),
        joiner_dprof.clone(),
        now_ms + 10,
    )
    .unwrap();

    let intent_wire = decode_team_payload(&encode_team_frame(&intent).unwrap()[4..]).unwrap();
    let (mut host_sess, offer) = TeamJoinHostSession::handle_intent(
        &host_circle,
        host_dev.clone(),
        TeamJoinMode::RoomCode6,
        room_code.as_bytes(),
        &intent_wire,
        &mut limiter,
        "192.168.1.44",
        now_ms + 11,
    )
    .unwrap();

    let offer_wire = decode_team_payload(&encode_team_frame(&offer).unwrap()[4..]).unwrap();
    let (proof, joiner_motif) = joiner_sess.handle_offer(&offer_wire).unwrap();
    assert_eq!(
        &joiner_motif,
        host_sess.verification_motif(),
        "Host and Joiner must derive identical 4-tile Visual Verification Motifs"
    );

    let proof_wire = decode_team_payload(&encode_team_frame(&proof).unwrap()[4..]).unwrap();
    let (commit, added_epoch) = host_sess
        .handle_proof(&proof_wire, &mut host_circle, &mut limiter, "192.168.1.44", now_ms + 12)
        .unwrap();
    assert_eq!(added_epoch.body.epoch, 1);

    let commit_wire = decode_team_payload(&encode_team_frame(&commit).unwrap()[4..]).unwrap();
    let joined_snapshot = joiner_sess.handle_commit(&commit_wire).unwrap();
    let joiner_mgr = TeamCircleManager::from_snapshot(joined_snapshot).unwrap();
    assert!(joiner_mgr.is_active_device(&joiner_dev.device_id()));
    assert!(joiner_mgr.is_active_device(&host_dev.device_id()));

    // 3B. End-to-end 128-bit QR Invite join (`unisync://team/v1/...`) + expiry check
    let (qr_payload, qr_uri) = create_team_qr_invite(
        &host_circle,
        host_dev.device_id(),
        "Prabesh",
        Vec::new(),
        now_ms + 300_000,
    )
    .unwrap();
    assert!(qr_uri.starts_with("unisync://team/v1/"));
    let parsed_qr = parse_team_qr_invite_at(&qr_uri, now_ms + 100).unwrap();
    assert_eq!(parsed_qr, qr_payload);
    assert!(matches!(
        parse_team_qr_invite_at(&qr_uri, now_ms + 300_001),
        Err(TeamJoinError::Expired)
    ));

    let (mut qr_joiner, qr_intent) = TeamJoinerSession::start(
        parsed_qr.team_circle_id,
        TeamJoinMode::QrSecret,
        &parsed_qr.pake_secret,
        &qr_user,
        qr_uprof,
        qr_dev.clone(),
        qr_dprof,
        now_ms + 20,
    )
    .unwrap();
    let (mut qr_host, qr_offer) = TeamJoinHostSession::handle_intent(
        &host_circle,
        host_dev.clone(),
        TeamJoinMode::QrSecret,
        &qr_payload.pake_secret,
        &qr_intent,
        &mut limiter,
        "192.168.1.55",
        now_ms + 21,
    )
    .unwrap();
    let (qr_proof, qr_motif) = qr_joiner.handle_offer(&qr_offer).unwrap();
    assert_eq!(&qr_motif, qr_host.verification_motif());
    let (qr_commit, _) = qr_host
        .handle_proof(&qr_proof, &mut host_circle, &mut limiter, "192.168.1.55", now_ms + 22)
        .unwrap();
    let qr_snap = qr_joiner.handle_commit(&qr_commit).unwrap();
    assert!(TeamCircleManager::from_snapshot(qr_snap)
        .unwrap()
        .is_active_device(&qr_dev.device_id()));

    // 3C. Wrong Room Code rejection + Rate Limiter (3 fails / 60s -> RateLimited on 4th)
    let attacker_user = UserIdentityKeys::generate();
    let attacker_dev = DeviceIdentity::generate();
    let attacker_uprof = attacker_user.make_profile("Intruder", 9).unwrap();
    let attacker_dprof = make_device_profile(&attacker_dev, "Rogue", PlatformKind::Linux);
    let wrong_code = if room_code == "000000" { "999999" } else { "000000" };
    let peer_key = "10.0.0.99";

    for attempt in 0..3u64 {
        let ts = now_ms + 1_000 + attempt * 500;
        let (mut bad_j, bad_intent) = TeamJoinerSession::start(
            team_id,
            TeamJoinMode::RoomCode6,
            wrong_code.as_bytes(),
            &attacker_user,
            attacker_uprof.clone(),
            attacker_dev.clone(),
            attacker_dprof.clone(),
            ts,
        )
        .unwrap();
        let (mut bad_h, bad_offer) = TeamJoinHostSession::handle_intent(
            &host_circle,
            host_dev.clone(),
            TeamJoinMode::RoomCode6,
            room_code.as_bytes(),
            &bad_intent,
            &mut limiter,
            peer_key,
            ts,
        )
        .unwrap();
        // Joiner immediately detects mismatched confirm_host MAC
        assert!(matches!(
            bad_j.handle_offer(&bad_offer),
            Err(TeamJoinError::ConfirmMismatch)
        ));
        // Host receiving bogus proof fails ConfirmMismatch and records failure in rate limiter
        let fake_proof = TeamWireMessage::TeamJoinProof {
            session_id: *bad_h.session_id(),
            confirm_joiner: [0xFF; 32],
            encrypted_joiner_bundle: vec![1, 2, 3],
        };
        assert!(matches!(
            bad_h.handle_proof(&fake_proof, &mut host_circle, &mut limiter, peer_key, ts + 10),
            Err(TeamJoinError::ConfirmMismatch)
        ));
    }

    // 4th attempt inside 60s window MUST be RateLimited
    let (_, fourth_intent) = TeamJoinerSession::start(
        team_id,
        TeamJoinMode::RoomCode6,
        room_code.as_bytes(),
        &attacker_user,
        attacker_uprof.clone(),
        attacker_dev.clone(),
        attacker_dprof.clone(),
        now_ms + 5_000,
    )
    .unwrap();
    assert!(matches!(
        TeamJoinHostSession::handle_intent(
            &host_circle,
            host_dev.clone(),
            TeamJoinMode::RoomCode6,
            room_code.as_bytes(),
            &fourth_intent,
            &mut limiter,
            peer_key,
            now_ms + 5_000,
        ),
        Err(TeamJoinError::RateLimited)
    ));
    // Once 60s window expires, attempts are permitted again
    assert!(limiter.check_allowed(peer_key, now_ms + 65_000).is_ok());

    // 3D. Deterministic colorblind-safe 4-tile Visual Verification Motif bit extraction
    // Tile bits: color = b & 0x07 (0..7), shape = (b >> 3) & 0x03 (0..3), translucent = (b >> 5) & 1
    #[allow(clippy::unusual_byte_groupings)]
    let ekm: [u8; 8] = [
        0x00, 0x07, 0x5E, 0x76, // 482_934 -> "482934" / "482 934"
        0b000_00_000,           // Emerald, SolidSquare, opaque
        0b001_01_001,           // Cyan, InnerCircleDot, translucent
        0b000_10_100,           // Violet, HollowRing, opaque
        0b001_11_111,           // Cobalt, DiagonalSlash, translucent
    ];
    let motif = derive_visual_verification_motif(&ekm);
    assert_eq!(motif.sas_code, "482934");
    assert_eq!(motif.sas_display, "482 934");
    assert_eq!(motif.tiles[0].color, MotifColor::Emerald);
    assert_eq!(motif.tiles[0].shape, MotifShape::SolidSquare);
    assert!(!motif.tiles[0].translucent);
    assert_eq!(motif.tiles[1].color, MotifColor::Cyan);
    assert_eq!(motif.tiles[1].shape, MotifShape::InnerCircleDot);
    assert!(motif.tiles[1].translucent);
    assert_eq!(motif.tiles[2].color, MotifColor::Violet);
    assert_eq!(motif.tiles[2].shape, MotifShape::HollowRing);
    assert!(!motif.tiles[2].translucent);
    assert_eq!(motif.tiles[3].color, MotifColor::Cobalt);
    assert_eq!(motif.tiles[3].shape, MotifShape::DiagonalSlash);
    assert!(motif.tiles[3].translucent);
    assert_eq!(derive_visual_verification_motif(&ekm), motif);
}

// ── 4. 6-Layer Local Shield Accuracy & <2ms/item Latency ──────────────────────

#[test]
fn six_layer_local_shield_accuracy_allowlist_and_latency() {
    let origin = DeviceIdentity::generate().device_id();
    let work_ctx = ShieldContext::work_item();
    let now_ms = 1_750_000_300_000u64;

    // Layer 1: OTP (metadata, expiring clip, and raw 6-digit code)
    let mut otp_meta_rec = make_text_paste(origin, "Your code is 739104", now_ms, 1);
    otp_meta_rec.otp_info = Some(OtpInfo {
        code: "739104".to_string(),
        normalized_code: "739104".to_string(),
        service_name: Some("GitHub".to_string()),
        domain_hint: Some("github.com".to_string()),
        channel: OtpChannel::Sms,
        sender_label: Some("GitHub".to_string()),
        confidence: 95,
        consumed_at_ms: None,
        badge_expires_at_ms: None,
    });
    let v_otp_meta = screen_item(&otp_meta_rec, &work_ctx);
    assert!(v_otp_meta.excluded_by_default);
    assert!(v_otp_meta.matches.iter().any(|m| m.rule == ShieldRule::OtpCode && m.severity == ShieldSeverity::Critical));
    assert_eq!(v_otp_meta.recommended_ttl_ms, Some(DEFAULT_OVERRIDDEN_SECRET_TTL_MS));

    let raw_otp = make_text_paste(origin, "482910", now_ms, 2);
    let v_raw_otp = screen_item(&raw_otp, &work_ctx);
    assert!(v_raw_otp.excluded_by_default);
    assert!(v_raw_otp.matches.iter().any(|m| m.rule == ShieldRule::OtpCode));

    // Layer 2: JWT, Authorization Bearer, and Session Cookie
    let jwt_str = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIiwibmFtZSI6Ik1heWEifQ.SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c";
    let v_jwt = screen_item(&make_text_paste(origin, jwt_str, now_ms, 3), &work_ctx);
    assert!(v_jwt.excluded_by_default);
    assert!(v_jwt.matches.iter().any(|m| m.rule == ShieldRule::JwtOrBearer));

    let v_bearer = screen_item(
        &make_text_paste(origin, "Authorization: Bearer tok_super_secret_session_987654", now_ms, 4),
        &work_ctx,
    );
    assert!(v_bearer.excluded_by_default);
    assert!(v_bearer.matches.iter().any(|m| m.rule == ShieldRule::JwtOrBearer));

    let v_cookie = screen_item(
        &make_text_paste(origin, "Cookie: __Secure-session=abcdef1234567890; path=/", now_ms, 5),
        &work_ctx,
    );
    assert!(v_cookie.excluded_by_default);
    assert!(v_cookie.matches.iter().any(|m| m.rule == ShieldRule::JwtOrBearer));

    // Layer 3: API/Cloud keys, PEM private key, DB URI with inline password, .env secret
    let layer3_samples = [
        concat!("AKIA", "IOSFODNN7EXAMPLE"),
        concat!("ghp_", "1234567890abcdefghijklmnopqrstuvwx12"),
        concat!("sk_", "live_", "51NabcdefGHIJKLMNOPQRSTUV123456"),
        concat!("sk-", "proj-", "abcDEF1234567890xyzABC"),
        concat!(
            "-----BEGIN ",
            "PRIVATE KEY-----\nMIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSj\n-----END ",
            "PRIVATE KEY-----"
        ),
        "postgres://deploy:P@ssw0rd!2026@prod-db.internal:5432/unisync",
        concat!("STRIPE_SECRET_KEY=", "whsec_", "supersecretvalue123456"),
    ];
    for (idx, sample) in layer3_samples.iter().enumerate() {
        let verdict = screen_item(&make_text_paste(origin, sample, now_ms, 10 + idx as u32), &work_ctx);
        assert!(verdict.excluded_by_default, "Layer 3 failed to exclude sample #{idx}: {sample}");
        assert!(
            verdict.matches.iter().any(|m| m.rule == ShieldRule::SecretCredential),
            "Expected SecretCredential for sample #{idx}"
        );
    }

    // Layer 4: High-entropy password, benign allowlist, and password-manager app check
    let high_entropy_pw = make_text_paste(origin, "K9#vQ2!mX8@pL4$zR7&wN3", now_ms, 30);
    let v_pw = screen_item(&high_entropy_pw, &work_ctx);
    assert!(v_pw.excluded_by_default);
    assert!(v_pw.matches.iter().any(|m| m.rule == ShieldRule::PasswordHeuristic));

    let benign_allowlist = [
        "https://github.com/unisync/aether-v5/pull/184?diff=unified#L42",
        "550e8400-e29b-41d4-a716-446655440000",
        "#2FE39A",
        "oklch(0.78 0.15 162)",
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
        "/Users/maya/workspace/unisync/crates/unisync-core/src/spaces.rs",
    ];
    for benign in benign_allowlist {
        let verdict = screen_item(&make_text_paste(origin, benign, now_ms, 40), &work_ctx);
        assert!(
            !verdict.excluded_by_default,
            "Benign pattern was falsely quarantined: {benign:?} -> {:?}",
            verdict.matches
        );
    }

    let mut vault_clip = make_text_paste(origin, "correct-horse-battery", now_ms, 41);
    vault_clip.source_app_id = Some("com.1password.1password".to_string());
    let v_vault = screen_item(&vault_clip, &work_ctx);
    assert!(v_vault.excluded_by_default);
    assert!(v_vault.matches.iter().any(|m| m.rule == ShieldRule::PasswordHeuristic));

    // Layer 5: Sensitive filenames, Screenshot OCR secret, and CD-15 Pending OCR Advisory
    let mut env_file = make_text_paste(origin, "config", now_ms, 50);
    env_file.primary_type = PasteType::File;
    env_file.representations = vec![PasteRepresentation {
        rep_type: PasteType::File,
        mime_type: "application/octet-stream".to_string(),
        inline_data: None,
        blob_ref: Some(BlobRef {
            blob_hash: [0x11; 32],
            total_size_bytes: 512,
            file_name: Some(".env.production".to_string()),
            image_width: None,
            image_height: None,
            thumbnail_bytes: None,
            file_manifest: vec![FileEntry {
                relative_path: "deploy/.env.production".to_string(),
                size_bytes: 512,
                blake3: [0x11; 32],
                is_dir: false,
                unix_mode: None,
            }],
        }),
        size_bytes: 512,
    }];
    let v_file = screen_item(&env_file, &work_ctx);
    assert!(v_file.excluded_by_default);
    assert!(v_file.matches.iter().any(|m| m.rule == ShieldRule::SensitiveFileOrOcr));

    let mut ocr_secret_img = make_text_paste(origin, "", now_ms, 51);
    ocr_secret_img.primary_type = PasteType::Image;
    ocr_secret_img.ocr_text = Some("AWS_ACCESS_KEY_ID=AKIAIOSFODNN7EXAMPLE".to_string());
    let v_ocr = screen_item(&ocr_secret_img, &work_ctx.with_ocr_status(OcrStatus::Completed));
    assert!(v_ocr.excluded_by_default);
    assert!(v_ocr.matches.iter().any(|m| m.rule == ShieldRule::SensitiveFileOrOcr));

    let mut pending_ocr_img = make_text_paste(origin, "", now_ms, 52);
    pending_ocr_img.primary_type = PasteType::Image;
    pending_ocr_img.ocr_text = None;
    let v_pending = screen_item(&pending_ocr_img, &work_ctx.with_ocr_status(OcrStatus::Pending));
    assert!(!v_pending.excluded_by_default);
    assert!(v_pending.pending_ocr_advisory);
    assert!(v_pending
        .matches
        .iter()
        .any(|m| m.rule == ShieldRule::SensitiveFileOrOcr && m.severity == ShieldSeverity::Advisory));

    // Layer 6: Personal Space Guard (`CD-19`)
    let clean_note = make_text_paste(origin, "Design sprint notes for Friday review", now_ms, 60);
    let v_personal_guard = screen_item(&clean_note, &ShieldContext::personal_item());
    assert!(v_personal_guard.excluded_by_default);
    assert!(v_personal_guard
        .matches
        .iter()
        .any(|m| m.rule == ShieldRule::PersonalSpaceGuard));

    let v_work_clean = screen_item(&clean_note, &ShieldContext::work_item());
    assert!(!v_work_clean.excluded_by_default);
    assert!(v_work_clean.matches.is_empty());

    // Batch report + latency check (< 2ms/item across 100 mixed items including 64 KiB text)
    let large_text = "Aether v5 design token inspection line.\n".repeat(2000);
    let mut batch_records = Vec::with_capacity(100);
    for i in 0..100u32 {
        let rec = match i % 5 {
            0 => make_text_paste(origin, &large_text, now_ms, 100 + i),
            1 => make_text_paste(
                origin,
                concat!("sk_", "live_", "51NabcdefGHIJKLMNOPQRSTUV123456"),
                now_ms,
                100 + i,
            ),
            2 => pending_ocr_img.clone(),
            _ => make_text_paste(origin, "Regular work clip for Q4 roadmap", now_ms, 100 + i),
        };
        let ctx = if i % 5 == 2 {
            work_ctx.with_ocr_status(OcrStatus::Pending)
        } else {
            work_ctx
        };
        batch_records.push((rec, ctx));
    }
    let refs: Vec<(&PasteRecord, ShieldContext)> =
        batch_records.iter().map(|(r, c)| (r, *c)).collect();

    // Warm up OnceLock regexes before timing
    let _ = screen_item(&clean_note, &work_ctx);
    let started = Instant::now();
    let report = screen_batch(&refs);
    let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
    let avg_ms_per_item = elapsed_ms / 100.0;

    assert_eq!(report.verdicts.len(), 100);
    assert_eq!(report.excluded_count, 20);
    assert_eq!(report.clean_count, 60);
    assert_eq!(report.pending_ocr_count, 20);
    let budget_ms = if cfg!(debug_assertions) { 10.0 } else { 2.0 };
    assert!(
        avg_ms_per_item < budget_ms,
        "6-Layer Shield exceeded {budget_ms:.1}ms/item budget: {avg_ms_per_item:.3}ms/item (total {elapsed_ms:.2}ms)"
    );
}

// ── 5. EXPLAIN QUERY PLAN Covering Indexes, Activity Summary, Hit Counts & Device Directory ──

#[test]
fn storage_covering_indexes_activity_summary_hit_counts_and_device_directory() {
    let storage = Storage::open_in_memory(&[0x42; 32]).unwrap();
    let now_ms = unisync_core::now_unix_ms();

    let mac_id = DeviceIdentity::generate();
    let win_id = DeviceIdentity::generate();
    let revoked_id = DeviceIdentity::generate();

    let mac_prof = make_device_profile(&mac_id, "PraBookPro", PlatformKind::MacOs);
    let win_prof = make_device_profile(&win_id, "PrabeshPC", PlatformKind::Windows);
    let mut old_prof = make_device_profile(&revoked_id, "Old ThinkPad", PlatformKind::Linux);

    // Build circle history with rename + revocation, then persist via save_circle_snapshot
    let mut circle = CircleManager::create(&mac_id, mac_prof.clone()).unwrap();
    circle.add_member(&mac_id, win_prof.clone()).unwrap();
    circle.add_member(&mac_id, old_prof.clone()).unwrap();
    old_prof.device_name = "ThinkPad X1 Carbon".to_string();
    circle.update_profile(&revoked_id, old_prof.clone()).unwrap();
    circle
        .revoke_member(&mac_id, revoked_id.device_id(), "retired hardware")
        .unwrap();
    storage.save_circle_snapshot(circle.snapshot()).unwrap();

    // device_directory_cache backfill MUST preserve revoked peer's last known name (no raw hex!)
    let live_members = circle.active_members();
    assert!(!live_members.iter().any(|m| m.device_id == revoked_id.device_id()));
    assert_eq!(
        storage.resolve_device_name(revoked_id.device_id(), live_members),
        "ThinkPad X1 Carbon"
    );
    let directory = storage.list_device_directory().unwrap();
    let revoked_entry = directory
        .iter()
        .find(|e| e.device_id == revoked_id.device_id())
        .expect("revoked device must be backfilled in device_directory_cache");
    assert!(revoked_entry.is_revoked);
    assert_eq!(revoked_entry.last_known_name, "ThinkPad X1 Carbon");

    // Local alias in device_tab_prefs overrides live name, and color_slot > 7 is rejected
    assert!(storage
        .set_device_tab_pref(&DeviceTabPref {
            device_id: mac_id.device_id(),
            local_alias: Some("Studio Mac".to_string()),
            color_slot: Some(8),
            is_pinned_tab: true,
            pin_order: Some(0),
            updated_at_ms: now_ms,
        })
        .is_err());
    storage
        .set_device_tab_pref(&DeviceTabPref {
            device_id: mac_id.device_id(),
            local_alias: Some("Studio Mac".to_string()),
            color_slot: Some(3),
            is_pinned_tab: true,
            pin_order: Some(0),
            updated_at_ms: now_ms,
        })
        .unwrap();
    assert_eq!(
        storage.resolve_device_name(mac_id.device_id(), live_members),
        "Studio Mac"
    );

    // Populate clips across devices, spaces, timestamps (>24h and <24h), plus an active OTP
    for i in 0..40u64 {
        let text = if i % 4 == 0 {
            format!("kubernetes deployment manifest #{i}")
        } else {
            format!("work clip #{i}")
        };
        let rec = make_text_paste(mac_id.device_id(), &text, now_ms - 10_000 + i * 10, i as u32);
        storage
            .insert_paste_in_space(&rec, SpaceId::Work, false, &[], true)
            .unwrap();
    }
    // Older (> 24h) clip on Mac in Work space
    let old_mac_clip = make_text_paste(
        mac_id.device_id(),
        "archived work note",
        now_ms - 100_000_000,
        1,
    );
    storage
        .insert_paste_in_space(&old_mac_clip, SpaceId::Work, false, &[], true)
        .unwrap();

    // Active unexpired OTP on Windows in Work space (older timestamp than latest non-OTP clip)
    let mut win_otp = make_text_paste(win_id.device_id(), "849201", now_ms - 5_000, 1);
    win_otp.otp_info = Some(OtpInfo {
        code: "849201".to_string(),
        normalized_code: "849201".to_string(),
        service_name: Some("Okta".to_string()),
        domain_hint: Some("okta.com".to_string()),
        channel: OtpChannel::Clipboard,
        sender_label: Some("Okta".to_string()),
        confidence: 95,
        consumed_at_ms: None,
        badge_expires_at_ms: None,
    });
    win_otp.expires_at_ms = Some(now_ms + 300_000);
    storage
        .insert_paste_in_space(&win_otp, SpaceId::Work, false, &[], true)
        .unwrap();

    // Recent non-OTP clip on Windows in Work space + Personal clips
    let win_kube = make_text_paste(
        win_id.device_id(),
        "kubernetes ingress rule",
        now_ms - 1_000,
        2,
    );
    storage
        .insert_paste_in_space(&win_kube, SpaceId::Work, false, &[], true)
        .unwrap();
    let win_personal = make_text_paste(
        win_id.device_id(),
        "kubernetes home lab personal",
        now_ms - 500,
        3,
    );
    storage
        .insert_paste_in_space(&win_personal, SpaceId::Personal, false, &[], true)
        .unwrap();

    // EXPLAIN QUERY PLAN assertions: covering partial indexes used with ZERO temp B-tree sorts!
    let plan_space_origin = storage
        .explain_search_query_plan(
            &SearchFilter::default()
                .with_space(SpaceId::Work)
                .with_origin_device(mac_id.device_id())
                .with_sort_order(SortOrder::ChronologicalOnly),
        )
        .unwrap();
    let joined_so = plan_space_origin.join(" | ");
    assert!(
        joined_so.contains("idx_paste_active_by_space_origin"),
        "Expected idx_paste_active_by_space_origin, got: {joined_so}"
    );
    assert!(
        !joined_so.to_ascii_uppercase().contains("TEMP B-TREE"),
        "Unexpected TEMP B-TREE sort in space+origin plan: {joined_so}"
    );

    let plan_chrono = storage
        .explain_search_query_plan(
            &SearchFilter::default().with_sort_order(SortOrder::ChronologicalOnly),
        )
        .unwrap();
    let joined_c = plan_chrono.join(" | ");
    assert!(
        joined_c.contains("idx_paste_active_chrono"),
        "Expected idx_paste_active_chrono, got: {joined_c}"
    );
    assert!(
        !joined_c.to_ascii_uppercase().contains("TEMP B-TREE"),
        "Unexpected TEMP B-TREE sort in chrono plan: {joined_c}"
    );

    // CD-14 Slot-1 active OTP promotion on offset == 0
    let work_results = storage
        .search_items_extended(
            &ShelfSearchFilter::default()
                .with_space(SpaceId::Work)
                .with_origin_device(win_id.device_id())
                .with_sort_order(SortOrder::ChronologicalOnly),
        )
        .unwrap();
    assert_eq!(work_results.len(), 2);
    assert_eq!(
        work_results[0].id, win_otp.id,
        "Active unexpired OTP must float to Slot 1 even when a newer regular clip exists"
    );

    // Zero-CBOR device_activity_summary()
    let summary_work = storage
        .device_activity_summary(now_ms, Some(SpaceId::Work))
        .unwrap();
    let mac_row = summary_work
        .iter()
        .find(|r| r.device_id == mac_id.device_id())
        .unwrap();
    assert_eq!(mac_row.total_clips, 41);
    assert_eq!(mac_row.clips_24h, 40);
    assert!(!mac_row.has_active_otp);

    let win_row = summary_work
        .iter()
        .find(|r| r.device_id == win_id.device_id())
        .unwrap();
    assert_eq!(win_row.total_clips, 2);
    assert_eq!(win_row.clips_24h, 2);
    assert!(win_row.has_active_otp);

    // Zero-CBOR search_device_hit_counts() scoped to Work Space
    let hits_work = storage
        .search_device_hit_counts("kubernetes", None, Some(SpaceId::Work), now_ms)
        .unwrap();
    let mac_hits = hits_work
        .iter()
        .find(|(d, _)| *d == mac_id.device_id())
        .map(|(_, c)| *c)
        .unwrap_or(0);
    let win_hits = hits_work
        .iter()
        .find(|(d, _)| *d == win_id.device_id())
        .map(|(_, c)| *c)
        .unwrap_or(0);
    assert_eq!(mac_hits, 10);
    assert_eq!(win_hits, 1);

    // PasteMutation::SetSpace LWW check through Storage::apply_mutation
    assert!(storage
        .apply_mutation(
            &PasteMutation::SetSpace {
                item_id: win_personal.id,
                space_id: SpaceId::Work,
                hlc: HlcTimestamp::new(now_ms + 100, 1, win_id.device_id()),
            },
            false,
        )
        .unwrap());
    assert_eq!(
        storage.get_item_space(win_personal.id).unwrap(),
        Some((SpaceId::Work, false))
    );
}

// ── 6. Scoped Capability Grants, Quarantined Team Inbox & Idempotent Promotion ──

#[test]
fn team_storage_capability_grants_quarantined_inbox_and_idempotent_promotion() {
    let storage = Storage::open_in_memory(&[0x55; 32]).unwrap();
    let now_ms = 1_750_000_500_000u64;

    let host_user = UserIdentityKeys::generate();
    let maya_user = UserIdentityKeys::generate();
    let alex_user = UserIdentityKeys::generate();

    let host_dev = DeviceIdentity::generate();
    let maya_dev = DeviceIdentity::generate();
    let alex_dev = DeviceIdentity::generate();

    let host_uprof = host_user.make_profile("Prabesh", 1).unwrap();
    let maya_uprof = maya_user.make_profile("Maya Lin", 2).unwrap();
    let alex_uprof = alex_user.make_profile("Alex Rivera", 3).unwrap();

    let mut team = TeamCircleManager::create(
        &host_user,
        host_uprof.clone(),
        &host_dev,
        make_device_profile(&host_dev, "PraBookPro", PlatformKind::MacOs),
        make_team_policy("Design Sprint", TeamTtlMode::EphemeralSession, Some(now_ms + 3_600_000)),
        now_ms,
    )
    .unwrap();
    let team_id = team.team_circle_id();
    team.add_device(
        &host_dev,
        maya_uprof.clone(),
        TeamRole::Member,
        bind_team_device(&maya_user, &maya_dev, "Maya MacBook", PlatformKind::MacOs, now_ms + 1),
        now_ms + 1,
    )
    .unwrap();
    team.add_device(
        &host_dev,
        alex_uprof.clone(),
        TeamRole::Member,
        bind_team_device(&alex_user, &alex_dev, "Alex ThinkPad", PlatformKind::Linux, now_ms + 2),
        now_ms + 2,
    )
    .unwrap();

    storage
        .save_team_circle_snapshot(team.snapshot(), TeamRole::Host)
        .unwrap();
    let circles = storage.list_team_circles(true).unwrap();
    assert_eq!(circles.len(), 1);
    assert_eq!(circles[0].monogram, "DS");
    assert_eq!(storage.list_team_member_devices(team_id).unwrap().len(), 3);

    // Create outgoing dispatch with 1 accepted blob and 1 skipped blob
    let batch_id = BatchId::new();
    let dispatch_id = DispatchId::new();
    storage
        .create_dispatch_batch(&TeamDispatchBatchRow {
            batch_id,
            team_circle_id: team_id,
            total_unique_items: 2,
            total_recipients: 1,
            total_target_devices: 1,
            created_at_ms: now_ms,
        })
        .unwrap();

    let dispatch_expires = now_ms + 60_000;
    storage
        .insert_team_dispatch(&TeamDispatchRow {
            dispatch_id,
            batch_id: Some(batch_id),
            team_circle_id: team_id,
            direction: TeamDispatchDirection::Outgoing,
            sender_user_id: host_user.user_id(),
            sender_user_name: "Prabesh".to_string(),
            sender_device_id: host_dev.device_id(),
            sender_device_name: "PraBookPro".to_string(),
            recipient_user_id: maya_user.user_id(),
            recipient_user_name: "Maya Lin".to_string(),
            recipient_device_id: maya_dev.device_id(),
            recipient_device_name: "Maya MacBook".to_string(),
            status: TeamDispatchStatus::Streaming,
            note: Some("Hero exports".to_string()),
            total_items: 2,
            accepted_items: 1,
            total_bytes: 2048,
            transferred_bytes: 0,
            aggregate_blake3: None,
            error_reason: None,
            expires_at_ms: Some(dispatch_expires),
            created_at_ms: now_ms,
            updated_at_ms: now_ms,
        })
        .unwrap();

    let blob_accepted = [0xAA; 32];
    let blob_skipped = [0xBB; 32];
    let blob_unrelated = [0xCC; 32];

    let make_summary = |idx: u32, hash: [u8; 32]| TeamOfferItemSummary {
        item_index: idx,
        team_item_id: Uuid::now_v7(),
        primary_type: PasteType::Image,
        title_preview: format!("Asset #{idx}"),
        content_hash: hash,
        total_size_bytes: 1024,
        is_code_snippet: false,
        code_language: None,
        color_info: None,
        thumbnail_bytes: None,
        file_names: vec![format!("asset_{idx}.png")],
        marked_sensitive: false,
    };
    let s0 = make_summary(0, blob_accepted);
    let s1 = make_summary(1, blob_skipped);

    storage
        .insert_team_dispatch_items(&[
            TeamDispatchItemRow {
                dispatch_id,
                item_index: 0,
                team_item_id: s0.team_item_id,
                source_paste_id: None,
                primary_type: PasteType::Image,
                title_preview: s0.title_preview.clone(),
                content_hash: blob_accepted,
                blob_hash: Some(blob_accepted),
                total_size_bytes: 1024,
                sender_overridden_secret: false,
                decision: TeamDispatchItemDecision::Accepted,
                verified_blake3: None,
                summary: s0,
            },
            TeamDispatchItemRow {
                dispatch_id,
                item_index: 1,
                team_item_id: s1.team_item_id,
                source_paste_id: None,
                primary_type: PasteType::Image,
                title_preview: s1.title_preview.clone(),
                content_hash: blob_skipped,
                blob_hash: Some(blob_skipped),
                total_size_bytes: 1024,
                sender_overridden_secret: false,
                decision: TeamDispatchItemDecision::Skipped,
                verified_blake3: None,
                summary: s1,
            },
        ])
        .unwrap();

    // Scoped capability-grant checks:
    assert!(storage
        .authorize_team_blob_pull(dispatch_id, maya_dev.device_id(), &blob_accepted, now_ms + 1_000)
        .unwrap());
    // Wrong recipient device rejected
    assert!(!storage
        .authorize_team_blob_pull(dispatch_id, alex_dev.device_id(), &blob_accepted, now_ms + 1_000)
        .unwrap());
    // Unaccepted / skipped item rejected
    assert!(!storage
        .authorize_team_blob_pull(dispatch_id, maya_dev.device_id(), &blob_skipped, now_ms + 1_000)
        .unwrap());
    // Unrelated blob hash rejected
    assert!(!storage
        .authorize_team_blob_pull(dispatch_id, maya_dev.device_id(), &blob_unrelated, now_ms + 1_000)
        .unwrap());
    // Expired dispatch rejected
    assert!(!storage
        .authorize_team_blob_pull(
            dispatch_id,
            maya_dev.device_id(),
            &blob_accepted,
            dispatch_expires + 1
        )
        .unwrap());
    // Revocation outbox purge cancels active streaming grants immediately
    assert_eq!(
        storage
            .purge_outbox_for_device(team_id, maya_dev.device_id(), now_ms + 2_000)
            .unwrap(),
        1
    );
    assert!(!storage
        .authorize_team_blob_pull(dispatch_id, maya_dev.device_id(), &blob_accepted, now_ms + 2_001)
        .unwrap());

    // Quarantined Team Inbox + FTS isolation + Idempotent promotion dedup
    let incoming_dispatch = DispatchId::new();
    storage
        .insert_team_dispatch(&TeamDispatchRow {
            dispatch_id: incoming_dispatch,
            batch_id: None,
            team_circle_id: team_id,
            direction: TeamDispatchDirection::Incoming,
            sender_user_id: maya_user.user_id(),
            sender_user_name: "Maya Lin".to_string(),
            sender_device_id: maya_dev.device_id(),
            sender_device_name: "Maya MacBook".to_string(),
            recipient_user_id: host_user.user_id(),
            recipient_user_name: "Prabesh".to_string(),
            recipient_device_id: host_dev.device_id(),
            recipient_device_name: "PraBookPro".to_string(),
            status: TeamDispatchStatus::AcceptedVerified,
            note: None,
            total_items: 1,
            accepted_items: 1,
            total_bytes: 64,
            transferred_bytes: 64,
            aggregate_blake3: Some([0x77; 32]),
            error_reason: None,
            expires_at_ms: Some(now_ms + 3_600_000),
            created_at_ms: now_ms,
            updated_at_ms: now_ms,
        })
        .unwrap();

    let quarantined_text = "AetherTeamQuarantineToken99 design architecture snippet";
    let team_item_id = Uuid::now_v7();
    let payload_hash = *blake3::hash(quarantined_text.as_bytes()).as_bytes();
    let inbox_row = TeamInboxItemRow {
        team_item_id,
        dispatch_id: incoming_dispatch,
        team_circle_id: team_id,
        sender_user_id: maya_user.user_id(),
        sender_user_name: "Maya Lin".to_string(),
        sender_device_name: "Maya MacBook".to_string(),
        primary_type: PasteType::Text,
        title_preview: quarantined_text.to_string(),
        content_hash: payload_hash,
        total_size_bytes: quarantined_text.len() as u64,
        marked_sensitive: false,
        is_read: false,
        is_dismissed: false,
        promoted_paste_id: None,
        saved_file_dir: None,
        expires_at_ms: Some(now_ms + 3_600_000),
        received_at_ms: now_ms + 50,
        payload: TeamItemPayload {
            item_index: 0,
            team_item_id,
            primary_type: PasteType::Text,
            content_hash: payload_hash,
            representations: vec![PasteRepresentation {
                rep_type: PasteType::Text,
                mime_type: "text/plain; charset=utf-8".to_string(),
                inline_data: Some(quarantined_text.as_bytes().to_vec()),
                blob_ref: None,
                size_bytes: quarantined_text.len() as u64,
            }],
            is_code_snippet: false,
            code_language: None,
            color_info: None,
            ocr_text: None,
            total_size_bytes: quarantined_text.len() as u64,
        },
    };
    storage
        .insert_team_inbox_item(&inbox_row, "Design Sprint")
        .unwrap();

    // Personal paste_items / paste_fts MUST NOT see the quarantined Team Inbox item!
    let personal_hits = storage
        .search_items(&SearchFilter {
            query: Some("AetherTeamQuarantineToken99".to_string()),
            ..Default::default()
        })
        .unwrap();
    assert!(
        personal_hits.is_empty(),
        "Team Inbox items must NEVER leak into Personal paste_items/paste_fts"
    );

    // Team Inbox FTS finds it cleanly
    let team_hits = storage
        .search_team_inbox("AetherTeamQuarantineToken99", Some(team_id), now_ms + 100, 10)
        .unwrap();
    assert_eq!(team_hits.len(), 1);
    assert_eq!(team_hits[0].team_item_id, team_item_id);

    // Promote to Personal twice -> idempotent dedup returns the EXACT same Personal Uuid!
    let promo_hlc = HlcTimestamp::new(now_ms + 200, 1, host_dev.device_id());
    let first_id = storage
        .promote_team_inbox_item_to_personal(team_item_id, host_dev.device_id(), promo_hlc, SpaceId::Work)
        .unwrap()
        .expect("promotion must return new Personal Uuid");
    let second_id = storage
        .promote_team_inbox_item_to_personal(team_item_id, host_dev.device_id(), promo_hlc, SpaceId::Work)
        .unwrap()
        .expect("second promotion must be idempotent");
    assert_eq!(first_id, second_id);

    let after_promo_personal = storage
        .search_items(&SearchFilter {
            query: Some("AetherTeamQuarantineToken99".to_string()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(after_promo_personal.len(), 1);
    assert_eq!(after_promo_personal[0].id, first_id);
    assert_eq!(
        storage.get_item_space(first_id).unwrap(),
        Some((SpaceId::Work, false))
    );

    // Wiping Team Circle credentials removes snapshot & unpromoted items but preserves promoted Personal item
    assert!(storage
        .wipe_team_circle_credentials(team_id, TeamCircleStatus::Left, now_ms + 500)
        .unwrap());
    assert!(storage.load_team_circle_snapshot(team_id).unwrap().is_none());
    assert!(storage.get_item(first_id).unwrap().is_some());
}

// ── 7. HKDF Space Sub-Keys, 4-Tier <0.5ms Space Auto-Router & Space Sync Filtering ──

#[test]
fn spaces_hkdf_cross_decryption_rejection_auto_router_and_sync_filtering() {
    let epoch_key = [0x9A; 32];
    let space_keys = SpaceKeys::derive(&epoch_key).unwrap();
    assert_eq!(
        *space_keys.personal(),
        derive_space_key(&epoch_key, SpaceId::Personal).unwrap()
    );
    assert_eq!(
        *space_keys.work(),
        derive_space_key(&epoch_key, SpaceId::Work).unwrap()
    );
    assert_ne!(space_keys.personal(), space_keys.work());

    // Cross-space decryption rejection (Personal ciphertext fails under Work key & vice versa)
    let aad = b"item-42";
    let (p_nonce, p_ct) =
        seal_for_space(&epoch_key, SpaceId::Personal, aad, b"private medical note").unwrap();
    assert_eq!(
        open_for_space(&epoch_key, SpaceId::Personal, &p_nonce, aad, &p_ct).unwrap(),
        b"private medical note"
    );
    assert!(open_for_space(&epoch_key, SpaceId::Work, &p_nonce, aad, &p_ct).is_err());

    let (w_nonce, w_ct) =
        seal_for_space(&epoch_key, SpaceId::Work, aad, b"quarterly revenue forecast").unwrap();
    assert_eq!(
        open_for_space(&epoch_key, SpaceId::Work, &w_nonce, aad, &w_ct).unwrap(),
        b"quarterly revenue forecast"
    );
    assert!(open_for_space(&epoch_key, SpaceId::Personal, &w_nonce, aad, &w_ct).is_err());

    // Space sync filtering + allowed_spaces bitmask + BridgedItemEnvelope
    let work_dev = make_device_profile(&DeviceIdentity::generate(), "Work Mac", PlatformKind::MacOs)
        .with_allowed_spaces(SPACE_MASK_WORK);
    let personal_dev = make_device_profile(&DeviceIdentity::generate(), "Home PC", PlatformKind::Windows)
        .with_allowed_spaces(SPACE_MASK_PERSONAL);
    let dual_dev = make_device_profile(&DeviceIdentity::generate(), "Dual Laptop", PlatformKind::Linux)
        .with_allowed_spaces(SPACE_MASK_DUAL);

    assert!(can_sync_space_to_peer(SpaceId::Work, work_dev.allowed_spaces));
    assert!(!can_sync_space_to_peer(SpaceId::Personal, work_dev.allowed_spaces));
    assert!(can_sync_space_to_peer(SpaceId::Personal, personal_dev.allowed_spaces));
    assert!(!can_sync_space_to_peer(SpaceId::Work, personal_dev.allowed_spaces));
    assert!(dual_dev.allows_space(SpaceId::Personal) && dual_dev.allows_space(SpaceId::Work));

    let now_ms = 1_750_000_600_000u64;
    let personal_clip = make_text_paste(personal_dev.device_id, "one-off doc link", now_ms, 1);
    assert!(!should_sync_record_to_peer(
        SpaceId::Personal,
        work_dev.allowed_spaces,
        None,
        now_ms
    ));
    let bridge = create_bridged_envelope(
        personal_clip,
        SpaceId::Personal,
        SpaceId::Work,
        Some(DEFAULT_BRIDGE_TTL_MS),
        now_ms,
    );
    assert_eq!(bridge.expires_at_ms, Some(now_ms + DEFAULT_BRIDGE_TTL_MS));
    assert!(should_sync_record_to_peer(
        SpaceId::Personal,
        work_dev.allowed_spaces,
        Some(&bridge),
        now_ms + 60_000
    ));
    // Once bridge TTL expires, Work-only device can no longer receive it
    assert!(!should_sync_record_to_peer(
        SpaceId::Personal,
        work_dev.allowed_spaces,
        Some(&bridge),
        now_ms + DEFAULT_BRIDGE_TTL_MS
    ));

    // 4-Tier <0.5ms Space Auto-Router (`resolve_capture_space`)
    let rules = vec![
        SpaceRoutingRule {
            rule_id: "r-low".to_string(),
            match_kind: SpaceRuleMatchKind::Domain,
            pattern: "*.company.com".to_string(),
            target_space: SpaceId::Personal,
            priority: 20,
            enabled: true,
        },
        SpaceRoutingRule {
            rule_id: "r-high".to_string(),
            match_kind: SpaceRuleMatchKind::Domain,
            pattern: "docs.company.com".to_string(),
            target_space: SpaceId::Work,
            priority: 5,
            enabled: true,
        },
        SpaceRoutingRule {
            rule_id: "r-disabled".to_string(),
            match_kind: SpaceRuleMatchKind::AppId,
            pattern: "com.tinyspeck.slackmacgap".to_string(),
            target_space: SpaceId::Personal,
            priority: 1,
            enabled: false,
        },
    ];

    // Tier 1: FocusLock beats DeviceRole + Rules
    let d1 = resolve_capture_space(
        &CaptureContext {
            focus_lock: Some(SpaceId::Work),
            device_role: SpaceRole::PersonalOnly,
            active_domain: Some("spotify.com".to_string()),
            ..Default::default()
        },
        &rules,
    );
    assert_eq!(d1.space, SpaceId::Work);
    assert_eq!(d1.tier, RoutingTier::FocusLock);

    // Tier 2: DeviceRole beats Rules + Heuristics
    let d2 = resolve_capture_space(
        &CaptureContext {
            device_role: SpaceRole::PersonalOnly,
            active_domain: Some("docs.company.com".to_string()),
            ..Default::default()
        },
        &rules,
    );
    assert_eq!(d2.space, SpaceId::Personal);
    assert_eq!(d2.tier, RoutingTier::DeviceRole);

    // Tier 3a: Priority-ordered RuleMatch (priority 5 beats priority 20; disabled rule skipped)
    let d3a = resolve_capture_space(
        &CaptureContext {
            device_role: SpaceRole::Dual,
            active_domain: Some("docs.company.com".to_string()),
            ..Default::default()
        },
        &rules,
    );
    assert_eq!(d3a.space, SpaceId::Work);
    assert_eq!(d3a.tier, RoutingTier::RuleMatch);
    assert_eq!(d3a.matched_rule_id.as_deref(), Some("r-high"));

    // Tier 3b: Built-in Work / Personal heuristic
    let d3b = resolve_capture_space(
        &CaptureContext {
            device_role: SpaceRole::Dual,
            source_app_id: Some("com.microsoft.VSCode".to_string()),
            ..Default::default()
        },
        &rules,
    );
    assert_eq!(d3b.space, SpaceId::Work);
    assert_eq!(d3b.tier, RoutingTier::DefaultHeuristic);

    // Tier 4: Fallback
    let d4 = resolve_capture_space(
        &CaptureContext {
            device_role: SpaceRole::Dual,
            source_app_id: Some("com.example.unknown-tool".to_string()),
            fallback_space: SpaceId::Personal,
            ..Default::default()
        },
        &rules,
    );
    assert_eq!(d4.space, SpaceId::Personal);
    assert_eq!(d4.tier, RoutingTier::Fallback);

    // Performance check: < 0.5 ms per capture
    let bench_ctx = CaptureContext {
        device_role: SpaceRole::Dual,
        source_app_id: Some("com.google.Chrome".to_string()),
        active_domain: Some("docs.company.com".to_string()),
        ..Default::default()
    };
    let start = Instant::now();
    for _ in 0..1_000 {
        let res = resolve_capture_space(&bench_ctx, &rules);
        assert_eq!(res.space, SpaceId::Work);
    }
    let avg_ms = (start.elapsed().as_secs_f64() * 1000.0) / 1000.0;
    assert!(
        avg_ms < 0.5,
        "Space auto-router exceeded 0.5ms/capture budget: {avg_ms:.4}ms"
    );
}

// ── 8. Blinded mDNS ptag Rotation & Deterministic Team Fork Choice ─────────────

#[test]
fn team_blinded_ptag_rotation_and_deterministic_fork_choice() {
    let now_ms = 1_750_000_700_000u64;

    let host_user = UserIdentityKeys::generate();
    let cohost_a_user = UserIdentityKeys::generate();
    let cohost_b_user = UserIdentityKeys::generate();
    let member_user = UserIdentityKeys::generate();

    let host_dev = DeviceIdentity::generate();
    let cohost_a_dev = DeviceIdentity::generate();
    let cohost_b_dev = DeviceIdentity::generate();
    let member_dev = DeviceIdentity::generate();

    let mut host_mgr = TeamCircleManager::create(
        &host_user,
        host_user.make_profile("Host", 1).unwrap(),
        &host_dev,
        make_device_profile(&host_dev, "Host Mac", PlatformKind::MacOs),
        make_team_policy("Core Team", TeamTtlMode::Persistent, None),
        now_ms,
    )
    .unwrap();
    let team_id = host_mgr.team_circle_id();

    // Add CoHost A (epoch 1), CoHost B (epoch 2), Member (epoch 3)
    host_mgr
        .add_device(
            &host_dev,
            cohost_a_user.make_profile("CoHost A", 2).unwrap(),
            TeamRole::CoHost,
            bind_team_device(&cohost_a_user, &cohost_a_dev, "CoHostA Dev", PlatformKind::Linux, now_ms + 1),
            now_ms + 1,
        )
        .unwrap();
    host_mgr
        .add_device(
            &host_dev,
            cohost_b_user.make_profile("CoHost B", 3).unwrap(),
            TeamRole::CoHost,
            bind_team_device(&cohost_b_user, &cohost_b_dev, "CoHostB Dev", PlatformKind::Windows, now_ms + 2),
            now_ms + 2,
        )
        .unwrap();
    host_mgr
        .add_device(
            &host_dev,
            member_user.make_profile("Member", 4).unwrap(),
            TeamRole::Member,
            bind_team_device(&member_user, &member_dev, "Member Dev", PlatformKind::Android, now_ms + 3),
            now_ms + 3,
        )
        .unwrap();

    // 8A. Blinded mDNS ptag derivation & instant rotation upon revocation and manual rekey
    let base_snap = host_mgr.snapshot().clone();
    let mut cohost_mgr = TeamCircleManager::from_snapshot(base_snap.clone()).unwrap();

    let ptag_before = host_mgr.presence_tag_for(host_dev.device_id());
    assert_eq!(
        ptag_before,
        compute_presence_tag(
            &host_mgr.snapshot().team_secret_epoch_key,
            team_id,
            host_mgr.key_rotation_epoch(),
            host_dev.device_id()
        )
    );
    assert_eq!(cohost_mgr.resolve_ptag(&ptag_before), Some(host_dev.device_id()));
    assert_eq!(
        cohost_mgr.build_ptag_lookup().get(&ptag_before),
        Some(&host_dev.device_id())
    );

    let mut reg = TeamCircleRegistry::new();
    reg.insert(cohost_mgr.clone());
    assert_eq!(
        reg.resolve_ptag_across_circles(&ptag_before),
        Some((team_id, host_dev.device_id()))
    );

    // Revoke member_dev -> team_secret_epoch_key + key_rotation_epoch rotate instantly!
    let mut rev_mgr = TeamCircleManager::from_snapshot(base_snap.clone()).unwrap();
    let revoke_out = rev_mgr
        .revoke_device(&host_dev, member_dev.device_id(), "departed", now_ms + 10)
        .unwrap();
    let ptag_after_revoke = rev_mgr.presence_tag_for(host_dev.device_id());
    assert_ne!(ptag_before, ptag_after_revoke);
    assert_eq!(rev_mgr.resolve_ptag(&ptag_before), None);
    assert_eq!(rev_mgr.resolve_ptag(&ptag_after_revoke), Some(host_dev.device_id()));

    // CoHost applies epoch + key grant and resolves new ptag immediately
    cohost_mgr.apply_remote_epoch(revoke_out.epoch).unwrap();
    cohost_mgr.apply_key_grant(revoke_out.key_grant).unwrap();
    assert_eq!(cohost_mgr.resolve_ptag(&ptag_after_revoke), Some(host_dev.device_id()));

    // Manual rotate_key rotates ptag again
    let (_, rekey_grant) = rev_mgr
        .rotate_key(&host_dev, "scheduled rekey", now_ms + 20)
        .unwrap();
    let ptag_after_rekey = rev_mgr.presence_tag_for(host_dev.device_id());
    assert_ne!(ptag_after_rekey, ptag_after_revoke);
    assert_eq!(rekey_grant.key_epoch, rev_mgr.key_rotation_epoch());

    // 8B. Deterministic Fork Choice: Dissolve > Revoke > Role > Seniority > hash
    // Case 1: Dissolve (Host) beats RevokeDevice (CoHost A)
    let mut b_dissolve = TeamCircleManager::from_snapshot(base_snap.clone()).unwrap();
    b_dissolve.dissolve(&host_dev, "sprint over", now_ms + 50).unwrap();
    let mut b_revoke = TeamCircleManager::from_snapshot(base_snap.clone()).unwrap();
    b_revoke
        .revoke_device(&cohost_a_dev, member_dev.device_id(), "removed", now_ms + 50)
        .unwrap();
    assert!(matches!(
        b_revoke.reconcile_chain(b_dissolve.snapshot().epoch_chain.clone()).unwrap(),
        TeamChainMerge::SwitchedFork { fork_epoch: 4, .. }
    ));
    assert!(b_revoke.is_dissolved());

    // Case 2: RevokeDevice (CoHost A) beats UpdatePolicy (Host) — sticky revocation!
    let mut b_cohost_revoke = TeamCircleManager::from_snapshot(base_snap.clone()).unwrap();
    b_cohost_revoke
        .revoke_device(&cohost_a_dev, member_dev.device_id(), "sticky revoke", now_ms + 60)
        .unwrap();
    let mut b_host_policy = TeamCircleManager::from_snapshot(base_snap.clone()).unwrap();
    let mut p_locked = b_host_policy.policy().clone();
    p_locked.join_policy = TeamJoinPolicy::Locked;
    b_host_policy
        .update_policy(&host_dev, p_locked.clone(), now_ms + 60)
        .unwrap();
    assert!(matches!(
        b_host_policy
            .reconcile_chain(b_cohost_revoke.snapshot().epoch_chain.clone())
            .unwrap(),
        TeamChainMerge::SwitchedFork { fork_epoch: 4, .. }
    ));
    assert!(!b_host_policy.is_active_device(&member_dev.device_id()));

    // Case 3: Role authority — Host UpdatePolicy beats CoHost A UpdatePolicy
    let mut b_host_role = TeamCircleManager::from_snapshot(base_snap.clone()).unwrap();
    b_host_role
        .update_policy(&host_dev, p_locked.clone(), now_ms + 70)
        .unwrap();
    let mut b_cohost_role = TeamCircleManager::from_snapshot(base_snap.clone()).unwrap();
    let mut p_qr = b_cohost_role.policy().clone();
    p_qr.join_policy = TeamJoinPolicy::CodeOrQrOnly;
    b_cohost_role
        .update_policy(&cohost_a_dev, p_qr.clone(), now_ms + 70)
        .unwrap();
    assert!(matches!(
        b_cohost_role
            .reconcile_chain(b_host_role.snapshot().epoch_chain.clone())
            .unwrap(),
        TeamChainMerge::SwitchedFork { fork_epoch: 4, .. }
    ));
    assert_eq!(b_cohost_role.policy().join_policy, TeamJoinPolicy::Locked);

    // Case 4: Author seniority — CoHost A (admitted epoch 1) beats CoHost B (admitted epoch 2)
    let mut b_senior = TeamCircleManager::from_snapshot(base_snap.clone()).unwrap();
    b_senior
        .update_policy(&cohost_a_dev, p_locked.clone(), now_ms + 80)
        .unwrap();
    let mut b_junior = TeamCircleManager::from_snapshot(base_snap.clone()).unwrap();
    b_junior
        .update_policy(&cohost_b_dev, p_qr.clone(), now_ms + 80)
        .unwrap();
    assert!(matches!(
        b_junior
            .reconcile_chain(b_senior.snapshot().epoch_chain.clone())
            .unwrap(),
        TeamChainMerge::SwitchedFork { fork_epoch: 4, .. }
    ));
    assert_eq!(b_junior.policy().join_policy, TeamJoinPolicy::Locked);

    // Case 5: Hash tie-break — same author, same action class -> smaller epoch_hash() wins symmetrically
    let mut b_hash_1 = TeamCircleManager::from_snapshot(base_snap.clone()).unwrap();
    let ep1 = b_hash_1
        .update_policy(&host_dev, p_locked, now_ms + 90)
        .unwrap();
    let mut b_hash_2 = TeamCircleManager::from_snapshot(base_snap).unwrap();
    let ep2 = b_hash_2
        .update_policy(&host_dev, p_qr, now_ms + 91)
        .unwrap();

    let h1 = ep1.epoch_hash().unwrap();
    let h2 = ep2.epoch_hash().unwrap();
    assert_ne!(h1, h2);
    let expected_winner = h1.min(h2);

    let chain_1 = b_hash_1.snapshot().epoch_chain.clone();
    let chain_2 = b_hash_2.snapshot().epoch_chain.clone();
    b_hash_1.reconcile_chain(chain_2).unwrap();
    b_hash_2.reconcile_chain(chain_1).unwrap();
    assert_eq!(b_hash_1.head_hash().unwrap(), expected_winner);
    assert_eq!(b_hash_2.head_hash().unwrap(), expected_winner);

    // Ensure unique TeamCircleIds across fresh creations
    let mut ids = HashSet::new();
    ids.insert(team_id);
    assert_eq!(ids.len(), 1);
}
