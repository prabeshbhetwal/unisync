use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;
use tempfile::tempdir;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::time::timeout;
use unisync_core::{
    compute_relay_routing_tag, open_relay_envelope, ClipboardProbe, EngineConfig, EngineEvent,
    RelayClient, UniSyncEngine,
};
use unisync_protocol::{
    CircleId, DeviceId, HlcTimestamp, PairingMode, PasteRecord, PasteRepresentation, PasteType,
    PlatformKind, WireMessage,
};
use unisync_relay::{spawn_relay_server, MailboxEntry, RelayConfig};
use uuid::Uuid;

fn test_engine_config(dir: &Path, name: &str, platform: PlatformKind) -> EngineConfig {
    let mut cfg = EngineConfig::default_for(dir.to_path_buf(), name.to_string(), platform);
    cfg.bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
    cfg.enable_mdns = false;
    cfg.enable_iroh = false;
    cfg.url_previews_enabled = false;
    cfg
}

fn collect_all_files(root: &Path, out: &mut Vec<std::path::PathBuf>) {
    let Ok(rd) = std::fs::read_dir(root) else {
        return;
    };
    for entry in rd.flatten() {
        let p = entry.path();
        if p.is_dir() {
            collect_all_files(&p, out);
        } else if p.is_file() {
            out.push(p);
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn e2e_tier4_offline_delivery_between_live_engines_with_zero_knowledge_opacity() {
    let root = tempdir().unwrap();
    let relay_dir = root.path().join("relay-store");
    let sender_dir = root.path().join("sender");
    let receiver_dir = root.path().join("receiver");
    let token = "tier4-e2e-relay-bearer-secret-998877".to_string();

    // 1. Spawn a REAL unisync-relay server on ephemeral 127.0.0.1:0 with persistent disk storage
    let relay = spawn_relay_server(RelayConfig {
        bind_addr: ([127, 0, 0, 1], 0).into(),
        bearer_token: Some(token.clone()),
        storage_dir: Some(relay_dir.clone()),
        ..Default::default()
    })
    .await
    .expect("spawn relay server");
    let relay_url = format!("http://{}", relay.local_addr);

    // Health check endpoint responds without exposing mailbox data
    let http = reqwest::Client::new();
    let health: serde_json::Value = http
        .get(format!("{relay_url}/healthz"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(health["ok"], true);
    assert_eq!(health["zero_knowledge"], true);
    assert_eq!(health["persistent"], true);

    // 2. Pair Sender and Recipient into a Signed Device Circle while online
    let mut sender_cfg = test_engine_config(&sender_dir, "Sender-Laptop", PlatformKind::MacOs);
    let mut receiver_cfg = test_engine_config(&receiver_dir, "Receiver-Desktop", PlatformKind::Windows);
    sender_cfg.relay_url = Some(relay_url.clone());
    sender_cfg.relay_token = Some(token.clone());
    receiver_cfg.relay_url = Some(relay_url.clone());
    receiver_cfg.relay_token = Some(token.clone());

    let sender = UniSyncEngine::start(sender_cfg).await.expect("start sender");
    let receiver = UniSyncEngine::start(receiver_cfg.clone())
        .await
        .expect("start receiver");
    let receiver_id = receiver.device_id();

    let offer = sender
        .start_pairing_acceptor(PairingMode::Pin6, 120)
        .unwrap();
    receiver
        .pair_with_pin(sender.local_quic_addr(), &offer.pin6.unwrap())
        .await
        .expect("pair sender and receiver");
    timeout(Duration::from_secs(10), async {
        while sender.connected_peers().await.is_empty()
            || receiver.connected_peers().await.is_empty()
        {
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    })
    .await
    .expect("sender & receiver connected");

    // 3. Recipient goes completely OFFLINE
    receiver.shutdown();
    drop(receiver);
    timeout(Duration::from_secs(10), async {
        while !sender.connected_peers().await.is_empty() {
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    })
    .await
    .expect("sender sees receiver disconnect");

    // 4. While Recipient is offline, Sender captures secret clipboard items + mutations
    let secret_text = "TOP-SECRET-TIER4-PAYLOAD-ALPHA-9173";
    let secret_html = "<p>TOP-SECRET-TIER4-HTML-BETA-4821</p>";
    let item1 = sender
        .capture_local_text(
            secret_text.into(),
            Some(secret_html.into()),
            None,
            &ClipboardProbe {
                source_app_name: Some("ConfidentialApp".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap()
        .expect("item1 captured");
    sender.set_pinned(item1.id, true).await.unwrap();
    sender
        .set_tags(item1.id, vec!["tier4".into(), "offline-proof".into()])
        .await
        .unwrap();

    let item2 = sender
        .capture_local_text(
            "https://vault.unisync.invalid/tier4-link".into(),
            None,
            None,
            &ClipboardProbe::default(),
        )
        .await
        .unwrap()
        .expect("item2 captured");

    // Wait for Sender's background Tier 4 mailbox publisher to persist encrypted envelopes on relay disk
    timeout(Duration::from_secs(20), async {
        loop {
            let mut files = Vec::new();
            collect_all_files(&relay_dir.join("envelopes"), &mut files);
            let json_count = files
                .iter()
                .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("json"))
                .count();
            if json_count >= 2 {
                return;
            }
            tokio::time::sleep(Duration::from_millis(80)).await;
        }
    })
    .await
    .expect("sender uploaded encrypted envelopes to Tier 4 relay");

    // Zero-knowledge opacity check: inspect EVERY file stored by the relay on disk
    let mut stored_files = Vec::new();
    collect_all_files(&relay_dir, &mut stored_files);
    assert!(!stored_files.is_empty());
    for file in &stored_files {
        let raw = std::fs::read(file).unwrap();
        let text = String::from_utf8_lossy(&raw);
        assert!(
            !text.contains("TOP-SECRET-TIER4"),
            "relay file {} leaked plaintext!",
            file.display()
        );
        assert!(
            !text.contains("ConfidentialApp"),
            "relay file {} leaked source app metadata!",
            file.display()
        );
        assert!(
            !text.contains("tier4-link"),
            "relay file {} leaked URL plaintext!",
            file.display()
        );
    }

    // 5. Shut down Sender completely so ONLY Tier 4 relay delivery is physically possible!
    sender.shutdown();
    drop(sender);

    // 6. Recipient comes back ONLINE -> pulls from Tier 4 relay & decrypts exact payloads + mutations!
    let receiver_online = UniSyncEngine::start(receiver_cfg)
        .await
        .expect("restart receiver");
    assert_eq!(receiver_online.device_id(), receiver_id);
    let mut rx_events = receiver_online.subscribe();

    timeout(Duration::from_secs(20), async {
        loop {
            let got1 = receiver_online.storage().get_item(item1.id).ok().flatten();
            let got2 = receiver_online.storage().get_item(item2.id).ok().flatten();
            if let (Some(r1), Some(r2)) = (got1, got2) {
                if r1.is_pinned && r1.tags.contains(&"offline-proof".to_string()) && !r2.is_deleted
                {
                    return;
                }
            }
            tokio::time::sleep(Duration::from_millis(80)).await;
        }
    })
    .await
    .expect("recipient should pull & decrypt both offline items + mutations from Tier 4 relay");

    let r1 = receiver_online
        .storage()
        .get_item(item1.id)
        .unwrap()
        .unwrap();
    assert_eq!(r1.plain_text_preview().as_deref(), Some(secret_text));
    assert_eq!(r1.primary_type, PasteType::Html);
    let html_rep = r1
        .representations
        .iter()
        .find(|rep| rep.rep_type == PasteType::Html)
        .expect("HTML rep preserved");
    assert_eq!(
        std::str::from_utf8(html_rep.inline_data.as_deref().unwrap()).unwrap(),
        secret_html
    );
    assert!(r1.is_pinned);
    assert_eq!(r1.tags, vec!["tier4".to_string(), "offline-proof".to_string()]);

    let r2 = receiver_online
        .storage()
        .get_item(item2.id)
        .unwrap()
        .unwrap();
    assert_eq!(r2.primary_type, PasteType::Url);
    assert_eq!(
        r2.plain_text_preview().as_deref(),
        Some("https://vault.unisync.invalid/tier4-link")
    );

    // Offline relay catch-up must never trigger a disruptive live clipboard hijack event
    while let Ok(ev) = rx_events.try_recv() {
        assert!(
            !matches!(ev, EngineEvent::RemotePasteReceived(_)),
            "offline relay catch-up must not emit RemotePasteReceived"
        );
    }

    receiver_online.shutdown();
    relay.shutdown();
}

#[tokio::test]
async fn e2e_relay_binary_auth_persistence_across_restart_and_decrypt() {
    let root = tempdir().unwrap();
    let data_dir = root.path().join("relay-bin-data");
    let relay_bin = env!("CARGO_BIN_EXE_unisync-relay");
    let token = "relay-binary-bearer-token-e2e-2026";

    let http = reqwest::Client::new();

    async fn spawn_relay_bin(
        bin: &str,
        token: &str,
        data_dir: &Path,
        http: &reqwest::Client,
    ) -> (tokio::process::Child, String) {
        let mut cmd = Command::new(bin);
        cmd.args(["--bind", "127.0.0.1:0", "--token", token, "--data-dir"])
            .arg(data_dir)
            .env_remove("UNISYNC_RELAY_IN_MEMORY")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let mut child = cmd.spawn().expect("spawn unisync-relay binary");
        // Read the actual bound address from this child, including after restart.
        let mut output = BufReader::new(child.stdout.take().unwrap()).lines();
        let addr = timeout(Duration::from_secs(10), async {
            while let Some(line) = output.next_line().await.unwrap() {
                if let Some((_, rest)) = line.split_once("listening on http://") {
                    return rest
                        .split_whitespace()
                        .next()
                        .unwrap()
                        .parse::<SocketAddr>()
                        .unwrap();
                }
            }
            panic!("relay exited before reporting its listening address");
        })
        .await
        .expect("relay reported its bound address");
        assert_eq!(addr.ip(), IpAddr::V4(Ipv4Addr::LOCALHOST));
        assert_ne!(addr.port(), 0);
        tokio::spawn(async move { while let Ok(Some(_)) = output.next_line().await {} });
        let base_url = format!("http://{addr}");
        let health_url = format!("{base_url}/healthz");
        timeout(Duration::from_secs(10), async {
            loop {
                if let Ok(resp) = http.get(&health_url).send().await {
                    if resp.status().is_success() {
                        return;
                    }
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("unisync-relay binary became healthy");
        (child, base_url)
    }

    // 1. Start binary instance #1
    let (mut proc1, base_url) = spawn_relay_bin(relay_bin, token, &data_dir, &http).await;

    let circle_id = CircleId([0x77; 16]);
    let epoch = 4u64;
    let epoch_key = [0x5Au8; 32];
    let payload_text = "Survives relay process restart via atomic persistence";
    let bytes = payload_text.as_bytes().to_vec();
    let rec = PasteRecord {
        id: Uuid::now_v7(),
        origin_device_id: DeviceId([0x22; 16]),
        created_hlc: HlcTimestamp::new(1_750_000_000_000, 1, DeviceId([0x22; 16])),
        updated_hlc: HlcTimestamp::new(1_750_000_000_000, 1, DeviceId([0x22; 16])),
        copied_hlc: None,
        primary_type: PasteType::Text,
        content_hash: *blake3::hash(&bytes).as_bytes(),
        representations: vec![PasteRepresentation {
            rep_type: PasteType::Text,
            mime_type: "text/plain; charset=utf-8".into(),
            inline_data: Some(bytes.clone()),
            blob_ref: None,
            size_bytes: bytes.len() as u64,
        }],
        source_app_id: None,
        source_app_name: Some("RelayE2E".into()),
        is_code_snippet: false,
        code_language: None,
        color_info: None,
        is_pinned: false,
        is_deleted: false,
        tags: vec!["durable".into()],
        ocr_text: None,
        url_title: None,
        total_size_bytes: bytes.len() as u64,
        expires_at_ms: None,
        relay_seen: vec![DeviceId([0x22; 16])],
        otp_info: None,
    };

    // Unauthenticated client rejected with 401
    let unauth_client = RelayClient::new(base_url.clone(), Some("wrong-token".into()));
    let err = unauth_client
        .upload_message(
            circle_id,
            epoch,
            &epoch_key,
            &WireMessage::PushPaste(rec.clone()),
            3600,
        )
        .await
        .unwrap_err();
    assert!(err.to_string().contains("401"), "expected 401, got {err}");

    // Authenticated upload succeeds
    let auth_client = RelayClient::new(base_url.clone(), Some(token.into()));
    let uploaded = auth_client
        .upload_message(
            circle_id,
            epoch,
            &epoch_key,
            &WireMessage::PushPaste(rec.clone()),
            3600,
        )
        .await
        .expect("upload encrypted envelope");

    // 2. Kill relay binary #1 abruptly and restart binary #2 on the same data_dir
    proc1.kill().await.unwrap();
    let _ = proc1.wait().await;

    let (mut proc2, base_url) = spawn_relay_bin(relay_bin, token, &data_dir, &http).await;

    // 3. Recipient pulls sequenced mailbox entries after relay restart & decrypts exact payload
    let tag_hex = hex::encode(compute_relay_routing_tag(circle_id, epoch));
    let entries: Vec<MailboxEntry> = http
        .get(format!("{base_url}/v1/mailboxes/{tag_hex}?after_seq=0&limit=10"))
        .bearer_auth(token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].sequence, 1);
    assert_eq!(entries[0].envelope.envelope_id, uploaded.envelope_id);

    let decrypted = open_relay_envelope(circle_id, &epoch_key, &entries[0].envelope)
        .expect("decrypt persisted envelope");
    match decrypted {
        WireMessage::PushPaste(decoded) => {
            assert_eq!(decoded.id, rec.id);
            assert_eq!(decoded.plain_text_preview().as_deref(), Some(payload_text));
            assert_eq!(decoded.tags, vec!["durable".to_string()]);
        }
        other => panic!("unexpected decrypted message: {other:?}"),
    }

    // Wrong key cannot decrypt
    let wrong_key = [0x11u8; 32];
    assert!(open_relay_envelope(circle_id, &wrong_key, &entries[0].envelope).is_err());

    proc2.kill().await.unwrap();
    let _ = proc2.wait().await;
}
