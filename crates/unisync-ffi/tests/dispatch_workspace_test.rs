//! Synthetic unit & real-engine integration tests for PRO-81 `workspace/dispatch.rs`.
//!
//! Uses loopback-only `UniSyncEngine` instances (`enable_mdns = false`, `enable_iroh = false`,
//! ephemeral localhost QUIC ports, `tempfile::tempdir`) with 100% synthetic data.

mod workspace {
    #[path = "../../src/workspace/dispatch.rs"]
    pub(crate) mod dispatch;

    /// Mirrors lead's `crate::workspace::require_visible(engine, id)` contract:
    /// rejects missing, deleted, locally tombstoned, expired, out-of-scope Space, and
    /// Work-Safe-hidden (including Personal bridges) clipboard items.
    pub(crate) fn require_visible(
        engine: &unisync_core::UniSyncEngine,
        id: uuid::Uuid,
    ) -> Result<(), String> {
        let Some(_rec) = engine.storage().get_item(id).map_err(|e| e.to_string())? else {
            return Err(format!("clip not found: {id}"));
        };
        let visible_in_search = engine
            .search(&unisync_core::SearchFilter {
                limit: 500,
                ..Default::default()
            })
            .map_err(|e| e.to_string())?
            .iter()
            .any(|r| r.id == id);
        if !visible_in_search {
            return Err(format!("clip is not visible: {id}"));
        }

        let spaces = engine.get_spaces_state();
        if spaces.enabled {
            let info = engine.get_item_space_info(id).map_err(|e| e.to_string())?;
            if spaces.work_safe {
                if info.space_id != unisync_protocol::SpaceId::Work {
                    return Err(format!("clip is hidden by Work Safe mode: {id}"));
                }
            } else {
                match spaces.active_scope {
                    unisync_core::SpaceScope::Work => {
                        if info.space_id != unisync_protocol::SpaceId::Work && !info.is_bridged {
                            return Err(format!("clip is outside active Work space: {id}"));
                        }
                    }
                    unisync_core::SpaceScope::Personal => {
                        if info.space_id != unisync_protocol::SpaceId::Personal && !info.is_bridged
                        {
                            return Err(format!("clip is outside active Personal space: {id}"));
                        }
                    }
                    unisync_core::SpaceScope::Both => {}
                }
            }
        }

        Ok(())
    }
}

use workspace::dispatch;

use serde_json::{json, Value};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::Path;
use std::time::Duration;
use tempfile::tempdir;
use unisync_core::{
    ClipboardProbe, CreateTeamCircleParams, EngineConfig, EngineEvent, OtpCaptureInput,
    SpaceRoutingRule, SpaceRuleMatchKind, SpaceScope, TeamOfferAction, UniSyncEngine,
};
use unisync_protocol::{DeviceId, OtpChannel, PlatformKind, SpaceId, TeamCircleId, UserId};
use uuid::Uuid;

fn loopback_config(dir: &Path, name: &str) -> EngineConfig {
    let mut cfg =
        EngineConfig::default_for(dir.to_path_buf(), name.to_string(), PlatformKind::Linux);
    cfg.bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
    cfg.enable_mdns = false;
    cfg.enable_iroh = false;
    cfg
}

fn empty_probe() -> ClipboardProbe {
    ClipboardProbe::default()
}

fn app_probe(app_id: &str, app_name: &str) -> ClipboardProbe {
    ClipboardProbe {
        source_app_id: Some(app_id.to_string()),
        source_app_name: Some(app_name.to_string()),
        ..Default::default()
    }
}

