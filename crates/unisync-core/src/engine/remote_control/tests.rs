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
    assert_eq!(
        call(Action::SetLocalOnly(LocalOnlyCapability::McpServerAuth))
            .await
            .status,
        Status::Unauthorized
    );
    let mut malformed = request(&controller, Action::FetchSnapshot);
    malformed.request_id = Uuid::nil();
    assert_eq!(
        host.handle_remote_control(peer, malformed).status,
        Status::Unauthorized
    );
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
    let activity = host.recent_remote_host_activity();
    assert_eq!(activity.len(), 5);
    assert_eq!(activity[0].controller_device_id, peer);
    assert_eq!(activity[0].setting, "Incoming downloads");
    assert_eq!(
        load_activity(&dir.path().join("host/remote-host-activity.json")).len(),
        5
    );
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

#[test]
fn remote_grants_expire_at_the_lifetime_limit() {
    let start = 10;
    let grant = RemoteControlGrant {
        controller_device_id: DeviceId([1; 16]),
        granted_scopes: vec![Scope::WorkSafe],
        granted_at_ms: start,
        label: "Phone".into(),
    };
    assert!(grant_is_active(
        &grant,
        start + REMOTE_GRANT_LIFETIME_MS - 1
    ));
    assert!(!grant_is_active(&grant, start + REMOTE_GRANT_LIFETIME_MS));
    assert!(!grant_is_active(&grant, start - 1));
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
    let offline_host = controller.list_remote_hosts().await.unwrap().pop().unwrap();
    assert!(offline_host.authorized && !offline_host.online);
    let listed = offline_host.snapshot.unwrap();
    assert!(listed.authorized && !listed.online);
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
        delete_notices: false,
        circle_id,
        circle_epoch,
    };
    let frame = unisync_protocol::encode_frame(&hello).unwrap();
    assert!(!frame
        .windows(b"remote_control".len())
        .any(|w| w == b"remote_control"));
    assert!(!frame
        .windows(b"delete_notices".len())
        .any(|w| w == b"delete_notices"));
    assert_eq!(
        unisync_protocol::decode_payload(&frame[4..]).unwrap(),
        hello
    );
    host.set_remote_grant(phone.device_id(), vec![Scope::WorkSafe], "Phone".into())
        .unwrap();
    let listed = phone.list_remote_hosts().await.unwrap().pop().unwrap();
    assert!(listed.authorized && listed.snapshot.unwrap().authorized);
    phone
        .peer_links
        .write()
        .await
        .get_mut(&host.device_id())
        .unwrap()
        .remote_control = None;
    let legacy = phone.list_remote_hosts().await.unwrap().pop().unwrap();
    assert!(legacy.online && !legacy.authorized && legacy.snapshot.is_none());
    let reply = phone
        .request_remote_control(host.device_id(), Action::SetWorkSafe(true))
        .await;
    assert_eq!(reply.status, Status::UnsupportedOnPlatform);
    assert!(!host.get_spaces_state().work_safe);
    assert_eq!(phone.connected_peers().await.len(), 1);
    host.shutdown();
    phone.shutdown();
}

// Install a signed admission without starting a connection that would reconcile
// the competing histories or take unrelated locks in the concurrency fixtures.
async fn admitted(dir: &Path) -> (Arc<UniSyncEngine>, Arc<UniSyncEngine>) {
    let host = engine(dir.join("host"), "Host", PlatformKind::Linux).await;
    let phone = engine(dir.join("phone"), "Phone", PlatformKind::Ios).await;
    {
        let mut guard = host.circle.write().unwrap();
        let circle = guard.as_mut().unwrap();
        circle
            .add_member(&host.identity, phone.local_profile())
            .unwrap();
        host.storage
            .save_circle_snapshot(circle.snapshot())
            .unwrap();
        phone
            .storage
            .save_circle_snapshot(circle.snapshot())
            .unwrap();
        *phone.circle.write().unwrap() = Some(circle.clone());
    }
    host.set_remote_grant(phone.device_id(), vec![Scope::WorkSafe], "Phone".into())
        .unwrap();
    (host, phone)
}

