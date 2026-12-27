//! Opt-in Personal Remote Computer Controls Tauri IPC commands (PRO-86).
//!
//! Strict Personal Circle boundary:
//! - Only active Personal Circle mobile devices (`PlatformKind::Android | PlatformKind::Ios`)
//!   are ever eligible for remote-control grants.
//! - Team-only peers, desktop peers, revoked devices, and the local device itself are strictly
//!   excluded.
//! - Error strings are sanitized and never leak credentials, tokens, or filesystem paths.

use crate::v5_commands::dtos::{
    EligibleRemoteControllerDto, RemoteControlGrantDto, RemoteControlGrantsStateDto,
    RemoteControlScopeDto, RemoteSettingsChangedEventDto, RevokeRemoteControlGrantDto,
    EVENT_REMOTE_SETTINGS_CHANGED,
};
use crate::AppState;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use tauri::{AppHandle, Emitter, State};
use unisync_core::{EngineError, UniSyncEngine};
use unisync_protocol::{DeviceId, PlatformKind};

const EVENT_CHANGED: &str = "unisync://changed";

fn sanitize_engine_error(err: EngineError, fallback: &'static str) -> String {
    match err {
        EngineError::State(msg)
            if msg == "Invalid remote control grant" || msg == "Not a computer" =>
        {
            msg
        }
        _ => fallback.to_string(),
    }
}

fn parse_controller_device_id(raw: &str) -> Result<DeviceId, String> {
    DeviceId::from_hex(raw.trim()).map_err(|_| "Invalid device identifier.".to_string())
}

fn is_eligible_mobile_platform(platform: PlatformKind) -> bool {
    matches!(platform, PlatformKind::Android | PlatformKind::Ios)
}

pub(crate) fn build_remote_control_grants_state(
    engine: &UniSyncEngine,
    connected_ids: &HashSet<DeviceId>,
) -> Result<RemoteControlGrantsStateDto, String> {
    let raw_grants = engine
        .list_remote_grants()
        .map_err(|err| sanitize_engine_error(err, "Could not load remote control permissions."))?;

    let mut grants: Vec<RemoteControlGrantDto> = raw_grants
        .into_iter()
        .map(RemoteControlGrantDto::from)
        .collect();
    grants.sort_by(|a, b| a.controller_device_id.cmp(&b.controller_device_id));

    let grant_by_id: HashMap<&str, &RemoteControlGrantDto> = grants
        .iter()
        .map(|g| (g.controller_device_id.as_str(), g))
        .collect();

    let self_id = engine.device_id();
    // Strictly Personal Circle active members only — never queries `team_circles` or revoked peers.
    let mut eligible_peers: Vec<EligibleRemoteControllerDto> = engine
        .active_members()
        .into_iter()
        .filter(|member| {
            member.device_id != self_id && is_eligible_mobile_platform(member.platform)
        })
        .map(|member| {
            let device_id_hex = member.device_id.to_hex();
            let diag = engine.peer_diagnostics(member.device_id);
            let last_seen_ms = diag
                .last_seen_ms
                .max(diag.last_connected_ms)
                .or_else(|| member.endpoints.iter().map(|e| e.last_seen_ms).max());
            let grant = grant_by_id.get(device_id_hex.as_str()).copied().cloned();

            EligibleRemoteControllerDto {
                device_id: device_id_hex,
                device_name: member.device_name,
                platform: format!("{:?}", member.platform),
                connected: connected_ids.contains(&member.device_id),
                last_seen_ms,
                grant,
            }
        })
        .collect();

    eligible_peers.sort_by(|a, b| {
        b.connected
            .cmp(&a.connected)
            .then_with(|| a.device_name.to_lowercase().cmp(&b.device_name.to_lowercase()))
            .then_with(|| a.device_id.cmp(&b.device_id))
    });

    Ok(RemoteControlGrantsStateDto {
        grants,
        eligible_peers,
    })
}

pub(crate) async fn load_remote_control_grants_state(
    engine: &Arc<UniSyncEngine>,
) -> Result<RemoteControlGrantsStateDto, String> {
    let connected_ids: HashSet<DeviceId> = engine
        .connected_peers()
        .await
        .into_iter()
        .map(|(id, _)| id)
        .collect();
    let engine_clone = Arc::clone(engine);
    tokio::task::spawn_blocking(move || {
        build_remote_control_grants_state(&engine_clone, &connected_ids)
    })
    .await
    .map_err(|_| "Remote control request was interrupted.".to_string())?
}

