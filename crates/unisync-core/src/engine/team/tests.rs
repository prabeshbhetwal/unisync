use super::files::*;
use super::*;
use tempfile::tempdir;

async fn start(dir: &Path, name: &str) -> Arc<UniSyncEngine> {
    let mut cfg = EngineConfig::default_for(dir.join(name), name.into(), PlatformKind::Linux);
    cfg.bind_addr = (std::net::Ipv4Addr::LOCALHOST, 0).into();
    cfg.enable_mdns = false;
    cfg.enable_iroh = false;
    UniSyncEngine::start(cfg).await.unwrap()
}

async fn until(what: &str, mut done: impl FnMut() -> bool) {
    for _ in 0..200 {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("timed out: {what}");
}

async fn team_of_two(dir: &Path) -> (Arc<UniSyncEngine>, Arc<UniSyncEngine>, TeamCircleId, String) {
    let host = start(dir, "Host").await;
    let guest = start(dir, "Guest").await;
    let team = host.create_team_circle(CreateTeamCircleParams {
        name: "Studio".into(),
        ..Default::default()
    }).unwrap();
    let code = team.room_code.unwrap();
    guest.join_team_circle_room_code(team.team_circle_id, host.local_quic_addr(), &code).await.unwrap();
    (host, guest, team.team_circle_id, code)
}

async fn copy_text(engine: &Arc<UniSyncEngine>, text: &str) -> PasteRecord {
    engine.capture_manual_text(text.into(), None, None, &ClipboardProbe::default())
        .await.unwrap().unwrap()
}

fn plan_for(tid: TeamCircleId, to: &UniSyncEngine, items: &[Uuid], reviewed: &[Uuid]) -> TeamDispatchPlan {
    TeamDispatchPlan {
        team_circle_id: tid,
        ttl_secs: 0,
        routes: vec![TeamDispatchRoute {
            recipient_user_id: to.user_identity().user_id,
            recipient_device_ids: vec![to.device_id()],
            item_ids: items.to_vec(),
            note: None,
            overridden_secret_item_ids: reviewed.to_vec(),
        }],
    }
}

fn text_payload(text: &str) -> TeamItemPayload {
    TeamItemPayload {
        item_index: 0,
        team_item_id: Uuid::now_v7(),
        primary_type: PasteType::Text,
        content_hash: *blake3::hash(text.as_bytes()).as_bytes(),
        representations: vec![PasteRepresentation {
            rep_type: PasteType::Text,
            mime_type: "text/plain".into(),
            size_bytes: text.len() as u64,
            inline_data: Some(text.into()),
            blob_ref: None,
        }],
        is_code_snippet: false,
        code_language: None,
        color_info: None,
        ocr_text: None,
        total_size_bytes: text.len() as u64,
    }
}

#[test]
fn deliveries_may_be_large_but_not_larger_than_offered() {
    const MB: u64 = 1024 * 1024;
    const GB: u64 = 1024 * MB;
    assert!(matches_offered_size(&[(5 * GB, 5 * GB), (3 * GB, 3 * GB)]));
    assert!(matches_offered_size(&[(10, 10)]));
    assert!(!matches_offered_size(&[(5 * MB, 10)]));
    // The allowance applies once to the whole delivery.
    assert!(!matches_offered_size(&[(MB, 0), (MB, 0)]));
    // A small declared total does not hide what the text really weighs.
    let mut payload = text_payload(&"x".repeat(3 * MB as usize));
    payload.total_size_bytes = 1;
    assert_eq!(payload_bytes(&payload), 3 * MB);
}

#[test]
fn receipts_name_the_content_that_arrived() {
    assert!(inline_content_matches(&text_payload("hello")));

    let mut changed = text_payload("hello");
    changed.representations[0].inline_data = Some(b"hullo".to_vec());
    assert!(!inline_content_matches(&changed));

    let mut empty = text_payload("hello");
    empty.representations.clear();
    assert!(!inline_content_matches(&empty));

    let mut code = text_payload("482-910");
    code.content_hash = *blake3::hash(b"482910").as_bytes();
    assert!(inline_content_matches(&code));

    let html = b"<b>hello</b>".to_vec();
    let mut rich = text_payload("hello");
    rich.content_hash = crate::storage::text_content_hash(b"hello", [(PasteType::Html, &html)]);
    assert!(!inline_content_matches(&rich));
    rich.representations.insert(0, PasteRepresentation {
        rep_type: PasteType::Html,
        mime_type: "text/html".into(),
        size_bytes: html.len() as u64,
        inline_data: Some(html),
        blob_ref: None,
    });
    assert!(inline_content_matches(&rich));
}

#[test]
fn a_stored_part_does_not_hide_a_changed_text() {
    let dir = tempdir().unwrap();
    let store = BlobStore::new(dir.path().join("blobs"), [7; 32]).unwrap();
    let html = "<p>hello</p>".repeat(10).into_bytes();
    let mut clip = text_payload("hello");
    clip.representations.push(PasteRepresentation {
        rep_type: PasteType::Html,
        mime_type: "text/html".into(),
        size_bytes: html.len() as u64,
        inline_data: None,
        blob_ref: Some(BlobRef {
            blob_hash: store.put_bytes(&html).unwrap(),
            total_size_bytes: html.len() as u64,
            file_name: None,
            image_width: None,
            image_height: None,
            thumbnail_bytes: None,
            file_manifest: Vec::new(),
        }),
    });
    clip.content_hash = crate::storage::text_content_hash(b"hello", [(PasteType::Html, &html)]);
    assert!(stored_content_matches(&clip, &store).unwrap());
    let mut changed = clip.clone();
    changed.representations[0].inline_data = Some(b"hullo".to_vec());
    assert!(!stored_content_matches(&changed, &store).unwrap());
    // The formatting alone does not stand for the clip.
    clip.content_hash = *blake3::hash(&html).as_bytes();
    assert!(!stored_content_matches(&clip, &store).unwrap());
}

#[test]
fn transfers_do_not_count_on_the_same_free_space() {
    const GB: u64 = 1024 * 1024 * 1024;
    let reserved = Arc::default();
    let first = reserve_space(|| Some(4 * GB), &reserved, 2 * GB).unwrap();
    // The space is measured while no other transfer can reserve or finish.
    let measured = || {
        assert!(reserved.try_lock().is_err());
        Some(4 * GB)
    };
    assert!(reserve_space(measured, &reserved, 2 * GB).is_none());
    drop(first);
    assert_eq!(*reserved.lock().unwrap(), 0);
    let _next = reserve_space(|| Some(4 * GB), &reserved, 2 * GB).unwrap();
    assert!(reserve_space(|| None, &reserved, 2 * GB).is_some());
}

#[test]
fn saving_never_replaces_a_file() {
    let dir = tempdir().unwrap();
    let target = dir.path().join("report.txt");
    std::fs::write(&target, "mine").unwrap();
    // Several copies want the same name at the same time.
    let saved: Vec<PathBuf> = std::thread::scope(|scope| {
        let copies: Vec<_> = (0..8).map(|n| {
            let (part, target) = (dir.path().join(format!("part{n}")), &target);
            scope.spawn(move || {
                std::fs::write(&part, n.to_string()).unwrap();
                publish_as_new(tempfile::TempPath::try_from_path(part).unwrap(), target).unwrap()
            })
        }).collect();
        copies.into_iter().map(|copy| copy.join().unwrap()).collect()
    });
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "mine");
    for (n, path) in saved.iter().enumerate() {
        assert_eq!(std::fs::read_to_string(path).unwrap(), n.to_string());
    }
    assert_eq!(files_below(dir.path()), 9);
}

