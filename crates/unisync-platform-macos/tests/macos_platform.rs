#![cfg(target_os = "macos")]

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::Path;
use std::sync::OnceLock;
use std::time::Duration;
use tempfile::tempdir;
use tokio::sync::Mutex as AsyncMutex;
use tokio::time::timeout;
use unisync_core::{
    evaluate_capture_policy, CaptureDecision, ClipboardProbe, DeviceIdentity, EngineConfig,
    EngineEvent, PrivacyPolicyConfig, SecretVault, UniSyncEngine, ORIGIN_MARKER_MACOS,
};
use unisync_platform_macos::{
    clear_pasteboard_if_matches, configure_non_activating_floating_panel, fulfill_lazy_file_token,
    get_cursor_screen_pos, is_accessibility_trusted, make_window_non_activating, probe_pasteboard,
    read_pasteboard_snapshot, recognize_text_from_image_bytes, register_lazy_remote_files,
    render_text_png, resolve_paste_keycode, set_autostart_in_dir, write_image_with_origin,
    write_otp_to_pasteboard, write_record_to_pasteboard_with_staging, write_text_with_origin,
    write_text_with_origin_and_url,
    KeychainSecretVault, MacosClipboardService, PasteboardBackupGuard, PlatformError,
    AUTO_GENERATED_PASTEBOARD_TYPE, LAUNCH_AGENT_LABEL, TRANSIENT_PASTEBOARD_TYPE,
    UNISYNC_ORIGIN_PASTEBOARD_TYPE,
};
use unisync_protocol::{ClipboardDownloadMode, ClipboardDownloadPolicy, PairingMode, PlatformKind};
use uuid::Uuid;

/// Serializes tests that touch the global macOS `NSPasteboard.general`.
fn pasteboard_test_mutex() -> &'static AsyncMutex<()> {
    static LOCK: OnceLock<AsyncMutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| AsyncMutex::new(()))
}

fn test_engine_config(dir: &Path, name: &str, platform: PlatformKind) -> EngineConfig {
    let mut cfg = EngineConfig::default_for(dir.to_path_buf(), name.to_string(), platform);
    cfg.bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
    cfg.enable_mdns = false;
    cfg.enable_iroh = false;
    cfg
}

#[test]
fn vision_ocr_extracts_text_from_rendered_png() {
    let png_bytes = render_text_png("UNISYNC MACOS 2026", 840, 200)
        .expect("CoreGraphics should render test PNG");
    assert!(
        png_bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
        "rendered buffer must be a valid PNG"
    );

    let extracted = recognize_text_from_image_bytes(&png_bytes)
        .expect("Apple Vision OCR should succeed on rendered PNG");
    let upper = extracted.to_uppercase();
    assert!(
        upper.contains("UNISYNC") && upper.contains("MACOS") && upper.contains("2026"),
        "expected Vision OCR to extract 'UNISYNC MACOS 2026', got: {extracted:?}"
    );
}

#[test]
fn pasteboard_write_with_origin_marker_evaluates_to_ignore() {
    let _lock = pasteboard_test_mutex().blocking_lock();
    let _backup = PasteboardBackupGuard::capture();

    let plain = "UniSync macOS multi-rep probe test";
    let html = "<strong>UniSync macOS multi-rep probe test</strong>";
    let rtf = br"{\rtf1\ansi UniSync macOS multi-rep probe test}";

    let written_cc = write_text_with_origin("test-origin-marker", Some(plain), Some(html), Some(rtf))
        .expect("write_text_with_origin should succeed");
    assert!(written_cc >= 0);

    let probe_res = probe_pasteboard().expect("probe_pasteboard should succeed");
    assert!(!probe_res.torn_read);
    assert_eq!(probe_res.before_change_count, probe_res.after_change_count);
    assert!(
        probe_res
            .probe
            .advertised_formats
            .iter()
            .any(|f| f == ORIGIN_MARKER_MACOS),
        "expected {ORIGIN_MARKER_MACOS} in {:?}",
        probe_res.probe.advertised_formats
    );

    let decision = evaluate_capture_policy(&probe_res.probe, &PrivacyPolicyConfig::default_enabled());
    assert_eq!(
        decision,
        CaptureDecision::Ignore {
            reason: "self_origin_marker"
        }
    );

    let snap = read_pasteboard_snapshot().expect("read_pasteboard_snapshot should succeed");
    assert!(!snap.torn_read);
    assert_eq!(snap.plain_text.as_deref(), Some(plain));
    assert_eq!(snap.html.as_deref(), Some(html));
    assert_eq!(snap.rtf.as_deref(), Some(rtf.as_slice()));
}