async fn set_remote_control_grant_inner(
    engine: &Arc<UniSyncEngine>,
    controller_device_id: String,
    granted_scopes: Vec<RemoteControlScopeDto>,
    label: String,
) -> Result<RemoteControlGrantDto, String> {
    let device_id = parse_controller_device_id(&controller_device_id)?;
    let engine_clone = Arc::clone(engine);
    let grant = tokio::task::spawn_blocking(move || {
        engine_clone
            .set_remote_grant(device_id, granted_scopes, label)
            .map_err(|err| {
                sanitize_engine_error(err, "Could not update remote control permission.")
            })
    })
    .await
    .map_err(|_| "Remote control request was interrupted.".to_string())??;
    Ok(RemoteControlGrantDto::from(grant))
}

async fn revoke_remote_control_grant_inner(
    engine: &Arc<UniSyncEngine>,
    controller_device_id: String,
) -> Result<RevokeRemoteControlGrantDto, String> {
    let device_id = parse_controller_device_id(&controller_device_id)?;
    let engine_clone = Arc::clone(engine);
    let revoked = tokio::task::spawn_blocking(move || {
        engine_clone.revoke_remote_grant(device_id).map_err(|err| {
            sanitize_engine_error(err, "Could not revoke remote control permission.")
        })
    })
    .await
    .map_err(|_| "Remote control request was interrupted.".to_string())??;
    Ok(RevokeRemoteControlGrantDto { revoked })
}

#[tauri::command]
pub async fn list_remote_control_grants(
    state: State<'_, Arc<AppState>>,
) -> Result<RemoteControlGrantsStateDto, String> {
    load_remote_control_grants_state(&state.engine).await
}

#[tauri::command]
pub async fn set_remote_control_grant(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    controller_device_id: String,
    granted_scopes: Vec<RemoteControlScopeDto>,
    label: String,
) -> Result<RemoteControlGrantDto, String> {
    let dto = set_remote_control_grant_inner(
        &state.engine,
        controller_device_id,
        granted_scopes,
        label,
    )
    .await?;
    let _ = app.emit(
        EVENT_REMOTE_SETTINGS_CHANGED,
        RemoteSettingsChangedEventDto {
            change: "grant_updated".to_string(),
            controller_name: None,
        },
    );
    let _ = app.emit(EVENT_CHANGED, ());
    Ok(dto)
}

