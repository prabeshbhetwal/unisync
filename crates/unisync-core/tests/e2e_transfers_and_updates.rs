use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;
use tempfile::tempdir;
use tokio::time::timeout;
use unisync_core::{
    ClipboardProbe, EngineConfig, EngineEvent, TransferDirection, TransferStatus, UniSyncEngine,
};
use unisync_protocol::{PairingMode, PlatformKind};

fn test_config(dir: &std::path::Path, name: &str, platform: PlatformKind) -> EngineConfig {
    let mut cfg = EngineConfig::default_for(dir.to_path_buf(), name.to_string(), platform);
    cfg.bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
    cfg.enable_mdns = false;
    cfg.enable_iroh = false;
    cfg
}

#[tokio::test]
async fn two_recipients_can_accept_the_same_sources_at_different_times() {
    let root = tempdir().unwrap();
    let phone = UniSyncEngine::start(test_config(
        &root.path().join("sender"),
        "Phone",
        PlatformKind::Android,
    ))
    .await
    .unwrap();
    let mut recipients = Vec::new();
    for (name, platform, auto_accept) in [
        ("Laptop", PlatformKind::MacOs, true),
        ("PC", PlatformKind::Windows, false),
    ] {
        let mut cfg = test_config(&root.path().join(name), name, platform);
        cfg.download_dir = root.path().join(name).join("downloads");
        cfg.auto_accept_file_transfers = auto_accept;
        let peer = UniSyncEngine::start(cfg).await.unwrap();
        let pin = phone
            .start_pairing_acceptor(PairingMode::Pin6, 120)
            .unwrap()
            .pin6
            .unwrap();
        peer.pair_with_pin(phone.local_quic_addr(), &pin)
            .await
            .unwrap();
        recipients.push(peer);
    }
    let file = root.path().join("shared.bin");
    let payload = vec![0xAB; 457 * 1024];
    std::fs::write(&file, &payload).unwrap();
    let (first, second) = tokio::join!(
        phone.send_files_to_peer(recipients[0].device_id(), vec![file.clone()], None),
        phone.send_files_to_peer(recipients[1].device_id(), vec![file], None),
    );
    let first = first.unwrap().transfer_id;
    let second = second.unwrap().transfer_id;
    assert_ne!(first, second);

    timeout(Duration::from_secs(20), async {
        for (index, id) in [first, second].into_iter().enumerate() {
            let peer = &recipients[index];
            if id == second {
                assert!(!phone.transfer_needs_sources(first));
                assert!(phone.transfer_needs_sources(second));
                while peer.get_transfer(id).is_none() {
                    tokio::time::sleep(Duration::from_millis(30)).await;
                }
                peer.accept_transfer(id, None).await.unwrap();
            }
            while !phone.get_transfer(id).unwrap().is_terminal()
                || !peer.get_transfer(id).is_some_and(|t| t.is_terminal())
            {
                tokio::time::sleep(Duration::from_millis(30)).await;
            }
            let received = peer.get_transfer(id).unwrap();
            assert_eq!(received.status, TransferStatus::Completed);
            assert_eq!(std::fs::read(&received.saved_paths[0]).unwrap(), payload);
        }
    })
    .await
    .expect("both transfers should complete independently");
    assert!(!phone.transfer_needs_sources(second));
    for peer in recipients {
        peer.shutdown();
    }
    phone.shutdown();
}

