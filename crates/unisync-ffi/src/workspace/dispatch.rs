//! PRO-81 Mobile Workspace handler for LAN Team Dispatch & Split & Route.
//!
//! Exposes real `UniSyncEngine` Team Dispatch, 6-Layer Sensitive Item Shield screening and
//! enforcement, multi-recipient Split & Route batch dispatch, live & persisted BLAKE3 receipt
//! matrices, dispatch history, real cancellation, and real retry across Android JNI and iOS C-ABI.
//!
//! Security & honesty invariants:
//! - Never fakes delivery, receipts, or cancellations; every mutation delegates to real
//!   `unisync_core::UniSyncEngine` methods and returns real engine / SQLCipher state.
//! - Enforces the 6-Layer Local Sensitive Item Shield (`engine.screen_batch_shield`) prior to
//!   dispatch, honoring `strict`, `allow_override` (desktop default with 15m TTL narrowing and
//!   `marked_sensitive` propagation), and `exclude_blocked` policies.
//! - Zero panics/unwraps on external JSON arguments or malformed hex/UUID identifiers.

use crate::workspace::{require_visible, scope};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use unisync_core::{
    mask_secret_preview, BatchShieldReport, ClipKindFilter, ShelfSearchFilter, ShieldRule,
    ShieldSeverity, ShieldVerdict, TeamCircleStatus, TeamCircleView, TeamDispatchBatchReceipt,
    TeamDispatchDeviceReceipt, TeamDispatchDirection, TeamDispatchItemRow, TeamDispatchPlan,
    TeamDispatchRoute, TeamDispatchRow, TeamDispatchStatus, TeamMemberDeviceView,
    TeamMemberUserView, UniSyncEngine,
};
use unisync_protocol::{
    BatchId, DeviceId, DispatchId, PasteRecord, PasteType, PlatformKind, SpaceId, TeamCircleId,
    UserId, MAX_TEAM_DISPATCH_ITEMS,
};
use uuid::Uuid;

#[path = "multi_team.rs"]
mod multi_team;

/// Default delivery TTL when omitted by the caller (4 hours, matching Desktop "Session 4h").
const DEFAULT_TTL_SECS: u64 = 14_400;
/// Maximum delivery TTL when any item in a batch has an explicit shield override (15m Ephemeral).
const OVERRIDE_MAX_TTL_SECS: u64 = 900;
/// Default clip listing limit for `dispatch.clips`.
const DEFAULT_CLIPS_LIMIT: u32 = 50;
/// Hard ceiling on clip listing limit for `dispatch.clips`.
const MAX_CLIPS_LIMIT: u32 = 200;
/// Default batch receipt listing limit for `dispatch.receipts`.
const DEFAULT_RECEIPTS_LIMIT: usize = 20;
/// Hard ceiling on batch receipt listing limit for `dispatch.receipts`.
const MAX_RECEIPTS_LIMIT: usize = 100;
/// Default history listing limit for `dispatch.history`.
const DEFAULT_HISTORY_LIMIT: u32 = 50;
/// Hard ceiling on history listing limit for `dispatch.history`.
const MAX_HISTORY_LIMIT: u32 = 200;
/// Maximum preview text characters returned per clip in `dispatch.clips`.
const MAX_PREVIEW_CHARS: usize = 240;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ShieldPolicy {
    /// Desktop default: block `excluded_by_default` items unless explicitly listed in
    /// `overridden_secret_item_ids`; overrides narrow TTL to <= 900s and set `marked_sensitive`.
    AllowOverride,
    /// Hard-block all `excluded_by_default` items, rejecting even explicit overrides.
    Strict,
    /// Automatically drop non-overridden `excluded_by_default` items before dispatching clean items.
    ExcludeBlocked,
}