async fn wait_until<F, Fut>(timeout: Duration, mut pred: F)
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    tokio::time::timeout(timeout, async {
        loop {
            if pred().await {
                break;
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    })
    .await
    .expect("timed out waiting for engine condition");
}

#[tokio::test]
async fn validation_and_error_paths_never_panic_or_fake_success() {
    let dir = tempdir().unwrap();
    let engine = UniSyncEngine::start(loopback_config(dir.path(), "ValidatorNode"))
        .await
        .unwrap();

    // Unknown op & accidentally prefixed op must fail cleanly.
    let err = dispatch::handle(engine.clone(), "dispatch.send", json!({}))
        .await
        .expect_err("prefixed op must be rejected");
    assert!(err.contains("unknown dispatch operation"));

    let err = dispatch::handle(engine.clone(), "unknown_op", json!({}))
        .await
        .expect_err("unknown op must be rejected");
    assert!(err.contains("unknown dispatch operation"));

    // Non-object args must fail cleanly.
    for bad in [json!([]), json!("str"), json!(42), json!(true)] {
        let err = dispatch::handle(engine.clone(), "clips", bad)
            .await
            .expect_err("non-object args must error");
        assert!(err.contains("JSON object"));
    }

    // Invalid hex IDs, invalid UUIDs, invalid enums, and missing required fields.
    assert!(dispatch::handle(
        engine.clone(),
        "send",
        json!({ "team_circle_id": "not-hex", "item_ids": [Uuid::now_v7().to_string()] })
    )
    .await
    .is_err());
    assert!(dispatch::handle(
        engine.clone(),
        "send",
        json!({
            "team_circle_id": TeamCircleId([0xaa; 16]).to_hex(),
            "item_ids": ["not-a-uuid"]
        })
    )
    .await
    .is_err());
    assert!(dispatch::handle(
        engine.clone(),
        "send",
        json!({
            "team_circle_id": TeamCircleId([0xaa; 16]).to_hex(),
            "item_ids": []
        })
    )
    .await
    .is_err());
    assert!(dispatch::handle(
        engine.clone(),
        "send",
        json!({
            "team_circle_id": TeamCircleId([0xaa; 16]).to_hex(),
            "item_ids": [Uuid::now_v7().to_string()],
            "shield_policy": "bogus_policy"
        })
    )
    .await
    .is_err());
    assert!(dispatch::handle(
        engine.clone(),
        "split_route",
        json!({
            "team_circle_id": TeamCircleId([0xaa; 16]).to_hex(),
            "routes": []
        })
    )
    .await
    .is_err());
    assert!(dispatch::handle(
        engine.clone(),
        "history",
        json!({ "direction": "sideways" })
    )
    .await
    .is_err());
    assert!(
        dispatch::handle(engine.clone(), "clips", json!({ "kind": "video" }))
            .await
            .is_err()
    );
    assert!(dispatch::handle(
        engine.clone(),
        "screen",
        json!({ "item_ids": [Uuid::now_v7().to_string()], "target_space": "mars" })
    )
    .await
    .is_err());
    assert!(dispatch::handle(
        engine.clone(),
        "cancel",
        json!({ "dispatch_id": "invalid-uuid" })
    )
    .await
    .is_err());
    assert!(dispatch::handle(
        engine.clone(),
        "cancel",
        json!({ "dispatch_id": Uuid::now_v7().to_string() })
    )
    .await
    .expect_err("cancelling nonexistent dispatch must fail")
    .contains("not found"));
    assert!(dispatch::handle(
        engine.clone(),
        "retry",
        json!({ "dispatch_id": Uuid::now_v7().to_string() })
    )
    .await
    .expect_err("retrying nonexistent dispatch must fail")
    .contains("not found"));

    engine.shutdown();
}

#[tokio::test]
async fn clips_pool_and_id_hydration_cover_metadata_filtering_and_otp_masking() {
    let dir = tempdir().unwrap();
    let engine = UniSyncEngine::start(loopback_config(dir.path(), "ClipPoolHost"))
        .await
        .unwrap();

    let text_clip = engine
        .capture_manual_text(
            "Quarterly planning checklist".into(),
            None,
            None,
            &empty_probe(),
        )
        .await
        .unwrap()
        .unwrap();
    let img_clip = engine
        .capture_manual_image(
            b"\x89PNG\r\n\x1a\nSYNTHETIC_IMAGE_BYTES_1234567890".to_vec(),
            "image/png".into(),
            Some(32),
            Some(32),
            None,
            &empty_probe(),
        )
        .await
        .unwrap()
        .unwrap();
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let otp_clip = engine
        .capture_otp(OtpCaptureInput {
            raw_text: "Your SynthApp verification code is 739104".into(),
            title: Some("SynthApp".into()),
            sender: Some("SynthApp".into()),
            app_id: None,
            app_name: Some("Messages".into()),
            channel: OtpChannel::Sms,
            received_at_ms: now_ms,
        })
        .await
        .unwrap()
        .expect("synthetic OTP captured");

    // 1. Default pool listing
    let pool = dispatch::handle(engine.clone(), "clips", Value::Null)
        .await
        .unwrap();
    assert!(pool.is_object());
    assert_eq!(
        pool["local_user_id"].as_str().unwrap(),
        engine.user_identity().user_id.to_hex()
    );
    assert_eq!(
        pool["local_device_id"].as_str().unwrap(),
        engine.device_id().to_hex()
    );
    assert_eq!(pool["missing_ids"].as_array().unwrap().len(), 0);
    let clips = pool["clips"].as_array().unwrap();
    assert!(clips.len() >= 3);

    let otp_entry = clips
        .iter()
        .find(|c| c["id"] == otp_clip.id.to_string())
        .expect("OTP clip present");
    assert_eq!(otp_entry["is_otp"], true);
    assert!(
        !otp_entry["preview_text"]
            .as_str()
            .unwrap()
            .contains("739104"),
        "OTP preview_text must be masked and never expose raw code"
    );

    let img_entry = clips
        .iter()
        .find(|c| c["id"] == img_clip.id.to_string())
        .expect("image clip present");
    assert_eq!(img_entry["primary_type"], "Image");
    assert_eq!(img_entry["ocr_status"], "pending");
    assert_eq!(img_entry["availability"], "local_cached");
    assert_eq!(img_entry["blob_cached"], true);

    // 2. Kind filter
    let images_only = dispatch::handle(engine.clone(), "clips", json!({ "kind": "image" }))
        .await
        .unwrap();
    let img_list = images_only["clips"].as_array().unwrap();
    assert_eq!(img_list.len(), 1);
    assert_eq!(img_list[0]["id"], img_clip.id.to_string());

    // 3. Filter-only `ids` hydration + `missing_ids` reporting
    let missing_uuid = Uuid::now_v7().to_string();
    let by_ids = dispatch::handle(
        engine.clone(),
        "clips",
        json!({ "ids": [text_clip.id.to_string(), missing_uuid, "not-a-uuid"] }),
    )
    .await
    .unwrap();
    let hydrated = by_ids["clips"].as_array().unwrap();
    assert_eq!(hydrated.len(), 1);
    assert_eq!(hydrated[0]["id"], text_clip.id.to_string());
    let missing = by_ids["missing_ids"].as_array().unwrap();
    assert_eq!(missing.len(), 2);
    assert_eq!(missing[0], missing_uuid);
    assert_eq!(missing[1], "not-a-uuid");

    engine.shutdown();
}

#[tokio::test]
async fn shield_screen_and_all_three_policies_enforce_real_verdicts_and_ttl_cap() {
    let d_sender = tempdir().unwrap();
    let d_recv = tempdir().unwrap();

    let sender = UniSyncEngine::start(loopback_config(d_sender.path(), "ShieldSender"))
        .await
        .unwrap();
    let recv = UniSyncEngine::start(loopback_config(d_recv.path(), "ShieldReceiver"))
        .await
        .unwrap();

    let circle = sender
        .create_team_circle(CreateTeamCircleParams {
            name: "Security Review".into(),
            ..Default::default()
        })
        .unwrap();
    let tid_hex = circle.team_circle_id.to_hex();
    let code = circle.room_code.clone().unwrap();
    recv.join_team_circle_room_code(circle.team_circle_id, sender.local_quic_addr(), &code)
        .await
        .unwrap();

    // Enable Spaces + rules so Layer 6 PersonalSpaceGuard is exercised with real items.
    sender.set_spaces_enabled(true).unwrap();
    sender
        .upsert_space_routing_rule(SpaceRoutingRule {
            rule_id: "rule-work-ide".into(),
            match_kind: SpaceRuleMatchKind::AppId,
            pattern: "WorkIDE".into(),
            target_space: SpaceId::Work,
            priority: 100,
            enabled: true,
        })
        .unwrap();
    sender
        .upsert_space_routing_rule(SpaceRoutingRule {
            rule_id: "rule-personal-chat".into(),
            match_kind: SpaceRuleMatchKind::AppId,
            pattern: "PersonalChat".into(),
            target_space: SpaceId::Personal,
            priority: 100,
            enabled: true,
        })
        .unwrap();

    let clean_work = sender
        .capture_manual_text(
            "Sprint release notes draft".into(),
            None,
            None,
            &app_probe("WorkIDE", "Work IDE"),
        )
        .await
        .unwrap()
        .unwrap();
    let secret_work = sender
        .capture_manual_text(
            concat!("AWS_ACCESS_KEY_ID=", "AKIA", "IOSFODNN7EXAMPLE").into(),
            None,
            None,
            &app_probe("WorkIDE", "Work IDE"),
        )
        .await
        .unwrap()
        .unwrap();
    let personal_note = sender
        .capture_manual_text(
            "Weekend grocery reminder".into(),
            None,
            None,
            &app_probe("PersonalChat", "Personal Chat"),
        )
        .await
        .unwrap()
        .unwrap();
    let unscanned_img = sender
        .capture_manual_image(
            b"\x89PNG\r\n\x1a\nSCREENSHOT_NO_OCR_1234567890".to_vec(),
            "image/png".into(),
            Some(16),
            Some(16),
            None,
            &app_probe("WorkIDE", "Work IDE"),
        )
        .await
        .unwrap()
        .unwrap();

    // 1. `dispatch.screen` strictly fails on missing clip IDs (never silently skips!).
    let missing_err = dispatch::handle(
        sender.clone(),
        "screen",
        json!({ "item_ids": [clean_work.id.to_string(), Uuid::now_v7().to_string()] }),
    )
    .await
    .expect_err("screen must reject missing clip IDs");
    assert!(missing_err.contains("clip not found"));

    // 2. `dispatch.screen` returns exact 6-layer verdicts & masked previews.
    let screen_res = dispatch::handle(
        sender.clone(),
        "screen",
        json!({
            "item_ids": [
                clean_work.id.to_string(),
                secret_work.id.to_string(),
                personal_note.id.to_string(),
                unscanned_img.id.to_string()
            ],
            "target_space": "work"
        }),
    )
    .await
    .unwrap();
    assert_eq!(screen_res["spaces_enabled"], true);
    assert_eq!(screen_res["clean_count"], 1);
    assert_eq!(screen_res["excluded_count"], 2);
    assert_eq!(screen_res["pending_ocr_count"], 1);
    assert_eq!(screen_res["recommended_override_ttl_secs"], 900);

    let verdicts = screen_res["verdicts"].as_array().unwrap();
    let secret_v = verdicts
        .iter()
        .find(|v| v["item_id"] == secret_work.id.to_string())
        .unwrap();
    assert_eq!(secret_v["excluded_by_default"], true);
    assert_eq!(secret_v["recommended_ttl_secs"], 900);
    let secret_finding = &secret_v["findings"].as_array().unwrap()[0];
    assert_eq!(secret_finding["rule_id"], "SecretCredential");
    assert_eq!(secret_finding["layer"], 3);
    assert_eq!(secret_finding["severity"], "block");
    assert!(
        !secret_finding["masked_preview"]
            .as_str()
            .unwrap()
            .contains("AKIAIOSFODNN7EXAMPLE"),
        "masked_preview must never expose raw credential"
    );

    let personal_v = verdicts
        .iter()
        .find(|v| v["item_id"] == personal_note.id.to_string())
        .unwrap();
    assert_eq!(personal_v["excluded_by_default"], true);
    assert!(personal_v["findings"]
        .as_array()
        .unwrap()
        .iter()
        .any(|f| f["rule_id"] == "PersonalSpaceGuard" && f["layer"] == 6));

    let img_v = verdicts
        .iter()
        .find(|v| v["item_id"] == unscanned_img.id.to_string())
        .unwrap();
    assert_eq!(img_v["excluded_by_default"], false);
    assert_eq!(img_v["pending_ocr_advisory"], true);
    assert!(img_v["findings"]
        .as_array()
        .unwrap()
        .iter()
        .any(|f| f["rule_id"] == "PendingOcrAdvisory" && f["severity"] == "advisory"));

    // 3. Default `allow_override` blocks secret without explicit override.
    let blocked_err = dispatch::handle(
        sender.clone(),
        "send",
        json!({
            "team_circle_id": tid_hex,
            "item_ids": [secret_work.id.to_string()]
        }),
    )
    .await
    .expect_err("allow_override without override must block secret");
    assert!(blocked_err.contains("Sensitive Item Shield"));

    // 4. `strict` blocks secret EVEN when explicitly overridden.
    let strict_err = dispatch::handle(
        sender.clone(),
        "send",
        json!({
            "team_circle_id": tid_hex,
            "item_ids": [secret_work.id.to_string()],
            "shield_policy": "strict",
            "overridden_secret_item_ids": [secret_work.id.to_string()]
        }),
    )
    .await
    .expect_err("strict policy must reject overridden secret");
    assert!(strict_err.contains("policy=strict"));

    // 5. `exclude_blocked` with ONLY blocked items fails cleanly (never fakes send).
    let empty_err = dispatch::handle(
        sender.clone(),
        "send",
        json!({
            "team_circle_id": tid_hex,
            "item_ids": [secret_work.id.to_string()],
            "shield_policy": "exclude_blocked"
        }),
    )
    .await
    .expect_err("exclude_blocked with 0 clean items must error");
    assert!(empty_err.contains("nothing to dispatch"));

    // 6. `exclude_blocked` with [clean_work, secret_work] drops secret and sends clean_work only!
    let excluded_receipt = dispatch::handle(
        sender.clone(),
        "send",
        json!({
            "team_circle_id": tid_hex,
            "item_ids": [clean_work.id.to_string(), secret_work.id.to_string()],
            "shield_policy": "exclude_blocked",
            "ttl_secs": 14400
        }),
    )
    .await
    .unwrap();
    assert_eq!(
        excluded_receipt["excluded_item_ids"],
        json!([secret_work.id.to_string()])
    );
    assert_eq!(excluded_receipt["ttl_secs"], 14400);
    let dev_rcpts = excluded_receipt["device_receipts"].as_array().unwrap();
    assert_eq!(dev_rcpts.len(), 1);
    assert_eq!(dev_rcpts[0]["item_count"], 1);

    // 7. `allow_override` with explicit override narrows TTL to <= 900s and marks offer sensitive!
    let mut recv_events = recv.subscribe();
    let overridden_receipt = dispatch::handle(
        sender.clone(),
        "send",
        json!({
            "team_circle_id": tid_hex,
            "item_ids": [secret_work.id.to_string()],
            "shield_policy": "allow_override",
            "ttl_secs": 14400,
            "overridden_secret_item_ids": [secret_work.id.to_string()]
        }),
    )
    .await
    .unwrap();
    assert_eq!(
        overridden_receipt["ttl_secs"], 900,
        "overridden secret must narrow TTL to 900s (15m Ephemeral)"
    );
    let over_did_str = overridden_receipt["device_receipts"][0]["dispatch_id"]
        .as_str()
        .unwrap()
        .to_string();
    let over_offer = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(EngineEvent::TeamOfferArrived(snap)) = recv_events.recv().await {
                if snap.dispatch_id.0.to_string() == over_did_str {
                    return snap;
                }
            }
        }
    })
    .await
    .expect("receiver must get TeamOfferArrived for overridden secret");
    assert!(over_offer.has_sensitive_items);

    // 8. Layer 6 PersonalSpaceGuard: personal_note blocked for target_space="work", allowed for "personal".
    assert!(dispatch::handle(
        sender.clone(),
        "send",
        json!({
            "team_circle_id": tid_hex,
            "item_ids": [personal_note.id.to_string()],
            "target_space": "work"
        })
    )
    .await
    .is_err());
    let personal_ok = dispatch::handle(
        sender.clone(),
        "send",
        json!({
            "team_circle_id": tid_hex,
            "item_ids": [personal_note.id.to_string()],
            "target_space": "personal"
        }),
    )
    .await
    .unwrap();
    assert_eq!(personal_ok["device_receipts"].as_array().unwrap().len(), 1);

    sender.shutdown();
    recv.shutdown();
}

