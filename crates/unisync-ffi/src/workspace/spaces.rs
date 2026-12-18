//! Mobile controls for the same local Spaces state and routing engine as desktop.
use crate::workspace::require_visible;
use serde::de::DeserializeOwned;
use serde_json::{json, Value};
use std::sync::Arc;
use unisync_core::{
    resolve_capture_space, CaptureContext, DeviceSpaceRole, SpaceRoutingRule, SpaceRuleMatchKind,
    SpaceScope, UniSyncEngine, DEFAULT_BRIDGE_TTL_MS,
};
use unisync_protocol::{DeviceId, SpaceId};
use uuid::Uuid;

fn field<T: DeserializeOwned>(args: &Value, name: &str) -> Result<T, String> {
    T::deserialize(&args[name]).map_err(|_| format!("Invalid or missing {name}."))
}

fn snapshot(engine: &UniSyncEngine) -> Result<Value, String> {
    let state = engine.get_spaces_state();
    let local = engine.device_id();
    // Shelf tabs omit devices outside the active scope, including some that
    // the user may need to reassign. Use the full active Personal Circle.
    let mut members = engine.active_members();
    if !members.iter().any(|m| m.device_id == local) {
        members.push(engine.local_profile());
    }
    members.sort_by_key(|m| {
        (
            m.device_id != local,
            m.device_name.to_lowercase(),
            m.device_id,
        )
    });
    let devices = members
        .into_iter()
        .map(|member| {
            let id = member.device_id.to_hex();
            let role = state
                .device_roles
                .get(&id)
                .copied()
                .unwrap_or_else(|| DeviceSpaceRole::from_mask(member.allowed_spaces));
            json!({
                "id": id, "name": member.device_name, "is_self": member.device_id == local,
                "platform": member.platform.display_name(),
                "role": role, "allowed_spaces": member.allowed_spaces,
            })
        })
        .collect::<Vec<_>>();
    let mut result = serde_json::to_value(state).map_err(|_| "Could not read Spaces.")?;
    result["devices"] = Value::Array(devices);
    Ok(result)
}

// Validate against the actual router at the start of the interval. This
// accepts its weekday lists, aliases and overnight ranges without duplicating
// its grammar or saving a schedule that can never fire.
fn valid_schedule(rule: &SpaceRoutingRule) -> bool {
    let Some(start) = rule
        .pattern
        .split_whitespace()
        .next_back()
        .and_then(|times| times.split_once('-'))
        .and_then(|(start, _)| start.split_once(':'))
        .and_then(|(h, m)| {
            h.parse::<u16>()
                .ok()?
                .checked_mul(60)?
                .checked_add(m.parse().ok()?)
        })
    else {
        return false;
    };
    let mut probe = rule.clone();
    probe.enabled = true;
    (0..7).any(|day| {
        let ctx = CaptureContext {
            local_weekday: Some(day),
            local_minute_of_day: Some(start),
            ..Default::default()
        };
        resolve_capture_space(&ctx, std::slice::from_ref(&probe))
            .matched_rule_id
            .is_some()
    })
}

fn parse_rule(mut args: Value) -> Result<SpaceRoutingRule, String> {
    if args.is_object() && args.get("rule_id").is_none() {
        args["rule_id"] = json!(Uuid::new_v4());
    }
    let mut rule: SpaceRoutingRule = serde_json::from_value(args)
        .map_err(|_| "Choose a rule type, destination and numeric priority.")?;
    rule.pattern = rule.pattern.trim().to_string();
    if rule.rule_id.trim().is_empty()
        || rule.pattern.is_empty()
        || rule.pattern.contains(char::is_control)
    {
        return Err("Enter a pattern on one line.".into());
    }
    if rule.match_kind == SpaceRuleMatchKind::Schedule && !valid_schedule(&rule) {
        return Err("Use a UTC range such as mon-fri 09:00-17:30 or 22:00-06:00.".into());
    }
    Ok(rule)
}