#[test]
fn gallery_jpeg_offers_native_data_and_a_readable_png_on_the_same_copy() {
    let _lock = pasteboard_test_mutex().blocking_lock();
    let _backup = PasteboardBackupGuard::capture();
    let mut jpeg = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(64, 48)
        .write_to(&mut jpeg, image::ImageFormat::Jpeg)
        .unwrap();
    write_image_with_origin("gallery", jpeg.get_ref(), "image/jpeg").unwrap();

    let snapshot = read_pasteboard_snapshot().unwrap();
    let formats = &snapshot.probe.advertised_formats;
    for expected in ["public.jpeg", "public.png", UNISYNC_ORIGIN_PASTEBOARD_TYPE] {
        assert!(formats.iter().any(|format| format == expected));
    }
    let image = snapshot.image.unwrap();
    assert_eq!(image.mime_type, "image/png");
    assert_eq!((image.width, image.height), (Some(64), Some(48)));
    assert!(image::load_from_memory(&image.bytes).is_ok());
}

#[test]
fn pasteboard_raw_png_preserves_hidpi_dimensions_and_origin_marker() {
    let _lock = pasteboard_test_mutex().blocking_lock();
    let _backup = PasteboardBackupGuard::capture();

    let png = render_text_png("HIDPI", 288, 144).expect("render HiDPI PNG");
    write_image_with_origin("img-origin-test", &png, "image/png")
        .expect("write_image_with_origin should succeed");

    let probe_res = probe_pasteboard().expect("probe_pasteboard");
    assert_eq!(
        evaluate_capture_policy(&probe_res.probe, &PrivacyPolicyConfig::default_enabled()),
        CaptureDecision::Ignore {
            reason: "self_origin_marker"
        }
    );

    let snap = read_pasteboard_snapshot().expect("read_pasteboard_snapshot");
    let img = snap.image.expect("image should be present on pasteboard");
    assert_eq!(img.mime_type, "image/png");
    assert_eq!(img.width, Some(288));
    assert_eq!(img.height, Some(144));
    assert_eq!(img.bytes, png);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn lazy_remote_file_provider_pulls_and_stages_only_on_demand() {
    let _lock = pasteboard_test_mutex().lock().await;
    let _backup = PasteboardBackupGuard::capture();

    let sender_dir = tempdir().unwrap();
    let receiver_dir = tempdir().unwrap();
    let staging_dir = tempdir().unwrap();

    let sender = UniSyncEngine::start(test_engine_config(
        sender_dir.path(),
        "PrabeshPC",
        PlatformKind::Windows,
    ))
    .await
    .expect("start sender");
    let receiver = UniSyncEngine::start(test_engine_config(
        receiver_dir.path(),
        "PraBookPro",
        PlatformKind::MacOs,
    ))
    .await
    .expect("start receiver");

    let mut rx_events = receiver.subscribe();

    // Pair sender and receiver over loopback QUIC TLS 1.3 mTLS
    let pin = sender
        .start_pairing_acceptor(PairingMode::Pin6, 120)
        .unwrap()
        .pin6
        .unwrap();
    receiver
        .pair_with_pin(sender.local_quic_addr(), &pin)
        .await
        .expect("pair");
    tokio::time::sleep(Duration::from_millis(80)).await;

    // Sender copies a file
    let src_file = sender_dir.path().join("quarterly-report.txt");
    let payload = b"Lazy macOS NSPasteboardItemDataProvider verified payload!\n".repeat(128);
    std::fs::write(&src_file, &payload).unwrap();

    let file_rec = sender
        .capture_local_files(
            vec![src_file],
            &ClipboardProbe {
                source_app_name: Some("Explorer".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap()
        .expect("captured file");
    let blob_hash = file_rec.representations[0]
        .blob_ref
        .as_ref()
        .unwrap()
        .blob_hash;

    // Receiver gets lightweight metadata over QUIC
    let remote_rec = timeout(Duration::from_secs(5), async {
        loop {
            match rx_events.recv().await {
                Ok(EngineEvent::RemotePasteReceived(r)) if r.id == file_rec.id => return r,
                _ => continue,
            }
        }
    })
    .await
    .expect("receiver should get remote file record");

    // Confirm ZERO bytes downloaded prior to paste!
    assert!(!receiver.blob_store().has_blob(&blob_hash));

    // Register lazy NSPasteboardItemDataProvider promise on macOS pasteboard
    let reg = register_lazy_remote_files(&receiver, &remote_rec, staging_dir.path().to_path_buf())
        .expect("register lazy files");
    assert_eq!(reg.tokens.len(), 1);

    // Probe only metadata: must advertise com.unisync.origin + public.file-url without pulling bytes!
    let probe_res = probe_pasteboard().expect("probe lazy pasteboard");
    assert_eq!(
        evaluate_capture_policy(&probe_res.probe, &PrivacyPolicyConfig::default_enabled()),
        CaptureDecision::Ignore {
            reason: "self_origin_marker"
        }
    );
    assert!(
        probe_res
            .probe
            .advertised_formats
            .iter()
            .any(|f| f == "public.file-url"),
        "expected public.file-url promise in {:?}",
        probe_res.probe.advertised_formats
    );
    assert!(
        !receiver.blob_store().has_blob(&blob_hash),
        "probe must NOT trigger lazy remote blob download"
    );

    assert!(std::fs::read_dir(staging_dir.path()).unwrap().next().is_none());

    // Trigger Swift NSPasteboardItemDataProvider -> Rust callback -> QUIC pull -> BLAKE3 verify -> staging!
    let file_url = fulfill_lazy_file_token(reg.tokens[0]).await
        .expect("lazy NSPasteboardItemDataProvider fulfillment should succeed");
    assert!(
        file_url.starts_with("file://"),
        "expected file:// URL, got {file_url}"
    );
    let staged_path = url::Url::parse(&file_url).unwrap().to_file_path().unwrap();
    assert!(staged_path.starts_with(staging_dir.path()));
    assert_eq!(staged_path.file_name().unwrap(), "quarterly-report.txt");

    assert!(
        staged_path.exists(),
        "expected staged file at {}",
        staged_path.display()
    );
    let staged_bytes = std::fs::read(&staged_path).expect("read staged file");
    assert_eq!(staged_bytes, payload);
    assert_eq!(
        *blake3::hash(&staged_bytes).as_bytes(),
        blob_hash,
        "staged file BLAKE3 digest must match announced blob hash"
    );
    write_record_to_pasteboard_with_staging(
        &receiver,
        &remote_rec,
        staging_dir.path().to_path_buf(),
    )
    .await
    .expect("write a cached file from History");
    let snapshot = read_pasteboard_snapshot().expect("read file offer on the first request");
    assert_eq!(snapshot.file_paths.len(), 1);
    assert_eq!(std::fs::read(&snapshot.file_paths[0]).unwrap(), payload);

    sender.shutdown();
    receiver.shutdown();
}

#[test]
fn cursor_pos_accessibility_and_window_null_guard_execute_cleanly() {
    let (x, y) = get_cursor_screen_pos();
    assert!(x.is_finite() && y.is_finite(), "cursor pos must be finite: ({x}, {y})");

    // Must return cleanly without prompting or crashing
    let _trusted: bool = is_accessibility_trusted(false);

    // Null pointer must be rejected safely
    let err = unsafe { make_window_non_activating(std::ptr::null_mut()) };
    assert!(matches!(err, Err(PlatformError::InvalidArgument(_))));

    // Dynamic keyboard-layout keycode resolution for 'v' must return a valid virtual keycode (< 128)
    let v_keycode = resolve_paste_keycode();
    assert!(v_keycode < 128, "resolved paste keycode must be < 128, got {v_keycode}");
}

#[test]
fn launch_agent_autostart_writes_and_removes_valid_plist() {
    let dir = tempdir().unwrap();
    let app_path = Path::new("/Applications/UniSync & Co.app/Contents/MacOS/unisync-desktop");

    set_autostart_in_dir(dir.path(), true, app_path).expect("enable autostart");
    let plist_path = dir.path().join("com.unisync.desktop.plist");
    assert!(plist_path.exists());

    let contents = std::fs::read_to_string(&plist_path).unwrap();
    assert!(contents.contains(LAUNCH_AGENT_LABEL));
    assert!(contents.contains("<string>/usr/bin/open</string>"));
    assert!(contents.contains("<string>-g</string>"));
    assert!(contents.contains("<string>-a</string>"));
    assert!(contents.contains("<string>/Applications/UniSync &amp; Co.app</string>"));
    assert!(contents.contains("<string>--args</string>"));
    assert!(contents.contains("<string>--minimized</string>"));
    assert!(!contents.contains("Contents/MacOS/unisync-desktop"));
    assert!(contents.contains("<key>RunAtLoad</key>"));
    assert!(contents.contains("<true/>"));

    // Raw binary outside any `.app` bundle falls back to direct binary invocation
    let raw_bin = Path::new("/usr/local/bin/unisync-desktop");
    set_autostart_in_dir(dir.path(), true, raw_bin).expect("enable raw autostart");
    let raw_contents = std::fs::read_to_string(&plist_path).unwrap();
    assert!(raw_contents.contains("<string>/usr/local/bin/unisync-desktop</string>"));
    assert!(!raw_contents.contains("/usr/bin/open"));

    set_autostart_in_dir(dir.path(), false, app_path).expect("disable autostart");
    assert!(!plist_path.exists());
}

#[test]
fn keychain_secret_vault_roundtrip_update_and_delete() {
    let test_service = format!("com.unisync.test.{}", Uuid::new_v4());
    let vault = KeychainSecretVault::with_service_and_account(&test_service, "unit-test-account");

    // Ensure clean state
    vault.delete_secrets().expect("clean initial keychain entry");
    assert!(vault.load_secrets().expect("empty load").is_none());

    // Save first identity (SecItemAdd)
    let id1 = DeviceIdentity::generate();
    vault.save_secrets(id1.secrets()).expect("SecItemAdd");
    let loaded1 = vault
        .load_secrets()
        .expect("SecItemCopyMatching")
        .expect("secrets must exist");
    assert_eq!(
        DeviceIdentity::from_secrets(loaded1).device_id(),
        id1.device_id()
    );

    // Update with second identity (SecItemUpdate)
    let id2 = DeviceIdentity::generate();
    vault.save_secrets(id2.secrets()).expect("SecItemUpdate");
    let loaded2 = vault
        .load_secrets()
        .expect("SecItemCopyMatching after update")
        .expect("updated secrets must exist");
    assert_eq!(
        DeviceIdentity::from_secrets(loaded2).device_id(),
        id2.device_id()
    );

    // Clean up Keychain entry politely
    vault.delete_secrets().expect("SecItemDelete");
    assert!(vault.load_secrets().expect("load after delete").is_none());
}

#[test]
fn keychain_migrate_from_file_moves_secrets_and_erases_legacy_file() {
    let dir = tempdir().unwrap();
    let legacy_path = dir.path().join("identity.vault");
    let id = DeviceIdentity::generate();

    // Write legacy CBOR plaintext vault matching PlatformSecretVault format
    let mut raw = Vec::new();
    ciborium::into_writer(id.secrets(), &mut raw).expect("encode legacy secrets");
    std::fs::write(&legacy_path, &raw).expect("write legacy vault");

    let test_service = format!("com.unisync.migrate.test.{}", Uuid::new_v4());
    let vault = KeychainSecretVault::with_service_and_account(&test_service, "migrate-account");
    vault.delete_secrets().expect("clean initial");

    let migrated = vault
        .migrate_from_file(&legacy_path)
        .expect("migrate legacy vault");
    assert!(migrated, "first migration should return true");
    assert!(!legacy_path.exists(), "legacy plaintext file must be deleted");

    let loaded = vault
        .load_secrets()
        .expect("load migrated secrets")
        .expect("migrated secrets present in keychain");
    assert_eq!(DeviceIdentity::from_secrets(loaded).device_id(), id.device_id());

    // Calling again when file is gone is a clean no-op
    assert!(!vault
        .migrate_from_file(&legacy_path)
        .expect("second migration"));

    // A different valid identity must survive a subsequent migration attempt.
    let different = DeviceIdentity::generate();
    let mut different_bytes = Vec::new();
    ciborium::into_writer(different.secrets(), &mut different_bytes).unwrap();
    std::fs::write(&legacy_path, &different_bytes).unwrap();
    assert!(vault.migrate_from_file(&legacy_path).is_err());
    assert_eq!(std::fs::read(&legacy_path).unwrap(), different_bytes);

    std::fs::write(&legacy_path, &raw).unwrap();
    assert!(!vault.migrate_from_file(&legacy_path).expect("remove verified duplicate"));
    assert!(!legacy_path.exists());

    vault.delete_secrets().expect("cleanup keychain");
}

#[test]
fn pasteboard_write_url_populates_public_url_uti() {
    let _lock = pasteboard_test_mutex().blocking_lock();
    let _backup = PasteboardBackupGuard::capture();

    let url = "https://github.com/prabeshbhetwal/unisync";
    write_text_with_origin_and_url("url-origin-test", Some(url), Some(url), None, None)
        .expect("write url with origin");

    let probe_res = probe_pasteboard().expect("probe url pasteboard");
    assert!(
        probe_res
            .probe
            .advertised_formats
            .iter()
            .any(|f| f == "public.url"),
        "expected public.url in {:?}",
        probe_res.probe.advertised_formats
    );
    let snap = read_pasteboard_snapshot().expect("read url snapshot");
    assert_eq!(snap.plain_text.as_deref(), Some(url));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn lazy_remote_folder_bundle_preserves_hierarchy_and_empty_dirs() {
    let _lock = pasteboard_test_mutex().lock().await;
    let _backup = PasteboardBackupGuard::capture();

    let sender_dir = tempdir().unwrap();
    let receiver_dir = tempdir().unwrap();
    let staging_dir = tempdir().unwrap();

    let sender = UniSyncEngine::start(test_engine_config(
        sender_dir.path(),
        "PrabeshPC",
        PlatformKind::Windows,
    ))
    .await
    .expect("start sender");
    let receiver = UniSyncEngine::start(test_engine_config(
        receiver_dir.path(),
        "PraBookPro",
        PlatformKind::MacOs,
    ))
    .await
    .expect("start receiver");

    let mut rx_events = receiver.subscribe();
    let pin = sender
        .start_pairing_acceptor(PairingMode::Pin6, 120)
        .unwrap()
        .pin6
        .unwrap();
    receiver
        .pair_with_pin(sender.local_quic_addr(), &pin)
        .await
        .expect("pair");
    tokio::time::sleep(Duration::from_millis(80)).await;

    // Create a nested folder with an empty subdirectory + a sibling standalone file
    let bundle_root = sender_dir.path().join("DesignAssets");
    std::fs::create_dir_all(bundle_root.join("nested/empty")).unwrap();
    std::fs::write(bundle_root.join("top.txt"), b"top-level content").unwrap();
    std::fs::write(bundle_root.join("nested/deep.txt"), b"deep-level content").unwrap();
    let standalone = sender_dir.path().join("notes.md");
    std::fs::write(&standalone, b"# standalone notes").unwrap();

    let rec = sender
        .capture_local_files(vec![bundle_root, standalone], &ClipboardProbe::default())
        .await
        .unwrap()
        .expect("captured folder + file");

    let remote_rec = timeout(Duration::from_secs(5), async {
        loop {
            match rx_events.recv().await {
                Ok(EngineEvent::RemotePasteReceived(r)) if r.id == rec.id => return r,
                _ => continue,
            }
        }
    })
    .await
    .expect("receiver got remote folder record");

    let reg = register_lazy_remote_files(&receiver, &remote_rec, staging_dir.path().to_path_buf())
        .expect("register lazy folder bundle");
    // Must register 2 top-level roots (DesignAssets folder + notes.md), NOT flattened individual files!
    assert_eq!(reg.tokens.len(), 2);

    // Concurrent fulfillment on the folder token must serialize cleanly and return the folder URL
    let folder_token = reg.tokens[0];
    let t1 = tokio::spawn(fulfill_lazy_file_token(folder_token));
    let t2 = tokio::spawn(fulfill_lazy_file_token(folder_token));
    let url1 = t1.await.unwrap().expect("fulfill folder 1");
    let url2 = t2.await.unwrap().expect("fulfill folder 2");
    assert_eq!(url1, url2);

    let staged_folder = url::Url::parse(&url1).unwrap().to_file_path().unwrap();
    assert!(staged_folder.starts_with(staging_dir.path()));
    assert_eq!(staged_folder.file_name().unwrap(), "DesignAssets");
    assert!(staged_folder.is_dir(), "folder root must be staged as directory");
    assert!(
        staged_folder.join("nested/empty").is_dir(),
        "empty nested directory must be preserved"
    );
    assert_eq!(
        std::fs::read(staged_folder.join("top.txt")).unwrap(),
        b"top-level content"
    );
    assert_eq!(
        std::fs::read(staged_folder.join("nested/deep.txt")).unwrap(),
        b"deep-level content"
    );

    let file_url = fulfill_lazy_file_token(reg.tokens[1]).await.expect("fulfill standalone file");
    assert!(file_url.ends_with("/notes.md"));

    sender.shutdown();
    receiver.shutdown();
}

#[tokio::test]
async fn clipboard_service_applies_remote_paste_without_echo_loop() {
    let _lock = pasteboard_test_mutex().lock().await;
    let _backup = PasteboardBackupGuard::capture();

    let sender_dir = tempdir().unwrap();
    let receiver_dir = tempdir().unwrap();
    let staging_dir = tempdir().unwrap();

    let sender = UniSyncEngine::start(test_engine_config(
        sender_dir.path(),
        "PrabeshPC",
        PlatformKind::Windows,
    ))
    .await
    .expect("start sender");
    let receiver = UniSyncEngine::start(test_engine_config(
        receiver_dir.path(),
        "PraBookPro",
        PlatformKind::MacOs,
    ))
    .await
    .expect("start receiver");

    let mut sender_events = sender.subscribe();

    let pin = sender
        .start_pairing_acceptor(PairingMode::Pin6, 120)
        .unwrap()
        .pin6
        .unwrap();
    receiver
        .pair_with_pin(sender.local_quic_addr(), &pin)
        .await
        .expect("pair");
    tokio::time::sleep(Duration::from_millis(80)).await;

    let service = MacosClipboardService::start_with_staging_root(
        receiver.clone(),
        staging_dir.path().to_path_buf(),
    )
    .expect("start clipboard service");

    let marker_text = format!("UniSync Remote Auto-Apply {}", Uuid::new_v4());
    sender
        .capture_local_text(
            marker_text.clone(),
            Some(format!("<em>{marker_text}</em>")),
            None,
            &ClipboardProbe {
                source_app_name: Some("Notepad".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap()
        .expect("capture on sender");

    // Wait for receiver's MacosClipboardService to write it to NSPasteboard.general
    timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(snap) = read_pasteboard_snapshot() {
                if snap.plain_text.as_deref() == Some(marker_text.as_str()) {
                    assert!(
                        snap.probe
                            .advertised_formats
                            .iter()
                            .any(|f| f == ORIGIN_MARKER_MACOS),
                        "applied remote paste must carry com.unisync.origin"
                    );
                    return;
                }
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("receiver clipboard service should apply remote paste to NSPasteboard");

    // Wait past two 200 ms poll ticks and assert sender NEVER receives an echoed paste back!
    let echo = timeout(Duration::from_millis(600), async {
        loop {
            match sender_events.recv().await {
                Ok(EngineEvent::RemotePasteReceived(rec)) => return Some(rec),
                _ => continue,
            }
        }
    })
    .await;
    assert!(
        echo.is_err(),
        "com.unisync.origin must prevent any echo loop back to sender"
    );

    let file_path = sender_dir.path().join("first-remote-paste.txt");
    let payload = b"First remote file paste";
    std::fs::write(&file_path, payload).unwrap();
    sender
        .capture_local_files(vec![file_path], &ClipboardProbe::default())
        .await
        .expect("capture a small file on the sender")
        .expect("new file clip");
    timeout(Duration::from_secs(10), async {
        loop {
            if probe_pasteboard().is_ok_and(|snapshot| {
                snapshot.probe.advertised_formats.iter().any(|f| f == "public.file-url")
            }) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("remote file offer should be published");
    let snapshot = read_pasteboard_snapshot().expect("read the first remote file offer");
    assert_eq!(snapshot.file_paths.len(), 1);
    assert_eq!(std::fs::read(&snapshot.file_paths[0]).unwrap(), payload);

    service.stop().await;
    sender.shutdown();
    receiver.shutdown();
}

#[tokio::test]
async fn clipboard_service_updates_live_privacy_policy_and_automatic_sync() {
    let _lock = pasteboard_test_mutex().lock().await;
    let _backup = PasteboardBackupGuard::capture();

    let dir = tempdir().unwrap();
    let engine = UniSyncEngine::start(test_engine_config(
        dir.path(),
        "PraBookPro",
        PlatformKind::MacOs,
    ))
    .await
    .expect("start engine");

    let service = MacosClipboardService::start_with_automatic_sync(engine.clone(), false)
        .expect("start disabled clipboard service");

    let mut custom = PrivacyPolicyConfig::default_enabled();
    custom
        .excluded_app_ids
        .push("com.example.secret-vault".to_string());
    custom
        .excluded_app_substrings
        .push("Keepass".to_string());
    service.set_privacy_policy(custom.clone());

    let observed = service.privacy_policy();
    assert_eq!(observed.excluded_app_ids, custom.excluded_app_ids);
    assert_eq!(observed.excluded_app_substrings, custom.excluded_app_substrings);
    assert!(observed.capture_enabled);

    // Toggling automatic sync on and off must cleanly re-baseline without panicking or leaking guards
    service.set_automatic_sync(true);
    service.set_automatic_sync(false);

    service.stop().await;
    engine.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn spilled_80kib_text_and_html_hydrates_fully_under_text_only_policy() {
    let _lock = pasteboard_test_mutex().lock().await;
    let _backup = PasteboardBackupGuard::capture();

    let sender_dir = tempdir().unwrap();
    let receiver_dir = tempdir().unwrap();
    let staging_dir = tempdir().unwrap();

    let sender = UniSyncEngine::start(test_engine_config(
        sender_dir.path(),
        "PrabeshPC",
        PlatformKind::Windows,
    ))
    .await
    .expect("start sender");
    let receiver = UniSyncEngine::start(test_engine_config(
        receiver_dir.path(),
        "PraBookPro",
        PlatformKind::MacOs,
    ))
    .await
    .expect("start receiver");

    // Set TextOnly policy on receiver to prove >64 KiB spilled text/HTML is NOT treated as a binary attachment.
    receiver
        .set_clipboard_download_policy(
            ClipboardDownloadPolicy {
                mode: ClipboardDownloadMode::TextOnly,
                limit_bytes: 0,
            },
            false,
        )
        .expect("set TextOnly policy");

    let mut rx_events = receiver.subscribe();
    let pin = sender
        .start_pairing_acceptor(PairingMode::Pin6, 120)
        .unwrap()
        .pin6
        .unwrap();
    receiver
        .pair_with_pin(sender.local_quic_addr(), &pin)
        .await
        .expect("pair");
    tokio::time::sleep(Duration::from_millis(80)).await;

    let service = MacosClipboardService::start_with_staging_root(
        receiver.clone(),
        staging_dir.path().to_path_buf(),
    )
    .expect("start clipboard service");

    let unique = Uuid::new_v4().to_string();
    let prefix = format!("START-{unique}-");
    let suffix = format!("-END-{unique}");
    let filler_len = 80 * 1024 - prefix.len() - suffix.len();
    let full_text = format!("{prefix}{}{suffix}", "X".repeat(filler_len));
    let full_html = format!("<p>{full_text}</p>");
    assert_eq!(full_text.len(), 80 * 1024);

    let captured = sender
        .capture_local_text(
            full_text.clone(),
            Some(full_html.clone()),
            None,
            &ClipboardProbe {
                source_app_name: Some("VSCode".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap()
        .expect("capture 80 KiB spilled text");

    // Confirm both representations spilled to BlobStore while keeping truncated inline preview.
    let text_rep = captured
        .representations
        .iter()
        .find(|r| r.rep_type == unisync_protocol::PasteType::Text)
        .expect("text rep");
    assert!(
        text_rep.blob_ref.is_some(),
        "80 KiB text must spill to BlobStore"
    );
    assert!(
        text_rep
            .inline_data
            .as_ref()
            .is_some_and(|b| b.len() < full_text.len()),
        "inline_data should only hold truncated preview"
    );

    let remote_rec = timeout(Duration::from_secs(5), async {
        loop {
            match rx_events.recv().await {
                Ok(EngineEvent::RemotePasteReceived(r)) if r.id == captured.id => return r,
                _ => continue,
            }
        }
    })
    .await
    .expect("receiver got remote 80 KiB record");

    // 1) Passive MacosClipboardService auto-apply under TextOnly must hydrate all 80 KiB (text + HTML)!
    timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(snap) = read_pasteboard_snapshot() {
                if snap.plain_text.as_deref() == Some(full_text.as_str()) {
                    assert_eq!(snap.plain_text.as_ref().map(String::len), Some(80 * 1024));
                    assert_eq!(snap.html.as_deref(), Some(full_html.as_str()));
                    return;
                }
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("MacosClipboardService should hydrate full 80 KiB text and HTML under TextOnly");

    // 2) Explicit plain_text_only manual write must ALSO hydrate all 80 KiB (not 8 KiB preview)!
    service
        .write_record_and_wait(&remote_rec, true)
        .await
        .expect("explicit plain-text write");
    let manual_snap = read_pasteboard_snapshot().expect("read manual snapshot");
    assert_eq!(manual_snap.plain_text.as_deref(), Some(full_text.as_str()));
    assert_eq!(manual_snap.html, None);

    service.stop().await;
    sender.shutdown();
    receiver.shutdown();
}

#[tokio::test]
async fn ephemeral_otp_pasteboard_write_sets_transient_markers_and_clears_only_when_matching() {
    let _pb_lock = pasteboard_test_mutex().lock().await;
    let _backup = PasteboardBackupGuard::capture();

    assert!(write_otp_to_pasteboard("   ").is_err());

    write_otp_to_pasteboard("482910").expect("write ephemeral OTP");
    let probe = probe_pasteboard().expect("probe pasteboard");
    assert!(
        probe
            .probe
            .advertised_formats
            .iter()
            .any(|t| t == UNISYNC_ORIGIN_PASTEBOARD_TYPE),
        "OTP pasteboard write must carry com.unisync.origin"
    );
    assert!(
        probe
            .probe
            .advertised_formats
            .iter()
            .any(|t| t == TRANSIENT_PASTEBOARD_TYPE),
        "OTP pasteboard write must carry org.nspasteboard.TransientType"
    );
    assert!(
        probe
            .probe
            .advertised_formats
            .iter()
            .any(|t| t == AUTO_GENERATED_PASTEBOARD_TYPE),
        "OTP pasteboard write must carry org.nspasteboard.AutoGeneratedType"
    );

    let snap = read_pasteboard_snapshot().expect("read OTP snapshot");
    assert_eq!(snap.plain_text.as_deref(), Some("482910"));

    // Non-matching code must leave clipboard untouched.
    assert!(!clear_pasteboard_if_matches("999999").expect("non-matching clear"));
    let still_there = read_pasteboard_snapshot().expect("read after non-matching clear");
    assert_eq!(still_there.plain_text.as_deref(), Some("482910"));

    // Matching code clears clipboard safely.
    assert!(clear_pasteboard_if_matches(" 482910 ").expect("matching clear"));
    let cleared = read_pasteboard_snapshot().expect("read after matching clear");
    assert_eq!(cleared.plain_text, None);

    use unisync_platform_macos::{clear_otp_item_if_matches, write_otp_item_to_pasteboard};
    write_otp_item_to_pasteboard(1, "482910").unwrap();
    write_otp_item_to_pasteboard(2, "482910").unwrap();
    assert!(!clear_otp_item_if_matches(1, "482910").unwrap());
    assert!(clear_otp_item_if_matches(2, "482910").unwrap());
    write_otp_to_pasteboard("482910").unwrap();
    let html = "<strong>482910</strong>";
    write_text_with_origin("replacement", Some("482910"), Some(html), None).unwrap();
    assert!(!clear_pasteboard_if_matches("482910").unwrap());
    let replacement = read_pasteboard_snapshot().unwrap();
    assert_eq!(replacement.plain_text.as_deref(), Some("482910"));
    assert_eq!(replacement.html.as_deref(), Some(html));

    // Null pointer guard on floating panel helper.
    let err = unsafe { configure_non_activating_floating_panel(std::ptr::null_mut()) };
    assert!(matches!(err, Err(PlatformError::InvalidArgument(_))));
}