#[test]
fn local_network_means_a_directly_attached_one() {
    let on = |ip: &str, local: &str, prefix| in_subnet(ip.parse().unwrap(), local.parse().unwrap(), prefix);
    assert!(on("192.168.1.77", "192.168.1.5", 24));
    assert!(!on("192.168.2.77", "192.168.1.5", 24));
    assert!(on("10.9.0.1", "10.0.0.1", 8));
    assert!(on("fd00::9", "fd00::1", 64));
    assert!(!on("fd00:0:0:1::9", "fd00::1", 64));
    assert!(!on("192.168.1.77", "fd00::1", 64));
    // A point-to-point link without a mask is not a network.
    assert!(!on("8.8.8.8", "10.0.0.1", 0));
}

#[tokio::test]
async fn a_removed_member_needs_a_new_decision_by_the_host() {
    let dir = tempdir().unwrap();
    let (host, guest, tid, old_code) = team_of_two(dir.path()).await;
    let person = guest.user_identity().user_id;
    host.revoke_team_member(tid, person, None, Some("no longer here".into())).await.unwrap();
    until("the guest learns about the removal", || guest.list_team_circles().unwrap().is_empty()).await;

    // Removal withdraws the code that the member already knows.
    let new_code = host.list_team_circles().unwrap()[0].room_code.clone().unwrap();
    assert_ne!(new_code, old_code);
    let addr = host.local_quic_addr();
    assert!(guest.join_team_circle_room_code(tid, addr, &old_code).await.is_err());
    // Knowing the current code is not enough either.
    assert!(guest.join_team_circle_room_code(tid, addr, &new_code).await.is_err());
    assert_eq!(host.list_team_circles().unwrap()[0].members.len(), 1);

    // Somebody else can still use it.
    let other = start(dir.path(), "Other").await;
    other.join_team_circle_room_code(tid, addr, &new_code).await.unwrap();

    other.shutdown();
    guest.shutdown();
    host.shutdown();
}

