//! No device-supplied authorization fields. Grant management stays on this engine.
use serde_json::{json, Value};
use std::sync::Arc;
use unisync_core::{EngineError, UniSyncEngine};
use unisync_protocol::{DeviceId, RemoteControlAction};

const INVALID: &str = "Invalid remote control request";
const FAILED: &str = "Could not access local remote control settings";

async fn grant_operation(
    op: impl FnOnce() -> Result<Value, EngineError> + Send + 'static,
) -> Result<Value, String> {
    tokio::task::spawn_blocking(op)
        .await
        .map_err(|_| FAILED)?
        .map_err(|e| match e {
            EngineError::State(_) => INVALID.into(),
            _ => FAILED.into(),
        })
}

fn device(args: &Value, key: &str) -> Result<DeviceId, String> {
    args[key]
        .as_str()
        .filter(|s| s.len() == 32)
        .and_then(|s| DeviceId::from_hex(s).ok())
        .ok_or_else(|| INVALID.into())
}

pub(super) async fn handle(
    engine: Arc<UniSyncEngine>,
    op: &str,
    mut args: Value,
) -> Result<Value, String> {
    let fields: &[&str] = match op {
        "listHosts" | "listGrants" => &[],
        "fetchHost" => &["device_id"],
        "requestChange" => &["device_id", "action", "value"],
        "setGrant" => &["controller_device_id", "granted_scopes", "label"],
        "revokeGrant" => &["controller_device_id"],
        _ => return Err(INVALID.into()),
    };
    let map = args.as_object().ok_or(INVALID)?;
    if map.len() != fields.len() || fields.iter().any(|k| !map.contains_key(*k)) {
        return Err(INVALID.into());
    }
    match op {
        "listHosts" => Ok(json!({"hosts":engine.list_remote_hosts().await.map_err(|_| FAILED)?})),
        "fetchHost" | "requestChange" => {
            let id = device(&args, "device_id")?;
            let action = if op == "fetchHost" {
                RemoteControlAction::FetchSnapshot
            } else {
                args.as_object_mut().ok_or(INVALID)?.remove("device_id");
                let action = serde_json::from_value(args).map_err(|_| INVALID)?;
                if matches!(action, RemoteControlAction::FetchSnapshot)
                    || !action.valid_parameters()
                {
                    return Err(INVALID.into());
                }
                action
            };
            Ok(json!(engine.request_remote_control(id, action).await))
        }
        "listGrants" => {
            grant_operation(move || Ok(json!({"grants":engine.list_remote_grants()?}))).await
        }
        "setGrant" => {
            let id = device(&args, "controller_device_id")?;
            let scopes =
                serde_json::from_value(args["granted_scopes"].take()).map_err(|_| INVALID)?;
            let label = args["label"].as_str().ok_or(INVALID)?.to_owned();
            grant_operation(move || Ok(json!(engine.set_remote_grant(id, scopes, label)?))).await
        }
        "revokeGrant" => {
            let id = device(&args, "controller_device_id")?;
            grant_operation(move || Ok(json!({"revoked":engine.revoke_remote_grant(id)?}))).await
        }
        _ => Err(INVALID.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::request;
    use unisync_core::EngineConfig;
    use unisync_protocol::{PairingMode, PlatformKind};

    #[tokio::test]
    async fn remote_workspace_contract_and_invalid_actions() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = |name: &str, platform| {
            let mut cfg = EngineConfig::default_for(tmp.path().join(name), name.into(), platform);
            cfg.enable_mdns = false;
            cfg.enable_iroh = false;
            cfg.bind_addr = "127.0.0.1:0".parse().unwrap();
            cfg
        };
        let host = UniSyncEngine::start(cfg("Desktop", PlatformKind::MacOs))
            .await
            .unwrap();
        let phone = UniSyncEngine::start(cfg("Phone", PlatformKind::Ios))
            .await
            .unwrap();
        let pin = host
            .start_pairing_acceptor(PairingMode::Pin6, 60)
            .unwrap()
            .pin6
            .unwrap();
        phone
            .pair_with_pin(host.local_quic_addr(), &pin)
            .await
            .unwrap();
        phone
            .connect_peer_quic(host.device_id(), host.local_quic_addr())
            .await
            .unwrap();
        let local = |op: &str, args| request(host.clone(), format!("remote.{op}"), args);
        let mobile = |op: &str, args| request(phone.clone(), format!("remote.{op}"), args);
        let controller = phone.device_id().to_hex();
        let id = host.device_id().to_hex();
        for (op, args) in [
            ("listGrants", json!({"unknown":true})),
            ("listHosts", json!({"unknown":true})),
            ("fetchHost", json!({"device_id":id,"unknown":true})),
            (
                "setGrant",
                json!({"controller_device_id":controller,"label":"Phone","granted_scopes":[]}),
            ),
            (
                "setGrant",
                json!({"controller_device_id":controller,"label":"Phone","granted_scopes":["work_safe"],"unknown":true}),
            ),
            (
                "revokeGrant",
                json!({"controller_device_id":controller,"unknown":true}),
            ),
        ] {
            assert_eq!(local(op, args).await.unwrap_err(), INVALID);
        }
        assert_eq!(
            mobile("revokeGrant", json!({"controller_device_id":id}))
                .await
                .unwrap_err(),
            INVALID
        );
        assert_eq!(
            mobile("listHosts", json!({})).await.unwrap()["hosts"][0]["device_id"],
            id
        );
        let grant = local(
            "setGrant",
            json!({"controller_device_id":controller,
            "granted_scopes":["work_safe","sync_policy"],"label":"Phone"}),
        )
        .await
        .unwrap();
        assert_eq!(grant["controller_device_id"], controller);
        assert_eq!(
            local("listGrants", json!({})).await.unwrap()["grants"][0],
            grant
        );
        let snapshot = mobile("fetchHost", json!({"device_id":id})).await.unwrap();
        assert_eq!(snapshot["status"], "confirmed");
        assert_eq!(snapshot["snapshot"]["host_device_id"], id);
        assert_eq!(snapshot["snapshot"]["platform"], "macos");
        let changed = mobile(
            "requestChange",
            json!({"device_id":id,"action":"set_work_safe","value":true}),
        )
        .await
        .unwrap();
        assert_eq!(changed["snapshot"]["work_safe"], true);
        let policy = mobile("requestChange", json!({"device_id":id,"action":"set_incoming_policy","value":{"mode":"text_only","limit_bytes":0}})).await.unwrap();
        assert_eq!(policy["snapshot"]["incoming_mode"], "text_only");
        let refused = mobile(
            "requestChange",
            json!({"device_id":id,"action":"set_local_only","value":"os_permissions"}),
        )
        .await
        .unwrap();
        assert_eq!(refused["status"], "local_approval_required");
        for bad in [
            json!({"device_id":id, "action":"set_work_safe","value":"false"}),
            json!({"device_id":id,"action":"set_work_safe","value":false,"controller_device_id":controller}),
            json!({"device_id":id, "action":"set_grant"}),
        ] {
            assert!(mobile("requestChange", bad).await.is_err());
        }
        assert!(host.get_spaces_state().work_safe);
        assert_eq!(
            local("revokeGrant", json!({"controller_device_id":controller}))
                .await
                .unwrap()["revoked"],
            true
        );
        assert_eq!(
            mobile("fetchHost", json!({"device_id":id})).await.unwrap()["status"],
            "unauthorized"
        );
        host.shutdown();
        for bad in [
            json!({"device_id":id, "action":"set_hotkey_preset","value":""}),
            json!({"device_id":id, "action":"set_hotkey_preset","value":"x".repeat(129)}),
            json!({"device_id":id, "action":"set_incoming_policy","value":{"mode":"size_limit","limit_bytes":0}}),
            json!({"device_id":id, "action":"set_incoming_policy","value":{"mode":"off","limit_bytes":0,"unknown":true}}),
        ] {
            assert_eq!(mobile("requestChange", bad).await.unwrap_err(), INVALID);
        }
        phone.shutdown();
    }
}
