//! LAN Team Circle, SPAKE2 / Nearby Join, 6-Layer Sensitive Item Shield,
//! Split-Route Selective Batch Dispatch, and Quarantined Team Inbox Tauri IPC commands.

use crate::{image_preview, overlay_windows};
use crate::v5_commands::dtos::{
    shield_verdict_to_findings, FileEntryDto, OpenTeamDispatchEvent, RespondTeamOfferActionDto,
    ShieldFindingDto, SpaceIdDto, TeamArrivalOfferDto, TeamArrivalOfferItemDto, TeamCircleDto,
    TeamCircleStatusDto, TeamDispatchBatchReceiptDto, TeamDispatchDeviceReceiptDto,
    TeamDispatchPlanDto, TeamDispatchStateDto, TeamInboxBundleDto, TeamInboxItemDto,
    TeamJoinPolicyDto, TeamMemberDeviceDto, TeamMemberUserDto, TeamNearbyJoinRequestDto,
    TeamNearbyJoinRequestedDto, TeamRoleDto, TeamTtlModeDto, EVENT_OPEN_TEAM_DISPATCH,
    EVENT_TEAM_RECEIPT,
};
use crate::AppState;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use tauri::{AppHandle, Emitter, State};
use unisync_core::{
    CreateTeamCircleParams, TeamArrivalOfferSnapshot, TeamCircleStatus, TeamCircleView,
    TeamDispatchBatchReceipt, TeamDispatchDeviceReceipt, TeamDispatchPlan, TeamDispatchRoute,
    TeamDispatchStatus, TeamInboxBundle, TeamInboxItemView, TeamMemberDeviceView,
    TeamMemberUserView, TeamNearbyJoinPrompt, TeamOfferAction, UniSyncEngine,
};
use unisync_protocol::{
    DeviceId, DispatchId, PasteType, SpaceId, TeamCircleId, TeamJoinPolicy, TeamTtlMode, UserId,
};
use uuid::Uuid;

// =============================================================================
// Core View -> Frontend DTO Converters
// =============================================================================

fn circle_status_to_dto(status: TeamCircleStatus) -> TeamCircleStatusDto {
    match status {
        TeamCircleStatus::Active => TeamCircleStatusDto::Active,
        TeamCircleStatus::Expired => TeamCircleStatusDto::Expired,
        TeamCircleStatus::Revoked | TeamCircleStatus::Left | TeamCircleStatus::Dissolved => {
            TeamCircleStatusDto::Dissolved
        }
    }
}

fn dispatch_status_to_dto(status: TeamDispatchStatus) -> TeamDispatchStateDto {
    match status {
        TeamDispatchStatus::QueuedOffline => TeamDispatchStateDto::QueuedOffline,
        TeamDispatchStatus::Offering => TeamDispatchStateDto::Offering,
        TeamDispatchStatus::AwaitingConsent => TeamDispatchStateDto::AwaitingConsent,
        TeamDispatchStatus::Streaming => TeamDispatchStateDto::Streaming,
        TeamDispatchStatus::AcceptedVerified => TeamDispatchStateDto::AcceptedVerified,
        TeamDispatchStatus::Declined => TeamDispatchStateDto::Declined,
        TeamDispatchStatus::Cancelled => TeamDispatchStateDto::Cancelled,
        TeamDispatchStatus::Failed | TeamDispatchStatus::Expired => TeamDispatchStateDto::Failed,
    }
}

fn member_device_to_dto(dev: TeamMemberDeviceView) -> TeamMemberDeviceDto {
    TeamMemberDeviceDto {
        device_id: dev.device_id.to_hex(),
        device_name: dev.device_name,
        platform: dev.platform.display_name().to_string(),
        online: dev.online,
        latency_ms: dev.latency_ms,
        color_slot: dev.color_slot,
        is_self: dev.is_self,
    }
}

