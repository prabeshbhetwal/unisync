//! Full live multi-node E2E suite for:
//! 1. All 7 Clipboard Representations (Text, URL, HTML, RTF, Image, File/Folder manifest, Color)
//! 2. Attachment Download Policies (Off, TextOnly, SizeLimit, Unlimited, Keep Offline, lazy remote fetch)
//! 3. Multi-recipient Direct File & Folder Transfers (Quick Save auto-accept, manual accept, decline,
//!    cancel, retry, and exact byte + BLAKE3 verification)
//! 4. Ephemeral OTP across 3 live nodes (capture, cross-source dedup, burn-after-paste ConsumeOtp,
//!    DismissOtp, and TTL auto-expiry sweep across all 3 nodes)
//! 5. Spaces, Work Safe isolation, CRDT convergence (pin/tag/edit/delete + 60s undo + local-only delete),
//!    and encrypted `.unisync-backup` export/import roundtrip.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tempfile::tempdir;
use tokio::time::{sleep, timeout};
use unisync_core::{
    now_unix_ms, ClipboardDownloadMode, ClipboardDownloadPolicy, ClipboardProbe, DeviceSpaceRole,
    EngineConfig, EngineEvent, OtpCaptureInput, SearchFilter, ShelfSearchFilter, SpaceRoutingRule,
    SpaceRuleMatchKind, SpaceScope, TransferDirection, TransferStatus, UniSyncEngine,
};
use unisync_protocol::{
    HlcTimestamp, OtpChannel, OtpInfo, PairingMode, PasteRecord, PasteRepresentation, PasteType,
    PlatformKind, SharingScope, SpaceId,
};
use uuid::Uuid;

fn test_config(dir: &Path, name: &str, platform: PlatformKind) -> EngineConfig {
    let mut cfg = EngineConfig::default_for(dir.to_path_buf(), name.to_string(), platform);
    cfg.bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
    cfg.enable_mdns = false;
    cfg.enable_iroh = false;
    cfg.url_previews_enabled = false;
    cfg
}

async fn pair_and_connect(host: &Arc<UniSyncEngine>, joiner: &Arc<UniSyncEngine>) {
    let offer = host.start_pairing_acceptor(PairingMode::Pin6, 120).unwrap();
    joiner
        .pair_with_pin(host.local_quic_addr(), &offer.pin6.unwrap())
        .await
        .expect("SPAKE2 PIN pairing");
    let _ = joiner
        .connect_peer_quic(host.device_id(), host.local_quic_addr())
        .await;
    timeout(Duration::from_secs(15), async {
        while !host
            .connected_peers()
            .await
            .iter()
            .any(|(id, _)| *id == joiner.device_id())
            || !joiner
                .connected_peers()
                .await
                .iter()
                .any(|(id, _)| *id == host.device_id())
        {
            sleep(Duration::from_millis(30)).await;
        }
    })
    .await
    .expect("paired nodes connected");
}