#[tauri::command]
pub async fn revoke_remote_control_grant(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    controller_device_id: String,
) -> Result<RevokeRemoteControlGrantDto, String> {
    let dto = revoke_remote_control_grant_inner(&state.engine, controller_device_id).await?;
    let _ = app.emit(
        EVENT_REMOTE_SETTINGS_CHANGED,
        RemoteSettingsChangedEventDto {
            change: "grant_revoked".to_string(),
            controller_name: None,
        },
    );
    let _ = app.emit(EVENT_CHANGED, ());
    Ok(dto)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{IpAddr, Ipv4Addr, SocketAddr};
    use std::path::Path;
    use unisync_core::{CreateTeamCircleParams, EngineConfig};
    use unisync_protocol::PairingMode;

    async fn start_engine(dir: &Path, name: &str, platform: PlatformKind) -> Arc<UniSyncEngine> {
        let mut cfg = EngineConfig::default_for(dir.to_path_buf(), name.to_string(), platform);
        cfg.bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
        cfg.enable_mdns = false;
        cfg.enable_iroh = false;
        cfg.url_previews_enabled = false;
        UniSyncEngine::start(cfg).await.expect("start engine")
    }

    async fn pair(host: &Arc<UniSyncEngine>, peer: &Arc<UniSyncEngine>) {
        let offer = host
            .start_pairing_acceptor(PairingMode::Pin6, 60)
            .expect("start pairing");
        let pin = offer.pin6.expect("pin6");
        peer.pair_with_pin(host.local_quic_addr(), &pin)
            .await
            .expect("pair with pin");
    }

    #[tokio::test]
    async fn eligible_controllers_strictly_exclude_team_desktop_revoked_and_self_and_sort_deterministically(
    ) {
        let dir = tempfile::tempdir().unwrap();
        let host = start_engine(&dir.path().join("host"), "Desktop PC", PlatformKind::Windows).await;
        let android_z = start_engine(
            &dir.path().join("android-z"),
            "zeta Pixel",
            PlatformKind::Android,
        )
        .await;
        let ios_a =
            start_engine(&dir.path().join("ios-a"), "Alpha iPhone", PlatformKind::Ios).await;
        let linux_desktop = start_engine(
            &dir.path().join("linux"),
            "Linux Desktop",
            PlatformKind::Linux,
        )
        .await;
        let team_ios = start_engine(
            &dir.path().join("team-ios"),
            "Teammate iPhone",
            PlatformKind::Ios,
        )
        .await;

        pair(&host, &android_z).await;
        pair(&host, &ios_a).await;
        pair(&host, &linux_desktop).await;

        let team = host
            .create_team_circle(CreateTeamCircleParams::default())
            .expect("create team");
        team_ios
            .join_team_circle_room_code(
                team.team_circle_id,
                host.local_quic_addr(),
                &team.room_code.expect("room code"),
            )
            .await
            .expect("join team");

        // Verify sorting with explicit connected set: connected first, then case-insensitive name.
        let mut connected = HashSet::new();
        connected.insert(android_z.device_id());
        let state = build_remote_control_grants_state(&host, &connected).expect("build state");
        assert!(state.grants.is_empty());
        assert_eq!(state.eligible_peers.len(), 2);
        // Connected Android ("zeta Pixel") sorts ahead of disconnected iOS ("Alpha iPhone").
        assert_eq!(state.eligible_peers[0].device_id, android_z.device_id().to_hex());
        assert_eq!(state.eligible_peers[0].platform, "Android");
        assert!(state.eligible_peers[0].connected);
        assert_eq!(state.eligible_peers[1].device_id, ios_a.device_id().to_hex());
        assert_eq!(state.eligible_peers[1].platform, "Ios");
        assert!(!state.eligible_peers[1].connected);

        // When both have identical connection status, sort case-insensitively by device_name.
        connected.insert(ios_a.device_id());
        let both_connected =
            build_remote_control_grants_state(&host, &connected).expect("both connected");
        assert_eq!(
            both_connected
                .eligible_peers
                .iter()
                .map(|p| p.device_name.as_str())
                .collect::<Vec<_>>(),
            vec!["Alpha iPhone", "zeta Pixel"]
        );

        // Set, list, update, and revoke grant through command helpers.
        let created = set_remote_control_grant_inner(
            &host,
            ios_a.device_id().to_hex(),
            vec![
                RemoteControlScopeDto::Startup,
                RemoteControlScopeDto::WorkSafe,
            ],
            "Alpha iPhone".into(),
        )
        .await
        .expect("set grant");
        assert_eq!(created.controller_device_id, ios_a.device_id().to_hex());
        assert_eq!(
            created.granted_scopes,
            vec![
                RemoteControlScopeDto::Startup,
                RemoteControlScopeDto::WorkSafe,
            ]
        );

        let after_grant = load_remote_control_grants_state(&host)
            .await
            .expect("load after grant");
        assert_eq!(after_grant.grants.len(), 1);
        let ios_entry = after_grant
            .eligible_peers
            .iter()
            .find(|p| p.device_id == ios_a.device_id().to_hex())
            .expect("ios peer present");
        assert_eq!(ios_entry.grant.as_ref(), Some(&created));

        // Granting to Team-only peer, desktop peer, self, or invalid params fails with sanitized errors.
        for (target_id, scopes, label) in [
            (
                team_ios.device_id().to_hex(),
                vec![RemoteControlScopeDto::Startup],
                "Team Peer".to_string(),
            ),
            (
                linux_desktop.device_id().to_hex(),
                vec![RemoteControlScopeDto::Startup],
                "Linux".to_string(),
            ),
            (
                host.device_id().to_hex(),
                vec![RemoteControlScopeDto::Startup],
                "Self".to_string(),
            ),
            (
                "not-hex".to_string(),
                vec![RemoteControlScopeDto::Startup],
                "Bad".to_string(),
            ),
            (
                ios_a.device_id().to_hex(),
                vec![],
                "Empty Scopes".to_string(),
            ),
            (
                ios_a.device_id().to_hex(),
                vec![RemoteControlScopeDto::Startup],
                "Bad\nLabel".to_string(),
            ),
        ] {
            let err = set_remote_control_grant_inner(&host, target_id, scopes, label)
                .await
                .expect_err("invalid grant must fail");
            assert!(
                !err.contains(&dir.path().to_string_lossy().to_string()),
                "error must never leak filesystem paths: {err}"
            );
        }

        // Revoking grant succeeds and clears it.
        let revoked = revoke_remote_control_grant_inner(&host, ios_a.device_id().to_hex())
            .await
            .expect("revoke grant");
        assert!(revoked.revoked);
        let revoked_again = revoke_remote_control_grant_inner(&host, ios_a.device_id().to_hex())
            .await
            .expect("second revoke is idempotent");
        assert!(!revoked_again.revoked);

        // Revoking a Personal Circle device excludes it from eligible_peers as well.
        host.revoke_device(android_z.device_id(), "retired")
            .await
            .expect("revoke android");
        let after_device_revoke = load_remote_control_grants_state(&host)
            .await
            .expect("load after device revoke");
        assert_eq!(after_device_revoke.eligible_peers.len(), 1);
        assert_eq!(
            after_device_revoke.eligible_peers[0].device_id,
            ios_a.device_id().to_hex()
        );

        host.shutdown();
        android_z.shutdown();
        ios_a.shutdown();
        linux_desktop.shutdown();
        team_ios.shutdown();
    }
}