#[tokio::test]
async fn e2e_unlimited_streaming_file_and_folder_transfer_auto_accept_manual_decline_and_undo() {
    let mac_dir = tempdir().unwrap();
    let win_dir = tempdir().unwrap();
    let recv_dir = tempdir().unwrap();

    let mut win_cfg = test_config(win_dir.path(), "PrabeshPC", PlatformKind::Windows);
    win_cfg.download_dir = recv_dir.path().to_path_buf();
    win_cfg.auto_accept_file_transfers = true;

    let mac = UniSyncEngine::start(test_config(mac_dir.path(), "PraBookPro", PlatformKind::MacOs))
        .await
        .expect("start mac");
    let win = UniSyncEngine::start(win_cfg).await.expect("start win");

    // Pair Mac <-> Windows over SPAKE2 PIN
    let pin = mac
        .start_pairing_acceptor(PairingMode::Pin6, 120)
        .unwrap()
        .pin6
        .unwrap();
    win.pair_with_pin(mac.local_quic_addr(), &pin)
        .await
        .expect("pair");
    tokio::time::sleep(Duration::from_millis(120)).await;

    // -------------------------------------------------------------------------
    // 1. Auto-Accept Seamless Multi-MB File + Nested Folder Transfer (Mac -> Win)
    // -------------------------------------------------------------------------
    let folder = mac_dir.path().join("ProjectBundle");
    let sub = folder.join("assets");
    std::fs::create_dir_all(&sub).unwrap();

    // 5.5 MiB binary payload (multi-chunk streaming, verified incrementally by BLAKE3)
    let large_payload: Vec<u8> = (0..(5 * 1024 * 1024 + 512_345))
        .map(|i| ((i * 31) % 251) as u8)
        .collect();
    let large_path = folder.join("video_clip.bin");
    std::fs::write(&large_path, &large_payload).unwrap();

    let nested_txt = sub.join("readme.txt");
    std::fs::write(&nested_txt, b"Nested file inside folder transfer!").unwrap();

    let empty_file = sub.join("empty.dat");
    std::fs::write(&empty_file, b"").unwrap();

    let mut mac_events = mac.subscribe();
    let mut win_events = win.subscribe();

    let offered = mac
        .send_files_to_peer(
            win.device_id(),
            vec![folder.clone()],
            Some("Here is the project bundle".into()),
        )
        .await
        .expect("send_files_to_peer");
    assert_eq!(offered.direction, TransferDirection::Outgoing);
    assert_eq!(offered.total_files, 3);
    assert_eq!(
        offered.total_bytes,
        large_payload.len() as u64 + b"Nested file inside folder transfer!".len() as u64
    );

    // Wait for BOTH sender and receiver to report Completed
    let sender_done = timeout(Duration::from_secs(15), async {
        loop {
            match mac_events.recv().await {
                Ok(EngineEvent::FileTransferUpdated(snap))
                    if snap.transfer_id == offered.transfer_id
                        && snap.status == TransferStatus::Completed =>
                {
                    return snap;
                }
                _ => continue,
            }
        }
    })
    .await
    .expect("sender transfer should complete");
    assert_eq!(sender_done.completed_files, 3);
    assert_eq!(sender_done.transferred_bytes, offered.total_bytes);

    let receiver_done = timeout(Duration::from_secs(15), async {
        loop {
            match win_events.recv().await {
                Ok(EngineEvent::FileTransferUpdated(snap))
                    if snap.transfer_id == offered.transfer_id
                        && snap.status == TransferStatus::Completed =>
                {
                    return snap;
                }
                _ => continue,
            }
        }
    })
    .await
    .expect("receiver transfer should complete");
    assert_eq!(receiver_done.completed_files, 3);
    assert_eq!(receiver_done.saved_paths.len(), 3);

    // Verify exact byte-for-byte content on disk at destination
    let recv_large = recv_dir.path().join("ProjectBundle").join("video_clip.bin");
    let recv_nested = recv_dir
        .path()
        .join("ProjectBundle")
        .join("assets")
        .join("readme.txt");
    let recv_empty = recv_dir
        .path()
        .join("ProjectBundle")
        .join("assets")
        .join("empty.dat");
    assert_eq!(std::fs::read(&recv_large).unwrap(), large_payload);
    assert_eq!(
        std::fs::read(&recv_nested).unwrap(),
        b"Nested file inside folder transfer!"
    );
    assert_eq!(std::fs::read(&recv_empty).unwrap(), b"");

    // -------------------------------------------------------------------------
    // 2. Collision-Safe Second Send (does NOT clobber existing file!)
    // -------------------------------------------------------------------------
    let single_file = mac_dir.path().join("notes.txt");
    std::fs::write(&single_file, b"version 1").unwrap();
    let t1 = mac
        .send_files_to_peer(win.device_id(), vec![single_file.clone()], None)
        .await
        .unwrap();
    timeout(Duration::from_secs(10), async {
        loop {
            if let Some(s) = win.get_transfer(t1.transfer_id) {
                if s.status == TransferStatus::Completed {
                    return;
                }
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    })
    .await
    .unwrap();

    std::fs::write(&single_file, b"version 2").unwrap();
    let t2 = mac
        .send_files_to_peer(win.device_id(), vec![single_file.clone()], None)
        .await
        .unwrap();
    timeout(Duration::from_secs(10), async {
        loop {
            if let Some(s) = win.get_transfer(t2.transfer_id) {
                if s.status == TransferStatus::Completed {
                    return;
                }
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    })
    .await
    .unwrap();

    assert_eq!(
        std::fs::read(recv_dir.path().join("notes.txt")).unwrap(),
        b"version 1"
    );
    assert_eq!(
        std::fs::read(recv_dir.path().join("notes (2).txt")).unwrap(),
        b"version 2"
    );

    // -------------------------------------------------------------------------
    // 3. Manual Confirmation Mode: Decline Flow
    // -------------------------------------------------------------------------
    win.set_transfer_config(false, None);
    let declined_offer = mac
        .send_files_to_peer(win.device_id(), vec![single_file.clone()], None)
        .await
        .unwrap();

    // Wait for Windows to receive Offered state
    timeout(Duration::from_secs(5), async {
        loop {
            if let Some(s) = win.get_transfer(declined_offer.transfer_id) {
                if s.status == TransferStatus::Offered {
                    return;
                }
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap();

    win.decline_transfer(declined_offer.transfer_id, Some("Not right now".into()))
        .await
        .unwrap();

    timeout(Duration::from_secs(5), async {
        loop {
            if let Some(s) = mac.get_transfer(declined_offer.transfer_id) {
                if s.status == TransferStatus::Declined {
                    return;
                }
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("sender should see Declined status");

    // -------------------------------------------------------------------------
    // 4. Delete + Restore (60s Undo Window) Syncs Across Circle
    // -------------------------------------------------------------------------
    let rec = mac
        .capture_local_text(
            "Undoable clipboard clip".into(),
            None,
            None,
            &ClipboardProbe::default(),
        )
        .await
        .unwrap()
        .unwrap();
    tokio::time::sleep(Duration::from_millis(120)).await;

    mac.delete_item(rec.id, false).await.unwrap();
    assert!(mac.storage().get_item(rec.id).unwrap().unwrap().is_deleted);

    let restored = mac.restore_item(rec.id).await.unwrap();
    assert!(restored);
    assert!(!mac.storage().get_item(rec.id).unwrap().unwrap().is_deleted);

    timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(Some(item)) = win.storage().get_item(rec.id) {
                if !item.is_deleted {
                    return;
                }
            }
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
    })
    .await
    .expect("Windows should converge restored item");

    mac.shutdown();
    win.shutdown();
}