#[tokio::test]
async fn team_send_routing_split_route_receipts_and_history_end_to_end() {
    let d_sender = tempdir().unwrap();
    let d_maya = tempdir().unwrap();
    let d_alex = tempdir().unwrap();

    let sender = UniSyncEngine::start(loopback_config(d_sender.path(), "LeadPhone"))
        .await
        .unwrap();
    let maya = UniSyncEngine::start(loopback_config(d_maya.path(), "MayaMac"))
        .await
        .unwrap();
    let alex = UniSyncEngine::start(loopback_config(d_alex.path(), "AlexTablet"))
        .await
        .unwrap();

    // Solo circle check: team-wide send must exclude self and error cleanly.
    let solo = sender
        .create_team_circle(CreateTeamCircleParams {
            name: "Solo Room".into(),
            ..Default::default()
        })
        .unwrap();
    let clip_a = sender
        .capture_manual_text("Design spec A".into(), None, None, &empty_probe())
        .await
        .unwrap()
        .unwrap();
    let clip_b = sender
        .capture_manual_text("Shared diagram B".into(), None, None, &empty_probe())
        .await
        .unwrap()
        .unwrap();
    let clip_c = sender
        .capture_manual_text("Backend RFC C".into(), None, None, &empty_probe())
        .await
        .unwrap()
        .unwrap();

    let solo_err = dispatch::handle(
        sender.clone(),
        "send",
        json!({
            "team_circle_id": solo.team_circle_id.to_hex(),
            "item_ids": [clip_a.id.to_string()]
        }),
    )
    .await
    .expect_err("team-wide send in solo circle must reject instead of sending to self");
    assert!(solo_err.contains("No other team members"));

    // Multi-member Team Circle
    let circle = sender
        .create_team_circle(CreateTeamCircleParams {
            name: "Launch Squad".into(),
            ..Default::default()
        })
        .unwrap();
    let tid_hex = circle.team_circle_id.to_hex();
    let code = circle.room_code.clone().unwrap();
    maya.join_team_circle_room_code(circle.team_circle_id, sender.local_quic_addr(), &code)
        .await
        .unwrap();
    alex.join_team_circle_room_code(circle.team_circle_id, sender.local_quic_addr(), &code)
        .await
        .unwrap();

    let maya_uid = maya.user_identity().user_id.to_hex();
    let maya_did = maya.device_id().to_hex();
    let alex_uid = alex.user_identity().user_id.to_hex();
    let alex_did = alex.device_id().to_hex();

    // Mismatched user + device must fail cleanly.
    assert!(dispatch::handle(
        sender.clone(),
        "send",
        json!({
            "team_circle_id": tid_hex,
            "item_ids": [clip_a.id.to_string()],
            "recipient_user_ids": [maya_uid],
            "recipient_device_ids": [alex_did]
        })
    )
    .await
    .is_err());

    // Non-member device / user in split_route must fail cleanly.
    assert!(dispatch::handle(
        sender.clone(),
        "split_route",
        json!({
            "team_circle_id": tid_hex,
            "routes": [{
                "recipient_user_id": UserId([0x99; 16]).to_hex(),
                "recipient_device_ids": [DeviceId([0x88; 16]).to_hex()],
                "item_ids": [clip_a.id.to_string()]
            }]
        })
    )
    .await
    .is_err());

    // 1. Team-wide send (no recipients specified): hits Maya + Alex, excludes Sender.
    let mut maya_events = maya.subscribe();
    let mut alex_events = alex.subscribe();

    let team_batch = dispatch::handle(
        sender.clone(),
        "send",
        json!({
            "team_circle_id": tid_hex,
            "item_ids": [clip_a.id.to_string()],
            "note": "Team update"
        }),
    )
    .await
    .unwrap();
    let team_batch_id = team_batch["batch_id"].as_str().unwrap().to_string();
    let team_dev_rcpts = team_batch["device_receipts"].as_array().unwrap();
    assert_eq!(team_dev_rcpts.len(), 2);
    assert!(team_dev_rcpts
        .iter()
        .all(|r| r["recipient_user_id"] != sender.user_identity().user_id.to_hex()));

    let maya_team_offer = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(EngineEvent::TeamOfferArrived(snap)) = maya_events.recv().await {
                return snap;
            }
        }
    })
    .await
    .unwrap();
    let alex_team_offer = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(EngineEvent::TeamOfferArrived(snap)) = alex_events.recv().await {
                return snap;
            }
        }
    })
    .await
    .unwrap();

    // Maya accepts all, Alex declines.
    maya.respond_team_offer(
        maya_team_offer.dispatch_id,
        TeamOfferAction::AcceptAll,
        None,
        false,
    )
    .await
    .unwrap();
    alex.respond_team_offer(
        alex_team_offer.dispatch_id,
        TeamOfferAction::Decline,
        None,
        false,
    )
    .await
    .unwrap();

    wait_until(Duration::from_secs(8), || {
        let s = sender.clone();
        let bid = team_batch_id.clone();
        async move {
            let res = dispatch::handle(s, "receipts", json!({ "batch_id": bid }))
                .await
                .unwrap();
            let batch = &res["batches"].as_array().unwrap()[0];
            batch["active_devices"].as_u64() == Some(0)
        }
    })
    .await;

    let final_team_rcpts = dispatch::handle(
        sender.clone(),
        "receipts",
        json!({ "batch_id": team_batch_id }),
    )
    .await
    .unwrap();
    let batch0 = &final_team_rcpts["batches"].as_array().unwrap()[0];
    assert_eq!(batch0["progress_percent"], 100);
    assert_eq!(batch0["total_devices"], 2);
    let maya_row = batch0["device_receipts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["recipient_device_id"] == maya_did)
        .unwrap();
    assert_eq!(maya_row["state"], "AcceptedVerified");
    assert_eq!(maya_row["cancellable"], false);
    assert_eq!(maya_row["retryable"], false);
    assert!(maya_row["blake3_receipt"].as_str().is_some());

    let alex_row = batch0["device_receipts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["recipient_device_id"] == alex_did)
        .unwrap();
    assert_eq!(alex_row["state"], "Declined");
    assert_eq!(alex_row["cancellable"], false);
    assert_eq!(alex_row["retryable"], true);

    // 2. Split & Route: Maya gets [A, B] ("For Maya"), Alex gets [B, C] ("For Alex")
    let split_batch = dispatch::handle(
        sender.clone(),
        "split_route",
        json!({
            "team_circle_id": tid_hex,
            "ttl_secs": 900,
            "routes": [
                {
                    "recipient_user_id": maya_uid,
                    "recipient_device_ids": [maya_did],
                    "item_ids": [clip_a.id.to_string(), clip_b.id.to_string()],
                    "note": "For Maya"
                },
                {
                    "recipient_user_id": alex_uid,
                    "recipient_device_ids": [alex_did],
                    "item_ids": [clip_b.id.to_string(), clip_c.id.to_string()],
                    "note": "For Alex"
                }
            ]
        }),
    )
    .await
    .unwrap();
    assert_eq!(split_batch["ttl_secs"], 900);
    assert_eq!(split_batch["device_receipts"].as_array().unwrap().len(), 2);

    let maya_split_offer = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(EngineEvent::TeamOfferArrived(snap)) = maya_events.recv().await {
                if snap.note.as_deref() == Some("For Maya") {
                    return snap;
                }
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(maya_split_offer.items.len(), 2);
    assert_eq!(maya_split_offer.note.as_deref(), Some("For Maya"));

    let alex_split_offer = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(EngineEvent::TeamOfferArrived(snap)) = alex_events.recv().await {
                if snap.note.as_deref() == Some("For Alex") {
                    return snap;
                }
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(alex_split_offer.items.len(), 2);
    assert_eq!(alex_split_offer.note.as_deref(), Some("For Alex"));

    // 3. History query with `include_items: true` reflects real SQLCipher ledger.
    let history = dispatch::handle(
        sender.clone(),
        "history",
        json!({
            "team_circle_id": tid_hex,
            "direction": "outgoing",
            "include_items": true
        }),
    )
    .await
    .unwrap();
    let entries = history["dispatches"].as_array().unwrap();
    assert!(entries.len() >= 4);
    let maya_split_hist = entries
        .iter()
        .find(|e| e["note"] == "For Maya")
        .expect("split route entry in history");
    assert_eq!(maya_split_hist["direction"], "outgoing");
    assert_eq!(maya_split_hist["team_circle_name"], "Launch Squad");
    let manifest_items = maya_split_hist["items"].as_array().unwrap();
    assert_eq!(manifest_items.len(), 2);
    assert_eq!(manifest_items[0]["source_paste_id"], clip_a.id.to_string());
    assert_eq!(manifest_items[1]["source_paste_id"], clip_b.id.to_string());

    // Recipient history with `direction: "incoming"` shows received offers.
    let maya_incoming = dispatch::handle(
        maya.clone(),
        "history",
        json!({ "team_circle_id": tid_hex, "direction": "incoming" }),
    )
    .await
    .unwrap();
    assert!(maya_incoming["dispatches"].as_array().unwrap().len() >= 2);

    sender.shutdown();
    maya.shutdown();
    alex.shutdown();
}

#[tokio::test]
async fn cancel_and_retry_enforce_real_state_transitions() {
    let d_sender = tempdir().unwrap();
    let d_recv = tempdir().unwrap();

    let sender = UniSyncEngine::start(loopback_config(d_sender.path(), "CancelSender"))
        .await
        .unwrap();
    let recv = UniSyncEngine::start(loopback_config(d_recv.path(), "CancelReceiver"))
        .await
        .unwrap();

    let circle = sender
        .create_team_circle(CreateTeamCircleParams {
            name: "Ops Desk".into(),
            ..Default::default()
        })
        .unwrap();
    let tid_hex = circle.team_circle_id.to_hex();
    let code = circle.room_code.clone().unwrap();
    recv.join_team_circle_room_code(circle.team_circle_id, sender.local_quic_addr(), &code)
        .await
        .unwrap();

    let clip = sender
        .capture_manual_text("Runbook step 1".into(), None, None, &empty_probe())
        .await
        .unwrap()
        .unwrap();

    let mut recv_events = recv.subscribe();
    let sent = dispatch::handle(
        sender.clone(),
        "send",
        json!({
            "team_circle_id": tid_hex,
            "item_ids": [clip.id.to_string()],
            "recipient_device_ids": [recv.device_id().to_hex()]
        }),
    )
    .await
    .unwrap();
    let dispatch_id = sent["device_receipts"][0]["dispatch_id"]
        .as_str()
        .unwrap()
        .to_string();

    // Wait for offer to reach AwaitingConsent on receiver.
    let _offer = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(EngineEvent::TeamOfferArrived(snap)) = recv_events.recv().await {
                if snap.dispatch_id.0.to_string() == dispatch_id {
                    return snap;
                }
            }
        }
    })
    .await
    .expect("receiver must receive initial offer");

    // 1. Cancel the active dispatch -> real Cancelled state returned.
    let cancel_res = dispatch::handle(
        sender.clone(),
        "cancel",
        json!({ "dispatch_id": dispatch_id }),
    )
    .await
    .unwrap();
    assert_eq!(cancel_res["dispatch_id"], dispatch_id);
    assert_eq!(cancel_res["cancelled"], true);
    assert_eq!(cancel_res["state"], "Cancelled");
    assert!(cancel_res["updated_at_ms"].as_u64().unwrap() > 0);

    // 2. Cancelling an already-Cancelled (terminal) dispatch must fail cleanly.
    let second_cancel = dispatch::handle(
        sender.clone(),
        "cancel",
        json!({ "dispatch_id": dispatch_id }),
    )
    .await
    .expect_err("re-cancelling terminal dispatch must error");
    assert!(second_cancel.contains("terminal state"));

    // 3. Retry the cancelled dispatch -> new real batch, recipient accepts, verified receipt!
    let retried = dispatch::handle(
        sender.clone(),
        "retry",
        json!({ "dispatch_id": dispatch_id }),
    )
    .await
    .unwrap();
    assert_eq!(retried["retried_from_dispatch_id"], dispatch_id);
    let new_dispatch_id = retried["device_receipts"][0]["dispatch_id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_ne!(new_dispatch_id, dispatch_id);

    let retry_offer = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(EngineEvent::TeamOfferArrived(snap)) = recv_events.recv().await {
                if snap.dispatch_id.0.to_string() == new_dispatch_id {
                    return snap;
                }
            }
        }
    })
    .await
    .expect("receiver must receive retried offer");
    recv.respond_team_offer(
        retry_offer.dispatch_id,
        TeamOfferAction::AcceptAll,
        None,
        false,
    )
    .await
    .unwrap();

    let new_batch_id = retried["batch_id"].as_str().unwrap().to_string();
    wait_until(Duration::from_secs(8), || {
        let s = sender.clone();
        let bid = new_batch_id.clone();
        async move {
            let res = dispatch::handle(s, "receipts", json!({ "batch_id": bid }))
                .await
                .unwrap();
            res["batches"][0]["device_receipts"][0]["state"] == "AcceptedVerified"
        }
    })
    .await;

    // 4. Retrying an AcceptedVerified dispatch must fail cleanly.
    let retry_verified_err = dispatch::handle(
        sender.clone(),
        "retry",
        json!({ "dispatch_id": new_dispatch_id }),
    )
    .await
    .expect_err("retrying AcceptedVerified dispatch must error");
    assert!(retry_verified_err.contains("cannot be retried"));

    sender.shutdown();
    recv.shutdown();
}

