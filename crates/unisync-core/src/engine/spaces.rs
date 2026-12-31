//! UniSync Spaces & Quick Shelf Device Tabs runtime integration (`CD-10`, `CD-13`, `CD-16`–`CD-19`).

use super::*;
use crate::spaces::{
    can_sync_space_to_peer, create_bridged_envelope, resolve_capture_space,
    should_sync_record_to_peer, CaptureContext, SpaceRoutingDecision, SpaceRoutingRule,
    DEFAULT_BRIDGE_TTL_MS,
};
use crate::storage::{
    compare_paste_records, filter_allows_cd14_otp_promotion, finalize_history_page,
    fts_prefix_query, DeviceActivityRow, DeviceDirectoryEntry, DeviceTabPref, HistoryCursor,
    HistoryPage, ShelfSearchFilter, SortOrder,
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::AtomicU64;
use unisync_protocol::{
    BridgedItemEnvelope, DeviceId, PasteMutation, PasteRecord, PasteType, PlatformKind, SpaceId,
    SpaceRole, SPACE_MASK_DUAL, SPACE_MASK_PERSONAL, SPACE_MASK_WORK,
};
use uuid::Uuid;

const SPACES_STATE_KV_KEY: &str = "spaces_state_v1";
const BRIDGED_GRANTS_KV_KEY: &str = "spaces_bridged_grants_v1";

/// Active UI / query filter scope for UniSync Spaces (`"personal" | "work" | "both"`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpaceScope {
    Personal,
    Work,
    #[default]
    Both,
}

impl SpaceScope {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Personal => "personal",
            Self::Work => "work",
            Self::Both => "both",
        }
    }

    pub fn from_str_loose(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "personal" | "home" | "private" => Some(Self::Personal),
            "work" | "office" | "corp" => Some(Self::Work),
            "both" | "all" | "dual" => Some(Self::Both),
            _ => None,
        }
    }

    pub fn to_space_id(self) -> Option<SpaceId> {
        match self {
            Self::Personal => Some(SpaceId::Personal),
            Self::Work => Some(SpaceId::Work),
            Self::Both => None,
        }
    }
}

/// Hardware Space role serialized to match `apps/desktop/src/types.ts` (`"personal" | "work" | "dual"`),
/// with backward-compatible aliases for `"personal_only"` / `"work_only"`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceSpaceRole {
    #[serde(alias = "personal_only")]
    Personal,
    #[serde(alias = "work_only")]
    Work,
    #[default]
    Dual,
}

impl DeviceSpaceRole {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Personal => "personal",
            Self::Work => "work",
            Self::Dual => "dual",
        }
    }

    pub fn from_str_loose(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "personal" | "personal_only" => Some(Self::Personal),
            "work" | "work_only" => Some(Self::Work),
            "dual" | "both" => Some(Self::Dual),
            _ => None,
        }
    }

    pub fn to_mask(self) -> u8 {
        match self {
            Self::Personal => SPACE_MASK_PERSONAL,
            Self::Work => SPACE_MASK_WORK,
            Self::Dual => SPACE_MASK_DUAL,
        }
    }

    pub fn from_mask(mask: u8) -> Self {
        match mask & SPACE_MASK_DUAL {
            SPACE_MASK_PERSONAL => Self::Personal,
            SPACE_MASK_WORK => Self::Work,
            SPACE_MASK_DUAL => Self::Dual,
            _ => Self::Personal,
        }
    }

    pub fn allows(self, space: SpaceId) -> bool {
        (self.to_mask() & space.bit_mask()) != 0
    }

    pub fn to_protocol_role(self) -> SpaceRole {
        match self {
            Self::Personal => SpaceRole::PersonalOnly,
            Self::Work => SpaceRole::WorkOnly,
            Self::Dual => SpaceRole::Dual,
        }
    }
}

impl From<SpaceRole> for DeviceSpaceRole {
    fn from(role: SpaceRole) -> Self {
        match role {
            SpaceRole::PersonalOnly => Self::Personal,
            SpaceRole::WorkOnly => Self::Work,
            SpaceRole::Dual => Self::Dual,
        }
    }
}

impl From<DeviceSpaceRole> for SpaceRole {
    fn from(role: DeviceSpaceRole) -> Self {
        role.to_protocol_role()
    }
}

/// Persisted Spaces runtime state matching `SpacesStateDto` in `apps/desktop/src/types.ts`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpacesState {
    pub enabled: bool,
    pub active_scope: SpaceScope,
    pub work_safe: bool,
    /// Maps hex `DeviceId` -> `DeviceSpaceRole`.
    pub device_roles: HashMap<String, DeviceSpaceRole>,
    pub routing_rules: Vec<SpaceRoutingRule>,
    pub auto_detect_app_space: bool,
    pub require_biometric_personal_unlock: bool,
    /// Goes up with every change while the app runs. Copies travel to windows by several routes and
    /// can arrive out of order, so a window ignores one that is older than what it already shows.
    #[serde(default)]
    pub revision: u64,
}

/// Shared by every engine in this process, so a restarted engine never starts numbering again.
static SPACES_REVISION: AtomicU64 = AtomicU64::new(0);

impl SpacesState {
    pub fn effective_space(&self) -> Option<SpaceId> {
        if !self.enabled {
            None
        } else if self.work_safe {
            Some(SpaceId::Work)
        } else {
            self.active_scope.to_space_id()
        }
    }

    /// Call while holding the Spaces write lock, after the change.
    fn mark_changed(&mut self) {
        self.revision = SPACES_REVISION.fetch_add(1, Ordering::Relaxed) + 1;
    }
}

impl Default for SpacesState {
    fn default() -> Self {
        Self {
            enabled: false,
            active_scope: SpaceScope::Both,
            work_safe: false,
            device_roles: HashMap::new(),
            routing_rules: Vec::new(),
            auto_detect_app_space: true,
            require_biometric_personal_unlock: false,
            revision: 0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedSpacesConfig {
    enabled: bool,
    active_scope: SpaceScope,
    work_safe: bool,
    device_roles: HashMap<String, DeviceSpaceRole>,
    auto_detect_app_space: bool,
    require_biometric_personal_unlock: bool,
}

impl From<&SpacesState> for PersistedSpacesConfig {
    fn from(s: &SpacesState) -> Self {
        Self {
            enabled: s.enabled,
            active_scope: s.active_scope,
            work_safe: s.work_safe,
            device_roles: s.device_roles.clone(),
            auto_detect_app_space: s.auto_detect_app_space,
            require_biometric_personal_unlock: s.require_biometric_personal_unlock,
        }
    }
}

/// Space & bridge metadata for a clipboard item (feeds `PasteItemDto` in Tauri IPC).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemSpaceInfo {
    pub space_id: SpaceId,
    pub is_bridged: bool,
    #[serde(default)]
    pub is_received_bridge: bool,
    pub bridged_expires_at_ms: Option<u64>,
}

impl Default for ItemSpaceInfo {
    fn default() -> Self {
        Self {
            space_id: SpaceId::Personal,
            is_bridged: false,
            is_received_bridge: false,
            bridged_expires_at_ms: None,
        }
    }
}

/// Ranked Quick Shelf device tab snapshot matching `DeviceTabDto`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeviceTabInfo {
    pub device_id: DeviceId,
    pub display_name: String,
    pub raw_device_name: String,
    pub local_alias: Option<String>,
    pub platform: PlatformKind,
    pub is_self: bool,
    pub online: bool,
    pub is_revoked: bool,
    pub is_pinned_tab: bool,
    pub pin_order: Option<u8>,
    pub color_slot: u8,
    pub space_role: DeviceSpaceRole,
    pub total_clips: usize,
    pub clips_24h: usize,
    pub has_active_otp: bool,
    pub last_clip_ms: Option<u64>,
    pub last_seen_ms: Option<u64>,
    pub latency_ms: Option<f64>,
    pub score: f64,
}

/// Full Quick Shelf tab state matching `ShelfTabStateDto`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ShelfTabState {
    pub devices: Vec<DeviceTabInfo>,
    pub archived_devices: Vec<DeviceTabInfo>,
    pub zero_clip_devices: Vec<DeviceTabInfo>,
    pub active_team_circles_count: usize,
    pub unread_team_inbox_count: usize,
    pub pinned_count: usize,
    pub total_personal_clips: usize,
    pub spaces_enabled: bool,
    pub active_space: SpaceScope,
    pub work_safe: bool,
}