impl ShieldPolicy {
    fn as_str(self) -> &'static str {
        match self {
            Self::AllowOverride => "allow_override",
            Self::Strict => "strict",
            Self::ExcludeBlocked => "exclude_blocked",
        }
    }

    fn parse(raw: Option<&str>) -> Result<Self, String> {
        match raw.map(str::trim).filter(|s| !s.is_empty()) {
            None => Ok(Self::AllowOverride),
            Some(s) if s.eq_ignore_ascii_case("allow_override") => Ok(Self::AllowOverride),
            Some(s) if s.eq_ignore_ascii_case("strict") => Ok(Self::Strict),
            Some(s) if s.eq_ignore_ascii_case("exclude_blocked") => Ok(Self::ExcludeBlocked),
            Some(other) => Err(format!(
                "invalid shield_policy '{other}': expected one of allow_override, strict, exclude_blocked"
            )),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HistoryDirectionFilter {
    Outgoing,
    Incoming,
    All,
}

impl HistoryDirectionFilter {
    fn parse(raw: Option<&str>) -> Result<Self, String> {
        match raw.map(str::trim).filter(|s| !s.is_empty()) {
            None => Ok(Self::Outgoing),
            Some(s) if s.eq_ignore_ascii_case("outgoing") => Ok(Self::Outgoing),
            Some(s) if s.eq_ignore_ascii_case("incoming") => Ok(Self::Incoming),
            Some(s) if s.eq_ignore_ascii_case("all") => Ok(Self::All),
            Some(other) => Err(format!(
                "invalid direction '{other}': expected one of outgoing, incoming, all"
            )),
        }
    }

    fn matches(self, dir: TeamDispatchDirection) -> bool {
        match self {
            Self::Outgoing => dir == TeamDispatchDirection::Outgoing,
            Self::Incoming => dir == TeamDispatchDirection::Incoming,
            Self::All => true,
        }
    }
}

/// Canonical workspace entrypoint for `"dispatch.<action>"` operations.
///
/// `op` receives the action suffix without the `"dispatch."` prefix (e.g. `"clips"`, `"screen"`,
/// `"send"`, `"split_route"`, `"receipts"`, `"history"`, `"cancel"`, `"retry"`).
pub(crate) async fn handle(
    engine: Arc<UniSyncEngine>,
    op: &str,
    args: Value,
) -> Result<Value, String> {
    let map = parse_args_object(args)?;
    match op {
        "clips" => handle_clips(engine, &map).await,
        "screen" => handle_screen(engine, &map).await,
        "send" => handle_send(engine, &map).await,
        "sendMultiTeam" => multi_team::send(engine, &map).await,
        "undoMultiTeam" | "multiTeamResult" => multi_team::status(&engine, op, &map),
        "split_route" => handle_split_route(engine, &map).await,
        "receipts" => handle_receipts(engine, &map).await,
        "history" => handle_history(engine, &map).await,
        "cancel" => handle_cancel(engine, &map).await,
        "retry" => handle_retry(engine, &map).await,
        other => Err(format!("unknown dispatch operation: {other}")),
    }
}

// =============================================================================
// Operation 1: dispatch.clips
// =============================================================================

async fn handle_clips(
    engine: Arc<UniSyncEngine>,
    args: &Map<String, Value>,
) -> Result<Value, String> {
    let requested_ids = parse_optional_string_list(args, "ids")?;
    if args.contains_key("ids") && requested_ids.is_none() {
        return Err("ids must be an array".into());
    }
    let query = parse_optional_string(args, "query")?
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let kind_raw = parse_optional_string(args, "kind")?;
    let kind_filter = match kind_raw
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("all"))
    {
        None => None,
        Some(raw) => Some(ClipKindFilter::from_str_loose(raw).ok_or_else(|| {
            format!(
                "invalid kind '{raw}': expected one of all, text, code, rich, url, image, file, color"
            )
        })?),
    };
    let limit = parse_optional_u64(args, "limit")?
        .map(|v| v.clamp(1, u64::from(MAX_CLIPS_LIMIT)) as u32)
        .unwrap_or(DEFAULT_CLIPS_LIMIT);

    let connected_ids: HashSet<DeviceId> = engine
        .connected_peers()
        .await
        .into_iter()
        .map(|(id, _)| id)
        .collect();

    let eng = engine.clone();
    tokio::task::spawn_blocking(move || {
        let local_user_id = eng.user_identity().user_id.to_hex();
        let local_device_id = eng.device_id();
        let spaces_enabled = eng.spaces_enabled();
        let member_names: HashMap<DeviceId, String> = eng
            .active_members()
            .into_iter()
            .map(|m| (m.device_id, m.device_name))
            .collect();

        let mut missing_ids: Vec<String> = Vec::new();
        let mut records: Vec<PasteRecord> = Vec::new();

        if let Some(ids) = requested_ids {
            let mut seen = HashSet::new();
            for raw_id in ids {
                let trimmed = raw_id.trim();
                if trimmed.is_empty() {
                    continue;
                }
                match Uuid::parse_str(trimmed) {
                    Ok(uuid) => {
                        if !seen.insert(uuid) {
                            continue;
                        }
                        if require_visible(&eng, uuid).is_err() {
                            missing_ids.push(trimmed.to_string());
                            continue;
                        }
                        match eng.storage().get_item(uuid).map_err(|e| e.to_string())? {
                            Some(rec) => records.push(rec),
                            None => missing_ids.push(trimmed.to_string()),
                        }
                    }
                    Err(_) => {
                        missing_ids.push(trimmed.to_string());
                    }
                }
            }
        } else {
            records = eng
                .search_extended(&ShelfSearchFilter {
                    query,
                    space_id: scope(&eng),
                    clip_kind: kind_filter,
                    limit,
                    ..Default::default()
                })
                .map_err(|e| e.to_string())?;
            records.retain(|rec| require_visible(&eng, rec.id).is_ok());
        }

        let ids_for_spaces: Vec<Uuid> = records.iter().map(|r| r.id).collect();
        let space_map = eng
            .storage()
            .get_items_spaces(&ids_for_spaces)
            .map_err(|e| e.to_string())?;

        let clips: Vec<Value> = records
            .iter()
            .map(|rec| {
                let space_id = space_map
                    .get(&rec.id)
                    .map(|(s, _)| *s)
                    .unwrap_or(SpaceId::Personal);
                clip_record_to_json(
                    &eng,
                    rec,
                    space_id,
                    local_device_id,
                    &connected_ids,
                    &member_names,
                )
            })
            .collect();

        Ok(json!({
            "spaces_enabled": spaces_enabled,
            "local_user_id": local_user_id,
            "local_device_id": local_device_id.to_hex(),
            "missing_ids": missing_ids,
            "clips": clips,
        }))
    })
    .await
    .map_err(|e| format!("dispatch.clips task failed: {e}"))?
}

fn blobs_available(engine: &UniSyncEngine, rec: &PasteRecord) -> bool {
    // Match extract_planned_blobs and the team streamer's exact hash lookups.
    // Availability of the clipboard's reconstructed bundle alone is insufficient.
    let available = |hash: &[u8; 32], size: u64| {
        engine.blob_store().has_blob(hash)
            || engine.storage().local_ref_paths(hash).is_ok_and(|paths| {
                paths.iter().any(|path| {
                    path.metadata()
                        .is_ok_and(|meta| meta.is_file() && meta.len() == size)
                })
            })
    };
    rec.representations
        .iter()
        .filter(|rep| rep.mime_type != unisync_core::SPILLED_MANIFEST_MIME)
        .filter_map(|rep| rep.blob_ref.as_ref())
        .all(|blob| {
            if blob.file_manifest.is_empty() {
                available(&blob.blob_hash, blob.total_size_bytes)
            } else {
                blob.file_manifest
                    .iter()
                    .filter(|entry| !entry.is_dir)
                    .all(|entry| available(&entry.blake3, entry.size_bytes))
            }
        })
}

fn check_target_space(engine: &UniSyncEngine, target: SpaceId) -> Result<(), String> {
    let state = engine.get_spaces_state();
    if state.enabled && state.work_safe && target != SpaceId::Work {
        return Err("Work Safe requires a Work target".into());
    }
    Ok(())
}

fn clip_record_to_json(
    engine: &UniSyncEngine,
    rec: &PasteRecord,
    space_id: SpaceId,
    local_device_id: DeviceId,
    connected_ids: &HashSet<DeviceId>,
    member_names: &HashMap<DeviceId, String>,
) -> Value {
    let origin_name = member_names
        .get(&rec.origin_device_id)
        .cloned()
        .unwrap_or_else(|| {
            let hex = rec.origin_device_id.to_hex();
            hex.chars().take(8).collect()
        });
    let blob_ref = rec
        .representations
        .iter()
        .filter(|r| r.rep_type == rec.primary_type)
        .find_map(|r| r.blob_ref.as_ref())
        .or_else(|| rec.representations.iter().find_map(|r| r.blob_ref.as_ref()));

    let blob_cached = blobs_available(engine, rec);
    let availability = if blob_cached {
        "local_cached"
    } else if rec.origin_device_id == local_device_id
        || connected_ids.contains(&rec.origin_device_id)
    {
        "remote_online"
    } else {
        "remote_offline"
    };

    let ocr_status = if rec.primary_type == PasteType::Image {
        if rec.ocr_text.is_some() {
            "completed"
        } else {
            "pending"
        }
    } else {
        "not_applicable"
    };

    // Run content rules before sending any preview to the native layer. The
    // separate screen operation applies the chosen target Space as well.
    let sensitive = unisync_core::screen_item(
        rec,
        &unisync_core::ShieldContext::with_spaces(space_id, space_id),
    )
    .excluded_by_default;
    let preview_text = if let Some(ref otp) = rec.otp_info {
        mask_secret_preview(&otp.code)
    } else if sensitive {
        "Sensitive item".to_string()
    } else {
        rec.plain_text_preview()
            .unwrap_or_default()
            .chars()
            .take(MAX_PREVIEW_CHARS)
            .collect()
    };

    json!({
        "id": rec.id.to_string(),
        "review_version": UniSyncEngine::team_clip_review_version(rec, space_id),
        "primary_type": format!("{:?}", rec.primary_type),
        "preview_text": preview_text,
        "file_name": blob_ref.filter(|_| !sensitive).and_then(|b| b.file_name.clone()),
        "url_title": rec.url_title.as_deref().filter(|_| !sensitive),
        "is_code_snippet": rec.is_code_snippet,
        "code_language": rec.code_language,
        "color_hex": rec.color_info.as_ref().map(|c| c.hex.clone()),
        "is_otp": rec.otp_info.is_some(),
        "otp_service": rec.otp_info.as_ref().and_then(|o| o.service_name.clone()),
        "origin_device_id": rec.origin_device_id.to_hex(),
        "origin_device_name": origin_name,
        "total_size_bytes": rec.total_size_bytes,
        "created_ms": rec.created_hlc.physical_ms,
        "updated_ms": rec.updated_hlc.physical_ms,
        "space_id": space_id_str(space_id),
        "blob_cached": blob_cached,
        "availability": availability,
        "ocr_status": ocr_status,
        "is_pinned": rec.is_pinned,
        "source_app_name": rec.source_app_name,
    })
}

// =============================================================================
// Operation 2: dispatch.screen
// =============================================================================

async fn handle_screen(
    engine: Arc<UniSyncEngine>,
    args: &Map<String, Value>,
) -> Result<Value, String> {
    let item_ids = parse_required_uuid_list(args, "item_ids", true)?;
    let target_space = parse_optional_space(args, "target_space")?;

    let eng = engine.clone();
    tokio::task::spawn_blocking(move || {
        check_target_space(&eng, target_space)?;
        for &id in &item_ids {
            require_visible(&eng, id)?;
        }
        let spaces_enabled = eng.spaces_enabled();
        let report = eng
            .screen_batch_shield(&item_ids, Some(target_space))
            .map_err(|e| e.to_string())?;
        let returned: HashSet<Uuid> = report.verdicts.iter().map(|v| v.item_id).collect();
        for &id in &item_ids {
            if !returned.contains(&id) {
                return Err(format!("clip not found: {id}"));
            }
        }
        Ok(batch_shield_report_to_json(&report, spaces_enabled))
    })
    .await
    .map_err(|e| format!("dispatch.screen task failed: {e}"))?
}

fn batch_shield_report_to_json(report: &BatchShieldReport, spaces_enabled: bool) -> Value {
    let verdicts: Vec<Value> = report.verdicts.iter().map(shield_verdict_to_json).collect();
    json!({
        "spaces_enabled": spaces_enabled,
        "clean_count": report.clean_count,
        "excluded_count": report.excluded_count,
        "pending_ocr_count": report.pending_ocr_count,
        "recommended_override_ttl_secs": OVERRIDE_MAX_TTL_SECS,
        "verdicts": verdicts,
    })
}

fn shield_verdict_to_json(verdict: &ShieldVerdict) -> Value {
    let item_id = verdict.item_id.to_string();
    let mut findings: Vec<Value> = verdict
        .matches
        .iter()
        .map(|m| {
            let (rule_id, layer) = shield_rule_meta(m.rule);
            let reason = match m.rule {
                ShieldRule::OtpCode => "Ephemeral one-time verification code detected".to_string(),
                ShieldRule::JwtOrBearer => format!("{} credential detected", m.label),
                ShieldRule::SecretCredential => format!("{} credential detected", m.label),
                ShieldRule::PasswordHeuristic => {
                    format!("{} detected by password shield", m.label)
                }
                ShieldRule::SensitiveFileOrOcr => {
                    format!("{} detected in file or screenshot OCR", m.label)
                }
                ShieldRule::PersonalSpaceGuard => {
                    "Personal Space clip auto-excluded from Team Circle dispatch (CD-19)"
                        .to_string()
                }
            };
            let severity = match m.severity {
                ShieldSeverity::Critical | ShieldSeverity::High => "block",
                ShieldSeverity::Advisory => "advisory",
            };
            json!({
                "item_id": item_id,
                "rule_id": rule_id,
                "layer": layer,
                "severity": severity,
                "label": m.label,
                "reason": reason,
                "masked_preview": m.masked_preview.clone().unwrap_or_else(|| "••••••".to_string()),
                "overridable": true,
            })
        })
        .collect();

    if verdict.pending_ocr_advisory {
        findings.push(json!({
            "item_id": item_id,
            "rule_id": "PendingOcrAdvisory",
            "layer": 5,
            "severity": "advisory",
            "label": "OCR Pending",
            "reason": "OCR still scanning — verify image before sending",
            "masked_preview": "Screenshot",
            "overridable": true,
        }));
    }

    let recommended_ttl_secs = verdict.recommended_ttl_ms.map(|ms| ms / 1_000);
    json!({
        "item_id": item_id,
        "excluded_by_default": verdict.excluded_by_default,
        "pending_ocr_advisory": verdict.pending_ocr_advisory,
        "recommended_ttl_secs": recommended_ttl_secs,
        "findings": findings,
    })
}

fn shield_rule_meta(rule: ShieldRule) -> (&'static str, u8) {
    match rule {
        ShieldRule::OtpCode => ("OtpCode", 1),
        ShieldRule::JwtOrBearer => ("JwtOrBearer", 2),
        ShieldRule::SecretCredential => ("SecretCredential", 3),
        ShieldRule::PasswordHeuristic => ("PasswordHeuristic", 4),
        ShieldRule::SensitiveFileOrOcr => ("SensitiveFileOrOcr", 5),
        ShieldRule::PersonalSpaceGuard => ("PersonalSpaceGuard", 6),
    }
}

// =============================================================================
// Operation 3: dispatch.send (Team-Wide & Individual Routing)
// =============================================================================

async fn handle_send(
    engine: Arc<UniSyncEngine>,
    args: &Map<String, Value>,
) -> Result<Value, String> {
    let team_circle_id = parse_required_team_circle_id(args, "team_circle_id")?;
    let item_ids = parse_required_uuid_list(args, "item_ids", false)?;
    if item_ids.len() > MAX_TEAM_DISPATCH_ITEMS {
        return Err(format!(
            "item_ids exceeds maximum {MAX_TEAM_DISPATCH_ITEMS} items per dispatch"
        ));
    }

    let online_only = parse_optional_bool(args, "online_only")?.unwrap_or(false);
    let requested_ttl_secs = parse_optional_u64(args, "ttl_secs")?.unwrap_or(DEFAULT_TTL_SECS);
    let note = parse_optional_trimmed_note(args, "note")?;
    let shield_policy =
        ShieldPolicy::parse(parse_optional_string(args, "shield_policy")?.as_deref())?;
    let target_space = parse_optional_space(args, "target_space")?;
    let overridden_ids = parse_optional_uuid_list(args, "overridden_secret_item_ids")?;

    let circle = load_active_circle(&engine, team_circle_id).await?;
    let raw_routes = freeze_routes(&circle, args, online_only, &item_ids, note, &overridden_ids)?;

    execute_screened_dispatch(
        engine,
        team_circle_id,
        requested_ttl_secs,
        shield_policy,
        target_space,
        DispatchReview::from_args(args, HashSet::new())?,
        raw_routes,
    )
    .await
}

fn freeze_routes(
    circle: &TeamCircleView,
    args: &Map<String, Value>,
    online_only: bool,
    items: &[Uuid],
    message: Option<String>,
    overrides: &[Uuid],
) -> Result<Vec<TeamDispatchRoute>, String> {
    let users = parse_optional_user_id_list(args, "recipient_user_ids")?.unwrap_or_default();
    let devices = parse_optional_device_id_list(args, "recipient_device_ids")?.unwrap_or_default();
    // Omitting both selectors means team-wide. An explicit but empty selection never does.
    if (args.contains_key("recipient_user_ids") && users.is_empty())
        || (args.contains_key("recipient_device_ids") && devices.is_empty())
    {
        return Err("Select at least one recipient for each supplied selector".into());
    }
    Ok(resolve_send_targets(circle, &users, &devices, online_only)?
        .into_iter()
        .map(|(user_id, device_ids)| TeamDispatchRoute {
            recipient_user_id: user_id,
            recipient_device_ids: device_ids,
            item_ids: items.to_vec(),
            note: message.clone(),
            overridden_secret_item_ids: overrides.to_vec(),
        })
        .collect())
}

fn resolve_send_targets(
    circle: &TeamCircleView,
    recipient_user_ids: &[UserId],
    recipient_device_ids: &[DeviceId],
    online_only: bool,
) -> Result<Vec<(UserId, Vec<DeviceId>)>, String> {
    let member_by_uid: HashMap<UserId, &TeamMemberUserView> = circle
        .members
        .iter()
        .filter(|m| !m.is_self)
        .map(|m| (m.user_id, m))
        .collect();
    let mut owner_by_did: HashMap<DeviceId, (UserId, &TeamMemberDeviceView)> = HashMap::new();
    for m in member_by_uid.values() {
        for d in m.devices.iter().filter(|d| !d.is_self) {
            owner_by_did.insert(d.device_id, (m.user_id, d));
        }
    }

    for &uid in recipient_user_ids {
        if !member_by_uid.contains_key(&uid) {
            return Err(format!(
                "recipient_user_id {} is not an active member of this Team Circle",
                uid.to_hex()
            ));
        }
    }
    let allowed_users: Option<HashSet<UserId>> = if recipient_user_ids.is_empty() {
        None
    } else {
        Some(recipient_user_ids.iter().copied().collect())
    };

    if !recipient_device_ids.is_empty() {
        let mut grouped: HashMap<UserId, Vec<DeviceId>> = HashMap::new();
        let mut user_order: Vec<UserId> = Vec::new();
        for &did in recipient_device_ids {
            let Some(&(owner_uid, device)) = owner_by_did.get(&did) else {
                return Err(format!(
                    "recipient_device_id {} is not an active device in this Team Circle",
                    did.to_hex()
                ));
            };
            if online_only && !device.online {
                return Err(
                    "A selected recipient went offline. Refresh and review recipients.".into(),
                );
            }
            if let Some(ref allowed) = allowed_users {
                if !allowed.contains(&owner_uid) {
                    return Err(format!(
                        "recipient_device_id {} does not belong to any specified recipient_user_ids",
                        did.to_hex()
                    ));
                }
            }
            if !grouped.contains_key(&owner_uid) {
                user_order.push(owner_uid);
            }
            grouped.entry(owner_uid).or_default().push(did);
        }
        if recipient_user_ids
            .iter()
            .any(|id| !grouped.contains_key(id))
        {
            return Err("Choose a device for every selected recipient".into());
        }
        return Ok(user_order
            .into_iter()
            .filter_map(|uid| grouped.remove(&uid).map(|devs| (uid, devs)))
            .collect());
    }

    if !recipient_user_ids.is_empty() {
        let mut targets = Vec::with_capacity(recipient_user_ids.len());
        for &uid in recipient_user_ids {
            let member = member_by_uid[&uid];
            let devs: Vec<DeviceId> = member
                .devices
                .iter()
                .filter(|d| !online_only || d.online)
                .map(|d| d.device_id)
                .collect();
            if devs.is_empty() {
                if online_only {
                    return Err(format!(
                        "recipient {} has no online devices in this Team Circle",
                        member.display_name
                    ));
                }
                return Err(format!(
                    "recipient {} has no active devices in this Team Circle",
                    member.display_name
                ));
            }
            targets.push((uid, devs));
        }
        return Ok(targets);
    }

    // Team-wide send: target all active non-self members of the circle.
    let non_self: Vec<&TeamMemberUserView> = circle.members.iter().filter(|m| !m.is_self).collect();
    if non_self.is_empty() {
        return Err("No other team members in this Team Circle".to_string());
    }

    let mut targets = Vec::new();
    for member in non_self {
        let devs: Vec<DeviceId> = member
            .devices
            .iter()
            .filter(|d| !online_only || d.online)
            .map(|d| d.device_id)
            .collect();
        if !devs.is_empty() {
            targets.push((member.user_id, devs));
        }
    }
    if targets.is_empty() {
        if online_only {
            return Err("No online teammate devices available in this Team Circle".to_string());
        }
        return Err("No target devices available in this Team Circle".to_string());
    }
    Ok(targets)
}

// =============================================================================
// Operation 4: dispatch.split_route (Multi-Route Selective Batch Dispatch)
// =============================================================================

async fn handle_split_route(
    engine: Arc<UniSyncEngine>,
    args: &Map<String, Value>,
) -> Result<Value, String> {
    let team_circle_id = parse_required_team_circle_id(args, "team_circle_id")?;
    let requested_ttl_secs = parse_optional_u64(args, "ttl_secs")?.unwrap_or(DEFAULT_TTL_SECS);
    let shield_policy =
        ShieldPolicy::parse(parse_optional_string(args, "shield_policy")?.as_deref())?;
    let target_space = parse_optional_space(args, "target_space")?;
    let top_overridden: HashSet<Uuid> =
        parse_optional_uuid_list(args, "overridden_secret_item_ids")?
            .into_iter()
            .collect();

    let routes_val = args
        .get("routes")
        .ok_or_else(|| "missing required field: routes".to_string())?;
    let routes_arr = routes_val
        .as_array()
        .ok_or_else(|| "routes must be a JSON array".to_string())?;
    if routes_arr.is_empty() {
        return Err("routes must contain at least one recipient route".to_string());
    }

    let circle = load_active_circle(&engine, team_circle_id).await?;
    let member_by_uid: HashMap<UserId, &TeamMemberUserView> = circle
        .members
        .iter()
        .filter(|m| !m.is_self)
        .map(|m| (m.user_id, m))
        .collect();

    let mut parsed_routes = Vec::with_capacity(routes_arr.len());
    for (idx, entry) in routes_arr.iter().enumerate() {
        let obj = entry
            .as_object()
            .ok_or_else(|| format!("routes[{idx}] must be a JSON object"))?;
        let recipient_user_id = parse_required_user_id(obj, "recipient_user_id")
            .map_err(|e| format!("routes[{idx}].{e}"))?;
        let Some(member) = member_by_uid.get(&recipient_user_id) else {
            return Err(format!(
                "routes[{idx}].recipient_user_id {} is not an active member of this Team Circle",
                recipient_user_id.to_hex()
            ));
        };

        let recipient_device_ids = parse_required_device_id_list(obj, "recipient_device_ids")
            .map_err(|e| format!("routes[{idx}].{e}"))?;
        let member_dev_set: HashSet<DeviceId> =
            member.devices.iter().map(|d| d.device_id).collect();
        for &did in &recipient_device_ids {
            if !member_dev_set.contains(&did) {
                return Err(format!(
                    "routes[{idx}].recipient_device_ids contains device {} that does not belong to user {}",
                    did.to_hex(),
                    recipient_user_id.to_hex()
                ));
            }
        }

        let item_ids = parse_required_uuid_list(obj, "item_ids", false)
            .map_err(|e| format!("routes[{idx}].{e}"))?;
        if item_ids.len() > MAX_TEAM_DISPATCH_ITEMS {
            return Err(format!(
                "routes[{idx}].item_ids exceeds maximum {MAX_TEAM_DISPATCH_ITEMS} items per route"
            ));
        }

        let note =
            parse_optional_trimmed_note(obj, "note").map_err(|e| format!("routes[{idx}].{e}"))?;
        let route_overridden = parse_optional_uuid_list(obj, "overridden_secret_item_ids")
            .map_err(|e| format!("routes[{idx}].{e}"))?;

        parsed_routes.push(TeamDispatchRoute {
            recipient_user_id,
            recipient_device_ids,
            item_ids,
            note,
            overridden_secret_item_ids: route_overridden,
        });
    }

    execute_screened_dispatch(
        engine,
        team_circle_id,
        requested_ttl_secs,
        shield_policy,
        target_space,
        DispatchReview::from_args(args, top_overridden)?,
        parsed_routes,
    )
    .await
}

// =============================================================================
// Shared Real 6-Layer Shield Screening + Engine Dispatch Execution
// =============================================================================

#[derive(Clone)]
struct DispatchReview {
    overrides: HashSet<Uuid>,
    versions: HashMap<Uuid, String>,
    require_completed_ocr: bool,
    online_only: bool,
}

impl DispatchReview {
    fn from_args(args: &Map<String, Value>, overrides: HashSet<Uuid>) -> Result<Self, String> {
        let mut versions = HashMap::new();
        if let Some(map) = args.get("review_versions").and_then(Value::as_object) {
            for (key, value) in map {
                let id = Uuid::parse_str(key).map_err(|_| "Invalid reviewed clip ID")?;
                let version = value
                    .as_str()
                    .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
                    .ok_or("Invalid reviewed clip version")?;
                if versions.insert(id, version.to_owned()).is_some() {
                    return Err("Ambiguous reviewed clip version".into());
                }
            }
        }
        Ok(Self {
            overrides,
            versions,
            require_completed_ocr: false,
            online_only: parse_optional_bool(args, "online_only")?.unwrap_or(false),
        })
    }
}

async fn execute_screened_dispatch(
    engine: Arc<UniSyncEngine>,
    team_circle_id: TeamCircleId,
    requested_ttl_secs: u64,
    shield_policy: ShieldPolicy,
    target_space: SpaceId,
    review: DispatchReview,
    raw_routes: Vec<TeamDispatchRoute>,
) -> Result<Value, String> {
    // 1. Collect all unique item IDs in deterministic order.
    let mut unique_ids = Vec::new();
    let mut seen_ids = HashSet::new();
    for route in &raw_routes {
        for &id in &route.item_ids {
            if seen_ids.insert(id) {
                unique_ids.push(id);
            }
        }
    }
    if unique_ids.is_empty() {
        return Err("No items selected for dispatch".to_string());
    }

    // 2. Verify all source clips exist and run real 6-Layer Sensitive Item Shield screening.
    let eng_screen = engine.clone();
    let ids_to_screen = unique_ids.clone();
    let verdicts_by_id: HashMap<Uuid, ShieldVerdict> = tokio::task::spawn_blocking(move || {
        check_target_space(&eng_screen, target_space)?;
        for &id in &ids_to_screen {
            require_visible(&eng_screen, id)?;
        }
        let report = eng_screen
            .screen_batch_shield(&ids_to_screen, Some(target_space))
            .map_err(|e| e.to_string())?;
        Ok::<_, String>(
            report
                .verdicts
                .into_iter()
                .map(|v| (v.item_id, v))
                .collect(),
        )
    })
    .await
    .map_err(|e| format!("shield screening task failed: {e}"))??;

    // 3. Enforce shield policy on every route without ever silently bypassing it.
    let mut final_routes = Vec::with_capacity(raw_routes.len());
    let mut blocked_descriptions: Vec<String> = Vec::new();
    let mut blocked_seen: HashSet<Uuid> = HashSet::new();
    let mut excluded_item_ids: Vec<Uuid> = Vec::new();
    let mut excluded_seen: HashSet<Uuid> = HashSet::new();
    let mut any_overridden = false;

    for route in raw_routes {
        let mut route_override_set: HashSet<Uuid> = review.overrides.clone();
        for id in &route.overridden_secret_item_ids {
            route_override_set.insert(*id);
        }

        let mut kept_items = Vec::with_capacity(route.item_ids.len());
        let mut kept_overrides = Vec::new();

        for &item_id in &route.item_ids {
            let Some(verdict) = verdicts_by_id.get(&item_id) else {
                return Err(format!("Clip {item_id} not found for shield screening"));
            };
            if review.require_completed_ocr && verdict.pending_ocr_advisory {
                return Err("OCR still pending. Review the image after scanning.".into());
            }
            let is_blocked = verdict.excluded_by_default;
            let is_overridden = route_override_set.contains(&item_id);

            if is_blocked {
                match shield_policy {
                    ShieldPolicy::Strict => {
                        if blocked_seen.insert(item_id) {
                            blocked_descriptions.push(format_blocked_item(item_id, Some(verdict)));
                        }
                    }
                    ShieldPolicy::AllowOverride => {
                        if is_overridden {
                            kept_items.push(item_id);
                            kept_overrides.push(item_id);
                            any_overridden = true;
                        } else if blocked_seen.insert(item_id) {
                            blocked_descriptions.push(format_blocked_item(item_id, Some(verdict)));
                        }
                    }
                    ShieldPolicy::ExcludeBlocked => {
                        if is_overridden {
                            kept_items.push(item_id);
                            kept_overrides.push(item_id);
                            any_overridden = true;
                        } else if excluded_seen.insert(item_id) {
                            excluded_item_ids.push(item_id);
                        }
                    }
                }
            } else {
                kept_items.push(item_id);
                if is_overridden {
                    kept_overrides.push(item_id);
                    any_overridden = true;
                }
            }
        }

        if !kept_items.is_empty() {
            final_routes.push(TeamDispatchRoute {
                recipient_user_id: route.recipient_user_id,
                recipient_device_ids: route.recipient_device_ids,
                item_ids: kept_items,
                note: route.note,
                overridden_secret_item_ids: kept_overrides,
            });
        }
    }

    if !blocked_descriptions.is_empty() {
        return Err(format!(
            "Blocked by 6-Layer Sensitive Item Shield (policy={}): {}",
            shield_policy.as_str(),
            blocked_descriptions.join("; ")
        ));
    }

    if final_routes.is_empty() {
        return Err(
            "All selected items were excluded by 6-Layer Sensitive Item Shield; nothing to dispatch"
                .to_string(),
        );
    }

    // 4. Desktop parity: narrow TTL to <= 15m Ephemeral whenever any secret item is overridden.
    let effective_ttl_secs = if any_overridden {
        if requested_ttl_secs == 0 {
            OVERRIDE_MAX_TTL_SECS
        } else {
            requested_ttl_secs.min(OVERRIDE_MAX_TTL_SECS)
        }
    } else {
        requested_ttl_secs
    };

    // Resolve the roster again after screening. A stale device must never broaden
    // the route to its owner or to the rest of the circle, including on retry.
    let eng = engine.clone();
    let final_routes = tokio::task::spawn_blocking(move || {
        let circle = active_circle(&eng, team_circle_id)?;
        let mut checked = HashSet::new();
        check_target_space(&eng, target_space)?;
        for route in &final_routes {
            let member = circle
                .members
                .iter()
                .find(|m| !m.is_self && m.user_id == route.recipient_user_id)
                .ok_or("Recipient is no longer an active teammate")?;
            if route.recipient_device_ids.is_empty()
                || route.recipient_device_ids.iter().any(|id| {
                    !member
                        .devices
                        .iter()
                        .any(|d| !d.is_self && d.device_id == *id && (!review.online_only || d.online))
                })
            {
                return Err("Recipient devices changed. Refresh and review the route.".to_string());
            }
            for &id in &route.item_ids {
                if !checked.insert(id) {
                    continue;
                }
                require_visible(&eng, id)?;
                let rec = eng
                    .storage()
                    .get_item(id)
                    .map_err(|e| e.to_string())?
                    .ok_or("Clip unavailable")?;
                if !blobs_available(&eng, &rec) {
                    return Err(
                        "Download the full attachment in Clipboard, then refresh Dispatch."
                            .to_string(),
                    );
                }
            }
        }
        Ok(final_routes)
    })
    .await
    .map_err(|e| format!("dispatch validation task failed: {e}"))??;

    let core_plan = TeamDispatchPlan {
        team_circle_id,
        ttl_secs: effective_ttl_secs,
        routes: final_routes,
    };

    let receipt = engine
        .dispatch_reviewed_team_batch(core_plan, review.versions, target_space)
        .await
        .map_err(|e| e.to_string())?;

    let excluded_strings: Vec<String> = excluded_item_ids
        .into_iter()
        .map(|u| u.to_string())
        .collect();
    Ok(batch_receipt_to_json(&receipt, excluded_strings))
}

fn format_blocked_item(item_id: Uuid, verdict: Option<&ShieldVerdict>) -> String {
    let labels: Vec<String> = verdict
        .map(|v| {
            v.matches
                .iter()
                .filter(|m| matches!(m.severity, ShieldSeverity::Critical | ShieldSeverity::High))
                .map(|m| m.label.clone())
                .collect()
        })
        .unwrap_or_default();
    if labels.is_empty() {
        item_id.to_string()
    } else {
        format!("{item_id} [{}]", labels.join(", "))
    }
}

// =============================================================================
// Operation 5: dispatch.receipts (Live + Persisted Batch Receipt Matrices)
// =============================================================================

async fn handle_receipts(
    engine: Arc<UniSyncEngine>,
    args: &Map<String, Value>,
) -> Result<Value, String> {
    let team_circle_id = parse_optional_team_circle_id(args, "team_circle_id")?;
    let batch_id_filter = parse_optional_uuid(args, "batch_id")?.map(BatchId);
    let limit = parse_optional_u64(args, "limit")?
        .map(|v| v.clamp(1, MAX_RECEIPTS_LIMIT as u64) as usize)
        .unwrap_or(DEFAULT_RECEIPTS_LIMIT);

    let eng = engine.clone();
    tokio::task::spawn_blocking(move || {
        let circle_names = active_circle_names(&eng, team_circle_id)?;
        let mut by_batch_id: HashMap<BatchId, TeamDispatchBatchReceipt> = eng
            .list_recent_team_receipts(team_circle_id)
            .into_iter()
            .filter(|b| circle_names.contains_key(&b.team_circle_id))
            .filter(|b| batch_id_filter.is_none_or(|wanted| b.batch_id == wanted))
            .map(|b| (b.batch_id, b))
            .collect();

        // Hydrate persisted batches from SQLCipher so receipts survive restarts and specific
        // `batch_id` lookups always reflect real persisted state.
        let persisted_rows: Vec<TeamDispatchRow> = if let Some(bid) = batch_id_filter {
            eng.storage()
                .list_dispatches_for_batch(bid)
                .map_err(|e| e.to_string())?
                .into_iter()
                .filter(|r| {
                    r.direction == TeamDispatchDirection::Outgoing
                        && circle_names.contains_key(&r.team_circle_id)
                        && team_circle_id.is_none_or(|tid| r.team_circle_id == tid)
                })
                .collect()
        } else {
            let circle_ids: Vec<TeamCircleId> = match team_circle_id {
                Some(tid) => vec![tid],
                None => circle_names.keys().copied().collect(),
            };
            let per_circle_cap = (limit.saturating_mul(8)).clamp(50, 500) as u32;
            let mut rows = Vec::new();
            for tid in circle_ids {
                let circle_rows = eng
                    .storage()
                    .list_recent_team_dispatches(tid, per_circle_cap)
                    .map_err(|e| e.to_string())?;
                rows.extend(
                    circle_rows
                        .into_iter()
                        .filter(|r| r.direction == TeamDispatchDirection::Outgoing),
                );
            }
            rows
        };

        // Group persisted rows by `batch_id` and reconstruct batches not already in live memory.
        let mut grouped: BTreeMap<Uuid, Vec<TeamDispatchRow>> = BTreeMap::new();
        for row in persisted_rows {
            if let Some(bid) = row.batch_id {
                if let Some(batch) = by_batch_id.get_mut(&bid) {
                    if let Some(device) = batch
                        .device_receipts
                        .iter_mut()
                        .find(|device| device.dispatch_id == row.dispatch_id)
                    {
                        reconcile_receipt(device, &row);
                    }
                } else {
                    grouped.entry(bid.0).or_default().push(row);
                }
            }
        }

        let mut serialized_batches: Vec<(u64, Uuid, Value)> = by_batch_id
            .into_values()
            .map(|b| {
                let created = b.created_at_ms;
                let bid = b.batch_id.0;
                (created, bid, batch_receipt_to_json(&b, Vec::new()))
            })
            .collect();

        let mut platform_cache: HashMap<TeamCircleId, HashMap<DeviceId, PlatformKind>> =
            HashMap::new();
        for (bid_uuid, mut rows) in grouped {
            if rows.is_empty() {
                continue;
            }
            rows.sort_by_key(|r| (r.created_at_ms, r.dispatch_id.0));
            let tid = rows[0].team_circle_id;
            let created_at_ms = rows.iter().map(|r| r.created_at_ms).min().unwrap_or(0);
            let ttl_secs = rows
                .first()
                .and_then(|r| {
                    r.expires_at_ms
                        .map(|exp| exp.saturating_sub(r.created_at_ms) / 1_000)
                })
                .unwrap_or(0);
            let circle_name = circle_names
                .get(&tid)
                .cloned()
                .unwrap_or_else(|| tid.to_hex());
            let platforms = platform_cache.entry(tid).or_insert_with(|| {
                eng.storage()
                    .list_team_member_devices(tid)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|d| (d.device_id, d.platform))
                    .collect()
            });

            let batch_json = persisted_batch_to_json(
                BatchId(bid_uuid),
                tid,
                &circle_name,
                created_at_ms,
                ttl_secs,
                &rows,
                platforms,
            );
            serialized_batches.push((created_at_ms, bid_uuid, batch_json));
        }

        serialized_batches.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
        serialized_batches.truncate(limit);

        let serialized: Vec<Value> = serialized_batches.into_iter().map(|(_, _, v)| v).collect();
        Ok(json!({ "batches": serialized }))
    })
    .await
    .map_err(|e| format!("dispatch.receipts task failed: {e}"))?
}

