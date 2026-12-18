//! Team Inbox stays isolated. No operation takes a caller-supplied path or blob hash.
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde_json::{json, Value};
use unisync_core::{
    now_unix_ms, SpaceScope, TeamArrivalOfferSnapshot, TeamCircleStatus, TeamCircleView,
    TeamDispatchDirection, TeamDispatchItemDecision, TeamDispatchRow, TeamDispatchStatus,
    TeamInboxBundle, TeamInboxItemRow, TeamOfferAction, UniSyncEngine, SPILLED_MANIFEST_MIME,
};
use unisync_protocol::{
    DispatchId, PasteRepresentation, PasteType, SpaceId, DEFAULT_MAX_INLINE_BYTES,
};
use uuid::Uuid;

const GONE: &str = "This item is no longer in your Team Inbox.";
const OFFER_GONE: &str = "This offer is no longer available.";
const PERSONAL_UNAVAILABLE: &str =
    "Personal is unavailable. Check your Space and Work Safe settings.";
const BLOB_ERROR: &str = "The attachment is missing or failed verification.";
const DATABASE_ERROR: &str = "Couldn’t load your Team Inbox. Try refreshing.";

fn id(args: &Value, key: &str) -> Result<Uuid, String> {
    args[key]
        .as_str()
        .and_then(|s| Uuid::parse_str(s).ok())
        .ok_or_else(|| "Invalid Team Inbox ID.".into())
}

fn personal_available(engine: &UniSyncEngine) -> bool {
    let state = engine.get_spaces_state();
    !state.work_safe
        && (!state.enabled || state.active_scope != SpaceScope::Work)
        && engine.local_allowed_spaces() & SpaceId::Personal.bit_mask() != 0
}

// A historical dispatch or retained promoted row is not authorization. Check both ends
// of this exact route against the live team roster, including the owning user of each device.
fn authorized_route(
    engine: &UniSyncEngine,
    teams: &[TeamCircleView],
    row: &TeamDispatchRow,
) -> bool {
    if row.direction != TeamDispatchDirection::Incoming
        || row.recipient_device_id != engine.device_id()
        || row.recipient_user_id != engine.user_identity().user_id
        || row.sender_device_id == row.recipient_device_id
    {
        return false;
    }
    teams.iter().any(|team| {
        let member = |user, device| {
            team.members
                .iter()
                .any(|m| m.user_id == user && m.devices.iter().any(|d| d.device_id == device))
        };
        team.team_circle_id == row.team_circle_id
            && team.status == TeamCircleStatus::Active
            && team.expires_at_ms.is_none_or(|t| t > now_unix_ms())
            && member(row.recipient_user_id, row.recipient_device_id)
            && member(row.sender_user_id, row.sender_device_id)
    })
}

fn current_dispatch(
    engine: &UniSyncEngine,
    teams: &[TeamCircleView],
    dispatch: DispatchId,
    status: TeamDispatchStatus,
) -> Result<Option<TeamDispatchRow>, String> {
    Ok(engine
        .storage()
        .get_team_dispatch(dispatch)
        .map_err(|_| DATABASE_ERROR)?
        .filter(|row| {
            row.status == status
                && row.expires_at_ms.is_none_or(|t| t > now_unix_ms())
                && authorized_route(engine, teams, row)
        }))
}

fn valid_offer(
    engine: &UniSyncEngine,
    teams: &[TeamCircleView],
    offer: &TeamArrivalOfferSnapshot,
) -> Result<bool, String> {
    let Some(row) = current_dispatch(
        engine,
        teams,
        offer.dispatch_id,
        TeamDispatchStatus::AwaitingConsent,
    )?
    else {
        return Ok(false);
    };
    if row.team_circle_id != offer.team_circle_id
        || row.sender_device_id != offer.sender_device_id
        || row.sender_user_id != offer.sender_user_id
        || row.expires_at_ms != offer.expires_at_ms
        || row.note != offer.note
        || row.total_items as usize != offer.items.len()
        || offer.items.is_empty()
        || offer.has_sensitive_items != offer.items.iter().any(|item| item.marked_sensitive)
    {
        return Ok(false);
    }
    // The in-memory snapshot can outlive its database entry after revocation or replacement.
    let saved = engine
        .storage()
        .list_dispatch_items(offer.dispatch_id)
        .map_err(|_| DATABASE_ERROR)?;
    let by_index: HashMap<_, _> = offer.items.iter().map(|i| (i.item_index, i)).collect();
    Ok(saved.len() == offer.items.len()
        && by_index.len() == saved.len()
        && saved.iter().all(|stored| {
            stored.decision == TeamDispatchItemDecision::Pending
                && by_index.get(&stored.item_index).is_some_and(|item| {
                    item.team_item_id == stored.team_item_id
                        && item.primary_type == stored.primary_type
                        && item.marked_sensitive == stored.sender_overridden_secret
                        && item.total_size_bytes == stored.total_size_bytes
                        && item.preview_text == stored.title_preview
                        && item.file_name.as_ref() == stored.summary.file_names.first()
                })
        }))
}