#[tokio::test]
async fn sensitive_clips_need_a_review_and_stay_out_of_the_offer() {
    let dir = tempdir().unwrap();
    let (host, guest, tid, _) = team_of_two(dir.path()).await;
    let plain = copy_text(&host, "Lunch at noon").await;
    let key = copy_text(&host, "AWS_ACCESS_KEY_ID=AKIAIOSFODNN7EXAMPLE").await;
    // Long text is stored as a file next to a short preview.
    let notes = |lines| "meeting notes\n".repeat(lines);
    let long = format!("{}AWS_ACCESS_KEY_ID=AKIAIOSFODNN7EXAMPLE\n{}", notes(1_000), notes(5_000));
    let long = copy_text(&host, &long).await;
    let stored = long.representations.iter().find(|r| r.blob_ref.is_some()).unwrap();
    assert!(!String::from_utf8_lossy(stored.inline_data.as_deref().unwrap_or_default()).contains("AKIA"));
    let linked = host.capture_manual_text(
        "click here".into(),
        Some("<a href=\"https://example.org/?k=AKIAIOSFODNN7EXAMPLE\">click here</a>".into()),
        None,
        &ClipboardProbe::default(),
    ).await.unwrap().unwrap();

    for id in [key.id, long.id, linked.id] {
        // One refused clip stops the whole batch.
        let err = host.dispatch_team_batch(plan_for(tid, &guest, &[plain.id, id], &[])).await.unwrap_err();
        assert!(err.to_string().contains("may be sensitive"), "{err}");
    }
    assert!(host.list_recent_team_receipts(Some(tid)).is_empty());

    host.dispatch_team_batch(plan_for(tid, &guest, &[key.id], &[key.id])).await.unwrap();
    until("the offer arrives", || !guest.list_pending_team_offers().is_empty()).await;
    let offer = guest.list_pending_team_offers().remove(0);
    assert!(offer.has_sensitive_items);
    assert_eq!(offer.items[0].preview_text, "Sensitive text");

    guest.shutdown();
    host.shutdown();
}