// =============================================================================
// Operation 6: dispatch.history (Persisted SQLCipher Dispatch Ledger)
// =============================================================================

async fn handle_history(
    engine: Arc<UniSyncEngine>,
    args: &Map<String, Value>,
) -> Result<Value, String> {
    let team_circle_id = parse_optional_team_circle_id(args, "team_circle_id")?;
    let direction =
        HistoryDirectionFilter::parse(parse_optional_string(args, "direction")?.as_deref())?;
    let limit = parse_optional_u64(args, "limit")?
        .map(|v| v.clamp(1, u64::from(MAX_HISTORY_LIMIT)) as u32)
        .unwrap_or(DEFAULT_HISTORY_LIMIT);
    let include_items = parse_optional_bool(args, "include_items")?.unwrap_or(false);

    let eng = engine.clone();
    tokio::task::spawn_blocking(move || {
        let circle_names = active_circle_names(&eng, team_circle_id)?;

        let live_by_dispatch: HashMap<DispatchId, TeamDispatchDeviceReceipt> = eng
            .list_recent_team_receipts(team_circle_id)
            .into_iter()
            .filter(|b| circle_names.contains_key(&b.team_circle_id))
            .flat_map(|b| b.device_receipts.into_iter())
            .map(|d| (d.dispatch_id, d))
            .collect();

        let target_circles: Vec<TeamCircleId> = match team_circle_id {
            Some(tid) => vec![tid],
            None => circle_names.keys().copied().collect(),
        };

        let fetch_limit = if direction == HistoryDirectionFilter::All {
            limit
        } else {
            limit.saturating_mul(2).min(500)
        };

        let mut rows: Vec<TeamDispatchRow> = Vec::new();
        for tid in target_circles {
            let circle_rows = eng
                .storage()
                .list_recent_team_dispatches(tid, fetch_limit)
                .map_err(|e| e.to_string())?;
            rows.extend(
                circle_rows
                    .into_iter()
                    .filter(|r| direction.matches(r.direction)),
            );
        }

        rows.sort_by(|a, b| {
            b.created_at_ms
                .cmp(&a.created_at_ms)
                .then_with(|| b.dispatch_id.0.cmp(&a.dispatch_id.0))
        });
        rows.truncate(limit as usize);

        let mut dispatches = Vec::with_capacity(rows.len());
        for row in rows {
            let circle_name = circle_names
                .get(&row.team_circle_id)
                .cloned()
                .unwrap_or_else(|| row.team_circle_id.to_hex());
            let live = live_by_dispatch.get(&row.dispatch_id);
            let items = if include_items {
                Some(
                    eng.storage()
                        .list_dispatch_items(row.dispatch_id)
                        .map_err(|e| e.to_string())?,
                )
            } else {
                None
            };
            dispatches.push(history_row_to_json(
                &eng,
                &row,
                &circle_name,
                live,
                items.as_deref(),
            ));
        }

        Ok(json!({ "dispatches": dispatches }))
    })
    .await
    .map_err(|e| format!("dispatch.history task failed: {e}"))?
}

