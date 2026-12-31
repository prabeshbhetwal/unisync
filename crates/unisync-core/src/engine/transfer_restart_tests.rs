use super::transfer_recovery_tests::{config, pair};
use super::*;
use crate::transfer::stream_send_file;
use std::time::Duration;
use tempfile::tempdir;
use unisync_protocol::TransferFileEntry;

/// Simulate a UDP path that silently stops delivering packets from the
/// listener's port. The engine and the network interface stay up.
#[derive(Debug)]
struct StalledSocket(std::net::SocketAddr);

impl quinn::AsyncUdpSocket for StalledSocket {
    fn create_io_poller(self: Arc<Self>) -> std::pin::Pin<Box<dyn quinn::UdpPoller>> {
        Box::pin(Self(self.0))
    }

    fn try_send(&self, _: &quinn::udp::Transmit<'_>) -> std::io::Result<()> {
        Ok(())
    }

    fn poll_recv(
        &self,
        _: &mut std::task::Context<'_>,
        _: &mut [std::io::IoSliceMut<'_>],
        _: &mut [quinn::udp::RecvMeta],
    ) -> std::task::Poll<std::io::Result<usize>> {
        std::task::Poll::Pending
    }

    fn local_addr(&self) -> std::io::Result<std::net::SocketAddr> {
        Ok(self.0)
    }
}

impl quinn::UdpPoller for StalledSocket {
    fn poll_writable(
        self: std::pin::Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::task::Poll::Ready(Ok(()))
    }
}

#[tokio::test]
async fn accepted_transfer_recovers_when_senders_udp_port_stops_working() {
    let src = tempdir().unwrap();
    let dst = tempdir().unwrap();
    let sender = UniSyncEngine::start(config(src.path(), "Phone"))
        .await
        .unwrap();
    let receiver = UniSyncEngine::start(config(dst.path(), "Mac"))
        .await
        .unwrap();
    pair(&receiver, &sender).await;
    let peer = receiver.device_id();
    let primary = sender.local_quic_addr();
    let path = src.path().join("image.png");
    let bytes = vec![42; 3 * 1024 * 1024];
    std::fs::write(&path, &bytes).unwrap();
    let id = sender
        .send_files_to_peer(peer, vec![path], None)
        .await
        .unwrap()
        .transfer_id;
    let old = sender.transfer_link(peer).await.unwrap();
    sender
        .quic
        .endpoint()
        .rebind_abstract(Arc::new(StalledSocket(primary)))
        .unwrap();
    old.quic.as_ref().unwrap().close(0u32.into(), b"lost path");
    receiver.accept_transfer(id, None).await.unwrap();

    tokio::time::timeout(Duration::from_secs(25), async {
        while sender.get_transfer(id).unwrap().status != TransferStatus::Completed {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("accepted send must recover without changing the listening port");
    assert_eq!(sender.local_quic_addr(), primary);
    let link = receiver.transfer_link(sender.device_id()).await.unwrap();
    let conn = link.quic.as_ref().unwrap();
    assert_ne!(conn.remote_address().port(), primary.port());
    assert_eq!(receiver.list_transfers().len(), 1);
    let receipt = receiver.get_transfer(id).unwrap();
    assert_eq!(receipt.saved_paths.len(), 1);
    assert_eq!(std::fs::read(&receipt.saved_paths[0]).unwrap(), bytes);
    sender.shutdown();
    tokio::time::timeout(Duration::from_secs(5), conn.closed())
        .await
        .unwrap();
    receiver.shutdown();
}

#[tokio::test]
async fn retry_after_timeout_asks_for_fresh_consent_and_does_not_revive_the_old_offer() {
    let src = tempdir().unwrap();
    let dst = tempdir().unwrap();
    let a = UniSyncEngine::start(config(src.path(), "sender"))
        .await
        .unwrap();
    let b = UniSyncEngine::start(config(dst.path(), "receiver"))
        .await
        .unwrap();
    pair(&a, &b).await;
    let id = Uuid::now_v7();
    let peer = b.device_id();
    let path = src.path().join("page.png");
    std::fs::write(&path, b"long page").unwrap();
    let (entries, sources, total_bytes) =
        crate::transfer::collect_transfer_entries(&[path]).unwrap();
    b.handle_trusted_message(
        a.device_id(),
        WireMessage::FileTransferOffer {
            transfer_id: id,
            sender_device_id: a.device_id(),
            sender_device_name: "sender".into(),
            entries: entries.clone(),
            total_bytes,
            note: None,
            created_at_ms: now_unix_ms(),
        },
    )
    .await;
    // This fixture inserts the offer directly. Pairing alone can finish before
    // the sender has a live link. Require the same pending acknowledgement
    // that a real online offer would have received before forcing its timeout.
    assert!(matches!(
        a.query_transfer(peer, id, None).await.unwrap(),
        WireMessage::FileTransferAck {
            transfer_id,
            file_index: None,
            ok: true,
            ..
        } if transfer_id == id
    ));
    let mut sent = b.get_transfer(id).unwrap();
    sent.direction = TransferDirection::Outgoing;
    sent.peer_device_id = peer;
    let (tx, rx) = oneshot::channel();
    let (flag, notify) = a.transfers.insert_outgoing(sent, sources, tx).unwrap();
    a.transfers.backdate_offer_for_test(id, 1);
    a.clone()
        .run_outgoing_transfer_worker(id, peer, entries, flag, notify, rx, true)
        .await;
    assert_eq!(a.get_transfer(id).unwrap().status, TransferStatus::Failed);
    assert_eq!(
        b.get_transfer(id).unwrap().status,
        TransferStatus::Cancelled
    );
    assert!(!a.transfers.withdrawal_pending(peer, id));
    assert!(b.accept_transfer(id, None).await.is_err());
    let retried = a.retry_transfer(id).await.unwrap();
    assert_ne!(id, retried.transfer_id);
    assert_eq!(
        b.get_transfer(id).unwrap().status,
        TransferStatus::Cancelled
    );
    assert_eq!(
        b.get_transfer(retried.transfer_id).unwrap().status,
        TransferStatus::Offered
    );
    b.accept_transfer(retried.transfer_id, None).await.unwrap();
    tokio::time::timeout(Duration::from_secs(15), async {
        while a.get_transfer(retried.transfer_id).unwrap().status != TransferStatus::Completed {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap();
    let saved = b.get_transfer(retried.transfer_id).unwrap().saved_paths;
    assert_eq!(std::fs::read(&saved[0]).unwrap(), b"long page");
    a.shutdown();
    b.shutdown();
}

#[tokio::test]
async fn offline_cancellation_survives_clear_and_reconnect() {
    let src = tempdir().unwrap();
    let dst = tempdir().unwrap();
    let a = UniSyncEngine::start(config(src.path(), "sender"))
        .await
        .unwrap();
    let b = UniSyncEngine::start(config(dst.path(), "receiver"))
        .await
        .unwrap();
    pair(&a, &b).await;
    let peer = b.device_id();
    let path = src.path().join("image.png");
    std::fs::write(&path, b"cancel this image").unwrap();
    let id = a
        .send_files_to_peer(peer, vec![path], None)
        .await
        .unwrap()
        .transfer_id;
    assert_eq!(b.get_transfer(id).unwrap().status, TransferStatus::Offered);
    b.shutdown();
    drop(b);
    tokio::time::timeout(Duration::from_secs(10), async {
        while !a.connected_peers().await.is_empty() {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap();
    a.cancel_transfer(id, None).await.unwrap();
    a.clear_finished_transfers();
    assert!(a.get_transfer(id).is_none());
    assert_eq!(a.transfers.pending_withdrawals(peer), [id]);
    a.shutdown();
    drop(a);
    let sender = UniSyncEngine::start(config(src.path(), "sender"))
        .await
        .unwrap();
    let receiver = UniSyncEngine::start(config(dst.path(), "receiver"))
        .await
        .unwrap();
    sender
        .connect_peer_quic(peer, receiver.local_quic_addr())
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(15), async {
        while receiver.get_transfer(id).unwrap().status != TransferStatus::Cancelled
            || !sender.transfers.pending_withdrawals(peer).is_empty()
        {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap();
    assert!(receiver.accept_transfer(id, None).await.is_err());
    sender.shutdown();
    receiver.shutdown();
}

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

#[test]
fn startup_recovers_journaled_unseen_offer_and_respects_expiry_and_cleared_tombstones() {
    let src = tempdir().unwrap();
    let dst = tempdir().unwrap();
    let runt = || {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap()
    };

    let (id_live, id_expired, id_done_cleared, id_declined_cleared, sender_id, receiver_id) =
        runt().block_on(async {
            let mut a_cfg = config(src.path(), "AndroidSender");
            a_cfg.platform = PlatformKind::Android;
            let a = UniSyncEngine::start(a_cfg).await.unwrap();
            let mut b_cfg = config(dst.path(), "MacReceiver");
            b_cfg.auto_accept_file_transfers = true;
            let b = UniSyncEngine::start(b_cfg).await.unwrap();
            pair(&a, &b).await;

            // 1. Complete and clear a transfer on receiver, plus decline and clear another.
            let done_file = src.path().join("already_done.jpg");
            std::fs::write(&done_file, b"already-received-bytes").unwrap();
            let id_done_cleared = a
                .send_files_to_peer(b.device_id(), vec![done_file], None)
                .await
                .unwrap()
                .transfer_id;
            tokio::time::timeout(std::time::Duration::from_secs(15), async {
                while a.get_transfer(id_done_cleared).unwrap().status != TransferStatus::Completed
                    || b.get_transfer(id_done_cleared)
                        .is_none_or(|s| s.status != TransferStatus::Completed)
                {
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                }
            })
            .await
            .unwrap();
            b.clear_finished_transfers();

            b.transfers.configure(false, None);
            let id_declined_cleared = Uuid::now_v7();
            b.handle_trusted_message(
                a.device_id(),
                WireMessage::FileTransferOffer {
                    transfer_id: id_declined_cleared,
                    sender_device_id: a.device_id(),
                    sender_device_name: "AndroidSender".into(),
                    entries: vec![TransferFileEntry {
                        file_index: 0,
                        relative_path: "declined_restart.jpg".into(),
                        size_bytes: 5,
                        is_dir: false,
                        unix_mode: None,
                        mime_type: None,
                    }],
                    total_bytes: 5,
                    note: None,
                    created_at_ms: now_unix_ms(),
                },
            )
            .await;
            b.decline_transfer(id_declined_cleared, Some("nope".into()))
                .await
                .unwrap();
            b.clear_finished_transfers();

            // 2. Journal two outgoing offers on sender WITHOUT delivering them to receiver:
            //    one fresh (must recover on startup/reconnect) and one expired (must fail & never re-offer).
            let live_path = src.path().join("recover_me.jpg");
            std::fs::write(&live_path, b"recovered-after-restart-image").unwrap();
            let (live_entries, live_sources, live_bytes) =
                crate::transfer::collect_transfer_entries(std::slice::from_ref(&live_path))
                    .unwrap();
            let id_live = Uuid::now_v7();
            let now = now_unix_ms();
            let live_snap = TransferSnapshot {
                transfer_id: id_live,
                direction: TransferDirection::Outgoing,
                peer_device_id: b.device_id(),
                peer_device_name: "MacReceiver".into(),
                entries: live_entries,
                total_files: 1,
                completed_files: 0,
                total_bytes: live_bytes,
                transferred_bytes: 0,
                bytes_per_sec: 0,
                eta_secs: None,
                current_file: None,
                status: TransferStatus::Offered,
                note: Some("android photo".into()),
                save_dir: None,
                saved_paths: Vec::new(),
                error: None,
                created_at_ms: now,
                updated_at_ms: now,
            };
            let (tx_live, _rx_live) = oneshot::channel();
            a.transfers
                .insert_outgoing_offer(
                    live_snap,
                    live_sources,
                    tx_live,
                    Some("android photo".into()),
                    vec![],
                )
                .unwrap();

            let expired_path = src.path().join("too_old.jpg");
            std::fs::write(&expired_path, b"expired-image").unwrap();
            let (exp_entries, exp_sources, exp_bytes) =
                crate::transfer::collect_transfer_entries(std::slice::from_ref(&expired_path))
                    .unwrap();
            let id_expired = Uuid::now_v7();
            let exp_snap = TransferSnapshot {
                transfer_id: id_expired,
                direction: TransferDirection::Outgoing,
                peer_device_id: b.device_id(),
                peer_device_name: "MacReceiver".into(),
                entries: exp_entries,
                total_files: 1,
                completed_files: 0,
                total_bytes: exp_bytes,
                transferred_bytes: 0,
                bytes_per_sec: 0,
                eta_secs: None,
                current_file: None,
                status: TransferStatus::Offered,
                note: None,
                save_dir: None,
                saved_paths: Vec::new(),
                error: None,
                created_at_ms: 1,
                updated_at_ms: 1,
            };
            let (tx_exp, _rx_exp) = oneshot::channel();
            a.transfers
                .insert_outgoing(exp_snap, exp_sources, tx_exp)
                .unwrap();
            a.transfers.backdate_offer_for_test(id_expired, 1);

            assert!(b.get_transfer(id_live).is_none());
            assert!(b.get_transfer(id_expired).is_none());

            (
                id_live,
                id_expired,
                id_done_cleared,
                id_declined_cleared,
                a.device_id(),
                b.device_id(),
            )
        });

    // Restart both engines from disk only.
    runt().block_on(async {
        let mut b_cfg = config(dst.path(), "MacReceiver");
        b_cfg.auto_accept_file_transfers = true;
        let b = UniSyncEngine::start(b_cfg).await.unwrap();
        assert_eq!(b.device_id(), receiver_id);
        assert!(b.get_transfer(id_done_cleared).is_none());
        assert!(b.get_transfer(id_declined_cleared).is_none());

        let mut a_cfg = config(src.path(), "AndroidSender");
        a_cfg.platform = PlatformKind::Android;
        let a = UniSyncEngine::start(a_cfg).await.unwrap();
        assert_eq!(a.device_id(), sender_id);

        // Expired outgoing offer must be failed at startup without re-offering.
        assert_eq!(
            a.get_transfer(id_expired).unwrap().status,
            TransferStatus::Failed
        );

        a.connect_peer_quic(receiver_id, b.local_quic_addr())
            .await
            .unwrap();

        tokio::time::timeout(std::time::Duration::from_secs(15), async {
            while a.get_transfer(id_live).unwrap().status != TransferStatus::Completed
                || b.get_transfer(id_live)
                    .is_none_or(|s| s.status != TransferStatus::Completed)
            {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("unseen journaled offer must recover and complete after restart/reconnect");

        let received = b.get_transfer(id_live).unwrap();
        assert_eq!(received.saved_paths.len(), 1);
        assert_eq!(
            std::fs::read(&received.saved_paths[0]).unwrap(),
            b"recovered-after-restart-image"
        );
        assert_eq!(received.note.as_deref(), Some("android photo"));
        assert!(!dst.path().join("downloads/recover_me (2).jpg").exists());
        assert!(
            b.get_transfer(id_expired).is_none(),
            "expired outgoing offer must never be re-offered after restart"
        );

        // Cleared tombstones survive restart: late re-offers must not resurrect or duplicate files.
        assert!(matches!(
            b.handle_trusted_message(
                sender_id,
                WireMessage::FileTransferOffer {
                    transfer_id: id_done_cleared,
                    sender_device_id: sender_id,
                    sender_device_name: "AndroidSender".into(),
                    entries: vec![TransferFileEntry {
                        file_index: 0,
                        relative_path: "already_done.jpg".into(),
                        size_bytes: 22,
                        is_dir: false,
                        unix_mode: None,
                        mime_type: None,
                    }],
                    total_bytes: 22,
                    note: None,
                    created_at_ms: now_unix_ms(),
                },
            )
            .await,
            Some(WireMessage::FileTransferResponse {
                transfer_id,
                accepted: true,
                ..
            }) if transfer_id == id_done_cleared
        ));
        assert!(b.get_transfer(id_done_cleared).is_none());
        assert!(!dst.path().join("downloads/already_done (2).jpg").exists());

        assert!(matches!(
            b.handle_trusted_message(
                sender_id,
                WireMessage::FileTransferOffer {
                    transfer_id: id_declined_cleared,
                    sender_device_id: sender_id,
                    sender_device_name: "AndroidSender".into(),
                    entries: vec![TransferFileEntry {
                        file_index: 0,
                        relative_path: "declined_restart.jpg".into(),
                        size_bytes: 5,
                        is_dir: false,
                        unix_mode: None,
                        mime_type: None,
                    }],
                    total_bytes: 5,
                    note: None,
                    created_at_ms: now_unix_ms(),
                },
            )
            .await,
            Some(WireMessage::FileTransferResponse {
                transfer_id,
                accepted: false,
                ..
            }) if transfer_id == id_declined_cleared
        ));
        assert!(b.get_transfer(id_declined_cleared).is_none());

        a.shutdown();
        b.shutdown();
    });
}

#[tokio::test]
async fn finalize_failure_catches_peer_ready_race_and_respects_guards() {
    let src = tempdir().unwrap();
    let dst = tempdir().unwrap();
    let a = UniSyncEngine::start(config(src.path(), "sender"))
        .await
        .unwrap();
    let b = UniSyncEngine::start(config(dst.path(), "receiver"))
        .await
        .unwrap();
    pair(&a, &b).await;
    let peer = b.device_id();

    let insert_active = |name: &str| {
        let id = Uuid::now_v7();
        let path = src.path().join(name);
        std::fs::write(&path, b"race-check-payload").unwrap();
        let (entries, sources, total_bytes) =
            crate::transfer::collect_transfer_entries(std::slice::from_ref(&path)).unwrap();
        let now = now_unix_ms();
        let snap = TransferSnapshot {
            transfer_id: id,
            direction: TransferDirection::Outgoing,
            peer_device_id: peer,
            peer_device_name: "receiver".into(),
            entries,
            total_files: 1,
            completed_files: 0,
            total_bytes,
            transferred_bytes: 0,
            bytes_per_sec: 0,
            eta_secs: None,
            current_file: None,
            status: TransferStatus::Transferring,
            note: None,
            save_dir: None,
            saved_paths: Vec::new(),
            error: None,
            created_at_ms: now,
            updated_at_ms: now,
        };
        let (tx, _rx) = oneshot::channel();
        let _ = a.transfers.insert_outgoing(snap, sources, tx).unwrap();
        a.transfers.update_state(id, |st| {
            st.sender_accepted = true;
            st.snapshot.status = TransferStatus::Transferring;
        });
        id
    };

    // 1. Peer returning while worker is finalizing failure must re-arm up to MAX_RECONNECT_REARMS,
    //    then transition cleanly to Failed with restart_worker = true so future reconnects resume.
    let id_race = insert_active("race.bin");
    let mut budget = crate::transfer::FileRetryBudget::new(0);
    for _ in 0..crate::transfer::FileRetryBudget::MAX_RECONNECT_REARMS {
        let epoch = a.transfers.peer_ready_epoch(id_race);
        a.transfers.recovered_workers(peer);
        assert!(matches!(
            a.transfers.finalize_outgoing_failure_or_rearm(
                id_race,
                "link dropped",
                Some((epoch, &mut budget)),
            ),
            crate::transfer::OutgoingFailureOutcome::RetryNow
        ));
        assert_eq!(
            a.get_transfer(id_race).unwrap().status,
            TransferStatus::Transferring
        );
    }
    // Exhausted re-arm cap: even another concurrent reconnect stops looping.
    let epoch = a.transfers.peer_ready_epoch(id_race);
    a.transfers.recovered_workers(peer);
    assert!(matches!(
        a.transfers.finalize_outgoing_failure_or_rearm(
            id_race,
            "link dropped",
            Some((epoch, &mut budget)),
        ),
        crate::transfer::OutgoingFailureOutcome::Updated(snap)
            if snap.status == TransferStatus::Failed
    ));
    let (workers, _) = a.transfers.recovered_workers(peer);
    assert!(workers.iter().any(|(s, ..)| s.transfer_id == id_race));

    // 2. Cancelled transfer never re-arms even if peer_ready_epoch advanced.
    let id_cancel = insert_active("cancel.bin");
    let mut cancel_budget = crate::transfer::FileRetryBudget::new(0);
    let epoch = a.transfers.peer_ready_epoch(id_cancel);
    a.transfers.recovered_workers(peer);
    a.transfers
        .mark_cancelled(id_cancel, Some("user cancelled".into()), true);
    assert!(matches!(
        a.transfers.finalize_outgoing_failure_or_rearm(
            id_cancel,
            "link dropped",
            Some((epoch, &mut cancel_budget)),
        ),
        crate::transfer::OutgoingFailureOutcome::Done
    ));
    assert_eq!(
        a.get_transfer(id_cancel).unwrap().status,
        TransferStatus::Cancelled
    );

    // 3. Remote rejection requires a new ID and an explicit retry.
    let id_reject = insert_active("reject.bin");
    a.transfers.recovered_workers(peer);
    a.storage.set_receipt_writes_blocked(true);
    assert!(matches!(
        a.transfers.finalize_outgoing_failure_or_rearm(
            id_reject,
            "transfer cancelled by recipient",
            None,
        ),
        crate::transfer::OutgoingFailureOutcome::Updated(snap)
            if snap.status == TransferStatus::Failed
    ));
    assert_eq!(
        a.get_transfer(id_reject).unwrap().status,
        TransferStatus::Failed
    );
    let journal = crate::storage::transfers::TransferJournal::new(
        a.storage.clone(),
        &a.identity,
        a.circle.clone(),
    )
    .unwrap();
    let persisted = || {
        journal
            .load()
            .unwrap()
            .into_iter()
            .find(|record| record.snapshot.transfer_id == id_reject)
            .unwrap()
    };
    assert_eq!(persisted().snapshot.status, TransferStatus::Transferring);
    a.storage.set_receipt_writes_blocked(false);
    a.transfers.flush_failed_receipts();
    let failed = persisted();
    assert_eq!(failed.snapshot.status, TransferStatus::Failed);
    assert!(!failed.sender_accepted);
    let (workers, _) = a.transfers.recovered_workers(peer);
    assert!(!workers.iter().any(|(s, ..)| s.transfer_id == id_reject));
    let ((fresh, ..), confirmed, _) = a.transfers.prepare_retry(id_reject).unwrap();
    assert_ne!(fresh.transfer_id, id_reject);
    assert!(!confirmed);
    assert_eq!(fresh.status, TransferStatus::Offered);

    // 4. Revoked peer transfer never re-arms.
    let id_revoked = insert_active("revoked.bin");
    let mut revoked_budget = crate::transfer::FileRetryBudget::new(0);
    let epoch = a.transfers.peer_ready_epoch(id_revoked);
    a.revoke_device(peer, "test revocation").await.unwrap();
    assert!(matches!(
        a.transfers.finalize_outgoing_failure_or_rearm(
            id_revoked,
            "revoked",
            Some((epoch, &mut revoked_budget)),
        ),
        crate::transfer::OutgoingFailureOutcome::Done
    ));
    assert!(a.get_transfer(id_revoked).is_none());

    a.shutdown();
    b.shutdown();
}

#[tokio::test]
async fn worker_stops_without_restart_on_remote_rejection_during_checkpoint() {
    let src = tempdir().unwrap();
    let dst = tempdir().unwrap();
    let a = UniSyncEngine::start(config(src.path(), "sender"))
        .await
        .unwrap();
    let b = UniSyncEngine::start(config(dst.path(), "receiver"))
        .await
        .unwrap();
    pair(&a, &b).await;
    let peer = b.device_id();

    let id = Uuid::now_v7();
    let path = src.path().join("remote_cancelled.bin");
    std::fs::write(&path, b"stop-on-remote-cancel").unwrap();
    let (entries, sources, total_bytes) =
        crate::transfer::collect_transfer_entries(std::slice::from_ref(&path)).unwrap();
    let now = now_unix_ms();
    let snap = TransferSnapshot {
        transfer_id: id,
        direction: TransferDirection::Outgoing,
        peer_device_id: peer,
        peer_device_name: "receiver".into(),
        entries: entries.clone(),
        total_files: 1,
        completed_files: 0,
        total_bytes,
        transferred_bytes: 0,
        bytes_per_sec: 0,
        eta_secs: None,
        current_file: None,
        status: TransferStatus::Offered,
        note: None,
        save_dir: None,
        saved_paths: Vec::new(),
        error: None,
        created_at_ms: now,
        updated_at_ms: now,
    };
    let (tx, rx) = oneshot::channel();
    let (flag, notify) = a.transfers.insert_outgoing(snap, sources, tx).unwrap();
    // Receiver already cancelled/tombstoned this offer.
    b.transfers
        .record_early_cancel(id, a.device_id(), Some("recipient cancelled".into()));
    // Deliver a pre-accepted decision so the worker enters the file streaming loop
    // and queries the file checkpoint, where the receiver responds accepted: false.
    let _ = a.transfers.deliver_offer_response(
        id,
        crate::transfer::OfferDecision {
            accepted: true,
            reason: None,
            resume_offsets: Vec::new(),
        },
    );

    let start = tokio::time::Instant::now();
    a.clone()
        .run_outgoing_transfer_worker(id, peer, entries, flag, notify, rx, true)
        .await;
    // Must stop immediately without burning the 8-attempt backoff schedule.
    assert!(start.elapsed() < Duration::from_secs(5));
    let final_snap = a.get_transfer(id).unwrap();
    assert_eq!(final_snap.status, TransferStatus::Failed);
    let (workers, _) = a.transfers.recovered_workers(peer);
    assert!(!workers.iter().any(|(s, ..)| s.transfer_id == id));

    a.shutdown();
    b.shutdown();
}