#[tokio::test]
async fn a_batch_reaches_every_recipient_or_nobody() {
    let dir = tempdir().unwrap();
    let (host, guest, tid, _) = team_of_two(dir.path()).await;
    let clip = copy_text(&host, "Agenda").await;
    let mut plan = plan_for(tid, &guest, &[clip.id], &[]);
    let mut stranger = plan.routes[0].clone();
    stranger.recipient_user_id = UserId([9; 16]);
    plan.routes.push(stranger);
    assert!(host.dispatch_team_batch(plan).await.is_err());
    assert!(host.storage.recent_team_batches(0, 10).unwrap().is_empty());
    assert!(host.list_recent_team_receipts(Some(tid)).is_empty());
    guest.shutdown();
    host.shutdown();
}

#[tokio::test]
async fn an_offline_recipient_does_not_block_the_rest_of_a_batch() {
    let dir = tempdir().unwrap();
    let (host, offline, tid, code) = team_of_two(dir.path()).await;
    let online = start(dir.path(), "Online").await;
    online.join_team_circle_room_code(tid, host.local_quic_addr(), &code).await.unwrap();
    let clip = copy_text(&host, "Team agenda").await;
    let mut plan = plan_for(tid, &offline, &[clip.id], &[]);
    plan.routes.extend(plan_for(tid, &online, &[clip.id], &[]).routes);
    let offline_device = offline.device_id();
    offline.shutdown();
    drop(offline);

    let sent = host.dispatch_team_batch(plan).await.unwrap();
    let dispatch = |device| sent.device_receipts.iter()
        .find(|r| r.recipient_device_id == device).unwrap().dispatch_id;
    let offline_id = dispatch(offline_device);
    let online_id = dispatch(online.device_id());
    until("online offer arrives", || online.list_pending_team_offers().iter().any(|o| o.dispatch_id == online_id)).await;
    online.respond_team_offer(online_id, TeamOfferAction::AcceptAll, None, false).await.unwrap();
    until("online delivery completes while the other recipient is offline", || {
        host.storage.get_team_dispatch(online_id).unwrap().is_some_and(|d| d.status == TeamDispatchStatus::AcceptedVerified)
            && host.storage.get_team_dispatch(offline_id).unwrap().is_some_and(|d| d.status == TeamDispatchStatus::QueuedOffline)
    }).await;

    let offline = start(dir.path(), "Guest").await;
    until("offline offer arrives after restart", || offline.list_pending_team_offers().iter().any(|o| o.dispatch_id == offline_id)).await;
    offline.respond_team_offer(offline_id, TeamOfferAction::AcceptAll, None, false).await.unwrap();
    until("reconnected delivery completes", || {
        host.storage.get_team_dispatch(offline_id).unwrap().is_some_and(|d| d.status == TeamDispatchStatus::AcceptedVerified)
    }).await;
    assert_eq!(online.list_team_inbox(Some(tid)).unwrap().len(), 1);
    assert_eq!(offline.list_team_inbox(Some(tid)).unwrap().len(), 1);
    offline.shutdown();
    online.shutdown();
    host.shutdown();
}