fn history_row_to_json(
    engine: &UniSyncEngine,
    row: &TeamDispatchRow,
    team_circle_name: &str,
    live: Option<&TeamDispatchDeviceReceipt>,
    items: Option<&[TeamDispatchItemRow]>,
) -> Value {
    let use_live = live.filter(|l| prefer_live(l, row));
    let status = use_live.map(|l| l.status).unwrap_or(row.status);
    let state = dispatch_state_str(status);
    let accepted_item_count = use_live
        .map(|l| l.accepted_item_count)
        .unwrap_or(row.accepted_items);
    let transferred_bytes = use_live
        .map(|l| l.transferred_bytes)
        .unwrap_or(row.transferred_bytes);
    let updated_at_ms = use_live
        .map(|l| l.updated_at_ms)
        .unwrap_or(row.updated_at_ms);
    let blake3_receipt = use_live
        .and_then(|l| l.blake3_receipt.clone())
        .or_else(|| row.aggregate_blake3.map(hex::encode));
    let error = use_live
        .and_then(|l| l.error.clone())
        .or_else(|| row.error_reason.clone())
        .or_else(|| (status == TeamDispatchStatus::Expired).then(|| "expired".to_string()));

    let mut obj = json!({
        "dispatch_id": row.dispatch_id.0.to_string(),
        "batch_id": row.batch_id.map(|b| b.0.to_string()),
        "team_circle_id": row.team_circle_id.to_hex(),
        "team_circle_name": team_circle_name,
        "direction": row.direction.as_str(),
        "sender_user_id": row.sender_user_id.to_hex(),
        "sender_user_name": row.sender_user_name,
        "sender_device_id": row.sender_device_id.to_hex(),
        "sender_device_name": row.sender_device_name,
        "recipient_user_id": row.recipient_user_id.to_hex(),
        "recipient_user_name": row.recipient_user_name,
        "recipient_initials": compute_initials(&row.recipient_user_name),
        "recipient_device_id": row.recipient_device_id.to_hex(),
        "recipient_device_name": row.recipient_device_name,
        "state": state,
        "cancellable": is_cancellable_status(status),
        "retryable": row.direction == TeamDispatchDirection::Outgoing && is_retryable_status(status),
        // Incoming content is only revealed through Team Inbox consent.
        "note": Value::Null,
        "item_count": row.total_items,
        "accepted_item_count": accepted_item_count,
        "total_bytes": row.total_bytes,
        "transferred_bytes": transferred_bytes,
        "blake3_receipt": blake3_receipt,
        "error": error,
        "expires_at_ms": row.expires_at_ms,
        "created_at_ms": row.created_at_ms,
        "updated_at_ms": updated_at_ms,
    });

    if let Some(item_rows) = items {
        let mut show_note = row.direction == TeamDispatchDirection::Outgoing
            && item_rows.len() == row.total_items as usize
            && !item_rows.is_empty()
            && status != TeamDispatchStatus::Expired;
        let serialized_items: Vec<Value> = item_rows
            .iter()
            .map(|it| {
                // Persisted titles are raw previews. Both incoming and outgoing
                // manifests may be sensitive, even after the source is removed.
                let sensitive = it.sender_overridden_secret || it.summary.marked_sensitive;
                let hidden = row.direction != TeamDispatchDirection::Outgoing
                    || status == TeamDispatchStatus::Expired
                    || it.source_paste_id.is_none_or(|id| require_visible(engine, id).is_err()
                        || engine.storage().get_item(id).ok().flatten().is_none_or(|rec| rec.content_hash != it.content_hash));
                show_note &= !hidden && !sensitive;
                let title = if sensitive { "Sensitive item" } else if hidden { "Unavailable item" } else { it.title_preview.as_str() };
                json!({
                    "item_index": it.item_index,
                    "team_item_id": it.team_item_id.to_string(),
                    "source_paste_id": it.source_paste_id.filter(|_| !hidden).map(|u| u.to_string()),
                    "primary_type": format!("{:?}", it.primary_type),
                    "title_preview": title,
                    "total_size_bytes": it.total_size_bytes,
                    "sender_overridden_secret": sensitive,
                    "decision": it.decision.as_str(),
                })
            })
            .collect();
        if let Some(map) = obj.as_object_mut() {
            if show_note {
                map.insert("note".into(), json!(row.note));
            }
            map.insert("items".to_string(), Value::Array(serialized_items));
        }
    }

    obj
}

