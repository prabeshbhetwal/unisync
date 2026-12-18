//! Mobile Quick Shelf & Device Tabs workspace handler (`shelf.*` operations).
//!
//! Provides full desktop parity with `QuickShelf.tsx`, `ShelfPopover.tsx`, and
//! `apps/desktop/src-tauri/src/v5_commands/{shelf,spaces,team}.rs` backed directly
//! by [`unisync_core::UniSyncEngine`].

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine as _;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use unisync_core::{
    classify_smart_lens, compare_paste_records, detect_entities, now_unix_ms, ClipKindFilter,
    DeviceSpaceRole, DeviceTabInfo, DeviceTabPref, DeviceTabPrefUpdate, HistoryCursor,
    ItemSpaceInfo, ShelfSearchFilter, ShelfTabState, SortOrder, SpaceRoutingRule, SpaceScope,
    SpacesState, TeamCircleView, TeamInboxBundle, TeamInboxItemView, UniSyncEngine,
};
use unisync_protocol::{
    ColorInfo, DeviceId, DispatchId, PasteRecord, PasteType, SmartLens, SpaceId, TeamCircleId,
    UserId, DEFAULT_MAX_INLINE_BYTES,
};
use uuid::Uuid;

/// Sentinel `DeviceId` in `device_tab_prefs` storing the persisted `default_tab` preference.
const SHELF_META_DEFAULT_TAB_ID: DeviceId = DeviceId(*b"unisync:shelf:dt");
/// 16-byte XOR mask deriving per-device extended preference sentinel keys in `device_tab_prefs`.
const SHELF_META_DEV_MASK: [u8; 16] = *b"unisync:shelf:dx";
/// Default ephemeral bridge TTL (15 minutes, matching desktop `CD-19`).
const DEFAULT_BRIDGE_TTL_SECS: u64 = 900;
/// Default Quick Shelf query page size.
const DEFAULT_QUERY_LIMIT: u32 = 80;
/// Upper bound for Quick Shelf query page size (matching `unisync-core`).
const MAX_QUERY_LIMIT: u32 = 500;
/// Tracking query parameters stripped by `clean_url` mode (matching desktop `smart-actions.ts`).
const TRACKING_PARAMS: &[&str] = &[
    "fbclid",
    "gclid",
    "dclid",
    "gbraid",
    "wbraid",
    "msclkid",
    "mc_cid",
    "mc_eid",
    "igshid",
    "si",
    "yclid",
    "vero_id",
    "_hsenc",
    "_hsmi",
    "hsctatracking",
    "ref_src",
    "ref_url",
    "spm",
    "mkt_tok",
];

/// Dispatches a `"shelf.<op>"` workspace request where `op` is the suffix after `"shelf."`.
///
/// Every `Ok` result is guaranteed to be a JSON object (`serde_json::Value::Object`).
pub(crate) async fn handle(
    engine: Arc<UniSyncEngine>,
    op: &str,
    args: Value,
) -> Result<Value, String> {
    let result = match op.trim() {
        "state" => handle_state(engine, args).await,
        "query" => handle_query(engine, args).await,
        "hits" => handle_hits(engine, args).await,
        "prefs.get" => handle_prefs_get(engine).await,
        "prefs.set_device" => handle_prefs_set_device(engine, args).await,
        "prefs.save" => handle_prefs_save(engine, args).await,
        "prefs.reset" => handle_prefs_reset(engine, args).await,
        "clip.pin" => handle_clip_pin(engine, args).await,
        "clip.copy" => handle_clip_copy(engine, args).await,
        "clip.action" => handle_clip_action(engine, args).await,
        "spaces.get" => handle_spaces_get(engine).await,
        "spaces.set" => handle_spaces_set(engine, args).await,
        other => Err(format!("unknown shelf operation: {other}")),
    }?;
    ensure_json_object(result)
}

// =============================================================================
// Request / Response Wire Types
// =============================================================================

fn deserialize_present_option<'de, T, D>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: Deserializer<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

fn ensure_json_object(value: Value) -> Result<Value, String> {
    if value.is_object() {
        Ok(value)
    } else {
        Err("internal error: shelf handler must return a JSON object".into())
    }
}

fn parse_optional_args<T: DeserializeOwned + Default>(args: Value) -> Result<T, String> {
    if args.is_null() {
        return Ok(T::default());
    }
    if !args.is_object() {
        return Err("shelf arguments must be a JSON object".into());
    }
    serde_json::from_value(args).map_err(|e| format!("invalid shelf arguments: {e}"))
}

fn parse_required_args<T: DeserializeOwned>(args: Value) -> Result<T, String> {
    if !args.is_object() {
        return Err("shelf arguments must be a JSON object".into());
    }
    serde_json::from_value(args).map_err(|e| format!("invalid shelf arguments: {e}"))
}

fn parse_device_id(raw: &str) -> Result<DeviceId, String> {
    let trimmed = raw.trim();
    DeviceId::from_hex(trimmed).map_err(|e| format!("invalid device_id '{trimmed}': {e}"))
}

fn parse_uuid(raw: &str, field: &str) -> Result<Uuid, String> {
    let trimmed = raw.trim();
    Uuid::parse_str(trimmed).map_err(|e| format!("invalid {field} '{trimmed}': {e}"))
}

fn parse_space_scope(raw: &str) -> Result<SpaceScope, String> {
    SpaceScope::from_str_loose(raw)
        .ok_or_else(|| format!("invalid space_scope '{raw}' (expected personal, work, or both)"))
}

fn parse_space_id(raw: &str) -> Result<SpaceId, String> {
    SpaceId::from_str_loose(raw)
        .ok_or_else(|| format!("invalid space_id '{raw}' (expected personal or work)"))
}

fn parse_device_space_role(raw: &str) -> Result<DeviceSpaceRole, String> {
    DeviceSpaceRole::from_str_loose(raw)
        .ok_or_else(|| format!("invalid device_role '{raw}' (expected personal, work, or dual)"))
}

fn parse_sort_order(raw: Option<&str>) -> Result<SortOrder, String> {
    match raw.map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(SortOrder::ChronologicalOnly),
        Some(s) => match s.to_ascii_lowercase().as_str() {
            "chronological" | "chronological_only" | "recent" => Ok(SortOrder::ChronologicalOnly),
            "pinned_first" | "pinned" => Ok(SortOrder::PinnedFirst),
            other => Err(format!(
                "invalid sort_order '{other}' (expected chronological or pinned_first)"
            )),
        },
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum ShelfTypeFilter {
    #[default]
    All,
    Otp,
    Image,
    Link,
    Code,
    File,
    Color,
    Text,
}

impl ShelfTypeFilter {
    fn as_str(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Otp => "otp",
            Self::Image => "image",
            Self::Link => "link",
            Self::Code => "code",
            Self::File => "file",
            Self::Color => "color",
            Self::Text => "text",
        }
    }

    fn parse(raw: Option<&str>) -> Result<Self, String> {
        match raw.map(str::trim).filter(|s| !s.is_empty()) {
            None => Ok(Self::All),
            Some(s) => match s.to_ascii_lowercase().as_str() {
                "all" => Ok(Self::All),
                "otp" | "codes" | "2fa" => Ok(Self::Otp),
                "image" | "images" | "media" => Ok(Self::Image),
                "link" | "links" | "url" => Ok(Self::Link),
                "code" => Ok(Self::Code),
                "file" | "files" => Ok(Self::File),
                "color" | "colors" => Ok(Self::Color),
                "text" | "plain" | "rich" => Ok(Self::Text),
                other => Err(format!("invalid type_filter '{other}'")),
            },
        }
    }

    fn matches_record(self, rec: &PasteRecord, now_ms: u64) -> bool {
        match self {
            Self::All => true,
            Self::Otp => rec.otp_info.is_some() && rec.expires_at_ms.is_none_or(|exp| exp > now_ms),
            Self::Image => rec.primary_type == PasteType::Image,
            Self::Link => rec.primary_type == PasteType::Url,
            Self::Code => rec.is_code_snippet,
            Self::File => rec.primary_type == PasteType::File,
            Self::Color => rec.primary_type == PasteType::Color,
            Self::Text => {
                rec.otp_info.is_none()
                    && !rec.is_code_snippet
                    && matches!(
                        rec.primary_type,
                        PasteType::Text | PasteType::Html | PasteType::Rtf
                    )
            }
        }
    }

    fn matches_team_item(self, view: &TeamInboxItemView) -> bool {
        let row = &view.row;
        match self {
            Self::All => true,
            Self::Otp => false,
            Self::Image => row.primary_type == PasteType::Image,
            Self::Link => row.primary_type == PasteType::Url,
            Self::Code => row.payload.is_code_snippet,
            Self::File => row.primary_type == PasteType::File,
            Self::Color => row.primary_type == PasteType::Color,
            Self::Text => {
                !row.payload.is_code_snippet
                    && matches!(
                        row.primary_type,
                        PasteType::Text | PasteType::Html | PasteType::Rtf
                    )
            }
        }
    }
}

#[derive(Debug, Default, Deserialize)]
struct StateArgs {
    #[serde(default)]
    space_scope: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct QueryArgs {
    #[serde(default)]
    tab: Option<String>,
    #[serde(default)]
    origin_device_id: Option<String>,
    #[serde(default)]
    device_id: Option<String>,
    #[serde(default)]
    query: Option<String>,
    #[serde(default)]
    type_filter: Option<String>,
    #[serde(default)]
    smart_lens: Option<String>,
    #[serde(default)]
    tag: Option<String>,
    #[serde(default)]
    pinned_only: bool,
    #[serde(default)]
    space_scope: Option<String>,
    #[serde(default)]
    sort_order: Option<String>,
    #[serde(default)]
    limit: Option<u32>,
    #[serde(default)]
    cursor: Option<String>,
    #[serde(default = "default_true")]
    include_hits: bool,
    #[serde(default)]
    include_team_inbox: bool,
}

#[derive(Debug, Default, Deserialize)]
struct HitsArgs {
    #[serde(default)]
    query: Option<String>,
    #[serde(default)]
    space_scope: Option<String>,
    #[serde(default)]
    type_filter: Option<String>,
    #[serde(default)]
    exclude_device_id: Option<String>,
}

#[derive(Debug, Deserialize)]
struct SetDevicePrefArgs {
    device_id: String,
    #[serde(default, deserialize_with = "deserialize_present_option")]
    local_alias: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_present_option")]
    color_slot: Option<Option<u8>>,
    #[serde(default)]
    is_pinned_tab: Option<bool>,
    #[serde(default, deserialize_with = "deserialize_present_option")]
    pin_order: Option<Option<u32>>,
    #[serde(default)]
    is_hidden: Option<bool>,
    #[serde(default, deserialize_with = "deserialize_present_option")]
    order_index: Option<Option<u32>>,
    #[serde(default)]
    rename_self: bool,
}

#[derive(Debug, Default, Deserialize)]
struct SavePrefsArgs {
    #[serde(default)]
    default_tab: Option<String>,
    #[serde(default)]
    tab_order: Option<Vec<String>>,
    #[serde(default)]
    hidden_device_ids: Option<Vec<String>>,
    #[serde(default)]
    device_prefs: Option<Vec<SetDevicePrefArgs>>,
}

#[derive(Debug, Default, Deserialize)]
struct ResetPrefsArgs {
    #[serde(default)]
    device_id: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct ClipPinArgs {
    #[serde(default)]
    item_id: Option<String>,
    #[serde(default)]
    item_ids: Option<Vec<String>>,
    #[serde(default)]
    pinned: Option<bool>,
}

#[derive(Debug, Default, Deserialize)]
struct ClipCopyArgs {
    #[serde(default)]
    item_id: Option<String>,
    #[serde(default)]
    team_item_id: Option<String>,
    #[serde(default)]
    mode: Option<String>,
    #[serde(default = "default_true")]
    promote: bool,
    #[serde(default)]
    burn_otp: bool,
}

#[derive(Debug, Deserialize)]
struct ClipActionArgs {
    action: String,
    #[serde(default)]
    item_id: Option<String>,
    #[serde(default)]
    item_ids: Option<Vec<String>>,
    #[serde(default)]
    team_item_id: Option<String>,
    #[serde(default)]
    local_only: bool,
    #[serde(default)]
    peer_device_id: Option<String>,
    #[serde(default)]
    suppress_sender: bool,
    #[serde(default)]
    space_id: Option<String>,
    #[serde(default)]
    ttl_secs: Option<u64>,
    #[serde(default)]
    tags: Option<Vec<String>>,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    html: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct SpacesSetArgs {
    #[serde(default)]
    enabled: Option<bool>,
    #[serde(default)]
    work_safe: Option<bool>,
    #[serde(default)]
    active_scope: Option<String>,
    #[serde(default)]
    auto_detect_app_space: Option<bool>,
    #[serde(default)]
    require_biometric_personal_unlock: Option<bool>,
    #[serde(default)]
    device_id: Option<String>,
    #[serde(default)]
    device_role: Option<String>,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize)]
struct DeviceTabJson {
    device_id: String,
    display_name: String,
    raw_device_name: String,
    local_alias: Option<String>,
    platform: String,
    is_self: bool,
    online: bool,
    is_revoked: bool,
    is_pinned_tab: bool,
    pin_order: Option<u32>,
    is_hidden: bool,
    order_index: Option<u32>,
    color_slot: u8,
    space_role: &'static str,
    total_clips: usize,
    clips_24h: usize,
    has_active_otp: bool,
    last_clip_ms: Option<u64>,
    last_seen_ms: Option<u64>,
    latency_ms: Option<f64>,
    score: f64,
    tab_kind: &'static str,
}

#[derive(Debug, Clone, Serialize)]
struct TeamDeviceTabJson {
    device_id: String,
    display_name: String,
    raw_device_name: String,
    local_alias: Option<String>,
    platform: String,
    is_self: bool,
    online: bool,
    is_pinned_tab: bool,
    pin_order: Option<u32>,
    is_hidden: bool,
    order_index: Option<u32>,
    color_slot: u8,
    space_role: &'static str,
    latency_ms: Option<f64>,
    team_id: String,
    team_name: String,
    team_monogram: String,
    member_id: String,
    member_name: String,
    inbox_item_count: usize,
    tab_kind: &'static str,
}

#[derive(Debug, Clone, Serialize)]
struct DeviceTabPrefItemJson {
    device_id: String,
    local_alias: Option<String>,
    color_slot: Option<u8>,
    is_pinned_tab: bool,
    pin_order: Option<u32>,
    is_hidden: bool,
    order_index: Option<u32>,
    updated_at_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
struct ShelfPrefsJson {
    default_tab: String,
    tab_order: Vec<String>,
    hidden_device_ids: Vec<String>,
    device_prefs: Vec<DeviceTabPrefItemJson>,
}

#[derive(Debug, Clone, Serialize)]
struct DeviceHitCountJson {
    device_id: String,
    device_name: String,
    hit_count: usize,
}

#[derive(Debug, Clone, Serialize)]
struct FileEntryJson {
    relative_path: String,
    size_bytes: u64,
    is_dir: bool,
}

#[derive(Debug, Clone, Serialize)]
struct TeamInboxItemJson {
    team_item_id: String,
    dispatch_id: String,
    team_circle_id: String,
    team_circle_name: String,
    team_circle_monogram: String,
    sender_user_id: String,
    sender_display_name: String,
    sender_initials: String,
    sender_device_id: Option<String>,
    sender_device_name: String,
    received_at_ms: u64,
    expires_at_ms: Option<u64>,
    primary_type: String,
    preview_text: String,
    is_code_snippet: bool,
    code_language: Option<String>,
    color_info: Option<ColorInfo>,
    file_name: Option<String>,
    thumbnail_b64: Option<String>,
    mime_type: Option<String>,
    total_size_bytes: u64,
    ocr_text: Option<String>,
    marked_sensitive: bool,
    blake3_receipt: Option<String>,
    promoted_paste_id: Option<String>,
    is_dismissed: bool,
    is_read: bool,
    note: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
struct SpaceRoutingRuleJson {
    rule_id: String,
    match_kind: &'static str,
    pattern: String,
    target_space: &'static str,
    priority: i32,
    enabled: bool,
}

#[derive(Debug, Clone, Serialize)]
struct SpacesInfoJson {
    enabled: bool,
    active_scope: &'static str,
    effective_scope: &'static str,
    work_safe: bool,
    personal_locked: bool,
    auto_detect_app_space: bool,
    require_biometric_personal_unlock: bool,
    device_roles: HashMap<String, &'static str>,
    routing_rules: Vec<SpaceRoutingRuleJson>,
}

// =============================================================================
// Persisted Extended Tab Preferences (SQLCipher `device_tab_prefs`)
// =============================================================================

#[derive(Debug, Clone, Default)]
struct DeviceExtendedMeta {
    is_hidden: bool,
    order_index: Option<u32>,
    updated_at_ms: u64,
}

#[derive(Debug, Clone)]
struct LoadedShelfPrefs {
    default_tab: String,
    real_prefs: HashMap<DeviceId, DeviceTabPref>,
    meta_by_device: HashMap<DeviceId, DeviceExtendedMeta>,
}

fn xor_device_id(id: DeviceId, mask: &[u8; 16]) -> DeviceId {
    let mut out = [0u8; 16];
    for i in 0..16 {
        out[i] = id.0[i] ^ mask[i];
    }
    DeviceId(out)
}

fn meta_checksum_tag(meta_id: &DeviceId) -> String {
    let mut h: u32 = 2_166_136_261;
    for &b in &meta_id.0 {
        h ^= b as u32;
        h = h.wrapping_mul(16_777_619);
    }
    format!("{:04x}", (h ^ (h >> 16)) & 0xffff)
}

fn is_valid_tab_token(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim().to_ascii_lowercase();
    match trimmed.as_str() {
        "" | "all" => Ok("all".into()),
        "pinned" => Ok("pinned".into()),
        "team" => Ok("team".into()),
        other => {
            let id = DeviceId::from_hex(other).map_err(|_| {
                format!(
                    "invalid default_tab '{raw}' (expected all, pinned, team, or 32-char hex device_id)"
                )
            })?;
            Ok(id.to_hex())
        }
    }
}

fn parse_default_tab_sentinel(pref: &DeviceTabPref) -> Option<String> {
    if pref.device_id != SHELF_META_DEFAULT_TAB_ID
        || pref.is_pinned_tab
        || pref.color_slot.is_some()
        || pref.pin_order.is_some()
    {
        return None;
    }
    let alias = pref.local_alias.as_deref()?;
    let rest = alias.strip_prefix("dt:")?;
    is_valid_tab_token(rest).ok()
}

fn parse_device_meta_sentinel(pref: &DeviceTabPref) -> Option<(DeviceId, DeviceExtendedMeta)> {
    if pref.is_pinned_tab || pref.color_slot.is_some() || pref.pin_order.is_some() {
        return None;
    }
    let alias = pref.local_alias.as_deref()?;
    let rest = alias.strip_prefix("dx:")?;
    let (tag, body) = rest.split_once(':')?;
    if tag != meta_checksum_tag(&pref.device_id) {
        return None;
    }
    let mut is_hidden = false;
    let mut order_index = None;
    for part in body.split(';') {
        if let Some(val) = part.strip_prefix("h=") {
            is_hidden = val == "1";
        } else if let Some(val) = part.strip_prefix("o=") {
            order_index = val.parse::<u32>().ok();
        }
    }
    let real_id = xor_device_id(pref.device_id, &SHELF_META_DEV_MASK);
    Some((
        real_id,
        DeviceExtendedMeta {
            is_hidden,
            order_index,
            updated_at_ms: pref.updated_at_ms,
        },
    ))
}

fn load_shelf_prefs(engine: &UniSyncEngine) -> Result<LoadedShelfPrefs, String> {
    let rows = engine
        .storage()
        .list_device_tab_prefs()
        .map_err(|e| e.to_string())?;
    let mut default_tab = "all".to_string();
    let mut real_prefs = HashMap::new();
    let mut meta_by_device = HashMap::new();

    for row in rows {
        if let Some(tab) = parse_default_tab_sentinel(&row) {
            default_tab = tab;
            continue;
        }
        if let Some((real_id, meta)) = parse_device_meta_sentinel(&row) {
            meta_by_device.insert(real_id, meta);
            continue;
        }
        real_prefs.insert(row.device_id, row);
    }

    Ok(LoadedShelfPrefs {
        default_tab,
        real_prefs,
        meta_by_device,
    })
}

fn save_default_tab_pref(engine: &UniSyncEngine, tab: &str) -> Result<String, String> {
    let validated = is_valid_tab_token(tab)?;
    if validated == "all" {
        let _ = engine
            .storage()
            .delete_device_tab_pref(SHELF_META_DEFAULT_TAB_ID)
            .map_err(|e| e.to_string())?;
    } else {
        let pref = DeviceTabPref {
            device_id: SHELF_META_DEFAULT_TAB_ID,
            local_alias: Some(format!("dt:{validated}")),
            color_slot: None,
            is_pinned_tab: false,
            pin_order: None,
            updated_at_ms: now_unix_ms(),
        };
        engine
            .storage()
            .set_device_tab_pref(&pref)
            .map_err(|e| e.to_string())?;
    }
    Ok(validated)
}

fn save_device_meta_pref(
    engine: &UniSyncEngine,
    device_id: DeviceId,
    is_hidden: bool,
    order_index: Option<u32>,
) -> Result<(), String> {
    let meta_id = xor_device_id(device_id, &SHELF_META_DEV_MASK);
    if !is_hidden && order_index.is_none() {
        let _ = engine
            .storage()
            .delete_device_tab_pref(meta_id)
            .map_err(|e| e.to_string())?;
        return Ok(());
    }
    let tag = meta_checksum_tag(&meta_id);
    let hidden_bit = if is_hidden { 1 } else { 0 };
    let alias = match order_index {
        Some(idx) => format!("dx:{tag}:h={hidden_bit};o={idx}"),
        None => format!("dx:{tag}:h={hidden_bit}"),
    };
    let pref = DeviceTabPref {
        device_id: meta_id,
        local_alias: Some(alias),
        color_slot: None,
        is_pinned_tab: false,
        pin_order: None,
        updated_at_ms: now_unix_ms(),
    };
    engine
        .storage()
        .set_device_tab_pref(&pref)
        .map_err(|e| e.to_string())?;
    Ok(())
}

impl LoadedShelfPrefs {
    fn to_json_dto(&self) -> ShelfPrefsJson {
        let mut all_ids: HashSet<DeviceId> = self.real_prefs.keys().copied().collect();
        all_ids.extend(self.meta_by_device.keys().copied());

        let mut ordered_entries: Vec<(u32, DeviceId)> = self
            .meta_by_device
            .iter()
            .filter_map(|(&id, meta)| meta.order_index.map(|idx| (idx, id)))
            .collect();
        ordered_entries.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        let tab_order: Vec<String> = ordered_entries.iter().map(|(_, id)| id.to_hex()).collect();

        let mut hidden_entries: Vec<(u32, DeviceId)> = self
            .meta_by_device
            .iter()
            .filter_map(|(&id, meta)| {
                meta.is_hidden
                    .then_some((meta.order_index.unwrap_or(u32::MAX), id))
            })
            .collect();
        hidden_entries.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        let hidden_device_ids: Vec<String> =
            hidden_entries.iter().map(|(_, id)| id.to_hex()).collect();

        let mut device_prefs: Vec<DeviceTabPrefItemJson> =
            all_ids.into_iter().map(|id| self.item_for(id)).collect();
        device_prefs.sort_by(|a, b| {
            b.is_pinned_tab
                .cmp(&a.is_pinned_tab)
                .then_with(|| {
                    a.pin_order
                        .unwrap_or(u32::MAX)
                        .cmp(&b.pin_order.unwrap_or(u32::MAX))
                })
                .then_with(|| {
                    a.order_index
                        .unwrap_or(u32::MAX)
                        .cmp(&b.order_index.unwrap_or(u32::MAX))
                })
                .then_with(|| a.device_id.cmp(&b.device_id))
        });

        ShelfPrefsJson {
            default_tab: self.default_tab.clone(),
            tab_order,
            hidden_device_ids,
            device_prefs,
        }
    }

