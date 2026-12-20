use super::*;
use std::time::Duration;
use unisync_protocol::LocalOnlyCapability;

async fn engine(path: PathBuf, name: &str, platform: PlatformKind) -> Arc<UniSyncEngine> {
    let mut cfg = EngineConfig::default_for(path, name.to_owned(), platform);
    cfg.bind_addr = "127.0.0.1:0".parse().unwrap();
    cfg.enable_iroh = false;
    cfg.enable_mdns = false;
    cfg.enable_clipboard_download_worker = false;
    UniSyncEngine::start(cfg).await.unwrap()
}

struct Desktop(Mutex<RemoteHostSettings>);

impl RemoteHostControlDelegate for Desktop {
    fn settings(&self) -> RemoteHostSettings {
        self.0.lock().unwrap().clone()
    }

    fn apply(&self, change: RemoteHostChange) -> Result<(), RemoteHostError> {
        let mut state = self.0.lock().unwrap();
        match change {
            RemoteHostChange::Startup(v) => state.startup_enabled = Some(v),
            RemoteHostChange::HotkeyPreset(name) => state.hotkey_preset = Some(name),
            RemoteHostChange::AutoSync(v) => state.auto_sync = Some(v),
        }
        Ok(())
    }
}

fn request(host: &UniSyncEngine, action: Action) -> RemoteControlRequest {
    RemoteControlRequest {
        request_id: Uuid::new_v4(),
        target_device_id: host.device_id(),
        action,
    }
}

#[tokio::test]
async fn team_and_stranger_cannot_control_or_obtain_grants_even_with_a_forged_target() {
    let dir = tempfile::tempdir().unwrap();
    let host = engine(dir.path().join("host"), "Host", PlatformKind::Linux).await;
    let phone = engine(dir.path().join("guest"), "Guest", PlatformKind::Ios).await;
    let forged = request(&phone, Action::SetWorkSafe(true));
    let peer = phone.device_id();
    assert_eq!(
        host.handle_remote_control(peer, forged.clone()).status,
        Status::Unauthorized
    );
    let team = host
        .create_team_circle(CreateTeamCircleParams::default())
        .unwrap();
    phone
        .join_team_circle_room_code(
            team.team_circle_id,
            host.local_quic_addr(),
            &team.room_code.unwrap(),
        )
        .await
        .unwrap();
    assert!(host
        .set_remote_grant(peer, vec![Scope::WorkSafe], "Guest".into())
        .is_err());
    assert_eq!(
        host.handle_remote_control(peer, forged).status,
        Status::TeamPeerForbidden
    );
    assert_eq!(
        phone
            .request_remote_control(host.device_id(), Action::FetchSnapshot)
            .await
            .status,
        Status::TeamPeerForbidden
    );
    assert!(phone.list_remote_hosts().await.unwrap().is_empty());
    assert!(!host.get_spaces_state().work_safe);
    host.shutdown();
    phone.shutdown();
}

#[tokio::test]
async fn personal_rpc_checks_each_scope_and_revokes_durably() {
    let dir = tempfile::tempdir().unwrap();
    let host = engine(dir.path().join("host"), "PC", PlatformKind::Windows).await;
    let controller = engine(dir.path().join("phone"), "Phone", PlatformKind::Android).await;
    v5_tests::pair_personal_engines(&host, &controller).await;
    let id = host.device_id();
    let peer = controller.device_id();
    let call = |a| controller.request_remote_control(id, a);
    assert!(host.list_remote_grants().unwrap().is_empty());
    assert!(!controller.list_remote_hosts().await.unwrap()[0].authorized);
    assert_eq!(
        call(Action::FetchSnapshot).await.status,
        Status::Unauthorized
    );
    assert_eq!(
        call(Action::SetWorkSafe(true)).await.status,
        Status::Unauthorized
    );
    host.set_remote_grant(peer, vec![Scope::WorkSafe], "My phone".into())
        .unwrap();
    assert!(controller.list_remote_hosts().await.unwrap()[0].authorized);
    assert_eq!(
        call(Action::SetAutoSync(true)).await.status,
        Status::Unauthorized
    );
    let state = call(Action::FetchSnapshot).await.snapshot.unwrap();
    assert_eq!(state.work_safe, Some(false));
    assert_eq!(state.incoming_mode, None);
    assert!(state.local_only_statuses.is_empty());
    for cap in [
        LocalOnlyCapability::OsAccessibility,
        LocalOnlyCapability::McpServerAuth,
        LocalOnlyCapability::ScriptPluginApproval,
        LocalOnlyCapability::QuickSaveFolder,
        LocalOnlyCapability::BackupPassphrase,
        LocalOnlyCapability::OsPermissions,
    ] {
        assert_eq!(
            host.handle_remote_control(peer, request(&host, Action::SetLocalOnly(cap)))
                .status,
            Status::LocalApprovalRequired
        );
    }
    assert_eq!(
        host.handle_remote_control(peer, request(&controller, Action::SetWorkSafe(true)))
            .status,
        Status::InvalidRequest
    );
    assert!(!host.get_spaces_state().work_safe);
    host.set_remote_grant(
        peer,
        vec![
            Scope::Startup,
            Scope::Hotkeys,
            Scope::WorkSafe,
            Scope::SyncPolicy,
            Scope::DiagnosticsRead,
        ],
        "Phone".into(),
    )
    .unwrap();
    assert_eq!(
        call(Action::SetStartup(true)).await.status,
        Status::UnsupportedOnPlatform
    );
    host.set_remote_host_delegate(Some(Arc::new(Desktop(Mutex::new(RemoteHostSettings {
        startup_enabled: Some(false),
        auto_sync: Some(true),
        display_session: RemoteDisplaySession::Native,
        hotkey_preset: Some("default".into()),
        available_hotkey_presets: vec!["default".into(), "compact".into()],
        local_only_statuses: vec![LocalOnlyStatus {
            capability: LocalOnlyCapability::OsPermissions,
            enabled: Some(true),
        }],
    })))));
    assert_eq!(
        call(Action::SetHotkeyPreset("unknown".into())).await.status,
        Status::InvalidRequest
    );
    assert_eq!(
        call(Action::SetIncomingPolicy {
            mode: ClipboardDownloadMode::SizeLimit,
            limit_bytes: 0
        })
        .await
        .status,
        Status::InvalidRequest
    );
    for action in [
        Action::FetchSnapshot,
        Action::SetWorkSafe(true),
        Action::SetStartup(true),
        Action::SetHotkeyPreset("compact".into()),
        Action::SetAutoSync(false),
        Action::SetIncomingPolicy {
            mode: ClipboardDownloadMode::SizeLimit,
            limit_bytes: 1024,
        },
    ] {
        let reply = call(action.clone()).await;
        assert_eq!(reply.status, Status::Confirmed);
        assert_eq!(reply.host_device_id, id);
        let snapshot = reply.snapshot.unwrap();
        assert!(confirmed(&action, &snapshot));
        assert_eq!(snapshot.local_only_statuses.len(), 1);
    }
    assert!(host.get_spaces_state().work_safe);
    assert_eq!(host.clipboard_download_policy().effective.limit_bytes, 1024);
    assert!(!host.clipboard_download_policy().uses_shared);
    assert!(controller.list_remote_hosts().await.unwrap()[0].authorized);
    assert!(host.revoke_remote_grant(peer).unwrap());
    assert_eq!(
        call(Action::FetchSnapshot).await.status,
        Status::Unauthorized
    );
    assert!(controller.list_remote_hosts().await.unwrap()[0]
        .snapshot
        .is_none());
    host.set_remote_grant(peer, vec![Scope::WorkSafe], "Phone".into())
        .unwrap();
    host.revoke_device(peer, "test".to_string()).await.unwrap();
    assert!(host.list_remote_grants().unwrap().is_empty());
    assert_eq!(
        host.handle_remote_control(peer, request(&host, Action::SetWorkSafe(false)))
            .status,
        Status::Unauthorized
    );
    assert!(host.get_spaces_state().work_safe);
    host.shutdown();
    controller.shutdown();
}