// =============================================================================
// Operation 7: dispatch.cancel
// =============================================================================

async fn handle_cancel(
    engine: Arc<UniSyncEngine>,
    args: &Map<String, Value>,
) -> Result<Value, String> {
    let dispatch_uuid = parse_required_uuid(args, "dispatch_id")?;
    let dispatch_id = DispatchId(dispatch_uuid);

    // Verify dispatch exists and is not already in a terminal state before cancelling.
    let eng_lookup = engine.clone();
    let current_status =
        tokio::task::spawn_blocking(move || find_dispatch_status(&eng_lookup, dispatch_id))
            .await
            .map_err(|e| format!("dispatch lookup task failed: {e}"))??;

    let Some(status) = current_status else {
        return Err(format!("dispatch not found: {dispatch_uuid}"));
    };
    if !is_cancellable_status(status) {
        return Err(format!(
            "cannot cancel dispatch {dispatch_uuid} in terminal state {}",
            dispatch_state_str(status)
        ));
    }

    engine
        .cancel_team_dispatch(dispatch_id)
        .await
        .map_err(|e| e.to_string())?;

    // Re-read real updated state from engine / storage (never fabricate timestamps or state).
    let eng_after = engine.clone();
    let (state, error, updated_at_ms) = tokio::task::spawn_blocking(move || {
        if let Some(live) = find_live_device_receipt(&eng_after, dispatch_id) {
            return Ok::<_, String>((
                dispatch_state_str(live.status),
                live.error,
                live.updated_at_ms,
            ));
        }
        if let Some(row) = find_persisted_dispatch_row(&eng_after, dispatch_id)? {
            return Ok((
                dispatch_state_str(row.status),
                row.error_reason,
                row.updated_at_ms,
            ));
        }
        Err(format!("dispatch {dispatch_uuid} not found after cancel"))
    })
    .await
    .map_err(|e| format!("dispatch post-cancel lookup failed: {e}"))??;

    Ok(json!({
        "dispatch_id": dispatch_uuid.to_string(),
        "cancelled": state == "Cancelled",
        "state": state,
        "error": error,
        "updated_at_ms": updated_at_ms,
    }))
}

