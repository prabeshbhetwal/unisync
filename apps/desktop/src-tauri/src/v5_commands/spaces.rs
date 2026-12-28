//! UniSync Spaces Tauri IPC commands (`CD-16`–`CD-19`).

use crate::v5_commands::dtos::{
    BridgeClipResultDto, DeviceSpaceRoleDto, SpaceIdDto, SpaceRoutingMatchKindDto,
    SpaceRoutingRuleDto, SpacesStateDto, EVENT_SPACES_CHANGED,
};
use crate::v5_commands::shelf::{
    device_space_role_from_core, device_space_role_to_core, space_scope_from_core,
};
use crate::AppState;
use std::collections::HashMap;
use std::sync::Arc;
use tauri::{AppHandle, Emitter, State};
use unisync_core::{SpaceRoutingRule, SpacesState};
use unisync_protocol::{DeviceId, SpaceId};
use uuid::Uuid;

pub fn spaces_state_to_dto(state: SpacesState) -> SpacesStateDto {
    let device_roles: HashMap<String, DeviceSpaceRoleDto> = state
        .device_roles
        .into_iter()
        .map(|(k, v)| (k, device_space_role_from_core(v)))
        .collect();
    let routing_rules = state
        .routing_rules
        .into_iter()
        .map(|r| SpaceRoutingRuleDto {
            rule_id: r.rule_id,
            match_kind: SpaceRoutingMatchKindDto::from(r.match_kind),
            pattern: r.pattern,
            target_space: SpaceIdDto::from(r.target_space),
            priority: r.priority,
            enabled: r.enabled,
        })
        .collect();

    SpacesStateDto {
        enabled: state.enabled,
        active_scope: space_scope_from_core(state.active_scope),
        work_safe: state.work_safe,
        device_roles,
        routing_rules,
        auto_detect_app_space: state.auto_detect_app_space,
        require_biometric_personal_unlock: state.require_biometric_personal_unlock,
        revision: state.revision,
    }
}

fn emit_spaces_changed(app: &AppHandle, state: &Arc<AppState>, dto: &SpacesStateDto) {
    let _ = app.emit(EVENT_SPACES_CHANGED, dto);
    let _ = app.emit("unisync://changed", ());
    crate::sync_ambient_hud(app, state);
}

#[tauri::command]
pub fn get_spaces_state(state: State<'_, Arc<AppState>>) -> SpacesStateDto {
    spaces_state_to_dto(state.engine.get_spaces_state())
}

#[tauri::command]
pub async fn set_spaces_enabled(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    enabled: bool,
) -> Result<SpacesStateDto, String> {
    let engine = state.engine.clone();
    let updated = tokio::task::spawn_blocking(move || {
        engine.set_spaces_enabled(enabled).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())??;
    let dto = spaces_state_to_dto(updated);
    emit_spaces_changed(&app, state.inner(), &dto);
    Ok(dto)
}

#[tauri::command]
pub async fn set_clip_space(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    item_id: String,
    space_id: SpaceIdDto,
) -> Result<(), String> {
    let uuid = Uuid::parse_str(item_id.trim()).map_err(|e| e.to_string())?;
    let target: SpaceId = space_id.into();
    let _ = state
        .engine
        .set_clip_space(uuid, target)
        .await
        .map_err(|e| e.to_string())?;
    let _ = app.emit("unisync://changed", ());
    Ok(())
}

#[tauri::command]
pub async fn bridge_clip_once(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    item_id: String,
    target_space: SpaceIdDto,
    ttl_secs: Option<u64>,
) -> Result<BridgeClipResultDto, String> {
    let uuid = Uuid::parse_str(item_id.trim()).map_err(|e| e.to_string())?;
    let target: SpaceId = target_space.into();
    let secs = ttl_secs.unwrap_or(900);
    let envelope = state
        .engine
        .bridge_clip_once(uuid, target, secs)
        .await
        .map_err(|e| e.to_string())?;
    let expires_at_ms = envelope
        .expires_at_ms
        .unwrap_or_else(|| envelope.bridged_at_ms.saturating_add(secs.saturating_mul(1000)));
    let _ = app.emit("unisync://changed", ());
    Ok(BridgeClipResultDto { expires_at_ms })
}

#[tauri::command]
pub async fn set_work_safe(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    enabled: bool,
) -> Result<SpacesStateDto, String> {
    let engine = state.engine.clone();
    let updated = tokio::task::spawn_blocking(move || {
        engine.set_work_safe(enabled).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())??;
    let dto = spaces_state_to_dto(updated);
    emit_spaces_changed(&app, state.inner(), &dto);
    Ok(dto)
}

#[tauri::command]
pub async fn set_device_space_role(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    device_id: String,
    role: DeviceSpaceRoleDto,
) -> Result<SpacesStateDto, String> {
    let dev_id = DeviceId::from_hex(device_id.trim()).map_err(|e| e.to_string())?;
    let updated = state
        .engine
        .set_device_space_role(dev_id, device_space_role_to_core(role))
        .await
        .map_err(|e| e.to_string())?;
    let dto = spaces_state_to_dto(updated);
    emit_spaces_changed(&app, state.inner(), &dto);
    Ok(dto)
}

#[tauri::command]
pub async fn upsert_space_routing_rule(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    rule: SpaceRoutingRuleDto,
) -> Result<SpacesStateDto, String> {
    let core_rule = SpaceRoutingRule {
        rule_id: rule.rule_id,
        match_kind: rule.match_kind.into(),
        pattern: rule.pattern,
        target_space: rule.target_space.into(),
        priority: rule.priority,
        enabled: rule.enabled,
    };
    let engine = state.engine.clone();
    let updated = tokio::task::spawn_blocking(move || {
        engine
            .upsert_space_routing_rule(core_rule)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())??;
    let dto = spaces_state_to_dto(updated);
    emit_spaces_changed(&app, state.inner(), &dto);
    Ok(dto)
}

/// Deletes one automatic Personal/Work rule and returns the updated state.
#[tauri::command]
pub async fn delete_space_routing_rule(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    rule_id: String,
) -> Result<SpacesStateDto, String> {
    let engine = state.engine.clone();
    let updated = tokio::task::spawn_blocking(move || {
        engine
            .delete_space_routing_rule(&rule_id)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())??;
    let dto = spaces_state_to_dto(updated);
    emit_spaces_changed(&app, state.inner(), &dto);
    Ok(dto)
}