fn summary(id: Uuid, kind: PasteType, size: u64, sensitive: bool, title: &str) -> Value {
    json!({
        "id": id.to_string(), "kind": kind, "bytes": size, "sensitive": sensitive,
        "title": if sensitive { String::new() } else { title.chars().take(160).collect() }
    })
}

fn offer_json(offer: &TeamArrivalOfferSnapshot, reveal: bool) -> Value {
    let items = offer
        .items
        .iter()
        .map(|i| {
            let mut item = summary(
                i.team_item_id,
                i.primary_type,
                i.total_size_bytes,
                i.marked_sensitive && !reveal,
                i.file_name.as_deref().unwrap_or(&i.preview_text),
            );
            item["sensitive"] = json!(i.marked_sensitive);
            item
        })
        .collect::<Vec<_>>();
    json!({
        "id": offer.dispatch_id.0.to_string(), "teamId": offer.team_circle_id.to_hex(),
        "team": offer.team_circle_name, "sender": offer.sender_display_name,
        "device": offer.sender_device_name, "time": offer.offered_at_ms,
        "expires": offer.expires_at_ms, "items": items, "bytes": offer.total_bytes,
        "note": offer.note.as_deref().filter(|_| reveal || !offer.has_sensitive_items)
    })
}

fn primary(row: &TeamInboxItemRow) -> Option<&PasteRepresentation> {
    row.payload
        .representations
        .iter()
        .find(|r| r.rep_type == row.primary_type && r.mime_type != SPILLED_MANIFEST_MIME)
}

fn bundle_json(bundle: &TeamInboxBundle, hide_note: bool) -> Value {
    let items = bundle
        .items
        .iter()
        .map(|view| {
            let row = &view.row;
            let title = primary(row)
                .and_then(|r| r.blob_ref.as_ref())
                .and_then(|b| b.file_name.as_deref())
                .unwrap_or(&row.title_preview);
            let mut item = summary(
                row.team_item_id,
                row.primary_type,
                row.total_size_bytes,
                row.marked_sensitive,
                title,
            );
            item["read"] = json!(row.is_read);
            item["saved"] = json!(row.promoted_paste_id.is_some());
            item
        })
        .collect::<Vec<_>>();
    json!({
        "id": bundle.dispatch_id.0.to_string(), "teamId": bundle.team_circle_id.to_hex(),
        "team": bundle.team_circle_name, "sender": bundle.sender_display_name,
        "device": bundle.sender_device_name, "time": bundle.received_at_ms,
        "expires": bundle.expires_at_ms, "items": items,
        "note": bundle.note.as_deref().filter(|_| !hide_note)
    })
}

// History is incoming dispatch metadata only. A rejected, expired or dismissed
// delivery must never become an alternate way to read its contents.
fn history(engine: &UniSyncEngine) -> Result<Value, String> {
    let storage = engine.storage();
    let mut recent = Vec::new();
    let teams = engine.list_team_circles().map_err(|_| DATABASE_ERROR)?;
    for team in &teams {
        let rows = storage
            .list_recent_team_dispatches(team.team_circle_id, 200)
            .map_err(|_| DATABASE_ERROR)?;
        for row in rows
            .into_iter()
            .filter(|r| authorized_route(engine, &teams, r))
        {
            recent.push((row.updated_at_ms, json!({
                "id": row.dispatch_id.0.to_string(), "teamId": team.team_circle_id.to_hex(),
                "team": team.name, "sender": row.sender_user_name, "device": row.sender_device_name,
                "time": row.updated_at_ms, "status": row.status.as_str(), "count": row.total_items,
                "accepted": row.accepted_items, "bytes": row.total_bytes,
                "receipt": row.aggregate_blake3.map(hex::encode)
            })));
        }
    }
    recent.sort_unstable_by_key(|r| std::cmp::Reverse(r.0));
    Ok(json!({"history": recent.into_iter().take(200).map(|(_, row)| row).collect::<Vec<_>>() }))
}

