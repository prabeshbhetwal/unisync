use super::*;
use crate::relay_client::{MailboxEntry, RelayError};
use std::collections::HashSet;
use std::future::Future;
use std::process::{Child, Command, Stdio};
use std::time::Duration;
use tempfile::tempdir;

const TOKEN: &str = "local-mailbox-integration-test";

struct TestRelay(Child);

impl TestRelay {
    async fn start(binary: &Path, addr: SocketAddr, data_dir: &Path) -> Self {
        let mut command = Command::new(binary);
        command
            .args(["--bind", &addr.to_string(), "--token", TOKEN, "--data-dir"])
            .arg(data_dir)
            .args(["--max-per-tag", "64", "--max-ttl-secs", "86400"])
            .env_remove("UNISYNC_RELAY_IN_MEMORY")
            .stdin(Stdio::null())
            .stdout(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x08000000); // CREATE_NO_WINDOW
        }
        let relay = Self(command.spawn().expect("start the companion relay binary"));
        let http = reqwest::Client::new();
        let health = format!("http://{addr}/healthz");
        eventually("relay listening with persistent storage", || async {
            let response = http.get(&health).send().await.ok()?;
            let body = response.json::<serde_json::Value>().await.ok()?;
            (body["persistent"] == true).then_some(())
        })
        .await;
        relay
    }
}