#[tokio::test]
async fn work_safe_releases_circle_to_waiting_writer_before_stopping_imap() {
    use std::sync::mpsc;
    struct Pause(mpsc::SyncSender<()>, Mutex<mpsc::Receiver<()>>);
    impl RemoteHostControlDelegate for Pause {
        fn settings(&self) -> RemoteHostSettings {
            self.0.send(()).unwrap();
            self.1
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(5))
                .unwrap();
            RemoteHostSettings::default()
        }
        fn apply(&self, _: RemoteHostChange) -> Result<(), RemoteHostError> {
            unreachable!()
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let (host, phone) = admitted(dir.path()).await;
    let (ready_tx, ready) = mpsc::sync_channel(1);
    let (resume, resume_rx) = mpsc::sync_channel(1);
    host.set_remote_host_delegate(Some(Arc::new(Pause(ready_tx, Mutex::new(resume_rx)))));
    let (done_tx, done) = mpsc::sync_channel(1);
    let reader = host.clone();
    let peer = phone.device_id();
    let read = std::thread::spawn(move || {
        let result =
            reader.apply_remote_request(peer, &request(&reader, Action::SetWorkSafe(true)));
        done_tx.send(result).unwrap();
    });
    ready.recv_timeout(Duration::from_secs(5)).unwrap();
    let watcher = host.imap_watcher.lock().unwrap();
    let circle = host.circle.clone();
    let (written_tx, written) = mpsc::sync_channel(1);
    let writer = std::thread::spawn(move || {
        drop(circle.write().unwrap());
        written_tx.send(()).unwrap();
    });
    // On writer-preferring platforms, wait until a new reader would block.
    let start = Instant::now();
    while host.circle.try_read().is_ok() && start.elapsed() < Duration::from_millis(500) {
        std::thread::yield_now();
    }
    resume.send(()).unwrap();
    written
        .recv_timeout(Duration::from_secs(5))
        .expect("Circle writer blocked by IMAP shutdown");
    assert!(matches!(done.try_recv(), Err(mpsc::TryRecvError::Empty)));
    drop(watcher);
    let result = done
        .recv_timeout(Duration::from_secs(5))
        .expect("nested Circle lock")
        .unwrap();
    assert_eq!(result.work_safe, Some(true));
    read.join().unwrap();
    writer.join().unwrap();
    host.shutdown();
    phone.shutdown();
}

#[tokio::test]
async fn fork_revoke_and_readmit_below_local_head_purges_both_ends() {
    let dir = tempfile::tempdir().unwrap();
    let (host, phone) = admitted(dir.path()).await;
    let peer = phone.device_id();
    let mut local = host.circle.read().unwrap().clone().unwrap();
    let id = local.circle_id();
    let mut fork = local.clone();
    let snapshot = host
        .apply_remote_request(peer, &request(&host, Action::FetchSnapshot))
        .unwrap();
    phone
        .storage
        .cache_remote_host(peer, id, &snapshot)
        .unwrap();
    for name in ["Host A", "Host B", "Host C"] {
        let mut profile = host.local_profile();
        profile.device_name = name.into();
        local.update_profile(&host.identity, profile).unwrap();
    }
    for side in [&host, &phone] {
        side.storage.save_circle_snapshot(local.snapshot()).unwrap();
    }
    assert_eq!(host.list_remote_grants().unwrap().len(), 1);
    assert!(phone
        .storage
        .cached_remote_host(peer, id, host.device_id())
        .unwrap()
        .is_some());
    fork.revoke_member(&host.identity, peer, "test").unwrap();
    fork.add_member(&host.identity, phone.local_profile())
        .unwrap();
    assert!(local.current_epoch() > fork.current_epoch());
    assert!(matches!(
        local
            .merge_remote_chain(&fork.snapshot().epoch_chain, true)
            .unwrap(),
        ChainMerge::SwitchedFork { .. }
    ));
    assert!(local.is_active_member(&peer));
    for side in [&host, &phone] {
        side.storage.save_circle_snapshot(local.snapshot()).unwrap();
    }
    assert!(host.list_remote_grants().unwrap().is_empty());
    assert!(phone
        .storage
        .cached_remote_host(peer, id, host.device_id())
        .unwrap()
        .is_none());
    host.shutdown();
    phone.shutdown();
}

#[tokio::test]
async fn invalid_snapshots_never_reach_the_cache_or_override_signed_names() {
    let dir = tempfile::tempdir().unwrap();
    let (host, phone) = admitted(dir.path()).await;
    let peer = phone.device_id();
    let id = host.circle_id_and_epoch().unwrap().0;
    let profile = phone.member_profile(host.device_id()).unwrap();
    let confirm = |snapshot| {
        phone.confirm_remote_snapshot(
            id,
            &profile,
            Uuid::new_v4(),
            &Action::FetchSnapshot,
            snapshot,
        )
    };
    let mut valid = host
        .apply_remote_request(peer, &request(&host, Action::FetchSnapshot))
        .unwrap();
    valid
        .granted_scopes
        .extend([Scope::Hotkeys, Scope::SyncPolicy, Scope::DiagnosticsRead]);
    let indicator = LocalOnlyStatus {
        capability: LocalOnlyCapability::OsAccessibility,
        enabled: None,
    };
    let mut invalid = vec![valid.clone(); 8];
    invalid[0].granted_scopes.push(Scope::WorkSafe);
    invalid[1].available_hotkey_presets = (0..65).map(|i| i.to_string()).collect();
    invalid[2].hotkey_preset = Some("a".repeat(129));
    invalid[3].local_only_statuses = vec![indicator.clone(), indicator];
    invalid[4].limit_bytes = Some(123);
    invalid[5].incoming_mode = Some(ClipboardDownloadMode::SizeLimit);
    invalid[5].limit_bytes = Some(0);
    invalid[6].available_hotkey_presets = vec!["a".repeat(129)];
    invalid[7].granted_scopes = vec![Scope::Startup; 6];
    for bad in invalid {
        assert_eq!(confirm(bad).status, Status::InvalidRequest);
        assert!(phone
            .storage
            .cached_remote_host(peer, id, host.device_id())
            .unwrap()
            .is_none());
    }
    valid.host_name = "untrusted\nname".into();
    assert_eq!(
        confirm(valid).snapshot.unwrap().host_name,
        profile.device_name
    );
    assert_eq!(
        phone
            .storage
            .cached_remote_host(peer, id, host.device_id())
            .unwrap()
            .unwrap()
            .host_name,
        profile.device_name
    );
    host.shutdown();
    phone.shutdown();
}

#[tokio::test]
async fn adapter_panics_decline_without_poisoning_grants_or_policy() {
    struct Broken;
    impl RemoteHostControlDelegate for Broken {
        fn settings(&self) -> RemoteHostSettings {
            panic!("synthetic settings failure")
        }
        fn apply(&self, _: RemoteHostChange) -> Result<(), RemoteHostError> {
            panic!("synthetic apply failure")
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let (host, phone) = admitted(dir.path()).await;
    let peer = phone.device_id();
    host.set_remote_grant(peer, vec![Scope::Startup, Scope::Hotkeys], "Phone".into())
        .unwrap();
    host.set_remote_host_delegate(Some(Arc::new(Broken)));
    for action in [
        Action::SetStartup(true),
        Action::SetHotkeyPreset("default".into()),
        Action::FetchSnapshot,
    ] {
        assert_eq!(
            host.handle_remote_control(peer, request(&host, action))
                .status,
            Status::Declined
        );
        assert!(host.clipboard_download_policy().effective.is_valid());
    }
    host.set_remote_host_delegate(None);
    assert!(host.revoke_remote_grant(peer).unwrap());
    host.set_remote_grant(peer, vec![Scope::SyncPolicy], "Phone".into())
        .unwrap();
    let change = Action::SetIncomingPolicy {
        mode: ClipboardDownloadMode::TextOnly,
        limit_bytes: 0,
    };
    assert_eq!(
        host.handle_remote_control(peer, request(&host, change))
            .status,
        Status::Confirmed
    );
    host.shutdown();
    phone.shutdown();
}