// Validate before respond_team_offer consumes the pending offer. The engine
// interprets an empty subset as a decline, which must be a separate choice.
fn decision(
    offer: &TeamArrivalOfferSnapshot,
    args: &Value,
) -> Result<(TeamOfferAction, Option<Vec<Uuid>>), String> {
    match args["action"].as_str() {
        Some("decline") => return Ok((TeamOfferAction::Decline, None)),
        Some("accept") => {}
        _ => return Err("Choose Accept or Decline.".into()),
    }
    let invalid = "Choose items from the current offer.";
    let ids: Vec<Uuid> = serde_json::from_value(args["itemIds"].clone()).map_err(|_| invalid)?;
    let allowed: HashSet<_> = offer.items.iter().map(|i| i.team_item_id).collect();
    let indices: HashSet<_> = offer.items.iter().map(|i| i.item_index).collect();
    if ids.is_empty()
        || ids.len() > allowed.len()
        || allowed.len() != offer.items.len()
        || indices.len() != offer.items.len()
        || ids.iter().collect::<HashSet<_>>().len() != ids.len()
        || ids.iter().any(|id| !allowed.contains(id))
    {
        return Err(invalid.into());
    }
    if ids.len() == allowed.len() {
        Ok((TeamOfferAction::AcceptAll, None))
    } else {
        Ok((TeamOfferAction::AcceptSubset, Some(ids)))
    }
}

fn valid_item(row: &TeamInboxItemRow, dispatch: &TeamDispatchRow) -> bool {
    row.dispatch_id == dispatch.dispatch_id
        && row.team_circle_id == dispatch.team_circle_id
        && row.sender_user_id == dispatch.sender_user_id
        && !row.is_dismissed
        && row.expires_at_ms.is_none_or(|t| t > now_unix_ms())
        && row.payload.team_item_id == row.team_item_id
        && row.primary_type == row.payload.primary_type
        && row.content_hash == row.payload.content_hash
        && row.payload.validate_file_paths().is_ok()
}

fn current_item(
    engine: &UniSyncEngine,
    args: &Value,
) -> Result<(TeamInboxItemRow, TeamDispatchRow), String> {
    let dispatch_id = DispatchId(id(args, "dispatchId")?);
    let item = id(args, "itemId")?;
    let teams = engine.list_team_circles().map_err(|_| DATABASE_ERROR)?;
    let dispatch = current_dispatch(
        engine,
        &teams,
        dispatch_id,
        TeamDispatchStatus::AcceptedVerified,
    )?
    .ok_or(GONE)?;
    if args["teamId"] != dispatch.team_circle_id.to_hex() {
        return Err(GONE.into());
    }
    // The keyed storage lookup includes dismissed and expired rows. Check both here.
    let row = engine
        .storage()
        .get_team_inbox_item(item)
        .map_err(|_| DATABASE_ERROR)?
        .filter(|row| valid_item(row, &dispatch))
        .ok_or(GONE)?;
    Ok((row, dispatch))
}

fn bytes(engine: &UniSyncEngine, rep: &PasteRepresentation) -> Result<Vec<u8>, String> {
    if let Some(blob) = &rep.blob_ref {
        if !blob.file_manifest.is_empty() || blob.total_size_bytes > DEFAULT_MAX_INLINE_BYTES as u64
        {
            return Err("Save to Personal to open this large item.".into());
        }
        // A spilled text representation can have both an inline preview and
        // a full blob. Never substitute that preview for the copied value.
        let data = engine
            .get_team_inbox_blob(&blob.blob_hash)
            .map_err(|_| BLOB_ERROR)?
            .ok_or(BLOB_ERROR)?;
        if data.len() as u64 != blob.total_size_bytes {
            return Err(BLOB_ERROR.into());
        }
        Ok(data)
    } else {
        rep.inline_data
            .as_ref()
            .filter(|v| v.len() <= DEFAULT_MAX_INLINE_BYTES)
            .cloned()
            .ok_or_else(|| "No full representation is available.".into())
    }
}