fn member_user_to_dto(user: TeamMemberUserView) -> TeamMemberUserDto {
    TeamMemberUserDto {
        user_id: user.user_id.to_hex(),
        display_name: user.display_name,
        initials: user.initials,
        fingerprint_short: user.fingerprint_short,
        avatar_seed: user.avatar_seed.to_string(),
        role: TeamRoleDto::from(user.role),
        color_slot: user.color_slot,
        is_self: user.is_self,
        auto_accept_sender: user.auto_accept_sender,
        devices: user.devices.into_iter().map(member_device_to_dto).collect(),
    }
}

fn nearby_join_prompt_to_dto(req: TeamNearbyJoinPrompt) -> TeamNearbyJoinRequestDto {
    TeamNearbyJoinRequestDto {
        request_id: req.request_id.to_string(),
        peer_device_id: req.peer_device_id.to_hex(),
        team_circle_id: req.team_circle_id.to_hex(),
        user_id: req.user_id.to_hex(),
        display_name: req.display_name,
        device_name: req.device_name,
        platform: req.platform.display_name().to_string(),
        verification_code: req.verification_code,
        motif_seed: req.motif_seed,
        requested_at_ms: req.requested_at_ms,
    }
}

pub fn team_circle_view_to_dto(view: TeamCircleView) -> TeamCircleDto {
    TeamCircleDto {
        team_circle_id: view.team_circle_id.to_hex(),
        name: view.name,
        monogram: view.monogram,
        local_role: TeamRoleDto::from(view.local_role),
        ttl_mode: TeamTtlModeDto::from(view.ttl_mode),
        expires_at_ms: view.expires_at_ms,
        join_policy: TeamJoinPolicyDto::from(view.join_policy),
        lan_only: view.lan_only,
        allow_mesh_vpn: view.allow_mesh_vpn,
        allow_self_device_addition: view.allow_self_device_addition,
        stealth_mdns: view.stealth_mdns,
        auto_accept_policy: view.auto_accept_policy.into(),
        room_code: view.room_code,
        qr_uri: view.qr_uri,
        epoch: view.epoch,
        status: circle_status_to_dto(view.status),
        members: view.members.into_iter().map(member_user_to_dto).collect(),
        pending_join_requests: view
            .pending_join_requests
            .into_iter()
            .map(nearby_join_prompt_to_dto)
            .collect(),
        online_member_count: view.online_member_count,
        online_device_count: view.online_device_count,
        created_at_ms: view.created_at_ms,
    }
}

fn device_receipt_to_dto(r: TeamDispatchDeviceReceipt) -> TeamDispatchDeviceReceiptDto {
    TeamDispatchDeviceReceiptDto {
        dispatch_id: r.dispatch_id.0.to_string(),
        recipient_user_id: r.recipient_user_id.to_hex(),
        recipient_user_name: r.recipient_user_name,
        recipient_initials: r.recipient_initials,
        recipient_device_id: r.recipient_device_id.to_hex(),
        recipient_device_name: r.recipient_device_name,
        recipient_platform: r.recipient_platform.display_name().to_string(),
        item_count: r.item_count as usize,
        accepted_item_count: r.accepted_item_count as usize,
        total_bytes: r.total_bytes,
        transferred_bytes: r.transferred_bytes,
        state: dispatch_status_to_dto(r.status),
        blake3_receipt: r.blake3_receipt,
        error: r.error,
        updated_at_ms: r.updated_at_ms,
    }
}

pub fn team_batch_receipt_to_dto(r: TeamDispatchBatchReceipt) -> TeamDispatchBatchReceiptDto {
    TeamDispatchBatchReceiptDto {
        batch_id: r.batch_id.0.to_string(),
        team_circle_id: r.team_circle_id.to_hex(),
        team_circle_name: r.team_circle_name,
        created_at_ms: r.created_at_ms,
        ttl_secs: r.ttl_secs,
        device_receipts: r
            .device_receipts
            .into_iter()
            .map(device_receipt_to_dto)
            .collect(),
    }
}

