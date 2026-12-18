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
    // Keep locked snapshots free of configuration, including the role map
    // and rules targeting Work whose patterns may name private sources.
    if state.work_safe {
        return Ok(json!({
            "enabled": state.enabled, "active_scope": "work", "work_safe": true,
            "auto_detect_app_space": state.auto_detect_app_space,
            "require_biometric_personal_unlock": state.require_biometric_personal_unlock,
            "device_roles": {}, "routing_rules": [], "devices": []
        }));
    }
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

fn matches_probe(rule: &SpaceRoutingRule, ctx: CaptureContext) -> bool {
    resolve_capture_space(&ctx, std::slice::from_ref(rule))
        .matched_rule_id
        .is_some()
}

// The router accepts a weekday list if any token matches. Probe each token
// separately so a typo cannot silently drop part of a schedule.
fn valid_schedule(rule: &SpaceRoutingRule) -> bool {
    let mut parts = rule.pattern.split_whitespace();
    let Some(times) = parts.next_back() else {
        return false;
    };
    let days = parts.next();
    if parts.next().is_some() {
        return false;
    }
    let Some(start) = times
        .split_once('-')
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
    let fires = |r: &SpaceRoutingRule| {
        (0..7).any(|day| {
            matches_probe(
                r,
                CaptureContext {
                    local_weekday: Some(day),
                    local_minute_of_day: Some(start),
                    ..Default::default()
                },
            )
        })
    };
    if !fires(&probe) {
        return false;
    }
    if let Some(list) = days.filter(|d| d.contains(',')) {
        for token in list.split(',') {
            // Named groups such as "weekdays" are only valid as a whole spec.
            if token.is_empty()
                || matches!(
                    token.to_ascii_lowercase().as_str(),
                    "weekdays" | "weekends" | "weekend" | "daily" | "*"
                )
            {
                return false;
            }
            probe.pattern = format!("{token} {times}");
            if !fires(&probe) {
                return false;
            }
        }
    }
    true
}

fn valid_domain(rule: &SpaceRoutingRule) -> bool {
    let pattern = rule.pattern.as_str();
    let domain = pattern
        .strip_prefix("*.")
        .or_else(|| pattern.strip_prefix('@'))
        .unwrap_or(pattern);
    let host = domain.strip_suffix('.').unwrap_or(domain);
    if host.len() > 253
        || domain.eq_ignore_ascii_case("www.")
        || host.split('.').any(|label| {
            label.is_empty()
                || label.len() > 63
                || label.starts_with('-')
                || label.ends_with('-')
                || !label.chars().all(|c| c == '-' || c.is_alphanumeric())
        })
    {
        return false;
    }
    let mut probe = rule.clone();
    probe.enabled = true;
    // A leading wildcard may require a subdomain. Never probe the literal '*' as a host.
    let active_domain = if pattern.starts_with("*.") {
        format!("mail.{host}")
    } else {
        host.to_owned()
    };
    matches_probe(
        &probe,
        CaptureContext {
            active_domain: Some(active_domain),
            ..Default::default()
        },
    )
}

fn validate_rule_id(id: &str) -> Result<(), String> {
    if id.trim().is_empty() || id.contains(char::is_control) {
        return Err("Invalid routing rule ID.".into());
    }
    Ok(())
}