    fn item_for(&self, device_id: DeviceId) -> DeviceTabPrefItemJson {
        let real = self.real_prefs.get(&device_id);
        let meta = self.meta_by_device.get(&device_id);
        let updated_at_ms = real
            .map(|p| p.updated_at_ms)
            .unwrap_or(0)
            .max(meta.map(|m| m.updated_at_ms).unwrap_or(0));
        DeviceTabPrefItemJson {
            device_id: device_id.to_hex(),
            local_alias: real.and_then(|p| p.local_alias.clone()),
            color_slot: real.and_then(|p| p.color_slot),
            is_pinned_tab: real.is_some_and(|p| p.is_pinned_tab),
            pin_order: real.and_then(|p| p.pin_order.map(u32::from)),
            is_hidden: meta.is_some_and(|m| m.is_hidden),
            order_index: meta.and_then(|m| m.order_index),
            updated_at_ms,
        }
    }
}

// =============================================================================
// Spaces & Visibility Helpers
// =============================================================================

fn resolve_effective_space(spaces: &SpacesState, requested: Option<SpaceScope>) -> SpaceScope {
    if !spaces.enabled {
        return SpaceScope::Both;
    }
    if spaces.work_safe {
        return SpaceScope::Work;
    }
    match spaces.active_scope {
        SpaceScope::Work => SpaceScope::Work,
        SpaceScope::Personal => SpaceScope::Personal,
        SpaceScope::Both => requested.unwrap_or(SpaceScope::Both),
    }
}

fn spaces_info_dto(spaces: &SpacesState, requested: Option<SpaceScope>) -> SpacesInfoJson {
    let effective = resolve_effective_space(spaces, requested);
    let device_roles = spaces
        .device_roles
        .iter()
        .map(|(k, &v)| (k.clone(), v.as_str()))
        .collect();
    let routing_rules = spaces
        .routing_rules
        .iter()
        .map(routing_rule_to_json)
        .collect();
    SpacesInfoJson {
        enabled: spaces.enabled,
        active_scope: spaces.active_scope.as_str(),
        effective_scope: effective.as_str(),
        work_safe: spaces.work_safe,
        personal_locked: spaces.enabled && spaces.work_safe,
        auto_detect_app_space: spaces.auto_detect_app_space,
        require_biometric_personal_unlock: spaces.require_biometric_personal_unlock,
        device_roles,
        routing_rules,
    }
}

fn routing_rule_to_json(rule: &SpaceRoutingRule) -> SpaceRoutingRuleJson {
    SpaceRoutingRuleJson {
        rule_id: rule.rule_id.clone(),
        match_kind: rule.match_kind.as_str(),
        pattern: rule.pattern.clone(),
        target_space: rule.target_space.as_str(),
        priority: rule.priority,
        enabled: rule.enabled,
    }
}

fn clip_visible_in_work_safe(info: ItemSpaceInfo) -> bool {
    info.space_id == SpaceId::Work
}

fn clip_visible_in_space_scope(
    spaces: &SpacesState,
    effective_space: SpaceScope,
    info: ItemSpaceInfo,
    now_ms: u64,
) -> bool {
    if !spaces.enabled {
        return true;
    }
    if spaces.work_safe {
        return clip_visible_in_work_safe(info);
    }
    match effective_space.to_space_id() {
        None => true,
        Some(target_space) => {
            info.space_id == target_space
                || (info.is_bridged && info.bridged_expires_at_ms.is_none_or(|exp| exp > now_ms))
        }
    }
}

fn is_clip_visible_in_scope(
    engine: &UniSyncEngine,
    spaces: &SpacesState,
    effective_space: SpaceScope,
    item_id: Uuid,
    space_info: Option<ItemSpaceInfo>,
    now_ms: u64,
) -> bool {
    if crate::workspace::require_visible(engine, item_id).is_err() {
        return false;
    }
    if !spaces.enabled {
        return true;
    }
    let info = match space_info {
        Some(info) => info,
        None => match engine.get_item_space_info(item_id) {
            Ok(info) => info,
            Err(_) => return false,
        },
    };
    clip_visible_in_space_scope(spaces, effective_space, info, now_ms)
}

fn ensure_clip_space_allowed_for_restore(
    engine: &UniSyncEngine,
    item_id: Uuid,
) -> Result<(), String> {
    let spaces = engine.get_spaces_state();
    if !spaces.enabled {
        return Ok(());
    }
    let info = engine
        .get_item_space_info(item_id)
        .map_err(|e| e.to_string())?;
    if spaces.work_safe {
        if !clip_visible_in_work_safe(info) {
            return Err("Work Safe is active; Personal Space clips are locked".into());
        }
        return Ok(());
    }
    let effective = resolve_effective_space(&spaces, None);
    let now = now_unix_ms();
    if !clip_visible_in_space_scope(&spaces, effective, info, now) {
        return Err(format!(
            "clip {} is outside the active {} Space scope",
            item_id,
            effective.as_str()
        ));
    }
    Ok(())
}

fn collect_visible_clips(
    engine: &UniSyncEngine,
    spaces: &SpacesState,
    effective_space: SpaceScope,
    base_filter: &ShelfSearchFilter,
    now_ms: u64,
) -> Result<Vec<PasteRecord>, String> {
    let mut filter = base_filter.clone();
    filter.space_id = if spaces.enabled {
        effective_space.to_space_id()
    } else {
        None
    };
    filter.limit = MAX_QUERY_LIMIT;
    filter.offset = 0;

    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut cursor: Option<HistoryCursor> = None;

    loop {
        let page = engine
            .search_page(&filter, cursor.as_ref(), false)
            .map_err(|e| e.to_string())?;
        if page.items.is_empty() {
            break;
        }
        let ids: Vec<Uuid> = page.items.iter().map(|r| r.id).collect();
        let space_info_map = engine.get_items_space_info(&ids).unwrap_or_default();
        for rec in page.items {
            if !seen.insert(rec.id) {
                continue;
            }
            let info = space_info_map.get(&rec.id).copied();
            if is_clip_visible_in_scope(engine, spaces, effective_space, rec.id, info, now_ms) {
                out.push(rec);
            }
        }
        if !page.has_more {
            break;
        }
        match page.next_cursor {
            Some(next) => cursor = Some(next),
            None => break,
        }
    }

    Ok(out)
}

// =============================================================================
// Device Tab & Team Member Device Builders
// =============================================================================

fn device_tab_to_json(info: DeviceTabInfo, prefs: &LoadedShelfPrefs) -> DeviceTabJson {
    let meta = prefs.meta_by_device.get(&info.device_id);
    DeviceTabJson {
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
        is_hidden: meta.is_some_and(|m| m.is_hidden),
        order_index: meta.and_then(|m| m.order_index),
        color_slot: info.color_slot,
        space_role: info.space_role.as_str(),
        total_clips: info.total_clips,
        clips_24h: info.clips_24h,
        has_active_otp: info.has_active_otp,
        last_clip_ms: info.last_clip_ms,
        last_seen_ms: info.last_seen_ms,
        latency_ms: info.latency_ms,
        score: info.score,
        tab_kind: "personal",
    }
}

fn sort_personal_device_tabs(tabs: &mut [DeviceTabJson]) {
    tabs.sort_by(|a, b| {
        b.is_pinned_tab
            .cmp(&a.is_pinned_tab)
            .then_with(|| {
                if a.is_pinned_tab && b.is_pinned_tab {
                    a.pin_order
                        .unwrap_or(u32::MAX)
                        .cmp(&b.pin_order.unwrap_or(u32::MAX))
                } else {
                    std::cmp::Ordering::Equal
                }
            })
            .then_with(|| b.order_index.is_some().cmp(&a.order_index.is_some()))
            .then_with(|| {
                a.order_index
                    .unwrap_or(u32::MAX)
                    .cmp(&b.order_index.unwrap_or(u32::MAX))
            })
            .then_with(|| b.is_self.cmp(&a.is_self))
            .then_with(|| {
                if (b.score - a.score).abs() > 0.0001 {
                    b.score
                        .partial_cmp(&a.score)
                        .unwrap_or(std::cmp::Ordering::Equal)
                } else {
                    std::cmp::Ordering::Equal
                }
            })
            .then_with(|| {
                b.last_clip_ms
                    .unwrap_or(0)
                    .cmp(&a.last_clip_ms.unwrap_or(0))
            })
            .then_with(|| a.device_id.cmp(&b.device_id))
    });
}

#[derive(Debug, Clone)]
struct TeamDeviceMatch {
    device_id: DeviceId,
    team_circle_ids: HashSet<TeamCircleId>,
    sender_user_ids: HashSet<UserId>,
    device_names: HashSet<String>,
}

fn build_dispatch_sender_device_map(
    engine: &UniSyncEngine,
    circles: &[TeamCircleView],
    bundles: &[TeamInboxBundle],
) -> HashMap<DispatchId, DeviceId> {
    let mut circle_ids: HashSet<TeamCircleId> = circles.iter().map(|c| c.team_circle_id).collect();
    for b in bundles {
        circle_ids.insert(b.team_circle_id);
    }
    let mut map = HashMap::new();
    for circle_id in circle_ids {
        if let Ok(dispatches) = engine.storage().list_recent_team_dispatches(circle_id, 200) {
            for row in dispatches {
                map.insert(row.dispatch_id, row.sender_device_id);
            }
        }
    }
    map
}

fn resolve_team_sender_device_id(
    bundle: &TeamInboxBundle,
    dispatch_map: &HashMap<DispatchId, DeviceId>,
    circles: &[TeamCircleView],
) -> Option<DeviceId> {
    if let Some(&dev_id) = dispatch_map.get(&bundle.dispatch_id) {
        return Some(dev_id);
    }
    let circle = circles
        .iter()
        .find(|c| c.team_circle_id == bundle.team_circle_id)?;
    let member = circle
        .members
        .iter()
        .find(|m| m.user_id == bundle.sender_user_id)?;
    member
        .devices
        .iter()
        .find(|d| d.device_name == bundle.sender_device_name)
        .or_else(|| {
            (member.devices.len() == 1)
                .then(|| member.devices.first())
                .flatten()
        })
        .map(|d| d.device_id)
}

fn build_team_devices(
    engine: &UniSyncEngine,
    circles: &[TeamCircleView],
    bundles: &[TeamInboxBundle],
    dispatch_map: &HashMap<DispatchId, DeviceId>,
    prefs: &LoadedShelfPrefs,
) -> (Vec<TeamDeviceTabJson>, HashMap<DeviceId, TeamDeviceMatch>) {
    let mut personal_ids: HashSet<DeviceId> = engine
        .active_members()
        .into_iter()
        .map(|m| m.device_id)
        .collect();
    personal_ids.insert(engine.device_id());

    let mut inbox_count_by_device: HashMap<DeviceId, usize> = HashMap::new();
    let mut inbox_count_by_fallback: HashMap<(TeamCircleId, UserId, String), usize> =
        HashMap::new();
    let now = now_unix_ms();

    for bundle in bundles {
        let active_items = bundle
            .items
            .iter()
            .filter(|v| !v.row.is_dismissed && v.row.expires_at_ms.is_none_or(|exp| exp > now))
            .count();
        if active_items == 0 {
            continue;
        }
        if let Some(dev_id) = resolve_team_sender_device_id(bundle, dispatch_map, circles) {
            *inbox_count_by_device.entry(dev_id).or_insert(0) += active_items;
        } else {
            let key = (
                bundle.team_circle_id,
                bundle.sender_user_id,
                bundle.sender_device_name.clone(),
            );
            *inbox_count_by_fallback.entry(key).or_insert(0) += active_items;
        }
    }

    let mut by_device: HashMap<DeviceId, TeamDeviceTabJson> = HashMap::new();
    let mut matches: HashMap<DeviceId, TeamDeviceMatch> = HashMap::new();

    for circle in circles {
        for member in &circle.members {
            for dev in &member.devices {
                if dev.is_self || personal_ids.contains(&dev.device_id) {
                    continue;
                }
                let entry_match = matches
                    .entry(dev.device_id)
                    .or_insert_with(|| TeamDeviceMatch {
                        device_id: dev.device_id,
                        team_circle_ids: HashSet::new(),
                        sender_user_ids: HashSet::new(),
                        device_names: HashSet::new(),
                    });
                entry_match.team_circle_ids.insert(circle.team_circle_id);
                entry_match.sender_user_ids.insert(member.user_id);
                entry_match.device_names.insert(dev.device_name.clone());

                let fallback_count = inbox_count_by_fallback
                    .get(&(
                        circle.team_circle_id,
                        member.user_id,
                        dev.device_name.clone(),
                    ))
                    .copied()
                    .unwrap_or(0);
                let direct_count = inbox_count_by_device
                    .get(&dev.device_id)
                    .copied()
                    .unwrap_or(0);

                if let Some(existing) = by_device.get_mut(&dev.device_id) {
                    if dev.online && !existing.online {
                        existing.online = true;
                        existing.latency_ms = dev.latency_ms;
                    }
                    existing.inbox_item_count = existing
                        .inbox_item_count
                        .max(direct_count)
                        .saturating_add(fallback_count);
                    continue;
                }

                let real_pref = prefs.real_prefs.get(&dev.device_id);
                let meta = prefs.meta_by_device.get(&dev.device_id);
                let local_alias = real_pref.and_then(|p| p.local_alias.clone());
                let display_name = local_alias
                    .clone()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| dev.device_name.clone());

                by_device.insert(
                    dev.device_id,
                    TeamDeviceTabJson {
                        device_id: dev.device_id.to_hex(),
                        display_name,
                        raw_device_name: dev.device_name.clone(),
                        local_alias,
                        platform: dev.platform.display_name().to_string(),
                        is_self: false,
                        online: dev.online,
                        is_pinned_tab: real_pref.is_some_and(|p| p.is_pinned_tab),
                        pin_order: real_pref.and_then(|p| p.pin_order.map(u32::from)),
                        is_hidden: meta.is_some_and(|m| m.is_hidden),
                        order_index: meta.and_then(|m| m.order_index),
                        color_slot: real_pref
                            .and_then(|p| p.color_slot)
                            .unwrap_or(dev.color_slot),
                        space_role: "work",
                        latency_ms: dev.latency_ms,
                        team_id: circle.team_circle_id.to_hex(),
                        team_name: circle.name.clone(),
                        team_monogram: circle.monogram.clone(),
                        member_id: member.user_id.to_hex(),
                        member_name: member.display_name.clone(),
                        inbox_item_count: direct_count.saturating_add(fallback_count),
                        tab_kind: "team",
                    },
                );
            }
        }
    }

    let mut list: Vec<TeamDeviceTabJson> = by_device.into_values().collect();
    list.sort_by(|a, b| {
        b.is_pinned_tab
            .cmp(&a.is_pinned_tab)
            .then_with(|| {
                if a.is_pinned_tab && b.is_pinned_tab {
                    a.pin_order
                        .unwrap_or(u32::MAX)
                        .cmp(&b.pin_order.unwrap_or(u32::MAX))
                } else {
                    std::cmp::Ordering::Equal
                }
            })
            .then_with(|| b.order_index.is_some().cmp(&a.order_index.is_some()))
            .then_with(|| {
                a.order_index
                    .unwrap_or(u32::MAX)
                    .cmp(&b.order_index.unwrap_or(u32::MAX))
            })
            .then_with(|| b.online.cmp(&a.online))
            .then_with(|| b.inbox_item_count.cmp(&a.inbox_item_count))
            .then_with(|| a.display_name.cmp(&b.display_name))
            .then_with(|| a.device_id.cmp(&b.device_id))
    });

