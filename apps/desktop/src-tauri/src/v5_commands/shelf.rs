//! Quick Shelf Device Tabs Tauri IPC commands (Pillar 2 · `CD-10`, `CD-13`).

use crate::v5_commands::dtos::{
    DeviceHitCountDto, DeviceSpaceRoleDto, DeviceTabDto, DeviceTabPrefUpdateDto, ShelfTabStateDto,
    SpaceScopeDto,
};
use crate::AppState;
use std::sync::Arc;
use tauri::{AppHandle, Emitter, State};
use unisync_core::{DeviceHitCount, DeviceSpaceRole, DeviceTabInfo, DeviceTabPrefUpdate, ShelfTabState, SpaceScope};
use unisync_protocol::DeviceId;

pub fn space_scope_to_core(scope: SpaceScopeDto) -> SpaceScope {
    match scope {
        SpaceScopeDto::Personal => SpaceScope::Personal,
        SpaceScopeDto::Work => SpaceScope::Work,
        SpaceScopeDto::Both => SpaceScope::Both,
    }
}

pub fn space_scope_from_core(scope: SpaceScope) -> SpaceScopeDto {
    match scope {
        SpaceScope::Personal => SpaceScopeDto::Personal,
        SpaceScope::Work => SpaceScopeDto::Work,
        SpaceScope::Both => SpaceScopeDto::Both,
    }
}

pub fn device_space_role_to_core(role: DeviceSpaceRoleDto) -> DeviceSpaceRole {
    match role {
        DeviceSpaceRoleDto::Personal => DeviceSpaceRole::Personal,
        DeviceSpaceRoleDto::Work => DeviceSpaceRole::Work,
        DeviceSpaceRoleDto::Dual => DeviceSpaceRole::Dual,
    }
}

pub fn device_space_role_from_core(role: DeviceSpaceRole) -> DeviceSpaceRoleDto {
    match role {
        DeviceSpaceRole::Personal => DeviceSpaceRoleDto::Personal,
        DeviceSpaceRole::Work => DeviceSpaceRoleDto::Work,
        DeviceSpaceRole::Dual => DeviceSpaceRoleDto::Dual,
    }
}

fn device_tab_to_dto(info: DeviceTabInfo) -> DeviceTabDto {
    DeviceTabDto {
        device_id: info.device_id.to_hex(),
        display_name: info.display_name,
        raw_device_name: info.raw_device_name,
        local_alias: info.local_alias,
        platform: info.platform.display_name().to_string(),
        is_self: info.is_self,
        online: info.online,
        is_revoked: info.is_revoked,
        is_pinned_tab: info.is_pinned_tab,
        pin_order: info.pin_order.map(u32::from),
        color_slot: info.color_slot,
        space_role: device_space_role_from_core(info.space_role),
        total_clips: info.total_clips,
        clips_24h: info.clips_24h,
        has_active_otp: info.has_active_otp,
        last_clip_ms: info.last_clip_ms,
        last_seen_ms: info.last_seen_ms,
        latency_ms: info.latency_ms,
        score: info.score,
    }
}

pub fn shelf_tab_state_to_dto(state: ShelfTabState) -> ShelfTabStateDto {
    ShelfTabStateDto {
        devices: state.devices.into_iter().map(device_tab_to_dto).collect(),
        archived_devices: state
            .archived_devices
            .into_iter()
            .map(device_tab_to_dto)
            .collect(),
        zero_clip_devices: state
            .zero_clip_devices
            .into_iter()
            .map(device_tab_to_dto)
            .collect(),
        active_team_circles_count: state.active_team_circles_count,
        unread_team_inbox_count: state.unread_team_inbox_count,
        pinned_count: state.pinned_count,
        total_personal_clips: state.total_personal_clips,
        spaces_enabled: state.spaces_enabled,
        active_space: space_scope_from_core(state.active_space),
        work_safe: state.work_safe,
    }
}

fn device_hit_count_to_dto(hit: DeviceHitCount) -> DeviceHitCountDto {
    DeviceHitCountDto {
        device_id: hit.device_id.to_hex(),
        device_name: hit.device_name,
        hit_count: hit.hit_count,
    }
}

#[tauri::command]
pub async fn get_shelf_tab_state(
    state: State<'_, Arc<AppState>>,
    space_scope: Option<SpaceScopeDto>,
) -> Result<ShelfTabStateDto, String> {
    let scope = space_scope.map(space_scope_to_core);
    let tab_state = state
        .engine
        .get_shelf_tab_state(scope)
        .await
        .map_err(|e| e.to_string())?;
    Ok(shelf_tab_state_to_dto(tab_state))
}

#[tauri::command]
pub async fn search_device_hit_counts(
    state: State<'_, Arc<AppState>>,
    query: String,
    space_scope: Option<SpaceScopeDto>,
) -> Result<Vec<DeviceHitCountDto>, String> {
    let engine = state.engine.clone();
    let scope = space_scope.map(space_scope_to_core);
    tokio::task::spawn_blocking(move || {
        let hits = engine
            .search_device_hit_counts(&query, scope)
            .map_err(|e| e.to_string())?;
        Ok(hits.into_iter().map(device_hit_count_to_dto).collect())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn set_device_tab_pref(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    update: DeviceTabPrefUpdateDto,
) -> Result<(), String> {
    let device_id = DeviceId::from_hex(update.device_id.trim()).map_err(|e| e.to_string())?;
    let core_update = DeviceTabPrefUpdate {
        device_id,
        local_alias: update.local_alias,
        color_slot: update.color_slot,
        is_pinned_tab: update.is_pinned_tab,
        pin_order: update
            .pin_order
            .map(|opt| opt.map(|v| v.min(u8::MAX as u32) as u8)),
    };
    let engine = state.engine.clone();
    tokio::task::spawn_blocking(move || engine.set_device_tab_pref(core_update).map_err(|e| e.to_string()))
        .await
        .map_err(|e| e.to_string())??;
    let _ = app.emit("unisync://changed", ());
    Ok(())
}
