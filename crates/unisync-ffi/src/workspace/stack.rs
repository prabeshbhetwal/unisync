//! Native in-memory Copied Stack & sequential paste backend for mobile FFI (`PRO-81`).
//!
//! Mirrors desktop `CopiedStack.tsx` / `paste_stack.rs` with full parity for FIFO/LIFO ordering,
//! Keep/Loop cycling, queue reordering, reverse, multi-step undo/redo, joined batch copy,
//! live Work Safe space filtering, and explicit vault/privacy lock redaction.
//!
//! Security & concurrency invariants:
//! - Strictly in-memory: stack sessions, queue entries, and undo/redo history are NEVER persisted
//!   to disk or synced over CRDT.
//! - Zero stored clip content: `StackEntryRef`, `StagedRef`, `UndoSnapshot`, and `StackSession`
//!   store ONLY ephemeral scoped IDs, real `PasteRecord` UUIDs, timestamps, and mode flags —
//!   NEVER clip text, preview strings, OTP codes, filenames, or payload bytes. Live metadata is
//!   resolved on demand from `UniSyncEngine`.
//! - Lock-safe: `STACK_SESSIONS` mutex is NEVER held across `.await` points or nested around
//!   `engine.storage()` locks, recovers cleanly from poisoning, and scopes sessions per engine
//!   instance via `Arc` pointer + `Weak<UniSyncEngine>` guard.
//! - Vault/privacy lock safe: when locked, `stack.state` emits a fully redacted snapshot with
//!   zero clip IDs or previews, and all content-resolving/mutating ops fail closed with
//!   `stack_locked`.

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};
use std::time::{SystemTime, UNIX_EPOCH};
use unisync_core::UniSyncEngine;
use unisync_protocol::{DeviceId, PasteRecord, PasteType};
use uuid::Uuid;

/// Maximum entries allowed in a single in-memory Copied Stack session.
const MAX_QUEUE_ITEMS: usize = 500;
/// Maximum multi-step undo/redo snapshots retained per session.
const MAX_UNDO_DEPTH: usize = 32;
/// Maximum UTF-8 characters emitted in `StackItemDto::preview_text`.
const MAX_PREVIEW_CHARS: usize = 500;
/// Maximum byte length accepted for custom `stack.join` separators.
const MAX_SEPARATOR_BYTES: usize = 64;

