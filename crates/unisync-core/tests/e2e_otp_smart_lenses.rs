use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;
use tempfile::tempdir;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::time::timeout;
use unisync_core::{
    now_unix_ms, ClipboardProbe, EngineConfig, EngineEvent, ImapOtpConfig, OtpCaptureInput,
    SearchFilter, UniSyncEngine,
};
use unisync_protocol::{
    HlcTimestamp, OtpChannel, OtpInfo, PairingMode, PasteRecord, PasteRepresentation, PasteType,
    PlatformKind, SharingScope, SmartLens,
};
use uuid::Uuid;

fn test_config(dir: &std::path::Path, name: &str, platform: PlatformKind) -> EngineConfig {
    let mut cfg = EngineConfig::default_for(dir.to_path_buf(), name.to_string(), platform);
    cfg.bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
    cfg.enable_mdns = false;
    cfg.enable_iroh = false;
    cfg.url_previews_enabled = false;
    cfg
}

async fn pair_and_connect(a: &std::sync::Arc<UniSyncEngine>, b: &std::sync::Arc<UniSyncEngine>) {
    let offer = a.start_pairing_acceptor(PairingMode::Pin6, 120).unwrap();
    b.pair_with_pin(a.local_quic_addr(), &offer.pin6.unwrap())
        .await
        .unwrap();
    let _ = b
        .connect_peer_quic(a.device_id(), a.local_quic_addr())
        .await;
    timeout(Duration::from_secs(10), async {
        while a.connected_peers().await.is_empty() || b.connected_peers().await.is_empty() {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("peers connected");
}

#[tokio::test]
async fn e2e_otp_cross_device_sync_consume_burn_and_dismiss() {
    let phone_dir = tempdir().unwrap();
    let laptop_dir = tempdir().unwrap();
    let phone = UniSyncEngine::start(test_config(phone_dir.path(), "Phone", PlatformKind::Ios))
        .await
        .unwrap();
    let laptop = UniSyncEngine::start(test_config(
        laptop_dir.path(),
        "Laptop",
        PlatformKind::Windows,
    ))
    .await
    .unwrap();
    pair_and_connect(&phone, &laptop).await;

    let mut laptop_events = laptop.subscribe();

    // 1. Phone captures a WebOTP SMS — privacy invariant: NEVER includes raw SMS body
    let saved_otp = phone
        .capture_otp(OtpCaptureInput {
            raw_text: "PRIVATE_SMS_BODY: Your GitHub verification code is 482910. Valid for 10 minutes.\n@github.com #482910".into(),
            title: Some("Messages".into()),
            sender: Some("GitHub".into()),
            app_id: Some("com.apple.MobileSMS".into()),
            app_name: Some("Messages".into()),
            channel: OtpChannel::Sms,
            received_at_ms: now_unix_ms(),
        })
        .await
        .unwrap()
        .expect("OTP captured");

    assert_eq!(saved_otp.plain_text_preview().as_deref(), Some("482910"));
    assert!(saved_otp.expires_at_ms.is_some());
    let cbor_bytes = {
        let mut buf = Vec::new();
        ciborium::into_writer(&saved_otp, &mut buf).unwrap();
        buf
    };
    assert!(
        !String::from_utf8_lossy(&cbor_bytes).contains("PRIVATE_SMS_BODY"),
        "raw SMS body must never be stored or transmitted"
    );

    // Laptop receives EngineEvent::OtpReceived
    let received_event = timeout(Duration::from_secs(10), async {
        loop {
            match laptop_events.recv().await {
                Ok(EngineEvent::OtpReceived {
                    record,
                    origin_device_name,
                }) if record.id == saved_otp.id => return (record, origin_device_name),
                Ok(_) => {}
                Err(e) => panic!("event channel error: {e}"),
            }
        }
    })
    .await
    .expect("laptop received OtpReceived event");

    assert_eq!(received_event.1, "Phone");
    assert_eq!(
        received_event.0.otp_info.as_ref().unwrap().normalized_code,
        "482910"
    );
    assert_eq!(laptop.list_active_otps().unwrap().len(), 1);

    // 2. Laptop marks OTP as consumed (burn = false) -> CRDT ConsumeOtp syncs back to Phone
    assert!(laptop.consume_otp(saved_otp.id, false).await.unwrap());
    timeout(Duration::from_secs(10), async {
        loop {
            if let Ok(Some(rec)) = phone.storage().get_item(saved_otp.id) {
                if rec
                    .otp_info
                    .as_ref()
                    .and_then(|o| o.consumed_at_ms)
                    .is_some()
                {
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("ConsumeOtp synced back to Phone");

    // 3. Burn-after-paste (`burn = true`) deletes across Circle
    let burn_otp = phone
        .capture_otp(OtpCaptureInput {
            raw_text: "Your Stripe security code is 918273".into(),
            title: None,
            sender: Some("Stripe".into()),
            app_id: None,
            app_name: Some("Messages".into()),
            channel: OtpChannel::Sms,
            received_at_ms: now_unix_ms(),
        })
        .await
        .unwrap()
        .expect("second OTP captured");

    timeout(Duration::from_secs(10), async {
        while laptop.storage().get_item(burn_otp.id).unwrap().is_none() {
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    })
    .await
    .expect("second OTP synced to Laptop");

    assert!(laptop.consume_otp(burn_otp.id, true).await.unwrap());
    timeout(Duration::from_secs(10), async {
        loop {
            if let Ok(Some(rec)) = phone.storage().get_item(burn_otp.id) {
                if rec.is_deleted {
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("burn-after-paste deletion synced back to Phone");

    // 4. DismissOtp clears otp_info & expires_at_ms across Circle and suppresses sender locally
    let dismiss_otp = phone
        .capture_otp(OtpCaptureInput {
            raw_text: "Your Coinbase verification code is 654321".into(),
            title: None,
            sender: Some("Coinbase".into()),
            app_id: Some("com.coinbase.app".into()),
            app_name: Some("Coinbase".into()),
            channel: OtpChannel::Notification,
            received_at_ms: now_unix_ms(),
        })
        .await
        .unwrap()
        .expect("third OTP captured");

    timeout(Duration::from_secs(10), async {
        while laptop.storage().get_item(dismiss_otp.id).unwrap().is_none() {
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    })
    .await
    .expect("third OTP synced to Laptop");

    assert!(laptop.dismiss_otp(dismiss_otp.id, true).await.unwrap());
    timeout(Duration::from_secs(10), async {
        loop {
            if let Ok(Some(rec)) = phone.storage().get_item(dismiss_otp.id) {
                if rec.otp_info.is_none() && rec.expires_at_ms.is_none() {
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("DismissOtp synced back to Phone");

    // Suppressed sender persisted in laptop's otp_config.json
    let cfg_json = std::fs::read_to_string(laptop_dir.path().join("otp_config.json")).unwrap();
    assert!(cfg_json.contains("Coinbase"));
    assert!(laptop
        .otp_config()
        .suppressed_senders
        .iter()
        .any(|s| s == "Coinbase"));

    phone.shutdown();
    laptop.shutdown();
}

#[tokio::test]
async fn e2e_otp_cross_source_dedup_sms_and_email_enrichment() {
    let dir = tempdir().unwrap();
    let engine = UniSyncEngine::start(test_config(dir.path(), "DedupHost", PlatformKind::Linux))
        .await
        .unwrap();
    let now = now_unix_ms();

    // 1. First arrive via terse SMS (no domain hint)
    let first = engine
        .capture_otp(OtpCaptureInput {
            raw_text: "Your verification code is 774411".into(),
            title: None,
            sender: None,
            app_id: None,
            app_name: Some("Messages".into()),
            channel: OtpChannel::Sms,
            received_at_ms: now,
        })
        .await
        .unwrap()
        .expect("SMS OTP captured");
    assert_eq!(first.otp_info.as_ref().unwrap().domain_hint, None);

    // 2. Same normalized code arrives via Email with richer service/domain/WebOTP + longer expiry
    let second = engine
        .capture_otp(OtpCaptureInput {
            raw_text: "Your Chase security code is 774-411. Valid for 10 minutes.\n@chase.com #774-411".into(),
            title: Some("Chase Security Alert".into()),
            sender: Some("no-reply@chase.com".into()),
            app_id: None,
            app_name: Some("Mail".into()),
            channel: OtpChannel::Email,
            received_at_ms: now + 5_000,
        })
        .await
        .unwrap()
        .expect("Email OTP merged");

    // Must update the SAME record instead of creating a duplicate!
    assert_eq!(second.id, first.id);
    let active = engine.list_active_otps().unwrap();
    assert_eq!(active.len(), 1);
    let merged_otp = active[0].otp_info.as_ref().unwrap();
    assert_eq!(merged_otp.normalized_code, "774411");
    assert_eq!(merged_otp.service_name.as_deref(), Some("Chase"));
    assert_eq!(merged_otp.domain_hint.as_deref(), Some("chase.com"));
    assert_eq!(merged_otp.confidence, 99);
    assert!(active[0].expires_at_ms.unwrap() > first.expires_at_ms.unwrap());

    engine.shutdown();
}

#[tokio::test]
async fn e2e_ephemeral_expiry_filtering_and_purge_event() {
    let dir = tempdir().unwrap();
    let engine = UniSyncEngine::start(test_config(dir.path(), "ExpiryHost", PlatformKind::Linux))
        .await
        .unwrap();
    let mut events = engine.subscribe();

    let now = now_unix_ms();
    let dev = engine.device_id();
    let hlc = HlcTimestamp::new(now.saturating_sub(10_000), 1, dev);

    // Insert an already-expired OTP directly into storage
    let expired_id = Uuid::now_v7();
    let expired_rec = PasteRecord {
        id: expired_id,
        origin_device_id: dev,
        created_hlc: hlc,
        updated_hlc: hlc,
        copied_hlc: None,
        primary_type: PasteType::Text,
        content_hash: *blake3::hash(b"112233").as_bytes(),
        representations: vec![PasteRepresentation {
            rep_type: PasteType::Text,
            mime_type: "text/plain; charset=utf-8".into(),
            inline_data: Some(b"112233".to_vec()),
            blob_ref: None,
            size_bytes: 6,
        }],
        source_app_id: None,
        source_app_name: Some("Messages".into()),
        is_code_snippet: false,
        code_language: None,
        color_info: None,
        is_pinned: false,
        is_deleted: false,
        tags: vec![],
        ocr_text: None,
        url_title: None,
        total_size_bytes: 6,
        expires_at_ms: Some(now.saturating_sub(1_000)),
        relay_seen: vec![dev],
        otp_info: Some(OtpInfo {
            code: "112233".into(),
            normalized_code: "112233".into(),
            service_name: Some("GitHub".into()),
            domain_hint: Some("github.com".into()),
            channel: OtpChannel::Sms,
            sender_label: Some("GitHub".into()),
            confidence: 95,
            consumed_at_ms: None,
            badge_expires_at_ms: None,
        }),
    };
    engine
        .storage()
        .insert_scoped_paste(&expired_rec, &[], true, SharingScope::Circle)
        .unwrap();

    // Exercise retention GC before yielding to the background sweep. Running
    // both paths on the same row must produce exactly one notification.
    engine.run_gc().unwrap();
    assert!(engine.storage().get_item(expired_id).unwrap().is_none());
    assert!(engine.purge_expired_items().unwrap().is_empty());
    let mut notifications = Vec::new();
    while let Ok(event) = events.try_recv() {
        if let EngineEvent::ItemExpired { item_id, is_otp } = event {
            notifications.push((item_id, is_otp));
        }
    }
    assert_eq!(notifications, vec![(expired_id, true)]);

    let pinned_id = Uuid::now_v7();
    let pinned_rec = PasteRecord { id: pinned_id, is_pinned: true, ..expired_rec.clone() };
    engine
        .storage()
        .insert_scoped_paste(&pinned_rec, &[], true, SharingScope::Circle)
        .unwrap();

    // Insert a live OTP and a regular note
    let live_otp = engine
        .capture_otp(OtpCaptureInput {
            raw_text: "Your GitHub verification code is 998877".into(),
            title: None,
            sender: Some("GitHub".into()),
            app_id: None,
            app_name: None,
            channel: OtpChannel::Sms,
            received_at_ms: now,
        })
        .await
        .unwrap()
        .unwrap();

    let note = engine
        .capture_local_text(
            "Permanent project notes".into(),
            None,
            None,
            &ClipboardProbe::default(),
        )
        .await
        .unwrap()
        .unwrap();

    assert!(engine.purge_expired_items().unwrap().is_empty());
    assert!(engine.storage().get_item(pinned_id).unwrap().unwrap().is_pinned);
    assert!(engine.delete_item(pinned_id, false).await.unwrap());

    let expired_id = Uuid::now_v7();
    let expired_rec = PasteRecord { id: expired_id, ..expired_rec };
    engine
        .storage()
        .insert_scoped_paste(&expired_rec, &[], true, SharingScope::Circle)
        .unwrap();

    // Expired OTP must be hidden from list_recent, search, count_summary, and list_active_otps
    assert_eq!(engine.storage().list_recent(20).unwrap().len(), 2);
    assert_eq!(
        engine
            .search(&SearchFilter {
                limit: 20,
                ..Default::default()
            })
            .unwrap()
            .len(),
        2
    );
    let summary = engine.storage().count_summary().unwrap();
    assert_eq!(summary.total, 2);
    assert_eq!(summary.active_otps, 1);
    let active = engine.list_active_otps().unwrap();
    assert_eq!(active.len(), 1);
    assert_eq!(active[0].id, live_otp.id);

    // Explicit purge removes expired item and broadcasts EngineEvent::ItemExpired
    let purged = engine.purge_expired_items().unwrap();
    assert_eq!(purged, vec![(expired_id, true)]);
    assert!(engine.storage().get_item(expired_id).unwrap().is_none());
    assert!(engine.storage().get_item(live_otp.id).unwrap().is_some());
    assert!(engine.storage().get_item(note.id).unwrap().is_some());

    let got_event = timeout(Duration::from_secs(3), async {
        loop {
            if let Ok(EngineEvent::ItemExpired { item_id, is_otp }) = events.recv().await {
                if item_id == expired_id {
                    return is_otp;
                }
            }
        }
    })
    .await
    .expect("received ItemExpired event");
    assert!(got_event);

    engine.shutdown();
}

#[tokio::test]
async fn copied_note_keeps_its_text_while_passive_code_expires() {
    let dir = tempdir().unwrap();
    let engine = UniSyncEngine::start(test_config(dir.path(), "OTP expiry", PlatformKind::Linux))
        .await
        .unwrap();
    let body = "The office verification code is 4829 and the delivery is due tomorrow morning.";
    let note = engine
        .capture_local_text(body.into(), None, None, &ClipboardProbe::default())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(note.plain_text_preview().as_deref(), Some(body));
    assert!(note.expires_at_ms.is_none());
    let badge = note.otp_info.as_ref().unwrap();
    assert_eq!(badge.normalized_code, "4829");
    assert!(badge.badge_expires_at_ms.is_some());

    let passive = engine
        .capture_otp(OtpCaptureInput {
            raw_text: "Your Uber code is 4829.".into(),
            title: None,
            sender: None,
            app_id: None,
            app_name: None,
            channel: OtpChannel::Sms,
            received_at_ms: now_unix_ms(),
        })
        .await
        .unwrap()
        .unwrap();
    assert_ne!(passive.id, note.id);
    assert!(passive.expires_at_ms.is_some());
    assert!(engine.consume_otp(note.id, true).await.unwrap());
    assert_eq!(
        engine
            .storage()
            .get_item(note.id)
            .unwrap()
            .unwrap()
            .plain_text_preview()
            .as_deref(),
        Some(body)
    );
    assert!(engine.consume_otp(passive.id, true).await.unwrap());
    assert!(
        engine
            .storage()
            .get_item(passive.id)
            .unwrap()
            .unwrap()
            .is_deleted
    );
    engine.shutdown();
}

#[tokio::test]
async fn clipboard_and_sms_codes_keep_separate_lifetimes_in_both_orders() {
    let dir = tempdir().unwrap();
    let engine = UniSyncEngine::start(test_config(dir.path(), "Separate OTPs", PlatformKind::Linux))
        .await
        .unwrap();
    let probe = ClipboardProbe::default();
    for (code, sms_first) in [("482910", true), ("482911", false)] {
        let capture_copy = || engine.capture_local_text(code.into(), None, None, &probe);
        let capture_sms = || engine.capture_otp(OtpCaptureInput {
            raw_text: format!("{code} is your verification code"),
            title: None,
            sender: None,
            app_id: None,
            app_name: None,
            channel: OtpChannel::Sms,
            received_at_ms: now_unix_ms(),
        });
        let (copy, sms) = if sms_first {
            let sms = capture_sms().await.unwrap().unwrap();
            (capture_copy().await.unwrap().unwrap(), sms)
        } else {
            let copy = capture_copy().await.unwrap().unwrap();
            (copy, capture_sms().await.unwrap().unwrap())
        };
        assert_ne!(copy.id, sms.id);
        assert_eq!(copy.content_hash, sms.content_hash);
        assert!(copy.expires_at_ms.is_none());
        assert!(sms.expires_at_ms.is_some());
        if sms_first {
            let note = "I edited this into a note to keep.";
            assert!(engine.edit_text(sms.id, note.into(), None).await.unwrap());
            let edited = engine.storage().get_item(sms.id).unwrap().unwrap();
            assert!(edited.expires_at_ms.is_none());
            assert!(edited.otp_info.is_none());
            assert_eq!(edited.plain_text_preview().as_deref(), Some(note));
        } else {
            engine.consume_otp(sms.id, true).await.unwrap();
        }
        let saved_copy = engine.storage().get_item(copy.id).unwrap().unwrap();
        assert!(!saved_copy.is_deleted);
        assert_eq!(saved_copy.plain_text_preview().as_deref(), Some(code));
    }
    engine.shutdown();
}

#[tokio::test]
async fn e2e_clipboard_auto_otp_detection_and_smart_lens_counts() {
    let dir = tempdir().unwrap();
    let engine = UniSyncEngine::start(test_config(dir.path(), "SmartHost", PlatformKind::Linux))
        .await
        .unwrap();
    let probe = ClipboardProbe::default();

    // Clean single-token 6-digit code copied to clipboard -> auto-tagged as OTP
    let clip_otp = engine
        .capture_local_text("482910".into(), None, None, &probe)
        .await
        .unwrap()
        .unwrap();
    assert!(clip_otp.otp_info.is_some());
    assert!(clip_otp.expires_at_ms.is_none());
    assert!(clip_otp
        .otp_info
        .as_ref()
        .unwrap()
        .badge_expires_at_ms
        .is_some());

    // Color -> DevDesign
    engine
        .capture_local_text("#4F46E5".into(), None, None, &probe)
        .await
        .unwrap()
        .unwrap();

    // Email contact -> WebContacts
    engine
        .capture_local_text("Reach team@unisync.org".into(), None, None, &probe)
        .await
        .unwrap()
        .unwrap();

    // Non-OTP currency prose -> Notes (must NOT attach otp_info)
    let price = engine
        .capture_local_text("Invoice total is $1,234.56 USD".into(), None, None, &probe)
        .await
        .unwrap()
        .unwrap();
    assert!(price.otp_info.is_none());
    assert!(price.expires_at_ms.is_none());

    let counts = engine.smart_lens_counts().unwrap();
    assert_eq!(counts.get(&SmartLens::Codes), Some(&1));
    assert_eq!(counts.get(&SmartLens::DevDesign), Some(&1));
    assert_eq!(counts.get(&SmartLens::WebContacts), Some(&1));
    assert_eq!(counts.get(&SmartLens::Notes), Some(&1));
    assert_eq!(counts.get(&SmartLens::Media), Some(&0));
    assert_eq!(counts.get(&SmartLens::Files), Some(&0));

    let dev_items = engine
        .search(&SearchFilter {
            smart_lens: Some(SmartLens::DevDesign),
            limit: 10,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(dev_items.len(), 1);
    assert_eq!(dev_items[0].plain_text_preview().as_deref(), Some("#4F46E5"));

    let web_items = engine
        .search(&SearchFilter {
            smart_lens: Some(SmartLens::WebContacts),
            limit: 10,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(web_items.len(), 1);

    engine.shutdown();
}

#[tokio::test]
async fn e2e_imap_watcher_captures_from_mock_tcp_server_into_engine() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let server_task = tokio::spawn(async move {
        if let Ok((socket, _)) = listener.accept().await {
            let mut reader = BufReader::new(socket);
            let _ = reader
                .get_mut()
                .write_all(b"* OK Mock IMAP Ready\r\n")
                .await;
            let mut line = String::new();
            loop {
                line.clear();
                let Ok(n) = reader.read_line(&mut line).await else {
                    break;
                };
                if n == 0 {
                    break;
                }
                let mut parts = line.trim().splitn(2, ' ');
                let tag = parts.next().unwrap_or("A0");
                let cmd = parts.next().unwrap_or("");
                let upper = cmd.to_ascii_uppercase();
                if upper.starts_with("CAPABILITY") {
                    let _ = reader
                        .get_mut()
                        .write_all(
                            format!("* CAPABILITY IMAP4rev1\r\n{tag} OK CAPABILITY\r\n").as_bytes(),
                        )
                        .await;
                } else if upper.starts_with("LOGIN") {
                    let _ = reader
                        .get_mut()
                        .write_all(format!("{tag} OK LOGIN\r\n").as_bytes())
                        .await;
                } else if upper.starts_with("EXAMINE") {
                    let _ = reader
                        .get_mut()
                        .write_all(format!("* 1 EXISTS\r\n* OK [UIDVALIDITY 1]\r\n{tag} OK [READ-ONLY] EXAMINE\r\n").as_bytes())
                        .await;
                } else if upper.starts_with("UID SEARCH UNSEEN") {
                    let _ = reader
                        .get_mut()
                        .write_all(format!("* SEARCH 99\r\n{tag} OK SEARCH\r\n").as_bytes())
                        .await;
                } else if upper.starts_with("UID FETCH 99") {
                    assert!(upper.contains("BODY.PEEK[]<0."));
                    let message = "From: Linear <auth@linear.app>\r\nSubject: Linear login code\r\n\r\nPRIVATE_EMAIL_BODY: Enter verification code 314159 to sign in to Linear.";
                    let seconds = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap()
                        .as_secs();
                    let received = chrono::DateTime::from_timestamp(seconds as i64 - 30, 0)
                        .unwrap()
                        .format("%e-%b-%Y %T %z");
                    let resp = format!(
                        "* 1 FETCH (UID 99 INTERNALDATE \"{received}\" BODY[]<0> {{{}}}\r\n{message})\r\n{tag} OK FETCH\r\n",
                        message.len(),
                    );
                    let _ = reader.get_mut().write_all(resp.as_bytes()).await;
                } else if upper.starts_with("LOGOUT") {
                    let _ = reader
                        .get_mut()
                        .write_all(format!("{tag} OK LOGOUT\r\n").as_bytes())
                        .await;
                    break;
                }
            }
        }
    });

    let dir = tempdir().unwrap();
    let engine = UniSyncEngine::start(test_config(dir.path(), "ImapHost", PlatformKind::Linux))
        .await
        .unwrap();
    let mut events = engine.subscribe();

    engine
        .start_imap_watcher(ImapOtpConfig {
            enabled: true,
            host: "127.0.0.1".into(),
            port: addr.port(),
            username: "dev@example.com".into(),
            password: "secret".into(),
            mailbox: "INBOX".into(),
            poll_interval_secs: 5,
            use_idle: false,
            use_tls: false,
        })
        .unwrap();

    let captured = timeout(Duration::from_secs(10), async {
        loop {
            if let Ok(EngineEvent::LocalPasteCaptured(rec)) = events.recv().await {
                if rec.otp_info.is_some() {
                    return rec;
                }
            }
        }
    })
    .await
    .expect("IMAP watcher captured OTP into UniSyncEngine");

    let otp = captured.otp_info.as_ref().unwrap();
    assert_eq!(otp.normalized_code, "314159");
    assert_eq!(otp.channel, OtpChannel::Imap);
    assert_eq!(otp.service_name.as_deref(), Some("Linear"));
    assert_eq!(otp.domain_hint.as_deref(), Some("linear.app"));
    assert_eq!(captured.plain_text_preview().as_deref(), Some("314159"));

    engine.stop_imap_watcher();
    server_task.abort();
    engine.shutdown();
}
