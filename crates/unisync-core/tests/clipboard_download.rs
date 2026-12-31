use std::net::{Ipv4Addr, SocketAddr};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tempfile::tempdir;
use tokio::time::{sleep, timeout};
use unisync_core::{
    ClipboardDownloadMode, ClipboardDownloadPolicy, ClipboardProbe, EngineConfig, EngineEvent,
    SearchFilter, TransferStatus, UniSyncEngine,
};
use unisync_protocol::{PairingMode, PasteRecord, PasteType, PlatformKind};

const MIB: u64 = 1024 * 1024;
const OFF: ClipboardDownloadPolicy = ClipboardDownloadPolicy {
    mode: ClipboardDownloadMode::Off,
    limit_bytes: 0,
};
const TEXT: ClipboardDownloadPolicy = ClipboardDownloadPolicy {
    mode: ClipboardDownloadMode::TextOnly,
    limit_bytes: 0,
};

fn up_to(limit_bytes: u64) -> ClipboardDownloadPolicy {
    ClipboardDownloadPolicy {
        mode: ClipboardDownloadMode::SizeLimit,
        limit_bytes,
    }
}

fn config(path: &Path, platform: PlatformKind) -> EngineConfig {
    let mut config =
        EngineConfig::default_for(path.to_path_buf(), platform.display_name().into(), platform);
    config.bind_addr = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));
    config.enable_mdns = false;
    config.enable_iroh = false;
    config
}

async fn pair(host: &Arc<UniSyncEngine>, joiner: &Arc<UniSyncEngine>) {
    let offer = host.start_pairing_acceptor(PairingMode::Pin6, 120).unwrap();
    joiner
        .pair_with_pin(host.local_quic_addr(), &offer.pin6.unwrap())
        .await
        .unwrap();
}

async fn wait_for(description: &str, ready: impl FnMut() -> bool) {
    wait_within(Duration::from_secs(20), description, ready).await;
}

