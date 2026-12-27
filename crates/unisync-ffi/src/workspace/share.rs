//! A Share extension can finish its own new capture even when routing puts
//! it outside the current filter. These tickets cannot be used to read clips.
use serde_json::{json, Value};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};
use unisync_core::UniSyncEngine;
use unisync_protocol::{PasteRecord, SpaceId};
use uuid::Uuid;

const UNAVAILABLE: &str = "Share capture is unavailable";
const TTL: Duration = Duration::from_secs(120);

struct Capture {
    owner: Weak<UniSyncEngine>,
    id: Uuid,
    ticket: Uuid,
    hash: [u8; 32],
    issued: Instant,
    tagged: bool,
}

static CAPTURES: Mutex<Vec<Capture>> = Mutex::new(Vec::new());

fn capture_tickets() -> std::sync::MutexGuard<'static, Vec<Capture>> {
    CAPTURES.lock().unwrap_or_else(|poisoned| {
        // Invalidate possibly half-updated tickets before accepting new captures.
        let mut tickets = poisoned.into_inner();
        tickets.clear();
        CAPTURES.clear_poison();
        tickets
    })
}

pub(crate) fn issue(engine: &Arc<UniSyncEngine>, rec: &PasteRecord) -> Uuid {
    let ticket = Uuid::new_v4();
    let mut captures = capture_tickets();
    captures.retain(|c| c.issued.elapsed() < TTL && c.owner.strong_count() > 0 && c.id != rec.id);
    if captures.len() >= 512 {
        captures.remove(0);
    }
    captures.push(Capture {
        owner: Arc::downgrade(engine),
        id: rec.id,
        ticket,
        hash: rec.content_hash,
        issued: Instant::now(),
        tagged: false,
    });
    ticket
}

pub(super) async fn handle(
    engine: Arc<UniSyncEngine>,
    op: &str,
    args: Value,
) -> Result<Value, String> {
    let parse = |field: &str| {
        args[field]
            .as_str()
            .and_then(|s| Uuid::parse_str(s).ok())
            .ok_or(UNAVAILABLE)
    };
    let id = parse("item_id")?;
    // A ticket permits finishing a capture, never reading hidden clipboard content.
    if op == "metadata" {
        crate::workspace::require_visible(&engine, id)?;
        let description = engine
            .storage()
            .clipboard_description(id)
            .map_err(|_| UNAVAILABLE)?;
        return Ok(json!({ "description": description }));
    }
    let ticket = parse("ticket")?;
    let hash = {
        let mut captures = capture_tickets();
        let capture = captures
            .iter_mut()
            .find(|c| {
                c.ticket == ticket
                    && c.id == id
                    && c.issued.elapsed() < TTL
                    && c.owner.ptr_eq(&Arc::downgrade(&engine))
            })
            .ok_or(UNAVAILABLE)?;
        if op == "tag" && capture.tagged {
            return Err(UNAVAILABLE.into());
        }
        capture.hash
    };
    let storage = engine.storage();
    let space = engine
        .get_item_space_info(id)
        .map_err(|_| UNAVAILABLE)?
        .space_id;
    if !storage
        .is_clipboard_item_visible(id)
        .map_err(|_| UNAVAILABLE)?
        || (engine.get_spaces_state().work_safe && space != SpaceId::Work)
        || storage
            .get_item(id)
            .map_err(|_| UNAVAILABLE)?
            .is_none_or(|r| r.content_hash != hash)
    {
        return Err(UNAVAILABLE.into());
    }
    match op {
        "setMetadata" => {
            let description = match args.get("description") {
                Some(Value::String(text)) if text.len() <= 4096 => {
                    Some(text.trim()).filter(|s| !s.is_empty())
                }
                Some(Value::Null) => None,
                _ => return Err("Invalid clipboard description".into()),
            };
            let updated = storage
                .set_clipboard_description(id, hash, description)
                .map_err(|_| UNAVAILABLE)?;
            Ok(json!({ "updated": updated }))
        }
        "tag" => {
            let tags: Vec<String> =
                serde_json::from_value(args["tags"].clone()).map_err(|_| UNAVAILABLE)?;
            // Claim the ticket's one tag write, and give it back if the write fails.
            let claim = |tagged: bool| {
                let mut captures = capture_tickets();
                let capture = captures.iter_mut().find(|c| c.ticket == ticket && c.id == id);
                capture.map(|c| std::mem::replace(&mut c.tagged, tagged))
            };
            if claim(true) != Some(false) {
                return Err(UNAVAILABLE.into());
            }
            let Ok(changed) = engine.set_tags(id, tags).await else {
                claim(false);
                return Err(UNAVAILABLE.into());
            };
            Ok(json!({ "updated": changed }))
        }
        "delivery" => {
            let (eligible, _) = engine
                .clipboard_delivery_audience(id)
                .map_err(|_| UNAVAILABLE)?;
            let acks = engine
                .clipboard_delivery_acks(id)
                .map_err(|_| UNAVAILABLE)?;
            let confirmed: Vec<_> = acks
                .iter()
                .filter(|peer| eligible.contains(peer))
                .map(|peer| peer.to_hex())
                .collect();
            Ok(json!({ "acknowledged_device_ids": confirmed }))
        }
        _ => Err(UNAVAILABLE.into()),
    }
}