// =============================================================================
// Operation 8: dispatch.retry
// =============================================================================

async fn handle_retry(
    engine: Arc<UniSyncEngine>,
    args: &Map<String, Value>,
) -> Result<Value, String> {
    let dispatch_uuid = parse_required_uuid(args, "dispatch_id")?;
    let dispatch_id = DispatchId(dispatch_uuid);
    let requested_ttl_secs = parse_optional_u64(args, "ttl_secs")?;

    let eng_lookup = engine.clone();
    let (row, items, live_status, versions, target) = tokio::task::spawn_blocking(move || {
        let mut versions = HashMap::new();
        let mut target = None;
        let Some(row) = find_persisted_dispatch_row(&eng_lookup, dispatch_id)? else {
            return Err(format!("dispatch not found: {dispatch_uuid}"));
        };
        let items = eng_lookup
            .storage()
            .list_dispatch_items(dispatch_id)
            .map_err(|e| e.to_string())?;
        if row.direction == TeamDispatchDirection::Outgoing {
            let reviewed = eng_lookup
                .storage()
                .dispatch_review_spaces(dispatch_id)
                .map_err(|_| "Cannot verify the original dispatch. Review and send again.")?;
            if items.len() != row.total_items as usize {
                return Err(
                    "Incomplete dispatch manifest. Review the items and send again.".into(),
                );
            }
            for item in &items {
                let id = item.source_paste_id.ok_or("Original clip unavailable")?;
                require_visible(&eng_lookup, id)?;
                let source = eng_lookup
                    .storage()
                    .get_item(id)
                    .map_err(|e| e.to_string())?
                    .ok_or("Original clip unavailable")?;
                let space = eng_lookup
                    .get_item_space_info(id)
                    .map_err(|_| "Original clip unavailable")?
                    .space_id;
                versions.insert(id, UniSyncEngine::team_clip_review_version(&source, space));
                // Never infer a destination from the current Space or reuse a Shield exception.
                let &(original, destination) = reviewed
                    .get(&item.item_index)
                    .ok_or("The original Spaces are unavailable. Review and send again.")?;
                if space != original || target.is_some_and(|previous| previous != destination) {
                    return Err("A Space changed. Review the items and send again.".into());
                }
                target = Some(destination);
                if item.sender_overridden_secret {
                    return Err("Review sensitive items again before sending.".into());
                }
                if source.content_hash != item.content_hash {
                    return Err("A clip changed. Review the items and send again.".into());
                }
            }
        }
        let live_status = find_live_device_receipt(&eng_lookup, dispatch_id)
            .filter(|r| prefer_live(r, &row))
            .map(|r| r.status);
        Ok((row, items, live_status, versions, target))
    })
    .await
    .map_err(|e| format!("dispatch retry lookup failed: {e}"))??;

    if row.direction != TeamDispatchDirection::Outgoing {
        return Err(format!(
            "cannot retry incoming dispatch {dispatch_uuid}; only outgoing dispatches can be retried"
        ));
    }

    let effective_status = live_status.unwrap_or(row.status);
    if !is_retryable_status(effective_status) {
        return Err(format!(
            "dispatch {dispatch_uuid} in state {} cannot be retried",
            dispatch_state_str(effective_status)
        ));
    }

    if items.is_empty() {
        return Err(format!(
            "dispatch {dispatch_uuid} has no recorded items to retry"
        ));
    }

    let mut item_ids = Vec::with_capacity(items.len());
    for it in &items {
        let Some(src_id) = it.source_paste_id else {
            return Err(format!(
                "dispatch {dispatch_uuid} item {} has no source clip ID",
                it.item_index
            ));
        };
        item_ids.push(src_id);
    }

    let default_ttl = row
        .expires_at_ms
        .map(|exp| exp.saturating_sub(row.created_at_ms) / 1_000)
        .filter(|&secs| secs > 0)
        .unwrap_or(DEFAULT_TTL_SECS);
    let base_ttl = requested_ttl_secs.unwrap_or(default_ttl);

    let mut response = execute_screened_dispatch(
        engine.clone(),
        row.team_circle_id,
        base_ttl,
        ShieldPolicy::Strict,
        target.ok_or("Review the items and send again.")?,
        DispatchReview {
            overrides: HashSet::new(),
            versions,
            require_completed_ocr: false,
            online_only: false,
        },
        vec![TeamDispatchRoute {
            recipient_user_id: row.recipient_user_id,
            recipient_device_ids: vec![row.recipient_device_id],
            item_ids,
            note: row.note,
            overridden_secret_item_ids: Vec::new(),
        }],
    )
    .await?;

    if let Some(obj) = response.as_object_mut() {
        obj.insert(
            "retried_from_dispatch_id".to_string(),
            Value::String(dispatch_uuid.to_string()),
        );
    }
    Ok(response)
}

// =============================================================================
// Shared Lookup, Conversion & Formatting Helpers
// =============================================================================

fn active_circles(engine: &UniSyncEngine) -> Result<Vec<TeamCircleView>, String> {
    // list_team_circles filters expired circles and returns only active users and devices.
    Ok(engine
        .list_team_circles()
        .map_err(|e| e.to_string())?
        .into_iter()
        .filter(|c| {
            c.status == TeamCircleStatus::Active
                && c.members
                    .iter()
                    .any(|m| m.is_self && m.devices.iter().any(|d| d.is_self))
        })
        .collect())
}

fn active_circle(engine: &UniSyncEngine, id: TeamCircleId) -> Result<TeamCircleView, String> {
    active_circles(engine)?
        .into_iter()
        .find(|c| c.team_circle_id == id)
        .ok_or_else(|| "Team Circle not found or inactive".into())
}

fn active_circle_names(
    engine: &UniSyncEngine,
    requested: Option<TeamCircleId>,
) -> Result<HashMap<TeamCircleId, String>, String> {
    let names: HashMap<_, _> = active_circles(engine)?
        .into_iter()
        .filter(|c| requested.is_none_or(|id| c.team_circle_id == id))
        .map(|c| (c.team_circle_id, c.name))
        .collect();
    if requested.is_some() && names.is_empty() {
        return Err("Team Circle not found or inactive".into());
    }
    Ok(names)
}