/// Current Unix epoch time in milliseconds (`u64`).
fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Queue ordering mode matching desktop `PasteStackMode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum StackMode {
    /// First In, First Out (default for sequential form filling).
    #[default]
    Fifo,
    /// Last In, First Out (stack pop order).
    Lifo,
}

impl StackMode {
    fn flipped(self) -> Self {
        match self {
            Self::Fifo => Self::Lifo,
            Self::Lifo => Self::Fifo,
        }
    }
}

/// Ephemeral in-memory queue entry reference.
/// Stores ONLY IDs and enqueue timestamp — NEVER clip text, bytes, or payloads.
#[derive(Debug, Clone, PartialEq, Eq)]
struct StackEntryRef {
    entry_id: String,
    clip_id: Uuid,
    enqueued_at_ms: u64,
}

/// Ephemeral reference to the most recently staged clip.
/// Stores ONLY IDs and timestamps — NEVER clip content.
#[derive(Debug, Clone, PartialEq, Eq)]
struct StagedRef {
    entry_id: String,
    clip_id: Uuid,
    enqueued_at_ms: u64,
    staged_at_ms: u64,
}

/// Multi-step undo/redo snapshot — stores ONLY IDs, ordering, and flags (zero clip content).
#[derive(Debug, Clone)]
struct UndoSnapshot {
    action: &'static str,
    armed: bool,
    mode: StackMode,
    keep_items: bool,
    cursor_index: usize,
    staged_count: u64,
    entries: VecDeque<StackEntryRef>,
    last_staged: Option<StagedRef>,
}

/// Pure lightweight copy of session references exported out of the session mutex before
/// reading `UniSyncEngine` storage or awaiting async engine calls.
#[derive(Debug, Clone)]
struct SessionRefs {
    session_id: String,
    armed: bool,
    locked: bool,
    lock_reason: Option<String>,
    mode: StackMode,
    keep_items: bool,
    cursor_index: usize,
    staged_count: u64,
    pop_entries: Vec<StackEntryRef>,
    last_staged: Option<StagedRef>,
    undo_depth: usize,
    redo_depth: usize,
    undo_label: Option<String>,
}

/// Ephemeral per-engine Copied Stack state machine.
struct StackSession {
    session_id: String,
    next_entry_seq: u64,
    armed: bool,
    locked: bool,
    lock_reason: Option<String>,
    mode: StackMode,
    keep_items: bool,
    cursor_index: usize,
    staged_count: u64,
    /// Entries stored in canonical enqueue order (`front` = oldest, `back` = newest).
    /// Active pop order is `entries.iter()` for `Fifo` and `entries.iter().rev()` for `Lifo`.
    entries: VecDeque<StackEntryRef>,
    last_staged: Option<StagedRef>,
    undo_stack: Vec<UndoSnapshot>,
    redo_stack: Vec<UndoSnapshot>,
}

impl StackSession {
    fn new() -> Self {
        Self {
            session_id: Self::generate_session_id(),
            next_entry_seq: 0,
            armed: false,
            locked: false,
            lock_reason: None,
            mode: StackMode::Fifo,
            keep_items: false,
            cursor_index: 0,
            staged_count: 0,
            entries: VecDeque::new(),
            last_staged: None,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
        }
    }

    fn generate_session_id() -> String {
        format!("stk_{}", Uuid::new_v4().simple())
    }

    fn rotate_session_id(&mut self) {
        self.session_id = Self::generate_session_id();
        self.next_entry_seq = 0;
    }

    fn alloc_entry(&mut self, clip_id: Uuid, enqueued_at_ms: u64) -> StackEntryRef {
        self.next_entry_seq = self.next_entry_seq.saturating_add(1);
        StackEntryRef {
            entry_id: format!("{}:e{}", self.session_id, self.next_entry_seq),
            clip_id,
            enqueued_at_ms,
        }
    }

    fn capture_snapshot(&self, action: &'static str) -> UndoSnapshot {
        UndoSnapshot {
            action,
            armed: self.armed,
            mode: self.mode,
            keep_items: self.keep_items,
            cursor_index: self.cursor_index,
            staged_count: self.staged_count,
            entries: self.entries.clone(),
            last_staged: self.last_staged.clone(),
        }
    }

    fn push_undo(&mut self, action: &'static str) {
        let snap = self.capture_snapshot(action);
        if self.undo_stack.len() >= MAX_UNDO_DEPTH {
            self.undo_stack.remove(0);
        }
        self.undo_stack.push(snap);
        self.redo_stack.clear();
    }

    fn apply_snapshot(&mut self, snap: UndoSnapshot) {
        self.armed = snap.armed;
        self.mode = snap.mode;
        self.keep_items = snap.keep_items;
        self.entries = snap.entries;
        self.staged_count = snap.staged_count;
        self.last_staged = snap.last_staged;
        self.cursor_index = snap.cursor_index;
        self.normalize_cursor();
    }

    fn adjust_cursor_after_remove(&mut self, removed_pop_idx: usize) {
        if self.entries.is_empty() || !self.keep_items {
            self.cursor_index = 0;
        } else if removed_pop_idx < self.cursor_index {
            self.cursor_index -= 1;
        } else if self.cursor_index >= self.entries.len() {
            self.cursor_index = 0;
        }
    }

    fn normalize_cursor(&mut self) {
        if !self.keep_items || self.entries.is_empty() {
            self.cursor_index = 0;
        } else if self.cursor_index >= self.entries.len() {
            self.cursor_index %= self.entries.len();
        }
    }

    fn wipe_all(&mut self, rotate_session: bool) -> usize {
        let cleared = self.entries.len();
        self.entries.clear();
        self.last_staged = None;
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.armed = false;
        self.cursor_index = 0;
        self.staged_count = 0;
        if rotate_session {
            self.rotate_session_id();
        }
        cleared
    }

    /// Returns queued entries in active pop order (`index 0` = `position 1`).
    fn entries_in_pop_order(&self) -> Vec<StackEntryRef> {
        match self.mode {
            StackMode::Fifo => self.entries.iter().cloned().collect(),
            StackMode::Lifo => self.entries.iter().rev().cloned().collect(),
        }
    }

    /// Replaces `self.entries` from a vector ordered in active pop order.
    fn set_from_pop_order(&mut self, mut pop_ordered: Vec<StackEntryRef>) {
        if self.mode == StackMode::Lifo {
            pop_ordered.reverse();
        }
        self.entries = VecDeque::from(pop_ordered);
    }

    fn export_refs(&self) -> SessionRefs {
        let pop_entries = if self.locked {
            Vec::new()
        } else {
            self.entries_in_pop_order()
        };
        let cursor_index = if self.locked || !self.keep_items || pop_entries.is_empty() {
            0
        } else {
            self.cursor_index % pop_entries.len()
        };
        SessionRefs {
            session_id: self.session_id.clone(),
            armed: if self.locked { false } else { self.armed },
            locked: self.locked,
            lock_reason: self.lock_reason.clone(),
            mode: self.mode,
            keep_items: self.keep_items,
            cursor_index,
            staged_count: if self.locked { 0 } else { self.staged_count },
            pop_entries,
            last_staged: if self.locked {
                None
            } else {
                self.last_staged.clone()
            },
            undo_depth: if self.locked {
                0
            } else {
                self.undo_stack.len()
            },
            redo_depth: if self.locked {
                0
            } else {
                self.redo_stack.len()
            },
            undo_label: if self.locked {
                None
            } else {
                self.undo_stack.last().map(|s| s.action.to_string())
            },
        }
    }
}

struct EngineStackSlot {
    engine_weak: Weak<UniSyncEngine>,
    session: StackSession,
}

static STACK_SESSIONS: OnceLock<Mutex<HashMap<usize, EngineStackSlot>>> = OnceLock::new();

fn lock_sessions() -> MutexGuard<'static, HashMap<usize, EngineStackSlot>> {
    STACK_SESSIONS
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

/// Runs a strictly synchronous closure against the engine-scoped [`StackSession`].
/// Never holds `STACK_SESSIONS` across `.await` or nested storage locks.
fn with_session<R>(engine: &Arc<UniSyncEngine>, f: impl FnOnce(&mut StackSession) -> R) -> R {
    let key = Arc::as_ptr(engine) as usize;
    let weak = Arc::downgrade(engine);
    let mut map = lock_sessions();
    // Lazily sweep sessions belonging to engines that have been dropped.
    map.retain(|_, slot| slot.engine_weak.strong_count() > 0);

    let needs_fresh = match map.get(&key) {
        Some(slot) => !Weak::ptr_eq(&slot.engine_weak, &weak),
        None => true,
    };
    if needs_fresh {
        map.insert(
            key,
            EngineStackSlot {
                engine_weak: weak,
                session: StackSession::new(),
            },
        );
    }
    let slot = map.get_mut(&key).expect("engine slot inserted above");
    f(&mut slot.session)
}

// =============================================================================
// Wire DTOs matching the shared `stack.*` JSON contract
// =============================================================================

#[derive(Debug, Clone, Serialize)]
struct StackItemDto {
    entry_id: String,
    clip_id: String,
    position: usize,
    is_next: bool,
    enqueued_at_ms: u64,
    available: bool,
    stale: bool,
    work_safe_hidden: bool,
    primary_type: String,
    preview_text: String,
    file_name: Option<String>,
    origin_device_name: String,
    source_app_name: Option<String>,
    is_code_snippet: bool,
    code_language: Option<String>,
    is_pinned: bool,
    is_otp: bool,
    is_expired: bool,
    expires_at_ms: Option<u64>,
    total_size_bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
struct StackStateDto {
    session_id: String,
    armed: bool,
    locked: bool,
    lock_reason: Option<String>,
    work_safe: bool,
    mode: StackMode,
    keep_items: bool,
    count: usize,
    cursor_index: usize,
    staged_count: u64,
    stale_count: usize,
    items: Vec<StackItemDto>,
    next_item: Option<StackItemDto>,
    last_staged: Option<StackItemDto>,
    last_staged_at_ms: Option<u64>,
    can_undo: bool,
    can_redo: bool,
    undo_depth: usize,
    redo_depth: usize,
    undo_label: Option<String>,
}

// =============================================================================
// Request arg structs
// =============================================================================

#[derive(Debug, Default, Deserialize)]
struct EmptyArgs {}

#[derive(Debug, Default, Deserialize)]
struct StateArgs {
    #[serde(default)]
    prune_stale: bool,
}

#[derive(Debug, Deserialize)]
struct LoadArgs {
    clip_ids: Vec<String>,
    #[serde(default)]
    mode: Option<StackMode>,
    #[serde(default = "default_true")]
    replace: bool,
}

#[derive(Debug, Deserialize)]
struct EnqueueArgs {
    clip_id: String,
    #[serde(default)]
    toggle: bool,
}

#[derive(Debug, Default, Deserialize)]
struct RemoveArgs {
    #[serde(default)]
    entry_id: Option<String>,
    #[serde(default)]
    clip_id: Option<String>,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ReorderDirection {
    Up,
    Down,
    Top,
    Bottom,
    Next,
}

#[derive(Debug, Default, Deserialize)]
struct ReorderArgs {
    #[serde(default)]
    entry_id: Option<String>,
    #[serde(default)]
    clip_id: Option<String>,
    #[serde(default)]
    from_index: Option<usize>,
    #[serde(default)]
    to_index: Option<usize>,
    #[serde(default)]
    direction: Option<ReorderDirection>,
}

#[derive(Debug, Default, Deserialize)]
struct SetModeArgs {
    #[serde(default)]
    mode: Option<StackMode>,
    #[serde(default)]
    flip_mode: Option<bool>,
    #[serde(default)]
    keep_items: Option<bool>,
    #[serde(default)]
    armed: Option<bool>,
}

#[derive(Debug, Default, Deserialize)]
struct PasteNextArgs {
    #[serde(default)]
    plain_text_only: bool,
    #[serde(default)]
    consume_otp: bool,
}

#[derive(Debug, Default, Deserialize)]
struct JoinArgs {
    #[serde(default)]
    separator: Option<String>,
    #[serde(default = "default_true")]
    clear: bool,
}

#[derive(Debug, Default, Deserialize)]
struct ClearArgs {
    #[serde(default)]
    reset_session: bool,
}

#[derive(Debug, Deserialize)]
struct LockArgs {
    #[serde(default = "default_true")]
    locked: bool,
    #[serde(default)]
    clear: bool,
    #[serde(default)]
    reason: Option<String>,
}

impl Default for LockArgs {
    fn default() -> Self {
        Self {
            locked: true,
            clear: false,
            reason: None,
        }
    }
}

fn default_true() -> bool {
    true
}

fn parse_args_or_default<T: DeserializeOwned + Default>(args: Value) -> Result<T, String> {
    match args {
        Value::Null => Ok(T::default()),
        Value::Object(_) => serde_json::from_value(args).map_err(|e| format!("invalid_args: {e}")),
        _ => Err("invalid_args: args must be a JSON object".into()),
    }
}

fn parse_required_args<T: DeserializeOwned>(args: Value) -> Result<T, String> {
    match args {
        Value::Object(_) => serde_json::from_value(args).map_err(|e| format!("invalid_args: {e}")),
        _ => Err("invalid_args: args must be a JSON object".into()),
    }
}

fn parse_clip_uuid(raw: &str) -> Result<Uuid, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("invalid_args: clip_id must not be empty".into());
    }
    Uuid::parse_str(trimmed)
        .map_err(|e| format!("invalid_args: invalid clip_id UUID '{trimmed}': {e}"))
}

// =============================================================================
// Live engine resolution (zero stored content, require_visible & expiry aware)
// =============================================================================

fn is_work_safe_active(engine: &UniSyncEngine) -> bool {
    let spaces = engine.get_spaces_state();
    spaces.enabled && spaces.work_safe
}

fn build_device_name_map(engine: &UniSyncEngine) -> HashMap<DeviceId, String> {
    let mut names = HashMap::new();
    let local = engine.local_profile();
    names.insert(local.device_id, local.device_name);
    for member in engine.active_members() {
        names.entry(member.device_id).or_insert(member.device_name);
    }
    names
}

fn resolve_device_name(device_names: &HashMap<DeviceId, String>, device_id: DeviceId) -> String {
    device_names
        .get(&device_id)
        .cloned()
        .unwrap_or_else(|| device_id.to_hex().chars().take(8).collect())
}

fn truncate_preview(raw: &str, max_chars: usize) -> String {
    let mut chars = raw.chars();
    let truncated: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{truncated}…")
    } else {
        truncated
    }
}

fn is_record_expired_otp(rec: &PasteRecord, now_ms: u64) -> bool {
    rec.otp_info.is_some() && rec.expires_at_ms.is_some_and(|exp| now_ms >= exp)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InvisibleReason {
    /// Storage reports the clip exists and is not deleted, tombstoned, or expired, so
    /// `crate::workspace::require_visible` rejected it due to Spaces scope or Work Safe
    /// (including Personal bridges excluded under Work Safe).
    SpaceOrWorkSafeHidden,
    ExpiredOtp,
    ExpiredNonOtp,
    /// Missing, globally deleted (`is_deleted = 1`), or locally tombstoned (`local_only_deleted = 1`).
    MissingOrDeleted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ClipCandidateStatus {
    Valid { is_otp: bool },
    MissingOrDeleted,
    ExpiredOtp,
    SpaceOrWorkSafeHidden,
}

/// Classifies why `crate::workspace::require_visible(engine, clip_id)` rejected `clip_id`,
/// using `engine.storage().is_clipboard_item_visible(clip_id)` to separate deleted/tombstoned/
/// expired storage states from Spaces-scope / Work-Safe hiding without ever bypassing the gate.
fn classify_invisible_clip(
    engine: &UniSyncEngine,
    clip_id: Uuid,
    now_ms: u64,
) -> Result<InvisibleReason, String> {
    let storage_visible = engine
        .storage()
        .is_clipboard_item_visible(clip_id)
        .map_err(|e| format!("storage_error: {e}"))?;
    if storage_visible {
        return Ok(InvisibleReason::SpaceOrWorkSafeHidden);
    }

    let rec = engine
        .storage()
        .get_item(clip_id)
        .map_err(|e| format!("storage_error: {e}"))?;
    if let Some(rec) = rec.filter(|r| !r.is_deleted) {
        if rec.expires_at_ms.is_some_and(|exp| now_ms >= exp) {
            if rec.otp_info.is_some() {
                return Ok(InvisibleReason::ExpiredOtp);
            }
            return Ok(InvisibleReason::ExpiredNonOtp);
        }
    }
    Ok(InvisibleReason::MissingOrDeleted)
}

/// Mandatory visibility classification gate for every stack operation.
/// Always calls `crate::workspace::require_visible(engine, clip_id)` first.
fn classify_clip(
    engine: &UniSyncEngine,
    clip_id: Uuid,
    now_ms: u64,
) -> Result<ClipCandidateStatus, String> {
    if crate::workspace::require_visible(engine, clip_id).is_err() {
        return match classify_invisible_clip(engine, clip_id, now_ms)? {
            InvisibleReason::SpaceOrWorkSafeHidden => {
                Ok(ClipCandidateStatus::SpaceOrWorkSafeHidden)
            }
            InvisibleReason::ExpiredOtp => Ok(ClipCandidateStatus::ExpiredOtp),
            InvisibleReason::ExpiredNonOtp | InvisibleReason::MissingOrDeleted => {
                Ok(ClipCandidateStatus::MissingOrDeleted)
            }
        };
    }

    let rec = engine
        .storage()
        .get_item(clip_id)
        .map_err(|e| format!("storage_error: {e}"))?;
    let Some(rec) = rec.filter(|r| !r.is_deleted) else {
        return Ok(ClipCandidateStatus::MissingOrDeleted);
    };
    if is_record_expired_otp(&rec, now_ms) {
        return Ok(ClipCandidateStatus::ExpiredOtp);
    }
    Ok(ClipCandidateStatus::Valid {
        is_otp: rec.otp_info.is_some(),
    })
}

#[allow(clippy::too_many_arguments)]
fn redacted_item_dto(
    entry_id: &str,
    clip_id: Uuid,
    enqueued_at_ms: u64,
    position: usize,
    stale: bool,
    work_safe_hidden: bool,
    is_otp: bool,
    is_expired: bool,
) -> StackItemDto {
    StackItemDto {
        entry_id: entry_id.to_string(),
        clip_id: clip_id.to_string(),
        position,
        is_next: false,
        enqueued_at_ms,
        available: false,
        stale,
        work_safe_hidden,
        primary_type: "Unknown".to_string(),
        preview_text: String::new(),
        file_name: None,
        origin_device_name: String::new(),
        source_app_name: None,
        is_code_snippet: false,
        code_language: None,
        is_pinned: false,
        is_otp,
        is_expired,
        expires_at_ms: None,
        total_size_bytes: 0,
    }
}

/// Hydrates a single [`StackItemDto`] live from `engine`, gated by
/// `crate::workspace::require_visible`. Any deleted, locally tombstoned, expired, out-of-Space-
/// scope, or Work-Safe-excluded (including Personal bridge) clip is always returned fully redacted
/// with `available: false` and empty preview/metadata.
#[allow(clippy::too_many_arguments)]
fn resolve_item_dto(
    engine: &UniSyncEngine,
    device_names: &HashMap<DeviceId, String>,
    entry_id: &str,
    clip_id: Uuid,
    enqueued_at_ms: u64,
    position: usize,
    is_next: bool,
    now_ms: u64,
) -> Result<StackItemDto, String> {
    if crate::workspace::require_visible(engine, clip_id).is_err() {
        return match classify_invisible_clip(engine, clip_id, now_ms)? {
            InvisibleReason::SpaceOrWorkSafeHidden => Ok(redacted_item_dto(
                entry_id,
                clip_id,
                enqueued_at_ms,
                position,
                false,
                true,
                false,
                false,
            )),
            InvisibleReason::ExpiredOtp => Ok(redacted_item_dto(
                entry_id,
                clip_id,
                enqueued_at_ms,
                position,
                false,
                false,
                true,
                true,
            )),
            InvisibleReason::ExpiredNonOtp => Ok(redacted_item_dto(
                entry_id,
                clip_id,
                enqueued_at_ms,
                position,
                true,
                false,
                false,
                true,
            )),
            InvisibleReason::MissingOrDeleted => Ok(redacted_item_dto(
                entry_id,
                clip_id,
                enqueued_at_ms,
                position,
                true,
                false,
                false,
                false,
            )),
        };
    }

    let rec = engine
        .storage()
        .get_item(clip_id)
        .map_err(|e| format!("storage_error: {e}"))?;
    let Some(rec) = rec.filter(|r| !r.is_deleted) else {
        return Ok(redacted_item_dto(
            entry_id,
            clip_id,
            enqueued_at_ms,
            position,
            true,
            false,
            false,
            false,
        ));
    };

    let blob_ref = rec.representations.iter().find_map(|r| r.blob_ref.as_ref());
    let file_name = blob_ref.and_then(|b| b.file_name.clone());
    let preview_text = rec
        .plain_text_preview()
        .map(|s| truncate_preview(&s, MAX_PREVIEW_CHARS))
        .unwrap_or_default();
    let origin_device_name = resolve_device_name(device_names, rec.origin_device_id);
    let is_otp = rec.otp_info.is_some();
    let is_expired = rec.expires_at_ms.is_some_and(|exp| now_ms >= exp);

    Ok(StackItemDto {
        entry_id: entry_id.to_string(),
        clip_id: clip_id.to_string(),
        position,
        is_next,
        enqueued_at_ms,
        available: true,
        stale: false,
        work_safe_hidden: false,
        primary_type: format!("{:?}", rec.primary_type),
        preview_text,
        file_name,
        origin_device_name,
        source_app_name: rec.source_app_name,
        is_code_snippet: rec.is_code_snippet,
        code_language: rec.code_language,
        is_pinned: rec.is_pinned,
        is_otp,
        is_expired,
        expires_at_ms: rec.expires_at_ms,
        total_size_bytes: rec.total_size_bytes,
    })
}

fn is_item_stageable(item: &StackItemDto) -> bool {
    item.available && !item.stale && !item.work_safe_hidden && !item.is_expired
}

/// Hydrates a [`StackStateDto`] from lightweight [`SessionRefs`] outside the session mutex.
/// When locked, returns a fully redacted snapshot without touching engine clip storage.
fn hydrate_state(
    engine: &UniSyncEngine,
    refs: &SessionRefs,
    now_ms: u64,
) -> Result<StackStateDto, String> {
    let work_safe = is_work_safe_active(engine);
    if refs.locked {
        return Ok(StackStateDto {
            session_id: refs.session_id.clone(),
            armed: false,
            locked: true,
            lock_reason: refs.lock_reason.clone(),
            work_safe,
            mode: refs.mode,
            keep_items: refs.keep_items,
            count: 0,
            cursor_index: 0,
            staged_count: 0,
            stale_count: 0,
            items: Vec::new(),
            next_item: None,
            last_staged: None,
            last_staged_at_ms: None,
            can_undo: false,
            can_redo: false,
            undo_depth: 0,
            redo_depth: 0,
            undo_label: None,
        });
    }

    let device_names = build_device_name_map(engine);
    let mut items = Vec::with_capacity(refs.pop_entries.len());
    let mut stale_count = 0usize;

    for (idx, entry) in refs.pop_entries.iter().enumerate() {
        let dto = resolve_item_dto(
            engine,
            &device_names,
            &entry.entry_id,
            entry.clip_id,
            entry.enqueued_at_ms,
            idx + 1,
            false,
            now_ms,
        )?;
        if dto.stale {
            stale_count += 1;
        }
        items.push(dto);
    }

    // Identify the exact next stageable item matching `paste_next` scan order.
    let next_idx = if items.is_empty() {
        None
    } else if refs.keep_items {
        let len = items.len();
        let start = refs.cursor_index % len;
        (0..len)
            .map(|offset| (start + offset) % len)
            .find(|&idx| is_item_stageable(&items[idx]))
    } else {
        items.iter().position(is_item_stageable)
    };

    let next_item = if let Some(idx) = next_idx {
        items[idx].is_next = true;
        Some(items[idx].clone())
    } else {
        None
    };

    let (last_staged, last_staged_at_ms) = match &refs.last_staged {
        Some(staged) => {
            if let Some(existing) = items.iter().find(|it| it.entry_id == staged.entry_id) {
                (Some(existing.clone()), Some(staged.staged_at_ms))
            } else {
                let dto = resolve_item_dto(
                    engine,
                    &device_names,
                    &staged.entry_id,
                    staged.clip_id,
                    staged.enqueued_at_ms,
                    0,
                    false,
                    now_ms,
                )?;
                (Some(dto), Some(staged.staged_at_ms))
            }
        }
        None => (None, None),
    };

    Ok(StackStateDto {
        session_id: refs.session_id.clone(),
        armed: refs.armed,
        locked: false,
        lock_reason: None,
        work_safe,
        mode: refs.mode,
        keep_items: refs.keep_items,
        count: items.len(),
        cursor_index: refs.cursor_index,
        staged_count: refs.staged_count,
        stale_count,
        items,
        next_item,
        last_staged,
        last_staged_at_ms,
        can_undo: refs.undo_depth > 0,
        can_redo: refs.redo_depth > 0,
        undo_depth: refs.undo_depth,
        redo_depth: refs.redo_depth,
        undo_label: refs.undo_label.clone(),
    })
}

/// Resolves full live text for `stack.join` (hydrating spilled UTF-8 text blobs on demand
/// without holding `STACK_SESSIONS`). Returns `Ok(None)` for pure binary media with no text.
async fn resolve_joinable_text(
    engine: &Arc<UniSyncEngine>,
    rec: &PasteRecord,
) -> Result<Option<String>, String> {
    for preferred in [PasteType::Text, PasteType::Url, PasteType::Color] {
        if let Some(rep) = rec.representations.iter().find(|r| r.rep_type == preferred) {
            if let Some(bytes) = &rep.inline_data {
                if let Ok(s) = std::str::from_utf8(bytes) {
                    return Ok(Some(s.to_string()));
                }
            }
            if rep.blob_ref.is_some() {
                if let Ok(bytes) = engine.load_representation_bytes(rec.id, rep, None).await {
                    if let Ok(s) = String::from_utf8(bytes) {
                        return Ok(Some(s));
                    }
                }
            }
        }
    }
    Ok(rec.plain_text_preview())
}

// =============================================================================
// Operation handlers
// =============================================================================

async fn handle_state(engine: Arc<UniSyncEngine>, args: Value) -> Result<Value, String> {
    let req: StateArgs = parse_args_or_default(args)?;
    let now_ms = now_unix_ms();

    let mut refs = with_session(&engine, |s| s.export_refs());
    if !refs.locked && req.prune_stale && !refs.pop_entries.is_empty() {
        let mut stale_ids = HashSet::new();
        for entry in &refs.pop_entries {
            if matches!(
                classify_clip(&engine, entry.clip_id, now_ms)?,
                ClipCandidateStatus::MissingOrDeleted
            ) {
                stale_ids.insert(entry.entry_id.clone());
            }
        }
        if !stale_ids.is_empty() {
            refs = with_session(&engine, |s| {
                if !s.locked {
                    s.entries.retain(|e| !stale_ids.contains(&e.entry_id));
                    s.normalize_cursor();
                }
                s.export_refs()
            });
        }
    }

    let state = hydrate_state(&engine, &refs, now_ms)?;
    Ok(json!({ "state": state }))
}

async fn handle_load(engine: Arc<UniSyncEngine>, args: Value) -> Result<Value, String> {
    let req: LoadArgs = parse_required_args(args)?;
    if req.clip_ids.len() > MAX_QUEUE_ITEMS {
        return Err(format!(
            "invalid_args: clip_ids exceeds maximum queue size ({MAX_QUEUE_ITEMS})"
        ));
    }

    // Fail fast if locked before touching storage.
    let is_locked = with_session(&engine, |s| s.locked);
    if is_locked {
        return Err("stack_locked: Copied Stack is locked".into());
    }

    let mut parsed_ids = Vec::with_capacity(req.clip_ids.len());
    for raw in &req.clip_ids {
        parsed_ids.push(parse_clip_uuid(raw)?);
    }

    let now_ms = now_unix_ms();

    let mut valid_ids = Vec::with_capacity(parsed_ids.len());
    let mut seen_in_batch = HashSet::new();
    let mut skipped_duplicates = 0usize;
    let mut rejected_missing = 0usize;
    let mut rejected_expired_otps = 0usize;
    let mut rejected_work_safe = 0usize;

    for clip_id in parsed_ids {
        if !seen_in_batch.insert(clip_id) {
            skipped_duplicates += 1;
            continue;
        }
        match classify_clip(&engine, clip_id, now_ms)? {
            ClipCandidateStatus::Valid { .. } => valid_ids.push(clip_id),
            ClipCandidateStatus::MissingOrDeleted => rejected_missing += 1,
            ClipCandidateStatus::ExpiredOtp => rejected_expired_otps += 1,
            ClipCandidateStatus::SpaceOrWorkSafeHidden => rejected_work_safe += 1,
        }
    }

    let (refs, loaded, extra_dups) = with_session(&engine, |s| -> Result<_, String> {
        if s.locked {
            return Err("stack_locked: Copied Stack is locked".into());
        }
        let mut loaded = 0usize;
        let mut existing_dups = 0usize;

        if req.replace {
            let mode_changed = req.mode.is_some_and(|m| m != s.mode);
            let will_change =
                !s.entries.is_empty() || !valid_ids.is_empty() || s.armed || mode_changed;
            if will_change {
                s.push_undo("load");
            }
            if let Some(mode) = req.mode {
                s.mode = mode;
            }
            s.entries.clear();
            s.last_staged = None;
            s.cursor_index = 0;

            for clip_id in valid_ids {
                let entry = s.alloc_entry(clip_id, now_ms);
                s.entries.push_back(entry);
                loaded += 1;
            }
            s.armed = loaded > 0;
        } else {
            let existing: HashSet<Uuid> = s.entries.iter().map(|e| e.clip_id).collect();
            let mut to_append = Vec::new();
            for clip_id in valid_ids {
                if existing.contains(&clip_id) {
                    existing_dups += 1;
                } else {
                    to_append.push(clip_id);
                }
            }
            if s.entries.len() + to_append.len() > MAX_QUEUE_ITEMS {
                return Err(format!(
                    "invalid_args: queue would exceed maximum size ({MAX_QUEUE_ITEMS})"
                ));
            }
            let mode_changed = req.mode.is_some_and(|m| m != s.mode);
            if !to_append.is_empty() || mode_changed {
                s.push_undo("load");
            }
            if let Some(mode) = req.mode {
                if s.mode != mode {
                    s.mode = mode;
                    s.cursor_index = 0;
                }
            }
            for clip_id in to_append {
                let entry = s.alloc_entry(clip_id, now_ms);
                s.entries.push_back(entry);
                loaded += 1;
            }
            if !s.entries.is_empty() {
                s.armed = true;
            }
            s.normalize_cursor();
        }

        Ok((s.export_refs(), loaded, existing_dups))
    })?;

    skipped_duplicates += extra_dups;
    let state = hydrate_state(&engine, &refs, now_ms)?;
    Ok(json!({
        "state": state,
        "loaded": loaded,
        "skipped_duplicates": skipped_duplicates,
        "rejected_missing": rejected_missing,
        "rejected_expired_otps": rejected_expired_otps,
        "rejected_work_safe": rejected_work_safe,
    }))
}

async fn handle_enqueue(engine: Arc<UniSyncEngine>, args: Value) -> Result<Value, String> {
    let req: EnqueueArgs = parse_required_args(args)?;
    let clip_id = parse_clip_uuid(&req.clip_id)?;
    let now_ms = now_unix_ms();

    // Atomic fast path for toggle-off (dequeue existing clip) without touching clip storage.
    if req.toggle {
        let dequeued = with_session(
            &engine,
            |s| -> Result<Option<(SessionRefs, String)>, String> {
                if s.locked {
                    return Err("stack_locked: Copied Stack is locked".into());
                }
                let mut pop_entries = s.entries_in_pop_order();
                let Some(pop_idx) = pop_entries.iter().position(|e| e.clip_id == clip_id) else {
                    return Ok(None);
                };
                s.push_undo("remove");
                let removed = pop_entries.remove(pop_idx);
                s.set_from_pop_order(pop_entries);
                s.adjust_cursor_after_remove(pop_idx);
                Ok(Some((s.export_refs(), removed.entry_id)))
            },
        )?;
        if let Some((refs, entry_id)) = dequeued {
            let state = hydrate_state(&engine, &refs, now_ms)?;
            return Ok(json!({
                "state": state,
                "action": "dequeued",
                "entry_id": entry_id,
            }));
        }
    } else if with_session(&engine, |s| s.locked) {
        return Err("stack_locked: Copied Stack is locked".into());
    }

    let status = classify_clip(&engine, clip_id, now_ms)?;

    let (refs, action, entry_id) = with_session(&engine, |s| -> Result<_, String> {
        if s.locked {
            return Err("stack_locked: Copied Stack is locked".into());
        }
        if req.toggle {
            let mut pop_entries = s.entries_in_pop_order();
            if let Some(pop_idx) = pop_entries.iter().position(|e| e.clip_id == clip_id) {
                s.push_undo("remove");
                let removed = pop_entries.remove(pop_idx);
                s.set_from_pop_order(pop_entries);
                s.adjust_cursor_after_remove(pop_idx);
                return Ok((s.export_refs(), "dequeued", Some(removed.entry_id)));
            }
        }

        // Enforce `require_visible` strictly before returning `already_queued` or inserting.
        match status {
            ClipCandidateStatus::MissingOrDeleted => {
                return Ok((s.export_refs(), "rejected_missing", None));
            }
            ClipCandidateStatus::ExpiredOtp => {
                return Ok((s.export_refs(), "rejected_expired_otp", None));
            }
            ClipCandidateStatus::SpaceOrWorkSafeHidden => {
                return Ok((s.export_refs(), "rejected_work_safe", None));
            }
            ClipCandidateStatus::Valid { .. } => {}
        }

        if let Some(existing) = s.entries.iter().find(|e| e.clip_id == clip_id) {
            let eid = existing.entry_id.clone();
            s.armed = true;
            return Ok((s.export_refs(), "already_queued", Some(eid)));
        }

        if s.entries.len() >= MAX_QUEUE_ITEMS {
            return Err(format!(
                "invalid_args: queue reached maximum size ({MAX_QUEUE_ITEMS})"
            ));
        }

        s.push_undo("enqueue");
        let entry = s.alloc_entry(clip_id, now_ms);
        let eid = entry.entry_id.clone();
        s.entries.push_back(entry);
        s.armed = true;
        s.normalize_cursor();
        Ok((s.export_refs(), "enqueued", Some(eid)))
    })?;

    let state = hydrate_state(&engine, &refs, now_ms)?;
    Ok(json!({
        "state": state,
        "action": action,
        "entry_id": entry_id,
    }))
}

async fn handle_remove(engine: Arc<UniSyncEngine>, args: Value) -> Result<Value, String> {
    let req: RemoveArgs = parse_required_args(args)?;
    let entry_id = req
        .entry_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let clip_id = match req.clip_id.as_deref() {
        Some(raw) if !raw.trim().is_empty() => Some(parse_clip_uuid(raw)?),
        _ => None,
    };
    if entry_id.is_none() && clip_id.is_none() {
        return Err("invalid_args: either entry_id or clip_id is required".into());
    }

    let now_ms = now_unix_ms();
    let (refs, removed) = with_session(&engine, |s| -> Result<_, String> {
        if s.locked {
            return Err("stack_locked: Copied Stack is locked".into());
        }
        let mut pop_entries = s.entries_in_pop_order();
        let target_pop_idx = if let Some(ref eid) = entry_id {
            pop_entries.iter().position(|e| &e.entry_id == eid)
        } else if let Some(cid) = clip_id {
            pop_entries.iter().position(|e| e.clip_id == cid)
        } else {
            None
        };

        let Some(pop_idx) = target_pop_idx else {
            return Ok((s.export_refs(), false));
        };

        s.push_undo("remove");
        pop_entries.remove(pop_idx);
        s.set_from_pop_order(pop_entries);
        s.adjust_cursor_after_remove(pop_idx);

        Ok((s.export_refs(), true))
    })?;

    let state = hydrate_state(&engine, &refs, now_ms)?;
    Ok(json!({
        "state": state,
        "removed": removed,
    }))
}

async fn handle_reorder(engine: Arc<UniSyncEngine>, args: Value) -> Result<Value, String> {
    let req: ReorderArgs = parse_required_args(args)?;
    let entry_id = req
        .entry_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let clip_id = match req.clip_id.as_deref() {
        Some(raw) if !raw.trim().is_empty() => Some(parse_clip_uuid(raw)?),
        _ => None,
    };

    if entry_id.is_none() && clip_id.is_none() && req.from_index.is_none() {
        return Err("invalid_args: entry_id, clip_id, or from_index is required".into());
    }
    if req.direction.is_none() && req.to_index.is_none() {
        return Err("invalid_args: direction or to_index is required".into());
    }
    if req.direction.is_some() && req.to_index.is_some() {
        return Err("invalid_args: specify either direction or to_index, not both".into());
    }

    let now_ms = now_unix_ms();
    let (refs, moved) = with_session(&engine, |s| -> Result<_, String> {
        if s.locked {
            return Err("stack_locked: Copied Stack is locked".into());
        }
        let len = s.entries.len();
        if len == 0 {
            if req.from_index.is_some() || req.to_index.is_some() {
                return Err("invalid_args: cannot index into empty stack".into());
            }
            return Ok((s.export_refs(), false));
        }

        let mut pop_entries = s.entries_in_pop_order();
        let from_pop = if let Some(ref eid) = entry_id {
            match pop_entries.iter().position(|e| &e.entry_id == eid) {
                Some(idx) => idx,
                None => return Ok((s.export_refs(), false)),
            }
        } else if let Some(cid) = clip_id {
            match pop_entries.iter().position(|e| e.clip_id == cid) {
                Some(idx) => idx,
                None => return Ok((s.export_refs(), false)),
            }
        } else if let Some(idx) = req.from_index {
            if idx >= len {
                return Err(format!(
                    "invalid_args: from_index {idx} out of bounds (len {len})"
                ));
            }
            idx
        } else {
            unreachable!("validated above")
        };

        let to_pop = if let Some(idx) = req.to_index {
            if idx >= len {
                return Err(format!(
                    "invalid_args: to_index {idx} out of bounds (len {len})"
                ));
            }
            idx
        } else if let Some(dir) = req.direction {
            match dir {
                ReorderDirection::Up => from_pop.saturating_sub(1),
                ReorderDirection::Down => (from_pop + 1).min(len - 1),
                ReorderDirection::Top => 0,
                ReorderDirection::Bottom => len - 1,
                ReorderDirection::Next => {
                    if s.keep_items {
                        s.cursor_index % len
                    } else {
                        0
                    }
                }
            }
        } else {
            unreachable!("validated above")
        };

        if from_pop == to_pop {
            return Ok((s.export_refs(), false));
        }

        s.push_undo("reorder");
        let item = pop_entries.remove(from_pop);
        pop_entries.insert(to_pop, item);
        s.set_from_pop_order(pop_entries);
        s.normalize_cursor();
        Ok((s.export_refs(), true))
    })?;

    let state = hydrate_state(&engine, &refs, now_ms)?;
    Ok(json!({
        "state": state,
        "moved": moved,
    }))
}

async fn handle_reverse(engine: Arc<UniSyncEngine>, args: Value) -> Result<Value, String> {
    // Reject non-object/non-null args cleanly.
    let _: EmptyArgs = parse_args_or_default(args)?;
    let now_ms = now_unix_ms();

    let (refs, reversed) = with_session(&engine, |s| -> Result<_, String> {
        if s.locked {
            return Err("stack_locked: Copied Stack is locked".into());
        }
        if s.entries.len() <= 1 {
            return Ok((s.export_refs(), false));
        }
        s.push_undo("reverse");
        let mut pop_entries = s.entries_in_pop_order();
        pop_entries.reverse();
        s.set_from_pop_order(pop_entries);
        s.cursor_index = 0;
        Ok((s.export_refs(), true))
    })?;

    let state = hydrate_state(&engine, &refs, now_ms)?;
    Ok(json!({
        "state": state,
        "reversed": reversed,
    }))
}

async fn handle_set_mode(engine: Arc<UniSyncEngine>, args: Value) -> Result<Value, String> {
    let req: SetModeArgs = parse_args_or_default(args)?;
    let now_ms = now_unix_ms();

    let refs = with_session(&engine, |s| -> Result<_, String> {
        if s.locked {
            return Err("stack_locked: Copied Stack is locked".into());
        }
        let target_mode = if let Some(mode) = req.mode {
            mode
        } else if req.flip_mode.unwrap_or(false) {
            s.mode.flipped()
        } else {
            s.mode
        };
        let target_keep = req.keep_items.unwrap_or(s.keep_items);
        let target_armed = req.armed.unwrap_or(s.armed);

        let mode_changed = target_mode != s.mode;
        let keep_changed = target_keep != s.keep_items;
        let armed_changed = target_armed != s.armed;

        if mode_changed || keep_changed || armed_changed {
            s.push_undo("set_mode");
            s.mode = target_mode;
            s.keep_items = target_keep;
            s.armed = target_armed;
            if mode_changed || !s.keep_items {
                s.cursor_index = 0;
            } else {
                s.normalize_cursor();
            }
        }
        Ok(s.export_refs())
    })?;

    let state = hydrate_state(&engine, &refs, now_ms)?;
    Ok(json!({ "state": state }))
}

async fn handle_paste_next(engine: Arc<UniSyncEngine>, args: Value) -> Result<Value, String> {
    let req: PasteNextArgs = parse_args_or_default(args)?;
    let now_ms = now_unix_ms();

    // Step 1: Export candidate IDs under a brief synchronous lock.
    let pre = with_session(&engine, |s| -> Result<_, String> {
        if s.locked {
            return Err("stack_locked: Copied Stack is locked".into());
        }
        Ok((s.session_id.clone(), s.entries_in_pop_order()))
    })?;
    let (captured_session_id, candidates) = pre;

    // Step 2: Classify every candidate via `require_visible` with NO session lock held.
    let mut statuses: HashMap<String, ClipCandidateStatus> =
        HashMap::with_capacity(candidates.len());
    for entry in &candidates {
        let status = classify_clip(&engine, entry.clip_id, now_ms)?;
        statuses.insert(entry.entry_id.clone(), status);
    }

    // Step 3: Apply the pop/advance/prune transaction atomically under a brief synchronous lock.
    struct PasteTxOutcome {
        refs: SessionRefs,
        staged_entry: Option<(StackEntryRef, usize, bool)>,
        skipped_expired_otps: usize,
        skipped_stale: usize,
        skipped_work_safe: usize,
        auto_disarmed: bool,
        wrapped: bool,
    }

    let tx = with_session(&engine, |s| -> Result<PasteTxOutcome, String> {
        if s.locked {
            return Err("stack_locked: Copied Stack is locked".into());
        }
        if s.session_id != captured_session_id {
            return Ok(PasteTxOutcome {
                refs: s.export_refs(),
                staged_entry: None,
                skipped_expired_otps: 0,
                skipped_stale: 0,
                skipped_work_safe: 0,
                auto_disarmed: false,
                wrapped: false,
            });
        }

        let pop_entries = s.entries_in_pop_order();
        let len = pop_entries.len();
        let mut skipped_expired_otps = 0usize;
        let mut skipped_stale = 0usize;
        let mut skipped_work_safe = 0usize;
        let mut remove_ids: HashSet<String> = HashSet::new();
        let mut winner: Option<(StackEntryRef, bool, bool)> = None;

        if len > 0 {
            let start = if s.keep_items {
                s.cursor_index % len
            } else {
                0
            };
            for offset in 0..len {
                let idx = if s.keep_items {
                    (start + offset) % len
                } else {
                    offset
                };
                let candidate = &pop_entries[idx];
                match statuses.get(&candidate.entry_id).copied() {
                    Some(ClipCandidateStatus::MissingOrDeleted) => {
                        remove_ids.insert(candidate.entry_id.clone());
                        skipped_stale += 1;
                    }
                    Some(ClipCandidateStatus::ExpiredOtp) => {
                        remove_ids.insert(candidate.entry_id.clone());
                        skipped_expired_otps += 1;
                    }
                    Some(ClipCandidateStatus::SpaceOrWorkSafeHidden) => {
                        // Never permanently delete clips hidden by Spaces scope or Work Safe.
                        skipped_work_safe += 1;
                    }
                    Some(ClipCandidateStatus::Valid { is_otp }) => {
                        let scan_wrapped = s.keep_items && (start + offset >= len);
                        winner = Some((candidate.clone(), is_otp, scan_wrapped));
                        break;
                    }
                    None => {
                        // Concurrently appended entry not inspected in step 2; stop scanning safely.
                        break;
                    }
                }
            }
        }

        let mut auto_disarmed = false;
        let mut wrapped = false;
        let mut staged_entry: Option<(StackEntryRef, usize, bool)> = None;

        if !s.keep_items {
            if let Some((entry, is_otp, _)) = winner {
                s.push_undo("paste_next");
                remove_ids.insert(entry.entry_id.clone());
                s.entries.retain(|e| !remove_ids.contains(&e.entry_id));
                s.cursor_index = 0;
                s.staged_count = s.staged_count.saturating_add(1);
                s.last_staged = Some(StagedRef {
                    entry_id: entry.entry_id.clone(),
                    clip_id: entry.clip_id,
                    enqueued_at_ms: entry.enqueued_at_ms,
                    staged_at_ms: now_ms,
                });
                if s.entries.is_empty() && s.armed {
                    s.armed = false;
                    auto_disarmed = true;
                }
                staged_entry = Some((entry, 0, is_otp));
            } else {
                if !remove_ids.is_empty() {
                    s.push_undo("paste_next");
                    s.entries.retain(|e| !remove_ids.contains(&e.entry_id));
                }
                s.cursor_index = 0;
                if s.entries.is_empty() && s.armed {
                    s.armed = false;
                    auto_disarmed = true;
                }
            }
        } else if let Some((entry, is_otp, scan_wrapped)) = winner {
            s.push_undo("paste_next");
            if !remove_ids.is_empty() {
                s.entries.retain(|e| !remove_ids.contains(&e.entry_id));
            }
            let remaining_pop = s.entries_in_pop_order();
            let pos_idx = remaining_pop
                .iter()
                .position(|e| e.entry_id == entry.entry_id)
                .unwrap_or(0);
            let new_len = remaining_pop.len().max(1);
            wrapped = scan_wrapped || pos_idx + 1 >= new_len;
            s.cursor_index = (pos_idx + 1) % new_len;
            s.staged_count = s.staged_count.saturating_add(1);
            s.last_staged = Some(StagedRef {
                entry_id: entry.entry_id.clone(),
                clip_id: entry.clip_id,
                enqueued_at_ms: entry.enqueued_at_ms,
                staged_at_ms: now_ms,
            });
            staged_entry = Some((entry, pos_idx + 1, is_otp));
        } else {
            if !remove_ids.is_empty() {
                s.push_undo("paste_next");
                s.entries.retain(|e| !remove_ids.contains(&e.entry_id));
            }
            s.normalize_cursor();
            if s.entries.is_empty() && s.armed {
                s.armed = false;
                auto_disarmed = true;
            }
        }

        Ok(PasteTxOutcome {
            refs: s.export_refs(),
            staged_entry,
            skipped_expired_otps,
            skipped_stale,
            skipped_work_safe,
            auto_disarmed,
            wrapped,
        })
    })?;

    // Step 4: Resolve `staged` live via `require_visible` BEFORE optional OTP burn so the caller
    // receives the code to copy to the OS clipboard, then execute async `consume_otp` with NO
    // mutex held.
    let device_names = build_device_name_map(&engine);
    let staged_dto = match &tx.staged_entry {
        Some((entry, position, _)) => {
            let dto = resolve_item_dto(
                &engine,
                &device_names,
                &entry.entry_id,
                entry.clip_id,
                entry.enqueued_at_ms,
                *position,
                false,
                now_ms,
            )?;
            if dto.available {
                Some(dto)
            } else {
                // Clip became invisible between classification and staging — never stage it.
                None
            }
        }
        None => None,
    };

    if req.consume_otp && staged_dto.is_some() {
        if let Some((entry, _, true)) = &tx.staged_entry {
            let burn = engine.otp_config().burn_after_paste;
            let _ = engine.consume_otp(entry.clip_id, burn).await;
        }
    }

    let state = hydrate_state(&engine, &tx.refs, now_ms)?;
    Ok(json!({
        "state": state,
        "staged": staged_dto,
        "plain_text_only": req.plain_text_only,
        "skipped_expired_otps": tx.skipped_expired_otps,
        "skipped_stale": tx.skipped_stale,
        "skipped_work_safe": tx.skipped_work_safe,
        "auto_disarmed": tx.auto_disarmed,
        "wrapped": tx.wrapped,
    }))
}

async fn handle_peek(engine: Arc<UniSyncEngine>, args: Value) -> Result<Value, String> {
    let _: EmptyArgs = parse_args_or_default(args)?;
    let now_ms = now_unix_ms();

    let refs = with_session(&engine, |s| -> Result<_, String> {
        if s.locked {
            return Err("stack_locked: Copied Stack is locked".into());
        }
        Ok(s.export_refs())
    })?;

    let state = hydrate_state(&engine, &refs, now_ms)?;
    let next_item = state.next_item.clone();
    Ok(json!({
        "state": state,
        "next_item": next_item,
    }))
}

async fn handle_join(engine: Arc<UniSyncEngine>, args: Value) -> Result<Value, String> {
    let req: JoinArgs = parse_args_or_default(args)?;
    let separator = req.separator.unwrap_or_else(|| "\n".to_string());
    if separator.len() > MAX_SEPARATOR_BYTES {
        return Err(format!(
            "invalid_args: separator exceeds maximum length ({MAX_SEPARATOR_BYTES} bytes)"
        ));
    }

    let now_ms = now_unix_ms();
    let (captured_session_id, pop_entries) = with_session(&engine, |s| -> Result<_, String> {
        if s.locked {
            return Err("stack_locked: Copied Stack is locked".into());
        }
        Ok((s.session_id.clone(), s.entries_in_pop_order()))
    })?;

    // Resolve all texts on demand from engine (gated by `require_visible`) with NO session lock held.
    let mut parts = Vec::with_capacity(pop_entries.len());
    let mut ordered_clip_ids = Vec::with_capacity(pop_entries.len());
    let mut remove_on_clear: HashSet<String> = HashSet::new();
    let mut skipped_expired_otps = 0usize;
    let mut skipped_stale = 0usize;
    let mut skipped_non_text = 0usize;
    let mut skipped_work_safe = 0usize;

    for entry in &pop_entries {
        match classify_clip(&engine, entry.clip_id, now_ms)? {
            ClipCandidateStatus::MissingOrDeleted => {
                skipped_stale += 1;
                remove_on_clear.insert(entry.entry_id.clone());
                continue;
            }
            ClipCandidateStatus::SpaceOrWorkSafeHidden => {
                // Preserve clips hidden by current Spaces scope or Work Safe intact.
                skipped_work_safe += 1;
                continue;
            }
            ClipCandidateStatus::ExpiredOtp => {
                skipped_expired_otps += 1;
                remove_on_clear.insert(entry.entry_id.clone());
                continue;
            }
            ClipCandidateStatus::Valid { .. } => {}
        }

        let rec = engine
            .storage()
            .get_item(entry.clip_id)
            .map_err(|e| format!("storage_error: {e}"))?;
        let Some(rec) = rec.filter(|r| !r.is_deleted) else {
            skipped_stale += 1;
            remove_on_clear.insert(entry.entry_id.clone());
            continue;
        };
        match resolve_joinable_text(&engine, &rec).await? {
            Some(text) => {
                // Re-verify `require_visible` after async blob load before emitting text or clip_id.
                if crate::workspace::require_visible(&engine, entry.clip_id).is_err() {
                    match classify_invisible_clip(&engine, entry.clip_id, now_ms)? {
                        InvisibleReason::SpaceOrWorkSafeHidden => skipped_work_safe += 1,
                        InvisibleReason::ExpiredOtp => {
                            skipped_expired_otps += 1;
                            remove_on_clear.insert(entry.entry_id.clone());
                        }
                        InvisibleReason::ExpiredNonOtp | InvisibleReason::MissingOrDeleted => {
                            skipped_stale += 1;
                            remove_on_clear.insert(entry.entry_id.clone());
                        }
                    }
                    continue;
                }
                parts.push(text);
                ordered_clip_ids.push(entry.clip_id.to_string());
                remove_on_clear.insert(entry.entry_id.clone());
            }
            None => {
                skipped_non_text += 1;
            }
        }
    }

    let joined_count = parts.len();
    let joined_text = parts.join(&separator);

    let refs = with_session(&engine, |s| -> Result<_, String> {
        if s.locked {
            return Err("stack_locked: Copied Stack is locked".into());
        }
        if req.clear
            && joined_count > 0
            && s.session_id == captured_session_id
            && s.entries
                .iter()
                .any(|e| remove_on_clear.contains(&e.entry_id))
        {
            s.push_undo("join");
            s.entries.retain(|e| !remove_on_clear.contains(&e.entry_id));
            if let Some(ref staged) = s.last_staged {
                if remove_on_clear.contains(&staged.entry_id) {
                    s.last_staged = None;
                }
            }
            s.normalize_cursor();
            if s.entries.is_empty() {
                s.cursor_index = 0;
                s.last_staged = None;
                s.armed = false;
            }
        }
        Ok(s.export_refs())
    })?;

    let state = hydrate_state(&engine, &refs, now_ms)?;
    Ok(json!({
        "state": state,
        "joined_text": joined_text,
        "joined_count": joined_count,
        "ordered_clip_ids": ordered_clip_ids,
        "skipped_expired_otps": skipped_expired_otps,
        "skipped_stale": skipped_stale,
        "skipped_non_text": skipped_non_text,
        "skipped_work_safe": skipped_work_safe,
    }))
}

async fn handle_undo(engine: Arc<UniSyncEngine>, args: Value) -> Result<Value, String> {
    let _: EmptyArgs = parse_args_or_default(args)?;
    let now_ms = now_unix_ms();

    let (refs, undone, action) = with_session(&engine, |s| -> Result<_, String> {
        if s.locked {
            return Err("stack_locked: Copied Stack is locked".into());
        }
        let Some(prev) = s.undo_stack.pop() else {
            return Ok((s.export_refs(), false, None));
        };
        let label = prev.action;
        let redo_snap = s.capture_snapshot(label);
        if s.redo_stack.len() >= MAX_UNDO_DEPTH {
            s.redo_stack.remove(0);
        }
        s.redo_stack.push(redo_snap);
        s.apply_snapshot(prev);
        Ok((s.export_refs(), true, Some(label)))
    })?;

    let state = hydrate_state(&engine, &refs, now_ms)?;
    Ok(json!({
        "state": state,
        "undone": undone,
        "action": action,
    }))
}

async fn handle_redo(engine: Arc<UniSyncEngine>, args: Value) -> Result<Value, String> {
    let _: EmptyArgs = parse_args_or_default(args)?;
    let now_ms = now_unix_ms();

    let (refs, redone, action) = with_session(&engine, |s| -> Result<_, String> {
        if s.locked {
            return Err("stack_locked: Copied Stack is locked".into());
        }
        let Some(next) = s.redo_stack.pop() else {
            return Ok((s.export_refs(), false, None));
        };
        let label = next.action;
        let undo_snap = s.capture_snapshot(label);
        if s.undo_stack.len() >= MAX_UNDO_DEPTH {
            s.undo_stack.remove(0);
        }
        s.undo_stack.push(undo_snap);
        s.apply_snapshot(next);
        Ok((s.export_refs(), true, Some(label)))
    })?;

    let state = hydrate_state(&engine, &refs, now_ms)?;
    Ok(json!({
        "state": state,
        "redone": redone,
        "action": action,
    }))
}

async fn handle_clear(engine: Arc<UniSyncEngine>, args: Value) -> Result<Value, String> {
    let req: ClearArgs = parse_args_or_default(args)?;
    let now_ms = now_unix_ms();

    let (refs, cleared_count) = with_session(&engine, |s| {
        if s.locked {
            // Allowed while locked to ensure sensitive references can always be wiped cleanly;
            // report `0` to avoid leaking pre-lock queue size while locked.
            let _ = s.wipe_all(true);
            return (s.export_refs(), 0);
        }
        if req.reset_session {
            let cleared = s.wipe_all(true);
            return (s.export_refs(), cleared);
        }
        let cleared = s.entries.len();
        if !s.entries.is_empty() || s.armed || s.last_staged.is_some() {
            s.push_undo("clear");
        }
        s.entries.clear();
        s.cursor_index = 0;
        s.last_staged = None;
        s.armed = false;
        (s.export_refs(), cleared)
    });

    let state = hydrate_state(&engine, &refs, now_ms)?;
    Ok(json!({
        "state": state,
        "cleared_count": cleared_count,
    }))
}

async fn handle_lock(engine: Arc<UniSyncEngine>, args: Value) -> Result<Value, String> {
    let req: LockArgs = parse_args_or_default(args)?;
    let now_ms = now_unix_ms();

    let refs = with_session(&engine, |s| {
        s.locked = req.locked;
        if req.locked {
            s.lock_reason = req.reason.filter(|r| !r.trim().is_empty());
            if req.clear {
                let _ = s.wipe_all(true);
            }
        } else {
            s.lock_reason = None;
        }
        s.export_refs()
    });

    let state = hydrate_state(&engine, &refs, now_ms)?;
    Ok(json!({ "state": state }))
}

async fn handle_prune(engine: Arc<UniSyncEngine>, args: Value) -> Result<Value, String> {
    let _: EmptyArgs = parse_args_or_default(args)?;
    let now_ms = now_unix_ms();

    let (captured_session_id, entries) = with_session(&engine, |s| -> Result<_, String> {
        if s.locked {
            return Err("stack_locked: Copied Stack is locked".into());
        }
        Ok((s.session_id.clone(), s.entries_in_pop_order()))
    })?;

    let mut stale_ids = HashSet::new();
    let mut expired_otp_ids = HashSet::new();
    for entry in &entries {
        match classify_clip(&engine, entry.clip_id, now_ms)? {
            ClipCandidateStatus::MissingOrDeleted => {
                stale_ids.insert(entry.entry_id.clone());
            }
            ClipCandidateStatus::ExpiredOtp => {
                expired_otp_ids.insert(entry.entry_id.clone());
            }
            ClipCandidateStatus::SpaceOrWorkSafeHidden | ClipCandidateStatus::Valid { .. } => {}
        }
    }

    let (refs, pruned_stale, pruned_expired_otps) =
        with_session(&engine, |s| -> Result<_, String> {
            if s.locked {
                return Err("stack_locked: Copied Stack is locked".into());
            }
            if s.session_id != captured_session_id
                || (stale_ids.is_empty() && expired_otp_ids.is_empty())
            {
                return Ok((s.export_refs(), 0, 0));
            }
            let mut removed_stale = 0usize;
            let mut removed_expired = 0usize;
            let will_remove = s
                .entries
                .iter()
                .any(|e| stale_ids.contains(&e.entry_id) || expired_otp_ids.contains(&e.entry_id));
            if will_remove {
                s.push_undo("prune");
                s.entries.retain(|e| {
                    if stale_ids.contains(&e.entry_id) {
                        removed_stale += 1;
                        false
                    } else if expired_otp_ids.contains(&e.entry_id) {
                        removed_expired += 1;
                        false
                    } else {
                        true
                    }
                });
                s.normalize_cursor();
            }
            Ok((s.export_refs(), removed_stale, removed_expired))
        })?;

    let state = hydrate_state(&engine, &refs, now_ms)?;
    Ok(json!({
        "state": state,
        "pruned_stale": pruned_stale,
        "pruned_expired_otps": pruned_expired_otps,
    }))
}

/// Workspace dispatcher entrypoint for `"stack.<op>"`.
///
/// `op` is the suffix after `"stack."` (e.g. `"state"`, `"load"`, `"enqueue"`, `"paste_next"`).
/// Always returns a JSON object (`serde_json::Value::Object`) on success.
pub(crate) async fn handle(
    engine: std::sync::Arc<unisync_core::UniSyncEngine>,
    op: &str,
    args: serde_json::Value,
) -> Result<serde_json::Value, String> {
    match op {
        "state" => handle_state(engine, args).await,
        "load" => handle_load(engine, args).await,
        "enqueue" => handle_enqueue(engine, args).await,
        "remove" => handle_remove(engine, args).await,
        "reorder" => handle_reorder(engine, args).await,
        "reverse" => handle_reverse(engine, args).await,
        "set_mode" => handle_set_mode(engine, args).await,
        "paste_next" => handle_paste_next(engine, args).await,
        "peek" => handle_peek(engine, args).await,
        "join" => handle_join(engine, args).await,
        "undo" => handle_undo(engine, args).await,
        "redo" => handle_redo(engine, args).await,
        "clear" => handle_clear(engine, args).await,
        "lock" => handle_lock(engine, args).await,
        "prune" => handle_prune(engine, args).await,
        _ => Err(format!("invalid_op: unknown stack operation '{op}'")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::SocketAddr;
    use unisync_core::{ClipboardProbe, EngineConfig, OtpCaptureInput, SpaceScope};
    use unisync_protocol::{OtpChannel, PlatformKind, SpaceId};

    struct TestHarness {
        _dir: tempfile::TempDir,
        engine: Arc<UniSyncEngine>,
    }

    impl TestHarness {
        async fn new(name: &str) -> Self {
            let dir = tempfile::tempdir().expect("tempdir");
            let mut cfg =
                EngineConfig::default_for(dir.path().to_path_buf(), name.into(), PlatformKind::Ios);
            cfg.bind_addr = SocketAddr::from(([127, 0, 0, 1], 0));
            cfg.enable_mdns = false;
            cfg.enable_iroh = false;
            cfg.url_previews_enabled = false;
            cfg.enable_clipboard_download_worker = false;
            let engine = UniSyncEngine::start(cfg).await.expect("start test engine");
            Self { _dir: dir, engine }
        }

        async fn add_text(&self, text: &str) -> Uuid {
            let probe = ClipboardProbe {
                source_app_name: Some("SyntheticNotes".into()),
                ..Default::default()
            };
            self.engine
                .capture_manual_text(text.to_string(), None, None, &probe)
                .await
                .expect("capture text")
                .expect("record saved")
                .id
        }

        async fn call(&self, op: &str, args: Value) -> Result<Value, String> {
            handle(self.engine.clone(), op, args).await
        }
    }

    impl Drop for TestHarness {
        fn drop(&mut self) {
            self.engine.shutdown();
        }
    }

    #[tokio::test]
    async fn ephemeral_session_ids_and_engine_isolation() {
        let h1 = TestHarness::new("StackDeviceA").await;
        let h2 = TestHarness::new("StackDeviceB").await;

        let s1 = h1.call("state", Value::Null).await.unwrap();
        let s2 = h2.call("state", Value::Null).await.unwrap();

        let sid1 = s1["state"]["session_id"].as_str().unwrap();
        let sid2 = s2["state"]["session_id"].as_str().unwrap();
        assert!(sid1.starts_with("stk_"));
        assert!(sid2.starts_with("stk_"));
        assert_ne!(sid1, sid2, "separate engines must have isolated sessions");
        assert_eq!(s1["state"]["count"], 0);
        assert_eq!(s1["state"]["mode"], "fifo");
        assert_eq!(s1["state"]["armed"], false);
        assert_eq!(s1["state"]["locked"], false);

        let clip1 = h1.add_text("alpha-synth").await;
        let enq = h1
            .call("enqueue", json!({ "clip_id": clip1.to_string() }))
            .await
            .unwrap();
        assert_eq!(enq["action"], "enqueued");
        let entry_id = enq["entry_id"].as_str().unwrap();
        assert!(
            entry_id.starts_with(&format!("{sid1}:e")),
            "entry_id must be scoped to ephemeral session_id"
        );

        // Engine B remains completely untouched.
        let s2_after = h2.call("state", json!({})).await.unwrap();
        assert_eq!(s2_after["state"]["count"], 0);
        assert!(s2_after["state"]["items"].as_array().unwrap().is_empty());
    }

    #[tokio::test]
    async fn fifo_lifo_paste_next_peek_and_auto_disarm() {
        let h = TestHarness::new("FifoLifoPhone").await;
        let a = h.add_text("row-alpha").await;
        let b = h.add_text("row-beta").await;
        let c = h.add_text("row-gamma").await;

        let loaded = h
            .call(
                "load",
                json!({
                    "clip_ids": [a.to_string(), b.to_string(), c.to_string(), b.to_string()],
                    "replace": true
                }),
            )
            .await
            .unwrap();
        assert_eq!(loaded["loaded"], 3);
        assert_eq!(loaded["skipped_duplicates"], 1);
        assert_eq!(loaded["state"]["armed"], true);
        assert_eq!(loaded["state"]["mode"], "fifo");
        assert_eq!(loaded["state"]["items"][0]["clip_id"], a.to_string());
        assert_eq!(loaded["state"]["items"][0]["position"], 1);
        assert_eq!(loaded["state"]["items"][0]["is_next"], true);

        // Peek does not pop.
        let peeked = h.call("peek", json!({})).await.unwrap();
        assert_eq!(peeked["next_item"]["clip_id"], a.to_string());
        assert_eq!(peeked["state"]["count"], 3);

        // Pop first in FIFO -> alpha.
        let pop1 = h
            .call("paste_next", json!({ "plain_text_only": true }))
            .await
            .unwrap();
        assert_eq!(pop1["staged"]["clip_id"], a.to_string());
        assert_eq!(pop1["staged"]["preview_text"], "row-alpha");
        assert_eq!(pop1["plain_text_only"], true);
        assert_eq!(pop1["auto_disarmed"], false);
        assert_eq!(pop1["state"]["count"], 2);
        assert_eq!(pop1["state"]["staged_count"], 1);
        assert_eq!(pop1["state"]["last_staged"]["clip_id"], a.to_string());

        // Flip to LIFO -> gamma becomes next (#1), beta becomes #2.
        let flipped = h
            .call("set_mode", json!({ "flip_mode": true }))
            .await
            .unwrap();
        assert_eq!(flipped["state"]["mode"], "lifo");
        assert_eq!(flipped["state"]["items"][0]["clip_id"], c.to_string());
        assert_eq!(flipped["state"]["items"][1]["clip_id"], b.to_string());

        let pop2 = h.call("paste_next", json!({})).await.unwrap();
        assert_eq!(pop2["staged"]["clip_id"], c.to_string());
        assert_eq!(pop2["auto_disarmed"], false);

        // Final pop auto-disarms cleanly.
        let pop3 = h.call("paste_next", json!({})).await.unwrap();
        assert_eq!(pop3["staged"]["clip_id"], b.to_string());
        assert_eq!(pop3["auto_disarmed"], true);
        assert_eq!(pop3["state"]["armed"], false);
        assert_eq!(pop3["state"]["count"], 0);

        // Empty paste_next returns staged: null cleanly.
        let empty = h.call("paste_next", json!({})).await.unwrap();
        assert!(empty["staged"].is_null());
        assert_eq!(empty["auto_disarmed"], false);
    }

    #[tokio::test]
    async fn keep_items_loop_mode_cycles_without_consuming() {
        let h = TestHarness::new("LoopPhone").await;
        let a = h.add_text("loop-one").await;
        let b = h.add_text("loop-two").await;

        h.call(
            "load",
            json!({ "clip_ids": [a.to_string(), b.to_string()], "replace": true }),
        )
        .await
        .unwrap();
        let mode = h
            .call("set_mode", json!({ "keep_items": true }))
            .await
            .unwrap();
        assert_eq!(mode["state"]["keep_items"], true);

        let p1 = h.call("paste_next", json!({})).await.unwrap();
        assert_eq!(p1["staged"]["clip_id"], a.to_string());
        assert_eq!(p1["staged"]["position"], 1);
        assert_eq!(p1["wrapped"], false);
        assert_eq!(p1["state"]["count"], 2);
        assert_eq!(p1["state"]["cursor_index"], 1);
        assert_eq!(p1["state"]["next_item"]["clip_id"], b.to_string());

        let p2 = h.call("paste_next", json!({})).await.unwrap();
        assert_eq!(p2["staged"]["clip_id"], b.to_string());
        assert_eq!(p2["staged"]["position"], 2);
        assert_eq!(p2["wrapped"], true);
        assert_eq!(p2["state"]["count"], 2);
        assert_eq!(p2["state"]["cursor_index"], 0);
        assert_eq!(p2["state"]["next_item"]["clip_id"], a.to_string());

        // Undo steps cursor back to index 1.
        let undone = h.call("undo", json!({})).await.unwrap();
        assert_eq!(undone["undone"], true);
        assert_eq!(undone["action"], "paste_next");
        assert_eq!(undone["state"]["cursor_index"], 1);
        assert_eq!(undone["state"]["next_item"]["clip_id"], b.to_string());
    }

    #[tokio::test]
    async fn reorder_reverse_and_multistep_undo_redo() {
        let h = TestHarness::new("ReorderPhone").await;
        let a = h.add_text("first-synth").await;
        let b = h.add_text("second-synth").await;
        let c = h.add_text("third-synth").await;

        let loaded = h
            .call(
                "load",
                json!({ "clip_ids": [a.to_string(), b.to_string(), c.to_string()] }),
            )
            .await
            .unwrap();
        let eid_c = loaded["state"]["items"][2]["entry_id"]
            .as_str()
            .unwrap()
            .to_string();

        // Move C to top: [C, A, B]
        let r1 = h
            .call("reorder", json!({ "entry_id": eid_c, "direction": "top" }))
            .await
            .unwrap();
        assert_eq!(r1["moved"], true);
        assert_eq!(r1["state"]["items"][0]["clip_id"], c.to_string());
        assert_eq!(r1["state"]["items"][1]["clip_id"], a.to_string());
        assert_eq!(r1["state"]["items"][2]["clip_id"], b.to_string());

        // Move index 0 down: [A, C, B]
        let r2 = h
            .call("reorder", json!({ "from_index": 0, "to_index": 1 }))
            .await
            .unwrap();
        assert_eq!(r2["moved"], true);
        assert_eq!(r2["state"]["items"][0]["clip_id"], a.to_string());
        assert_eq!(r2["state"]["items"][1]["clip_id"], c.to_string());

        // Reverse: [B, C, A]
        let rev = h.call("reverse", json!({})).await.unwrap();
        assert_eq!(rev["reversed"], true);
        assert_eq!(rev["state"]["items"][0]["clip_id"], b.to_string());
        assert_eq!(rev["state"]["items"][2]["clip_id"], a.to_string());
        assert_eq!(rev["state"]["undo_label"], "reverse");

        // Undo reverse -> [A, C, B]
        let u1 = h.call("undo", json!({})).await.unwrap();
        assert_eq!(u1["undone"], true);
        assert_eq!(u1["action"], "reverse");
        assert_eq!(u1["state"]["items"][0]["clip_id"], a.to_string());
        assert_eq!(u1["state"]["can_redo"], true);

        // Undo reorder -> [C, A, B]
        let u2 = h.call("undo", json!({})).await.unwrap();
        assert_eq!(u2["undone"], true);
        assert_eq!(u2["action"], "reorder");
        assert_eq!(u2["state"]["items"][0]["clip_id"], c.to_string());

        // Redo reorder -> [A, C, B]
        let redo = h.call("redo", json!({})).await.unwrap();
        assert_eq!(redo["redone"], true);
        assert_eq!(redo["action"], "reorder");
        assert_eq!(redo["state"]["items"][0]["clip_id"], a.to_string());

        // Clear + undo clear restores queue & armed state.
        let cleared = h.call("clear", json!({})).await.unwrap();
        assert_eq!(cleared["cleared_count"], 3);
        assert_eq!(cleared["state"]["count"], 0);
        assert_eq!(cleared["state"]["armed"], false);

        let restored = h.call("undo", json!({})).await.unwrap();
        assert_eq!(restored["undone"], true);
        assert_eq!(restored["action"], "clear");
        assert_eq!(restored["state"]["count"], 3);
        assert_eq!(restored["state"]["armed"], true);
    }

    #[tokio::test]
    async fn reorder_operates_in_active_pop_order_under_lifo() {
        let h = TestHarness::new("LifoReorder").await;
        let a = h.add_text("lifo-a").await;
        let b = h.add_text("lifo-b").await;
        let c = h.add_text("lifo-c").await;

        h.call(
            "load",
            json!({ "clip_ids": [a.to_string(), b.to_string(), c.to_string()], "mode": "lifo" }),
        )
        .await
        .unwrap();
        // Pop order is [C, B, A]. Move B (index 1) up -> [B, C, A].
        let res = h
            .call(
                "reorder",
                json!({ "clip_id": b.to_string(), "direction": "up" }),
            )
            .await
            .unwrap();
        assert_eq!(res["moved"], true);
        assert_eq!(res["state"]["items"][0]["clip_id"], b.to_string());
        assert_eq!(res["state"]["items"][1]["clip_id"], c.to_string());
        assert_eq!(res["state"]["items"][2]["clip_id"], a.to_string());

        // Next popped item is B.
        let popped = h.call("paste_next", json!({})).await.unwrap();
        assert_eq!(popped["staged"]["clip_id"], b.to_string());
    }

    #[tokio::test]
    async fn zero_stored_content_live_edit_and_stale_clip_pruning() {
        let h = TestHarness::new("LiveResolvePhone").await;
        let a = h.add_text("initial-synth-value").await;
        let b = h.add_text("second-synth-value").await;

        h.call(
            "load",
            json!({ "clip_ids": [a.to_string(), b.to_string()] }),
        )
        .await
        .unwrap();

        // Edit clip A directly in engine — stack MUST reflect live text (proves zero caching).
        h.engine
            .edit_text(a, "updated-synth-value".into(), None)
            .await
            .unwrap();
        let st = h.call("state", json!({})).await.unwrap();
        assert_eq!(
            st["state"]["items"][0]["preview_text"],
            "updated-synth-value"
        );

        // Delete clip A in engine — stack marks it stale with empty preview, and paste_next skips it.
        h.engine.delete_item(a, true).await.unwrap();
        let st_stale = h.call("state", json!({})).await.unwrap();
        assert_eq!(st_stale["state"]["stale_count"], 1);
        assert_eq!(st_stale["state"]["items"][0]["stale"], true);
        assert_eq!(st_stale["state"]["items"][0]["available"], false);
        assert_eq!(st_stale["state"]["items"][0]["preview_text"], "");
        // Next stageable item is already B!
        assert_eq!(st_stale["state"]["next_item"]["clip_id"], b.to_string());

        let pop = h.call("paste_next", json!({})).await.unwrap();
        assert_eq!(pop["skipped_stale"], 1);
        assert_eq!(pop["staged"]["clip_id"], b.to_string());
        assert_eq!(pop["state"]["count"], 0);
    }

    #[tokio::test]
    async fn join_respects_mode_separator_and_undo() {
        let h = TestHarness::new("JoinPhone").await;
        let a = h.add_text("one").await;
        let b = h.add_text("two").await;
        let c = h.add_text("three").await;

        h.call(
            "load",
            json!({ "clip_ids": [a.to_string(), b.to_string(), c.to_string()], "mode": "lifo" }),
        )
        .await
        .unwrap();

        let preview = h
            .call("join", json!({ "separator": ", ", "clear": false }))
            .await
            .unwrap();
        assert_eq!(preview["joined_text"], "three, two, one");
        assert_eq!(preview["joined_count"], 3);
        assert_eq!(preview["state"]["count"], 3);

        let drained = h
            .call("join", json!({ "separator": "\t", "clear": true }))
            .await
            .unwrap();
        assert_eq!(drained["joined_text"], "three\ttwo\tone");
        assert_eq!(drained["state"]["count"], 0);
        assert_eq!(drained["state"]["armed"], false);

        // Undo restores queue after join-clear.
        let undone = h.call("undo", json!({})).await.unwrap();
        assert_eq!(undone["action"], "join");
        assert_eq!(undone["state"]["count"], 3);
    }

    #[tokio::test]
    async fn lock_redacts_state_refuses_mutations_and_rotates_session_on_clear() {
        let h = TestHarness::new("VaultLockPhone").await;
        let a = h.add_text("secret-synth-token").await;
        let enq = h
            .call("enqueue", json!({ "clip_id": a.to_string() }))
            .await
            .unwrap();
        let orig_session_id = enq["state"]["session_id"].as_str().unwrap().to_string();
        let orig_entry_id = enq["entry_id"].as_str().unwrap().to_string();

        // Lock without clearing: state MUST be fully redacted and mutations MUST fail closed.
        let locked = h
            .call(
                "lock",
                json!({ "locked": true, "clear": false, "reason": "biometric_timeout" }),
            )
            .await
            .unwrap();
        assert_eq!(locked["state"]["locked"], true);
        assert_eq!(locked["state"]["lock_reason"], "biometric_timeout");
        assert_eq!(locked["state"]["count"], 0);
        assert!(locked["state"]["items"].as_array().unwrap().is_empty());
        assert!(locked["state"]["next_item"].is_null());
        assert!(locked["state"]["last_staged"].is_null());
        assert_eq!(locked["state"]["can_undo"], false);
        assert!(locked["state"]["undo_label"].is_null());
        assert!(
            !locked.to_string().contains("secret-synth-token"),
            "locked state must never leak clip content"
        );

        let err = h.call("paste_next", json!({})).await.unwrap_err();
        assert!(err.starts_with("stack_locked:"));
        let err_enq = h
            .call("enqueue", json!({ "clip_id": a.to_string() }))
            .await
            .unwrap_err();
        assert!(err_enq.starts_with("stack_locked:"));

        // Unlock restores queue when clear=false.
        let unlocked = h.call("lock", json!({ "locked": false })).await.unwrap();
        assert_eq!(unlocked["state"]["locked"], false);
        assert_eq!(unlocked["state"]["count"], 1);
        assert_eq!(unlocked["state"]["items"][0]["entry_id"], orig_entry_id);

        // Lock with clear=true wipes queue + undo and rotates session_id.
        let wiped = h
            .call("lock", json!({ "locked": true, "clear": true }))
            .await
            .unwrap();
        let new_session_id = wiped["state"]["session_id"].as_str().unwrap().to_string();
        assert_ne!(orig_session_id, new_session_id);

        let after_unlock = h.call("lock", json!({ "locked": false })).await.unwrap();
        assert_eq!(after_unlock["state"]["count"], 0);
        assert_eq!(after_unlock["state"]["can_undo"], false);

        // Old session's entry_id cannot target entries in the rotated session.
        let rem = h
            .call("remove", json!({ "entry_id": orig_entry_id }))
            .await
            .unwrap();
        assert_eq!(rem["removed"], false);

        // Clearing while locked succeeds safely, wipes queue, rotates session, and leaks 0 count.
        h.call("enqueue", json!({ "clip_id": a.to_string() }))
            .await
            .unwrap();
        h.call("lock", json!({ "locked": true })).await.unwrap();
        let locked_clear = h.call("clear", json!({})).await.unwrap();
        assert_eq!(locked_clear["cleared_count"], 0);
        assert_eq!(locked_clear["state"]["locked"], true);
        let after_locked_clear = h.call("lock", json!({ "locked": false })).await.unwrap();
        assert_eq!(after_locked_clear["state"]["count"], 0);
        assert_ne!(after_locked_clear["state"]["session_id"], new_session_id);
    }

    #[tokio::test]
    async fn work_safe_blocks_and_redacts_personal_clips_without_deleting_them() {
        let h = TestHarness::new("WorkSafePhone").await;
        let personal_clip = h.add_text("personal-synth-note").await;
        let work_clip = h.add_text("work-synth-ticket").await;
        h.engine
            .set_clip_space(work_clip, SpaceId::Work)
            .await
            .unwrap();

        h.call(
            "load",
            json!({ "clip_ids": [personal_clip.to_string(), work_clip.to_string()] }),
        )
        .await
        .unwrap();

        // Turn on Work Safe: personal clip is redacted (`available: false`) and skipped without deleting it.
        h.engine.set_work_safe(true).unwrap();
        let st = h.call("state", json!({})).await.unwrap();
        assert_eq!(st["state"]["work_safe"], true);
        assert_eq!(st["state"]["items"][0]["available"], false);
        assert_eq!(st["state"]["items"][0]["stale"], false);
        assert_eq!(st["state"]["items"][0]["work_safe_hidden"], true);
        assert_eq!(st["state"]["items"][0]["preview_text"], "");
        assert!(st["state"]["items"][0]["file_name"].is_null());
        assert!(st["state"]["items"][0]["source_app_name"].is_null());
        assert!(st["state"]["items"][0]["code_language"].is_null());
        assert!(
            !st.to_string().contains("personal-synth-note"),
            "Work Safe must redact Personal clip previews"
        );
        assert_eq!(st["state"]["next_item"]["clip_id"], work_clip.to_string());

        // Enqueuing a new Personal clip while Work Safe is ON is rejected.
        let p2 = h.add_text("personal-synth-two").await;
        h.engine
            .set_clip_space(p2, SpaceId::Personal)
            .await
            .unwrap();
        let rej = h
            .call("enqueue", json!({ "clip_id": p2.to_string() }))
            .await
            .unwrap();
        assert_eq!(rej["action"], "rejected_work_safe");

        // join with clear=true while Work Safe is ON preserves hidden Personal clips and only
        // clears joined Work clips; joining when joined_count == 0 does NOT wipe the stack.
        let join_mixed = h
            .call("join", json!({ "separator": "\n", "clear": true }))
            .await
            .unwrap();
        assert_eq!(join_mixed["joined_count"], 1);
        assert_eq!(join_mixed["joined_text"], "work-synth-ticket");
        assert_eq!(join_mixed["skipped_work_safe"], 1);
        assert_eq!(join_mixed["state"]["count"], 1);
        assert_eq!(join_mixed["state"]["armed"], true);

        // Now only the hidden Personal clip remains: join(clear=true) joins 0 items and preserves it.
        let join_empty = h
            .call("join", json!({ "separator": "\n", "clear": true }))
            .await
            .unwrap();
        assert_eq!(join_empty["joined_count"], 0);
        assert_eq!(join_empty["joined_text"], "");
        assert_eq!(join_empty["skipped_work_safe"], 1);
        assert_eq!(join_empty["state"]["count"], 1);

        // Undo the mixed join so both clips are back, then test paste_next + keep_items wrap.
        h.call("undo", json!({})).await.unwrap();

        // paste_next skips Personal clip (leaving it intact) and stages Work clip.
        let pop = h.call("paste_next", json!({})).await.unwrap();
        assert_eq!(pop["skipped_work_safe"], 1);
        assert_eq!(pop["staged"]["clip_id"], work_clip.to_string());
        assert_eq!(pop["state"]["count"], 1);

        // Verify keep_items wrap detection when trailing Personal clip is Work Safe hidden:
        // Queue order: [work_clip (0), personal_clip (1)].
        h.call("undo", json!({})).await.unwrap();
        h.call("reverse", json!({})).await.unwrap();
        h.call("set_mode", json!({ "keep_items": true }))
            .await
            .unwrap();
        let k1 = h.call("paste_next", json!({})).await.unwrap();
        assert_eq!(k1["staged"]["clip_id"], work_clip.to_string());
        assert_eq!(k1["wrapped"], false);
        assert_eq!(k1["state"]["cursor_index"], 1);
        let k2 = h.call("paste_next", json!({})).await.unwrap();
        assert_eq!(k2["staged"]["clip_id"], work_clip.to_string());
        assert_eq!(k2["skipped_work_safe"], 1);
        assert_eq!(k2["wrapped"], true);

        // Disabling Work Safe leaves `active_scope == SpaceScope::Work`, so unbridged Personal clip
        // remains hidden by current Space scope until switching back to `SpaceScope::Both`.
        h.engine.set_work_safe(false).unwrap();
        let still_work_scope = h.call("state", json!({})).await.unwrap();
        assert_eq!(still_work_scope["state"]["work_safe"], false);
        assert_eq!(still_work_scope["state"]["items"][1]["available"], false);
        assert_eq!(
            still_work_scope["state"]["items"][1]["work_safe_hidden"],
            true
        );
        assert_eq!(still_work_scope["state"]["items"][1]["preview_text"], "");

        h.engine.set_active_space_scope(SpaceScope::Both).unwrap();
        let restored = h.call("state", json!({})).await.unwrap();
        assert_eq!(restored["state"]["work_safe"], false);
        assert_eq!(restored["state"]["items"][1]["available"], true);
        assert_eq!(restored["state"]["items"][1]["work_safe_hidden"], false);
        assert_eq!(
            restored["state"]["items"][1]["preview_text"],
            "personal-synth-note"
        );
    }

    #[tokio::test]
    async fn require_visible_enforces_tombstones_spaces_scope_and_work_safe_personal_bridges() {
        let h = TestHarness::new("RequireVisiblePhone").await;
        let global_del = h.add_text("global-deleted-synth").await;
        let local_tomb = h.add_text("local-tombstone-synth").await;
        let personal_bridged = h.add_text("personal-bridged-synth").await;
        let work_clip = h.add_text("work-visible-synth").await;
        h.engine
            .set_clip_space(work_clip, SpaceId::Work)
            .await
            .unwrap();

        // Stage `local_tomb` once so we also verify `last_staged` redaction after local tombstoning.
        h.call(
            "load",
            json!({
                "clip_ids": [
                    local_tomb.to_string(),
                    global_del.to_string(),
                    work_clip.to_string()
                ]
            }),
        )
        .await
        .unwrap();
        let staged_tomb = h.call("paste_next", json!({})).await.unwrap();
        assert_eq!(staged_tomb["staged"]["clip_id"], local_tomb.to_string());

        // Re-enqueue `local_tomb`, then locally tombstone it (`local_only = true`) and globally
        // delete `global_del` (`local_only = false`).
        h.call("enqueue", json!({ "clip_id": local_tomb.to_string() }))
            .await
            .unwrap();
        h.engine.delete_item(local_tomb, true).await.unwrap();
        h.engine.delete_item(global_del, false).await.unwrap();

        // Storage visibility returns false for both global delete and local tombstone.
        assert!(!h
            .engine
            .storage()
            .is_clipboard_item_visible(local_tomb)
            .unwrap());
        assert!(!h
            .engine
            .storage()
            .is_clipboard_item_visible(global_del)
            .unwrap());

        // Hydrated state (including detached/active `last_staged`) must redact both tombstoned
        // and globally deleted clips with `available: false, stale: true, preview_text: ""`.
        let st = h.call("state", json!({})).await.unwrap();
        assert_eq!(st["state"]["stale_count"], 2);
        assert_eq!(st["state"]["last_staged"]["available"], false);
        assert_eq!(st["state"]["last_staged"]["stale"], true);
        assert_eq!(st["state"]["last_staged"]["preview_text"], "");
        assert!(!st.to_string().contains("local-tombstone-synth"));
        assert!(!st.to_string().contains("global-deleted-synth"));
        assert_eq!(st["state"]["next_item"]["clip_id"], work_clip.to_string());

        // Enqueue and load must reject locally tombstoned and globally deleted clips.
        let rej_tomb = h
            .call("enqueue", json!({ "clip_id": local_tomb.to_string() }))
            .await
            .unwrap();
        assert_eq!(rej_tomb["action"], "rejected_missing");
        let rej_del = h
            .call(
                "load",
                json!({
                    "clip_ids": [local_tomb.to_string(), global_del.to_string()],
                    "replace": false
                }),
            )
            .await
            .unwrap();
        assert_eq!(rej_del["loaded"], 0);
        assert_eq!(rej_del["rejected_missing"], 2);

        // Join must skip both without reading/emitting them or their clip IDs.
        let joined = h
            .call("join", json!({ "separator": "|", "clear": false }))
            .await
            .unwrap();
        assert_eq!(joined["joined_count"], 1);
        assert_eq!(joined["joined_text"], "work-visible-synth");
        assert_eq!(joined["skipped_stale"], 2);
        assert_eq!(joined["ordered_clip_ids"], json!([work_clip.to_string()]));

        // `state{prune_stale: true}` removes locally tombstoned & globally deleted entries.
        let pruned_state = h
            .call("state", json!({ "prune_stale": true }))
            .await
            .unwrap();
        assert_eq!(pruned_state["state"]["count"], 1);
        assert_eq!(pruned_state["state"]["stale_count"], 0);
        assert_eq!(
            pruned_state["state"]["items"][0]["clip_id"],
            work_clip.to_string()
        );

        // --- Work Safe MUST exclude Personal clips even when bridged to Work ---
        h.engine
            .bridge_clip_once(personal_bridged, SpaceId::Work, 900)
            .await
            .unwrap();
        h.engine.set_spaces_enabled(true).unwrap();
        h.engine.set_active_space_scope(SpaceScope::Work).unwrap();

        // While Work Safe is OFF, the Personal clip bridged to Work is visible in Work scope.
        let enq_bridge = h
            .call(
                "enqueue",
                json!({ "clip_id": personal_bridged.to_string() }),
            )
            .await
            .unwrap();
        assert_eq!(enq_bridge["action"], "enqueued");

        // Turn ON Work Safe: bridged Personal clip is immediately excluded by `require_visible`.
        h.engine.set_work_safe(true).unwrap();
        let ws_state = h.call("state", json!({})).await.unwrap();
        assert_eq!(ws_state["state"]["work_safe"], true);
        assert_eq!(ws_state["state"]["items"][1]["available"], false);
        assert_eq!(ws_state["state"]["items"][1]["stale"], false);
        assert_eq!(ws_state["state"]["items"][1]["work_safe_hidden"], true);
        assert_eq!(ws_state["state"]["items"][1]["preview_text"], "");
        assert!(!ws_state.to_string().contains("personal-bridged-synth"));

        // Re-enqueueing a hidden clip (toggle=false) is refused, while toggle=true can still dequeue it.
        let re_enq = h
            .call(
                "enqueue",
                json!({ "clip_id": personal_bridged.to_string() }),
            )
            .await
            .unwrap();
        assert_eq!(re_enq["action"], "rejected_work_safe");

        // Stage work_clip, leaving only the Work-Safe-excluded bridged Personal clip in queue.
        let pop_work = h.call("paste_next", json!({})).await.unwrap();
        assert_eq!(pop_work["staged"]["clip_id"], work_clip.to_string());

        // Peek, paste_next, and join must refuse/skip the bridged Personal clip and preserve it.
        let peek_ws = h.call("peek", json!({})).await.unwrap();
        assert!(peek_ws["next_item"].is_null());
        let pop_ws = h.call("paste_next", json!({})).await.unwrap();
        assert!(pop_ws["staged"].is_null());
        assert_eq!(pop_ws["skipped_work_safe"], 1);
        assert_eq!(pop_ws["state"]["count"], 1);
        let join_ws = h
            .call("join", json!({ "separator": "\n", "clear": true }))
            .await
            .unwrap();
        assert_eq!(join_ws["joined_count"], 0);
        assert_eq!(join_ws["skipped_work_safe"], 1);
        assert!(join_ws["ordered_clip_ids"].as_array().unwrap().is_empty());
        assert_eq!(join_ws["state"]["count"], 1);

        // Turning Work Safe OFF (while staying in Work scope) makes the bridged Personal clip
        // visible again, while switching to Personal scope hides `last_staged` (`work_clip`).
        h.engine.set_work_safe(false).unwrap();
        let after_ws = h.call("state", json!({})).await.unwrap();
        assert_eq!(after_ws["state"]["items"][0]["available"], true);
        assert_eq!(
            after_ws["state"]["items"][0]["preview_text"],
            "personal-bridged-synth"
        );

        h.engine
            .set_active_space_scope(SpaceScope::Personal)
            .unwrap();
        let personal_scope = h.call("state", json!({})).await.unwrap();
        assert_eq!(personal_scope["state"]["last_staged"]["available"], false);
        assert_eq!(
            personal_scope["state"]["last_staged"]["work_safe_hidden"],
            true
        );
        assert_eq!(personal_scope["state"]["last_staged"]["preview_text"], "");
        assert!(!personal_scope.to_string().contains("work-visible-synth"));

        // `enqueue{toggle: true}` can still dequeue an out-of-scope clip cleanly.
        h.engine.set_active_space_scope(SpaceScope::Work).unwrap();
        h.engine.set_work_safe(true).unwrap();
        let deq_hidden = h
            .call(
                "enqueue",
                json!({ "clip_id": personal_bridged.to_string(), "toggle": true }),
            )
            .await
            .unwrap();
        assert_eq!(deq_hidden["action"], "dequeued");
        assert_eq!(deq_hidden["state"]["count"], 0);
    }

    #[tokio::test]
    async fn otp_expiry_rejection_and_async_consume_otp() {
        let h = TestHarness::new("OtpStackPhone").await;

        // Capture an already-expired synthetic OTP (received at Unix epoch + 1s).
        let expired_otp = h
            .engine
            .capture_otp(OtpCaptureInput {
                raw_text: "Your SyntheticCorp verification code is 123456. Valid for 5 minutes."
                    .into(),
                title: None,
                sender: Some("SyntheticCorp".into()),
                app_id: None,
                app_name: Some("Messages".into()),
                channel: OtpChannel::Sms,
                received_at_ms: 1_000,
            })
            .await
            .unwrap()
            .expect("expired otp record");

        let rej = h
            .call("enqueue", json!({ "clip_id": expired_otp.id.to_string() }))
            .await
            .unwrap();
        assert_eq!(rej["action"], "rejected_expired_otp");

        let rej_load = h
            .call(
                "load",
                json!({ "clip_ids": [expired_otp.id.to_string()], "replace": false }),
            )
            .await
            .unwrap();
        assert_eq!(rej_load["loaded"], 0);
        assert_eq!(rej_load["rejected_expired_otps"], 1);

        // An expired non-OTP clip also fails `require_visible` and is rejected cleanly.
        let base_id = h.add_text("ephemeral-non-otp-synth").await;
        let mut expired_non_otp = h
            .engine
            .storage()
            .get_item(base_id)
            .unwrap()
            .expect("base record");
        expired_non_otp.id = Uuid::now_v7();
        expired_non_otp.content_hash = [0xAB; 32];
        expired_non_otp.expires_at_ms = Some(1_000);
        h.engine
            .storage()
            .insert_or_merge_paste(&expired_non_otp, &[], true)
            .unwrap();
        let rej_expired_clip = h
            .call(
                "enqueue",
                json!({ "clip_id": expired_non_otp.id.to_string() }),
            )
            .await
            .unwrap();
        assert_eq!(rej_expired_clip["action"], "rejected_missing");

        // Capture a fresh synthetic OTP and stage it with consume_otp: true.
        let active_otp = h
            .engine
            .capture_otp(OtpCaptureInput {
                raw_text: "Your AcmeAuth login code is 654321. Valid for 10 minutes.".into(),
                title: None,
                sender: Some("AcmeAuth".into()),
                app_id: None,
                app_name: Some("Messages".into()),
                channel: OtpChannel::Sms,
                received_at_ms: 0,
            })
            .await
            .unwrap()
            .expect("active otp record");

        let enq = h
            .call("enqueue", json!({ "clip_id": active_otp.id.to_string() }))
            .await
            .unwrap();
        assert_eq!(enq["action"], "enqueued");

        let pop = h
            .call("paste_next", json!({ "consume_otp": true }))
            .await
            .unwrap();
        assert_eq!(pop["staged"]["clip_id"], active_otp.id.to_string());
        assert_eq!(pop["staged"]["is_otp"], true);
        assert_eq!(pop["staged"]["preview_text"], "654321");
    }

    #[tokio::test]
    async fn invalid_ops_args_and_concurrent_access_are_safe() {
        let h = TestHarness::new("SafetyPhone").await;

        assert!(h
            .call("does_not_exist", json!({}))
            .await
            .unwrap_err()
            .starts_with("invalid_op:"));
        assert!(h
            .call("enqueue", json!({ "clip_id": "not-a-uuid" }))
            .await
            .unwrap_err()
            .starts_with("invalid_args:"));
        assert!(h
            .call("remove", json!({}))
            .await
            .unwrap_err()
            .starts_with("invalid_args:"));
        assert!(h
            .call("state", json!(["not-an-object"]))
            .await
            .unwrap_err()
            .starts_with("invalid_args:"));
        assert!(h
            .call("reorder", json!({ "from_index": 0, "to_index": 0 }))
            .await
            .unwrap_err()
            .starts_with("invalid_args:"));

        // Concurrent calls against the same engine never deadlock or panic.
        let a = h.add_text("conc-a").await;
        let b = h.add_text("conc-b").await;
        let c = h.add_text("conc-c").await;

        let (r1, r2, r3, r4) = tokio::join!(
            h.call("enqueue", json!({ "clip_id": a.to_string() })),
            h.call("enqueue", json!({ "clip_id": b.to_string() })),
            h.call("enqueue", json!({ "clip_id": c.to_string() })),
            h.call("state", json!({})),
        );
        assert!(r1.is_ok() && r2.is_ok() && r3.is_ok() && r4.is_ok());

        let final_st = h.call("state", json!({})).await.unwrap();
        assert_eq!(final_st["state"]["count"], 3);

        // Idempotent append (`replace: false`) ignores already-queued initialIds.
        let seed_again = h
            .call(
                "load",
                json!({ "clip_ids": [a.to_string(), b.to_string()], "replace": false }),
            )
            .await
            .unwrap();
        assert_eq!(seed_again["loaded"], 0);
        assert_eq!(seed_again["skipped_duplicates"], 2);
        assert_eq!(seed_again["state"]["count"], 3);

        // Toggle enqueue removes existing clip cleanly.
        let toggled = h
            .call(
                "enqueue",
                json!({ "clip_id": b.to_string(), "toggle": true }),
            )
            .await
            .unwrap();
        assert_eq!(toggled["action"], "dequeued");
        assert_eq!(toggled["state"]["count"], 2);

        // Prune removes stale clip and reports count.
        h.engine.delete_item(a, true).await.unwrap();
        let pruned = h.call("prune", json!({})).await.unwrap();
        assert_eq!(pruned["pruned_stale"], 1);
        assert_eq!(pruned["pruned_expired_otps"], 0);
        assert_eq!(pruned["state"]["count"], 1);
    }
}
