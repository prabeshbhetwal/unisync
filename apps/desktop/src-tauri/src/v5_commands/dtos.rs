//! UniSync Aether v5.1 IPC Data Transfer Objects (DTOs).
//!
//! Every struct, enum variant, and JSON field name in this module matches
//! `apps/desktop/src/types.ts` and `apps/desktop/src/api.ts` 100%.

use serde::{Deserialize, Deserializer, Serialize};
use std::collections::HashMap;
use unisync_core::{ShieldRule, ShieldSeverity, ShieldVerdict, SpaceRuleMatchKind};
use unisync_protocol::{
    ColorInfo, RemoteControlGrant, RemoteControlScope, SpaceId, SpaceRole, TeamAutoAcceptPolicy,
    TeamJoinPolicy, TeamRole, TeamTtlMode,
};

// =============================================================================
// Event Name Constants (Team & Spaces events; overlay/HUD/stack live in overlay_windows)
// =============================================================================

pub const EVENT_OPEN_TEAM_DISPATCH: &str = "unisync://open-team-dispatch";
pub const EVENT_TEAM_OFFER: &str = "unisync://team-offer";
pub const EVENT_TEAM_RECEIPT: &str = "unisync://team-receipt";
pub const EVENT_SPACES_CHANGED: &str = "unisync://spaces-changed";
pub const EVENT_REMOTE_SETTINGS_CHANGED: &str = "remote-settings-changed";

/// Deserializes a JSON field into `Some(Option<T>)` whenever the key is present
/// (so `null` becomes `Some(None)` while an omitted key stays `None` via `#[serde(default)]`).
fn deserialize_present_option<'de, T, D>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: Deserializer<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

// =============================================================================
// Shared File Entry DTO (used by PasteItemDto & TeamInboxItemDto)
// =============================================================================

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileEntryDto {
    pub relative_path: String,
    pub size_bytes: u64,
    pub is_dir: bool,
}

// =============================================================================
// UniSync Spaces DTOs (CD-16 – CD-19)
// =============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpaceIdDto {
    #[default]
    Personal,
    Work,
}

impl From<SpaceId> for SpaceIdDto {
    fn from(value: SpaceId) -> Self {
        match value {
            SpaceId::Personal => Self::Personal,
            SpaceId::Work => Self::Work,
        }
    }
}

