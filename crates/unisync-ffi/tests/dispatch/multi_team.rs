use super::*;
use std::sync::Arc;
use unisync_protocol::BatchId;

async fn fixture(dir: &Path, name: &str) -> Arc<UniSyncEngine> {
    UniSyncEngine::start(loopback_config(&dir.join(name), name))
        .await
        .unwrap()
}

async fn room(sender: &UniSyncEngine, guest: &Arc<UniSyncEngine>, name: &str) -> TeamCircleId {
    let team = sender
        .create_team_circle(CreateTeamCircleParams {
            name: name.to_string(),
            ..Default::default()
        })
        .unwrap();
    guest
        .join_team_circle_room_code(
            team.team_circle_id,
            sender.local_quic_addr(),
            &team.room_code.unwrap(),
        )
        .await
        .unwrap();
    team.team_circle_id
}

async fn call(engine: &Arc<UniSyncEngine>, op: &str, args: Value) -> Value {
    dispatch::handle(engine.clone(), op, args).await.unwrap()
}

fn stored_message(sender: &UniSyncEngine, result: &Value) -> Option<String> {
    let id = Uuid::parse_str(result["receipt"]["batch_id"].as_str().unwrap()).unwrap();
    let rows = sender
        .storage()
        .list_dispatches_for_batch(BatchId(id))
        .unwrap();
    assert_eq!(rows.len(), 1);
    rows[0].note.clone()
}