/// Cross-device FTS5 hit count entry matching `DeviceHitCountDto`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceHitCount {
    pub device_id: DeviceId,
    pub device_name: String,
    pub hit_count: usize,
}

/// Partial update patch for local-only Quick Shelf device tab preferences.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceTabPrefUpdate {
    pub device_id: DeviceId,
    /// `None` = unchanged, `Some(None)` = clear alias, `Some(Some(name))` = set alias.
    #[serde(default)]
    pub local_alias: Option<Option<String>>,
    /// `None` = unchanged, `Some(None)` = clear color override, `Some(Some(0..=7))` = pin slot.
    #[serde(default)]
    pub color_slot: Option<Option<u8>>,
    /// `None` = unchanged, `Some(bool)` = set pin status.
    #[serde(default)]
    pub is_pinned_tab: Option<bool>,
    /// `None` = unchanged, `Some(None)` = auto-assign/clear pin order, `Some(Some(order))` = set.
    #[serde(default)]
    pub pin_order: Option<Option<u8>>,
}

/// Deterministic 8-slot FNV-1a device hardware tint assignment with linear probing (`(slot + 1) % 8`)
/// matching `getDeviceTintSlot` in `apps/desktop/src/api.ts` so desktop UI and core agree 100%.
pub fn assign_device_color_slot(
    device_id_hex: &str,
    used_slots: &HashSet<u8>,
    override_slot: Option<u8>,
) -> u8 {
    if let Some(slot) = override_slot.filter(|&s| s < 8) {
        return slot;
    }
    let mut h: u32 = 2_166_136_261;
    for byte in device_id_hex.bytes() {
        h ^= byte as u32;
        h = h.wrapping_mul(16_777_619);
    }
    let base = ((h & 0xff) % 8) as u8;
    if used_slots.len() >= 8 {
        return base;
    }
    let mut slot = base;
    for _ in 0..8 {
        if !used_slots.contains(&slot) {
            return slot;
        }
        slot = (slot + 1) % 8;
    }
    base
}

/// Activity / recency ranking score for Quick Shelf device tabs (`swarm-01` §6.2 & `api.ts`).
pub fn compute_device_tab_score(
    last_clip_ms: Option<u64>,
    clips_24h: usize,
    online: bool,
    has_active_otp: bool,
    now_ms: u64,
) -> f64 {
    let hours_since = last_clip_ms
        .map(|ms| now_ms.saturating_sub(ms) as f64 / 3_600_000.0)
        .unwrap_or(999.0);
    (-hours_since / 18.0).exp()
        + 0.3 * (1.0 + clips_24h as f64).ln()
        + if online { 0.12 } else { 0.0 }
        + if has_active_otp { 0.05 } else { 0.0 }
}

impl Storage {
    /// Whether the saved Spaces settings have Work-Safe on, for clients that open the
    /// database without an engine. A setting that cannot be read counts as on.
    pub fn persisted_work_safe(&self) -> Result<bool, crate::storage::StorageError> {
        Ok(self.read_config(SPACES_STATE_KV_KEY)?.is_some_and(|raw| {
            serde_json::from_str::<PersistedSpacesConfig>(&raw)
                .map_or(true, |cfg| cfg.enabled && cfg.work_safe)
        }))
    }
}

/// In-memory runtime state for Spaces configuration and active single-item bridge envelopes.
pub(super) struct SpacesRuntime {
    pub(super) state: RwLock<SpacesState>,
    bridged_grants: RwLock<HashMap<Uuid, BridgedItemEnvelope>>,
}

impl SpacesRuntime {
    pub(super) fn load_or_init(storage: &Storage) -> Result<Self, EngineError> {
        let routing_rules = storage.list_space_routing_rules()?;
        let mut state = storage
            .read_config(SPACES_STATE_KV_KEY)?
            .and_then(|raw| serde_json::from_str::<PersistedSpacesConfig>(&raw).ok())
            .map(|cfg| SpacesState {
                enabled: cfg.enabled,
                active_scope: cfg.active_scope,
                work_safe: cfg.enabled && cfg.work_safe,
                device_roles: cfg.device_roles,
                routing_rules: routing_rules.clone(),
                auto_detect_app_space: cfg.auto_detect_app_space,
                require_biometric_personal_unlock: cfg.require_biometric_personal_unlock,
                revision: 0,
            })
            .unwrap_or_else(|| SpacesState {
                routing_rules,
                ..Default::default()
            });
        if state.work_safe && state.enabled {
            state.active_scope = SpaceScope::Work;
        }
        state.mark_changed();

        let now = now_unix_ms();
        let bridged_grants: HashMap<Uuid, BridgedItemEnvelope> = storage
            .read_config(BRIDGED_GRANTS_KV_KEY)?
            .and_then(|raw| serde_json::from_str::<Vec<BridgedItemEnvelope>>(&raw).ok())
            .unwrap_or_default()
            .into_iter()
            .filter(|env| env.expires_at_ms.is_none_or(|exp| exp > now))
            .map(|env| (env.record.id, env))
            .collect();
        storage.restore_bridge_flags(&bridged_grants.keys().copied().collect::<Vec<_>>())?;

        Ok(Self {
            state: RwLock::new(state),
            bridged_grants: RwLock::new(bridged_grants),
        })
    }

    fn persist_state(storage: &Storage, state: &SpacesState) -> Result<(), EngineError> {
        let cfg = PersistedSpacesConfig::from(state);
        let json = serde_json::to_string(&cfg)
            .map_err(|e| EngineError::State(format!("serialize spaces state failed: {e}")))?;
        storage.write_config(SPACES_STATE_KV_KEY, &json)?;
        Ok(())
    }

