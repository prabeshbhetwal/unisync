//! Shared, allowlisted mobile workspace operations. Never log arguments: these include
//! join credentials, backup passphrases, and locally configured mail credentials.
use serde_json::{json, Value};
use std::sync::Arc;
use unisync_core::UniSyncEngine;
use unisync_protocol::{DeviceId, SpaceId};
use uuid::Uuid;
mod backup;
pub(crate) mod controls;
mod dispatch;
mod inbox;
mod mail;
mod remote_control;
pub(crate) mod share;
mod shelf;
mod spaces;
mod stack;
mod teams;

pub(crate) fn scope(engine: &UniSyncEngine) -> Option<SpaceId> {
    let spaces = engine.get_spaces_state();
    if !spaces.enabled {
        None
    } else if spaces.work_safe {
        Some(SpaceId::Work)
    } else {
        spaces.active_scope.to_space_id()
    }
}

pub(crate) fn require_visible(engine: &UniSyncEngine, id: Uuid) -> Result<(), String> {
    if engine
        .storage()
        .is_clipboard_item_visible(id)
        .unwrap_or(false)
        && engine.item_in_active_space(id).unwrap_or(false)
    {
        Ok(())
    } else {
        Err("Item unavailable in the current Space".into())
    }
}

/// Inline bytes alongside a blob are a search preview. Never paste them on a failed read.
pub(crate) async fn load_clip_text(
    engine: &Arc<UniSyncEngine>,
    record: &mut unisync_protocol::PasteRecord,
    include_rtf: bool,
) -> Result<(), String> {
    use unisync_protocol::PasteType::*;
    for rep in &mut record.representations {
        let required = matches!(rep.rep_type, Text | Url | Color);
        if !required && rep.rep_type != Html && !(include_rtf && rep.rep_type == Rtf) {
            continue;
        }
        let Some(blob) = &rep.blob_ref else { continue };
        rep.inline_data = None;
        if blob.total_size_bytes > unisync_protocol::DEFAULT_MAX_INLINE_BYTES as u64 {
            if required {
                return Err("This clip is too large to copy as text. Save it as a file instead.".into());
            }
            continue;
        }
        match engine.load_representation_bytes(record.id, rep, Some(record.origin_device_id)).await {
            Ok(bytes) => rep.inline_data = Some(bytes),
            Err(_) if required => return Err("This clip could not be downloaded. Check the source device and try again.".into()),
            Err(_) => {}
        }
    }
    require_visible(engine, record.id)
}

fn item_id(engine: &UniSyncEngine, args: &Value) -> Result<Uuid, String> {
    let id = args["item_id"]
        .as_str()
        .and_then(|s| Uuid::parse_str(s).ok())
        .ok_or("Invalid item ID")?;
    require_visible(engine, id)?;
    Ok(id)
}

pub(crate) async fn request(
    engine: Arc<UniSyncEngine>,
    operation: String,
    args: Value,
) -> Result<Value, String> {
    let (feature, op) = operation
        .split_once('.')
        .ok_or("Invalid workspace operation")?;
    // Both settings screens update the same policy. Keep validation and a
    // change together so e.g. disabling Spaces cannot race enabling Work Safe.
    static SPACE_WRITES: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _change = if (feature == "spaces" && !matches!(op, "state" | "item"))
        || (feature == "shelf" && matches!(op.trim(), "spaces.set" | "clip.action"))
    {
        Some(SPACE_WRITES.lock().await)
    } else {
        None
    };
    match feature {
        "controls" => controls::handle(engine, op, args).await,
        "remote" => remote_control::handle(engine, op, args).await,
        "share" => share::handle(engine, op, args).await,
        "shelf" => shelf::handle(engine, op, args).await,
        "teams" => teams::handle(engine, op, args).await,
        "inbox" => inbox::handle(engine, op, args).await,
        "dispatch" => dispatch::handle(engine, op, args).await,
        "spaces" => spaces::handle(engine, op, args).await,
        "stack" => stack::handle(engine, op, args).await,
        "backup" => backup::handle(engine, op, args).await,
        "mail" => mail::handle(engine, op, args).await,
        "workspace" => match op {
            "linkPreviews" => {
                let enabled = args["enabled"]
                    .as_bool()
                    .ok_or("Expected a link preview preference")?;
                engine.set_url_previews_enabled(enabled);
                Ok(json!({ "enabled": enabled }))
            }
            "summary" => {
                let spaces = engine.get_spaces_state();
                let unread = engine
                    .unread_team_deliveries()
                    .map_err(|_| "Could not load the Team Inbox")?;
                Ok(json!({
                    "scope": scope(&engine).map(|s| s.as_str()).unwrap_or("both"),
                    "spaces": spaces.enabled,
                    "work_safe": spaces.enabled && spaces.work_safe,
                    "work_only": engine.local_allowed_spaces() & unisync_protocol::SPACE_MASK_PERSONAL == 0,
                    "unread": unread,
                    "offers": engine.list_pending_team_offers().len(),
                    "requests": engine.pending_team_nearby_joins().iter().filter(|join| join.incoming).count(),
                }))
            }
            "imageFiles" => {
                let id = item_id(&engine, &args)?;
                let offset = args["offset"].as_u64().and_then(|v| usize::try_from(v).ok())
                    .ok_or("Invalid image offset")?;
                tokio::task::spawn_blocking(move || {
                    let (record, _) = engine.storage().visible_item(id)
                        .map_err(|e| e.to_string())?.ok_or("Clip unavailable")?;
                    let page = engine.file_image_page(&record, offset, 12)?;
                    require_visible(&engine, id)?;
                    Ok(json!(page))
                }).await.map_err(|e| e.to_string())?
            }
            "visible" => {
                item_id(&engine, &args)?;
                Ok(json!({ "visible": true }))
            }
            "sync" => {
                let item = item_id(&engine, &args)?;
                let peer =
                    DeviceId::from_hex(args["device_id"].as_str().ok_or("Missing device ID")?)
                        .map_err(|_| "Invalid device ID")?;
                // Companion text must follow the exact outgoing offer. It can
                // be declined or cancelled while an earlier clip is syncing.
                if let Some(value) = args.get("transfer_id") {
                    let id = value.as_str().and_then(|s| Uuid::parse_str(s).ok())
                        .ok_or("Invalid transfer ID")?;
                    if !engine.get_transfer(id).is_some_and(|t| {
                        use unisync_core::{TransferDirection, TransferStatus};
                        t.peer_device_id == peer && t.direction == TransferDirection::Outgoing
                            && matches!(t.status, TransferStatus::Offered | TransferStatus::Transferring | TransferStatus::Completed)
                    }) {
                        return Err("The file transfer is no longer available for this device.".into());
                    }
                }
                let acknowledged = engine
                    .sync_clip_to_peer(item, peer)
                    .await
                    .map_err(|e| e.to_string())?;
                Ok(json!({ "acknowledged": acknowledged }))
            }
            _ => Err("Unknown workspace operation".into()),
        },
        _ => Err("Unknown workspace feature".into()),
    }
}