async fn item_action(engine: &Arc<UniSyncEngine>, op: &str, args: &Value) -> Result<Value, String> {
    let id: Uuid = field(args, "item_id")?;
    require_visible(engine, id)?;
    let mut info = engine
        .get_item_space_info(id)
        .map_err(|_| "Could not read the clip's space.")?;
    if op != "item" {
        let state = engine.get_spaces_state();
        if !state.enabled || state.work_safe {
            return Err("Moving or bridging requires Spaces on and Work Safe off.".into());
        }
        let target: SpaceId = field(args, "target_space")?;
        if info.space_id == target {
            return Err("This clip is already in that space.".into());
        }
        // A received bridge has no local grant. It may not be forwarded or
        // converted to a permanent copy via a move.
        if info.is_bridged && info.bridged_expires_at_ms.is_none() {
            return Err("This temporary copy cannot be moved or bridged.".into());
        }
        if op == "move" {
            if !engine
                .set_clip_space(id, target)
                .await
                .map_err(|_| "Could not move the clip.")?
            {
                return Err("This clip is no longer available.".into());
            }
        } else {
            engine
                .bridge_clip_once(id, target, DEFAULT_BRIDGE_TTL_MS / 1000)
                .await
                .map_err(|_| "Could not bridge the clip.")?;
        }
        info = engine
            .get_item_space_info(id)
            .map_err(|_| "Could not refresh the clip's space.")?;
    }
    // The detail read needs no device names, rule patterns or clipboard data.
    let mut result = if op == "item" {
        let state = engine.get_spaces_state();
        json!({"enabled": state.enabled, "work_safe": state.work_safe})
    } else {
        snapshot(engine)?
    };
    result["item_id"] = json!(id);
    result["space_id"] = json!(info.space_id);
    result["is_bridged"] = json!(info.is_bridged);
    result["bridged_expires_at_ms"] = json!(info.bridged_expires_at_ms);
    Ok(result)
}

pub(crate) async fn handle(
    engine: Arc<UniSyncEngine>,
    op: &str,
    args: Value,
) -> Result<Value, String> {
    match op {
        "state" => return snapshot(&engine),
        "enabled" => engine.set_spaces_enabled(field(&args, "enabled")?),
        "scope" => {
            let scope: SpaceScope = field(&args, "scope")?;
            if engine.get_spaces_state().work_safe && scope != SpaceScope::Work {
                return Err("Turn off Work Safe to show Personal clips.".into());
            }
            engine.set_active_space_scope(scope)
        }
        "work_safe" => engine.set_work_safe(field(&args, "enabled")?),
        "auto_detect" => engine.update_spaces_preferences(Some(field(&args, "enabled")?), None),
        "role" => {
            let id = DeviceId::from_hex(&field::<String>(&args, "device_id")?)
                .map_err(|_| "Invalid device ID.")?;
            if id != engine.device_id()
                && !engine.active_members().iter().any(|m| m.device_id == id)
            {
                return Err("This device is no longer in your Circle.".into());
            }
            engine
                .set_device_space_role(id, field(&args, "role")?)
                .await
        }
        "save_rule" => engine.upsert_space_routing_rule(parse_rule(args)?),
        "delete_rule" => engine.delete_space_routing_rule(&field::<String>(&args, "rule_id")?),
        "item" | "move" | "bridge" => return item_action(&engine, op, &args).await,
        _ => return Err("Unknown Spaces action.".into()),
    }
    .map_err(|err| err.to_string())?;

    // Read back the merged roles. Engine mutation results contain local
    // overrides only, while get_spaces_state also includes signed defaults.
    snapshot(&engine)
}

#[cfg(test)]
mod tests {
    use super::*;
    use unisync_core::{ClipboardProbe, EngineConfig};
    use unisync_protocol::PlatformKind;

    fn rule(kind: &str, pattern: &str) -> Value {
        json!({"match_kind":kind, "pattern":pattern, "target_space":"work", "priority":10, "enabled":true})
    }

    #[test]
    fn accepts_desktop_rules_and_rejects_bad_input() {
        for kind in [
            "app_id",
            "domain",
            "browser_profile",
            "wifi_ssid",
            "os_focus",
        ] {
            let r = parse_rule(rule(kind, " sample ")).unwrap();
            assert_eq!(r.pattern, "sample");
            assert_eq!(r.match_kind.as_str(), kind);
            assert!(Uuid::parse_str(&r.rule_id).is_ok());
        }
        for pattern in ["mon-fri 09:00-17:30", "22:00-06:00", "sat,sun 00:00-24:00"] {
            assert!(parse_rule(rule("schedule", pattern)).is_ok());
        }
        for pattern in ["", "09:00", "day 09:00-18:00", "08:00-08:00", "25:00-30:00"] {
            assert!(parse_rule(rule("schedule", pattern)).is_err());
        }
        assert!(parse_rule(rule("app_id", "   ")).is_err());
        assert!(parse_rule(rule("unknown", "sample")).is_err());
        let mut invalid = rule("domain", "example.test");
        invalid["target_space"] = json!("both");
        assert!(parse_rule(invalid).is_err());
    }