pub fn team_arrival_offer_to_dto(snap: TeamArrivalOfferSnapshot) -> TeamArrivalOfferDto {
    TeamArrivalOfferDto {
        dispatch_id: snap.dispatch_id.0.to_string(),
        team_circle_id: snap.team_circle_id.to_hex(),
        team_circle_name: snap.team_circle_name,
        team_circle_monogram: snap.team_circle_monogram,
        sender_user_id: snap.sender_user_id.to_hex(),
        sender_display_name: snap.sender_display_name,
        sender_initials: snap.sender_initials,
        sender_device_name: snap.sender_device_name,
        note: snap.note,
        offered_at_ms: snap.offered_at_ms,
        expires_at_ms: snap.expires_at_ms,
        total_bytes: snap.total_bytes,
        items: snap
            .items
            .into_iter()
            .map(|it| TeamArrivalOfferItemDto {
                item_id: it.team_item_id.to_string(),
                primary_type: format!("{:?}", it.primary_type),
                preview_text: it.preview_text,
                file_name: it.file_name,
                total_size_bytes: it.total_size_bytes,
                thumbnail_data_url: it
                    .thumbnail_bytes
                    .as_deref()
                    .and_then(image_preview::thumbnail),
                marked_sensitive: it.marked_sensitive,
            })
            .collect(),
        has_sensitive_items: snap.has_sensitive_items,
    }
}

fn team_inbox_item_to_dto(
    view: TeamInboxItemView,
    promoted_spaces: &HashMap<Uuid, (SpaceId, bool)>,
) -> TeamInboxItemDto {
    let row = view.row;
    let payload = row.payload;

    let html_content = payload
        .representations
        .iter()
        .find(|r| r.rep_type == PasteType::Html)
        .and_then(|r| r.inline_data.as_ref())
        .and_then(|b| std::str::from_utf8(b).ok())
        .map(str::to_string);

    let blob_ref = payload
        .representations
        .iter()
        .filter(|r| r.rep_type == row.primary_type)
        .find_map(|r| r.blob_ref.as_ref())
        .or_else(|| payload.representations.iter().find_map(|r| r.blob_ref.as_ref()));

    let (file_name, file_entries, thumbnail_data_url, image_width, image_height) = match blob_ref {
        Some(b) => (
            b.file_name.clone(),
            b.file_manifest
                .iter()
                .map(|e| FileEntryDto {
                    relative_path: e.relative_path.clone(),
                    size_bytes: e.size_bytes,
                    is_dir: e.is_dir,
                })
                .collect(),
            b.thumbnail_bytes.as_deref().and_then(image_preview::thumbnail),
            b.image_width,
            b.image_height,
        ),
        None => (None, Vec::new(), None, None, None),
    };

    let mime_type = payload
        .representations
        .iter()
        .find(|r| r.rep_type == row.primary_type)
        .map(|r| r.mime_type.clone());

    let preview_text = if !row.title_preview.is_empty() {
        row.title_preview
    } else {
        payload
            .representations
            .iter()
            .find(|r| matches!(r.rep_type, PasteType::Text | PasteType::Url | PasteType::Color))
            .and_then(|r| r.inline_data.as_ref())
            .and_then(|b| std::str::from_utf8(b).ok())
            .map(str::to_string)
            .unwrap_or_default()
    };

    TeamInboxItemDto {
        team_item_id: row.team_item_id.to_string(),
        dispatch_id: row.dispatch_id.0.to_string(),
        team_circle_id: row.team_circle_id.to_hex(),
        team_circle_name: view.team_circle_name,
        team_circle_monogram: view.team_circle_monogram,
        sender_user_id: row.sender_user_id.to_hex(),
        sender_display_name: row.sender_user_name,
        sender_device_name: row.sender_device_name,
        received_at_ms: row.received_at_ms,
        expires_at_ms: row.expires_at_ms,
        primary_type: format!("{:?}", row.primary_type),
        preview_text,
        html_content,
        is_code_snippet: payload.is_code_snippet,
        code_language: payload.code_language,
        color_info: payload.color_info,
        file_name,
        file_entries,
        thumbnail_data_url,
        image_width,
        image_height,
        mime_type,
        total_size_bytes: row.total_size_bytes,
        ocr_text: payload.ocr_text,
        url_title: None,
        marked_sensitive: row.marked_sensitive,
        blake3_receipt: view.blake3_receipt,
        promoted_paste_id: row.promoted_paste_id.map(|u| u.to_string()),
        promoted_space_id: row
            .promoted_paste_id
            .and_then(|id| promoted_spaces.get(&id))
            .map(|(space, _)| SpaceIdDto::from(*space)),
        saved_file_dir: row.saved_file_dir,
        is_dismissed: row.is_dismissed,
        note: view.note,
    }
}