impl From<SpaceIdDto> for SpaceId {
    fn from(value: SpaceIdDto) -> Self {
        match value {
            SpaceIdDto::Personal => Self::Personal,
            SpaceIdDto::Work => Self::Work,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpaceScopeDto {
    #[default]
    Personal,
    Work,
    Both,
}

/// Wire JSON representation matching `DeviceSpaceRole = "personal" | "work" | "dual"` in `types.ts`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceSpaceRoleDto {
    #[serde(alias = "personal_only")]
    Personal,
    #[serde(alias = "work_only")]
    Work,
    #[default]
    Dual,
}

impl From<SpaceRole> for DeviceSpaceRoleDto {
    fn from(value: SpaceRole) -> Self {
        match value {
            SpaceRole::PersonalOnly => Self::Personal,
            SpaceRole::WorkOnly => Self::Work,
            SpaceRole::Dual => Self::Dual,
        }
    }
}

impl From<DeviceSpaceRoleDto> for SpaceRole {
    fn from(value: DeviceSpaceRoleDto) -> Self {
        match value {
            DeviceSpaceRoleDto::Personal => Self::PersonalOnly,
            DeviceSpaceRoleDto::Work => Self::WorkOnly,
            DeviceSpaceRoleDto::Dual => Self::Dual,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpaceRoutingMatchKindDto {
    AppId,
    Domain,
    BrowserProfile,
    WifiSsid,
    OsFocus,
    Schedule,
}

impl From<SpaceRuleMatchKind> for SpaceRoutingMatchKindDto {
    fn from(value: SpaceRuleMatchKind) -> Self {
        match value {
            SpaceRuleMatchKind::AppId => Self::AppId,
            SpaceRuleMatchKind::Domain => Self::Domain,
            SpaceRuleMatchKind::BrowserProfile => Self::BrowserProfile,
            SpaceRuleMatchKind::WifiSsid => Self::WifiSsid,
            SpaceRuleMatchKind::OsFocus => Self::OsFocus,
            SpaceRuleMatchKind::Schedule => Self::Schedule,
        }
    }
}

impl From<SpaceRoutingMatchKindDto> for SpaceRuleMatchKind {
    fn from(value: SpaceRoutingMatchKindDto) -> Self {
        match value {
            SpaceRoutingMatchKindDto::AppId => Self::AppId,
            SpaceRoutingMatchKindDto::Domain => Self::Domain,
            SpaceRoutingMatchKindDto::BrowserProfile => Self::BrowserProfile,
            SpaceRoutingMatchKindDto::WifiSsid => Self::WifiSsid,
            SpaceRoutingMatchKindDto::OsFocus => Self::OsFocus,
            SpaceRoutingMatchKindDto::Schedule => Self::Schedule,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpaceRoutingRuleDto {
    pub rule_id: String,
    pub match_kind: SpaceRoutingMatchKindDto,
    pub pattern: String,
    pub target_space: SpaceIdDto,
    pub priority: i32,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpacesStateDto {
    pub enabled: bool,
    pub active_scope: SpaceScopeDto,
    pub work_safe: bool,
    pub device_roles: HashMap<String, DeviceSpaceRoleDto>,
    pub routing_rules: Vec<SpaceRoutingRuleDto>,
    pub auto_detect_app_space: bool,
    pub require_biometric_personal_unlock: bool,
    /// Higher is newer. Windows ignore a state older than the one they show.
    #[serde(default)]
    pub revision: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BridgeClipResultDto {
    pub expires_at_ms: u64,
}

// =============================================================================
// Quick Shelf Device Tabs DTOs (Pillar 2 · CD-10, CD-13)
// =============================================================================

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeviceTabDto {
    pub device_id: String,
    pub display_name: String,
    pub raw_device_name: String,
    pub local_alias: Option<String>,
    pub platform: String,
    pub is_self: bool,
    pub online: bool,
    pub is_revoked: bool,
    pub is_pinned_tab: bool,
    pub pin_order: Option<u32>,
    pub color_slot: u8,
    pub space_role: DeviceSpaceRoleDto,
    pub total_clips: usize,
    pub clips_24h: usize,
    pub has_active_otp: bool,
    pub last_clip_ms: Option<u64>,
    pub last_seen_ms: Option<u64>,
    pub latency_ms: Option<f64>,
    pub score: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ShelfTabStateDto {
    pub devices: Vec<DeviceTabDto>,
    pub archived_devices: Vec<DeviceTabDto>,
    pub zero_clip_devices: Vec<DeviceTabDto>,
    pub active_team_circles_count: usize,
    pub unread_team_inbox_count: usize,
    pub pinned_count: usize,
    pub total_personal_clips: usize,
    pub spaces_enabled: bool,
    pub active_space: SpaceScopeDto,
    pub work_safe: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceHitCountDto {
    pub device_id: String,
    pub device_name: String,
    pub hit_count: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceTabPrefUpdateDto {
    pub device_id: String,
    #[serde(default, deserialize_with = "deserialize_present_option")]
    pub local_alias: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_present_option")]
    pub color_slot: Option<Option<u8>>,
    #[serde(default)]
    pub is_pinned_tab: Option<bool>,
    #[serde(default, deserialize_with = "deserialize_present_option")]
    pub pin_order: Option<Option<u32>>,
}

// =============================================================================
// LAN Team Circle & 10/6/2 Selective Dispatch DTOs (Pillar 4 · CD-11 – CD-19)
// =============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TeamRoleDto {
    Host,
    CoHost,
    Member,
}

impl From<TeamRole> for TeamRoleDto {
    fn from(value: TeamRole) -> Self {
        match value {
            TeamRole::Host => Self::Host,
            TeamRole::CoHost => Self::CoHost,
            TeamRole::Member => Self::Member,
        }
    }
}

impl From<TeamRoleDto> for TeamRole {
    fn from(value: TeamRoleDto) -> Self {
        match value {
            TeamRoleDto::Host => Self::Host,
            TeamRoleDto::CoHost => Self::CoHost,
            TeamRoleDto::Member => Self::Member,
        }
    }
}

/// Wire JSON representation matching `TeamTtlMode = "ephemeral_4h" | "today" | "persistent"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum TeamTtlModeDto {
    #[default]
    #[serde(rename = "ephemeral_4h", alias = "ephemeral_session")]
    Ephemeral4h,
    #[serde(rename = "today")]
    Today,
    #[serde(rename = "persistent")]
    Persistent,
}

impl From<TeamTtlMode> for TeamTtlModeDto {
    fn from(value: TeamTtlMode) -> Self {
        match value {
            TeamTtlMode::EphemeralSession => Self::Ephemeral4h,
            TeamTtlMode::Today => Self::Today,
            TeamTtlMode::Persistent => Self::Persistent,
        }
    }
}

impl From<TeamTtlModeDto> for TeamTtlMode {
    fn from(value: TeamTtlModeDto) -> Self {
        match value {
            TeamTtlModeDto::Ephemeral4h => Self::EphemeralSession,
            TeamTtlModeDto::Today => Self::Today,
            TeamTtlModeDto::Persistent => Self::Persistent,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TeamJoinPolicyDto {
    #[default]
    CodeAndNearby,
    CodeOrQrOnly,
    Locked,
}

impl From<TeamJoinPolicy> for TeamJoinPolicyDto {
    fn from(value: TeamJoinPolicy) -> Self {
        match value {
            TeamJoinPolicy::CodeAndNearby => Self::CodeAndNearby,
            TeamJoinPolicy::CodeOrQrOnly => Self::CodeOrQrOnly,
            TeamJoinPolicy::Locked => Self::Locked,
        }
    }
}

impl From<TeamJoinPolicyDto> for TeamJoinPolicy {
    fn from(value: TeamJoinPolicyDto) -> Self {
        match value {
            TeamJoinPolicyDto::CodeAndNearby => Self::CodeAndNearby,
            TeamJoinPolicyDto::CodeOrQrOnly => Self::CodeOrQrOnly,
            TeamJoinPolicyDto::Locked => Self::Locked,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TeamAutoAcceptPolicyDto {
    #[default]
    AskEveryTime,
    #[serde(alias = "auto_accept_under_10mb", alias = "auto_accept_all")]
    AutoAcceptCircle,
}

impl From<TeamAutoAcceptPolicy> for TeamAutoAcceptPolicyDto {
    fn from(value: TeamAutoAcceptPolicy) -> Self {
        match value {
            TeamAutoAcceptPolicy::AskEveryTime => Self::AskEveryTime,
            TeamAutoAcceptPolicy::AutoAcceptUnder10Mb | TeamAutoAcceptPolicy::AutoAcceptAll => {
                Self::AutoAcceptCircle
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TeamCircleStatusDto {
    Active,
    Expired,
    Dissolved,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TeamMemberDeviceDto {
    pub device_id: String,
    pub device_name: String,
    pub platform: String,
    pub online: bool,
    pub latency_ms: Option<f64>,
    pub color_slot: u8,
    #[serde(default)]
    pub is_self: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TeamMemberUserDto {
    pub user_id: String,
    pub display_name: String,
    pub initials: String,
    pub fingerprint_short: String,
    pub avatar_seed: String,
    pub role: TeamRoleDto,
    pub color_slot: u8,
    #[serde(default)]
    pub is_self: bool,
    #[serde(default)]
    pub auto_accept_sender: bool,
    pub devices: Vec<TeamMemberDeviceDto>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamNearbyJoinRequestDto {
    pub request_id: String,
    pub peer_device_id: String,
    pub team_circle_id: String,
    pub user_id: String,
    pub display_name: String,
    pub device_name: String,
    pub platform: String,
    pub verification_code: String,
    pub motif_seed: String,
    pub requested_at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamNearbyJoinRequestedDto {
    pub request_id: String,
    pub verification_code: String,
    pub motif_seed: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TeamCircleDto {
    pub team_circle_id: String,
    pub name: String,
    pub monogram: String,
    pub local_role: TeamRoleDto,
    pub ttl_mode: TeamTtlModeDto,
    pub expires_at_ms: Option<u64>,
    pub join_policy: TeamJoinPolicyDto,
    pub lan_only: bool,
    pub allow_mesh_vpn: bool,
    pub allow_self_device_addition: bool,
    pub stealth_mdns: bool,
    pub auto_accept_policy: TeamAutoAcceptPolicyDto,
    pub room_code: Option<String>,
    pub qr_uri: Option<String>,
    pub epoch: u64,
    pub status: TeamCircleStatusDto,
    pub members: Vec<TeamMemberUserDto>,
    pub pending_join_requests: Vec<TeamNearbyJoinRequestDto>,
    pub online_member_count: usize,
    pub online_device_count: usize,
    pub created_at_ms: u64,
}

/// PascalCase rule IDs matching `TeamShieldRuleId` in `types.ts`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TeamShieldRuleIdDto {
    OtpCode,
    JwtOrBearer,
    SecretCredential,
    PasswordHeuristic,
    SensitiveFileOrOcr,
    PersonalSpaceGuard,
    PendingOcrAdvisory,
}

impl From<ShieldRule> for TeamShieldRuleIdDto {
    fn from(value: ShieldRule) -> Self {
        match value {
            ShieldRule::OtpCode => Self::OtpCode,
            ShieldRule::JwtOrBearer => Self::JwtOrBearer,
            ShieldRule::SecretCredential => Self::SecretCredential,
            ShieldRule::PasswordHeuristic => Self::PasswordHeuristic,
            ShieldRule::SensitiveFileOrOcr => Self::SensitiveFileOrOcr,
            ShieldRule::PersonalSpaceGuard => Self::PersonalSpaceGuard,
        }
    }
}

impl TeamShieldRuleIdDto {
    pub fn layer(self) -> u8 {
        match self {
            Self::OtpCode => 1,
            Self::JwtOrBearer => 2,
            Self::SecretCredential => 3,
            Self::PasswordHeuristic => 4,
            Self::SensitiveFileOrOcr | Self::PendingOcrAdvisory => 5,
            Self::PersonalSpaceGuard => 6,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShieldFindingSeverityDto {
    Block,
    Advisory,
}

impl From<ShieldSeverity> for ShieldFindingSeverityDto {
    fn from(value: ShieldSeverity) -> Self {
        match value {
            ShieldSeverity::Critical | ShieldSeverity::High => Self::Block,
            ShieldSeverity::Advisory => Self::Advisory,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShieldFindingDto {
    pub item_id: String,
    pub rule_id: TeamShieldRuleIdDto,
    pub layer: u8,
    pub severity: ShieldFindingSeverityDto,
    pub label: String,
    pub reason: String,
    pub masked_preview: String,
    pub overridable: bool,
}

/// Converts a core [`ShieldVerdict`] into the exact list of [`ShieldFindingDto`] rows expected
/// by `TeamDispatchStudio.tsx` (including the Layer 5 `PendingOcrAdvisory` when applicable).
pub fn shield_verdict_to_findings(verdict: &ShieldVerdict) -> Vec<ShieldFindingDto> {
    let item_id = verdict.item_id.to_string();
    let mut findings: Vec<ShieldFindingDto> = verdict
        .matches
        .iter()
        .map(|m| {
            let rule_id = TeamShieldRuleIdDto::from(m.rule);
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
            ShieldFindingDto {
                item_id: item_id.clone(),
                rule_id,
                layer: rule_id.layer(),
                severity: ShieldFindingSeverityDto::from(m.severity),
                label: m.label.clone(),
                reason,
                masked_preview: m
                    .masked_preview
                    .clone()
                    .unwrap_or_else(|| "••••••".to_string()),
                overridable: true,
            }
        })
        .collect();

    if verdict.pending_ocr_advisory {
        findings.push(ShieldFindingDto {
            item_id,
            rule_id: TeamShieldRuleIdDto::PendingOcrAdvisory,
            layer: 5,
            severity: ShieldFindingSeverityDto::Advisory,
            label: "OCR Pending".to_string(),
            reason: "OCR still scanning — verify image before sending".to_string(),
            masked_preview: "Screenshot".to_string(),
            overridable: true,
        });
    }

    findings
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamDispatchRouteDto {
    pub recipient_user_id: String,
    pub recipient_device_ids: Vec<String>,
    pub item_ids: Vec<String>,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub overridden_secret_item_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamDispatchPlanDto {
    pub review_versions: std::collections::HashMap<uuid::Uuid, String>,
    pub team_circle_id: String,
    pub ttl_secs: u64,
    pub routes: Vec<TeamDispatchRouteDto>,
}

/// PascalCase dispatch state matching `TeamDispatchState` in `types.ts`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TeamDispatchStateDto {
    QueuedOffline,
    Offering,
    AwaitingConsent,
    Streaming,
    AcceptedVerified,
    Declined,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamDispatchDeviceReceiptDto {
    pub dispatch_id: String,
    pub recipient_user_id: String,
    pub recipient_user_name: String,
    pub recipient_initials: String,
    pub recipient_device_id: String,
    pub recipient_device_name: String,
    pub recipient_platform: String,
    pub item_count: usize,
    pub accepted_item_count: usize,
    pub total_bytes: u64,
    pub transferred_bytes: u64,
    pub state: TeamDispatchStateDto,
    pub blake3_receipt: Option<String>,
    pub error: Option<String>,
    pub updated_at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamDispatchBatchReceiptDto {
    pub batch_id: String,
    pub team_circle_id: String,
    pub team_circle_name: String,
    pub created_at_ms: u64,
    pub ttl_secs: u64,
    pub device_receipts: Vec<TeamDispatchDeviceReceiptDto>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RespondTeamOfferActionDto {
    AcceptAll,
    AcceptSubset,
    Decline,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TeamInboxItemDto {
    pub team_item_id: String,
    pub dispatch_id: String,
    pub team_circle_id: String,
    pub team_circle_name: String,
    pub team_circle_monogram: String,
    pub sender_user_id: String,
    pub sender_display_name: String,
    pub sender_device_name: String,
    pub received_at_ms: u64,
    pub expires_at_ms: Option<u64>,
    pub primary_type: String,
    pub preview_text: String,
    pub html_content: Option<String>,
    pub is_code_snippet: bool,
    pub code_language: Option<String>,
    pub color_info: Option<ColorInfo>,
    pub file_name: Option<String>,
    pub file_entries: Vec<FileEntryDto>,
    pub thumbnail_data_url: Option<String>,
    pub image_width: Option<u32>,
    pub image_height: Option<u32>,
    pub mime_type: Option<String>,
    pub total_size_bytes: u64,
    pub ocr_text: Option<String>,
    pub url_title: Option<String>,
    pub marked_sensitive: bool,
    pub blake3_receipt: Option<String>,
    pub promoted_paste_id: Option<String>,
    pub promoted_space_id: Option<SpaceIdDto>,
    pub saved_file_dir: Option<String>,
    pub is_dismissed: bool,
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TeamInboxBundleDto {
    pub dispatch_id: String,
    pub team_circle_id: String,
    pub team_circle_name: String,
    pub team_circle_monogram: String,
    pub sender_user_id: String,
    pub sender_display_name: String,
    pub sender_initials: String,
    pub sender_device_name: String,
    pub received_at_ms: u64,
    pub expires_at_ms: Option<u64>,
    pub note: Option<String>,
    pub items: Vec<TeamInboxItemDto>,
    pub has_sensitive_items: bool,
    pub unread: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamArrivalOfferItemDto {
    pub item_id: String,
    pub primary_type: String,
    pub preview_text: String,
    pub file_name: Option<String>,
    pub total_size_bytes: u64,
    pub thumbnail_data_url: Option<String>,
    pub marked_sensitive: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamArrivalOfferDto {
    pub dispatch_id: String,
    pub team_circle_id: String,
    pub team_circle_name: String,
    pub team_circle_monogram: String,
    pub sender_user_id: String,
    pub sender_display_name: String,
    pub sender_initials: String,
    pub sender_device_name: String,
    pub note: Option<String>,
    pub offered_at_ms: u64,
    pub expires_at_ms: Option<u64>,
    pub total_bytes: u64,
    pub items: Vec<TeamArrivalOfferItemDto>,
    pub has_sensitive_items: bool,
}

// =============================================================================
// Opt-In Remote Computer Controls DTOs (PRO-86)
// =============================================================================

/// Wire JSON scope representation matching `RemoteControlScope` in `apps/desktop/src/types.ts`
/// (`"startup" | "hotkeys" | "work_safe" | "sync_policy" | "diagnostics_read"`).
pub type RemoteControlScopeDto = RemoteControlScope;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteControlGrantDto {
    pub controller_device_id: String,
    pub granted_scopes: Vec<RemoteControlScopeDto>,
    pub granted_at_ms: u64,
    pub label: String,
}

impl From<RemoteControlGrant> for RemoteControlGrantDto {
    fn from(grant: RemoteControlGrant) -> Self {
        Self {
            controller_device_id: grant.controller_device_id.to_hex(),
            granted_scopes: grant.granted_scopes,
            granted_at_ms: grant.granted_at_ms,
            label: grant.label,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EligibleRemoteControllerDto {
    pub device_id: String,
    pub device_name: String,
    pub platform: String,
    pub connected: bool,
    pub last_seen_ms: Option<u64>,
    pub grant: Option<RemoteControlGrantDto>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteControlGrantsStateDto {
    pub grants: Vec<RemoteControlGrantDto>,
    pub eligible_peers: Vec<EligibleRemoteControllerDto>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RevokeRemoteControlGrantDto {
    pub revoked: bool,
}

/// Payload for `"remote-settings-changed"` (`{ change: string }` in `apps/desktop/src/types.ts`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteSettingsChangedEventDto {
    pub change: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub controller_name: Option<String>,
}

// =============================================================================
// Event Payloads (camelCase matching apps/desktop/src/api.ts)
// =============================================================================

/// Payload for `"unisync://open-team-dispatch"` (`{ itemIds: string[] }` in `api.ts`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenTeamDispatchEvent {
    #[serde(rename = "itemIds")]
    pub item_ids: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hotkeys::{HotkeyPrefs, HotkeyPresetId};
    use crate::overlay_windows::{
        OverlayMode, OverlayOpenPartialPayload, OverlayOpenPayload, ShelfPopoverMode,
    };
    use crate::paste_stack::{PasteStackItemDto, PasteStackMode, PasteStackStateDto};
    use unisync_core::ShieldMatch;
    use uuid::Uuid;

    #[test]
    fn spaces_dtos_serialize_matching_types_ts() {
        assert_eq!(serde_json::to_string(&SpaceIdDto::Personal).unwrap(), "\"personal\"");
        assert_eq!(serde_json::to_string(&SpaceIdDto::Work).unwrap(), "\"work\"");
        assert_eq!(serde_json::to_string(&SpaceScopeDto::Both).unwrap(), "\"both\"");
        assert_eq!(serde_json::to_string(&DeviceSpaceRoleDto::Personal).unwrap(), "\"personal\"");
        assert_eq!(serde_json::to_string(&DeviceSpaceRoleDto::Work).unwrap(), "\"work\"");
        assert_eq!(serde_json::to_string(&DeviceSpaceRoleDto::Dual).unwrap(), "\"dual\"");

        assert_eq!(
            serde_json::from_str::<DeviceSpaceRoleDto>("\"personal_only\"").unwrap(),
            DeviceSpaceRoleDto::Personal
        );
        assert_eq!(
            serde_json::from_str::<DeviceSpaceRoleDto>("\"work_only\"").unwrap(),
            DeviceSpaceRoleDto::Work
        );

        let mut device_roles = HashMap::new();
        device_roles.insert("dev-1".to_string(), DeviceSpaceRoleDto::Work);
        let state = SpacesStateDto {
            enabled: true,
            active_scope: SpaceScopeDto::Work,
            work_safe: true,
            device_roles,
            routing_rules: vec![SpaceRoutingRuleDto {
                rule_id: "rule-vscode".to_string(),
                match_kind: SpaceRoutingMatchKindDto::AppId,
                pattern: "Code".to_string(),
                target_space: SpaceIdDto::Work,
                priority: 10,
                enabled: true,
            }],
            auto_detect_app_space: true,
            require_biometric_personal_unlock: false,
            revision: 7,
        };
        let val = serde_json::to_value(&state).unwrap();
        assert_eq!(val["enabled"], true);
        assert_eq!(val["active_scope"], "work");
        assert_eq!(val["work_safe"], true);
        assert_eq!(val["device_roles"]["dev-1"], "work");
        assert_eq!(val["routing_rules"][0]["match_kind"], "app_id");
        assert_eq!(val["routing_rules"][0]["target_space"], "work");
        let rt: SpacesStateDto = serde_json::from_value(val).unwrap();
        assert_eq!(rt, state);
    }

    #[test]
    fn device_tab_pref_update_distinguishes_omitted_vs_null_vs_value() {
        let partial: DeviceTabPrefUpdateDto =
            serde_json::from_str(r#"{"device_id":"d1","is_pinned_tab":true}"#).unwrap();
        assert_eq!(partial.device_id, "d1");
        assert_eq!(partial.local_alias, None);
        assert_eq!(partial.color_slot, None);
        assert_eq!(partial.is_pinned_tab, Some(true));
        assert_eq!(partial.pin_order, None);

        let cleared: DeviceTabPrefUpdateDto =
            serde_json::from_str(r#"{"device_id":"d1","local_alias":null,"color_slot":3}"#)
                .unwrap();
        assert_eq!(cleared.local_alias, Some(None));
        assert_eq!(cleared.color_slot, Some(Some(3)));
        assert_eq!(cleared.is_pinned_tab, None);

        let named: DeviceTabPrefUpdateDto =
            serde_json::from_str(r#"{"device_id":"d1","local_alias":"Work Mac"}"#).unwrap();
        assert_eq!(named.local_alias, Some(Some("Work Mac".to_string())));
    }

    #[test]
    fn team_enums_and_shield_findings_match_types_ts_casing() {
        assert_eq!(serde_json::to_string(&TeamRoleDto::CoHost).unwrap(), "\"co_host\"");
        assert_eq!(serde_json::to_string(&TeamTtlModeDto::Ephemeral4h).unwrap(), "\"ephemeral_4h\"");
        assert_eq!(
            serde_json::from_str::<TeamTtlModeDto>("\"ephemeral_session\"").unwrap(),
            TeamTtlModeDto::Ephemeral4h
        );
        assert_eq!(
            serde_json::to_string(&TeamJoinPolicyDto::CodeAndNearby).unwrap(),
            "\"code_and_nearby\""
        );
        assert_eq!(
            serde_json::to_string(&TeamAutoAcceptPolicyDto::AutoAcceptCircle).unwrap(),
            "\"auto_accept_circle\""
        );
        assert_eq!(
            serde_json::to_string(&TeamDispatchStateDto::AcceptedVerified).unwrap(),
            "\"AcceptedVerified\""
        );
        assert_eq!(
            serde_json::to_string(&TeamShieldRuleIdDto::PersonalSpaceGuard).unwrap(),
            "\"PersonalSpaceGuard\""
        );
        assert_eq!(
            serde_json::to_string(&TeamShieldRuleIdDto::PendingOcrAdvisory).unwrap(),
            "\"PendingOcrAdvisory\""
        );
        assert_eq!(
            serde_json::to_string(&RespondTeamOfferActionDto::AcceptSubset).unwrap(),
            "\"accept_subset\""
        );

        let verdict = ShieldVerdict {
            item_id: Uuid::from_u128(42),
            excluded_by_default: true,
            matches: vec![ShieldMatch {
                rule: ShieldRule::SecretCredential,
                severity: ShieldSeverity::Critical,
                label: "Stripe Secret Key".to_string(),
                masked_preview: Some("sk_live_•••••9xQ".to_string()),
            }],
            pending_ocr_advisory: true,
            recommended_ttl_ms: Some(900_000),
        };
        let findings = shield_verdict_to_findings(&verdict);
        assert_eq!(findings.len(), 2);
        assert_eq!(findings[0].rule_id, TeamShieldRuleIdDto::SecretCredential);
        assert_eq!(findings[0].layer, 3);
        assert_eq!(findings[0].severity, ShieldFindingSeverityDto::Block);
        assert_eq!(findings[1].rule_id, TeamShieldRuleIdDto::PendingOcrAdvisory);
        assert_eq!(findings[1].layer, 5);
        assert_eq!(findings[1].severity, ShieldFindingSeverityDto::Advisory);
    }

    #[test]
    fn overlay_popover_and_camelcase_events_round_trip() {
        let devices_mode = ShelfPopoverMode::Devices {
            active_device_id: Some("dev-9".to_string()),
            space_scope: Some("both".to_string()),
        };
        let dev_val = serde_json::to_value(&devices_mode).unwrap();
        assert_eq!(dev_val["kind"], "devices");
        assert_eq!(dev_val["active_device_id"], "dev-9");
        assert_eq!(dev_val["space_scope"], "both");
        let rt_dev: ShelfPopoverMode = serde_json::from_value(dev_val).unwrap();
        assert_eq!(rt_dev, devices_mode);

        let ql_mode = ShelfPopoverMode::QuickLook {
            item_id: "item-1".to_string(),
            item: None,
        };
        let ql_val = serde_json::to_value(&ql_mode).unwrap();
        assert_eq!(ql_val["kind"], "quick-look");
        assert_eq!(ql_val["item_id"], "item-1");
        let rt_ql: ShelfPopoverMode = serde_json::from_value(ql_val).unwrap();
        assert_eq!(rt_ql, ql_mode);

        let patch: OverlayOpenPartialPayload = serde_json::from_str(
            r#"{"initial_query":"token","initial_device_id":null,"initial_space":"work"}"#,
        )
        .unwrap();
        assert_eq!(patch.initial_query.as_deref(), Some("token"));
        assert_eq!(patch.initial_space.as_deref(), Some("work"));

        let open = OverlayOpenPayload::for_mode(OverlayMode::Shelf);
        assert_eq!(serde_json::to_value(&open).unwrap()["mode"], "shelf");

        let open_ev = serde_json::to_value(OpenTeamDispatchEvent {
            item_ids: vec!["a".into(), "b".into()],
        })
        .unwrap();
        assert_eq!(open_ev, serde_json::json!({ "itemIds": ["a", "b"] }));

        let hotkeys = HotkeyPrefs {
            preset: HotkeyPresetId::PlainTextPurist,
            copied_stack: "Alt+Shift+V".to_string(),
            quick_shelf: "Super+Shift+V".to_string(),
            paste_next: "Ctrl+Alt+Shift+V".to_string(),
            main_window: None,
            bare_digits_fast_paste: true,
            experimental_auto_pop: false,
        };
        let hk_val = serde_json::to_value(&hotkeys).unwrap();
        assert_eq!(hk_val["preset"], "plain_text_purist");
        let rt_hk: HotkeyPrefs = serde_json::from_value(hk_val).unwrap();
        assert_eq!(rt_hk, hotkeys);
    }

    #[test]
    fn paste_stack_dtos_round_trip() {
        let item = PasteStackItemDto {
            item_id: "id-1".to_string(),
            preview_text: "hello".to_string(),
            primary_type: "Text".to_string(),
            origin_device_name: "Workstation".to_string(),
            is_otp: false,
            expires_at_ms: None,
            enqueued_at_ms: 1_700_000_000_000,
        };
        let state = PasteStackStateDto {
            armed: true,
            mode: PasteStackMode::Lifo,
            items: vec![item.clone()],
            can_undo_last_pop: true,
            last_popped_item: Some(item),
            last_popped_at_ms: Some(1_700_000_001_000),
            auto_pop_experimental: false,
        };
        let val = serde_json::to_value(&state).unwrap();
        assert_eq!(val["mode"], "lifo");
        assert_eq!(val["can_undo_last_pop"], true);
        let rt: PasteStackStateDto = serde_json::from_value(val).unwrap();
        assert_eq!(rt, state);
    }

    #[test]
    fn remote_control_dtos_round_trip_matching_types_ts() {
        let scopes = vec![
            RemoteControlScopeDto::Startup,
            RemoteControlScopeDto::Hotkeys,
            RemoteControlScopeDto::WorkSafe,
            RemoteControlScopeDto::SyncPolicy,
            RemoteControlScopeDto::DiagnosticsRead,
        ];
        let scopes_val = serde_json::to_value(&scopes).unwrap();
        assert_eq!(
            scopes_val,
            serde_json::json!([
                "startup",
                "hotkeys",
                "work_safe",
                "sync_policy",
                "diagnostics_read"
            ])
        );

        let grant = RemoteControlGrantDto {
            controller_device_id: "0123456789abcdef0123456789abcdef".to_string(),
            granted_scopes: scopes,
            granted_at_ms: 1_700_000_000_000,
            label: "Prabesh iPhone".to_string(),
        };
        let state = RemoteControlGrantsStateDto {
            grants: vec![grant.clone()],
            eligible_peers: vec![EligibleRemoteControllerDto {
                device_id: grant.controller_device_id.clone(),
                device_name: "Prabesh iPhone".to_string(),
                platform: "Ios".to_string(),
                connected: true,
                last_seen_ms: Some(1_700_000_001_000),
                grant: Some(grant),
            }],
        };
        let val = serde_json::to_value(&state).unwrap();
        assert_eq!(
            val["grants"][0]["controller_device_id"],
            "0123456789abcdef0123456789abcdef"
        );
        assert_eq!(val["eligible_peers"][0]["platform"], "Ios");
        assert_eq!(val["eligible_peers"][0]["connected"], true);
        let rt: RemoteControlGrantsStateDto = serde_json::from_value(val).unwrap();
        assert_eq!(rt, state);

        let revoked = RevokeRemoteControlGrantDto { revoked: true };
        assert_eq!(
            serde_json::to_value(&revoked).unwrap(),
            serde_json::json!({ "revoked": true })
        );

        assert_eq!(EVENT_REMOTE_SETTINGS_CHANGED, "remote-settings-changed");
        let ev = RemoteSettingsChangedEventDto {
            change: "startup".to_string(),
            controller_name: None,
        };
        assert_eq!(
            serde_json::to_value(&ev).unwrap(),
            serde_json::json!({ "change": "startup" })
        );
    }
}