#[tokio::test]
async fn received_files_are_sealed_and_removed_with_their_item() {
    let dir = tempdir().unwrap();
    let (host, guest, tid, _) = team_of_two(dir.path()).await;
    let content = b"quarterly figures, for the team only";
    let source = dir.path().join("figures.txt");
    std::fs::write(&source, content).unwrap();
    let clip = host.capture_manual_files(vec![source], &ClipboardProbe::default())
        .await.unwrap().unwrap();
    host.dispatch_team_batch(plan_for(tid, &guest, &[clip.id], &[])).await.unwrap();
    until("the offer arrives", || !guest.list_pending_team_offers().is_empty()).await;
    let offer = guest.list_pending_team_offers().remove(0);
    guest.respond_team_offer(offer.dispatch_id, TeamOfferAction::AcceptAll, None, false).await.unwrap();
    until("the file arrives", || !guest.list_team_inbox(Some(tid)).unwrap().is_empty()).await;

    let data = guest.team_runtime.data_dir.clone();
    let hash = *blake3::hash(content).as_bytes();
    let sealed = || std::fs::read_dir(data.join("team-blobs")).into_iter().flatten().flatten()
        .filter_map(|shard| std::fs::read_dir(shard.path()).ok()).flatten().flatten()
        .map(|f| f.path()).collect::<Vec<_>>();
    assert!(!data.join("team-inbox").exists());
    assert_eq!(sealed().len(), 1);
    let stored = std::fs::read(&sealed()[0]).unwrap();
    assert!(!stored.windows(9).any(|w| w == b"quarterly"));
    assert_eq!(guest.get_team_inbox_blob(&hash).unwrap().unwrap(), content);

    let item = guest.list_team_inbox(Some(tid)).unwrap()[0].items[0].row.team_item_id;
    guest.request_team_file_cleanup();
    guest.clean_up_team_files();
    assert_eq!(sealed().len(), 1, "a visible item keeps its file");
    guest.dismiss_team_inbox_item(item).unwrap();
    guest.clean_up_team_files();
    until("the unused file is removed", || sealed().is_empty()).await;

    // Readable copies made by an earlier release stay available after an upgrade.
    let old = data.join("team-inbox").join("copy");
    std::fs::create_dir_all(&old).unwrap();
    std::fs::write(old.join("figures.txt"), content).unwrap();
    guest.storage.with_conn(|conn| {
        conn.execute("UPDATE team_inbox_items SET saved_file_dir = 'copy'", [])?;
        Ok(())
    }).unwrap();
    guest.shutdown();
    drop(guest);
    let guest = start(dir.path(), "Guest").await;
    assert_eq!(std::fs::read(old.join("figures.txt")).unwrap(), content);
    assert_eq!(guest.load_team_inbox_item(item).unwrap().unwrap().saved_file_dir.as_deref(), Some("copy"));
    guest.shutdown();
    host.shutdown();
}

#[tokio::test]
async fn delivery_results_return_after_a_restart() {
    let dir = tempdir().unwrap();
    let (host, guest, tid, _) = team_of_two(dir.path()).await;
    let clip = copy_text(&host, "Agenda").await;
    let sent = host.dispatch_team_batch(plan_for(tid, &guest, &[clip.id], &[])).await.unwrap();
    until("the offer arrives", || !guest.list_pending_team_offers().is_empty()).await;
    guest.respond_team_offer(sent.device_receipts[0].dispatch_id, TeamOfferAction::AcceptAll, None, false)
        .await.unwrap();
    let verified = |engine: &UniSyncEngine| engine.list_recent_team_receipts(Some(tid)).iter()
        .any(|b| b.batch_id == sent.batch_id
            && b.device_receipts[0].status == TeamDispatchStatus::AcceptedVerified);
    until("the receipt arrives", || verified(&host)).await;
    host.shutdown();
    drop(host);
    let host = start(dir.path(), "Host").await;
    assert!(verified(&host));
    host.shutdown();
    guest.shutdown();
}

#[tokio::test]
async fn members_that_were_offline_learn_about_the_end_of_a_team() {
    for dissolve in [true, false] {
        let dir = tempdir().unwrap();
        let (host, guest, tid, _) = team_of_two(dir.path()).await;
        guest.shutdown();
        drop(guest);
        if dissolve {
            host.leave_team_circle(tid, true).await.unwrap();
        } else {
            let person = host.list_team_circles().unwrap()[0].members.iter()
                .find(|u| u.user_id != host.user_identity().user_id).unwrap().user_id;
            host.revoke_team_member(tid, person, None, None).await.unwrap();
        }
        let guest = start(dir.path(), "Guest").await;
        let _ = guest.ensure_team_connected(host.device_id(), tid).await;
        until("the guest learns about it", || guest.list_team_circles().unwrap().is_empty()).await;
        guest.shutdown();
        host.shutdown();
    }
}