fn team_inbox_bundle_to_dto(
    bundle: TeamInboxBundle,
    promoted_spaces: &HashMap<Uuid, (SpaceId, bool)>,
) -> TeamInboxBundleDto {
    TeamInboxBundleDto {
        dispatch_id: bundle.dispatch_id.0.to_string(),
        team_circle_id: bundle.team_circle_id.to_hex(),
        team_circle_name: bundle.team_circle_name,
        team_circle_monogram: bundle.team_circle_monogram,
        sender_user_id: bundle.sender_user_id.to_hex(),
        sender_display_name: bundle.sender_display_name,
        sender_initials: bundle.sender_initials,
        sender_device_name: bundle.sender_device_name,
        received_at_ms: bundle.received_at_ms,
        expires_at_ms: bundle.expires_at_ms,
        note: bundle.note,
        items: bundle
            .items
            .into_iter()
            .map(|item| team_inbox_item_to_dto(item, promoted_spaces))
            .collect(),
        has_sensitive_items: bundle.has_sensitive_items,
        unread: bundle.unread,
    }
}

fn team_inbox_to_dtos(
    engine: &UniSyncEngine,
    bundles: Vec<TeamInboxBundle>,
) -> Vec<TeamInboxBundleDto> {
    let promoted_ids = bundles
        .iter()
        .flat_map(|bundle| &bundle.items)
        .filter_map(|item| item.row.promoted_paste_id)
        .collect::<Vec<_>>();
    let mut promoted_spaces = engine
        .storage()
        .get_items_spaces(&promoted_ids)
        .unwrap_or_default();
    if engine.get_spaces_state().work_safe {
        promoted_spaces.retain(|_, (space, _)| *space == SpaceId::Work);
    }
    bundles
        .into_iter()
        .map(|bundle| team_inbox_bundle_to_dto(bundle, &promoted_spaces))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::test_engine;
    use unisync_core::{policy::ClipboardProbe, team_storage::TeamInboxItemRow};
    use unisync_protocol::{PlatformKind, TeamItemPayload};

    #[tokio::test]
    async fn team_inbox_saved_space_hides_personal_destination_in_work_safe() {
        let (_dir, engine) = test_engine("Inbox Space QA", PlatformKind::Windows).await;
        let probe = ClipboardProbe::default();
        let mut saved_ids = Vec::new();
        for (text, space) in [
            ("Work clip", SpaceId::Work),
            ("Personal clip", SpaceId::Personal),
        ] {
            let record = engine
                .capture_manual_text(text.into(), None, None, &probe)
                .await
                .unwrap()
                .unwrap();
            assert!(engine
                .storage()
                .set_item_space(record.id, space, false)
                .unwrap());
            saved_ids.push(record.id);
        }

        let dispatch_id = DispatchId(Uuid::new_v4());
        let circle_id = TeamCircleId::from_hex(&"01".repeat(16)).unwrap();
        let sender_id = engine.user_identity().user_id;
        let items = saved_ids
            .iter()
            .enumerate()
            .map(|(index, &id)| {
                let team_item_id = Uuid::new_v4();
                TeamInboxItemView {
                    row: TeamInboxItemRow {
                        team_item_id,
                        dispatch_id,
                        team_circle_id: circle_id,
                        sender_user_id: sender_id,
                        sender_user_name: "Sender".into(),
                        sender_device_name: "Device".into(),
                        primary_type: PasteType::Text,
                        title_preview: String::new(),
                        content_hash: [0; 32],
                        total_size_bytes: 0,
                        marked_sensitive: false,
                        is_read: true,
                        is_dismissed: false,
                        promoted_paste_id: Some(id),
                        saved_file_dir: None,
                        expires_at_ms: None,
                        received_at_ms: 0,
                        payload: TeamItemPayload {
                            item_index: index as u32,
                            team_item_id,
                            primary_type: PasteType::Text,
                            content_hash: [0; 32],
                            representations: vec![],
                            is_code_snippet: false,
                            code_language: None,
                            color_info: None,
                            ocr_text: None,
                            total_size_bytes: 0,
                        },
                    },
                    team_circle_name: "Team".into(),
                    team_circle_monogram: "T".into(),
                    note: None,
                    blake3_receipt: None,
                }
            })
            .collect();
        let bundle = TeamInboxBundle {
            dispatch_id,
            team_circle_id: circle_id,
            team_circle_name: "Team".into(),
            team_circle_monogram: "T".into(),
            sender_user_id: sender_id,
            sender_display_name: "Sender".into(),
            sender_initials: "S".into(),
            sender_device_name: "Device".into(),
            received_at_ms: 0,
            expires_at_ms: None,
            note: None,
            items,
            has_sensitive_items: false,
            unread: false,
        };
        let json = serde_json::to_value(team_inbox_to_dtos(&engine, vec![bundle.clone()])).unwrap();
        assert_eq!(json[0]["items"][0]["promoted_space_id"], "work");
        assert_eq!(json[0]["items"][1]["promoted_space_id"], "personal");

        engine.set_work_safe(true).unwrap();
        let json = serde_json::to_value(team_inbox_to_dtos(&engine, vec![bundle])).unwrap();
        assert_eq!(json[0]["items"][0]["promoted_space_id"], "work");
        assert!(json[0]["items"][1]["promoted_space_id"].is_null());
        assert_eq!(
            json[0]["items"][1]["promoted_paste_id"],
            saved_ids[1].to_string()
        );
        engine.shutdown();
    }
}