#[tokio::test]
async fn persisted_receipts_reconstruct_honestly_after_engine_restart() {
    let d_sender = tempdir().unwrap();
    let d_recv = tempdir().unwrap();

    let (batch_id, tid_hex, recv_did_hex) = {
        let sender = UniSyncEngine::start(loopback_config(d_sender.path(), "PersistSender"))
            .await
            .unwrap();
        let recv = UniSyncEngine::start(loopback_config(d_recv.path(), "PersistReceiver"))
            .await
            .unwrap();

        let circle = sender
            .create_team_circle(CreateTeamCircleParams {
                name: "Restart Team".into(),
                ..Default::default()
            })
            .unwrap();
        let code = circle.room_code.clone().unwrap();
        recv.join_team_circle_room_code(circle.team_circle_id, sender.local_quic_addr(), &code)
            .await
            .unwrap();

        let clip = sender
            .capture_manual_text("Persisted note".into(), None, None, &empty_probe())
            .await
            .unwrap()
            .unwrap();

        let mut recv_events = recv.subscribe();
        let sent = dispatch::handle(
            sender.clone(),
            "send",
            json!({
                "team_circle_id": circle.team_circle_id.to_hex(),
                "item_ids": [clip.id.to_string()],
                "ttl_secs": 3600
            }),
        )
        .await
        .unwrap();
        let bid = sent["batch_id"].as_str().unwrap().to_string();
        let offer = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let Ok(EngineEvent::TeamOfferArrived(snap)) = recv_events.recv().await {
                    return snap;
                }
            }
        })
        .await
        .unwrap();
        recv.respond_team_offer(offer.dispatch_id, TeamOfferAction::AcceptAll, None, false)
            .await
            .unwrap();

        wait_until(Duration::from_secs(8), || {
            let s = sender.clone();
            let b = bid.clone();
            async move {
                let res = dispatch::handle(s, "receipts", json!({ "batch_id": b }))
                    .await
                    .unwrap();
                res["batches"][0]["device_receipts"][0]["state"] == "AcceptedVerified"
            }
        })
        .await;

        let tid_hex = circle.team_circle_id.to_hex();
        let recv_did_hex = recv.device_id().to_hex();
        sender.shutdown();
        recv.shutdown();
        (bid, tid_hex, recv_did_hex)
    };

    // Restart sender from the same SQLCipher data directory (in-memory batch_receipts is empty).
    let restarted = UniSyncEngine::start(loopback_config(d_sender.path(), "PersistSender"))
        .await
        .unwrap();
    let reconstructed = dispatch::handle(
        restarted.clone(),
        "receipts",
        json!({ "team_circle_id": tid_hex, "batch_id": batch_id }),
    )
    .await
    .unwrap();
    let batches = reconstructed["batches"].as_array().unwrap();
    assert_eq!(batches.len(), 1);
    assert_eq!(batches[0]["batch_id"], batch_id);
    assert_eq!(batches[0]["team_circle_name"], "Restart Team");
    assert_eq!(batches[0]["excluded_item_ids"], json!([]));
    assert_eq!(batches[0]["ttl_secs"], 3600);
    let dev = &batches[0]["device_receipts"][0];
    assert_eq!(dev["recipient_device_id"], recv_did_hex);
    assert_eq!(dev["recipient_platform"], "Linux");
    assert_eq!(dev["state"], "AcceptedVerified");
    assert!(dev["blake3_receipt"].as_str().is_some());

    restarted.shutdown();
}