impl Drop for TestRelay {
    fn drop(&mut self) {
        // Abrupt termination exercises recovery from persisted data, without a shutdown flush.
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

async fn eventually<T, F: Future<Output = Option<T>>>(
    description: &str,
    mut attempt: impl FnMut() -> F,
) -> T {
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            if let Some(result) = attempt().await {
                return result;
            }
            // The test reader shares the relay's loopback quota with the device workers.
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for {description}"))
}

fn test_device(
    path: &Path,
    platform: PlatformKind,
) -> (DeviceIdentity, DeviceProfile, EngineConfig) {
    std::fs::create_dir_all(path).unwrap();
    let identity = PlatformSecretVault::new(path.join("identity.vault"))
        .load_or_create_identity()
        .unwrap();
    let mut config =
        EngineConfig::default_for(path.into(), platform.display_name().into(), platform);
    config.bind_addr = "127.0.0.1:0".parse().unwrap();
    config.enable_iroh = false;
    config.enable_mdns = false;
    config.url_previews_enabled = false;
    let profile = DeviceProfile {
        device_id: identity.device_id(),
        device_name: config.device_name.clone(),
        platform,
        os_version: config.os_version.clone(),
        app_version: config.app_version.clone(),
        ed25519_pub: identity.ed25519_public_bytes(),
        x25519_pub: identity.x25519_public_bytes(),
        iroh_node_id: None,
        // Even when both processes are running, they have no discovery or dial targets.
        endpoints: Vec::new(),
        allowed_spaces: unisync_protocol::SPACE_MASK_DUAL,
    };
    (identity, profile, config)
}

async fn capture(engine: &Arc<UniSyncEngine>, text: String, formats: &[&str]) -> Uuid {
    engine
        .capture_local_text(
            text,
            None,
            None,
            &ClipboardProbe {
                advertised_formats: formats.iter().map(|name| (*name).into()).collect(),
                ..Default::default()
            },
        )
        .await
        .unwrap()
        .unwrap()
        .id
}

async fn read_mailbox(client: &RelayClient, tag: &str) -> Vec<MailboxEntry> {
    let mut entries = Vec::new();
    let mut after = 0;
    let mut rate_limit_retries = 0;
    loop {
        let page = match client.poll_mailbox(tag, after).await {
            Ok(page) => page,
            Err(RelayError::Status(429)) if rate_limit_retries < 12 => {
                rate_limit_retries += 1;
                tokio::time::sleep(Duration::from_secs(5)).await;
                continue;
            }
            Err(error) => panic!("companion relay must implement ordered mailbox pagination: {error:?}"),
        };
        let Some(last) = page.last() else {
            return entries;
        };
        after = last.sequence;
        entries.extend(page);
        assert!(entries.len() < 64, "fixture produced too many envelopes");
    }
}

fn delivered_ids(entries: &[MailboxEntry], route: CircleId, key: &[u8; 32]) -> HashSet<Uuid> {
    entries
        .iter()
        .filter_map(
            |entry| match open_relay_envelope(route, key, &entry.envelope).unwrap() {
                WireMessage::ReplicaPush {
                    state,
                    live: false,
                    bridge_source: None,
                    ..
                } => Some(state.base.id),
                // The first mailbox publication also carries the signed Circle head.
                WireMessage::CircleSyncResponse {
                    full_chain: true, key_grant: None, epochs, ..
                } if !epochs.is_empty() => None,
                message => panic!("unexpected outgoing mailbox message: {message:?}"),
            },
        )
        .collect()
}

fn assert_history_events(events: &mut broadcast::Receiver<EngineEvent>, expected: &HashSet<Uuid>) {
    let mut received = HashSet::new();
    while let Ok(event) = events.try_recv() {
        match event {
            EngineEvent::RemotePasteReceived(record) => {
                panic!(
                    "offline record {} reached the live clipboard event",
                    record.id
                );
            }
            EngineEvent::RemoteHistoryUpdated(record) => {
                assert!(received.insert(record.id), "duplicate history event");
            }
            _ => {}
        }
    }
    assert_eq!(&received, expected);
}

/// Set UNISYNC_RELAY_TEST_BIN to the built companion relay executable.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires the companion relay executable in UNISYNC_RELAY_TEST_BIN"]
async fn replication_native_mailbox_survives_relay_and_client_restarts() {
    let binary = PathBuf::from(std::env::var_os("UNISYNC_RELAY_TEST_BIN").unwrap());
    let data = tempdir().unwrap();
    let relay_data = data.path().join("relay");
    let addr = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    let url = format!("http://{addr}");
    let relay = TestRelay::start(&binary, addr, &relay_data).await;
    let http = RelayClient::new(url.clone(), Some(TOKEN.into()));
    let (sender_identity, sender_profile, sender_config) =
        test_device(&data.path().join("sender"), PlatformKind::Windows);
    let (receiver_identity, mut receiver_profile, mut receiver_config) =
        test_device(&data.path().join("receiver"), PlatformKind::Android);
    receiver_config.app_version = "0.7.1".into();
    receiver_profile.app_version = receiver_config.app_version.clone();
    let (apple_identity, apple_profile, apple_config) =
        test_device(&data.path().join("apple"), PlatformKind::MacOs);
    let mut membership = CircleManager::create(&sender_identity, sender_profile).unwrap();
    membership
        .add_member(&sender_identity, receiver_profile.clone())
        .unwrap();
    membership
        .add_member(&sender_identity, apple_profile.clone())
        .unwrap();
    let snapshot = membership.snapshot();
    for (identity, config) in [
        (&sender_identity, &sender_config),
        (&receiver_identity, &receiver_config),
        (&apple_identity, &apple_config),
    ] {
        Storage::open(config.data_dir.join("unisync.db"), identity.db_master_key())
            .unwrap()
            .save_circle_snapshot(snapshot)
            .unwrap();
    }
    let circle = membership.circle_id();
    let epoch = membership.rotation_epoch().body.epoch;
    let (receiver_route, receiver_key) = mailbox_key(
        &sender_identity,
        circle,
        &snapshot.circle_secret_epoch_key,
        &receiver_profile,
        sender_identity.device_id(),
    )
    .unwrap();
    let (apple_route, apple_key) = mailbox_key(
        &sender_identity,
        circle,
        &snapshot.circle_secret_epoch_key,
        &apple_profile,
        sender_identity.device_id(),
    )
    .unwrap();
    let receiver_tag = hex::encode(compute_relay_routing_tag(receiver_route, epoch));
    let apple_tag = hex::encode(compute_relay_routing_tag(apple_route, epoch));
    let route_checkpoint = http.checkpoint_key(&receiver_tag);
    let sender = UniSyncEngine::start(sender_config.clone()).await.unwrap();
    let mut public_ids = HashSet::new();
    for index in 0..10 {
        let id = capture(&sender, format!("offline record {index}"), &[]).await;
        if index == 0 {
            // An explicit Personal marker needs a legacy projection and a translated ACK.
            sender.set_clip_space(id, SpaceId::Personal).await.unwrap();
        }
        public_ids.insert(id);
    }
    let copied_code = capture(&sender, "Your verification code is 482910.".into(), &[]).await;
    let code_revision = sender.storage.replica_for_delivery(circle, copied_code).unwrap().unwrap();
    assert!(code_revision.base.otp_info.as_ref().unwrap().badge_expires_at_ms.is_some());
    public_ids.insert(copied_code);
    let tombstone = capture(&sender, "offline delete".into(), &[]).await;
    public_ids.insert(tombstone);
    sender.set_clip_space(tombstone, SpaceId::Personal).await.unwrap();
    let before_delete = sender.storage.replica_for_delivery(circle, tombstone).unwrap().unwrap();
    let digest = replica_state_digest(&before_delete).unwrap();
    for recipient in [receiver_profile.device_id, apple_profile.device_id] {
        sender.storage.acknowledge_replica(recipient, tombstone, digest).unwrap();
    }
    sender.delete_item(tombstone, false).await.unwrap();
    let mut legacy = sender.storage.get_item(tombstone).unwrap().unwrap();
    legacy.id = Uuid::now_v7();
    legacy.is_deleted = false;
    sender
        .storage
        .insert_or_merge_paste(&legacy, &[], false)
        .unwrap();
    let mut scrubbed_ids = HashSet::new();
    for index in 0..=MAILBOX_PAGE {
        let id = capture(&sender, format!("scrubbed offline deletion {index}"), &[]).await;
        sender.delete_item(id, false).await.unwrap();
        scrubbed_ids.insert(id);
        public_ids.insert(id);
    }
    sender.storage.with_conn(|conn| {
        for id in &scrubbed_ids {
            conn.execute("UPDATE paste_items SET deleted_at_ms = 0 WHERE id = ?1", [id.to_string()])?;
        }
        Ok(())
    }).unwrap();
    sender.storage.run_gc(now_unix_ms(), u64::MAX, u64::MAX).unwrap();
    sender.configure_relay(Some(url.clone()), Some(TOKEN.into()));
    let web_id = capture(&sender, "browser-compatible fresh capture".into(), &[]).await;
    public_ids.insert(web_id);
    let private = capture(
        &sender,
        "local-only record".into(),
        &["dyn.com.rustdesk.owner"],
    )
    .await;
    let skip_apple = capture(
        &sender,
        "non-Apple record".into(),
        &["com.apple.is-remote-clipboard"],
    )
    .await;
    let receiver_ids: HashSet<_> = public_ids.iter().copied().chain([skip_apple]).collect();
    let uploaded = eventually(
        "multiple mailbox pages while both recipients are offline",
        || async {
            let receiver = read_mailbox(&http, &receiver_tag).await;
            let apple = read_mailbox(&http, &apple_tag).await;
            (receiver.len() == receiver_ids.len() + 1 && apple.len() == public_ids.len() + 1)
                .then_some((receiver, apple))
        },
    )
    .await;
    assert_eq!(
        delivered_ids(&uploaded.0, receiver_route, &receiver_key),
        receiver_ids
    );
    for entry in &uploaded.0 {
        if let Ok(WireMessage::ReplicaPush { state, revision_digest, .. }) =
            open_relay_envelope(receiver_route, &receiver_key, &entry.envelope)
        {
            if state.base.id == copied_code {
                assert_eq!(state.base.otp_info.as_ref().unwrap().badge_expires_at_ms, None);
                assert_eq!(revision_digest, replica_state_digest(&state));
                assert_ne!(revision_digest, replica_state_digest(&code_revision));
            }
            if scrubbed_ids.contains(&state.base.id) {
                assert!(state.base.is_deleted && state.base.representations.is_empty());
                assert_eq!(state.base.updated_hlc, state.base.created_hlc);
            }
        }
    }
    assert_eq!(
        delivered_ids(&uploaded.1, apple_route, &apple_key),
        public_ids
    );
    let has_space_marker = |entries: &[MailboxEntry], route, key| {
        entries.iter().any(|entry| {
            matches!(open_relay_envelope(route, key, &entry.envelope).unwrap(),
                WireMessage::ReplicaPush { state, .. } if state.mutations.iter()
                    .any(|m| matches!(m, PasteMutation::SetSpace { .. })))
        })
    };
    assert!(!has_space_marker(&uploaded.0, receiver_route, &receiver_key));
    assert!(has_space_marker(&uploaded.1, apple_route, &apple_key));
    // The unchanged web reader polls the original circle-wide route for PushPaste.
    let browser = http
        .poll_messages(circle, epoch, &snapshot.circle_secret_epoch_key, 0)
        .await
        .unwrap();
    assert_eq!(
        browser.len(),
        1,
        "only the eligible fresh capture is published to web"
    );
    let (envelope, message) = &browser[0];
    assert_eq!(envelope.envelope_id, web_id);
    let WireMessage::PushPaste(web_record) = message else {
        panic!("expected browser-compatible PushPaste")
    };
    assert_eq!(web_record.id, web_id);
    assert_eq!(
        web_record.plain_text_preview().as_deref(),
        Some("browser-compatible fresh capture")
    );
    assert!(sender.connected_peers().await.is_empty());
    sender.configure_relay(None, None);
    sender.shutdown();
    drop(sender);

    let last_before_restart = uploaded.0.last().unwrap().sequence;
    drop(relay);
    let relay = TestRelay::start(&binary, addr, &relay_data).await;
    let persisted = read_mailbox(&http, &receiver_tag).await;
    assert_eq!(persisted.last().unwrap().sequence, last_before_restart);
    assert_eq!(
        delivered_ids(&persisted, receiver_route, &receiver_key),
        receiver_ids
    );

    let receiver = UniSyncEngine::start(receiver_config.clone()).await.unwrap();
    let mut events = receiver.subscribe();
    receiver.configure_relay(Some(url.clone()), Some(TOKEN.into()));
    eventually(
        "recipient applies both pages and persists inbound checkpoint",
        || async {
            (receiver
                .storage
                .mailbox_checkpoint(&route_checkpoint)
                .unwrap()
                == last_before_restart)
                .then_some(())
        },
    )
    .await;
    assert_history_events(&mut events, &receiver_ids);
    assert!(
        receiver
            .storage
            .get_item(tombstone)
            .unwrap()
            .unwrap()
            .is_deleted
    );
    assert!(receiver.storage.get_item(private).unwrap().is_none());
    assert_eq!(
        receiver
            .storage
            .get_item(skip_apple)
            .unwrap()
            .unwrap()
            .plain_text_preview()
            .as_deref(),
        Some("non-Apple record")
    );
    assert!(receiver.storage.get_item(copied_code).unwrap().is_some());
    assert!(receiver.connected_peers().await.is_empty());
    let duplicate = receiver
        .storage
        .replica_for_delivery(circle, skip_apple)
        .unwrap()
        .unwrap();
    receiver.configure_relay(None, None);
    receiver.shutdown();
    drop(receiver);
    drop(relay);
    let _relay = TestRelay::start(&binary, addr, &relay_data).await;

    // A delayed retry has an older client timestamp and a new server sequence.
    let delayed_retry = crate::crypto::seal_relay_envelope(
        receiver_route,
        epoch,
        &receiver_key,
        &WireMessage::ReplicaPush {
            revision_digest: None,
            bridge_source: None,
            state: Box::new(duplicate),
            live: true,
        },
        now_unix_ms() - 60_000,
        600,
    )
    .unwrap();
    reqwest::Client::new()
        .post(format!("{url}/v1/envelopes"))
        .bearer_auth(TOKEN)
        .json(&delayed_retry)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let duplicate_sequence = read_mailbox(&http, &receiver_tag)
        .await
        .last()
        .unwrap()
        .sequence;
    assert!(duplicate_sequence > last_before_restart);
    let receiver = UniSyncEngine::start(receiver_config).await.unwrap();
    assert_eq!(
        receiver
            .storage
            .mailbox_checkpoint(&route_checkpoint)
            .unwrap(),
        last_before_restart
    );
    let mut events = receiver.subscribe();
    receiver.configure_relay(Some(url.clone()), Some(TOKEN.into()));
    eventually("recipient checkpoints retry after restart", || async {
        (receiver
            .storage
            .mailbox_checkpoint(&route_checkpoint)
            .unwrap()
            == duplicate_sequence)
            .then_some(())
    })
    .await;
    assert_history_events(&mut events, &HashSet::new());

    let sender = UniSyncEngine::start(sender_config.clone()).await.unwrap();
    let recipient = receiver.device_id();
    let pending = |peer, platform| {
        sender
            .storage
            .pending_replicas(
                circle,
                peer,
                platform,
                &crate::storage::ReplicaAudience::all(),
                "",
                32,
            )
            .unwrap()
    };
    let initial_pending = pending(recipient, PlatformKind::Android);
    assert_eq!(initial_pending.len(), receiver_ids.len());
    assert!(initial_pending.iter().any(|(_, replica)| replica.base.id == copied_code));
    sender.configure_relay(Some(url.clone()), Some(TOKEN.into()));
    eventually(
        "sender reads reverse-mailbox acknowledgments after its restart",
        || async { pending(recipient, PlatformKind::Android).is_empty().then_some(()) },
    )
    .await;
    sender.storage.with_conn(|conn| {
        conn.execute("UPDATE paste_items SET deleted_at_ms = 0 WHERE id = ?1", [tombstone.to_string()])?;
        Ok(())
    }).unwrap();
    sender.storage.run_gc(now_unix_ms(), u64::MAX, u64::MAX).unwrap();
    let scrubbed = sender.storage.replica_for_delivery(circle, tombstone).unwrap().unwrap();
    assert!(scrubbed.base.representations.is_empty());
    assert!(pending(recipient, PlatformKind::Android).is_empty());
    assert!(sender.storage.get_item(copied_code).unwrap().is_some());
    assert_eq!(
        pending(apple_profile.device_id, PlatformKind::MacOs).len(),
        public_ids.len()
    );
    assert!(sender.connected_peers().await.is_empty());

    receiver.configure_relay(None, None);
    let shared = ClipboardDownloadPolicy {
        mode: ClipboardDownloadMode::SizeLimit,
        limit_bytes: 100 * 1024 * 1024,
    };
    sender.set_clipboard_download_policy(shared, true).unwrap();
    eventually("shared download rule is durably queued for the offline recipient", || async {
        let messages = read_mailbox(&http, &receiver_tag).await;
        messages.into_iter().any(|entry| {
            matches!(
                open_relay_envelope(receiver_route, &receiver_key, &entry.envelope),
                Ok(WireMessage::ClipboardDownloadPolicyExchange { update: Some(rule), .. })
                    if rule.policy == shared
            )
        }).then_some(())
    }).await;
    sender.shutdown();
    drop(sender);

    receiver.configure_relay(Some(url), Some(TOKEN.into()));
    eventually("recipient adopts the shared rule while the sender remains offline", || async {
        (receiver.clipboard_download_policy().effective == shared).then_some(())
    }).await;
    assert!(receiver.connected_peers().await.is_empty());
    receiver.shutdown();
    let reopened = Storage::open(
        sender_config.data_dir.join("unisync.db"),
        sender_identity.db_master_key(),
    )
    .unwrap();
    assert!(reopened
        .pending_replicas(
            circle,
            recipient,
            PlatformKind::Android,
            &crate::storage::ReplicaAudience::all(),
            "",
            32
        )
        .unwrap()
        .is_empty());
}