#[tokio::test]
async fn a_refused_departure_changes_nothing() {
    let dir = tempdir().unwrap();
    let (host, guest, tid, _) = team_of_two(dir.path()).await;
    // A member cannot end the team for everybody.
    assert!(guest.leave_team_circle(tid, true).await.is_err());
    // The only host cannot leave the others without one.
    assert!(host.leave_team_circle(tid, false).await.is_err());
    assert_eq!(guest.list_team_circles().unwrap().len(), 1);
    assert_eq!(host.list_team_circles().unwrap()[0].members.len(), 2);

    // After a hand-over the first host can go, and the team keeps working.
    host.transfer_team_host(tid, guest.user_identity().user_id).await.unwrap();
    until("the guest becomes host", || {
        guest.list_team_circles().unwrap()[0].local_role == TeamRole::Host
    }).await;
    host.leave_team_circle(tid, false).await.unwrap();
    assert!(host.list_team_circles().unwrap().is_empty());
    until("the guest sees the departure", || {
        guest.list_team_circles().unwrap()[0].members.len() == 1
    }).await;
    guest.shutdown();
    host.shutdown();
}

#[tokio::test]
async fn a_cancelled_offer_disappears_from_a_device_that_was_offline() {
    for cancelled_by_earlier_release in [false, true] {
        let dir = tempdir().unwrap();
        let (mut host, guest, tid, _) = team_of_two(dir.path()).await;
        let clip = copy_text(&host, "Agenda").await;
        let sent = host.dispatch_team_batch(plan_for(tid, &guest, &[clip.id], &[])).await.unwrap();
        until("the offer arrives", || !guest.list_pending_team_offers().is_empty()).await;
        guest.shutdown();
        drop(guest);
        host.cancel_team_dispatch(sent.device_receipts[0].dispatch_id).await.unwrap();
        if cancelled_by_earlier_release {
            // Leave the database the way those releases did, then upgrade.
            host.storage.with_conn(|conn| {
                conn.execute_batch(
                    "DELETE FROM team_dispatch_closures;
                     DROP TRIGGER queue_team_dispatch_closure;",
                )?;
                Ok(())
            }).unwrap();
            host.shutdown();
            drop(host);
            host = start(dir.path(), "Host").await;
        }
        let guest = start(dir.path(), "Guest").await;
        assert_eq!(guest.list_pending_team_offers().len(), 1);
        guest.team_runtime.team_peer_addrs.lock().unwrap()
            .insert((host.device_id(), tid), vec![host.local_quic_addr()]);
        let _ = guest.ensure_team_connected(host.device_id(), tid).await;
        until("the offer is withdrawn", || guest.list_pending_team_offers().is_empty()).await;
        guest.shutdown();
        host.shutdown();
    }
}

#[tokio::test]
async fn a_key_is_taken_from_current_members_only() {
    let dir = tempdir().unwrap();
    let (host, guest, tid, _) = team_of_two(dir.path()).await;
    host.shutdown();
    let mut team = host.team_circles.read().unwrap().get(&tid).unwrap().clone();
    let (epoch, grant) = team.rotate_key(&host.identity, "test", now_unix_ms()).unwrap();
    let has_key = || guest.team_circles.read().unwrap().get(&tid).unwrap().is_key_current();
    assert!(has_key());
    let stranger = DeviceId([9; 16]);
    guest.apply_remote_team_epochs(tid, false, vec![epoch], Some(grant.clone()), stranger).await;
    assert!(!has_key());
    guest.apply_remote_team_epochs(tid, false, Vec::new(), Some(grant), host.device_id()).await;
    assert!(has_key());
    guest.shutdown();
}