async fn load_active_circle(
    engine: &Arc<UniSyncEngine>,
    team_circle_id: TeamCircleId,
) -> Result<TeamCircleView, String> {
    let eng = engine.clone();
    tokio::task::spawn_blocking(move || active_circle(&eng, team_circle_id))
        .await
        .map_err(|e| format!("team circle lookup task failed: {e}"))?
}

fn prefer_live(live: &TeamDispatchDeviceReceipt, row: &TeamDispatchRow) -> bool {
    // Expiry and revocation can finalize a row outside the streaming task.
    live.updated_at_ms >= row.updated_at_ms
        && (live.status == row.status || is_cancellable_status(row.status))
}

fn reconcile_receipt(device: &mut TeamDispatchDeviceReceipt, row: &TeamDispatchRow) {
    if !prefer_live(device, row) {
        device.status = row.status;
        device.updated_at_ms = row.updated_at_ms;
        device.error.clone_from(&row.error_reason);
        device.accepted_item_count = row.accepted_items;
        device.transferred_bytes = row.transferred_bytes;
        device.blake3_receipt = row.aggregate_blake3.map(hex::encode);
    }
}

fn find_live_device_receipt(
    engine: &UniSyncEngine,
    dispatch_id: DispatchId,
) -> Option<TeamDispatchDeviceReceipt> {
    let circles = active_circle_names(engine, None).ok()?;
    engine
        .list_recent_team_receipts(None)
        .into_iter()
        .filter(|b| circles.contains_key(&b.team_circle_id))
        .flat_map(|b| b.device_receipts.into_iter())
        .find(|d| d.dispatch_id == dispatch_id)
}

fn find_persisted_dispatch_row(
    engine: &UniSyncEngine,
    dispatch_id: DispatchId,
) -> Result<Option<TeamDispatchRow>, String> {
    let circles = active_circle_names(engine, None)?;
    Ok(engine
        .storage()
        .get_team_dispatch(dispatch_id)
        .map_err(|e| e.to_string())?
        .filter(|row| circles.contains_key(&row.team_circle_id)))
}

fn find_dispatch_status(
    engine: &UniSyncEngine,
    dispatch_id: DispatchId,
) -> Result<Option<TeamDispatchStatus>, String> {
    let stored = find_persisted_dispatch_row(engine, dispatch_id)?;
    if let Some(live) = find_live_device_receipt(engine, dispatch_id)
        .filter(|live| stored.as_ref().is_none_or(|row| prefer_live(live, row)))
    {
        return Ok(Some(live.status));
    }
    let circles = active_circle_names(engine, None)?;
    if engine
        .list_pending_team_offers()
        .iter()
        .any(|o| o.dispatch_id == dispatch_id && circles.contains_key(&o.team_circle_id))
    {
        return Ok(Some(TeamDispatchStatus::AwaitingConsent));
    }
    Ok(stored.map(|r| r.status))
}

fn historical_platform(platform: Option<&PlatformKind>) -> &'static str {
    platform
        .map(PlatformKind::display_name)
        .unwrap_or("Unknown")
}

#[test]
fn missing_historical_platform_does_not_invent_an_os() {
    assert_eq!(historical_platform(None), "Unknown");
    assert_eq!(historical_platform(Some(&PlatformKind::Linux)), "Linux");
}

fn persisted_batch_to_json(
    batch_id: BatchId,
    team_circle_id: TeamCircleId,
    team_circle_name: &str,
    created_at_ms: u64,
    ttl_secs: u64,
    rows: &[TeamDispatchRow],
    platforms: &HashMap<DeviceId, PlatformKind>,
) -> Value {
    let progress_samples: Vec<(TeamDispatchStatus, u64, u64)> = rows
        .iter()
        .map(|r| (r.status, r.total_bytes, r.transferred_bytes))
        .collect();
    let (active_devices, total_devices, progress_percent) =
        compute_progress_from_samples(&progress_samples);

    let device_receipts: Vec<Value> = rows
        .iter()
        .map(|row| {
            let platform_label = historical_platform(platforms.get(&row.recipient_device_id));
            let error = row.error_reason.clone().or_else(|| {
                (row.status == TeamDispatchStatus::Expired).then(|| "expired".to_string())
            });
            json!({
                "dispatch_id": row.dispatch_id.0.to_string(),
                "recipient_user_id": row.recipient_user_id.to_hex(),
                "recipient_user_name": row.recipient_user_name,
                "recipient_initials": compute_initials(&row.recipient_user_name),
                "recipient_device_id": row.recipient_device_id.to_hex(),
                "recipient_device_name": row.recipient_device_name,
                "recipient_platform": platform_label,
                "item_count": row.total_items,
                "accepted_item_count": row.accepted_items,
                "total_bytes": row.total_bytes,
                "transferred_bytes": row.transferred_bytes,
                "state": dispatch_state_str(row.status),
                "cancellable": is_cancellable_status(row.status),
                "retryable": is_retryable_status(row.status),
                "blake3_receipt": row.aggregate_blake3.map(hex::encode),
                "error": error,
                "updated_at_ms": row.updated_at_ms,
            })
        })
        .collect();

    json!({
        "batch_id": batch_id.0.to_string(),
        "team_circle_id": team_circle_id.to_hex(),
        "team_circle_name": team_circle_name,
        "created_at_ms": created_at_ms,
        "ttl_secs": ttl_secs,
        "active_devices": active_devices,
        "total_devices": total_devices,
        "progress_percent": progress_percent,
        "excluded_item_ids": Vec::<String>::new(),
        "device_receipts": device_receipts,
    })
}

fn batch_receipt_to_json(
    receipt: &TeamDispatchBatchReceipt,
    excluded_item_ids: Vec<String>,
) -> Value {
    let progress_samples: Vec<(TeamDispatchStatus, u64, u64)> = receipt
        .device_receipts
        .iter()
        .map(|r| (r.status, r.total_bytes, r.transferred_bytes))
        .collect();
    let (active_devices, total_devices, progress_percent) =
        compute_progress_from_samples(&progress_samples);
    let device_receipts: Vec<Value> = receipt
        .device_receipts
        .iter()
        .map(device_receipt_to_json)
        .collect();

    json!({
        "batch_id": receipt.batch_id.0.to_string(),
        "team_circle_id": receipt.team_circle_id.to_hex(),
        "team_circle_name": receipt.team_circle_name,
        "created_at_ms": receipt.created_at_ms,
        "ttl_secs": receipt.ttl_secs,
        "active_devices": active_devices,
        "total_devices": total_devices,
        "progress_percent": progress_percent,
        "excluded_item_ids": excluded_item_ids,
        "device_receipts": device_receipts,
    })
}

fn device_receipt_to_json(r: &TeamDispatchDeviceReceipt) -> Value {
    let error = r
        .error
        .clone()
        .or_else(|| (r.status == TeamDispatchStatus::Expired).then(|| "expired".to_string()));
    json!({
        "dispatch_id": r.dispatch_id.0.to_string(),
        "recipient_user_id": r.recipient_user_id.to_hex(),
        "recipient_user_name": r.recipient_user_name,
        "recipient_initials": r.recipient_initials,
        "recipient_device_id": r.recipient_device_id.to_hex(),
        "recipient_device_name": r.recipient_device_name,
        "recipient_platform": r.recipient_platform.display_name(),
        "item_count": r.item_count,
        "accepted_item_count": r.accepted_item_count,
        "total_bytes": r.total_bytes,
        "transferred_bytes": r.transferred_bytes,
        "state": dispatch_state_str(r.status),
        "cancellable": is_cancellable_status(r.status),
        "retryable": is_retryable_status(r.status),
        "blake3_receipt": r.blake3_receipt,
        "error": error,
        "updated_at_ms": r.updated_at_ms,
    })
}

fn dispatch_state_str(status: TeamDispatchStatus) -> &'static str {
    match status {
        TeamDispatchStatus::QueuedOffline => "QueuedOffline",
        TeamDispatchStatus::Offering => "Offering",
        TeamDispatchStatus::AwaitingConsent => "AwaitingConsent",
        TeamDispatchStatus::Streaming => "Streaming",
        TeamDispatchStatus::AcceptedVerified => "AcceptedVerified",
        TeamDispatchStatus::Declined => "Declined",
        TeamDispatchStatus::Cancelled => "Cancelled",
        TeamDispatchStatus::Failed | TeamDispatchStatus::Expired => "Failed",
    }
}

fn is_cancellable_status(status: TeamDispatchStatus) -> bool {
    matches!(
        status,
        TeamDispatchStatus::QueuedOffline
            | TeamDispatchStatus::Offering
            | TeamDispatchStatus::AwaitingConsent
            | TeamDispatchStatus::Streaming
    )
}

fn is_retryable_status(status: TeamDispatchStatus) -> bool {
    matches!(
        status,
        TeamDispatchStatus::Declined
            | TeamDispatchStatus::Failed
            | TeamDispatchStatus::Cancelled
            | TeamDispatchStatus::Expired
    )
}