    (list, matches)
}

// =============================================================================
// Clip & Team Inbox Serialization
// =============================================================================

fn resolve_device_display_name(
    engine: &UniSyncEngine,
    device_id: DeviceId,
    members: &[unisync_protocol::DeviceProfile],
    cache: &mut HashMap<DeviceId, String>,
) -> String {
    if let Some(name) = cache.get(&device_id) {
        return name.clone();
    }
    let resolved = engine.storage().resolve_device_name(device_id, members);
    cache.insert(device_id, resolved.clone());
    resolved
}

fn shelf_clip_to_json(
    engine: &UniSyncEngine,
    rec: &PasteRecord,
    space_info: ItemSpaceInfo,
    members: &[unisync_protocol::DeviceProfile],
    name_cache: &mut HashMap<DeviceId, String>,
) -> Value {
    let (confirmed, gated) = engine
        .clipboard_delivery_receipts(rec.id)
        .unwrap_or_default();
    let origin_name =
        resolve_device_display_name(engine, rec.origin_device_id, members, name_cache);

    let blob_ref = rec
        .representations
        .iter()
        .filter(|r| r.rep_type == rec.primary_type)
        .find_map(|r| r.blob_ref.as_ref())
        .or_else(|| rec.representations.iter().find_map(|r| r.blob_ref.as_ref()));

    let clipboard_html = rec
        .representations
        .iter()
        .find(|r| r.rep_type == PasteType::Html)
        .and_then(|r| r.inline_data.as_deref())
        .and_then(|bytes| std::str::from_utf8(bytes).ok())
        .map(str::to_string);

    let mime_type = rec
        .representations
        .iter()
        .find(|r| r.rep_type == rec.primary_type)
        .map(|r| r.mime_type.clone());

    let file_entries: Vec<FileEntryJson> = blob_ref
        .map(|b| {
            b.file_manifest
                .iter()
                .map(|e| FileEntryJson {
                    relative_path: e.relative_path.clone(),
                    size_bytes: e.size_bytes,
                    is_dir: e.is_dir,
                })
                .collect()
        })
        .unwrap_or_default();

    let blob_cached = blob_ref.map(|b| engine.bundle_available(b)).unwrap_or(true);

    json!({
        "id": rec.id.to_string(),
        "origin_device_id": rec.origin_device_id.to_hex(),
        "origin_device_name": origin_name,
        "created_ms": rec.created_hlc.physical_ms,
        "updated_ms": rec.updated_hlc.physical_ms,
        "updated_device_id": rec.updated_hlc.node_id.to_hex(),
        "primary_type": format!("{:?}", rec.primary_type),
        "preview_text": rec.plain_text_preview().unwrap_or_default(),
        "clipboard_html": clipboard_html,
        "source_app_id": rec.source_app_id,
        "source_app_name": rec.source_app_name,
        "is_code_snippet": rec.is_code_snippet,
        "code_language": rec.code_language,
        "color_info": rec.color_info,
        "is_pinned": rec.is_pinned,
        "kept_offline": engine.clipboard_item_kept_offline(rec.id),
        "gated_peer_ids": gated.into_iter().map(|id| id.to_hex()).collect::<Vec<_>>(),
        "acked_peer_ids": confirmed.into_iter().map(|id| id.to_hex()).collect::<Vec<_>>(),
        "tags": rec.tags,
        "ocr_text": rec.ocr_text,
        "url_title": rec.url_title,
        "total_size_bytes": rec.total_size_bytes,
        "file_name": blob_ref.and_then(|b| b.file_name.clone()),
        "file_entries": file_entries,
        "image_width": blob_ref.and_then(|b| b.image_width),
        "image_height": blob_ref.and_then(|b| b.image_height),
        "thumbnail_b64": blob_ref.and_then(|b| b.thumbnail_bytes.as_ref().map(|bytes| B64.encode(bytes))),
        "mime_type": mime_type,
        "blob_cached": blob_cached,
        "blob_cached_locally": blob_cached,
        "expires_at_ms": rec.expires_at_ms,
        "otp_info": rec.otp_info,
        "smart_lens": classify_smart_lens(rec),
        "detected_entities": detect_entities(rec),
        "space_id": space_info.space_id.as_str(),
        "is_bridged": space_info.is_bridged,
        "bridged_expires_at_ms": space_info.bridged_expires_at_ms,
    })
}

fn serialize_clips(engine: &UniSyncEngine, records: &[PasteRecord]) -> Vec<Value> {
    if records.is_empty() {
        return Vec::new();
    }
    let visible_records: Vec<&PasteRecord> = records
        .iter()
        .filter(|rec| crate::workspace::require_visible(engine, rec.id).is_ok())
        .collect();
    if visible_records.is_empty() {
        return Vec::new();
    }
    let ids: Vec<Uuid> = visible_records.iter().map(|r| r.id).collect();
    let spaces_map = engine.get_items_space_info(&ids).unwrap_or_default();
    let members = engine.active_members();
    let mut name_cache = HashMap::new();
    visible_records
        .into_iter()
        .map(|rec| {
            let info = spaces_map.get(&rec.id).copied().unwrap_or_default();
            shelf_clip_to_json(engine, rec, info, &members, &mut name_cache)
        })
        .collect()
}

fn serialize_single_clip(engine: &UniSyncEngine, rec: &PasteRecord) -> Value {
    let info = engine.get_item_space_info(rec.id).unwrap_or_default();
    let members = engine.active_members();
    let mut name_cache = HashMap::new();
    shelf_clip_to_json(engine, rec, info, &members, &mut name_cache)
}

fn serialize_visible_clip_by_id(engine: &UniSyncEngine, id: Uuid) -> Result<Value, String> {
    if crate::workspace::require_visible(engine, id).is_err() {
        return Ok(Value::Null);
    }
    Ok(engine
        .storage()
        .get_item(id)
        .map_err(|e| e.to_string())?
        .map(|rec| serialize_single_clip(engine, &rec))
        .unwrap_or(Value::Null))
}

fn team_inbox_item_preview(view: &TeamInboxItemView) -> String {
    if !view.row.title_preview.is_empty() {
        return view.row.title_preview.clone();
    }
    view.row
        .payload
        .representations
        .iter()
        .find(|r| {
            matches!(
                r.rep_type,
                PasteType::Text | PasteType::Url | PasteType::Color
            )
        })
        .and_then(|r| r.inline_data.as_deref())
        .and_then(|b| std::str::from_utf8(b).ok())
        .map(str::to_string)
        .unwrap_or_default()
}

fn team_inbox_item_to_json(
    view: &TeamInboxItemView,
    bundle: &TeamInboxBundle,
    sender_device_id: Option<DeviceId>,
) -> TeamInboxItemJson {
    let row = &view.row;
    let payload = &row.payload;
    let blob_ref = payload
        .representations
        .iter()
        .filter(|r| r.rep_type == row.primary_type)
        .find_map(|r| r.blob_ref.as_ref())
        .or_else(|| {
            payload
                .representations
                .iter()
                .find_map(|r| r.blob_ref.as_ref())
        });
    let mime_type = payload
        .representations
        .iter()
        .find(|r| r.rep_type == row.primary_type)
        .map(|r| r.mime_type.clone());

    TeamInboxItemJson {
        team_item_id: row.team_item_id.to_string(),
        dispatch_id: row.dispatch_id.0.to_string(),
        team_circle_id: row.team_circle_id.to_hex(),
        team_circle_name: view.team_circle_name.clone(),
        team_circle_monogram: view.team_circle_monogram.clone(),
        sender_user_id: row.sender_user_id.to_hex(),
        sender_display_name: row.sender_user_name.clone(),
        sender_initials: bundle.sender_initials.clone(),
        sender_device_id: sender_device_id.map(|id| id.to_hex()),
        sender_device_name: row.sender_device_name.clone(),
        received_at_ms: row.received_at_ms,
        expires_at_ms: row.expires_at_ms,
        primary_type: format!("{:?}", row.primary_type),
        preview_text: team_inbox_item_preview(view),
        is_code_snippet: payload.is_code_snippet,
        code_language: payload.code_language.clone(),
        color_info: payload.color_info.clone(),
        file_name: blob_ref.and_then(|b| b.file_name.clone()),
        thumbnail_b64: blob_ref
            .and_then(|b| b.thumbnail_bytes.as_ref().map(|bytes| B64.encode(bytes))),
        mime_type,
        total_size_bytes: row.total_size_bytes,
        ocr_text: payload.ocr_text.clone(),
        marked_sensitive: row.marked_sensitive,
        blake3_receipt: view.blake3_receipt.clone(),
        promoted_paste_id: row.promoted_paste_id.map(|u| u.to_string()),
        is_dismissed: row.is_dismissed,
        is_read: row.is_read,
        note: view.note.clone(),
    }
}

fn team_item_matches_query(
    view: &TeamInboxItemView,
    bundle: &TeamInboxBundle,
    raw_query: &str,
    type_filter: ShelfTypeFilter,
) -> bool {
    if view.row.is_dismissed {
        return false;
    }
    if !type_filter.matches_team_item(view) {
        return false;
    }
    let q = raw_query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return true;
    }
    if let Some(dev_q) = q.strip_prefix('@') {
        let dev_q = dev_q.trim();
        return dev_q.is_empty()
            || bundle
                .sender_device_name
                .to_ascii_lowercase()
                .contains(dev_q)
            || bundle
                .sender_display_name
                .to_ascii_lowercase()
                .contains(dev_q);
    }
    let preview = team_inbox_item_preview(view).to_ascii_lowercase();
    let file_name = view
        .row
        .payload
        .representations
        .iter()
        .find_map(|r| r.blob_ref.as_ref().and_then(|b| b.file_name.as_deref()))
        .unwrap_or("")
        .to_ascii_lowercase();
    let ocr = view
        .row
        .payload
        .ocr_text
        .as_deref()
        .unwrap_or("")
        .to_ascii_lowercase();
    let sender = bundle.sender_display_name.to_ascii_lowercase();
    let device = bundle.sender_device_name.to_ascii_lowercase();
    let team = bundle.team_circle_name.to_ascii_lowercase();
    let note = view.note.as_deref().unwrap_or("").to_ascii_lowercase();