#[tokio::test]
async fn an_expired_delivery_lets_go_of_its_files() {
    let dir = tempdir().unwrap();
    let (host, guest, tid, _) = team_of_two(dir.path()).await;
    let clip = copy_text(&host, "Agenda").await;
    let id = host.dispatch_team_batch(plan_for(tid, &guest, &[clip.id], &[])).await.unwrap()
        .device_receipts[0].dispatch_id;
    until("the offer arrives", || !guest.list_pending_team_offers().is_empty()).await;
    // One file of the delivery has arrived so far.
    let content = b"the first of several files";
    let hash = guest.team_runtime.team_blob_store.put_bytes(content).unwrap();
    let mut col = IncomingDispatchCollector::from_decision(
        &guest.team_runtime.pending_incoming_offers.lock().unwrap()[&id],
        &TeamConsentDecision::AcceptAll,
    ).unwrap();
    col.expected_blobs.insert((0, 0), (hash, content.len() as u64, None));
    guest.team_runtime.incoming_collectors.lock().unwrap().insert(id, col);

    let kept = || guest.team_runtime.incoming_collectors.lock().unwrap().contains_key(&id);
    let files = || files_below(&guest.team_runtime.data_dir.join("team-blobs"));
    guest.release_finished_incoming(u64::MAX);
    guest.request_team_file_cleanup();
    guest.clean_up_team_files();
    assert!(kept());
    assert_eq!(files(), 1);
    guest.transition_team_dispatch(id, TeamDispatchStatus::Expired, None).unwrap();
    guest.release_finished_incoming(u64::MAX);
    assert!(!kept());
    guest.clean_up_team_files();
    until("the file is removed", || files() == 0).await;
    guest.shutdown();
    host.shutdown();
}

fn files_below(dir: &Path) -> usize {
    std::fs::read_dir(dir).into_iter().flatten().flatten()
        .map(|e| if e.path().is_dir() { files_below(&e.path()) } else { 1 }).sum()
}

#[tokio::test]
async fn one_device_cannot_pile_up_offers_and_none_is_lost() {
    let dir = tempdir().unwrap();
    let (host, guest, tid, _) = team_of_two(dir.path()).await;
    let clip = copy_text(&host, "Agenda").await;
    // One after another, because only a few at once are sent without a pause.
    for sent in 1..=MAX_PENDING_OFFERS_PER_DEVICE {
        host.dispatch_team_batch(plan_for(tid, &guest, &[clip.id], &[])).await.unwrap();
        until("the offer arrives", || guest.list_pending_team_offers().len() == sent).await;
    }
    let extra = host.dispatch_team_batch(plan_for(tid, &guest, &[clip.id], &[])).await.unwrap()
        .device_receipts[0].dispatch_id;
    let waiting = || guest.list_pending_team_offers().iter().any(|o| o.dispatch_id == extra);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(!waiting());

    // Answering one makes room, and the sender tries again.
    let first = guest.list_pending_team_offers()[0].dispatch_id;
    guest.respond_team_offer(first, TeamOfferAction::Decline, None, false).await.unwrap();
    for _ in 0..20 {
        host.flush_queued_team_dispatches_for(guest.device_id(), tid).await;
        tokio::time::sleep(Duration::from_millis(250)).await;
        if waiting() {
            break;
        }
    }
    assert!(waiting());
    guest.shutdown();
    host.shutdown();
}