// =============================================================================
// 15 Team Circle, Dispatch, Inbox & Shield IPC Commands
// =============================================================================

#[tauri::command]
pub fn open_team_dispatch_with_items(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    item_ids: Vec<String>,
) -> Result<(), String> {
    overlay_windows::hide_shelf_popover(&app, &state.overlays);
    overlay_windows::hide_quick_overlay(&app, &state.overlays);
    crate::show_standard_window(&app, false, None);
    let _ = app.emit(
        EVENT_OPEN_TEAM_DISPATCH,
        OpenTeamDispatchEvent { item_ids },
    );
    Ok(())
}

#[tauri::command]
pub async fn list_team_circles(
    state: State<'_, Arc<AppState>>,
) -> Result<Vec<TeamCircleDto>, String> {
    let engine = state.engine.clone();
    tokio::task::spawn_blocking(move || {
        let circles = engine.list_team_circles().map_err(|e| e.to_string())?;
        Ok(circles.into_iter().map(team_circle_view_to_dto).collect())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn create_team_circle(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    name: String,
    monogram: Option<String>,
    ttl_mode: Option<TeamTtlModeDto>,
    join_policy: Option<TeamJoinPolicyDto>,
    lan_only: Option<bool>,
    allow_mesh_vpn: Option<bool>,
    stealth_mdns: Option<bool>,
) -> Result<TeamCircleDto, String> {
    let params = CreateTeamCircleParams {
        name,
        monogram: monogram.filter(|s| !s.trim().is_empty()),
        ttl_mode: ttl_mode
            .map(TeamTtlMode::from)
            .unwrap_or(TeamTtlMode::EphemeralSession),
        join_policy: join_policy
            .map(TeamJoinPolicy::from)
            .unwrap_or(TeamJoinPolicy::CodeAndNearby),
        lan_only: lan_only.unwrap_or(true),
        allow_mesh_vpn: allow_mesh_vpn.unwrap_or(false),
        stealth_mdns: stealth_mdns.unwrap_or(false),
    };
    let engine = state.engine.clone();
    let created = tokio::task::spawn_blocking(move || {
        engine
            .create_team_circle(params)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())??;
    let _ = app.emit("unisync://changed", ());
    Ok(team_circle_view_to_dto(created))
}

#[tauri::command]
pub async fn join_team_circle_code(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    code_or_qr: String,
) -> Result<TeamCircleDto, String> {
    let joined = state
        .engine
        .join_team_circle_code(&code_or_qr)
        .await
        .map_err(|e| e.to_string())?;
    let _ = app.emit("unisync://changed", ());
    Ok(team_circle_view_to_dto(joined))
}

#[tauri::command]
pub async fn ask_to_join_team(
    state: State<'_, Arc<AppState>>,
    device_id: String,
) -> Result<TeamNearbyJoinRequestDto, String> {
    let host = DeviceId::from_hex(&device_id).map_err(|_| "Invalid device")?;
    state.engine.ask_to_join_team(host).await.map(nearby_join_prompt_to_dto)
        .map_err(|_| "Could not reach this device. Update both apps or use a Team invite.".into())
}

#[derive(serde::Serialize)]
pub struct TeamActivity {
    requests: Vec<TeamNearbyJoinRequestDto>,
    waiting: Vec<TeamNearbyJoinRequestDto>,
    offers: Vec<TeamArrivalOfferDto>,
}

#[tauri::command]
pub async fn team_activity(state: State<'_, Arc<AppState>>) -> Result<TeamActivity, String> {
    let (requests, waiting): (Vec<_>, Vec<_>) = state.engine.pending_team_nearby_joins()
        .into_iter().partition(|r| r.incoming);
    Ok(TeamActivity {
        requests: requests.into_iter().map(nearby_join_prompt_to_dto).collect(),
        waiting: waiting.into_iter().map(nearby_join_prompt_to_dto).collect(),
        offers: state.engine.list_pending_team_offers().into_iter().map(team_arrival_offer_to_dto).collect(),
    })
}

#[tauri::command]
pub async fn request_team_nearby_join(
    state: State<'_, Arc<AppState>>,
    team_circle_id: String,
    host_addr: Option<String>,
) -> Result<TeamNearbyJoinRequestedDto, String> {
    let circle_id = TeamCircleId::from_hex(team_circle_id.trim()).map_err(|e| e.to_string())?;
    let addr = match host_addr.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => Some(raw.parse::<SocketAddr>().map_err(|e| format!("invalid host_addr '{raw}': {e}"))?),
        None => None,
    };
    let prompt = state
        .engine
        .request_team_nearby_join(circle_id, addr)
        .await
        .map_err(|e| e.to_string())?;
    Ok(TeamNearbyJoinRequestedDto {
        request_id: prompt.request_id.to_string(),
        verification_code: prompt.verification_code,
        motif_seed: prompt.motif_seed,
    })
}

#[tauri::command]
pub async fn respond_team_nearby_join(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    request_id: String,
    approve: bool,
    team_circle_id: Option<String>,
    verification_code: Option<String>,
    new_circle_name: Option<String>,
) -> Result<Option<String>, String> {
    let uuid = Uuid::parse_str(request_id.trim()).map_err(|e| e.to_string())?;
    if !approve {
        if new_circle_name.is_some() {
            return Err("Choose one circle for this request.".into());
        }
        state.engine.respond_team_nearby_join(uuid, false).map_err(|e| e.to_string())?;
        state.request_tray_refresh();
        let _ = app.emit("unisync://changed", ());
        return Ok(None);
    }
    let request = state.engine.pending_team_nearby_joins().into_iter().find(|p|
        p.incoming && p.request_id == uuid && verification_code.as_deref() == Some(&p.verification_code)
    ).ok_or("The request changed. Compare the codes again.")?;
    let id = if let Some(name) = new_circle_name {
        if team_circle_id.is_some() {
            return Err("Choose one circle for this request.".into());
        }
        state.engine.create_circle_for_team_join(uuid, name).await
    } else {
        let selected = match team_circle_id {
            Some(id) => TeamCircleId::from_hex(id.trim()).map_err(|_| "Invalid circle")?,
            None => request.team_circle_id,
        };
        state.engine.approve_team_join_in(uuid, selected).await
    }.map_err(|e| e.to_string())?;
    state.request_tray_refresh();
    let _ = app.emit("unisync://changed", ());
    Ok(Some(id.to_hex()))
}

#[tauri::command]
pub async fn revoke_team_member(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    team_circle_id: String,
    user_id: String,
    device_id: Option<String>,
) -> Result<(), String> {
    let circle_id = TeamCircleId::from_hex(team_circle_id.trim()).map_err(|e| e.to_string())?;
    let uid = UserId::from_hex(user_id.trim()).map_err(|e| e.to_string())?;
    let dev_id = match device_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => Some(DeviceId::from_hex(raw).map_err(|e| e.to_string())?),
        None => None,
    };
    state
        .engine
        .revoke_team_member(circle_id, uid, dev_id, None)
        .await
        .map_err(|e| e.to_string())?;
    let _ = app.emit("unisync://changed", ());
    Ok(())
}

#[tauri::command]
pub async fn leave_team_circle(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    team_circle_id: String,
    dissolve: Option<bool>,
) -> Result<(), String> {
    let circle_id = TeamCircleId::from_hex(team_circle_id.trim()).map_err(|e| e.to_string())?;
    state
        .engine
        .leave_team_circle(circle_id, dissolve.unwrap_or(false))
        .await
        .map_err(|e| e.to_string())?;
    let _ = app.emit("unisync://changed", ());
    Ok(())
}

#[tauri::command]
pub async fn dispatch_team_batch(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    plan: TeamDispatchPlanDto,
) -> Result<TeamDispatchBatchReceiptDto, String> {
    let circle_id = TeamCircleId::from_hex(plan.team_circle_id.trim()).map_err(|e| e.to_string())?;
    let mut routes = Vec::with_capacity(plan.routes.len());
    for route in plan.routes {
        let recipient_user_id =
            UserId::from_hex(route.recipient_user_id.trim()).map_err(|e| e.to_string())?;
        let recipient_device_ids = route
            .recipient_device_ids
            .iter()
            .map(|d| DeviceId::from_hex(d.trim()))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        let item_ids = route
            .item_ids
            .iter()
            .map(|id| Uuid::parse_str(id.trim()))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        let overridden_secret_item_ids = route
            .overridden_secret_item_ids
            .iter()
            .map(|id| Uuid::parse_str(id.trim()))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        routes.push(TeamDispatchRoute {
            recipient_user_id,
            recipient_device_ids,
            item_ids,
            note: route.note,
            overridden_secret_item_ids,
        });
    }

    let core_plan = TeamDispatchPlan {
        team_circle_id: circle_id,
        ttl_secs: plan.ttl_secs,
        routes,
    };
    let receipt = state
        .engine
        .dispatch_reviewed_team_batch(core_plan, plan.review_versions, SpaceId::Work)
        .await
        .map_err(|e| e.to_string())?;
    let dto = team_batch_receipt_to_dto(receipt);
    let _ = app.emit(EVENT_TEAM_RECEIPT, &dto);
    Ok(dto)
}

#[tauri::command]
pub async fn cancel_team_dispatch(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    dispatch_id: String,
) -> Result<(), String> {
    let uuid = Uuid::parse_str(dispatch_id.trim()).map_err(|e| e.to_string())?;
    state
        .engine
        .cancel_team_dispatch(DispatchId(uuid))
        .await
        .map_err(|e| e.to_string())?;
    let _ = app.emit("unisync://changed", ());
    Ok(())
}

#[tauri::command]
pub async fn list_team_inbox(
    state: State<'_, Arc<AppState>>,
    team_circle_id: Option<String>,
) -> Result<Vec<TeamInboxBundleDto>, String> {
    let circle_filter = match team_circle_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => Some(TeamCircleId::from_hex(raw).map_err(|e| e.to_string())?),
        None => None,
    };
    let engine = state.engine.clone();
    tokio::task::spawn_blocking(move || {
        let bundles = engine
            .list_team_inbox(circle_filter)
            .map_err(|e| e.to_string())?;
        Ok(team_inbox_to_dtos(&engine, bundles))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn respond_team_offer(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    dispatch_id: String,
    action: RespondTeamOfferActionDto,
    accepted_item_ids: Option<Vec<String>>,
    auto_accept_sender: Option<bool>,
) -> Result<(), String> {
    let uuid = Uuid::parse_str(dispatch_id.trim()).map_err(|e| e.to_string())?;
    let core_action = match action {
        RespondTeamOfferActionDto::AcceptAll => TeamOfferAction::AcceptAll,
        RespondTeamOfferActionDto::AcceptSubset => TeamOfferAction::AcceptSubset,
        RespondTeamOfferActionDto::Decline => TeamOfferAction::Decline,
    };
    let parsed_items = match accepted_item_ids {
        Some(ids) => Some(
            ids.iter()
                .map(|s| Uuid::parse_str(s.trim()))
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| e.to_string())?,
        ),
        None => None,
    };

    // The local consent decision precedes the network acknowledgement.
    // Revoke replay before deciding, without holding a lock across the await.
    let _response = state.team_offer_batch.responding(uuid);
    state
        .engine
        .respond_team_offer(
            DispatchId(uuid),
            core_action,
            parsed_items,
            auto_accept_sender.unwrap_or(false),
        )
        .await
        .map_err(|e| e.to_string())?;
    crate::sync_ambient_hud(&app, state.inner());
    state.request_tray_refresh();
    let _ = app.emit("unisync://changed", ());
    Ok(())
}

#[tauri::command]
pub async fn promote_team_item(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    team_item_id: String,
    target_space: Option<SpaceIdDto>,
) -> Result<String, String> {
    let uuid = Uuid::parse_str(team_item_id.trim()).map_err(|e| e.to_string())?;
    let space = target_space.map(SpaceId::from);
    let engine = state.engine.clone();
    let promoted = tokio::task::spawn_blocking(move || {
        engine
            .promote_team_item(uuid, space)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())??;
    let _ = app.emit("unisync://changed", ());
    Ok(promoted.to_string())
}

#[tauri::command]
pub async fn dismiss_team_inbox_item(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    team_item_id: String,
) -> Result<(), String> {
    let uuid = Uuid::parse_str(team_item_id.trim()).map_err(|e| e.to_string())?;
    let engine = state.engine.clone();
    let _ = tokio::task::spawn_blocking(move || {
        engine
            .dismiss_team_inbox_item(uuid)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())??;
    let _ = app.emit("unisync://changed", ());
    Ok(())
}

#[tauri::command]
pub async fn screen_items_shield(
    state: State<'_, Arc<AppState>>,
    item_ids: Vec<String>,
) -> Result<HashMap<String, Vec<ShieldFindingDto>>, String> {
    let uuids = item_ids
        .iter()
        .map(|s| Uuid::parse_str(s.trim()))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    let engine = state.engine.clone();
    tokio::task::spawn_blocking(move || {
        let verdicts = engine
            .screen_items_shield(&uuids, Some(SpaceId::Work))
            .map_err(|e| e.to_string())?;
        let mut out: HashMap<String, Vec<ShieldFindingDto>> = HashMap::new();
        for (id, verdict) in verdicts {
            let findings = shield_verdict_to_findings(&verdict);
            if !findings.is_empty() {
                out.insert(id.to_string(), findings);
            }
        }
        Ok(out)
    })
    .await
    .map_err(|e| e.to_string())?
}
