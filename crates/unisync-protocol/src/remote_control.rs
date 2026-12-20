//! Personal Circle only. Never include credentials, paths or clipboard content in a snapshot.
use crate::{ClipboardDownloadMode, ClipboardDownloadPolicy, DeviceId, PlatformKind};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

// The workspace API uses the same hex IDs as Circle and Teams.
mod device_hex {
    use super::*;
    pub fn serialize<S: serde::Serializer>(id: &DeviceId, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&id.to_hex())
    }
    pub fn deserialize<'de, D: serde::Deserializer<'de>>(d: D) -> Result<DeviceId, D::Error> {
        DeviceId::from_hex(&String::deserialize(d)?).map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteHostPlatform {
    Macos,
    Windows,
    Linux,
}

impl RemoteHostPlatform {
    pub fn from_platform(platform: PlatformKind) -> Option<Self> {
        match platform {
            PlatformKind::MacOs => Some(Self::Macos),
            PlatformKind::Windows => Some(Self::Windows),
            PlatformKind::Linux => Some(Self::Linux),
            _ => None,
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteDisplaySession {
    Native,
    X11,
    Wayland,
    #[default]
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteControlScope {
    Startup,
    Hotkeys,
    WorkSafe,
    SyncPolicy,
    DiagnosticsRead,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LocalOnlyCapability {
    OsAccessibility,
    McpServerAuth,
    ScriptPluginApproval,
    QuickSaveFolder,
    BackupPassphrase,
    OsPermissions,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalOnlyStatus {
    pub capability: LocalOnlyCapability,
    /// Configured/enabled, or unknown. Never the value of the setting.
    pub enabled: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteControlGrant {
    #[serde(with = "device_hex")]
    pub controller_device_id: DeviceId,
    pub granted_scopes: Vec<RemoteControlScope>,
    pub granted_at_ms: u64,
    pub label: String,
}

/// Unavailable or out-of-scope values are absent (null), never invented defaults.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteHostSnapshot {
    #[serde(with = "device_hex")]
    pub host_device_id: DeviceId,
    pub host_name: String,
    pub platform: RemoteHostPlatform,
    pub display_session: RemoteDisplaySession,
    pub online: bool,
    pub last_seen_ms: u64,
    pub authorized: bool,
    pub granted_scopes: Vec<RemoteControlScope>,
    pub startup_enabled: Option<bool>,
    pub hotkey_preset: Option<String>,
    pub available_hotkey_presets: Vec<String>,
    pub work_safe: Option<bool>,
    pub auto_sync: Option<bool>,
    pub incoming_mode: Option<ClipboardDownloadMode>,
    pub limit_bytes: Option<u64>,
    pub local_only_statuses: Vec<LocalOnlyStatus>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemoteControlRequest {
    pub request_id: Uuid,
    #[serde(with = "device_hex")]
    pub target_device_id: DeviceId,
    pub action: RemoteControlAction,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    rename_all = "snake_case",
    tag = "action",
    content = "value",
    deny_unknown_fields
)]
pub enum RemoteControlAction {
    FetchSnapshot,
    SetStartup(bool),
    SetHotkeyPreset(String),
    SetWorkSafe(bool),
    SetAutoSync(bool),
    SetIncomingPolicy {
        mode: ClipboardDownloadMode,
        limit_bytes: u64,
    },
    /// Decode attempted changes only to return LocalApprovalRequired. No payload or setter.
    SetLocalOnly(LocalOnlyCapability),
}

fn valid_preset(name: &str) -> bool {
    (1..=128).contains(&name.len())
        && !name.trim().is_empty()
        && !name.chars().any(char::is_control)
}

impl RemoteControlAction {
    /// Structural validation only. Authorization always belongs to the host.
    pub fn valid_parameters(&self) -> bool {
        match self {
            Self::SetHotkeyPreset(name) => valid_preset(name),
            Self::SetIncomingPolicy { mode, limit_bytes } => ClipboardDownloadPolicy {
                mode: *mode,
                limit_bytes: *limit_bytes,
            }
            .is_valid(),
            _ => true,
        }
    }
}

impl RemoteHostSnapshot {
    /// Only bounded, scoped fields may enter the phone's persistent cache.
    /// Identity, platform and name are bound separately to the signed peer profile.
    pub fn valid_settings(&self) -> bool {
        use RemoteControlScope as Scope;
        let scopes = &self.granted_scopes;
        let statuses = &self.local_only_statuses;
        let presets = &self.available_hotkey_presets;
        (1..=5).contains(&scopes.len())
            && scopes
                .iter()
                .enumerate()
                .all(|(i, s)| !scopes[..i].contains(s))
            && statuses.len() <= 6
            && statuses
                .iter()
                .enumerate()
                .all(|(i, s)| !statuses[..i].iter().any(|v| v.capability == s.capability))
            && presets.len() <= 64
            && presets
                .iter()
                .enumerate()
                .all(|(i, name)| valid_preset(name) && !presets[..i].contains(name))
            && self.hotkey_preset.as_deref().is_none_or(valid_preset)
            && (scopes.contains(&Scope::Hotkeys)
                || (self.hotkey_preset.is_none() && presets.is_empty()))
            && (scopes.contains(&Scope::Startup) || self.startup_enabled.is_none())
            && (scopes.contains(&Scope::WorkSafe) || self.work_safe.is_none())
            && (scopes.contains(&Scope::DiagnosticsRead)
                || (statuses.is_empty() && self.display_session == RemoteDisplaySession::Unknown))
            && match (self.incoming_mode, self.limit_bytes) {
                (Some(mode), Some(limit_bytes)) => {
                    scopes.contains(&Scope::SyncPolicy)
                        && ClipboardDownloadPolicy { mode, limit_bytes }.is_valid()
                }
                (None, None) => self.auto_sync.is_none() || scopes.contains(&Scope::SyncPolicy),
                _ => false,
            }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteControlResultStatus {
    Confirmed,
    Declined,
    Unauthorized,
    TeamPeerForbidden,
    LocalApprovalRequired,
    UnsupportedOnPlatform,
    HostOffline,
    InvalidRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteControlResponse {
    pub request_id: Uuid,
    #[serde(with = "device_hex")]
    pub host_device_id: DeviceId,
    pub status: RemoteControlResultStatus,
    pub snapshot: Option<RemoteHostSnapshot>,
    pub message: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{decode_payload, encode_frame, WireMessage};

    #[test]
    fn framed_remote_actions_round_trip() {
        for action in [
            RemoteControlAction::FetchSnapshot,
            RemoteControlAction::SetStartup(true),
            RemoteControlAction::SetHotkeyPreset("compact".into()),
            RemoteControlAction::SetWorkSafe(false),
            RemoteControlAction::SetAutoSync(false),
            RemoteControlAction::SetIncomingPolicy {
                mode: ClipboardDownloadMode::SizeLimit,
                limit_bytes: 123,
            },
            RemoteControlAction::SetLocalOnly(LocalOnlyCapability::OsPermissions),
        ] {
            let msg = WireMessage::RemoteControlRequest(RemoteControlRequest {
                request_id: Uuid::new_v4(),
                target_device_id: DeviceId([1; 16]),
                action,
            });
            assert_eq!(
                decode_payload(&encode_frame(&msg).unwrap()[4..]).unwrap(),
                msg
            );
        }
    }
}