#[tokio::test]
async fn saving_a_clip_protects_its_file_from_the_clean_up() {
    let dir = tempdir().unwrap();
    let (host, guest, tid, _) = team_of_two(dir.path()).await;
    let content = b"minutes of the meeting";
    let source = dir.path().join("minutes.txt");
    std::fs::write(&source, content).unwrap();
    let clip = host.capture_manual_files(vec![source], &ClipboardProbe::default())
        .await.unwrap().unwrap();
    host.dispatch_team_batch(plan_for(tid, &guest, &[clip.id], &[])).await.unwrap();
    until("the offer arrives", || !guest.list_pending_team_offers().is_empty()).await;
    let offer = guest.list_pending_team_offers().remove(0);
    guest.respond_team_offer(offer.dispatch_id, TeamOfferAction::AcceptAll, None, false).await.unwrap();
    until("the file arrives", || !guest.list_team_inbox(Some(tid)).unwrap().is_empty()).await;
    let item = guest.list_team_inbox(Some(tid)).unwrap()[0].items[0].row.team_item_id;
    let hash = *blake3::hash(content).as_bytes();

    let cleaning = guest.blob_lifecycle.write().await;
    let saved = std::thread::scope(|threads| {
        let pause = Duration::from_millis(100);
        let save = threads.spawn(|| guest.promote_team_item(item, None));
        std::thread::sleep(pause);
        assert!(!save.is_finished(), "saving waits for a running clean-up");
        assert!(!guest.blob_store.has_blob(&hash));

        // Saving checks the sender next, so this stops it before the file is copied.
        let roster = guest.team_circles.write().unwrap();
        drop(cleaning);
        let held = (0..30).any(|_| {
            std::thread::sleep(pause);
            guest.blob_lifecycle.try_write().is_err()
        });
        drop(roster);
        assert!(held, "no clean-up starts while a clip is being saved");
        save.join().unwrap().unwrap()
    });
    guest.run_gc().unwrap();
    assert!(guest.storage.get_item(saved).unwrap().is_some());
    assert_eq!(guest.blob_store.get_bytes(&hash).unwrap(), content);
    guest.shutdown();
    host.shutdown();
}

#[tokio::test]
async fn creating_a_team_follows_a_change_of_identity() {
    let dir = tempdir().unwrap();
    let engine = start(dir.path(), "Laptop").await;
    // What pairing does when it brings the identity of the owner's other device.
    let change_identity = || {
        let keys = UserIdentityKeys::generate();
        let profile = keys.make_profile("Owner", 1).unwrap();
        *engine.team_runtime.user_keys.write().unwrap() = keys;
        *engine.team_runtime.user_profile.write().unwrap() = profile;
    };
    let params = CreateTeamCircleParams::default();

    // It keeps changing: one attempt and three more, and nothing is left behind.
    let mut attempts = 0;
    let refused = engine.install_created_team(&params, || {
        attempts += 1;
        change_identity();
    });
    assert!(refused.is_err());
    assert_eq!(attempts, 4);
    assert!(engine.list_team_circles().unwrap().is_empty());

    let mut attempts = 0;
    let (tid, _) = engine.install_created_team(&params, || {
        attempts += 1;
        if attempts == 1 {
            change_identity();
        }
    }).unwrap();
    assert_eq!(attempts, 2);
    let teams = engine.list_team_circles().unwrap();
    assert_eq!(teams.len(), 1);
    assert_eq!(teams[0].team_circle_id, tid);
    assert_eq!(teams[0].members[0].user_id, engine.user_identity().user_id);

    // A refusal for another reason is not repeated.
    let mut attempts = 0;
    let unnamed = CreateTeamCircleParams { name: String::new(), ..Default::default() };
    assert!(engine.install_created_team(&unnamed, || attempts += 1).is_err());
    let unsaved = engine.install_created_team(&params, || {
        attempts += 1;
        engine.storage.with_conn(|conn| {
            conn.execute_batch("CREATE TRIGGER refuse BEFORE INSERT ON team_circles BEGIN SELECT RAISE(ABORT, 'refused'); END;")?;
            Ok(())
        }).unwrap();
    });
    assert!(unsaved.is_err());
    assert_eq!(attempts, 1);
    engine.shutdown();
}