async fn wait_within(limit: Duration, description: &str, mut ready: impl FnMut() -> bool) {
    timeout(limit, async {
        while !ready() {
            sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for {description}"));
}

fn has_history(engine: &UniSyncEngine, record: &PasteRecord) -> bool {
    engine
        .search(&SearchFilter {
            limit: 100,
            ..Default::default()
        })
        .unwrap()
        .iter()
        .any(|item| item.id == record.id)
}

#[tokio::test]
async fn shared_rule_overrides_local_choice_and_reaches_an_offline_device_after_restart() {
    let mac_dir = tempdir().unwrap();
    let win_dir = tempdir().unwrap();
    let phone_dir = tempdir().unwrap();
    let mac = UniSyncEngine::start(config(mac_dir.path(), PlatformKind::MacOs))
        .await
        .unwrap();
    let win = UniSyncEngine::start(config(win_dir.path(), PlatformKind::Windows))
        .await
        .unwrap();
    let phone_config = config(phone_dir.path(), PlatformKind::Android);
    let phone = UniSyncEngine::start(phone_config.clone()).await.unwrap();
    assert_eq!(mac.clipboard_download_policy().effective, up_to(100 * MIB));
    assert_eq!(win.clipboard_download_policy().effective, up_to(100 * MIB));
    assert_eq!(
        phone.clipboard_download_policy().effective,
        up_to(100 * MIB)
    );
    pair(&mac, &win).await;
    pair(&mac, &phone).await;

    phone.set_clipboard_download_policy(OFF, false).unwrap();
    let phone_id = phone.device_id();
    phone.shutdown();
    drop(phone);

    let shared = up_to(317 * MIB + 1);
    win.set_clipboard_download_policy(shared, true).unwrap();
    wait_for("Windows rule on Mac", || {
        mac.clipboard_download_policy().shared == Some(shared)
    })
    .await;
    let restarted_phone = UniSyncEngine::start(phone_config).await.unwrap();
    assert_eq!(restarted_phone.device_id(), phone_id);
    wait_for("shared policy on the restarted phone", || {
        restarted_phone.clipboard_download_policy().uses_shared
    })
    .await;
    let state = restarted_phone.clipboard_download_policy();
    assert_eq!(state.local, OFF);
    assert_eq!(state.effective, shared);

    restarted_phone
        .set_clipboard_download_policy(TEXT, false)
        .unwrap();
    assert_eq!(restarted_phone.clipboard_download_policy().effective, TEXT);
    assert_eq!(win.clipboard_download_policy().effective, shared);
    restarted_phone
        .set_clipboard_download_policy(ClipboardDownloadPolicy::UNLIMITED, true)
        .unwrap();
    wait_for("unlimited rule from Android", || {
        [mac.as_ref(), win.as_ref()].iter().all(|engine| {
            engine.clipboard_download_policy().effective == ClipboardDownloadPolicy::UNLIMITED
        })
    })
    .await;
    mac.set_clipboard_download_policy(OFF, true).unwrap();
    wait_for("new all-device rule on both peers", || {
        restarted_phone.clipboard_download_policy().effective == OFF
            && win.clipboard_download_policy().effective == OFF
    })
    .await;
    assert!(win.set_clipboard_download_policy(up_to(0), false).is_err());
    restarted_phone.shutdown();
    win.shutdown();
    mac.shutdown();
}

#[tokio::test]
async fn eligible_files_cache_and_large_items_keep_history_without_automatic_download() {
    let mac_dir = tempdir().unwrap();
    let phone_dir = tempdir().unwrap();
    let mac = UniSyncEngine::start(config(mac_dir.path(), PlatformKind::MacOs))
        .await
        .unwrap();
    let phone_config = config(phone_dir.path(), PlatformKind::Android);
    let phone = UniSyncEngine::start(phone_config.clone()).await.unwrap();
    pair(&mac, &phone).await;
    phone
        .set_clipboard_download_policy(up_to(65_536), false)
        .unwrap();

    let data = vec![0x75; 65_536];
    let small = mac_dir.path().join("at-the-limit.bin");
    std::fs::write(&small, &data).unwrap();
    let small = mac
        .capture_local_files(vec![small], &ClipboardProbe::default())
        .await
        .unwrap()
        .unwrap();
    let small_blob = small.representations[0].blob_ref.as_ref().unwrap();
    wait_for("automatic download at exact cap", || {
        phone.bundle_available(small_blob)
    })
    .await;
    assert!(has_history(&phone, &small));
    wait_for("durable clipboard delivery acknowledgement", || {
        mac.clipboard_delivery_acks(small.id)
            .unwrap()
            .contains(&phone.device_id())
    })
    .await;

    let paths: Vec<_> = [0x47, 0x48]
        .into_iter()
        .map(|value| {
            let path = mac_dir.path().join(format!("group-{value}.bin"));
            std::fs::write(&path, vec![value; 40_000]).unwrap();
            path
        })
        .collect();
    let group = mac
        .capture_local_files(paths, &ClipboardProbe::default())
        .await
        .unwrap()
        .unwrap();
    wait_for("over-limit group in history", || {
        has_history(&phone, &group)
    })
    .await;
    assert!(!phone.can_auto_download_clipboard(&group));

    let mut large_items = vec![];
    for gib in [1, 10]
        .into_iter()
        .filter(|_| cfg!(unix) && std::env::var_os("UNISYNC_QA_LARGE_FILES").is_some())
    {
        let size = gib * 1024 * MIB;
        let path = mac_dir.path().join(format!("video-{gib}GiB.mp4"));
        // A sparse fixture exercises the true file size and hashing without allocating 11 GiB.
        std::fs::File::create(&path).unwrap().set_len(size).unwrap();
        let item = mac
            .capture_local_files(vec![path], &ClipboardProbe::default())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(item.total_size_bytes, size);
        wait_for("large metadata in receiving history", || {
            has_history(&phone, &item)
        })
        .await;
        assert!(!phone.can_auto_download_clipboard(&item));
        large_items.push(item);
    }
    sleep(Duration::from_millis(2_200)).await;
    let group_blob = group.representations[0].blob_ref.as_ref().unwrap();
    assert!(!phone.bundle_available(group_blob));

    // A remote folder with a separately stored manifest cannot understate its
    // size to pass the cap, even if all three advertised totals agree.
    let mut understated = group.clone();
    let mut manifest = Vec::new();
    ciborium::into_writer(&group_blob.file_manifest, &mut manifest).unwrap();
    let mut metadata = understated.representations[0].clone();
    metadata.mime_type = unisync_core::SPILLED_MANIFEST_MIME.into();
    metadata.size_bytes = manifest.len() as u64;
    let meta_blob = metadata.blob_ref.as_mut().unwrap();
    meta_blob.file_manifest.clear();
    meta_blob.total_size_bytes = metadata.size_bytes;
    meta_blob.blob_hash = phone.blob_store().put_bytes(&manifest).unwrap();
    understated.representations.push(metadata);
    understated.total_size_bytes = 1;
    let payload = &mut understated.representations[0];
    payload.size_bytes = 1;
    let payload_blob = payload.blob_ref.as_mut().unwrap();
    payload_blob.file_manifest.clear();
    payload_blob.total_size_bytes = 1;
    assert!(phone.can_auto_download_clipboard(&understated));
    let mut oversized = understated.clone();
    let meta = &mut oversized.representations[1];
    meta.size_bytes = 65_536;
    meta.blob_ref.as_mut().unwrap().total_size_bytes = 65_536;
    assert!(!phone.can_auto_download_clipboard(&oversized));
    let meta = &mut oversized.representations[1];
    meta.size_bytes = 64 * MIB;
    meta.blob_ref.as_mut().unwrap().total_size_bytes = 64 * MIB;
    assert!(phone
        .stage_file_bundle(&oversized, phone_dir.path())
        .await
        .unwrap_err()
        .to_string()
        .contains("oversized spilled manifest"));
    let stage = phone_dir.path().join("understated");
    let error = phone
        .stage_file_bundle(&understated, &stage)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("manifest size mismatch"));
    assert!(!stage.exists());

    phone.run_gc().unwrap();
    for item in &large_items {
        assert!(has_history(&phone, item));
        assert!(!phone.bundle_available(item.representations[0].blob_ref.as_ref().unwrap()));
    }

    phone
        .set_clipboard_download_policy(ClipboardDownloadPolicy::UNLIMITED, false)
        .unwrap();
    assert!(phone.can_auto_download_clipboard(&group));
    let mut invalid = group.clone();
    invalid.representations[0].blob_ref = None;
    assert!(!phone.can_auto_download_clipboard(&invalid));
    let mut invalid = group.clone();
    invalid.total_size_bytes = 0;
    assert!(!phone.can_auto_download_clipboard(&invalid));
    let mut invalid = group.clone();
    let blob = invalid.representations[0].blob_ref.as_mut().unwrap();
    blob.file_manifest[0].size_bytes = u64::MAX;
    assert!(!phone.can_auto_download_clipboard(&invalid));

    phone.keep_clipboard_item_offline(group.id).await.unwrap();
    assert!(phone.clipboard_item_kept_offline(group.id));
    phone.set_retention_policy(0, 0);
    phone.run_gc().unwrap();
    assert!(has_history(&phone, &group));
    mac.shutdown();
    phone.shutdown();
    drop(phone);

    let restarted = UniSyncEngine::start(phone_config).await.unwrap();
    assert_eq!(
        restarted.clipboard_download_policy().effective,
        ClipboardDownloadPolicy::UNLIMITED
    );
    assert!(restarted.clipboard_item_kept_offline(group.id));
    let materialized = restarted
        .stage_file_bundle(&group, &phone_dir.path().join("paste"))
        .await
        .unwrap();
    assert_eq!(std::fs::read(&materialized[0]).unwrap(), vec![0x47; 40_000]);
    assert_eq!(std::fs::read(&materialized[1]).unwrap(), vec![0x48; 40_000]);
    restarted.shutdown();
}

#[tokio::test]
async fn android_gallery_image_reaches_mac_history_and_live_clipboard_under_limit() {
    let mac_dir = tempdir().unwrap();
    let phone_dir = tempdir().unwrap();
    let mac = UniSyncEngine::start(config(mac_dir.path(), PlatformKind::MacOs))
        .await
        .unwrap();
    let phone = UniSyncEngine::start(config(phone_dir.path(), PlatformKind::Android))
        .await
        .unwrap();
    mac.set_clipboard_download_policy(up_to(50 * MIB), false)
        .unwrap();
    pair(&mac, &phone).await;
    timeout(Duration::from_secs(20), async {
        while phone.connected_peers().await.is_empty() || mac.connected_peers().await.is_empty() {
            sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("live clipboard connection");
    let mut events = mac.subscribe();

    // Test the opaque transfer without dimensions or a thumbnail, as sent by Android's file bridge.
    let bytes = vec![0x75; 457 * 1024];
    let sent = phone
        .capture_local_image(
            bytes.clone(),
            "image/jpeg".into(),
            None,
            None,
            None,
            &ClipboardProbe {
                platform: Some(PlatformKind::Android),
                source_app_name: Some("Android clipboard".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap()
        .unwrap();
    let received = timeout(Duration::from_secs(20), async {
        loop {
            if let EngineEvent::RemotePasteReceived(record) = events.recv().await.unwrap() {
                if record.id == sent.id {
                    return record;
                }
            }
        }
    })
    .await
    .expect("live image event for the Mac pasteboard");
    assert!(has_history(&mac, &received));
    assert!(mac.can_auto_download_clipboard(&received));
    assert_eq!(received.primary_type, PasteType::Image);
    let rep = &received.representations[0];
    assert_eq!(rep.mime_type, "image/jpeg");
    let blob = rep.blob_ref.as_ref().unwrap();
    assert!(blob.file_name.as_deref().unwrap().ends_with(".jpg"));
    wait_for("automatic image download on Mac", || {
        mac.bundle_available(blob)
    })
    .await;
    assert_eq!(
        mac.downloaded_clipboard_image(received.id, received.updated_hlc),
        Some(received.clone())
    );
    let mut stale = received.updated_hlc;
    stale.physical_ms -= 1;
    assert!(mac.downloaded_clipboard_image(received.id, stale).is_none());
    assert_eq!(
        mac.load_representation_bytes(received.id, rep, Some(phone.device_id()))
            .await
            .unwrap(),
        bytes
    );
    mac.set_clipboard_download_policy(TEXT, false).unwrap();
    assert!(mac
        .downloaded_clipboard_image(received.id, received.updated_hlc)
        .is_none());
    phone.shutdown();
    mac.shutdown();
}

// The engine resolves the download directory before saving. Temporary directories
// may use an alias such as /var on macOS or a non-verbatim path on Windows.
fn canonical_download(directory: &Path, saved: &Path) -> std::path::PathBuf {
    let directory = directory.canonicalize().unwrap();
    let saved = saved.canonicalize().unwrap();
    assert!(
        saved.starts_with(&directory),
        "saved outside the test download directory"
    );
    saved
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn repeated_android_shares_send_the_original_only_to_the_selected_mac() {
    let (src, dst, other) = (tempdir().unwrap(), tempdir().unwrap(), tempdir().unwrap());
    let phone = UniSyncEngine::start(config(src.path(), PlatformKind::Android))
        .await
        .unwrap();
    let receiver = config(dst.path(), PlatformKind::MacOs);
    let download_dir = receiver.download_dir.clone();
    let mac = UniSyncEngine::start(receiver).await.unwrap();
    let pc = UniSyncEngine::start(config(other.path(), PlatformKind::Windows))
        .await
        .unwrap();
    let large = std::env::var_os("UNISYNC_QA_LARGE_FILES").is_some();
    if !large {
        pair(&phone, &mac).await;
        pair(&phone, &pc).await;
    }
    mac.set_clipboard_download_policy(TEXT, false).unwrap();

    // Exercise the original and its smaller inline preview independently. The
    // large-file run also crosses the Android byte-array limit.
    let mib = if large { 17 } else { 1 };
    let mut original = vec![17; (mib * MIB) as usize];
    original.extend_from_slice(b"last line of the scrolling screenshot");
    let clip = phone
        .capture_screenshot_with_preview(
            original.clone(),
            "image/png".into(),
            false,
            Some(b"preview".to_vec()),
            || Ok(None),
        )
        .await
        .unwrap()
        .unwrap();
    let blob = clip.representations[0].blob_ref.as_ref().unwrap();
    let path = phone
        .pull_remote_blob_to_path(
            clip.id,
            blob.blob_hash,
            blob.total_size_bytes,
            None,
            src.path().join("scroll.png"),
        )
        .await
        .unwrap();
    if large {
        // Match the emulator fixture: a local screenshot predates joining, and the
        // phone learns a direct address for both existing members of the Circle.
        pair(&mac, &pc).await;
        pair(&pc, &phone).await;
        wait_for("Mac knows about the phone", || {
            mac.active_members().len() == 3
        })
        .await;
        pair(&mac, &phone).await;
    }
    timeout(Duration::from_secs(20), async {
        while phone.connected_peers().await.len() != 2 {
            sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("both devices must be online");
    let mut paths = std::collections::HashSet::new();
    for _ in 0..2 {
        let offer = phone
            .send_clip_files_to_peer(mac.device_id(), vec![path.clone()], None, vec![clip.id])
            .await
            .unwrap();
        let id = offer.transfer_id;
        wait_for("offer at the selected Mac", || {
            mac.get_transfer(id).is_some()
        })
        .await;
        mac.accept_transfer(id, None).await.unwrap();
        wait_for("receipts at both ends", || {
            [phone.as_ref(), mac.as_ref()].iter().all(|engine| {
                engine
                    .get_transfer(id)
                    .is_some_and(|t| t.status == TransferStatus::Completed)
            })
        })
        .await;
        let receipt = mac.get_transfer(id).unwrap();
        assert_eq!(receipt.saved_paths.len(), 1);
        assert!(paths.insert(canonical_download(&download_dir, &receipt.saved_paths[0])));
        assert!(std::fs::read(&receipt.saved_paths[0]).unwrap() == original);
        assert!(!has_history(&mac, &clip));
        assert!(!has_history(&pc, &clip));
        assert!(pc.list_transfers().is_empty());
    }
    // Later receipts must leave the earlier downloads intact.
    for path in paths {
        assert!(std::fs::read(path).unwrap() == original);
    }
    pc.shutdown();
    mac.shutdown();
    phone.shutdown();
}

#[tokio::test]
#[ignore = "run alongside the isolated Android instrumentation test on the same host"]
async fn receive_emulator_scroll_capture() {
    use sha2::{Digest, Sha256};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    // This socket is only for the test fixture. File offers, acceptance and
    // receipts use the real Android share sheet, JNI and paired QUIC transport.
    let port: u16 = std::env::var("UNISYNC_ANDROID_TEST_PORT")
        .expect("set the emulator fixture port")
        .parse()
        .unwrap();
    let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port))
        .await
        .unwrap();
    // Keep fixture coordination on loopback even on physical hardware. Only
    // bind QUIC to a specific private interface when explicitly requested.
    let bind_ip = std::env::var("UNISYNC_ANDROID_TEST_LAN")
        .map(|ip| ip.parse::<Ipv4Addr>().expect("invalid test interface"))
        .unwrap_or(Ipv4Addr::LOCALHOST);
    assert!(bind_ip.is_loopback() || bind_ip.is_private());
    let (dst, other) = (tempdir().unwrap(), tempdir().unwrap());
    let mut receiver = config(dst.path(), PlatformKind::MacOs);
    receiver.bind_addr = SocketAddr::from((bind_ip, 0));
    let download_dir = receiver.download_dir.clone();
    receiver.auto_accept_file_transfers = false;
    let mac = UniSyncEngine::start(receiver).await.unwrap();
    let mut bystander = config(other.path(), PlatformKind::Windows);
    bystander.bind_addr = SocketAddr::from((bind_ip, 0));
    bystander.auto_accept_file_transfers = true;
    let other_downloads = bystander.download_dir.clone();
    std::fs::create_dir_all(&other_downloads).unwrap();
    let pc = UniSyncEngine::start(bystander).await.unwrap();
    pair(&mac, &pc).await;
    mac.set_clipboard_download_policy(TEXT, false).unwrap();
    let (mut channel, _) = timeout(Duration::from_secs(300), listener.accept())
        .await
        .expect("the Android instrumentation test did not connect")
        .unwrap();
    let mut scroll = [0; 32];
    let mut restored = [0; 32];
    for hash in [&mut scroll, &mut restored] {
        timeout(Duration::from_secs(10), channel.read_exact(hash))
            .await
            .unwrap()
            .unwrap();
    }
    assert_ne!(scroll, restored);
    // Pair directly over the selected test interface for each peer. The device
    // must see both online before it offers the file to just the Mac.
    let limit = Duration::from_secs(90);
    for host in [&pc, &mac] {
        let offer = host.start_pairing_acceptor(PairingMode::Pin6, 120).unwrap();
        let reply = format!(
            "{} {}\n",
            host.local_quic_addr().port(),
            offer.pin6.unwrap()
        );
        channel.write_all(reply.as_bytes()).await.unwrap();
        wait_within(limit, "all devices in one Circle", || {
            mac.active_members().len() == 3 && pc.active_members().len() == 3
        })
        .await;
    }
    drop(listener);

    let mut received = std::collections::HashMap::new();
    let offers = [vec![scroll], vec![scroll], vec![scroll, restored]];
    for (index, mut expected) in offers.into_iter().enumerate() {
        wait_within(limit, "Android file offer", || {
            mac.list_transfers()
                .iter()
                .any(|t| t.status == TransferStatus::Offered)
        })
        .await;
        let id = mac
            .list_transfers()
            .into_iter()
            .find(|t| t.status == TransferStatus::Offered)
            .unwrap()
            .transfer_id;
        let accepted = mac.accept_transfer(id, None).await.unwrap();
        let receipt = timeout(limit, async {
            loop {
                if let Some(current) = mac
                    .get_transfer(id)
                    .filter(|t| t.status == TransferStatus::Completed)
                {
                    return current;
                }
                sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .unwrap_or_else(|_| {
            let state = mac.get_transfer(id).expect("accepted offer disappeared");
            panic!(
                "Offer {} timed out on Mac. {:?}, {}/{} bytes, {}/{} files, error={:?}, peer={:?}",
                index + 1,
                state.status,
                state.transferred_bytes,
                state.total_bytes,
                state.completed_files,
                state.total_files,
                state.error,
                mac.peer_diagnostics(accepted.peer_device_id),
            )
        });
        assert_eq!(receipt.saved_paths.len(), expected.len());
        assert_eq!(receipt.total_files as usize, expected.len());
        assert_eq!(receipt.completed_files, receipt.total_files);
        let mut actual = Vec::new();
        let mut saved_bytes = 0u64;
        for path in &receipt.saved_paths {
            let path = canonical_download(&download_dir, path);
            let bytes = std::fs::read(&path).unwrap();
            saved_bytes += bytes.len() as u64;
            let hash = <[u8; 32]>::from(Sha256::digest(&bytes));
            let extension = path.extension().and_then(|ext| ext.to_str());
            if hash == scroll {
                assert_eq!(extension, Some("png"));
                assert!(bytes.len() as u64 > 16 * MIB);
            } else {
                assert!(matches!(extension, Some("jpg" | "jpeg")));
            }
            assert!(received.insert(path, hash).is_none(), "reused a saved file");
            actual.push(hash);
        }
        assert_eq!(receipt.total_bytes, saved_bytes);
        assert_eq!(receipt.transferred_bytes, saved_bytes);
        expected.sort_unstable();
        actual.sort_unstable();
        assert_eq!(actual, expected);
    }
    let confirmed = timeout(limit, channel.read_u8()).await.unwrap().unwrap();
    assert_eq!(confirmed, 1);
    assert_eq!(mac.list_transfers().len(), 3);
    assert_eq!(received.len(), 4);
    for (path, expected) in received {
        let saved = std::fs::read(path).unwrap();
        assert_eq!(<[u8; 32]>::from(Sha256::digest(saved)), expected);
    }
    assert!(pc.list_transfers().is_empty());
    assert!(std::fs::read_dir(other_downloads).unwrap().next().is_none());
    for engine in [&mac, &pc] {
        assert!(engine
            .search(&SearchFilter {
                limit: 10,
                ..Default::default()
            })
            .unwrap()
            .is_empty());
        engine.shutdown();
    }
}

#[tokio::test]
async fn ios_preserves_legacy_limit_then_streams_in_chunks_when_unlimited() {
    let ios_dir = tempdir().unwrap();
    let ios_config = config(ios_dir.path(), PlatformKind::Ios);
    let ios = UniSyncEngine::start(ios_config.clone()).await.unwrap();
    assert_eq!(ios.clipboard_download_policy().effective, up_to(100 * MIB));
    ios.set_clipboard_download_policy(up_to(5 * MIB), false)
        .unwrap();
    ios.shutdown();
    drop(ios);

    let ios = UniSyncEngine::start(ios_config).await.unwrap();
    assert_eq!(ios.clipboard_download_policy().effective, up_to(5 * MIB));
    let host_dir = tempdir().unwrap();
    let host = UniSyncEngine::start(config(host_dir.path(), PlatformKind::Windows))
        .await
        .unwrap();
    pair(&host, &ios).await;
    host.set_clipboard_download_policy(ClipboardDownloadPolicy::UNLIMITED, true)
        .unwrap();
    wait_for("unlimited rule on iOS", || {
        ios.clipboard_download_policy().effective == ClipboardDownloadPolicy::UNLIMITED
    })
    .await;

    // Keep debug CI lightweight. The large-file run also crosses the memory
    // and frame limits with a real transfer, using the same 1 MiB chunk path.
    let path = host_dir.path().join("stream.bin");
    let size = if std::env::var_os("UNISYNC_QA_LARGE_FILES").is_some() {
        64 * MIB + 1
    } else {
        2 * MIB + 1
    };
    std::fs::File::create(&path).unwrap().set_len(size).unwrap();
    let item = host
        .capture_local_files(vec![path], &ClipboardProbe::default())
        .await
        .unwrap()
        .unwrap();
    let blob = item.representations[0].blob_ref.as_ref().unwrap();
    assert!(ios
        .pull_remote_blob(item.id, blob.blob_hash, 64 * MIB + 1, None)
        .await
        .unwrap_err()
        .to_string()
        .contains("in-memory limit"));
    wait_for("file metadata on iOS", || has_history(&ios, &item)).await;
    assert!(ios.can_auto_download_clipboard(&item));
    timeout(Duration::from_secs(180), async {
        while !ios.bundle_available(blob) {
            sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("chunked automatic download to disk");
    ios.shutdown();
    host.shutdown();
}

#[tokio::test]
async fn large_image_streams_from_encrypted_capture_and_gc_retains_history() {
    let src = tempdir().unwrap();
    let dst = tempdir().unwrap();
    let mut sender = config(src.path(), PlatformKind::Windows);
    let mut receiver = config(dst.path(), PlatformKind::Ios);
    sender.local_ref_threshold_bytes = MIB;
    receiver.local_ref_threshold_bytes = MIB;
    let host = UniSyncEngine::start(sender).await.unwrap();
    let phone = UniSyncEngine::start(receiver).await.unwrap();
    pair(&host, &phone).await;
    let len = if std::env::var_os("UNISYNC_QA_LARGE_FILES").is_some() {
        100 * MIB
    } else {
        MIB + 17
    };
    let image = host
        .capture_local_image(
            vec![17; len as usize],
            "image/png".into(),
            None,
            None,
            None,
            &ClipboardProbe::default(),
        )
        .await
        .unwrap()
        .unwrap();
    let blob = image.representations[0].blob_ref.as_ref().unwrap();
    assert!(host.blob_store().has_blob(&blob.blob_hash));
    assert!(phone.can_auto_download_clipboard(&image));
    let mut large = image.clone();
    let rep = &mut large.representations[0];
    rep.mime_type = "image/tiff".into();
    let large_blob = rep.blob_ref.as_mut().unwrap();
    large_blob.total_size_bytes = 70 * MIB;
    large_blob.file_name = Some("../untrusted.exe".into());
    let offer = UniSyncEngine::large_image_file(&large).unwrap();
    assert_eq!(offer.primary_type, unisync_protocol::PasteType::File);
    assert_eq!(
        offer.representations[0]
            .blob_ref
            .as_ref()
            .unwrap()
            .file_name,
        Some(format!("image-{}.tiff", image.id))
    );
    assert_eq!(large.primary_type, unisync_protocol::PasteType::Image);
    timeout(Duration::from_secs(240), async {
        while !phone.bundle_available(blob) {
            sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("image automatically streamed to disk");
    let paths = phone.storage().local_ref_paths(&blob.blob_hash).unwrap();
    assert_eq!(paths.len(), 1);
    assert_eq!(std::fs::metadata(&paths[0]).unwrap().len(), len);
    if let Some(file) = UniSyncEngine::large_image_file(&image) {
        let staged = phone
            .stage_file_bundle(&file, &dst.path().join("paste"))
            .await
            .unwrap();
        assert_eq!(staged.len(), 1);
        assert_eq!(std::fs::metadata(&staged[0]).unwrap().len(), len);
        std::fs::remove_file(&staged[0]).unwrap();
    }
    phone.set_retention_policy(86_400_000, len - 1);
    phone.run_gc().unwrap();
    assert!(has_history(&phone, &image));
    assert!(!phone.bundle_available(blob));
    assert!(!paths[0].exists());
    assert!(!phone.can_auto_download_clipboard(&image));
    host.shutdown();
    phone.shutdown();
}

#[tokio::test]
async fn low_memory_process_leaves_pending_download_for_main_app() {
    let src = tempdir().unwrap();
    let dst = tempdir().unwrap();
    let host = UniSyncEngine::start(config(src.path(), PlatformKind::Windows))
        .await
        .unwrap();
    let main = config(dst.path(), PlatformKind::Ios);
    let mut extension = main.clone();
    extension.enable_clipboard_download_worker = false;
    let phone = UniSyncEngine::start(extension).await.unwrap();
    pair(&host, &phone).await;
    let image = host
        .capture_local_image(
            vec![42; 256],
            "image/png".into(),
            None,
            None,
            None,
            &ClipboardProbe::default(),
        )
        .await
        .unwrap()
        .unwrap();
    let blob = image.representations[0].blob_ref.as_ref().unwrap();
    wait_for("metadata in extension", || has_history(&phone, &image)).await;
    sleep(Duration::from_millis(2300)).await;
    assert!(!phone.bundle_available(blob));
    phone.shutdown();
    drop(phone);
    let phone = UniSyncEngine::start(main).await.unwrap();
    wait_for("queued image in main app", || phone.bundle_available(blob)).await;
    host.shutdown();
    phone.shutdown();
}