fn content(engine: &UniSyncEngine, row: &TeamInboxItemRow, copying: bool) -> Result<Value, String> {
    let payload = &row.payload;
    let mut result = json!({"code": payload.is_code_snippet});
    match row.primary_type {
        PasteType::File => {
            let blob = primary(row)
                .and_then(|r| r.blob_ref.as_ref())
                .ok_or(BLOB_ERROR)?;
            let mut names: Vec<&str> = blob
                .file_manifest
                .iter()
                .filter(|e| !e.is_dir)
                .map(|e| e.relative_path.as_str())
                .collect();
            if names.is_empty() {
                names.extend(blob.file_name.as_deref());
            }
            if !names.is_empty() {
                result["text"] = json!(names.join("\n"));
            }
        }
        PasteType::Image => {
            let rep = primary(row).ok_or(BLOB_ERROR)?;
            let blob = rep.blob_ref.as_ref();
            let thumb = blob
                .and_then(|b| b.thumbnail_bytes.as_deref())
                .filter(|v| !v.is_empty() && v.len() <= 32 * 1024);
            if let Some(thumb) = thumb.filter(|_| !copying) {
                result["image"] = json!(STANDARD.encode(thumb));
            } else {
                result["image"] = json!(STANDARD.encode(bytes(engine, rep)?));
            }
            let can_copy =
                blob.is_none_or(|b| b.total_size_bytes <= DEFAULT_MAX_INLINE_BYTES as u64);
            result["canCopy"] = json!(can_copy);
            if !can_copy {
                result["notice"] = json!("Save to Personal to open this full-size image.");
            }
            if !copying {
                result["ocr"] = json!(payload.ocr_text);
            }
        }
        _ => {
            let rep = [
                PasteType::Text,
                PasteType::Url,
                PasteType::Color,
                PasteType::Html,
                PasteType::Rtf,
            ]
            .into_iter()
            .find_map(|kind| payload.representations.iter().find(|r| r.rep_type == kind))
            .ok_or("No text representation is available.")?;
            let text =
                String::from_utf8(bytes(engine, rep)?).map_err(|_| "Couldn’t decode this text.")?;
            // Render HTML and RTF sources as inert text when there is no plain representation.
            result["text"] = json!(text);
            result["code"] = json!(
                payload.is_code_snippet || matches!(rep.rep_type, PasteType::Html | PasteType::Rtf)
            );
        }
    }
    if row.primary_type != PasteType::Image {
        result["canCopy"] = json!(result["text"].as_str().is_some_and(|v| !v.is_empty()));
    }
    Ok(result)
}

fn item_action(engine: &UniSyncEngine, op: &str, args: &Value) -> Result<Value, String> {
    let (row, dispatch) = current_item(engine, args)?;
    let item = row.team_item_id;
    if matches!(op, "promote" | "copy") && args["consent"] != true {
        return Err("Confirm before copying or saving this item.".into());
    }
    if row.marked_sensitive && matches!(op, "view" | "promote" | "copy") && args["reveal"] != true {
        return Err("Inspect this sensitive item first.".into());
    }
    match op {
        "read" => {
            Ok(json!({"changed": engine.mark_team_inbox_read(item).map_err(|_| DATABASE_ERROR)?}))
        }
        "dismiss" => Ok(
            json!({"changed": engine.dismiss_team_inbox_item(item).map_err(|_| DATABASE_ERROR)?}),
        ),
        "view" => {
            let mut result = match content(engine, &row, false) {
                Ok(data) => data,
                Err(message) => {
                    json!({"notice": message, "canCopy": false, "preview": row.title_preview})
                }
            };
            if args["reveal"] == true && row.marked_sensitive {
                result["note"] = json!(dispatch.note);
            }
            result["canPromote"] = json!(personal_available(engine));
            engine
                .mark_team_inbox_read(item)
                .map_err(|_| DATABASE_ERROR)?;
            Ok(result)
        }
        // Image decoding or FileProvider staging can take time. Clients recheck the live
        // route just before publishing without moving a second full image across the bridge.
        "copy" if args["checkOnly"] == true => Ok(json!({"allowed": true})),
        "copy" => content(engine, &row, true),
        "promote" => {
            // Consent is specific to Personal. Never silently reroute a save to Work.
            if !personal_available(engine) {
                return Err(PERSONAL_UNAVAILABLE.into());
            }
            let paste = engine
                .promote_team_item(item, Some(SpaceId::Personal))
                .map_err(|_| "Couldn’t save to Personal.")?;
            let available = row
                .payload
                .representations
                .iter()
                .filter_map(|r| r.blob_ref.as_ref())
                .all(|blob| engine.bundle_available(blob));
            // The promotion is already committed. Report attachment loss without inviting
            // another save or stopping the rest of an explicitly approved batch.
            Ok(
                json!({"pasteId": paste.to_string(), "attachmentAvailable": available,
                "notice": (!available).then_some("Saved the clip, but its attachment is unavailable.")}),
            )
        }
        _ => Err("Unknown Team Inbox action.".into()),
    }
}