    preview.contains(&q)
        || file_name.contains(&q)
        || ocr.contains(&q)
        || sender.contains(&q)
        || device.contains(&q)
        || team.contains(&q)
        || note.contains(&q)
}

fn clip_matches_query_local(rec: &PasteRecord, raw_query: &str, origin_name: &str) -> bool {
    let q = raw_query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return true;
    }
    if let Some(dev_q) = q.strip_prefix('@') {
        let dev_q = dev_q.trim();
        return dev_q.is_empty() || origin_name.to_ascii_lowercase().contains(dev_q);
    }
    let preview = rec
        .plain_text_preview()
        .unwrap_or_default()
        .to_ascii_lowercase();
    if preview.contains(&q) || origin_name.to_ascii_lowercase().contains(&q) {
        return true;
    }
    if rec
        .source_app_name
        .as_deref()
        .is_some_and(|s| s.to_ascii_lowercase().contains(&q))
    {
        return true;
    }
    if rec
        .url_title
        .as_deref()
        .is_some_and(|s| s.to_ascii_lowercase().contains(&q))
    {
        return true;
    }
    if rec
        .ocr_text
        .as_deref()
        .is_some_and(|s| s.to_ascii_lowercase().contains(&q))
    {
        return true;
    }
    if rec
        .code_language
        .as_deref()
        .is_some_and(|s| s.to_ascii_lowercase().contains(&q))
    {
        return true;
    }
    if rec
        .color_info
        .as_ref()
        .is_some_and(|c| c.hex.to_ascii_lowercase().contains(&q))
    {
        return true;
    }
    if let Some(otp) = rec.otp_info.as_ref() {
        if otp.code.to_ascii_lowercase().contains(&q)
            || otp.normalized_code.to_ascii_lowercase().contains(&q)
            || otp
                .service_name
                .as_deref()
                .is_some_and(|s| s.to_ascii_lowercase().contains(&q))
            || otp
                .sender_label
                .as_deref()
                .is_some_and(|s| s.to_ascii_lowercase().contains(&q))
        {
            return true;
        }
    }
    if rec.tags.iter().any(|t| t.to_ascii_lowercase().contains(&q)) {
        return true;
    }
    rec.representations.iter().any(|r| {
        r.blob_ref.as_ref().is_some_and(|b| {
            b.file_name
                .as_deref()
                .is_some_and(|f| f.to_ascii_lowercase().contains(&q))
                || b.file_manifest
                    .iter()
                    .any(|e| e.relative_path.to_ascii_lowercase().contains(&q))
        })
    })
}

fn filter_team_inbox(
    bundles: &[TeamInboxBundle],
    dispatch_map: &HashMap<DispatchId, DeviceId>,
    circles: &[TeamCircleView],
    raw_query: &str,
    type_filter: ShelfTypeFilter,
    device_filter: Option<&TeamDeviceMatch>,
) -> Vec<TeamInboxItemJson> {
    let now = now_unix_ms();
    let mut out = Vec::new();
    for bundle in bundles {
        let sender_device_id = resolve_team_sender_device_id(bundle, dispatch_map, circles);
        if let Some(target) = device_filter {
            let matched = match sender_device_id {
                Some(dev_id) => dev_id == target.device_id,
                None => {
                    target.team_circle_ids.contains(&bundle.team_circle_id)
                        && target.sender_user_ids.contains(&bundle.sender_user_id)
                        && target.device_names.contains(&bundle.sender_device_name)
                }
            };
            if !matched {
                continue;
            }
        }
        for view in &bundle.items {
            if view.row.expires_at_ms.is_some_and(|exp| exp <= now) {
                continue;
            }
            if !team_item_matches_query(view, bundle, raw_query, type_filter) {
                continue;
            }
            out.push(team_inbox_item_to_json(view, bundle, sender_device_id));
        }
    }
    out
}

// =============================================================================
// Hit Count Computation
// =============================================================================

struct ComputedHits {
    device_hits: Vec<DeviceHitCountJson>,
    total_hits: usize,
    pinned_hits: usize,
    team_hits: usize,
}

#[allow(clippy::too_many_arguments)]
fn compute_hits(
    engine: &UniSyncEngine,
    spaces: &SpacesState,
    effective_space: SpaceScope,
    raw_query: &str,
    type_filter: ShelfTypeFilter,
    smart_lens: Option<SmartLens>,
    tag: Option<&str>,
    bundles: &[TeamInboxBundle],
    dispatch_map: &HashMap<DispatchId, DeviceId>,
    circles: &[TeamCircleView],
) -> Result<ComputedHits, String> {
    let now = now_unix_ms();
    let trimmed_query = raw_query.trim();

    let team_hits = filter_team_inbox(
        bundles,
        dispatch_map,
        circles,
        trimmed_query,
        type_filter,
        None,
    )
    .len();

    let members = engine.active_members();
    let mut name_cache = HashMap::new();

    let is_at_device = trimmed_query.starts_with('@');
    let try_fts =
        !trimmed_query.is_empty() && !is_at_device && type_filter != ShelfTypeFilter::Text;

    let mut matched: Vec<PasteRecord> = Vec::new();
    if try_fts {
        let mut fts_filter = ShelfSearchFilter {
            query: Some(trimmed_query.to_string()),
            smart_lens,
            tag: tag.map(ToString::to_string),
            sort_order: SortOrder::PinnedFirst,
            ..Default::default()
        };
        apply_type_filter_to_sql(&mut fts_filter, type_filter);
        let fts_candidates =
            collect_visible_clips(engine, spaces, effective_space, &fts_filter, now)?;
        matched = fts_candidates
            .into_iter()
            .filter(|rec| type_filter.matches_record(rec, now))
            .collect();
    }

    if matched.is_empty() && (!try_fts || !trimmed_query.is_empty()) {
        let mut filter = ShelfSearchFilter {
            smart_lens,
            tag: tag.map(ToString::to_string),
            sort_order: SortOrder::PinnedFirst,
            ..Default::default()
        };
        apply_type_filter_to_sql(&mut filter, type_filter);
        let candidates = collect_visible_clips(engine, spaces, effective_space, &filter, now)?;
        matched = candidates
            .into_iter()
            .filter(|rec| {
                if !type_filter.matches_record(rec, now) {
                    return false;
                }
                if trimmed_query.is_empty() {
                    return true;
                }
                let origin_name = resolve_device_display_name(
                    engine,
                    rec.origin_device_id,
                    &members,
                    &mut name_cache,
                );
                clip_matches_query_local(rec, trimmed_query, &origin_name)
            })
            .collect();
    }

    let mut by_device: HashMap<DeviceId, usize> = HashMap::new();
    let mut total_hits = 0usize;
    let mut pinned_hits = 0usize;

    for rec in &matched {
        *by_device.entry(rec.origin_device_id).or_insert(0) += 1;
        total_hits += 1;
        if rec.is_pinned {
            pinned_hits += 1;
        }
    }

    let mut device_hits: Vec<DeviceHitCountJson> = by_device
        .into_iter()
        .map(|(dev_id, hit_count)| DeviceHitCountJson {
            device_name: resolve_device_display_name(engine, dev_id, &members, &mut name_cache),
            device_id: dev_id.to_hex(),
            hit_count,
        })
        .collect();
    device_hits.sort_by(|a, b| {
        b.hit_count
            .cmp(&a.hit_count)
            .then_with(|| a.device_id.cmp(&b.device_id))
    });

    Ok(ComputedHits {
        device_hits,
        total_hits,
        pinned_hits,
        team_hits,
    })
}

fn apply_type_filter_to_sql(filter: &mut ShelfSearchFilter, type_filter: ShelfTypeFilter) {
    match type_filter {
        ShelfTypeFilter::All | ShelfTypeFilter::Text => {}
        ShelfTypeFilter::Otp => filter.active_otp_only = true,
        ShelfTypeFilter::Image => filter.paste_type = Some(PasteType::Image),
        ShelfTypeFilter::Link => filter.paste_type = Some(PasteType::Url),
        ShelfTypeFilter::Code => filter.clip_kind = Some(ClipKindFilter::Code),
        ShelfTypeFilter::File => filter.paste_type = Some(PasteType::File),
        ShelfTypeFilter::Color => filter.paste_type = Some(PasteType::Color),
    }
}

// =============================================================================
// Smart Copy Formatting (URL Cleaner, Color Modes, JSON, Code Fence)
// =============================================================================

fn strip_tracking_params(raw: &str) -> String {
    let trimmed = raw.trim();
    let lower = trimmed.to_ascii_lowercase();
    if !lower.starts_with("http://") && !lower.starts_with("https://") {
        return trimmed.to_string();
    }
    let (without_frag, frag) = match trimmed.split_once('#') {
        Some((before, after)) => (before, Some(after)),
        None => (trimmed, None),
    };
    let Some((base, query)) = without_frag.split_once('?') else {
        return trimmed.to_string();
    };
    let kept: Vec<&str> = query
        .split('&')
        .filter(|pair| !pair.is_empty())
        .filter(|pair| {
            let key = pair.split_once('=').map_or(*pair, |(k, _)| k);
            let k_lower = key.to_ascii_lowercase();
            !k_lower.starts_with("utm_") && !TRACKING_PARAMS.contains(&k_lower.as_str())
        })
        .collect();

    let mut out = String::with_capacity(trimmed.len());
    out.push_str(base);
    if !kept.is_empty() {
        out.push('?');
        out.push_str(&kept.join("&"));
    }
    if let Some(f) = frag {
        out.push('#');
        out.push_str(f);
    }
    out
}

fn srgb_to_linear(channel: u8) -> f64 {
    let c = channel as f64 / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn format_color_mode(color: &ColorInfo, mode: &str) -> String {
    let hex = color.hex.to_ascii_uppercase();
    let alpha = (color.a as f64 / 255.0).clamp(0.0, 1.0);
    match mode {
        "color_hex" => hex,
        "color_rgb" => {
            if color.a < 255 {
                format!("rgb({} {} {} / {:.2})", color.r, color.g, color.b, alpha)
            } else {
                format!("rgb({}, {}, {})", color.r, color.g, color.b)
            }
        }
        "color_oklch" => {
            let r = srgb_to_linear(color.r);
            let g = srgb_to_linear(color.g);
            let b = srgb_to_linear(color.b);
            let l = (0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b).cbrt();
            let m = (0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b).cbrt();
            let s = (0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b).cbrt();
            let lightness = 0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s;
            let a_axis = 1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s;
            let b_axis = 0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s;
            let chroma = a_axis.hypot(b_axis);
            let hue = if chroma < 0.0001 {
                0.0
            } else {
                (b_axis.atan2(a_axis).to_degrees() + 360.0) % 360.0
            };
            if color.a < 255 {
                format!(
                    "oklch({lightness:.2} {chroma:.2} {} / {alpha:.2})",
                    hue.round() as i64
                )
            } else {
                format!("oklch({lightness:.2} {chroma:.2} {})", hue.round() as i64)
            }
        }
        "color_css" => {
            let token = hex.trim_start_matches('#').to_ascii_lowercase();
            format!("--color-{token}: {hex};")
        }
        _ => hex,
    }
}

fn parse_hex_color_fallback(raw: &str) -> Option<ColorInfo> {
    let trimmed = raw.trim();
    let hex_digits = trimmed.strip_prefix('#')?;
    let (r, g, b, a) = match hex_digits.len() {
        6 => (
            u8::from_str_radix(&hex_digits[0..2], 16).ok()?,
            u8::from_str_radix(&hex_digits[2..4], 16).ok()?,
            u8::from_str_radix(&hex_digits[4..6], 16).ok()?,
            255,
        ),
        8 => (
            u8::from_str_radix(&hex_digits[0..2], 16).ok()?,
            u8::from_str_radix(&hex_digits[2..4], 16).ok()?,
            u8::from_str_radix(&hex_digits[4..6], 16).ok()?,
            u8::from_str_radix(&hex_digits[6..8], 16).ok()?,
        ),
        _ => return None,
    };
    Some(ColorInfo {
        r,
        g,
        b,
        a,
        hex: trimmed.to_ascii_uppercase(),
    })
}

#[allow(clippy::too_many_arguments)]
fn format_copy_payload(
    mode: &str,
    plain_text: &str,
    html: Option<String>,
    url_title: Option<&str>,
    code_language: Option<&str>,
    ocr_text: Option<&str>,
    color_info: Option<&ColorInfo>,
    otp_code: Option<&str>,
) -> Result<(String, Option<String>), String> {
    match mode {
        "default" => {
            if let Some(code) = otp_code {
                Ok((code.to_string(), None))
            } else {
                Ok((plain_text.to_string(), html))
            }
        }
        "plain" => {
            if let Some(code) = otp_code {
                Ok((code.to_string(), None))
            } else {
                Ok((plain_text.to_string(), None))
            }
        }
        "clean_url" => Ok((strip_tracking_params(plain_text), None)),
        "markdown_link" => {
            let clean = strip_tracking_params(plain_text);
            let title = url_title
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(&clean);
            Ok((format!("[{title}]({clean})"), None))
        }
        "code_fence" => {
            let lang = code_language.map(str::trim).unwrap_or("");
            Ok((format!("```{lang}\n{plain_text}\n```"), None))
        }
        "json_pretty" => {
            let parsed: Value = serde_json::from_str(plain_text.trim())
                .map_err(|e| format!("clip is not valid JSON: {e}"))?;
            let formatted = serde_json::to_string_pretty(&parsed)
                .map_err(|e| format!("JSON formatting failed: {e}"))?;
            Ok((formatted, None))
        }
        "json_minify" => {
            let parsed: Value = serde_json::from_str(plain_text.trim())
                .map_err(|e| format!("clip is not valid JSON: {e}"))?;
            let compact = serde_json::to_string(&parsed)
                .map_err(|e| format!("JSON minification failed: {e}"))?;
            Ok((compact, None))
        }
        "ocr" => {
            let extracted = ocr_text
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "clip has no extracted OCR text".to_string())?;
            Ok((extracted.to_string(), None))
        }
        "color_hex" | "color_rgb" | "color_oklch" | "color_css" => {
            let fallback;
            let resolved = match color_info {
                Some(c) => c,
                None => {
                    fallback = parse_hex_color_fallback(plain_text)
                        .ok_or_else(|| "clip does not contain color metadata".to_string())?;
                    &fallback
                }
            };
            Ok((format_color_mode(resolved, mode), None))
        }
        other => Err(format!("unsupported copy mode '{other}'")),
    }
}

// =============================================================================
// Operation Handlers
// =============================================================================

#[derive(Debug, Default)]
struct VisibleDeviceStats {
    total_clips: usize,
    clips_24h: usize,
    has_active_otp: bool,
    last_clip_ms: Option<u64>,
}

fn apply_visible_stats_to_tab(
    tab: &mut DeviceTabJson,
    device_id: DeviceId,
    stats_by_device: &HashMap<DeviceId, VisibleDeviceStats>,
) {
    if let Some(stats) = stats_by_device.get(&device_id) {
        tab.total_clips = stats.total_clips;
        tab.clips_24h = stats.clips_24h;
        tab.has_active_otp = stats.has_active_otp;
        tab.last_clip_ms = stats.last_clip_ms;
    } else {
        tab.total_clips = 0;
        tab.clips_24h = 0;
        tab.has_active_otp = false;
        tab.last_clip_ms = None;
    }
}

async fn handle_state(engine: Arc<UniSyncEngine>, args: Value) -> Result<Value, String> {
    let parsed: StateArgs = parse_optional_args(args)?;
    let requested_scope = match parsed.space_scope.as_deref() {
        Some(raw) if !raw.trim().is_empty() => Some(parse_space_scope(raw)?),
        _ => None,
    };

    let spaces_pre = engine.get_spaces_state();
    let clamped_scope = resolve_effective_space(&spaces_pre, requested_scope);

    let tab_state: ShelfTabState = engine
        .get_shelf_tab_state(Some(clamped_scope))
        .await
        .map_err(|e| e.to_string())?;

    let eng = Arc::clone(&engine);
    tokio::task::spawn_blocking(move || {
        let now = now_unix_ms();
        let cutoff_24h = now.saturating_sub(86_400_000);
        let spaces = eng.get_spaces_state();
        let effective_space = resolve_effective_space(&spaces, requested_scope);
        let prefs = load_shelf_prefs(&eng)?;
        let circles = eng.list_team_circles().unwrap_or_default();
        let bundles = eng.list_team_inbox(None).unwrap_or_default();
        let dispatch_map = build_dispatch_sender_device_map(&eng, &circles, &bundles);

        let visible_clips = collect_visible_clips(
            &eng,
            &spaces,
            effective_space,
            &ShelfSearchFilter {
                sort_order: SortOrder::PinnedFirst,
                ..Default::default()
            },
            now,
        )?;

        let mut stats_by_device: HashMap<DeviceId, VisibleDeviceStats> = HashMap::new();
        let mut total_personal_clips = 0usize;
        let mut pinned_count = 0usize;
        for rec in &visible_clips {
            total_personal_clips += 1;
            if rec.is_pinned {
                pinned_count += 1;
            }
            let entry = stats_by_device.entry(rec.origin_device_id).or_default();
            entry.total_clips += 1;
            let ts = rec.updated_hlc.physical_ms;
            if ts >= cutoff_24h {
                entry.clips_24h += 1;
            }
            if rec.otp_info.is_some() && rec.expires_at_ms.is_none_or(|exp| exp > now) {
                entry.has_active_otp = true;
            }
            entry.last_clip_ms = Some(entry.last_clip_ms.map_or(ts, |prev| prev.max(ts)));
        }

        let mut devices: Vec<DeviceTabJson> = Vec::new();
        let mut zero_clip_devices: Vec<DeviceTabJson> = Vec::new();
        for info in tab_state
            .devices
            .into_iter()
            .chain(tab_state.zero_clip_devices)
        {
            let dev_id = info.device_id;
            let mut tab = device_tab_to_json(info, &prefs);
            apply_visible_stats_to_tab(&mut tab, dev_id, &stats_by_device);
            if tab.is_self || tab.is_pinned_tab || tab.total_clips > 0 {
                devices.push(tab);
            } else {
                zero_clip_devices.push(tab);
            }
        }
        sort_personal_device_tabs(&mut devices);
        zero_clip_devices.sort_by(|a, b| {
            b.online
                .cmp(&a.online)
                .then_with(|| a.display_name.cmp(&b.display_name))
                .then_with(|| a.device_id.cmp(&b.device_id))
        });

        let archived_devices: Vec<DeviceTabJson> = tab_state
            .archived_devices
            .into_iter()
            .map(|info| {
                let dev_id = info.device_id;
                let mut tab = device_tab_to_json(info, &prefs);
                apply_visible_stats_to_tab(&mut tab, dev_id, &stats_by_device);
                tab
            })
            .collect();

        let (all_team_devices, _) =
            build_team_devices(&eng, &circles, &bundles, &dispatch_map, &prefs);
        let team_devices = if spaces.enabled && effective_space == SpaceScope::Personal {
            Vec::new()
        } else {
            all_team_devices
        };

        let spaces_info = spaces_info_dto(&spaces, requested_scope);

        Ok(json!({
            "local_device_id": eng.device_id().to_hex(),
            "devices": devices,
            "zero_clip_devices": zero_clip_devices,
            "archived_devices": archived_devices,
            "team_devices": team_devices,
            "active_team_circles_count": tab_state.active_team_circles_count,
            "unread_team_inbox_count": tab_state.unread_team_inbox_count,
            "pinned_count": pinned_count,
            "total_personal_clips": total_personal_clips,
            "spaces": spaces_info,
            "spaces_enabled": spaces.enabled,
            "active_space": spaces.active_scope.as_str(),
            "effective_space": effective_space.as_str(),
            "work_safe": spaces.work_safe,
            "prefs": prefs.to_json_dto(),
        }))
    })
    .await
    .map_err(|e| e.to_string())?
}

async fn handle_query(engine: Arc<UniSyncEngine>, args: Value) -> Result<Value, String> {
    let parsed: QueryArgs = parse_optional_args(args)?;
    let requested_scope = match parsed.space_scope.as_deref() {
        Some(raw) if !raw.trim().is_empty() => Some(parse_space_scope(raw)?),
        _ => None,
    };
    let type_filter = ShelfTypeFilter::parse(parsed.type_filter.as_deref())?;
    let sort_order = parse_sort_order(parsed.sort_order.as_deref())?;
    let smart_lens = match parsed
        .smart_lens
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(raw) => Some(
            SmartLens::from_str_loose(raw).ok_or_else(|| format!("invalid smart_lens '{raw}'"))?,
        ),
        None => None,
    };
    let decoded_cursor = match parsed
        .cursor
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(raw) => Some(HistoryCursor::decode(raw).map_err(|e| e.to_string())?),
        None => None,
    };
    let limit = parsed
        .limit
        .unwrap_or(DEFAULT_QUERY_LIMIT)
        .clamp(1, MAX_QUERY_LIMIT);

    let raw_tab = parsed
        .tab
        .or(parsed.origin_device_id)
        .or(parsed.device_id)
        .unwrap_or_else(|| "all".to_string());
    let query_str = parsed.query.unwrap_or_default();
    let tag_filter = parsed
        .tag
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let pinned_only_arg = parsed.pinned_only;
    let include_hits = parsed.include_hits;
    let include_team_inbox = parsed.include_team_inbox;

    tokio::task::spawn_blocking(move || {
        let now = now_unix_ms();
        let spaces = engine.get_spaces_state();
        let effective_space = resolve_effective_space(&spaces, requested_scope);
        let prefs = load_shelf_prefs(&engine)?;
        let circles = engine.list_team_circles().unwrap_or_default();
        let bundles = engine.list_team_inbox(None).unwrap_or_default();
        let dispatch_map = build_dispatch_sender_device_map(&engine, &circles, &bundles);
        let (_, team_matches) =
            build_team_devices(&engine, &circles, &bundles, &dispatch_map, &prefs);

        enum ResolvedTab {
            All,
            Pinned,
            Team,
            PersonalDevice(DeviceId),
            TeamDevice(TeamDeviceMatch),
        }

        let norm_tab = raw_tab.trim().to_ascii_lowercase();
        let (resolved_tab, tab_label, tab_kind) = match norm_tab.as_str() {
            "" | "all" => (ResolvedTab::All, "all".to_string(), "all"),
            "pinned" => (ResolvedTab::Pinned, "pinned".to_string(), "pinned"),
            "team" => (ResolvedTab::Team, "team".to_string(), "team"),
            other => {
                let dev_id = parse_device_id(other)?;
                let mut personal_known: HashSet<DeviceId> = engine
                    .active_members()
                    .into_iter()
                    .map(|m| m.device_id)
                    .collect();
                personal_known.insert(engine.device_id());
                if let Ok(dir_entries) = engine.storage().list_device_directory() {
                    for entry in dir_entries {
                        personal_known.insert(entry.device_id);
                    }
                }
                if let Ok(activity) = engine.storage().device_activity_summary(now, None) {
                    for row in activity {
                        if row.total_clips > 0 {
                            personal_known.insert(row.device_id);
                        }
                    }
                }
                if !personal_known.contains(&dev_id) {
                    if let Some(team_match) = team_matches.get(&dev_id).cloned() {
                        (
                            ResolvedTab::TeamDevice(team_match),
                            dev_id.to_hex(),
                            "team_device",
                        )
                    } else {
                        (
                            ResolvedTab::PersonalDevice(dev_id),
                            dev_id.to_hex(),
                            "personal_device",
                        )
                    }
                } else {
                    (
                        ResolvedTab::PersonalDevice(dev_id),
                        dev_id.to_hex(),
                        "personal_device",
                    )
                }
            }
        };

        let trimmed_query = query_str.trim();

        // Active unexpired OTPs visible within the active Space scope (and passing `require_visible`).
        let active_otp_records: Vec<PasteRecord> = {
            let raw_otps = engine.list_active_otps().unwrap_or_default();
            let ids: Vec<Uuid> = raw_otps.iter().map(|r| r.id).collect();
            let info_map = engine.get_items_space_info(&ids).unwrap_or_default();
            raw_otps
                .into_iter()
                .filter(|r| {
                    let info = info_map.get(&r.id).copied();
                    is_clip_visible_in_scope(&engine, &spaces, effective_space, r.id, info, now)
                })
                .collect()
        };
        let active_otps_json = serialize_clips(&engine, &active_otp_records);

        let (items_json, team_items_json, next_cursor, has_more, tab_hits) = match &resolved_tab {
            ResolvedTab::Team => {
                let team_items = filter_team_inbox(
                    &bundles,
                    &dispatch_map,
                    &circles,
                    trimmed_query,
                    type_filter,
                    None,
                );
                let count = team_items.len();
                (Vec::new(), team_items, None, false, count)
            }
            ResolvedTab::TeamDevice(team_match) => {
                let team_items = filter_team_inbox(
                    &bundles,
                    &dispatch_map,
                    &circles,
                    trimmed_query,
                    type_filter,
                    Some(team_match),
                );
                let count = team_items.len();
                (Vec::new(), team_items, None, false, count)
            }
            ResolvedTab::All | ResolvedTab::Pinned | ResolvedTab::PersonalDevice(_) => {
                let origin_device_id = match resolved_tab {
                    ResolvedTab::PersonalDevice(id) => Some(id),
                    _ => None,
                };
                let effective_pinned_only =
                    pinned_only_arg || matches!(resolved_tab, ResolvedTab::Pinned);

                let (page_records, next_cur, more, total_in_tab) = query_personal_clips(
                    &engine,
                    &spaces,
                    effective_space,
                    trimmed_query,
                    type_filter,
                    smart_lens,
                    tag_filter.as_deref(),
                    effective_pinned_only,
                    origin_device_id,
                    sort_order,
                    limit,
                    decoded_cursor.as_ref(),
                    now,
                )?;

                let team_items = if include_team_inbox {
                    filter_team_inbox(
                        &bundles,
                        &dispatch_map,
                        &circles,
                        trimmed_query,
                        type_filter,
                        None,
                    )
                } else {
                    Vec::new()
                };

                let serialized = serialize_clips(&engine, &page_records);
                (serialized, team_items, next_cur, more, total_in_tab)
            }
        };

        let (total_hits, pinned_hits, team_hits, device_hits, remote_hits, remote_hit_total) =
            if include_hits {
                let computed = compute_hits(
                    &engine,
                    &spaces,
                    effective_space,
                    trimmed_query,
                    type_filter,
                    smart_lens,
                    tag_filter.as_deref(),
                    &bundles,
                    &dispatch_map,
                    &circles,
                )?;
                let remote: Vec<DeviceHitCountJson> = match &resolved_tab {
                    ResolvedTab::PersonalDevice(active_dev) => {
                        let active_hex = active_dev.to_hex();
                        computed
                            .device_hits
                            .iter()
                            .filter(|h| h.device_id != active_hex && h.hit_count > 0)
                            .cloned()
                            .collect()
                    }
                    _ => Vec::new(),
                };
                let remote_total: usize = remote.iter().map(|h| h.hit_count).sum();
                (
                    computed.total_hits,
                    computed.pinned_hits,
                    computed.team_hits,
                    computed.device_hits,
                    remote,
                    remote_total,
                )
            } else {
                (tab_hits, 0, 0, Vec::new(), Vec::new(), 0)
            };

        Ok(json!({
            "tab": tab_label,
            "tab_kind": tab_kind,
            "query": query_str,
            "type_filter": type_filter.as_str(),
            "effective_space": effective_space.as_str(),
            "spaces_enabled": spaces.enabled,
            "work_safe": spaces.work_safe,
            "items": items_json,
            "active_otps": active_otps_json,
            "team_items": team_items_json,
            "next_cursor": next_cursor,
            "has_more": has_more,
            "total_hits": total_hits,
            "tab_hits": tab_hits,
            "pinned_hits": pinned_hits,
            "team_hits": team_hits,
            "device_hits": device_hits,
            "remote_hits": remote_hits,
            "remote_hit_total": remote_hit_total,
        }))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[allow(clippy::too_many_arguments)]
fn query_personal_clips(
    engine: &UniSyncEngine,
    spaces: &SpacesState,
    effective_space: SpaceScope,
    trimmed_query: &str,
    type_filter: ShelfTypeFilter,
    smart_lens: Option<SmartLens>,
    tag: Option<&str>,
    pinned_only: bool,
    origin_device_id: Option<DeviceId>,
    sort_order: SortOrder,
    limit: u32,
    cursor: Option<&HistoryCursor>,
    now_ms: u64,
) -> Result<(Vec<PasteRecord>, Option<String>, bool, usize), String> {
    if let Some(c) = cursor {
        c.validate_for_sort_order(sort_order)
            .map_err(|e| e.to_string())?;
    }

    let is_at_device = trimmed_query.starts_with('@');
    let try_fts =
        !trimmed_query.is_empty() && !is_at_device && type_filter != ShelfTypeFilter::Text;

    let mut matched: Vec<PasteRecord> = Vec::new();
    if try_fts {
        let mut fts_filter = ShelfSearchFilter {
            query: Some(trimmed_query.to_string()),
            tag: tag.map(ToString::to_string),
            smart_lens,
            pinned_only,
            origin_device_id,
            sort_order: SortOrder::PinnedFirst,
            ..Default::default()
        };
        apply_type_filter_to_sql(&mut fts_filter, type_filter);
        let fts_candidates =
            collect_visible_clips(engine, spaces, effective_space, &fts_filter, now_ms)?;
        matched = fts_candidates
            .into_iter()
            .filter(|rec| type_filter.matches_record(rec, now_ms))
            .collect();
    }

    if matched.is_empty() && (!try_fts || !trimmed_query.is_empty()) {
        let mut base_filter = ShelfSearchFilter {
            tag: tag.map(ToString::to_string),
            smart_lens,
            pinned_only,
            origin_device_id,
            sort_order: SortOrder::PinnedFirst,
            ..Default::default()
        };
        apply_type_filter_to_sql(&mut base_filter, type_filter);
        let candidates =
            collect_visible_clips(engine, spaces, effective_space, &base_filter, now_ms)?;
        let members = engine.active_members();
        let mut name_cache = HashMap::new();
        matched = candidates
            .into_iter()
            .filter(|rec| {
                if !type_filter.matches_record(rec, now_ms) {
                    return false;
                }
                if trimmed_query.is_empty() {
                    return true;
                }
                let origin_name = resolve_device_display_name(
                    engine,
                    rec.origin_device_id,
                    &members,
                    &mut name_cache,
                );
                clip_matches_query_local(rec, trimmed_query, &origin_name)
            })
            .collect();
    }

    matched.sort_by(|a, b| compare_paste_records(a, b, sort_order));
    let total_matched = matched.len();

    if let Some(c) = cursor {
        matched.retain(|rec| c.allows_record(rec));
    }

    // CD-14: Promote active unexpired visible OTP to Slot 1 on first chronological page when unfiltered by pin.
    let mut promoted_otp_id = None;
    if sort_order == SortOrder::ChronologicalOnly
        && cursor.is_none()
        && !pinned_only
        && type_filter == ShelfTypeFilter::All
    {
        if let Some(pos) = matched
            .iter()
            .position(|r| r.otp_info.is_some() && r.expires_at_ms.is_none_or(|exp| exp > now_ms))
        {
            if pos > 0 {
                let otp = matched.remove(pos);
                promoted_otp_id = Some(otp.id);
                matched.insert(0, otp);
            }
        }
    }

    let lim = limit as usize;
    let has_more = matched.len() > lim;
    if matched.len() > lim {
        matched.truncate(lim);
    }
    let next_cursor = if has_more {
        matched
            .last()
            .map(|last| HistoryCursor::from_record(last, sort_order, promoted_otp_id).encode())
    } else {
        None
    };

    Ok((matched, next_cursor, has_more, total_matched))
}

async fn handle_hits(engine: Arc<UniSyncEngine>, args: Value) -> Result<Value, String> {
    let parsed: HitsArgs = parse_optional_args(args)?;
    let requested_scope = match parsed.space_scope.as_deref() {
        Some(raw) if !raw.trim().is_empty() => Some(parse_space_scope(raw)?),
        _ => None,
    };
    let type_filter = ShelfTypeFilter::parse(parsed.type_filter.as_deref())?;
    let exclude_hex = match parsed
        .exclude_device_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(raw) => Some(parse_device_id(raw)?.to_hex()),
        None => None,
    };
    let query_str = parsed.query.unwrap_or_default();

    tokio::task::spawn_blocking(move || {
        let spaces = engine.get_spaces_state();
        let effective_space = resolve_effective_space(&spaces, requested_scope);
        let circles = engine.list_team_circles().unwrap_or_default();
        let bundles = engine.list_team_inbox(None).unwrap_or_default();
        let dispatch_map = build_dispatch_sender_device_map(&engine, &circles, &bundles);

        let computed = compute_hits(
            &engine,
            &spaces,
            effective_space,
            &query_str,
            type_filter,
            None,
            None,
            &bundles,
            &dispatch_map,
            &circles,
        )?;

        let hits: Vec<DeviceHitCountJson> = match exclude_hex.as_deref() {
            Some(excluded) => computed
                .device_hits
                .into_iter()
                .filter(|h| h.device_id != excluded)
                .collect(),
            None => computed.device_hits,
        };
        let total_hits = if exclude_hex.is_some() {
            hits.iter().map(|h| h.hit_count).sum()
        } else {
            computed.total_hits
        };

        Ok(json!({
            "query": query_str,
            "effective_space": effective_space.as_str(),
            "total_hits": total_hits,
            "pinned_hits": computed.pinned_hits,
            "team_hits": computed.team_hits,
            "hits": hits,
        }))
    })
    .await
    .map_err(|e| e.to_string())?
}

async fn handle_prefs_get(engine: Arc<UniSyncEngine>) -> Result<Value, String> {
    tokio::task::spawn_blocking(move || {
        let prefs = load_shelf_prefs(&engine)?;
        serde_json::to_value(prefs.to_json_dto()).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

async fn apply_single_device_pref(
    engine: &Arc<UniSyncEngine>,
    patch: SetDevicePrefArgs,
) -> Result<DeviceId, String> {
    let device_id = parse_device_id(&patch.device_id)?;
    if let Some(Some(slot)) = patch.color_slot {
        if slot > 7 {
            return Err(format!("color_slot must be 0..=7, got {slot}"));
        }
    }

    if patch.rename_self && device_id == engine.device_id() {
        if let Some(Some(ref raw_name)) = patch.local_alias {
            let clean =
                unisync_protocol::validate_device_name(raw_name).map_err(|e| e.to_string())?;
            engine
                .update_device_name_async(clean)
                .await
                .map_err(|e| e.to_string())?;
        }
    }

    let eng = Arc::clone(engine);
    let is_hidden_patch = patch.is_hidden;
    let order_index_patch = patch.order_index;
    let core_update = DeviceTabPrefUpdate {
        device_id,
        local_alias: if patch.rename_self && device_id == engine.device_id() {
            patch.local_alias.as_ref().map(|_| None)
        } else {
            patch.local_alias
        },
        color_slot: patch.color_slot,
        is_pinned_tab: patch.is_pinned_tab,
        pin_order: patch
            .pin_order
            .map(|opt| opt.map(|v| v.min(u8::MAX as u32) as u8)),
    };

    tokio::task::spawn_blocking(move || {
        if core_update.local_alias.is_some()
            || core_update.color_slot.is_some()
            || core_update.is_pinned_tab.is_some()
            || core_update.pin_order.is_some()
        {
            eng.set_device_tab_pref(core_update)
                .map_err(|e| e.to_string())?;
        }

        if is_hidden_patch.is_some() || order_index_patch.is_some() {
            let loaded = load_shelf_prefs(&eng)?;
            let current = loaded
                .meta_by_device
                .get(&device_id)
                .cloned()
                .unwrap_or_default();
            let next_hidden = is_hidden_patch.unwrap_or(current.is_hidden);
            let next_order = match order_index_patch {
                Some(opt) => opt,
                None => current.order_index,
            };
            save_device_meta_pref(&eng, device_id, next_hidden, next_order)?;
        }

        Ok(device_id)
    })
    .await
    .map_err(|e| e.to_string())?
}

async fn handle_prefs_set_device(engine: Arc<UniSyncEngine>, args: Value) -> Result<Value, String> {
    let patch: SetDevicePrefArgs = parse_required_args(args)?;
    let device_id = apply_single_device_pref(&engine, patch).await?;

    tokio::task::spawn_blocking(move || {
        let loaded = load_shelf_prefs(&engine)?;
        Ok(json!({
            "updated": true,
            "device_pref": loaded.item_for(device_id),
            "prefs": loaded.to_json_dto(),
        }))
    })
    .await
    .map_err(|e| e.to_string())?
}

async fn handle_prefs_save(engine: Arc<UniSyncEngine>, args: Value) -> Result<Value, String> {
    let parsed: SavePrefsArgs = parse_optional_args(args)?;

    if let Some(device_patches) = parsed.device_prefs {
        for patch in device_patches {
            let _ = apply_single_device_pref(&engine, patch).await?;
        }
    }

    let default_tab = parsed.default_tab;
    let tab_order = parsed.tab_order;
    let hidden_device_ids = parsed.hidden_device_ids;

    tokio::task::spawn_blocking(move || {
        if let Some(ref raw_tab) = default_tab {
            let _ = save_default_tab_pref(&engine, raw_tab)?;
        }

        if let Some(order_list) = tab_order {
            let mut deduped = Vec::with_capacity(order_list.len());
            let mut seen = HashSet::new();
            for raw in order_list {
                let id = parse_device_id(&raw)?;
                if seen.insert(id) {
                    deduped.push(id);
                }
            }

            let loaded = load_shelf_prefs(&engine)?;

            // Clear order_index on any device removed from tab_order (preserving is_hidden).
            for (&dev_id, meta) in &loaded.meta_by_device {
                if meta.order_index.is_some() && !seen.contains(&dev_id) {
                    save_device_meta_pref(&engine, dev_id, meta.is_hidden, None)?;
                }
            }

            // Persist new explicit order_index and sync pin_order for pinned tabs.
            let mut next_pin_rank: u8 = 0;
            for (idx, dev_id) in deduped.into_iter().enumerate() {
                let is_hidden = loaded
                    .meta_by_device
                    .get(&dev_id)
                    .is_some_and(|m| m.is_hidden);
                save_device_meta_pref(&engine, dev_id, is_hidden, Some(idx as u32))?;

                if loaded
                    .real_prefs
                    .get(&dev_id)
                    .is_some_and(|p| p.is_pinned_tab)
                {
                    let _ = engine
                        .set_device_tab_pref(DeviceTabPrefUpdate {
                            device_id: dev_id,
                            local_alias: None,
                            color_slot: None,
                            is_pinned_tab: Some(true),
                            pin_order: Some(Some(next_pin_rank)),
                        })
                        .map_err(|e| e.to_string())?;
                    next_pin_rank = next_pin_rank.saturating_add(1);
                }
            }
        }

        if let Some(hidden_list) = hidden_device_ids {
            let mut hidden_set = HashSet::with_capacity(hidden_list.len());
            for raw in hidden_list {
                hidden_set.insert(parse_device_id(&raw)?);
            }

            let loaded = load_shelf_prefs(&engine)?;
            let mut touched: HashSet<DeviceId> = loaded.meta_by_device.keys().copied().collect();
            touched.extend(hidden_set.iter().copied());

            for dev_id in touched {
                let current = loaded
                    .meta_by_device
                    .get(&dev_id)
                    .cloned()
                    .unwrap_or_default();
                let next_hidden = hidden_set.contains(&dev_id);
                if next_hidden != current.is_hidden {
                    save_device_meta_pref(&engine, dev_id, next_hidden, current.order_index)?;
                }
            }
        }

        let final_prefs = load_shelf_prefs(&engine)?;
        Ok(json!({
            "saved": true,
            "prefs": final_prefs.to_json_dto(),
        }))
    })
    .await
    .map_err(|e| e.to_string())?
}

async fn handle_prefs_reset(engine: Arc<UniSyncEngine>, args: Value) -> Result<Value, String> {
    let parsed: ResetPrefsArgs = parse_optional_args(args)?;
    let single_target = match parsed
        .device_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(raw) => Some(parse_device_id(raw)?),
        None => None,
    };

    tokio::task::spawn_blocking(move || {
        match single_target {
            Some(dev_id) => {
                let loaded = load_shelf_prefs(&engine)?;
                let _ = engine
                    .storage()
                    .delete_device_tab_pref(dev_id)
                    .map_err(|e| e.to_string())?;
                let meta_id = xor_device_id(dev_id, &SHELF_META_DEV_MASK);
                let _ = engine
                    .storage()
                    .delete_device_tab_pref(meta_id)
                    .map_err(|e| e.to_string())?;
                if loaded.default_tab == dev_id.to_hex() {
                    let _ = save_default_tab_pref(&engine, "all")?;
                }
            }
            None => {
                let rows = engine
                    .storage()
                    .list_device_tab_prefs()
                    .map_err(|e| e.to_string())?;
                for row in rows {
                    let _ = engine
                        .storage()
                        .delete_device_tab_pref(row.device_id)
                        .map_err(|e| e.to_string())?;
                }
            }
        }

        let final_prefs = load_shelf_prefs(&engine)?;
        Ok(json!({
            "reset": true,
            "prefs": final_prefs.to_json_dto(),
        }))
    })
    .await
    .map_err(|e| e.to_string())?
}

async fn handle_clip_pin(engine: Arc<UniSyncEngine>, args: Value) -> Result<Value, String> {
    let parsed: ClipPinArgs = parse_required_args(args)?;

    let mut targets = Vec::new();
    let mut seen = HashSet::new();
    if let Some(ref single) = parsed.item_id {
        let id = parse_uuid(single, "item_id")?;
        if seen.insert(id) {
            targets.push(id);
        }
    }
    if let Some(ref batch) = parsed.item_ids {
        for raw in batch {
            let id = parse_uuid(raw, "item_id")?;
            if seen.insert(id) {
                targets.push(id);
            }
        }
    }
    if targets.is_empty() {
        return Err("item_id or item_ids is required".into());
    }

    for &id in &targets {
        crate::workspace::require_visible(engine.as_ref(), id)?;
    }

    let target_pinned = match parsed.pinned {
        Some(v) => v,
        None if targets.len() == 1 => {
            let existing = engine
                .storage()
                .get_item(targets[0])
                .map_err(|e| e.to_string())?
                .filter(|r| !r.is_deleted)
                .ok_or_else(|| format!("clip {} not found", targets[0]))?;
            !existing.is_pinned
        }
        None => return Err("pinned boolean is required for batch pin operations".into()),
    };

    let mut changed_count = 0usize;
    let mut updated_ids = Vec::new();
    for id in targets {
        let changed = engine
            .set_pinned(id, target_pinned)
            .await
            .map_err(|e| e.to_string())?;
        if changed {
            changed_count += 1;
        }
        updated_ids.push(id.to_string());
    }

    let eng = Arc::clone(&engine);
    let pinned_count = tokio::task::spawn_blocking(move || {
        let spaces = eng.get_spaces_state();
        let effective_space = resolve_effective_space(&spaces, None);
        let now = now_unix_ms();
        let visible_pinned = collect_visible_clips(
            &eng,
            &spaces,
            effective_space,
            &ShelfSearchFilter {
                pinned_only: true,
                sort_order: SortOrder::PinnedFirst,
                ..Default::default()
            },
            now,
        )?;
        Ok::<usize, String>(visible_pinned.len())
    })
    .await
    .map_err(|e| e.to_string())??;

    Ok(json!({
        "pinned": target_pinned,
        "changed_count": changed_count,
        "updated_ids": updated_ids,
        "pinned_count": pinned_count,
    }))
}

async fn handle_clip_copy(engine: Arc<UniSyncEngine>, args: Value) -> Result<Value, String> {
    let parsed: ClipCopyArgs = parse_required_args(args)?;
    let mode = parsed
        .mode
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("default")
        .to_ascii_lowercase();

    match (parsed.item_id.as_deref(), parsed.team_item_id.as_deref()) {
        (Some(_), Some(_)) => {
            return Err("provide either item_id or team_item_id, not both".into());
        }
        (None, None) => return Err("item_id or team_item_id is required".into()),
        (None, Some(raw_team_id)) => {
            let team_id = parse_uuid(raw_team_id, "team_item_id")?;
            let bundles = engine.list_team_inbox(None).map_err(|e| e.to_string())?;
            let now = now_unix_ms();
            let found = bundles.into_iter().find_map(|b| {
                b.items.into_iter().find(|v| {
                    v.row.team_item_id == team_id
                        && !v.row.is_dismissed
                        && v.row.expires_at_ms.is_none_or(|exp| exp > now)
                })
            });
            let Some(view) = found else {
                return Err(format!("team inbox item {team_id} not found"));
            };

            let plain_text = team_inbox_item_preview(&view);
            let html = view
                .row
                .payload
                .representations
                .iter()
                .find(|r| r.rep_type == PasteType::Html)
                .and_then(|r| r.inline_data.as_deref())
                .and_then(|b| std::str::from_utf8(b).ok())
                .map(str::to_string);

            let (text, out_html) = format_copy_payload(
                &mode,
                &plain_text,
                html,
                None,
                view.row.payload.code_language.as_deref(),
                view.row.payload.ocr_text.as_deref(),
                view.row.payload.color_info.as_ref(),
                None,
            )?;

            return Ok(json!({
                "copied": true,
                "item_id": team_id.to_string(),
                "mode": mode,
                "text": text,
                "html": out_html,
                "sensitive": view.row.marked_sensitive,
                "promoted": false,
                "burned": false,
                "primary_type": format!("{:?}", view.row.primary_type),
                "item": Value::Null,
            }));
        }
        (Some(raw_item_id), None) => {
            let id = parse_uuid(raw_item_id, "item_id")?;
            crate::workspace::require_visible(engine.as_ref(), id)?;

            let now = now_unix_ms();
            let mut rec = engine
                .storage()
                .get_item(id)
                .map_err(|e| e.to_string())?
                .filter(|r| !r.is_deleted && r.expires_at_ms.is_none_or(|exp| exp > now))
                .ok_or_else(|| format!("clip {id} not found"))?;

            // Hydrate spilled inline text/HTML representations cleanly.
            let origin = Some(rec.origin_device_id);
            for rep in &mut rec.representations {
                if !matches!(
                    rep.rep_type,
                    PasteType::Text | PasteType::Url | PasteType::Color | PasteType::Html
                ) {
                    continue;
                }
                let Some(bref) = rep.blob_ref.as_ref() else {
                    continue;
                };
                if bref.total_size_bytes > DEFAULT_MAX_INLINE_BYTES as u64 {
                    continue;
                }
                if let Ok(bytes) = engine.load_representation_bytes(id, rep, origin).await {
                    rep.inline_data = Some(bytes);
                }
            }

            let plain_text = rec.plain_text_preview().unwrap_or_default();
            let html = rec
                .representations
                .iter()
                .find(|r| r.rep_type == PasteType::Html)
                .and_then(|r| r.inline_data.as_deref())
                .and_then(|b| std::str::from_utf8(b).ok())
                .map(str::to_string);
            let otp_code = rec.otp_info.as_ref().map(|o| {
                let norm = o.normalized_code.trim();
                if norm.is_empty() {
                    o.code.trim()
                } else {
                    norm
                }
            });
            let sensitive = rec.otp_info.is_some();

            let (text, out_html) = format_copy_payload(
                &mode,
                &plain_text,
                html,
                rec.url_title.as_deref(),
                rec.code_language.as_deref(),
                rec.ocr_text.as_deref(),
                rec.color_info.as_ref(),
                otp_code,
            )?;

            let primary_type = format!("{:?}", rec.primary_type);
            let mut promoted = false;
            let mut burned = false;

            if rec.otp_info.is_some() && parsed.burn_otp {
                burned = engine
                    .consume_otp(id, true)
                    .await
                    .map_err(|e| e.to_string())?;
            } else if parsed.promote {
                if let Some(updated) = engine.promote_item(id).await.map_err(|e| e.to_string())? {
                    rec = updated;
                    promoted = true;
                }
            }

            let item_json =
                if burned || crate::workspace::require_visible(engine.as_ref(), id).is_err() {
                    Value::Null
                } else {
                    serialize_single_clip(&engine, &rec)
                };

            Ok(json!({
                "copied": true,
                "item_id": id.to_string(),
                "mode": mode,
                "text": text,
                "html": out_html,
                "sensitive": sensitive,
                "promoted": promoted,
                "burned": burned,
                "primary_type": primary_type,
                "item": item_json,
            }))
        }
    }
}

fn collect_target_uuids(
    single: Option<&str>,
    batch: Option<&[String]>,
) -> Result<Vec<Uuid>, String> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    if let Some(raw) = single {
        let id = parse_uuid(raw, "item_id")?;
        if seen.insert(id) {
            out.push(id);
        }
    }
    if let Some(list) = batch {
        for raw in list {
            let id = parse_uuid(raw, "item_id")?;
            if seen.insert(id) {
                out.push(id);
            }
        }
    }
    if out.is_empty() {
        return Err("item_id or item_ids is required".into());
    }
    Ok(out)
}

async fn handle_clip_action(engine: Arc<UniSyncEngine>, args: Value) -> Result<Value, String> {
    let parsed: ClipActionArgs = parse_required_args(args)?;
    let action = parsed.action.trim().to_ascii_lowercase();

    match action.as_str() {
        "delete" => {
            let targets =
                collect_target_uuids(parsed.item_id.as_deref(), parsed.item_ids.as_deref())?;
            for &id in &targets {
                crate::workspace::require_visible(engine.as_ref(), id)?;
            }
            let mut affected = 0usize;
            for &id in &targets {
                if engine
                    .delete_item(id, parsed.local_only)
                    .await
                    .map_err(|e| e.to_string())?
                {
                    affected += 1;
                }
            }
            Ok(json!({
                "ok": true,
                "action": "delete",
                "affected_count": affected,
                "item_ids": targets.iter().map(Uuid::to_string).collect::<Vec<_>>(),
                "promoted_paste_id": Value::Null,
                "expires_at_ms": Value::Null,
                "confirmed_count": Value::Null,
                "item": Value::Null,
            }))
        }
        "restore" => {
            let targets =
                collect_target_uuids(parsed.item_id.as_deref(), parsed.item_ids.as_deref())?;
            for &id in &targets {
                ensure_clip_space_allowed_for_restore(engine.as_ref(), id)?;
            }
            let mut affected = 0usize;
            for &id in &targets {
                if engine.restore_item(id).await.map_err(|e| e.to_string())? {
                    affected += 1;
                }
            }
            let item = if targets.len() == 1 {
                serialize_visible_clip_by_id(engine.as_ref(), targets[0])?
            } else {
                Value::Null
            };
            Ok(json!({
                "ok": true,
                "action": "restore",
                "affected_count": affected,
                "item_ids": targets.iter().map(Uuid::to_string).collect::<Vec<_>>(),
                "promoted_paste_id": Value::Null,
                "expires_at_ms": Value::Null,
                "confirmed_count": Value::Null,
                "item": item,
            }))
        }
        "keep_offline" => {
            let raw = parsed
                .item_id
                .as_deref()
                .ok_or_else(|| "item_id is required for keep_offline".to_string())?;
            let id = parse_uuid(raw, "item_id")?;
            crate::workspace::require_visible(engine.as_ref(), id)?;
            engine
                .keep_clipboard_item_offline(id)
                .await
                .map_err(|e| e.to_string())?;
            let item = serialize_visible_clip_by_id(engine.as_ref(), id)?;
            Ok(json!({
                "ok": true,
                "action": "keep_offline",
                "affected_count": 1,
                "item_ids": [id.to_string()],
                "promoted_paste_id": Value::Null,
                "expires_at_ms": Value::Null,
                "confirmed_count": Value::Null,
                "item": item,
            }))
        }
        "sync_to_peer" => {
            let targets =
                collect_target_uuids(parsed.item_id.as_deref(), parsed.item_ids.as_deref())?;
            let peer_raw = parsed
                .peer_device_id
                .as_deref()
                .ok_or_else(|| "peer_device_id is required for sync_to_peer".to_string())?;
            let peer_id = parse_device_id(peer_raw)?;
            for &id in &targets {
                crate::workspace::require_visible(engine.as_ref(), id)?;
            }
            let mut confirmed = 0usize;
            for &id in &targets {
                if engine
                    .sync_clip_to_peer(id, peer_id)
                    .await
                    .map_err(|e| e.to_string())?
                {
                    confirmed += 1;
                }
            }
            Ok(json!({
                "ok": true,
                "action": "sync_to_peer",
                "affected_count": targets.len(),
                "item_ids": targets.iter().map(Uuid::to_string).collect::<Vec<_>>(),
                "promoted_paste_id": Value::Null,
                "expires_at_ms": Value::Null,
                "confirmed_count": confirmed,
                "item": Value::Null,
            }))
        }
        "burn_otp" => {
            let raw = parsed
                .item_id
                .as_deref()
                .ok_or_else(|| "item_id is required for burn_otp".to_string())?;
            let id = parse_uuid(raw, "item_id")?;
            crate::workspace::require_visible(engine.as_ref(), id)?;
            let changed = engine
                .consume_otp(id, true)
                .await
                .map_err(|e| e.to_string())?;
            Ok(json!({
                "ok": true,
                "action": "burn_otp",
                "affected_count": usize::from(changed),
                "item_ids": [id.to_string()],
                "promoted_paste_id": Value::Null,
                "expires_at_ms": Value::Null,
                "confirmed_count": Value::Null,
                "item": Value::Null,
            }))
        }
        "dismiss_otp" => {
            let raw = parsed
                .item_id
                .as_deref()
                .ok_or_else(|| "item_id is required for dismiss_otp".to_string())?;
            let id = parse_uuid(raw, "item_id")?;
            crate::workspace::require_visible(engine.as_ref(), id)?;
            let changed = engine
                .dismiss_otp(id, parsed.suppress_sender)
                .await
                .map_err(|e| e.to_string())?;
            let item = serialize_visible_clip_by_id(engine.as_ref(), id)?;
            Ok(json!({
                "ok": true,
                "action": "dismiss_otp",
                "affected_count": usize::from(changed),
                "item_ids": [id.to_string()],
                "promoted_paste_id": Value::Null,
                "expires_at_ms": Value::Null,
                "confirmed_count": Value::Null,
                "item": item,
            }))
        }
        "move_space" => {
            let targets =
                collect_target_uuids(parsed.item_id.as_deref(), parsed.item_ids.as_deref())?;
            let space_raw = parsed
                .space_id
                .as_deref()
                .ok_or_else(|| "space_id is required for move_space".to_string())?;
            let target_space = parse_space_id(space_raw)?;
            let spaces = engine.get_spaces_state();
            if spaces.enabled && spaces.work_safe && target_space == SpaceId::Personal {
                return Err(
                    "Work Safe is active; disable Work Safe to move clips to Personal Space".into(),
                );
            }
            for &id in &targets {
                crate::workspace::require_visible(engine.as_ref(), id)?;
            }
            let mut affected = 0usize;
            for &id in &targets {
                if engine
                    .set_clip_space(id, target_space)
                    .await
                    .map_err(|e| e.to_string())?
                {
                    affected += 1;
                }
            }
            let item = if targets.len() == 1 {
                serialize_visible_clip_by_id(engine.as_ref(), targets[0])?
            } else {
                Value::Null
            };
            Ok(json!({
                "ok": true,
                "action": "move_space",
                "affected_count": affected,
                "item_ids": targets.iter().map(Uuid::to_string).collect::<Vec<_>>(),
                "promoted_paste_id": Value::Null,
                "expires_at_ms": Value::Null,
                "confirmed_count": Value::Null,
                "item": item,
            }))
        }
        "bridge_space" => {
            let spaces = engine.get_spaces_state();
            if spaces.enabled && spaces.work_safe {
                return Err(
                    "Work Safe is active; disable Work Safe to bridge clips across Spaces".into(),
                );
            }
            let raw = parsed
                .item_id
                .as_deref()
                .ok_or_else(|| "item_id is required for bridge_space".to_string())?;
            let id = parse_uuid(raw, "item_id")?;
            crate::workspace::require_visible(engine.as_ref(), id)?;
            let current_space = engine
                .get_item_space_info(id)
                .map_err(|e| e.to_string())?
                .space_id;
            let target_space = match parsed.space_id.as_deref() {
                Some(s) if !s.trim().is_empty() => parse_space_id(s)?,
                _ => match current_space {
                    SpaceId::Personal => SpaceId::Work,
                    SpaceId::Work => SpaceId::Personal,
                },
            };
            if target_space == current_space {
                return Err(format!(
                    "clip is already in {} Space; choose the opposite Space to bridge",
                    current_space.as_str()
                ));
            }
            let ttl_secs = parsed.ttl_secs.unwrap_or(DEFAULT_BRIDGE_TTL_SECS);
            let envelope = engine
                .bridge_clip_once(id, target_space, ttl_secs)
                .await
                .map_err(|e| e.to_string())?;
            let expires_at_ms = envelope.expires_at_ms.unwrap_or_else(|| {
                envelope
                    .bridged_at_ms
                    .saturating_add(ttl_secs.saturating_mul(1_000))
            });
            let item = serialize_visible_clip_by_id(engine.as_ref(), id)?;
            Ok(json!({
                "ok": true,
                "action": "bridge_space",
                "affected_count": 1,
                "item_ids": [id.to_string()],
                "promoted_paste_id": Value::Null,
                "expires_at_ms": expires_at_ms,
                "confirmed_count": Value::Null,
                "item": item,
            }))
        }
        "set_tags" => {
            let raw = parsed
                .item_id
                .as_deref()
                .ok_or_else(|| "item_id is required for set_tags".to_string())?;
            let id = parse_uuid(raw, "item_id")?;
            crate::workspace::require_visible(engine.as_ref(), id)?;
            let raw_tags = parsed
                .tags
                .ok_or_else(|| "tags array is required for set_tags".to_string())?;
            let mut clean = Vec::with_capacity(raw_tags.len());
            let mut seen = HashSet::new();
            for t in raw_tags {
                let trimmed = t.trim().to_string();
                if !trimmed.is_empty() && seen.insert(trimmed.clone()) {
                    clean.push(trimmed);
                }
            }
            let changed = engine
                .set_tags(id, clean)
                .await
                .map_err(|e| e.to_string())?;
            let item = serialize_visible_clip_by_id(engine.as_ref(), id)?;
            Ok(json!({
                "ok": true,
                "action": "set_tags",
                "affected_count": usize::from(changed),
                "item_ids": [id.to_string()],
                "promoted_paste_id": Value::Null,
                "expires_at_ms": Value::Null,
                "confirmed_count": Value::Null,
                "item": item,
            }))
        }
        "edit_text" => {
            let raw = parsed
                .item_id
                .as_deref()
                .ok_or_else(|| "item_id is required for edit_text".to_string())?;
            let id = parse_uuid(raw, "item_id")?;
            crate::workspace::require_visible(engine.as_ref(), id)?;
            let new_text = parsed
                .text
                .ok_or_else(|| "text is required for edit_text".to_string())?;
            let changed = engine
                .edit_text(id, new_text, parsed.html)
                .await
                .map_err(|e| e.to_string())?;
            let item = serialize_visible_clip_by_id(engine.as_ref(), id)?;
            Ok(json!({
                "ok": true,
                "action": "edit_text",
                "affected_count": usize::from(changed),
                "item_ids": [id.to_string()],
                "promoted_paste_id": Value::Null,
                "expires_at_ms": Value::Null,
                "confirmed_count": Value::Null,
                "item": item,
            }))
        }
        "promote_team_item" => {
            let raw = parsed
                .team_item_id
                .as_deref()
                .or(parsed.item_id.as_deref())
                .ok_or_else(|| "team_item_id is required for promote_team_item".to_string())?;
            let team_id = parse_uuid(raw, "team_item_id")?;
            let requested_space = match parsed.space_id.as_deref() {
                Some(s) if !s.trim().is_empty() => Some(parse_space_id(s)?),
                _ => None,
            };

            tokio::task::spawn_blocking(move || {
                let spaces = engine.get_spaces_state();
                let target_space = if spaces.enabled && spaces.work_safe {
                    if requested_space == Some(SpaceId::Personal) {
                        return Err(
                            "Work Safe is active; cannot promote Team Inbox clip into Personal Space"
                                .into(),
                        );
                    }
                    Some(SpaceId::Work)
                } else {
                    requested_space.or_else(|| {
                        if spaces.enabled {
                            Some(match spaces.active_scope {
                                SpaceScope::Work => SpaceId::Work,
                                SpaceScope::Personal | SpaceScope::Both => SpaceId::Personal,
                            })
                        } else {
                            None
                        }
                    })
                };

                let promoted_id = engine
                    .promote_team_item(team_id, target_space)
                    .map_err(|e| e.to_string())?;
                let item = serialize_visible_clip_by_id(engine.as_ref(), promoted_id)?;
                Ok(json!({
                    "ok": true,
                    "action": "promote_team_item",
                    "affected_count": 1,
                    "item_ids": [team_id.to_string()],
                    "promoted_paste_id": promoted_id.to_string(),
                    "expires_at_ms": Value::Null,
                    "confirmed_count": Value::Null,
                    "item": item,
                }))
            })
            .await
            .map_err(|e| e.to_string())?
        }
        "dismiss_team_item" => {
            let raw = parsed
                .team_item_id
                .as_deref()
                .or(parsed.item_id.as_deref())
                .ok_or_else(|| "team_item_id is required for dismiss_team_item".to_string())?;
            let team_id = parse_uuid(raw, "team_item_id")?;
            tokio::task::spawn_blocking(move || {
                let changed = engine
                    .dismiss_team_inbox_item(team_id)
                    .map_err(|e| e.to_string())?;
                Ok(json!({
                    "ok": true,
                    "action": "dismiss_team_item",
                    "affected_count": usize::from(changed),
                    "item_ids": [team_id.to_string()],
                    "promoted_paste_id": Value::Null,
                    "expires_at_ms": Value::Null,
                    "confirmed_count": Value::Null,
                    "item": Value::Null,
                }))
            })
            .await
            .map_err(|e| e.to_string())?
        }
        "mark_team_read" => {
            let raw = parsed
                .team_item_id
                .as_deref()
                .or(parsed.item_id.as_deref())
                .ok_or_else(|| "team_item_id is required for mark_team_read".to_string())?;
            let team_id = parse_uuid(raw, "team_item_id")?;
            tokio::task::spawn_blocking(move || {
                let changed = engine
                    .mark_team_inbox_read(team_id)
                    .map_err(|e| e.to_string())?;
                Ok(json!({
                    "ok": true,
                    "action": "mark_team_read",
                    "affected_count": usize::from(changed),
                    "item_ids": [team_id.to_string()],
                    "promoted_paste_id": Value::Null,
                    "expires_at_ms": Value::Null,
                    "confirmed_count": Value::Null,
                    "item": Value::Null,
                }))
            })
            .await
            .map_err(|e| e.to_string())?
        }
        other => Err(format!("unknown shelf clip action: {other}")),
    }
}

async fn handle_spaces_get(engine: Arc<UniSyncEngine>) -> Result<Value, String> {
    tokio::task::spawn_blocking(move || {
        let state = engine.get_spaces_state();
        serde_json::to_value(spaces_info_dto(&state, None)).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

async fn handle_spaces_set(engine: Arc<UniSyncEngine>, args: Value) -> Result<Value, String> {
    let parsed: SpacesSetArgs = parse_optional_args(args)?;
    let scope_opt = match parsed.active_scope.as_deref() {
        Some(raw) if !raw.trim().is_empty() => Some(parse_space_scope(raw)?),
        _ => None,
    };
    let role_opt = match parsed.device_role.as_deref() {
        Some(raw) if !raw.trim().is_empty() => Some(parse_device_space_role(raw)?),
        _ => None,
    };
    let role_device_id = match parsed
        .device_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(raw) => Some(parse_device_id(raw)?),
        None => None,
    };

    // Strict deterministic order: enabled -> work_safe -> active_scope -> preferences -> device_role.
    let eng_sync = Arc::clone(&engine);
    let enabled_opt = parsed.enabled;
    let work_safe_opt = parsed.work_safe;
    let auto_detect = parsed.auto_detect_app_space;
    let biometric = parsed.require_biometric_personal_unlock;

    tokio::task::spawn_blocking(move || {
        if let Some(enabled) = enabled_opt {
            let _ = eng_sync
                .set_spaces_enabled(enabled)
                .map_err(|e| e.to_string())?;
        }
        if let Some(work_safe) = work_safe_opt {
            let _ = eng_sync
                .set_work_safe(work_safe)
                .map_err(|e| e.to_string())?;
        }
        if let Some(scope) = scope_opt {
            let _ = eng_sync
                .set_active_space_scope(scope)
                .map_err(|e| e.to_string())?;
        }
        if auto_detect.is_some() || biometric.is_some() {
            let _ = eng_sync
                .update_spaces_preferences(auto_detect, biometric)
                .map_err(|e| e.to_string())?;
        }
        Ok::<(), String>(())
    })
    .await
    .map_err(|e| e.to_string())??;

    if let Some(role) = role_opt {
        let target_dev = role_device_id.unwrap_or_else(|| engine.device_id());
        let _ = engine
            .set_device_space_role(target_dev, role)
            .await
            .map_err(|e| e.to_string())?;
    }

    let state = engine.get_spaces_state();
    serde_json::to_value(spaces_info_dto(&state, None)).map_err(|e| e.to_string())
}

// =============================================================================
// Synthetic Unit Tests (Zero Real Clipboards, Zero Telemetry, Zero Private Data)
// =============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{IpAddr, Ipv4Addr, SocketAddr};
    use std::path::Path;
    use tempfile::tempdir;
    use unisync_core::{
        ClipboardProbe, CreateTeamCircleParams, EngineConfig, OtpCaptureInput,
        TeamDispatchDirection, TeamDispatchRow, TeamDispatchStatus, TeamInboxItemRow,
    };
    use unisync_protocol::{
        HlcTimestamp, OtpChannel, OtpInfo, PasteRepresentation, PlatformKind, TeamItemPayload,
        TeamJoinPolicy, TeamTtlMode,
    };

    fn synthetic_engine_config(dir: &Path, name: &str) -> EngineConfig {
        let mut cfg =
            EngineConfig::default_for(dir.to_path_buf(), name.to_string(), PlatformKind::Linux);
        cfg.bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
        cfg.enable_mdns = false;
        cfg.enable_iroh = false;
        cfg
    }

    async fn start_synthetic_engine(dir: &Path, name: &str) -> Arc<UniSyncEngine> {
        UniSyncEngine::start(synthetic_engine_config(dir, name))
            .await
            .expect("start synthetic loopback engine")
    }

    fn probe(app_name: &str) -> ClipboardProbe {
        ClipboardProbe {
            source_app_id: Some(format!("org.example.{}", app_name.to_ascii_lowercase())),
            source_app_name: Some(app_name.to_string()),
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn state_and_query_search_type_filters_and_hits() {
        let dir = tempdir().expect("tempdir");
        let engine = start_synthetic_engine(dir.path(), "SynthPhone").await;

        let text_rec = engine
            .capture_local_text(
                "Quarterly roadmap notes for alpha release".into(),
                Some("<p>Quarterly <b>roadmap</b> notes</p>".into()),
                None,
                &probe("Notes"),
            )
            .await
            .expect("capture text")
            .expect("text record");

        let url_rec = engine
            .capture_local_text(
                "https://example.test/docs?utm_source=newsletter&page=2&fbclid=abc#intro".into(),
                None,
                None,
                &probe("Browser"),
            )
            .await
            .expect("capture url")
            .expect("url record");

        let color_rec = engine
            .capture_local_text("#8EA0FF".into(), None, None, &probe("DesignTool"))
            .await
            .expect("capture color")
            .expect("color record");

        let otp_rec = engine
            .capture_otp(OtpCaptureInput {
                raw_text: "Your ExampleCorp verification code is 482910".into(),
                title: Some("ExampleCorp".into()),
                sender: Some("ExampleCorp".into()),
                app_id: Some("org.example.mail".into()),
                app_name: Some("Mail".into()),
                channel: OtpChannel::Email,
                received_at_ms: now_unix_ms(),
            })
            .await
            .expect("capture otp")
            .expect("otp record");

        // Pin the text clip via shelf.clip.pin.
        let pin_resp = handle(
            Arc::clone(&engine),
            "clip.pin",
            json!({ "item_id": text_rec.id.to_string(), "pinned": true }),
        )
        .await
        .expect("clip.pin");
        assert!(pin_resp.is_object());
        assert_eq!(pin_resp["pinned"], true);
        assert_eq!(pin_resp["changed_count"], 1);
        assert_eq!(pin_resp["pinned_count"], 1);

        // Verify shelf.state returns local device tab, clip counts, and Spaces state.
        let state = handle(Arc::clone(&engine), "state", json!({}))
            .await
            .expect("shelf.state");
        assert!(state.is_object());
        let self_hex = engine.device_id().to_hex();
        assert_eq!(state["local_device_id"], self_hex);
        assert_eq!(state["pinned_count"], 1);
        assert_eq!(state["total_personal_clips"], 4);
        assert_eq!(state["devices"].as_array().unwrap().len(), 1);
        assert_eq!(state["devices"][0]["device_id"], self_hex);
        assert_eq!(state["devices"][0]["is_self"], true);
        assert_eq!(state["devices"][0]["online"], true);

        // Verify CD-14 active OTP auto-promotes to Slot 1 in chronological `all` tab.
        let all_q = handle(Arc::clone(&engine), "query", json!({ "tab": "all" }))
            .await
            .expect("shelf.query all");
        assert_eq!(all_q["tab"], "all");
        assert_eq!(all_q["tab_kind"], "all");
        assert_eq!(all_q["total_hits"], 4);
        assert_eq!(all_q["pinned_hits"], 1);
        assert_eq!(all_q["items"][0]["id"], otp_rec.id.to_string());
        assert!(all_q["items"][0]["space_id"].is_string());
        assert!(all_q["items"][0]["blob_cached"].is_boolean());
        assert!(all_q["items"][0]["blob_cached_locally"].is_boolean());

        // Verify `pinned` tab returns only pinned clips.
        let pinned_q = handle(Arc::clone(&engine), "query", json!({ "tab": "pinned" }))
            .await
            .expect("shelf.query pinned");
        assert_eq!(pinned_q["tab_kind"], "pinned");
        assert_eq!(pinned_q["items"].as_array().unwrap().len(), 1);
        assert_eq!(pinned_q["items"][0]["id"], text_rec.id.to_string());

        // Verify type_filter = "link", "color", "otp", "text".
        let link_q = handle(
            Arc::clone(&engine),
            "query",
            json!({ "type_filter": "link" }),
        )
        .await
        .expect("query link");
        assert_eq!(link_q["items"].as_array().unwrap().len(), 1);
        assert_eq!(link_q["items"][0]["id"], url_rec.id.to_string());

        let color_q = handle(
            Arc::clone(&engine),
            "query",
            json!({ "type_filter": "color" }),
        )
        .await
        .expect("query color");
        assert_eq!(color_q["items"].as_array().unwrap().len(), 1);
        assert_eq!(color_q["items"][0]["id"], color_rec.id.to_string());
        assert_eq!(color_q["items"][0]["color_info"]["hex"], "#8EA0FF");

        // Verify search query & @device query & shelf.hits.
        let search_q = handle(Arc::clone(&engine), "query", json!({ "query": "roadmap" }))
            .await
            .expect("query roadmap");
        assert_eq!(search_q["items"].as_array().unwrap().len(), 1);
        assert_eq!(search_q["total_hits"], 1);
        assert_eq!(search_q["device_hits"][0]["hit_count"], 1);

        let at_dev_q = handle(
            Arc::clone(&engine),
            "query",
            json!({ "query": "@synthphone" }),
        )
        .await
        .expect("query @device");
        assert_eq!(at_dev_q["items"].as_array().unwrap().len(), 4);

        let hits_resp = handle(
            Arc::clone(&engine),
            "hits",
            json!({ "query": "roadmap", "exclude_device_id": self_hex }),
        )
        .await
        .expect("shelf.hits excluded");
        assert_eq!(hits_resp["total_hits"], 0);
        assert_eq!(hits_resp["hits"].as_array().unwrap().len(), 0);

        engine.shutdown();
    }

    #[tokio::test]
    async fn tab_preferences_persist_across_restart_and_reset_cleanly() {
        let dir = tempdir().expect("tempdir");
        let dev_a = DeviceId([0xaa; 16]);
        let dev_b = DeviceId([0xbb; 16]);
        let dev_a_hex = dev_a.to_hex();
        let dev_b_hex = dev_b.to_hex();

        {
            let engine = start_synthetic_engine(dir.path(), "SynthDesk").await;

            let initial = handle(Arc::clone(&engine), "prefs.get", json!({}))
                .await
                .expect("initial prefs.get");
            assert_eq!(initial["default_tab"], "all");
            assert_eq!(initial["tab_order"].as_array().unwrap().len(), 0);
            assert_eq!(initial["hidden_device_ids"].as_array().unwrap().len(), 0);

            // Set single device pref (alias, color, pin, hide).
            let set_resp = handle(
                Arc::clone(&engine),
                "prefs.set_device",
                json!({
                    "device_id": dev_a_hex,
                    "local_alias": "Studio Tablet",
                    "color_slot": 3,
                    "is_pinned_tab": true,
                    "pin_order": 0
                }),
            )
            .await
            .expect("prefs.set_device");
            assert_eq!(set_resp["updated"], true);
            assert_eq!(set_resp["device_pref"]["local_alias"], "Studio Tablet");
            assert_eq!(set_resp["device_pref"]["color_slot"], 3);
            assert_eq!(set_resp["device_pref"]["is_pinned_tab"], true);

            // Omitting local_alias preserves it; explicit null clears color_slot.
            let patch_resp = handle(
                Arc::clone(&engine),
                "prefs.set_device",
                json!({
                    "device_id": dev_a_hex,
                    "color_slot": null
                }),
            )
            .await
            .expect("prefs.set_device clear color");
            assert_eq!(patch_resp["device_pref"]["local_alias"], "Studio Tablet");
            assert!(patch_resp["device_pref"]["color_slot"].is_null());

            // Bulk save default_tab, tab_order, and hidden_device_ids.
            let save_resp = handle(
                Arc::clone(&engine),
                "prefs.save",
                json!({
                    "default_tab": dev_a_hex,
                    "tab_order": [dev_b_hex, dev_a_hex],
                    "hidden_device_ids": [dev_b_hex]
                }),
            )
            .await
            .expect("prefs.save");
            assert_eq!(save_resp["saved"], true);
            assert_eq!(save_resp["prefs"]["default_tab"], dev_a_hex);
            assert_eq!(
                save_resp["prefs"]["tab_order"],
                json!([dev_b_hex, dev_a_hex])
            );
            assert_eq!(save_resp["prefs"]["hidden_device_ids"], json!([dev_b_hex]));

            engine.shutdown();
        }

        // Restart engine against same SQLCipher DB and confirm durability.
        let engine2 = start_synthetic_engine(dir.path(), "SynthDesk").await;
        let reloaded = handle(Arc::clone(&engine2), "prefs.get", json!({}))
            .await
            .expect("reloaded prefs.get");
        assert_eq!(reloaded["default_tab"], dev_a_hex);
        assert_eq!(reloaded["tab_order"], json!([dev_b_hex, dev_a_hex]));
        assert_eq!(reloaded["hidden_device_ids"], json!([dev_b_hex]));

        // Single-device reset of dev_a also reverts default_tab back to "all".
        let reset_a = handle(
            Arc::clone(&engine2),
            "prefs.reset",
            json!({ "device_id": dev_a_hex }),
        )
        .await
        .expect("prefs.reset single");
        assert_eq!(reset_a["reset"], true);
        assert_eq!(reset_a["prefs"]["default_tab"], "all");
        assert_eq!(reset_a["prefs"]["hidden_device_ids"], json!([dev_b_hex]));

        // Self-rename must clear any stale local_alias so display_name reflects the new Circle name.
        let self_hex = engine2.device_id().to_hex();
        let aliased_self = handle(
            Arc::clone(&engine2),
            "prefs.set_device",
            json!({ "device_id": self_hex, "local_alias": "Old Self Alias" }),
        )
        .await
        .expect("alias self");
        assert_eq!(aliased_self["device_pref"]["local_alias"], "Old Self Alias");

        let renamed_self = handle(
            Arc::clone(&engine2),
            "prefs.set_device",
            json!({
                "device_id": self_hex,
                "local_alias": "Primary SynthDesk",
                "rename_self": true
            }),
        )
        .await
        .expect("rename self");
        assert!(renamed_self["device_pref"]["local_alias"].is_null());

        let state_after_rename = handle(Arc::clone(&engine2), "state", json!({}))
            .await
            .expect("state after self rename");
        let self_tab = state_after_rename["devices"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["device_id"] == self_hex)
            .expect("self tab present");
        assert_eq!(self_tab["raw_device_name"], "Primary SynthDesk");
        assert_eq!(self_tab["display_name"], "Primary SynthDesk");
        assert!(self_tab["local_alias"].is_null());

        // Full reset clears everything cleanly.
        let reset_all = handle(Arc::clone(&engine2), "prefs.reset", json!({}))
            .await
            .expect("prefs.reset all");
        assert_eq!(reset_all["prefs"]["default_tab"], "all");
        assert_eq!(reset_all["prefs"]["tab_order"], json!([]));
        assert_eq!(reset_all["prefs"]["hidden_device_ids"], json!([]));
        assert_eq!(reset_all["prefs"]["device_prefs"], json!([]));

        engine2.shutdown();
    }

    #[tokio::test]
    async fn spaces_work_safe_locks_personal_clips_and_bridges_safely() {
        let dir = tempdir().expect("tempdir");
        let engine = start_synthetic_engine(dir.path(), "SynthDual").await;

        // Direct unit check: Work Safe strictly excludes Personal clips even when actively bridged.
        let now = now_unix_ms();
        assert!(clip_visible_in_work_safe(ItemSpaceInfo {
            space_id: SpaceId::Work,
            is_bridged: false,
            bridged_expires_at_ms: None,
        }));
        assert!(!clip_visible_in_work_safe(ItemSpaceInfo {
            space_id: SpaceId::Personal,
            is_bridged: false,
            bridged_expires_at_ms: None,
        }));
        assert!(!clip_visible_in_work_safe(ItemSpaceInfo {
            space_id: SpaceId::Personal,
            is_bridged: true,
            bridged_expires_at_ms: Some(now + 900_000),
        }));

        // Enable Spaces in Personal scope and capture a Personal text clip + Personal OTP.
        let s1 = handle(
            Arc::clone(&engine),
            "spaces.set",
            json!({ "enabled": true, "active_scope": "personal" }),
        )
        .await
        .expect("enable spaces personal");
        assert_eq!(s1["enabled"], true);
        assert_eq!(s1["active_scope"], "personal");
        assert_eq!(s1["work_safe"], false);

        let personal_clip = engine
            .capture_local_text("Personal grocery list".into(), None, None, &probe("Notes"))
            .await
            .expect("capture personal")
            .expect("personal rec");

        let personal_otp = engine
            .capture_otp(OtpCaptureInput {
                raw_text: "Personal bank verification code 619420".into(),
                title: Some("PersonalBank".into()),
                sender: Some("PersonalBank".into()),
                app_id: Some("org.example.mail".into()),
                app_name: Some("Mail".into()),
                channel: OtpChannel::Email,
                received_at_ms: now_unix_ms(),
            })
            .await
            .expect("capture personal otp")
            .expect("personal otp rec");

        // Switch to Work scope and capture a Work clip.
        let _ = handle(
            Arc::clone(&engine),
            "spaces.set",
            json!({ "active_scope": "work" }),
        )
        .await
        .expect("switch work");

        let work_clip = engine
            .capture_local_text(
                "Work sprint architecture review".into(),
                None,
                None,
                &probe("Code"),
            )
            .await
            .expect("capture work")
            .expect("work rec");

        // Queries, hits, and state must stay clamped to active Work scope even when caller
        // requests a broader `space_scope` ("both" or "personal").
        for broad in ["both", "personal"] {
            let clamped_q = handle(
                Arc::clone(&engine),
                "query",
                json!({ "space_scope": broad }),
            )
            .await
            .expect("clamped work query");
            assert_eq!(clamped_q["effective_space"], "work");
            assert_eq!(clamped_q["items"].as_array().unwrap().len(), 1);
            assert_eq!(clamped_q["items"][0]["id"], work_clip.id.to_string());
            assert_eq!(clamped_q["active_otps"].as_array().unwrap().len(), 0);
            assert_eq!(clamped_q["total_hits"], 1);
            assert_eq!(clamped_q["tab_hits"], 1);

            let clamped_h = handle(Arc::clone(&engine), "hits", json!({ "space_scope": broad }))
                .await
                .expect("clamped work hits");
            assert_eq!(clamped_h["effective_space"], "work");
            assert_eq!(clamped_h["total_hits"], 1);

            let clamped_s = handle(
                Arc::clone(&engine),
                "state",
                json!({ "space_scope": broad }),
            )
            .await
            .expect("clamped work state");
            assert_eq!(clamped_s["effective_space"], "work");
            assert_eq!(clamped_s["total_personal_clips"], 1);
            assert_eq!(clamped_s["devices"][0]["total_clips"], 1);
            assert_eq!(clamped_s["devices"][0]["has_active_otp"], false);
        }

        // Acting on out-of-scope Personal clip while active_scope == "work" must fail.
        assert!(handle(
            Arc::clone(&engine),
            "clip.copy",
            json!({ "item_id": personal_clip.id.to_string() }),
        )
        .await
        .is_err());
        assert!(handle(
            Arc::clone(&engine),
            "clip.pin",
            json!({ "item_id": personal_clip.id.to_string(), "pinned": true }),
        )
        .await
        .is_err());

        // Engage Work Safe: Personal clip is hidden & locked against copy/mutation.
        let ws = handle(
            Arc::clone(&engine),
            "spaces.set",
            json!({ "work_safe": true }),
        )
        .await
        .expect("enable work_safe");
        assert_eq!(ws["work_safe"], true);
        assert_eq!(ws["effective_scope"], "work");
        assert_eq!(ws["personal_locked"], true);

        let work_q = handle(
            Arc::clone(&engine),
            "query",
            json!({ "space_scope": "personal" }),
        )
        .await
        .expect("query clamped to work");
        assert_eq!(work_q["effective_space"], "work");
        assert_eq!(work_q["items"].as_array().unwrap().len(), 1);
        assert_eq!(work_q["items"][0]["id"], work_clip.id.to_string());

        // Trying to switch scope while work_safe remains true must error.
        let switch_err = handle(
            Arc::clone(&engine),
            "spaces.set",
            json!({ "active_scope": "personal" }),
        )
        .await
        .expect_err("must reject scope switch under work_safe");
        assert!(switch_err.to_ascii_lowercase().contains("work-safe"));

        // Trying to copy personal clip or move work clip to personal under work_safe must error.
        assert!(handle(
            Arc::clone(&engine),
            "clip.copy",
            json!({ "item_id": personal_clip.id.to_string() }),
        )
        .await
        .is_err());

        assert!(handle(
            Arc::clone(&engine),
            "clip.action",
            json!({
                "action": "move_space",
                "item_id": work_clip.id.to_string(),
                "space_id": "personal"
            }),
        )
        .await
        .is_err());

        // Atomic disable work_safe + switch to personal in one call succeeds.
        let unlocked = handle(
            Arc::clone(&engine),
            "spaces.set",
            json!({ "work_safe": false, "active_scope": "personal" }),
        )
        .await
        .expect("atomic unlock + switch");
        assert_eq!(unlocked["work_safe"], false);
        assert_eq!(unlocked["active_scope"], "personal");

        // While active_scope == "personal", requesting "work" or "both" stays clamped to "personal".
        for broad in ["work", "both"] {
            let clamped_personal = handle(
                Arc::clone(&engine),
                "query",
                json!({ "space_scope": broad }),
            )
            .await
            .expect("clamped personal query");
            assert_eq!(clamped_personal["effective_space"], "personal");
            assert_eq!(clamped_personal["items"].as_array().unwrap().len(), 2);
            assert!(clamped_personal["items"]
                .as_array()
                .unwrap()
                .iter()
                .all(|item| item["id"] != work_clip.id.to_string()));
        }

        // Bridge both the Personal clip and Personal OTP into Work for 15 minutes.
        let bridged = handle(
            Arc::clone(&engine),
            "clip.action",
            json!({
                "action": "bridge_space",
                "item_id": personal_clip.id.to_string(),
                "space_id": "work",
                "ttl_secs": 900
            }),
        )
        .await
        .expect("bridge_space clip");
        assert_eq!(bridged["ok"], true);
        assert!(bridged["expires_at_ms"].as_u64().unwrap_or(0) > 0);
        assert_eq!(bridged["item"]["is_bridged"], true);

        let bridged_otp = handle(
            Arc::clone(&engine),
            "clip.action",
            json!({
                "action": "bridge_space",
                "item_id": personal_otp.id.to_string(),
                "space_id": "work",
                "ttl_secs": 900
            }),
        )
        .await
        .expect("bridge_space otp");
        assert_eq!(bridged_otp["ok"], true);

        // Switch to Work scope (NOT Work Safe): unexpired Personal->Work bridges ARE visible & usable.
        let _ = handle(
            Arc::clone(&engine),
            "spaces.set",
            json!({ "active_scope": "work" }),
        )
        .await
        .expect("switch to work");

        let pin_bridged = handle(
            Arc::clone(&engine),
            "clip.pin",
            json!({ "item_id": personal_clip.id.to_string(), "pinned": true }),
        )
        .await
        .expect("pin bridged clip when work_safe is off");
        assert_eq!(pin_bridged["pinned_count"], 1);

        let copy_bridged = handle(
            Arc::clone(&engine),
            "clip.copy",
            json!({ "item_id": personal_clip.id.to_string() }),
        )
        .await
        .expect("copy bridged clip when work_safe is off");
        assert_eq!(copy_bridged["text"], "Personal grocery list");

        let work_with_bridge = handle(Arc::clone(&engine), "query", json!({}))
            .await
            .expect("query work with active bridges");
        assert_eq!(work_with_bridge["effective_space"], "work");
        assert_eq!(work_with_bridge["items"].as_array().unwrap().len(), 3);
        assert_eq!(work_with_bridge["active_otps"].as_array().unwrap().len(), 1);
        assert_eq!(work_with_bridge["total_hits"], 3);
        assert_eq!(work_with_bridge["tab_hits"], 3);
        assert_eq!(work_with_bridge["pinned_hits"], 1);

        let hits_with_bridge = handle(Arc::clone(&engine), "hits", json!({}))
            .await
            .expect("hits work with active bridges");
        assert_eq!(hits_with_bridge["total_hits"], 3);
        assert_eq!(hits_with_bridge["pinned_hits"], 1);

        let state_with_bridge = handle(Arc::clone(&engine), "state", json!({}))
            .await
            .expect("state work with active bridges");
        assert_eq!(state_with_bridge["total_personal_clips"], 3);
        assert_eq!(state_with_bridge["pinned_count"], 1);
        assert_eq!(state_with_bridge["devices"][0]["total_clips"], 3);
        assert_eq!(state_with_bridge["devices"][0]["has_active_otp"], true);

        // Re-engage Work Safe while bridges are STILL unexpired:
        // Work Safe MUST strictly exclude Personal bridges everywhere!
        let _ = handle(
            Arc::clone(&engine),
            "spaces.set",
            json!({ "work_safe": true }),
        )
        .await
        .expect("re-enable work_safe");

        let ws_q = handle(Arc::clone(&engine), "query", json!({}))
            .await
            .expect("work_safe query excludes bridges");
        assert_eq!(ws_q["effective_space"], "work");
        assert_eq!(ws_q["items"].as_array().unwrap().len(), 1);
        assert_eq!(ws_q["items"][0]["id"], work_clip.id.to_string());
        assert_eq!(ws_q["active_otps"].as_array().unwrap().len(), 0);
        assert_eq!(ws_q["total_hits"], 1);
        assert_eq!(ws_q["tab_hits"], 1);
        assert_eq!(ws_q["pinned_hits"], 0);
        assert_eq!(ws_q["device_hits"].as_array().unwrap().len(), 1);
        assert_eq!(ws_q["device_hits"][0]["hit_count"], 1);

        let ws_hits = handle(Arc::clone(&engine), "hits", json!({}))
            .await
            .expect("work_safe hits excludes bridges");
        assert_eq!(ws_hits["total_hits"], 1);
        assert_eq!(ws_hits["pinned_hits"], 0);
        assert_eq!(ws_hits["hits"][0]["hit_count"], 1);

        let ws_state = handle(Arc::clone(&engine), "state", json!({}))
            .await
            .expect("work_safe state excludes bridges");
        assert_eq!(ws_state["total_personal_clips"], 1);
        assert_eq!(ws_state["pinned_count"], 0);
        assert_eq!(ws_state["devices"][0]["total_clips"], 1);
        assert_eq!(ws_state["devices"][0]["has_active_otp"], false);

        // Copy, pin, and all clip actions on bridged Personal clips are strictly rejected under Work Safe.
        assert!(handle(
            Arc::clone(&engine),
            "clip.copy",
            json!({ "item_id": personal_clip.id.to_string() }),
        )
        .await
        .is_err());
        assert!(handle(
            Arc::clone(&engine),
            "clip.pin",
            json!({ "item_id": personal_clip.id.to_string(), "pinned": false }),
        )
        .await
        .is_err());
        for action_payload in [
            json!({ "action": "set_tags", "item_id": personal_clip.id.to_string(), "tags": ["nope"] }),
            json!({ "action": "edit_text", "item_id": personal_clip.id.to_string(), "text": "blocked" }),
            json!({ "action": "delete", "item_id": personal_clip.id.to_string(), "local_only": true }),
            json!({ "action": "restore", "item_id": personal_clip.id.to_string() }),
            json!({ "action": "move_space", "item_id": personal_clip.id.to_string(), "space_id": "work" }),
            json!({ "action": "burn_otp", "item_id": personal_otp.id.to_string() }),
        ] {
            assert!(
                handle(Arc::clone(&engine), "clip.action", action_payload)
                    .await
                    .is_err(),
                "Work Safe must reject action on bridged Personal clip"
            );
        }

        // When active_scope == "both" (work_safe == false), caller may narrow to "personal" or "work".
        let _ = handle(
            Arc::clone(&engine),
            "spaces.set",
            json!({ "work_safe": false, "active_scope": "both" }),
        )
        .await
        .expect("switch to both");

        let both_q = handle(Arc::clone(&engine), "query", json!({}))
            .await
            .expect("query both");
        assert_eq!(both_q["effective_space"], "both");
        assert_eq!(both_q["items"].as_array().unwrap().len(), 3);

        let narrow_personal = handle(
            Arc::clone(&engine),
            "query",
            json!({ "space_scope": "personal" }),
        )
        .await
        .expect("narrow to personal from both");
        assert_eq!(narrow_personal["effective_space"], "personal");
        assert_eq!(narrow_personal["items"].as_array().unwrap().len(), 2);

        // Moving a clip out of current space returns item: null instead of exposing an out-of-space clip.
        let _ = handle(
            Arc::clone(&engine),
            "spaces.set",
            json!({ "active_scope": "personal" }),
        )
        .await
        .expect("switch back to personal");
        let moved_out = handle(
            Arc::clone(&engine),
            "clip.action",
            json!({
                "action": "move_space",
                "item_id": personal_clip.id.to_string(),
                "space_id": "work"
            }),
        )
        .await
        .expect("move personal clip out to work");
        assert_eq!(moved_out["ok"], true);
        assert_eq!(moved_out["affected_count"], 1);
        assert!(moved_out["item"].is_null());

        engine.shutdown();
    }

    #[tokio::test]
    async fn deleted_tombstoned_and_expired_clips_excluded_and_rejected() {
        let dir = tempdir().expect("tempdir");
        let engine = start_synthetic_engine(dir.path(), "SynthVisibility").await;

        let live_clip = engine
            .capture_local_text(
                "Visible synthetic live note".into(),
                None,
                None,
                &probe("Notes"),
            )
            .await
            .expect("capture live")
            .expect("live rec");

        let synced_deleted_clip = engine
            .capture_local_text(
                "Synced deleted synthetic secret".into(),
                None,
                None,
                &probe("Notes"),
            )
            .await
            .expect("capture synced deleted")
            .expect("synced deleted rec");

        let local_tombstoned_clip = engine
            .capture_local_text(
                "Local tombstoned synthetic note".into(),
                None,
                None,
                &probe("Notes"),
            )
            .await
            .expect("capture local tombstone")
            .expect("local tombstoned rec");

        // Pin all three before deleting two of them so pinned counts are also verified.
        let _ = handle(
            Arc::clone(&engine),
            "clip.pin",
            json!({
                "item_ids": [
                    live_clip.id.to_string(),
                    synced_deleted_clip.id.to_string(),
                    local_tombstoned_clip.id.to_string()
                ],
                "pinned": true
            }),
        )
        .await
        .expect("batch pin");

        // Synced delete + local-only tombstone delete.
        let _ = handle(
            Arc::clone(&engine),
            "clip.action",
            json!({
                "action": "delete",
                "item_id": synced_deleted_clip.id.to_string(),
                "local_only": false
            }),
        )
        .await
        .expect("synced delete");

        let _ = handle(
            Arc::clone(&engine),
            "clip.action",
            json!({
                "action": "delete",
                "item_id": local_tombstoned_clip.id.to_string(),
                "local_only": true
            }),
        )
        .await
        .expect("local tombstone delete");

        // Insert synthetic already-expired pinned text clip and expired OTP directly into storage.
        let past_ms = now_unix_ms().saturating_sub(60_000);
        let expired_hlc = HlcTimestamp::new(past_ms, 0, engine.device_id());
        let expired_text_bytes = b"Expired synthetic ephemeral note".to_vec();
        let expired_text_rec = PasteRecord {
            id: Uuid::now_v7(),
            origin_device_id: engine.device_id(),
            created_hlc: expired_hlc,
            updated_hlc: expired_hlc,
            primary_type: PasteType::Text,
            content_hash: [0x91; 32],
            representations: vec![PasteRepresentation {
                rep_type: PasteType::Text,
                mime_type: "text/plain".into(),
                inline_data: Some(expired_text_bytes.clone()),
                blob_ref: None,
                size_bytes: expired_text_bytes.len() as u64,
            }],
            source_app_id: Some("org.example.notes".into()),
            source_app_name: Some("Notes".into()),
            is_code_snippet: false,
            code_language: None,
            color_info: None,
            is_pinned: true,
            is_deleted: false,
            tags: vec!["ephemeral".into()],
            ocr_text: None,
            url_title: None,
            total_size_bytes: expired_text_bytes.len() as u64,
            expires_at_ms: Some(past_ms),
            relay_seen: vec![engine.device_id()],
            otp_info: None,
        };
        engine
            .storage()
            .insert_or_merge_paste(&expired_text_rec, &[], true)
            .expect("insert expired text");

        let expired_otp_hlc = HlcTimestamp::new(past_ms, 1, engine.device_id());
        let expired_otp_bytes = b"551209".to_vec();
        let expired_otp_rec = PasteRecord {
            id: Uuid::now_v7(),
            origin_device_id: engine.device_id(),
            created_hlc: expired_otp_hlc,
            updated_hlc: expired_otp_hlc,
            primary_type: PasteType::Text,
            content_hash: [0x92; 32],
            representations: vec![PasteRepresentation {
                rep_type: PasteType::Text,
                mime_type: "text/plain".into(),
                inline_data: Some(expired_otp_bytes.clone()),
                blob_ref: None,
                size_bytes: expired_otp_bytes.len() as u64,
            }],
            source_app_id: Some("org.example.mail".into()),
            source_app_name: Some("Mail".into()),
            is_code_snippet: false,
            code_language: None,
            color_info: None,
            is_pinned: false,
            is_deleted: false,
            tags: Vec::new(),
            ocr_text: None,
            url_title: None,
            total_size_bytes: expired_otp_bytes.len() as u64,
            expires_at_ms: Some(past_ms),
            relay_seen: vec![engine.device_id()],
            otp_info: Some(OtpInfo {
                code: "551209".into(),
                normalized_code: "551209".into(),
                service_name: Some("ExpiredSvc".into()),
                domain_hint: None,
                channel: OtpChannel::Email,
                sender_label: Some("ExpiredSvc".into()),
                confidence: 95,
                consumed_at_ms: None,
            }),
        };
        engine
            .storage()
            .insert_or_merge_paste(&expired_otp_rec, &[], true)
            .expect("insert expired otp");

        // shelf.query excludes deleted, locally tombstoned, and expired clips from items, active_otps, and hit counts.
        let q = handle(Arc::clone(&engine), "query", json!({ "tab": "all" }))
            .await
            .expect("query all");
        assert_eq!(q["items"].as_array().unwrap().len(), 1);
        assert_eq!(q["items"][0]["id"], live_clip.id.to_string());
        assert_eq!(q["active_otps"].as_array().unwrap().len(), 0);
        assert_eq!(q["total_hits"], 1);
        assert_eq!(q["tab_hits"], 1);
        assert_eq!(q["pinned_hits"], 1);
        assert_eq!(q["device_hits"].as_array().unwrap().len(), 1);
        assert_eq!(q["device_hits"][0]["hit_count"], 1);

        // Searching specifically for hidden clip text returns 0 items and 0 hits.
        for hidden_term in ["secret", "tombstoned", "ephemeral", "551209"] {
            let hidden_q = handle(
                Arc::clone(&engine),
                "query",
                json!({ "query": hidden_term }),
            )
            .await
            .expect("query hidden term");
            assert_eq!(hidden_q["items"].as_array().unwrap().len(), 0);
            assert_eq!(hidden_q["total_hits"], 0);
            assert_eq!(hidden_q["tab_hits"], 0);
        }

        // shelf.hits strictly matches visible clips.
        let h = handle(Arc::clone(&engine), "hits", json!({}))
            .await
            .expect("shelf.hits");
        assert_eq!(h["total_hits"], 1);
        assert_eq!(h["pinned_hits"], 1);
        assert_eq!(h["hits"].as_array().unwrap().len(), 1);
        assert_eq!(h["hits"][0]["hit_count"], 1);

        // shelf.state strictly matches visible clips.
        let st = handle(Arc::clone(&engine), "state", json!({}))
            .await
            .expect("shelf.state");
        assert_eq!(st["total_personal_clips"], 1);
        assert_eq!(st["pinned_count"], 1);
        assert_eq!(st["devices"][0]["total_clips"], 1);
        assert_eq!(st["devices"][0]["clips_24h"], 1);
        assert_eq!(st["devices"][0]["has_active_otp"], false);

        // clip.copy, clip.pin, and all non-restore clip.action ops reject hidden/expired clips.
        for hidden_id in [
            synced_deleted_clip.id,
            local_tombstoned_clip.id,
            expired_text_rec.id,
            expired_otp_rec.id,
        ] {
            let id_str = hidden_id.to_string();
            assert!(handle(
                Arc::clone(&engine),
                "clip.copy",
                json!({ "item_id": id_str }),
            )
            .await
            .is_err());
            assert!(handle(
                Arc::clone(&engine),
                "clip.pin",
                json!({ "item_id": id_str, "pinned": false }),
            )
            .await
            .is_err());
            for action_payload in [
                json!({ "action": "delete", "item_id": id_str, "local_only": true }),
                json!({ "action": "keep_offline", "item_id": id_str }),
                json!({ "action": "sync_to_peer", "item_id": id_str, "peer_device_id": DeviceId([0x77; 16]).to_hex() }),
                json!({ "action": "set_tags", "item_id": id_str, "tags": ["tag"] }),
                json!({ "action": "edit_text", "item_id": id_str, "text": "edited" }),
                json!({ "action": "move_space", "item_id": id_str, "space_id": "work" }),
                json!({ "action": "bridge_space", "item_id": id_str, "space_id": "work" }),
                json!({ "action": "burn_otp", "item_id": id_str }),
                json!({ "action": "dismiss_otp", "item_id": id_str }),
            ] {
                assert!(
                    handle(Arc::clone(&engine), "clip.action", action_payload)
                        .await
                        .is_err(),
                    "non-visible clip {hidden_id} must be rejected"
                );
            }
        }

        // Restoring a deleted Personal clip while in Work scope is rejected before restore.
        let _ = handle(
            Arc::clone(&engine),
            "spaces.set",
            json!({ "enabled": true, "active_scope": "work" }),
        )
        .await
        .expect("switch to work");
        assert!(handle(
            Arc::clone(&engine),
            "clip.action",
            json!({
                "action": "restore",
                "item_id": local_tombstoned_clip.id.to_string()
            }),
        )
        .await
        .is_err());

        // Switching back to Personal allows restoring the locally tombstoned Personal clip and renders it.
        let _ = handle(
            Arc::clone(&engine),
            "spaces.set",
            json!({ "active_scope": "personal" }),
        )
        .await
        .expect("switch to personal");
        let restored = handle(
            Arc::clone(&engine),
            "clip.action",
            json!({
                "action": "restore",
                "item_id": local_tombstoned_clip.id.to_string()
            }),
        )
        .await
        .expect("restore in matching space");
        assert_eq!(restored["affected_count"], 1);
        assert_eq!(restored["item"]["id"], local_tombstoned_clip.id.to_string());

        let after_restore = handle(Arc::clone(&engine), "state", json!({}))
            .await
            .expect("state after restore");
        assert_eq!(after_restore["total_personal_clips"], 2);
        assert_eq!(after_restore["pinned_count"], 2);

        engine.shutdown();
    }

    #[tokio::test]
    async fn copy_modes_and_clip_actions_work_end_to_end() {
        let dir = tempdir().expect("tempdir");
        let engine = start_synthetic_engine(dir.path(), "SynthActions").await;

        let url_rec = engine
            .capture_local_text(
                "https://example.test/item?utm_medium=email&id=42&gclid=xyz#top".into(),
                None,
                None,
                &probe("Browser"),
            )
            .await
            .expect("capture url")
            .expect("url rec");

        let clean_copy = handle(
            Arc::clone(&engine),
            "clip.copy",
            json!({ "item_id": url_rec.id.to_string(), "mode": "clean_url" }),
        )
        .await
        .expect("copy clean_url");
        assert_eq!(clean_copy["text"], "https://example.test/item?id=42#top");

        let json_rec = engine
            .capture_local_text(r#"{"b":2,"a":1}"#.into(), None, None, &probe("Editor"))
            .await
            .expect("capture json")
            .expect("json rec");

        let pretty = handle(
            Arc::clone(&engine),
            "clip.copy",
            json!({ "item_id": json_rec.id.to_string(), "mode": "json_pretty" }),
        )
        .await
        .expect("copy json_pretty");
        assert!(pretty["text"].as_str().unwrap().contains('\n'));

        let color_rec = engine
            .capture_local_text("#8EA0FF".into(), None, None, &probe("ColorPicker"))
            .await
            .expect("capture color")
            .expect("color rec");
        let rgb = handle(
            Arc::clone(&engine),
            "clip.copy",
            json!({ "item_id": color_rec.id.to_string(), "mode": "color_rgb" }),
        )
        .await
        .expect("copy color_rgb");
        assert_eq!(rgb["text"], "rgb(142, 160, 255)");

        // Tags, edit, delete, and restore.
        let tagged = handle(
            Arc::clone(&engine),
            "clip.action",
            json!({
                "action": "set_tags",
                "item_id": json_rec.id.to_string(),
                "tags": ["alpha", " beta ", "alpha"]
            }),
        )
        .await
        .expect("set_tags");
        assert_eq!(tagged["item"]["tags"], json!(["alpha", "beta"]));

        let edited = handle(
            Arc::clone(&engine),
            "clip.action",
            json!({
                "action": "edit_text",
                "item_id": json_rec.id.to_string(),
                "text": "updated synthetic text"
            }),
        )
        .await
        .expect("edit_text");
        assert_eq!(edited["item"]["preview_text"], "updated synthetic text");

        let deleted = handle(
            Arc::clone(&engine),
            "clip.action",
            json!({
                "action": "delete",
                "item_id": json_rec.id.to_string(),
                "local_only": true
            }),
        )
        .await
        .expect("delete");
        assert_eq!(deleted["affected_count"], 1);

        let restored = handle(
            Arc::clone(&engine),
            "clip.action",
            json!({
                "action": "restore",
                "item_id": json_rec.id.to_string()
            }),
        )
        .await
        .expect("restore");
        assert_eq!(restored["affected_count"], 1);
        assert_eq!(restored["item"]["id"], json_rec.id.to_string());

        // Burn OTP through clip.copy(burn_otp=true).
        let otp_rec = engine
            .capture_otp(OtpCaptureInput {
                raw_text: "Login code: 739104".into(),
                title: Some("ExampleAuth".into()),
                sender: Some("ExampleAuth".into()),
                app_id: None,
                app_name: Some("SMS".into()),
                channel: OtpChannel::Sms,
                received_at_ms: now_unix_ms(),
            })
            .await
            .expect("capture otp")
            .expect("otp");

        let burned = handle(
            Arc::clone(&engine),
            "clip.copy",
            json!({ "item_id": otp_rec.id.to_string(), "burn_otp": true }),
        )
        .await
        .expect("copy burn otp");
        assert_eq!(burned["text"], "739104");
        assert_eq!(burned["sensitive"], true);
        assert_eq!(burned["burned"], true);
        assert!(burned["item"].is_null());

        engine.shutdown();
    }

    #[tokio::test]
    async fn team_inbox_quarantine_sender_device_id_and_work_safe_promotion() {
        let dir = tempdir().expect("tempdir");
        let engine = start_synthetic_engine(dir.path(), "SynthTeamHost").await;

        let circle = engine
            .create_team_circle(CreateTeamCircleParams {
                name: "Design Ops".into(),
                monogram: Some("DO".into()),
                ttl_mode: TeamTtlMode::EphemeralSession,
                join_policy: TeamJoinPolicy::CodeAndNearby,
                lan_only: true,
                allow_mesh_vpn: false,
                stealth_mdns: false,
            })
            .expect("create team circle");

        let sender_user_id = UserId([0x44; 16]);
        let sender_dev_id = DeviceId([0x55; 16]);
        let dispatch_id = DispatchId::new();
        let team_item_id = Uuid::now_v7();
        let now = now_unix_ms();

        engine
            .storage()
            .insert_team_dispatch(&TeamDispatchRow {
                dispatch_id,
                batch_id: None,
                team_circle_id: circle.team_circle_id,
                direction: TeamDispatchDirection::Incoming,
                sender_user_id,
                sender_user_name: "Jordan".into(),
                sender_device_id: sender_dev_id,
                sender_device_name: "Jordan Studio".into(),
                recipient_user_id: engine.user_identity().user_id,
                recipient_user_name: engine.user_identity().display_name,
                recipient_device_id: engine.device_id(),
                recipient_device_name: "SynthTeamHost".into(),
                status: TeamDispatchStatus::AcceptedVerified,
                note: Some("Spec link".into()),
                total_items: 1,
                accepted_items: 1,
                total_bytes: 28,
                transferred_bytes: 28,
                aggregate_blake3: None,
                error_reason: None,
                expires_at_ms: Some(now + 3_600_000),
                created_at_ms: now,
                updated_at_ms: now,
            })
            .expect("insert dispatch");

        let payload_bytes = b"Synthetic team handoff notes".to_vec();
        engine
            .storage()
            .insert_team_inbox_item(
                &TeamInboxItemRow {
                    team_item_id,
                    dispatch_id,
                    team_circle_id: circle.team_circle_id,
                    sender_user_id,
                    sender_user_name: "Jordan".into(),
                    sender_device_name: "Jordan Studio".into(),
                    primary_type: PasteType::Text,
                    title_preview: "Synthetic team handoff notes".into(),
                    content_hash: [0x22; 32],
                    total_size_bytes: payload_bytes.len() as u64,
                    marked_sensitive: false,
                    is_read: false,
                    is_dismissed: false,
                    promoted_paste_id: None,
                    saved_file_dir: None,
                    expires_at_ms: Some(now + 3_600_000),
                    received_at_ms: now,
                    payload: TeamItemPayload {
                        item_index: 0,
                        team_item_id,
                        primary_type: PasteType::Text,
                        content_hash: [0x22; 32],
                        representations: vec![PasteRepresentation {
                            rep_type: PasteType::Text,
                            mime_type: "text/plain".into(),
                            inline_data: Some(payload_bytes),
                            blob_ref: None,
                            size_bytes: 28,
                        }],
                        is_code_snippet: false,
                        code_language: None,
                        color_info: None,
                        ocr_text: None,
                        total_size_bytes: 28,
                    },
                },
                "Design Ops",
            )
            .expect("insert team inbox item");

        // Querying Team tab returns the isolated item with exact sender_device_id hex.
        let team_q = handle(Arc::clone(&engine), "query", json!({ "tab": "team" }))
            .await
            .expect("query team");
        assert_eq!(team_q["tab_kind"], "team");
        assert_eq!(team_q["team_items"].as_array().unwrap().len(), 1);
        assert_eq!(
            team_q["team_items"][0]["sender_device_id"],
            sender_dev_id.to_hex()
        );

        // Copying a team item never promotes it into Personal clips.
        let copy_team = handle(
            Arc::clone(&engine),
            "clip.copy",
            json!({ "team_item_id": team_item_id.to_string() }),
        )
        .await
        .expect("copy team item");
        assert_eq!(copy_team["text"], "Synthetic team handoff notes");
        assert_eq!(copy_team["promoted"], false);

        // Under Work Safe, promoting to "personal" is rejected; omitting space promotes into "work".
        let _ = handle(
            Arc::clone(&engine),
            "spaces.set",
            json!({ "work_safe": true }),
        )
        .await
        .expect("enable work_safe");

        assert!(handle(
            Arc::clone(&engine),
            "clip.action",
            json!({
                "action": "promote_team_item",
                "team_item_id": team_item_id.to_string(),
                "space_id": "personal"
            }),
        )
        .await
        .is_err());

        let promoted = handle(
            Arc::clone(&engine),
            "clip.action",
            json!({
                "action": "promote_team_item",
                "team_item_id": team_item_id.to_string()
            }),
        )
        .await
        .expect("promote team item to work");
        assert!(promoted["promoted_paste_id"].is_string());
        assert_eq!(promoted["item"]["space_id"], "work");

        let marked = handle(
            Arc::clone(&engine),
            "clip.action",
            json!({
                "action": "mark_team_read",
                "team_item_id": team_item_id.to_string()
            }),
        )
        .await
        .expect("mark_team_read");
        assert_eq!(marked["affected_count"], 1);

        let dismissed = handle(
            Arc::clone(&engine),
            "clip.action",
            json!({
                "action": "dismiss_team_item",
                "team_item_id": team_item_id.to_string()
            }),
        )
        .await
        .expect("dismiss_team_item");
        assert_eq!(dismissed["affected_count"], 1);

        engine.shutdown();
    }

    #[tokio::test]
    async fn error_handling_for_unknown_ops_and_invalid_inputs() {
        let dir = tempdir().expect("tempdir");
        let engine = start_synthetic_engine(dir.path(), "SynthErrors").await;

        assert!(handle(Arc::clone(&engine), "does_not_exist", json!({}))
            .await
            .is_err());
        assert!(handle(
            Arc::clone(&engine),
            "prefs.set_device",
            json!({ "device_id": "not-hex", "color_slot": 0 }),
        )
        .await
        .is_err());
        assert!(handle(
            Arc::clone(&engine),
            "prefs.set_device",
            json!({ "device_id": DeviceId([1; 16]).to_hex(), "color_slot": 9 }),
        )
        .await
        .is_err());
        assert!(
            handle(Arc::clone(&engine), "query", json!({ "tab": "bad-tab" }),)
                .await
                .is_err()
        );

        engine.shutdown();
    }

    #[test]
    fn strip_tracking_params_and_color_formatting_match_desktop() {
        assert_eq!(
            strip_tracking_params(
                "https://example.test/p?utm_source=x&ref=keep&fbclid=1&UTM_CAMPAIGN=y#sec"
            ),
            "https://example.test/p?ref=keep#sec"
        );
        assert_eq!(
            strip_tracking_params("https://example.test/p?utm_source=only"),
            "https://example.test/p"
        );
        assert_eq!(strip_tracking_params("not-a-url"), "not-a-url");

        let c = ColorInfo {
            r: 142,
            g: 160,
            b: 255,
            a: 255,
            hex: "#8ea0ff".into(),
        };
        assert_eq!(format_color_mode(&c, "color_hex"), "#8EA0FF");
        assert_eq!(format_color_mode(&c, "color_rgb"), "rgb(142, 160, 255)");
        assert_eq!(
            format_color_mode(&c, "color_css"),
            "--color-8ea0ff: #8EA0FF;"
        );
        assert!(format_color_mode(&c, "color_oklch").starts_with("oklch("));
    }
}