    fn persist_bridges(
        storage: &Storage,
        grants: &HashMap<Uuid, BridgedItemEnvelope>,
    ) -> Result<(), EngineError> {
        let list: Vec<&BridgedItemEnvelope> = grants.values().collect();
        let json = serde_json::to_string(&list)
            .map_err(|e| EngineError::State(format!("serialize bridged grants failed: {e}")))?;
        storage.write_config(BRIDGED_GRANTS_KV_KEY, &json)?;
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct TextRoutingHints {
    /// Keep the captured text on this device.
    pub(super) local_only: bool,
    pub(super) space: Option<SpaceId>,
    pub(super) browser_profile: Option<String>,
    pub(super) tab_domain: Option<String>,
    pub(super) persisted_rules: Option<Vec<SpaceRoutingRule>>,
}

impl UniSyncEngine {
    /// Returns the current UniSync Spaces configuration, device roles, and auto-routing rules.
    pub fn get_spaces_state(&self) -> SpacesState {
        let mut st = self
            .spaces_runtime
            .state
            .read()
            .expect("spaces lock")
            .clone();
        // Ensure active circle devices with non-default advertised `allowed_spaces` are visible.
        for member in self.active_members() {
            let key = member.device_id.to_hex();
            st.device_roles
                .entry(key)
                .or_insert_with(|| DeviceSpaceRole::from_mask(member.allowed_spaces));
        }
        st
    }

    /// Runs a synchronous presentation step while Work Safe is off. The callback must not call
    /// back into Spaces, and should only perform the final native presentation.
    pub fn present_without_work_safe<T>(&self, present: impl FnOnce() -> T) -> Option<T> {
        let state = self.spaces_runtime.state.read().expect("spaces lock");
        (!state.work_safe).then(present)
    }

    /// Returns whether UniSync Spaces isolation is currently enabled.
    pub fn spaces_enabled(&self) -> bool {
        self.spaces_runtime
            .state
            .read()
            .expect("spaces lock")
            .enabled
    }

    /// Enables or disables UniSync Spaces. Disabling automatically clears `work_safe`.
    pub fn set_spaces_enabled(&self, enabled: bool) -> Result<SpacesState, EngineError> {
        let next = {
            let mut st = self.spaces_runtime.state.write().expect("spaces lock");
            st.enabled = enabled;
            if !enabled {
                st.work_safe = false;
            }
            st.mark_changed();
            SpacesRuntime::persist_state(&self.storage, &st)?;
            st.clone()
        };
        let _ = self.events.send(EngineEvent::SpacesChanged(next.clone()));
        Ok(next)
    }

    /// Updates the active Spaces filter scope (`personal`, `work`, or `both`).
    pub fn set_active_space_scope(&self, scope: SpaceScope) -> Result<SpacesState, EngineError> {
        let next = {
            let mut st = self.spaces_runtime.state.write().expect("spaces lock");
            if st.work_safe && scope != SpaceScope::Work {
                return Err(EngineError::State(
                    "disable Work-Safe mode before switching out of Work Space".into(),
                ));
            }
            st.active_scope = scope;
            st.mark_changed();
            SpacesRuntime::persist_state(&self.storage, &st)?;
            st.clone()
        };
        let _ = self.events.send(EngineEvent::SpacesChanged(next.clone()));
        Ok(next)
    }

    /// Toggles Work-Safe focus lock (`CD-17` Tier 1): forces Work Space capture & hides Personal clips.
    pub fn set_work_safe(&self, enabled: bool) -> Result<SpacesState, EngineError> {
        let next = self.persist_work_safe(enabled)?;
        self.finish_work_safe(&next);
        Ok(next)
    }

    pub(super) fn persist_work_safe(&self, enabled: bool) -> Result<SpacesState, EngineError> {
        let mut st = self.spaces_runtime.state.write().expect("spaces lock");
        st.work_safe = enabled;
        if enabled {
            st.enabled = true;
            st.active_scope = SpaceScope::Work;
        }
        st.mark_changed();
        SpacesRuntime::persist_state(&self.storage, &st)?;
        Ok(st.clone())
    }

    /// Call after releasing both the Spaces and Circle locks.
    pub(super) fn finish_work_safe(&self, next: &SpacesState) {
        if next.work_safe {
            self.stop_imap_watcher();
        }
        let _ = self.events.send(EngineEvent::SpacesChanged(next.clone()));
    }

    /// Updates optional Spaces preferences (`auto_detect_app_space`, `require_biometric_personal_unlock`).
    pub fn update_spaces_preferences(
        &self,
        auto_detect_app_space: Option<bool>,
        require_biometric_personal_unlock: Option<bool>,
    ) -> Result<SpacesState, EngineError> {
        let next = {
            let mut st = self.spaces_runtime.state.write().expect("spaces lock");
            if let Some(v) = auto_detect_app_space {
                st.auto_detect_app_space = v;
            }
            if let Some(v) = require_biometric_personal_unlock {
                st.require_biometric_personal_unlock = v;
            }
            st.mark_changed();
            SpacesRuntime::persist_state(&self.storage, &st)?;
            st.clone()
        };
        let _ = self.events.send(EngineEvent::SpacesChanged(next.clone()));
        Ok(next)
    }

    /// Sets the hardware Space role (`personal`, `work`, `dual`) for `device_id`.
    /// When `device_id` is this local device, updates our signed Personal Circle `DeviceProfile.allowed_spaces`
    /// and broadcasts the updated epoch to connected peers.
    pub async fn set_device_space_role(
        self: &Arc<Self>,
        device_id: DeviceId,
        role: DeviceSpaceRole,
    ) -> Result<SpacesState, EngineError> {
        // Serialize admission, validation, signing and publication. A concurrent
        // pairing must observe either the old role or the entire committed change.
        let (next, update) = {
            let mut guard = self.circle.write().expect("circle lock");
            let local = self.device_id();
            let mut update = None;
            let mut replacement = None;
            if device_id == local {
                let current = guard
                    .as_ref()
                    .ok_or_else(|| EngineError::State("missing Circle".into()))?;
                let profile = self.local_profile().with_allowed_spaces(role.to_mask());
                self.connectivity
                    .validate_profile(&self.storage, current, local, &profile)
                    .map_err(EngineError::State)?;
                replacement = Some(
                    if current.current_epoch() == 0 && current.active_members().len() == 1 {
                        CircleManager::create(&self.identity, profile)?
                    } else {
                        let mut circle = current.clone();
                        update = Some(circle.update_profile(&self.identity, profile)?);
                        circle
                    },
                );
            }
            let mut state = self.spaces_runtime.state.write().expect("spaces lock");
            let mut next = state.clone();
            next.device_roles.insert(device_id.to_hex(), role);
            next.mark_changed();
            if let Some(circle) = replacement {
                let json = serde_json::to_string(&PersistedSpacesConfig::from(&next))
                    .map_err(|e| EngineError::State(e.to_string()))?;
                self.storage.save_circle_and_config(
                    circle.snapshot(),
                    &[(SPACES_STATE_KV_KEY, &json)],
                )?;
                *guard = Some(circle);
            } else {
                SpacesRuntime::persist_state(&self.storage, &next)?;
            }
            *state = next.clone();
            (next, update)
        };
        if device_id == self.device_id() && role == DeviceSpaceRole::Work {
            self.stop_imap_watcher();
        }
        if let Some(ep) = update {
            let _ = self.events.send(EngineEvent::CircleUpdated {
                circle_id: ep.body.circle_id,
                epoch: ep.body.epoch,
                member_count: ep.body.members.len(),
            });
            self.broadcast_wire_message(&WireMessage::CircleUpdate(ep), false)
                .await;
        }
        self.mailbox_wake.notify_one();
        self.replica_wake.notify_one();
        let _ = self.events.send(EngineEvent::SpacesChanged(next.clone()));
        Ok(next)
    }

    /// Upserts a local Space auto-routing rule (`space_routing_rules`) and emits `SpacesChanged`.
    pub fn upsert_space_routing_rule(
        &self,
        rule: SpaceRoutingRule,
    ) -> Result<SpacesState, EngineError> {
        use crate::spaces::SpaceRuleMatchKind;
        if rule.enabled && matches!(rule.match_kind, SpaceRuleMatchKind::WifiSsid | SpaceRuleMatchKind::OsFocus) {
            return Err(EngineError::State("this device cannot observe Wi-Fi or OS Focus changes for clipboard routing".into()));
        }
        self.change_routing_rules(|storage| storage.upsert_space_routing_rule(&rule).map(|_| ()))
    }

    /// Saves a rule change, reloads the rules and publishes them under one lock. Without it, two
    /// changes at once could leave an older list in memory, and a deleted rule would keep sorting clips.
    fn change_routing_rules(
        &self,
        change: impl FnOnce(&Storage) -> Result<(), StorageError>,
    ) -> Result<SpacesState, EngineError> {
        let mut st = self.spaces_runtime.state.write().expect("spaces lock");
        change(&self.storage)?;
        st.routing_rules = self.storage.list_space_routing_rules()?;
        st.mark_changed();
        let next = st.clone();
        // Sent under the lock too, so listeners see the changes in the order they were saved.
        let _ = self.events.send(EngineEvent::SpacesChanged(next.clone()));
        Ok(next)
    }

    /// Deletes a Space auto-routing rule by `rule_id` and emits `SpacesChanged`.
    pub fn delete_space_routing_rule(&self, rule_id: &str) -> Result<SpacesState, EngineError> {
        self.change_routing_rules(|storage| storage.delete_space_routing_rule(rule_id).map(|_| ()))
    }

    /// Moves an existing clipboard item to `space_id` (`Personal` or `Work`) via CRDT `PasteMutation::SetSpace`
    /// and wakes replication so peers authorized for `space_id` receive the update.
    pub async fn set_clip_space(
        self: &Arc<Self>,
        item_id: Uuid,
        space_id: SpaceId,
    ) -> Result<bool, EngineError> {
        if !self.storage.is_clipboard_item_visible(item_id)? || self.storage.outbound_space(item_id)?.is_none() {
            return Ok(false);
        }
        let mutation = PasteMutation::SetSpace {
            item_id,
            space_id,
            hlc: self.item_mutation_timestamp(item_id)?,
        };
        if !self.storage.apply_mutation_inner(&mutation, false, false)? {
            return Ok(false);
        }

        self.remove_clipboard_bridge(item_id);

        let _ = self.events.send(EngineEvent::ItemMutated(mutation));
        self.replica_wake.notify_one();
        Ok(true)
    }

    /// Creates a controlled single-item cross-Space bridge grant (`CD-19`, default 15-minute TTL),
    /// permitting peers in `target_space` (e.g. a `WorkOnly` laptop) to sync ONLY this single item
    /// with ephemeral auto-burn without leaking the rest of `source_space`.
    pub async fn bridge_clip_once(
        self: &Arc<Self>,
        item_id: Uuid,
        target_space: SpaceId,
        ttl_secs: u64,
    ) -> Result<BridgedItemEnvelope, EngineError> {
        if !self.storage.is_clipboard_item_visible(item_id)? {
            return Err(EngineError::State("Clip not available".into()));
        }
        let record = self
            .storage
            .get_item(item_id)?
            .ok_or_else(|| EngineError::State(format!("clip {item_id} not found")))?;
        let source_space = self.storage.outbound_space(item_id)?.ok_or_else(|| {
            EngineError::State("Received bridge copies cannot be forwarded".into())
        })?;
        let now = now_unix_ms();
        let ttl_ms = if ttl_secs == 0 {
            DEFAULT_BRIDGE_TTL_MS
        } else {
            ttl_secs.saturating_mul(1_000)
        };
        let envelope =
            create_bridged_envelope(record, source_space, target_space, Some(ttl_ms), now);

        self.storage.set_item_space(item_id, source_space, true)?;
        {
            let mut grants = self
                .spaces_runtime
                .bridged_grants
                .write()
                .expect("bridge lock");
            grants.insert(item_id, envelope.clone());
            SpacesRuntime::persist_bridges(&self.storage, &grants)?;
        }

        self.mailbox_wake.notify_one();
        // Wake replication and push live to peers that only allow `target_space`.
        self.replica_wake.notify_one();
        let peers = self
            .live_replica_recipients_for_space(SharingScope::Circle, source_space, Some(&envelope))
            .await;
        self.queue_live_replica(peers);

        let state = self.get_spaces_state();
        let _ = self.events.send(EngineEvent::SpacesChanged(state));
        Ok(envelope)
    }

    /// Reads `(space_id, is_bridged, bridged_expires_at_ms)` for a single clipboard item.
    pub fn get_item_space_info(&self, item_id: Uuid) -> Result<ItemSpaceInfo, EngineError> {
        Ok(self.get_items_space_info(&[item_id])?.remove(&item_id).unwrap_or_default())
    }

    /// Batch-loads `ItemSpaceInfo` for many clipboard items.
    pub fn get_items_space_info(
        &self,
        item_ids: &[Uuid],
    ) -> Result<HashMap<Uuid, ItemSpaceInfo>, EngineError> {
        let raw = self.storage.get_item_space_origins(item_ids)?;
        let now = now_unix_ms();
        let grants = self
            .spaces_runtime
            .bridged_grants
            .read()
            .expect("bridge lock");
        let mut out = HashMap::with_capacity(item_ids.len());
        for &id in item_ids {
            let (space_id, is_received_bridge) = raw
                .get(&id)
                .copied()
                .unwrap_or((SpaceId::Personal, false));
            let active_grant = grants
                .get(&id)
                .filter(|g| g.expires_at_ms.is_none_or(|exp| exp > now));
            out.insert(
                id,
                ItemSpaceInfo {
                    space_id,
                    is_bridged: is_received_bridge || active_grant.is_some(),
                    is_received_bridge,
                    bridged_expires_at_ms: active_grant.and_then(|g| g.expires_at_ms),
                },
            );
        }
        Ok(out)
    }

    /// Returns the effective `DeviceSpaceRole` for `device_id`.
    pub fn device_space_role(&self, device_id: DeviceId) -> DeviceSpaceRole {
        let key = device_id.to_hex();
        if let Some(&role) = self
            .spaces_runtime
            .state
            .read()
            .expect("spaces lock")
            .device_roles
            .get(&key)
        {
            return role;
        }
        self.active_members()
            .into_iter()
            .find(|m| m.device_id == device_id)
            .map(|m| DeviceSpaceRole::from_mask(m.allowed_spaces))
            .unwrap_or(DeviceSpaceRole::Dual)
    }

    /// Returns the local device's advertised `allowed_spaces` bitmask (`0b01`, `0b10`, `0b11`).
    /// Reads strictly from `spaces_runtime` (never acquires `self.circle`) so `local_profile()`
    /// is always safe to call while holding `self.circle.write()`.
    pub fn local_allowed_spaces(&self) -> u8 {
        self.spaces_runtime
            .state
            .read()
            .expect("spaces lock")
            .device_roles
            .get(&self.device_id().to_hex())
            .copied()
            .unwrap_or(DeviceSpaceRole::Dual)
            .to_mask()
    }

    /// Computes the effective `allowed_spaces` bitmask for a remote Personal Circle peer:
    /// intersects the peer's signed `DeviceProfile.allowed_spaces` with any local role override
    /// so we NEVER widen beyond what the peer's hardware profile permits.
    pub(super) fn effective_peer_allowed_spaces(&self, peer: &DeviceProfile) -> u8 {
        // Omitted masks already default to Dual at deserialization. An
        // explicit zero (or disjoint override) grants neither Space.
        let profile_mask = peer.allowed_spaces & SPACE_MASK_DUAL;
        let key = peer.device_id.to_hex();
        if let Some(&override_role) = self
            .spaces_runtime
            .state
            .read()
            .expect("spaces lock")
            .device_roles
            .get(&key)
        {
            return profile_mask & override_role.to_mask();
        }
        profile_mask
    }

    /// A bridge may be valid for replication while Work Safe still hides its source.
    pub fn item_in_active_space(&self, item_id: Uuid) -> Result<bool, EngineError> {
        let state = self.get_spaces_state();
        let Some(target) = state.effective_space() else {
            return Ok(true);
        };
        let Some((source, _)) = self.storage.get_item_space(item_id)? else {
            return Ok(false);
        };
        Ok(source == target || (!state.work_safe && self.active_bridge_grant(item_id, now_unix_ms())
            .is_some_and(|grant| grant.source_space == source && grant.target_space == target)))
    }

    /// Returns an active, unexpired `BridgedItemEnvelope` for `item_id` if one exists.
    pub(super) fn active_bridge_grant(&self, item_id: Uuid, now_ms: u64) -> Option<BridgedItemEnvelope> {
        let grant = self.spaces_runtime
            .bridged_grants
            .read()
            .expect("bridge lock")
            .get(&item_id)
            .filter(|g| g.expires_at_ms.is_none_or(|exp| exp > now_ms))
            .cloned()?;
        let visible = self.storage.is_clipboard_item_visible(item_id).ok()?;
        let native = self.storage.outbound_space(item_id).ok()?;
        (visible && native == Some(grant.source_space)).then_some(grant)
    }

    pub(super) fn remove_clipboard_bridge(&self, item_id: Uuid) {
        let mut grants = self.spaces_runtime.bridged_grants.write().expect("bridge lock");
        if grants.remove(&item_id).is_some() {
            if let Err(error) = SpacesRuntime::persist_bridges(&self.storage, &grants) {
                tracing::warn!(%error, "could not clear the saved clipboard bridge grant");
            }
        }
    }

    pub(super) fn replica_space_mask(&self, peer: &DeviceProfile, supports_spaces: bool) -> u8 {
        self.effective_peer_allowed_spaces(peer)
            & if supports_spaces { SPACE_MASK_DUAL } else { SPACE_MASK_PERSONAL }
    }

    pub(super) fn replica_audience(
        &self,
        peer: &DeviceProfile,
        supports_spaces: bool,
    ) -> crate::storage::ReplicaAudience {
        let mask = self.replica_space_mask(peer, supports_spaces);
        let mut grants = Vec::new();
        if supports_spaces && mask != SPACE_MASK_DUAL {
            let now = now_unix_ms();
            for (id, grant) in self
                .spaces_runtime
                .bridged_grants
                .read()
                .expect("bridge lock")
                .iter()
            {
                if grant.expires_at_ms.is_none_or(|exp| exp > now)
                    && can_sync_space_to_peer(grant.target_space, mask)
                {
                    grants.push(*id);
                }
            }
        }
        crate::storage::ReplicaAudience { mask, grants }
    }

    /// Check the stored clips behind an explicit file offer against today's permissions.
    pub(super) fn check_clip_file_access(
        &self,
        peer_id: DeviceId,
        supports_spaces: bool,
        items: &[Uuid],
    ) -> Result<(), EngineError> {
        if items.is_empty() {
            return Ok(());
        }
        let peer = self.member_profile(peer_id)?;
        let mask = self.effective_peer_allowed_spaces(&peer);
        for &item in items {
            // A file is permanent. A temporary grant only authorizes an expiring
            // history entry and must not grant a permanent file export.
            let allowed = self.storage.explicit_share_space(item, peer.platform)?
                .is_some_and(|space| {
                    (supports_spaces || space == SpaceId::Personal)
                        && can_sync_space_to_peer(space, mask)
                });
            if !allowed || !self.item_in_active_space(item)? {
                return Err(EngineError::State(
                    "This clip cannot be sent to this device. Check Space permissions.".into(),
                ));
            }
        }
        Ok(())
    }

    /// Checks whether a local item can sync to a peer, including an active one-time bridge.
    pub(super) fn can_replicate_item_to_peer(
        &self,
        item_id: Uuid,
        peer: &DeviceProfile,
        supports_spaces: bool,
    ) -> (bool, Option<BridgedItemEnvelope>) {
        let Ok(Some(item_space)) = self.storage.outbound_space(item_id) else {
            return (false, None);
        };
        self.replication_permission(item_id, item_space, peer, supports_spaces)
    }

    pub(super) fn replication_permission(
        &self,
        item_id: Uuid,
        item_space: SpaceId,
        peer: &DeviceProfile,
        supports_spaces: bool,
    ) -> (bool, Option<BridgedItemEnvelope>) {
        let now = now_unix_ms();
        if !supports_spaces && item_space != SpaceId::Personal {
            return (false, None);
        }
        let peer_mask = self.effective_peer_allowed_spaces(peer);
        if can_sync_space_to_peer(item_space, peer_mask) {
            return (true, None);
        }
        if !supports_spaces {
            return (false, None);
        }
        let grant = self.active_bridge_grant(item_id, now);
        let allowed = should_sync_record_to_peer(item_space, peer_mask, grant.as_ref(), now);
        (allowed, if allowed { grant } else { None })
    }

    /// Expires past-TTL single-item bridge grants and clears `is_bridged` on their source items.
    pub(super) fn purge_expired_bridges(&self) -> usize {
        let now = now_unix_ms();
        let expired: Vec<(Uuid, SpaceId)> = {
            let mut grants = self
                .spaces_runtime
                .bridged_grants
                .write()
                .expect("bridge lock");
            let mut removed = Vec::new();
            grants.retain(|&id, env| {
                if env.expires_at_ms.is_some_and(|exp| exp <= now) {
                    removed.push((id, env.source_space));
                    false
                } else {
                    true
                }
            });
            if !removed.is_empty() {
                let _ = SpacesRuntime::persist_bridges(&self.storage, &grants);
            }
            removed
        };
        for &(item_id, source_space) in &expired {
            let _ = self.storage.set_item_space(item_id, source_space, false);
        }
        expired.len()
    }

    /// Resolves which Space a freshly captured local clipboard item belongs to (`CD-17` 4-tier ladder).
    pub(super) fn resolve_space_for_capture(&self, rec: &PasteRecord) -> SpaceRoutingDecision {
        self.resolve_space_with_hints(rec, TextRoutingHints::default())
    }

    pub(super) fn resolve_space_with_hints(
        &self,
        rec: &PasteRecord,
        hints: TextRoutingHints,
    ) -> SpaceRoutingDecision {
        let clean = |value: Option<String>| {
            value
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        };
        let browser_profile = clean(hints.browser_profile);
        let tab_domain = clean(hints.tab_domain);
        let st = self.spaces_runtime.state.read().expect("spaces lock");
        let local_role = st
            .device_roles
            .get(&self.device_id().to_hex())
            .copied()
            .unwrap_or(DeviceSpaceRole::Dual);
        // Explicit browser and Space hints also work before Spaces is enabled.
        if !st.enabled
            && local_role == DeviceSpaceRole::Dual
            && hints.space.is_none()
            && browser_profile.is_none()
            && tab_domain.is_none()
        {
            return SpaceRoutingDecision {
                space: SpaceId::Personal,
                tier: crate::spaces::RoutingTier::Fallback,
                matched_rule_id: None,
                reason: "spaces_disabled:personal".into(),
            };
        }

        let active_domain = tab_domain.or_else(|| {
            if !st.auto_detect_app_space {
                None
            } else if rec.primary_type == PasteType::Url {
                rec.plain_text_preview()
            } else {
                rec.otp_info.as_ref().and_then(|o| o.domain_hint.clone())
            }
        });
        let rules = hints.persisted_rules.as_deref().unwrap_or(&st.routing_rules);
        let local_time = if rules.iter().any(|rule| rule.enabled && rule.match_kind == crate::spaces::SpaceRuleMatchKind::Schedule) {
            match self.storage.local_schedule_time(now_unix_ms()) {
                Ok(time) => time,
                Err(error) => {
                    tracing::warn!(%error, "could not resolve local time for clipboard routing");
                    None
                }
            }
        } else {
            None
        };
        let fallback_space = match st.active_scope {
            SpaceScope::Work => SpaceId::Work,
            SpaceScope::Personal | SpaceScope::Both => SpaceId::Personal,
        };
        let ctx = CaptureContext {
            focus_lock: st.work_safe.then_some(SpaceId::Work).or(hints.space),
            device_role: local_role.to_protocol_role(),
            source_app_id: if st.auto_detect_app_space {
                rec.source_app_id.clone()
            } else {
                None
            },
            source_app_name: if st.auto_detect_app_space {
                rec.source_app_name.clone()
            } else {
                None
            },
            browser_profile,
            active_domain,
            wifi_ssid: None,
            os_focus_mode: None,
            local_weekday: local_time.map(|(weekday, _)| weekday),
            local_minute_of_day: local_time.map(|(_, minute)| minute),
            fallback_space,
        };
        resolve_capture_space(&ctx, rules)
    }

    fn collect_matching_bridged_records(
        &self,
        target_space: SpaceId,
        effective: &ShelfSearchFilter,
        now_ms: u64,
    ) -> Result<Vec<PasteRecord>, EngineError> {
        let bridged_candidates: Vec<BridgedItemEnvelope> = self
            .spaces_runtime
            .bridged_grants
            .read()
            .expect("bridge lock")
            .values()
            .filter(|env| {
                env.target_space == target_space
                    && env.source_space != target_space
                    && env.expires_at_ms.is_none_or(|exp| exp > now_ms)
            })
            .cloned()
            .collect();
        if bridged_candidates.is_empty() {
            return Ok(Vec::new());
        }

        let fts_query = effective
            .query
            .as_deref()
            .map(fts_prefix_query)
            .filter(|q| !q.is_empty());
        let tag_filter = effective
            .tag
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());

        let mut seen: HashSet<Uuid> = HashSet::with_capacity(bridged_candidates.len());
        let mut matched = Vec::new();
        for env in bridged_candidates {
            if !seen.insert(env.record.id) {
                continue;
            }
            let Some((live_rec, stored_space)) =
                self.storage.get_visible_item_with_space(env.record.id, now_ms)?
            else {
                continue;
            };
            // If the item is already persisted in `target_space`, SQLite already includes & counts it.
            if stored_space == target_space {
                continue;
            }
            if effective
                .origin_device_id
                .is_some_and(|d| live_rec.origin_device_id != d)
            {
                continue;
            }
            if effective.pinned_only && !live_rec.is_pinned {
                continue;
            }
            if (effective.active_otp_only || effective.smart_lens == Some(unisync_protocol::SmartLens::Codes))
                && live_rec.otp_info.is_none()
            {
                continue;
            }
            if effective
                .clip_kind
                .is_some_and(|kind| !kind.matches_record(&live_rec))
            {
                continue;
            }
            if effective
                .paste_type
                .is_some_and(|pt| live_rec.primary_type != pt)
            {
                continue;
            }
            if let Some(tag) = tag_filter {
                if !live_rec.tags.iter().any(|t| t == tag) {
                    continue;
                }
            }
            if let Some(lens) = effective.smart_lens {
                if crate::smart::classify_smart_lens(&live_rec) != lens {
                    continue;
                }
            }
            if let Some(ref fts_q) = fts_query {
                if !self.storage.item_matches_fts(live_rec.id, fts_q)? {
                    continue;
                }
            }
            matched.push(live_rec);
        }
        Ok(matched)
    }

    /// Extended search supporting Device Tab scoping (`origin_device_id`), UniSync Spaces (`space_id`),
    /// `SortOrder`, automatic `WorkSafe` clamping, and active single-item bridged clips.
    pub fn search_extended(
        &self,
        filter: &ShelfSearchFilter,
    ) -> Result<Vec<PasteRecord>, EngineError> {
        let mut effective = filter.clone();
        let spaces = self.spaces_runtime.state.read().expect("spaces lock").clone();
        if spaces.enabled && spaces.work_safe {
            effective.space_id = Some(SpaceId::Work);
        }

        let mut items = self.storage.search_items_extended(&effective)?;

        // If querying a specific target Space (e.g. Work), also surface active unexpired
        // single-item bridged clips targeting that Space (matching origin/pin/type/kind/tag/FTS filters).
        if let Some(target_space) = effective.space_id {
            if effective.offset == 0 {
                let now = now_unix_ms();
                let bridged = self.collect_matching_bridged_records(target_space, &effective, now)?;
                let mut seen: HashSet<Uuid> = items.iter().map(|r| r.id).collect();
                let mut merged_any = false;
                for live_rec in bridged {
                    if seen.insert(live_rec.id) {
                        items.push(live_rec);
                        merged_any = true;
                    }
                }

                if merged_any {
                    let limit = if effective.limit == 0 {
                        50
                    } else {
                        effective.limit.min(500) as usize
                    };
                    match effective.sort_order {
                        SortOrder::PinnedFirst => {
                            items.sort_by(|a, b| {
                                compare_paste_records(a, b, SortOrder::PinnedFirst)
                            });
                        }
                        SortOrder::ChronologicalOnly => {
                            let is_active_otp = |r: &PasteRecord| {
                                r.otp_info.is_some()
                                    && r.expires_at_ms.is_none_or(|exp| exp > now)
                            };
                            items.sort_by(|a, b| {
                                is_active_otp(b)
                                    .cmp(&is_active_otp(a))
                                    .then_with(|| {
                                        compare_paste_records(a, b, SortOrder::ChronologicalOnly)
                                    })
                            });
                        }
                    }
                    if items.len() > limit {
                        items.truncate(limit);
                    }
                }
            }
        }

        Ok(items)
    }

    /// Keyset-paginated clipboard history query with automatic `WorkSafe` clamping, multi-page
    /// bridged-grant merging in canonical total order, CD-14 OTP Slot-1 parity, and exact totals.
    pub fn search_page(
        &self,
        filter: &ShelfSearchFilter,
        cursor: Option<&HistoryCursor>,
        include_total: bool,
    ) -> Result<HistoryPage, EngineError> {
        if let Some(c) = cursor {
            c.validate_for_sort_order(filter.sort_order)?;
        }

        let mut effective = filter.clone();
        let spaces = self.spaces_runtime.state.read().expect("spaces lock").clone();
        if spaces.enabled && spaces.work_safe {
            effective.space_id = Some(SpaceId::Work);
        }

        let limit = if effective.limit == 0 {
            60
        } else {
            effective.limit.min(500)
        } as usize;
        let now = now_unix_ms();

        let bridged_all = match effective.space_id {
            Some(target_space) => {
                self.collect_matching_bridged_records(target_space, &effective, now)?
            }
            None => Vec::new(),
        };

        if bridged_all.is_empty() {
            let (raw, extra_otp) = self.storage.search_items_page_raw_at(
                &effective,
                cursor,
                limit,
                include_total,
                now,
                true,
            )?;
            return Ok(finalize_history_page(
                raw.items,
                limit,
                effective.sort_order,
                cursor,
                raw.skipped_promoted_otp,
                extra_otp,
                now,
                raw.total_count,
            ));
        }

        let bridged_total = bridged_all.len();
        let (raw, _) = self.storage.search_items_page_raw_at(
            &effective,
            cursor,
            limit,
            include_total,
            now,
            false,
        )?;

        let mut merged = Vec::with_capacity(raw.items.len() + bridged_all.len());
        let mut seen: HashSet<Uuid> = HashSet::with_capacity(raw.items.len() + bridged_all.len());
        for rec in raw.items {
            if seen.insert(rec.id) {
                merged.push(rec);
            }
        }
        for rec in &bridged_all {
            if cursor.is_none_or(|c| c.allows_record(rec)) && seen.insert(rec.id) {
                merged.push(rec.clone());
            }
        }
        merged.sort_by(|a, b| compare_paste_records(a, b, effective.sort_order));

        let extra_otp = if effective.sort_order == SortOrder::ChronologicalOnly
            && cursor.is_none()
            && !merged.is_empty()
            && filter_allows_cd14_otp_promotion(&effective, raw.has_fts)
        {
            let is_active_otp = |r: &PasteRecord| {
                r.otp_info.is_some() && r.expires_at_ms.is_none_or(|exp| exp > now)
            };
            if merged.iter().take(limit).any(is_active_otp) {
                None
            } else {
                let mut best = self.storage.top_active_otp_at(
                    now,
                    effective.space_id,
                    effective.origin_device_id,
                )?;
                for candidate in bridged_all.iter().filter(|r| is_active_otp(r)) {
                    let replace = match &best {
                        None => true,
                        Some(current) => {
                            compare_paste_records(candidate, current, SortOrder::ChronologicalOnly)
                                == std::cmp::Ordering::Less
                        }
                    };
                    if replace {
                        best = Some(candidate.clone());
                    }
                }
                best
            }
        } else {
            None
        };

        let total_count = raw.total_count.map(|sql_total| sql_total + bridged_total);
        Ok(finalize_history_page(
            merged,
            limit,
            effective.sort_order,
            cursor,
            false,
            extra_otp,
            now,
            total_count,
        ))
    }

    /// Computes deterministic 8-slot hardware color assignments for all known devices.
    pub fn device_color_slots(&self) -> HashMap<DeviceId, u8> {
        let prefs: HashMap<DeviceId, DeviceTabPref> = self
            .storage
            .list_device_tab_prefs()
            .unwrap_or_default()
            .into_iter()
            .map(|p| (p.device_id, p))
            .collect();
        let mut members = self.active_members();
        members.sort_by_key(|m| (m.device_id != self.device_id(), m.device_id));

        let mut used_slots = HashSet::new();
        let mut slots = HashMap::new();
        // Reserve explicit user overrides first so auto-assigned peers never collide with them.
        for member in &members {
            if let Some(override_slot) = prefs
                .get(&member.device_id)
                .and_then(|p| p.color_slot)
                .filter(|&s| s < 8)
            {
                used_slots.insert(override_slot);
                slots.insert(member.device_id, override_slot);
            }
        }
        for member in &members {
            if slots.contains_key(&member.device_id) {
                continue;
            }
            let slot = assign_device_color_slot(&member.device_id.to_hex(), &used_slots, None);
            used_slots.insert(slot);
            slots.insert(member.device_id, slot);
        }
        slots
    }

    /// Builds the full Quick Shelf Device Tab state with 8-slot deterministic color assignment,
    /// activity/recency scoring, zero-clip & archived revoked devices, and unread team inbox counts.
    pub async fn get_shelf_tab_state(
        &self,
        space_scope: Option<SpaceScope>,
    ) -> Result<ShelfTabState, EngineError> {
        let now = now_unix_ms();
        let spaces = self.get_spaces_state();
        let active_space = if spaces.enabled && spaces.work_safe {
            SpaceScope::Work
        } else {
            space_scope.unwrap_or(spaces.active_scope)
        };
        let space_filter = if spaces.enabled {
            active_space.to_space_id()
        } else {
            None
        };

        let activity_rows: HashMap<DeviceId, DeviceActivityRow> = self
            .storage
            .device_activity_summary(now, space_filter)?
            .into_iter()
            .map(|r| (r.device_id, r))
            .collect();
        let prefs: HashMap<DeviceId, DeviceTabPref> = self
            .storage
            .list_device_tab_prefs()?
            .into_iter()
            .map(|p| (p.device_id, p))
            .collect();
        let directory: HashMap<DeviceId, DeviceDirectoryEntry> = self
            .storage
            .list_device_directory()?
            .into_iter()
            .map(|d| (d.device_id, d))
            .collect();

        let connected_map: HashMap<DeviceId, TransportTier> = self
            .connected_peers()
            .await
            .into_iter()
            .collect();

        let self_id = self.device_id();
        let mut active_members = self.active_members();
        if !active_members.iter().any(|m| m.device_id == self_id) {
            active_members.insert(0, self.local_profile());
        }
        active_members.sort_by_key(|m| (m.device_id != self_id, m.device_id));
        let active_ids: HashSet<DeviceId> = active_members.iter().map(|m| m.device_id).collect();

        let mut used_slots = HashSet::new();
        for member in &active_members {
            if let Some(s) = prefs
                .get(&member.device_id)
                .and_then(|p| p.color_slot)
                .filter(|&s| s < 8)
            {
                used_slots.insert(s);
            }
        }

        let mut all_active_tabs = Vec::with_capacity(active_members.len());
        for member in &active_members {
            let is_self = member.device_id == self_id;
            let pref = prefs.get(&member.device_id);
            let stats = activity_rows.get(&member.device_id);
            let override_slot = pref.and_then(|p| p.color_slot);
            let color_slot = assign_device_color_slot(
                &member.device_id.to_hex(),
                &used_slots,
                override_slot,
            );
            used_slots.insert(color_slot);

            let tier = connected_map.get(&member.device_id).copied();
            let online = is_self || tier.is_some();
            let diag = if is_self {
                None
            } else {
                Some(self.peer_diagnostics(member.device_id))
            };
            let last_seen_ms = if is_self {
                Some(now)
            } else {
                diag.as_ref()
                    .and_then(|d| d.last_seen_ms.or(d.last_connected_ms))
                    .or_else(|| directory.get(&member.device_id).and_then(|e| e.last_seen_ms))
            };
            let latency_ms = self.peer_links.read().await.get(&member.device_id)
                .and_then(|link| link.quic.as_ref())
                .filter(|conn| conn.close_reason().is_none())
                .map(|conn| conn.rtt().as_secs_f64() * 1_000.0);

            let total_clips = stats.map_or(0, |s| s.total_clips);
            let clips_24h = stats.map_or(0, |s| s.clips_24h);
            let last_clip_ms = stats.map(|s| s.last_clip_ms);
            let has_active_otp = stats.is_some_and(|s| s.has_active_otp);
            let score = compute_device_tab_score(
                last_clip_ms,
                clips_24h,
                online,
                has_active_otp,
                now,
            );
            let local_alias = pref.and_then(|p| p.local_alias.clone());
            let display_name = local_alias
                .clone()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| member.device_name.clone());
            let space_role = spaces
                .device_roles
                .get(&member.device_id.to_hex())
                .copied()
                .unwrap_or_else(|| DeviceSpaceRole::from_mask(member.allowed_spaces));

            all_active_tabs.push(DeviceTabInfo {
                device_id: member.device_id,
                display_name,
                raw_device_name: member.device_name.clone(),
                local_alias,
                platform: member.platform,
                is_self,
                online,
                is_revoked: false,
                is_pinned_tab: pref.is_some_and(|p| p.is_pinned_tab),
                pin_order: pref.and_then(|p| p.pin_order),
                color_slot,
                space_role,
                total_clips,
                clips_24h,
                has_active_otp,
                last_clip_ms,
                last_seen_ms,
                latency_ms,
                score,
            });
        }

        // Apply Space role filter when Spaces is enabled and scoped to a single Space.
        let space_filtered: Vec<DeviceTabInfo> = if let Some(target_space) = space_filter {
            all_active_tabs
                .into_iter()
                .filter(|tab| tab.space_role.allows(target_space))
                .collect()
        } else {
            all_active_tabs
        };

        let mut devices: Vec<DeviceTabInfo> = Vec::new();
        let mut zero_clip_devices: Vec<DeviceTabInfo> = Vec::new();
        for tab in space_filtered {
            if tab.is_self || tab.is_pinned_tab || tab.total_clips > 0 {
                devices.push(tab);
            } else {
                zero_clip_devices.push(tab);
            }
        }

        devices.sort_by(|a, b| {
            b.is_pinned_tab
                .cmp(&a.is_pinned_tab)
                .then_with(|| {
                    if a.is_pinned_tab && b.is_pinned_tab {
                        a.pin_order.unwrap_or(u8::MAX).cmp(&b.pin_order.unwrap_or(u8::MAX))
                    } else {
                        std::cmp::Ordering::Equal
                    }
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
                .then_with(|| b.last_clip_ms.unwrap_or(0).cmp(&a.last_clip_ms.unwrap_or(0)))
                .then_with(|| a.device_id.cmp(&b.device_id))
        });

        zero_clip_devices.sort_by(|a, b| {
            b.online
                .cmp(&a.online)
                .then_with(|| a.display_name.cmp(&b.display_name))
                .then_with(|| a.device_id.cmp(&b.device_id))
        });

        // Collect archived/revoked devices that exist in `device_directory_cache` or have retained clips.
        let mut archived_ids: HashSet<DeviceId> = directory
            .iter()
            .filter_map(|(&id, entry)| (!active_ids.contains(&id) && entry.is_revoked).then_some(id))
            .collect();
        for (&id, row) in &activity_rows {
            if !active_ids.contains(&id) && row.total_clips > 0 {
                archived_ids.insert(id);
            }
        }

        let mut archived_devices: Vec<DeviceTabInfo> = archived_ids
            .into_iter()
            .map(|id| {
                let entry = directory.get(&id);
                let pref = prefs.get(&id);
                let stats = activity_rows.get(&id);
                let raw_name = entry
                    .map(|e| e.last_known_name.clone())
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| {
                        let hex_id = id.to_hex();
                        format!("Unknown Device · {}", &hex_id[..4.min(hex_id.len())])
                    });
                let local_alias = pref.and_then(|p| p.local_alias.clone());
                let display_name = local_alias
                    .clone()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| raw_name.clone());
                let color_slot = assign_device_color_slot(
                    &id.to_hex(),
                    &used_slots,
                    pref.and_then(|p| p.color_slot),
                );
                let total_clips = stats.map_or(0, |s| s.total_clips);
                let clips_24h = stats.map_or(0, |s| s.clips_24h);
                let last_clip_ms = stats.map(|s| s.last_clip_ms);
                let has_active_otp = stats.is_some_and(|s| s.has_active_otp);
                let score =
                    compute_device_tab_score(last_clip_ms, clips_24h, false, has_active_otp, now);

                DeviceTabInfo {
                    device_id: id,
                    display_name,
                    raw_device_name: raw_name,
                    local_alias,
                    platform: entry.map_or(PlatformKind::Headless, |e| e.platform),
                    is_self: false,
                    online: false,
                    is_revoked: true,
                    is_pinned_tab: pref.is_some_and(|p| p.is_pinned_tab),
                    pin_order: pref.and_then(|p| p.pin_order),
                    color_slot,
                    space_role: spaces
                        .device_roles
                        .get(&id.to_hex())
                        .copied()
                        .unwrap_or(DeviceSpaceRole::Dual),
                    total_clips,
                    clips_24h,
                    has_active_otp,
                    last_clip_ms,
                    last_seen_ms: entry.and_then(|e| e.last_seen_ms.or(e.revoked_at_ms)),
                    latency_ms: None,
                    score,
                }
            })
            .collect();
        if let Some(target_space) = space_filter {
            archived_devices.retain(|tab| tab.space_role.allows(target_space));
        }
        archived_devices.sort_by(|a, b| {
            b.total_clips
                .cmp(&a.total_clips)
                .then_with(|| b.last_clip_ms.unwrap_or(0).cmp(&a.last_clip_ms.unwrap_or(0)))
                .then_with(|| a.device_id.cmp(&b.device_id))
        });

        let (total_personal_clips, pinned_count) = self.storage.with_conn(|conn| {
            let now_i = now as i64;
            let (total, pinned): (i64, i64) = if let Some(sp) = space_filter {
                conn.query_row(
                    "SELECT COUNT(*), COALESCE(SUM(CASE WHEN is_pinned != 0 THEN 1 ELSE 0 END), 0)
                     FROM paste_items
                     WHERE is_deleted = 0 AND local_only_deleted = 0
                       AND space_id = ?2
                       AND (expires_at_ms IS NULL OR expires_at_ms > ?1)",
                    rusqlite::params![now_i, sp.as_u8() as i64],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?
            } else {
                conn.query_row(
                    "SELECT COUNT(*), COALESCE(SUM(CASE WHEN is_pinned != 0 THEN 1 ELSE 0 END), 0)
                     FROM paste_items
                     WHERE is_deleted = 0 AND local_only_deleted = 0
                       AND (expires_at_ms IS NULL OR expires_at_ms > ?1)",
                    rusqlite::params![now_i],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?
            };
            Ok((total.max(0) as usize, pinned.max(0) as usize))
        })?;

        let active_team_circles_count = self
            .storage
            .list_team_circles(true)?
            .into_iter()
            .filter(|c| c.expires_at_ms.is_none_or(|exp| exp > now))
            .count();
        let unread_team_inbox_count = self.count_unread_team_inbox(now)?;

        Ok(ShelfTabState {
            devices,
            archived_devices,
            zero_clip_devices,
            active_team_circles_count,
            unread_team_inbox_count,
            pinned_count,
            total_personal_clips,
            spaces_enabled: spaces.enabled,
            active_space,
            work_safe: spaces.work_safe,
        })
    }

    /// Zero-CBOR cross-device FTS5 hit count query resolving human-friendly device names.
    pub fn search_device_hit_counts(
        &self,
        query: &str,
        space_scope: Option<SpaceScope>,
    ) -> Result<Vec<DeviceHitCount>, EngineError> {
        let now = now_unix_ms();
        let spaces = self.spaces_runtime.state.read().expect("spaces lock");
        let effective_space = if spaces.enabled && spaces.work_safe {
            Some(SpaceId::Work)
        } else if spaces.enabled {
            space_scope.unwrap_or(spaces.active_scope).to_space_id()
        } else {
            None
        };
        drop(spaces);

        let raw_counts =
            self.storage
                .search_device_hit_counts(query, None, effective_space, now)?;
        let members = self.active_members();
        Ok(raw_counts
            .into_iter()
            .map(|(device_id, hit_count)| DeviceHitCount {
                device_name: self.storage.resolve_device_name(device_id, &members),
                device_id,
                hit_count,
            })
            .collect())
    }

    /// Updates local Quick Shelf device tab customization (alias, 8-slot color, pin status/order).
    pub fn set_device_tab_pref(
        &self,
        update: DeviceTabPrefUpdate,
    ) -> Result<DeviceTabPref, EngineError> {
        let mut pref = self
            .storage
            .get_device_tab_pref(update.device_id)?
            .unwrap_or(DeviceTabPref {
                device_id: update.device_id,
                local_alias: None,
                color_slot: None,
                is_pinned_tab: false,
                pin_order: None,
                updated_at_ms: now_unix_ms(),
            });

        if let Some(alias_opt) = update.local_alias {
            pref.local_alias = alias_opt
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
        }
        if let Some(slot_opt) = update.color_slot {
            pref.color_slot = slot_opt;
        }
        if let Some(pinned) = update.is_pinned_tab {
            pref.is_pinned_tab = pinned;
            if !pinned {
                pref.pin_order = None;
            }
        }
        if let Some(pin_order_opt) = update.pin_order {
            pref.pin_order = if pref.is_pinned_tab {
                pin_order_opt
            } else {
                None
            };
        }
        pref.updated_at_ms = now_unix_ms();
        self.storage.set_device_tab_pref(&pref)?;
        let saved = self
            .storage
            .get_device_tab_pref(update.device_id)?
            .unwrap_or(pref);
        Ok(saved)
    }
}