pub(crate) async fn handle(
    engine: Arc<UniSyncEngine>,
    op: &str,
    args: Value,
) -> Result<Value, String> {
    if matches!(op, "respond" | "inspectOffer") {
        let dispatch = DispatchId(id(&args, "dispatchId")?);
        let check = engine.clone();
        let offer = tokio::task::spawn_blocking(move || {
            let offer = check
                .list_pending_team_offers()
                .into_iter()
                .find(|o| o.dispatch_id == dispatch)
                .ok_or(OFFER_GONE)?;
            let teams = check.list_team_circles().map_err(|_| DATABASE_ERROR)?;
            if !valid_offer(&check, &teams, &offer)? {
                return Err(OFFER_GONE.to_string());
            }
            Ok(offer)
        })
        .await
        .map_err(|_| DATABASE_ERROR)??;
        if args["teamId"] != offer.team_circle_id.to_hex()
            || args["offeredAt"].as_u64() != Some(offer.offered_at_ms)
            || offer.expires_at_ms.is_some_and(|t| t <= now_unix_ms())
        {
            return Err(OFFER_GONE.into());
        }
        if op == "inspectOffer" {
            return Ok(offer_json(&offer, args["reveal"] == true));
        }
        let (action, selected) = decision(&offer, &args)?;
        engine
            .respond_team_offer(dispatch, action, selected, false)
            .await
            .map_err(|_| OFFER_GONE)?;
        return Ok(json!({"answered": true}));
    }
    let op = op.to_owned();
    tokio::task::spawn_blocking(move || match op.as_str() {
        "list" => {
            let teams = engine.list_team_circles().map_err(|_| DATABASE_ERROR)?;
            let mut offers = Vec::new();
            for offer in engine.list_pending_team_offers() {
                if valid_offer(&engine, &teams, &offer)? {
                    offers.push(offer_json(&offer, false));
                }
            }
            let mut bundles = Vec::new();
            for bundle in engine.list_team_inbox(None).map_err(|_| DATABASE_ERROR)? {
                let Some(dispatch) = current_dispatch(&engine, &teams, bundle.dispatch_id, TeamDispatchStatus::AcceptedVerified)? else {
                    continue;
                };
                if bundle.items.iter().all(|i| valid_item(&i.row, &dispatch)) {
                    // A dismissed or skipped sensitive item must not unmask the dispatch note.
                    let hide_note = bundle.has_sensitive_items || (bundle.note.is_some()
                        && bundle.items.len() < dispatch.total_items as usize
                        && engine.storage().list_dispatch_items(dispatch.dispatch_id)
                            .map(|items| items.len() != dispatch.total_items as usize
                                || items.iter().any(|i| i.sender_overridden_secret))
                            .unwrap_or(true));
                    bundles.push(bundle_json(&bundle, hide_note));
                }
            }
            Ok(json!({"offers": offers, "bundles": bundles, "canPromote": personal_available(&engine)}))
        }
        "history" => history(&engine),
        "read" | "dismiss" | "view" | "copy" | "promote" => item_action(&engine, &op, &args),
        _ => Err("Unknown Team Inbox action.".into()),
    }).await.map_err(|_| "Team Inbox is temporarily unavailable.")?
}

#[cfg(test)]
mod tests {
    use super::*;
    use unisync_core::{CreateTeamCircleParams, EngineConfig, TeamArrivalOfferItem};
    use unisync_protocol::{DeviceId, PlatformKind, TeamCircleId, TeamItemPayload, UserId};

    #[test]
    fn decisions_only_accept_exact_current_items_and_redact_sensitive_offers() {
        let items = (0..2)
            .map(|i| TeamArrivalOfferItem {
                item_index: i,
                team_item_id: Uuid::now_v7(),
                primary_type: PasteType::Text,
                preview_text: format!("sample-{i}"),
                file_name: None,
                total_size_bytes: 8,
                thumbnail_bytes: None,
                marked_sensitive: i == 1,
            })
            .collect();
        let offer = TeamArrivalOfferSnapshot {
            dispatch_id: DispatchId::new(),
            team_circle_id: TeamCircleId([1; 16]),
            team_circle_name: "Fixture".into(),
            team_circle_monogram: "FX".into(),
            sender_user_id: UserId([2; 16]),
            sender_display_name: "Sender".into(),
            sender_initials: "S".into(),
            sender_device_id: DeviceId([3; 16]),
            sender_device_name: "Device".into(),
            note: Some("hidden note".into()),
            offered_at_ms: 1,
            expires_at_ms: None,
            total_bytes: 16,
            items,
            has_sensitive_items: true,
        };
        let first = offer.items[0].team_item_id;
        let second = offer.items[1].team_item_id;
        let hidden = offer_json(&offer, false).to_string();
        assert!(!hidden.contains("sample-1") && !hidden.contains("hidden note"));
        assert_eq!(offer_json(&offer, true)["items"][1]["title"], "sample-1");
        let accept =
            |ids: Vec<Uuid>| decision(&offer, &json!({"action": "accept", "itemIds": ids}));
        assert!(accept(vec![]).is_err());
        assert!(accept(vec![first, first]).is_err());
        assert!(accept(vec![Uuid::now_v7()]).is_err());
        let mut ambiguous = offer.clone();
        ambiguous.items[1].item_index = 0;
        assert!(decision(&ambiguous, &json!({"action":"accept", "itemIds":[first]})).is_err());
        assert_eq!(
            accept(vec![first]).unwrap(),
            (TeamOfferAction::AcceptSubset, Some(vec![first]))
        );
        assert_eq!(
            accept(vec![first, second]).unwrap(),
            (TeamOfferAction::AcceptAll, None)
        );
        assert_eq!(
            decision(&offer, &json!({"action": "decline"})).unwrap(),
            (TeamOfferAction::Decline, None)
        );
    }