/// Mirrors `computeReceiptProgress` in `apps/desktop/src/TeamDispatchStudio.tsx`.
fn compute_progress_from_samples(
    samples: &[(TeamDispatchStatus, u64, u64)],
) -> (usize, usize, u64) {
    let total_devices = samples.len();
    if total_devices == 0 {
        return (0, 0, 100);
    }
    let mut active_devices = 0usize;
    let mut total_bytes = 0u64;
    let mut done_bytes = 0u64;
    let mut state_sum = 0u64;

    for &(status, item_total_bytes, transferred_bytes) in samples {
        if is_cancellable_status(status) {
            active_devices += 1;
        }
        let unit_total = item_total_bytes.max(1);
        total_bytes = total_bytes.saturating_add(unit_total);
        match status {
            TeamDispatchStatus::AcceptedVerified => {
                done_bytes = done_bytes.saturating_add(unit_total);
                state_sum += 100;
            }
            TeamDispatchStatus::Streaming => {
                done_bytes = done_bytes.saturating_add(transferred_bytes.min(item_total_bytes));
                let pct = if item_total_bytes > 0 {
                    ((transferred_bytes as f64 / item_total_bytes as f64) * 100.0).round() as u64
                } else {
                    50
                };
                state_sum += pct.min(100);
            }
            TeamDispatchStatus::AwaitingConsent | TeamDispatchStatus::Offering => {
                state_sum += 20;
            }
            TeamDispatchStatus::QueuedOffline => {}
            TeamDispatchStatus::Declined
            | TeamDispatchStatus::Failed
            | TeamDispatchStatus::Cancelled
            | TeamDispatchStatus::Expired => {
                state_sum += 100;
            }
        }
    }

    let byte_pct = if total_bytes > 0 {
        ((done_bytes as f64 / total_bytes as f64) * 100.0).round() as u64
    } else {
        0
    };
    let avg_pct = (state_sum as f64 / total_devices as f64).round() as u64;
    (
        active_devices,
        total_devices,
        byte_pct.max(avg_pct).min(100),
    )
}

fn compute_initials(name: &str) -> String {
    let parts: Vec<&str> = name.split_whitespace().filter(|p| !p.is_empty()).collect();
    if parts.is_empty() {
        return "TM".to_string();
    }
    if parts.len() == 1 {
        return parts[0].chars().take(2).collect::<String>().to_uppercase();
    }
    let first = parts[0].chars().next().unwrap_or('T');
    let last = parts[parts.len() - 1].chars().next().unwrap_or('M');
    format!("{first}{last}").to_uppercase()
}

fn space_id_str(space: SpaceId) -> &'static str {
    match space {
        SpaceId::Personal => "personal",
        SpaceId::Work => "work",
    }
}

// =============================================================================
// Strict JSON & Hex / UUID Argument Parsers
// =============================================================================

fn parse_args_object(args: Value) -> Result<Map<String, Value>, String> {
    match args {
        Value::Object(map) => Ok(map),
        Value::Null => Ok(Map::new()),
        _ => Err("args must be a JSON object".to_string()),
    }
}

fn parse_optional_string(map: &Map<String, Value>, field: &str) -> Result<Option<String>, String> {
    match map.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(format!("field '{field}' must be a string")),
    }
}

fn parse_optional_trimmed_note(
    map: &Map<String, Value>,
    field: &str,
) -> Result<Option<String>, String> {
    Ok(parse_optional_string(map, field)?
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty()))
}

fn parse_optional_bool(map: &Map<String, Value>, field: &str) -> Result<Option<bool>, String> {
    match map.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(_) => Err(format!("field '{field}' must be a boolean")),
    }
}

fn parse_optional_u64(map: &Map<String, Value>, field: &str) -> Result<Option<u64>, String> {
    match map.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(n)) => n
            .as_u64()
            .map(Some)
            .ok_or_else(|| format!("field '{field}' must be a non-negative integer")),
        Some(_) => Err(format!("field '{field}' must be a non-negative integer")),
    }
}

fn parse_optional_space(map: &Map<String, Value>, field: &str) -> Result<SpaceId, String> {
    match parse_optional_string(map, field)?
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        None => Ok(SpaceId::Work),
        Some(s) if s.eq_ignore_ascii_case("work") => Ok(SpaceId::Work),
        Some(s) if s.eq_ignore_ascii_case("personal") => Ok(SpaceId::Personal),
        Some(other) => Err(format!(
            "invalid {field} '{other}': expected 'work' or 'personal'"
        )),
    }
}

fn parse_optional_string_list(
    map: &Map<String, Value>,
    field: &str,
) -> Result<Option<Vec<String>>, String> {
    match map.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(arr)) => {
            let mut out = Vec::with_capacity(arr.len());
            for (idx, item) in arr.iter().enumerate() {
                let Some(s) = item.as_str() else {
                    return Err(format!("{field}[{idx}] must be a string"));
                };
                out.push(s.to_string());
            }
            Ok(Some(out))
        }
        Some(_) => Err(format!("field '{field}' must be an array of strings")),
    }
}

fn parse_required_team_circle_id(
    map: &Map<String, Value>,
    field: &str,
) -> Result<TeamCircleId, String> {
    let raw = parse_optional_string(map, field)?
        .ok_or_else(|| format!("missing required field: {field}"))?;
    parse_team_circle_id_str(&raw, field)
}

fn parse_optional_team_circle_id(
    map: &Map<String, Value>,
    field: &str,
) -> Result<Option<TeamCircleId>, String> {
    if map.contains_key(field) {
        parse_required_team_circle_id(map, field).map(Some)
    } else {
        Ok(None)
    }
}

fn parse_team_circle_id_str(raw: &str, field: &str) -> Result<TeamCircleId, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(format!("field '{field}' must not be empty"));
    }
    TeamCircleId::from_hex(trimmed).map_err(|e| {
        format!("invalid {field} '{trimmed}': expected 32-char hex TeamCircleId ({e})")
    })
}

fn parse_required_user_id(map: &Map<String, Value>, field: &str) -> Result<UserId, String> {
    let raw = parse_optional_string(map, field)?
        .ok_or_else(|| format!("missing required field: {field}"))?;
    parse_user_id_str(&raw, field)
}

fn parse_user_id_str(raw: &str, field: &str) -> Result<UserId, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(format!("field '{field}' must not be empty"));
    }
    UserId::from_hex(trimmed)
        .map_err(|e| format!("invalid {field} '{trimmed}': expected 32-char hex UserId ({e})"))
}

fn parse_device_id_str(raw: &str, field: &str) -> Result<DeviceId, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(format!("field '{field}' must not be empty"));
    }
    DeviceId::from_hex(trimmed)
        .map_err(|e| format!("invalid {field} '{trimmed}': expected 32-char hex DeviceId ({e})"))
}

fn parse_optional_user_id_list(
    map: &Map<String, Value>,
    field: &str,
) -> Result<Option<Vec<UserId>>, String> {
    let Some(raw_list) = parse_optional_string_list(map, field)? else {
        return Ok(None);
    };
    let mut out = Vec::with_capacity(raw_list.len());
    let mut seen = HashSet::new();
    for (idx, raw) in raw_list.iter().enumerate() {
        let id = parse_user_id_str(raw, &format!("{field}[{idx}]"))?;
        if seen.insert(id) {
            out.push(id);
        }
    }
    Ok(Some(out))
}

fn parse_optional_device_id_list(
    map: &Map<String, Value>,
    field: &str,
) -> Result<Option<Vec<DeviceId>>, String> {
    let Some(raw_list) = parse_optional_string_list(map, field)? else {
        return Ok(None);
    };
    let mut out = Vec::with_capacity(raw_list.len());
    let mut seen = HashSet::new();
    for (idx, raw) in raw_list.iter().enumerate() {
        let id = parse_device_id_str(raw, &format!("{field}[{idx}]"))?;
        if seen.insert(id) {
            out.push(id);
        }
    }
    Ok(Some(out))
}

fn parse_required_device_id_list(
    map: &Map<String, Value>,
    field: &str,
) -> Result<Vec<DeviceId>, String> {
    let list = parse_optional_device_id_list(map, field)?
        .ok_or_else(|| format!("missing required field: {field}"))?;
    if list.is_empty() {
        return Err(format!("field '{field}' must not be empty"));
    }
    Ok(list)
}

fn parse_required_uuid(map: &Map<String, Value>, field: &str) -> Result<Uuid, String> {
    let raw = parse_optional_string(map, field)?
        .ok_or_else(|| format!("missing required field: {field}"))?;
    parse_uuid_str(&raw, field)
}

fn parse_optional_uuid(map: &Map<String, Value>, field: &str) -> Result<Option<Uuid>, String> {
    match parse_optional_string(map, field)?
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        None => Ok(None),
        Some(raw) => parse_uuid_str(raw, field).map(Some),
    }
}

fn parse_uuid_str(raw: &str, field: &str) -> Result<Uuid, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(format!("field '{field}' must not be empty"));
    }
    Uuid::parse_str(trimmed)
        .map_err(|e| format!("invalid {field} '{trimmed}': expected UUID ({e})"))
}

fn parse_optional_uuid_list(map: &Map<String, Value>, field: &str) -> Result<Vec<Uuid>, String> {
    let Some(raw_list) = parse_optional_string_list(map, field)? else {
        return Ok(Vec::new());
    };
    let mut out = Vec::with_capacity(raw_list.len());
    let mut seen = HashSet::new();
    for (idx, raw) in raw_list.iter().enumerate() {
        let uuid = parse_uuid_str(raw, &format!("{field}[{idx}]"))?;
        if seen.insert(uuid) {
            out.push(uuid);
        }
    }
    Ok(out)
}

fn parse_required_uuid_list(
    map: &Map<String, Value>,
    field: &str,
    allow_empty: bool,
) -> Result<Vec<Uuid>, String> {
    let Some(raw_list) = parse_optional_string_list(map, field)? else {
        return Err(format!("missing required field: {field}"));
    };
    if !allow_empty && raw_list.is_empty() {
        return Err(format!("field '{field}' must not be empty"));
    }
    let mut out = Vec::with_capacity(raw_list.len());
    let mut seen = HashSet::new();
    for (idx, raw) in raw_list.iter().enumerate() {
        let uuid = parse_uuid_str(raw, &format!("{field}[{idx}]"))?;
        if seen.insert(uuid) {
            out.push(uuid);
        }
    }
    Ok(out)
}
