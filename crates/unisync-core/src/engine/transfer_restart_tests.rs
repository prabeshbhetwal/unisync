use super::transfer_recovery_tests::{config, pair};
use super::*;
use crate::transfer::stream_send_file;
use tempfile::tempdir;
use unisync_protocol::TransferFileEntry;

#[tokio::test]
async fn reopen_after_publication_before_final_receipt() {
    recover_install_intent(false).await;
}

#[tokio::test]
async fn reopen_after_verified_intent_before_publication() {
    recover_install_intent(true).await;
}

async fn recover_install_intent(before_publish: bool) {
    let src = tempdir().unwrap();
    let dst = tempdir().unwrap();
    let a = UniSyncEngine::start(config(src.path(), "sender"))
        .await
        .unwrap();
    let b = UniSyncEngine::start(config(dst.path(), "receiver"))
        .await
        .unwrap();
    pair(&a, &b).await;
    let id = Uuid::new_v4();
    b.handle_trusted_message(
        a.device_id(),
        WireMessage::FileTransferOffer {
            transfer_id: id,
            sender_device_id: a.device_id(),
            sender_device_name: "sender".into(),
            entries: vec![TransferFileEntry {
                file_index: 0,
                relative_path: "report".into(),
                size_bytes: 4,
                is_dir: false,
                unix_mode: None,
                mime_type: None,
            }],
            total_bytes: 4,
            note: None,
            created_at_ms: 1,
        },
    )
    .await;
    b.accept_transfer(id, None).await.unwrap();
    let file = b.transfers.partial_path(id, 0).unwrap();
    std::fs::write(&file, b"done").unwrap();
    b.storage.interrupt_after_install_intent();
    assert!(b
        .transfers
        .install_file(id, 0, &file, *blake3::hash(b"done").as_bytes())
        .is_err());
    assert!(!file.exists());
    assert_eq!(b.get_transfer(id).unwrap().completed_files, 0);
    if before_publish {
        // Restore the disk boundary immediately before the no-clobber rename.
        let destination = b.get_transfer(id).unwrap().save_dir.unwrap().join("report");
        std::fs::rename(destination, &file).unwrap();
    }
    b.shutdown();
    drop(b);
    let recovered = UniSyncEngine::start(config(dst.path(), "receiver"))
        .await
        .unwrap();
    let snap = recovered.get_transfer(id).unwrap();
    assert_eq!(snap.status, TransferStatus::Completed);
    assert_eq!(snap.completed_files, 1);
    assert_eq!(snap.saved_paths.len(), 1);
    assert_eq!(std::fs::read(&snap.saved_paths[0]).unwrap(), b"done");
    assert!(matches!(
        recovered
            .handle_trusted_message(
                a.device_id(),
                WireMessage::FileTransferQuery {
                    transfer_id: id,
                    file_index: Some(0)
                }
            )
            .await,
        Some(WireMessage::FileTransferCheckpoint {
            completed: true,
            offset: 4,
            ..
        })
    ));
    recovered.clear_finished_transfers();
    recovered.shutdown();
    drop(recovered);
    let cleared = UniSyncEngine::start(config(dst.path(), "receiver"))
        .await
        .unwrap();
    assert!(cleared.get_transfer(id).is_none());
    assert_eq!(std::fs::read(&snap.saved_paths[0]).unwrap(), b"done");
}