#[tokio::test]
async fn require_visible_blocks_invisible_clips_across_all_dispatch_ops() {
    let d_sender = tempdir().unwrap();
    let d_recv = tempdir().unwrap();

    let sender = UniSyncEngine::start(loopback_config(d_sender.path(), "VisSender"))
        .await
        .unwrap();
    let recv = UniSyncEngine::start(loopback_config(d_recv.path(), "VisReceiver"))
        .await
        .unwrap();

    let circle = sender
        .create_team_circle(CreateTeamCircleParams {
            name: "Visibility Gate".into(),
            ..Default::default()
        })
        .unwrap();
    let tid_hex = circle.team_circle_id.to_hex();
    let code = circle.room_code.clone().unwrap();
    recv.join_team_circle_room_code(circle.team_circle_id, sender.local_quic_addr(), &code)
        .await
        .unwrap();

    let recv_uid = recv.user_identity().user_id.to_hex();
    let recv_did = recv.device_id().to_hex();

    sender.set_spaces_enabled(true).unwrap();
    sender
        .upsert_space_routing_rule(SpaceRoutingRule {
            rule_id: "vis-work".into(),
            match_kind: SpaceRuleMatchKind::AppId,
            pattern: "WorkIDE".into(),
            target_space: SpaceId::Work,
            priority: 100,
            enabled: true,
        })
        .unwrap();
    sender
        .upsert_space_routing_rule(SpaceRoutingRule {
            rule_id: "vis-personal".into(),
            match_kind: SpaceRuleMatchKind::AppId,
            pattern: "PersonalApp".into(),
            target_space: SpaceId::Personal,
            priority: 100,
            enabled: true,
        })
        .unwrap();

    // Capture synthetic clips covering all 5 visibility failure modes plus one clean visible clip.
    let visible_work = sender
        .capture_manual_text(
            "Visible work spec".into(),
            None,
            None,
            &app_probe("WorkIDE", "Work IDE"),
        )
        .await
        .unwrap()
        .unwrap();
    let deleted_clip = sender
        .capture_manual_text(
            "Soon deleted clip".into(),
            None,
            None,
            &app_probe("WorkIDE", "Work IDE"),
        )
        .await
        .unwrap()
        .unwrap();
    let local_tombstone_clip = sender
        .capture_manual_text(
            "Soon locally deleted clip".into(),
            None,
            None,
            &app_probe("WorkIDE", "Work IDE"),
        )
        .await
        .unwrap()
        .unwrap();
    let retry_source_clip = sender
        .capture_manual_text(
            "Retry source to delete later".into(),
            None,
            None,
            &app_probe("WorkIDE", "Work IDE"),
        )
        .await
        .unwrap()
        .unwrap();
    let personal_clip = sender
        .capture_manual_text(
            "Personal errands note".into(),
            None,
            None,
            &app_probe("PersonalApp", "Personal App"),
        )
        .await
        .unwrap()
        .unwrap();
    let bridged_personal_clip = sender
        .capture_manual_text(
            "Personal address bridged once".into(),
            None,
            None,
            &app_probe("PersonalApp", "Personal App"),
        )
        .await
        .unwrap()
        .unwrap();
    // Expired synthetic OTP (received in the past so expires_at_ms < now, while still in storage).
    let expired_clip = sender
        .capture_otp(OtpCaptureInput {
            raw_text: "Your SynthBank code is 582019".into(),
            title: Some("SynthBank".into()),
            sender: Some("SynthBank".into()),
            app_id: None,
            app_name: Some("Messages".into()),
            channel: OtpChannel::Sms,
            received_at_ms: 1_700_000_000_000,
        })
        .await
        .unwrap()
        .expect("expired synthetic OTP captured");
    assert!(
        sender
            .storage()
            .get_item(expired_clip.id)
            .unwrap()
            .is_some(),
        "expired clip must still exist in raw storage to prove require_visible catches it"
    );

    // Prepare a cancelled dispatch for `retry_source_clip` BEFORE deleting its source clip.
    let mut recv_events = recv.subscribe();
    let pre_retry_batch = dispatch::handle(
        sender.clone(),
        "send",
        json!({
            "team_circle_id": tid_hex,
            "item_ids": [retry_source_clip.id.to_string()],
            "recipient_device_ids": [recv_did]
        }),
    )
    .await
    .unwrap();
    let retry_target_did = pre_retry_batch["device_receipts"][0]["dispatch_id"]
        .as_str()
        .unwrap()
        .to_string();
    let _ = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(EngineEvent::TeamOfferArrived(snap)) = recv_events.recv().await {
                if snap.dispatch_id.0.to_string() == retry_target_did {
                    return snap;
                }
            }
        }
    })
    .await
    .unwrap();
    dispatch::handle(
        sender.clone(),
        "cancel",
        json!({ "dispatch_id": retry_target_did }),
    )
    .await
    .unwrap();

    // Apply real deletions and tombstones.
    assert!(sender.delete_item(deleted_clip.id, false).await.unwrap());
    assert!(sender
        .delete_item(local_tombstone_clip.id, true)
        .await
        .unwrap());
    assert!(sender
        .delete_item(retry_source_clip.id, false)
        .await
        .unwrap());

    // Switch active space to Work and bridge ONLY `bridged_personal_clip`.
    sender.set_active_space_scope(SpaceScope::Work).unwrap();
    sender
        .bridge_clip_once(bridged_personal_clip.id, SpaceId::Work, 900)
        .await
        .unwrap();

    // Helper asserting `clips` omits `hidden_id` & reports it in `missing_ids`, and that
    // `screen`, `send`, and `split_route` (both item_ids and overridden_secret_item_ids)
    // surface the exact `require_visible` error BEFORE shield or dispatch.
    let assert_blocked = |hidden_id: Uuid, expected_err: &str| {
        let sender = sender.clone();
        let tid_hex = tid_hex.clone();
        let recv_uid = recv_uid.clone();
        let recv_did = recv_did.clone();
        let vis_id = visible_work.id.to_string();
        let hidden_str = hidden_id.to_string();
        let expected_err = expected_err.to_string();
        async move {
            let pool = dispatch::handle(sender.clone(), "clips", json!({ "limit": 50 }))
                .await
                .unwrap();
            assert!(
                !pool["clips"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|c| c["id"] == hidden_str),
                "clips pool must omit invisible clip {hidden_str}"
            );

            let by_ids = dispatch::handle(
                sender.clone(),
                "clips",
                json!({ "ids": [vis_id, hidden_str] }),
            )
            .await
            .unwrap();
            assert_eq!(by_ids["clips"].as_array().unwrap().len(), 1);
            assert_eq!(by_ids["clips"][0]["id"], vis_id);
            assert_eq!(by_ids["missing_ids"], json!([hidden_str]));

            let screen_err = dispatch::handle(
                sender.clone(),
                "screen",
                json!({ "item_ids": [hidden_str] }),
            )
            .await
            .expect_err("screen must reject invisible clip");
            assert_eq!(screen_err, expected_err);

            // Even with `exclude_blocked`, require_visible runs BEFORE shield and rejects!
            let send_err = dispatch::handle(
                sender.clone(),
                "send",
                json!({
                    "team_circle_id": tid_hex,
                    "item_ids": [vis_id, hidden_str],
                    "recipient_device_ids": [recv_did],
                    "shield_policy": "exclude_blocked"
                }),
            )
            .await
            .expect_err("send must reject invisible item_id before shield/dispatch");
            assert_eq!(send_err, expected_err);

            // Invisible ID passed ONLY in `overridden_secret_item_ids` on `send` must also fail!
            let send_override_err = dispatch::handle(
                sender.clone(),
                "send",
                json!({
                    "team_circle_id": tid_hex,
                    "item_ids": [vis_id],
                    "recipient_device_ids": [recv_did],
                    "overridden_secret_item_ids": [hidden_str]
                }),
            )
            .await
            .expect_err("send must reject invisible overridden_secret_item_ids");
            assert_eq!(send_override_err, expected_err);

            // `split_route` item_ids check
            let split_err = dispatch::handle(
                sender.clone(),
                "split_route",
                json!({
                    "team_circle_id": tid_hex,
                    "routes": [{
                        "recipient_user_id": recv_uid,
                        "recipient_device_ids": [recv_did],
                        "item_ids": [hidden_str]
                    }]
                }),
            )
            .await
            .expect_err("split_route must reject invisible route item_id");
            assert_eq!(split_err, expected_err);

            // `split_route` top-level overridden_secret_item_ids check
            let split_override_err = dispatch::handle(
                sender.clone(),
                "split_route",
                json!({
                    "team_circle_id": tid_hex,
                    "overridden_secret_item_ids": [hidden_str],
                    "routes": [{
                        "recipient_user_id": recv_uid,
                        "recipient_device_ids": [recv_did],
                        "item_ids": [vis_id]
                    }]
                }),
            )
            .await
            .expect_err("split_route must reject invisible top-level overridden_secret_item_ids");
            assert_eq!(split_override_err, expected_err);
        }
    };

    // 1. Deleted clip
    assert_blocked(
        deleted_clip.id,
        &format!("clip is not visible: {}", deleted_clip.id),
    )
    .await;

    // 2. Local tombstone clip
    assert_blocked(
        local_tombstone_clip.id,
        &format!("clip is not visible: {}", local_tombstone_clip.id),
    )
    .await;

    // 3. Expired OTP clip (must fail with require_visible BEFORE Layer 1 OTP shield!)
    assert_blocked(
        expired_clip.id,
        &format!("clip is not visible: {}", expired_clip.id),
    )
    .await;

    // 4. Out-of-scope Personal clip while active_scope == Work
    assert_blocked(
        personal_clip.id,
        &format!("clip is outside active Work space: {}", personal_clip.id),
    )
    .await;

    // 5. Bridged Personal clip IS visible while Work Safe is off, then blocked once Work Safe is on!
    let bridged_ok = dispatch::handle(
        sender.clone(),
        "clips",
        json!({ "ids": [bridged_personal_clip.id.to_string()] }),
    )
    .await
    .unwrap();
    assert_eq!(bridged_ok["clips"].as_array().unwrap().len(), 1);
    assert_eq!(bridged_ok["missing_ids"], json!([]));

    sender.set_work_safe(true).unwrap();
    assert_blocked(
        bridged_personal_clip.id,
        &format!(
            "clip is hidden by Work Safe mode: {}",
            bridged_personal_clip.id
        ),
    )
    .await;

    // 6. `retry` fails cleanly with exact `require_visible` error when source clip was deleted!
    let history_before = dispatch::handle(
        sender.clone(),
        "history",
        json!({ "team_circle_id": tid_hex, "direction": "outgoing" }),
    )
    .await
    .unwrap()["dispatches"]
        .as_array()
        .unwrap()
        .len();

    let retry_err = dispatch::handle(
        sender.clone(),
        "retry",
        json!({ "dispatch_id": retry_target_did }),
    )
    .await
    .expect_err("retry must reject invisible/deleted source clip");
    assert_eq!(
        retry_err,
        format!("clip is not visible: {}", retry_source_clip.id)
    );

    let history_after = dispatch::handle(
        sender.clone(),
        "history",
        json!({ "team_circle_id": tid_hex, "direction": "outgoing" }),
    )
    .await
    .unwrap()["dispatches"]
        .as_array()
        .unwrap()
        .len();
    assert_eq!(
        history_before, history_after,
        "failed retry must not create any dispatch row"
    );

    sender.shutdown();
    recv.shutdown();
}
