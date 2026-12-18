//! Shared, allowlisted mobile workspace operations. Never log arguments: these include
//! join credentials, backup passphrases, and locally configured mail credentials.
use serde_json::{json, Value};
use std::sync::Arc;
use unisync_core::UniSyncEngine;
use unisync_protocol::{DeviceId, SpaceId};
use uuid::Uuid;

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
    match feature {
        "workspace" => match op {
            "summary" => {
                let spaces = engine.get_spaces_state();
                let inbox = engine
                    .list_team_inbox(None)
                    .map_err(|_| "Could not load the Team Inbox")?;
                Ok(json!({
                    "scope": scope(&engine).map(|s| s.as_str()).unwrap_or("both"),
                    "spaces": spaces.enabled,
                    "work_safe": spaces.enabled && spaces.work_safe,
                    "unread": inbox.iter().filter(|bundle| bundle.unread).count(),
                    "offers": engine.list_pending_team_offers().len(),
                    "requests": engine.pending_team_nearby_joins().iter().filter(|join| join.incoming).count(),
                }))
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