#[test]
fn restart_resumes_only_authorized_accepted_files() {
    // Dropping each runtime terminates all listeners, streams and workers without
    // flushing a transfer via UniSyncEngine::shutdown. Only on-disk state survives.
    let src = tempdir().unwrap();
    let dst = tempdir().unwrap();
    let chosen = dst.path().join("chosen");
    let runt = || {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap()
    };
    let (id, pending, declined, cancelled, sender, receiver, partial) = runt().block_on(async {
        let a = UniSyncEngine::start(config(src.path(), "sender"))
            .await
            .unwrap();
        let b = UniSyncEngine::start(config(dst.path(), "receiver"))
            .await
            .unwrap();
        pair(&a, &b).await;
        let peer = b.device_id();
        let mut entries = Vec::new();
        let mut sources = HashMap::new();
        for (index, name, bytes) in [
            (0, "first.txt", &b"one"[..]),
            (1, "nested/second.txt", &b"abcdef"[..]),
        ] {
            let path = src.path().join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, bytes).unwrap();
            sources.insert(index, path);
            entries.push(TransferFileEntry {
                file_index: index,
                relative_path: name.into(),
                size_bytes: bytes.len() as u64,
                is_dir: false,
                unix_mode: None,
                mime_type: None,
            });
        }
        let offer = |id| WireMessage::FileTransferOffer {
            transfer_id: id,
            sender_device_id: a.device_id(),
            sender_device_name: "sender".into(),
            entries: entries.clone(),
            total_bytes: 9,
            note: Some("private restart test note".into()),
            created_at_ms: 1,
        };
        let id = Uuid::new_v4();
        let pending = Uuid::new_v4();
        let declined = Uuid::new_v4();
        let cancelled = Uuid::new_v4();
        for uuid in [id, pending, declined, cancelled] {
            b.handle_trusted_message(a.device_id(), offer(uuid)).await;
        }
        b.accept_transfer(id, Some(chosen.clone())).await.unwrap();
        b.decline_transfer(declined, None).await.unwrap();
        b.cancel_transfer(cancelled, None).await.unwrap();
        let mut sender_offer = b.get_transfer(id).unwrap();
        sender_offer.direction = TransferDirection::Outgoing;
        sender_offer.status = TransferStatus::Offered;
        sender_offer.save_dir = None;
        sender_offer.peer_device_id = peer;
        let (tx, _rx) = oneshot::channel();
        a.transfers
            .insert_outgoing(sender_offer, sources.clone(), tx)
            .unwrap();
        std::fs::write(chosen.join("first.txt"), b"preexisting").unwrap();
        let link = a.transfer_link(peer).await.unwrap();
        let (mut send, mut recv) = a.open_bi_on_link(&link).await.unwrap();
        stream_send_file(
            &mut send,
            &mut recv,
            id,
            0,
            &sources[&0],
            0,
            &Default::default(),
            |_| {},
        )
        .await
        .unwrap();
        let (mut send, _recv) = a.open_bi_on_link(&link).await.unwrap();
        send.write_wire(&WireMessage::FileTransferStreamOpen {
            transfer_id: id,
            file_index: 1,
            start_offset: 0,
            expected_remaining_bytes: 6,
            wait_for_resume_ready: false,
        })
        .await
        .unwrap();
        send.write_all(&3u32.to_be_bytes()).await.unwrap();
        send.write_all(b"abc").await.unwrap();
        let part = b.transfers.partial_path(id, 1).unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while std::fs::read(&part).unwrap_or_default() != b"abc" {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        (id, pending, declined, cancelled, a.device_id(), peer, part)
    });

    for name in ["unisync.db", "unisync.db-wal"] {
        if let Ok(bytes) = std::fs::read(dst.path().join(name)) {
            let secret = b"private restart test note";
            assert!(!bytes.windows(secret.len()).any(|window| window == secret));
        }
    }
    runt().block_on(async {
        let mut settings = config(dst.path(), "receiver");
        settings.auto_accept_file_transfers = true;
        let b = UniSyncEngine::start(settings).await.unwrap();
        assert_eq!(b.device_id(), receiver);
        assert_eq!(b.transfers.partial_path(id, 1).as_ref(), Some(&partial));
        assert_eq!(b.get_transfer(id).unwrap().completed_files, 1);
        assert_eq!(
            b.get_transfer(pending).unwrap().status,
            TransferStatus::Offered
        );
        assert!(b.transfers.partial_path(pending, 1).is_none());
        assert_eq!(
            b.get_transfer(declined).unwrap().status,
            TransferStatus::Declined
        );
        assert_eq!(
            b.get_transfer(cancelled).unwrap().status,
            TransferStatus::Cancelled
        );
        let query = |uuid| WireMessage::FileTransferQuery {
            transfer_id: uuid,
            file_index: Some(1),
        };
        assert!(matches!(
            b.handle_trusted_message(sender, query(id)).await,
            Some(WireMessage::FileTransferCheckpoint {
                offset: 3,
                completed: false,
                ..
            })
        ));
        assert!(b
            .handle_trusted_message(sender, query(pending))
            .await
            .is_none());
        for rejected in [declined, cancelled] {
            assert!(matches!(
                b.handle_trusted_message(sender, query(rejected)).await,
                Some(WireMessage::FileTransferResponse {
                    accepted: false,
                    ..
                })
            ));
        }
        let a = UniSyncEngine::start(config(src.path(), "sender"))
            .await
            .unwrap();
        assert_eq!(a.device_id(), sender);
        a.connect_peer_quic(receiver, b.local_quic_addr())
            .await
            .unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(15), async {
            while a.get_transfer(id).unwrap().status != TransferStatus::Completed {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(b.get_transfer(id).unwrap().completed_files, 2);
        assert_eq!(
            std::fs::read(chosen.join("first.txt")).unwrap(),
            b"preexisting"
        );
        assert_eq!(std::fs::read(chosen.join("first (2).txt")).unwrap(), b"one");
        assert!(!chosen.join("first (3).txt").exists());
        assert_eq!(
            std::fs::read(chosen.join("nested/second.txt")).unwrap(),
            b"abcdef"
        );
        assert!(!partial.exists());
        assert_eq!(
            b.get_transfer(pending).unwrap().status,
            TransferStatus::Offered
        );
        // A v0.2.0 look-alike part in the chosen directory was never associated
        // with this recipient's consent. Even a later explicit acceptance starts at zero.
        let orphan = chosen
            .join("nested")
            .join(format!(".unisync-part-{pending}-1.tmp"));
        std::fs::write(&orphan, b"old").unwrap();
        b.accept_transfer(pending, Some(chosen.clone()))
            .await
            .unwrap();
        assert!(matches!(
            b.handle_trusted_message(sender, query(pending)).await,
            Some(WireMessage::FileTransferCheckpoint {
                offset: 0,
                completed: false,
                ..
            })
        ));
        b.cancel_transfer(pending, None).await.unwrap();
        assert_eq!(std::fs::read(orphan).unwrap(), b"old");
        a.revoke_device(receiver, "test revocation").await.unwrap();
        assert!(a.get_transfer(id).is_none());
    });
    runt().block_on(async {
        let a = UniSyncEngine::start(config(src.path(), "sender"))
            .await
            .unwrap();
        assert!(a.get_transfer(id).is_none());
    });
}