    #[tokio::test]
    async fn mobile_rules_scope_and_item_overrides_use_the_engine() {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg =
            EngineConfig::default_for(dir.path().into(), "Fixture".into(), PlatformKind::Android);
        cfg.bind_addr = ([127, 0, 0, 1], 0).into();
        cfg.enable_mdns = false;
        cfg.enable_iroh = false;
        cfg.enable_clipboard_download_worker = false;
        let engine = UniSyncEngine::start(cfg).await.unwrap();
        let call = |op: &'static str, args: Value| handle(engine.clone(), op, args);
        let initial = call("state", json!({})).await.unwrap();
        assert_eq!(initial["active_scope"], "both");
        assert_eq!(initial["devices"][0]["is_self"], true);
        assert!(call("enabled", json!({"enabled":"true"})).await.is_err());
        assert!(
            call("role", json!({"device_id":"00".repeat(16), "role":"work"}))
                .await
                .is_err()
        );
        call("enabled", json!({"enabled":true})).await.unwrap();
        let device = engine.device_id().to_hex();
        for role in ["work", "dual"] {
            let state = call("role", json!({"device_id":device, "role":role}))
                .await
                .unwrap();
            assert_eq!(state["device_roles"][&device], role);
        }
        let saved = call("save_rule", rule("app_id", "Fixture*")).await.unwrap();
        let mut edit = saved["routing_rules"][0].clone();
        let probe = ClipboardProbe {
            source_app_name: Some("Fixture App".into()),
            ..Default::default()
        };
        let clip = engine
            .capture_manual_text("Synthetic sample".into(), None, None, &probe)
            .await
            .unwrap()
            .unwrap();
        let item = json!({"item_id":clip.id});
        assert_eq!(
            call("item", item.clone()).await.unwrap()["space_id"],
            "work"
        );
        let to_personal = json!({"item_id":clip.id,"target_space":"personal"});
        let to_work = json!({"item_id":clip.id,"target_space":"work"});
        assert!(call("bridge", to_work.clone()).await.is_err());
        assert_eq!(
            call("move", to_personal.clone()).await.unwrap()["space_id"],
            "personal"
        );
        let grant = call("bridge", to_work.clone()).await.unwrap();
        assert_eq!(grant["is_bridged"], true);
        assert_eq!(grant["space_id"], "personal");
        assert!(grant["bridged_expires_at_ms"].is_u64());

        let locked = call("work_safe", json!({"enabled":true})).await.unwrap();
        assert_eq!(locked["active_scope"], "work");
        assert!(call("scope", json!({"scope":"both"})).await.is_err());
        assert!(call("item", item.clone()).await.is_err());
        assert!(call("move", to_work.clone()).await.is_err());
        call("work_safe", json!({"enabled":false})).await.unwrap();
        call("scope", json!({"scope":"both"})).await.unwrap();
        assert_eq!(call("move", to_work).await.unwrap()["is_bridged"], false);
        call("work_safe", json!({"enabled":true})).await.unwrap();
        assert!(call("bridge", to_personal.clone()).await.is_err());
        assert!(call("move", to_personal).await.is_err());
        engine.delete_item(clip.id, true).await.unwrap();
        assert!(call("item", item).await.is_err());

        edit["enabled"] = json!(false);
        let updated = call("save_rule", edit.clone()).await.unwrap();
        assert_eq!(updated["routing_rules"].as_array().unwrap().len(), 1);
        assert_eq!(updated["routing_rules"][0]["enabled"], false);
        let removed = call("delete_rule", json!({"rule_id":edit["rule_id"]}))
            .await
            .unwrap();
        assert_eq!(removed["routing_rules"], json!([]));
        assert_eq!(
            call("enabled", json!({"enabled":false})).await.unwrap()["work_safe"],
            false
        );
        engine.shutdown();
    }
}