async fn wait_for(description: &str, max: Duration, mut cond: impl FnMut() -> bool) {
    timeout(max, async {
        while !cond() {
            sleep(Duration::from_millis(35)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for {description}"));
}

// =============================================================================
// 1. All 7 Clipboard Representations End-to-End Across Live Nodes
// =============================================================================

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn e2e_all_seven_clipboard_representations_across_live_nodes() {
    let dir_a = tempdir().unwrap();
    let dir_b = tempdir().unwrap();

    let node_a = UniSyncEngine::start(test_config(dir_a.path(), "Node-A", PlatformKind::MacOs))
        .await
        .unwrap();
    let node_b = UniSyncEngine::start(test_config(dir_b.path(), "Node-B", PlatformKind::Windows))
        .await
        .unwrap();
    // Allow auto-download up to 10 MiB so images & folders can be verified seamlessly
    node_b
        .set_clipboard_download_policy(
            ClipboardDownloadPolicy {
                mode: ClipboardDownloadMode::SizeLimit,
                limit_bytes: 10 * 1024 * 1024,
            },
            false,
        )
        .unwrap();
    pair_and_connect(&node_a, &node_b).await;

    // 1) Text (plain text + Rust code classification)
    let text_rec = node_a
        .capture_local_text(
            "pub fn unisync_e2e(x: u32) -> u32 {\n    x + 1\n}".into(),
            None,
            None,
            &ClipboardProbe {
                source_app_name: Some("Zed".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(text_rec.primary_type, PasteType::Text);
    assert!(text_rec.is_code_snippet);
    assert_eq!(text_rec.code_language.as_deref(), Some("rust"));

    // 2) URL
    let url_rec = node_a
        .capture_local_text(
            "https://unisync.dev/releases/v0.12".into(),
            None,
            None,
            &ClipboardProbe {
                source_app_name: Some("Arc".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(url_rec.primary_type, PasteType::Url);

    // 3) HTML (with plain-text fallback)
    let html_rec = node_a
        .capture_local_text(
            "Bold Release Headline".into(),
            Some("<h1><b>Bold Release Headline</b></h1>".into()),
            None,
            &ClipboardProbe {
                source_app_name: Some("Chrome".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(html_rec.primary_type, PasteType::Html);

    // 4) RTF (with plain-text fallback)
    let rtf_payload = br"{\rtf1\ansi\deff0 {\b UniSync Rich Text Format}}".to_vec();
    let rtf_rec = node_a
        .capture_local_text(
            "UniSync Rich Text Format".into(),
            None,
            Some(rtf_payload.clone()),
            &ClipboardProbe {
                source_app_name: Some("TextEdit".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(rtf_rec.primary_type, PasteType::Rtf);

    // 5) Image (PNG bytes + dimensions + thumbnail)
    let png_bytes: Vec<u8> = [
        &[0x89u8, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A][..],
        &vec![0x5Cu8; 24 * 1024][..],
    ]
    .concat();
    let thumb_bytes = vec![0xFFu8, 0xD8, 0xFF, 0xE0, 0x01, 0x02, 0x03, 0x04];
    let img_rec = node_a
        .capture_local_image(
            png_bytes.clone(),
            "image/png".into(),
            Some(640),
            Some(480),
            Some(thumb_bytes.clone()),
            &ClipboardProbe {
                source_app_name: Some("Preview".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(img_rec.primary_type, PasteType::Image);

    // 6) File / Folder manifest (nested folder with multiple files)
    let folder = dir_a.path().join("DesignKit");
    let nested = folder.join("icons");
    std::fs::create_dir_all(&nested).unwrap();
    let f1_bytes = b"primary-spec-content-12345".to_vec();
    let f2_bytes = vec![0x3Du8; 18 * 1024];
    std::fs::write(folder.join("spec.md"), &f1_bytes).unwrap();
    std::fs::write(nested.join("logo.svg"), &f2_bytes).unwrap();
    let file_rec = node_a
        .capture_local_files(
            vec![folder],
            &ClipboardProbe {
                source_app_name: Some("Finder".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(file_rec.primary_type, PasteType::File);

    // 7) Color
    let color_rec = node_a
        .capture_local_text(
            "#3B82F6".into(),
            None,
            None,
            &ClipboardProbe {
                source_app_name: Some("Figma".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(color_rec.primary_type, PasteType::Color);
    assert_eq!(color_rec.color_info.as_ref().unwrap().hex, "#3B82F6");

    // Wait for all 7 records to arrive on Node B
    let expected_ids = [
        text_rec.id,
        url_rec.id,
        html_rec.id,
        rtf_rec.id,
        img_rec.id,
        file_rec.id,
        color_rec.id,
    ];
    wait_for("all 7 clipboard representations on Node B", Duration::from_secs(15), || {
        expected_ids
            .iter()
            .all(|id| node_b.storage().get_item(*id).ok().flatten().is_some())
    })
    .await;

    // Verify every single representation's type, metadata, and exact bytes on Node B
    let b_text = node_b.storage().get_item(text_rec.id).unwrap().unwrap();
    assert_eq!(b_text.primary_type, PasteType::Text);
    assert!(b_text.is_code_snippet);
    assert_eq!(b_text.code_language.as_deref(), Some("rust"));
    assert_eq!(
        b_text.plain_text_preview().as_deref(),
        Some("pub fn unisync_e2e(x: u32) -> u32 {\n    x + 1\n}")
    );

    let b_url = node_b.storage().get_item(url_rec.id).unwrap().unwrap();
    assert_eq!(b_url.primary_type, PasteType::Url);
    assert_eq!(
        b_url.plain_text_preview().as_deref(),
        Some("https://unisync.dev/releases/v0.12")
    );

    let b_html = node_b.storage().get_item(html_rec.id).unwrap().unwrap();
    assert_eq!(b_html.primary_type, PasteType::Html);
    let b_html_rep = b_html
        .representations
        .iter()
        .find(|r| r.rep_type == PasteType::Html)
        .unwrap();
    assert_eq!(
        std::str::from_utf8(b_html_rep.inline_data.as_deref().unwrap()).unwrap(),
        "<h1><b>Bold Release Headline</b></h1>"
    );

    let b_rtf = node_b.storage().get_item(rtf_rec.id).unwrap().unwrap();
    assert_eq!(b_rtf.primary_type, PasteType::Rtf);
    let b_rtf_rep = b_rtf
        .representations
        .iter()
        .find(|r| r.rep_type == PasteType::Rtf)
        .unwrap();
    assert_eq!(b_rtf_rep.inline_data.as_deref(), Some(rtf_payload.as_slice()));

    let b_img = node_b.storage().get_item(img_rec.id).unwrap().unwrap();
    assert_eq!(b_img.primary_type, PasteType::Image);
    let b_img_rep = &b_img.representations[0];
    let b_img_blob = b_img_rep.blob_ref.as_ref().unwrap();
    assert_eq!(b_img_blob.image_width, Some(640));
    assert_eq!(b_img_blob.image_height, Some(480));
    assert_eq!(
        b_img_blob.thumbnail_bytes.as_deref(),
        Some(thumb_bytes.as_slice())
    );
    let loaded_img = node_b
        .load_representation_bytes(b_img.id, b_img_rep, Some(node_a.device_id()))
        .await
        .unwrap();
    assert_eq!(loaded_img, png_bytes);

    let b_file = node_b.storage().get_item(file_rec.id).unwrap().unwrap();
    assert_eq!(b_file.primary_type, PasteType::File);
    let b_file_blob = b_file.representations[0].blob_ref.as_ref().unwrap();
    assert!(b_file_blob.file_manifest.len() >= 2);
    let stage_root = dir_b.path().join("staged-folder");
    let staged_paths = node_b.stage_file_bundle(&b_file, &stage_root).await.unwrap();
    assert_eq!(staged_paths.len(), 1);
    let staged_folder = &staged_paths[0];
    assert_eq!(
        staged_folder.file_name().and_then(|s| s.to_str()),
        Some("DesignKit")
    );
    assert_eq!(
        std::fs::read(staged_folder.join("spec.md")).unwrap(),
        f1_bytes
    );
    assert_eq!(
        std::fs::read(staged_folder.join("icons").join("logo.svg")).unwrap(),
        f2_bytes
    );

    let b_color = node_b.storage().get_item(color_rec.id).unwrap().unwrap();
    assert_eq!(b_color.primary_type, PasteType::Color);
    let ci = b_color.color_info.as_ref().unwrap();
    assert_eq!((ci.r, ci.g, ci.b, ci.a), (0x3B, 0x82, 0xF6, 0xFF));
    assert_eq!(ci.hex, "#3B82F6");

    node_a.shutdown();
    node_b.shutdown();
}

// =============================================================================
// 2. Attachment Download Policies (Off, TextOnly, SizeLimit, Unlimited, Keep Offline, Lazy Fetch)
// =============================================================================

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn e2e_attachment_download_policies_keep_offline_and_lazy_remote_fetch() {
    let dir_a = tempdir().unwrap();
    let dir_b = tempdir().unwrap();

    let node_a = UniSyncEngine::start(test_config(dir_a.path(), "PolicySender", PlatformKind::MacOs))
        .await
        .unwrap();
    let cfg_b = test_config(dir_b.path(), "PolicyReceiver", PlatformKind::Windows);
    let node_b = UniSyncEngine::start(cfg_b.clone()).await.unwrap();
    pair_and_connect(&node_a, &node_b).await;

    // A) Off policy: no auto-download of files or images, metadata still arrives
    node_b
        .set_clipboard_download_policy(
            ClipboardDownloadPolicy {
                mode: ClipboardDownloadMode::Off,
                limit_bytes: 0,
            },
            false,
        )
        .unwrap();
    let off_file_path = dir_a.path().join("off_doc.bin");
    let off_bytes = vec![0x1Au8; 16 * 1024];
    std::fs::write(&off_file_path, &off_bytes).unwrap();
    let off_rec = node_a
        .capture_local_files(vec![off_file_path], &ClipboardProbe::default())
        .await
        .unwrap()
        .unwrap();
    wait_for("Off policy metadata on B", Duration::from_secs(10), || {
        node_b.storage().get_item(off_rec.id).ok().flatten().is_some()
    })
    .await;
    let off_blob = off_rec.representations[0].blob_ref.as_ref().unwrap();
    assert!(!node_b.can_auto_download_clipboard(&off_rec));
    sleep(Duration::from_millis(400)).await;
    assert!(!node_b.bundle_available(off_blob));

    // Lazy remote blob fetch to path succeeds with exact bytes & BLAKE3 match!
    let lazy_out = dir_b.path().join("lazy_pulled.bin");
    let saved_path = node_b
        .pull_remote_blob_to_path(
            off_rec.id,
            off_blob.blob_hash,
            off_blob.total_size_bytes,
            Some(node_a.device_id()),
            &lazy_out,
        )
        .await
        .expect("lazy remote blob fetch must succeed");
    assert_eq!(std::fs::read(&saved_path).unwrap(), off_bytes);
    assert_eq!(
        *blake3::hash(&std::fs::read(&saved_path).unwrap()).as_bytes(),
        off_blob.blob_hash
    );

    // B) TextOnly policy: text syncs inline, image does NOT auto-download
    node_b
        .set_clipboard_download_policy(
            ClipboardDownloadPolicy {
                mode: ClipboardDownloadMode::TextOnly,
                limit_bytes: 0,
            },
            false,
        )
        .unwrap();
    let txt_rec = node_a
        .capture_local_text("TextOnly allowed clip".into(), None, None, &ClipboardProbe::default())
        .await
        .unwrap()
        .unwrap();
    let img_bytes = vec![0x2Bu8; 48 * 1024];
    let img_rec = node_a
        .capture_local_image(
            img_bytes.clone(),
            "image/png".into(),
            Some(128),
            Some(128),
            None,
            &ClipboardProbe::default(),
        )
        .await
        .unwrap()
        .unwrap();
    wait_for("TextOnly text + image metadata on B", Duration::from_secs(10), || {
        node_b.storage().get_item(txt_rec.id).ok().flatten().is_some()
            && node_b.storage().get_item(img_rec.id).ok().flatten().is_some()
    })
    .await;
    let img_blob = img_rec.representations[0].blob_ref.as_ref().unwrap();
    assert!(!node_b.can_auto_download_clipboard(&img_rec));
    sleep(Duration::from_millis(400)).await;
    assert!(!node_b.bundle_available(img_blob));

    // Explicit lazy pull of image blob succeeds with exact bytes
    let pulled_img = node_b
        .pull_remote_blob(
            img_rec.id,
            img_blob.blob_hash,
            img_blob.total_size_bytes,
            Some(node_a.device_id()),
        )
        .await
        .unwrap();
    assert_eq!(pulled_img, img_bytes);

    // C) SizeLimit policy: <= 64 KiB auto-downloads, > 64 KiB stays lazy
    node_b
        .set_clipboard_download_policy(
            ClipboardDownloadPolicy {
                mode: ClipboardDownloadMode::SizeLimit,
                limit_bytes: 64 * 1024,
            },
            false,
        )
        .unwrap();
    let small_path = dir_a.path().join("under_limit.bin");
    let small_bytes = vec![0x3Cu8; 32 * 1024];
    std::fs::write(&small_path, &small_bytes).unwrap();
    let small_rec = node_a
        .capture_local_files(vec![small_path], &ClipboardProbe::default())
        .await
        .unwrap()
        .unwrap();
    let small_blob = small_rec.representations[0].blob_ref.as_ref().unwrap();
    wait_for("SizeLimit small file auto-downloaded on B", Duration::from_secs(15), || {
        node_b.bundle_available(small_blob)
    })
    .await;

    let big_path = dir_a.path().join("over_limit.bin");
    let big_bytes = vec![0x4Du8; 150 * 1024];
    std::fs::write(&big_path, &big_bytes).unwrap();
    let big_rec = node_a
        .capture_local_files(vec![big_path], &ClipboardProbe::default())
        .await
        .unwrap()
        .unwrap();
    let big_blob = big_rec.representations[0].blob_ref.as_ref().unwrap();
    wait_for("SizeLimit large file metadata on B", Duration::from_secs(10), || {
        node_b.storage().get_item(big_rec.id).ok().flatten().is_some()
    })
    .await;
    assert!(!node_b.can_auto_download_clipboard(&big_rec));
    sleep(Duration::from_millis(500)).await;
    assert!(!node_b.bundle_available(big_blob));

    // D) Unlimited policy + Keep Offline survives aggressive GC AND engine restart!
    node_b
        .set_clipboard_download_policy(ClipboardDownloadPolicy::UNLIMITED, false)
        .unwrap();
    assert!(node_b.can_auto_download_clipboard(&big_rec));

    let unlim_path = dir_a.path().join("unlimited_auto.bin");
    let unlim_bytes = vec![0x5Eu8; 180 * 1024];
    std::fs::write(&unlim_path, &unlim_bytes).unwrap();
    let unlim_rec = node_a
        .capture_local_files(vec![unlim_path], &ClipboardProbe::default())
        .await
        .unwrap()
        .unwrap();
    let unlim_blob = unlim_rec.representations[0].blob_ref.as_ref().unwrap();
    wait_for("Unlimited file auto-downloaded on B", Duration::from_secs(15), || {
        node_b.bundle_available(unlim_blob)
    })
    .await;

    // Keep Offline on the previously over-limit item pulls it and protects it from GC + restart
    node_b.keep_clipboard_item_offline(big_rec.id).await.unwrap();
    assert!(node_b.clipboard_item_kept_offline(big_rec.id));
    node_b.set_retention_policy(0, 0);
    node_b.run_gc().unwrap();
    assert!(node_b.bundle_available(big_blob));

    node_a.shutdown();
    node_b.shutdown();
    drop(node_a);
    drop(node_b);

    // Restart Node B with Node A completely offline -> kept-offline bundle still materializes locally!
    let node_b_restarted = UniSyncEngine::start(cfg_b).await.unwrap();
    assert!(node_b_restarted.clipboard_item_kept_offline(big_rec.id));
    let staged = node_b_restarted
        .stage_file_bundle(&big_rec, &dir_b.path().join("offline-stage"))
        .await
        .unwrap();
    assert_eq!(std::fs::read(&staged[0]).unwrap(), big_bytes);
    node_b_restarted.shutdown();
}

// =============================================================================
// 3. Multi-recipient Direct File & Folder Transfers:
//    Quick Save auto-accept, manual accept, decline, cancel, retry, exact BLAKE3
// =============================================================================

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn e2e_multi_recipient_direct_transfers_accept_decline_cancel_retry_and_quicksave() {
    let root = tempdir().unwrap();
    let sender = UniSyncEngine::start(test_config(
        &root.path().join("sender"),
        "Sender",
        PlatformKind::MacOs,
    ))
    .await
    .unwrap();

    // Recipient 1: Quick Save auto-accept ON
    let recv1_dl = root.path().join("recv1-dl");
    let mut cfg1 = test_config(&root.path().join("recv1"), "QuickSavePC", PlatformKind::Windows);
    cfg1.download_dir = recv1_dl.clone();
    cfg1.auto_accept_file_transfers = true;
    let recv1 = UniSyncEngine::start(cfg1).await.unwrap();

    // Recipient 2: Manual confirmation (auto-accept OFF)
    let recv2_dl = root.path().join("recv2-dl");
    let mut cfg2 = test_config(&root.path().join("recv2"), "ManualLaptop", PlatformKind::Linux);
    cfg2.download_dir = recv2_dl.clone();
    cfg2.auto_accept_file_transfers = false;
    let recv2 = UniSyncEngine::start(cfg2).await.unwrap();

    pair_and_connect(&sender, &recv1).await;
    pair_and_connect(&sender, &recv2).await;

    // 1. Multi-recipient folder + multi-file batch via `send_files_to_peers`
    let bundle = root.path().join("ReleaseDrop");
    let sub = bundle.join("docs");
    std::fs::create_dir_all(&sub).unwrap();
    let bin_data: Vec<u8> = (0..1_400_000usize)
        .map(|i| ((i * 17 + 13) % 251) as u8)
        .collect();
    let bin_hash = blake3::hash(&bin_data);
    let doc_data = b"Multi-recipient release notes verified by BLAKE3".to_vec();
    let doc_hash = blake3::hash(&doc_data);
    std::fs::write(bundle.join("artifact.bin"), &bin_data).unwrap();
    std::fs::write(sub.join("notes.txt"), &doc_data).unwrap();

    let snaps = sender
        .send_files_to_peers(
            vec![recv1.device_id(), recv2.device_id()],
            vec![bundle.clone()],
            Some("Multi-recipient drop".into()),
        )
        .await
        .expect("send_files_to_peers");
    assert_eq!(snaps.len(), 2);
    let t_quick = snaps
        .iter()
        .find(|s| s.peer_device_id == recv1.device_id())
        .unwrap()
        .transfer_id;
    let t_manual = snaps
        .iter()
        .find(|s| s.peer_device_id == recv2.device_id())
        .unwrap()
        .transfer_id;
    assert_eq!(snaps[0].direction, TransferDirection::Outgoing);

    // Quick Save (recv1) auto-accepts and completes with exact bytes + BLAKE3
    wait_for("Quick Save transfer completes on recv1", Duration::from_secs(20), || {
        recv1
            .get_transfer(t_quick)
            .is_some_and(|s| s.status == TransferStatus::Completed)
            && sender
                .get_transfer(t_quick)
                .is_some_and(|s| s.status == TransferStatus::Completed)
    })
    .await;
    let r1_bin = std::fs::read(recv1_dl.join("ReleaseDrop").join("artifact.bin")).unwrap();
    let r1_doc = std::fs::read(recv1_dl.join("ReleaseDrop").join("docs").join("notes.txt")).unwrap();
    assert_eq!(blake3::hash(&r1_bin), bin_hash);
    assert_eq!(blake3::hash(&r1_doc), doc_hash);

    // Manual recipient (recv2) waits in Offered, then accepts into a custom override folder
    wait_for("Manual offer arrives on recv2", Duration::from_secs(10), || {
        recv2
            .get_transfer(t_manual)
            .is_some_and(|s| s.status == TransferStatus::Offered)
    })
    .await;
    let custom_dir = root.path().join("recv2-custom-save");
    std::fs::create_dir_all(&custom_dir).unwrap();
    recv2
        .accept_transfer(t_manual, Some(custom_dir.clone()))
        .await
        .expect("manual accept");
    wait_for("Manual transfer completes on recv2", Duration::from_secs(20), || {
        recv2
            .get_transfer(t_manual)
            .is_some_and(|s| s.status == TransferStatus::Completed)
            && sender
                .get_transfer(t_manual)
                .is_some_and(|s| s.status == TransferStatus::Completed)
    })
    .await;
    let r2_bin = std::fs::read(custom_dir.join("ReleaseDrop").join("artifact.bin")).unwrap();
    let r2_doc =
        std::fs::read(custom_dir.join("ReleaseDrop").join("docs").join("notes.txt")).unwrap();
    assert_eq!(blake3::hash(&r2_bin), bin_hash);
    assert_eq!(blake3::hash(&r2_doc), doc_hash);

    // 2. Decline flow (manual recipient declines with reason)
    let single = root.path().join("decline_me.txt");
    std::fs::write(&single, b"decline test payload").unwrap();
    let t_decline = sender
        .send_files_to_peer(recv2.device_id(), vec![single.clone()], None)
        .await
        .unwrap()
        .transfer_id;
    wait_for("decline offer arrives on recv2", Duration::from_secs(10), || {
        recv2
            .get_transfer(t_decline)
            .is_some_and(|s| s.status == TransferStatus::Offered)
    })
    .await;
    recv2
        .decline_transfer(t_decline, Some("Busy right now".into()))
        .await
        .unwrap();
    wait_for("sender observes Declined", Duration::from_secs(10), || {
        sender
            .get_transfer(t_decline)
            .is_some_and(|s| s.status == TransferStatus::Declined)
    })
    .await;

    // 3. Cancel flow (sender cancels pending offer -> both sides converge on Cancelled)
    let t_cancel = sender
        .send_files_to_peer(recv2.device_id(), vec![single.clone()], None)
        .await
        .unwrap()
        .transfer_id;
    wait_for("cancel offer arrives on recv2", Duration::from_secs(10), || {
        recv2
            .get_transfer(t_cancel)
            .is_some_and(|s| s.status == TransferStatus::Offered)
    })
    .await;
    sender
        .cancel_transfer(t_cancel, Some("Changed my mind".into()))
        .await
        .unwrap();
    wait_for("both sides observe Cancelled", Duration::from_secs(10), || {
        sender
            .get_transfer(t_cancel)
            .is_some_and(|s| s.status == TransferStatus::Cancelled)
            && recv2
                .get_transfer(t_cancel)
                .is_some_and(|s| s.status == TransferStatus::Cancelled)
    })
    .await;

    // 4. Retry flow: source file temporarily unavailable -> Failed -> restore exact file ->
    //    `retry_transfer` succeeds with exact BLAKE3 verification!
    let retry_file = root.path().join("retry_payload.bin");
    let retry_stashed = root.path().join("retry_payload.stashed");
    let retry_data: Vec<u8> = (0..131_072usize).map(|i| ((i * 7) % 251) as u8).collect();
    let retry_hash = blake3::hash(&retry_data);
    std::fs::write(&retry_file, &retry_data).unwrap();

    let t_retry = sender
        .send_files_to_peer(recv2.device_id(), vec![retry_file.clone()], None)
        .await
        .unwrap()
        .transfer_id;
    wait_for("retry offer arrives on recv2", Duration::from_secs(10), || {
        recv2
            .get_transfer(t_retry)
            .is_some_and(|s| s.status == TransferStatus::Offered)
    })
    .await;

    // Temporarily move source file aside (same filesystem rename preserves creation/mtime/inode
    // when renamed back!) before recv2 accepts so the outgoing worker hits Failed.
    std::fs::rename(&retry_file, &retry_stashed).unwrap();
    recv2.accept_transfer(t_retry, None).await.unwrap();

    // Outgoing worker retries 8 times with bounded backoff (~27s max) before transitioning to Failed.
    wait_for("outgoing transfer transitions to Failed", Duration::from_secs(45), || {
        sender
            .get_transfer(t_retry)
            .is_some_and(|s| s.status == TransferStatus::Failed)
    })
    .await;

    // Restore exact source file and call `retry_transfer`!
    std::fs::rename(&retry_stashed, &retry_file).unwrap();
    let retried = sender
        .retry_transfer(t_retry)
        .await
        .expect("retry_transfer re-arms Failed outgoing transfer");
    assert_eq!(retried.transfer_id, t_retry);

    wait_for("retried transfer completes on both sides", Duration::from_secs(20), || {
        sender
            .get_transfer(t_retry)
            .is_some_and(|s| s.status == TransferStatus::Completed)
            && recv2
                .get_transfer(t_retry)
                .is_some_and(|s| s.status == TransferStatus::Completed)
    })
    .await;
    let saved_retry = recv2.get_transfer(t_retry).unwrap();
    let actual_retry_bytes = std::fs::read(&saved_retry.saved_paths[0]).unwrap();
    assert_eq!(blake3::hash(&actual_retry_bytes), retry_hash);

    sender.shutdown();
    recv1.shutdown();
    recv2.shutdown();
}

// =============================================================================
// 4. Ephemeral OTP Across 3 Live Nodes:
//    capture, cross-source dedup, burn-after-paste ConsumeOtp, DismissOtp, TTL expiry sweep
// =============================================================================

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn e2e_ephemeral_otp_across_three_live_nodes_dedup_burn_dismiss_and_ttl_expiry() {
    let dir_a = tempdir().unwrap();
    let dir_b = tempdir().unwrap();
    let dir_c = tempdir().unwrap();

    let node_a = UniSyncEngine::start(test_config(dir_a.path(), "Phone-A", PlatformKind::Ios))
        .await
        .unwrap();
    let node_b = UniSyncEngine::start(test_config(dir_b.path(), "Laptop-B", PlatformKind::MacOs))
        .await
        .unwrap();
    let node_c = UniSyncEngine::start(test_config(dir_c.path(), "Desktop-C", PlatformKind::Windows))
        .await
        .unwrap();

    // Form full 3-node mesh: A <-> B, A <-> C, B <-> C
    pair_and_connect(&node_a, &node_b).await;
    pair_and_connect(&node_a, &node_c).await;
    wait_for("B learns C via Circle epoch", Duration::from_secs(10), || {
        node_b.active_members().len() == 3 && node_c.active_members().len() == 3
    })
    .await;
    let _ = node_b
        .connect_peer_quic(node_c.device_id(), node_c.local_quic_addr())
        .await;

    let mut events_b = node_b.subscribe();
    let mut events_c = node_c.subscribe();
    let now = now_unix_ms();

    // 1. Capture SMS OTP on Node A -> propagates live to Node B & Node C (with zero raw SMS leak)
    let otp1 = node_a
        .capture_otp(OtpCaptureInput {
            raw_text: "SECRET_SMS_CONTEXT: Your Linear sign-in code is 604912. Valid for 5 minutes."
                .into(),
            title: Some("Messages".into()),
            sender: Some("Linear".into()),
            app_id: Some("com.apple.MobileSMS".into()),
            app_name: Some("Messages".into()),
            channel: OtpChannel::Sms,
            received_at_ms: now,
        })
        .await
        .unwrap()
        .expect("OTP captured");
    assert_eq!(otp1.plain_text_preview().as_deref(), Some("604912"));

    let (got_b, got_c) = tokio::join!(
        timeout(Duration::from_secs(10), async {
            loop {
                if let Ok(EngineEvent::OtpReceived { record, .. }) = events_b.recv().await {
                    if record.id == otp1.id {
                        return record;
                    }
                }
            }
        }),
        timeout(Duration::from_secs(10), async {
            loop {
                if let Ok(EngineEvent::OtpReceived { record, .. }) = events_c.recv().await {
                    if record.id == otp1.id {
                        return record;
                    }
                }
            }
        }),
    );
    assert_eq!(got_b.expect("B received OTP").otp_info.unwrap().normalized_code, "604912");
    assert_eq!(got_c.expect("C received OTP").otp_info.unwrap().normalized_code, "604912");

    // 2. Cross-source dedup: same normalized code arrives via Email with richer WebOTP metadata
    let enriched = node_a
        .capture_otp(OtpCaptureInput {
            raw_text:
                "Your Linear security code is 604-912. Valid for 10 minutes.\n@linear.app #604-912"
                    .into(),
            title: Some("Linear Security".into()),
            sender: Some("security@linear.app".into()),
            app_id: None,
            app_name: Some("Mail".into()),
            channel: OtpChannel::Email,
            received_at_ms: now + 3_000,
        })
        .await
        .unwrap()
        .expect("OTP deduped & enriched");
    assert_eq!(enriched.id, otp1.id, "cross-source dedup must update same record");
    assert_eq!(node_a.list_active_otps().unwrap().len(), 1);
    assert_eq!(
        enriched.otp_info.as_ref().unwrap().domain_hint.as_deref(),
        Some("linear.app")
    );

    // 3. Burn-after-paste (`ConsumeOtp` with burn = true) initiated on Node B -> deleted on A, B, C!
    assert!(node_b.consume_otp(otp1.id, true).await.unwrap());
    wait_for("burn-after-paste deletes OTP across all 3 nodes", Duration::from_secs(15), || {
        [&node_a, &node_b, &node_c].iter().all(|n| {
            n.storage()
                .get_item(otp1.id)
                .ok()
                .flatten()
                .is_some_and(|r| r.is_deleted)
                && n.list_active_otps().unwrap().is_empty()
        })
    })
    .await;

    // 4. DismissOtp initiated on Node C -> clears otp_info & expires_at_ms across all 3 nodes
    let otp2 = node_a
        .capture_otp(OtpCaptureInput {
            raw_text: "Your Stripe verification code is 731589".into(),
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
    wait_for("second OTP synced to B and C", Duration::from_secs(10), || {
        node_b.storage().get_item(otp2.id).ok().flatten().is_some()
            && node_c.storage().get_item(otp2.id).ok().flatten().is_some()
    })
    .await;

    assert!(node_c.dismiss_otp(otp2.id, true).await.unwrap());
    wait_for("DismissOtp converges across A, B, and C", Duration::from_secs(15), || {
        [&node_a, &node_b, &node_c].iter().all(|n| {
            n.storage()
                .get_item(otp2.id)
                .ok()
                .flatten()
                .is_some_and(|r| r.otp_info.is_none() && r.expires_at_ms.is_none())
        })
    })
    .await;
    assert!(node_c
        .otp_config()
        .suppressed_senders
        .iter()
        .any(|s| s == "Stripe"));

    // 5. TTL auto-expiry sweep across all 3 live nodes:
    //    insert a short-TTL OTP expiring in 900ms into all 3 nodes (simulating synced TTL),
    //    verify it's active before expiry, then wait past TTL and purge -> gone on all 3 nodes!
    let short_ttl_id = Uuid::now_v7();
    let short_now = now_unix_ms();
    let short_exp = short_now + 900;
    let short_hlc = HlcTimestamp::new(short_now, 1, node_a.device_id());
    let short_otp = PasteRecord {
        id: short_ttl_id,
        origin_device_id: node_a.device_id(),
        created_hlc: short_hlc,
        updated_hlc: short_hlc,
        primary_type: PasteType::Text,
        content_hash: *blake3::hash(b"246810").as_bytes(),
        representations: vec![PasteRepresentation {
            rep_type: PasteType::Text,
            mime_type: "text/plain; charset=utf-8".into(),
            inline_data: Some(b"246810".to_vec()),
            blob_ref: None,
            size_bytes: 6,
        }],
        source_app_id: None,
        source_app_name: Some("AuthApp".into()),
        is_code_snippet: false,
        code_language: None,
        color_info: None,
        is_pinned: false,
        is_deleted: false,
        tags: vec![],
        ocr_text: None,
        url_title: None,
        total_size_bytes: 6,
        expires_at_ms: Some(short_exp),
        relay_seen: vec![node_a.device_id()],
        otp_info: Some(OtpInfo {
            code: "246810".into(),
            normalized_code: "246810".into(),
            service_name: Some("GitLab".into()),
            domain_hint: Some("gitlab.com".into()),
            channel: OtpChannel::Notification,
            sender_label: Some("GitLab".into()),
            confidence: 96,
            consumed_at_ms: None,
        }),
    };
    for node in [&node_a, &node_b, &node_c] {
        node.storage()
            .insert_scoped_paste(&short_otp, &[], true, SharingScope::Circle)
            .unwrap();
        assert_eq!(node.list_active_otps().unwrap().len(), 1);
    }

    sleep(Duration::from_millis(1_100)).await;
    for node in [&node_a, &node_b, &node_c] {
        // Hidden immediately once past TTL, and purged cleanly by expiry sweep
        assert!(node.list_active_otps().unwrap().is_empty());
        let _ = node.purge_expired_items().unwrap();
        assert!(
            node.storage().get_item(short_ttl_id).unwrap().is_none(),
            "expired OTP must be purged on every node"
        );
    }

    node_a.shutdown();
    node_b.shutdown();
    node_c.shutdown();
}

// =============================================================================
// 5. Spaces, Work Safe Isolation, CRDT Convergence (pin/tag/edit/delete/undo/local-only),
//    and Encrypted `.unisync-backup` Export/Import Roundtrip
// =============================================================================

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn e2e_spaces_work_safe_crdt_convergence_undo_and_encrypted_backup_roundtrip() {
    let dir_dual = tempdir().unwrap();
    let dir_work = tempdir().unwrap();
    let dir_restore = tempdir().unwrap();

    let dual = UniSyncEngine::start(test_config(
        dir_dual.path(),
        "Dual-MacBook",
        PlatformKind::MacOs,
    ))
    .await
    .unwrap();
    let work_only = UniSyncEngine::start(test_config(
        dir_work.path(),
        "WorkOnly-Laptop",
        PlatformKind::Windows,
    ))
    .await
    .unwrap();

    // Enable Spaces on both nodes and designate `work_only` as a Work-only hardware device
    dual.set_spaces_enabled(true).unwrap();
    work_only.set_spaces_enabled(true).unwrap();
    work_only
        .set_device_space_role(work_only.device_id(), DeviceSpaceRole::Work)
        .await
        .unwrap();

    // Add a Work auto-routing rule on Dual device for Slack
    dual.upsert_space_routing_rule(SpaceRoutingRule {
        rule_id: "slack-work".into(),
        match_kind: SpaceRuleMatchKind::AppId,
        pattern: "Slack".into(),
        target_space: SpaceId::Work,
        priority: 10,
        enabled: true,
    })
    .unwrap();

    pair_and_connect(&dual, &work_only).await;

    // 1. Personal vs Work Space routing + isolation across live nodes
    let personal_clip = dual
        .capture_local_text(
            "Personal banking reminder — must NEVER reach WorkOnly laptop".into(),
            None,
            None,
            &ClipboardProbe {
                source_app_name: Some("Notes".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        dual.get_item_space_info(personal_clip.id).unwrap().space_id,
        SpaceId::Personal
    );

    let work_clip = dual
        .capture_local_text(
            "Q4 production deployment runbook".into(),
            None,
            None,
            &ClipboardProbe {
                source_app_name: Some("Slack".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        dual.get_item_space_info(work_clip.id).unwrap().space_id,
        SpaceId::Work
    );

    // Work clip replicates live to WorkOnly laptop; Personal clip NEVER leaks!
    wait_for("Work clip arrives on WorkOnly laptop", Duration::from_secs(15), || {
        work_only
            .storage()
            .get_item(work_clip.id)
            .ok()
            .flatten()
            .is_some()
    })
    .await;
    sleep(Duration::from_millis(500)).await;
    assert!(
        work_only
            .storage()
            .get_item(personal_clip.id)
            .unwrap()
            .is_none(),
        "Personal clip MUST NOT leak onto WorkOnly device!"
    );

    // 2. Work Safe isolation on Dual device:
    //    hides Personal clips from search_extended, refuses switching to Personal scope,
    //    and routes new captures into Work Space automatically!
    dual.set_work_safe(true).unwrap();
    assert!(dual.set_active_space_scope(SpaceScope::Personal).is_err());

    let visible_in_work_safe = dual
        .search_extended(&ShelfSearchFilter {
            space_id: Some(SpaceId::Personal), // clamped to Work by WorkSafe!
            limit: 50,
            ..Default::default()
        })
        .unwrap();
    assert!(
        visible_in_work_safe.iter().all(|r| r.id != personal_clip.id),
        "WorkSafe must hide Personal clips"
    );
    assert!(visible_in_work_safe.iter().any(|r| r.id == work_clip.id));

    let work_safe_capture = dual
        .capture_local_text(
            "Captured during screenshare under WorkSafe".into(),
            None,
            None,
            &ClipboardProbe {
                source_app_name: Some("Notes".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        dual.get_item_space_info(work_safe_capture.id).unwrap().space_id,
        SpaceId::Work
    );

    // Disable WorkSafe -> Personal clips become visible again on Dual device
    dual.set_work_safe(false).unwrap();
    dual.set_active_space_scope(SpaceScope::Both).unwrap();
    let visible_after = dual
        .search_extended(&ShelfSearchFilter {
            limit: 50,
            ..Default::default()
        })
        .unwrap();
    assert!(visible_after.iter().any(|r| r.id == personal_clip.id));

    // 3. CRDT Convergence on `work_clip`: pin + tag + edit_text + delete + 60s undo + local-only delete
    dual.set_pinned(work_clip.id, true).await.unwrap();
    dual.set_tags(work_clip.id, vec!["prod".into(), "runbook".into()])
        .await
        .unwrap();
    dual.edit_text(
        work_clip.id,
        "Q4 production deployment runbook (v2 edited)".into(),
        Some("<b>Q4 production deployment runbook (v2 edited)</b>".into()),
    )
    .await
    .unwrap();

    wait_for("CRDT pin/tag/edit converge on WorkOnly laptop", Duration::from_secs(15), || {
        work_only
            .storage()
            .get_item(work_clip.id)
            .ok()
            .flatten()
            .is_some_and(|r| {
                r.is_pinned
                    && r.tags == vec!["prod".to_string(), "runbook".to_string()]
                    && r.plain_text_preview().as_deref()
                        == Some("Q4 production deployment runbook (v2 edited)")
            })
    })
    .await;

    // Global delete -> propagates tombstone to WorkOnly laptop
    dual.delete_item(work_clip.id, false).await.unwrap();
    wait_for("global delete propagates to WorkOnly", Duration::from_secs(15), || {
        work_only
            .storage()
            .get_item(work_clip.id)
            .ok()
            .flatten()
            .is_some_and(|r| r.is_deleted)
    })
    .await;

    // 60s Undo via `restore_item` -> restores across BOTH nodes!
    assert!(dual.restore_item(work_clip.id).await.unwrap());
    wait_for("restore undo converges on WorkOnly", Duration::from_secs(15), || {
        work_only
            .storage()
            .get_item(work_clip.id)
            .ok()
            .flatten()
            .is_some_and(|r| !r.is_deleted)
    })
    .await;

    // Local-only delete on Dual device: hidden locally, remains visible on WorkOnly peer!
    assert!(dual.delete_item(work_safe_capture.id, true).await.unwrap());
    wait_for("work_safe_capture present on WorkOnly", Duration::from_secs(10), || {
        work_only
            .storage()
            .get_item(work_safe_capture.id)
            .ok()
            .flatten()
            .is_some_and(|r| !r.is_deleted)
    })
    .await;
    assert!(
        !dual
            .search(&SearchFilter {
                limit: 50,
                ..Default::default()
            })
            .unwrap()
            .iter()
            .any(|r| r.id == work_safe_capture.id),
        "local-only delete must hide item locally"
    );
    sleep(Duration::from_millis(400)).await;
    assert!(
        work_only
            .search(&SearchFilter {
                limit: 50,
                ..Default::default()
            })
            .unwrap()
            .iter()
            .any(|r| r.id == work_safe_capture.id),
        "local-only delete must NOT delete item on peers"
    );
    // And local-only delete can also be undone via `restore_item`!
    assert!(dual.restore_item(work_safe_capture.id).await.unwrap());
    assert!(dual
        .search(&SearchFilter {
            limit: 50,
            ..Default::default()
        })
        .unwrap()
        .iter()
        .any(|r| r.id == work_safe_capture.id));

    // 4. Encrypted `.unisync-backup` export/import roundtrip
    let backup_file = dir_dual.path().join("vault-snapshot.unisync-backup");
    let passphrase = "Correct-Horse-Battery-Staple-2026!";
    let sealed = dual.export_backup(passphrase).expect("export backup");
    std::fs::write(&backup_file, &sealed).unwrap();

    // Ciphertext must never expose plaintext clipboard contents
    let raw_archive = std::fs::read(&backup_file).unwrap();
    let raw_str = String::from_utf8_lossy(&raw_archive);
    assert!(!raw_str.contains("Personal banking reminder"));
    assert!(!raw_str.contains("Q4 production deployment runbook"));

    let restored_node = UniSyncEngine::start(test_config(
        dir_restore.path(),
        "Fresh-Restored-Node",
        PlatformKind::Linux,
    ))
    .await
    .unwrap();

    // Wrong passphrase rejected cleanly
    assert!(restored_node
        .import_backup(&raw_archive, "wrong-passphrase")
        .is_err());

    // Correct passphrase imports every record, preserving pin, tags, and edited text
    let imported_count = restored_node
        .import_backup(&raw_archive, passphrase)
        .expect("import encrypted backup");
    assert!(imported_count >= 3, "expected >= 3 imported items, got {imported_count}");

    let imported_work = restored_node
        .storage()
        .get_item(work_clip.id)
        .unwrap()
        .expect("work clip restored");
    assert!(imported_work.is_pinned);
    assert_eq!(
        imported_work.tags,
        vec!["prod".to_string(), "runbook".to_string()]
    );
    assert_eq!(
        imported_work.plain_text_preview().as_deref(),
        Some("Q4 production deployment runbook (v2 edited)")
    );
    let imported_personal = restored_node
        .storage()
        .get_item(personal_clip.id)
        .unwrap()
        .expect("personal clip restored");
    assert_eq!(
        imported_personal.plain_text_preview().as_deref(),
        Some("Personal banking reminder — must NEVER reach WorkOnly laptop")
    );

    restored_node.shutdown();
    work_only.shutdown();
    dual.shutdown();
}