#[tokio::test]
async fn restart_retains_grant_and_offline_changes_only_return_cached_state() {
    let dir = tempfile::tempdir().unwrap();
    let host = engine(dir.path().join("host"), "Mac", PlatformKind::MacOs).await;
    let controller = engine(dir.path().join("controller"), "Phone", PlatformKind::Ios).await;
    v5_tests::pair_personal_engines(&host, &controller).await;
    let id = host.device_id();
    let grant = host
        .set_remote_grant(
            controller.device_id(),
            vec![Scope::WorkSafe],
            "Phone".into(),
        )
        .unwrap();
    let cached = controller
        .request_remote_control(id, Action::FetchSnapshot)
        .await
        .snapshot
        .unwrap();
    host.shutdown();
    drop(host);
    tokio::time::timeout(Duration::from_secs(5), async {
        while !controller.connected_peers().await.is_empty() {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap();
    for action in [Action::SetWorkSafe(true), Action::FetchSnapshot] {
        let offline = controller.request_remote_control(id, action).await;
        assert_eq!(offline.status, Status::HostOffline);
        let state = offline.snapshot.unwrap();
        assert!(!state.online);
        assert_eq!(state.last_seen_ms, cached.last_seen_ms);
        assert_eq!(state.work_safe, Some(false));
    }
    controller.shutdown();
    let host = engine(dir.path().join("host"), "Mac", PlatformKind::MacOs).await;
    assert_eq!(host.list_remote_grants().unwrap(), [grant]);
    assert!(!host.get_spaces_state().work_safe);
    host.shutdown();
}

#[tokio::test]
async fn legacy_hello_has_no_capability_and_receives_no_command() {
    let dir = tempfile::tempdir().unwrap();
    let host = engine(dir.path().join("host"), "PC", PlatformKind::Linux).await;
    let phone = engine(dir.path().join("phone"), "Phone", PlatformKind::Android).await;
    v5_tests::pair_personal_engines(&host, &phone).await;
    let (circle_id, circle_epoch) = host.circle_id_and_epoch().unwrap();
    let hello = WireMessage::Hello {
        protocol_version: PROTOCOL_VERSION,
        device: host.local_profile(),
        session: None,
        head_hash: None,
        route: None,
        iroh_contact: None,
        incumbent: None,
        boot_id: None,
        remote_control: false,
        circle_id,
        circle_epoch,
    };
    let frame = unisync_protocol::encode_frame(&hello).unwrap();
    assert!(!frame
        .windows(b"remote_control".len())
        .any(|w| w == b"remote_control"));
    assert_eq!(
        unisync_protocol::decode_payload(&frame[4..]).unwrap(),
        hello
    );
    host.set_remote_grant(phone.device_id(), vec![Scope::WorkSafe], "Phone".into())
        .unwrap();
    phone
        .peer_links
        .write()
        .await
        .get_mut(&host.device_id())
        .unwrap()
        .remote_control = None;
    let reply = phone
        .request_remote_control(host.device_id(), Action::SetWorkSafe(true))
        .await;
    assert_eq!(reply.status, Status::UnsupportedOnPlatform);
    assert!(!host.get_spaces_state().work_safe);
    assert_eq!(phone.connected_peers().await.len(), 1);
    host.shutdown();
    phone.shutdown();
}