    async fn local_engine(tmp: &tempfile::TempDir, name: &str) -> Arc<UniSyncEngine> {
        let mut config =
            EngineConfig::default_for(tmp.path().into(), name.into(), PlatformKind::Headless);
        config.bind_addr = "127.0.0.1:0".parse().unwrap();
        config.enable_mdns = false;
        config.enable_iroh = false;
        config.enable_clipboard_download_worker = false;
        UniSyncEngine::start(config).await.unwrap()
    }

    #[tokio::test]
    async fn loopback_decline_and_selective_accept_read_only_the_delivered_image() {
        use std::time::Duration;
        use unisync_core::{EngineEvent, TeamDispatchPlan, TeamDispatchRoute};
        let sender_dir = tempfile::tempdir().unwrap();
        let receiver_dir = tempfile::tempdir().unwrap();
        let sender = local_engine(&sender_dir, "Sender").await;
        let receiver = local_engine(&receiver_dir, "Receiver").await;
        let team = sender
            .create_team_circle(CreateTeamCircleParams::default())
            .unwrap();
        receiver
            .join_team_circle_room_code(
                team.team_circle_id,
                sender.local_quic_addr(),
                &team.room_code.unwrap(),
            )
            .await
            .unwrap();
        let image = b"\x89PNG\r\n\x1a\nSYNTHETIC_IMAGE".to_vec();
        let picture = sender
            .capture_manual_image(
                image.clone(),
                "image/png".into(),
                Some(1),
                Some(1),
                Some(vec![1, 2, 3]),
                &Default::default(),
            )
            .await
            .unwrap()
            .unwrap();
        let text = sender
            .capture_manual_text(
                "synthetic unselected text".into(),
                None,
                None,
                &Default::default(),
            )
            .await
            .unwrap()
            .unwrap();
        let mut events = receiver.subscribe();
        let call = |op: &'static str, args| handle(receiver.clone(), op, args);
        for action in ["decline", "accept", "revoked"] {
            let receipt = sender
                .dispatch_team_batch(TeamDispatchPlan {
                    team_circle_id: team.team_circle_id,
                    ttl_secs: 600,
                    routes: vec![TeamDispatchRoute {
                        recipient_user_id: receiver.user_identity().user_id,
                        recipient_device_ids: vec![receiver.device_id()],
                        item_ids: vec![picture.id, text.id],
                        note: None,
                        overridden_secret_item_ids: Vec::new(),
                    }],
                })
                .await
                .unwrap();
            let dispatch = receipt.device_receipts[0].dispatch_id;
            tokio::time::timeout(Duration::from_secs(10), async {
                loop {
                    if let EngineEvent::TeamOfferArrived(offer) = events.recv().await.unwrap() {
                        if offer.dispatch_id == dispatch {
                            break;
                        }
                    }
                }
            })
            .await
            .unwrap();
            let pending = call("list", json!({})).await.unwrap();
            let offered = &pending["offers"][0];
            assert_eq!(offered["items"][0]["kind"], "Image");
            let image_id = &offered["items"][0]["id"];
            let args = json!({"dispatchId": dispatch.0, "teamId": offered["teamId"], "itemId": image_id, "consent": true});
            let mut response = json!({"dispatchId": dispatch.0, "teamId": offered["teamId"],
                "offeredAt": offered["time"], "reveal": true, "action": "accept", "itemIds": [image_id]});
            assert!(call("inspectOffer", response.clone()).await.is_ok());
            if action == "revoked" {
                receiver
                    .storage()
                    .wipe_team_circle_credentials(
                        team.team_circle_id,
                        TeamCircleStatus::Revoked,
                        now_unix_ms(),
                    )
                    .unwrap();
                let hidden = call("list", json!({})).await.unwrap();
                assert_eq!(hidden["offers"], json!([]));
                assert_eq!(hidden["bundles"], json!([]));
                assert!(call("inspectOffer", response.clone()).await.is_err());
                assert!(call("respond", response).await.is_err());
                continue;
            }
            response["offeredAt"] = json!(0);
            assert!(call("respond", response.clone()).await.is_err());
            response["offeredAt"] = offered["time"].clone();
            assert!(call("copy", args.clone()).await.is_err());
            response["itemIds"] = json!([]);
            assert!(call("respond", response.clone()).await.is_err());
            response["action"] = json!(action);
            response["itemIds"] = json!([image_id]);
            call("respond", response.clone()).await.unwrap();
            assert!(call("respond", response).await.is_err());
            if action == "decline" {
                assert_eq!(
                    call("history", json!({})).await.unwrap()["history"][0]["status"],
                    "declined"
                );
                assert!(call("view", args).await.is_err());
                continue;
            }
            // Responding may refresh badges before delivery is complete.
            tokio::time::timeout(Duration::from_secs(10), async {
                while !receiver
                    .list_team_inbox(None)
                    .unwrap()
                    .iter()
                    .any(|b| b.dispatch_id == dispatch)
                {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            })
            .await
            .unwrap();
            let list = call("list", json!({})).await.unwrap();
            assert_eq!(list["bundles"][0]["items"].as_array().unwrap().len(), 1);
            assert_eq!(
                call("view", args.clone()).await.unwrap()["image"],
                STANDARD.encode([1, 2, 3])
            );
            assert_eq!(
                call("copy", args.clone()).await.unwrap()["image"],
                STANDARD.encode(&image)
            );
            assert!(call(
                "copy",
                json!({"dispatchId":dispatch.0,"teamId":offered["teamId"],"itemId":offered["items"][1]["id"],"consent":true})
            )
            .await
            .is_err());
            let hash = picture.representations[0]
                .blob_ref
                .as_ref()
                .unwrap()
                .blob_hash;
            assert!(!receiver.blob_store().has_blob(&hash));
            call("promote", args).await.unwrap();
            assert_eq!(receiver.blob_store().get_bytes(&hash).unwrap(), image);
        }
        receiver.shutdown();
        sender.shutdown();
    }

    #[tokio::test]
    async fn isolated_until_explicit_promotion_and_inaccessible_after_dismissal() {
        let tmp = tempfile::tempdir().unwrap();
        let engine = local_engine(&tmp, "Fixture").await;
        let team = engine
            .create_team_circle(CreateTeamCircleParams::default())
            .unwrap();
        let sender_dir = tempfile::tempdir().unwrap();
        let sender = local_engine(&sender_dir, "Member").await;
        sender
            .join_team_circle_room_code(
                team.team_circle_id,
                engine.local_quic_addr(),
                team.room_code.as_ref().unwrap(),
            )
            .await
            .unwrap();
        let sender_user = sender.user_identity().user_id;
        let now = now_unix_ms();
        let dispatch = DispatchId::new();
        let item = Uuid::now_v7();
        let text = "synthetic full value";
        let size = text.len() as u64;
        let storage = engine.storage();
        storage
            .insert_team_dispatch(&TeamDispatchRow {
                dispatch_id: dispatch,
                batch_id: None,
                team_circle_id: team.team_circle_id,
                direction: TeamDispatchDirection::Incoming,
                sender_user_id: sender_user,
                sender_user_name: "Sender".into(),
                sender_device_id: sender.device_id(),
                sender_device_name: "Test".into(),
                recipient_user_id: engine.user_identity().user_id,
                recipient_user_name: "Fixture".into(),
                recipient_device_id: engine.device_id(),
                recipient_device_name: "Receiver".into(),
                status: TeamDispatchStatus::AcceptedVerified,
                note: Some("synthetic hidden note".into()),
                total_items: 1,
                accepted_items: 1,
                total_bytes: size,
                transferred_bytes: size,
                aggregate_blake3: None,
                error_reason: None,
                expires_at_ms: None,
                created_at_ms: now,
                updated_at_ms: now,
            })
            .unwrap();
        let mut row = TeamInboxItemRow {
            team_item_id: item,
            dispatch_id: dispatch,
            team_circle_id: team.team_circle_id,
            sender_user_id: sender_user,
            sender_user_name: "Sender".into(),
            sender_device_name: "Test".into(),
            primary_type: PasteType::Text,
            title_preview: "synthetic preview".into(),
            content_hash: [4; 32],
            total_size_bytes: size,
            marked_sensitive: true,
            is_read: false,
            is_dismissed: false,
            promoted_paste_id: None,
            saved_file_dir: None,
            expires_at_ms: None,
            received_at_ms: now,
            payload: TeamItemPayload {
                item_index: 0,
                team_item_id: item,
                primary_type: PasteType::Text,
                content_hash: [4; 32],
                representations: vec![PasteRepresentation {
                    rep_type: PasteType::Text,
                    mime_type: "text/plain".into(),
                    inline_data: Some(text.as_bytes().to_vec()),
                    blob_ref: None,
                    size_bytes: size,
                }],
                is_code_snippet: false,
                code_language: None,
                color_info: None,
                ocr_text: None,
                total_size_bytes: size,
            },
        };
        storage.insert_team_inbox_item(&row, &team.name).unwrap();
        let call = |op: &'static str, args| handle(engine.clone(), op, args);
        let list = call("list", json!({})).await.unwrap();
        assert!(!list.to_string().contains("synthetic"));
        assert_eq!(list["bundles"][0]["items"][0]["read"], false);
        let mut args = json!({"dispatchId": dispatch.0, "teamId":team.team_circle_id.to_hex(), "itemId": item});
        assert!(call("view", args.clone()).await.is_err());
        assert!(call("blob", json!({"hash":"arbitrary"})).await.is_err());
        args["reveal"] = json!(true);
        let revealed = call("view", args.clone()).await.unwrap();
        assert_eq!(revealed["text"], text);
        assert_eq!(revealed["note"], "synthetic hidden note");
        assert_eq!(call("read", args.clone()).await.unwrap()["changed"], false);
        for op in ["copy", "promote"] {
            assert!(call(op, args.clone()).await.is_err());
        }
        args["consent"] = json!(true);
        assert_eq!(call("copy", args.clone()).await.unwrap()["text"], text);
        assert!(storage
            .search_items(&Default::default())
            .unwrap()
            .is_empty());
        engine.set_work_safe(true).unwrap();
        assert_eq!(call("list", json!({})).await.unwrap()["canPromote"], false);
        assert!(call("promote", args.clone()).await.is_err());
        engine.set_work_safe(false).unwrap();
        engine.set_active_space_scope(SpaceScope::Work).unwrap();
        assert!(call("promote", args.clone()).await.is_err());
        assert!(storage
            .get_team_inbox_item(item)
            .unwrap()
            .unwrap()
            .promoted_paste_id
            .is_none());
        engine.set_active_space_scope(SpaceScope::Personal).unwrap();
        assert_eq!(call("list", json!({})).await.unwrap()["canPromote"], true);
        let saved = call("promote", args.clone()).await.unwrap();
        assert_eq!(saved["attachmentAvailable"], true);
        assert_eq!(call("promote", args.clone()).await.unwrap(), saved);
        let paste = id(&saved, "pasteId").unwrap();
        assert_eq!(
            storage.get_item_space(paste).unwrap(),
            Some((SpaceId::Personal, false))
        );
        call("dismiss", args.clone()).await.unwrap();
        for op in ["view", "copy", "promote"] {
            assert!(call(op, args.clone()).await.is_err());
        }
        let past = call("history", json!({})).await.unwrap();
        assert_eq!(past["history"][0]["status"], "accepted_verified");
        assert!(!past.to_string().contains("synthetic"));
        row.team_item_id = Uuid::now_v7();
        row.payload.team_item_id = row.team_item_id;
        row.expires_at_ms = Some(now - 1);
        storage.insert_team_inbox_item(&row, &team.name).unwrap();
        args["itemId"] = json!(row.team_item_id);
        assert!(call("copy", args.clone()).await.is_err());
        row.team_item_id = Uuid::now_v7();
        row.payload.team_item_id = row.team_item_id;
        row.expires_at_ms = None;
        row.content_hash = [5; 32];
        row.payload.content_hash = row.content_hash;
        row.payload.representations[0].blob_ref = Some(unisync_protocol::BlobRef {
            blob_hash: [6; 32],
            total_size_bytes: size,
            file_name: None,
            image_width: None,
            image_height: None,
            thumbnail_bytes: None,
            file_manifest: Vec::new(),
        });
        storage.insert_team_inbox_item(&row, &team.name).unwrap();
        args["itemId"] = json!(row.team_item_id);
        let mut check_copy = args.clone();
        check_copy["checkOnly"] = json!(true);
        assert_eq!(
            call("copy", check_copy.clone()).await.unwrap(),
            json!({"allowed": true})
        );
        let incomplete = call("promote", args.clone()).await.unwrap();
        assert_eq!(incomplete["attachmentAvailable"], false);
        assert!(incomplete["notice"].is_string());
        assert!(id(&incomplete, "pasteId").is_ok());
        engine
            .revoke_team_member(team.team_circle_id, sender_user, None, None)
            .await
            .unwrap();
        assert_eq!(call("list", json!({})).await.unwrap()["bundles"], json!([]));
        assert_eq!(
            call("history", json!({})).await.unwrap()["history"],
            json!([])
        );
        assert!(call("copy", check_copy).await.is_err());
        for op in ["view", "copy", "promote", "read", "dismiss"] {
            assert!(call(op, args.clone()).await.is_err());
        }
        engine
            .leave_team_circle(team.team_circle_id, true)
            .await
            .unwrap();
        assert!(storage
            .get_team_inbox_item(row.team_item_id)
            .unwrap()
            .unwrap()
            .promoted_paste_id
            .is_some());
        assert!(call("view", args).await.is_err());
        sender.shutdown();
        engine.shutdown();
    }
}