fn parse_rule(mut args: Value) -> Result<SpaceRoutingRule, String> {
    if args.is_object() && args.get("rule_id").is_none_or(Value::is_null) {
        args["rule_id"] = json!(Uuid::new_v4());
    }
    let mut rule: SpaceRoutingRule = serde_json::from_value(args)
        .map_err(|_| "Choose a rule type, destination and numeric priority.")?;
    validate_rule_id(&rule.rule_id)?;
    rule.pattern = rule.pattern.trim().to_string();
    if rule.pattern.is_empty() || rule.pattern.contains(char::is_control) {
        return Err("Enter a pattern on one line.".into());
    }
    match rule.match_kind {
        SpaceRuleMatchKind::Schedule if !valid_schedule(&rule) => {
            Err("Use a UTC range such as mon-fri 09:00-17:30 or 22:00-06:00.".into())
        }
        SpaceRuleMatchKind::Domain if !valid_domain(&rule) => {
            Err("Enter a domain such as example.org or *.example.org without a URL path.".into())
        }
        _ => Ok(rule),
    }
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
        // The persisted outbound bridge flag can outlive the grant until the next sweep.
        if info.is_received_bridge {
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
    let state = engine.get_spaces_state();
    Ok(json!({
        "enabled": state.enabled, "work_safe": state.work_safe, "item_id": id,
        "space_id": info.space_id, "is_bridged": info.is_bridged,
        "is_received_bridge": info.is_received_bridge,
        "bridged_expires_at_ms": info.bridged_expires_at_ms
    }))
}

pub(crate) async fn handle(
    engine: Arc<UniSyncEngine>,
    op: &str,
    args: Value,
) -> Result<Value, String> {
    match op {
        "state" => return snapshot(&engine),
        "item" | "move" | "bridge" => return item_action(&engine, op, &args).await,
        _ => {}
    }
    let state = engine.get_spaces_state();
    if state.work_safe && matches!(op, "role" | "auto_detect" | "save_rule" | "delete_rule") {
        return Err("Turn off Work Safe to change device roles or routing.".into());
    }
    match op {
        "enabled" => {
            let enabled: bool = field(&args, "enabled")?;
            if state.work_safe && !enabled {
                return Err("Turn off Work Safe before disabling Spaces.".into());
            }
            if state.enabled == enabled {
                return snapshot(&engine);
            }
            engine.set_spaces_enabled(enabled)
        }
        "scope" => {
            let scope: SpaceScope = field(&args, "scope")?;
            if state.work_safe && scope != SpaceScope::Work {
                return Err("Turn off Work Safe to show Personal clips.".into());
            }
            if scope == state.active_scope {
                return snapshot(&engine);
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
            let role: DeviceSpaceRole = field(&args, "role")?;
            if engine.device_space_role(id) == role {
                return snapshot(&engine);
            }
            engine.set_device_space_role(id, role).await
        }
        "save_rule" => engine.upsert_space_routing_rule(parse_rule(args)?),
        "delete_rule" => {
            let id: String = field(&args, "rule_id")?;
            validate_rule_id(&id)?;
            engine.delete_space_routing_rule(&id)
        }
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
        for pattern in [
            "mon-fri 09:00-17:30",
            "22:00-06:00",
            "sat,sun 00:00-24:00",
            "weekends 08:30-10:30",
            "tues,thu-fri 09:00-13:00",
        ] {
            assert!(parse_rule(rule("schedule", pattern)).is_ok());
        }
        for pattern in [
            "",
            "09:00",
            "day 09:00-18:00",
            "08:00-08:00",
            "25:00-30:00",
            "mon,bogus 09:00-17:30",
            "mon, 09:00-17:30",
            "mon,tue-invalid 09:00-17:30",
        ] {
            assert!(parse_rule(rule("schedule", pattern)).is_err());
        }
        assert!(parse_rule(rule("app_id", "   ")).is_err());
        assert!(parse_rule(rule("unknown", "sample")).is_err());
        let mut invalid = rule("domain", "example.test");
        invalid["target_space"] = json!("both");
        assert!(parse_rule(invalid).is_err());
    }

    #[test]
    fn domain_patterns_must_target_a_hostname() {
        for pattern in [
            "example.test",
            "*.example.test",
            "mail.example.test",
            "test-1.example.test",
        ] {
            let mut input = rule("domain", pattern);
            input["rule_id"] = Value::Null;
            input["enabled"] = json!(false);
            let parsed = parse_rule(input).unwrap();
            assert!(!parsed.enabled);
            assert!(Uuid::parse_str(&parsed.rule_id).is_ok());
        }
        for pattern in [
            "https://",
            "*",
            "*.",
            "@",
            "www.",
            "...",
            "*company.test",
            "*.corp*.test",
            "foo bar.test",
            "two..dots",
            ".example.test",
            "example.test/private",
            "host:443",
            "-host.test",
        ] {
            assert!(parse_rule(rule("domain", pattern)).is_err(), "{pattern}");
        }
        let mut input = rule("domain", "example.test");
        input["rule_id"] = json!(" ");
        assert_eq!(parse_rule(input).unwrap_err(), "Invalid routing rule ID.");
    }

    fn fixture(path: &std::path::Path) -> EngineConfig {
        let mut cfg =
            EngineConfig::default_for(path.into(), "Fixture".into(), PlatformKind::Android);
        cfg.bind_addr = ([127, 0, 0, 1], 0).into();
        cfg.enable_mdns = false;
        cfg.enable_iroh = false;
        cfg.enable_clipboard_download_worker = false;
        cfg
    }

    #[tokio::test]
    async fn work_safe_hides_configuration_and_preserves_it_across_restart() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = fixture(dir.path());
        let engine = UniSyncEngine::start(cfg.clone()).await.unwrap();
        let device = engine.device_id().to_hex();
        let mut personal = rule("domain", "personal.example.test");
        personal["target_space"] = json!("personal");
        let saved = handle(engine.clone(), "save_rule", personal.clone())
            .await
            .unwrap();
        let rule_id = &saved["routing_rules"][0]["rule_id"];
        let role = json!({"device_id":device,"role":"personal"});
        handle(engine.clone(), "role", role.clone()).await.unwrap();
        let before = engine.circle_snapshot().unwrap().latest_epoch;
        handle(engine.clone(), "role", role.clone()).await.unwrap();
        assert!(before == engine.circle_snapshot().unwrap().latest_epoch);
        let locked = handle(engine.clone(), "work_safe", json!({"enabled":true}))
            .await
            .unwrap();
        assert_eq!(locked["devices"], json!([]));
        assert_eq!(locked["device_roles"], json!({}));
        assert_eq!(locked["routing_rules"], json!([]));
        engine.shutdown();
        drop(engine);

        let engine = UniSyncEngine::start(cfg).await.unwrap();
        assert_eq!(
            handle(engine.clone(), "state", json!({})).await.unwrap(),
            locked
        );
        for (op, args) in [
            ("enabled", json!({"enabled":false})),
            ("scope", json!({"scope":"personal"})),
            ("auto_detect", json!({"enabled":false})),
            ("role", role),
            ("role", json!({"device_id":device,"role":"dual"})),
            ("save_rule", personal),
            ("delete_rule", json!({"rule_id":rule_id})),
        ] {
            assert!(handle(engine.clone(), op, args).await.is_err(), "{op}");
        }
        assert_eq!(
            handle(engine.clone(), "state", json!({})).await.unwrap(),
            locked
        );
        let unlocked = handle(engine.clone(), "work_safe", json!({"enabled":false}))
            .await
            .unwrap();
        assert_eq!(unlocked["device_roles"][&device], "personal");
        assert_eq!(unlocked["routing_rules"], saved["routing_rules"]);
        engine.shutdown();
    }

    #[tokio::test]
    async fn mobile_rules_scope_and_item_overrides_use_the_engine() {
        let dir = tempfile::tempdir().unwrap();
        let engine = UniSyncEngine::start(fixture(dir.path())).await.unwrap();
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
        // Simulate a stale local marker awaiting the outbound grant sweep.
        engine
            .storage()
            .set_item_space(clip.id, SpaceId::Work, true)
            .unwrap();
        let metadata = call("item", item.clone()).await.unwrap();
        assert_eq!(metadata["is_received_bridge"], false);
        assert_eq!(metadata["is_bridged"], false);
        let moved = call("move", to_personal.clone()).await.unwrap();
        assert_eq!(moved["space_id"], "personal");
        assert!(moved.get("devices").is_none() && moved.get("routing_rules").is_none());
        let grant = call("bridge", to_work.clone()).await.unwrap();
        assert_eq!(grant["is_bridged"], true);
        assert_eq!(grant["space_id"], "personal");
        assert!(grant["bridged_expires_at_ms"].is_u64());
        assert_eq!(grant["is_received_bridge"], false);
        assert!(grant.get("devices").is_none() && grant.get("routing_rules").is_none());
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
        assert!(call("enabled", json!({"enabled":false})).await.is_err());
        call("work_safe", json!({"enabled":false})).await.unwrap();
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