#[tokio::test]
async fn multi_team_separate_audiences_partial_failure_and_private_metadata() {
    let tmp = tempdir().unwrap();
    let sender = fixture(tmp.path(), "Sender").await;
    let one = fixture(tmp.path(), "One").await;
    let two = fixture(tmp.path(), "Two").await;
    let a = room(&sender, &one, "A").await;
    let b = room(&sender, &two, "B").await;
    let clip = sender
        .capture_manual_text("Common payload".into(), None, None, &empty_probe())
        .await
        .unwrap()
        .unwrap();
    let ticket = share::issue(&sender, &clip);
    let metadata =
        json!({"item_id":clip.id, "ticket":ticket, "description":"Private clipboard description"});
    assert_eq!(
        share::handle(sender.clone(), "setMetadata", metadata.clone())
            .await
            .unwrap()["updated"],
        true
    );
    assert!(share::handle(one.clone(), "setMetadata", metadata.clone())
        .await
        .is_err());
    assert_eq!(
        share::handle(sender.clone(), "metadata", json!({"item_id":clip.id}))
            .await
            .unwrap()["description"],
        "Private clipboard description"
    );
    let mut args = json!({
        "team_targets":[
            {"team_id":a.to_hex(),"recipient_user_ids":[one.user_identity().user_id.to_hex()]},
            {"team_id":TeamCircleId([0;16]).to_hex(),"all_members":true},
            {"team_id":b.to_hex(),"recipient_device_ids":[two.device_id().to_hex()]},
        ],
        "item_ids":[clip.id], "review_versions":current_versions(&sender).await,
        "message":"For the team"
    });
    let mut arrivals = one.subscribe();
    let res = call(&sender, "sendMultiTeam", args.clone()).await;
    assert_eq!(res["state"], "complete");
    let teams = &res["results"];
    assert_eq!(teams[1]["submitted"], false);
    assert!(teams[1]["receipt"].is_null() && teams[1]["error"].is_string());
    for (idx, peer) in [(0, &one), (2, &two)] {
        assert_eq!(teams[idx]["submitted"], true, "{res}");
        assert_eq!(
            teams[idx]["receipt"]["device_receipts"][0]["recipient_device_id"],
            peer.device_id().to_hex()
        );
        assert_eq!(
            stored_message(&sender, &teams[idx]).as_deref(),
            Some("For the team")
        );
    }
    assert_ne!(
        teams[0]["receipt"]["batch_id"],
        teams[2]["receipt"]["batch_id"]
    );
    assert!(!res.to_string().contains("Private clipboard description"));
    // Inspect the receiver's offer and quarantined payload after actual QUIC delivery.
    let offer = tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            if let EngineEvent::TeamOfferArrived(snapshot) = arrivals.recv().await.unwrap() {
                break snapshot;
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(offer.note.as_deref(), Some("For the team"));
    assert!(!json!(offer)
        .to_string()
        .contains("Private clipboard description"));
    let item = offer.items[0].team_item_id;
    one.respond_team_offer(offer.dispatch_id, TeamOfferAction::AcceptAll, None, false)
        .await
        .unwrap();
    let received = tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            if let Some(row) = one.storage().get_team_inbox_item(item).unwrap() {
                break row;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(received.content_hash, clip.content_hash);
    assert!(!json!(received)
        .to_string()
        .contains("Private clipboard description"));
    assert_eq!(one.storage().clipboard_description(clip.id).unwrap(), None);
    assert_eq!(one.storage().clipboard_description(item).unwrap(), None);
    args["message"] = Value::Null;
    args["team_targets"][0]["recipient_user_ids"] = json!([]);
    let res = call(&sender, "sendMultiTeam", args.clone()).await;
    assert_eq!(res["results"][0]["submitted"], false);
    assert_eq!(stored_message(&sender, &res["results"][2]), None);
    for key in ["note", "description"] {
        let mut other = args.clone();
        other[key] = json!("Unrelated field");
        assert!(dispatch::handle(sender.clone(), "sendMultiTeam", other)
            .await
            .is_err());
    }
    sender.set_work_safe(true).unwrap();
    assert!(share::handle(sender.clone(), "metadata", metadata.clone())
        .await
        .is_err());
    assert!(share::handle(sender.clone(), "setMetadata", metadata)
        .await
        .is_err());
    sender.shutdown();
    one.shutdown();
    two.shutdown();
}

async fn completed(sender: &Arc<UniSyncEngine>, pending: &Value) -> Value {
    tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            let result = call(
                sender,
                "multiTeamResult",
                json!({"undo_id":pending["undo_id"]}),
            )
            .await;
            if result["state"] == "complete" {
                return result;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn multi_team_undo_and_recheck_membership_work_safe_shield_and_ocr() {
    let tmp = tempdir().unwrap();
    let sender = fixture(tmp.path(), "Sender").await;
    let one = fixture(tmp.path(), "One").await;
    let two = fixture(tmp.path(), "Two").await;
    let a = room(&sender, &one, "A").await;
    let b = room(&sender, &two, "B").await;
    let clip = sender
        .capture_manual_text("Project draft".into(), None, None, &empty_probe())
        .await
        .unwrap()
        .unwrap();
    let secret = sender
        .capture_manual_text(
            concat!("AWS_ACCESS_KEY_ID=", "AKIA", "IOSFODNN7EXAMPLE").into(),
            None,
            None,
            &empty_probe(),
        )
        .await
        .unwrap()
        .unwrap();
    let image = sender
        .capture_manual_image(
            vec![1, 2, 3],
            "image/png".into(),
            Some(1),
            Some(1),
            None,
            &empty_probe(),
        )
        .await
        .unwrap()
        .unwrap();
    let mut args = json!({
        "team_targets":[{"team_id":a.to_hex(),"all_members":true},{"team_id":b.to_hex(),"all_members":true}],
        "item_ids":[image.id], "review_versions":current_versions(&sender).await
    });
    let pending = call(&sender, "sendMultiTeam", args.clone()).await;
    for team in pending["results"].as_array().unwrap() {
        assert!(team["error"].as_str().unwrap().contains("OCR"));
    }
    args["item_ids"] = json!([secret.id]);
    args["team_targets"][0]["overridden_secret_item_ids"] = json!([secret.id]);
    let res = call(&sender, "sendMultiTeam", args.clone()).await;
    assert_eq!(res["results"][0]["receipt"]["ttl_secs"], 900, "{res}");
    assert!(res["results"][1]["error"]
        .as_str()
        .unwrap()
        .contains("Shield"));
    args["shield_policy"] = json!("strict");
    let strict = call(&sender, "sendMultiTeam", args.clone()).await;
    for team in strict["results"].as_array().unwrap() {
        assert_eq!(team["submitted"], false);
    }

    args["team_targets"][0]
        .as_object_mut()
        .unwrap()
        .remove("overridden_secret_item_ids");
    args["item_ids"] = json!([clip.id]);
    args["undo_delay_secs"] = json!(1);
    let before = sender.list_recent_team_receipts(None).len();
    let pending = call(&sender, "sendMultiTeam", args.clone()).await;
    assert_eq!(pending["state"], "pending");
    assert!(
        dispatch::handle(one.clone(), "undoMultiTeam", pending.clone())
            .await
            .is_err()
    );
    assert_eq!(
        call(&sender, "undoMultiTeam", pending.clone()).await["state"],
        "cancelled"
    );
    assert_eq!(
        call(&sender, "undoMultiTeam", pending.clone()).await["state"],
        "cancelled"
    );

    let hidden = call(&sender, "sendMultiTeam", args.clone()).await;
    sender.set_work_safe(true).unwrap();
    let res = completed(&sender, &hidden).await;
    assert!(res["results"]
        .as_array()
        .unwrap()
        .iter()
        .all(|r| r["submitted"] == false));
    assert_eq!(
        call(&sender, "multiTeamResult", pending).await["state"],
        "cancelled"
    );
    assert_eq!(sender.list_recent_team_receipts(None).len(), before);
    sender.set_work_safe(false).unwrap();
    sender.set_spaces_enabled(false).unwrap();

    args["undo_delay_secs"] = json!(2);
    let frozen = call(&sender, "sendMultiTeam", args).await;
    sender
        .revoke_team_member(b, two.user_identity().user_id, Some(two.device_id()), None)
        .await
        .unwrap();
    let (code, _) = sender.rotate_team_join_credentials(a, 3600).unwrap();
    two.join_team_circle_room_code(a, sender.local_quic_addr(), &code)
        .await
        .unwrap();
    let res = completed(&sender, &frozen).await;
    assert_eq!(call(&sender, "undoMultiTeam", frozen).await, res);
    let receipts = &res["results"][0]["receipt"]["device_receipts"];
    assert_eq!(receipts.as_array().unwrap().len(), 1);
    assert_eq!(receipts[0]["recipient_device_id"], one.device_id().to_hex());
    assert_eq!(res["results"][1]["submitted"], false);
    assert_eq!(sender.list_recent_team_receipts(None).len(), before + 1);
    sender.shutdown();
    one.shutdown();
    two.shutdown();
}

#[tokio::test]
async fn multi_team_shutdown_during_undo_never_sends() {
    let dir = tempdir().unwrap();
    let sender = fixture(dir.path(), "Sender").await;
    let guest = fixture(dir.path(), "Guest").await;
    let team = room(&sender, &guest, "Room").await;
    let clip = sender
        .capture_manual_text("Local draft".into(), None, None, &empty_probe())
        .await
        .unwrap()
        .unwrap();
    let pending = call(&sender, "sendMultiTeam", json!({
        "team_targets":[{"team_id":team.to_hex(),"all_members":true}],
        "item_ids":[clip.id],"review_versions":current_versions(&sender).await,"undo_delay_secs":1
    })).await;
    assert_eq!(pending["state"], "pending");
    sender.shutdown();
    let result = completed(&sender, &pending).await;
    assert_eq!(result["results"][0]["submitted"], false);
    assert!(sender.list_recent_team_receipts(None).is_empty());
    assert!(guest.list_pending_team_offers().is_empty());
    guest.shutdown();
}
